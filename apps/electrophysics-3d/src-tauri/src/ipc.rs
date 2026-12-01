//! WP-1.1 / WP-8.1 typed IPC surface backed by the real native `ep-kernel`.

use ep_kernel::{
  dispatch_json, AdmissionController, AdmissionRequest, KERNEL_PROTOCOL_VERSION,
};
use serde::{Deserialize, Serialize};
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
pub fn kernel_solve(request: SolveRequest) -> SolveOutcome {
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
pub fn kernel_dispatch(request_json: String) -> String {
  dispatch_json(&request_json, "native-rust")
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
  });
  let save = matches!(options.kind.as_deref(), Some("save-file"));
  let mut builder = app.dialog().file();
  if let Some(title) = options.title.as_deref() {
    builder = builder.set_title(title);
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
