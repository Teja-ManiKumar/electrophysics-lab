//! `ep-thermal` — implicit-stable Fourier heat PDE kernel (WP-2.3).
//!
//! Replaces the M5-era explicit FTCS solver (whose `Δt ≤ dx²/(4α)` bound
//! caused blowups at coarse timesteps) with unconditionally stable implicit
//! schemes per `docs/master-plan/03_PHYSICS_MATH_FUNDAMENTALS.md` §1.4:
//!
//! `ρ·c_p·∂T/∂t = ∇·(k∇T) + J²ρ_elec(T) − h·(T − T_amb)`
//!
//! - **Backward Euler**: `(I + Δt·A)·T_new = T_old + Δt·f` solved by cached
//!   banded LU triangular factorization (A in positive-decay form; see
//!   `pde`). Any grid shape admitted by ep-core.
//! - **Crank–Nicolson**: Douglas–Gunn ADI — per-direction tridiagonal
//!   (Thomas) triangular solves, second-order in time, for ≤ 64² grids per
//!   the spec's "cheap tridiagonal" guidance.
//!
//! Both schemes are unconditionally stable (no NaN after 200+ steps at any
//! Δt) and, with insulated edges and `h = 0`, conserve ΣT exactly (Kraus-like
//! conservative flux discretization — residual < 1e-9 asserted).
//!
//! Material constants and failure thresholds are embedded byte-exactly from
//! `data/reference-library/02_semiconductor_pdk_silicon.json` and
//! `06_failure_physics_thresholds.json`, SHA-256-verified through ep-core
//! (`verify_entry`) — nothing invented. Temperature-dependent Cu resistivity
//! `ρ(T) = ρ₀·(1 + α(T − T₀))`, Planck blackbody RGB stops (300–2500 K),
//! failure-threshold detectors (SKY130 `Vgs > 1.95 V` oxide arc, FR-4
//! `260 °C` delamination, Cu `1085 °C` melt, Si `200 °C` runaway, cryo quench
//! `Q_load > 12 mW`), and the forensic ring buffer + autopsy payload builder
//! (`invention-lab/forensic-autopsy/1`) complete the Layer-1 kernel surface.
//!
//! No unsafe; no I/O; wasm32-compatible.

#![forbid(unsafe_code)]

pub mod aging;
pub mod blackbody;
pub mod cryo;
pub mod fem_3d;
pub mod forensics;
pub mod pde;
pub mod reference;
pub mod thresholds;

use ep_core::admission::AdmissionController;
use std::sync::OnceLock;

static ADMISSION: OnceLock<AdmissionController> = OnceLock::new();

/// Process-wide admission controller with the default WP-1.2 budgets
/// (ep-circuit convention).
pub fn admission() -> &'static AdmissionController {
    ADMISSION.get_or_init(AdmissionController::new)
}

pub use aging::{
    arrhenius_acceleration_factor, black_em_mttf_hours, bti_recovery_factor,
    evaluate_bti_mission_profile, evaluate_em_mission_profile, evaluate_eol_circuit_impact,
    evaluate_hci_mission_profile, evaluate_silicon_interconnect_reliability,
    evaluate_tddb_weibull_mission, simulate_progressive_aging, tddb_mttf_hours, AgingComponentSpec,
    AgingMechanism, BtiFlavor, BtiWearoutModel, EmInterconnectModel, EmMissionResult,
    EolCircuitImpact, EolCircuitSensitivity, FaultCascadeEvent, FaultCoupling, FaultEdgeSpec,
    HciWearoutModel, MissionProfileSegment, MissionReliabilityAssessment, ProgressiveAgingReport,
    ProgressiveAgingRequest, TddbWeibullModel, TddbWeibullResult,
};
pub use blackbody::{blackbody_rgb, BlackbodyRamp};
pub use cryo::{
    solve_multistage_cryo_balance, CoaxLinkSpec, CoaxMaterial, CryoStageId, MultiStageCryoConfig,
    MultiStageCryoReport, MultiStagePlateConfig, MultiStagePlateReport,
};
pub use fem_3d::{
    BoxFace, ThermalFaceBc, ThermalFem3D, ThermalFemResult, ThermalMaterial3D, VolumetricJouleHeat,
};
pub use forensics::{
    build_autopsy, ForensicMeta, ForensicReport, ForensicRingBuffer, SampleRecord,
};
pub use pde::{
    admit_grid_2d, admit_grid_3d, BoundaryMode, Scheme, ThermalGrid2D, ThermalGrid3D,
    MAX_THERMAL_CELLS,
};
pub use reference::{
    verified_materials, verified_thresholds, verified_thresholds_and_ramp, CopperElectro,
    MaterialProps, MaterialSet, ThresholdTable,
};
pub use thresholds::{evaluate_thresholds, Severity, Snapshot, ThresholdEvent};

/// WP-9.3 — Independent multi-domain thermal & cryogenic failure flag evaluator.
/// Unlike the Layer-1 VFX else-if chain in `thresholds::evaluate_thresholds`,
/// this checks every sealed limit (Cu fusing >= 1085 C, FR-4 delamination >= 260 C,
/// Si runaway >= 200 C, Cryo quench > 12 mW) independently so the multi-domain
/// yield aggregator attributes every active thermal/cryo root cause.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_multidomain_thermal_flags(
    trace_temp_c: Option<f64>,
    trace_component: &str,
    pcb_temp_c: Option<f64>,
    pcb_component: &str,
    junction_temp_c: Option<f64>,
    junction_component: &str,
    cryo_load_w: Option<f64>,
    cryo_component: &str,
    corner: &str,
) -> Result<Vec<ep_core::TrialFailureFlag>, String> {
    let t = verified_thresholds().map_err(|e| format!("thermal threshold vault error: {e}"))?;
    let mut flags = Vec::new();
    if let Some(temp) = trace_temp_c {
        if temp >= t.cu_melting_c {
            flags.push(ep_core::TrialFailureFlag {
                domain: ep_core::FailureDomain::CopperFusing,
                component_id: trace_component.to_string(),
                node_id: "trace_cu".to_string(),
                corner: corner.to_string(),
                margin_shortfall: temp - t.cu_melting_c,
                unit: "C".to_string(),
            });
        }
    }
    if let Some(temp) = pcb_temp_c {
        if temp >= t.fr4_delamination_c {
            flags.push(ep_core::TrialFailureFlag {
                domain: ep_core::FailureDomain::Fr4Delamination,
                component_id: pcb_component.to_string(),
                node_id: "pcb_fr4".to_string(),
                corner: corner.to_string(),
                margin_shortfall: temp - t.fr4_delamination_c,
                unit: "C".to_string(),
            });
        }
    }
    if let Some(temp) = junction_temp_c {
        if temp >= t.si_thermal_runaway_c {
            flags.push(ep_core::TrialFailureFlag {
                domain: ep_core::FailureDomain::SiliconThermalRunaway,
                component_id: junction_component.to_string(),
                node_id: "si_junction".to_string(),
                corner: corner.to_string(),
                margin_shortfall: temp - t.si_thermal_runaway_c,
                unit: "C".to_string(),
            });
        }
    }
    if let Some(load_w) = cryo_load_w {
        if load_w > t.cryo_quench_15mk_w {
            flags.push(ep_core::TrialFailureFlag {
                domain: ep_core::FailureDomain::CryoQuench,
                component_id: cryo_component.to_string(),
                node_id: "mx_15mk".to_string(),
                corner: corner.to_string(),
                margin_shortfall: (load_w - t.cryo_quench_15mk_w) * 1e3,
                unit: "mW".to_string(),
            });
        }
    }
    Ok(flags)
}
