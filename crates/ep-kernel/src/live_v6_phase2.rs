//! v6.0 Phase 2 live IPC handlers for `ep-mech`, `ep-quantum::cryo_stack`, and `ep-hil`.
//! Shared identically across native Tauri IPC and `ep-kernel-wasm`.

use super::{LiveRequest, LiveResponse, ProvenanceBadge};
use ep_circuit::{CustomDeviceExpr, CUSTOM_DEVICE_PROVENANCE};
use ep_hil::{evaluate_hil_calibration, InstrumentProvenance};
use ep_mech::{simulate_dc_motor, DcMotorParams, HeatsinkEnclosure};
use ep_quantum::{
    analyze_cryo_drive_line, evaluate_dispersive_decoherence, CryoDriveLineConfig,
    DispersiveReadoutParams, IqMixerImbalance,
};
use std::collections::BTreeMap;

pub fn default_motor_params() -> DcMotorParams {
    DcMotorParams::brushed_12v_fan()
}
pub fn default_v_12v() -> f64 {
    12.0
}
pub fn default_dt_1ms() -> f64 {
    1e-3
}
pub fn default_mech_steps() -> usize {
    1_000
}

pub fn default_cryo_config() -> CryoDriveLineConfig {
    CryoDriveLineConfig::standard_60db_transmon()
}
pub fn default_iq_imbalance() -> IqMixerImbalance {
    IqMixerImbalance::ideal()
}

pub fn default_prior_sigma() -> f64 {
    0.20
}
pub fn default_target_tol() -> f64 {
    0.05
}

#[allow(clippy::too_many_arguments)]
pub fn dispatch_mech_simulate(
    req: &LiveRequest,
    backend: &str,
    motor: &DcMotorParams,
    v_supply_v: f64,
    tau_ext_nm: f64,
    dt_s: f64,
    steps: usize,
    rotor_locked: bool,
    enclosure_power_w: Option<f64>,
    airflow_m_per_s: f64,
) -> LiveResponse {
    if !v_supply_v.is_finite()
        || !tau_ext_nm.is_finite()
        || !dt_s.is_finite()
        || !airflow_m_per_s.is_finite()
    {
        return LiveResponse::refused(
            req,
            backend,
            "non-finite electro-mechanical parameters refused fail-closed".to_string(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }

    let motor_report =
        match simulate_dc_motor(motor, v_supply_v, tau_ext_nm, dt_s, steps, rotor_locked) {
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

    let enclosure_report = match enclosure_power_w {
        Some(p_w) => match HeatsinkEnclosure::default().evaluate_steady_state(p_w, airflow_m_per_s)
        {
            Ok(er) => Some(er),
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

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedPhysicsModel,
        "ep-mech/symplectic-midpoint-v6",
        None,
        serde_json::json!({
            "motor": motor_report,
            "enclosure": enclosure_report,
        }),
    )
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

pub fn dispatch_hil_calibrate(
    req: &LiveRequest,
    backend: &str,
    csv_text: &str,
    simulated_values: &[f64],
    provenance: &InstrumentProvenance,
    prior_bias_sigma: f64,
    target_tolerance: f64,
) -> LiveResponse {
    if !prior_bias_sigma.is_finite()
        || prior_bias_sigma <= 0.0
        || !target_tolerance.is_finite()
        || target_tolerance <= 0.0
    {
        return LiveResponse::refused(
            req,
            backend,
            "priorBiasSigma and targetTolerance must be finite and > 0".to_string(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }
    if csv_text.len() > 512 * 1024 {
        return LiveResponse::refused(
            req,
            backend,
            "HIL CSV payload exceeds 512 KiB interactive limit".to_string(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }

    let passport = evaluate_hil_calibration(
        csv_text,
        simulated_values,
        provenance,
        prior_bias_sigma,
        target_tolerance,
    );

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedPhysicsModel,
        "ep-hil/bayesian-quarantine-passport-v6",
        None,
        serde_json::json!({
            "passport": passport,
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
