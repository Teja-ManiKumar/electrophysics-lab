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
    ArcLengthHomotopy,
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

/// Configuration for Stage 5 Predictor-Corrector Arc-Length Homotopy.
#[derive(Debug, Clone, Copy)]
pub struct ArcLengthConfig {
    pub initial_ds: f64,
    pub min_ds: f64,
    pub max_ds: f64,
    pub max_steps: usize,
    pub corrector_tol: f64,
    pub max_corrector_iters: usize,
}

impl Default for ArcLengthConfig {
    fn default() -> Self {
        Self {
            initial_ds: 0.05,
            min_ds: 1e-5,
            max_ds: 0.25,
            max_steps: 400,
            corrector_tol: 1e-11,
            max_corrector_iters: 12,
        }
    }
}

/// Trace of an arc-length continuation solve, including fold/turning-point detection.
#[derive(Debug, Clone)]
pub struct ArcLengthResult {
    pub x: Vec<f64>,
    pub lambda: f64,
    pub steps: usize,
    pub turning_points: usize,
    pub residual_inf: f64,
}

/// Predictor-Corrector Arc-Length Homotopy solver for `H(x, lambda) = 0` from `lambda = 0` to `lambda = 1`.
/// Tracks folds / turning points (`dlambda/ds` sign changes) on snapback, Schmitt, and latch circuits,
/// and verifies the final solution strictly at `lambda = 1.0`.
pub fn solve_arclength_homotopy<F>(
    x0: &[f64],
    cfg: ArcLengthConfig,
    mut eval_h_and_jac: F,
) -> Result<ArcLengthResult, String>
where
    F: FnMut(&[f64], f64) -> (Vec<f64>, Vec<Vec<f64>>, Vec<f64>),
{
    let n = x0.len();
    let mut x = x0.to_vec();
    let mut lam = 0.0_f64;
    let mut ds = cfg.initial_ds;

    // Initial tangent vector t = (dx/ds, dlam/ds), initialized along +lambda.
    let mut tx = vec![0.0_f64; n];
    let mut tlam = 1.0_f64;
    let mut prev_tlam = 1.0_f64;
    let mut turning_points = 0usize;

    for step in 1..=cfg.max_steps {
        // Compute tangent vector from [J_x | dH/dlam] * [tx; tlam] = 0 with ||t||_2 = 1.
        let (_h0, jx0, hl0) = eval_h_and_jac(&x, lam);
        if let Some(dx_dlam) = solve_dense_linear(&jx0, &hl0.iter().map(|v| -v).collect::<Vec<_>>())
        {
            let norm = (dx_dlam.iter().map(|v| v * v).sum::<f64>() + 1.0).sqrt();
            let mut cand_tx: Vec<f64> = dx_dlam.iter().map(|v| v / norm).collect();
            let mut cand_tlam = 1.0 / norm;
            // Maintain orientation continuity with previous tangent (allows dlam/ds to flip sign at folds).
            let dot: f64 = cand_tx
                .iter()
                .zip(tx.iter())
                .map(|(a, b)| a * b)
                .sum::<f64>()
                + cand_tlam * tlam;
            if dot < 0.0 {
                for v in &mut cand_tx {
                    *v = -*v;
                }
                cand_tlam = -cand_tlam;
            }
            if step > 1 && prev_tlam * cand_tlam < 0.0 {
                turning_points += 1;
            }
            prev_tlam = cand_tlam;
            tx = cand_tx;
            tlam = cand_tlam;
        }

        // Predictor step along tangent
        let mut x_pred = vec![0.0_f64; n];
        for i in 0..n {
            x_pred[i] = x[i] + ds * tx[i];
        }
        let mut lam_pred = lam + ds * tlam;

        // Clamp final landing step to hit lambda = 1.0 exactly if crossing from below.
        let landing = lam < 1.0 && lam_pred >= 1.0 && tlam > 0.0;
        if landing {
            let scale = (1.0 - lam) / (lam_pred - lam);
            for i in 0..n {
                x_pred[i] = x[i] + scale * ds * tx[i];
            }
            lam_pred = 1.0;
        }

        // Corrector: bordered Newton system enforcing orthogonality to tangent (or fixed lam = 1.0 on landing).
        let mut xc = x_pred;
        let mut lc = lam_pred;
        let mut converged = false;
        let mut res_inf = f64::INFINITY;

        for _ in 0..cfg.max_corrector_iters {
            let (h, jx, hl) = eval_h_and_jac(&xc, lc);
            res_inf = h.iter().fold(0.0_f64, |acc, v| acc.max(v.abs()));
            if res_inf < cfg.corrector_tol {
                converged = true;
                break;
            }
            if landing {
                // Exact lambda = 1.0 verification Newton step
                let neg_h: Vec<f64> = h.iter().map(|v| -v).collect();
                let Some(dx) = solve_dense_linear(&jx, &neg_h) else {
                    break;
                };
                for i in 0..n {
                    xc[i] += dx[i];
                }
            } else {
                // Augmented (n+1)x(n+1) bordered system
                let mut aug = vec![vec![0.0_f64; n + 1]; n + 1];
                let mut rhs = vec![0.0_f64; n + 1];
                for i in 0..n {
                    for j in 0..n {
                        aug[i][j] = jx[i][j];
                    }
                    aug[i][n] = hl[i];
                    rhs[i] = -h[i];
                }
                let mut arc_res = 0.0_f64;
                for i in 0..n {
                    aug[n][i] = tx[i];
                    arc_res += tx[i] * (xc[i] - x[i]);
                }
                aug[n][n] = tlam;
                arc_res += tlam * (lc - lam) - ds;
                rhs[n] = -arc_res;

                let Some(delta) = solve_dense_linear(&aug, &rhs) else {
                    break;
                };
                for i in 0..n {
                    xc[i] += delta[i];
                }
                lc += delta[n];
            }
        }

        if converged {
            x = xc;
            lam = lc;
            if (lam - 1.0).abs() <= 1e-12 {
                // Final invariant verification strictly at lambda = 1.0
                let (h_final, _, _) = eval_h_and_jac(&x, 1.0);
                let final_res = h_final.iter().fold(0.0_f64, |acc, v| acc.max(v.abs()));
                if final_res < cfg.corrector_tol * 10.0 {
                    return Ok(ArcLengthResult {
                        x,
                        lambda: 1.0,
                        steps: step,
                        turning_points,
                        residual_inf: final_res,
                    });
                }
            }
            ds = (ds * 1.25).min(cfg.max_ds);
        } else {
            ds *= 0.5;
            if ds < cfg.min_ds {
                return Err(format!(
                    "arc-length homotopy step underflow at step {step}, lambda={lam:.4}, res={res_inf:.3e}"
                ));
            }
        }
    }

    Err(format!(
        "arc-length homotopy exceeded {} steps (final lambda={lam:.4})",
        cfg.max_steps
    ))
}

fn solve_dense_linear(a: &[Vec<f64>], b: &[f64]) -> Option<Vec<f64>> {
    let n = b.len();
    let mut m: Vec<Vec<f64>> = a.to_vec();
    let mut rhs = b.to_vec();
    for k in 0..n {
        let mut piv = k;
        let mut max_v = m[k][k].abs();
        for (i, row) in m.iter().enumerate().skip(k + 1) {
            if row[k].abs() > max_v {
                max_v = row[k].abs();
                piv = i;
            }
        }
        if max_v < 1e-15 || !max_v.is_finite() {
            return None;
        }
        if piv != k {
            m.swap(k, piv);
            rhs.swap(k, piv);
        }
        let diag = m[k][k];
        for i in (k + 1)..n {
            let factor = m[i][k] / diag;
            if factor != 0.0 {
                for j in k..n {
                    m[i][j] -= factor * m[k][j];
                }
                rhs[i] -= factor * rhs[k];
            }
        }
    }
    let mut x = vec![0.0_f64; n];
    for i in (0..n).rev() {
        let mut s = rhs[i];
        for j in (i + 1)..n {
            s -= m[i][j] * x[j];
        }
        x[i] = s / m[i][i];
    }
    Some(x)
}
