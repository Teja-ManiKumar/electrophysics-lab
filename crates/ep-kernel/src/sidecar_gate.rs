//! TODO V2-6.2 — Optional SHA-256-Sealed Native Verification Sidecar Gate.
//!
//! Enforces strict fail-closed cryptographic verification of locally installed
//! open-source verification solvers before execution on native desktop hosts.
//! Never executes unsealed or hash-mismatched binaries; cleanly disabled on wasm32.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::Path;

pub const SIDECAR_GATE_VERSION: &str = "ep-kernel/native-sidecar-gate/1";
pub const SIDECAR_PROVENANCE: &str = "VERIFIED_NATIVE_SIDECAR";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidecarToolKind {
    SpiceSolver,
    EmFieldSolver,
    HdlSimulator,
    CadKernel,
    CustomOpenSolver,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarSealEntry {
    pub tool_id: String,
    pub tool_kind: SidecarToolKind,
    pub executable_path: String,
    /// Lowercase 64-hex-character SHA-256 digest of the executable binary on disk.
    pub expected_sha256: String,
    /// Mandatory leading CLI arguments enforced before any caller-supplied args.
    pub allowed_args_prefix: Vec<String>,
    pub max_runtime_ms: u64,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarSealManifest {
    pub version: String,
    pub sealed_by: String,
    pub entries: Vec<SidecarSealEntry>,
    pub manifest_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarExecRequest {
    pub tool_id: String,
    pub args: Vec<String>,
    pub working_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarExecReport {
    pub provenance: String,
    pub tool_id: String,
    pub executable_path: String,
    pub verified_binary_sha256: String,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub stdout_sha256: String,
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn compute_manifest_seal(sealed_by: &str, entries: &[SidecarSealEntry]) -> Result<String, String> {
    let payload = serde_json::json!({
        "version": SIDECAR_GATE_VERSION,
        "sealedBy": sealed_by,
        "entries": entries,
    });
    let bytes = serde_json::to_vec(&payload)
        .map_err(|e| format!("failed to canonicalize sidecar manifest: {e}"))?;
    Ok(format!("{:x}", Sha256::digest(&bytes)))
}

/// Build a cryptographically sealed `SidecarSealManifest`.
pub fn seal_sidecar_manifest(
    sealed_by: &str,
    entries: Vec<SidecarSealEntry>,
) -> Result<SidecarSealManifest, String> {
    if sealed_by.trim().is_empty() {
        return Err("sealed_by must be non-empty".into());
    }
    let mut seen_ids = BTreeSet::new();
    for e in &entries {
        if e.tool_id.trim().is_empty() || e.executable_path.trim().is_empty() {
            return Err("sidecar entry requires non-empty tool_id and executable_path".into());
        }
        if !seen_ids.insert(e.tool_id.clone()) {
            return Err(format!("duplicate sidecar tool_id '{}'", e.tool_id));
        }
        if !is_valid_sha256_hex(&e.expected_sha256) {
            return Err(format!(
                "sidecar entry '{}' has invalid lowercase SHA-256 hex '{}'",
                e.tool_id, e.expected_sha256
            ));
        }
    }
    let manifest_sha256 = compute_manifest_seal(sealed_by, &entries)?;
    Ok(SidecarSealManifest {
        version: SIDECAR_GATE_VERSION.into(),
        sealed_by: sealed_by.into(),
        entries,
        manifest_sha256,
    })
}

/// Fail-closed cryptographic verification of a `SidecarSealManifest`.
pub fn verify_sidecar_manifest(manifest: &SidecarSealManifest) -> Result<(), String> {
    if manifest.version != SIDECAR_GATE_VERSION {
        return Err(format!(
            "unsupported sidecar manifest version '{}' (expected '{SIDECAR_GATE_VERSION}')",
            manifest.version
        ));
    }
    if manifest.sealed_by.trim().is_empty() {
        return Err("sidecar manifest missing sealed_by".into());
    }
    let mut seen = BTreeSet::new();
    for e in &manifest.entries {
        if !seen.insert(&e.tool_id) {
            return Err(format!("duplicate sidecar tool_id '{}'", e.tool_id));
        }
        if !is_valid_sha256_hex(&e.expected_sha256) {
            return Err(format!(
                "sidecar entry '{}' has invalid expected_sha256",
                e.tool_id
            ));
        }
    }
    let expected = compute_manifest_seal(&manifest.sealed_by, &manifest.entries)?;
    if manifest.manifest_sha256 != expected {
        return Err(format!(
            "sidecar manifest SHA-256 mismatch (declared {}, computed {expected})",
            manifest.manifest_sha256
        ));
    }
    Ok(())
}

/// Compute lowercase SHA-256 hex digest of a file on disk (native targets only).
#[cfg(not(target_arch = "wasm32"))]
pub fn sha256_file_hex(path: &Path) -> Result<String, String> {
    use std::fs::File;
    use std::io::{BufReader, Read};

    let file = File::open(path).map_err(|e| {
        format!(
            "failed to open '{}' for SHA-256 hashing: {e}",
            path.display()
        )
    })?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("read error while hashing '{}': {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(target_arch = "wasm32")]
pub fn sha256_file_hex(_path: &Path) -> Result<String, String> {
    Err("native file SHA-256 hashing is unavailable on wasm32 targets".into())
}

/// Verify both the manifest seal and every listed executable's live on-disk SHA-256.
pub fn verify_sidecar_binaries_on_disk(manifest: &SidecarSealManifest) -> Result<usize, String> {
    verify_sidecar_manifest(manifest)?;
    for entry in &manifest.entries {
        let actual = sha256_file_hex(Path::new(&entry.executable_path))?;
        if actual != entry.expected_sha256 {
            return Err(format!(
                "sidecar binary '{}' SHA-256 mismatch: expected {}, actual {}",
                entry.tool_id, entry.expected_sha256, actual
            ));
        }
    }
    Ok(manifest.entries.len())
}

/// Execute a SHA-256-sealed native verification sidecar directly (no shell interpolation).
/// Refuses fail-closed on manifest tamper, missing tool_id, arg-prefix violation, or binary hash mismatch.
#[cfg(not(target_arch = "wasm32"))]
pub fn run_sealed_sidecar(
    manifest: &SidecarSealManifest,
    req: &SidecarExecRequest,
) -> Result<SidecarExecReport, String> {
    verify_sidecar_manifest(manifest)?;
    let entry = manifest
        .entries
        .iter()
        .find(|e| e.tool_id == req.tool_id)
        .ok_or_else(|| format!("refused unsealed sidecar tool_id '{}'", req.tool_id))?;

    // Enforce mandatory argument prefix policy
    if req.args.len() < entry.allowed_args_prefix.len()
        || !req
            .args
            .iter()
            .zip(entry.allowed_args_prefix.iter())
            .all(|(a, p)| a == p)
    {
        return Err(format!(
            "sidecar '{}' arguments {:?} violate sealed prefix {:?}",
            entry.tool_id, req.args, entry.allowed_args_prefix
        ));
    }

    // Verify live on-disk executable SHA-256 immediately before spawning
    let exe_path = Path::new(&entry.executable_path);
    let actual_sha = sha256_file_hex(exe_path)?;
    if actual_sha != entry.expected_sha256 {
        return Err(format!(
            "refused sidecar '{}': executable SHA-256 mismatch (expected {}, actual {})",
            entry.tool_id, entry.expected_sha256, actual_sha
        ));
    }

    let mut cmd = std::process::Command::new(exe_path);
    cmd.args(&req.args);
    if let Some(ref wd) = req.working_dir {
        cmd.current_dir(wd);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("failed to spawn sealed sidecar '{}': {e}", entry.tool_id))?;

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let stdout_sha256 = format!("{:x}", Sha256::digest(&output.stdout));
    let exit_code = output.status.code().unwrap_or(-1);

    Ok(SidecarExecReport {
        provenance: SIDECAR_PROVENANCE.into(),
        tool_id: entry.tool_id.clone(),
        executable_path: entry.executable_path.clone(),
        verified_binary_sha256: actual_sha,
        exit_code,
        stdout,
        stderr,
        stdout_sha256,
    })
}

#[cfg(target_arch = "wasm32")]
pub fn run_sealed_sidecar(
    manifest: &SidecarSealManifest,
    _req: &SidecarExecRequest,
) -> Result<SidecarExecReport, String> {
    verify_sidecar_manifest(manifest)?;
    Err("native verification sidecar execution is unavailable on wasm32 targets".into())
}
