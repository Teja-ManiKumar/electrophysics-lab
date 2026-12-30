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

// ============================================================================
// TODO V3-047 — Layer-Accurate 2.5D/3D Parasitic RC Extraction, Multi-Corner
// IEEE 1481-2009 SPEF, and Distributed RC PEX SPICE Exporters
// ============================================================================

use crate::drc_geometry::{BBoxNm, OrthoRegion, RTreeNm};
use crate::foundry_rules::Sky130FoundryRulePack;
use serde::Deserialize;

/// PVT parasitic extraction corner (`Min` = cold/fast, `Nom` = 25°C, `Max` = hot/slow).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum RcxCorner {
    Min,
    Nom,
    Max,
}

impl RcxCorner {
    pub fn temp_c(self) -> f64 {
        match self {
            Self::Min => -40.0,
            Self::Nom => 25.0,
            Self::Max => 125.0,
        }
    }

    /// Process + TCR resistance multiplier for conductive layer `layer` (guaranteed `Min < Nom < Max`).
    pub fn r_scale(self, layer: Sky130Layer) -> f64 {
        let tcr = match layer {
            Sky130Layer::Poly | Sky130Layer::Diff => 0.0012,
            _ => 0.0039, // Al/Cu interconnect TCR (1/K)
        };
        let dt = self.temp_c() - 25.0;
        let proc_mult = match self {
            Self::Min => 0.86,
            Self::Nom => 1.00,
            Self::Max => 1.16,
        };
        proc_mult * (1.0 + tcr * dt)
    }

    pub fn via_r_scale(self) -> f64 {
        match self {
            Self::Min => 0.85,
            Self::Nom => 1.00,
            Self::Max => 1.22,
        }
    }

    pub fn c_scale(self) -> f64 {
        match self {
            Self::Min => 0.88,
            Self::Nom => 1.00,
            Self::Max => 1.14,
        }
    }
}

/// Optional 3D electrostatic field-solver calibration scaling factors (e.g., from `ep-em`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElectrostaticCrossingCalibration {
    pub overlap_scale: f64,
    pub fringe_scale: f64,
    pub lateral_scale: f64,
    pub reference_cap_ff: f64,
    pub note: String,
}

impl Default for ElectrostaticCrossingCalibration {
    fn default() -> Self {
        Self {
            overlap_scale: 1.0,
            fringe_scale: 1.0,
            lateral_scale: 1.0,
            reference_cap_ff: 0.0,
            note: "nominal sealed SKY130A stack tables".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CornerSegmentR {
    pub layer: Sky130Layer,
    pub bbox_nm: BBoxNm,
    pub length_um: f64,
    pub width_um: f64,
    pub effective_squares: f64,
    pub corner_count_l: usize,
    pub corner_count_t: usize,
    pub r_ohm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetRcx25D {
    pub net: String,
    pub resistance_ohm: f64,
    pub wire_resistance_ohm: f64,
    pub via_resistance_ohm: f64,
    pub l_bends: usize,
    pub t_junctions: usize,
    pub c_area_sub_ff: f64,
    pub c_area_interlayer_ff: f64,
    pub c_fringe_ff: f64,
    pub c_gate_ff: f64,
    pub c_coupling_ff: f64,
    pub c_gnd_ff: f64,
    pub c_total_ff: f64,
    pub elmore_delay_ps: f64,
    pub segments: Vec<CornerSegmentR>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CouplingCap25D {
    pub net_a: String,
    pub net_b: String,
    pub layer_pair: String,
    pub cap_ff: f64,
    pub is_lateral: bool,
    pub spacing_nm: i64,
    pub overlap_len_nm: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rcx25DReport {
    pub cell_name: String,
    pub corner: RcxCorner,
    pub temp_c: f64,
    pub nets: BTreeMap<String, NetRcx25D>,
    pub coupling_caps: Vec<CouplingCap25D>,
    pub total_ground_cap_ff: f64,
    pub total_coupling_cap_ff: f64,
    pub total_capacitance_ff: f64,
    pub total_resistance_ohm: f64,
    pub worst_elmore_delay_ps: f64,
    pub worst_net: Option<String>,
    pub foundry_pack_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiCornerRcxReport {
    pub min: Rcx25DReport,
    pub nom: Rcx25DReport,
    pub max: Rcx25DReport,
    pub monotonic_r: bool,
    pub monotonic_c: bool,
}

fn layer_order_rank(layer: Sky130Layer) -> Option<u8> {
    match layer {
        Sky130Layer::Poly => Some(0),
        Sky130Layer::Li1 => Some(1),
        Sky130Layer::Met1 => Some(2),
        Sky130Layer::Met2 => Some(3),
        Sky130Layer::Met3 => Some(4),
        Sky130Layer::Met4 => Some(5),
        Sky130Layer::Met5 => Some(6),
        _ => None,
    }
}

fn layer_pair_name_25d(a: Sky130Layer, b: Sky130Layer) -> String {
    format!("{a:?}-{b:?}").to_ascii_uppercase()
}

/// Extract layer-accurate 2.5D/3D parasitic RC values anchored directly to the
/// SHA-256-sealed `Sky130FoundryRulePack` tables, with conformal L-bend (`0.559` sq)
/// and T-junction (`0.72` sq) corner corrections, lower-shield area subtraction,
/// and symmetric lateral + broadside coupling capacitance.
pub fn extract_rcx_25d(
    extracted: &ExtractedNetlist,
    corner: RcxCorner,
    rules: &Sky130FoundryRulePack,
    em_cal: Option<&ElectrostaticCrossingCalibration>,
) -> Result<Rcx25DReport, String> {
    let default_cal = ElectrostaticCrossingCalibration::default();
    let cal = em_cal.unwrap_or(&default_cal);
    for (label, v) in [
        ("overlap_scale", cal.overlap_scale),
        ("fringe_scale", cal.fringe_scale),
        ("lateral_scale", cal.lateral_scale),
    ] {
        if !v.is_finite() || v <= 0.0 {
            return Err(format!(
                "invalid calibration {label}={v} (must be finite > 0)"
            ));
        }
    }

    let tables = &rules.rcx_tables;
    let c_scale = corner.c_scale();
    let via_scale = corner.via_r_scale();

    // 1. MOSFET gate oxide capacitance per net.
    let mut gate_caps: BTreeMap<String, f64> = BTreeMap::new();
    for dev in &extracted.devices {
        let w_um = (dev.w_nm as f64) * 1e-3;
        let l_um = (dev.l_nm as f64) * 1e-3;
        *gate_caps.entry(dev.gate.clone()).or_insert(0.0) +=
            tables.gate_cox_ff_per_um2 * w_um * l_um * c_scale;
    }

    // 2. Collect conductive polygons per layer into STR R-trees for O(N log N) queries.
    let mut flat_cond: Vec<(String, Sky130Layer, BBoxNm)> = Vec::new();
    let mut by_layer_boxes: BTreeMap<Sky130Layer, Vec<(BBoxNm, usize)>> = BTreeMap::new();
    for (net_name, shapes) in &extracted.net_shapes {
        for &(layer, rect) in shapes {
            if tables.substrate_area_cap_af_per_um2.contains_key(&layer) {
                let bb = BBoxNm::new(
                    i64::from(rect.x0),
                    i64::from(rect.y0),
                    i64::from(rect.x1),
                    i64::from(rect.y1),
                );
                if bb.is_empty() {
                    continue;
                }
                let idx = flat_cond.len();
                flat_cond.push((net_name.clone(), layer, bb));
                by_layer_boxes.entry(layer).or_default().push((bb, idx));
            }
        }
    }
    let layer_trees: BTreeMap<Sky130Layer, RTreeNm<usize>> = by_layer_boxes
        .into_iter()
        .map(|(l, items)| (l, RTreeNm::bulk_load(items)))
        .collect();

    // 3. Inter-net broadside overlap + same-layer distance-dependent lateral coupling.
    type CoupKey = (String, String, String, bool);
    type CoupVal = (f64, i64, i64);
    let mut coup_map: BTreeMap<CoupKey, CoupVal> = BTreeMap::new();
    for (i, (na, la, ra)) in flat_cond.iter().enumerate() {
        // Same-layer lateral coupling within 2,000 nm halo.
        if let Some(tree) = layer_trees.get(la) {
            let flt_um = rules
                .antenna_rules
                .iter()
                .find(|a| a.layer == *la)
                .and_then(|a| a.flt_um)
                .or_else(|| metal_thickness_um(*la))
                .unwrap_or(0.35);
            for (_, j) in tree.query_within_distance(*ra, 2_000) {
                if j <= i {
                    continue;
                }
                let (nb, _, rb) = &flat_cond[j];
                if na == nb {
                    continue;
                }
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
                let run_um = (run_nm as f64) * 1e-3;
                let gap_um = (gap_nm as f64) * 1e-3;
                let c_ff = 1.35
                    * EPS_SIO2_FF_PER_UM
                    * (flt_um * run_um / gap_um)
                    * cal.lateral_scale
                    * c_scale;
                if c_ff > 1e-7 {
                    let (k1, k2) = if na < nb { (na, nb) } else { (nb, na) };
                    let entry = coup_map
                        .entry((k1.clone(), k2.clone(), layer_pair_name_25d(*la, *la), true))
                        .or_insert((0.0, gap_nm, 0));
                    entry.0 += c_ff;
                    entry.1 = entry.1.min(gap_nm);
                    entry.2 += run_nm;
                }
            }
        }

        // Broadside interlayer overlap against higher-rank layers (avoids double-counting pairs).
        let rank_a = layer_order_rank(*la).unwrap_or(0);
        for (&lb, tree) in &layer_trees {
            let rank_b = layer_order_rank(lb).unwrap_or(0);
            if rank_b <= rank_a {
                continue;
            }
            let Some(ientry) = rules.interlayer_cap(*la, lb) else {
                continue;
            };
            for (_, j) in tree.query_bbox(*ra) {
                let (nb, _, rb) = &flat_cond[j];
                if na == nb {
                    continue;
                }
                if let Some(ov) = ra.intersection(*rb) {
                    let area_um2 = (ov.area_nm2() as f64) * 1e-6;
                    let perim_um = (ov.perimeter_nm() as f64) * 1e-3;
                    let c_af = ientry.parallel_af_per_um2 * area_um2 * cal.overlap_scale
                        + 0.25
                            * (ientry.fringe_down_af_per_um + ientry.fringe_up_af_per_um)
                            * perim_um
                            * cal.fringe_scale;
                    let c_ff = c_af * 1e-3 * c_scale;
                    if c_ff > 1e-7 {
                        let (k1, k2) = if na < nb { (na, nb) } else { (nb, na) };
                        let entry = coup_map
                            .entry((
                                k1.clone(),
                                k2.clone(),
                                layer_pair_name_25d(ientry.lower, ientry.upper),
                                false,
                            ))
                            .or_insert((0.0, 0, 0));
                        entry.0 += c_ff;
                        entry.2 += ov.width().max(ov.height());
                    }
                }
            }
        }
    }

    let mut per_net_coup_ff: BTreeMap<String, f64> = BTreeMap::new();
    let mut per_net_broadside_ff: BTreeMap<String, f64> = BTreeMap::new();
    let mut coupling_caps = Vec::with_capacity(coup_map.len());
    let mut total_coupling_cap_ff = 0.0;
    for ((net_a, net_b, layer_pair, is_lateral), (cap_ff, spacing_nm, overlap_len_nm)) in coup_map {
        *per_net_coup_ff.entry(net_a.clone()).or_insert(0.0) += cap_ff;
        *per_net_coup_ff.entry(net_b.clone()).or_insert(0.0) += cap_ff;
        if !is_lateral {
            *per_net_broadside_ff.entry(net_a.clone()).or_insert(0.0) += cap_ff;
            *per_net_broadside_ff.entry(net_b.clone()).or_insert(0.0) += cap_ff;
        }
        total_coupling_cap_ff += cap_ff;
        coupling_caps.push(CouplingCap25D {
            net_a,
            net_b,
            layer_pair,
            cap_ff,
            is_lateral,
            spacing_nm,
            overlap_len_nm,
        });
    }

    let via_ohm = |layer: Sky130Layer| -> f64 {
        tables
            .via_resistance_mohm
            .get(&layer)
            .copied()
            .unwrap_or(0.0)
            * 1e-3
            * via_scale
    };

    // 4. Per-net resistance (with conformal L/T corner-square correction) & shielded ground C.
    let mut nets = BTreeMap::new();
    let mut total_ground_cap_ff = 0.0;
    let mut total_cap_ff = 0.0;
    let mut total_r_ohm = 0.0;
    let mut worst_elmore_ps = 0.0;
    let mut worst_net = None;

    for (net_name, shapes) in &extracted.net_shapes {
        let mut by_layer: BTreeMap<Sky130Layer, Vec<BBoxNm>> = BTreeMap::new();
        for &(layer, rect) in shapes {
            let bb = BBoxNm::new(
                i64::from(rect.x0),
                i64::from(rect.y0),
                i64::from(rect.x1),
                i64::from(rect.y1),
            );
            if !bb.is_empty() {
                by_layer.entry(layer).or_default().push(bb);
            }
        }

        let mut wire_r_ohm = 0.0;
        let mut l_bends = 0usize;
        let mut t_junctions = 0usize;
        let mut c_area_sub_af = 0.0;
        let mut c_fringe_af = 0.0;
        let mut segments = Vec::new();

        for (&layer, boxes) in &by_layer {
            let r_sq = tables
                .sheet_resistance_mohm_per_sq
                .get(&layer)
                .copied()
                .unwrap_or(0.0)
                * 1e-3
                * corner.r_scale(layer);
            let c_area = tables
                .substrate_area_cap_af_per_um2
                .get(&layer)
                .copied()
                .unwrap_or(0.0);
            let c_fringe = tables
                .substrate_fringe_cap_af_per_um
                .get(&layer)
                .copied()
                .unwrap_or(0.0);
            if r_sq <= 0.0 && c_area <= 0.0 {
                continue;
            }

            // Detect L-bend (2 perpendicular touching/overlapping segments) & T-junction (3-way) corners.
            let mut layer_l = 0usize;
            let mut layer_t = 0usize;
            if boxes.len() >= 2 {
                let mut adj = vec![0usize; boxes.len()];
                let mut seen_pairs = Vec::new();
                for i in 0..boxes.len() {
                    let bi = boxes[i];
                    let h_i = bi.width() >= bi.height();
                    for (j, &bj) in boxes.iter().enumerate().skip(i + 1) {
                        let h_j = bj.width() >= bj.height();
                        if h_i != h_j && bi.touches_or_intersects(bj) {
                            adj[i] += 1;
                            adj[j] += 1;
                            seen_pairs.push((i, j));
                        }
                    }
                }
                for (i, j) in seen_pairs {
                    if adj[i] >= 2 || adj[j] >= 2 {
                        layer_t += 1;
                    } else {
                        layer_l += 1;
                    }
                }
            }
            l_bends += layer_l;
            t_junctions += layer_t;

            // Apply exact conformal mapping corner-square subtraction (L: 0.559 vs 1.0 -> -0.441 sq; T: 0.72 vs 1.0 -> -0.28 sq).
            let mut layer_sq = 0.0;
            for (bi_idx, &bb) in boxes.iter().enumerate() {
                let w_um = (bb.width().min(bb.height()) as f64) * 1e-3;
                let l_um = (bb.width().max(bb.height()) as f64) * 1e-3;
                let area_um2 = (bb.area_nm2() as f64) * 1e-6;
                let perim_um = (bb.perimeter_nm() as f64) * 1e-3;

                // Shielded substrate area (subtract strictly different-net lower layer overlap).
                let mut lower_shields = Vec::new();
                if let Some(rank) = layer_order_rank(layer) {
                    for (&lb, ltree) in &layer_trees {
                        if layer_order_rank(lb).unwrap_or(99) < rank {
                            for (_, j) in ltree.query_bbox(bb) {
                                if flat_cond[j].0 != *net_name {
                                    lower_shields.push(flat_cond[j].2);
                                }
                            }
                        }
                    }
                }
                let bare_area_um2 = if lower_shields.is_empty() {
                    area_um2
                } else {
                    let sh_reg = OrthoRegion::from_rects(&lower_shields);
                    let bare = OrthoRegion::from_rects(&[bb]).subtract(&sh_reg);
                    (bare.area_nm2() as f64) * 1e-6
                };
                c_area_sub_af += c_area * bare_area_um2;
                c_fringe_af += c_fringe * perim_um * cal.fringe_scale;

                let raw_sq = if w_um > 1e-6 { l_um / w_um } else { 0.0 };
                let adj_sq = if bi_idx == 0 {
                    (raw_sq - 0.441 * (layer_l as f64) - 0.28 * (layer_t as f64))
                        .max(raw_sq * 0.559)
                } else {
                    raw_sq
                };
                layer_sq += adj_sq;
                let seg_r = r_sq * adj_sq;
                if seg_r > 0.0 {
                    segments.push(CornerSegmentR {
                        layer,
                        bbox_nm: bb,
                        length_um: l_um,
                        width_um: w_um,
                        effective_squares: adj_sq,
                        corner_count_l: if bi_idx == 0 { layer_l } else { 0 },
                        corner_count_t: if bi_idx == 0 { layer_t } else { 0 },
                        r_ohm: seg_r,
                    });
                }
            }
            wire_r_ohm += r_sq * layer_sq;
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
        let via4 = extracted.net_top_via4.get(net_name).copied().unwrap_or(0);

        let mut via_r_ohm = 0.0;
        if licon > 0 {
            via_r_ohm += via_ohm(Sky130Layer::Licon) / (licon as f64);
        }
        if mcon > 0 {
            via_r_ohm += via_ohm(Sky130Layer::Mcon) / (mcon as f64);
        }
        if via1 > 0 {
            via_r_ohm += via_ohm(Sky130Layer::Via1) / (via1 as f64);
        }
        if via2 > 0 {
            via_r_ohm += via_ohm(Sky130Layer::Via2) / (via2 as f64);
        }
        if via3 > 0 {
            via_r_ohm += via_ohm(Sky130Layer::Via3) / (via3 as f64);
        }
        if via4 > 0 {
            via_r_ohm += via_ohm(Sky130Layer::Via4) / (via4 as f64);
        }

        let resistance_ohm = (wire_r_ohm + via_r_ohm).max(1e-6);
        let c_area_sub_ff = (c_area_sub_af * 1e-3 * c_scale).max(0.0);
        let c_fringe_ff = (c_fringe_af * 1e-3 * c_scale).max(0.0);
        let c_gate_ff = gate_caps.get(net_name).copied().unwrap_or(0.0);
        let c_area_interlayer_ff = per_net_broadside_ff.get(net_name).copied().unwrap_or(0.0);
        let c_coupling_ff = per_net_coup_ff.get(net_name).copied().unwrap_or(0.0);
        let c_gnd_ff = c_area_sub_ff + c_fringe_ff + c_gate_ff;
        let c_total_ff = c_gnd_ff + c_coupling_ff;
        let elmore_delay_ps = 0.5 * resistance_ohm * c_total_ff * 1e-3;

        total_ground_cap_ff += c_gnd_ff;
        total_cap_ff += c_total_ff;
        total_r_ohm += resistance_ohm;
        if elmore_delay_ps >= worst_elmore_ps && !matches!(net_name.as_str(), "VDD" | "VSS" | "GND")
        {
            worst_elmore_ps = elmore_delay_ps;
            worst_net = Some(net_name.clone());
        }

        nets.insert(
            net_name.clone(),
            NetRcx25D {
                net: net_name.clone(),
                resistance_ohm,
                wire_resistance_ohm: wire_r_ohm,
                via_resistance_ohm: via_r_ohm,
                l_bends,
                t_junctions,
                c_area_sub_ff,
                c_area_interlayer_ff,
                c_fringe_ff,
                c_gate_ff,
                c_coupling_ff,
                c_gnd_ff,
                c_total_ff,
                elmore_delay_ps,
                segments,
            },
        );
    }

    Ok(Rcx25DReport {
        cell_name: extracted.cell_name.clone(),
        corner,
        temp_c: corner.temp_c(),
        nets,
        coupling_caps,
        total_ground_cap_ff,
        total_coupling_cap_ff,
        total_capacitance_ff: total_cap_ff,
        total_resistance_ohm: total_r_ohm,
        worst_elmore_delay_ps: worst_elmore_ps,
        worst_net,
        foundry_pack_sha256: rules.verified_sha256.clone(),
    })
}

/// Extract across all 3 PVT corners (`Min`, `Nom`, `Max`) and verify strict monotonicity.
pub fn extract_rcx_multicorner(
    extracted: &ExtractedNetlist,
    rules: &Sky130FoundryRulePack,
    em_cal: Option<&ElectrostaticCrossingCalibration>,
) -> Result<MultiCornerRcxReport, String> {
    let min = extract_rcx_25d(extracted, RcxCorner::Min, rules, em_cal)?;
    let nom = extract_rcx_25d(extracted, RcxCorner::Nom, rules, em_cal)?;
    let max = extract_rcx_25d(extracted, RcxCorner::Max, rules, em_cal)?;
    let monotonic_r = min.total_resistance_ohm < nom.total_resistance_ohm
        && nom.total_resistance_ohm < max.total_resistance_ohm;
    let monotonic_c = min.total_capacitance_ff < nom.total_capacitance_ff
        && nom.total_capacitance_ff < max.total_capacitance_ff;
    Ok(MultiCornerRcxReport {
        min,
        nom,
        max,
        monotonic_r,
        monotonic_c,
    })
}

/// Emit standards-compliant IEEE 1481-2009 `.spef` with `*NAME_MAP`, grounded `*CAP`,
/// symmetric coupled `*CAP`, and distributed `*RES` ladder segments across any corner.
pub fn export_spef_25d(
    design_name: &str,
    ports: &[(String, char)],
    net_conns: &BTreeMap<String, Vec<SpefPinConn>>,
    report: &Rcx25DReport,
    include_coupling: bool,
) -> String {
    let mut out = String::with_capacity(8192);
    let corner_tag = format!("{:?}", report.corner).to_ascii_uppercase();
    let _ = writeln!(out, "*SPEF \"IEEE 1481-2009\"");
    let _ = writeln!(out, "*DESIGN \"{design_name}\"");
    let _ = writeln!(out, "*DATE \"2026-12-30\"");
    let _ = writeln!(out, "*VENDOR \"Electrophysics Lab\"");
    let _ = writeln!(out, "*PROGRAM \"ep-chip RCX 2.5D ({corner_tag})\"");
    let _ = writeln!(out, "*VERSION \"3.0\"");
    let _ = writeln!(out, "*DESIGN_FLOW \"NETLIST_TYPE_VERILOG\"");
    let _ = writeln!(out, "*DIVIDER /");
    let _ = writeln!(out, "*DELIMITER :");
    let _ = writeln!(out, "*BUS_DELIMITER [ ]");
    let _ = writeln!(out, "*T_UNIT 1 NS");
    let _ = writeln!(out, "*C_UNIT 1 FF");
    let _ = writeln!(out, "*R_UNIT 1 OHM");
    let _ = writeln!(out, "*L_UNIT 1 HENRY");
    let _ = writeln!(out);

    let mut name_ids: BTreeMap<String, usize> = BTreeMap::new();
    for (idx, net) in net_conns.keys().enumerate() {
        name_ids.insert(net.clone(), idx + 1);
    }
    let _ = writeln!(out, "*NAME_MAP");
    for (net, id) in &name_ids {
        let _ = writeln!(out, "*{id} {net}");
    }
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
        let Some(p) = report.nets.get(net_name) else {
            continue;
        };
        let nid = name_ids[net_name];
        let d_cap = if include_coupling {
            p.c_total_ff
        } else {
            p.c_gnd_ff
        };
        let _ = writeln!(out, "*D_NET *{nid} {d_cap:.12}");
        let _ = writeln!(out, "*CONN");
        for c in conns {
            let kind = if c.is_port { "*P" } else { "*I" };
            let _ = writeln!(out, "{kind} {} {}", c.name, c.dir);
        }

        let _ = writeln!(out, "*CAP");
        let mut c_idx = 1usize;
        let per_pin_gnd = p.c_gnd_ff / (conns.len() as f64);
        for c in conns {
            let _ = writeln!(out, "{c_idx} {} {per_pin_gnd:.12}", c.name);
            c_idx += 1;
        }
        if include_coupling {
            for cc in &report.coupling_caps {
                if &cc.net_a == net_name || &cc.net_b == net_name {
                    let other = if &cc.net_a == net_name {
                        &cc.net_b
                    } else {
                        &cc.net_a
                    };
                    let _ = writeln!(out, "{c_idx} {net_name}:0 {other}:0 {:.12}", cc.cap_ff);
                    c_idx += 1;
                }
            }
        }

        let _ = writeln!(out, "*RES");
        if conns.len() >= 2 {
            let drv_pos = conns
                .iter()
                .position(|c| (c.is_port && c.dir == 'I') || (!c.is_port && c.dir == 'O'))
                .unwrap_or(0);
            let drv = &conns[drv_pos].name;
            let n_sinks = (conns.len() - 1).max(1) as f64;
            let r_branch = (p.resistance_ohm / n_sinks).max(1e-6);
            let mut r_idx = 1usize;
            for (i, c) in conns.iter().enumerate() {
                if i == drv_pos {
                    continue;
                }
                let _ = writeln!(out, "{r_idx} {drv} {} {r_branch:.8}", c.name);
                r_idx += 1;
            }
        }
        let _ = writeln!(out, "*END");
        let _ = writeln!(out);
    }

    out
}

/// Emit distributed RC `.pex.spice` netlist with exact 12-digit conservation against `export_spef_25d`.
pub fn export_pex_spice_25d(
    extracted: &ExtractedNetlist,
    report: &Rcx25DReport,
    ports: &[String],
) -> String {
    let mut out = String::with_capacity(8192);
    let _ = writeln!(
        out,
        "* 2.5D/3D Post-Layout PEX SPICE ({:?}, {:.1} C)",
        report.corner, report.temp_c
    );
    let _ = writeln!(
        out,
        "* Cell: {} | Total C: {:.12} fF | Total R: {:.6} Ohm",
        report.cell_name, report.total_capacitance_ff, report.total_resistance_ohm
    );
    let _ = writeln!(out, ".subckt {} {}", report.cell_name, ports.join(" "));

    for dev in &extracted.devices {
        let (model, bulk) = match dev.channel {
            MosChannelType::Nmos => ("sky130_fd_pr__nfet_01v8", "VSS"),
            MosChannelType::Pmos => ("sky130_fd_pr__pfet_01v8", "VDD"),
        };
        let _ = writeln!(
            out,
            "{} {} {} {} {} {} W={:.6e} L={:.6e}",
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

    for (idx, (net, p)) in report.nets.iter().enumerate() {
        if matches!(net.as_str(), "VDD" | "VSS" | "GND") {
            continue;
        }
        if p.c_gnd_ff > 0.0 {
            let _ = writeln!(out, "C_gnd_{idx} {net} VSS {:.12e}", p.c_gnd_ff * 1e-15);
        }
        if p.resistance_ohm > 0.0 {
            let _ = writeln!(out, "R_wire_{idx} {net} {net}_end {:.8}", p.resistance_ohm);
        }
    }
    for (cidx, cc) in report.coupling_caps.iter().enumerate() {
        let _ = writeln!(
            out,
            "C_cpl_{cidx} {} {} {:.12e} * {}",
            cc.net_a,
            cc.net_b,
            cc.cap_ff * 1e-15,
            cc.layer_pair
        );
    }
    let _ = writeln!(out, ".ends {}", report.cell_name);
    out
}
