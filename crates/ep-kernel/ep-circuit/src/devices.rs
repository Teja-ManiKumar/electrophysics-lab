//! v8.0 Phase 1 — Self-contained pure-Rust analog & semiconductor device models:
//! - Shockley PN Junction Diode (with ohmic series resistance RS, Zener BV/IBV, and C1 exponential limiting)
//! - Ebers-Moll Bipolar Junction Transistor (NPN / PNP with forward Early voltage VAF and exact KCL)
//! - Voltage-Controlled Voltage Source / Rail-Clamped Op-Amp (C-infinity tanh rail saturation)

/// Thermal voltage at T = 300 K: k_B * T / q (V).
pub const VT_300K: f64 = 0.02585199101165164;

/// Smooth C1-continuous safe `exp(x) - 1` with linear tangent continuation above `x_max`
/// so Newton-Raphson never overflows `f64` during large trial steps.
#[inline]
pub fn safe_exp_m1(x: f64, x_max: f64) -> f64 {
    if x <= -60.0 {
        -1.0
    } else if x <= x_max {
        x.exp_m1()
    } else {
        let ex = x_max.exp();
        ex * (1.0 + (x - x_max)) - 1.0
    }
}

/// Derivative of `safe_exp_m1(x, x_max)` with respect to `x`.
#[inline]
pub fn safe_exp_deriv(x: f64, x_max: f64) -> f64 {
    if x <= -60.0 {
        0.0
    } else if x <= x_max {
        x.exp()
    } else {
        x_max.exp()
    }
}

/// SPICE-standard PN junction diode parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiodeParams {
    /// Reverse saturation current IS (A). SPICE3 default: 1e-14 A.
    pub is_a: f64,
    /// Emission / ideality coefficient N (1.0..2.2).
    pub n: f64,
    /// Thermal voltage V_T (V).
    pub vt_v: f64,
    /// Ohmic series resistance RS (Ohm).
    pub rs_ohm: f64,
    /// Reverse breakdown voltage BV (V, positive magnitude; INFINITY disables breakdown).
    pub bv_v: f64,
    /// Current at reverse breakdown IBV (A).
    pub ibv_a: f64,
    /// Parallel junction convergence conductance GMIN (S).
    pub gmin: f64,
}

impl Default for DiodeParams {
    fn default() -> Self {
        Self {
            is_a: 1.0e-14,
            n: 1.0,
            vt_v: VT_300K,
            rs_ohm: 0.5,
            bv_v: f64::INFINITY,
            ibv_a: 1.0e-3,
            gmin: 1.0e-12,
        }
    }
}

impl DiodeParams {
    /// Classic 1N4148 fast-switching silicon signal diode.
    pub fn signal_1n4148() -> Self {
        Self {
            is_a: 2.52e-9,
            n: 1.752,
            vt_v: VT_300K,
            rs_ohm: 0.568,
            bv_v: 100.0,
            ibv_a: 1.0e-4,
            gmin: 1.0e-12,
        }
    }

    /// Standard 5 mm indicator LED (~1.85 V forward drop at 10-20 mA).
    pub fn red_led() -> Self {
        Self {
            is_a: 1.0e-18,
            n: 1.9,
            vt_v: VT_300K,
            rs_ohm: 4.0,
            bv_v: 5.0,
            ibv_a: 1.0e-4,
            gmin: 1.0e-12,
        }
    }

    /// Zener voltage-reference diode with breakdown voltage `bv_v` (e.g. 5.1 V).
    pub fn zener(bv_v: f64) -> Self {
        Self {
            is_a: 1.0e-14,
            n: 1.05,
            vt_v: VT_300K,
            rs_ohm: 2.0,
            bv_v: bv_v.abs().max(1.2),
            ibv_a: 5.0e-3,
            gmin: 1.0e-12,
        }
    }
}

/// Evaluate intrinsic PN junction current & conductance (excluding external RS).
fn diode_junction_ig(p: &DiodeParams, vd: f64) -> (f64, f64) {
    let n_vt = (p.n * p.vt_v).max(1e-6);
    let x_max = 38.0;

    let x_f = vd / n_vt;
    let mut i = p.is_a * safe_exp_m1(x_f, x_max) + p.gmin * vd;
    let mut g = (p.is_a / n_vt) * safe_exp_deriv(x_f, x_max) + p.gmin;

    if p.bv_v.is_finite() && p.bv_v > 0.0 && vd < -p.bv_v + 10.0 * n_vt {
        let x_r = (-vd - p.bv_v) / n_vt;
        if x_r > -40.0 {
            let i_rev = p.ibv_a * safe_exp_m1(x_r, x_max).max(0.0);
            let g_rev = (p.ibv_a / n_vt) * safe_exp_deriv(x_r, x_max);
            i -= i_rev;
            g += g_rev;
        }
    }
    (i, g)
}

/// Evaluate diode anode-to-cathode current `I_d(V_ak)` including ohmic series resistance `RS`.
pub fn diode_current(p: &DiodeParams, v_ak: f64) -> f64 {
    if p.rs_ohm <= 1e-12 {
        return diode_junction_ig(p, v_ak).0;
    }

    // Solve f(vd) = vd + rs * I_j(vd) - v_ak = 0 using safeguarded scalar Newton.
    // Because I_j(vd) is strictly increasing, f(vd) is strictly monotonic with a unique root.
    let mut lo = v_ak.min(0.0) - 1.0;
    let mut hi = v_ak.max(0.0) + 1.0;
    let mut vd = v_ak.clamp(-p.bv_v.min(50.0) - 0.5, 0.75);

    for _ in 0..24 {
        let (ij, gj) = diode_junction_ig(p, vd);
        let f = vd + p.rs_ohm * ij - v_ak;
        if f.abs() < 1e-13 * (1.0 + v_ak.abs()) {
            return ij;
        }
        if f > 0.0 {
            hi = vd;
        } else {
            lo = vd;
        }
        let df = 1.0 + p.rs_ohm * gj;
        let cand = vd - f / df;
        vd = if cand > lo && cand < hi {
            cand
        } else {
            0.5 * (lo + hi)
        };
    }
    diode_junction_ig(p, vd).0
}

/// BJT polarity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BjtPolarity {
    Npn,
    Pnp,
}

/// Ebers-Moll BJT parameters with forward Early effect (VAF).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BjtParams {
    pub polarity: BjtPolarity,
    /// Transport saturation current IS (A).
    pub is_a: f64,
    /// Ideal forward common-emitter current gain BF.
    pub bf: f64,
    /// Ideal reverse current gain BR.
    pub br: f64,
    /// Thermal voltage V_T (V).
    pub vt_v: f64,
    /// Forward Early voltage VAF (V; INFINITY disables Early modulation).
    pub vaf_v: f64,
    /// Junction convergence conductance GMIN (S).
    pub gmin: f64,
}

impl Default for BjtParams {
    fn default() -> Self {
        Self::npn_2n2222()
    }
}

impl BjtParams {
    pub fn npn_2n2222() -> Self {
        Self {
            polarity: BjtPolarity::Npn,
            is_a: 1.434e-14,
            bf: 200.0,
            br: 6.0,
            vt_v: VT_300K,
            vaf_v: 74.0,
            gmin: 1.0e-12,
        }
    }

    pub fn pnp_2n2907() -> Self {
        Self {
            polarity: BjtPolarity::Pnp,
            is_a: 6.5e-15,
            bf: 180.0,
            br: 4.0,
            vt_v: VT_300K,
            vaf_v: 115.0,
            gmin: 1.0e-12,
        }
    }
}

/// Terminal currents `(i_b, i_c, i_e)` entering the BJT terminals (leaving circuit nodes B, C, E).
/// Satisfies exact KCL: `i_b + i_c + i_e == 0.0`.
pub fn bjt_terminal_currents(p: &BjtParams, vb: f64, vc: f64, ve: f64) -> (f64, f64, f64) {
    let s = match p.polarity {
        BjtPolarity::Npn => 1.0,
        BjtPolarity::Pnp => -1.0,
    };
    let vt = p.vt_v.max(1e-6);
    let x_max = 36.0;

    let vbe = s * (vb - ve);
    let vbc = s * (vb - vc);
    let vce = s * (vc - ve);

    let i_f = p.is_a * safe_exp_m1(vbe / vt, x_max);
    let i_r = p.is_a * safe_exp_m1(vbc / vt, x_max);

    let early = if p.vaf_v.is_finite() && p.vaf_v > 0.0 {
        (1.0 + vce / p.vaf_v).max(0.1)
    } else {
        1.0
    };

    let bf = p.bf.max(1e-3);
    let br = p.br.max(1e-3);

    let i_ct = (i_f - i_r) * early;
    let i_b_mag = i_f / bf + i_r / br + p.gmin * (vbe + vbc);
    let i_c_mag = i_ct - i_r / br - p.gmin * vbc;

    let i_b = s * i_b_mag;
    let i_c = s * i_c_mag;
    let i_e = -(i_b + i_c);
    (i_b, i_c, i_e)
}

/// Voltage-Controlled Voltage Source / Rail-Clamped Op-Amp macromodel.
/// Terminals: `(out_p, out_n)` driven by `gain * (v(in_p) - v(in_n))` through `r_out_ohm`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VcvsParams {
    pub gain: f64,
    pub r_in_ohm: f64,
    pub r_out_ohm: f64,
    pub v_rail_min: Option<f64>,
    pub v_rail_max: Option<f64>,
}

impl Default for VcvsParams {
    fn default() -> Self {
        Self::opamp_general(1.0e5, -15.0, 15.0)
    }
}

impl VcvsParams {
    /// Linear VCVS without rail clamping.
    pub fn linear(gain: f64) -> Self {
        Self {
            gain,
            r_in_ohm: 1.0e9,
            r_out_ohm: 1.0e-2,
            v_rail_min: None,
            v_rail_max: None,
        }
    }

    /// General-purpose op-amp macromodel (e.g. LM358 / TL072 / LM741) with smooth rail saturation.
    pub fn opamp_general(open_loop_gain: f64, v_rail_min: f64, v_rail_max: f64) -> Self {
        Self {
            gain: open_loop_gain,
            r_in_ohm: 2.0e6,
            r_out_ohm: 50.0,
            v_rail_min: Some(v_rail_min),
            v_rail_max: Some(v_rail_max),
        }
    }

    /// Target open-circuit output voltage `V_target(v_diff)` using an explicit gain (for homotopy continuation).
    pub fn target_voltage_with_gain(&self, v_diff: f64, gain: f64) -> f64 {
        let raw = gain * v_diff;
        match (self.v_rail_min, self.v_rail_max) {
            (Some(vmin), Some(vmax)) if vmax > vmin => {
                let mid = 0.5 * (vmin + vmax);
                let half = 0.5 * (vmax - vmin);
                mid + half * ((raw - mid) / half).tanh()
            }
            _ => raw,
        }
    }

    /// Target open-circuit output voltage `V_target(v_diff)` with optional C-infinity `tanh` rail clamping.
    pub fn target_voltage(&self, v_diff: f64) -> f64 {
        self.target_voltage_with_gain(v_diff, self.gain)
    }
}
