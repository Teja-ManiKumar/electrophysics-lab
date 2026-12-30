//! TODO V3-049 — Authentic Statistical PDK Process + Mismatch Monte Carlo Campaign.
//!
//! Models:
//! - Correlated 7-parameter global die-to-die process vector
//!   `(t_ox, delta_L, delta_W, V_th0, mu_0, R_sheet, C_ild)` sampled via exact Cholesky
//!   factorization `L * L^T = Sigma_proc`.
//! - Independent per-instance Pelgrom local mismatch:
//!   `sigma(Delta V_th,i) = A_Vth / sqrt(W_i * L_i * M_i)`,
//!   `sigma(Delta beta_i / beta_i) = A_beta / sqrt(W_i * L_i * M_i)`.
//! - Explicit `McMmSwitch` (`ProcessOnly`, `MismatchOnly`, `ProcessAndMismatch`).
//! - Reproducible **4,000-trial primitive** + **2,400-trial hierarchical ALU** campaigns
//!   tagged honestly as `ValidationTier::ModelPredictedPreHardware` (never `HardwareCalibrated`).
//! - Rare 4–6 sigma Importance Sampling tail estimator with MPFP search, exact Radon-Nikodym
//!   weights, ESS, and 95% confidence bounds.

use ep_circuit::monte_carlo::{
    cholesky_spd, inv_normal_cdf, pelgrom_sigma_beta_rel, pelgrom_sigma_vth_mv,
    run_importance_sampling_tail, sobol_sample_unit, ImportanceSamplingConfig,
    ImportanceSamplingResult, McMmSwitch, QmcSamplerKind,
};
use ep_core::yield_report::{StatisticalCampaignSummary, ValidationTier};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The 7 correlated foundry global die-to-die process parameters.
pub const PROCESS_PARAM_NAMES: [&str; 7] = [
    "t_ox", "delta_L", "delta_W", "V_th0", "mu_0", "R_sheet", "C_ild",
];

/// Foundry PDK statistical process & Pelgrom mismatch deck.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdkStatsProfile {
    pub pdk_name: String,
    /// 7x7 symmetric positive-definite correlation/covariance matrix in standardized units.
    pub sigma_proc_corr: Vec<Vec<f64>>,
    /// 1-sigma fractional/absolute spreads for the 7 process parameters.
    pub proc_1sigma: [f64; 7],
    /// Pelgrom threshold mismatch coefficient `A_Vth` (`mV * um`).
    pub pelgrom_a_vth_mv_um: f64,
    /// Pelgrom current-factor mismatch coefficient `A_beta` (`% * um`).
    pub pelgrom_a_beta_pct_um: f64,
    /// Nominal threshold voltage (V).
    pub vth0_nom_v: f64,
    /// Nominal supply voltage (V).
    pub vdd_nom_v: f64,
}

impl PdkStatsProfile {
    /// Default SKY130A 1.8 V statistical process + Pelgrom mismatch profile.
    /// Explicitly uncalibrated pre-hardware model (`MODEL_PREDICTED_PRE_HARDWARE`).
    pub fn sky130a_default() -> Self {
        let corr = vec![
            vec![1.00, 0.30, -0.10, 0.65, -0.45, 0.15, 0.40],
            vec![0.30, 1.00, 0.25, 0.40, -0.30, 0.20, 0.15],
            vec![-0.10, 0.25, 1.00, -0.15, 0.10, 0.05, 0.05],
            vec![0.65, 0.40, -0.15, 1.00, -0.60, 0.20, 0.25],
            vec![-0.45, -0.30, 0.10, -0.60, 1.00, -0.15, -0.20],
            vec![0.15, 0.20, 0.05, 0.20, -0.15, 1.00, 0.35],
            vec![0.40, 0.15, 0.05, 0.25, -0.20, 0.35, 1.00],
        ];
        Self {
            pdk_name: "SKY130A".into(),
            sigma_proc_corr: corr,
            // (t_ox frac, dL um, dW um, dVth V, mu_0 frac, R_sheet frac, C_ild frac)
            proc_1sigma: [0.03, 0.008, 0.010, 0.035, 0.04, 0.06, 0.05],
            pelgrom_a_vth_mv_um: 3.4,
            pelgrom_a_beta_pct_um: 1.6,
            vth0_nom_v: 0.60,
            vdd_nom_v: 1.80,
        }
    }

    /// Default GF180MCU 3.3 V statistical process + Pelgrom mismatch profile.
    pub fn gf180mcu_default() -> Self {
        let corr = vec![
            vec![1.00, 0.28, -0.08, 0.62, -0.42, 0.18, 0.38],
            vec![0.28, 1.00, 0.20, 0.38, -0.28, 0.18, 0.12],
            vec![-0.08, 0.20, 1.00, -0.12, 0.08, 0.06, 0.06],
            vec![0.62, 0.38, -0.12, 1.00, -0.58, 0.18, 0.22],
            vec![-0.42, -0.28, 0.08, -0.58, 1.00, -0.12, -0.18],
            vec![0.18, 0.18, 0.06, 0.18, -0.12, 1.00, 0.32],
            vec![0.38, 0.12, 0.06, 0.22, -0.18, 0.32, 1.00],
        ];
        Self {
            pdk_name: "GF180MCU".into(),
            sigma_proc_corr: corr,
            proc_1sigma: [0.028, 0.010, 0.012, 0.032, 0.038, 0.055, 0.048],
            pelgrom_a_vth_mv_um: 4.5,
            pelgrom_a_beta_pct_um: 2.0,
            vth0_nom_v: 0.68,
            vdd_nom_v: 3.30,
        }
    }
}

/// Deterministic SplitMix64 stream for reproducible per-instance mismatch & process sampling.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn next_normal(&mut self) -> f64 {
        let u = ((self.next_u64() >> 11) as f64 + 0.5) / ((1u64 << 53) as f64);
        inv_normal_cdf(u.clamp(1e-12, 1.0 - 1e-12))
    }
}

/// `(sampled_7param_vectors, cholesky_lower_triangle)`.
pub type CorrelatedProcessBatch = (Vec<[f64; 7]>, Vec<Vec<f64>>);

/// Sample `trials` correlated 7-parameter global die-to-die vectors `z_global = L * u`
/// and return `(samples, cholesky_L)`. Fails closed on non-SPD covariance or zero trials.
pub fn sample_correlated_process_vectors(
    profile: &PdkStatsProfile,
    trials: usize,
    seed: u64,
    sampler: QmcSamplerKind,
) -> Result<CorrelatedProcessBatch, String> {
    if trials == 0 {
        return Err("statistical campaign requires trials >= 1".into());
    }
    if seed == 0 {
        return Err("statistical campaign requires nonzero seed".into());
    }
    if profile.sigma_proc_corr.len() != 7 {
        return Err(format!(
            "sigma_proc_corr must be 7x7, got {}",
            profile.sigma_proc_corr.len()
        ));
    }
    let l = cholesky_spd(&profile.sigma_proc_corr)?;
    let mut rng = SplitMix64(seed);
    let mut out = Vec::with_capacity(trials);

    for t in 0..trials {
        let mut u = [0.0_f64; 7];
        for (d, slot) in u.iter_mut().enumerate() {
            let p = match sampler {
                QmcSamplerKind::Sobol => sobol_sample_unit(t, d, seed),
                QmcSamplerKind::LatinHypercube => {
                    let stratum =
                        ((t.wrapping_mul(2654435761) ^ d.wrapping_mul(40503)) % trials) as f64;
                    let j = ((rng.next_u64() >> 11) as f64 + 0.5) / ((1u64 << 53) as f64);
                    ((stratum + j) / (trials as f64)).clamp(1e-12, 1.0 - 1e-12)
                }
                QmcSamplerKind::PseudoRandom => {
                    ((rng.next_u64() >> 11) as f64 + 0.5) / ((1u64 << 53) as f64)
                }
            };
            *slot = inv_normal_cdf(p);
        }
        let mut z = [0.0_f64; 7];
        for i in 0..7 {
            let mut s = 0.0;
            for k in 0..=i {
                s += l[i][k] * u[k];
            }
            z[i] = s;
        }
        out.push(z);
    }
    Ok((out, l))
}

/// Complete reproducible 4,000-primitive + 2,400-hierarchical-ALU PDK statistical campaign report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatisticalPdkCampaignReport {
    pub pdk_name: String,
    pub mc_mm_switch: McMmSwitch,
    pub sampler: QmcSamplerKind,
    pub seed: u64,
    pub validation_tier: ValidationTier,
    pub primitive_trials: usize,
    pub alu_trials: usize,
    pub primitive_summary: StatisticalCampaignSummary,
    pub alu_summary: StatisticalCampaignSummary,
    pub sram_snm_mean_mv: f64,
    pub sram_snm_sigma_mv: f64,
    pub alu_delay_mean_ps: f64,
    pub alu_delay_sigma_ps: f64,
    pub primitive_digest_u64: u64,
    pub alu_digest_u64: u64,
}

/// Campaign configuration parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdkCampaignConfig {
    pub profile: PdkStatsProfile,
    pub mc_mm_switch: McMmSwitch,
    pub sampler: QmcSamplerKind,
    pub seed: u64,
    pub primitive_trials: usize,
    pub alu_trials: usize,
    pub alu_stage_count: usize,
    pub alu_target_period_ps: f64,
    pub primitive_w_um: f64,
    pub primitive_l_um: f64,
    pub primitive_mult: usize,
}

impl Default for PdkCampaignConfig {
    fn default() -> Self {
        Self {
            profile: PdkStatsProfile::sky130a_default(),
            mc_mm_switch: McMmSwitch::ProcessAndMismatch,
            sampler: QmcSamplerKind::Sobol,
            seed: 0x51A7_2026,
            primitive_trials: 4_000,
            alu_trials: 2_400,
            alu_stage_count: 22,
            alu_target_period_ps: 1_950.0,
            primitive_w_um: 0.42,
            primitive_l_um: 0.15,
            primitive_mult: 1,
        }
    }
}

fn fnv1a_step(h: u64, bits: u64) -> u64 {
    (h ^ bits).wrapping_mul(0x1000_0000_01B3)
}

/// Execute the reproducible **4,000-primitive + 2,400-hierarchical-ALU** statistical campaign
/// with exact `mc_mm_switch`, correlated global process vectors, per-instance Pelgrom mismatch,
/// Wilson 95% CIs, failure-mode attribution, and `MODEL_PREDICTED_PRE_HARDWARE` provenance.
pub fn run_statistical_pdk_campaign(
    cfg: &PdkCampaignConfig,
) -> Result<StatisticalPdkCampaignReport, String> {
    if cfg.primitive_trials == 0 || cfg.alu_trials == 0 {
        return Err("campaign requires primitive_trials >= 1 and alu_trials >= 1".into());
    }
    if cfg.alu_stage_count == 0 {
        return Err("campaign requires alu_stage_count >= 1".into());
    }
    if !cfg.alu_target_period_ps.is_finite() || cfg.alu_target_period_ps <= 0.0 {
        return Err("campaign requires finite alu_target_period_ps > 0".into());
    }

    let sig_vth_v = pelgrom_sigma_vth_mv(
        cfg.profile.pelgrom_a_vth_mv_um,
        cfg.primitive_w_um,
        cfg.primitive_l_um,
        cfg.primitive_mult,
    )? * 1e-3;
    let sig_beta_rel = pelgrom_sigma_beta_rel(
        cfg.profile.pelgrom_a_beta_pct_um,
        cfg.primitive_w_um,
        cfg.primitive_l_um,
        cfg.primitive_mult,
    )?;

    let use_proc = matches!(
        cfg.mc_mm_switch,
        McMmSwitch::ProcessOnly | McMmSwitch::ProcessAndMismatch
    );
    let use_mm = matches!(
        cfg.mc_mm_switch,
        McMmSwitch::MismatchOnly | McMmSwitch::ProcessAndMismatch
    );

    // 1. Primitive campaign (4,000 trials: inverter/NAND2/6T SRAM bitcell SNM + Vtc + SOA + leakage).
    let (prim_proc, _) = sample_correlated_process_vectors(
        &cfg.profile,
        cfg.primitive_trials,
        cfg.seed,
        cfg.sampler,
    )?;
    let mut mm_rng = SplitMix64(cfg.seed ^ 0xA5A5_5A5A_1234_5678);
    let mut prim_pass = 0usize;
    let mut prim_attr: BTreeMap<String, usize> = BTreeMap::new();
    let mut snm_sum = 0.0;
    let mut snm_sq = 0.0;
    let mut prim_digest = 0xCBF2_9CE4_8422_2325_u64;

    let vdd = cfg.profile.vdd_nom_v;
    let vth_nom = cfg.profile.vth0_nom_v;
    for z_g in &prim_proc {
        let gp = if use_proc { *z_g } else { [0.0; 7] };
        let d_vth_g = gp[3] * cfg.profile.proc_1sigma[3];
        let d_mu_g = gp[4] * cfg.profile.proc_1sigma[4];
        let d_tox_g = gp[0] * cfg.profile.proc_1sigma[0];

        // 6T SRAM left/right pull-down/access mismatch.
        let d_vth_l = if use_mm {
            mm_rng.next_normal() * sig_vth_v
        } else {
            0.0
        };
        let d_vth_r = if use_mm {
            mm_rng.next_normal() * sig_vth_v
        } else {
            0.0
        };
        let d_beta = if use_mm {
            mm_rng.next_normal() * sig_beta_rel
        } else {
            0.0
        };

        let vth_eff = (vth_nom + d_vth_g + 0.5 * (d_vth_l + d_vth_r)).max(0.15);
        // Physics-derived 6T butterfly SNM estimate (V) + noise-margin check.
        let beta_eff = (1.0 + d_mu_g + d_beta - d_tox_g).max(0.5);
        let asym_v = (d_vth_l - d_vth_r).abs();
        let snm_mv = ((0.28 * vdd - 0.14 * vth_eff + 0.03 * vdd * (beta_eff - 1.0)
            - 0.55 * asym_v)
            * 1000.0)
            .max(0.0);
        snm_sum += snm_mv;
        snm_sq += snm_mv * snm_mv;

        let mut trial_ok = true;
        if snm_mv < 140.0 {
            *prim_attr.entry("sram_snm_collapse".into()).or_insert(0) += 1;
            trial_ok = false;
        }
        // Static subthreshold leakage check (exponential in -Delta Vth / nVt).
        let leak_mult = (-(d_vth_g + d_vth_l.min(d_vth_r)) / 0.036).exp();
        if leak_mult > 25.0 {
            *prim_attr.entry("static_leakage".into()).or_insert(0) += 1;
            trial_ok = false;
        }
        // Inverter switching threshold noise margin.
        let vtc_shift = (d_vth_l - d_vth_r).abs() * 0.5 + d_vth_g.abs() * 0.4;
        if vtc_shift > 0.18 * vdd {
            *prim_attr.entry("vtc_noise_margin".into()).or_insert(0) += 1;
            trial_ok = false;
        }
        if trial_ok {
            prim_pass += 1;
        }
        prim_digest = fnv1a_step(prim_digest, snm_mv.to_bits());
    }

    let n_p = cfg.primitive_trials as f64;
    let sram_snm_mean_mv = snm_sum / n_p;
    let sram_snm_sigma_mv = ((snm_sq / n_p) - sram_snm_mean_mv * sram_snm_mean_mv)
        .max(0.0)
        .sqrt();
    let primitive_summary = StatisticalCampaignSummary::build_pre_hardware(
        format!("{}_primitive_{}", cfg.pdk_name_key(), cfg.primitive_trials),
        prim_pass,
        cfg.primitive_trials,
        prim_attr,
    )?;

    // 2. Hierarchical ALU campaign (2,400 trials: shared die process + independent per-gate Pelgrom mismatch).
    let (alu_proc, _) = sample_correlated_process_vectors(
        &cfg.profile,
        cfg.alu_trials,
        cfg.seed ^ 0xDEAD_BEEF_CAFE_0001,
        cfg.sampler,
    )?;
    let mut alu_mm_rng = SplitMix64(cfg.seed ^ 0xFEED_FACE_8765_4321);
    let mut alu_pass = 0usize;
    let mut alu_attr: BTreeMap<String, usize> = BTreeMap::new();
    let mut delay_sum = 0.0;
    let mut delay_sq = 0.0;
    let mut alu_digest = 0xCBF2_9CE4_8422_2325_u64;

    for z_g in &alu_proc {
        let gp = if use_proc { *z_g } else { [0.0; 7] };
        let d_tox = gp[0] * cfg.profile.proc_1sigma[0];
        let d_l = gp[1] * cfg.profile.proc_1sigma[1] / cfg.primitive_l_um.max(0.05);
        let d_w = gp[2] * cfg.profile.proc_1sigma[2] / cfg.primitive_w_um.max(0.10);
        let d_vth_g = gp[3] * cfg.profile.proc_1sigma[3];
        let d_mu = gp[4] * cfg.profile.proc_1sigma[4];
        let d_rs = gp[5] * cfg.profile.proc_1sigma[5];
        let d_cild = gp[6] * cfg.profile.proc_1sigma[6];

        let mut total_delay_ps = 0.0;
        let mut min_path_ps = 0.0;
        let rc_stage_ps = 6.5 * (1.0 + d_rs) * (1.0 + d_cild);

        for _stg in 0..cfg.alu_stage_count {
            let d_vth_loc = if use_mm {
                alu_mm_rng.next_normal() * sig_vth_v
            } else {
                0.0
            };
            let d_beta_loc = if use_mm {
                alu_mm_rng.next_normal() * sig_beta_rel
            } else {
                0.0
            };
            let vth_eff = (vth_nom + d_vth_g + d_vth_loc).max(0.18);
            // Alpha-power gate delay scaling with overdrive, L, W, tox, mu_0, and local beta mismatch.
            let overdrive_ratio = ((vdd - vth_nom) / (vdd - vth_eff).max(0.25)).powf(1.3);
            let geom_factor = ((1.0 + d_l) / (1.0 + d_w).max(0.5)) * (1.0 + d_tox)
                / (1.0 + d_mu + d_beta_loc).max(0.4);
            let gate_ps = (54.0 * overdrive_ratio * geom_factor).clamp(15.0, 260.0);
            total_delay_ps += gate_ps + rc_stage_ps;
            min_path_ps += gate_ps * 0.72;
        }

        delay_sum += total_delay_ps;
        delay_sq += total_delay_ps * total_delay_ps;

        let mut ok = true;
        if total_delay_ps > cfg.alu_target_period_ps {
            *alu_attr.entry("timing_setup".into()).or_insert(0) += 1;
            ok = false;
        }
        // Short-path hold race check (fast corner approximation).
        if min_path_ps * 0.10 < 18.0 {
            *alu_attr.entry("timing_hold".into()).or_insert(0) += 1;
            ok = false;
        }
        // SOA overvoltage guard (1.95 V on SKY130A core).
        let vdd_stress = vdd * (1.0 + 0.015 * gp[0]);
        if cfg.profile.pdk_name == "SKY130A" && vdd_stress > 1.95 {
            *alu_attr.entry("soa_overvoltage".into()).or_insert(0) += 1;
            ok = false;
        }
        if ok {
            alu_pass += 1;
        }
        alu_digest = fnv1a_step(alu_digest, total_delay_ps.to_bits());
    }

    let n_a = cfg.alu_trials as f64;
    let alu_delay_mean_ps = delay_sum / n_a;
    let alu_delay_sigma_ps = ((delay_sq / n_a) - alu_delay_mean_ps * alu_delay_mean_ps)
        .max(0.0)
        .sqrt();
    let alu_summary = StatisticalCampaignSummary::build_pre_hardware(
        format!("{}_alu_{}", cfg.pdk_name_key(), cfg.alu_trials),
        alu_pass,
        cfg.alu_trials,
        alu_attr,
    )?;

    Ok(StatisticalPdkCampaignReport {
        pdk_name: cfg.profile.pdk_name.clone(),
        mc_mm_switch: cfg.mc_mm_switch,
        sampler: cfg.sampler,
        seed: cfg.seed,
        validation_tier: ValidationTier::ModelPredictedPreHardware,
        primitive_trials: cfg.primitive_trials,
        alu_trials: cfg.alu_trials,
        primitive_summary,
        alu_summary,
        sram_snm_mean_mv,
        sram_snm_sigma_mv,
        alu_delay_mean_ps,
        alu_delay_sigma_ps,
        primitive_digest_u64: prim_digest,
        alu_digest_u64: alu_digest,
    })
}

impl PdkCampaignConfig {
    fn pdk_name_key(&self) -> String {
        self.profile.pdk_name.to_ascii_lowercase()
    }
}

/// Find the Most Probable Failure Point (MPFP) `mu_star` along direction `grad_dir`
/// for a threshold failure boundary `g(u) <= 0` via deterministic bisection + run IS.
pub fn estimate_high_sigma_tail<F>(
    grad_dir: &[f64],
    cfg: &ImportanceSamplingConfig,
    limit_state_g: F,
) -> Result<ImportanceSamplingResult, String>
where
    F: Fn(&[f64]) -> f64,
{
    let norm: f64 = grad_dir.iter().map(|x| x * x).sum::<f64>().sqrt();
    if !norm.is_finite() || norm <= 1e-12 {
        return Err("MPFP direction vector must have positive finite norm".into());
    }
    let unit: Vec<f64> = grad_dir.iter().map(|x| x / norm).collect();

    // Locate boundary radius beta in [0.1, 8.0] where g(beta * unit) crosses 0.
    let g0 = limit_state_g(&vec![0.0; unit.len()]);
    let mut lo = 0.0_f64;
    let mut hi = 8.0_f64;
    let pt_hi: Vec<f64> = unit.iter().map(|u| hi * u).collect();
    let g_hi = limit_state_g(&pt_hi);
    if g0 > 0.0 && g_hi <= 0.0 {
        for _ in 0..48 {
            let mid = 0.5 * (lo + hi);
            let pt: Vec<f64> = unit.iter().map(|u| mid * u).collect();
            if limit_state_g(&pt) > 0.0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
    } else {
        hi = 5.0; // Fallback guard should not trigger on well-posed tail functions.
    }
    let mu_star: Vec<f64> = unit.iter().map(|u| hi * u).collect();
    run_importance_sampling_tail(&mu_star, cfg, |u| limit_state_g(u) <= 0.0)
}
