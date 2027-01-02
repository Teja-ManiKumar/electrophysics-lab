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
    /// Classic 1N4148 fast-switching silicon signal diode (Vishay Doc 81857, 25 C typical).
    pub fn signal_1n4148() -> Self {
        Self {
            is_a: 6.5e-10,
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

/// SPICE3f5 PN-junction depletion & transit-time capacitance parameters (TODO V2-1.3).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiodeJunctionCapParams {
    /// Zero-bias junction capacitance CJO (F).
    pub cjo_f: f64,
    /// Built-in junction potential VJ (V, > 0).
    pub vj_v: f64,
    /// Grading coefficient M (typically 0.33..0.5).
    pub m_grading: f64,
    /// Forward-bias depletion capacitance coefficient FC (typically 0.5).
    pub fc: f64,
    /// Forward transit time TT (s) for diffusion capacitance `TT * g_d`.
    pub tt_s: f64,
}

impl Default for DiodeJunctionCapParams {
    fn default() -> Self {
        Self::signal_1n4148()
    }
}

impl DiodeJunctionCapParams {
    pub fn signal_1n4148() -> Self {
        Self {
            cjo_f: 4.0e-12,
            vj_v: 0.7,
            m_grading: 0.5,
            fc: 0.5,
            tt_s: 4.0e-9,
        }
    }
}

/// Evaluate diode current `I_d(V_ak)` and exact small-signal conductance `dI_d/dV_ak`
/// including ohmic series resistance `RS`.
pub fn diode_current_and_conductance(p: &DiodeParams, v_ak: f64) -> (f64, f64) {
    if p.rs_ohm <= 1e-12 {
        return diode_junction_ig(p, v_ak);
    }
    let mut lo = v_ak.min(0.0) - 1.0;
    let mut hi = v_ak.max(0.0) + 1.0;
    let mut vd = v_ak.clamp(-p.bv_v.min(50.0) - 0.5, 0.75);

    for _ in 0..28 {
        let (ij, gj) = diode_junction_ig(p, vd);
        let f = vd + p.rs_ohm * ij - v_ak;
        if f.abs() < 1e-13 * (1.0 + v_ak.abs()) {
            let g_eff = gj / (1.0 + p.rs_ohm * gj);
            return (ij, g_eff);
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
    let (ij, gj) = diode_junction_ig(p, vd);
    (ij, gj / (1.0 + p.rs_ohm * gj))
}

/// C1-continuous SPICE3f5 diode depletion + diffusion charge `(Q_j, C_j = dQ_j/dV)` (TODO V2-1.3).
pub fn diode_junction_charge_cap(
    cap: &DiodeJunctionCapParams,
    vd: f64,
    i_d: f64,
    g_d: f64,
) -> (f64, f64) {
    let cjo = cap.cjo_f.max(0.0);
    let vj = cap.vj_v.max(0.1);
    let m = cap.m_grading.clamp(0.05, 0.9);
    let fc = cap.fc.clamp(0.05, 0.95);
    let fv = fc * vj;

    let (q_dep, c_dep) = if cjo <= 0.0 {
        (0.0, 0.0)
    } else if vd < fv {
        let arg = (1.0 - vd / vj).max(1e-6);
        let c = cjo * arg.powf(-m);
        let q = cjo * vj * (1.0 - arg.powf(1.0 - m)) / (1.0 - m);
        (q, c)
    } else {
        let one_m_fc = 1.0 - fc;
        let c_fc = cjo * one_m_fc.powf(-m);
        let dc_fc = cjo * (m / vj) * one_m_fc.powf(-m - 1.0);
        let q_fc = cjo * vj * (1.0 - one_m_fc.powf(1.0 - m)) / (1.0 - m);
        let dv = vd - fv;
        let c = c_fc + dc_fc * dv;
        let q = q_fc + c_fc * dv + 0.5 * dc_fc * dv * dv;
        (q, c)
    };

    let tt = cap.tt_s.max(0.0);
    let q_diff = tt * i_d.max(0.0);
    let c_diff = if i_d > 0.0 { tt * g_d.max(0.0) } else { 0.0 };
    (q_dep + q_diff, c_dep + c_diff)
}

/// Compact steady-state electro-thermal self-heating parameters (TODO V2-1.3).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfHeatingParams {
    /// Ambient reference temperature (C).
    pub t_amb_c: f64,
    /// Junction-to-ambient thermal resistance R_th (K/W).
    pub r_th_c_per_w: f64,
    /// Thermal capacitance C_th (J/K, used for thermal time constant `tau_th = R_th * C_th`).
    pub c_th_j_per_c: f64,
    /// Silicon energy bandgap Eg (eV, nominal 1.11 eV).
    pub eg_ev: f64,
    /// Saturation current temperature exponent XTI (nominal 3.0).
    pub xti: f64,
    /// Hard fail-closed thermal runaway ceiling (C).
    pub max_temp_c: f64,
}

impl Default for SelfHeatingParams {
    fn default() -> Self {
        Self {
            t_amb_c: 26.85,
            r_th_c_per_w: 150.0,
            c_th_j_per_c: 1e-6,
            eg_ev: 1.11,
            xti: 3.0,
            max_temp_c: 200.0,
        }
    }
}

/// Converged steady-state self-heating operating point for a PN diode.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiodeSelfHeatingOp {
    pub current_a: f64,
    pub conductance_s: f64,
    pub power_w: f64,
    pub temp_j_c: f64,
    pub delta_t_c: f64,
    pub iterations: usize,
}

/// Solve coupled steady-state diode electro-thermal equilibrium:
/// `T_j = T_amb + R_th * |V_ak * I_d(V_ak, T_j)|` with silicon bandgap `I_s(T)` scaling.
/// Fails closed if thermal runaway drives `T_j` above `sh.max_temp_c`.
pub fn diode_current_self_heating(
    base: &DiodeParams,
    sh: &SelfHeatingParams,
    v_ak: f64,
) -> Result<DiodeSelfHeatingOp, String> {
    if !v_ak.is_finite() || !sh.r_th_c_per_w.is_finite() || sh.r_th_c_per_w < 0.0 {
        return Err("invalid non-finite or negative self-heating parameter".into());
    }
    const KB_OVER_Q: f64 = 8.617_333_262e-5;
    let t_nom_k = 300.0_f64;
    let eval_at_temp = |t_c: f64| -> (f64, f64, f64) {
        let t_k = (t_c + 273.15).max(50.0);
        let vt_t = KB_OVER_Q * t_k;
        let ratio = t_k / t_nom_k;
        let exp_arg = ((sh.eg_ev / (base.n.max(0.5) * KB_OVER_Q)) * (1.0 / t_nom_k - 1.0 / t_k))
            .clamp(-60.0, 60.0);
        let is_t = base.is_a * ratio.powf(sh.xti / base.n.max(0.5)) * exp_arg.exp();
        let mut p_t = *base;
        p_t.is_a = is_t;
        p_t.vt_v = vt_t;
        let (i_a, g_s) = diode_current_and_conductance(&p_t, v_ak);
        let p_w = (v_ak * i_a).abs();
        (i_a, g_s, p_w)
    };

    // Solve F(T) = T - (T_amb + R_th * P(T)) = 0 via safeguarded damped Newton
    let mut t_c = sh.t_amb_c;
    for iter in 1..=60 {
        if t_c > sh.max_temp_c {
            return Err(format!(
                "diode self-heating thermal runaway: T_j={t_c:.2} C exceeds ceiling {:.1} C",
                sh.max_temp_c
            ));
        }
        let (i_a, g_s, p_w) = eval_at_temp(t_c);
        let f = t_c - (sh.t_amb_c + sh.r_th_c_per_w * p_w);
        if f.abs() < 1e-9 * (1.0 + t_c.abs()) {
            return Ok(DiodeSelfHeatingOp {
                current_a: i_a,
                conductance_s: g_s,
                power_w: p_w,
                temp_j_c: t_c,
                delta_t_c: t_c - sh.t_amb_c,
                iterations: iter,
            });
        }
        let h = 1e-4;
        let (_, _, p_p) = eval_at_temp(t_c + h);
        let dp_dt = (p_p - p_w) / h;
        let df_dt = 1.0 - sh.r_th_c_per_w * dp_dt;
        if df_dt <= 1e-6 {
            return Err(format!(
                "diode self-heating unstable (dF/dT={df_dt:.3e} <= 0 at T_j={t_c:.2} C): thermal runaway"
            ));
        }
        let step = (f / df_dt).clamp(-20.0, 20.0);
        t_c = (t_c - step).max(sh.t_amb_c);
    }
    Err(format!(
        "diode self-heating failed to converge within 60 iterations (last T_j={t_c:.2} C)"
    ))
}
// ============================================================================
// TODO V3-018 — pnjlim, JFET/MESFET, and Specialized Diode Models
// ============================================================================

/// Classic SPICE3 `pnjlim` smooth junction-voltage limiter for Newton-Raphson convergence.
/// Limits large forward steps above `v_crit = vt * ln(vt / (sqrt(2) * is))`.
#[inline]
pub fn pnjlim(v_new: f64, v_old: f64, vt: f64, v_crit: f64) -> f64 {
    if v_new > v_crit && (v_new - v_old).abs() > 2.0 * vt {
        if v_old > 0.0 {
            let arg = 1.0 + (v_new - v_old) / vt;
            if arg > 0.0 {
                v_old + vt * arg.ln()
            } else {
                v_crit
            }
        } else {
            vt * (v_new / vt).max(1.0).ln()
        }
    } else {
        v_new
    }
}

/// JFET / MESFET channel law selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JfetModelKind {
    /// Standard SPICE Shichman-Hodges quadratic JFET.
    QuadraticJfet,
    /// Curtice hyperbolic-tangent MESFET.
    CurticeMesfet,
}

/// JFET / MESFET parameters with gate-junction diode clamping and depletion capacitance.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JfetParams {
    pub kind: JfetModelKind,
    pub vto_v: f64,
    pub beta_a_v2: f64,
    pub lambda_1_v: f64,
    pub alpha_curtice: f64,
    pub is_gate_a: f64,
    pub cgs0_f: f64,
    pub cgd0_f: f64,
    pub pb_v: f64,
}

impl JfetParams {
    pub fn n_jfet_2n5457() -> Self {
        Self {
            kind: JfetModelKind::QuadraticJfet,
            vto_v: -2.0,
            beta_a_v2: 1.2e-3,
            lambda_1_v: 0.015,
            alpha_curtice: 2.0,
            is_gate_a: 1.0e-14,
            cgs0_f: 4.5e-12,
            cgd0_f: 1.5e-12,
            pb_v: 0.75,
        }
    }

    pub fn gaas_mesfet() -> Self {
        Self {
            kind: JfetModelKind::CurticeMesfet,
            vto_v: -1.5,
            beta_a_v2: 2.5e-2,
            lambda_1_v: 0.04,
            alpha_curtice: 2.2,
            is_gate_a: 1.0e-12,
            cgs0_f: 0.35e-12,
            cgd0_f: 0.06e-12,
            pb_v: 0.8,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JfetEval {
    pub id_a: f64,
    pub ig_a: f64,
    pub is_a: f64,
    pub cgs_f: f64,
    pub cgd_f: f64,
}

/// Evaluate JFET/MESFET terminal currents (exact KCL: `id + ig + is == 0`) & depletion capacitances.
pub fn eval_jfet_mesfet(p: &JfetParams, vg: f64, vd: f64, vs: f64) -> JfetEval {
    let vgs = vg - vs;
    let vgd = vg - vd;
    let vds = vd - vs;

    // Gate-source and gate-drain junction clamping diodes
    let igs = p.is_gate_a * safe_exp_m1(vgs / VT_300K, 35.0);
    let igd = p.is_gate_a * safe_exp_m1(vgd / VT_300K, 35.0);
    let ig = igs + igd;

    let (v_eff_gs, v_eff_ds, dir) = if vds >= 0.0 {
        (vgs, vds, 1.0)
    } else {
        (vgd, -vds, -1.0)
    };
    let vgst = (v_eff_gs - p.vto_v).max(0.0);
    let i_ch_mag = match p.kind {
        JfetModelKind::QuadraticJfet => {
            if vgst <= 0.0 {
                0.0
            } else if v_eff_ds < vgst {
                p.beta_a_v2 * (2.0 * vgst - v_eff_ds) * v_eff_ds * (1.0 + p.lambda_1_v * v_eff_ds)
            } else {
                p.beta_a_v2 * vgst * vgst * (1.0 + p.lambda_1_v * v_eff_ds)
            }
        }
        JfetModelKind::CurticeMesfet => {
            p.beta_a_v2
                * vgst
                * vgst
                * (1.0 + p.lambda_1_v * v_eff_ds)
                * (p.alpha_curtice * v_eff_ds).tanh()
        }
    };
    let id = dir * i_ch_mag - igd;
    let is = -(id + ig);

    let cgs = p.cgs0_f / (1.0 - vgs.min(0.5 * p.pb_v) / p.pb_v).sqrt();
    let cgd = p.cgd0_f / (1.0 - vgd.min(0.5 * p.pb_v) / p.pb_v).sqrt();
    JfetEval {
        id_a: id,
        ig_a: ig,
        is_a: is,
        cgs_f: cgs,
        cgd_f: cgd,
    }
}

/// Specialized diode presets: Schottky, Zener 5.1V, PIN, Hyperabrupt Varactor, and ESD Snapback.
impl DiodeParams {
    pub fn schottky_1n5819() -> Self {
        Self {
            is_a: 3.1e-5,
            n: 1.05,
            vt_v: VT_300K,
            rs_ohm: 0.08,
            bv_v: 40.0,
            ibv_a: 1.0e-3,
            gmin: 1.0e-12,
        }
    }

    pub fn zener_5v1() -> Self {
        Self {
            is_a: 1.0e-14,
            n: 1.05,
            vt_v: VT_300K,
            rs_ohm: 4.5,
            bv_v: 5.1,
            ibv_a: 5.0e-3,
            gmin: 1.0e-12,
        }
    }
}

/// Hyperabrupt varactor capacitance `Cj(V_rev) = Cj0 / (1 + V_rev / Vj)^M` (M ~ 1.5..2.0).
pub fn varactor_capacitance_f(cj0_f: f64, vj_v: f64, m_hyper: f64, v_ak: f64) -> f64 {
    let v_rev = (-v_ak).max(-0.5 * vj_v);
    cj0_f / (1.0 + v_rev / vj_v.max(0.1)).powf(m_hyper)
}

/// ESD snapback clamp current (trigger voltage `v_t1`, holding voltage `v_h`, on-resistance `r_on`).
pub fn esd_snapback_current_a(v: f64, v_t1: f64, v_h: f64, r_on: f64) -> f64 {
    let va = v.abs();
    let sgn = v.signum();
    let leakage = 1.0e-12 * v;
    if va <= v_h {
        return leakage;
    }
    // Smooth snapback transition from off-state to low-impedance holding branch
    let sw = 0.5 * (1.0 + ((va - v_t1) / 0.15).tanh());
    let i_on = (va - v_h) / r_on.max(0.05);
    leakage + sgn * sw * i_on
}
