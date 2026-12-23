//! v8.0 Phase 3 — SKY130A Parasitic RC Extraction (RCX) & Post-Layout SPICE Emitter.
//! Computes per-net physical sheet resistance, via resistance, area + fringing capacitance,
//! MOSFET gate oxide capacitance (Cox * W * L), and distributed Elmore delay.

use crate::layout::Sky130Layer;
use crate::lvs::{ExtractedNetlist, MosChannelType};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// SKY130A nominal gate oxide capacitance per unit area (fF/um^2) for tox ~= 4.15 nm.
pub const SKY130_COX_FF_PER_UM2: f64 = 8.32;

/// Layer parasitic parameters `(r_sheet_ohm_sq, c_area_af_per_um2, c_fringe_af_per_um)`.
fn layer_rc_params(layer: Sky130Layer) -> (f64, f64, f64) {
    match layer {
        Sky130Layer::Diff => (8.0, 950.0, 280.0),
        Sky130Layer::Poly => (48.2, 106.0, 55.0),
        Sky130Layer::Li1 => (12.8, 37.0, 41.0),
        Sky130Layer::Met1 => (0.125, 26.0, 40.5),
        Sky130Layer::Met2 => (0.125, 17.5, 38.0),
        Sky130Layer::Met3 => (0.047, 12.2, 35.5),
        Sky130Layer::Met4 => (0.047, 9.8, 34.0),
        Sky130Layer::Met5 => (0.029, 7.0, 32.0),
        _ => (0.0, 0.0, 0.0),
    }
}

/// SKY130A single-cut contact/via nominal resistance (Ohm).
const R_LICON_OHM: f64 = 152.0;
const R_MCON_OHM: f64 = 9.3;
const R_VIA1_OHM: f64 = 4.5;
const R_VIA2_OHM: f64 = 3.41;
const R_VIA3_OHM: f64 = 3.41;
const R_VIA4_OHM: f64 = 0.38;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetParasitics {
    pub net: String,
    pub resistance_ohm: f64,
    pub wire_cap_ff: f64,
    pub gate_cap_ff: f64,
    #[serde(default)]
    pub coupling_cap_ff: f64,
    pub total_cap_ff: f64,
    /// Distributed RC Elmore delay `0.5 * R_net * C_total` in picoseconds.
    pub elmore_delay_ps: f64,
    pub licon_cuts: usize,
    pub mcon_cuts: usize,
    pub via1_cuts: usize,
    pub via2_cuts: usize,
    pub via3_cuts: usize,
    #[serde(default)]
    pub via4_cuts: usize,
}

/// Inter-net parasitic coupling capacitor (lateral same-layer sidewall or broadside adjacent-layer overlap).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CouplingCap {
    pub net_a: String,
    pub net_b: String,
    pub layer_pair: String,
    pub cap_ff: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RcxReport {
    pub cell_name: String,
    pub nets: BTreeMap<String, NetParasitics>,
    #[serde(default)]
    pub coupling_caps: Vec<CouplingCap>,
    #[serde(default)]
    pub total_coupling_cap_ff: f64,
    pub total_capacitance_ff: f64,
    pub worst_elmore_delay_ps: f64,
    pub worst_net: Option<String>,
}

/// SKY130A nominal metal thickness (um) and inter-layer dielectric thickness (um)
/// for lateral parallel-plate (`eps_ox * t / s`) and broadside overlap (`eps_ox * A / d`) coupling.
const EPS_SIO2_FF_PER_UM: f64 = 3.9 * 0.008_854_187_8; // ~0.03453 fF/um

fn metal_thickness_um(layer: Sky130Layer) -> Option<f64> {
    match layer {
        Sky130Layer::Li1 => Some(0.10),
        Sky130Layer::Met1 => Some(0.36),
        Sky130Layer::Met2 => Some(0.36),
        Sky130Layer::Met3 => Some(0.845),
        Sky130Layer::Met4 => Some(0.845),
        Sky130Layer::Met5 => Some(1.26),
        _ => None,
    }
}

fn adjacent_ild_um(a: Sky130Layer, b: Sky130Layer) -> Option<(f64, &'static str)> {
    match (a, b) {
        (Sky130Layer::Li1, Sky130Layer::Met1) | (Sky130Layer::Met1, Sky130Layer::Li1) => {
            Some((0.36, "LI1-MET1"))
        }
        (Sky130Layer::Met1, Sky130Layer::Met2) | (Sky130Layer::Met2, Sky130Layer::Met1) => {
            Some((0.27, "MET1-MET2"))
        }
        (Sky130Layer::Met2, Sky130Layer::Met3) | (Sky130Layer::Met3, Sky130Layer::Met2) => {
            Some((0.42, "MET2-MET3"))
        }
        (Sky130Layer::Met3, Sky130Layer::Met4) | (Sky130Layer::Met4, Sky130Layer::Met3) => {
            Some((0.45, "MET3-MET4"))
        }
        (Sky130Layer::Met4, Sky130Layer::Met5) | (Sky130Layer::Met5, Sky130Layer::Met4) => {
            Some((0.50, "MET4-MET5"))
        }
        _ => None,
    }
}

fn layer_tag(layer: Sky130Layer) -> &'static str {
    match layer {
        Sky130Layer::Li1 => "LI1-LI1",
        Sky130Layer::Met1 => "MET1-MET1",
        Sky130Layer::Met2 => "MET2-MET2",
        Sky130Layer::Met3 => "MET3-MET3",
        Sky130Layer::Met4 => "MET4-MET4",
        Sky130Layer::Met5 => "MET5-MET5",
        _ => "OTHER",
    }
}

/// Extract physical RC parasitics for every net in an `ExtractedNetlist`.
pub fn extract_rcx(extracted: &ExtractedNetlist) -> RcxReport {
    let mut nets = BTreeMap::new();

    // Pre-accumulate MOSFET gate oxide capacitance per net
    let mut gate_caps: BTreeMap<String, f64> = BTreeMap::new();
    for dev in &extracted.devices {
        let w_um = (dev.w_nm as f64) * 1e-3;
        let l_um = (dev.l_nm as f64) * 1e-3;
        let c_gate_ff = SKY130_COX_FF_PER_UM2 * w_um * l_um;
        *gate_caps.entry(dev.gate.clone()).or_insert(0.0) += c_gate_ff;
    }

    // Extract lateral (same-layer parallel run <= 2 um spacing) & broadside (adjacent-layer overlap)
    // inter-net parasitic coupling capacitances across metal layers.
    let mut flat_metal: Vec<(&str, Sky130Layer, crate::layout::RectNm)> = Vec::new();
    for (net_name, shapes) in &extracted.net_shapes {
        for &(layer, rect) in shapes {
            if metal_thickness_um(layer).is_some() {
                flat_metal.push((net_name.as_str(), layer, rect));
            }
        }
    }

    let mut coup_map: BTreeMap<(String, String, &'static str), f64> = BTreeMap::new();
    for i in 0..flat_metal.len() {
        let (na, la, ra) = flat_metal[i];
        for &(nb, lb, rb) in flat_metal.iter().skip(i + 1) {
            if na == nb {
                continue;
            }
            if la == lb {
                // Same-layer lateral sidewall coupling within 2,000 nm (2 um) search halo
                let x_ov = ra.x1.min(rb.x1) - ra.x0.max(rb.x0);
                let y_ov = ra.y1.min(rb.y1) - ra.y0.max(rb.y0);
                let dx_gap = if ra.x1 < rb.x0 {
                    rb.x0 - ra.x1
                } else if rb.x1 < ra.x0 {
                    ra.x0 - rb.x1
                } else {
                    0
                };
                let dy_gap = if ra.y1 < rb.y0 {
                    rb.y0 - ra.y1
                } else if rb.y1 < ra.y0 {
                    ra.y0 - rb.y1
                } else {
                    0
                };
                let (run_nm, gap_nm) = if x_ov > 0 && dy_gap > 0 && dy_gap <= 2_000 {
                    (x_ov, dy_gap)
                } else if y_ov > 0 && dx_gap > 0 && dx_gap <= 2_000 {
                    (y_ov, dx_gap)
                } else {
                    continue;
                };
                if let Some(t_um) = metal_thickness_um(la) {
                    let run_um = (run_nm as f64) * 1e-3;
                    let gap_um = (gap_nm as f64) * 1e-3;
                    // Parallel sidewall + lateral fringe correction (~1.35x)
                    let c_ff = 1.35 * EPS_SIO2_FF_PER_UM * (t_um * run_um / gap_um);
                    if c_ff > 1e-5 {
                        let (k1, k2) = if na < nb { (na, nb) } else { (nb, na) };
                        *coup_map
                            .entry((k1.to_string(), k2.to_string(), layer_tag(la)))
                            .or_insert(0.0) += c_ff;
                    }
                }
            } else if let Some((ild_um, pair_tag)) = adjacent_ild_um(la, lb) {
                if let Some(ov) = ra.intersection(rb) {
                    let area_um2 = (ov.area_nm2() as f64) * 1e-6;
                    let c_ff = EPS_SIO2_FF_PER_UM * (area_um2 / ild_um);
                    if c_ff > 1e-5 {
                        let (k1, k2) = if na < nb { (na, nb) } else { (nb, na) };
                        *coup_map
                            .entry((k1.to_string(), k2.to_string(), pair_tag))
                            .or_insert(0.0) += c_ff;
                    }
                }
            }
        }
    }

    let mut per_net_coup_ff: BTreeMap<String, f64> = BTreeMap::new();
    let mut coupling_caps = Vec::with_capacity(coup_map.len());
    let mut total_coupling_cap_ff = 0.0;
    for ((net_a, net_b, pair_tag), cap_ff) in coup_map {
        *per_net_coup_ff.entry(net_a.clone()).or_insert(0.0) += cap_ff;
        *per_net_coup_ff.entry(net_b.clone()).or_insert(0.0) += cap_ff;
        total_coupling_cap_ff += cap_ff;
        coupling_caps.push(CouplingCap {
            net_a,
            net_b,
            layer_pair: pair_tag.to_string(),
            cap_ff,
        });
    }

    let mut total_cap_ff = 0.0;
    let mut worst_delay_ps = 0.0;
    let mut worst_net = None;

    for (net_name, shapes) in &extracted.net_shapes {
        let mut r_ohm = 0.0;
        let mut c_wire_af = 0.0;

        for &(layer, rect) in shapes {
            let (r_sq, c_area, c_fringe) = layer_rc_params(layer);
            if r_sq <= 0.0 && c_area <= 0.0 {
                continue;
            }
            let w_um = (rect.width().min(rect.height()) as f64) * 1e-3;
            let l_um = (rect.width().max(rect.height()) as f64) * 1e-3;
            let area_um2 = (rect.area_nm2() as f64) * 1e-6;
            let perim_um = (rect.perimeter_nm() as f64) * 1e-3;

            if w_um > 1e-6 {
                r_ohm += r_sq * (l_um / w_um);
            }
            c_wire_af += c_area * area_um2 + c_fringe * perim_um;
        }

        let (licon, mcon, via1) = extracted
            .net_vias
            .get(net_name)
            .copied()
            .unwrap_or((0, 0, 0));
        let (via2, via3) = extracted
            .net_upper_vias
            .get(net_name)
            .copied()
            .unwrap_or((0, 0));
        // Parallel cuts reduce effective resistance; series transitions add
        if licon > 0 {
            r_ohm += R_LICON_OHM / (licon as f64);
        }
        if mcon > 0 {
            r_ohm += R_MCON_OHM / (mcon as f64);
        }
        if via1 > 0 {
            r_ohm += R_VIA1_OHM / (via1 as f64);
        }
        if via2 > 0 {
            r_ohm += R_VIA2_OHM / (via2 as f64);
        }
        if via3 > 0 {
            r_ohm += R_VIA3_OHM / (via3 as f64);
        }
        let via4 = extracted.net_top_via4.get(net_name).copied().unwrap_or(0);
        if via4 > 0 {
            r_ohm += R_VIA4_OHM / (via4 as f64);
        }

        let wire_cap_ff = c_wire_af * 1e-3; // 1 fF = 1000 aF
        let gate_cap_ff = gate_caps.get(net_name).copied().unwrap_or(0.0);
        let coupling_cap_ff = per_net_coup_ff.get(net_name).copied().unwrap_or(0.0);
        let total_net_cap_ff = wire_cap_ff + gate_cap_ff + coupling_cap_ff;
        // 1 Ohm * 1 fF = 1e-15 s = 1e-3 ps
        let elmore_ps = 0.5 * r_ohm * total_net_cap_ff * 1e-3;

        total_cap_ff += total_net_cap_ff;
        if elmore_ps >= worst_delay_ps && !matches!(net_name.as_str(), "VDD" | "VSS" | "GND") {
            worst_delay_ps = elmore_ps;
            worst_net = Some(net_name.clone());
        }

        nets.insert(
            net_name.clone(),
            NetParasitics {
                net: net_name.clone(),
                resistance_ohm: r_ohm,
                wire_cap_ff,
                gate_cap_ff,
                coupling_cap_ff,
                total_cap_ff: total_net_cap_ff,
                elmore_delay_ps: elmore_ps,
                licon_cuts: licon,
                mcon_cuts: mcon,
                via1_cuts: via1,
                via2_cuts: via2,
                via3_cuts: via3,
                via4_cuts: via4,
            },
        );
    }

    RcxReport {
        cell_name: extracted.cell_name.clone(),
        nets,
        coupling_caps,
        total_coupling_cap_ff,
        total_capacitance_ff: total_cap_ff,
        worst_elmore_delay_ps: worst_delay_ps,
        worst_net,
    }
}

/// Emit a SKY130A post-layout SPICE subcircuit including extracted lumped RC parasitics.
pub fn export_extracted_spice(
    extracted: &ExtractedNetlist,
    rcx: &RcxReport,
    ports: &[String],
) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "* Post-Layout Extracted SPICE Netlist (Electrophysics Lab ep-chip v8.0 Phase 3)"
    );
    let _ = writeln!(out, "* Cell: {}", extracted.cell_name);
    let _ = writeln!(
        out,
        "* Total Extracted Capacitance: {:.4} fF | Worst Signal Elmore Delay: {:.4} ps",
        rcx.total_capacitance_ff, rcx.worst_elmore_delay_ps
    );
    let _ = writeln!(out, ".subckt {} {}", extracted.cell_name, ports.join(" "));

    for dev in &extracted.devices {
        let (model, bulk) = match dev.channel {
            MosChannelType::Nmos => ("sky130_fd_pr__nfet_01v8", "VSS"),
            MosChannelType::Pmos => ("sky130_fd_pr__pfet_01v8", "VDD"),
        };
        let _ = writeln!(
            out,
            "{} {} {} {} {} {} W={:.3e} L={:.3e}",
            dev.name,
            dev.drn,
            dev.gate,
            dev.src,
            bulk,
            model,
            (dev.w_nm as f64) * 1e-9,
            (dev.l_nm as f64) * 1e-9
        );
    }

    let _ = writeln!(
        out,
        "* Extracted Parasitic R & C Elements (to VSS reference)"
    );
    for (idx, (net, p)) in rcx.nets.iter().enumerate() {
        if matches!(net.as_str(), "VSS" | "GND") {
            continue;
        }
        if p.total_cap_ff > 1e-6 {
            let _ = writeln!(out, "C_par_{idx} {net} VSS {:.4e}", p.total_cap_ff * 1e-15);
        }
        if p.resistance_ohm > 1e-3 && net != "VDD" {
            let _ = writeln!(
                out,
                "* R_par_{idx} ({net}) distributed resistance = {:.3} Ohm (Elmore = {:.4} ps)",
                p.resistance_ohm, p.elmore_delay_ps
            );
        }
    }

    if !rcx.coupling_caps.is_empty() {
        let _ = writeln!(out, "* Extracted Inter-Net Coupling Capacitors");
        for (cidx, cc) in rcx.coupling_caps.iter().enumerate() {
            let _ = writeln!(
                out,
                "C_coup_{cidx} {} {} {:.4e} * {}",
                cc.net_a,
                cc.net_b,
                cc.cap_ff * 1e-15,
                cc.layer_pair
            );
        }
    }

    let _ = writeln!(out, ".ends {}", extracted.cell_name);
    out
}

/// Pin connection descriptor for IEEE 1481 SPEF emission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpefPinConn {
    /// True if this is a top-level port (`*P`), false for an instance pin (`*I`).
    pub is_port: bool,
    /// Port name (for `*P`) or `<inst>:<pin>` (for `*I`).
    pub name: String,
    /// Direction: `'I'` or `'O'`.
    pub dir: char,
}

/// Wave 10C (#184): Emit an OpenSTA-compatible IEEE 1481-1998 SPEF parasitic file
/// directly from physical SKY130A RCX extraction.
///
/// Uses extracted interconnect `wire_cap_ff` (avoiding double-counting Liberty
/// gate capacitance) and extracted sheet + via resistance `resistance_ohm`.
pub fn export_extracted_spef(
    design_name: &str,
    ports: &[(String, char)],
    net_conns: &BTreeMap<String, Vec<SpefPinConn>>,
    rcx: &RcxReport,
) -> String {
    let mut out = String::with_capacity(8192);
    let _ = writeln!(out, "*SPEF \"IEEE 1481-1998\"");
    let _ = writeln!(out, "*DESIGN \"{design_name}\"");
    let _ = writeln!(out, "*DATE \"2026-12-16\"");
    let _ = writeln!(out, "*VENDOR \"Electrophysics Lab\"");
    let _ = writeln!(out, "*PROGRAM \"ep-chip RCX (Wave 10C)\"");
    let _ = writeln!(out, "*VERSION \"10.0\"");
    let _ = writeln!(out, "*DESIGN_FLOW \"NETLIST_TYPE_VERILOG\"");
    let _ = writeln!(out, "*DIVIDER /");
    let _ = writeln!(out, "*DELIMITER :");
    let _ = writeln!(out, "*BUS_DELIMITER [ ]");
    let _ = writeln!(out, "*T_UNIT 1 NS");
    let _ = writeln!(out, "*C_UNIT 1 FF");
    let _ = writeln!(out, "*R_UNIT 1 OHM");
    let _ = writeln!(out, "*L_UNIT 1 HENRY");
    let _ = writeln!(out);

    let _ = writeln!(out, "*PORTS");
    for (p, dir) in ports {
        let _ = writeln!(out, "{p} {dir}");
    }
    let _ = writeln!(out);

    for (net_name, conns) in net_conns {
        if matches!(net_name.as_str(), "VDD" | "VSS" | "GND") || conns.is_empty() {
            continue;
        }
        let par = rcx.nets.get(net_name);
        let wire_c = par.map(|p| p.wire_cap_ff).unwrap_or(0.05).max(0.005);
        let wire_r = par.map(|p| p.resistance_ohm).unwrap_or(0.5).max(0.05);

        let _ = writeln!(out, "*D_NET {net_name} {wire_c:.5}");
        let _ = writeln!(out, "*CONN");
        for c in conns {
            let kind = if c.is_port { "*P" } else { "*I" };
            let _ = writeln!(out, "{kind} {} {}", c.name, c.dir);
        }

        // Distribute extracted wire capacitance across connected pins.
        let _ = writeln!(out, "*CAP");
        let per_pin_c = wire_c / (conns.len() as f64);
        for (idx, c) in conns.iter().enumerate() {
            let _ = writeln!(out, "{} {} {:.5}", idx + 1, c.name, per_pin_c);
        }

        // Build star/Pi resistive tree from the driving pin to every sink pin.
        let _ = writeln!(out, "*RES");
        if conns.len() >= 2 {
            // Driver is either a primary input port (`*P ... I`) or an instance output (`*I ... O`).
            let drv_pos = conns
                .iter()
                .position(|c| (c.is_port && c.dir == 'I') || (!c.is_port && c.dir == 'O'))
                .unwrap_or(0);
            let drv = &conns[drv_pos].name;
            let n_sinks = (conns.len() - 1).max(1) as f64;
            let r_branch = (wire_r / n_sinks).max(0.05);
            let mut r_idx = 1usize;
            for (i, c) in conns.iter().enumerate() {
                if i == drv_pos {
                    continue;
                }
                let _ = writeln!(out, "{r_idx} {drv} {} {r_branch:.4}", c.name);
                r_idx += 1;
            }
        }
        let _ = writeln!(out, "*END");
        let _ = writeln!(out);
    }

    out
}
