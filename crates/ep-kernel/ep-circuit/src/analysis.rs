#![allow(clippy::needless_range_loop, clippy::collapsible_match)]
//! v10.0 Track 1 — Production SPICE Analysis Engine:
//! - DC Operating Point (`run_spice_op`)
//! - DC Transfer Sweep (`run_spice_dc_sweep`)
//! - DC-Linearized Small-Signal Complex-MNA AC Bode (`run_spice_ac_bode`)
//! - Nonlinear Time-Domain Transient `.TRAN` (`run_spice_tran`) with Backward-Euler C/L companion models
//!   and `SIN` / `PULSE` sources.

use crate::devices::{bjt_terminal_currents, diode_current};
use crate::mosfet::mosfet_current;
use crate::netlist::ElementKind;
use crate::solver::SolveOptions;
use crate::spice_io::{expand_subcircuits, parse_spice, parse_spice_value};
use crate::{solve, Netlist};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::f64::consts::PI;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DcSweepPoint {
    pub sweep_v: f64,
    pub probe_v: f64,
    pub node_voltages: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DcSweepReport {
    pub source_label: String,
    pub probe_node: String,
    pub points: Vec<DcSweepPoint>,
}

/// Sweep voltage source `source_label` from `start_v` to `stop_v` across `steps` points.
pub fn run_spice_dc_sweep(
    base_netlist: &Netlist,
    source_label: &str,
    probe_node: &str,
    start_v: f64,
    stop_v: f64,
    steps: usize,
) -> Result<DcSweepReport, String> {
    if !start_v.is_finite() || !stop_v.is_finite() {
        return Err("startV and stopV must be finite".into());
    }
    let n_pts = steps.clamp(2, 201);
    let src_idx = base_netlist
        .elements
        .iter()
        .position(|e| e.kind == ElementKind::VSource && e.label.eq_ignore_ascii_case(source_label))
        .ok_or_else(|| format!("voltage source '{source_label}' not found in SPICE netlist"))?;
    let probe_idx = base_netlist
        .node_names
        .iter()
        .position(|n| n.eq_ignore_ascii_case(probe_node))
        .ok_or_else(|| format!("probe node '{probe_node}' not found in SPICE netlist"))?;

    let mut points = Vec::with_capacity(n_pts);
    for k in 0..n_pts {
        let t = (k as f64) / ((n_pts - 1) as f64);
        let v_val = start_v + t * (stop_v - start_v);
        let mut nl = base_netlist.clone();
        nl.elements[src_idx].v = v_val;
        let res = solve(&nl).map_err(|e| format!("DC sweep failed at {v_val:.3} V: {e}"))?;
        let mut nmap = BTreeMap::new();
        for (i, name) in nl.node_names.iter().enumerate() {
            nmap.insert(name.clone(), res.node_voltages[i]);
        }
        points.push(DcSweepPoint {
            sweep_v: v_val,
            probe_v: res.node_voltages[probe_idx],
            node_voltages: nmap,
        });
    }

    Ok(DcSweepReport {
        source_label: base_netlist.elements[src_idx].label.clone(),
        probe_node: base_netlist.node_names[probe_idx].clone(),
        points,
    })
}

/// Minimal complex number for zero-dependency complex MNA AC analysis.
#[derive(Debug, Clone, Copy, Default)]
struct C64 {
    re: f64,
    im: f64,
}

impl C64 {
    const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }
    fn norm(self) -> f64 {
        self.re.hypot(self.im)
    }
    fn arg_deg(self) -> f64 {
        self.im.atan2(self.re).to_degrees()
    }
    fn add(self, o: Self) -> Self {
        Self::new(self.re + o.re, self.im + o.im)
    }
    fn sub(self, o: Self) -> Self {
        Self::new(self.re - o.re, self.im - o.im)
    }
    fn mul(self, o: Self) -> Self {
        Self::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
    fn div(self, o: Self) -> Self {
        let d = o.re * o.re + o.im * o.im;
        if d < 1e-30 {
            Self::new(0.0, 0.0)
        } else {
            Self::new(
                (self.re * o.re + self.im * o.im) / d,
                (self.im * o.re - self.re * o.im) / d,
            )
        }
    }
}

fn solve_complex_linear(mut a: Vec<Vec<C64>>, mut b: Vec<C64>) -> Result<Vec<C64>, String> {
    let n = b.len();
    for col in 0..n {
        let mut piv = col;
        let mut best = a[col][col].norm();
        for row in (col + 1)..n {
            let v = a[row][col].norm();
            if v > best {
                best = v;
                piv = row;
            }
        }
        if best < 1e-18 {
            return Err(
                "singular complex MNA matrix in AC analysis (check floating nodes or DC bias)"
                    .into(),
            );
        }
        if piv != col {
            a.swap(col, piv);
            b.swap(col, piv);
        }
        let diag = a[col][col];
        for row in (col + 1)..n {
            let factor = a[row][col].div(diag);
            if factor.norm() == 0.0 {
                continue;
            }
            for k in col..n {
                let sub = factor.mul(a[col][k]);
                a[row][k] = a[row][k].sub(sub);
            }
            let sub_b = factor.mul(b[col]);
            b[row] = b[row].sub(sub_b);
        }
    }
    let mut x = vec![C64::default(); n];
    for i in (0..n).rev() {
        let mut sum = b[i];
        for j in (i + 1)..n {
            sum = sum.sub(a[i][j].mul(x[j]));
        }
        x[i] = sum.div(a[i][i]);
    }
    Ok(x)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcBodePoint {
    pub freq_hz: f64,
    pub mag_db: f64,
    pub phase_deg: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcBodeReport {
    pub output_node: String,
    pub dc_gain_db: f64,
    pub f3db_hz: Option<f64>,
    pub points: Vec<AcBodePoint>,
}

#[derive(Debug, Clone)]
enum AcCard {
    R(usize, usize, f64),
    C(usize, usize, f64),
    L(usize, usize, f64),
    V(String, usize, usize, f64),
    E(usize, usize, usize, usize, f64, f64),
    LinearStamp(Vec<(usize, usize, f64)>),
    CapStamp(Vec<(usize, usize, f64)>),
}

fn prepare_dc_netlist_source(expanded: &str) -> String {
    let mut out = Vec::new();
    for raw in expanded.lines() {
        let t = raw.split(';').next().unwrap_or("").trim();
        if t.is_empty() || t.starts_with('*') || t.starts_with('.') {
            out.push(raw.to_string());
            continue;
        }
        let toks: Vec<&str> = t.split_whitespace().collect();
        let kind = toks[0].as_bytes()[0].to_ascii_uppercase() as char;
        match kind {
            'C' => {
                if toks.len() >= 4 {
                    out.push(format!("R_dcopen_{} {} {} 10g", toks[0], toks[1], toks[2]));
                }
            }
            'L' => {
                if toks.len() >= 4 {
                    out.push(format!("R_dcshort_{} {} {} 1m", toks[0], toks[1], toks[2]));
                }
            }
            'V' => {
                let dc_v = parse_v_source_waveform(t).eval(0.0);
                if toks.len() >= 3 {
                    out.push(format!("{} {} {} DC {}", toks[0], toks[1], toks[2], dc_v));
                }
            }
            _ => out.push(raw.to_string()),
        }
    }
    out.join("\n")
}

/// Run DC-linearized complex-MNA small-signal AC Bode analysis from `f_start_hz` to `f_stop_hz`.
pub fn run_spice_ac_bode(
    spice_source: &str,
    ac_source: &str,
    output_node: &str,
    f_start_hz: f64,
    f_stop_hz: f64,
    points: usize,
) -> Result<AcBodeReport, String> {
    if !(f_start_hz > 0.0 && f_stop_hz > f_start_hz) {
        return Err("AC sweep requires 0 < fStartHz < fStopHz".into());
    }
    let resolved = crate::industrial::resolve_spice_params(spice_source, None)?;
    let expanded = expand_subcircuits(&resolved).map_err(|e| e.to_string())?;
    let n_pts = points.clamp(5, 201);

    let dc_src = prepare_dc_netlist_source(&expanded);
    let dc_nl = parse_spice(&dc_src).map_err(|e| e.to_string())?;
    let dc_sol = solve(&dc_nl).ok();

    let mut node_map: HashMap<String, usize> = HashMap::new();
    let mut node_names: Vec<String> = vec!["0".to_string()];
    node_map.insert("0".to_string(), 0);
    let mut intern = |name: &str| -> usize {
        let key = if name.eq_ignore_ascii_case("gnd") {
            "0".to_string()
        } else {
            name.to_ascii_lowercase()
        };
        if let Some(&id) = node_map.get(&key) {
            id
        } else {
            let id = node_names.len();
            node_names.push(key.clone());
            node_map.insert(key, id);
            id
        }
    };

    for name in &dc_nl.node_names {
        intern(name);
    }

    let mut cards: Vec<AcCard> = Vec::new();
    let mut n_vsrc = 0usize;
    let mut has_ac_stim = false;

    for raw in expanded.lines() {
        let stripped = raw.split(';').next().unwrap_or("").trim();
        if stripped.is_empty() || stripped.starts_with('*') || stripped.starts_with('.') {
            continue;
        }
        let toks: Vec<&str> = stripped.split_whitespace().collect();
        if toks.len() < 4 {
            continue;
        }
        let kind = toks[0].as_bytes()[0].to_ascii_uppercase() as char;
        match kind {
            'R' => {
                let n1 = intern(toks[1]);
                let n2 = intern(toks[2]);
                let r = parse_spice_value(toks[3]).map_err(|e| format!("{}: {e}", toks[0]))?;
                cards.push(AcCard::R(n1, n2, r.max(1e-9)));
            }
            'C' => {
                let n1 = intern(toks[1]);
                let n2 = intern(toks[2]);
                let c = parse_spice_value(toks[3]).map_err(|e| format!("{}: {e}", toks[0]))?;
                cards.push(AcCard::C(n1, n2, c.max(0.0)));
            }
            'L' => {
                let n1 = intern(toks[1]);
                let n2 = intern(toks[2]);
                let l = parse_spice_value(toks[3]).map_err(|e| format!("{}: {e}", toks[0]))?;
                cards.push(AcCard::L(n1, n2, l.max(1e-15)));
            }
            'V' => {
                let n1 = intern(toks[1]);
                let n2 = intern(toks[2]);
                let mut ac_mag = 0.0;
                for i in 3..toks.len() {
                    if toks[i].eq_ignore_ascii_case("AC") {
                        ac_mag = toks
                            .get(i + 1)
                            .and_then(|s| parse_spice_value(s).ok())
                            .unwrap_or(1.0);
                        has_ac_stim = true;
                        break;
                    }
                }
                cards.push(AcCard::V(toks[0].to_string(), n1, n2, ac_mag));
                n_vsrc += 1;
            }
            'E' => {
                if toks.len() >= 6 {
                    let op = intern(toks[1]);
                    let om = intern(toks[2]);
                    let ip = intern(toks[3]);
                    let im = intern(toks[4]);
                    let gain = parse_spice_value(toks[5]).unwrap_or(1e5);
                    cards.push(AcCard::E(op, om, ip, im, gain, 75.0));
                }
            }
            _ => {}
        }
    }

    if let Some(sol) = &dc_sol {
        let eps = 1e-5;
        let v_at = |idx: usize| sol.node_voltages.get(idx).copied().unwrap_or(0.0);
        for el in &dc_nl.elements {
            match el.kind {
                ElementKind::Macromodel => {
                    if let Some(mm) = &el.macromodel {
                        let y_dc = mm.dc_admittance();
                        let mapped: Vec<usize> = mm
                            .port_nodes
                            .iter()
                            .map(|&ni| intern(&dc_nl.node_names[ni]))
                            .collect();
                        let mut g_stamp = Vec::new();
                        let mut c_stamp = Vec::new();
                        for (ri, &rn) in mapped.iter().enumerate() {
                            for (ci, &cn) in mapped.iter().enumerate() {
                                let g = y_dc[ri][ci];
                                if g.is_finite() && g.abs() > 1e-18 {
                                    g_stamp.push((rn, cn, g));
                                }
                                let c = mm.e_mat[ri][ci];
                                if c.is_finite() && c.abs() > 1e-24 {
                                    c_stamp.push((rn, cn, c));
                                }
                            }
                        }
                        if !g_stamp.is_empty() {
                            cards.push(AcCard::LinearStamp(g_stamp));
                        }
                        if !c_stamp.is_empty() {
                            cards.push(AcCard::CapStamp(c_stamp));
                        }
                    }
                }
                ElementKind::VerilogA => {
                    if let Some(va) = &el.va_device {
                        let v_ports: Vec<f64> = va.port_nodes.iter().map(|&ni| v_at(ni)).collect();
                        if let Ok(st) = va.module.eval_stamp(
                            &v_ports,
                            &va.params,
                            va.temp_k,
                            crate::va_compiler::VaAnalysisKind::Ac,
                            &[],
                            0.0,
                        ) {
                            let mapped: Vec<usize> = va
                                .port_nodes
                                .iter()
                                .map(|&ni| intern(&dc_nl.node_names[ni]))
                                .collect();
                            let mut g_stamp = Vec::new();
                            let mut c_stamp = Vec::new();
                            for (ri, &rn) in mapped.iter().enumerate() {
                                for (ci, &cn) in mapped.iter().enumerate() {
                                    let g = st.g_jacobian[ri][ci];
                                    if g.is_finite() && g.abs() > 1e-18 {
                                        g_stamp.push((rn, cn, g));
                                    }
                                    let c = st.c_jacobian[ri][ci];
                                    if c.is_finite() && c.abs() > 1e-24 {
                                        c_stamp.push((rn, cn, c));
                                    }
                                }
                            }
                            if !g_stamp.is_empty() {
                                cards.push(AcCard::LinearStamp(g_stamp));
                            }
                            if !c_stamp.is_empty() {
                                cards.push(AcCard::CapStamp(c_stamp));
                            }
                        }
                    }
                }
                ElementKind::Diode => {
                    if let Some(p) = &el.diode {
                        let a = intern(&dc_nl.node_names[el.nodes[0]]);
                        let k = intern(&dc_nl.node_names[el.nodes[1]]);
                        let vak = v_at(el.nodes[0]) - v_at(el.nodes[1]);
                        let gd = (diode_current(p, vak + eps) - diode_current(p, vak - eps))
                            / (2.0 * eps);
                        if gd.is_finite() && gd.abs() > 1e-15 {
                            cards.push(AcCard::LinearStamp(vec![
                                (a, a, gd),
                                (a, k, -gd),
                                (k, a, -gd),
                                (k, k, gd),
                            ]));
                        }
                    }
                }
                ElementKind::Bjt => {
                    if let Some(p) = &el.bjt {
                        let b_n = intern(&dc_nl.node_names[el.nodes[0]]);
                        let c_n = intern(&dc_nl.node_names[el.nodes[1]]);
                        let e_n = intern(&dc_nl.node_names[el.nodes[2]]);
                        let vb = v_at(el.nodes[0]);
                        let vc = v_at(el.nodes[1]);
                        let ve = v_at(el.nodes[2]);
                        let (ib_pb, ic_pb, ie_pb) = bjt_terminal_currents(p, vb + eps, vc, ve);
                        let (ib_mb, ic_mb, ie_mb) = bjt_terminal_currents(p, vb - eps, vc, ve);
                        let (ib_pc, ic_pc, ie_pc) = bjt_terminal_currents(p, vb, vc + eps, ve);
                        let (ib_mc, ic_mc, ie_mc) = bjt_terminal_currents(p, vb, vc - eps, ve);
                        let (ib_pe, ic_pe, ie_pe) = bjt_terminal_currents(p, vb, vc, ve + eps);
                        let (ib_me, ic_me, ie_me) = bjt_terminal_currents(p, vb, vc, ve - eps);
                        let d = 2.0 * eps;
                        let rows = [b_n, c_n, e_n];
                        let cols = [b_n, c_n, e_n];
                        let jac = [
                            [
                                (ib_pb - ib_mb) / d,
                                (ib_pc - ib_mc) / d,
                                (ib_pe - ib_me) / d,
                            ],
                            [
                                (ic_pb - ic_mb) / d,
                                (ic_pc - ic_mc) / d,
                                (ic_pe - ic_me) / d,
                            ],
                            [
                                (ie_pb - ie_mb) / d,
                                (ie_pc - ie_mc) / d,
                                (ie_pe - ie_me) / d,
                            ],
                        ];
                        let mut stamp = Vec::with_capacity(9);
                        for (ri, &rn) in rows.iter().enumerate() {
                            for (ci, &cn) in cols.iter().enumerate() {
                                let g = jac[ri][ci];
                                if g.is_finite() && g.abs() > 1e-15 {
                                    stamp.push((rn, cn, g));
                                }
                            }
                        }
                        cards.push(AcCard::LinearStamp(stamp));
                    }
                }
                ElementKind::Mosfet => {
                    if let Some(p) = &el.mosfet {
                        let g_n = intern(&dc_nl.node_names[el.nodes[0]]);
                        let d_n = intern(&dc_nl.node_names[el.nodes[1]]);
                        let s_n = intern(&dc_nl.node_names[el.nodes[2]]);
                        let vg = v_at(el.nodes[0]);
                        let vd = v_at(el.nodes[1]);
                        let vs = v_at(el.nodes[2]);
                        let gm = (mosfet_current(p, vg + eps, vd, vs)
                            - mosfet_current(p, vg - eps, vd, vs))
                            / (2.0 * eps);
                        let gds = (mosfet_current(p, vg, vd + eps, vs)
                            - mosfet_current(p, vg, vd - eps, vs))
                            / (2.0 * eps);
                        let gmb = (mosfet_current(p, vg, vd, vs + eps)
                            - mosfet_current(p, vg, vd, vs - eps))
                            / (2.0 * eps);
                        cards.push(AcCard::LinearStamp(vec![
                            (d_n, g_n, gm),
                            (d_n, d_n, gds),
                            (d_n, s_n, gmb),
                            (s_n, g_n, -gm),
                            (s_n, d_n, -gds),
                            (s_n, s_n, -gmb),
                        ]));
                    }
                }
                _ => {}
            }
        }
    }

    if !has_ac_stim {
        let mut matched = false;
        for c in &mut cards {
            if let AcCard::V(lbl, _, _, ac_mag) = c {
                if !ac_source.is_empty() && lbl.eq_ignore_ascii_case(ac_source) {
                    *ac_mag = 1.0;
                    matched = true;
                    break;
                }
            }
        }
        if !matched {
            if let Some(AcCard::V(_, _, _, ac_mag)) = cards
                .iter_mut()
                .find(|c| matches!(c, AcCard::V(_, _, _, _)))
            {
                *ac_mag = 1.0;
            }
        }
    }

    let out_idx = *node_map
        .get(&output_node.to_ascii_lowercase())
        .ok_or_else(|| format!("AC output node '{output_node}' not found in SPICE netlist"))?;
    if out_idx == 0 {
        return Err("AC output node cannot be ground (0)".into());
    }

    let n_unk_nodes = node_names.len() - 1;
    let dim = n_unk_nodes + n_vsrc;
    if dim == 0 {
        return Err("empty SPICE netlist for AC analysis".into());
    }

    let log_start = f_start_hz.log10();
    let log_stop = f_stop_hz.log10();
    let mut bode_pts = Vec::with_capacity(n_pts);

    for k in 0..n_pts {
        let frac = (k as f64) / ((n_pts - 1) as f64);
        let freq = 10.0_f64.powf(log_start + frac * (log_stop - log_start));
        let omega = 2.0 * PI * freq;

        let mut a = vec![vec![C64::default(); dim]; dim];
        let mut b = vec![C64::default(); dim];
        for i in 0..n_unk_nodes {
            a[i][i] = a[i][i].add(C64::new(1e-12, 0.0));
        }

        let mut v_row = n_unk_nodes;
        for card in &cards {
            match card {
                &AcCard::R(n1, n2, r) => {
                    let g = C64::new(1.0 / r, 0.0);
                    if n1 > 0 {
                        a[n1 - 1][n1 - 1] = a[n1 - 1][n1 - 1].add(g);
                    }
                    if n2 > 0 {
                        a[n2 - 1][n2 - 1] = a[n2 - 1][n2 - 1].add(g);
                    }
                    if n1 > 0 && n2 > 0 {
                        a[n1 - 1][n2 - 1] = a[n1 - 1][n2 - 1].sub(g);
                        a[n2 - 1][n1 - 1] = a[n2 - 1][n1 - 1].sub(g);
                    }
                }
                &AcCard::C(n1, n2, c) => {
                    let y = C64::new(0.0, omega * c);
                    if n1 > 0 {
                        a[n1 - 1][n1 - 1] = a[n1 - 1][n1 - 1].add(y);
                    }
                    if n2 > 0 {
                        a[n2 - 1][n2 - 1] = a[n2 - 1][n2 - 1].add(y);
                    }
                    if n1 > 0 && n2 > 0 {
                        a[n1 - 1][n2 - 1] = a[n1 - 1][n2 - 1].sub(y);
                        a[n2 - 1][n1 - 1] = a[n2 - 1][n1 - 1].sub(y);
                    }
                }
                &AcCard::L(n1, n2, l) => {
                    let y = C64::new(0.0, -1.0 / (omega * l));
                    if n1 > 0 {
                        a[n1 - 1][n1 - 1] = a[n1 - 1][n1 - 1].add(y);
                    }
                    if n2 > 0 {
                        a[n2 - 1][n2 - 1] = a[n2 - 1][n2 - 1].add(y);
                    }
                    if n1 > 0 && n2 > 0 {
                        a[n1 - 1][n2 - 1] = a[n1 - 1][n2 - 1].sub(y);
                        a[n2 - 1][n1 - 1] = a[n2 - 1][n1 - 1].sub(y);
                    }
                }
                AcCard::V(_, n1, n2, ac_mag) => {
                    let (n1, n2, ac_mag) = (*n1, *n2, *ac_mag);
                    let one = C64::new(1.0, 0.0);
                    if n1 > 0 {
                        a[n1 - 1][v_row] = a[n1 - 1][v_row].add(one);
                        a[v_row][n1 - 1] = a[v_row][n1 - 1].add(one);
                    }
                    if n2 > 0 {
                        a[n2 - 1][v_row] = a[n2 - 1][v_row].sub(one);
                        a[v_row][n2 - 1] = a[v_row][n2 - 1].sub(one);
                    }
                    b[v_row] = C64::new(ac_mag, 0.0);
                    v_row += 1;
                }
                &AcCard::E(op, om, ip, im, gain, rout) => {
                    let go = C64::new(1.0 / rout.max(1.0), 0.0);
                    let gm = C64::new(gain / rout.max(1.0), 0.0);
                    if op > 0 {
                        a[op - 1][op - 1] = a[op - 1][op - 1].add(go);
                    }
                    if om > 0 {
                        a[om - 1][om - 1] = a[om - 1][om - 1].add(go);
                    }
                    if op > 0 && om > 0 {
                        a[op - 1][om - 1] = a[op - 1][om - 1].sub(go);
                        a[om - 1][op - 1] = a[om - 1][op - 1].sub(go);
                    }
                    if op > 0 && ip > 0 {
                        a[op - 1][ip - 1] = a[op - 1][ip - 1].sub(gm);
                    }
                    if op > 0 && im > 0 {
                        a[op - 1][im - 1] = a[op - 1][im - 1].add(gm);
                    }
                    if om > 0 && ip > 0 {
                        a[om - 1][ip - 1] = a[om - 1][ip - 1].add(gm);
                    }
                    if om > 0 && im > 0 {
                        a[om - 1][im - 1] = a[om - 1][im - 1].sub(gm);
                    }
                }
                AcCard::LinearStamp(entries) => {
                    for &(rn, cn, g) in entries {
                        if rn > 0 && cn > 0 {
                            a[rn - 1][cn - 1] = a[rn - 1][cn - 1].add(C64::new(g, 0.0));
                        }
                    }
                }
                AcCard::CapStamp(entries) => {
                    let w_va = 2.0 * std::f64::consts::PI * freq;
                    for &(rn, cn, c) in entries {
                        if rn > 0 && cn > 0 {
                            a[rn - 1][cn - 1] = a[rn - 1][cn - 1].add(C64::new(0.0, w_va * c));
                        }
                    }
                }
            }
        }

        let x = solve_complex_linear(a, b)?;
        let v_out = x[out_idx - 1];
        let mag = v_out.norm().max(1e-12);
        bode_pts.push(AcBodePoint {
            freq_hz: freq,
            mag_db: 20.0 * mag.log10(),
            phase_deg: v_out.arg_deg(),
        });
    }

    let dc_gain_db = bode_pts.first().map(|p| p.mag_db).unwrap_or(0.0);
    let target = dc_gain_db - 3.0103;
    let mut f3db_hz = None;
    for w in bode_pts.windows(2) {
        if w[0].mag_db >= target && w[1].mag_db <= target {
            let t = (w[0].mag_db - target) / (w[0].mag_db - w[1].mag_db).max(1e-9);
            let log_f = w[0].freq_hz.log10() + t * (w[1].freq_hz.log10() - w[0].freq_hz.log10());
            f3db_hz = Some(10.0_f64.powf(log_f));
            break;
        }
    }

    Ok(AcBodeReport {
        output_node: output_node.to_string(),
        dc_gain_db,
        f3db_hz,
        points: bode_pts,
    })
}

/// Convenience helper: parse a SPICE `.cir` deck and run DC operating point.
pub fn run_spice_op(spice_source: &str) -> Result<BTreeMap<String, f64>, String> {
    let resolved = crate::industrial::resolve_spice_params(spice_source, None)?;
    let expanded = expand_subcircuits(&resolved).map_err(|e| e.to_string())?;
    let dc_src = prepare_dc_netlist_source(&expanded);
    let nl = parse_spice(&dc_src).map_err(|e| e.to_string())?;
    let res = solve(&nl).map_err(|e| e.to_string())?;
    let mut out = BTreeMap::new();
    for (i, name) in nl.node_names.iter().enumerate() {
        out.insert(name.clone(), res.node_voltages[i]);
    }
    Ok(out)
}

#[derive(Debug, Clone)]
enum VWaveform {
    Dc(f64),
    Sin {
        vo: f64,
        va: f64,
        freq: f64,
        td: f64,
    },
    Pulse {
        v1: f64,
        v2: f64,
        td: f64,
        tr: f64,
        tf: f64,
        pw: f64,
        per: f64,
    },
    Pwl(Vec<(f64, f64)>),
}

impl VWaveform {
    fn eval(&self, t: f64) -> f64 {
        match self {
            VWaveform::Dc(v) => *v,
            VWaveform::Sin { vo, va, freq, td } => {
                if t <= *td {
                    *vo
                } else {
                    *vo + *va * (2.0 * PI * *freq * (t - *td)).sin()
                }
            }
            VWaveform::Pulse {
                v1,
                v2,
                td,
                tr,
                tf,
                pw,
                per,
            } => {
                if t < *td {
                    return *v1;
                }
                let dt = if *per > 0.0 {
                    (t - *td) % *per
                } else {
                    t - *td
                };
                let tr = tr.max(1e-12);
                let tf = tf.max(1e-12);
                if dt < tr {
                    *v1 + (*v2 - *v1) * (dt / tr)
                } else if dt < tr + *pw {
                    *v2
                } else if dt < tr + *pw + tf {
                    *v2 + (*v1 - *v2) * ((dt - tr - *pw) / tf)
                } else {
                    *v1
                }
            }
            VWaveform::Pwl(pairs) => {
                if pairs.is_empty() {
                    return 0.0;
                }
                if t <= pairs[0].0 {
                    return pairs[0].1;
                }
                for win in pairs.windows(2) {
                    let (t0, v0) = win[0];
                    let (t1, v1) = win[1];
                    if t <= t1 {
                        let span = (t1 - t0).max(1e-15);
                        return v0 + (v1 - v0) * ((t - t0) / span);
                    }
                }
                pairs.last().map(|p| p.1).unwrap_or(0.0)
            }
        }
    }

    /// Collect exact slope-discontinuity breakpoints inside `(0, t_stop_s)`
    /// (SPICE breakpoint table for `PULSE` corners and `PWL` knots).
    fn collect_breakpoints(&self, t_stop_s: f64, out: &mut Vec<f64>) {
        match self {
            VWaveform::Dc(_) | VWaveform::Sin { .. } => {}
            VWaveform::Pulse {
                td,
                tr,
                tf,
                pw,
                per,
                ..
            } => {
                let tr = tr.max(1e-12);
                let tf = tf.max(1e-12);
                let max_cycles = if *per > 0.0 {
                    (((t_stop_s - *td).max(0.0) / *per).ceil() as usize + 1).min(2_000)
                } else {
                    1
                };
                for k in 0..max_cycles {
                    let base = *td + (k as f64) * (*per).max(0.0);
                    if base >= t_stop_s {
                        break;
                    }
                    for t_bp in [base, base + tr, base + tr + *pw, base + tr + *pw + tf] {
                        if t_bp > 0.0 && t_bp < t_stop_s {
                            out.push(t_bp);
                        }
                    }
                }
            }
            VWaveform::Pwl(pairs) => {
                for &(t_bp, _) in pairs {
                    if t_bp > 0.0 && t_bp < t_stop_s {
                        out.push(t_bp);
                    }
                }
            }
        }
    }
}

fn parse_v_source_waveform(line: &str) -> VWaveform {
    let upper = line.to_ascii_uppercase();
    if let Some(pos) = upper.find("SIN(") {
        if let Some(end) = upper[pos + 4..].find(')') {
            let args: Vec<f64> = line[pos + 4..pos + 4 + end]
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|s| !s.is_empty())
                .filter_map(|s| parse_spice_value(s).ok())
                .collect();
            if args.len() >= 3 {
                return VWaveform::Sin {
                    vo: args[0],
                    va: args[1],
                    freq: args[2],
                    td: args.get(3).copied().unwrap_or(0.0),
                };
            }
        }
    }
    if let Some(pos) = upper.find("PULSE(") {
        if let Some(end) = upper[pos + 6..].find(')') {
            let args: Vec<f64> = line[pos + 6..pos + 6 + end]
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|s| !s.is_empty())
                .filter_map(|s| parse_spice_value(s).ok())
                .collect();
            if args.len() >= 2 {
                return VWaveform::Pulse {
                    v1: args[0],
                    v2: args[1],
                    td: args.get(2).copied().unwrap_or(0.0),
                    tr: args.get(3).copied().unwrap_or(1e-6),
                    tf: args.get(4).copied().unwrap_or(1e-6),
                    pw: args.get(5).copied().unwrap_or(5e-4),
                    per: args.get(6).copied().unwrap_or(1e-3),
                };
            }
        }
    }
    if let Some(pos) = upper.find("PWL(") {
        if let Some(end) = upper[pos + 4..].find(')') {
            let args: Vec<f64> = line[pos + 4..pos + 4 + end]
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|s| !s.is_empty())
                .filter_map(|s| parse_spice_value(s).ok())
                .collect();
            if args.len() >= 2 {
                let mut pairs: Vec<(f64, f64)> = args
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&[t, v]| (t, v))
                    .collect();
                pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
                return VWaveform::Pwl(pairs);
            }
        }
    }
    let toks: Vec<&str> = line.split_whitespace().collect();
    for i in 3..toks.len() {
        if toks[i].eq_ignore_ascii_case("DC") {
            if let Some(v) = toks.get(i + 1).and_then(|s| parse_spice_value(s).ok()) {
                return VWaveform::Dc(v);
            }
        }
    }
    let fallback = toks
        .get(3)
        .and_then(|s| parse_spice_value(s).ok())
        .unwrap_or(0.0);
    VWaveform::Dc(fallback)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranPoint {
    pub t_s: f64,
    pub probe_v: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranReport {
    pub probe_node: String,
    pub t_stop_s: f64,
    pub dt_s: f64,
    pub v_min: f64,
    pub v_max: f64,
    pub v_pp: f64,
    pub points: Vec<TranPoint>,
}

/// Full-resolution multi-node `.TRAN` report produced by the Track 6A L-stable
/// TR-BDF2 engine for live `ngspice` differential verification.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiNodeTranReport {
    pub method: String,
    pub t_stop_s: f64,
    pub dt_s: f64,
    pub times_s: Vec<f64>,
    pub node_waveforms: std::collections::BTreeMap<String, Vec<f64>>,
    pub substep_splits: usize,
    pub be_fallbacks: usize,
    pub max_residual_norm: f64,
}

struct ReactiveState {
    cap_v: Vec<f64>,
    cap_i: Vec<f64>,
    ind_v: Vec<f64>,
    ind_i: Vec<f64>,
    prev_x: Vec<f64>,
}

fn solve_tran_stage(
    base_nl: &Netlist,
    v_indices: &[(usize, VWaveform)],
    t: f64,
    cap_stamps: &[(usize, usize, f64, f64)],
    ind_stamps: &[(usize, usize, f64, f64)],
    warm_x: &[f64],
    opts: &SolveOptions,
) -> Result<crate::solver::SolveResult, String> {
    let mut step_nl = base_nl.clone();
    for (idx, wf) in v_indices {
        step_nl.elements[*idx].v = wf.eval(t);
    }
    for (ci, &(n1, n2, r_eq, i_eq)) in cap_stamps.iter().enumerate() {
        let a = step_nl.node_names[n1].clone();
        let b = step_nl.node_names[n2].clone();
        step_nl.add_resistor(&a, &b, r_eq.clamp(1e-9, 1e12), &format!("R_c{ci}"));
        step_nl.add_i_source(&a, &b, i_eq, &format!("I_c{ci}"));
    }
    for (li, &(n1, n2, r_eq, i_eq)) in ind_stamps.iter().enumerate() {
        let a = step_nl.node_names[n1].clone();
        let b = step_nl.node_names[n2].clone();
        step_nl.add_resistor(&a, &b, r_eq.clamp(1e-9, 1e12), &format!("R_l{li}"));
        step_nl.add_i_source(&b, &a, i_eq, &format!("I_l{li}"));
    }
    let sol = crate::solver::solve_dc_warm(&step_nl, opts, crate::admission(), Some(warm_x))
        .map_err(|e| format!("{e}"))?;
    if !sol.converged {
        return Err(format!(
            "non-converged (residual={:.3e})",
            sol.residual_norm
        ));
    }
    Ok(sol)
}

fn pack_x(sol: &crate::solver::SolveResult) -> Vec<f64> {
    let mut x =
        Vec::with_capacity(sol.node_voltages.len().saturating_sub(1) + sol.branch_currents.len());
    if sol.node_voltages.len() > 1 {
        x.extend_from_slice(&sol.node_voltages[1..]);
    }
    x.extend_from_slice(&sol.branch_currents);
    x
}

/// Advance reactive state from `t_prev` to `t_prev + h` using L-stable 2nd-order
/// TR-BDF2 (gamma = 2 - sqrt(2)), automatically subdividing on stiffness up to
/// depth 4 with a Backward-Euler damping fallback if needed.
#[allow(clippy::too_many_arguments)]
fn advance_trbdf2_step(
    base_nl: &Netlist,
    v_indices: &[(usize, VWaveform)],
    cap_nodes: &[(usize, usize, f64)],
    ind_nodes: &[(usize, usize, f64)],
    t_prev: f64,
    h: f64,
    state: &mut ReactiveState,
    opts: &SolveOptions,
    depth: u8,
    substep_splits: &mut usize,
    be_fallbacks: &mut usize,
) -> Result<crate::solver::SolveResult, String> {
    let t_next = t_prev + h;
    if cap_nodes.is_empty() && ind_nodes.is_empty() {
        let sol = solve_tran_stage(base_nl, v_indices, t_next, &[], &[], &state.prev_x, opts)?;
        state.prev_x = pack_x(&sol);
        return Ok(sol);
    }

    // TR-BDF2 constants (Bank et al., IEEE TCAD 1985):
    // gamma = 2 - sqrt(2), a0 = (2 - gamma)/(1 - gamma) = 2/gamma,
    // a1 = 1/(gamma*(1 - gamma)), a2 = (1 - gamma)/gamma.
    const GAMMA: f64 = 0.585_786_437_626_904_9;
    const A0: f64 = 3.414_213_562_373_095;
    const A1: f64 = 4.121_320_343_559_642;
    const A2: f64 = std::f64::consts::FRAC_1_SQRT_2;

    let h1 = GAMMA * h;
    let t_gamma = t_prev + h1;

    // Stage 1: Trapezoidal from t_prev to t_prev + gamma * h.
    let cap_s1: Vec<(usize, usize, f64, f64)> = cap_nodes
        .iter()
        .enumerate()
        .map(|(ci, &(n1, n2, c))| {
            let g_eq = (2.0 * c) / h1;
            let r_eq = 1.0 / g_eq;
            let i_eq = g_eq * state.cap_v[ci] + state.cap_i[ci];
            (n1, n2, r_eq, i_eq)
        })
        .collect();
    let ind_s1: Vec<(usize, usize, f64, f64)> = ind_nodes
        .iter()
        .enumerate()
        .map(|(li, &(n1, n2, l))| {
            let g_eq = h1 / (2.0 * l);
            let r_eq = 1.0 / g_eq;
            let i_eq = state.ind_i[li] + g_eq * state.ind_v[li];
            (n1, n2, r_eq, i_eq)
        })
        .collect();

    let stage1 = solve_tran_stage(
        base_nl,
        v_indices,
        t_gamma,
        &cap_s1,
        &ind_s1,
        &state.prev_x,
        opts,
    );
    if let Ok(sol1) = stage1 {
        let cap_v_g: Vec<f64> = cap_nodes
            .iter()
            .map(|&(n1, n2, _)| sol1.node_voltages[n1] - sol1.node_voltages[n2])
            .collect();
        let ind_i_g: Vec<f64> = ind_nodes
            .iter()
            .enumerate()
            .map(|(li, &(n1, n2, l))| {
                let vg = sol1.node_voltages[n1] - sol1.node_voltages[n2];
                state.ind_i[li] + (h1 / (2.0 * l)) * (vg + state.ind_v[li])
            })
            .collect();
        let warm1 = pack_x(&sol1);

        // Stage 2: BDF-2 from (t_prev, t_gamma) to t_next.
        let cap_s2: Vec<(usize, usize, f64, f64)> = cap_nodes
            .iter()
            .enumerate()
            .map(|(ci, &(n1, n2, c))| {
                let g_eq = (c * A0) / h;
                let r_eq = 1.0 / g_eq;
                let i_eq = (c / h) * (A1 * cap_v_g[ci] - A2 * state.cap_v[ci]);
                (n1, n2, r_eq, i_eq)
            })
            .collect();
        let ind_s2: Vec<(usize, usize, f64, f64)> = ind_nodes
            .iter()
            .enumerate()
            .map(|(li, &(n1, n2, l))| {
                let g_eq = h / (l * A0);
                let r_eq = 1.0 / g_eq;
                let i_eq = (A1 * ind_i_g[li] - A2 * state.ind_i[li]) / A0;
                (n1, n2, r_eq, i_eq)
            })
            .collect();

        if let Ok(sol2) =
            solve_tran_stage(base_nl, v_indices, t_next, &cap_s2, &ind_s2, &warm1, opts)
        {
            for (ci, &(n1, n2, c)) in cap_nodes.iter().enumerate() {
                let vn1 = sol2.node_voltages[n1] - sol2.node_voltages[n2];
                state.cap_i[ci] = (c / h) * (A0 * vn1 - A1 * cap_v_g[ci] + A2 * state.cap_v[ci]);
                state.cap_v[ci] = vn1;
            }
            for (li, &(n1, n2, l)) in ind_nodes.iter().enumerate() {
                let vn1 = sol2.node_voltages[n1] - sol2.node_voltages[n2];
                state.ind_i[li] =
                    (h / (l * A0)) * vn1 + (A1 * ind_i_g[li] - A2 * state.ind_i[li]) / A0;
                state.ind_v[li] = vn1;
            }
            state.prev_x = pack_x(&sol2);
            return Ok(sol2);
        }
    }

    // Adaptive substepping on stiff / hard-switching edges.
    if depth < 4 {
        *substep_splits += 1;
        let half = 0.5 * h;
        let _ = advance_trbdf2_step(
            base_nl,
            v_indices,
            cap_nodes,
            ind_nodes,
            t_prev,
            half,
            state,
            opts,
            depth + 1,
            substep_splits,
            be_fallbacks,
        )?;
        return advance_trbdf2_step(
            base_nl,
            v_indices,
            cap_nodes,
            ind_nodes,
            t_prev + half,
            half,
            state,
            opts,
            depth + 1,
            substep_splits,
            be_fallbacks,
        );
    }

    // Final L-stable Backward-Euler damping fallback at minimum substep.
    *be_fallbacks += 1;
    let cap_be: Vec<(usize, usize, f64, f64)> = cap_nodes
        .iter()
        .enumerate()
        .map(|(ci, &(n1, n2, c))| {
            let r_eq = h / c;
            let i_eq = state.cap_v[ci] / r_eq;
            (n1, n2, r_eq, i_eq)
        })
        .collect();
    let ind_be: Vec<(usize, usize, f64, f64)> = ind_nodes
        .iter()
        .enumerate()
        .map(|(li, &(n1, n2, l))| {
            let r_eq = l / h;
            (n1, n2, r_eq, state.ind_i[li])
        })
        .collect();
    let sol_be = solve_tran_stage(
        base_nl,
        v_indices,
        t_next,
        &cap_be,
        &ind_be,
        &state.prev_x,
        opts,
    )?;
    for (ci, &(n1, n2, c)) in cap_nodes.iter().enumerate() {
        let vn1 = sol_be.node_voltages[n1] - sol_be.node_voltages[n2];
        state.cap_i[ci] = (c / h) * (vn1 - state.cap_v[ci]);
        state.cap_v[ci] = vn1;
    }
    for (li, &(n1, n2, l)) in ind_nodes.iter().enumerate() {
        let vn1 = sol_be.node_voltages[n1] - sol_be.node_voltages[n2];
        state.ind_i[li] += (h / l) * vn1;
        state.ind_v[li] = vn1;
    }
    state.prev_x = pack_x(&sol_be);
    Ok(sol_be)
}

fn run_spice_tran_core(
    spice_source: &str,
    probe_nodes: &[&str],
    t_stop_s: f64,
    dt_s: f64,
    max_steps: usize,
) -> Result<MultiNodeTranReport, String> {
    if !(t_stop_s > 0.0 && dt_s > 0.0 && dt_s <= t_stop_s) {
        return Err("TRAN requires 0 < dtS <= tStopS".into());
    }
    if probe_nodes.is_empty() {
        return Err("TRAN requires at least one probe node".into());
    }
    let n_steps = ((t_stop_s / dt_s).round() as usize).clamp(2, max_steps);
    let dt = t_stop_s / (n_steps as f64);

    let resolved = crate::industrial::resolve_spice_params(spice_source, None)?;
    let expanded = expand_subcircuits(&resolved).map_err(|e| e.to_string())?;

    let mut caps: Vec<(String, String, f64)> = Vec::new();
    let mut inds: Vec<(String, String, f64)> = Vec::new();
    let mut v_waves: Vec<(String, VWaveform)> = Vec::new();
    let mut base_lines: Vec<String> = Vec::new();

    for raw in expanded.lines() {
        let t = raw.split(';').next().unwrap_or("").trim();
        if t.is_empty() || t.starts_with('*') || t.starts_with('.') {
            base_lines.push(raw.to_string());
            continue;
        }
        let toks: Vec<&str> = t.split_whitespace().collect();
        if toks.len() < 4 {
            base_lines.push(raw.to_string());
            continue;
        }
        let kind = toks[0].as_bytes()[0].to_ascii_uppercase() as char;
        match kind {
            'C' => {
                let c = parse_spice_value(toks[3]).map_err(|e| format!("{}: {e}", toks[0]))?;
                caps.push((toks[1].to_string(), toks[2].to_string(), c.max(1e-15)));
            }
            'L' => {
                let l = parse_spice_value(toks[3]).map_err(|e| format!("{}: {e}", toks[0]))?;
                inds.push((toks[1].to_string(), toks[2].to_string(), l.max(1e-12)));
            }
            'V' => {
                let wf = parse_v_source_waveform(t);
                let v0 = wf.eval(0.0);
                v_waves.push((toks[0].to_string(), wf));
                base_lines.push(format!("{} {} {} DC {}", toks[0], toks[1], toks[2], v0));
            }
            _ => base_lines.push(raw.to_string()),
        }
    }

    let mut base_nl = parse_spice(&base_lines.join("\n")).map_err(|e| e.to_string())?;
    let cap_nodes: Vec<(usize, usize, f64)> = caps
        .iter()
        .map(|(a, b, c)| (base_nl.ensure_node(a), base_nl.ensure_node(b), *c))
        .collect();
    let ind_nodes: Vec<(usize, usize, f64)> = inds
        .iter()
        .map(|(a, b, l)| (base_nl.ensure_node(a), base_nl.ensure_node(b), *l))
        .collect();

    let mut probe_indices: Vec<(String, usize)> = Vec::with_capacity(probe_nodes.len());
    for &p in probe_nodes {
        let idx = base_nl
            .node_names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(p))
            .ok_or_else(|| format!("TRAN probe node '{p}' not found in SPICE netlist"))?;
        probe_indices.push((p.to_string(), idx));
    }

    let v_indices: Vec<(usize, VWaveform)> = v_waves
        .into_iter()
        .filter_map(|(lbl, wf)| {
            base_nl
                .elements
                .iter()
                .position(|e| e.kind == ElementKind::VSource && e.label.eq_ignore_ascii_case(&lbl))
                .map(|idx| (idx, wf))
        })
        .collect();

    // DC operating point initialization: capacitors open (1e12 Ohm), inductors short (1e-6 Ohm).
    let mut dc_nl = base_nl.clone();
    for &(n1, n2, _) in &cap_nodes {
        let a = dc_nl.node_names[n1].clone();
        let b = dc_nl.node_names[n2].clone();
        dc_nl.add_resistor(&a, &b, 1e12, "R_cinit");
    }
    for &(n1, n2, _) in &ind_nodes {
        let a = dc_nl.node_names[n1].clone();
        let b = dc_nl.node_names[n2].clone();
        dc_nl.add_resistor(&a, &b, 1e-6, "R_linit");
    }
    let init_opts = SolveOptions {
        tolerance: 1e-10,
        ..SolveOptions::default()
    };
    let init_sol = crate::solver::solve_dc(&dc_nl, &init_opts, crate::admission())
        .map_err(|e| format!("TRAN DC init failed: {e}"))?;
    if !init_sol.converged {
        return Err(format!(
            "TRAN DC init did not converge (residual={:.3e})",
            init_sol.residual_norm
        ));
    }

    let mut state = ReactiveState {
        cap_v: cap_nodes
            .iter()
            .map(|&(n1, n2, _)| init_sol.node_voltages[n1] - init_sol.node_voltages[n2])
            .collect(),
        cap_i: vec![0.0; cap_nodes.len()],
        ind_v: vec![0.0; ind_nodes.len()],
        ind_i: ind_nodes
            .iter()
            .map(|&(n1, n2, _)| (init_sol.node_voltages[n1] - init_sol.node_voltages[n2]) / 1e-6)
            .collect(),
        prev_x: pack_x(&init_sol),
    };

    let mut times_s = Vec::with_capacity(n_steps + 1);
    times_s.push(0.0);
    let mut node_waveforms: std::collections::BTreeMap<String, Vec<f64>> =
        std::collections::BTreeMap::new();
    for (name, idx) in &probe_indices {
        let mut buf = Vec::with_capacity(n_steps + 1);
        buf.push(init_sol.node_voltages[*idx]);
        node_waveforms.insert(name.clone(), buf);
    }

    let step_opts = SolveOptions {
        max_newton_steps: 50,
        max_step: 1.0,
        tolerance: 1e-10,
        source_stepping: true,
        gmin: 1e-12,
        condition: None,
    };
    let mut substep_splits = 0usize;
    let mut be_fallbacks = 0usize;
    let mut max_residual_norm = init_sol.residual_norm;

    // Build deduplicated SPICE breakpoint table for all PULSE/PWL sources.
    let mut breakpoints: Vec<f64> = Vec::new();
    for (_, wf) in &v_indices {
        wf.collect_breakpoints(t_stop_s, &mut breakpoints);
    }
    breakpoints.sort_by(|a, b| a.total_cmp(b));
    let bp_eps = (t_stop_s * 1e-12).max(1e-15);
    let mut dedup_bp: Vec<f64> = Vec::with_capacity(breakpoints.len());
    for t_bp in breakpoints {
        if dedup_bp.last().is_none_or(|&prev| (t_bp - prev) > bp_eps) {
            dedup_bp.push(t_bp);
        }
    }
    let mut bp_cursor = 0usize;

    for step in 1..=n_steps {
        let mut t_cur = ((step - 1) as f64) * dt;
        let t_target = (step as f64) * dt;

        // Land exactly on every PULSE/PWL breakpoint inside (t_cur, t_target).
        while bp_cursor < dedup_bp.len() && dedup_bp[bp_cursor] <= t_cur + bp_eps {
            bp_cursor += 1;
        }
        while bp_cursor < dedup_bp.len() && dedup_bp[bp_cursor] < t_target - bp_eps {
            let t_bp = dedup_bp[bp_cursor];
            let sol_bp = advance_trbdf2_step(
                &base_nl,
                &v_indices,
                &cap_nodes,
                &ind_nodes,
                t_cur,
                t_bp - t_cur,
                &mut state,
                &step_opts,
                0,
                &mut substep_splits,
                &mut be_fallbacks,
            )
            .map_err(|e| format!("TRAN breakpoint (t={t_bp:.3e}s) failed: {e}"))?;
            max_residual_norm = max_residual_norm.max(sol_bp.residual_norm);
            t_cur = t_bp;
            bp_cursor += 1;
        }

        let sol = advance_trbdf2_step(
            &base_nl,
            &v_indices,
            &cap_nodes,
            &ind_nodes,
            t_cur,
            t_target - t_cur,
            &mut state,
            &step_opts,
            0,
            &mut substep_splits,
            &mut be_fallbacks,
        )
        .map_err(|e| format!("TRAN step {step} (t={t_target:.3e}s) failed: {e}"))?;

        max_residual_norm = max_residual_norm.max(sol.residual_norm);
        times_s.push(t_target);
        for (name, idx) in &probe_indices {
            if let Some(buf) = node_waveforms.get_mut(name) {
                buf.push(sol.node_voltages[*idx]);
            }
        }
    }

    Ok(MultiNodeTranReport {
        method: "TR-BDF2".to_string(),
        t_stop_s,
        dt_s: dt,
        times_s,
        node_waveforms,
        substep_splits,
        be_fallbacks,
        max_residual_norm,
    })
}

/// Run full-resolution multi-node L-stable TR-BDF2 `.TRAN` simulation on an
/// arbitrary SPICE `.cir` deck (up to 20,000 uniform output steps, un-strided).
pub fn run_spice_tran_exact(
    spice_source: &str,
    probe_nodes: &[&str],
    t_stop_s: f64,
    dt_s: f64,
) -> Result<MultiNodeTranReport, String> {
    run_spice_tran_core(spice_source, probe_nodes, t_stop_s, dt_s, 20_000)
}

/// Run nonlinear L-stable TR-BDF2 time-domain `.TRAN` simulation on an arbitrary SPICE `.cir` deck.
pub fn run_spice_tran(
    spice_source: &str,
    probe_node: &str,
    t_stop_s: f64,
    dt_s: f64,
) -> Result<TranReport, String> {
    let full = run_spice_tran_core(spice_source, &[probe_node], t_stop_s, dt_s, 2_000)?;
    let vals = full
        .node_waveforms
        .get(probe_node)
        .ok_or_else(|| format!("missing probe waveform for '{probe_node}'"))?;

    let mut v_min = f64::INFINITY;
    let mut v_max = f64::NEG_INFINITY;
    let mut raw_pts = Vec::with_capacity(full.times_s.len());
    for (&t_s, &probe_v) in full.times_s.iter().zip(vals.iter()) {
        v_min = v_min.min(probe_v);
        v_max = v_max.max(probe_v);
        raw_pts.push(TranPoint { t_s, probe_v });
    }

    let stride = (raw_pts.len() / 300).max(1);
    let mut points: Vec<TranPoint> = raw_pts.iter().step_by(stride).cloned().collect();
    if let Some(last) = raw_pts.last() {
        if points.last().map(|p| p.t_s) != Some(last.t_s) {
            points.push(last.clone());
        }
    }

    Ok(TranReport {
        probe_node: probe_node.to_string(),
        t_stop_s,
        dt_s: full.dt_s,
        v_min,
        v_max,
        v_pp: (v_max - v_min).max(0.0),
        points,
    })
}

/// Wave 10B (#183): Configuration for Bank-Coughran LTE-controlled adaptive TR-BDF2 `.TRAN`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdaptiveTranOptions {
    pub t_stop_s: f64,
    pub h_init_s: f64,
    pub h_min_s: f64,
    pub h_max_s: f64,
    pub reltol: f64,
    pub v_abstol: f64,
    pub i_abstol: f64,
    pub max_accepted_steps: usize,
    pub use_batch_admission: bool,
}

impl AdaptiveTranOptions {
    pub fn standard(t_stop_s: f64, h_max_s: f64) -> Self {
        let h_max = h_max_s.max(t_stop_s * 1e-6);
        Self {
            t_stop_s,
            h_init_s: (h_max * 0.1).max(t_stop_s * 1e-5),
            h_min_s: (t_stop_s * 1e-9).max(1e-14),
            h_max_s: h_max,
            reltol: 1e-3,
            v_abstol: 1e-6,
            i_abstol: 1e-9,
            max_accepted_steps: 25_000,
            use_batch_admission: true,
        }
    }
}

/// Wave 10B (#183): Output of Bank-Coughran LTE-controlled adaptive TR-BDF2 `.TRAN`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdaptiveTranReport {
    pub method: String,
    pub t_stop_s: f64,
    pub accepted_steps: usize,
    pub lte_rejections: usize,
    pub newton_rejections: usize,
    pub breakpoints_hit: usize,
    pub h_min_used_s: f64,
    pub h_max_used_s: f64,
    pub max_lte_ratio: f64,
    pub max_residual_norm: f64,
    pub times_s: Vec<f64>,
    pub node_waveforms: std::collections::BTreeMap<String, Vec<f64>>,
}

/// Evaluate a single TR-BDF2 stage with an explicit `AdmissionController`.
#[allow(clippy::too_many_arguments)]
fn solve_tran_stage_with_admission(
    base_nl: &Netlist,
    v_indices: &[(usize, VWaveform)],
    t: f64,
    cap_stamps: &[(usize, usize, f64, f64)],
    ind_stamps: &[(usize, usize, f64, f64)],
    warm_x: &[f64],
    opts: &SolveOptions,
    adm: &ep_core::admission::AdmissionController,
) -> Result<crate::solver::SolveResult, String> {
    let mut step_nl = base_nl.clone();
    for (idx, wf) in v_indices {
        step_nl.elements[*idx].v = wf.eval(t);
    }
    for (ci, &(n1, n2, r_eq, i_eq)) in cap_stamps.iter().enumerate() {
        let a = step_nl.node_names[n1].clone();
        let b = step_nl.node_names[n2].clone();
        step_nl.add_resistor(&a, &b, r_eq.clamp(1e-9, 1e12), &format!("R_c{ci}"));
        step_nl.add_i_source(&a, &b, i_eq, &format!("I_c{ci}"));
    }
    for (li, &(n1, n2, r_eq, i_eq)) in ind_stamps.iter().enumerate() {
        let a = step_nl.node_names[n1].clone();
        let b = step_nl.node_names[n2].clone();
        step_nl.add_resistor(&a, &b, r_eq.clamp(1e-9, 1e12), &format!("R_l{li}"));
        step_nl.add_i_source(&b, &a, i_eq, &format!("I_l{li}"));
    }
    let sol = crate::solver::solve_dc_warm(&step_nl, opts, adm, Some(warm_x))
        .map_err(|e| format!("{e}"))?;
    if !sol.converged {
        return Err(format!(
            "non-converged (residual={:.3e})",
            sol.residual_norm
        ));
    }
    Ok(sol)
}

/// Wave 10B (#183): True adaptive TR-BDF2 `.TRAN` integrator with Bank-Coughran
/// (IEEE TCAD 1985) 3rd-order Local Truncation Error (LTE) step-size control,
/// exact `PULSE`/`PWL` breakpoint landing, and optional 4,096-node batch sparse LU.
pub fn run_spice_tran_adaptive(
    spice_source: &str,
    probe_nodes: &[&str],
    cfg: &AdaptiveTranOptions,
) -> Result<AdaptiveTranReport, String> {
    if !(cfg.t_stop_s > 0.0
        && cfg.h_init_s > 0.0
        && cfg.h_min_s > 0.0
        && cfg.h_max_s >= cfg.h_min_s)
    {
        return Err("Adaptive TRAN requires 0 < h_min <= h_max and t_stop > 0".into());
    }
    if probe_nodes.is_empty() {
        return Err("Adaptive TRAN requires at least one probe node".into());
    }

    let joined = crate::spice_io::join_continuation_lines(spice_source);
    let expanded_sub = expand_subcircuits(&joined).map_err(|e| e.to_string())?;
    let expanded = crate::industrial::resolve_spice_params(&expanded_sub, None)?;

    let mut caps: Vec<(String, String, f64)> = Vec::new();
    let mut inds: Vec<(String, String, f64)> = Vec::new();
    let mut v_waves: Vec<(String, VWaveform)> = Vec::new();
    let mut base_lines: Vec<String> = Vec::new();

    for raw in expanded.lines() {
        let t = raw.split(';').next().unwrap_or("").trim();
        if t.is_empty() || t.starts_with('*') || t.starts_with('.') {
            base_lines.push(raw.to_string());
            continue;
        }
        let toks: Vec<&str> = t.split_whitespace().collect();
        if toks.len() < 4 {
            base_lines.push(raw.to_string());
            continue;
        }
        let kind = toks[0].as_bytes()[0].to_ascii_uppercase() as char;
        match kind {
            'C' => {
                let c = parse_spice_value(toks[3]).map_err(|e| format!("{}: {e}", toks[0]))?;
                caps.push((toks[1].to_string(), toks[2].to_string(), c.max(1e-15)));
            }
            'L' => {
                let l = parse_spice_value(toks[3]).map_err(|e| format!("{}: {e}", toks[0]))?;
                inds.push((toks[1].to_string(), toks[2].to_string(), l.max(1e-12)));
            }
            'V' => {
                let wf = parse_v_source_waveform(t);
                let v0 = wf.eval(0.0);
                v_waves.push((toks[0].to_string(), wf));
                base_lines.push(format!("{} {} {} DC {}", toks[0], toks[1], toks[2], v0));
            }
            _ => base_lines.push(raw.to_string()),
        }
    }

    let base_src = base_lines.join("\n");
    let mut base_nl = parse_spice(&base_src).map_err(|e| e.to_string())?;
    for (a, b, _) in &caps {
        base_nl.ensure_node(a);
        base_nl.ensure_node(b);
    }
    for (a, b, _) in &inds {
        base_nl.ensure_node(a);
        base_nl.ensure_node(b);
    }

    let mut probe_indices: Vec<(String, usize)> = Vec::with_capacity(probe_nodes.len());
    for &p in probe_nodes {
        let idx = base_nl
            .node_names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(p))
            .ok_or_else(|| format!("TRAN probe node '{p}' not found in circuit"))?;
        probe_indices.push((p.to_string(), idx));
    }

    let v_indices: Vec<(usize, VWaveform)> = v_waves
        .into_iter()
        .filter_map(|(lbl, wf)| {
            base_nl
                .elements
                .iter()
                .position(|e| e.kind == ElementKind::VSource && e.label.eq_ignore_ascii_case(&lbl))
                .map(|idx| (idx, wf))
        })
        .collect();

    let cap_nodes: Vec<(usize, usize, f64)> = caps
        .iter()
        .map(|(a, b, c)| (base_nl.ensure_node(a), base_nl.ensure_node(b), *c))
        .collect();
    let ind_nodes: Vec<(usize, usize, f64)> = inds
        .iter()
        .map(|(a, b, l)| (base_nl.ensure_node(a), base_nl.ensure_node(b), *l))
        .collect();

    let adm = if cfg.use_batch_admission {
        ep_core::admission::AdmissionController::batch_spice()
    } else {
        ep_core::admission::AdmissionController::new()
    };

    // DC operating point at t = 0 (capacitors open, inductors 1 mOhm short).
    let mut dc_nl = base_nl.clone();
    for (idx, wf) in &v_indices {
        dc_nl.elements[*idx].v = wf.eval(0.0);
    }
    for (li, &(n1, n2, _)) in ind_nodes.iter().enumerate() {
        let a = dc_nl.node_names[n1].clone();
        let b = dc_nl.node_names[n2].clone();
        dc_nl.add_resistor(&a, &b, 1e-3, &format!("R_linit{li}"));
    }
    let init_opts = SolveOptions {
        max_newton_steps: 100,
        max_step: 1.0,
        tolerance: 1e-9,
        source_stepping: true,
        gmin: 1e-12,
        condition: None,
    };
    let dc_sol = crate::solver::solve_dc(&dc_nl, &init_opts, &adm)
        .map_err(|e| format!("Adaptive TRAN t=0 DC OP failed: {e}"))?;
    if !dc_sol.converged {
        return Err(format!(
            "Adaptive TRAN t=0 DC OP did not converge (residual={:.3e})",
            dc_sol.residual_norm
        ));
    }

    let mut cap_v: Vec<f64> = cap_nodes
        .iter()
        .map(|&(n1, n2, _)| dc_sol.node_voltages[n1] - dc_sol.node_voltages[n2])
        .collect();
    let mut cap_i: Vec<f64> = vec![0.0; cap_nodes.len()];
    let mut ind_v: Vec<f64> = vec![0.0; ind_nodes.len()];
    let mut ind_i: Vec<f64> = ind_nodes
        .iter()
        .map(|&(n1, n2, _)| (dc_sol.node_voltages[n1] - dc_sol.node_voltages[n2]) / 1e-3)
        .collect();
    let mut prev_x = pack_x(&dc_sol);

    // Collect and deduplicate slope-discontinuity breakpoints (PULSE / PWL) + t_stop.
    let mut breakpoints: Vec<f64> = Vec::new();
    for (_, wf) in &v_indices {
        wf.collect_breakpoints(cfg.t_stop_s, &mut breakpoints);
    }
    breakpoints.push(cfg.t_stop_s);
    breakpoints.sort_by(|a, b| a.total_cmp(b));
    breakpoints.dedup_by(|a, b| (*a - *b).abs() <= cfg.h_min_s * 0.5);

    let step_opts = SolveOptions {
        max_newton_steps: 60,
        max_step: 1.0,
        tolerance: 1e-9,
        source_stepping: true,
        gmin: 1e-12,
        condition: None,
    };

    const GAMMA: f64 = 0.585_786_437_626_904_9;
    const A0: f64 = 3.414_213_562_373_095;
    const A1: f64 = 4.121_320_343_559_642;
    const A2: f64 = std::f64::consts::FRAC_1_SQRT_2;
    // Exact Bank-Coughran (1985) 3rd-order LTE coefficient for divided difference
    // D = (1/gamma)*y'_n - (1/(gamma*(1-gamma)))*y'_{n+gamma} + (1/(1-gamma))*y'_{n+1}:
    // 2 * (3*gamma^2 - 4*gamma + 2) / (12 * (2 - gamma)) = 0.080880229...
    const LTE_COEFF: f64 = 0.080_880_229_058_355;

    let mut times_s: Vec<f64> = vec![0.0];
    let mut node_waveforms: std::collections::BTreeMap<String, Vec<f64>> =
        std::collections::BTreeMap::new();
    for (name, idx) in &probe_indices {
        node_waveforms.insert(name.clone(), vec![dc_sol.node_voltages[*idx]]);
    }

    let mut t = 0.0_f64;
    let mut h = cfg.h_init_s.clamp(cfg.h_min_s, cfg.h_max_s);
    let mut bp_idx = 0usize;
    let mut accepted_steps = 0usize;
    let mut lte_rejections = 0usize;
    let mut newton_rejections = 0usize;
    let mut breakpoints_hit = 0usize;
    let mut h_min_used = f64::INFINITY;
    let mut h_max_used = 0.0_f64;
    let mut max_lte_ratio = 0.0_f64;
    let mut max_residual_norm = dc_sol.residual_norm;

    while t < cfg.t_stop_s - cfg.h_min_s * 0.25 {
        if accepted_steps >= cfg.max_accepted_steps {
            return Err(format!(
                "Adaptive TRAN exceeded max_accepted_steps ({}) at t={t:.6e}s",
                cfg.max_accepted_steps
            ));
        }

        while bp_idx < breakpoints.len() && breakpoints[bp_idx] <= t + cfg.h_min_s * 0.25 {
            bp_idx += 1;
        }
        let next_bp = breakpoints.get(bp_idx).copied().unwrap_or(cfg.t_stop_s);
        let dist_bp = (next_bp - t).max(cfg.h_min_s);
        let mut h_try = h.clamp(cfg.h_min_s, cfg.h_max_s);
        let mut landing_bp = false;
        if h_try >= dist_bp || h_try * 1.1 >= dist_bp {
            h_try = dist_bp;
            landing_bp = true;
        }

        let t_next = (t + h_try).min(cfg.t_stop_s);
        let h_eff = t_next - t;
        if h_eff <= 0.0 {
            break;
        }

        if cap_nodes.is_empty() && ind_nodes.is_empty() {
            let sol = solve_tran_stage_with_admission(
                &base_nl,
                &v_indices,
                t_next,
                &[],
                &[],
                &prev_x,
                &step_opts,
                &adm,
            )?;
            prev_x = pack_x(&sol);
            t = t_next;
            accepted_steps += 1;
            if landing_bp {
                breakpoints_hit += 1;
            }
            h_min_used = h_min_used.min(h_eff);
            h_max_used = h_max_used.max(h_eff);
            max_residual_norm = max_residual_norm.max(sol.residual_norm);
            times_s.push(t);
            for (name, idx) in &probe_indices {
                node_waveforms
                    .get_mut(name)
                    .unwrap()
                    .push(sol.node_voltages[*idx]);
            }
            continue;
        }

        let h1 = GAMMA * h_eff;
        let t_gamma = t + h1;

        let cap_s1: Vec<(usize, usize, f64, f64)> = cap_nodes
            .iter()
            .enumerate()
            .map(|(ci, &(n1, n2, c))| {
                let g_eq = (2.0 * c) / h1;
                (n1, n2, 1.0 / g_eq, g_eq * cap_v[ci] + cap_i[ci])
            })
            .collect();
        let ind_s1: Vec<(usize, usize, f64, f64)> = ind_nodes
            .iter()
            .enumerate()
            .map(|(li, &(n1, n2, l))| {
                let g_eq = h1 / (2.0 * l);
                (n1, n2, 1.0 / g_eq, ind_i[li] + g_eq * ind_v[li])
            })
            .collect();

        let s1 = solve_tran_stage_with_admission(
            &base_nl, &v_indices, t_gamma, &cap_s1, &ind_s1, &prev_x, &step_opts, &adm,
        );

        let stage_pair = s1.and_then(|sol1| {
            let cap_v_g: Vec<f64> = cap_nodes
                .iter()
                .map(|&(n1, n2, _)| sol1.node_voltages[n1] - sol1.node_voltages[n2])
                .collect();
            let cap_i_g: Vec<f64> = cap_nodes
                .iter()
                .enumerate()
                .map(|(ci, &(_, _, c))| (2.0 * c / h1) * (cap_v_g[ci] - cap_v[ci]) - cap_i[ci])
                .collect();
            let ind_v_g: Vec<f64> = ind_nodes
                .iter()
                .map(|&(n1, n2, _)| sol1.node_voltages[n1] - sol1.node_voltages[n2])
                .collect();
            let ind_i_g: Vec<f64> = ind_nodes
                .iter()
                .enumerate()
                .map(|(li, &(_, _, l))| ind_i[li] + (h1 / (2.0 * l)) * (ind_v_g[li] + ind_v[li]))
                .collect();
            let warm1 = pack_x(&sol1);

            let cap_s2: Vec<(usize, usize, f64, f64)> = cap_nodes
                .iter()
                .enumerate()
                .map(|(ci, &(n1, n2, c))| {
                    let g_eq = (c * A0) / h_eff;
                    let i_eq = (c / h_eff) * (A1 * cap_v_g[ci] - A2 * cap_v[ci]);
                    (n1, n2, 1.0 / g_eq, i_eq)
                })
                .collect();
            let ind_s2: Vec<(usize, usize, f64, f64)> = ind_nodes
                .iter()
                .enumerate()
                .map(|(li, &(n1, n2, l))| {
                    let g_eq = h_eff / (l * A0);
                    let i_eq = (A1 * ind_i_g[li] - A2 * ind_i[li]) / A0;
                    (n1, n2, 1.0 / g_eq, i_eq)
                })
                .collect();

            let sol2 = solve_tran_stage_with_admission(
                &base_nl, &v_indices, t_next, &cap_s2, &ind_s2, &warm1, &step_opts, &adm,
            )?;
            Ok((sol2, cap_v_g, cap_i_g, ind_v_g, ind_i_g))
        });

        match stage_pair {
            Ok((sol2, cap_v_g, cap_i_g, ind_v_g, ind_i_g)) => {
                let mut new_cap_v = Vec::with_capacity(cap_nodes.len());
                let mut new_cap_i = Vec::with_capacity(cap_nodes.len());
                let mut lte_ratio = 0.0_f64;

                for (ci, &(n1, n2, c)) in cap_nodes.iter().enumerate() {
                    let vn1 = sol2.node_voltages[n1] - sol2.node_voltages[n2];
                    let in1 = (c / h_eff) * (A0 * vn1 - A1 * cap_v_g[ci] + A2 * cap_v[ci]);
                    let dv_n = cap_i[ci] / c;
                    let dv_g = cap_i_g[ci] / c;
                    let dv_1 = in1 / c;
                    let div_diff = (1.0 / GAMMA) * dv_n - (1.0 / (GAMMA * (1.0 - GAMMA))) * dv_g
                        + (1.0 / (1.0 - GAMMA)) * dv_1;
                    let lte_v = (LTE_COEFF * h_eff * div_diff).abs();
                    let tol_v = cfg.v_abstol + cfg.reltol * cap_v[ci].abs().max(vn1.abs());
                    lte_ratio = lte_ratio.max(lte_v / tol_v);
                    new_cap_v.push(vn1);
                    new_cap_i.push(in1);
                }

                let mut new_ind_v = Vec::with_capacity(ind_nodes.len());
                let mut new_ind_i = Vec::with_capacity(ind_nodes.len());
                for (li, &(n1, n2, l)) in ind_nodes.iter().enumerate() {
                    let vn1 = sol2.node_voltages[n1] - sol2.node_voltages[n2];
                    let in1 = (h_eff / (l * A0)) * vn1 + (A1 * ind_i_g[li] - A2 * ind_i[li]) / A0;
                    let di_n = ind_v[li] / l;
                    let di_g = ind_v_g[li] / l;
                    let di_1 = vn1 / l;
                    let div_diff = (1.0 / GAMMA) * di_n - (1.0 / (GAMMA * (1.0 - GAMMA))) * di_g
                        + (1.0 / (1.0 - GAMMA)) * di_1;
                    let lte_i = (LTE_COEFF * h_eff * div_diff).abs();
                    let tol_i = cfg.i_abstol + cfg.reltol * ind_i[li].abs().max(in1.abs());
                    lte_ratio = lte_ratio.max(lte_i / tol_i);
                    new_ind_v.push(vn1);
                    new_ind_i.push(in1);
                }

                if lte_ratio > 1.0 && h_eff > cfg.h_min_s * 1.5 {
                    lte_rejections += 1;
                    let shrink = (0.85 * lte_ratio.powf(-1.0 / 3.0)).clamp(0.2, 0.7);
                    h = (h_eff * shrink).max(cfg.h_min_s);
                    continue;
                }

                // Accept step.
                cap_v = new_cap_v;
                cap_i = new_cap_i;
                ind_v = new_ind_v;
                ind_i = new_ind_i;
                prev_x = pack_x(&sol2);
                t = t_next;
                accepted_steps += 1;
                if landing_bp {
                    breakpoints_hit += 1;
                }
                h_min_used = h_min_used.min(h_eff);
                h_max_used = h_max_used.max(h_eff);
                max_lte_ratio = max_lte_ratio.max(lte_ratio);
                max_residual_norm = max_residual_norm.max(sol2.residual_norm);
                times_s.push(t);
                for (name, idx) in &probe_indices {
                    node_waveforms
                        .get_mut(name)
                        .unwrap()
                        .push(sol2.node_voltages[*idx]);
                }

                // Compute next step size via 3rd-order LTE growth law.
                if landing_bp {
                    // Gently restart after a slope discontinuity without blowing up LTE.
                    h = (h.min(cfg.h_max_s * 0.25)).max(cfg.h_min_s);
                } else {
                    let growth = if lte_ratio <= 1e-12 {
                        2.0
                    } else {
                        (0.9 * lte_ratio.powf(-1.0 / 3.0)).clamp(0.5, 2.0)
                    };
                    h = (h_eff * growth).clamp(cfg.h_min_s, cfg.h_max_s);
                }
            }
            Err(err) => {
                if h_eff <= cfg.h_min_s * 1.5 {
                    return Err(format!(
                        "Adaptive TRAN failed at minimum step h={h_eff:.3e}s (t={t:.6e}s): {err}"
                    ));
                }
                newton_rejections += 1;
                h = (h_eff * 0.25).max(cfg.h_min_s);
            }
        }
    }

    Ok(AdaptiveTranReport {
        method: "TR-BDF2-LTE-Adaptive (Bank-Coughran 1985)".into(),
        t_stop_s: cfg.t_stop_s,
        accepted_steps,
        lte_rejections,
        newton_rejections,
        breakpoints_hit,
        h_min_used_s: if h_min_used.is_finite() {
            h_min_used
        } else {
            0.0
        },
        h_max_used_s: h_max_used,
        max_lte_ratio,
        max_residual_norm,
        times_s,
        node_waveforms,
    })
}
