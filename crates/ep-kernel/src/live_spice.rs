//! v9.0 Track 3 — Live WASM/Tauri SPICE Operating Point, DC Sweep & AC Bode Dispatcher.

use super::{LiveRequest, LiveResponse, ProvenanceBadge};
use ep_circuit::{export_spice, parse_spice, run_spice_ac_bode, run_spice_dc_sweep, run_spice_op};

pub fn default_spice_mode() -> String { "op".to_string() }
pub fn default_sweep_source() -> String { "V1".to_string() }
pub fn default_probe_node() -> String { "out".to_string() }
pub fn default_sweep_start() -> f64 { 0.0 }
pub fn default_sweep_stop() -> f64 { 5.0 }
pub fn default_sweep_points() -> usize { 41 }
pub fn default_ac_start() -> f64 { 10.0 }
pub fn default_ac_stop() -> f64 { 1_000_000.0 }

#[allow(clippy::too_many_arguments)]
pub fn dispatch_spice_analyze(
    req: &LiveRequest,
    backend: &str,
    mode: &str,
    spice_source: &str,
    sweep_source: &str,
    probe_node: &str,
    start_v: f64,
    stop_v: f64,
    points: usize,
    f_start_hz: f64,
    f_stop_hz: f64,
) -> LiveResponse {
    match mode {
        "op" => match run_spice_op(spice_source) {
            Ok((node_voltages, nl)) => {
                let exported = export_spice(&nl, "EP-Circuit-Export");
                LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-circuit/spice-mna-v9",
                    None,
                    serde_json::json!({
                        "mode": "op",
                        "nodeVoltages": node_voltages,
                        "elementCount": nl.elements.len(),
                        "exportedSpice": exported,
                    }),
                )
            }
            Err(err) => LiveResponse::refused(req, backend, err, ProvenanceBadge::SimulatedPhysicsModel),
        },
        "dcSweep" => {
            let nl = match parse_spice(spice_source) {
                Ok(n) => n,
                Err(e) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("Line {}: {}", e.line, e.message),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            match run_spice_dc_sweep(&nl, sweep_source, probe_node, start_v, stop_v, points) {
                Ok(report) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-circuit/spice-dc-sweep-v9",
                    None,
                    serde_json::json!({
                        "mode": "dcSweep",
                        "sweep": report,
                    }),
                ),
                Err(err) => LiveResponse::refused(req, backend, err, ProvenanceBadge::SimulatedPhysicsModel),
            }
        }
        "acBode" => match run_spice_ac_bode(spice_source, sweep_source, probe_node, f_start_hz, f_stop_hz, points) {
            Ok(report) => LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-circuit/spice-ac-bode-v9",
                None,
                serde_json::json!({
                    "mode": "acBode",
                    "bode": report,
                }),
            ),
            Err(err) => LiveResponse::refused(req, backend, err, ProvenanceBadge::SimulatedPhysicsModel),
        },
        other => LiveResponse::refused(
            req,
            backend,
            format!("unsupported spiceAnalyze mode '{other}' (expected op|dcSweep|acBode)"),
            ProvenanceBadge::SimulatedPhysicsModel,
        ),
    }
}