//! v10.0 Track 1 + v11.0 Track 5A — Live WASM/Tauri SPICE Dispatcher
//! (`op`, `dcSweep`, `acBode`, `tran`, `noise`, `fft`, `step`).

use super::{LiveRequest, LiveResponse, ProvenanceBadge};
use ep_circuit::{
    compute_bode_meas, compute_tran_meas, parse_spice, resolve_spice_params, run_spice_ac_bode,
    run_spice_dc_sweep, run_spice_fourier, run_spice_noise, run_spice_op, run_spice_step,
    run_spice_tran,
};

pub fn default_spice_mode() -> String {
    "op".to_string()
}
pub fn default_sweep_source() -> String {
    "V1".to_string()
}
pub fn default_probe_node() -> String {
    "out".to_string()
}
pub fn default_sweep_start() -> f64 {
    0.0
}
pub fn default_sweep_stop() -> f64 {
    10.0
}
pub fn default_sweep_points() -> usize {
    41
}
pub fn default_ac_start() -> f64 {
    10.0
}
pub fn default_ac_stop() -> f64 {
    100_000.0
}
pub fn default_t_stop_s() -> f64 {
    5e-3
}
pub fn default_dt_s() -> f64 {
    2.5e-5
}
pub fn default_temp_c() -> f64 {
    27.0
}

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
    t_stop_s: f64,
    dt_s: f64,
    temp_c: f64,
    fundamental_hz: Option<f64>,
    step_param: Option<&str>,
    step_values: &[f64],
    step_analysis: Option<&str>,
) -> LiveResponse {
    if spice_source.trim().is_empty() {
        return LiveResponse::refused(
            req,
            backend,
            "spiceSource is empty".to_string(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }

    match mode {
        "op" => match run_spice_op(spice_source) {
            Ok(node_voltages) => LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-circuit/spice-op",
                None,
                serde_json::json!({
                    "mode": "op",
                    "nodeVoltages": node_voltages,
                }),
            ),
            Err(err) => {
                LiveResponse::refused(req, backend, err, ProvenanceBadge::SimulatedPhysicsModel)
            }
        },
        "dcSweep" => match resolve_spice_params(spice_source, None)
            .and_then(|resolved| parse_spice(&resolved).map_err(|e| e.to_string()))
        {
            Ok(nl) => {
                match run_spice_dc_sweep(&nl, sweep_source, probe_node, start_v, stop_v, points) {
                    Ok(sweep) => LiveResponse::ok(
                        req,
                        backend,
                        ProvenanceBadge::SimulatedPhysicsModel,
                        "ep-circuit/spice-dc-sweep",
                        None,
                        serde_json::json!({
                            "mode": "dcSweep",
                            "sweep": sweep,
                        }),
                    ),
                    Err(err) => LiveResponse::refused(
                        req,
                        backend,
                        err,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    ),
                }
            }
            Err(err) => {
                LiveResponse::refused(req, backend, err, ProvenanceBadge::SimulatedPhysicsModel)
            }
        },
        "acBode" => match run_spice_ac_bode(
            spice_source,
            sweep_source,
            probe_node,
            f_start_hz,
            f_stop_hz,
            points,
        ) {
            Ok(bode) => {
                let meas = compute_bode_meas(&bode);
                LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-circuit/spice-ac-bode-linearized",
                    None,
                    serde_json::json!({
                        "mode": "acBode",
                        "bode": bode,
                        "meas": meas,
                    }),
                )
            }
            Err(err) => {
                LiveResponse::refused(req, backend, err, ProvenanceBadge::SimulatedPhysicsModel)
            }
        },
        "tran" => match run_spice_tran(spice_source, probe_node, t_stop_s, dt_s) {
            Ok(tran) => {
                let meas = compute_tran_meas(&tran);
                LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-circuit/spice-tran-nonlinear",
                    None,
                    serde_json::json!({
                        "mode": "tran",
                        "tran": tran,
                        "meas": meas,
                    }),
                )
            }
            Err(err) => {
                LiveResponse::refused(req, backend, err, ProvenanceBadge::SimulatedPhysicsModel)
            }
        },
        "noise" => match run_spice_noise(
            spice_source,
            sweep_source,
            probe_node,
            f_start_hz,
            f_stop_hz,
            points,
            temp_c,
        ) {
            Ok(noise) => LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-circuit/spice-noise-adjoint",
                None,
                serde_json::json!({
                    "mode": "noise",
                    "noise": noise,
                }),
            ),
            Err(err) => {
                LiveResponse::refused(req, backend, err, ProvenanceBadge::SimulatedPhysicsModel)
            }
        },
        "fft" => match run_spice_fourier(spice_source, probe_node, t_stop_s, dt_s, fundamental_hz) {
            Ok(fourier) => LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-circuit/spice-fourier-thd",
                None,
                serde_json::json!({
                    "mode": "fft",
                    "fourier": fourier,
                }),
            ),
            Err(err) => {
                LiveResponse::refused(req, backend, err, ProvenanceBadge::SimulatedPhysicsModel)
            }
        },
        "step" => {
            let inner = step_analysis.unwrap_or("acBode");
            match run_spice_step(
                spice_source,
                inner,
                step_param,
                step_values,
                sweep_source,
                probe_node,
                start_v,
                stop_v,
                points,
                f_start_hz,
                f_stop_hz,
                t_stop_s,
                dt_s,
            ) {
                Ok(step) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-circuit/spice-step-param",
                    None,
                    serde_json::json!({
                        "mode": "step",
                        "step": step,
                    }),
                ),
                Err(err) => {
                    LiveResponse::refused(req, backend, err, ProvenanceBadge::SimulatedPhysicsModel)
                }
            }
        }
        other => LiveResponse::refused(
            req,
            backend,
            format!("unsupported spiceAnalyze mode '{other}' (expected op|dcSweep|acBode|tran|noise|fft|step)"),
            ProvenanceBadge::SimulatedPhysicsModel,
        ),
    }
}
