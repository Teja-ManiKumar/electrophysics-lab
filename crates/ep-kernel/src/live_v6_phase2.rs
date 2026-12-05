//! v6.0 Phase 2 live IPC handlers for `ep-mech`, `ep-quantum::cryo_stack`, and `ep-hil`.
//! Shared identically across native Tauri IPC and `ep-kernel-wasm`.

use super::{LiveRequest, LiveResponse, ProvenanceBadge};
use ep_hil::{evaluate_hil_calibration, InstrumentProvenance};
use ep_mech::{simulate_dc_motor, DcMotorParams, HeatsinkEnclosure};
use ep_quantum::{
    analyze_cryo_drive_line, evaluate_dispersive_decoherence, CryoDriveLineConfig,
    DispersiveReadoutParams, IqMixerImbalance,
};

pub fn default_motor_params() -> DcMotorParams {
    DcMotorParams::brushed_12v_fan()
}
pub fn default_v_12v() -> f64 { 12.0 }
pub fn default_dt_1ms() -> f64 { 1e-3 }
pub fn default_mech_steps() -> usize { 1_000 }

pub fn default_cryo_config() -> CryoDriveLineConfig {
    CryoDriveLineConfig::standard_60db_transmon()
}
pub fn default_iq_imbalance() -> IqMixerImbalance {
    IqMixerImbalance::ideal()
}

pub fn default_prior_sigma() -> f64 { 0.20 }
pub fn default_target_tol() -> f64 { 0.05 }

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
    if !v_supply_v.is_finite() || !tau_ext_nm.is_finite() || !dt_s.is_finite() || !airflow_m_per_s.is_finite() {
        return LiveResponse::refused(
            req,
            backend,
            "non-finite electro-mechanical parameters refused fail-closed".to_string(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }

    let motor_report = match simulate_dc_motor(motor, v_supply_v, tau_ext_nm, dt_s, steps, rotor_locked) {
        Ok(r) => r,
        Err(err) => {
            return LiveResponse::refused(req, backend, err, ProvenanceBadge::SimulatedPhysicsModel);
        }
    };

    let enclosure_report = match enclosure_power_w {
        Some(p_w) => match HeatsinkEnclosure::default().evaluate_steady_state(p_w, airflow_m_per_s) {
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
            return LiveResponse::refused(req, backend, err, ProvenanceBadge::SimulatedPhysicsModel);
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