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

// ---------------------------------------------------------------------------
// TODO V3-089 — Generalized SHA-256-Sealed Local Verification Adapter Framework
// ---------------------------------------------------------------------------

pub const ADAPTER_MANIFEST_VERSION: &str = "ep-kernel/verification-adapter/1";
pub const ADAPTER_PROVENANCE: &str = "VERIFIED_LOCAL_ADAPTER";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterchangeFormat {
    SpiceCir,
    VerilogV,
    GdsiiGds,
    TouchstoneSnp,
    FmiXml,
    QecDem,
}

impl InterchangeFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SpiceCir => "spice_cir",
            Self::VerilogV => "verilog_v",
            Self::GdsiiGds => "gdsii_gds",
            Self::TouchstoneSnp => "touchstone_snp",
            Self::FmiXml => "fmi_xml",
            Self::QecDem => "qec_dem",
        }
    }

    pub fn extension_matches(self, file_name: &str) -> bool {
        let lower = file_name.to_ascii_lowercase();
        let Some((_, ext)) = lower.rsplit_once('.') else {
            return false;
        };
        match self {
            Self::SpiceCir => matches!(ext, "cir" | "sp" | "spice"),
            Self::VerilogV => matches!(ext, "v" | "sv"),
            Self::GdsiiGds => matches!(ext, "gds" | "gdsii"),
            Self::TouchstoneSnp => {
                if ext == "snp" {
                    return true;
                }
                ext.strip_prefix('s')
                    .and_then(|r| r.strip_suffix('p'))
                    .is_some_and(|digits| {
                        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
                    })
            }
            Self::FmiXml => ext == "xml",
            Self::QecDem => ext == "dem",
        }
    }

    pub fn all() -> [Self; 6] {
        [
            Self::SpiceCir,
            Self::VerilogV,
            Self::GdsiiGds,
            Self::TouchstoneSnp,
            Self::FmiXml,
            Self::QecDem,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationAdapterSpec {
    pub adapter_id: String,
    pub format: InterchangeFormat,
    pub tool_kind: SidecarToolKind,
    pub executable_path: String,
    pub executable_sha256: String,
    pub allowed_arg_prefix: Vec<String>,
    pub allowed_extra_flags: Vec<String>,
    pub timeout_ms: u64,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterManifest {
    pub version: String,
    pub sealed_by: String,
    pub adapters: Vec<VerificationAdapterSpec>,
    pub manifest_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterInputFile {
    pub file_name: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterExecRequest {
    pub adapter_id: String,
    pub args: Vec<String>,
    pub inputs: Vec<AdapterInputFile>,
    #[serde(default)]
    pub expected_outputs: Vec<String>,
    #[serde(default)]
    pub timeout_override_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterExecReport {
    pub provenance: String,
    pub adapter_id: String,
    pub format: InterchangeFormat,
    pub verified_binary_sha256: String,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub stdout_sha256: String,
    pub input_artifacts_sha256: std::collections::BTreeMap<String, String>,
    pub output_artifacts_sha256: std::collections::BTreeMap<String, String>,
    pub elapsed_ms: f64,
    pub sandbox_cleaned: bool,
}

fn sha256_bytes_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn compute_adapter_manifest_seal(
    sealed_by: &str,
    adapters: &[VerificationAdapterSpec],
) -> Result<String, String> {
    let payload = serde_json::json!({
        "version": ADAPTER_MANIFEST_VERSION,
        "sealedBy": sealed_by,
        "adapters": adapters,
    });
    let bytes = serde_json::to_vec(&payload)
        .map_err(|e| format!("failed to canonicalize adapter manifest: {e}"))?;
    Ok(sha256_bytes_hex(&bytes))
}

#[cfg(not(target_arch = "wasm32"))]
fn validate_sandbox_file_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains('\0')
        || trimmed.starts_with('.')
    {
        return Err(format!(
            "DISALLOWED_ARGUMENT: unsafe sandbox filename '{name}'"
        ));
    }
    Ok(())
}

pub fn validate_adapter_args(
    entry: &VerificationAdapterSpec,
    args: &[String],
) -> Result<(), String> {
    if args.len() < entry.allowed_arg_prefix.len()
        || !args
            .iter()
            .zip(entry.allowed_arg_prefix.iter())
            .all(|(a, p)| a == p)
    {
        return Err(format!(
            "DISALLOWED_ARGUMENT: args {:?} do not start with sealed prefix {:?}",
            args, entry.allowed_arg_prefix
        ));
    }
    let allowed_flags: BTreeSet<&str> = entry
        .allowed_extra_flags
        .iter()
        .map(String::as_str)
        .collect();
    for arg in &args[entry.allowed_arg_prefix.len()..] {
        if arg.contains('\0')
            || arg
                .chars()
                .any(|c| matches!(c, ';' | '|' | '&' | '$' | '`' | '>' | '<' | '\n' | '\r'))
        {
            return Err(format!(
                "DISALLOWED_ARGUMENT: shell metacharacter rejected in '{arg}'"
            ));
        }
        if arg.contains("..") {
            return Err(format!(
                "DISALLOWED_ARGUMENT: path traversal rejected in '{arg}'"
            ));
        }
        // Reject absolute filesystem escapes in caller-supplied extra args
        if arg.starts_with('/')
            || arg.starts_with('\\')
            || (arg.len() >= 2 && arg.as_bytes()[1] == b':')
        {
            return Err(format!(
                "DISALLOWED_ARGUMENT: absolute path rejected in '{arg}'"
            ));
        }
        if arg.starts_with('-') && !allowed_flags.contains(arg.as_str()) {
            return Err(format!("DISALLOWED_ARGUMENT: unallowlisted flag '{arg}'"));
        }
    }
    Ok(())
}

pub fn seal_adapter_manifest(
    sealed_by: &str,
    adapters: Vec<VerificationAdapterSpec>,
) -> Result<AdapterManifest, String> {
    if sealed_by.trim().is_empty() {
        return Err("adapter manifest sealed_by must be non-empty".into());
    }
    let mut seen = BTreeSet::new();
    for a in &adapters {
        if a.adapter_id.trim().is_empty() || a.executable_path.trim().is_empty() {
            return Err("adapter entry requires non-empty adapter_id and executable_path".into());
        }
        if !seen.insert(a.adapter_id.clone()) {
            return Err(format!("duplicate adapter_id '{}'", a.adapter_id));
        }
        if !is_valid_sha256_hex(&a.executable_sha256) {
            return Err(format!(
                "adapter '{}' has invalid lowercase SHA-256 hex",
                a.adapter_id
            ));
        }
        if a.timeout_ms == 0 {
            return Err(format!(
                "adapter '{}' requires timeout_ms > 0",
                a.adapter_id
            ));
        }
    }
    let manifest_sha256 = compute_adapter_manifest_seal(sealed_by, &adapters)?;
    Ok(AdapterManifest {
        version: ADAPTER_MANIFEST_VERSION.into(),
        sealed_by: sealed_by.into(),
        adapters,
        manifest_sha256,
    })
}

pub fn verify_adapter_manifest(manifest: &AdapterManifest) -> Result<(), String> {
    if manifest.version != ADAPTER_MANIFEST_VERSION {
        return Err(format!(
            "MANIFEST_SEAL_MISMATCH: unsupported version '{}' (expected '{ADAPTER_MANIFEST_VERSION}')",
            manifest.version
        ));
    }
    if manifest.sealed_by.trim().is_empty() {
        return Err("MANIFEST_SEAL_MISMATCH: missing sealed_by".into());
    }
    let mut seen = BTreeSet::new();
    for a in &manifest.adapters {
        if !seen.insert(&a.adapter_id) {
            return Err(format!(
                "MANIFEST_SEAL_MISMATCH: duplicate adapter_id '{}'",
                a.adapter_id
            ));
        }
        if !is_valid_sha256_hex(&a.executable_sha256) {
            return Err(format!(
                "MANIFEST_SEAL_MISMATCH: invalid executable_sha256 for '{}'",
                a.adapter_id
            ));
        }
    }
    let expected = compute_adapter_manifest_seal(&manifest.sealed_by, &manifest.adapters)?;
    if manifest.manifest_sha256 != expected {
        return Err(format!(
            "MANIFEST_SEAL_MISMATCH: declared {}, computed {expected}",
            manifest.manifest_sha256
        ));
    }
    Ok(())
}

pub fn verify_adapter_binaries_on_disk(manifest: &AdapterManifest) -> Result<usize, String> {
    verify_adapter_manifest(manifest)?;
    for a in &manifest.adapters {
        let actual = sha256_file_hex(Path::new(&a.executable_path))?;
        if actual != a.executable_sha256 {
            return Err(format!(
                "BINARY_SHA256_MISMATCH: adapter '{}' expected {}, actual {actual}",
                a.adapter_id, a.executable_sha256
            ));
        }
    }
    Ok(manifest.adapters.len())
}

#[cfg(not(target_arch = "wasm32"))]
static SANDBOX_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[cfg(not(target_arch = "wasm32"))]
pub fn run_sealed_adapter(
    manifest: &AdapterManifest,
    req: &AdapterExecRequest,
) -> Result<AdapterExecReport, String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    // Check 1: Cryptographic manifest seal
    verify_adapter_manifest(manifest)?;
    let entry = manifest
        .adapters
        .iter()
        .find(|a| a.adapter_id == req.adapter_id)
        .ok_or_else(|| {
            format!(
                "MANIFEST_SEAL_MISMATCH: unknown adapter '{}'",
                req.adapter_id
            )
        })?;

    // Check 2: Allowlisted CLI arguments & zero shell metacharacters / path escapes
    validate_adapter_args(entry, &req.args)?;

    // Validate sandbox input filenames & interchange format extension match
    if req.inputs.is_empty() {
        return Err("DISALLOWED_ARGUMENT: adapter execution requires at least 1 input file".into());
    }
    let mut format_matched = false;
    for inp in &req.inputs {
        validate_sandbox_file_name(&inp.file_name)?;
        if entry.format.extension_matches(&inp.file_name) {
            format_matched = true;
        }
    }
    if !format_matched {
        return Err(format!(
            "DISALLOWED_ARGUMENT: no input file matches interchange format '{}'",
            entry.format.as_str()
        ));
    }
    for out_name in &req.expected_outputs {
        validate_sandbox_file_name(out_name)?;
    }

    // Check 3: Live on-disk executable SHA-256 verification immediately before spawn
    let exe_path = Path::new(&entry.executable_path);
    let actual_sha = sha256_file_hex(exe_path)?;
    if actual_sha != entry.executable_sha256 {
        return Err(format!(
            "BINARY_SHA256_MISMATCH: adapter '{}' expected {}, actual {actual_sha}",
            entry.adapter_id, entry.executable_sha256
        ));
    }

    // Check 4: Isolated per-invocation temp sandbox directory
    let seq = SANDBOX_SEQ.fetch_add(1, Ordering::Relaxed);
    let sandbox =
        std::env::temp_dir().join(format!("ep_adapter_sandbox_{}_{}", std::process::id(), seq));
    let _ = std::fs::remove_dir_all(&sandbox);
    std::fs::create_dir_all(&sandbox).map_err(|e| {
        format!(
            "failed creating adapter sandbox '{}': {e}",
            sandbox.display()
        )
    })?;

    let mut input_hashes = std::collections::BTreeMap::new();
    for inp in &req.inputs {
        let dst = sandbox.join(&inp.file_name);
        if let Err(e) = std::fs::write(&dst, &inp.bytes) {
            let _ = std::fs::remove_dir_all(&sandbox);
            return Err(format!(
                "failed staging sandbox input '{}': {e}",
                inp.file_name
            ));
        }
        input_hashes.insert(inp.file_name.clone(), sha256_bytes_hex(&inp.bytes));
    }

    let timeout_ms = req
        .timeout_override_ms
        .map(|o| o.min(entry.timeout_ms))
        .unwrap_or(entry.timeout_ms)
        .max(10);

    // Check 5: Direct spawn (zero shell interpolation) + wall-clock timeout process kill
    let start = Instant::now();
    let mut child = match Command::new(exe_path)
        .args(&req.args)
        .current_dir(&sandbox)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&sandbox);
            return Err(format!(
                "failed spawning adapter '{}': {e}",
                entry.adapter_id
            ));
        }
    };

    let stdout_handle = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });

    let deadline = Duration::from_millis(timeout_ms);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if start.elapsed() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(h) = stdout_handle {
                        let _ = h.join();
                    }
                    if let Some(h) = stderr_handle {
                        let _ = h.join();
                    }
                    let _ = std::fs::remove_dir_all(&sandbox);
                    return Err(format!(
                        "ADAPTER_TIMEOUT_KILLED: adapter '{}' exceeded timeout {} ms (elapsed {:.1} ms)",
                        entry.adapter_id,
                        timeout_ms,
                        start.elapsed().as_secs_f64() * 1000.0
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_dir_all(&sandbox);
                return Err(format!("adapter wait error: {e}"));
            }
        }
    };

    let stdout_bytes = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr_bytes = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;

    // Capture SHA-256 digests of expected output artifacts (or all non-input files created inside sandbox)
    let mut output_hashes = std::collections::BTreeMap::new();
    if req.expected_outputs.is_empty() {
        if let Ok(read_dir) = std::fs::read_dir(&sandbox) {
            for ent in read_dir.flatten() {
                if let Ok(ft) = ent.file_type() {
                    if ft.is_file() {
                        let fname = ent.file_name().to_string_lossy().into_owned();
                        if !input_hashes.contains_key(&fname) {
                            if let Ok(h) = sha256_file_hex(&ent.path()) {
                                output_hashes.insert(fname, h);
                            }
                        }
                    }
                }
            }
        }
    } else {
        for out_name in &req.expected_outputs {
            let p = sandbox.join(out_name);
            let h = sha256_file_hex(&p).map_err(|e| {
                let _ = std::fs::remove_dir_all(&sandbox);
                format!("missing expected sandbox output '{out_name}': {e}")
            })?;
            output_hashes.insert(out_name.clone(), h);
        }
    }

    let sandbox_cleaned = std::fs::remove_dir_all(&sandbox).is_ok();
    Ok(AdapterExecReport {
        provenance: ADAPTER_PROVENANCE.into(),
        adapter_id: entry.adapter_id.clone(),
        format: entry.format,
        verified_binary_sha256: actual_sha,
        exit_code: status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
        stdout_sha256: sha256_bytes_hex(&stdout_bytes),
        input_artifacts_sha256: input_hashes,
        output_artifacts_sha256: output_hashes,
        elapsed_ms,
        sandbox_cleaned,
    })
}

#[cfg(target_arch = "wasm32")]
pub fn run_sealed_adapter(
    manifest: &AdapterManifest,
    _req: &AdapterExecRequest,
) -> Result<AdapterExecReport, String> {
    verify_adapter_manifest(manifest)?;
    Err(
        "LOCAL_ADAPTER_UNAVAILABLE_ON_WASM32: local verification adapters require native host"
            .into(),
    )
}
