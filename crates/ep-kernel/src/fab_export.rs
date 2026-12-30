//! TODO 8.1.2 — Direct fabrication export for verified Co-Inventor & silicon designs.
//!
//! Emits standard open fabrication formats (`.v`, `.cir`, `.gds`, `.kicad_pcb`, `.qasm`)
//! backed by fail-closed physics/signoff checks and sealed with a SHA-256 provenance
//! manifest (`ep-kernel/fab-manifest/1`). Zero external runtime dependencies.

use crate::rtl_to_gds::compile_rtl_to_gds;
use crate::topology_coinventor::{
    run_topology_coinventor, SynthesizedElement, TopologyCoInventorRequest, TopologyDomain,
};
use ep_pcb::kicad_io::{export_kicad_pcb, parse_kicad_pcb};
use ep_pcb::stackup::{CopperLayer, PcbBoard, PcbStackup, TraceSegment, Via};
use ep_quantum::openpulse::{
    build_verified_transmon_calibration_schedule, export_openpulse_qasm3, validate_openpulse_qasm3,
};
use ep_quantum::qasm::parse_qasm;
use ep_quantum::qpu_design::{export_qpu_gdsii, run_qpu_physical_design, QpuPhysicalDesignRequest};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt::Write as _;

pub const FAB_MANIFEST_VERSION: &str = "ep-kernel/fab-manifest/1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FabFormat {
    Verilog,
    Spice,
    Gdsii,
    KicadPcb,
    OpenQasm,
}

impl FabFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Verilog => "v",
            Self::Spice => "cir",
            Self::Gdsii => "gds",
            Self::KicadPcb => "kicad_pcb",
            Self::OpenQasm => "qasm",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FabArtifact {
    pub filename: String,
    pub format: FabFormat,
    /// `"utf8"` for text formats (`.v`, `.cir`, `.kicad_pcb`, `.qasm`), `"base64"` for binary `.gds`.
    pub encoding: String,
    pub content: String,
    pub byte_len: usize,
    /// SHA-256 hex digest of the exact decoded artifact bytes.
    pub sha256: String,
    pub verification_note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FabManifest {
    pub version: String,
    pub design_id: String,
    pub source_kind: String,
    pub verified: bool,
    pub solver_provenance: Vec<String>,
    pub artifacts: Vec<FabArtifact>,
    pub manifest_sha256: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "target", rename_all = "snake_case")]
pub enum FabExportTarget {
    AnalogFilter {
        coinventor: TopologyCoInventorRequest,
    },
    QpuCoupler {
        coinventor: TopologyCoInventorRequest,
        #[serde(default, rename = "qpuPhysical")]
        qpu_physical: Option<QpuPhysicalDesignRequest>,
    },
    RtlSilicon {
        #[serde(rename = "verilogSource")]
        verilog_source: String,
        #[serde(default = "default_clock_ps", rename = "clockPeriodPs")]
        clock_period_ps: u64,
        #[serde(default = "default_target_rows", rename = "targetRows")]
        target_rows: usize,
        #[serde(default = "default_w_n_nm", rename = "wNNm")]
        w_n_nm: i32,
        #[serde(default = "default_w_p_nm", rename = "wPNm")]
        w_p_nm: i32,
        #[serde(default = "default_l_nm", rename = "lNm")]
        l_nm: i32,
    },
    PcbBoard {
        board: PcbBoard,
    },
    AllFormatsSuite {
        #[serde(rename = "analogFilter")]
        analog_filter: TopologyCoInventorRequest,
        #[serde(rename = "qpuCoupler")]
        qpu_coupler: TopologyCoInventorRequest,
        #[serde(rename = "verilogSource")]
        verilog_source: String,
        #[serde(default, rename = "qpuPhysical")]
        qpu_physical: Option<QpuPhysicalDesignRequest>,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FabExportRequest {
    pub design_id: String,
    pub spec: FabExportTarget,
}

fn default_clock_ps() -> u64 {
    500
}
fn default_target_rows() -> usize {
    2
}
fn default_w_n_nm() -> i32 {
    420
}
fn default_w_p_nm() -> i32 {
    840
}
fn default_l_nm() -> i32 {
    150
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if (clean.len() & 3) != 0 {
        return Err("invalid base64 length".into());
    }
    let val = |b: u8| -> Result<u8, String> {
        match b {
            b'A'..=b'Z' => Ok(b - b'A'),
            b'a'..=b'z' => Ok(b - b'a' + 26),
            b'0'..=b'9' => Ok(b - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(format!("invalid base64 byte: 0x{b:02x}")),
        }
    };
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.as_chunks::<4>().0 {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push((c << 6) | d);
            }
        } else if chunk[3] != b'=' {
            return Err("malformed base64 padding".into());
        }
    }
    Ok(out)
}

fn sanitize_design_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err("designId must be 1..=64 ASCII characters".into());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    {
        return Err(
            "designId may only contain ASCII letters, digits, '_' and '-' (no path separators)"
                .into(),
        );
    }
    Ok(trimmed.to_string())
}

fn is_safe_basename(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn make_text_artifact(
    filename: String,
    format: FabFormat,
    content: String,
    verification_note: String,
) -> FabArtifact {
    let bytes = content.as_bytes();
    FabArtifact {
        filename,
        format,
        encoding: "utf8".into(),
        byte_len: bytes.len(),
        sha256: sha256_hex(bytes),
        content,
        verification_note,
    }
}

fn make_binary_artifact(
    filename: String,
    format: FabFormat,
    bytes: &[u8],
    verification_note: String,
) -> FabArtifact {
    FabArtifact {
        filename,
        format,
        encoding: "base64".into(),
        byte_len: bytes.len(),
        sha256: sha256_hex(bytes),
        content: encode_base64(bytes),
        verification_note,
    }
}

fn compute_manifest_seal(
    design_id: &str,
    source_kind: &str,
    verified: bool,
    solver_provenance: &[String],
    artifacts: &[FabArtifact],
) -> String {
    let mut entries: Vec<_> = artifacts
        .iter()
        .map(|a| {
            json!({
                "filename": a.filename,
                "format": a.format,
                "encoding": a.encoding,
                "byteLen": a.byte_len,
                "sha256": a.sha256,
            })
        })
        .collect();
    entries.sort_by(|a, b| a["filename"].as_str().cmp(&b["filename"].as_str()));
    let canonical = json!({
        "version": FAB_MANIFEST_VERSION,
        "designId": design_id,
        "sourceKind": source_kind,
        "verified": verified,
        "solverProvenance": solver_provenance,
        "artifacts": entries,
    });
    sha256_hex(&serde_json::to_vec(&canonical).unwrap_or_default())
}

fn finalize_manifest(
    design_id: String,
    source_kind: String,
    solver_provenance: Vec<String>,
    artifacts: Vec<FabArtifact>,
) -> Result<FabManifest, String> {
    let manifest_sha256 = compute_manifest_seal(
        &design_id,
        &source_kind,
        true,
        &solver_provenance,
        &artifacts,
    );
    let manifest = FabManifest {
        version: FAB_MANIFEST_VERSION.into(),
        design_id,
        source_kind,
        verified: true,
        solver_provenance,
        artifacts,
        manifest_sha256,
    };
    verify_fab_manifest(&manifest)?;
    Ok(manifest)
}

/// Decode an artifact's exact raw bytes and verify its length and SHA-256 digest.
pub fn decode_and_verify_artifact(artifact: &FabArtifact) -> Result<Vec<u8>, String> {
    if !is_safe_basename(&artifact.filename) {
        return Err(format!("unsafe artifact filename '{}'", artifact.filename));
    }
    let expected_ext = format!(".{}", artifact.format.extension());
    if !artifact.filename.ends_with(&expected_ext) {
        return Err(format!(
            "artifact '{}' does not match declared format extension '{expected_ext}'",
            artifact.filename
        ));
    }
    let bytes = match artifact.encoding.as_str() {
        "utf8" => artifact.content.as_bytes().to_vec(),
        "base64" => decode_base64(&artifact.content)?,
        other => return Err(format!("unsupported artifact encoding '{other}'")),
    };
    if bytes.len() != artifact.byte_len {
        return Err(format!(
            "artifact '{}' byte_len mismatch (declared {}, actual {})",
            artifact.filename,
            artifact.byte_len,
            bytes.len()
        ));
    }
    let actual_sha = sha256_hex(&bytes);
    if actual_sha != artifact.sha256 {
        return Err(format!(
            "artifact '{}' SHA-256 mismatch (declared {}, actual {actual_sha})",
            artifact.filename, artifact.sha256
        ));
    }
    Ok(bytes)
}

/// Fail-closed verification of a `FabManifest` and every embedded artifact digest.
pub fn verify_fab_manifest(manifest: &FabManifest) -> Result<(), String> {
    if manifest.version != FAB_MANIFEST_VERSION {
        return Err(format!(
            "unsupported fab manifest version '{}' (expected '{FAB_MANIFEST_VERSION}')",
            manifest.version
        ));
    }
    if !manifest.verified {
        return Err("refused unverified fabrication manifest".into());
    }
    sanitize_design_id(&manifest.design_id)?;
    if manifest.artifacts.is_empty() {
        return Err("fabrication manifest contains zero artifacts".into());
    }
    let mut seen = BTreeSet::new();
    for artifact in &manifest.artifacts {
        if !seen.insert(artifact.filename.clone()) {
            return Err(format!(
                "duplicate artifact filename '{}'",
                artifact.filename
            ));
        }
        decode_and_verify_artifact(artifact)?;
    }
    let expected = compute_manifest_seal(
        &manifest.design_id,
        &manifest.source_kind,
        manifest.verified,
        &manifest.solver_provenance,
        &manifest.artifacts,
    );
    if manifest.manifest_sha256 != expected {
        return Err(format!(
            "manifest SHA-256 mismatch (declared {}, actual {expected})",
            manifest.manifest_sha256
        ));
    }
    Ok(())
}

fn build_carrier_pcb_for_filter(design_id: &str, elements: &[SynthesizedElement]) -> PcbBoard {
    let mut segments = Vec::with_capacity(elements.len() + 2);
    let mut vias = Vec::new();
    for (idx, el) in elements.iter().enumerate() {
        let x0 = 6.0 + (idx as f64) * 6.0;
        let x1 = x0 + 4.5;
        let is_shunt = el.node_b.eq_ignore_ascii_case("gnd") || el.node_b == "0";
        let (y1, y2, layer) = if is_shunt {
            (16.0, 26.0, CopperLayer::FCu)
        } else {
            (16.0, 16.0, CopperLayer::FCu)
        };
        segments.push(TraceSegment {
            id: format!("seg_{}", el.id),
            net: el.node_a.clone(),
            layer,
            x1_mm: x0,
            y1_mm: y1,
            x2_mm: if is_shunt { x0 } else { x1 },
            y2_mm: y2,
            width_mm: 0.35,
            is_power_net: false,
            max_voltage_v: 5.0,
        });
        if is_shunt {
            vias.push(Via {
                id: format!("via_{}", el.id),
                net: "GND".into(),
                x_mm: x0,
                y_mm: 26.0,
                drill_mm: 0.3,
                pad_diameter_mm: 0.65,
            });
        }
    }
    let width_mm = (20.0 + (elements.len() as f64) * 7.0).max(40.0);
    segments.push(TraceSegment {
        id: "seg_gnd_return".into(),
        net: "GND".into(),
        layer: CopperLayer::BCu,
        x1_mm: 4.0,
        y1_mm: 26.0,
        x2_mm: width_mm - 4.0,
        y2_mm: 26.0,
        width_mm: 1.0,
        is_power_net: true,
        max_voltage_v: 5.0,
    });
    PcbBoard {
        name: format!("{design_id}_carrier"),
        width_mm,
        height_mm: 36.0,
        stackup: PcbStackup::fr4_2layer_1oz(),
        segments,
        vias,
    }
}

fn export_verified_pcb_artifact(filename: String, board: &PcbBoard) -> Result<FabArtifact, String> {
    board.stackup.validate()?;
    if !board.width_mm.is_finite()
        || !board.height_mm.is_finite()
        || board.width_mm <= 0.0
        || board.height_mm <= 0.0
    {
        return Err("PCB board width_mm and height_mm must be finite and > 0".into());
    }
    if board.segments.is_empty() {
        return Err("PCB board must contain at least one copper segment".into());
    }
    let kicad_text = export_kicad_pcb(board);
    let parsed = parse_kicad_pcb(&kicad_text, &board.name, board.stackup.clone())
        .map_err(|e| format!("KiCad .kicad_pcb round-trip verification failed: {e}"))?;
    if parsed.segments.len() != board.segments.len() {
        return Err(format!(
            "KiCad round-trip segment count mismatch ({} vs {})",
            parsed.segments.len(),
            board.segments.len()
        ));
    }
    Ok(make_text_artifact(
        filename,
        FabFormat::KicadPcb,
        kicad_text,
        format!(
            "KiCad 7/8 S-expr round-trip verified ({} segments, {} vias)",
            parsed.segments.len(),
            parsed.vias.len()
        ),
    ))
}

fn parse_qubit_index(node: &str) -> Option<usize> {
    let digits: String = node.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<usize>().ok()
    }
}

fn emit_verified_qpu_coupler_qasm(
    design_id: &str,
    elements: &[SynthesizedElement],
) -> Result<(FabArtifact, FabArtifact), String> {
    let mut edges: Vec<(usize, usize)> = Vec::new();
    let mut max_q = 1usize;
    for el in elements {
        if let (Some(a), Some(b)) = (parse_qubit_index(&el.node_a), parse_qubit_index(&el.node_b)) {
            if a != b {
                max_q = max_q.max(a).max(b);
                edges.push((a, b));
            }
        }
    }
    if edges.is_empty() {
        edges.push((0, 1));
    }
    let n_qubits = (max_q + 1).clamp(2, 6);
    let mut qasm = String::new();
    let _ = writeln!(qasm, "OPENQASM 2.0;");
    let _ = writeln!(
        qasm,
        "// Verified Co-Inventor QPU coupler entanglement circuit ({design_id})"
    );
    let _ = writeln!(qasm, "qreg q[{n_qubits}];");
    let _ = writeln!(qasm, "creg c[{n_qubits}];");
    let _ = writeln!(qasm, "h q[0];");
    for &(a, b) in &edges {
        if a < n_qubits && b < n_qubits && a != b {
            let _ = writeln!(qasm, "cx q[{a}], q[{b}];");
        }
    }
    for q in 0..n_qubits {
        let _ = writeln!(qasm, "measure q[{q}] -> c[{q}];");
    }
    parse_qasm(&qasm).map_err(|e| format!("emitted OpenQASM 2.0 failed verification: {e:?}"))?;

    let circuit_artifact = make_text_artifact(
        format!("{design_id}_coupler.qasm"),
        FabFormat::OpenQasm,
        qasm,
        format!(
            "OpenQASM 2.0 parsed & verified ({n_qubits} qubits, {} coupler edges)",
            edges.len()
        ),
    );

    let (_kraus, sched) = build_verified_transmon_calibration_schedule()?;
    let pulse_exp = export_openpulse_qasm3(&sched);
    validate_openpulse_qasm3(&pulse_exp.qasm3)
        .map_err(|e| format!("OpenQASM 3.0 OpenPulse verification failed: {e}"))?;
    let pulse_artifact = make_text_artifact(
        format!("{design_id}_openpulse.qasm"),
        FabFormat::OpenQasm,
        pulse_exp.qasm3,
        format!(
            "OpenQASM 3.0 + OpenPulse verified (duration={:.1} ns, {} samples)",
            pulse_exp.total_duration_ns, pulse_exp.waveform_samples
        ),
    );
    Ok((circuit_artifact, pulse_artifact))
}

fn export_analog_filter_artifacts(
    design_id: &str,
    req: &TopologyCoInventorRequest,
) -> Result<(Vec<FabArtifact>, String), String> {
    if req.domain != TopologyDomain::AnalogFilterLadder {
        return Err("analog_filter export requires domain='analog_filter_ladder'".into());
    }
    let report = run_topology_coinventor(req)?;
    if !report.best_candidate.feasible {
        return Err("refused export: Co-Inventor found no feasible analog filter topology".into());
    }
    let spice = report
        .best_candidate
        .spice_netlist
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            "refused export: verified Co-Inventor candidate missing SPICE netlist".to_string()
        })?;

    let spice_artifact = make_text_artifact(
        format!("{design_id}_filter.cir"),
        FabFormat::Spice,
        spice,
        format!(
            "NSGA-II + {} verified (achieved={:.2} Hz, err={:.4})",
            report.physics_solver_used,
            report.best_candidate.achieved_metric,
            report.best_candidate.objective_error
        ),
    );
    let board = build_carrier_pcb_for_filter(design_id, &report.best_candidate.elements);
    let pcb_artifact =
        export_verified_pcb_artifact(format!("{design_id}_filter.kicad_pcb"), &board)?;
    let prov = format!(
        "analog_filter:{}:{}",
        report.optimization_algorithm, report.physics_solver_used
    );
    Ok((vec![spice_artifact, pcb_artifact], prov))
}

fn export_rtl_silicon_artifacts(
    design_id: &str,
    verilog_source: &str,
    clock_period_ps: u64,
    target_rows: usize,
    w_n_nm: i32,
    w_p_nm: i32,
    l_nm: i32,
) -> Result<(Vec<FabArtifact>, String), String> {
    let res = compile_rtl_to_gds(
        verilog_source,
        clock_period_ps,
        target_rows,
        w_n_nm,
        w_p_nm,
        l_nm,
        false,
    )?;
    if !res.signoff_pass || !res.gds_round_trip_verified {
        return Err(format!(
            "refused silicon export: DRC/LVS/STA signoff failed (signoffPass={}, gdsRoundTrip={})",
            res.signoff_pass, res.gds_round_trip_verified
        ));
    }
    let gds_bytes = decode_base64(&res.gdsii_base64)?;
    let gds_sha = sha256_hex(&gds_bytes);
    if gds_sha != res.gdsii_sha256 {
        return Err("internal GDSII SHA-256 mismatch during export".into());
    }

    let verilog_artifact = make_text_artifact(
        format!("{design_id}_{}.v", res.module_name),
        FabFormat::Verilog,
        res.mapped_verilog,
        format!(
            "SKY130A mapped Verilog-2005 ({} std cells, DRC=0, LVS=clean)",
            res.pnr.std_cell_count
        ),
    );
    let pex_spice_artifact = make_text_artifact(
        format!("{design_id}_{}_pex.cir", res.module_name),
        FabFormat::Spice,
        res.spice_netlist,
        format!(
            "Post-layout RCX SPICE netlist ({} extracted devices)",
            res.lvs.extracted_nmos + res.lvs.extracted_pmos
        ),
    );
    let gds_artifact = make_binary_artifact(
        format!("{design_id}_{}.gds", res.module_name),
        FabFormat::Gdsii,
        &gds_bytes,
        format!(
            "SKY130A GDSII v6.0 round-trip verified ({} bytes, DRC=0, LVS=clean)",
            gds_bytes.len()
        ),
    );
    let prov = format!("rtl_to_gds:SKY130A:top={}", res.top_cell);
    Ok((
        vec![verilog_artifact, pex_spice_artifact, gds_artifact],
        prov,
    ))
}

fn export_qpu_artifacts(
    design_id: &str,
    req: &TopologyCoInventorRequest,
    qpu_physical: Option<&QpuPhysicalDesignRequest>,
) -> Result<(Vec<FabArtifact>, String), String> {
    if req.domain != TopologyDomain::QpuCouplerGraph {
        return Err("qpu_coupler export requires domain='qpu_coupler_graph'".into());
    }
    let report = run_topology_coinventor(req)?;
    if !report.best_candidate.feasible {
        return Err("refused export: Co-Inventor found no feasible QPU coupler graph".into());
    }
    let (qasm2, qasm3) =
        emit_verified_qpu_coupler_qasm(design_id, &report.best_candidate.elements)?;
    let mut artifacts = vec![qasm2, qasm3];
    let mut prov = format!(
        "qpu_coupler:{}:{}",
        report.optimization_algorithm, report.physics_solver_used
    );

    if let Some(phys) = qpu_physical {
        let phys_report = run_qpu_physical_design(phys)?;
        if !phys_report.signoff_passed {
            return Err(format!(
                "refused QPU GDSII export: physical EM/cryo signoff failed ({:?})",
                phys_report.warnings
            ));
        }
        let gds_bytes = export_qpu_gdsii(phys)?;
        let _parsed = ep_chip::read_gdsii(&gds_bytes)
            .map_err(|e| format!("QPU GDSII round-trip verification failed: {e:?}"))?;
        artifacts.push(make_binary_artifact(
            format!("{design_id}_qpu.gds"),
            FabFormat::Gdsii,
            &gds_bytes,
            format!(
                "Superconducting QPU GDSII verified ({} bytes, f01={:.3} GHz, cryo margin={:.2} uW)",
                gds_bytes.len(),
                phys_report.f01_ghz,
                phys_report.mxc_margin_uw
            ),
        ));
        prov.push_str("+qpu_gdsii");
    }
    Ok((artifacts, prov))
}

/// Run fail-closed physics/signoff verification and emit fabrication artifacts sealed
/// with an `ep-kernel/fab-manifest/1` SHA-256 provenance manifest.
pub fn export_coinventor_fabrication(req: &FabExportRequest) -> Result<FabManifest, String> {
    let design_id = sanitize_design_id(&req.design_id)?;
    match &req.spec {
        FabExportTarget::AnalogFilter { coinventor } => {
            let (artifacts, prov) = export_analog_filter_artifacts(&design_id, coinventor)?;
            finalize_manifest(
                design_id,
                "coinventor_analog_filter".into(),
                vec![prov],
                artifacts,
            )
        }
        FabExportTarget::QpuCoupler {
            coinventor,
            qpu_physical,
        } => {
            let (artifacts, prov) =
                export_qpu_artifacts(&design_id, coinventor, qpu_physical.as_ref())?;
            finalize_manifest(
                design_id,
                "coinventor_qpu_coupler".into(),
                vec![prov],
                artifacts,
            )
        }
        FabExportTarget::RtlSilicon {
            verilog_source,
            clock_period_ps,
            target_rows,
            w_n_nm,
            w_p_nm,
            l_nm,
        } => {
            let (artifacts, prov) = export_rtl_silicon_artifacts(
                &design_id,
                verilog_source,
                *clock_period_ps,
                *target_rows,
                *w_n_nm,
                *w_p_nm,
                *l_nm,
            )?;
            finalize_manifest(
                design_id,
                "rtl_silicon_tapeout".into(),
                vec![prov],
                artifacts,
            )
        }
        FabExportTarget::PcbBoard { board } => {
            let pcb = export_verified_pcb_artifact(format!("{design_id}.kicad_pcb"), board)?;
            finalize_manifest(
                design_id,
                "pcb_board".into(),
                vec!["ep-pcb:kicad_io_roundtrip".into()],
                vec![pcb],
            )
        }
        FabExportTarget::AllFormatsSuite {
            analog_filter,
            qpu_coupler,
            verilog_source,
            qpu_physical,
        } => {
            let (mut all, p1) = export_analog_filter_artifacts(&design_id, analog_filter)?;
            let (rtl_arts, p2) =
                export_rtl_silicon_artifacts(&design_id, verilog_source, 500, 2, 420, 840, 150)?;
            let (qpu_arts, p3) =
                export_qpu_artifacts(&design_id, qpu_coupler, qpu_physical.as_ref())?;
            all.extend(rtl_arts);
            all.extend(qpu_arts);
            finalize_manifest(
                design_id,
                "full_coinventor_suite".into(),
                vec![p1, p2, p3],
                all,
            )
        }
    }
}

/// Materialize a verified `FabManifest` and all decoded fabrication files onto disk.
#[cfg(not(target_arch = "wasm32"))]
pub fn write_fab_bundle_to_dir(
    manifest: &FabManifest,
    dir: &std::path::Path,
) -> Result<Vec<std::path::PathBuf>, String> {
    verify_fab_manifest(manifest)?;
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("failed to create export directory '{}': {e}", dir.display()))?;

    let mut written = Vec::with_capacity(manifest.artifacts.len() + 1);
    for artifact in &manifest.artifacts {
        let bytes = decode_and_verify_artifact(artifact)?;
        let out_path = dir.join(&artifact.filename);
        std::fs::write(&out_path, &bytes)
            .map_err(|e| format!("failed to write '{}': {e}", out_path.display()))?;
        written.push(out_path);
    }

    let manifest_path = dir.join("fab_manifest.sha256.json");
    let manifest_json = serde_json::to_string_pretty(manifest)
        .map_err(|e| format!("failed to serialize fab manifest: {e}"))?;
    std::fs::write(&manifest_path, format!("{manifest_json}\n"))
        .map_err(|e| format!("failed to write '{}': {e}", manifest_path.display()))?;
    written.push(manifest_path);
    Ok(written)
}

/// Sealed FPGA prototyping bundle validated by Track 4 HDL elaboration and SDC parsing (TODO V3-056).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FpgaBundleExport {
    pub bundle: ep_chip::FpgaPrototypeBundle,
    pub combined_verilog: String,
    pub elaborated_top_module: String,
    pub elaborated_instance_count: usize,
    pub parsed_sdc_clocks: usize,
    pub wrapper_sha256: String,
    pub clk_rst_sha256: String,
    pub xdc_sha256: String,
    pub pcf_sha256: String,
    pub sdc_sha256: String,
    pub bundle_sha256: String,
}

/// Export an FPGA prototyping bundle, elaborate wrapper + clock/reset mgr + SoC top RTL
/// through Track 4 `ep-logic` with 0 errors, parse emitted `.sdc`, and seal SHA-256 digests.
pub fn export_and_verify_fpga_bundle(
    soc: &ep_chip::SocTopModuleSpec,
    board: &ep_chip::FpgaBoardSpec,
    soc_rtl: &str,
) -> Result<FpgaBundleExport, String> {
    let bundle = ep_chip::export_fpga_prototype(soc, board)?;
    let combined_verilog = format!(
        "{}\n{}\n{}\n",
        bundle.clk_rst_mgr_verilog, soc_rtl, bundle.wrapper_verilog
    );
    let elaborated = ep_logic::sv_frontend::compile_sv_to_rtl_ir(
        &combined_verilog,
        Some(&bundle.top_module_name),
    )
    .map_err(|e| format!("Track 4 HDL elaboration failed: {e}"))?;
    if elaborated.top_module != bundle.top_module_name {
        return Err(format!(
            "elaborated top module '{}' != expected '{}'",
            elaborated.top_module, bundle.top_module_name
        ));
    }
    let sdc = ep_logic::timing::parse_sdc(&bundle.sdc_constraints)
        .map_err(|e| format!("Track 4 SDC parse failed: {e}"))?;
    if sdc.clocks.is_empty() {
        return Err("emitted SDC contains zero clock definitions".into());
    }
    let wrapper_sha256 = sha256_hex(bundle.wrapper_verilog.as_bytes());
    let clk_rst_sha256 = sha256_hex(bundle.clk_rst_mgr_verilog.as_bytes());
    let xdc_sha256 = sha256_hex(bundle.xdc_constraints.as_bytes());
    let pcf_sha256 = sha256_hex(bundle.pcf_constraints.as_bytes());
    let sdc_sha256 = sha256_hex(bundle.sdc_constraints.as_bytes());
    let bundle_payload = format!(
        "{wrapper_sha256}:{clk_rst_sha256}:{xdc_sha256}:{pcf_sha256}:{sdc_sha256}:{}",
        bundle.top_module_name
    );
    let bundle_sha256 = sha256_hex(bundle_payload.as_bytes());

    Ok(FpgaBundleExport {
        elaborated_top_module: elaborated.top_module,
        elaborated_instance_count: elaborated.elaborated_instances.len(),
        parsed_sdc_clocks: sdc.clocks.len(),
        bundle,
        combined_verilog,
        wrapper_sha256,
        clk_rst_sha256,
        xdc_sha256,
        pcf_sha256,
        sdc_sha256,
        bundle_sha256,
    })
}
