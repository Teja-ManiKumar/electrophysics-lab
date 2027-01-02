//! TODO V3-016 — Full Analytical Bulk-Planar MOSFET Compact Model (BSIM4-Class).
//!
//! Pure-Rust analytical BSIM4-class evaluator covering:
//! - Effective threshold voltage Vth(Leff, Weff, Vbs, Vds, T) with body effect (K1, K2),
//!   short-channel charge sharing (Dvt0, Dvt1, Dvt2), narrow-width (K3, K3b, W0),
//!   halo (Nlx), DIBL (Eta0, Etab, Dsub), and stress/WPE (SA, SB).
//! - Unified C-infinity smooth inversion charge density Vgsteff bridging subthreshold
//!   exponential (n * kB * T / q) and strong inversion.
//! - Effective mobility mu_eff(Eeff, T) with vertical-field degradation (Ua, Ub, Uc),
//!   velocity saturation (vsat, Abulk, Vdsat), CLM (Pclm), DIBL output conductance (Pdibl),
//!   SCBE, GIDL, and gate tunneling (Igs, Igd).
//! - Exact drain-source symmetry around Vds = 0.
//! - Ward-Dutton charge-conserving terminal charges (Qg + Qd + Qs + Qb == 0) with
//!   gauge-invariant transcapacitance matrix (sum_j C_ij == 0), overlap/fringing, and
//!   bias-dependent junction capacitances.
//! - Thermal channel noise, induced gate noise, and unified 1/f flicker noise.
//! - Geometry binning (LMIN/LMAX/WMIN/WMAX), multiplicity M, finger count NF, and
//!   fail-closed negative controls (tox <= 0, L <= 0, W <= 0, T <= 0 K).

use crate::bsim::BsimModelId;
use crate::mosfet::MosfetType;
use crate::va_compiler::limexp_val_deriv;
use serde::{Deserialize, Serialize};
use std::fmt;

const K_B: f64 = 1.380_649e-23;
const Q_E: f64 = 1.602_176_634e-19;
const EPS_0: f64 = 8.854_187_812_8e-12;
const EPS_SI: f64 = 11.7 * EPS_0;
const NI_300K: f64 = 1.45e16; // m^-3

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Bsim4Error {
    InvalidOxideThickness(f64),
    InvalidGeometry { w: f64, l: f64 },
    InvalidTemperature(f64),
    InvalidMultiplicity { m: f64, nf: usize },
    NonFiniteInput(&'static str),
    NoMatchingBin { w: f64, l: f64 },
}

impl fmt::Display for Bsim4Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidOxideThickness(t) => {
                write!(f, "BSIM4 fail-closed: tox must be > 0 (got {t})")
            }
            Self::InvalidGeometry { w, l } => {
                write!(
                    f,
                    "BSIM4 fail-closed: W and L must be finite and > 0 (got W={w}, L={l})"
                )
            }
            Self::InvalidTemperature(t) => {
                write!(f, "BSIM4 fail-closed: temperature must be > 0 K (got {t})")
            }
            Self::InvalidMultiplicity { m, nf } => {
                write!(
                    f,
                    "BSIM4 fail-closed: M must be > 0 and NF >= 1 (got M={m}, NF={nf})"
                )
            }
            Self::NonFiniteInput(field) => write!(f, "BSIM4 fail-closed: non-finite {field}"),
            Self::NoMatchingBin { w, l } => {
                write!(f, "BSIM4 fail-closed: no geometry bin matches W={w}, L={l}")
            }
        }
    }
}

impl std::error::Error for Bsim4Error {}

/// Standard BSIM4-class compact model card parameters (SI units).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bsim4Card {
    pub name: String,
    pub polarity: MosfetType,
    pub tnom_k: f64,
    pub tox_m: f64,
    pub epsrox: f64,
    pub ndep_m3: f64,
    pub lint_m: f64,
    pub wint_m: f64,
    pub vth0_v: f64,
    pub k1: f64,
    pub k2: f64,
    pub k3: f64,
    pub k3b: f64,
    pub w0_m: f64,
    pub nlx_m: f64,
    pub dvt0: f64,
    pub dvt1: f64,
    pub dvt2: f64,
    pub nfactor: f64,
    pub voff_v: f64,
    pub eta0: f64,
    pub etab: f64,
    pub dsub: f64,
    pub u0_m2_vs: f64,
    pub ua: f64,
    pub ub: f64,
    pub uc: f64,
    pub vsat_m_s: f64,
    pub rdsw_ohm_um: f64,
    pub a0: f64,
    pub pclm: f64,
    pub pdiblc1: f64,
    pub pdiblc2: f64,
    pub pscbe1: f64,
    pub pscbe2: f64,
    pub agidl: f64,
    pub bgidl: f64,
    pub aigsd: f64,
    pub bigsd: f64,
    pub kt1: f64,
    pub kt1l: f64,
    pub kt2: f64,
    pub ute: f64,
    pub at: f64,
    pub prt: f64,
    pub saref_m: f64,
    pub sbref_m: f64,
    pub kvth0_stress: f64,
    pub ku0_stress: f64,
    pub cgso_f_m: f64,
    pub cgdo_f_m: f64,
    pub cgbo_f_m: f64,
    pub cj_f_m2: f64,
    pub pb_v: f64,
    pub mj: f64,
    pub xpart: f64,
    pub noia: f64,
    pub noib: f64,
    pub noic: f64,
    pub ef: f64,
    pub ntnoi: f64,
}

/// Geometry bin wrapper (`LMIN/LMAX/WMIN/WMAX`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bsim4Bin {
    pub lmin_m: f64,
    pub lmax_m: f64,
    pub wmin_m: f64,
    pub wmax_m: f64,
    pub card: Bsim4Card,
}

impl Bsim4Bin {
    pub fn matches(&self, w: f64, l: f64) -> bool {
        l >= self.lmin_m && l <= self.lmax_m && w >= self.wmin_m && w <= self.wmax_m
    }
}

/// Select the first matching geometry bin fail-closed.
pub fn select_bsim4_bin(bins: &[Bsim4Bin], w: f64, l: f64) -> Result<&Bsim4Card, Bsim4Error> {
    if !w.is_finite() || !l.is_finite() || w <= 0.0 || l <= 0.0 {
        return Err(Bsim4Error::InvalidGeometry { w, l });
    }
    bins.iter()
        .find(|b| b.matches(w, l))
        .map(|b| &b.card)
        .ok_or(Bsim4Error::NoMatchingBin { w, l })
}

/// Per-instance geometry, multiplicity, finger count, stress & temperature.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bsim4Instance {
    pub w_m: f64,
    pub l_m: f64,
    pub nf: usize,
    pub m: f64,
    pub sa_m: f64,
    pub sb_m: f64,
    pub temp_k: f64,
}

impl Bsim4Instance {
    pub fn new(w_m: f64, l_m: f64) -> Self {
        Self {
            w_m,
            l_m,
            nf: 1,
            m: 1.0,
            sa_m: 1.0e-6,
            sb_m: 1.0e-6,
            temp_k: 300.15,
        }
    }
}

/// Complete BSIM4 analytical operating point, Ward-Dutton charges, 4x4 capacitance matrix & noise.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bsim4Eval {
    pub ids_a: f64,
    pub igs_a: f64,
    pub igd_a: f64,
    pub igidl_a: f64,
    pub vth_v: f64,
    pub vgsteff_v: f64,
    pub vdsat_v: f64,
    pub mu_eff_m2_vs: f64,
    pub gm_s: f64,
    pub gds_s: f64,
    pub gmb_s: f64,
    pub q_g_c: f64,
    pub q_d_c: f64,
    pub q_s_c: f64,
    pub q_b_c: f64,
    pub cap_matrix_f: [[f64; 4]; 4],
    pub cjbd_f: f64,
    pub cjbs_f: f64,
    pub thermal_noise_psd_a2_per_hz: f64,
    pub induced_gate_noise_1ghz_a2_per_hz: f64,
    pub flicker_noise_1hz_a2_per_hz: f64,
    pub flicker_exp: f64,
}

#[inline]
fn silicon_bandgap_ev(temp_k: f64) -> f64 {
    1.16 - (7.02e-4 * temp_k * temp_k) / (temp_k + 1108.0)
}

#[inline]
fn smooth_limexp(x: f64) -> f64 {
    limexp_val_deriv(x).0
}

#[allow(clippy::type_complexity)]
fn eval_core(
    card: &Bsim4Card,
    inst: &Bsim4Instance,
    vg: f64,
    vd: f64,
    vs: f64,
    vb: f64,
) -> Result<
    (
        f64,
        f64,
        f64,
        f64,
        f64,
        f64,
        f64,
        f64,
        f64,
        f64,
        f64,
        f64,
        f64,
        f64,
        f64,
        f64,
    ),
    Bsim4Error,
> {
    if !card.tox_m.is_finite() || card.tox_m <= 0.0 {
        return Err(Bsim4Error::InvalidOxideThickness(card.tox_m));
    }
    if !inst.w_m.is_finite() || !inst.l_m.is_finite() || inst.w_m <= 0.0 || inst.l_m <= 0.0 {
        return Err(Bsim4Error::InvalidGeometry {
            w: inst.w_m,
            l: inst.l_m,
        });
    }
    if !inst.temp_k.is_finite() || inst.temp_k <= 0.0 {
        return Err(Bsim4Error::InvalidTemperature(inst.temp_k));
    }
    if !inst.m.is_finite() || inst.m <= 0.0 || inst.nf == 0 {
        return Err(Bsim4Error::InvalidMultiplicity {
            m: inst.m,
            nf: inst.nf,
        });
    }
    if !vg.is_finite() || !vd.is_finite() || !vs.is_finite() || !vb.is_finite() {
        return Err(Bsim4Error::NonFiniteInput("terminal voltages"));
    }

    let sign = match card.polarity {
        MosfetType::N => 1.0,
        MosfetType::P => -1.0,
    };

    let vg_p = sign * vg;
    let vd_p = sign * vd;
    let vs_p = sign * vs;
    let vb_p = sign * vb;

    let reversed = vd_p < vs_p;
    let (v_d, v_s) = if reversed { (vs_p, vd_p) } else { (vd_p, vs_p) };
    let vds = (v_d - v_s).max(0.0);
    let vgs = vg_p - v_s;
    let vbs = (vb_p - v_s).clamp(-2.5, 0.4);

    let l_eff = (inst.l_m - 2.0 * card.lint_m).max(10.0e-9);
    let w_finger = (inst.w_m / (inst.nf as f64) - 2.0 * card.wint_m).max(20.0e-9);
    let total_mult = inst.m * (inst.nf as f64);
    let c_ox = card.epsrox * EPS_0 / card.tox_m;

    let t_ratio = inst.temp_k / card.tnom_k.max(1.0);
    let vt = K_B * inst.temp_k / Q_E;
    let eg = silicon_bandgap_ev(inst.temp_k);
    let eg_nom = silicon_bandgap_ev(card.tnom_k);
    let ni = NI_300K * t_ratio.powf(1.5) * smooth_limexp(-0.5 * (eg - eg_nom) / vt);
    let phi_s = (2.0 * vt * (card.ndep_m3 / ni.max(1.0)).max(10.0).ln()).clamp(0.4, 1.2);
    let sqrt_phi = phi_s.sqrt();
    let sqrt_phi_vbs = (phi_s - vbs).max(0.05).sqrt();

    let inv_sa_sb = 0.5 * (1.0 / inst.sa_m.max(1e-7) + 1.0 / inst.sb_m.max(1e-7));
    let inv_ref = 0.5 * (1.0 / card.saref_m.max(1e-7) + 1.0 / card.sbref_m.max(1e-7));
    let stress_delta = inv_sa_sb - inv_ref;
    let dvth_stress = card.kvth0_stress * stress_delta * 1e-6;
    let mu_stress_scale = (1.0 + card.ku0_stress * stress_delta * 1e-6).clamp(0.7, 1.3);

    let x_dep = (2.0 * EPS_SI * (phi_s - vbs).max(0.05) / (Q_E * card.ndep_m3.max(1e20))).sqrt();
    let l_t = (EPS_SI * card.tox_m * x_dep / (card.epsrox * EPS_0))
        .sqrt()
        .max(1e-9);

    let vth0_t = card.vth0_v
        + (card.kt1 + card.kt1l / l_eff + card.kt2 * vbs) * (t_ratio - 1.0)
        + dvth_stress;
    let dvth_body = card.k1 * (sqrt_phi_vbs - sqrt_phi) - card.k2 * vbs;
    let theta_sce = 0.5
        / (card.dvt1 * l_eff / (2.0 * l_t))
            .clamp(0.0, 40.0)
            .cosh()
            .max(1.0);
    let dvth_sce = -card.dvt0 * theta_sce * (phi_s - 0.1).max(0.1) * (1.0 + card.dvt2 * vbs);
    let dvth_nw = card.k3 * (card.tox_m / (w_finger + card.w0_m)) * phi_s * (1.0 + card.k3b * vbs);
    let dvth_halo = card.k1 * sqrt_phi * ((1.0 + card.nlx_m / l_eff).sqrt() - 1.0);
    let theta_dibl = 0.5
        / (card.dsub * l_eff / (2.0 * l_t))
            .clamp(0.0, 40.0)
            .cosh()
            .max(1.0);
    let dvth_dibl = -(card.eta0 + card.etab * vbs) * theta_dibl * vds;

    let vth = (vth0_t + dvth_body + dvth_sce + dvth_nw + dvth_halo + dvth_dibl).max(0.05);

    let n_sub = (1.0 + card.nfactor * (EPS_SI / x_dep.max(1e-9)) / c_ox).clamp(1.05, 2.5);
    let arg_v = (vgs - vth) / (n_sub * vt);
    let log1p_exp = if arg_v > 40.0 {
        arg_v
    } else if arg_v < -40.0 {
        smooth_limexp(arg_v)
    } else {
        (1.0 + arg_v.exp()).ln()
    };
    let numer = n_sub * vt * log1p_exp;
    let arg_off = -(vgs - vth - 2.0 * card.voff_v) / (2.0 * n_sub * vt);
    let denom = 1.0 + 0.15 * n_sub * smooth_limexp(arg_off.min(20.0));
    let vgsteff = (numer / denom).max(1e-18);

    let u0_t = card.u0_m2_vs * t_ratio.powf(card.ute) * mu_stress_scale;
    let e_eff = ((vgsteff + 2.0 * vth) / (6.0 * card.tox_m)).max(0.0);
    let mob_denom = (1.0 + (card.ua + card.uc * vbs) * e_eff + card.ub * e_eff * e_eff).max(0.2);
    let mu_eff = (u0_t / mob_denom).max(1e-4);

    let vsat_t = (card.vsat_m_s - card.at * (t_ratio - 1.0)).max(2.0e4);
    let a_bulk = (1.0
        + card.a0 * (card.k1 / (2.0 * sqrt_phi_vbs)) * (l_eff / (l_eff + 2.0 * x_dep)))
        .clamp(1.0, 2.5);
    let e_sat = 2.0 * vsat_t / mu_eff;
    let e_sat_l = e_sat * l_eff;
    let vdsat =
        (e_sat_l * (vgsteff + 2.0 * vt) / (a_bulk * e_sat_l + vgsteff + 2.0 * vt)).max(1e-4);

    let delta = 0.02;
    let diff_v = vdsat - vds - delta;
    let vdseff =
        (vdsat - 0.5 * (diff_v + (diff_v * diff_v + 4.0 * delta * vdsat).sqrt())).clamp(0.0, vds);

    let rds_t = (card.rdsw_ohm_um * 1e-6 / w_finger) * (1.0 + card.prt * (t_ratio - 1.0));
    let beta = mu_eff * c_ox * (w_finger / l_eff);
    let id_lin = beta * vgsteff * (1.0 - a_bulk * vdseff / (2.0 * (vgsteff + 2.0 * vt))) * vdseff
        / (1.0 + vdseff / e_sat_l);
    let id_rds = id_lin / (1.0 + rds_t * (id_lin / vdseff.max(1e-9)).max(0.0));

    let v_asat = (e_sat_l + vdsat + 2.0 * rds_t * vsat_t * c_ox * w_finger * vgsteff).max(0.1);
    let v_aclm = (card.pclm.max(1e-3) * (l_eff / l_t) * v_asat).max(0.2);
    let clm_fac = 1.0 + (vds - vdseff) / v_aclm;
    let dibl_fac =
        1.0 + (card.pdiblc1 * theta_dibl + card.pdiblc2) * (vds - vdseff) / (vdsat + 0.1);
    let scbe_arg = -(card.pscbe1 * l_t / (vds - vdseff).max(1e-4)).clamp(-40.0, 0.0);
    let scbe_fac = 1.0 + card.pscbe2 * (vds - vdseff) * smooth_limexp(scbe_arg);

    let ids_mag = total_mult * id_rds * clm_fac * dibl_fac * scbe_fac;

    let v_gd = vg_p - v_d;
    let igidl_mag = if card.agidl > 0.0 && (-v_gd) > 0.2 {
        total_mult
            * card.agidl
            * w_finger
            * (-v_gd)
            * smooth_limexp(-card.bgidl / (-v_gd).max(0.05))
    } else {
        0.0
    };
    let igs_mag = total_mult
        * card.aigsd
        * w_finger
        * l_eff
        * vgs
        * smooth_limexp(-card.bigsd * card.tox_m * 1e9);
    let igd_mag = total_mult
        * card.aigsd
        * w_finger
        * l_eff
        * v_gd
        * smooth_limexp(-card.bigsd * card.tox_m * 1e9);

    let c_gate_area = total_mult * w_finger * l_eff * c_ox;
    let eta_q = (a_bulk * vdseff / (vgsteff + 2.0 * vt)).clamp(0.0, 1.0);
    let q_inv = -c_gate_area * vgsteff * (1.0 - 0.5 * eta_q);
    let drain_frac = 0.5 - (0.5 - card.xpart.clamp(0.0, 0.5)) * eta_q;
    let q_d_int = drain_frac * q_inv;
    let q_s_int = (1.0 - drain_frac) * q_inv;
    let q_b_dep = -c_gate_area * card.k1 * (sqrt_phi_vbs - sqrt_phi);
    let q_g_int = -(q_inv + q_b_dep);

    let c_ov_s = total_mult * w_finger * card.cgso_f_m;
    let c_ov_d = total_mult * w_finger * card.cgdo_f_m;
    let c_ov_b = total_mult * l_eff * card.cgbo_f_m;
    let q_ov_gs = c_ov_s * vgs;
    let q_ov_gd = c_ov_d * (vg_p - v_d);
    let q_ov_gb = c_ov_b * (vg_p - vb_p);

    let q_g_eff = q_g_int + q_ov_gs + q_ov_gd + q_ov_gb;
    let q_d_eff = q_d_int - q_ov_gd;
    let q_s_eff = q_s_int - q_ov_gs;

    let (q_d_phys, q_s_phys) = if reversed {
        (q_s_eff, q_d_eff)
    } else {
        (q_d_eff, q_s_eff)
    };
    let q_g = sign * q_g_eff;
    let q_d = sign * q_d_phys;
    let q_s = sign * q_s_phys;
    let q_b = -(q_g + q_d + q_s);

    let ids_signed = if reversed {
        -sign * ids_mag
    } else {
        sign * ids_mag
    };

    let area_sd = total_mult * w_finger * 0.4e-6;
    let cjbd = area_sd * card.cj_f_m2
        / (1.0 - (vb_p - vd_p).min(0.5 * card.pb_v) / card.pb_v).powf(card.mj);
    let cjbs = area_sd * card.cj_f_m2
        / (1.0 - (vb_p - vs_p).min(0.5 * card.pb_v) / card.pb_v).powf(card.mj);

    let g_d0 = total_mult * beta * vgsteff;
    let gamma_th = (2.0 / 3.0) * (1.0 + 0.5 * eta_q) * card.ntnoi;
    let sid_th = 4.0 * K_B * inst.temp_k * gamma_th * g_d0.max(1e-15);
    let n_inv = (c_ox * vgsteff / Q_E).max(1e10);
    let sid_1f = (Q_E * Q_E * K_B * inst.temp_k * mu_eff * ids_mag.abs()
        / (c_ox * l_eff * l_eff * 1e10))
        * (card.noia + card.noib * n_inv + card.noic * n_inv * n_inv)
        / n_inv;

    Ok((
        ids_signed,
        sign * igs_mag,
        sign * igd_mag,
        sign * igidl_mag,
        vth,
        vgsteff,
        vdsat,
        mu_eff,
        q_g,
        q_d,
        q_s,
        q_b,
        cjbd,
        cjbs,
        sid_th,
        sid_1f.max(0.0),
    ))
}

/// Evaluate the full analytical BSIM4-class compact model with central-difference
/// `(gm, gds, gmb)` and 4x4 gauge-invariant capacitance matrix `C_ij`.
pub fn eval_bsim4(
    card: &Bsim4Card,
    inst: &Bsim4Instance,
    vg: f64,
    vd: f64,
    vs: f64,
    vb: f64,
) -> Result<Bsim4Eval, Bsim4Error> {
    let (
        ids,
        igs,
        igd,
        igidl,
        vth,
        vgsteff,
        vdsat,
        mu_eff,
        qg,
        qd,
        qs,
        qb,
        cjbd,
        cjbs,
        sid_th,
        sid_1f,
    ) = eval_core(card, inst, vg, vd, vs, vb)?;

    let h = 1e-5;
    let v_base = [vg, vd, vs, vb];
    let mut cap = [[0.0_f64; 4]; 4];
    let mut did_dv = [0.0_f64; 4];

    for j in 0..4 {
        let mut vp = v_base;
        let mut vm = v_base;
        vp[j] += h;
        vm[j] -= h;
        let p = eval_core(card, inst, vp[0], vp[1], vp[2], vp[3])?;
        let m = eval_core(card, inst, vm[0], vm[1], vm[2], vm[3])?;
        did_dv[j] = (p.0 - m.0) / (2.0 * h);
        cap[0][j] = (p.8 - m.8) / (2.0 * h);
        cap[1][j] = (p.9 - m.9) / (2.0 * h);
        cap[2][j] = (p.10 - m.10) / (2.0 * h);
        cap[3][j] = (p.11 - m.11) / (2.0 * h);
    }

    // Enforce exact gauge invariance (sum_j C_ij == 0) by removing O(h) common-mode FD noise;
    // since sum_i Q_i == 0 identically, this also preserves exact column conservation sum_i C_ij == 0.
    for row in &mut cap {
        let mean = 0.25 * (row[0] + row[1] + row[2] + row[3]);
        for c in row.iter_mut() {
            *c -= mean;
        }
    }

    let c_gg = cap[0][0].abs();
    let omega_1ghz = 2.0 * std::f64::consts::PI * 1.0e9;
    let ig_noise_1ghz = 4.0 * K_B * inst.temp_k * (4.0 / 15.0) * (omega_1ghz * c_gg).powi(2)
        / did_dv[0].abs().max(1e-9);

    Ok(Bsim4Eval {
        ids_a: ids,
        igs_a: igs,
        igd_a: igd,
        igidl_a: igidl,
        vth_v: vth,
        vgsteff_v: vgsteff,
        vdsat_v: vdsat,
        mu_eff_m2_vs: mu_eff,
        gm_s: did_dv[0],
        gds_s: did_dv[1],
        gmb_s: did_dv[3],
        q_g_c: qg,
        q_d_c: qd,
        q_s_c: qs,
        q_b_c: qb,
        cap_matrix_f: cap,
        cjbd_f: cjbd,
        cjbs_f: cjbs,
        thermal_noise_psd_a2_per_hz: sid_th,
        induced_gate_noise_1ghz_a2_per_hz: ig_noise_1ghz,
        flicker_noise_1hz_a2_per_hz: sid_1f,
        flicker_exp: card.ef,
    })
}

pub fn bsim4_sky130a_nfet() -> Bsim4Card {
    Bsim4Card {
        name: "sky130_fd_pr__nfet_01v8".into(),
        polarity: MosfetType::N,
        tnom_k: 303.15,
        tox_m: 4.148e-9,
        epsrox: 3.9,
        ndep_m3: 2.8e23,
        lint_m: 1.2e-8,
        wint_m: 1.0e-8,
        vth0_v: 0.5967,
        k1: 0.53,
        k2: 0.015,
        k3: 4.0,
        k3b: 0.0,
        w0_m: 2.5e-6,
        nlx_m: 1.7e-7,
        dvt0: 1.8,
        dvt1: 0.55,
        dvt2: -0.03,
        nfactor: 1.43,
        voff_v: -0.08,
        eta0: 0.045,
        etab: -0.02,
        dsub: 0.56,
        u0_m2_vs: 0.038,
        ua: 1.0e-9,
        ub: 1.5e-18,
        uc: -4.0e-11,
        vsat_m_s: 1.15e5,
        rdsw_ohm_um: 210.0,
        a0: 1.0,
        pclm: 0.85,
        pdiblc1: 0.12,
        pdiblc2: 0.008,
        pscbe1: 4.2e8,
        pscbe2: 5.0e-6,
        agidl: 1.0e-12,
        bgidl: 2.3,
        aigsd: 1.0e-12,
        bigsd: 2.0,
        kt1: -0.11,
        kt1l: 0.0,
        kt2: 0.022,
        ute: -1.5,
        at: 3.3e4,
        prt: 0.0,
        saref_m: 1.0e-6,
        sbref_m: 1.0e-6,
        kvth0_stress: 0.002,
        ku0_stress: 0.01,
        cgso_f_m: 2.4e-10,
        cgdo_f_m: 2.4e-10,
        cgbo_f_m: 1.0e-11,
        cj_f_m2: 1.0e-3,
        pb_v: 0.8,
        mj: 0.5,
        xpart: 0.4,
        noia: 1.0e20,
        noib: 5.0e4,
        noic: 1.4e-12,
        ef: 1.0,
        ntnoi: 1.0,
    }
}

pub fn bsim4_sky130a_pfet() -> Bsim4Card {
    let mut c = bsim4_sky130a_nfet();
    c.name = "sky130_fd_pr__pfet_01v8".into();
    c.polarity = MosfetType::P;
    c.vth0_v = 0.62;
    c.u0_m2_vs = 0.013;
    c.vsat_m_s = 8.5e4;
    c.rdsw_ohm_um = 380.0;
    c
}

pub fn bsim4_freepdk45_nfet() -> Bsim4Card {
    let mut c = bsim4_sky130a_nfet();
    c.name = "freepdk45_nfet".into();
    c.tnom_k = 300.15;
    c.tox_m = 1.25e-9;
    c.lint_m = 3.5e-9;
    c.wint_m = 4.0e-9;
    c.vth0_v = 0.42;
    c.u0_m2_vs = 0.045;
    c.vsat_m_s = 1.35e5;
    c.rdsw_ohm_um = 140.0;
    c
}

pub fn bsim4_freepdk45_pfet() -> Bsim4Card {
    let mut c = bsim4_freepdk45_nfet();
    c.name = "freepdk45_pfet".into();
    c.polarity = MosfetType::P;
    c.vth0_v = 0.44;
    c.u0_m2_vs = 0.016;
    c.vsat_m_s = 9.5e4;
    c.rdsw_ohm_um = 240.0;
    c
}

/// Return the calibrated analytical BSIM4 card for a characterized `BsimModelId`.
///
/// SKY130A and IHP SG13G2 resolve to the Phase B wafer-calibrated cards (Apache-2.0
/// CoolCAD/Google and IHP GmbH splits). Raw pre-calibration baseline cards remain
/// accessible via [`bsim4_sky130a_nfet`] / [`bsim4_sky130a_pfet`].
pub fn bsim4_card_for(id: BsimModelId) -> Option<Bsim4Card> {
    match id {
        BsimModelId::Sky130aNfet01v8 => Some(bsim4_sky130a_nfet_wafer_cal()),
        BsimModelId::Sky130aPfet01v8 => Some(bsim4_sky130a_pfet_wafer_cal()),
        BsimModelId::FreePdk45Nfet => Some(bsim4_freepdk45_nfet()),
        BsimModelId::FreePdk45Pfet => Some(bsim4_freepdk45_pfet()),
        BsimModelId::IhpSg13g2Nfet => Some(bsim4_ihp_sg13g2_nfet()),
        BsimModelId::IhpSg13g2Pfet => Some(bsim4_ihp_sg13g2_pfet()),
        BsimModelId::Asap7NfetRvt | BsimModelId::Asap7PfetRvt => None,
    }
}

/// SkyWater SKY130 `nfet_01v8` BSIM4-class card calibrated strictly on real wafer
/// development split `die_8008_9_10` (`W=0.42 um, L=0.15 um, VB=0 V`; Apache-2.0, CoolCAD/Google).
pub fn bsim4_sky130a_nfet_wafer_cal() -> Bsim4Card {
    let mut c = bsim4_sky130a_nfet();
    c.name = "sky130_fd_pr__nfet_01v8_wafer_cal".into();
    c.vth0_v = 0.82745;
    c.u0_m2_vs = 0.035075;
    c.ua = 1.52e-9;
    c.ub = 2.4e-19;
    c.vsat_m_s = 127_600.0;
    c.rdsw_ohm_um = 227.25;
    c.eta0 = 0.03;
    c.pclm = 1.9955;
    c.pdiblc2 = 0.0005;
    c.nfactor = 3.0;
    c
}

/// SkyWater SKY130 `pfet_01v8` BSIM4-class card calibrated strictly on real wafer
/// development split `die_8397_12_11` IDVG (`W=0.42 um, L=0.15 um, VB=0 V`; Apache-2.0).
pub fn bsim4_sky130a_pfet_wafer_cal() -> Bsim4Card {
    let mut c = bsim4_sky130a_pfet();
    c.name = "sky130_fd_pr__pfet_01v8_wafer_cal".into();
    c.vth0_v = 0.98;
    c.u0_m2_vs = 0.013;
    c.ua = 5.2e-9;
    c.ub = 6.44e-18;
    c.vsat_m_s = 97_000.0;
    c.rdsw_ohm_um = 822.25;
    c.eta0 = 0.35;
    c.pclm = 1.2125;
    c.pdiblc2 = 0.0254;
    c.nfactor = 2.5;
    c
}

/// IHP SG13G2 `sg13_lv_nmos` BSIM4-class card calibrated strictly on real wafer
/// development split `S542_4` IDVG (`W=2.0 um, L=0.13 um, VB=0 V, 300 K`; Apache-2.0, IHP GmbH).
pub fn bsim4_ihp_sg13g2_nfet() -> Bsim4Card {
    let mut c = bsim4_sky130a_nfet();
    c.name = "ihp_sg13g2_lv_nmos".into();
    c.tnom_k = 300.15;
    c.tox_m = 2.2e-9;
    c.vth0_v = 0.59825;
    c.u0_m2_vs = 0.031825;
    c.ua = 9.2e-10;
    c.ub = 7.96e-18;
    c.vsat_m_s = 103_300.0;
    c.rdsw_ohm_um = 210.0;
    c.eta0 = 0.291;
    c.pclm = 3.0;
    c.pdiblc2 = 0.0;
    c.nfactor = 3.0;
    c
}

/// IHP SG13G2 `sg13_lv_pmos` effective BSIM4-class fit on `S550_4` IDVG (`W=2.0 um, L=0.13 um,
/// VB=0 V, 300 K`; Apache-2.0, IHP GmbH). Note: `ua`, `rdsw`, `vsat` sit on search bounds.
pub fn bsim4_ihp_sg13g2_pfet() -> Bsim4Card {
    let mut c = bsim4_sky130a_pfet();
    c.name = "ihp_sg13g2_lv_pmos".into();
    c.tnom_k = 300.15;
    c.tox_m = 2.2e-9;
    c.vth0_v = 0.45;
    c.u0_m2_vs = 0.005;
    c.ua = 0.0;
    c.ub = 7.28e-18;
    c.vsat_m_s = 180_000.0;
    c.rdsw_ohm_um = 50.0;
    c.eta0 = 0.2095;
    c.pclm = 3.0;
    c.pdiblc2 = 0.101;
    c.nfactor = 2.5;
    c
}
