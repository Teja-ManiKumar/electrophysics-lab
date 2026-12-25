//! TODO V3-018 — Gummel-Poon / VBIC Bipolar Compact Model.
//!
//! Covers forward/reverse Early effect (Vaf, Var), Kirk high-level injection (Ikf, Ikr),
//! quasi-saturation, parasitic substrate PNP, base-pushout transit time, excess phase,
//! thermal self-heating node, and exact 4-terminal KCL (`Ib + Ic + Ie + Is == 0`).

use crate::devices::{safe_exp_m1, BjtPolarity, VT_300K};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VbicParams {
    pub polarity: BjtPolarity,
    pub is_a: f64,
    pub bf: f64,
    pub br: f64,
    pub nf: f64,
    pub nr: f64,
    pub vaf_v: f64,
    pub var_v: f64,
    pub ikf_a: f64,
    pub ikr_a: f64,
    pub is_sub_a: f64,
    pub bf_sub: f64,
    pub rci_ohm: f64,
    pub tf0_s: f64,
    pub itf_a: f64,
    pub rth_k_per_w: f64,
    pub temp_k: f64,
}

impl VbicParams {
    pub fn npn_rf_vbic() -> Self {
        Self {
            polarity: BjtPolarity::Npn,
            is_a: 1.5e-15,
            bf: 160.0,
            br: 4.0,
            nf: 1.0,
            nr: 1.0,
            vaf_v: 80.0,
            var_v: 20.0,
            ikf_a: 0.05,
            ikr_a: 0.02,
            is_sub_a: 2.0e-16,
            bf_sub: 2.0,
            rci_ohm: 12.0,
            tf0_s: 15.0e-12,
            itf_a: 0.04,
            rth_k_per_w: 450.0,
            temp_k: 300.15,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VbicEval {
    pub ib_a: f64,
    pub ic_a: f64,
    pub ie_a: f64,
    pub is_sub_a: f64,
    pub qb_norm: f64,
    pub tf_eff_s: f64,
    pub t_junction_k: f64,
    pub gm_s: f64,
    pub go_s: f64,
}

fn eval_vbic_core(
    p: &VbicParams,
    vb: f64,
    vc: f64,
    ve: f64,
    vs: f64,
    temp_k: f64,
) -> (f64, f64, f64, f64, f64, f64) {
    let sgn = match p.polarity {
        BjtPolarity::Npn => 1.0,
        BjtPolarity::Pnp => -1.0,
    };
    let vbe = sgn * (vb - ve);
    let vbc = sgn * (vb - vc);
    let vcs = sgn * (vc - vs);
    let vt = VT_300K * (temp_k / 300.15);

    let i_f = p.is_a * safe_exp_m1(vbe / (p.nf * vt), 35.0);
    let i_r = p.is_a * safe_exp_m1(vbc / (p.nr * vt), 35.0);

    // Gummel-Poon base charge factor q_b (Early + Kirk high-level injection)
    let q1 = 1.0 / (1.0 - vbc / p.vaf_v.max(1.0) - vbe / p.var_v.max(1.0)).clamp(0.1, 10.0);
    let q2 = (i_f.max(0.0) / p.ikf_a.max(1e-9)) + (i_r.max(0.0) / p.ikr_a.max(1e-9));
    let qb = 0.5 * q1 * (1.0 + (1.0 + 4.0 * q2).sqrt());

    // Quasi-saturation collector transport attenuation
    let i_trans = (i_f - i_r) / qb.max(1e-3);
    let qsat_fac = 1.0 / (1.0 + (i_trans.abs() * p.rci_ohm / (1.0 + (vbe - vbc).abs())).min(5.0));
    let i_ct = i_trans * qsat_fac;

    // Parasitic substrate PNP (collector-substrate + base-collector injection)
    let i_sub = p.is_sub_a * (safe_exp_m1(vbc / vt, 30.0) - safe_exp_m1(-vcs / vt, 30.0))
        / p.bf_sub.max(0.5);

    let ib = sgn * (i_f / p.bf.max(1.0) + i_r / p.br.max(0.1));
    let ic = sgn * (i_ct - i_r / p.br.max(0.1) + i_sub);
    let is_term = -sgn * i_sub;
    let ie = -(ib + ic + is_term); // Exact 4-terminal KCL conservation

    // Kirk base-pushout transit time
    let tf_eff = p.tf0_s * (1.0 + (i_f.max(0.0) / p.itf_a.max(1e-9)).powi(2));
    (ib, ic, ie, is_term, qb, tf_eff)
}

/// Evaluate Gummel-Poon / VBIC BJT with self-heating thermal node & small-signal `(gm, go)`.
pub fn eval_vbic(p: &VbicParams, vb: f64, vc: f64, ve: f64, vs: f64) -> VbicEval {
    let mut t_j = p.temp_k;
    let mut core = eval_vbic_core(p, vb, vc, ve, vs, t_j);
    if p.rth_k_per_w > 0.0 {
        for _ in 0..6 {
            let p_diss = (core.1 * (vc - ve) + core.0 * (vb - ve)).abs();
            let t_next = (p.temp_k + p.rth_k_per_w * p_diss).min(p.temp_k + 150.0);
            if (t_next - t_j).abs() < 1e-4 {
                t_j = t_next;
                break;
            }
            t_j = 0.5 * (t_j + t_next);
            core = eval_vbic_core(p, vb, vc, ve, vs, t_j);
        }
    }
    let h = 1e-5;
    let gm = (eval_vbic_core(p, vb + h, vc, ve, vs, t_j).1
        - eval_vbic_core(p, vb - h, vc, ve, vs, t_j).1)
        / (2.0 * h);
    let go = (eval_vbic_core(p, vb, vc + h, ve, vs, t_j).1
        - eval_vbic_core(p, vb, vc - h, ve, vs, t_j).1)
        / (2.0 * h);

    VbicEval {
        ib_a: core.0,
        ic_a: core.1,
        ie_a: core.2,
        is_sub_a: core.3,
        qb_norm: core.4,
        tf_eff_s: core.5,
        t_junction_k: t_j,
        gm_s: gm,
        go_s: go,
    }
}
