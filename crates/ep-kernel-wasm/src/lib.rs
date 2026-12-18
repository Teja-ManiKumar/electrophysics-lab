//! `ep-kernel-wasm` — WASM exports of the shared `ep-kernel` live dispatcher (WP-1.2 / WP-8.1).

use ep_core::admission::{AdmissionController, AdmissionDecision, AdmissionRequest};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use wasm_bindgen::prelude::*;

thread_local! {
    static LAST_OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Allocate a guest buffer of `len` bytes for C-ABI host calls.
#[no_mangle]
pub extern "C" fn ep_wasm_alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

/// Free a guest buffer allocated with `ep_wasm_alloc`.
///
/// # Safety
/// `ptr` must have been returned by `ep_wasm_alloc(len)` and not yet freed.
#[no_mangle]
pub unsafe extern "C" fn ep_wasm_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        let _ = Vec::from_raw_parts(ptr, 0, len);
    }
}

/// Dispatch a UTF-8 JSON `LiveRequest` through the shared `ep-kernel::live` dispatcher.
/// Returns the byte length of the UTF-8 JSON response stored in the output buffer.
///
/// # Safety
/// `ptr..ptr+len` must be valid UTF-8 bytes inside WASM linear memory.
#[no_mangle]
pub unsafe extern "C" fn ep_wasm_dispatch(ptr: *const u8, len: usize) -> usize {
    let slice = if ptr.is_null() || len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(ptr, len)
    };
    let req_str = std::str::from_utf8(slice).unwrap_or("");
    let resp = ep_kernel::dispatch_json(req_str, "wasm");
    let bytes = resp.into_bytes();
    let out_len = bytes.len();
    LAST_OUT.with(|cell| {
        *cell.borrow_mut() = bytes;
    });
    out_len
}

/// Pointer to the latest UTF-8 JSON response written by `ep_wasm_dispatch`.
#[no_mangle]
pub extern "C" fn ep_wasm_out_ptr() -> *const u8 {
    LAST_OUT.with(|cell| cell.borrow().as_ptr())
}

/// Byte length of the latest UTF-8 JSON response written by `ep_wasm_dispatch`.
#[no_mangle]
pub extern "C" fn ep_wasm_out_len() -> usize {
    LAST_OUT.with(|cell| cell.borrow().len())
}

thread_local! {
    static LAST_BIN: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Phase 3A: Dispatch a `mixedSignalRun` request directly into a flat `EPWF` binary frame
/// with zero `serde_json` waveform float serialization. Returns 0 on refusal/error.
///
/// # Safety
/// `ptr..ptr+len` must be valid UTF-8 bytes inside WASM linear memory.
#[no_mangle]
pub unsafe extern "C" fn ep_wasm_dispatch_binary(ptr: *const u8, len: usize) -> usize {
    let slice = if ptr.is_null() || len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(ptr, len)
    };
    let req_str = std::str::from_utf8(slice).unwrap_or("");
    let bytes = ep_kernel::dispatch_mixed_binary(req_str).unwrap_or_default();
    let out_len = bytes.len();
    LAST_BIN.with(|cell| {
        *cell.borrow_mut() = bytes;
    });
    out_len
}

/// Pointer to the latest `EPWF` binary waveform frame written by `ep_wasm_dispatch_binary`.
#[no_mangle]
pub extern "C" fn ep_wasm_bin_ptr() -> *const u8 {
    LAST_BIN.with(|cell| cell.borrow().as_ptr())
}

/// Byte length of the latest `EPWF` binary waveform frame written by `ep_wasm_dispatch_binary`.
#[no_mangle]
pub extern "C" fn ep_wasm_bin_len() -> usize {
    LAST_BIN.with(|cell| cell.borrow().len())
}

/// wasm-bindgen wrapper over the same `ep-kernel::live::dispatch_json`.
#[wasm_bindgen]
pub fn dispatch_live(request_json: &str) -> String {
    ep_kernel::dispatch_json(request_json, "wasm")
}

/// Admission controller handle (WP-1.2 surface preserved).
#[wasm_bindgen]
pub struct WasmAdmissionController {
    inner: AdmissionController,
}

impl Default for WasmAdmissionController {
    fn default() -> Self {
        Self {
            inner: AdmissionController::new(),
        }
    }
}

#[wasm_bindgen]
impl WasmAdmissionController {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            inner: AdmissionController::new(),
        }
    }

    pub fn admit(&self, request_json: &str) -> Result<String, JsValue> {
        let req: AdmissionRequest = serde_json::from_str(request_json)
            .map_err(|e| JsValue::from_str(&format!("bad request JSON: {e}")))?;
        let decision: AdmissionDecision = self.inner.admit(&req);
        serde_json::to_string(&decision).map_err(|e| JsValue::from_str(&format!("serialize: {e}")))
    }
}

#[wasm_bindgen]
pub fn noop_solve(frame_id: u64) -> Result<String, JsValue> {
    let frame = serde_json::json!({
        "format": "invention-lab/solver-frame/1",
        "frameId": frame_id,
        "tSimS": 0.0,
        "live": false,
        "provenance": { "badge": "SIMULATED_PHYSICS_MODEL", "solver": "ep-kernel-wasm noop (WP-1.2)" }
    });
    serde_json::to_string(&frame).map_err(|e| JsValue::from_str(&format!("serialize: {e}")))
}

#[derive(Serialize, Deserialize)]
struct ManifestEntryWire {
    file: String,
    #[serde(rename = "sha256")]
    sha256: String,
    #[serde(rename = "size_bytes")]
    size_bytes: u64,
}

#[derive(Serialize, Deserialize)]
struct ManifestWire {
    files: Vec<ManifestEntryWire>,
}

#[derive(Serialize)]
struct VerifyReport {
    verified: usize,
    total: usize,
    #[serde(rename = "allVerified")]
    all_verified: bool,
    failures: Vec<String>,
}

#[wasm_bindgen]
pub fn verify_reference_library(
    manifest_json: &str,
    file_bytes_json: &str,
) -> Result<String, JsValue> {
    let manifest: ManifestWire = serde_json::from_str(manifest_json)
        .map_err(|e| JsValue::from_str(&format!("bad manifest: {e}")))?;
    let files: std::collections::BTreeMap<String, Vec<u8>> = serde_json::from_str(file_bytes_json)
        .map_err(|e| JsValue::from_str(&format!("bad file bytes: {e}")))?;
    let mut report = VerifyReport {
        verified: 0,
        total: manifest.files.len(),
        all_verified: true,
        failures: vec![],
    };
    for entry in &manifest.files {
        match files.get(&entry.file) {
            Some(bytes) => {
                let n = ep_core::reference::verify_entry(
                    &ep_core::reference::ManifestEntry {
                        file: entry.file.clone(),
                        sha256: entry.sha256.clone(),
                        size_bytes: entry.size_bytes,
                    },
                    bytes,
                );
                match n {
                    Ok(()) => report.verified += 1,
                    Err(e) => {
                        report.all_verified = false;
                        report.failures.push(format!("{e}"));
                    }
                }
            }
            None => {
                report.all_verified = false;
                report.failures.push(format!("{}: missing", entry.file));
            }
        }
    }
    serde_json::to_string(&report).map_err(|e| JsValue::from_str(&format!("serialize: {e}")))
}

fn export_qpu_gdsii_inner(request_json: &str) -> Result<Vec<u8>, String> {
    let req: ep_quantum::qpu_design::QpuPhysicalDesignRequest = serde_json::from_str(request_json)
        .map_err(|e| format!("invalid QpuPhysicalDesignRequest JSON: {e}"))?;
    ep_quantum::qpu_design::export_qpu_gdsii(&req)
}

/// Exports a parametric superconducting QPU physical design directly to a binary GDSII stream
/// (`Uint8Array` in JS) for browser workbench tape-out downloads.
#[wasm_bindgen]
pub fn export_qpu_gdsii(request_json: &str) -> Result<Vec<u8>, JsValue> {
    export_qpu_gdsii_inner(request_json).map_err(|e| JsValue::from_str(&e))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admit_json_refuses_out_of_budget() {
        let c = WasmAdmissionController::new();
        let out = c
            .admit(r#"{ "kind": "quantum_interactive", "nQubits": 9 }"#)
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["admitted"], serde_json::Value::Bool(false));
        assert!(v["reason"].as_str().unwrap().contains("9 qubits > 6"));
    }

    #[test]
    fn dispatch_live_executes_circuit_and_marks_wasm_backend() {
        let req = serde_json::json!({
            "version": ep_kernel::KERNEL_PROTOCOL_VERSION,
            "requestId": "wasm-test-1",
            "workspaceId": "silicon",
            "payload": {
                "kind": "circuitDc",
                "nodes": ["gnd", "vdd", "mid"],
                "elements": [
                    { "kind": "vSource", "a": "vdd", "b": "gnd", "v": 1.8, "label": "V1" },
                    { "kind": "resistor", "a": "vdd", "b": "mid", "r": 1000.0, "label": "R1" },
                    { "kind": "resistor", "a": "mid", "b": "gnd", "r": 1000.0, "label": "R2" }
                ]
            }
        });
        let out = dispatch_live(&req.to_string());
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["admitted"], true);
        assert_eq!(v["backend"], "wasm");
        assert!((v["data"]["nodes"]["mid"].as_f64().unwrap() - 0.9).abs() < 1e-9);
    }

    #[test]
    fn export_qpu_gdsii_emits_valid_gdsii_bytes_and_rejects_bad_input() {
        let req = serde_json::json!({
            "transmon": {
                "id": "Q0",
                "padWUm": 460.0,
                "padHUm": 190.0,
                "padGapUm": 40.0,
                "jjIcNa": 30.0,
                "substrateEr": 11.7
            },
            "resonator": {
                "lengthMm": 4.2,
                "z0Ohm": 50.0,
                "couplingCapFf": 5.5,
                "qExternal": 9000.0
            },
            "couplerCapFf": 4.0,
            "cryo": {
                "driveLines": 16,
                "drivePowerDbmAt300k": -10.0,
                "totalAttenuationDb": 60.0,
                "mixingChamberMk": 15.0,
                "mxcCoolingCapacityUw": 20.0
            }
        });
        let bytes = export_qpu_gdsii_inner(&req.to_string()).expect("export_qpu_gdsii_inner");
        assert!(
            bytes.len() > 1000,
            "unexpectedly small GDSII stream: {}",
            bytes.len()
        );
        // GDSII HEADER record starts with 0x00, 0x06, 0x00, 0x02
        assert_eq!(&bytes[..4], &[0x00, 0x06, 0x00, 0x02]);

        assert!(export_qpu_gdsii_inner("{}").is_err());
    }
}
