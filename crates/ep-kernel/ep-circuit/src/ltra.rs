//! TODO V2-1.2 — Causal Lossy Transmission Line (RLC LTRA) Convolution Model.
//!
//! Implements the exact Roychowdhury-Pederson (1991) time-domain two-port
//! convolution formulation for a uniform lossy RLC transmission line (`G = 0`):
//! - Characteristic impedance `Z0 = sqrt(L'/C')`, propagation delay `T = len * sqrt(L'*C')`,
//!   attenuation constant `alpha = R' / (2*L')`, DC series resistance `R_dc = R' * len`.
//! - Overflow-free exponentially scaled modified Bessel functions `I0e(x) = exp(-x) I0(x)`
//!   and `I1e(x) = exp(-x) I1(x)`.
//! - Exact closed-form antiderivatives for `h2(tau)` and `h3(tau)` over arbitrary
//!   variable-timestep intervals, eliminating quadrature drift.
//! - Linear superposition around the DC operating point (`v = v_dc + dv`, `i = i_dc + di`)
//!   for zero spurious startup transient and exact DC steady-state resistance.

use serde::{Deserialize, Serialize};

/// Uniform lossy RLC transmission line (`R'`, `L'`, `C'` per meter, length `len_m`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LossyTline {
    pub label: String,
    pub port1_pos: usize,
    pub port1_neg: usize,
    pub port2_pos: usize,
    pub port2_neg: usize,
    /// Series resistance per unit length (Ohm/m, >= 0).
    pub r_per_m: f64,
    /// Series inductance per unit length (H/m, > 0).
    pub l_per_m: f64,
    /// Shunt capacitance per unit length (F/m, > 0).
    pub c_per_m: f64,
    /// Physical line length (m, > 0).
    pub len_m: f64,
}

impl LossyTline {
    pub fn validate(&self) -> Result<(), String> {
        if !self.r_per_m.is_finite() || self.r_per_m < 0.0 {
            return Err(format!(
                "LossyTline '{}': r_per_m must be finite and >= 0",
                self.label
            ));
        }
        if !self.l_per_m.is_finite() || self.l_per_m <= 0.0 {
            return Err(format!(
                "LossyTline '{}': l_per_m must be finite and > 0",
                self.label
            ));
        }
        if !self.c_per_m.is_finite() || self.c_per_m <= 0.0 {
            return Err(format!(
                "LossyTline '{}': c_per_m must be finite and > 0",
                self.label
            ));
        }
        if !self.len_m.is_finite() || self.len_m <= 0.0 {
            return Err(format!(
                "LossyTline '{}': len_m must be finite and > 0",
                self.label
            ));
        }
        Ok(())
    }

    #[inline]
    pub fn z0_ohm(&self) -> f64 {
        (self.l_per_m / self.c_per_m).sqrt()
    }

    #[inline]
    pub fn delay_s(&self) -> f64 {
        self.len_m * (self.l_per_m * self.c_per_m).sqrt()
    }

    #[inline]
    pub fn alpha_per_s(&self) -> f64 {
        self.r_per_m / (2.0 * self.l_per_m)
    }

    #[inline]
    pub fn r_dc_ohm(&self) -> f64 {
        self.r_per_m * self.len_m
    }
}

/// Companion Norton model for a two-port lossy transmission line at time `t_now`:
/// `i1 = g_eff * v1 + i_hist1`, `i2 = g_eff * v2 + i_hist2`.
#[derive(Debug, Clone, Copy)]
pub struct LtraCompanion {
    pub g_eff: f64,
    pub i_hist1: f64,
    pub i_hist2: f64,
}

/// Stored waveform history (incremental deviations `dv`, `di` from DC operating point).
#[derive(Debug, Clone)]
pub struct LtraHistoryState {
    pub v1_dc: f64,
    pub v2_dc: f64,
    pub i1_dc: f64,
    pub i2_dc: f64,
    pub times: Vec<f64>,
    pub dv1: Vec<f64>,
    pub dv2: Vec<f64>,
    pub di1: Vec<f64>,
    pub di2: Vec<f64>,
}

impl LtraHistoryState {
    pub fn new_dc(v1_dc: f64, v2_dc: f64, i1_dc: f64, i2_dc: f64) -> Self {
        Self {
            v1_dc,
            v2_dc,
            i1_dc,
            i2_dc,
            times: vec![0.0],
            dv1: vec![0.0],
            dv2: vec![0.0],
            di1: vec![0.0],
            di2: vec![0.0],
        }
    }

    pub fn push_sample(&mut self, t_s: f64, v1: f64, v2: f64, i1: f64, i2: f64) {
        self.times.push(t_s);
        self.dv1.push(v1 - self.v1_dc);
        self.dv2.push(v2 - self.v2_dc);
        self.di1.push(i1 - self.i1_dc);
        self.di2.push(i2 - self.i2_dc);
    }
}

/// Exponentially scaled modified Bessel function `exp(-|x|) * I_0(x)` (Abramowitz & Stegun).
#[inline]
pub fn bessel_i0e(x: f64) -> f64 {
    let ax = x.abs();
    if ax < 3.75 {
        let y = (ax / 3.75) * (ax / 3.75);
        let i0 = 1.0
            + y * (3.515_622_9
                + y * (3.089_942_4
                    + y * (1.206_749_2 + y * (0.265_973_2 + y * (0.036_076_8 + y * 0.004_581_3)))));
        (-ax).exp() * i0
    } else {
        let y = 3.75 / ax;
        (1.0 / ax.sqrt())
            * (0.398_942_28
                + y * (0.013_285_92
                    + y * (0.002_253_19
                        + y * (-0.001_575_65
                            + y * (0.009_162_81
                                + y * (-0.020_577_06
                                    + y * (0.026_355_37
                                        + y * (-0.016_476_33 + y * 0.003_923_77))))))))
    }
}

/// Exponentially scaled modified Bessel function `exp(-|x|) * I_1(x)` (Abramowitz & Stegun).
#[inline]
pub fn bessel_i1e(x: f64) -> f64 {
    let ax = x.abs();
    let mag = if ax < 3.75 {
        let y = (ax / 3.75) * (ax / 3.75);
        let i1 = ax
            * (0.5
                + y * (0.878_905_94
                    + y * (0.514_988_69
                        + y * (0.150_849_34
                            + y * (0.026_587_33 + y * (0.003_015_32 + y * 0.000_324_11))))));
        (-ax).exp() * i1
    } else {
        let y = 3.75 / ax;
        (1.0 / ax.sqrt())
            * (0.398_942_28
                + y * (-0.039_880_24
                    + y * (-0.003_620_18
                        + y * (0.001_638_01
                            + y * (-0.010_315_55
                                + y * (0.022_829_67
                                    + y * (-0.028_953_12
                                        + y * (0.017_876_54 - y * 0.004_200_59))))))))
    };
    if x < 0.0 {
        -mag
    } else {
        mag
    }
}

#[inline]
fn h3_integral(alpha: f64, tau_a: f64, tau_b: f64) -> f64 {
    if alpha <= 0.0 || tau_b <= tau_a {
        return 0.0;
    }
    bessel_i0e(alpha * tau_a.max(0.0)) - bessel_i0e(alpha * tau_b.max(0.0))
}

#[inline]
fn h2_antideriv(alpha: f64, delay: f64, tau: f64) -> f64 {
    if tau <= delay {
        return (-alpha * delay).exp();
    }
    let r = (tau * tau - delay * delay).max(0.0).sqrt();
    (-alpha * (tau - r)).exp() * bessel_i0e(alpha * r)
}

#[inline]
fn h2_integral(alpha: f64, delay: f64, tau_a: f64, tau_b: f64) -> f64 {
    if alpha <= 0.0 || tau_b <= tau_a {
        return 0.0;
    }
    h2_antideriv(alpha, delay, tau_b) - h2_antideriv(alpha, delay, tau_a)
}

#[inline]
fn h1_eval(alpha: f64, delay: f64, tau: f64) -> f64 {
    if alpha <= 0.0 || tau < delay {
        return 0.0;
    }
    if tau <= delay + 1e-18 {
        return 0.5 * alpha * alpha * delay * (-alpha * delay).exp();
    }
    let r = (tau * tau - delay * delay).max(0.0).sqrt();
    if r <= 1e-18 {
        return 0.5 * alpha * alpha * delay * (-alpha * delay).exp();
    }
    alpha * delay * (-alpha * (tau - r)).exp() * bessel_i1e(alpha * r) / r
}

fn interp_history(times: &[f64], ys: &[f64], t_q: f64) -> f64 {
    if times.is_empty() || t_q <= times[0] {
        return 0.0;
    }
    let last = times.len() - 1;
    if t_q >= times[last] {
        return ys[last];
    }
    let mut lo = 0usize;
    let mut hi = last;
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if times[mid] <= t_q {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let span = times[hi] - times[lo];
    if span <= 1e-30 {
        ys[lo]
    } else {
        let frac = (t_q - times[lo]) / span;
        ys[lo] + frac * (ys[hi] - ys[lo])
    }
}

/// Evaluate the two-port LTRA Norton companion model at `t_now = t_prev + dt_s`.
pub fn build_ltra_companion(
    line: &LossyTline,
    hist: &LtraHistoryState,
    t_now: f64,
    dt_s: f64,
) -> LtraCompanion {
    let g0 = 1.0 / line.z0_ohm();
    let delay = line.delay_s();
    let alpha = line.alpha_per_s();
    let atten = (-alpha * delay).exp();

    let w3_curr = 0.5 * h3_integral(alpha, 0.0, dt_s);
    let g_eff = g0 * (1.0 - w3_curr);

    let last = hist.times.len().saturating_sub(1);
    let mut c3_v1 = w3_curr * hist.dv1[last];
    let mut c3_v2 = w3_curr * hist.dv2[last];

    for k in 0..last {
        let tau_a = (t_now - hist.times[k + 1]).max(0.0);
        let tau_b = (t_now - hist.times[k]).max(tau_a);
        let w3 = h3_integral(alpha, tau_a, tau_b);
        c3_v1 += w3 * 0.5 * (hist.dv1[k] + hist.dv1[k + 1]);
        c3_v2 += w3 * 0.5 * (hist.dv2[k] + hist.dv2[k + 1]);
    }

    let t_del = t_now - delay;
    let (dv1_d, dv2_d, di1_d, di2_d, c1_i1, c1_i2, c2_v1, c2_v2) = if t_del >= 0.0 {
        let v1_d = interp_history(&hist.times, &hist.dv1, t_del);
        let v2_d = interp_history(&hist.times, &hist.dv2, t_del);
        let i1_d = interp_history(&hist.times, &hist.di1, t_del);
        let i2_d = interp_history(&hist.times, &hist.di2, t_del);

        let mut acc_c1_i1 = 0.0;
        let mut acc_c1_i2 = 0.0;
        let mut acc_c2_v1 = 0.0;
        let mut acc_c2_v2 = 0.0;

        if alpha > 0.0 {
            for k in 0..last {
                if hist.times[k] >= t_del {
                    break;
                }
                let ta = hist.times[k];
                let tb = hist.times[k + 1].min(t_del);
                if tb <= ta {
                    continue;
                }
                let tau_a = (t_now - tb).max(delay);
                let tau_b = (t_now - ta).max(tau_a);
                let w2 = h2_integral(alpha, delay, tau_a, tau_b);
                let w1 = 0.5
                    * (h1_eval(alpha, delay, tau_a) + h1_eval(alpha, delay, tau_b))
                    * (tau_b - tau_a);

                let va1 = interp_history(&hist.times, &hist.dv1, ta);
                let vb1 = interp_history(&hist.times, &hist.dv1, tb);
                let va2 = interp_history(&hist.times, &hist.dv2, ta);
                let vb2 = interp_history(&hist.times, &hist.dv2, tb);
                let ia1 = interp_history(&hist.times, &hist.di1, ta);
                let ib1 = interp_history(&hist.times, &hist.di1, tb);
                let ia2 = interp_history(&hist.times, &hist.di2, ta);
                let ib2 = interp_history(&hist.times, &hist.di2, tb);

                acc_c2_v1 += w2 * 0.5 * (va1 + vb1);
                acc_c2_v2 += w2 * 0.5 * (va2 + vb2);
                acc_c1_i1 += w1 * 0.5 * (ia1 + ib1);
                acc_c1_i2 += w1 * 0.5 * (ia2 + ib2);
            }
        }
        (
            v1_d, v2_d, i1_d, i2_d, acc_c1_i1, acc_c1_i2, acc_c2_v1, acc_c2_v2,
        )
    } else {
        (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0)
    };

    // Incremental history currents: di1 = g_eff * dv1 + dih1
    let dih1 = -g0 * c3_v1 - atten * di2_d - c1_i2 - g0 * atten * dv2_d - g0 * c2_v2;
    let dih2 = -g0 * c3_v2 - atten * di1_d - c1_i1 - g0 * atten * dv1_d - g0 * c2_v1;

    // Shift back to total variables: i1 = i1_dc + g_eff * (v1 - v1_dc) + dih1
    LtraCompanion {
        g_eff,
        i_hist1: hist.i1_dc - g_eff * hist.v1_dc + dih1,
        i_hist2: hist.i2_dc - g_eff * hist.v2_dc + dih2,
    }
}

/// Symmetric two-conductor coupled lossy RLC transmission line modeled via exact even/odd
/// modal decomposition into two decoupled `LossyTline` channels (`V3-061`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoupledTline2 {
    pub label: String,
    pub r_self_per_m: f64,
    pub l_self_per_m: f64,
    pub l_mutual_per_m: f64,
    pub c_self_per_m: f64,
    pub c_mutual_per_m: f64,
    pub len_m: f64,
}

impl CoupledTline2 {
    pub fn validate(&self) -> Result<(), String> {
        if self.r_self_per_m < 0.0
            || self.l_self_per_m <= self.l_mutual_per_m.abs()
            || self.c_self_per_m <= self.c_mutual_per_m.abs()
            || self.len_m <= 0.0
        {
            return Err(format!(
                "CoupledTline2 '{}': matrix must be symmetric positive-definite with len_m > 0",
                self.label
            ));
        }
        Ok(())
    }

    pub fn even_mode(&self) -> LossyTline {
        LossyTline {
            label: format!("{}_even", self.label),
            port1_pos: 1,
            port1_neg: 0,
            port2_pos: 2,
            port2_neg: 0,
            r_per_m: self.r_self_per_m,
            l_per_m: self.l_self_per_m + self.l_mutual_per_m,
            c_per_m: self.c_self_per_m - self.c_mutual_per_m,
            len_m: self.len_m,
        }
    }

    pub fn odd_mode(&self) -> LossyTline {
        LossyTline {
            label: format!("{}_odd", self.label),
            port1_pos: 1,
            port1_neg: 0,
            port2_pos: 2,
            port2_neg: 0,
            r_per_m: self.r_self_per_m,
            l_per_m: self.l_self_per_m - self.l_mutual_per_m,
            c_per_m: self.c_self_per_m + self.c_mutual_per_m,
            len_m: self.len_m,
        }
    }

    /// Exact closed-form backward (NEXT) and forward (FEXT) coupling coefficients.
    pub fn coupling_coefficients(&self) -> (f64, f64) {
        let kc = self.c_mutual_per_m / self.c_self_per_m;
        let kl = self.l_mutual_per_m / self.l_self_per_m;
        (0.25 * (kc + kl), 0.5 * (kc - kl))
    }
}

/// Decoupled modal state for a 2-conductor coupled transient line.
#[derive(Debug, Clone)]
pub struct CoupledTline2State {
    pub even_hist: LtraHistoryState,
    pub odd_hist: LtraHistoryState,
}

impl CoupledTline2State {
    pub fn new_zero_dc() -> Self {
        Self {
            even_hist: LtraHistoryState::new_dc(0.0, 0.0, 0.0, 0.0),
            odd_hist: LtraHistoryState::new_dc(0.0, 0.0, 0.0, 0.0),
        }
    }
}

/// Evaluate exact `2x2` coupled port conductances and history currents for `(aggressor, victim)`.
pub fn build_coupled_tline2_companion(
    line: &CoupledTline2,
    state: &CoupledTline2State,
    t_now: f64,
    dt_s: f64,
) -> ([[f64; 2]; 2], [f64; 2], [f64; 2]) {
    let ev = build_ltra_companion(&line.even_mode(), &state.even_hist, t_now, dt_s);
    let od = build_ltra_companion(&line.odd_mode(), &state.odd_hist, t_now, dt_s);
    let g_self = 0.5 * (ev.g_eff + od.g_eff);
    let g_mut = 0.5 * (ev.g_eff - od.g_eff);
    let i_hist1 = [
        0.5 * (ev.i_hist1 + od.i_hist1),
        0.5 * (ev.i_hist1 - od.i_hist1),
    ];
    let i_hist2 = [
        0.5 * (ev.i_hist2 + od.i_hist2),
        0.5 * (ev.i_hist2 - od.i_hist2),
    ];
    ([[g_self, g_mut], [g_mut, g_self]], i_hist1, i_hist2)
}
