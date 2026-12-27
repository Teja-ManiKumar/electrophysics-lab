//! MNA DC solver — numeric-Jacobian Newton–Raphson with damped stepping,
//! source stepping, and gmin escalation. Faithful port of
//! `packages/physics-engine/src/mna.mjs` → `solveDC` (the ±1e-9 parity oracle).
//!
//! WP-2.2: MOSFET conduction dispatches on the per-device compact model —
//! `ShichmanHodges` (the unchanged WP-2.1 parity path) or the ngspice-
//! calibrated BSIM level of `crate::bsim`. Uncharacterized BSIM profiles are
//! refused fail-closed at admission time before any Newton iteration.

use crate::bsim::{self, BsimOp, MosfetModel, SoaTelemetry};
use crate::devices::{bjt_terminal_currents, diode_current};
use crate::homotopy::{compute_voltage_limiting_scale, HomotopyConvergenceInfo, HomotopyStage};
use crate::mosfet::operating_point;
use crate::netlist::{ElementKind, Netlist};
use crate::sparse::{
    fill_reducing_ordering, SparseCscMatrix, SparseLuFactor, SparseTripletBuilder,
};
use ep_core::admission::{AdmissionController, AdmissionDecision};
use std::collections::{BTreeMap, VecDeque};

#[derive(Debug, Clone)]
pub struct SolveOptions {
    pub max_newton_steps: usize,
    pub max_step: f64,
    pub tolerance: f64,
    pub source_stepping: bool,
    pub gmin: f64,
    /// Optional WP-9.1 multi-corner & temperature operating condition for BSIM devices.
    pub condition: Option<bsim::OperatingCondition>,
}

impl Default for SolveOptions {
    fn default() -> Self {
        Self {
            max_newton_steps: 60,
            max_step: 1.0,
            tolerance: 1e-9,
            source_stepping: true,
            gmin: 1e-12,
            condition: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SolveResult {
    pub converged: bool,
    pub iterations: usize,
    pub escalated: bool,
    /// Node voltages including ground (index 0 = 0.0).
    pub node_voltages: Vec<f64>,
    pub branch_currents: Vec<f64>,
    pub device_currents: BTreeMap<String, f64>,
    pub device_power: BTreeMap<String, f64>,
    /// ‖F‖∞ of the converged residual (gmin terms included).
    pub residual_norm: f64,
    /// Per-device BSIM telemetry at the converged operating point (gm/gds,
    /// charge-conserving Cgs/Cgd, region classification, SOA status). Empty
    /// for pure square-law netlists.
    pub device_bsim: BTreeMap<String, BsimDeviceTelemetry>,
}

/// BSIM-level telemetry for one device (Phase 4 DVFS consumes Cgs/Cgd).
#[derive(Debug, Clone)]
pub struct BsimDeviceTelemetry {
    pub op: BsimOp,
    pub soa: Option<SoaTelemetry>,
}

#[derive(Debug, Clone)]
pub enum SolveError {
    /// Admission refused the workload (fail-closed, honest reason inside).
    Refused(AdmissionDecision),
}

impl std::fmt::Display for SolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SolveError::Refused(d) => write!(f, "admission refused: {}", d.reason),
        }
    }
}

/// Push unique non-ground node column indices (`node - 1`) into a small fixed array.
#[inline]
fn unique_node_cols(nodes: &[usize]) -> ([usize; 4], usize) {
    let mut cols = [0usize; 4];
    let mut len = 0usize;
    for &nd in nodes {
        if nd == 0 {
            continue;
        }
        let c = nd - 1;
        if !cols[..len].contains(&c) {
            cols[len] = c;
            len += 1;
        }
    }
    (cols, len)
}

/// Assemble the exact MNA Jacobian in Compressed Sparse Column (CSC) format in
/// O(|E|) element stamps instead of O(n^2) dense allocation and O(n * |E|)
/// full-residual finite-difference sweeps.
///
/// Linear stamps (R, VSource, gmin, pseudo_g) are analytical; nonlinear devices
/// (MOSFET/BSIM, Diode, BJT, VCVS) compute local central differences over their
/// deduplicated connected nodes, preserving exact parity with `residual()`.
fn assemble_sparse_jacobian(ctx: &ResidualContext, x: &[f64], pseudo_g: f64) -> SparseCscMatrix {
    let netlist = ctx.netlist;
    let n_nodes = netlist.n_nodes();
    let n_v = n_nodes - 1;
    let n = n_v + netlist.v_source_count();
    let mut builder = SparseTripletBuilder::with_capacity(n, netlist.elements.len() * 6 + n_v);

    let v_at = |idx: usize, pert_col: usize, delta: f64| -> f64 {
        if idx == 0 {
            0.0
        } else {
            let c = idx - 1;
            if c == pert_col {
                x[c] + delta
            } else {
                x[c]
            }
        }
    };

    let mut branch_index = 0usize;
    for e in &netlist.elements {
        match e.kind {
            ElementKind::Resistor => {
                let g = 1.0 / e.r;
                let n0 = e.nodes[0];
                let n1 = e.nodes[1];
                if n0 != 0 {
                    builder.add(n0 - 1, n0 - 1, g);
                }
                if n1 != 0 {
                    builder.add(n1 - 1, n1 - 1, g);
                }
                if n0 != 0 && n1 != 0 {
                    builder.add(n0 - 1, n1 - 1, -g);
                    builder.add(n1 - 1, n0 - 1, -g);
                }
            }
            ElementKind::VSource => {
                let b = n_v + branch_index;
                let n0 = e.nodes[0];
                let n1 = e.nodes[1];
                if n0 != 0 {
                    builder.add(n0 - 1, b, 1.0);
                    builder.add(b, n0 - 1, 1.0);
                }
                if n1 != 0 {
                    builder.add(n1 - 1, b, -1.0);
                    builder.add(b, n1 - 1, -1.0);
                }
                branch_index += 1;
            }
            ElementKind::ISource => {}
            ElementKind::Mosfet => {
                let q = e.mosfet.as_ref().expect("mosfet params");
                let gn = e.nodes[0];
                let dn = e.nodes[1];
                let sn = e.nodes[2];
                if e.gate_shorted {
                    let g_gs = 1.0 / e.gate_short_r;
                    if gn != 0 {
                        builder.add(gn - 1, gn - 1, g_gs);
                    }
                    if sn != 0 {
                        builder.add(sn - 1, sn - 1, g_gs);
                    }
                    if gn != 0 && sn != 0 {
                        builder.add(gn - 1, sn - 1, -g_gs);
                        builder.add(sn - 1, gn - 1, -g_gs);
                    }
                }
                let (cols, col_len) = unique_node_cols(&[gn, dn, sn]);
                for &col in &cols[..col_len] {
                    let h = (1e-7_f64).max(x[col].abs() * 1e-7);
                    let inv_2h = 0.5 / h;
                    let (ip, dp_in) = mosfet_conduction(
                        q,
                        v_at(gn, col, h),
                        v_at(dn, col, h),
                        v_at(sn, col, h),
                        ctx.condition.as_ref(),
                    );
                    let (id_p, is_p) = if dp_in { (ip, -ip) } else { (-ip, ip) };
                    let (im, dm_in) = mosfet_conduction(
                        q,
                        v_at(gn, col, -h),
                        v_at(dn, col, -h),
                        v_at(sn, col, -h),
                        ctx.condition.as_ref(),
                    );
                    let (id_m, is_m) = if dm_in { (im, -im) } else { (-im, im) };
                    if dn != 0 {
                        builder.add(dn - 1, col, (id_p - id_m) * inv_2h);
                    }
                    if sn != 0 {
                        builder.add(sn - 1, col, (is_p - is_m) * inv_2h);
                    }
                }
            }
            ElementKind::Diode => {
                let d = e.diode.as_ref().expect("diode params");
                let pn = e.nodes[0];
                let nn = e.nodes[1];
                let (cols, col_len) = unique_node_cols(&[pn, nn]);
                for &col in &cols[..col_len] {
                    let h = (1e-7_f64).max(x[col].abs() * 1e-7);
                    let inv_2h = 0.5 / h;
                    let ip = diode_current(d, v_at(pn, col, h) - v_at(nn, col, h));
                    let im = diode_current(d, v_at(pn, col, -h) - v_at(nn, col, -h));
                    let di = (ip - im) * inv_2h;
                    if pn != 0 {
                        builder.add(pn - 1, col, di);
                    }
                    if nn != 0 {
                        builder.add(nn - 1, col, -di);
                    }
                }
            }
            ElementKind::Bjt => {
                let bjt = e.bjt.as_ref().expect("bjt params");
                let bn = e.nodes[0];
                let cn = e.nodes[1];
                let en = e.nodes[2];
                let (cols, col_len) = unique_node_cols(&[bn, cn, en]);
                for &col in &cols[..col_len] {
                    let h = (1e-7_f64).max(x[col].abs() * 1e-7);
                    let inv_2h = 0.5 / h;
                    let (ib_p, ic_p, ie_p) = bjt_terminal_currents(
                        bjt,
                        v_at(bn, col, h),
                        v_at(cn, col, h),
                        v_at(en, col, h),
                    );
                    let (ib_m, ic_m, ie_m) = bjt_terminal_currents(
                        bjt,
                        v_at(bn, col, -h),
                        v_at(cn, col, -h),
                        v_at(en, col, -h),
                    );
                    if bn != 0 {
                        builder.add(bn - 1, col, (ib_p - ib_m) * inv_2h);
                    }
                    if cn != 0 {
                        builder.add(cn - 1, col, (ic_p - ic_m) * inv_2h);
                    }
                    if en != 0 {
                        builder.add(en - 1, col, (ie_p - ie_m) * inv_2h);
                    }
                }
            }
            ElementKind::Vcvs => {
                let amp = e.vcvs.as_ref().expect("vcvs params");
                let out_p = e.nodes[0];
                let out_n = e.nodes[1];
                let in_p = e.nodes[2];
                let in_n = e.node4;

                let g_in = 1.0 / amp.r_in_ohm.max(1.0);
                if in_p != 0 {
                    builder.add(in_p - 1, in_p - 1, g_in);
                }
                if in_n != 0 {
                    builder.add(in_n - 1, in_n - 1, g_in);
                }
                if in_p != 0 && in_n != 0 {
                    builder.add(in_p - 1, in_n - 1, -g_in);
                    builder.add(in_n - 1, in_p - 1, -g_in);
                }

                let r_out = amp.r_out_ohm.max(1e-6);
                let g_out = 1.0 / r_out;
                if out_p != 0 {
                    builder.add(out_p - 1, out_p - 1, g_out);
                }
                if out_n != 0 {
                    builder.add(out_n - 1, out_n - 1, g_out);
                }
                if out_p != 0 && out_n != 0 {
                    builder.add(out_p - 1, out_n - 1, -g_out);
                    builder.add(out_n - 1, out_p - 1, -g_out);
                }

                let eff_gain = if ctx.src_scale < 1.0 && amp.gain.abs() > 10.0 {
                    amp.gain.signum()
                        * 10.0_f64.powf(1.0 + (amp.gain.abs().log10() - 1.0) * ctx.src_scale)
                } else {
                    amp.gain
                };
                let (cols, col_len) = unique_node_cols(&[in_p, in_n]);
                for &col in &cols[..col_len] {
                    let h = (1e-7_f64).max(x[col].abs() * 1e-7);
                    let inv_2h = 0.5 / h;
                    let vt_p = amp.target_voltage_with_gain(
                        v_at(in_p, col, h) - v_at(in_n, col, h),
                        eff_gain,
                    );
                    let vt_m = amp.target_voltage_with_gain(
                        v_at(in_p, col, -h) - v_at(in_n, col, -h),
                        eff_gain,
                    );
                    let di_ctrl = -((vt_p - vt_m) * inv_2h) * g_out;
                    if out_p != 0 {
                        builder.add(out_p - 1, col, di_ctrl);
                    }
                    if out_n != 0 {
                        builder.add(out_n - 1, col, -di_ctrl);
                    }
                }
            }
            ElementKind::Macromodel => {
                if let Some(mm) = e.macromodel.as_ref() {
                    let y_dc = mm.dc_admittance();
                    for (ri, &rn) in mm.port_nodes.iter().enumerate() {
                        if rn == 0 {
                            continue;
                        }
                        for (ci, &cn) in mm.port_nodes.iter().enumerate() {
                            if cn == 0 {
                                continue;
                            }
                            let g = y_dc[ri][ci];
                            if g.is_finite() && g.abs() > 0.0 {
                                builder.add(rn - 1, cn - 1, g);
                            }
                        }
                    }
                }
            }
            ElementKind::VerilogA => {
                if let Some(va) = e.va_device.as_ref() {
                    let v_ports: Vec<f64> = va
                        .port_nodes
                        .iter()
                        .map(|&ni| if ni == 0 { 0.0 } else { x[ni - 1] })
                        .collect();
                    if let Ok(st) = va.module.eval_stamp(
                        &v_ports,
                        &va.params,
                        va.temp_k,
                        crate::va_compiler::VaAnalysisKind::Dc,
                        &[],
                        0.0,
                    ) {
                        for (ri, &rn) in va.port_nodes.iter().enumerate() {
                            if rn == 0 {
                                continue;
                            }
                            for (ci, &cn) in va.port_nodes.iter().enumerate() {
                                if cn == 0 {
                                    continue;
                                }
                                let g = st.g_jacobian[ri][ci];
                                if g.is_finite() && g.abs() > 0.0 {
                                    builder.add(rn - 1, cn - 1, g);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let diag_g = ctx.gmin + pseudo_g;
    if diag_g != 0.0 {
        for r in 0..n_v {
            builder.add(r, r, diag_g);
        }
    }

    builder.to_csc()
}

#[derive(Clone, Copy)]
struct ResidualContext<'a> {
    netlist: &'a Netlist,
    src_scale: f64,
    gmin: f64,
    condition: Option<bsim::OperatingCondition>,
}

/// Unified MOSFET conduction op `(i, in_is_drain)` for the residual stamps:
/// the Shichman–Hodges parity path, or the BSIM level on magnitude
/// coordinates. Uncharacterized BSIM profiles never reach here — `solve_dc`
/// refuses them at admission.
fn mosfet_conduction(
    q: &crate::mosfet::MosfetParams,
    vg: f64,
    vd: f64,
    vs: f64,
    condition: Option<&bsim::OperatingCondition>,
) -> (f64, bool) {
    match q.model {
        MosfetModel::ShichmanHodges => {
            let op = operating_point(q, vg, vd, vs);
            (op.i, op.in_is_drain)
        }
        MosfetModel::Bsim(id) => {
            let p = bsim::profile(id);
            let op = match condition {
                Some(cond) => {
                    bsim::operating_point_at_condition_newton(p, vg, vd, vs, q.w_um, q.l_um, cond)
                        .expect("bsim condition gated by the solve admission pre-check")
                }
                None => bsim::operating_point(p, vg, vd, vs, q.w_um, q.l_um)
                    .expect("bsim profile gated by the solve admission pre-check"),
            };
            (op.i, op.in_is_drain)
        }
    }
}

fn residual(ctx: &ResidualContext, x: &[f64], out: &mut [f64]) {
    let netlist = ctx.netlist;
    out.fill(0.0);
    let n_nodes = netlist.n_nodes();
    let v = |idx: usize| -> f64 {
        if idx == 0 {
            0.0
        } else {
            x[idx - 1]
        }
    };
    // Branch-current lookup: V sources in stamp order → x[n_nodes-1+k].
    let mut branch_index = 0usize;
    for e in &netlist.elements {
        match e.kind {
            ElementKind::Resistor => {
                let i = (v(e.nodes[0]) - v(e.nodes[1])) / e.r;
                if e.nodes[0] != 0 {
                    out[e.nodes[0] - 1] += i;
                }
                if e.nodes[1] != 0 {
                    out[e.nodes[1] - 1] -= i;
                }
            }
            ElementKind::VSource => {
                let i = x[n_nodes - 1 + branch_index];
                if e.nodes[0] != 0 {
                    out[e.nodes[0] - 1] += i;
                }
                if e.nodes[1] != 0 {
                    out[e.nodes[1] - 1] -= i;
                }
                out[n_nodes - 1 + branch_index] =
                    v(e.nodes[0]) - v(e.nodes[1]) - e.v * ctx.src_scale;
                branch_index += 1;
            }
            ElementKind::ISource => {
                let i = e.i * ctx.src_scale;
                if e.nodes[0] != 0 {
                    out[e.nodes[0] - 1] -= i;
                }
                if e.nodes[1] != 0 {
                    out[e.nodes[1] - 1] += i;
                }
            }
            ElementKind::Mosfet => {
                let q = e.mosfet.as_ref().expect("mosfet params");
                let vg = v(e.nodes[0]);
                let vd = v(e.nodes[1]);
                let vs = v(e.nodes[2]);
                if e.gate_shorted {
                    // Permanent oxide-breakdown fault: gate tied to source through R.
                    let i = (vg - vs) / e.gate_short_r;
                    if e.nodes[0] != 0 {
                        out[e.nodes[0] - 1] += i;
                    }
                    if e.nodes[2] != 0 {
                        out[e.nodes[2] - 1] -= i;
                    }
                }
                let (i, in_is_drain) = mosfet_conduction(q, vg, vd, vs, ctx.condition.as_ref());
                let in_idx = if in_is_drain { e.nodes[1] } else { e.nodes[2] };
                let out_idx = if in_is_drain { e.nodes[2] } else { e.nodes[1] };
                if in_idx != 0 {
                    out[in_idx - 1] += i;
                }
                if out_idx != 0 {
                    out[out_idx - 1] -= i;
                }
            }
            ElementKind::Diode => {
                let d = e.diode.as_ref().expect("diode params");
                let i = diode_current(d, v(e.nodes[0]) - v(e.nodes[1]));
                if e.nodes[0] != 0 {
                    out[e.nodes[0] - 1] += i;
                }
                if e.nodes[1] != 0 {
                    out[e.nodes[1] - 1] -= i;
                }
            }
            ElementKind::Bjt => {
                let bjt = e.bjt.as_ref().expect("bjt params");
                let (ib, ic, ie) =
                    bjt_terminal_currents(bjt, v(e.nodes[0]), v(e.nodes[1]), v(e.nodes[2]));
                if e.nodes[0] != 0 {
                    out[e.nodes[0] - 1] += ib;
                }
                if e.nodes[1] != 0 {
                    out[e.nodes[1] - 1] += ic;
                }
                if e.nodes[2] != 0 {
                    out[e.nodes[2] - 1] += ie;
                }
            }
            ElementKind::Vcvs => {
                let amp = e.vcvs.as_ref().expect("vcvs params");
                let v_diff = v(e.nodes[2]) - v(e.node4);
                let i_in = v_diff / amp.r_in_ohm.max(1.0);
                if e.nodes[2] != 0 {
                    out[e.nodes[2] - 1] += i_in;
                }
                if e.node4 != 0 {
                    out[e.node4 - 1] -= i_in;
                }
                let eff_gain = if ctx.src_scale < 1.0 && amp.gain.abs() > 10.0 {
                    amp.gain.signum()
                        * 10.0_f64.powf(1.0 + (amp.gain.abs().log10() - 1.0) * ctx.src_scale)
                } else {
                    amp.gain
                };
                let v_target = amp.target_voltage_with_gain(v_diff, eff_gain);
                let i_out = (v(e.nodes[0]) - v(e.nodes[1]) - v_target) / amp.r_out_ohm.max(1e-6);
                if e.nodes[0] != 0 {
                    out[e.nodes[0] - 1] += i_out;
                }
                if e.nodes[1] != 0 {
                    out[e.nodes[1] - 1] -= i_out;
                }
            }
            ElementKind::Macromodel => {
                if let Some(mm) = e.macromodel.as_ref() {
                    let y_dc = mm.dc_admittance();
                    let v_ports: Vec<f64> = mm.port_nodes.iter().map(|&ni| v(ni)).collect();
                    for (ri, &rn) in mm.port_nodes.iter().enumerate() {
                        if rn != 0 {
                            let i_r: f64 = y_dc[ri]
                                .iter()
                                .zip(v_ports.iter())
                                .map(|(g, vp)| g * vp)
                                .sum();
                            out[rn - 1] += i_r;
                        }
                    }
                }
            }
            ElementKind::VerilogA => {
                if let Some(va) = e.va_device.as_ref() {
                    let v_ports: Vec<f64> = va.port_nodes.iter().map(|&ni| v(ni)).collect();
                    if let Ok(st) = va.module.eval_stamp(
                        &v_ports,
                        &va.params,
                        va.temp_k,
                        crate::va_compiler::VaAnalysisKind::Dc,
                        &[],
                        0.0,
                    ) {
                        for (ri, &rn) in va.port_nodes.iter().enumerate() {
                            if rn != 0 {
                                out[rn - 1] += st.f_currents[ri];
                            }
                        }
                    }
                }
            }
        }
    }
    // gmin leakage to ground folded into the residual (Jacobian stays consistent).
    for (x_i, out_i) in x
        .iter()
        .take(n_nodes - 1)
        .zip(out.iter_mut().take(n_nodes - 1))
    {
        *out_i += ctx.gmin * x_i;
    }
}

/// Infinity norm that fails closed (`f64::NAN`) on any non-finite element.
/// Unlike `0.0_f64.max(f64::NAN)` (which evaluates to `0.0`), this guarantees
/// non-finite residuals can never satisfy `norm < tolerance`.
fn inf_norm_strict(buf: &[f64]) -> f64 {
    let mut max_abs = 0.0_f64;
    for &v in buf {
        if !v.is_finite() {
            return f64::NAN;
        }
        let a = v.abs();
        if a > max_abs {
            max_abs = a;
        }
    }
    max_abs
}
/// One Newton loop at a given source scale and gmin. Returns converged?
fn newton_loop(
    netlist: &Netlist,
    src_scale: f64,
    gmin: f64,
    x: &mut [f64],
    opts: &SolveOptions,
    iterations: &mut usize,
) -> bool {
    let n = netlist.n_nodes() - 1 + netlist.v_source_count();
    let ctx = ResidualContext {
        netlist,
        src_scale,
        gmin,
        condition: opts.condition,
    };
    let mut f = vec![0.0; n];
    let mut f2 = vec![0.0; n];
    let mut x_trial = vec![0.0; n];
    let mut cached_perm: Option<Vec<usize>> = None;

    let norm_of = inf_norm_strict;

    for _ in 0..opts.max_newton_steps {
        *iterations += 1;
        ctx_res(&ctx, x, &mut f);
        let norm = norm_of(&f);
        if norm < opts.tolerance {
            return true;
        }
        // Sparse CSC Jacobian assembly (analytical linear + local central-diff
        // nonlinear stamps) + cached fill-reducing Minimum-Degree sparse LU.
        let j_csc = assemble_sparse_jacobian(&ctx, x, 0.0);
        let perm = cached_perm.get_or_insert_with(|| fill_reducing_ordering(&j_csc));
        let lu = SparseLuFactor::factorize_with_ordering(&j_csc, perm, 0.1);
        // Damped Newton step with L2-merit backtracking line search (prevents
        // rail-to-rail oscillation on high-gain op-amps and steep diode knees).
        let dx = lu.solve(&f);
        if dx.iter().any(|v| !v.is_finite()) {
            return false;
        }
        let mut worst: f64 = 0.0;
        for d in dx.iter().take(netlist.n_nodes() - 1) {
            worst = worst.max(d.abs());
        }
        let base_t = if worst > opts.max_step {
            opts.max_step / worst
        } else {
            1.0
        };
        if base_t < 0.02 && worst > 1e3 {
            return false;
        }
        let f_l2_sq: f64 = f.iter().map(|v| v * v).sum();
        let mut t = base_t;
        let mut best_t = base_t;
        let mut best_l2 = f64::INFINITY;
        for _bt in 0..24 {
            for ii in 0..n {
                x_trial[ii] = x[ii] - t * dx[ii];
            }
            ctx_res(&ctx, &x_trial, &mut f2);
            let trial_l2: f64 = f2.iter().map(|v| v * v).sum();
            if trial_l2.is_finite() && trial_l2 < best_l2 {
                best_l2 = trial_l2;
                best_t = t;
            }
            if trial_l2.is_finite() && trial_l2 <= f_l2_sq {
                break;
            }
            t *= 0.5;
        }
        if !best_l2.is_finite() {
            return false;
        }
        for ii in 0..n {
            x[ii] -= best_t * dx[ii];
        }
    }
    // Final residual check after exhausting steps.
    ctx_res(&ctx, x, &mut f);
    norm_of(&f) < opts.tolerance
}

fn ctx_res(ctx: &ResidualContext, x: &[f64], out: &mut [f64]) {
    residual(ctx, x, out);
}

/// Solve the DC operating point. Admission is enforced before any allocation.
pub fn solve_dc(
    netlist: &Netlist,
    opts: &SolveOptions,
    admission: &AdmissionController,
) -> Result<SolveResult, SolveError> {
    solve_dc_inner(netlist, opts, admission, None)
}

/// Track 6A: Warm-started DC solve for transient companion timesteps.
/// Reuses solve_dc's exact admission and BSIM guards, attempts un-ramped
/// Newton from warm_x first, and falls back to full source stepping + the
/// 4-stage industrial continuation ladder if warm-start stalls.
pub fn solve_dc_warm(
    netlist: &Netlist,
    opts: &SolveOptions,
    admission: &AdmissionController,
    warm_x: Option<&[f64]>,
) -> Result<SolveResult, SolveError> {
    solve_dc_inner(netlist, opts, admission, warm_x)
}

fn solve_dc_inner(
    netlist: &Netlist,
    opts: &SolveOptions,
    admission: &AdmissionController,
    warm_x: Option<&[f64]>,
) -> Result<SolveResult, SolveError> {
    let decision = admission.admit(&ep_core::admission::AdmissionRequest::Mna {
        nodes: netlist.n_nodes(),
        voltage_sources: netlist.v_source_count(),
    });
    if !decision.admitted {
        return Err(SolveError::Refused(decision));
    }

    // WP-2.2 fail-closed model gate: every BSIM device must have a
    // ngspice-characterized table. Refusing is honest — never silently
    // degrade to a fabricated substitute (Level-1 INSUFFICIENT_MODEL_DATA).
    for e in &netlist.elements {
        if e.kind == ElementKind::Mosfet {
            let q = e.mosfet.as_ref().expect("mosfet params");
            if let MosfetModel::Bsim(id) = q.model {
                if !bsim::is_characterized(id) {
                    let p = bsim::profile(id);
                    return Err(SolveError::Refused(AdmissionDecision {
                        admitted: false,
                        reason: format!(
                            "BSIM device '{}' ({}): no ngspice-characterized table — refusing fail-closed. {}",
                            p.device, p.pdk, bsim::ASAP7_NOT_CHARACTERIZED
                        ),
                    }));
                }
                if let Some(cond) = &opts.condition {
                    let p = bsim::profile(id);
                    if let Err(err) = bsim::check_condition_static(p, cond) {
                        return Err(SolveError::Refused(AdmissionDecision {
                            admitted: false,
                            reason: format!("{err}"),
                        }));
                    }
                }
            }
        }
    }

    let n_nodes = netlist.n_nodes();
    let m = netlist.v_source_count();
    let n = n_nodes - 1 + m;

    let mut iterations = 0usize;
    let mut escalated = false;

    let mut x = vec![0.0; n];
    let mut converged = false;
    let mut warm_converged = false;
    if let Some(init) = warm_x {
        if init.len() == n {
            x.copy_from_slice(init);
            let zero_prev = vec![0.0; n];
            let fast_opts = SolveOptions {
                source_stepping: false,
                ..opts.clone()
            };
            if newton_loop_continuation(
                netlist,
                1.0,
                opts.gmin,
                0.0,
                &zero_prev,
                &mut x,
                &fast_opts,
                &mut iterations,
            ) {
                converged = true;
                warm_converged = true;
            }
        }
    }

    if !warm_converged {
        // Initial guess: all node voltages at the first source value (MOSFET-friendly start).
        x.fill(0.0);
        let v0 = netlist
            .elements
            .iter()
            .find(|e| e.is_v_source())
            .map(|e| e.v)
            .unwrap_or(0.0);
        for x_i in x.iter_mut().take(n_nodes - 1) {
            *x_i = v0;
        }

        let scales: Vec<f64> = if opts.source_stepping {
            vec![0.05, 0.1, 0.2, 0.4, 0.6, 0.8, 1.0]
        } else {
            vec![1.0]
        };

        // ESM parity: iterate ALL source-stepping scales (the ramp conditions the
        // operating point); only the last scale's convergence counts.
        converged = false;
        let last_scale_index = scales.len() - 1;
        for (si, &scale) in scales.iter().enumerate() {
            converged = newton_loop(netlist, scale, opts.gmin, &mut x, opts, &mut iterations);
            if !converged && si == last_scale_index {
                // Track 6A: 4-stage industrial DC continuation ladder.
                // Runs ONLY when the fast WP-2.1 path fails to converge so
                // WP-2.1/WP-2.4 bit-level parity is preserved.
                escalated = true;
                converged = run_industrial_dc_continuation(netlist, &mut x, opts, &mut iterations);
            }
        }
    }

    // Extract solution + device operating point.
    let mut node_voltages = vec![0.0];
    node_voltages.extend_from_slice(&x[..n_nodes - 1]);
    let branch_currents = x[n_nodes - 1..n_nodes - 1 + m].to_vec();

    let v = |idx: usize| -> f64 { node_voltages[idx] };
    let mut device_currents = BTreeMap::new();
    let mut device_power = BTreeMap::new();
    let mut device_bsim = BTreeMap::new();
    for e in &netlist.elements {
        match e.kind {
            ElementKind::Resistor => {
                let i = (v(e.nodes[0]) - v(e.nodes[1])) / e.r;
                device_currents.insert(e.label.clone(), i);
                device_power.insert(e.label.clone(), i * (v(e.nodes[0]) - v(e.nodes[1])));
            }
            ElementKind::VSource => {
                let k = netlist
                    .elements
                    .iter()
                    .filter(|el| el.is_v_source())
                    .take_while(|el| !std::ptr::eq(*el, e))
                    .count();
                let i_branch = branch_currents[k];
                device_currents.insert(e.label.clone(), i_branch);
                device_power.insert(e.label.clone(), -i_branch * (v(e.nodes[0]) - v(e.nodes[1])));
            }
            ElementKind::ISource => {
                device_currents.insert(e.label.clone(), e.i);
            }
            ElementKind::Mosfet => {
                let q = e.mosfet.as_ref().unwrap();
                let vg = v(e.nodes[0]);
                let vd = v(e.nodes[1]);
                let vs = v(e.nodes[2]);
                let (i, in_is_drain) = mosfet_conduction(q, vg, vd, vs, opts.condition.as_ref());
                let v_in = if in_is_drain { vd } else { vs };
                let v_out = if in_is_drain { vs } else { vd };
                device_currents.insert(e.label.clone(), i);
                device_power.insert(e.label.clone(), i * (v_in - v_out));
                device_power.insert(
                    format!("{}.vgs", e.label),
                    if q.mosfet_type == crate::mosfet::MosfetType::N {
                        vg - v_out
                    } else {
                        v_in - vg
                    },
                );
                device_power.insert(format!("{}.vds", e.label), v_in - v_out);
                if let MosfetModel::Bsim(id) = q.model {
                    let p = bsim::profile(id);
                    let op_res = match &opts.condition {
                        Some(cond) => {
                            bsim::operating_point_at_condition(p, vg, vd, vs, q.w_um, q.l_um, cond)
                        }
                        None => bsim::operating_point(p, vg, vd, vs, q.w_um, q.l_um),
                    };
                    if let Err(err) = &op_res {
                        return Err(SolveError::Refused(AdmissionDecision {
                            admitted: false,
                            reason: format!("{err}"),
                        }));
                    }
                    if let Ok(op) = op_res {
                        let vgs_mag = if p.mosfet_type == crate::mosfet::MosfetType::N {
                            (vg - v_out).abs()
                        } else {
                            (v_in - vg).abs()
                        };
                        let soa = bsim::soa_check(p, vgs_mag);
                        device_bsim.insert(e.label.clone(), BsimDeviceTelemetry { op, soa });
                    }
                }
            }
            ElementKind::Diode => {
                let d = e.diode.as_ref().unwrap();
                let vd = v(e.nodes[0]) - v(e.nodes[1]);
                let i = diode_current(d, vd);
                device_currents.insert(e.label.clone(), i);
                device_power.insert(e.label.clone(), i * vd);
            }
            ElementKind::Bjt => {
                let bjt = e.bjt.as_ref().unwrap();
                let (vb, vc, ve) = (v(e.nodes[0]), v(e.nodes[1]), v(e.nodes[2]));
                let (ib, ic, ie) = bjt_terminal_currents(bjt, vb, vc, ve);
                device_currents.insert(e.label.clone(), ic);
                device_currents.insert(format!("{}.ib", e.label), ib);
                device_currents.insert(format!("{}.ie", e.label), ie);
                device_power.insert(e.label.clone(), ic * (vc - ve) + ib * (vb - ve));
            }
            ElementKind::Vcvs => {
                let amp = e.vcvs.as_ref().unwrap();
                let v_diff = v(e.nodes[2]) - v(e.node4);
                let v_out = v(e.nodes[0]) - v(e.nodes[1]);
                let i_out = (v_out - amp.target_voltage(v_diff)) / amp.r_out_ohm.max(1e-6);
                device_currents.insert(e.label.clone(), -i_out);
                device_power.insert(e.label.clone(), -i_out * v_out);
            }
            ElementKind::Macromodel => {
                if let Some(mm) = e.macromodel.as_ref() {
                    let y_dc = mm.dc_admittance();
                    let v_ports: Vec<f64> = mm.port_nodes.iter().map(|&ni| v(ni)).collect();
                    let mut i0 = 0.0_f64;
                    let mut pwr = 0.0_f64;
                    for (ri, &vp) in v_ports.iter().enumerate() {
                        let i_r: f64 = y_dc[ri]
                            .iter()
                            .zip(v_ports.iter())
                            .map(|(g, vj)| g * vj)
                            .sum();
                        if ri == 0 {
                            i0 = i_r;
                        }
                        pwr += i_r * vp;
                    }
                    device_currents.insert(e.label.clone(), i0);
                    device_power.insert(e.label.clone(), pwr);
                }
            }
            ElementKind::VerilogA => {
                if let Some(va) = e.va_device.as_ref() {
                    let v_ports: Vec<f64> = va.port_nodes.iter().map(|&ni| v(ni)).collect();
                    if let Ok(st) = va.module.eval_stamp(
                        &v_ports,
                        &va.params,
                        va.temp_k,
                        crate::va_compiler::VaAnalysisKind::Dc,
                        &[],
                        0.0,
                    ) {
                        let i0 = st.f_currents.first().copied().unwrap_or(0.0);
                        let pwr: f64 = st
                            .f_currents
                            .iter()
                            .zip(v_ports.iter())
                            .map(|(i, vp)| i * vp)
                            .sum();
                        device_currents.insert(e.label.clone(), i0);
                        device_power.insert(e.label.clone(), pwr);
                    }
                }
            }
        }
    }

    // Residual norm at the solution (with gmin folded in, matching the loop).
    let ctx = ResidualContext {
        netlist,
        src_scale: 1.0,
        gmin: opts.gmin,
        condition: opts.condition,
    };
    let mut f = vec![0.0; n];
    ctx_res(&ctx, &x, &mut f);
    let residual_norm = inf_norm_strict(&f);
    let converged = converged && residual_norm.is_finite() && x.iter().all(|v| v.is_finite());

    Ok(SolveResult {
        converged,
        iterations,
        escalated,
        node_voltages,
        branch_currents,
        device_currents,
        device_power,
        residual_norm,
        device_bsim,
    })
}

/// Convenience: default options + default budgets.
pub fn solve_dc_default(netlist: &Netlist) -> Result<SolveResult, SolveError> {
    solve_dc(
        netlist,
        &SolveOptions::default(),
        &ep_core::admission::AdmissionController::new(),
    )
}

/// Max |KCL residual| over all non-ground nodes: the sum of element currents
/// leaving each node must be ~0 at the solution. Power-of-honesty oracle.
pub fn kcl_max_residual(netlist: &Netlist, result: &SolveResult) -> f64 {
    let v = |idx: usize| -> f64 { result.node_voltages[idx] };
    let node_count = netlist.n_nodes() - 1;
    let mut residuals = vec![0.0; node_count];
    for e in &netlist.elements {
        match e.kind {
            ElementKind::Resistor => {
                let i = (v(e.nodes[0]) - v(e.nodes[1])) / e.r;
                if e.nodes[0] != 0 {
                    residuals[e.nodes[0] - 1] += i;
                }
                if e.nodes[1] != 0 {
                    residuals[e.nodes[1] - 1] -= i;
                }
            }
            ElementKind::VSource => {
                let i = result
                    .device_currents
                    .get(&e.label)
                    .copied()
                    .unwrap_or_else(|| result.branch_currents.first().copied().unwrap_or(0.0));
                if e.nodes[0] != 0 {
                    residuals[e.nodes[0] - 1] += i;
                }
                if e.nodes[1] != 0 {
                    residuals[e.nodes[1] - 1] -= i;
                }
            }
            ElementKind::ISource => {
                if e.nodes[0] != 0 {
                    residuals[e.nodes[0] - 1] -= e.i;
                }
                if e.nodes[1] != 0 {
                    residuals[e.nodes[1] - 1] += e.i;
                }
            }
            ElementKind::Mosfet => {
                let q = e.mosfet.as_ref().unwrap();
                let (i, in_is_drain) =
                    mosfet_conduction(q, v(e.nodes[0]), v(e.nodes[1]), v(e.nodes[2]), None);
                let in_idx = if in_is_drain { e.nodes[1] } else { e.nodes[2] };
                let out_idx = if in_is_drain { e.nodes[2] } else { e.nodes[1] };
                if in_idx != 0 {
                    residuals[in_idx - 1] += i;
                }
                if out_idx != 0 {
                    residuals[out_idx - 1] -= i;
                }
            }
            ElementKind::Diode => {
                let d = e.diode.as_ref().unwrap();
                let i = diode_current(d, v(e.nodes[0]) - v(e.nodes[1]));
                if e.nodes[0] != 0 {
                    residuals[e.nodes[0] - 1] += i;
                }
                if e.nodes[1] != 0 {
                    residuals[e.nodes[1] - 1] -= i;
                }
            }
            ElementKind::Bjt => {
                let bjt = e.bjt.as_ref().unwrap();
                let (ib, ic, ie) =
                    bjt_terminal_currents(bjt, v(e.nodes[0]), v(e.nodes[1]), v(e.nodes[2]));
                if e.nodes[0] != 0 {
                    residuals[e.nodes[0] - 1] += ib;
                }
                if e.nodes[1] != 0 {
                    residuals[e.nodes[1] - 1] += ic;
                }
                if e.nodes[2] != 0 {
                    residuals[e.nodes[2] - 1] += ie;
                }
            }
            ElementKind::Vcvs => {
                let amp = e.vcvs.as_ref().unwrap();
                let v_diff = v(e.nodes[2]) - v(e.node4);
                let i_in = v_diff / amp.r_in_ohm.max(1.0);
                if e.nodes[2] != 0 {
                    residuals[e.nodes[2] - 1] += i_in;
                }
                if e.node4 != 0 {
                    residuals[e.node4 - 1] -= i_in;
                }
                let v_target = amp.target_voltage(v_diff);
                let i_out = (v(e.nodes[0]) - v(e.nodes[1]) - v_target) / amp.r_out_ohm.max(1e-6);
                if e.nodes[0] != 0 {
                    residuals[e.nodes[0] - 1] += i_out;
                }
                if e.nodes[1] != 0 {
                    residuals[e.nodes[1] - 1] -= i_out;
                }
            }
            ElementKind::Macromodel => {
                if let Some(mm) = e.macromodel.as_ref() {
                    let y_dc = mm.dc_admittance();
                    let v_ports: Vec<f64> = mm.port_nodes.iter().map(|&ni| v(ni)).collect();
                    for (ri, &rn) in mm.port_nodes.iter().enumerate() {
                        if rn != 0 {
                            let i_r: f64 = y_dc[ri]
                                .iter()
                                .zip(v_ports.iter())
                                .map(|(g, vp)| g * vp)
                                .sum();
                            residuals[rn - 1] += i_r;
                        }
                    }
                }
            }
            ElementKind::VerilogA => {
                if let Some(va) = e.va_device.as_ref() {
                    let v_ports: Vec<f64> = va.port_nodes.iter().map(|&ni| v(ni)).collect();
                    if let Ok(st) = va.module.eval_stamp(
                        &v_ports,
                        &va.params,
                        va.temp_k,
                        crate::va_compiler::VaAnalysisKind::Dc,
                        &[],
                        0.0,
                    ) {
                        for (ri, &rn) in va.port_nodes.iter().enumerate() {
                            if rn != 0 {
                                residuals[rn - 1] += st.f_currents[ri];
                            }
                        }
                    }
                }
            }
        }
    }
    inf_norm_strict(&residuals)
}

/// Track 6A: Fail-closed DC circuit topology report.
/// Detects nodes with no DC conducting path to ground (node 0) and ideal
/// voltage-source loops before numerical solving masks them with `gmin`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopologyReport {
    pub valid: bool,
    pub floating_nodes: Vec<String>,
    pub vsource_loops: Vec<String>,
}

/// Inspect a `Netlist` for DC structural pathologies:
/// 1. Floating nodes (no DC conductance path to ground node 0; ideal MOSFET
///    gates without `gate_shorted` and ideal `ISource` branches do not conduct
///    DC voltage references).
/// 2. Ideal voltage-source loops (parallel voltage sources or VSource shorted
///    directly to itself/ground loop).
pub fn validate_dc_topology(netlist: &Netlist) -> TopologyReport {
    let n = netlist.n_nodes();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut add_edge = |a: usize, b: usize| {
        if a < n && b < n && a != b {
            adj[a].push(b);
            adj[b].push(a);
        }
    };

    // Union-Find for ideal VSource loop detection.
    let mut parent: Vec<usize> = (0..n).collect();
    fn uf_find(parent: &mut [usize], mut u: usize) -> usize {
        while parent[u] != u {
            parent[u] = parent[parent[u]];
            u = parent[u];
        }
        u
    }

    let mut vsource_loops = Vec::new();
    for e in &netlist.elements {
        match e.kind {
            ElementKind::Resistor => {
                if e.r.is_finite() && e.r > 0.0 {
                    add_edge(e.nodes[0], e.nodes[1]);
                }
            }
            ElementKind::VSource => {
                let (a, b) = (e.nodes[0], e.nodes[1]);
                add_edge(a, b);
                let ra = uf_find(&mut parent, a);
                let rb = uf_find(&mut parent, b);
                if ra == rb {
                    vsource_loops.push(format!(
                        "{} ({} - {})",
                        e.label, netlist.node_names[a], netlist.node_names[b]
                    ));
                } else {
                    parent[ra] = rb;
                }
            }
            ElementKind::ISource => {
                // Ideal current source provides no DC voltage reference.
            }
            ElementKind::Diode => {
                add_edge(e.nodes[0], e.nodes[1]);
            }
            ElementKind::Bjt => {
                add_edge(e.nodes[0], e.nodes[1]);
                add_edge(e.nodes[0], e.nodes[2]);
                add_edge(e.nodes[1], e.nodes[2]);
            }
            ElementKind::Mosfet => {
                // Drain-source channel conducts; gate is DC-open unless oxide-shorted.
                add_edge(e.nodes[1], e.nodes[2]);
                if e.gate_shorted {
                    add_edge(e.nodes[0], e.nodes[2]);
                }
            }
            ElementKind::Vcvs => {
                if let Some(amp) = &e.vcvs {
                    if amp.r_in_ohm.is_finite() && amp.r_in_ohm > 0.0 {
                        add_edge(e.nodes[2], e.node4);
                    }
                    if amp.r_out_ohm.is_finite() && amp.r_out_ohm > 0.0 {
                        add_edge(e.nodes[0], e.nodes[1]);
                    }
                }
            }
            ElementKind::Macromodel => {
                if let Some(mm) = &e.macromodel {
                    for &pn in &mm.port_nodes {
                        add_edge(pn, 0);
                    }
                }
            }
            ElementKind::VerilogA => {
                if let Some(va) = &e.va_device {
                    for i in 0..va.port_nodes.len() {
                        for j in (i + 1)..va.port_nodes.len() {
                            add_edge(va.port_nodes[i], va.port_nodes[j]);
                        }
                    }
                }
            }
        }
    }

    let mut visited = vec![false; n];
    let mut queue = VecDeque::new();
    if n > 0 {
        visited[0] = true;
        queue.push_back(0);
    }
    while let Some(u) = queue.pop_front() {
        for &w in &adj[u] {
            if !visited[w] {
                visited[w] = true;
                queue.push_back(w);
            }
        }
    }

    let mut floating_nodes = Vec::new();
    for (idx, &seen) in visited.iter().enumerate().skip(1) {
        if !seen {
            floating_nodes.push(netlist.node_names[idx].clone());
        }
    }

    let valid = floating_nodes.is_empty() && vsource_loops.is_empty();
    TopologyReport {
        valid,
        floating_nodes,
        vsource_loops,
    }
}

/// Damped + SPICE3f5 voltage-limited (`pnjlim`/`fetlim`) Newton loop with
/// optional pseudo-transient diagonal conductance `pseudo_g * (x[i] - x_prev[i])`
/// and shared symbolic fill-reducing ordering across homotopy stages.
#[allow(clippy::too_many_arguments)]
fn newton_loop_continuation_cached(
    netlist: &Netlist,
    src_scale: f64,
    gmin: f64,
    pseudo_g: f64,
    x_prev: &[f64],
    x: &mut [f64],
    opts: &SolveOptions,
    iterations: &mut usize,
    cached_perm: &mut Option<Vec<usize>>,
    limited_steps: &mut usize,
    last_nnz: &mut (usize, usize),
) -> bool {
    let n_nodes = netlist.n_nodes();
    let n_v = n_nodes - 1;
    let n = n_v + netlist.v_source_count();
    let ctx = ResidualContext {
        netlist,
        src_scale,
        gmin,
        condition: opts.condition,
    };
    let mut f = vec![0.0; n];
    let mut f2 = vec![0.0; n];
    let mut x_trial = vec![0.0; n];

    let eval_res = |xv: &[f64], out: &mut [f64]| {
        ctx_res(&ctx, xv, out);
        if pseudo_g > 0.0 {
            for ii in 0..n_v {
                out[ii] += pseudo_g * (xv[ii] - x_prev[ii]);
            }
        }
    };
    let norm_of = inf_norm_strict;

    for _ in 0..opts.max_newton_steps {
        *iterations += 1;
        eval_res(x, &mut f);
        let norm = norm_of(&f);
        if !norm.is_finite() {
            return false;
        }
        if norm < opts.tolerance {
            return true;
        }
        let j_csc = assemble_sparse_jacobian(&ctx, x, pseudo_g);
        let perm = cached_perm.get_or_insert_with(|| fill_reducing_ordering(&j_csc));
        let lu = SparseLuFactor::factorize_with_ordering(&j_csc, perm, 0.1);
        *last_nnz = (lu.nnz_l(), lu.nnz_u());
        let dx = lu.solve(&f);
        if dx.iter().any(|v| !v.is_finite()) {
            return false;
        }
        let mut worst: f64 = 0.0;
        for d in dx.iter().take(n_v) {
            worst = worst.max(d.abs());
        }
        let raw_t = if worst > opts.max_step {
            opts.max_step / worst
        } else {
            1.0
        };
        let lim_scale = compute_voltage_limiting_scale(netlist, x, &dx, raw_t);
        if lim_scale < 0.999_999 {
            *limited_steps += 1;
        }
        let base_t = raw_t * lim_scale;
        let f_l2_sq: f64 = f.iter().map(|v| v * v).sum();
        let mut t = base_t;
        let mut best_t = base_t;
        let mut best_l2 = f64::INFINITY;
        for _bt in 0..28 {
            for ii in 0..n {
                x_trial[ii] = x[ii] - t * dx[ii];
            }
            eval_res(&x_trial, &mut f2);
            let trial_l2: f64 = f2.iter().map(|v| v * v).sum();
            if trial_l2.is_finite() && trial_l2 < best_l2 {
                best_l2 = trial_l2;
                best_t = t;
            }
            if trial_l2.is_finite() && trial_l2 <= f_l2_sq {
                break;
            }
            t *= 0.5;
        }
        if !best_l2.is_finite() {
            return false;
        }
        for ii in 0..n {
            x[ii] -= best_t * dx[ii];
        }
    }
    eval_res(x, &mut f);
    norm_of(&f) < opts.tolerance
}

#[allow(clippy::too_many_arguments)]
fn newton_loop_continuation(
    netlist: &Netlist,
    src_scale: f64,
    gmin: f64,
    pseudo_g: f64,
    x_prev: &[f64],
    x: &mut [f64],
    opts: &SolveOptions,
    iterations: &mut usize,
) -> bool {
    let mut cached_perm: Option<Vec<usize>> = None;
    let mut limited_steps = 0usize;
    let mut last_nnz = (0usize, 0usize);
    newton_loop_continuation_cached(
        netlist,
        src_scale,
        gmin,
        pseudo_g,
        x_prev,
        x,
        opts,
        iterations,
        &mut cached_perm,
        &mut limited_steps,
        &mut last_nnz,
    )
}

/// Wave 10B (#183): Batch sparse-LU DC solver with explicit 4,096-node admission
/// budget, voltage-limited (`pnjlim`/`fetlim`) Newton-Raphson, and shared symbolic
/// ordering across Gmin stepping, adaptive source stepping, and PTC homotopy.
pub fn solve_dc_batch(
    netlist: &Netlist,
    opts: &SolveOptions,
) -> Result<(SolveResult, HomotopyConvergenceInfo), SolveError> {
    let batch_adm = AdmissionController::batch_spice();
    solve_dc_homotopy(netlist, opts, &batch_adm)
}

/// Wave 10B (#183): Industrial DC homotopy solver returning both `SolveResult` and
/// `HomotopyConvergenceInfo` (winning stage, `pnjlim`/`fetlim` count, sparse LU fill).
pub fn solve_dc_homotopy(
    netlist: &Netlist,
    opts: &SolveOptions,
    admission: &AdmissionController,
) -> Result<(SolveResult, HomotopyConvergenceInfo), SolveError> {
    let decision = admission.admit(&ep_core::admission::AdmissionRequest::Mna {
        nodes: netlist.n_nodes(),
        voltage_sources: netlist.v_source_count(),
    });
    if !decision.admitted {
        return Err(SolveError::Refused(decision));
    }
    for e in &netlist.elements {
        if e.kind == ElementKind::Mosfet {
            let q = e.mosfet.as_ref().expect("mosfet params");
            if let MosfetModel::Bsim(id) = q.model {
                if !bsim::is_characterized(id) {
                    let p = bsim::profile(id);
                    return Err(SolveError::Refused(AdmissionDecision {
                        admitted: false,
                        reason: format!(
                            "BSIM device '{}' ({}): no ngspice-characterized table — refusing fail-closed. {}",
                            p.device, p.pdk, bsim::ASAP7_NOT_CHARACTERIZED
                        ),
                    }));
                }
                if let Some(cond) = &opts.condition {
                    let p = bsim::profile(id);
                    if let Err(err) = bsim::check_condition_static(p, cond) {
                        return Err(SolveError::Refused(AdmissionDecision {
                            admitted: false,
                            reason: format!("{err}"),
                        }));
                    }
                }
            }
        }
    }

    let n_nodes = netlist.n_nodes();
    let m = netlist.v_source_count();
    let n = n_nodes - 1 + m;
    let mut x = vec![0.0; n];
    let zero_prev = vec![0.0; n];
    let mut iterations = 0usize;
    let mut limited_steps = 0usize;
    let mut last_nnz = (0usize, 0usize);
    let mut cached_perm: Option<Vec<usize>> = None;

    let mut winning_stage = HomotopyStage::Failed;

    // Stage 1: Direct voltage-limited Newton from 0 V.
    if newton_loop_continuation_cached(
        netlist,
        1.0,
        opts.gmin,
        0.0,
        &zero_prev,
        &mut x,
        opts,
        &mut iterations,
        &mut cached_perm,
        &mut limited_steps,
        &mut last_nnz,
    ) {
        winning_stage = HomotopyStage::DirectVoltageLimitedNewton;
    } else {
        let rescue_opts = SolveOptions {
            max_newton_steps: opts.max_newton_steps.max(80),
            max_step: opts.max_step.clamp(0.1, 0.5),
            ..opts.clone()
        };

        // Stage 2: Multi-decade Gmin stepping (1e-2 -> opts.gmin).
        let mut x_gmin = vec![0.0; n];
        let decades = [1e-2, 1e-3, 1e-4, 1e-5, 1e-6, 1e-7, 1e-8, 1e-9, 1e-10, 1e-11];
        let mut gmin_ok = true;
        for &g in &decades {
            if g <= opts.gmin {
                continue;
            }
            if !newton_loop_continuation_cached(
                netlist,
                1.0,
                g,
                0.0,
                &zero_prev,
                &mut x_gmin,
                &rescue_opts,
                &mut iterations,
                &mut cached_perm,
                &mut limited_steps,
                &mut last_nnz,
            ) {
                gmin_ok = false;
                break;
            }
        }
        if gmin_ok
            && newton_loop_continuation_cached(
                netlist,
                1.0,
                opts.gmin,
                0.0,
                &zero_prev,
                &mut x_gmin,
                &rescue_opts,
                &mut iterations,
                &mut cached_perm,
                &mut limited_steps,
                &mut last_nnz,
            )
        {
            x.copy_from_slice(&x_gmin);
            winning_stage = HomotopyStage::GminStepping;
        }

        // Stage 3: Adaptive source stepping (0 -> 1).
        if winning_stage == HomotopyStage::Failed {
            let mut x_src = vec![0.0; n];
            let mut scale = 0.0_f64;
            let mut ds = 0.05_f64;
            let mut src_ok = true;
            for _ in 0..200 {
                if scale >= 1.0 - 1e-12 {
                    break;
                }
                let target = (scale + ds).min(1.0);
                let mut trial = x_src.clone();
                if newton_loop_continuation_cached(
                    netlist,
                    target,
                    opts.gmin,
                    0.0,
                    &zero_prev,
                    &mut trial,
                    &rescue_opts,
                    &mut iterations,
                    &mut cached_perm,
                    &mut limited_steps,
                    &mut last_nnz,
                ) {
                    x_src = trial;
                    scale = target;
                    ds = (ds * 1.5).min(0.2);
                } else {
                    ds *= 0.5;
                    if ds < 1e-4 {
                        src_ok = false;
                        break;
                    }
                }
            }
            if src_ok && scale >= 1.0 - 1e-12 {
                x.copy_from_slice(&x_src);
                winning_stage = HomotopyStage::AdaptiveSourceStepping;
            }
        }

        // Stage 4: Pseudo-transient continuation (PTC) with adaptive dtau.
        if winning_stage == HomotopyStage::Failed {
            let mut x_ptc = vec![0.0; n];
            let mut dtau = 1e-4_f64;
            let ptc_opts = SolveOptions {
                max_newton_steps: 45,
                max_step: 0.5,
                tolerance: opts.tolerance.max(1e-9),
                ..opts.clone()
            };
            let mut ptc_aborted = false;
            for _ in 0..80 {
                let pseudo_g = 1.0 / dtau;
                let mut trial = x_ptc.clone();
                if newton_loop_continuation_cached(
                    netlist,
                    1.0,
                    opts.gmin,
                    pseudo_g,
                    &x_ptc,
                    &mut trial,
                    &ptc_opts,
                    &mut iterations,
                    &mut cached_perm,
                    &mut limited_steps,
                    &mut last_nnz,
                ) {
                    let delta = trial
                        .iter()
                        .zip(x_ptc.iter())
                        .fold(0.0_f64, |acc, (a, b)| acc.max((a - b).abs()));
                    x_ptc = trial;
                    dtau = (dtau * 2.0).min(1e9);
                    if dtau >= 1e7 || (dtau >= 1e2 && delta < 1e-7) {
                        break;
                    }
                } else {
                    dtau *= 0.25;
                    if dtau < 1e-10 {
                        ptc_aborted = true;
                        break;
                    }
                }
            }
            if !ptc_aborted
                && newton_loop_continuation_cached(
                    netlist,
                    1.0,
                    opts.gmin,
                    0.0,
                    &zero_prev,
                    &mut x_ptc,
                    &rescue_opts,
                    &mut iterations,
                    &mut cached_perm,
                    &mut limited_steps,
                    &mut last_nnz,
                )
            {
                x.copy_from_slice(&x_ptc);
                winning_stage = HomotopyStage::PseudoTransientContinuation;
            }
        }

        // Stage 5 (TODO V2-1.2): Switched Evolution Relaxation (SER) Pseudo-Transient Continuation
        // with coupled Gmin relaxation for severely stiff regenerative nonlinear circuits.
        if winning_stage == HomotopyStage::Failed {
            let mut x_ser = vec![0.0; n];
            if run_ser_ptc_stage(
                netlist,
                opts,
                &mut x_ser,
                &mut iterations,
                &mut cached_perm,
                &mut limited_steps,
                &mut last_nnz,
            ) {
                x.copy_from_slice(&x_ser);
                winning_stage = HomotopyStage::SerPseudoTransientContinuation;
            }
        }
    }

    // Re-use solve_dc_warm starting from x to package telemetry/device_currents uniformly.
    let mut res = solve_dc_inner(netlist, opts, admission, Some(&x))?;
    res.iterations = iterations;
    res.escalated = winning_stage != HomotopyStage::DirectVoltageLimitedNewton;
    let info = HomotopyConvergenceInfo {
        winning_stage: if res.converged {
            winning_stage
        } else {
            HomotopyStage::Failed
        },
        total_iterations: iterations,
        voltage_limited_steps: limited_steps,
        sparse_nnz_l: last_nnz.0,
        sparse_nnz_u: last_nnz.1,
    };
    Ok((res, info))
}

/// Track 6A 3-stage industrial DC rescue ladder (runs only after standard
/// Newton/source stepping fails):
/// 1. Multi-decade Gmin stepping (1e-2 -> opts.gmin)
/// 2. Adaptive source stepping (0.0 -> 1.0 with step halving down to 1e-4)
/// 3. Pseudo-transient continuation (PTC, dtau: 1e-4 -> 1e8 + unperturbed polish)
fn run_industrial_dc_continuation(
    netlist: &Netlist,
    x: &mut [f64],
    opts: &SolveOptions,
    iterations: &mut usize,
) -> bool {
    let n = x.len();
    let rescue_opts = SolveOptions {
        max_newton_steps: opts.max_newton_steps.max(80),
        max_step: opts.max_step.clamp(0.1, 0.5),
        ..opts.clone()
    };
    let zero_prev = vec![0.0; n];

    // Rescue 1: Quick x1e3 gmin warm-start (preserves legacy rescue speed).
    if newton_loop_continuation(
        netlist,
        1.0,
        opts.gmin * 1e3,
        0.0,
        &zero_prev,
        x,
        &rescue_opts,
        iterations,
    ) && newton_loop_continuation(
        netlist,
        1.0,
        opts.gmin,
        0.0,
        &zero_prev,
        x,
        &rescue_opts,
        iterations,
    ) {
        return true;
    }

    // Rescue 2: Multi-decade Gmin stepping from 1e-2 down to true opts.gmin.
    let mut x_gmin = vec![0.0; n];
    let decades = [1e-2, 1e-3, 1e-4, 1e-5, 1e-6, 1e-7, 1e-8, 1e-9, 1e-10, 1e-11];
    let mut gmin_ok = true;
    for &g in &decades {
        if g <= opts.gmin {
            continue;
        }
        if !newton_loop_continuation(
            netlist,
            1.0,
            g,
            0.0,
            &zero_prev,
            &mut x_gmin,
            &rescue_opts,
            iterations,
        ) {
            gmin_ok = false;
            break;
        }
    }
    if gmin_ok
        && newton_loop_continuation(
            netlist,
            1.0,
            opts.gmin,
            0.0,
            &zero_prev,
            &mut x_gmin,
            &rescue_opts,
            iterations,
        )
    {
        x.copy_from_slice(&x_gmin);
        return true;
    }

    // Rescue 3: Adaptive source stepping from 0.0 to 1.0 with step halving.
    let mut x_src = vec![0.0; n];
    let mut scale = 0.0_f64;
    let mut ds = 0.05_f64;
    let mut src_ok = true;
    for _step in 0..200 {
        if scale >= 1.0 - 1e-12 {
            break;
        }
        let target = (scale + ds).min(1.0);
        let mut trial = x_src.clone();
        if newton_loop_continuation(
            netlist,
            target,
            opts.gmin,
            0.0,
            &zero_prev,
            &mut trial,
            &rescue_opts,
            iterations,
        ) {
            x_src = trial;
            scale = target;
            ds = (ds * 1.5).min(0.15);
        } else {
            ds *= 0.5;
            if ds < 1e-4 {
                src_ok = false;
                break;
            }
        }
    }
    if src_ok && scale >= 1.0 - 1e-12 {
        x.copy_from_slice(&x_src);
        return true;
    }

    // Rescue 4: Pseudo-transient continuation (PTC) with adaptive dtau.
    let mut x_ptc = vec![0.0; n];
    let mut dtau = 1e-4_f64;
    let ptc_opts = SolveOptions {
        max_newton_steps: 45,
        max_step: 0.5,
        tolerance: opts.tolerance.max(1e-9),
        ..opts.clone()
    };
    for _step in 0..80 {
        let pseudo_g = 1.0 / dtau;
        let mut trial = x_ptc.clone();
        if newton_loop_continuation(
            netlist, 1.0, opts.gmin, pseudo_g, &x_ptc, &mut trial, &ptc_opts, iterations,
        ) {
            let delta = trial.iter().zip(x_ptc.iter()).fold(0.0_f64, |m, (a, b)| {
                if !m.is_finite() || !a.is_finite() || !b.is_finite() {
                    f64::NAN
                } else {
                    m.max((a - b).abs())
                }
            });
            x_ptc = trial;
            dtau = (dtau * 2.0).min(1e9);
            if dtau >= 1e7 || (dtau >= 1e2 && delta < 1e-7) {
                break;
            }
        } else {
            dtau *= 0.25;
            if dtau < 1e-10 {
                return false;
            }
        }
    }
    if newton_loop_continuation(
        netlist,
        1.0,
        opts.gmin,
        0.0,
        &zero_prev,
        &mut x_ptc,
        &rescue_opts,
        iterations,
    ) {
        x.copy_from_slice(&x_ptc);
        return true;
    }
    false
}

/// TODO V2-1.2: Switched Evolution Relaxation (SER) Pseudo-Transient Continuation stage.
/// Adapts `dtau` proportionally to residual reduction (`||F_prev|| / ||F_curr||`) while
/// relaxing a parallel Gmin floor down to `opts.gmin`.
#[allow(clippy::too_many_arguments)]
fn run_ser_ptc_stage(
    netlist: &Netlist,
    opts: &SolveOptions,
    x_ser: &mut [f64],
    iterations: &mut usize,
    cached_perm: &mut Option<Vec<usize>>,
    limited_steps: &mut usize,
    last_nnz: &mut (usize, usize),
) -> bool {
    let n = x_ser.len();
    let zero_prev = vec![0.0; n];
    let mut dtau = 1e-5_f64;
    let mut g_floor = opts.gmin.max(1e-3);
    let ser_opts = SolveOptions {
        max_newton_steps: 40,
        max_step: 0.4,
        tolerance: opts.tolerance.max(1e-9),
        ..opts.clone()
    };

    let mut prev_delta = f64::INFINITY;
    for _ in 0..100 {
        let pseudo_g = 1.0 / dtau;
        let mut trial = x_ser.to_vec();
        if newton_loop_continuation_cached(
            netlist,
            1.0,
            g_floor,
            pseudo_g,
            x_ser,
            &mut trial,
            &ser_opts,
            iterations,
            cached_perm,
            limited_steps,
            last_nnz,
        ) {
            let delta = trial
                .iter()
                .zip(x_ser.iter())
                .fold(0.0_f64, |acc, (a, b)| acc.max((a - b).abs()));
            x_ser.copy_from_slice(&trial);
            let ser_factor = if prev_delta.is_finite() && delta > 1e-15 {
                (prev_delta / delta).clamp(0.5, 4.0)
            } else {
                2.0
            };
            prev_delta = delta;
            dtau = (dtau * ser_factor).min(1e9);
            g_floor = (g_floor * 0.25).max(opts.gmin);
            if g_floor <= opts.gmin * 1.01 && (dtau >= 1e7 || (dtau >= 1e2 && delta < 1e-7)) {
                break;
            }
        } else {
            dtau *= 0.25;
            if dtau < 1e-12 {
                return false;
            }
        }
    }

    let polish_opts = SolveOptions {
        max_newton_steps: opts.max_newton_steps.max(80),
        max_step: opts.max_step.clamp(0.1, 0.5),
        ..opts.clone()
    };
    newton_loop_continuation_cached(
        netlist,
        1.0,
        opts.gmin,
        0.0,
        &zero_prev,
        x_ser,
        &polish_opts,
        iterations,
        cached_perm,
        limited_steps,
        last_nnz,
    )
}

/// Direct entry point for Switched Evolution Relaxation (SER) Pseudo-Transient Continuation
/// DC operating-point solving (TODO V2-1.2).
pub fn solve_dc_ser_ptc(
    netlist: &Netlist,
    opts: &SolveOptions,
    admission: &AdmissionController,
) -> Result<(SolveResult, HomotopyConvergenceInfo), SolveError> {
    let decision = admission.admit(&ep_core::admission::AdmissionRequest::Mna {
        nodes: netlist.n_nodes(),
        voltage_sources: netlist.v_source_count(),
    });
    if !decision.admitted {
        return Err(SolveError::Refused(decision));
    }
    let n = netlist.n_nodes() - 1 + netlist.v_source_count();
    let mut x = vec![0.0; n];
    let mut iterations = 0usize;
    let mut limited_steps = 0usize;
    let mut last_nnz = (0usize, 0usize);
    let mut cached_perm: Option<Vec<usize>> = None;
    let ok = run_ser_ptc_stage(
        netlist,
        opts,
        &mut x,
        &mut iterations,
        &mut cached_perm,
        &mut limited_steps,
        &mut last_nnz,
    );
    let mut res = solve_dc_inner(netlist, opts, admission, Some(&x))?;
    res.iterations = iterations;
    res.escalated = true;
    let info = HomotopyConvergenceInfo {
        winning_stage: if ok && res.converged {
            HomotopyStage::SerPseudoTransientContinuation
        } else {
            HomotopyStage::Failed
        },
        total_iterations: iterations,
        voltage_limited_steps: limited_steps,
        sparse_nnz_l: last_nnz.0,
        sparse_nnz_u: last_nnz.1,
    };
    Ok((res, info))
}

#[cfg(test)]
mod nan_safety_tests {
    use super::inf_norm_strict;

    #[test]
    fn inf_norm_strict_rejects_nan_and_inf() {
        assert_eq!(inf_norm_strict(&[0.0, -2.5, 1.25]), 2.5);
        assert!(inf_norm_strict(&[0.0, f64::NAN, 0.0]).is_nan());
        assert!(inf_norm_strict(&[0.0, f64::INFINITY, 0.0]).is_nan());
        assert!(inf_norm_strict(&[f64::NEG_INFINITY]).is_nan());
        assert_eq!(inf_norm_strict(&[0.0, f64::NAN]).partial_cmp(&1e-6), None);
    }
}
