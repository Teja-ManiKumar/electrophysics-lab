//! Fail-Closed Competition Submission Packager & Pre-Flight Verifier.
//!
//! Assembles `invsqrt`, `dqi`, and `dfthcsos/` (`submission.npz` + gap-free `angle_k_0..n-1`)
//! into a standard CRC-32-verified ZIP archive with SHA-256 sealing and explicit format provenance.

use crate::benchmarks::dfthcsos::{DfthcArtifacts, MAX_ANGLE_CIRCUIT_QUBITS};
use crate::codec_kmx::{from_kmx, to_kmx};
use crate::codec_npz::{read_npz, read_zip_store, write_zip_store};
use crate::ir::Circuit;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const INTERNAL_WIRE_FORMAT_PROVENANCE: &str = "INTERNAL_EP_KICKMIX_V1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmissionPreflightReport {
    pub valid: bool,
    pub wire_format_provenance: String,
    pub archive_sha256: String,
    pub archive_bytes: usize,
    pub invsqrt_qubits: u32,
    pub dqi_qubits: u32,
    pub dfthcsos_angle_count: usize,
    pub dfthcsos_max_angle_qubits: u32,
    pub npz_keys: Vec<String>,
    pub blocking_reasons: Vec<String>,
}

/// Packages all three benchmark outputs into a single fail-closed ZIP archive.
pub fn build_submission_zip(
    invsqrt_circuit: &Circuit,
    dqi_circuit: &Circuit,
    dfthcsos: &DfthcArtifacts,
) -> Result<(Vec<u8>, SubmissionPreflightReport), String> {
    let mut entries = BTreeMap::new();
    entries.insert(
        "invsqrt.kmx".to_string(),
        to_kmx(invsqrt_circuit)?.into_bytes(),
    );
    entries.insert("dqi.kmx".to_string(), to_kmx(dqi_circuit)?.into_bytes());
    entries.insert(
        "dfthcsos/submission.npz".to_string(),
        dfthcsos.npz_bytes.clone(),
    );

    for (idx, circ) in dfthcsos.angle_circuits.iter().enumerate() {
        entries.insert(
            format!("dfthcsos/angle_k_{idx}.kmx"),
            to_kmx(circ)?.into_bytes(),
        );
    }

    let zip_bytes = write_zip_store(&entries)?;
    let report = verify_submission_zip(&zip_bytes)?;
    if !report.valid {
        return Err(format!(
            "Submission pre-flight refused: {}",
            report.blocking_reasons.join("; ")
        ));
    }
    Ok((zip_bytes, report))
}

/// Re-reads and validates a submission ZIP archive end-to-end (fail-closed on missing files,
/// gap in `angle_k_*` numbering, missing `.npz` tensors, CRC tamper, or >128-qubit ANGLE circuit).
pub fn verify_submission_zip(zip_bytes: &[u8]) -> Result<SubmissionPreflightReport, String> {
    let entries = read_zip_store(zip_bytes)?;
    let mut blocking_reasons = Vec::new();

    let invsqrt_qubits = match entries.get("invsqrt.kmx") {
        Some(raw) => {
            let txt = std::str::from_utf8(raw).map_err(|_| "non-UTF8 invsqrt.kmx".to_string())?;
            from_kmx(txt)?.num_qubits
        }
        None => {
            blocking_reasons.push("Missing invsqrt.kmx".to_string());
            0
        }
    };

    let dqi_qubits = match entries.get("dqi.kmx") {
        Some(raw) => {
            let txt = std::str::from_utf8(raw).map_err(|_| "non-UTF8 dqi.kmx".to_string())?;
            from_kmx(txt)?.num_qubits
        }
        None => {
            blocking_reasons.push("Missing dqi.kmx".to_string());
            0
        }
    };

    let mut npz_keys = Vec::new();
    match entries.get("dfthcsos/submission.npz") {
        Some(raw) => {
            let arrays = read_npz(raw)?;
            npz_keys = arrays.keys().cloned().collect();
            for req in ["U", "W", "H2_I", "H1_I", "Hsym_lower", "tree_edges"] {
                if !arrays.contains_key(req) {
                    blocking_reasons.push(format!("submission.npz missing required key '{req}'"));
                }
            }
        }
        None => blocking_reasons.push("Missing dfthcsos/submission.npz".to_string()),
    }

    // Collect angle_k_<i>.kmx circuits and verify contiguous 0..n-1 numbering + <=128q cap
    let mut angle_indices: Vec<usize> = Vec::new();
    let mut max_angle_q = 0u32;
    for (name, raw) in &entries {
        if let Some(rest) = name.strip_prefix("dfthcsos/angle_k_") {
            if let Some(num_str) = rest.strip_suffix(".kmx") {
                let idx = num_str
                    .parse::<usize>()
                    .map_err(|_| format!("Invalid angle circuit filename '{name}'"))?;
                let txt = std::str::from_utf8(raw)
                    .map_err(|_| format!("Non-UTF8 angle circuit '{name}'"))?;
                let c = from_kmx(txt)?;
                if c.num_qubits > MAX_ANGLE_CIRCUIT_QUBITS {
                    blocking_reasons.push(format!(
                        "{name} has {} qubits (> {MAX_ANGLE_CIRCUIT_QUBITS} cap)",
                        c.num_qubits
                    ));
                }
                max_angle_q = max_angle_q.max(c.num_qubits);
                angle_indices.push(idx);
            }
        }
    }
    angle_indices.sort_unstable();
    if angle_indices.is_empty() {
        blocking_reasons.push("No dfthcsos/angle_k_0.kmx circuits found".to_string());
    } else {
        for (expected, &actual) in angle_indices.iter().enumerate() {
            if expected != actual {
                blocking_reasons.push(format!(
                    "Gap or duplicate in dfthcsos/angle_k_* numbering: expected {expected}, found {actual}"
                ));
                break;
            }
        }
    }

    let sha_hex = Sha256::digest(zip_bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();

    Ok(SubmissionPreflightReport {
        valid: blocking_reasons.is_empty(),
        wire_format_provenance: INTERNAL_WIRE_FORMAT_PROVENANCE.to_string(),
        archive_sha256: sha_hex,
        archive_bytes: zip_bytes.len(),
        invsqrt_qubits,
        dqi_qubits,
        dfthcsos_angle_count: angle_indices.len(),
        dfthcsos_max_angle_qubits: max_angle_q,
        npz_keys,
        blocking_reasons,
    })
}
