//! Live IPC handlers for `ep-quantum::cryo_stack` and `ep-circuit::custom_device`.
//! Shared identically across native Tauri IPC and `ep-kernel-wasm`.

use super::{LiveRequest, LiveResponse, ProvenanceBadge};
use ep_circuit::{CustomDeviceExpr, CUSTOM_DEVICE_PROVENANCE};
use ep_quantum::{
    analyze_cryo_drive_line, evaluate_dispersive_decoherence, CryoDriveLineConfig,
    DispersiveReadoutParams, IqMixerImbalance,
};
use std::collections::BTreeMap;

pub fn default_cryo_config() -> CryoDriveLineConfig {
    CryoDriveLineConfig::standard_60db_transmon()
}
pub fn default_iq_imbalance() -> IqMixerImbalance {
    IqMixerImbalance::ideal()
}

pub fn dispatch_quantum_cryo_stack(
    req: &LiveRequest,
    backend: &str,
    drive_line: &CryoDriveLineConfig,
    iq_imbalance: &IqMixerImbalance,
    readout_params: Option<&DispersiveReadoutParams>,
) -> LiveResponse {
    if !iq_imbalance.gain_mismatch.is_finite()
        || !iq_imbalance.phase_skew_rad.is_finite()
        || !iq_imbalance.dc_offset_i.is_finite()
        || !iq_imbalance.dc_offset_q.is_finite()
    {
        return LiveResponse::refused(
            req,
            backend,
            "non-finite IQ mixer imbalance parameters".to_string(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }

    let drive_report = match analyze_cryo_drive_line(drive_line) {
        Ok(r) => r,
        Err(err) => {
            return LiveResponse::refused(
                req,
                backend,
                err,
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };

    let readout_report = match readout_params {
        Some(rp) => match evaluate_dispersive_decoherence(rp, drive_report.n_photons_mxc) {
            Ok(rr) => Some(rr),
            Err(err) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    err,
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        },
        None => None,
    };

    let iq_irr_db = iq_imbalance.image_rejection_db();
    let (sample_i, sample_q) = iq_imbalance.distort_sample(1.0, 0.0);

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedPhysicsModel,
        "ep-quantum/cryo-stack-v6",
        None,
        serde_json::json!({
            "driveLine": drive_report,
            "iqIrrDb": iq_irr_db,
            "unitISampleDistorted": [sample_i, sample_q],
            "readout": readout_report,
        }),
    )
}

pub fn default_v_min() -> f64 {
    0.0
}
pub fn default_v_max() -> f64 {
    1.0
}
pub fn default_sweep_points() -> usize {
    41
}

#[allow(clippy::too_many_arguments)]
pub fn dispatch_custom_device_sweep(
    req: &LiveRequest,
    backend: &str,
    name: &str,
    equation: &str,
    v_min: f64,
    v_max: f64,
    points: usize,
    state: f64,
    params: &BTreeMap<String, f64>,
) -> LiveResponse {
    if !(2..=2_000).contains(&points) {
        return LiveResponse::refused(
            req,
            backend,
            format!("points={points} outside interactive [2, 2000] budget"),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }
    if !v_min.is_finite() || !v_max.is_finite() || v_max <= v_min || !state.is_finite() {
        return LiveResponse::refused(
            req,
            backend,
            "vMin < vMax and finite sweep/state values are required".to_string(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }

    let dev = match CustomDeviceExpr::compile(name, equation) {
        Ok(d) => d,
        Err(err) => {
            return LiveResponse::refused(
                req,
                backend,
                err,
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };

    let mut voltages_v = Vec::with_capacity(points);
    let mut currents_a = Vec::with_capacity(points);
    let mut conductances_s = Vec::with_capacity(points);
    let mut norton_i_eq_a = Vec::with_capacity(points);

    let step = (v_max - v_min) / ((points - 1) as f64);
    for i in 0..points {
        let v = v_min + step * (i as f64);
        match dev.eval_stamp(v, state, params) {
            Ok(stamp) => {
                voltages_v.push(v);
                currents_a.push(stamp.current_a);
                conductances_s.push(stamp.conductance_s);
                norton_i_eq_a.push(stamp.norton_i_eq_a);
            }
            Err(err) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("custom device eval failed at V={v:.4}: {err}"),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        }
    }

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedPhysicsModel,
        "ep-circuit/forward-mode-ad-v6",
        None,
        serde_json::json!({
            "name": name,
            "equation": equation,
            "deviceProvenance": CUSTOM_DEVICE_PROVENANCE,
            "points": points,
            "voltagesV": voltages_v,
            "currentsA": currents_a,
            "conductancesS": conductances_s,
            "nortonIEqA": norton_i_eq_a,
        }),
    )
}
