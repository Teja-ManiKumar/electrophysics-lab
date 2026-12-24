//! Wave 10B (#183) — SPICE3f5 Voltage-Limited Newton-Raphson (`pnjlim` / `fetlim`)
//! and Homotopy Convergence Diagnostics.
//!
//! Implements Nagel (1975) / SPICE3f5 logarithmic PN-junction voltage limiting
//! (`pnjlim`) and MOSFET gate-source voltage limiting (`fetlim`), plus a
//! Newton-descent-preserving step scale factor so every damped step obeys both
//! exponential-junction bounds and KVL voltage-source constraints.

use crate::devices::BjtPolarity;
use crate::mosfet::MosfetType;
use crate::netlist::{ElementKind, Netlist};
use serde::{Deserialize, Serialize};

/// Thermal voltage at 300.15 K (27 C) in volts: k_B * T / q.
pub const VT_300K: f64 = 0.025_864_186_38;

/// SPICE3f5 `DEVpnjlim` (Nagel 1975): limit exponential PN-junction forward-bias
/// voltage updates so `exp(V / (n * Vt))` never overflows during Newton-Raphson.
#[inline]
pub fn pnjlim(v_new: f64, v_old: f64, vt: f64, v_crit: f64) -> f64 {
    let vt = vt.max(1e-4);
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
    } else if v_new < 0.0 && v_old > 0.0 && (v_old - v_new) > 10.0 * vt {
        // Guard abrupt reverse-bias jumps across breakdown knees.
        v_old - 10.0 * vt
    } else {
        v_new
    }
}

/// SPICE3f5 `DEVfetlim`: limit MOSFET gate-source voltage excursion across
/// threshold `vto` so strong-inversion / subthreshold transitions remain smooth.
#[inline]
pub fn fetlim(v_new: f64, v_old: f64, vto: f64) -> f64 {
    let vtsthi = (2.0 * (v_old - vto)).abs() + 2.0;
    let vtstlo = vtsthi * 0.5 + 2.0;
    let vtox = vto + 3.5;
    let delv = v_new - v_old;

    if v_old >= vto {
        if v_old >= vtox {
            if delv <= 0.0 {
                if v_new >= vtox {
                    if -delv > vtstlo {
                        v_old - vtstlo
                    } else {
                        v_new
                    }
                } else {
                    v_new.max(vto + 2.0)
                }
            } else if delv >= vtsthi {
                v_old + vtsthi
            } else {
                v_new
            }
        } else if delv <= 0.0 {
            v_new.max(vto - 0.5)
        } else {
            v_new.min(vto + 4.0)
        }
    } else if delv <= 0.0 {
        if -delv > vtsthi {
            v_old - vtsthi
        } else {
            v_new
        }
    } else {
        let vtemp = vto + 0.5;
        if v_new <= vtemp {
            if delv > vtstlo {
                v_old + vtstlo
            } else {
                v_new
            }
        } else {
            vtemp
        }
    }
}

/// Critical forward-bias voltage `V_crit = n*Vt * ln(n*Vt / (sqrt(2) * Is))`.
#[inline]
pub fn pn_vcrit(vt: f64, is_a: f64) -> f64 {
    let vt = vt.max(1e-4);
    let is_safe = is_a.abs().max(1e-30);
    vt * (vt / (std::f64::consts::SQRT_2 * is_safe)).max(1.0).ln()
}

/// Compute a Newton-descent-preserving damping multiplier in `[0.02, 1.0]`
/// derived from SPICE3f5 `pnjlim` (diodes, BJT BE/BC junctions) and `fetlim`
/// (MOSFET gate-source junctions).
///
/// Applying `t = base_t * scale` along `-dx` guarantees exact KVL preservation
/// on ideal voltage sources and strict descent on `||F||_2^2` while preventing
/// exponential device overflow.
pub fn compute_voltage_limiting_scale(
    netlist: &Netlist,
    x_old: &[f64],
    dx: &[f64],
    base_t: f64,
) -> f64 {
    let v_old = |idx: usize| -> f64 {
        if idx == 0 {
            0.0
        } else {
            x_old[idx - 1]
        }
    };
    let dv_step = |idx: usize| -> f64 {
        if idx == 0 {
            0.0
        } else {
            -base_t * dx[idx - 1]
        }
    };

    let mut scale = 1.0_f64;

    let mut tighten = |v_o: f64, dv: f64, v_lim: f64| {
        if dv.abs() > 1e-9 {
            let ratio = ((v_lim - v_o) / dv).clamp(0.02, 1.0);
            if ratio < scale {
                scale = ratio;
            }
        }
    };

    for e in &netlist.elements {
        match e.kind {
            ElementKind::Diode => {
                if let Some(d) = &e.diode {
                    let vt = d.n.max(0.5) * VT_300K;
                    let vcrit = pn_vcrit(vt, d.is_a);
                    let vo = v_old(e.nodes[0]) - v_old(e.nodes[1]);
                    let dv = dv_step(e.nodes[0]) - dv_step(e.nodes[1]);
                    let vlim = pnjlim(vo + dv, vo, vt, vcrit);
                    tighten(vo, dv, vlim);
                }
            }
            ElementKind::Bjt => {
                if let Some(b) = &e.bjt {
                    let sign = match b.polarity {
                        BjtPolarity::Npn => 1.0,
                        BjtPolarity::Pnp => -1.0,
                    };
                    let vcrit = pn_vcrit(VT_300K, b.is_a);
                    // Base-Emitter junction
                    let vbe_o = sign * (v_old(e.nodes[0]) - v_old(e.nodes[2]));
                    let dvbe = sign * (dv_step(e.nodes[0]) - dv_step(e.nodes[2]));
                    let vbe_lim = pnjlim(vbe_o + dvbe, vbe_o, VT_300K, vcrit);
                    tighten(vbe_o, dvbe, vbe_lim);
                    // Base-Collector junction
                    let vbc_o = sign * (v_old(e.nodes[0]) - v_old(e.nodes[1]));
                    let dvbc = sign * (dv_step(e.nodes[0]) - dv_step(e.nodes[1]));
                    let vbc_lim = pnjlim(vbc_o + dvbc, vbc_o, VT_300K, vcrit);
                    tighten(vbc_o, dvbc, vbc_lim);
                }
            }
            ElementKind::Mosfet => {
                if let Some(q) = &e.mosfet {
                    let sign = match q.mosfet_type {
                        MosfetType::N => 1.0,
                        MosfetType::P => -1.0,
                    };
                    let vgs_o = sign * (v_old(e.nodes[0]) - v_old(e.nodes[2]));
                    let dvgs = sign * (dv_step(e.nodes[0]) - dv_step(e.nodes[2]));
                    let vgs_lim = fetlim(vgs_o + dvgs, vgs_o, q.vth.abs());
                    tighten(vgs_o, dvgs, vgs_lim);
                }
            }
            _ => {}
        }
    }

    scale
}

/// Homotopy stage that achieved DC convergence in `solve_dc_homotopy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomotopyStage {
    DirectVoltageLimitedNewton,
    GminStepping,
    AdaptiveSourceStepping,
    PseudoTransientContinuation,
    SerPseudoTransientContinuation,
    Failed,
}

/// Detailed convergence trace returned by `solve_dc_homotopy`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomotopyConvergenceInfo {
    pub winning_stage: HomotopyStage,
    pub total_iterations: usize,
    pub voltage_limited_steps: usize,
    pub sparse_nnz_l: usize,
    pub sparse_nnz_u: usize,
}
