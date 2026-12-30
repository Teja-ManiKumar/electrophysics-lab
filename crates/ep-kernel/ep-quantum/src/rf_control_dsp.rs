//! TODO V3-071 — RF Control Electronics, Multiplexed Readout DSP & Feedback Latency Physics.
//!
//! Covers the full room-temperature-to-cryo superconducting control and readout signal chain:
//! - Transmit chain: fixed-point AWG/DAC quantization (12–16+ bit, ENOB, static INL/DNL),
//!   Nyquist windowed-sinc reconstruction filtering, IQ mixer amplitude/phase imbalance,
//!   DC LO leakage, memoryless 3rd-order intermodulation (`IIP3` / IMD3 spurs), and
//!   frequency-dependent cryogenic coaxial attenuation & dispersion linked to `cryo_stack`.
//! - Receive chain: 3-state (`|0>`, `|1>`, `|2>`) dispersive cavity IQ ring-up response,
//!   JPA/TWPA + 4K HEMT + room-temp LNA Friis noise cascade enforcing the Caves quantum limit
//!   (`n_add >= 0.5` / `T_{N,eff} >= h*f / (2*k_B)` for phase-insensitive amplification),
//!   ADC quantization, M-channel Kaiser Polyphase Filter Bank (PFB) + per-channel DDC
//!   channelizer, matched-filter integration, and LDA/QDA/Bayesian 3-state discriminator.
//! - Optimal readout duration sweep minimizing combined separation + `T_1`-decay error.
//! - Cycle-exact real-time FPGA feedback latency pipeline -> `p_idle = 1 - exp(-t_fb / T_1)`.
//!
//! Pure Rust, `#![forbid(unsafe_code)]`, deterministic `SplitMix64`, `wasm32`-compatible.

use crate::cryo_stack::{
    analyze_cryo_drive_line, bose_einstein_photons, rf_link_caves_floor_k, CryoDriveLineConfig,
    CryoDriveLineReport, IqMixerImbalance, BOLTZMANN_KB_JK, PLANCK_H_JS,
};
use crate::open_system::fft_radix2;
use crate::qobj::QComplex;
use crate::trajectory_sim::SplitMix64;
use serde::{Deserialize, Serialize};
use std::f64::consts::{PI, SQRT_2, TAU};

const SPEED_OF_LIGHT_M_S: f64 = 299_792_458.0;

// ---------------------------------------------------------------------------
// Deterministic Gaussian sampling & high-precision erfc
// ---------------------------------------------------------------------------

#[inline]
fn next_standard_normal(rng: &mut SplitMix64) -> (f64, f64) {
    let u1 = rng.next_f64().clamp(1e-15, 1.0);
    let u2 = rng.next_f64();
    let r = (-2.0 * u1.ln()).sqrt();
    let th = TAU * u2;
    (r * th.cos(), r * th.sin())
}

/// Modified Bessel function `I_0(x)` via convergent power series (accurate to `< 1e-15` for `|x| <= 15`).
fn bessel_i0(x: f64) -> f64 {
    let half_sq = 0.25 * x * x;
    let mut term = 1.0;
    let mut sum = 1.0;
    for k in 1..=40 {
        let kf = k as f64;
        term *= half_sq / (kf * kf);
        sum += term;
        if term < sum * 1e-16 {
            break;
        }
    }
    sum
}

/// High-precision complementary error function `erfc(x)` for `x >= 0`.
fn erfc_pos(x: f64) -> f64 {
    if !x.is_finite() {
        return if x.is_sign_positive() { 0.0 } else { 2.0 };
    }
    if x <= 0.0 {
        return 1.0;
    }
    if x > 26.5 {
        return 0.0;
    }
    if x < 2.0 {
        // Power series for erf(x) = (2/sqrt(pi)) * x * sum_{n>=0} (-x^2)^n / (n! (2n+1))
        let x2 = x * x;
        let mut term = 1.0;
        let mut sum = 1.0;
        for n in 1..=60 {
            term *= -x2 / (n as f64);
            let add = term / ((2 * n + 1) as f64);
            sum += add;
            if add.abs() < 1e-16 * sum.abs() {
                break;
            }
        }
        let erf = (2.0 / PI.sqrt()) * x * sum;
        (1.0 - erf).clamp(0.0, 1.0)
    } else {
        // Modified Lentz continued fraction for exp(x^2) * sqrt(pi) * erfc(x)
        let mut b = x;
        let mut c = 1.0e300;
        let mut d = 1.0 / b;
        let mut h = d;
        for i in 1..=80 {
            let a = -0.5 * (i as f64);
            b = x;
            d = a * d + b;
            if d.abs() < 1e-300 {
                d = 1e-300;
            }
            c = b + a / c;
            if c.abs() < 1e-300 {
                c = 1e-300;
            }
            d = 1.0 / d;
            let delta = c * d;
            h *= delta;
            if (delta - 1.0).abs() < 1e-15 {
                break;
            }
        }
        let inv_sqrt_pi = 1.0 / PI.sqrt();
        ((-x * x).exp() * inv_sqrt_pi * h).clamp(0.0, 1.0)
    }
}

// ---------------------------------------------------------------------------
// 1. Transmit Chain: AWG/DAC Quantization, Nyquist Filter, IQ Mixer & Coax
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DacConfig {
    pub bits: u8,
    pub enob: f64,
    pub inl_lsb: f64,
    pub dnl_lsb: f64,
    pub full_scale_v: f64,
    pub sample_rate_hz: f64,
}

impl DacConfig {
    pub fn validate(&self, role: &str) -> Result<(), String> {
        if self.bits == 0 || self.bits > 20 {
            return Err(format!("{role} bits must be in 1..=20, got {}", self.bits));
        }
        if !self.enob.is_finite() || self.enob <= 0.0 || self.enob > (self.bits as f64) + 1e-9 {
            return Err(format!(
                "{role} enob ({}) must be finite in (0, bits={}]",
                self.enob, self.bits
            ));
        }
        if !self.inl_lsb.is_finite() || self.inl_lsb < 0.0 {
            return Err(format!("{role} inl_lsb must be finite and >= 0"));
        }
        if !self.dnl_lsb.is_finite() || self.dnl_lsb < 0.0 {
            return Err(format!("{role} dnl_lsb must be finite and >= 0"));
        }
        if !self.full_scale_v.is_finite() || self.full_scale_v <= 0.0 {
            return Err(format!("{role} full_scale_v must be finite and > 0"));
        }
        if !self.sample_rate_hz.is_finite() || self.sample_rate_hz <= 0.0 {
            return Err(format!("{role} sample_rate_hz must be finite and > 0"));
        }
        Ok(())
    }
}

pub type AdcConfig = DacConfig;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuantizationReport {
    pub samples: Vec<f64>,
    pub realized_sqnr_db: f64,
    pub realized_enob: f64,
    pub peak_inl_lsb: f64,
    pub peak_dnl_lsb: f64,
    pub noise_rms_v: f64,
}

fn quantize_converter(
    cfg: &DacConfig,
    role: &str,
    signal: &[f64],
    seed: u64,
) -> Result<QuantizationReport, String> {
    cfg.validate(role)?;
    if signal.is_empty() {
        return Err(format!("{role} input signal must be non-empty"));
    }
    let levels = (1u64 << cfg.bits) as f64;
    let half_levels = 0.5 * levels;
    let lsb_v = (2.0 * cfg.full_scale_v) / levels;

    // Additional white thermal/clock-jitter noise matching ENOB shortfall below ideal bits.
    let ideal_noise_var = (lsb_v * lsb_v) / 12.0;
    let enob_levels = 2.0_f64.powf(cfg.enob);
    let enob_lsb_v = (2.0 * cfg.full_scale_v) / enob_levels;
    let total_enob_var = (enob_lsb_v * enob_lsb_v) / 12.0;
    let extra_noise_sigma = (total_enob_var - ideal_noise_var).max(0.0).sqrt();

    let mut rng = SplitMix64::new(seed);
    let mut out = Vec::with_capacity(signal.len());
    let mut sig_pow = 0.0_f64;
    let mut err_pow = 0.0_f64;
    let mut peak_inl_lsb = 0.0_f64;
    let mut peak_dnl_lsb = 0.0_f64;

    for &x in signal {
        if !x.is_finite() {
            return Err(format!("{role} received non-finite input sample"));
        }
        let norm = (x / cfg.full_scale_v).clamp(-1.0, 1.0);
        // Ideal bipolar code in [0, levels - 1]
        let ideal_code = ((norm + 1.0) * half_levels - 0.5).clamp(0.0, levels - 1.0);
        let k = ideal_code.round();
        let u = (k / (levels - 1.0).max(1.0)) * 2.0 - 1.0;

        // Smooth integral nonlinearity bow + subtle 2nd harmonic distortion
        let inl_curve = cfg.inl_lsb * (0.75 * (PI * u).sin() + 0.25 * (2.0 * PI * u).sin());
        // Deterministic per-code differential nonlinearity step modulation (zero-mean)
        let code_idx = k as u64;
        let dnl_sign = if (code_idx & 1) == 0 { 1.0 } else { -1.0 };
        let dnl_mod = cfg.dnl_lsb * dnl_sign * (0.5 + 0.5 * (0.37 * (code_idx as f64)).cos());

        peak_inl_lsb = peak_inl_lsb.max(inl_curve.abs());
        peak_dnl_lsb = peak_dnl_lsb.max(dnl_mod.abs());

        let (g, _) = if extra_noise_sigma > 0.0 {
            next_standard_normal(&mut rng)
        } else {
            (0.0, 0.0)
        };
        let ideal_recon = ((k + 0.5) / half_levels - 1.0) * cfg.full_scale_v;
        let q = (ideal_recon + (inl_curve + dnl_mod) * lsb_v + extra_noise_sigma * g)
            .clamp(-cfg.full_scale_v, cfg.full_scale_v);
        out.push(q);
        sig_pow += x * x;
        let e = q - x;
        err_pow += e * e;
    }

    let n = signal.len() as f64;
    let sig_rms = (sig_pow / n).sqrt().max(1e-18);
    let err_rms = (err_pow / n).sqrt().max(1e-18);
    let sqnr_db = 20.0 * (sig_rms / err_rms).log10();
    // Reference ENOB accounting for signal amplitude backoff relative to full scale:
    let full_scale_rms = cfg.full_scale_v / SQRT_2;
    let backoff_db = 20.0 * (full_scale_rms / sig_rms).log10();
    let realized_enob = ((sqnr_db + backoff_db - 1.76) / 6.02).max(0.0);

    Ok(QuantizationReport {
        samples: out,
        realized_sqnr_db: sqnr_db,
        realized_enob,
        peak_inl_lsb,
        peak_dnl_lsb,
        noise_rms_v: err_rms,
    })
}

pub fn quantize_dac_signal(
    cfg: &DacConfig,
    signal: &[f64],
    seed: u64,
) -> Result<QuantizationReport, String> {
    quantize_converter(cfg, "DAC", signal, seed)
}

pub fn quantize_adc_signal(
    cfg: &AdcConfig,
    signal: &[f64],
    seed: u64,
) -> Result<QuantizationReport, String> {
    quantize_converter(cfg, "ADC", signal, seed)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NyquistFilterConfig {
    pub sample_rate_hz: f64,
    pub cutoff_hz: f64,
    pub order: usize,
    pub num_taps: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NyquistFilterReport {
    pub taps: Vec<f64>,
    pub filtered: Vec<f64>,
    pub stopband_rejection_db: f64,
}

/// Apply a Kaiser-windowed-sinc Nyquist image reconstruction FIR filter (zero-phase trimmed
/// linear-phase response) and measure stopband rejection above `cutoff_hz`.
pub fn apply_nyquist_reconstruction_filter(
    cfg: &NyquistFilterConfig,
    signal: &[f64],
) -> Result<NyquistFilterReport, String> {
    if !cfg.sample_rate_hz.is_finite() || cfg.sample_rate_hz <= 0.0 {
        return Err("Nyquist filter sample_rate_hz must be finite and > 0".into());
    }
    if !cfg.cutoff_hz.is_finite()
        || cfg.cutoff_hz <= 0.0
        || cfg.cutoff_hz >= 0.5 * cfg.sample_rate_hz
    {
        return Err("Nyquist filter cutoff_hz must lie strictly inside (0, fs/2)".into());
    }
    if cfg.order == 0 || cfg.num_taps < 5 {
        return Err("Nyquist filter requires order >= 1 and num_taps >= 5".into());
    }
    if signal.is_empty() {
        return Err("Nyquist filter input signal must be non-empty".into());
    }
    let m = cfg.num_taps;
    let fc_norm = cfg.cutoff_hz / cfg.sample_rate_hz;
    let beta = 7.5 + (cfg.order.min(8) as f64) * 0.5;
    let denom = bessel_i0(beta);
    let center = 0.5 * ((m - 1) as f64);
    let mut taps = Vec::with_capacity(m);
    let mut sum = 0.0;
    for n in 0..m {
        let d = (n as f64) - center;
        let sinc = if d.abs() < 1e-12 {
            2.0 * fc_norm
        } else {
            (TAU * fc_norm * d).sin() / (PI * d)
        };
        let u = if center > 0.0 {
            ((n as f64) - center) / center
        } else {
            0.0
        };
        let win = bessel_i0(beta * (1.0 - u * u).max(0.0).sqrt()) / denom;
        let w = sinc * win;
        taps.push(w);
        sum += w;
    }
    if sum.abs() > 1e-15 {
        for t in &mut taps {
            *t /= sum;
        }
    }

    let delay = m / 2;
    let mut filtered = Vec::with_capacity(signal.len());
    for i in 0..signal.len() {
        let mut acc = 0.0;
        for (k, &h) in taps.iter().enumerate() {
            let idx_signed = (i + delay) as isize - (k as isize);
            if idx_signed >= 0 && (idx_signed as usize) < signal.len() {
                acc += h * signal[idx_signed as usize];
            }
        }
        filtered.push(acc);
    }

    // Measure FIR magnitude response at passband DC vs stopband image (0.8 * fs/2 or 1.6 * fc)
    let f_stop = (2.2 * cfg.cutoff_hz).min(0.45 * cfg.sample_rate_hz);
    let mag_at = |f_hz: f64| -> f64 {
        let w = TAU * f_hz / cfg.sample_rate_hz;
        let mut re = 0.0;
        let mut im = 0.0;
        for (n, &h) in taps.iter().enumerate() {
            let ang = w * (n as f64);
            re += h * ang.cos();
            im -= h * ang.sin();
        }
        (re * re + im * im).sqrt()
    };
    let mag_pb = mag_at(0.1 * cfg.cutoff_hz).max(1e-18);
    let mag_sb = mag_at(f_stop).max(1e-18);
    let stopband_rejection_db = 20.0 * (mag_pb / mag_sb).log10();

    Ok(NyquistFilterReport {
        taps,
        filtered,
        stopband_rejection_db,
    })
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RfIqMixerConfig {
    pub imbalance: IqMixerImbalance,
    pub lo_leakage_dbc: f64,
    pub iip3_dbm: f64,
    pub small_signal_gain_db: f64,
    pub r_load_ohm: f64,
}

impl RfIqMixerConfig {
    /// Construct from engineering units `(alpha_db, phi_deg)` directly into `IqMixerImbalance`.
    pub fn from_db_deg(
        alpha_db: f64,
        phi_deg: f64,
        lo_leakage_dbc: f64,
        iip3_dbm: f64,
        small_signal_gain_db: f64,
        r_load_ohm: f64,
    ) -> Self {
        let gain_mismatch = 10.0_f64.powf(alpha_db / 20.0) - 1.0;
        let phase_skew_rad = phi_deg.to_radians();
        let dc_mag = 10.0_f64.powf(lo_leakage_dbc / 20.0);
        Self {
            imbalance: IqMixerImbalance {
                gain_mismatch,
                phase_skew_rad,
                dc_offset_i: dc_mag / SQRT_2,
                dc_offset_q: -dc_mag / SQRT_2,
            },
            lo_leakage_dbc,
            iip3_dbm,
            small_signal_gain_db,
            r_load_ohm,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IqMixerImd3Report {
    pub fundamental_power_dbm: f64,
    pub imd3_power_dbm: f64,
    pub analytic_imd3_dbm: f64,
    pub image_rejection_db: f64,
    pub lo_leakage_dbc: f64,
}

/// Evaluate memoryless 3rd-order IQ mixer nonlinearity `y = g_1 x + g_3 x^3` with exact two-tone
/// IMD3 extraction at `2*f1 - f2` and `2*f2 - f1`, plus sideband image rejection from `IqMixerImbalance`.
pub fn evaluate_rf_iq_mixer_imd3(
    cfg: &RfIqMixerConfig,
    p_in_per_tone_dbm: f64,
    f1_hz: f64,
    f2_hz: f64,
    sample_rate_hz: f64,
    n_samples: usize,
) -> Result<IqMixerImd3Report, String> {
    if !sample_rate_hz.is_finite() || sample_rate_hz <= 0.0 {
        return Err("mixer sample_rate_hz must be finite and > 0".into());
    }
    if !cfg.r_load_ohm.is_finite() || cfg.r_load_ohm <= 0.0 {
        return Err("mixer r_load_ohm must be finite and > 0".into());
    }
    if !cfg.iip3_dbm.is_finite() || !p_in_per_tone_dbm.is_finite() {
        return Err("mixer power levels must be finite".into());
    }
    if n_samples < 64 || !n_samples.is_power_of_two() {
        return Err("mixer IMD3 FFT requires power-of-two n_samples >= 64".into());
    }
    // Snap tones to exact DFT bins to eliminate spectral leakage in two-tone IMD3 measurement.
    let bin_w = sample_rate_hz / (n_samples as f64);
    let k1 = (f1_hz / bin_w).round().max(1.0) as usize;
    let k2 = (f2_hz / bin_w).round().max(2.0) as usize;
    if k1 == k2 {
        return Err("two-tone IMD3 requires distinct tone bins".into());
    }
    let k_imd_lo = (2 * k1 as isize - k2 as isize).unsigned_abs();
    let k_imd_hi = 2 * k2 - k1;
    if k_imd_hi >= n_samples / 2 {
        return Err("IMD3 upper product exceeds Nyquist fs/2".into());
    }

    let p_in_w = 1e-3 * 10.0_f64.powf(p_in_per_tone_dbm / 10.0);
    let amp_v = (2.0 * cfg.r_load_ohm * p_in_w).sqrt();
    let p_iip3_w = 1e-3 * 10.0_f64.powf(cfg.iip3_dbm / 10.0);
    let a_ip3_v = (2.0 * cfg.r_load_ohm * p_iip3_w).sqrt();

    let g1 = 10.0_f64.powf(cfg.small_signal_gain_db / 20.0);
    // Exact third-order intercept relation: (3/4) * |g3| * A_ip3^3 = |g1| * A_ip3
    let g3 = -(4.0 / 3.0) * g1 / (a_ip3_v * a_ip3_v);

    let f1_c = (k1 as f64) * bin_w;
    let f2_c = (k2 as f64) * bin_w;
    let mut spec = Vec::with_capacity(n_samples);
    for n in 0..n_samples {
        let t = (n as f64) / sample_rate_hz;
        let x = amp_v * ((TAU * f1_c * t).cos() + (TAU * f2_c * t).cos());
        let y = g1 * x + g3 * x * x * x;
        spec.push(QComplex::new(y, 0.0));
    }
    fft_radix2(&mut spec, false)?;

    let bin_power_dbm = |k: usize| -> f64 {
        let mag_peak_v = 2.0 * spec[k].abs() / (n_samples as f64);
        let p_w = (mag_peak_v * mag_peak_v) / (2.0 * cfg.r_load_ohm);
        10.0 * (p_w.max(1e-30) / 1e-3).log10()
    };

    let p_fund = bin_power_dbm(k1);
    let p_imd = 0.5 * (bin_power_dbm(k_imd_lo) + bin_power_dbm(k_imd_hi));
    let analytic_imd3_dbm = 3.0 * p_in_per_tone_dbm - 2.0 * cfg.iip3_dbm + cfg.small_signal_gain_db;

    Ok(IqMixerImd3Report {
        fundamental_power_dbm: p_fund,
        imd3_power_dbm: p_imd,
        analytic_imd3_dbm,
        image_rejection_db: cfg.imbalance.image_rejection_db(),
        lo_leakage_dbc: cfg.lo_leakage_dbc,
    })
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CryoCoaxConfig {
    pub length_m: f64,
    pub skin_coeff_db_per_m_sqrt_ghz: f64,
    pub diel_coeff_db_per_m_ghz: f64,
    pub eff_permittivity: f64,
    pub dispersion_ps_per_ghz_m: f64,
    pub ref_freq_hz: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CryoCoaxReport {
    pub freqs_hz: Vec<f64>,
    pub attenuation_db_per_freq: Vec<f64>,
    pub group_delay_ns_per_freq: Vec<f64>,
    pub cryo_drive_report: Option<CryoDriveLineReport>,
}

/// Evaluate skin-effect (`sqrt(f)`) + dielectric (`f`) cryogenic coax loss and group-delay
/// dispersion, optionally coupled with `cryo_stack::analyze_cryo_drive_line`.
pub fn analyze_cryo_coax_channel(
    cfg: &CryoCoaxConfig,
    freqs_hz: &[f64],
    cryo_drive: Option<&CryoDriveLineConfig>,
) -> Result<CryoCoaxReport, String> {
    if !cfg.length_m.is_finite() || cfg.length_m <= 0.0 {
        return Err("coax length_m must be finite and > 0".into());
    }
    if !cfg.eff_permittivity.is_finite() || cfg.eff_permittivity < 1.0 {
        return Err("coax eff_permittivity must be finite and >= 1.0".into());
    }
    if freqs_hz.is_empty() {
        return Err("coax frequency sweep must be non-empty".into());
    }
    let base_delay_ns = (cfg.length_m * cfg.eff_permittivity.sqrt() / SPEED_OF_LIGHT_M_S) * 1e9;
    let f_ref_ghz = cfg.ref_freq_hz * 1e-9;
    let mut att = Vec::with_capacity(freqs_hz.len());
    let mut gd = Vec::with_capacity(freqs_hz.len());
    for &f in freqs_hz {
        if !f.is_finite() || f <= 0.0 {
            return Err("coax frequency must be finite and > 0".into());
        }
        let f_ghz = f * 1e-9;
        let alpha_db = cfg.length_m
            * (cfg.skin_coeff_db_per_m_sqrt_ghz * f_ghz.sqrt()
                + cfg.diel_coeff_db_per_m_ghz * f_ghz);
        att.push(alpha_db);
        let tau_ns = base_delay_ns
            + (cfg.dispersion_ps_per_ghz_m * cfg.length_m * 1e-3) * (f_ghz - f_ref_ghz);
        gd.push(tau_ns.max(0.0));
    }
    let cryo_drive_report = match cryo_drive {
        Some(dc) => Some(analyze_cryo_drive_line(dc)?),
        None => None,
    };
    Ok(CryoCoaxReport {
        freqs_hz: freqs_hz.to_vec(),
        attenuation_db_per_freq: att,
        group_delay_ns_per_freq: gd,
        cryo_drive_report,
    })
}

// ---------------------------------------------------------------------------
// 2. Quantum-Limited Amplifier Cascade (Friis + Caves Bound)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AmpCascadeConfig {
    pub freq_hz: f64,
    pub phase_sensitive: bool,
    pub pa_gain_db: f64,
    pub pa_n_add_photons: f64,
    pub hemt_gain_db: f64,
    pub hemt_noise_temp_k: f64,
    pub rt_lna_noise_temp_k: f64,
    pub ambient_mxc_temp_k: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AmpCascadeReport {
    pub caves_quantum_limit_k: f64,
    pub pa_noise_temp_k: f64,
    pub system_noise_temp_k: f64,
    pub n_total_referred_photons: f64,
    pub total_quantum_efficiency: f64,
    pub total_gain_db: f64,
}

/// Evaluate Friis cascaded amplifier noise temperature (`JPA/TWPA -> 4K HEMT -> RT LNA`) and
/// total quantum efficiency, **failing closed** if phase-insensitive amplification violates
/// the Caves quantum limit (`n_add < 0.5`).
pub fn evaluate_amp_cascade(cfg: &AmpCascadeConfig) -> Result<AmpCascadeReport, String> {
    if !cfg.freq_hz.is_finite() || cfg.freq_hz <= 0.0 {
        return Err("amp cascade freq_hz must be finite and > 0".into());
    }
    if !cfg.pa_n_add_photons.is_finite() || cfg.pa_n_add_photons < 0.0 {
        return Err("pa_n_add_photons must be finite and >= 0".into());
    }
    if !cfg.phase_sensitive && cfg.pa_n_add_photons < 0.5 - 1e-12 {
        return Err(format!(
            "Caves quantum limit violation: phase-insensitive amplification requires n_add >= 0.5 photons (got {:.4})",
            cfg.pa_n_add_photons
        ));
    }
    if !cfg.hemt_noise_temp_k.is_finite()
        || cfg.hemt_noise_temp_k < 0.0
        || !cfg.rt_lna_noise_temp_k.is_finite()
        || cfg.rt_lna_noise_temp_k < 0.0
        || !cfg.ambient_mxc_temp_k.is_finite()
        || cfg.ambient_mxc_temp_k <= 0.0
    {
        return Err("invalid amplifier noise temperature parameters".into());
    }

    let g_pa = 10.0_f64.powf(cfg.pa_gain_db / 10.0);
    let g_hemt = 10.0_f64.powf(cfg.hemt_gain_db / 10.0);
    if g_pa <= 0.0 || g_hemt <= 0.0 || !g_pa.is_finite() || !g_hemt.is_finite() {
        return Err("amplifier gains must yield finite positive linear gain".into());
    }

    let hf_over_kb = (PLANCK_H_JS * cfg.freq_hz) / BOLTZMANN_KB_JK;
    let caves_k = rf_link_caves_floor_k(cfg.freq_hz);
    let t_pa = hf_over_kb * cfg.pa_n_add_photons;
    let t_sys = t_pa + cfg.hemt_noise_temp_k / g_pa + cfg.rt_lna_noise_temp_k / (g_pa * g_hemt);

    if !cfg.phase_sensitive && t_sys + 1e-12 < caves_k {
        return Err(format!(
            "Caves quantum limit violation: T_sys={t_sys:.6} K < h*f/(2*k_B)={caves_k:.6} K"
        ));
    }

    let n_th = bose_einstein_photons(cfg.freq_hz, cfg.ambient_mxc_temp_k);
    let n_added_sys = t_sys / hf_over_kb;
    let n_total_referred = 0.5 + n_th + n_added_sys;
    let total_quantum_efficiency = (0.5 / (0.5 + n_added_sys)).clamp(0.0, 1.0);

    Ok(AmpCascadeReport {
        caves_quantum_limit_k: caves_k,
        pa_noise_temp_k: t_pa,
        system_noise_temp_k: t_sys,
        n_total_referred_photons: n_total_referred,
        total_quantum_efficiency,
        total_gain_db: cfg.pa_gain_db + cfg.hemt_gain_db,
    })
}

// ---------------------------------------------------------------------------
// 3. M-Channel Polyphase Filter Bank (PFB) + Fine DDC Channelizer
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PfbConfig {
    pub num_channels: usize,
    pub taps_per_branch: usize,
    pub kaiser_beta: f64,
    pub cutoff_fraction_of_channel: f64,
    pub sample_rate_hz: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PfbChannelizerReport {
    pub num_channels: usize,
    pub num_blocks: usize,
    pub prototype_taps: usize,
    pub channels: Vec<Vec<QComplex>>,
}

/// Build Kaiser-windowed-sinc prototype lowpass FIR for an `M`-channel Polyphase Filter Bank.
/// Normalized so `sum(h) == M`, matching `open_system::fft_radix2(_, true)` scaling (`1/M`).
fn build_pfb_prototype(cfg: &PfbConfig) -> Result<Vec<f64>, String> {
    let m = cfg.num_channels;
    let p = cfg.taps_per_branch;
    if m < 2 || !m.is_power_of_two() {
        return Err(format!(
            "PFB num_channels must be a power of two >= 2, got {m}"
        ));
    }
    if p < 4 {
        return Err(format!("PFB taps_per_branch must be >= 4, got {p}"));
    }
    if !cfg.sample_rate_hz.is_finite() || cfg.sample_rate_hz <= 0.0 {
        return Err("PFB sample_rate_hz must be finite and > 0".into());
    }
    if !cfg.kaiser_beta.is_finite() || cfg.kaiser_beta <= 0.0 {
        return Err("PFB kaiser_beta must be finite and > 0".into());
    }
    if !cfg.cutoff_fraction_of_channel.is_finite()
        || cfg.cutoff_fraction_of_channel <= 0.05
        || cfg.cutoff_fraction_of_channel >= 0.95
    {
        return Err("PFB cutoff_fraction_of_channel must lie in (0.05, 0.95)".into());
    }
    let len = m * p;
    let center = 0.5 * ((len - 1) as f64);
    let fc_norm = cfg.cutoff_fraction_of_channel / (m as f64);
    let i0_beta = bessel_i0(cfg.kaiser_beta);
    let mut h = Vec::with_capacity(len);
    let mut sum = 0.0;
    for n in 0..len {
        let d = (n as f64) - center;
        let sinc = if d.abs() < 1e-12 {
            2.0 * fc_norm
        } else {
            (TAU * fc_norm * d).sin() / (PI * d)
        };
        let u = d / center;
        let win = bessel_i0(cfg.kaiser_beta * (1.0 - u * u).max(0.0).sqrt()) / i0_beta;
        let v = sinc * win;
        h.push(v);
        sum += v;
    }
    let scale = (m as f64) / sum.max(1e-18);
    for v in &mut h {
        *v *= scale;
    }
    Ok(h)
}

/// Critically sampled `M`-channel Polyphase Filter Bank (analysis bank) + per-channel fine DDC
/// mixer separating simultaneous frequency-multiplexed resonator tones.
pub fn run_pfb_channelizer(
    cfg: &PfbConfig,
    input: &[QComplex],
    fine_offsets_hz: &[f64],
) -> Result<PfbChannelizerReport, String> {
    let m = cfg.num_channels;
    let p = cfg.taps_per_branch;
    let h = build_pfb_prototype(cfg)?;
    if fine_offsets_hz.len() != m {
        return Err(format!(
            "PFB fine_offsets_hz length {} != num_channels {m}",
            fine_offsets_hz.len()
        ));
    }
    let n_blocks = input.len() / m;
    if n_blocks == 0 {
        return Err("PFB input shorter than one M-sample block".into());
    }

    let len = m * p;
    let center = 0.5 * ((len - 1) as f64);
    let mut channels: Vec<Vec<QComplex>> = (0..m).map(|_| Vec::with_capacity(n_blocks)).collect();
    let mut frame = vec![QComplex::ZERO; m];

    for blk in 0..n_blocks {
        let n0 = (blk * m) as isize;
        for (r, slot) in frame.iter_mut().enumerate() {
            let mut acc = QComplex::ZERO;
            for tap in 0..p {
                let d = tap * m + r;
                let idx = n0 - (d as isize);
                if idx >= 0 {
                    acc = acc.c_add(input[idx as usize].scale(h[d]));
                }
            }
            *slot = acc;
        }
        // Inverse radix-2 FFT maps e^{+i 2 pi k n / M} cleanly into channel bin k.
        fft_radix2(&mut frame, true)?;

        let eff_sample = (blk * m) as f64 - center;
        let t_eff = eff_sample / cfg.sample_rate_hz;
        for ch in 0..m {
            let df = fine_offsets_hz[ch];
            let z = if df.abs() > 0.0 {
                let ang = -TAU * df * t_eff;
                frame[ch].c_mul(QComplex::new(ang.cos(), ang.sin()))
            } else {
                frame[ch]
            };
            channels[ch].push(z);
        }
    }

    Ok(PfbChannelizerReport {
        num_channels: m,
        num_blocks: n_blocks,
        prototype_taps: len,
        channels,
    })
}

// ---------------------------------------------------------------------------
// 4. Matched-Filter 3-State (|0>/|1>/|2>) Discriminator & Readout Duration Sweep
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscriminatorKind {
    Lda,
    Qda,
    Bayesian,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dispersive3StateParams {
    pub kappa_hz: f64,
    pub chi_hz_per_state: [f64; 3],
    pub drive_detuning_hz: f64,
    pub drive_amplitude: f64,
    pub readout_duration_ns: f64,
    pub noise_sigma: f64,
    pub t1_us: f64,
    pub t1_21_us: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Readout3StateReport {
    pub discriminator: DiscriminatorKind,
    pub state_means_iq: [[f64; 2]; 3],
    /// `confusion_3x3[meas][true]`, columns sum to 1.0.
    pub confusion_3x3: [[f64; 3]; 3],
    pub per_state_fidelity: [f64; 3],
    pub mean_assignment_fidelity: f64,
    pub test_shots_per_state: usize,
}

fn cavity_trajectory_point(p: &Dispersive3StateParams, state: usize, t_s: f64) -> QComplex {
    let half_kappa = 0.5 * TAU * p.kappa_hz;
    let delta = TAU * (p.drive_detuning_hz + p.chi_hz_per_state[state]);
    let denom = QComplex::new(half_kappa, delta);
    let num = QComplex::new(0.0, -TAU * p.drive_amplitude);
    let alpha_ss = num.c_div(denom);
    let decay = (-half_kappa * t_s).exp();
    let ring = QComplex::new(
        1.0 - decay * (delta * t_s).cos(),
        decay * (delta * t_s).sin(),
    );
    alpha_ss.c_mul(ring)
}

fn cov2_inv_det(c: [[f64; 2]; 2]) -> ([[f64; 2]; 2], f64) {
    let c00 = c[0][0] + 1e-6;
    let c11 = c[1][1] + 1e-6;
    let c01 = c[0][1];
    let det = (c00 * c11 - c01 * c01).max(1e-12);
    let inv = [[c11 / det, -c01 / det], [-c01 / det, c00 / det]];
    (inv, det)
}

/// Simulate 3-state (`|0>`, `|1>`, `|2>`) dispersive cavity trajectories with ring-up + `T_1`
/// decay jumps, optimal matched-filter envelope integration, and train/test LDA/QDA/Bayesian
/// state discrimination.
pub fn simulate_3state_readout_discriminator(
    p: &Dispersive3StateParams,
    kind: DiscriminatorKind,
    shots_per_state: usize,
    seed: u64,
) -> Result<Readout3StateReport, String> {
    if !p.kappa_hz.is_finite() || p.kappa_hz <= 0.0 {
        return Err("3-state readout kappa_hz must be finite and > 0".into());
    }
    if !p.readout_duration_ns.is_finite() || p.readout_duration_ns <= 0.0 {
        return Err("3-state readout duration must be finite and > 0".into());
    }
    if !p.noise_sigma.is_finite() || p.noise_sigma <= 0.0 {
        return Err("3-state readout noise_sigma must be finite and > 0".into());
    }
    if !p.t1_us.is_finite() || p.t1_us <= 0.0 || !p.t1_21_us.is_finite() || p.t1_21_us <= 0.0 {
        return Err("3-state readout T1 values must be finite and > 0".into());
    }
    let shots = shots_per_state.max(64);
    let n_steps = 32usize;
    let t_ro_s = p.readout_duration_ns * 1e-9;
    let dt_s = t_ro_s / (n_steps as f64);

    // Precompute noiseless dispersive cavity ring-up trajectories and real matched-filter weights
    // proportional to |mu_1(t) - mu_0(t)| (retaining full 2D IQ separation for 3-state classification).
    let mut traj = [[QComplex::ZERO; 32]; 3];
    let mut weights = [0.0_f64; 32];
    let mut w_norm_sq = 0.0_f64;
    for s in 0..n_steps {
        let t = ((s as f64) + 0.5) * dt_s;
        for (st, row) in traj.iter_mut().enumerate() {
            row[s] = cavity_trajectory_point(p, st, t);
        }
        let w = traj[1][s].c_sub(traj[0][s]).abs();
        weights[s] = w;
        w_norm_sq += w * w;
    }
    let w_norm = w_norm_sq.sqrt().max(1e-18);
    for w in &mut weights {
        *w /= w_norm;
    }
    // Scale integrated signal to normalized cavity amplitude units (unit-norm sum of weights)
    let w_sum: f64 = weights.iter().sum::<f64>().max(1e-18);

    let mut rng = SplitMix64::new(seed);
    let p_10 = 1.0 - (-p.readout_duration_ns * 1e-3 / p.t1_us).exp();
    let p_21 = 1.0 - (-p.readout_duration_ns * 1e-3 / p.t1_21_us).exp();

    let draw_shot = |rng: &mut SplitMix64, true_st: usize| -> [f64; 2] {
        // Optional single mid-readout relaxation jump
        let do_jump =
            (true_st == 1 && rng.next_f64() < p_10) || (true_st == 2 && rng.next_f64() < p_21);
        let jump_step = if do_jump {
            ((rng.next_f64() * (n_steps as f64)) as usize).min(n_steps - 1)
        } else {
            n_steps
        };
        let mut acc = QComplex::ZERO;
        for s in 0..n_steps {
            let cur_st = if s >= jump_step && true_st > 0 {
                true_st - 1
            } else {
                true_st
            };
            acc = acc.c_add(traj[cur_st][s].scale(weights[s]));
        }
        let (gi, gq) = next_standard_normal(rng);
        let eff_sig = p.noise_sigma * (w_sum / (n_steps as f64).sqrt()).max(1e-6);
        let z = acc.scale(1.0 / w_sum);
        [z.re + eff_sig * gi, z.im + eff_sig * gq]
    };

    // Train split (independent from test split)
    let mut train = [
        Vec::with_capacity(shots),
        Vec::with_capacity(shots),
        Vec::with_capacity(shots),
    ];
    let mut means = [[0.0_f64; 2]; 3];
    for st in 0..3 {
        for _ in 0..shots {
            let pt = draw_shot(&mut rng, st);
            means[st][0] += pt[0];
            means[st][1] += pt[1];
            train[st].push(pt);
        }
        means[st][0] /= shots as f64;
        means[st][1] /= shots as f64;
    }

    let mut covs = [[[0.0_f64; 2]; 2]; 3];
    for st in 0..3 {
        for pt in &train[st] {
            let di = pt[0] - means[st][0];
            let dq = pt[1] - means[st][1];
            covs[st][0][0] += di * di;
            covs[st][0][1] += di * dq;
            covs[st][1][0] += di * dq;
            covs[st][1][1] += dq * dq;
        }
        let inv_n = 1.0 / ((shots - 1).max(1) as f64);
        for row in &mut covs[st] {
            for cell in row.iter_mut() {
                *cell *= inv_n;
            }
        }
    }
    let mut pooled = [[0.0_f64; 2]; 2];
    for cov in &covs {
        for r in 0..2 {
            for c in 0..2 {
                pooled[r][c] += cov[r][c] / 3.0;
            }
        }
    }
    let (pooled_inv, _) = cov2_inv_det(pooled);
    let qda_params: Vec<([[f64; 2]; 2], f64)> = covs.iter().map(|&c| cov2_inv_det(c)).collect();

    let classify = |pt: [f64; 2]| -> usize {
        let mut best_k = 0usize;
        let mut best_score = f64::NEG_INFINITY;
        for k in 0..3 {
            let d0 = pt[0] - means[k][0];
            let d1 = pt[1] - means[k][1];
            let score = match kind {
                DiscriminatorKind::Lda => {
                    let q = d0 * (pooled_inv[0][0] * d0 + pooled_inv[0][1] * d1)
                        + d1 * (pooled_inv[1][0] * d0 + pooled_inv[1][1] * d1);
                    -0.5 * q
                }
                DiscriminatorKind::Qda => {
                    let (inv, det) = &qda_params[k];
                    let q = d0 * (inv[0][0] * d0 + inv[0][1] * d1)
                        + d1 * (inv[1][0] * d0 + inv[1][1] * d1);
                    -0.5 * (q + det.ln())
                }
                DiscriminatorKind::Bayesian => {
                    // Gaussian log-likelihood + uniform log prior ln(1/3)
                    let (inv, det) = &qda_params[k];
                    let q = d0 * (inv[0][0] * d0 + inv[0][1] * d1)
                        + d1 * (inv[1][0] * d0 + inv[1][1] * d1);
                    -0.5 * (q + det.ln()) - (3.0_f64).ln()
                }
            };
            if score > best_score {
                best_score = score;
                best_k = k;
            }
        }
        best_k
    };

    let mut counts = [[0usize; 3]; 3];
    for true_st in 0..3 {
        let mut col_counts = [0usize; 3];
        for _ in 0..shots {
            let pt = draw_shot(&mut rng, true_st);
            let pred = classify(pt);
            col_counts[pred] += 1;
        }
        for (dst, &cnt) in counts.iter_mut().zip(col_counts.iter()) {
            dst[true_st] = cnt;
        }
    }
    let mut confusion = [[0.0_f64; 3]; 3];
    for m in 0..3 {
        for t in 0..3 {
            confusion[m][t] = (counts[m][t] as f64) / (shots as f64);
        }
    }
    let per_state = [confusion[0][0], confusion[1][1], confusion[2][2]];
    let mean_fid = (per_state[0] + per_state[1] + per_state[2]) / 3.0;

    Ok(Readout3StateReport {
        discriminator: kind,
        state_means_iq: means,
        confusion_3x3: confusion,
        per_state_fidelity: per_state,
        mean_assignment_fidelity: mean_fid,
        test_shots_per_state: shots,
    })
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadoutDurationSweepConfig {
    pub t_min_ns: f64,
    pub t_max_ns: f64,
    pub num_points: usize,
    pub kappa_hz: f64,
    pub chi_hz: f64,
    pub drive_photons_ss: f64,
    pub t1_us: f64,
    pub system_noise_temp_k: f64,
    pub freq_hz: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadoutDurationPoint {
    pub t_ro_ns: f64,
    pub snr: f64,
    pub separation_error: f64,
    pub t1_decay_error: f64,
    pub total_error: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadoutDurationSweepReport {
    pub optimal_t_ro_ns: f64,
    pub min_total_error: f64,
    pub points: Vec<ReadoutDurationPoint>,
}

/// Sweep dispersive readout integration duration `t_ro`, combining strictly monotonic
/// quantum-noise-limited matched-filter `SNR(t_ro)` separation error
/// `0.5 * erfc(SNR / (2*sqrt(2)))` with `T_1` relaxation decay error to locate `t_ro*`.
pub fn optimize_readout_duration(
    cfg: &ReadoutDurationSweepConfig,
) -> Result<ReadoutDurationSweepReport, String> {
    if !cfg.t_min_ns.is_finite()
        || !cfg.t_max_ns.is_finite()
        || cfg.t_min_ns <= 0.0
        || cfg.t_max_ns <= cfg.t_min_ns
    {
        return Err("readout sweep requires 0 < t_min_ns < t_max_ns".into());
    }
    if cfg.num_points < 3 {
        return Err("readout sweep requires num_points >= 3".into());
    }
    if !cfg.kappa_hz.is_finite()
        || cfg.kappa_hz <= 0.0
        || !cfg.chi_hz.is_finite()
        || cfg.chi_hz.abs() <= 0.0
        || !cfg.drive_photons_ss.is_finite()
        || cfg.drive_photons_ss <= 0.0
        || !cfg.t1_us.is_finite()
        || cfg.t1_us <= 0.0
        || !cfg.system_noise_temp_k.is_finite()
        || cfg.system_noise_temp_k <= 0.0
        || !cfg.freq_hz.is_finite()
        || cfg.freq_hz <= 0.0
    {
        return Err("invalid non-positive or non-finite readout sweep parameters".into());
    }

    let kappa = TAU * cfg.kappa_hz;
    let chi = TAU * cfg.chi_hz;
    let hf_over_kb = (PLANCK_H_JS * cfg.freq_hz) / BOLTZMANN_KB_JK;
    let n_noise_tot = 0.5 + cfg.system_noise_temp_k / hf_over_kb;
    let eta = (0.5 / n_noise_tot).clamp(1e-6, 1.0);
    // Steady-state measurement rate Gamma_m = 4 * kappa * n_bar * (4 chi^2 / (kappa^2 + 4 chi^2))
    let disp_factor = (4.0 * chi * chi) / (kappa * kappa + 4.0 * chi * chi);
    let gamma_meas_ss = 4.0 * eta * kappa * cfg.drive_photons_ss * disp_factor;

    let mut points = Vec::with_capacity(cfg.num_points);
    let mut best_t = cfg.t_min_ns;
    let mut best_err = f64::INFINITY;

    for i in 0..cfg.num_points {
        let frac = (i as f64) / ((cfg.num_points - 1) as f64);
        let t_ro_ns = cfg.t_min_ns + frac * (cfg.t_max_ns - cfg.t_min_ns);
        let t_s = t_ro_ns * 1e-9;

        // Exact integral of (1 - exp(-kappa*t/2))^2 over [0, t_s] for cavity ring-up:
        let x = 0.5 * kappa * t_s;
        let ring_int_s =
            t_s - (4.0 / kappa) * (1.0 - (-x).exp()) + (1.0 / kappa) * (1.0 - (-2.0 * x).exp());
        let snr_sq = (gamma_meas_ss * ring_int_s).max(0.0);
        let snr = snr_sq.sqrt();

        let sep_err = 0.5 * erfc_pos(snr / (2.0 * SQRT_2));
        let t1_err = 0.5 * (1.0 - (-t_ro_ns * 1e-3 / cfg.t1_us).exp());
        let total_err = (sep_err + t1_err - sep_err * t1_err).clamp(0.0, 1.0);

        if total_err < best_err {
            best_err = total_err;
            best_t = t_ro_ns;
        }
        points.push(ReadoutDurationPoint {
            t_ro_ns,
            snr,
            separation_error: sep_err,
            t1_decay_error: t1_err,
            total_error: total_err,
        });
    }

    Ok(ReadoutDurationSweepReport {
        optimal_t_ro_ns: best_t,
        min_total_error: best_err,
        points,
    })
}

// ---------------------------------------------------------------------------
// 5. Real-Time FPGA Feedback Pipeline Latency & Idle Decoherence
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FpgaFeedbackConfig {
    pub ringdown_ns: f64,
    pub coax_flight_ns: f64,
    pub fpga_clk_hz: f64,
    pub adc_cycles: u32,
    pub pfb_cycles: u32,
    pub classifier_cycles: u32,
    pub decoder_cycles: u32,
    pub dac_cycles: u32,
    pub jitter_rms_ns: f64,
    pub t1_us: f64,
    pub t2_us: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FpgaFeedbackReport {
    pub fpga_cycle_period_ns: f64,
    pub total_fpga_cycles: u64,
    pub fpga_pipeline_ns: f64,
    pub total_latency_ns: f64,
    pub worst_case_latency_3sigma_ns: f64,
    pub idle_decoherence_t1_prob: f64,
    pub idle_dephasing_t2_prob: f64,
}

pub fn evaluate_fpga_feedback_latency(
    cfg: &FpgaFeedbackConfig,
) -> Result<FpgaFeedbackReport, String> {
    if !cfg.fpga_clk_hz.is_finite() || cfg.fpga_clk_hz <= 0.0 {
        return Err("FPGA feedback fpga_clk_hz must be finite and > 0".into());
    }
    if !cfg.ringdown_ns.is_finite()
        || cfg.ringdown_ns < 0.0
        || !cfg.coax_flight_ns.is_finite()
        || cfg.coax_flight_ns < 0.0
        || !cfg.jitter_rms_ns.is_finite()
        || cfg.jitter_rms_ns < 0.0
    {
        return Err("FPGA feedback latency components must be finite and >= 0".into());
    }
    if !cfg.t1_us.is_finite() || cfg.t1_us <= 0.0 || !cfg.t2_us.is_finite() || cfg.t2_us <= 0.0 {
        return Err("FPGA feedback T1 and T2 must be finite and > 0".into());
    }

    let cycle_ns = 1e9 / cfg.fpga_clk_hz;
    let total_cycles = u64::from(cfg.adc_cycles)
        + u64::from(cfg.pfb_cycles)
        + u64::from(cfg.classifier_cycles)
        + u64::from(cfg.decoder_cycles)
        + u64::from(cfg.dac_cycles);
    let fpga_pipeline_ns = (total_cycles as f64) * cycle_ns;
    let total_latency_ns = cfg.ringdown_ns + cfg.coax_flight_ns + fpga_pipeline_ns;
    let worst_case_3sigma_ns = total_latency_ns + 3.0 * cfg.jitter_rms_ns;
    let p_idle_t1 = 1.0 - (-total_latency_ns * 1e-3 / cfg.t1_us).exp();
    let p_idle_t2 = 0.5 * (1.0 - (-total_latency_ns * 1e-3 / cfg.t2_us).exp());

    Ok(FpgaFeedbackReport {
        fpga_cycle_period_ns: cycle_ns,
        total_fpga_cycles: total_cycles,
        fpga_pipeline_ns,
        total_latency_ns,
        worst_case_latency_3sigma_ns: worst_case_3sigma_ns,
        idle_decoherence_t1_prob: p_idle_t1,
        idle_dephasing_t2_prob: p_idle_t2,
    })
}

// ---------------------------------------------------------------------------
// 6. End-to-End Preset Summary (IPC / Interactive Inspection)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RfReadoutDspPresetReport {
    pub pfb_num_channels: usize,
    pub pfb_min_isolation_db: f64,
    pub amp_cascade: AmpCascadeReport,
    pub readout_sweep: ReadoutDurationSweepReport,
    pub discriminator_3state: Readout3StateReport,
    pub feedback_latency: FpgaFeedbackReport,
    pub mixer_imd3: IqMixerImd3Report,
}

/// Run the full 8-tone PFB + quantum-limited amplifier cascade + optimal readout duration +
/// 3-state discriminator + FPGA feedback latency summary pipeline.
pub fn build_rf_readout_dsp_preset() -> Result<RfReadoutDspPresetReport, String> {
    let fs_hz = 1.6e9;
    let n_ch = 8usize;
    let n_samples = n_ch * 96;
    let pfb_cfg = PfbConfig {
        num_channels: n_ch,
        taps_per_branch: 16,
        kaiser_beta: 9.5,
        cutoff_fraction_of_channel: 0.42,
        sample_rate_hz: fs_hz,
    };
    let mut min_iso_db = f64::INFINITY;
    for target in 0..n_ch {
        let f_t = (target as f64) * fs_hz / (n_ch as f64);
        let x: Vec<QComplex> = (0..n_samples)
            .map(|n| {
                let ph = TAU * f_t * (n as f64) / fs_hz;
                QComplex::new(ph.cos(), ph.sin())
            })
            .collect();
        let rep = run_pfb_channelizer(&pfb_cfg, &x, &[0.0; 8])?;
        let start = pfb_cfg.taps_per_branch + 4;
        let p_sig = rep.channels[target][start..]
            .iter()
            .map(|z| z.norm_sq())
            .sum::<f64>()
            / ((rep.num_blocks - start) as f64);
        for adj in 0..n_ch {
            if adj == target {
                continue;
            }
            let p_leak = (rep.channels[adj][start..]
                .iter()
                .map(|z| z.norm_sq())
                .sum::<f64>()
                / ((rep.num_blocks - start) as f64))
                .max(1e-18);
            min_iso_db = min_iso_db.min(10.0 * (p_sig / p_leak).log10());
        }
    }

    let freq_hz = 6.5e9;
    let amp_cascade = evaluate_amp_cascade(&AmpCascadeConfig {
        freq_hz,
        phase_sensitive: false,
        pa_gain_db: 20.0,
        pa_n_add_photons: 0.5,
        hemt_gain_db: 35.0,
        hemt_noise_temp_k: 2.2,
        rt_lna_noise_temp_k: 120.0,
        ambient_mxc_temp_k: 0.015,
    })?;
    let readout_sweep = optimize_readout_duration(&ReadoutDurationSweepConfig {
        t_min_ns: 50.0,
        t_max_ns: 4000.0,
        num_points: 60,
        kappa_hz: 2.0e6,
        chi_hz: 1.0e6,
        drive_photons_ss: 4.0,
        t1_us: 35.0,
        system_noise_temp_k: amp_cascade.system_noise_temp_k,
        freq_hz,
    })?;
    let discriminator_3state = simulate_3state_readout_discriminator(
        &Dispersive3StateParams {
            kappa_hz: 3.0e6,
            chi_hz_per_state: [0.0, -3.5e6, -6.5e6],
            drive_detuning_hz: 2.5e6,
            drive_amplitude: 2.2e6,
            readout_duration_ns: readout_sweep.optimal_t_ro_ns,
            noise_sigma: 0.18,
            t1_us: 60.0,
            t1_21_us: 30.0,
        },
        DiscriminatorKind::Bayesian,
        160,
        2071,
    )?;
    let feedback_latency = evaluate_fpga_feedback_latency(&FpgaFeedbackConfig {
        ringdown_ns: 180.0,
        coax_flight_ns: 24.0,
        fpga_clk_hz: 500e6,
        adc_cycles: 16,
        pfb_cycles: 24,
        classifier_cycles: 6,
        decoder_cycles: 32,
        dac_cycles: 14,
        jitter_rms_ns: 1.5,
        t1_us: 40.0,
        t2_us: 30.0,
    })?;
    let mixer_imd3 = evaluate_rf_iq_mixer_imd3(
        &RfIqMixerConfig::from_db_deg(0.35, 2.5, -42.0, 18.0, 0.0, 50.0),
        -20.0,
        10e6,
        12e6,
        400e6,
        1024,
    )?;

    Ok(RfReadoutDspPresetReport {
        pfb_num_channels: n_ch,
        pfb_min_isolation_db: min_iso_db,
        amp_cascade,
        readout_sweep,
        discriminator_3state,
        feedback_latency,
        mixer_imd3,
    })
}
