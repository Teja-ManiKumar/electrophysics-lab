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
        _ => (0.0, 0.0, 0.0),
    }
}

/// SKY130A single-cut contact/via nominal resistance (Ohm).
const R_LICON_OHM: f64 = 152.0;
const R_MCON_OHM: f64 = 9.3;
const R_VIA1_OHM: f64 = 4.5;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetParasitics {
    pub net: String,
    pub resistance_ohm: f64,
    pub wire_cap_ff: f64,
    pub gate_cap_ff: f64,
    pub total_cap_ff: f64,
    /// Distributed RC Elmore delay `0.5 * R_net * C_total` in picoseconds.
    pub elmore_delay_ps: f64,
    pub licon_cuts: usize,
    pub mcon_cuts: usize,
    pub via1_cuts: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RcxReport {
    pub cell_name: String,
    pub nets: BTreeMap<String, NetParasitics>,
    pub total_capacitance_ff: f64,
    pub worst_elmore_delay_ps: f64,
    pub worst_net: Option<String>,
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

        let wire_cap_ff = c_wire_af * 1e-3; // 1 fF = 1000 aF
        let gate_cap_ff = gate_caps.get(net_name).copied().unwrap_or(0.0);
        let total_net_cap_ff = wire_cap_ff + gate_cap_ff;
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
                total_cap_ff: total_net_cap_ff,
                elmore_delay_ps: elmore_ps,
                licon_cuts: licon,
                mcon_cuts: mcon,
                via1_cuts: via1,
            },
        );
    }

    RcxReport {
        cell_name: extracted.cell_name.clone(),
        nets,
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

    let _ = writeln!(out, ".ends {}", extracted.cell_name);
    out
}
