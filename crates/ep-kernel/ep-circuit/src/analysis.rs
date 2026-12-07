//! v9.0 Track 3 — SPICE DC Sweep & Small-Signal Complex-MNA AC Bode Analysis.
//! Zero external runtime dependencies, wasm32-compatible.

use crate::netlist::ElementKind;
use crate::spice_io::{parse_spice, parse_spice_value};
use crate::{solve, Netlist};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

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
        Self::new(self.re * o.re - self.im * o.im, self.re * o.im + self.im * o.re)
    }
    fn div(self, o: Self) -> Self {
        let d = o.re * o.re + o.im * o.im;
        if d < 1e-30 {
            Self::new(0.0, 0.0)
        } else {
            Self::new((self.re * o.re + self.im * o.im) / d, (self.im * o.re - self.re * o.im) / d)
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
            return Err("singular AC MNA matrix (floating node or shorted loop)".into());
        }
        if piv != col {
            a.swap(col, piv);
            b.swap(col, piv);
        }
        let diag = a[col][col];
        for row in (col + 1)..n {
            let f = a[row][col].div(diag);
            if f.norm() == 0.0 {
                continue;
            }
            for k in col..n {
                a[row][k] = a[row][k].sub(f.mul(a[col][k]));
            }
            b[row] = b[row].sub(f.mul(b[col]));
        }
    }
    let mut x = vec![C64::default(); n];
    for row in (0..n).rev() {
        let mut s = b[row];
        for k in (row + 1)..n {
            s = s.sub(a[row][k].mul(x[k]));
        }
        x[row] = s.div(a[row][row]);
    }
    Ok(x)
}

#[derive(Debug, Clone)]
enum AcCard {
    R(usize, usize, f64),
    C(usize, usize, f64),
    L(usize, usize, f64),
    V(String, usize, usize, f64),
    E(usize, usize, usize, usize, f64),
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

/// Complex-MNA small-signal AC Bode analysis over a SPICE `.cir` netlist (`R`, `C`, `L`, `V`, `E`).
pub fn run_spice_ac_bode(
    spice_source: &str,
    input_source: &str,
    output_node: &str,
    f_start_hz: f64,
    f_stop_hz: f64,
    num_points: usize,
) -> Result<AcBodeReport, String> {
    if !f_start_hz.is_finite() || !f_stop_hz.is_finite() || f_start_hz <= 0.0 || f_stop_hz <= f_start_hz {
        return Err("fStartHz must be > 0 and < fStopHz".into());
    }
    let n_pts = num_points.clamp(8, 200);

    let mut node_names: Vec<String> = vec!["0".into()];
    let mut node_map: HashMap<String, usize> = HashMap::new();
    node_map.insert("0".into(), 0);
    node_map.insert("gnd".into(), 0);

    let mut intern = |tok: &str| -> usize {
        let low = tok.to_ascii_lowercase();
        if let Some(&idx) = node_map.get(&low) {
            return idx;
        }
        let idx = node_names.len();
        node_names.push(tok.to_string());
        node_map.insert(low, idx);
        idx
    };

    let mut cards: Vec<AcCard> = Vec::new();
    for raw_line in spice_source.lines() {
        let line = raw_line.split(';').next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with('*') || line.starts_with('.') {
            continue;
        }
        let toks: Vec<&str> = line.split_whitespace().collect();
        if toks.len() < 4 {
            continue;
        }
        let kind = toks[0].chars().next().unwrap_or(' ').to_ascii_uppercase();
        match kind {
            'R' => {
                let n1 = intern(toks[1]);
                let n2 = intern(toks[2]);
                let val = parse_spice_value(toks[3])?;
                cards.push(AcCard::R(n1, n2, val.max(1e-6)));
            }
            'C' => {
                let n1 = intern(toks[1]);
                let n2 = intern(toks[2]);
                let val = parse_spice_value(toks[3])?;
                cards.push(AcCard::C(n1, n2, val.max(0.0)));
            }
            'L' => {
                let n1 = intern(toks[1]);
                let n2 = intern(toks[2]);
                let val = parse_spice_value(toks[3])?;
                cards.push(AcCard::L(n1, n2, val.max(1e-12)));
            }
            'V' => {
                let n1 = intern(toks[1]);
                let n2 = intern(toks[2]);
                let ac_mag = if toks[0].eq_ignore_ascii_case(input_source) { 1.0 } else { 0.0 };
                cards.push(AcCard::V(toks[0].to_string(), n1, n2, ac_mag));
            }
            'E' if toks.len() >= 6 => {
                let op = intern(toks[1]);
                let om = intern(toks[2]);
                let ip = intern(toks[3]);
                let im = intern(toks[4]);
                let gain = parse_spice_value(toks[5])?;
                cards.push(AcCard::E(op, om, ip, im, gain));
            }
            _ => {}
        }
    }

    let out_idx = *node_map
        .get(&output_node.to_ascii_lowercase())
        .ok_or_else(|| format!("output node '{output_node}' not found in AC netlist"))?;
    if out_idx == 0 {
        return Err("output node cannot be ground (0)".into());
    }

    let n_non_gnd = node_names.len() - 1;
    let n_extra = cards
        .iter()
        .filter(|c| matches!(c, AcCard::V(..) | AcCard::E(..) | AcCard::L(..)))
        .count();
    let dim = n_non_gnd + n_extra;
    if dim == 0 || dim > 96 {
        return Err(format!("AC matrix dimension {dim} out of bounds [1, 96]"));
    }

    let log_start = f_start_hz.log10();
    let log_stop = f_stop_hz.log10();
    let mut points = Vec::with_capacity(n_pts);

    for k in 0..n_pts {
        let frac = (k as f64) / ((n_pts - 1) as f64);
        let freq_hz = 10f64.powf(log_start + frac * (log_stop - log_start));
        let omega = 2.0 * std::f64::consts::PI * freq_hz;

        let mut a = vec![vec![C64::default(); dim]; dim];
        let mut b = vec![C64::default(); dim];
        // Tiny gmin for numerical conditioning
        for i in 0..n_non_gnd {
            a[i][i] = a[i][i].add(C64::new(1e-12, 0.0));
        }

        let mut aux_row = n_non_gnd;
        let stamp_y = |a: &mut Vec<Vec<C64>>, n1: usize, n2: usize, y: C64| {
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
        };

        for card in &cards {
            match *card {
                AcCard::R(n1, n2, r) => stamp_y(&mut a, n1, n2, C64::new(1.0 / r, 0.0)),
                AcCard::C(n1, n2, c) => stamp_y(&mut a, n1, n2, C64::new(0.0, omega * c)),
                AcCard::L(n1, n2, l) => {
                    let r = aux_row;
                    aux_row += 1;
                    if n1 > 0 {
                        a[n1 - 1][r] = a[n1 - 1][r].add(C64::new(1.0, 0.0));
                        a[r][n1 - 1] = a[r][n1 - 1].add(C64::new(1.0, 0.0));
                    }
                    if n2 > 0 {
                        a[n2 - 1][r] = a[n2 - 1][r].sub(C64::new(1.0, 0.0));
                        a[r][n2 - 1] = a[r][n2 - 1].sub(C64::new(1.0, 0.0));
                    }
                    a[r][r] = a[r][r].sub(C64::new(0.0, omega * l));
                }
                AcCard::V(_, n1, n2, ac_mag) => {
                    let r = aux_row;
                    aux_row += 1;
                    if n1 > 0 {
                        a[n1 - 1][r] = a[n1 - 1][r].add(C64::new(1.0, 0.0));
                        a[r][n1 - 1] = a[r][n1 - 1].add(C64::new(1.0, 0.0));
                    }
                    if n2 > 0 {
                        a[n2 - 1][r] = a[n2 - 1][r].sub(C64::new(1.0, 0.0));
                        a[r][n2 - 1] = a[r][n2 - 1].sub(C64::new(1.0, 0.0));
                    }
                    b[r] = C64::new(ac_mag, 0.0);
                }
                AcCard::E(op, om, ip, im, gain) => {
                    let r = aux_row;
                    aux_row += 1;
                    if op > 0 {
                        a[op - 1][r] = a[op - 1][r].add(C64::new(1.0, 0.0));
                        a[r][op - 1] = a[r][op - 1].add(C64::new(1.0, 0.0));
                    }
                    if om > 0 {
                        a[om - 1][r] = a[om - 1][r].sub(C64::new(1.0, 0.0));
                        a[r][om - 1] = a[r][om - 1].sub(C64::new(1.0, 0.0));
                    }
                    if ip > 0 {
                        a[r][ip - 1] = a[r][ip - 1].sub(C64::new(gain, 0.0));
                    }
                    if im > 0 {
                        a[r][im - 1] = a[r][im - 1].add(C64::new(gain, 0.0));
                    }
                }
            }
        }

        let sol = solve_complex_linear(a, b)?;
        let v_out = sol[out_idx - 1];
        let mag = v_out.norm().max(1e-12);
        let mag_db = 20.0 * mag.log10();
        let phase_deg = v_out.arg_deg();
        points.push(AcBodePoint {
            freq_hz,
            mag_db,
            phase_deg,
        });
    }

    let dc_gain_db = points.first().map(|p| p.mag_db).unwrap_or(0.0);
    let target_db = dc_gain_db - 3.0103;
    let mut f3db_hz = None;
    for w in points.windows(2) {
        if w[0].mag_db >= target_db && w[1].mag_db <= target_db {
            let denom = (w[0].mag_db - w[1].mag_db).max(1e-9);
            let t = (w[0].mag_db - target_db) / denom;
            let log_f = w[0].freq_hz.log10() + t * (w[1].freq_hz.log10() - w[0].freq_hz.log10());
            f3db_hz = Some(10f64.powf(log_f));
            break;
        }
    }

    Ok(AcBodeReport {
        output_node: node_names[out_idx].clone(),
        dc_gain_db,
        f3db_hz,
        points,
    })
}

/// Convenience wrapper: parse SPICE source and run DC operating point.
pub fn run_spice_op(spice_source: &str) -> Result<(BTreeMap<String, f64>, Netlist), String> {
    let nl = parse_spice(spice_source).map_err(|e| format!("Line {}: {}", e.line, e.message))?;
    let res = solve(&nl).map_err(|e| format!("{e}"))?;
    let mut map = BTreeMap::new();
    for (i, name) in nl.node_names.iter().enumerate() {
        map.insert(name.clone(), res.node_voltages[i]);
    }
    Ok((map, nl))
}