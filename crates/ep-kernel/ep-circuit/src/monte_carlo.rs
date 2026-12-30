//! WP-9.2 — Standalone parallel Monte Carlo yield engine.
//!
//! Runs bounded, seeded Latin-Hypercube + Gaussian variation sweeps (N >= 1,000)
//! across sealed WP-9.1 multi-corner BSIM models (TT/SS/FF, -40..125 C),
//! device mismatch, supply ripple, and passive R/C tolerances strictly offline
//! inside the Rust kernel.
//!
//! Bit-identical parity between native parallel worker pools (`std::thread::scope`)
//! and single-threaded / chunked WASM execution is guaranteed by indexing every
//! trial's Latin-Hypercube stratum and per-trial jitter solely from
//! `(seed, total_trials, trial_index)` and reducing results in canonical trial order.

use crate::bsim::{
    self, BsimModelId, DeterministicSampler, DevicePerturbation, OperatingCondition,
    PassiveToleranceClass, ProcessCorner, SupplyRippleClass,
};
use ep_core::admission::{AdmissionController, AdmissionDecision, AdmissionRequest};
use ep_core::reference::sha256_hex;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

/// Estimated per-trial arena footprint (bytes) used for pre-allocation admission.
pub const BYTES_PER_TRIAL_ESTIMATE: u64 = 256;

/// Characterized PDK family for a Monte Carlo sweep (ASAP7 fails closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MonteCarloDeviceFamily {
    Sky130a,
    FreePdk45,
    Asap7,
}

impl MonteCarloDeviceFamily {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "sky130a" | "sky130" => Ok(Self::Sky130a),
            "freepdk45" | "fp45" => Ok(Self::FreePdk45),
            "asap7" => Ok(Self::Asap7),
            other => Err(format!(
                "INSUFFICIENT_MODEL_DATA: unsupported Monte Carlo device family '{other}'"
            )),
        }
    }

    pub fn pdk_name(&self) -> &'static str {
        match self {
            Self::Sky130a => "SKY130A",
            Self::FreePdk45 => "FreePDK45",
            Self::Asap7 => "ASAP7",
        }
    }

    fn models(&self) -> (BsimModelId, BsimModelId) {
        match self {
            Self::Sky130a => (BsimModelId::Sky130aNfet01v8, BsimModelId::Sky130aPfet01v8),
            Self::FreePdk45 => (BsimModelId::FreePdk45Nfet, BsimModelId::FreePdk45Pfet),
            Self::Asap7 => (BsimModelId::Asap7NfetRvt, BsimModelId::Asap7PfetRvt),
        }
    }
}

/// Process-corner sampling mode across Monte Carlo trials.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CornerSweepMode {
    /// Stratified across SS, TT, and FF process corners.
    AllCorners,
    /// Locked to one sealed corner (variation comes from mismatch/T/VDD/passives).
    Fixed(ProcessCorner),
}

impl CornerSweepMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_uppercase().as_str() {
            "ALL" | "ALL_CORNERS" | "MULTICORNER" => Ok(Self::AllCorners),
            "TT" => Ok(Self::Fixed(ProcessCorner::Tt)),
            "SS" => Ok(Self::Fixed(ProcessCorner::Ss)),
            "FF" => Ok(Self::Fixed(ProcessCorner::Ff)),
            other => Err(format!(
                "INSUFFICIENT_MODEL_DATA: unsupported corner mode '{other}' (expected ALL, TT, SS, or FF)"
            )),
        }
    }
}

/// Complete configuration for one bounded, deterministic Monte Carlo sweep.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonteCarloConfig {
    pub device_family: MonteCarloDeviceFamily,
    pub trials: usize,
    pub seed: u64,
    pub corner_mode: CornerSweepMode,
    pub nominal_temp_c: f64,
    pub temp_sigma_c: f64,
    pub nominal_vdd_v: f64,
    pub supply_ripple: Option<SupplyRippleClass>,
    pub resistor_tol: Option<PassiveToleranceClass>,
    pub capacitor_tol: Option<PassiveToleranceClass>,
    pub include_mismatch: bool,
    pub load_r_ohm: f64,
    pub load_c_ff: f64,
    pub clock_mhz: f64,
    pub max_delay_ps: f64,
    pub max_power_uw: f64,
    pub w_nmos_um: f64,
    pub w_pmos_um: f64,
    pub l_um: f64,
    pub nodes: usize,
    pub voltage_sources: usize,
    /// Optional worker cap (None = auto native threads; Some(1) = single-threaded parity).
    pub max_workers: Option<usize>,
    /// Optional explicit arena byte override for admission tests.
    pub arena_bytes_override: Option<u64>,
}

impl Default for MonteCarloConfig {
    fn default() -> Self {
        Self {
            device_family: MonteCarloDeviceFamily::Sky130a,
            trials: 1_000,
            seed: 2026,
            corner_mode: CornerSweepMode::AllCorners,
            nominal_temp_c: 30.0,
            temp_sigma_c: 15.0,
            nominal_vdd_v: 1.8,
            supply_ripple: Some(SupplyRippleClass::Pct5),
            resistor_tol: Some(PassiveToleranceClass::Pct5),
            capacitor_tol: Some(PassiveToleranceClass::Pct5),
            include_mismatch: true,
            load_r_ohm: 100_000.0,
            load_c_ff: 25.0,
            clock_mhz: 100.0,
            max_delay_ps: 95.0,
            max_power_uw: 500.0,
            w_nmos_um: 1.26,
            w_pmos_um: 2.52,
            l_um: 0.15,
            nodes: 4,
            voltage_sources: 2,
            max_workers: None,
            arena_bytes_override: None,
        }
    }
}

/// Outcome of a single Monte Carlo trial.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TrialOutcome {
    pub index: usize,
    pub corner: ProcessCorner,
    pub temp_c: f64,
    pub vdd_v: f64,
    pub delay_ps: f64,
    pub power_uw: f64,
    pub id_nmos_ua: f64,
    pub id_pmos_ua: f64,
    pub passed: bool,
    pub soa_failed: bool,
    pub delay_failed: bool,
    pub power_failed: bool,
    pub envelope_failed: bool,
}

/// Summary distribution quantiles for a metric (delay or power).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MetricSummary {
    pub min: f64,
    pub p05: f64,
    pub p50: f64,
    pub p95: f64,
    pub max: f64,
    pub mean: f64,
    pub std_dev: f64,
}

/// One pass/fail histogram bin over propagation delay.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HistogramBin {
    pub lo: f64,
    pub hi: f64,
    pub pass_count: usize,
    pub fail_count: usize,
}

/// Failure breakdown counts (trials may trigger multiple flags; `failed` counts unique failing trials).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FailureBreakdown {
    pub soa_overstress: usize,
    pub delay_violation: usize,
    pub power_violation: usize,
    pub envelope_violation: usize,
}

/// Result of a completed, chunked, or cleanly cancelled Monte Carlo sweep.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonteCarloResult {
    pub pdk: String,
    pub seed: u64,
    pub total_trials: usize,
    pub start_trial: usize,
    pub end_trial: usize,
    pub completed_trials: usize,
    pub cancelled: bool,
    pub workers_used: usize,
    pub passed: usize,
    pub failed: usize,
    pub survival_rate: f64,
    pub failures: FailureBreakdown,
    pub delay_ps: MetricSummary,
    pub power_uw: MetricSummary,
    pub delay_histogram: Vec<HistogramBin>,
    pub citation: String,
    pub digest_sha256: String,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub trials: Vec<TrialOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MonteCarloError {
    Refused(AdmissionDecision),
    InvalidConfig(String),
    NonFiniteSample(String),
}

impl std::fmt::Display for MonteCarloError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(d) => write!(f, "admission refused: {}", d.reason),
            Self::InvalidConfig(m) => write!(f, "{m}"),
            Self::NonFiniteSample(m) => write!(f, "non-finite sample: {m}"),
        }
    }
}

/// Acklam's rational approximation to the inverse standard normal CDF Phi^-1(p)
/// (max relative error < 1.15e-9 across (0, 1); pure f64, bit-identical native & WASM).
pub fn inv_normal_cdf(p: f64) -> f64 {
    let p = p.clamp(1e-12, 1.0 - 1e-12);
    const A: [f64; 6] = [
        -3.969683028665376e+01,
        2.209460984245205e+02,
        -2.759285104469687e+02,
        1.383_577_518_672_69e2,
        -3.066479806614716e+01,
        2.506628277459239e+00,
    ];
    const B: [f64; 5] = [
        -5.447609879822406e+01,
        1.615858368580409e+02,
        -1.556989798598866e+02,
        6.680131188771972e+01,
        -1.328068155288572e+01,
    ];
    const C: [f64; 6] = [
        -7.784894002430293e-03,
        -3.223964580411365e-01,
        -2.400758277161838e+00,
        -2.549732539343734e+00,
        4.374664141464968e+00,
        2.938163982698783e+00,
    ];
    const D: [f64; 4] = [
        7.784695709041462e-03,
        3.224671290700398e-01,
        2.445134137142996e+00,
        3.754408661907416e+00,
    ];
    const P_LOW: f64 = 0.02425;
    const P_HIGH: f64 = 1.0 - P_LOW;

    if p < P_LOW {
        let q = (-2.0 * p.ln()).sqrt();
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else if p <= P_HIGH {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        let q = (-2.0 * (1.0 - p).ln()).sqrt();
        -(((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    }
}

/// Deterministic Latin-Hypercube permutation of `0..n` for dimension `dim`.
fn lhs_permutation(seed: u64, n: usize, dim: u64) -> Vec<usize> {
    const DIM_SALTS: [u64; 8] = [
        0x243F_6A88_85A3_08D3,
        0x1319_8A2E_0370_7344,
        0xA409_3822_299F_31D0,
        0x082E_FA98_EC4E_6C89,
        0x4528_21E6_38D0_1377,
        0xBE54_66CF_34E9_0C6C,
        0xC0AC_29B7_C97C_50DD,
        0x3F84_D5B5_B547_0917,
    ];
    let mut perm: Vec<usize> = (0..n).collect();
    let salt = DIM_SALTS[(dim as usize) % DIM_SALTS.len()];
    let mut rng = DeterministicSampler::new(seed ^ salt ^ ((n as u64).wrapping_mul(0x9E37_79B9)));
    for i in (1..n).rev() {
        let j = (rng.next_u64() as usize) % (i + 1);
        perm.swap(i, j);
    }
    perm
}

fn trial_jitter(seed: u64, trial_idx: usize, dim: u64) -> f64 {
    let mixed = seed
        ^ (trial_idx as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ dim.wrapping_mul(0x94D0_49BB_1331_11EB);
    let mut rng = DeterministicSampler::new(mixed);
    rng.next_f64_open()
}

fn validate_and_admit(
    cfg: &MonteCarloConfig,
    admission: &AdmissionController,
    start_trial: usize,
    end_trial: usize,
) -> Result<
    (
        BsimModelId,
        BsimModelId,
        &'static crate::bsim_tables::PdkCornerTable,
    ),
    MonteCarloError,
> {
    // 1. Fail-closed admission check BEFORE any allocation.
    let estimated_bytes = cfg.arena_bytes_override.unwrap_or_else(|| {
        (cfg.trials as u64)
            .saturating_mul(BYTES_PER_TRIAL_ESTIMATE)
            .max(1024)
    });
    let dec = admission.admit(&AdmissionRequest::MonteCarlo {
        trials: cfg.trials,
        nodes: cfg.nodes,
        voltage_sources: cfg.voltage_sources,
        arena_bytes: estimated_bytes,
    });
    if !dec.admitted {
        return Err(MonteCarloError::Refused(dec));
    }

    // 2. Fail-closed degenerate seed and zero-variance checks.
    if cfg.seed == 0 {
        return Err(MonteCarloError::InvalidConfig(
            "degenerate seed 0 refused: supply a nonzero seed for non-degenerate Monte Carlo replay"
                .into(),
        ));
    }
    if start_trial >= end_trial || end_trial > cfg.trials {
        return Err(MonteCarloError::InvalidConfig(format!(
            "invalid chunk range [{start_trial}, {end_trial}) for total trials {}",
            cfg.trials
        )));
    }

    // 3. Fail-closed finite & physical bounds checks.
    let finite_pos = [
        ("nominal_vdd_v", cfg.nominal_vdd_v),
        ("load_r_ohm", cfg.load_r_ohm),
        ("load_c_ff", cfg.load_c_ff),
        ("clock_mhz", cfg.clock_mhz),
        ("max_delay_ps", cfg.max_delay_ps),
        ("max_power_uw", cfg.max_power_uw),
        ("w_nmos_um", cfg.w_nmos_um),
        ("w_pmos_um", cfg.w_pmos_um),
        ("l_um", cfg.l_um),
    ];
    for (name, val) in finite_pos {
        if !val.is_finite() || val <= 0.0 {
            return Err(MonteCarloError::InvalidConfig(format!(
                "invalid non-physical parameter {name}={val}"
            )));
        }
    }
    if !cfg.nominal_temp_c.is_finite() || !cfg.temp_sigma_c.is_finite() || cfg.temp_sigma_c < 0.0 {
        return Err(MonteCarloError::InvalidConfig(format!(
            "invalid temperature parameters: nominal={} C, sigma={} C",
            cfg.nominal_temp_c, cfg.temp_sigma_c
        )));
    }

    let has_variation = matches!(cfg.corner_mode, CornerSweepMode::AllCorners)
        || cfg.include_mismatch
        || cfg.temp_sigma_c > 0.0
        || cfg.supply_ripple.is_some()
        || cfg.resistor_tol.is_some()
        || cfg.capacitor_tol.is_some();
    if !has_variation {
        return Err(MonteCarloError::InvalidConfig(
            "zero-variance Monte Carlo configuration refused: enable at least one variation source"
                .into(),
        ));
    }

    // 4. Characterized PDK gate (ASAP7 fails closed with INSUFFICIENT_MODEL_DATA).
    let (n_id, p_id) = cfg.device_family.models();
    let ct =
        bsim::corner_table(n_id).map_err(|e| MonteCarloError::InvalidConfig(format!("{e}")))?;
    let _ = bsim::corner_table(p_id).map_err(|e| MonteCarloError::InvalidConfig(format!("{e}")))?;

    if cfg.nominal_temp_c < ct.temp.temp_min_c || cfg.nominal_temp_c > ct.temp.temp_max_c {
        return Err(MonteCarloError::InvalidConfig(format!(
            "INSUFFICIENT_MODEL_DATA: nominal temperature {:.1} C outside sealed envelope [{:.1}, {:.1}] C",
            cfg.nominal_temp_c, ct.temp.temp_min_c, ct.temp.temp_max_c
        )));
    }

    Ok((n_id, p_id, ct))
}

struct LhsPlan {
    p_corner: Vec<usize>,
    p_temp: Vec<usize>,
    p_vdd: Vec<usize>,
    p_vth: Vec<usize>,
    p_mob: Vec<usize>,
    p_tox: Vec<usize>,
    p_res: Vec<usize>,
    p_cap: Vec<usize>,
}

impl LhsPlan {
    fn build(seed: u64, n: usize) -> Self {
        Self {
            p_corner: lhs_permutation(seed, n, 0),
            p_temp: lhs_permutation(seed, n, 1),
            p_vdd: lhs_permutation(seed, n, 2),
            p_vth: lhs_permutation(seed, n, 3),
            p_mob: lhs_permutation(seed, n, 4),
            p_tox: lhs_permutation(seed, n, 5),
            p_res: lhs_permutation(seed, n, 6),
            p_cap: lhs_permutation(seed, n, 7),
        }
    }

    fn u(&self, perm: &[usize], seed: u64, idx: usize, dim: u64) -> f64 {
        let n = perm.len() as f64;
        let k = perm[idx] as f64;
        let r = trial_jitter(seed, idx, dim);
        ((k + r) / n).clamp(1e-12, 1.0 - 1e-12)
    }
}

fn evaluate_trial(
    cfg: &MonteCarloConfig,
    plan: &LhsPlan,
    n_id: BsimModelId,
    p_id: BsimModelId,
    ct: &crate::bsim_tables::PdkCornerTable,
    idx: usize,
) -> Result<TrialOutcome, MonteCarloError> {
    let u_corner = plan.u(&plan.p_corner, cfg.seed, idx, 0);
    let corner = match cfg.corner_mode {
        CornerSweepMode::Fixed(c) => c,
        CornerSweepMode::AllCorners => {
            if u_corner < (1.0 / 3.0) {
                ProcessCorner::Ss
            } else if u_corner < (2.0 / 3.0) {
                ProcessCorner::Tt
            } else {
                ProcessCorner::Ff
            }
        }
    };

    let z_temp = inv_normal_cdf(plan.u(&plan.p_temp, cfg.seed, idx, 1)).clamp(-3.0, 3.0);
    let temp_raw = cfg.nominal_temp_c + z_temp * cfg.temp_sigma_c;
    let temp_out_of_env = temp_raw < ct.temp.temp_min_c || temp_raw > ct.temp.temp_max_c;
    let temp_eval = temp_raw.clamp(ct.temp.temp_min_c, ct.temp.temp_max_c);

    let z_vdd = inv_normal_cdf(plan.u(&plan.p_vdd, cfg.seed, idx, 2)).clamp(-3.0, 3.0);
    let vdd_mult = match cfg.supply_ripple {
        Some(rip) => 1.0 + z_vdd * rip.rel_1sigma(),
        None => 1.0,
    };
    let vdd_v = (cfg.nominal_vdd_v * vdd_mult).max(0.1);

    let perturbation = if cfg.include_mismatch {
        let z_vth = inv_normal_cdf(plan.u(&plan.p_vth, cfg.seed, idx, 3)).clamp(-3.5, 3.5);
        let z_mob = inv_normal_cdf(plan.u(&plan.p_mob, cfg.seed, idx, 4)).clamp(-3.5, 3.5);
        let z_tox = inv_normal_cdf(plan.u(&plan.p_tox, cfg.seed, idx, 5)).clamp(-3.5, 3.5);
        DevicePerturbation {
            delta_vth_v: z_vth * ct.mismatch_1sigma.vth_v,
            mobility_mult: (1.0 + z_mob * ct.mismatch_1sigma.mobility_rel).max(0.5),
            tox_mult: (1.0 + z_tox * ct.mismatch_1sigma.tox_rel).max(0.7),
        }
    } else {
        DevicePerturbation::default()
    };

    let z_res = inv_normal_cdf(plan.u(&plan.p_res, cfg.seed, idx, 6)).clamp(-3.0, 3.0);
    let r_mult = match cfg.resistor_tol {
        Some(tol) => 1.0 + z_res * tol.rel_1sigma(),
        None => 1.0,
    };
    let r_load_ohm = (cfg.load_r_ohm * r_mult).max(1.0);

    let z_cap = inv_normal_cdf(plan.u(&plan.p_cap, cfg.seed, idx, 7)).clamp(-3.0, 3.0);
    let c_mult = match cfg.capacitor_tol {
        Some(tol) => 1.0 + z_cap * tol.rel_1sigma(),
        None => 1.0,
    };
    let c_load_f = (cfg.load_c_ff * 1e-15 * c_mult).max(1e-18);

    let p_nmos = bsim::profile(n_id);
    let p_pmos = bsim::profile(p_id);

    let soa_failed = bsim::soa_check(p_nmos, vdd_v)
        .map(|s| s.violated)
        .unwrap_or(false)
        || vdd_v > ct.temp.voltage_max_v;
    let v_eval = vdd_v.min(ct.temp.voltage_max_v);

    let cond = OperatingCondition::at(corner, temp_eval).with_perturbation(perturbation);

    let op_n = bsim::operating_point_at_condition(
        p_nmos,
        v_eval,
        v_eval,
        0.0,
        cfg.w_nmos_um,
        cfg.l_um,
        &cond,
    )
    .map_err(|e| MonteCarloError::NonFiniteSample(format!("trial {idx} NMOS: {e}")))?;

    let op_p = bsim::operating_point_at_condition(
        p_pmos,
        0.0,
        0.0,
        v_eval,
        cfg.w_pmos_um,
        cfg.l_um,
        &cond,
    )
    .map_err(|e| MonteCarloError::NonFiniteSample(format!("trial {idx} PMOS: {e}")))?;

    let leak_n = bsim::operating_point_at_condition(
        p_nmos,
        0.0,
        v_eval,
        0.0,
        cfg.w_nmos_um,
        cfg.l_um,
        &cond,
    )
    .map_err(|e| MonteCarloError::NonFiniteSample(format!("trial {idx} NMOS leak: {e}")))?
    .i;

    let leak_p = bsim::operating_point_at_condition(
        p_pmos,
        v_eval,
        0.0,
        v_eval,
        cfg.w_pmos_um,
        cfg.l_um,
        &cond,
    )
    .map_err(|e| MonteCarloError::NonFiniteSample(format!("trial {idx} PMOS leak: {e}")))?
    .i;

    let c_eff_f = c_load_f + (op_n.cgs + op_n.cgd + op_p.cgs + op_p.cgd).max(0.0);
    let i_eff_a = (2.0 * op_n.i * op_p.i) / (op_n.i + op_p.i).max(1e-18);
    let delay_ps = (0.69 * c_eff_f * vdd_v / i_eff_a.max(1e-18)) * 1e12;
    let p_dyn_w = c_eff_f * vdd_v * vdd_v * (cfg.clock_mhz * 1e6);
    let p_stat_w = vdd_v * (leak_n.max(0.0) + leak_p.max(0.0)) + (vdd_v * vdd_v) / r_load_ohm;
    let power_uw = (p_dyn_w + p_stat_w) * 1e6;

    if !(delay_ps.is_finite()
        && power_uw.is_finite()
        && op_n.i.is_finite()
        && op_p.i.is_finite()
        && delay_ps > 0.0
        && power_uw >= 0.0)
    {
        return Err(MonteCarloError::NonFiniteSample(format!(
            "trial {idx}: delay_ps={delay_ps}, power_uw={power_uw}"
        )));
    }

    let delay_failed = delay_ps > cfg.max_delay_ps;
    let power_failed = power_uw > cfg.max_power_uw;
    let envelope_failed = temp_out_of_env;
    let passed = !(soa_failed || delay_failed || power_failed || envelope_failed);

    Ok(TrialOutcome {
        index: idx,
        corner,
        temp_c: temp_raw,
        vdd_v,
        delay_ps,
        power_uw,
        id_nmos_ua: op_n.i * 1e6,
        id_pmos_ua: op_p.i * 1e6,
        passed,
        soa_failed,
        delay_failed,
        power_failed,
        envelope_failed,
    })
}

fn summarize_metric(values: &[f64]) -> MetricSummary {
    if values.is_empty() {
        return MetricSummary {
            min: 0.0,
            p05: 0.0,
            p50: 0.0,
            p95: 0.0,
            max: 0.0,
            mean: 0.0,
            std_dev: 0.0,
        };
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    let quantile = |q: f64| -> f64 {
        let pos = (q * ((n - 1) as f64)).clamp(0.0, (n - 1) as f64);
        let lo = pos.floor() as usize;
        let hi = pos.ceil() as usize;
        let frac = pos - (lo as f64);
        sorted[lo] * (1.0 - frac) + sorted[hi] * frac
    };
    let mean = sorted.iter().sum::<f64>() / (n as f64);
    let var = sorted
        .iter()
        .map(|v| {
            let d = v - mean;
            d * d
        })
        .sum::<f64>()
        / (n as f64);
    MetricSummary {
        min: sorted[0],
        p05: quantile(0.05),
        p50: quantile(0.50),
        p95: quantile(0.95),
        max: sorted[n - 1],
        mean,
        std_dev: var.sqrt(),
    }
}

fn build_histogram(outcomes: &[TrialOutcome], bins: usize) -> Vec<HistogramBin> {
    if outcomes.is_empty() || bins == 0 {
        return Vec::new();
    }
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for o in outcomes {
        if o.delay_ps < lo {
            lo = o.delay_ps;
        }
        if o.delay_ps > hi {
            hi = o.delay_ps;
        }
    }
    let span = (hi - lo).max(1e-6);
    let step = span / (bins as f64);
    let mut out: Vec<HistogramBin> = (0..bins)
        .map(|b| HistogramBin {
            lo: lo + (b as f64) * step,
            hi: lo + ((b + 1) as f64) * step,
            pass_count: 0,
            fail_count: 0,
        })
        .collect();
    for o in outcomes {
        let raw_idx = ((o.delay_ps - lo) / step).floor() as usize;
        let idx = raw_idx.min(bins - 1);
        if o.passed {
            out[idx].pass_count += 1;
        } else {
            out[idx].fail_count += 1;
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn compute_digest(
    cfg: &MonteCarloConfig,
    start_trial: usize,
    end_trial: usize,
    passed: usize,
    failed: usize,
    delay: &MetricSummary,
    power: &MetricSummary,
    outcomes: &[TrialOutcome],
) -> String {
    let mut buf = Vec::with_capacity(outcomes.len() * 24 + 128);
    buf.extend_from_slice(&cfg.seed.to_le_bytes());
    buf.extend_from_slice(&(cfg.trials as u64).to_le_bytes());
    buf.extend_from_slice(&(start_trial as u64).to_le_bytes());
    buf.extend_from_slice(&(end_trial as u64).to_le_bytes());
    buf.extend_from_slice(&(passed as u64).to_le_bytes());
    buf.extend_from_slice(&(failed as u64).to_le_bytes());
    buf.extend_from_slice(&delay.p05.to_bits().to_le_bytes());
    buf.extend_from_slice(&delay.p50.to_bits().to_le_bytes());
    buf.extend_from_slice(&delay.p95.to_bits().to_le_bytes());
    buf.extend_from_slice(&power.p50.to_bits().to_le_bytes());
    for o in outcomes {
        buf.extend_from_slice(&(o.index as u64).to_le_bytes());
        buf.push(u8::from(o.passed));
        buf.extend_from_slice(&o.delay_ps.to_bits().to_le_bytes());
        buf.extend_from_slice(&o.power_uw.to_bits().to_le_bytes());
    }
    sha256_hex(&buf)
}

/// Run a full or chunked Monte Carlo sweep (`start_trial..end_trial`) with
/// pre-allocation `ep-core` admission, optional cancellation flag, and
/// parallel execution on native targets (sequential/chunked on WASM).
pub fn run_monte_carlo_range(
    cfg: &MonteCarloConfig,
    admission: &AdmissionController,
    start_trial: usize,
    end_trial: usize,
    cancel: Option<&AtomicBool>,
    include_trials: bool,
) -> Result<MonteCarloResult, MonteCarloError> {
    let (n_id, p_id, ct) = validate_and_admit(cfg, admission, start_trial, end_trial)?;
    let plan = LhsPlan::build(cfg.seed, cfg.trials);
    let range_len = end_trial - start_trial;

    let (outcomes, cancelled, workers_used) = execute_range(
        cfg,
        &plan,
        n_id,
        p_id,
        ct,
        start_trial,
        end_trial,
        range_len,
        cancel,
    )?;

    let completed_trials = outcomes.len();
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut failures = FailureBreakdown::default();
    let mut delays = Vec::with_capacity(completed_trials);
    let mut powers = Vec::with_capacity(completed_trials);

    for o in &outcomes {
        if o.passed {
            passed += 1;
        } else {
            failed += 1;
        }
        if o.soa_failed {
            failures.soa_overstress += 1;
        }
        if o.delay_failed {
            failures.delay_violation += 1;
        }
        if o.power_failed {
            failures.power_violation += 1;
        }
        if o.envelope_failed {
            failures.envelope_violation += 1;
        }
        delays.push(o.delay_ps);
        powers.push(o.power_uw);
    }

    let delay_ps = summarize_metric(&delays);
    let power_uw = summarize_metric(&powers);
    let delay_histogram = build_histogram(&outcomes, 10);
    let survival_rate = if completed_trials > 0 {
        (passed as f64) / (completed_trials as f64)
    } else {
        0.0
    };
    let actual_end = start_trial + completed_trials;
    let digest_sha256 = compute_digest(
        cfg,
        start_trial,
        actual_end,
        passed,
        failed,
        &delay_ps,
        &power_uw,
        &outcomes,
    );

    Ok(MonteCarloResult {
        pdk: cfg.device_family.pdk_name().to_string(),
        seed: cfg.seed,
        total_trials: cfg.trials,
        start_trial,
        end_trial: actual_end,
        completed_trials,
        cancelled,
        workers_used,
        passed,
        failed,
        survival_rate,
        failures,
        delay_ps,
        power_uw,
        delay_histogram,
        citation: ct.citation.to_string(),
        digest_sha256,
        trials: if include_trials { outcomes } else { Vec::new() },
    })
}

/// Convenience entry point for a full `0..cfg.trials` Monte Carlo sweep.
pub fn run_monte_carlo(
    cfg: &MonteCarloConfig,
    admission: &AdmissionController,
    cancel: Option<&AtomicBool>,
) -> Result<MonteCarloResult, MonteCarloError> {
    run_monte_carlo_range(cfg, admission, 0, cfg.trials, cancel, false)
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
fn execute_range(
    cfg: &MonteCarloConfig,
    plan: &LhsPlan,
    n_id: BsimModelId,
    p_id: BsimModelId,
    ct: &crate::bsim_tables::PdkCornerTable,
    start_trial: usize,
    end_trial: usize,
    range_len: usize,
    cancel: Option<&AtomicBool>,
) -> Result<(Vec<TrialOutcome>, bool, usize), MonteCarloError> {
    let default_workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(8);
    let workers = cfg
        .max_workers
        .unwrap_or(default_workers)
        .clamp(1, range_len.max(1));

    if workers == 1 || range_len < 64 {
        let mut out = Vec::with_capacity(range_len);
        let mut cancelled = false;
        for idx in start_trial..end_trial {
            if let Some(flag) = cancel {
                if flag.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
            }
            out.push(evaluate_trial(cfg, plan, n_id, p_id, ct, idx)?);
        }
        return Ok((out, cancelled, 1));
    }

    let chunk = range_len.div_ceil(workers);
    let mut bucket_results: Vec<Result<(Vec<TrialOutcome>, bool), MonteCarloError>> =
        Vec::with_capacity(workers);

    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for w in 0..workers {
            let lo = start_trial + w * chunk;
            if lo >= end_trial {
                break;
            }
            let hi = (lo + chunk).min(end_trial);
            handles.push(scope.spawn(move || {
                let mut local = Vec::with_capacity(hi - lo);
                let mut local_cancelled = false;
                for idx in lo..hi {
                    if let Some(flag) = cancel {
                        if flag.load(Ordering::Relaxed) {
                            local_cancelled = true;
                            break;
                        }
                    }
                    local.push(evaluate_trial(cfg, plan, n_id, p_id, ct, idx)?);
                }
                Ok::<(Vec<TrialOutcome>, bool), MonteCarloError>((local, local_cancelled))
            }));
        }
        for h in handles {
            let res = h
                .join()
                .map_err(|_| MonteCarloError::InvalidConfig("worker thread panicked".into()))?;
            bucket_results.push(res);
        }
        Ok::<(), MonteCarloError>(())
    })?;

    let mut combined = Vec::with_capacity(range_len);
    let mut cancelled = false;
    for res in bucket_results {
        let (part, part_cancelled) = res?;
        if part_cancelled {
            cancelled = true;
        }
        combined.extend(part);
    }
    combined.sort_by_key(|o| o.index);
    Ok((combined, cancelled, workers))
}

#[cfg(target_arch = "wasm32")]
#[allow(clippy::too_many_arguments)]
fn execute_range(
    cfg: &MonteCarloConfig,
    plan: &LhsPlan,
    n_id: BsimModelId,
    p_id: BsimModelId,
    ct: &crate::bsim_tables::PdkCornerTable,
    start_trial: usize,
    end_trial: usize,
    range_len: usize,
    cancel: Option<&AtomicBool>,
) -> Result<(Vec<TrialOutcome>, bool, usize), MonteCarloError> {
    let mut out = Vec::with_capacity(range_len);
    let mut cancelled = false;
    for idx in start_trial..end_trial {
        if let Some(flag) = cancel {
            if flag.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
        }
        out.push(evaluate_trial(cfg, plan, n_id, p_id, ct, idx)?);
    }
    Ok((out, cancelled, 1))
}

// ============================================================================
// TODO V3-049 — Correlated Process + Pelgrom Mismatch (`mc_mm_switch`),
// Cholesky SPD Factorization, Sobol QMC, and 4–6 Sigma Importance Sampling
// ============================================================================

/// Statistical variation switch matching foundry `mc_mm_switch` semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McMmSwitch {
    ProcessOnly,
    MismatchOnly,
    ProcessAndMismatch,
}

/// Low-discrepancy or pseudo-random sampler selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QmcSamplerKind {
    PseudoRandom,
    LatinHypercube,
    Sobol,
}

/// Exact lower-triangular Cholesky factorization `L * L^T = cov` for symmetric positive-definite
/// covariance matrices; fails closed on non-square, asymmetric, non-finite, or non-SPD inputs.
pub fn cholesky_spd(cov: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, String> {
    let n = cov.len();
    if n == 0 {
        return Err("covariance matrix must be non-empty".into());
    }
    for row in cov {
        if row.len() != n {
            return Err("covariance matrix must be square".into());
        }
    }
    for (i, row) in cov.iter().enumerate() {
        for (j, &v) in row.iter().enumerate() {
            if !v.is_finite() {
                return Err(format!("non-finite covariance entry at ({i}, {j})"));
            }
            if (v - cov[j][i]).abs() > 1e-9 * v.abs().max(1.0) {
                return Err(format!(
                    "covariance matrix is not symmetric at ({i}, {j}): {v} vs {}",
                    cov[j][i]
                ));
            }
        }
    }
    let mut l = vec![vec![0.0_f64; n]; n];
    for i in 0..n {
        for j in 0..=i {
            let mut sum = 0.0;
            for k in 0..j {
                sum += l[i][k] * l[j][k];
            }
            if i == j {
                let diag = cov[i][i] - sum;
                if !diag.is_finite() || diag <= 1e-15 {
                    return Err(format!(
                        "covariance matrix is not positive-definite (pivot {diag:.3e} at index {i})"
                    ));
                }
                l[i][j] = diag.sqrt();
            } else {
                l[i][j] = (cov[i][j] - sum) / l[j][j];
            }
        }
    }
    Ok(l)
}

/// Deterministic Sobol quasi-random point in `(0, 1)` for `index >= 0`, `dim` in `0..16`,
/// with Cranley-Patterson modulo-1 shift from `scramble`.
pub fn sobol_sample_unit(index: usize, dim: usize, scramble: u64) -> f64 {
    // Primitive polynomials & initial direction numbers (Joe & Kuo) for dimensions 1..15; dim 0 = van der Corput.
    const POLY_DEG: [(u32, u32); 15] = [
        (0, 1),  // x + 1
        (1, 2),  // x^2 + x + 1
        (1, 3),  // x^3 + x + 1
        (2, 3),  // x^3 + x^2 + 1
        (1, 4),  // x^4 + x + 1
        (4, 4),  // x^4 + x^3 + 1
        (2, 5),  // x^5 + x^2 + 1
        (4, 5),  // x^5 + x^3 + 1
        (7, 5),  // x^5 + x^3 + x^2 + x + 1
        (11, 5), // x^5 + x^4 + x^2 + x + 1
        (13, 5), // x^5 + x^4 + x^3 + x + 1
        (14, 5), // x^5 + x^4 + x^3 + x^2 + 1
        (1, 6),  // x^6 + x + 1
        (13, 6), // x^6 + x^4 + x^3 + x + 1
        (16, 6), // x^6 + x^5 + 1
    ];
    let n = (index as u32).wrapping_add(1);
    let mut v = [0u32; 32];
    let d = dim % 16;
    if d == 0 {
        for (i, slot) in v.iter_mut().enumerate() {
            *slot = 1u32 << (31 - i);
        }
    } else {
        let (a, s) = POLY_DEG[d - 1];
        let s_usize = s as usize;
        for (i, slot) in v.iter_mut().take(s_usize).enumerate() {
            let odd_m = (2 * i + 1) as u32;
            *slot = odd_m << (31 - i);
        }
        for i in s_usize..32 {
            let mut val = v[i - s_usize] ^ (v[i - s_usize] >> s);
            for k in 1..s_usize {
                if ((a >> (s_usize - 1 - k)) & 1) != 0 {
                    val ^= v[i - k];
                }
            }
            v[i] = val;
        }
    }
    let mut res = 0u32;
    let mut g = n ^ (n >> 1); // Gray-code Sobol ordering
    let mut bit = 0usize;
    while g != 0 && bit < 32 {
        if (g & 1) != 0 {
            res ^= v[bit];
        }
        g >>= 1;
        bit += 1;
    }
    let base = (res as f64) / ((1u64 << 32) as f64);
    let mut rng =
        DeterministicSampler::new(scramble ^ ((dim as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)));
    let shift = rng.next_f64_open();
    ((base + shift) % 1.0).clamp(1e-9, 1.0 - 1e-9)
}

/// Exact Pelgrom local threshold-voltage mismatch `sigma(Delta Vth) = A_Vth / sqrt(W * L * M)` (mV).
pub fn pelgrom_sigma_vth_mv(
    a_vth_mv_um: f64,
    w_um: f64,
    l_um: f64,
    mult: usize,
) -> Result<f64, String> {
    if !a_vth_mv_um.is_finite() || a_vth_mv_um < 0.0 {
        return Err(format!("invalid Pelgrom A_Vth={a_vth_mv_um}"));
    }
    if !w_um.is_finite() || w_um <= 0.0 || !l_um.is_finite() || l_um <= 0.0 || mult == 0 {
        return Err(format!(
            "invalid transistor dimensions W={w_um} um, L={l_um} um, M={mult}"
        ));
    }
    Ok(a_vth_mv_um / (w_um * l_um * (mult as f64)).sqrt())
}

/// Exact Pelgrom local current-factor mismatch `sigma(Delta beta / beta) = A_beta / sqrt(W * L * M)` (fractional).
pub fn pelgrom_sigma_beta_rel(
    a_beta_pct_um: f64,
    w_um: f64,
    l_um: f64,
    mult: usize,
) -> Result<f64, String> {
    if !a_beta_pct_um.is_finite() || a_beta_pct_um < 0.0 {
        return Err(format!("invalid Pelgrom A_beta={a_beta_pct_um}"));
    }
    if !w_um.is_finite() || w_um <= 0.0 || !l_um.is_finite() || l_um <= 0.0 || mult == 0 {
        return Err(format!(
            "invalid transistor dimensions W={w_um} um, L={l_um} um, M={mult}"
        ));
    }
    Ok((a_beta_pct_um * 0.01) / (w_um * l_um * (mult as f64)).sqrt())
}

/// Configuration for shifted-Gaussian Importance Sampling rare-event tail estimation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportanceSamplingConfig {
    pub n_samples: usize,
    pub seed: u64,
}

/// Result of shifted-Gaussian Importance Sampling over a rare 4–6 sigma failure tail.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportanceSamplingResult {
    pub n_samples: usize,
    pub raw_failures: usize,
    pub p_hat: f64,
    pub effective_sample_size: f64,
    pub z_eq_sigma: f64,
    pub ci_95_lower: f64,
    pub ci_95_upper: f64,
    pub mp_point: Vec<f64>,
}

/// Execute shifted-Gaussian Importance Sampling centered at the Most Probable Failure Point
/// `mu_star` in standard-normal `u`-space using exact Radon-Nikodym weights
/// `w_k = exp(-mu_star^T * u_k + 0.5 * ||mu_star||^2)`.
pub fn run_importance_sampling_tail<F>(
    mu_star: &[f64],
    cfg: &ImportanceSamplingConfig,
    is_fail: F,
) -> Result<ImportanceSamplingResult, String>
where
    F: Fn(&[f64]) -> bool,
{
    if mu_star.is_empty() {
        return Err("importance sampling requires dim >= 1".into());
    }
    if cfg.n_samples < 16 {
        return Err("importance sampling requires n_samples >= 16".into());
    }
    if cfg.seed == 0 {
        return Err("importance sampling requires nonzero seed".into());
    }
    let norm_sq: f64 = mu_star.iter().map(|x| x * x).sum();
    if !norm_sq.is_finite() {
        return Err("non-finite MPFP mu_star".into());
    }

    let dim = mu_star.len();
    let half = cfg.n_samples / 2;
    let total = half * 2;
    let mut pairs = Vec::with_capacity(total);
    let mut z = vec![0.0_f64; dim];
    let mut u = vec![0.0_f64; dim];
    let mut raw_failures = 0usize;

    // Antithetic variates (`mu_star + z`, `mu_star - z`) eliminate linear-ridge sampling bias.
    for k in 0..half {
        for (d, zslot) in z.iter_mut().enumerate() {
            let q = sobol_sample_unit(k, d, cfg.seed);
            *zslot = inv_normal_cdf(q);
        }
        for sign in [1.0_f64, -1.0_f64] {
            let mut dot = 0.0;
            for d in 0..dim {
                u[d] = mu_star[d] + sign * z[d];
                dot += mu_star[d] * u[d];
            }
            let log_w = -dot + 0.5 * norm_sq;
            let w = log_w.exp();
            let fail = is_fail(&u);
            if fail {
                raw_failures += 1;
            }
            pairs.push((fail, w));
        }
    }

    let ci = ep_core::yield_report::weighted_importance_ci_95(&pairs)?;
    let z_eq_sigma = if ci.p_hat > 0.0 && ci.p_hat < 1.0 {
        -inv_normal_cdf(ci.p_hat)
    } else if ci.p_hat == 0.0 {
        f64::INFINITY
    } else {
        0.0
    };

    Ok(ImportanceSamplingResult {
        n_samples: total,
        raw_failures,
        p_hat: ci.p_hat,
        effective_sample_size: ci.effective_sample_size,
        z_eq_sigma,
        ci_95_lower: ci.lower_95,
        ci_95_upper: ci.upper_95,
        mp_point: mu_star.to_vec(),
    })
}
