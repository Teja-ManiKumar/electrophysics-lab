//! WP-1.1 / WP-8.1 typed IPC surface backed by the real native `ep-kernel`.

use ep_kernel::{
  dispatch_json, AdmissionController, AdmissionRequest, KERNEL_PROTOCOL_VERSION,
};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::AppHandle;
use tauri_plugin_dialog::{DialogExt, FilePath};

pub const BUDGET_SOURCE: &str =
  "docs/master-plan/02_SYSTEM_ARCHITECTURE.md §2.3 (ep-core interactive budgets)";
const SHELL_MODE: &str = "ep-kernel-native/1";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PingResponse {
  pong: bool,
  echo: Option<String>,
  ts_unix_ms: u64,
  runtime: &'static str,
}

#[tauri::command]
pub fn ping(echo: Option<String>) -> PingResponse {
  PingResponse {
    pong: true,
    echo,
    ts_unix_ms: SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .map(|d| d.as_millis() as u64)
      .unwrap_or(0),
    runtime: "tauri-desktop",
  }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionInfo {
  app_name: String,
  app_version: String,
  tauri_version: &'static str,
  os: &'static str,
  arch: &'static str,
  family: &'static str,
  webview_runtime: &'static str,
  kernel_attached: bool,
  kernel_protocol: &'static str,
}

#[tauri::command]
pub fn version(app: AppHandle) -> VersionInfo {
  let webview_runtime: &'static str = if cfg!(target_os = "windows") {
    "WebView2 (Evergreen, Edge Chromium)"
  } else if cfg!(target_os = "macos") {
    "WKWebView"
  } else if cfg!(target_os = "linux") {
    "WebKitGTK"
  } else {
    "unknown"
  };
  VersionInfo {
    app_name: app.package_info().name.clone(),
    app_version: app.package_info().version.to_string(),
    tauri_version: tauri::VERSION,
    os: std::env::consts::OS,
    arch: std::env::consts::ARCH,
    family: std::env::consts::FAMILY,
    webview_runtime,
    kernel_attached: true,
    kernel_protocol: KERNEL_PROTOCOL_VERSION,
  }
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionBudgets {
  quantum_max_qubits: usize,
  mna_max_nodes: usize,
  mna_max_voltage_sources: usize,
  thermal_max_cols: usize,
  thermal_max_rows: usize,
  arena_max_bytes: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionStatus {
  admitted: bool,
  mode: &'static str,
  reason: Option<String>,
  budgets: AdmissionBudgets,
  budget_source: &'static str,
}

#[tauri::command]
pub fn admission_status() -> AdmissionStatus {
  let c = AdmissionController::new();
  AdmissionStatus {
    admitted: true,
    mode: SHELL_MODE,
    reason: None,
    budgets: AdmissionBudgets {
      quantum_max_qubits: c.budgets.quantum_interactive_max_qubits,
      mna_max_nodes: c.budgets.mna_max_nodes,
      mna_max_voltage_sources: c.budgets.mna_max_voltage_sources,
      thermal_max_cols: c.budgets.thermal_max_cols,
      thermal_max_rows: c.budgets.thermal_max_rows,
      arena_max_bytes: c.budgets.arena_max_bytes,
    },
    budget_source: BUDGET_SOURCE,
  }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Workload {
  Idle,
  Quantum {
    qubits: usize,
  },
  Mna {
    nodes: usize,
    #[serde(rename = "voltageSources")]
    voltage_sources: usize,
  },
  Thermal {
    cols: usize,
    rows: usize,
  },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SolveRequest {
  workload: Workload,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SolveOutcome {
  admitted: bool,
  reason: Option<String>,
  frame: Option<serde_json::Value>,
}

/// Legacy WP-1.1 `kernel_solve` command — now backed by real `ep-core` admission & `ep-kernel::live`.
#[tauri::command]
pub async fn kernel_solve(request: SolveRequest) -> SolveOutcome {
  tauri::async_runtime::spawn_blocking(move || kernel_solve_blocking(request))
    .await
    .unwrap_or(SolveOutcome {
      admitted: false,
      reason: Some("Native kernel worker task panicked".to_string()),
      frame: None,
    })
}

fn kernel_solve_blocking(request: SolveRequest) -> SolveOutcome {
  let c = AdmissionController::new();
  match request.workload {
    Workload::Idle => {
      let req = serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "ipc-idle",
        "workspaceId": "quantum",
        "payload": { "kind": "idle" }
      });
      let out: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust"))
          .unwrap_or(serde_json::Value::Null);
      SolveOutcome {
        admitted: out["admitted"].as_bool().unwrap_or(false),
        reason: out["reason"].as_str().map(String::from),
        frame: out.get("frame").cloned().filter(|v| !v.is_null()),
      }
    }
    Workload::Quantum { qubits } => {
      let d = c.admit(&AdmissionRequest::QuantumInteractive { n_qubits: qubits });
      if !d.admitted {
        return SolveOutcome {
          admitted: false,
          reason: Some(d.reason),
          frame: None,
        };
      }
      let req = serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "ipc-quantum",
        "workspaceId": "quantum",
        "payload": {
          "kind": "quantumQasm",
          "qasm": "OPENQASM 2.0;\nqreg q[1];\ncreg c[1];\nh q[0];\nmeasure q[0] -> c[0];",
          "seed": 7,
          "readoutFidelity": 0.99
        }
      });
      let out: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust"))
          .unwrap_or(serde_json::Value::Null);
      SolveOutcome {
        admitted: out["admitted"].as_bool().unwrap_or(false),
        reason: out["reason"].as_str().map(String::from),
        frame: out.get("frame").cloned().filter(|v| !v.is_null()),
      }
    }
    Workload::Mna {
      nodes,
      voltage_sources,
    } => {
      let d = c.admit(&AdmissionRequest::Mna {
        nodes,
        voltage_sources,
      });
      if !d.admitted {
        return SolveOutcome {
          admitted: false,
          reason: Some(d.reason),
          frame: None,
        };
      }
      let req = serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "ipc-mna",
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
      let out: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust"))
          .unwrap_or(serde_json::Value::Null);
      SolveOutcome {
        admitted: out["admitted"].as_bool().unwrap_or(false),
        reason: out["reason"].as_str().map(String::from),
        frame: out.get("frame").cloned().filter(|v| !v.is_null()),
      }
    }
    Workload::Thermal { cols, rows } => {
      let req = serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "ipc-thermal",
        "workspaceId": "silicon",
        "payload": {
          "kind": "thermalStep",
          "cols": cols,
          "rows": rows,
          "dtS": 0.01,
          "steps": 2,
          "powerW": 0.25
        }
      });
      let out: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust"))
          .unwrap_or(serde_json::Value::Null);
      SolveOutcome {
        admitted: out["admitted"].as_bool().unwrap_or(false),
        reason: out["reason"].as_str().map(String::from),
        frame: out.get("frame").cloned().filter(|v| !v.is_null()),
      }
    }
  }
}

/// WP-8.1 unified live dispatcher command — identical JSON contract to `ep-kernel-wasm`.
#[tauri::command]
pub async fn kernel_dispatch(request_json: String) -> String {
  tauri::async_runtime::spawn_blocking(move || dispatch_json(&request_json, "native-rust"))
    .await
    .unwrap_or_else(|e| {
      serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "",
        "workspaceId": "",
        "backend": "native-rust",
        "admitted": false,
        "reason": format!("Native kernel worker task panicked: {e}"),
        "referenceVerified": false,
        "provenance": { "badge": "SIMULATED_PHYSICS_MODEL", "solver": "ep-kernel/native-rust (panic)" },
        "frame": null,
        "data": null
      })
      .to_string()
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DialogFilter {
  name: String,
  extensions: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DialogOptions {
  title: Option<String>,
  filters: Option<Vec<DialogFilter>>,
  kind: Option<String>,
  default_file_name: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDialogResult {
  accepted: bool,
  path: Option<String>,
  cancelled: bool,
  reason: Option<String>,
}

#[tauri::command]
pub async fn native_file_dialog(
  app: AppHandle,
  options: Option<DialogOptions>,
) -> FileDialogResult {
  let options = options.unwrap_or(DialogOptions {
    title: None,
    filters: None,
    kind: None,
    default_file_name: None,
  });
  let save = matches!(options.kind.as_deref(), Some("save-file"));
  let mut builder = app.dialog().file();
  if let Some(title) = options.title.as_deref() {
    builder = builder.set_title(title);
  }
  if let Some(file_name) = options.default_file_name.as_deref() {
    if !file_name.trim().is_empty() {
      builder = builder.set_file_name(file_name);
    }
  }
  if let Some(filters) = options.filters.as_deref() {
    for filter in filters {
      let exts: Vec<&str> = filter.extensions.iter().map(|e| e.as_str()).collect();
      builder = builder.add_filter(&filter.name, &exts);
    }
  }
  let picked: Option<FilePath> = if save {
    builder.blocking_save_file()
  } else {
    builder.blocking_pick_file()
  };
  match picked {
    Some(path) => FileDialogResult {
      accepted: true,
      path: Some(path.to_string()),
      cancelled: false,
      reason: None,
    },
    None => FileDialogResult {
      accepted: false,
      path: None,
      cancelled: true,
      reason: None,
    },
  }
}


const MAX_PROJECT_BYTES: usize = 32 * 1024 * 1024;
static TMP_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

fn validate_eplab_path(raw: &str) -> Result<PathBuf, String> {
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return Err("Project file path must not be empty".to_string());
  }
  let path = PathBuf::from(trimmed);
  let ext_ok = path
    .extension()
    .and_then(|e| e.to_str())
    .map(|e| e.eq_ignore_ascii_case("eplab"))
    .unwrap_or(false);
  if !ext_ok {
    return Err("Refused: native project I/O only permits .eplab files".to_string());
  }
  Ok(path)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFileWriteResult {
  pub ok: bool,
  pub path: Option<String>,
  pub bytes: usize,
  pub reason: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFileReadResult {
  pub ok: bool,
  pub name: String,
  pub text: String,
  pub bytes: usize,
  pub reason: Option<String>,
}

fn write_project_file_blocking(path_str: &str, contents: &str) -> ProjectFileWriteResult {
  let target = match validate_eplab_path(path_str) {
    Ok(p) => p,
    Err(reason) => {
      return ProjectFileWriteResult {
        ok: false,
        path: None,
        bytes: 0,
        reason: Some(reason),
      };
    }
  };
  let byte_len = contents.len();
  if byte_len == 0 || byte_len > MAX_PROJECT_BYTES {
    return ProjectFileWriteResult {
      ok: false,
      path: Some(target.to_string_lossy().into_owned()),
      bytes: byte_len,
      reason: Some(format!(
        "Refused: project payload size ({byte_len} bytes) outside allowed 1..={MAX_PROJECT_BYTES} byte envelope"
      )),
    };
  }
  let parent = target.parent().unwrap_or_else(|| Path::new("."));
  if !parent.exists() {
    if let Err(err) = fs::create_dir_all(parent) {
      return ProjectFileWriteResult {
        ok: false,
        path: Some(target.to_string_lossy().into_owned()),
        bytes: 0,
        reason: Some(format!("Failed to create destination directory: {err}")),
      };
    }
  }
  let seq = TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
  let pid = std::process::id();
  let file_stem = target
    .file_name()
    .and_then(|n| n.to_str())
    .unwrap_or("project.eplab");
  let tmp_path = parent.join(format!(".{file_stem}.tmp.{pid}.{seq}"));

  let write_res = (|| -> std::io::Result<()> {
    let mut f = File::create(&tmp_path)?;
    f.write_all(contents.as_bytes())?;
    f.sync_all()?;
    Ok(())
  })();

  if let Err(err) = write_res {
    let _ = fs::remove_file(&tmp_path);
    return ProjectFileWriteResult {
      ok: false,
      path: Some(target.to_string_lossy().into_owned()),
      bytes: 0,
      reason: Some(format!("Failed writing staging file: {err}")),
    };
  }

  if let Err(err) = fs::rename(&tmp_path, &target) {
    let _ = fs::remove_file(&tmp_path);
    return ProjectFileWriteResult {
      ok: false,
      path: Some(target.to_string_lossy().into_owned()),
      bytes: 0,
      reason: Some(format!("Atomic replace failed: {err}")),
    };
  }

  ProjectFileWriteResult {
    ok: true,
    path: Some(target.to_string_lossy().into_owned()),
    bytes: byte_len,
    reason: None,
  }
}

fn read_project_file_blocking(path_str: &str) -> ProjectFileReadResult {
  let target = match validate_eplab_path(path_str) {
    Ok(p) => p,
    Err(reason) => {
      return ProjectFileReadResult {
        ok: false,
        name: String::new(),
        text: String::new(),
        bytes: 0,
        reason: Some(reason),
      };
    }
  };
  let meta = match fs::metadata(&target) {
    Ok(m) => m,
    Err(err) => {
      return ProjectFileReadResult {
        ok: false,
        name: String::new(),
        text: String::new(),
        bytes: 0,
        reason: Some(format!("Unable to stat project file: {err}")),
      };
    }
  };
  if meta.len() as usize > MAX_PROJECT_BYTES {
    return ProjectFileReadResult {
      ok: false,
      name: String::new(),
      text: String::new(),
      bytes: meta.len() as usize,
      reason: Some(format!(
        "Refused: project file exceeds {MAX_PROJECT_BYTES} byte safety ceiling"
      )),
    };
  }
  match fs::read_to_string(&target) {
    Ok(text) => {
      let bytes = text.len();
      let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("project.eplab")
        .to_string();
      ProjectFileReadResult {
        ok: true,
        name,
        text,
        bytes,
        reason: None,
      }
    }
    Err(err) => ProjectFileReadResult {
      ok: false,
      name: String::new(),
      text: String::new(),
      bytes: 0,
      reason: Some(format!("Failed reading UTF-8 project file: {err}")),
    },
  }
}

#[tauri::command]
pub async fn write_project_file(path: String, contents: String) -> ProjectFileWriteResult {
  tauri::async_runtime::spawn_blocking(move || write_project_file_blocking(&path, &contents))
    .await
    .unwrap_or(ProjectFileWriteResult {
      ok: false,
      path: None,
      bytes: 0,
      reason: Some("Project write task panicked".to_string()),
    })
}

#[tauri::command]
pub async fn read_project_file(path: String) -> ProjectFileReadResult {
  tauri::async_runtime::spawn_blocking(move || read_project_file_blocking(&path))
    .await
    .unwrap_or(ProjectFileReadResult {
      ok: false,
      name: String::new(),
      text: String::new(),
      bytes: 0,
      reason: Some("Project read task panicked".to_string()),
    })
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArduinoCompileResult {
  pub ok: bool,
  pub toolchain: String,
  pub intel_hex: Option<String>,
  pub reason: Option<String>,
  pub diagnostics: Vec<String>,
}

pub fn compile_arduino_sketch_blocking(source: &str) -> ArduinoCompileResult {
  if source.trim().is_empty() {
    return ArduinoCompileResult {
      ok: false,
      toolchain: "none".to_string(),
      intel_hex: None,
      reason: Some("Sketch source is empty".to_string()),
      diagnostics: vec!["Sketch source is empty".to_string()],
    };
  }

  // Probe local arduino-cli on PATH for full C++ AVR compilation
  let cli_probe = std::process::Command::new("arduino-cli").arg("version").output();
  if let Ok(ver) = cli_probe {
    if ver.status.success() {
      let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
      let work_dir = std::env::temp_dir().join(format!("ep_sketch_{stamp}"));
      let build_dir = work_dir.join("build");
      let sketch_name = format!("ep_sketch_{stamp}");
      let sketch_file = work_dir.join(format!("{sketch_name}.ino"));
      if std::fs::create_dir_all(&build_dir).is_ok() && std::fs::write(&sketch_file, source).is_ok() {
        let out = std::process::Command::new("arduino-cli")
          .args(["compile", "--fqbn", "arduino:avr:uno", "--output-dir"])
          .arg(&build_dir)
          .arg(&work_dir)
          .output();
        let hex_path = build_dir.join(format!("{sketch_name}.ino.hex"));
        let res = match out {
          Ok(o) if o.status.success() => match std::fs::read_to_string(&hex_path) {
            Ok(hex) => ArduinoCompileResult {
              ok: true,
              toolchain: "arduino-cli".to_string(),
              intel_hex: Some(hex),
              reason: None,
              diagnostics: Vec::new(),
            },
            Err(e) => ArduinoCompileResult {
              ok: false,
              toolchain: "arduino-cli".to_string(),
              intel_hex: None,
              reason: Some(format!("Failed reading compiled .hex: {e}")),
              diagnostics: vec![format!("{e}")],
            },
          },
          Ok(o) => {
            let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
            ArduinoCompileResult {
              ok: false,
              toolchain: "arduino-cli".to_string(),
              intel_hex: None,
              reason: Some("arduino-cli compilation failed".to_string()),
              diagnostics: if stderr.is_empty() { vec!["Compilation failed".to_string()] } else { vec![stderr] },
            }
          }
          Err(e) => ArduinoCompileResult {
            ok: false,
            toolchain: "none".to_string(),
            intel_hex: None,
            reason: Some(format!("Failed invoking arduino-cli: {e}")),
            diagnostics: vec![format!("{e}")],
          },
        };
        let _ = std::fs::remove_dir_all(&work_dir);
        return res;
      }
    }
  }

  ArduinoCompileResult {
    ok: false,
    toolchain: "none".to_string(),
    intel_hex: None,
    reason: Some("arduino-cli not found on PATH; use built-in AVR compiler".to_string()),
    diagnostics: Vec::new(),
  }
}

#[tauri::command]
pub async fn compile_arduino_sketch(source: String) -> ArduinoCompileResult {
  tauri::async_runtime::spawn_blocking(move || compile_arduino_sketch_blocking(&source))
    .await
    .unwrap_or_else(|e| ArduinoCompileResult {
      ok: false,
      toolchain: "none".to_string(),
      intel_hex: None,
      reason: Some(format!("Compiler worker failed: {e}")),
      diagnostics: vec![format!("{e}")],
    })
}
#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn atomic_eplab_write_read_overwrite_and_extension_guard() {
    let dir = std::env::temp_dir().join(format!("ep_ipc_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let bad = dir.join("not_allowed.txt");
    let refused_w = write_project_file_blocking(bad.to_str().unwrap(), "{}");
    assert!(!refused_w.ok);
    assert!(refused_w.reason.unwrap().contains(".eplab"));
    assert!(!bad.exists());

    let proj = dir.join("bench.eplab");
    let w1 = write_project_file_blocking(proj.to_str().unwrap(), "{\"rev\":1}");
    assert!(w1.ok);
    let r1 = read_project_file_blocking(proj.to_str().unwrap());
    assert!(r1.ok);
    assert_eq!(r1.name, "bench.eplab");
    assert_eq!(r1.text, "{\"rev\":1}");

    // Overwrite atomically
    let w2 = write_project_file_blocking(proj.to_str().unwrap(), "{\"rev\":2}");
    assert!(w2.ok);
    let r2 = read_project_file_blocking(proj.to_str().unwrap());
    assert!(r2.ok);
    assert_eq!(r2.text, "{\"rev\":2}");

    let _ = fs::remove_dir_all(&dir);
  }

  #[test]
  fn native_rust_dispatch_covers_wp83_chip_commands_and_refusals() {
    let gpu_ok: serde_json::Value = serde_json::from_str(&dispatch_json(
      &serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "t-gpu-ok",
        "workspaceId": "soc",
        "payload": { "kind": "chipGpu", "lanes": 64, "warpWidth": 32, "seed": 7, "divergentMod": 2 }
      })
      .to_string(),
      "native-rust",
    ))
    .unwrap();
    assert_eq!(gpu_ok["admitted"], true);
    assert_eq!(gpu_ok["backend"], "native-rust");

    let gpu_bad: serde_json::Value = serde_json::from_str(&dispatch_json(
      &serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "t-gpu-bad",
        "workspaceId": "soc",
        "payload": { "kind": "chipGpu", "lanes": 0, "warpWidth": 32 }
      })
      .to_string(),
      "native-rust",
    ))
    .unwrap();
    assert_eq!(gpu_bad["admitted"], false);

    let tpu_ok: serde_json::Value = serde_json::from_str(&dispatch_json(
      &serde_json::json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "t-tpu-ok",
        "workspaceId": "soc",
        "payload": { "kind": "chipTpu", "mode": "q4", "m": 4, "n": 4, "k": 4, "gridP": 8 }
      })
      .to_string(),
      "native-rust",
    ))
    .unwrap();
    assert_eq!(tpu_ok["admitted"], true);
    assert_eq!(tpu_ok["backend"], "native-rust");
  }

  #[test]
  fn compile_arduino_sketch_refuses_empty_source_fail_closed() {
    let res = compile_arduino_sketch_blocking("   ");
    assert!(!res.ok);
    assert!(res.intel_hex.is_none());
  }
}