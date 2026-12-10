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
}

impl VWaveform {
    fn eval(&self, t: f64) -> f64 {
        match *self {
            VWaveform::Dc(v) => v,
            VWaveform::Sin { vo, va, freq, td } => {
                if t <= td {
                    vo
                } else {
                    vo + va * (2.0 * PI * freq * (t - td)).sin()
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
                if t < td {
                    return v1;
                }
                let dt = if per > 0.0 { (t - td) % per } else { t - td };
                let tr = tr.max(1e-12);
                let tf = tf.max(1e-12);
                if dt < tr {
                    v1 + (v2 - v1) * (dt / tr)
                } else if dt < tr + pw {
                    v2
                } else if dt < tr + pw + tf {
                    v2 + (v1 - v2) * ((dt - tr - pw) / tf)
                } else {
                    v1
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

/// Run nonlinear Backward-Euler time-domain `.TRAN` simulation on an arbitrary SPICE `.cir` deck.
pub fn run_spice_tran(
    spice_source: &str,
    probe_node: &str,
    t_stop_s: f64,
    dt_s: f64,
) -> Result<TranReport, String> {
    if !(t_stop_s > 0.0 && dt_s > 0.0 && dt_s <= t_stop_s) {
        return Err("TRAN requires 0 < dtS <= tStopS".into());
    }
    let n_steps = ((t_stop_s / dt_s).round() as usize).clamp(2, 2000);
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

    let probe_idx = base_nl
        .node_names
        .iter()
        .position(|n| n.eq_ignore_ascii_case(probe_node))
        .ok_or_else(|| format!("TRAN probe node '{probe_node}' not found in SPICE netlist"))?;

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

    let mut dc_nl = base_nl.clone();
    for &(n1, n2, _) in &cap_nodes {
        let a = dc_nl.node_names[n1].clone();
        let b = dc_nl.node_names[n2].clone();
        dc_nl.add_resistor(&a, &b, 1e10, "R_cinit");
    }
    for &(n1, n2, _) in &ind_nodes {
        let a = dc_nl.node_names[n1].clone();
        let b = dc_nl.node_names[n2].clone();
        dc_nl.add_resistor(&a, &b, 1e-3, "R_linit");
    }
    let init_sol = solve(&dc_nl).map_err(|e| format!("TRAN DC init failed: {e}"))?;

    let mut cap_v: Vec<f64> = cap_nodes
        .iter()
        .map(|&(n1, n2, _)| init_sol.node_voltages[n1] - init_sol.node_voltages[n2])
        .collect();
    let mut ind_i: Vec<f64> = ind_nodes
        .iter()
        .map(|&(n1, n2, _)| (init_sol.node_voltages[n1] - init_sol.node_voltages[n2]) / 1e-3)
        .collect();

    let mut raw_pts = Vec::with_capacity(n_steps + 1);
    raw_pts.push(TranPoint {
        t_s: 0.0,
        probe_v: init_sol.node_voltages[probe_idx],
    });

    for step in 1..=n_steps {
        let t = (step as f64) * dt;
        let mut step_nl = base_nl.clone();
        for (idx, wf) in &v_indices {
            step_nl.elements[*idx].v = wf.eval(t);
        }
        for (ci, &(n1, n2, c)) in cap_nodes.iter().enumerate() {
            let a = step_nl.node_names[n1].clone();
            let b = step_nl.node_names[n2].clone();
            let r_eq = (dt / c).max(1e-6);
            let i_eq = cap_v[ci] / r_eq;
            step_nl.add_resistor(&a, &b, r_eq, &format!("R_c{ci}"));
            step_nl.add_i_source(&a, &b, i_eq, &format!("I_c{ci}"));
        }
        for (li, &(n1, n2, l)) in ind_nodes.iter().enumerate() {
            let a = step_nl.node_names[n1].clone();
            let b = step_nl.node_names[n2].clone();
            let r_eq = (l / dt).max(1e-6);
            step_nl.add_resistor(&a, &b, r_eq, &format!("R_l{li}"));
            step_nl.add_i_source(&b, &a, ind_i[li], &format!("I_l{li}"));
        }

        let sol =
            solve(&step_nl).map_err(|e| format!("TRAN step {step} (t={t:.3e}s) failed: {e}"))?;
        for (ci, &(n1, n2, _)) in cap_nodes.iter().enumerate() {
            cap_v[ci] = sol.node_voltages[n1] - sol.node_voltages[n2];
        }
        for (li, &(n1, n2, l)) in ind_nodes.iter().enumerate() {
            let vl = sol.node_voltages[n1] - sol.node_voltages[n2];
            ind_i[li] += (dt / l) * vl;
        }
        raw_pts.push(TranPoint {
            t_s: t,
            probe_v: sol.node_voltages[probe_idx],
        });
    }

    let mut v_min = f64::INFINITY;
    let mut v_max = f64::NEG_INFINITY;
    for p in &raw_pts {
        v_min = v_min.min(p.probe_v);
        v_max = v_max.max(p.probe_v);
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
        dt_s: dt,
        v_min,
        v_max,
        v_pp: (v_max - v_min).max(0.0),
        points,
    })
}
