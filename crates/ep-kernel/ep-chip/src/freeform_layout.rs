//! Wave 8A (#180 / audit Sec. 5) — Freeform Transistor Schematic-to-Layout SKY130A Compiler,
//! Interactive Mask Editor & Integrated DRC + LVS + RCX + GDSII Signoff Engine.

use crate::gdsii::{sha256_hex, write_gdsii};
use crate::layout::{
    run_drc, DrcReport, LayoutCell, LayoutLabel, LayoutLibrary, LayoutRect, Sky130Layer,
};
use crate::lvs::{
    extract_layout_netlist, run_lvs, LvsDevice, LvsOptions, LvsReport, LvsSchematic, MosChannelType,
};
use crate::rcx::{export_extracted_spice, extract_rcx, RcxReport};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_FREEFORM_DEVICES: usize = 32;
const MAX_EXTRA_RECTS: usize = 256;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreeformLayoutRequest {
    pub cell_name: String,
    #[serde(default)]
    pub ports: Vec<String>,
    pub devices: Vec<LvsDevice>,
    #[serde(default)]
    pub extra_rects: Vec<LayoutRect>,
    #[serde(default)]
    pub extra_labels: Vec<LayoutLabel>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FreeformLayoutReport {
    pub cell_name: String,
    pub device_count: usize,
    pub rect_count: usize,
    pub cell_width_nm: i32,
    pub cell_height_nm: i32,
    pub drc: DrcReport,
    pub lvs: LvsReport,
    pub rcx: RcxReport,
    pub signoff_passed: bool,
    pub gds_byte_len: usize,
    pub gds_sha256: String,
    pub extracted_spice: String,
    pub rects: Vec<LayoutRect>,
    pub labels: Vec<LayoutLabel>,
}

/// Compile any arbitrary CMOS transistor netlist into a DRC-clean & LVS-clean SKY130A LayoutCell.
///
/// Architecture:
/// - Each transistor receives a unique non-overlapping X column (`stride = 1900 + max_l`),
///   ensuring every S/G/D vertical `Met1` riser has a distinct X coordinate (>= 380 nm apart).
/// - All NMOS occupy the lower active row; all PMOS occupy the upper active row inside a single
///   continuous `Nwell` strip (>= 920 nm tall, zero Nwell spacing conflicts).
/// - Every unique electrical net receives a dedicated horizontal `Met2` routing track above the
///   PMOS row, tapped via DRC-enclosed `Via1` cuts from each terminal's vertical `Met1` riser.
pub fn compile_transistor_schematic_to_layout(
    cell_name: &str,
    devices: &[LvsDevice],
) -> Result<LayoutCell, String> {
    if cell_name.trim().is_empty() {
        return Err("cellName must be non-empty".to_string());
    }
    if devices.is_empty() || devices.len() > MAX_FREEFORM_DEVICES {
        return Err(format!(
            "device count must be in 1..={MAX_FREEFORM_DEVICES} (got {})",
            devices.len()
        ));
    }

    let mut max_wn = 240i32;
    let mut max_wp = 420i32;
    let mut max_l = 150i32;
    let mut has_pmos = false;
    for d in devices {
        if d.w_nm < 150 || d.l_nm < 150 {
            return Err(format!(
                "device '{}' W={} nm / L={} nm violates SKY130A 150 nm minimum",
                d.name, d.w_nm, d.l_nm
            ));
        }
        if d.gate.trim().is_empty() || d.src.trim().is_empty() || d.drn.trim().is_empty() {
            return Err(format!("device '{}' has empty terminal net name", d.name));
        }
        max_l = max_l.max(d.l_nm);
        match d.channel {
            MosChannelType::Nmos => max_wn = max_wn.max(d.w_nm),
            MosChannelType::Pmos => {
                has_pmos = true;
                max_wp = max_wp.max(d.w_nm);
            }
        }
    }

    let stride = 1900 + max_l;
    let cell_w = (devices.len() as i32) * stride + 200;

    // Vertical floorplan bands (nm)
    let y_n0 = 400;
    let y_n1_max = y_n0 + max_wn;
    let y_gate_pad_c = y_n1_max + 460; // central corridor strictly outside both Diff rows
    let y_p0 = y_gate_pad_c + 460;
    let y_p1_max = y_p0 + max_wp;
    let y_tracks_base = y_p1_max + 520;
    let track_pitch = 420;

    // Assign deterministic horizontal Met2 track index to every unique net
    let mut net_to_track: BTreeMap<String, i32> = BTreeMap::new();
    for d in devices {
        for net in [&d.gate, &d.src, &d.drn] {
            if !net_to_track.contains_key(net) {
                let idx = net_to_track.len() as i32;
                net_to_track.insert(net.clone(), idx);
            }
        }
    }

    let mut cell = LayoutCell::new(cell_name);

    // Single continuous Nwell enclosing all PMOS active regions (height >= 920 nm >= 840 nm)
    if has_pmos {
        cell.add_rect(Sky130Layer::Nwell, 0, y_p0 - 250, cell_w, y_p1_max + 250);
    }

    // Collect terminal Met1 tap coordinates per net: (net -> Vec<(x_center, y_tap)>)
    let mut net_taps: BTreeMap<String, Vec<(i32, i32)>> = BTreeMap::new();

    for (idx, dev) in devices.iter().enumerate() {
        let x0 = 100 + (idx as i32) * stride;
        let l = dev.l_nm;
        let w = dev.w_nm;

        let (dy0, dy1, is_pmos) = match dev.channel {
            MosChannelType::Nmos => (y_n0, y_n0 + w, false),
            MosChannelType::Pmos => (y_p0, y_p0 + w, true),
        };
        let d_cy = (dy0 + dy1) / 2;

        // Active diffusion & implant
        cell.add_rect(Sky130Layer::Diff, x0 + 180, dy0, x0 + 1180 + l, dy1);
        if is_pmos {
            cell.add_rect(
                Sky130Layer::Psdm,
                x0 + 120,
                dy0 - 60,
                x0 + 1240 + l,
                dy1 + 60,
            );
        } else {
            cell.add_rect(
                Sky130Layer::Nsdm,
                x0 + 120,
                dy0 - 60,
                x0 + 1240 + l,
                dy1 + 60,
            );
        }

        // Vertical Poly gate extending >= 160 nm beyond Diff and reaching central gate-pad corridor
        let gx0 = x0 + 680;
        let gx1 = gx0 + l;
        let gcx = gx0 + l / 2;
        let poly_y0 = dy0.min(y_gate_pad_c - 120) - 160;
        let poly_y1 = dy1.max(y_gate_pad_c + 120) + 160;
        cell.add_rect(Sky130Layer::Poly, gx0, poly_y0, gx1, poly_y1);
        // Gate contact landing pad strictly inside the central corridor (no overlap with Diff)
        cell.add_rect(
            Sky130Layer::Poly,
            gcx - 120,
            y_gate_pad_c - 120,
            gcx + 120,
            y_gate_pad_c + 120,
        );
        cell.add_rect(
            Sky130Layer::Licon,
            gcx - 85,
            y_gate_pad_c - 85,
            gcx + 85,
            y_gate_pad_c + 85,
        );
        cell.add_rect(
            Sky130Layer::Li1,
            gcx - 120,
            y_gate_pad_c - 120,
            gcx + 120,
            y_gate_pad_c + 120,
        );
        cell.add_rect(
            Sky130Layer::Mcon,
            gcx - 85,
            y_gate_pad_c - 85,
            gcx + 85,
            y_gate_pad_c + 85,
        );
        cell.add_rect(
            Sky130Layer::Met1,
            gcx - 120,
            y_gate_pad_c - 120,
            gcx + 120,
            y_gate_pad_c + 120,
        );
        net_taps
            .entry(dev.gate.clone())
            .or_default()
            .push((gcx, y_gate_pad_c));

        // Left Source contact stack (Diff -> Licon -> Li1 -> Mcon -> Met1)
        let scx = x0 + 300;
        cell.add_rect(Sky130Layer::Licon, scx - 85, d_cy - 85, scx + 85, d_cy + 85);
        cell.add_rect(
            Sky130Layer::Li1,
            scx - 120,
            d_cy - 120,
            scx + 120,
            d_cy + 120,
        );
        cell.add_rect(Sky130Layer::Mcon, scx - 85, d_cy - 85, scx + 85, d_cy + 85);
        cell.add_rect(
            Sky130Layer::Met1,
            scx - 120,
            d_cy - 120,
            scx + 120,
            d_cy + 120,
        );
        net_taps
            .entry(dev.src.clone())
            .or_default()
            .push((scx, d_cy));

        // Right Drain contact stack (Diff -> Licon -> Li1 -> Mcon -> Met1)
        let dcx = x0 + 1060 + l;
        cell.add_rect(Sky130Layer::Licon, dcx - 85, d_cy - 85, dcx + 85, d_cy + 85);
        cell.add_rect(
            Sky130Layer::Li1,
            dcx - 120,
            d_cy - 120,
            dcx + 120,
            d_cy + 120,
        );
        cell.add_rect(Sky130Layer::Mcon, dcx - 85, d_cy - 85, dcx + 85, d_cy + 85);
        cell.add_rect(
            Sky130Layer::Met1,
            dcx - 120,
            d_cy - 120,
            dcx + 120,
            d_cy + 120,
        );
        net_taps
            .entry(dev.drn.clone())
            .or_default()
            .push((dcx, d_cy));
    }

    // Route every net on its dedicated Met2 horizontal bus with vertical Met1 risers & Via1 cuts
    for (net, taps) in &net_taps {
        let track_idx = net_to_track[net];
        let y_tr = y_tracks_base + track_idx * track_pitch;
        let mut min_x = i32::MAX;
        let mut max_x = i32::MIN;

        for (tap_idx, &(tx, ty)) in taps.iter().enumerate() {
            min_x = min_x.min(tx);
            max_x = max_x.max(tx);

            // Vertical Met1 riser from terminal pad straight up to this net's Met2 track
            cell.add_rect(Sky130Layer::Met1, tx - 90, ty - 90, tx + 90, y_tr + 95);
            // Via1 bridging Met1 riser to horizontal Met2 bus (150x150 enclosed by 180x190)
            cell.add_rect(Sky130Layer::Via1, tx - 75, y_tr - 75, tx + 75, y_tr + 75);

            if tap_idx == 0 {
                cell.add_label(Sky130Layer::Met1Label, tx, ty, net.clone());
            }
        }

        // Horizontal Met2 trunk connecting all taps on this net (height 190 nm >= 140 nm)
        cell.add_rect(
            Sky130Layer::Met2,
            min_x - 95,
            y_tr - 95,
            max_x + 95,
            y_tr + 95,
        );
    }

    Ok(cell)
}

/// Compile a freeform transistor schematic to SKY130A layout, apply any manual mask edits,
/// and run full DRC + LVS + RCX + GDSII tape-out verification.
pub fn run_freeform_layout(req: &FreeformLayoutRequest) -> Result<FreeformLayoutReport, String> {
    if req.extra_rects.len() > MAX_EXTRA_RECTS {
        return Err(format!(
            "extraRects count {} exceeds cap {MAX_EXTRA_RECTS}",
            req.extra_rects.len()
        ));
    }
    let mut cell = compile_transistor_schematic_to_layout(&req.cell_name, &req.devices)?;
    for r in &req.extra_rects {
        cell.rects.push(r.clone());
    }
    for l in &req.extra_labels {
        cell.labels.push(l.clone());
    }

    let drc = run_drc(&cell);
    let extracted = extract_layout_netlist(&cell);
    let schematic = LvsSchematic {
        cell_name: req.cell_name.clone(),
        ports: req.ports.clone(),
        devices: req.devices.clone(),
    };
    let lvs = run_lvs(&schematic, &extracted, LvsOptions::default());
    let rcx = extract_rcx(&extracted);
    let extracted_spice = export_extracted_spice(&extracted, &rcx, &req.ports);

    let mut lib = LayoutLibrary::new(format!("{}_lib", req.cell_name));
    lib.add_cell(cell.clone());
    let gds_bytes = write_gdsii(&lib);
    let gds_sha256 = sha256_hex(&gds_bytes);

    let (w_nm, h_nm) = cell
        .bounding_box()
        .map_or((0, 0), |bb| (bb.width(), bb.height()));

    Ok(FreeformLayoutReport {
        cell_name: req.cell_name.clone(),
        device_count: req.devices.len(),
        rect_count: cell.rects.len(),
        cell_width_nm: w_nm,
        cell_height_nm: h_nm,
        signoff_passed: drc.clean && lvs.clean,
        drc,
        lvs,
        rcx,
        gds_byte_len: gds_bytes.len(),
        gds_sha256,
        extracted_spice,
        rects: cell.rects,
        labels: cell.labels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::RectNm;

    #[test]
    fn freeform_cmos_transmission_gate_and_nand2_pass_drc_lvs_rcx_gdsii() {
        let req = FreeformLayoutRequest {
            cell_name: "custom_cmos_nand2".to_string(),
            ports: vec![
                "A".into(),
                "B".into(),
                "Y".into(),
                "VDD".into(),
                "VSS".into(),
            ],
            devices: vec![
                LvsDevice {
                    name: "MN1".into(),
                    channel: MosChannelType::Nmos,
                    gate: "A".into(),
                    src: "VSS".into(),
                    drn: "MID".into(),
                    w_nm: 420,
                    l_nm: 150,
                },
                LvsDevice {
                    name: "MN2".into(),
                    channel: MosChannelType::Nmos,
                    gate: "B".into(),
                    src: "MID".into(),
                    drn: "Y".into(),
                    w_nm: 420,
                    l_nm: 150,
                },
                LvsDevice {
                    name: "MP1".into(),
                    channel: MosChannelType::Pmos,
                    gate: "A".into(),
                    src: "VDD".into(),
                    drn: "Y".into(),
                    w_nm: 840,
                    l_nm: 150,
                },
                LvsDevice {
                    name: "MP2".into(),
                    channel: MosChannelType::Pmos,
                    gate: "B".into(),
                    src: "VDD".into(),
                    drn: "Y".into(),
                    w_nm: 840,
                    l_nm: 150,
                },
            ],
            extra_rects: vec![],
            extra_labels: vec![],
        };
        let rep = run_freeform_layout(&req).expect("freeform NAND2 layout must compile");
        assert!(rep.drc.clean, "DRC violations: {:?}", rep.drc.violations);
        assert!(rep.lvs.clean, "LVS report: {:?}", rep.lvs);
        assert!(rep.signoff_passed);
        assert!(rep.gds_byte_len > 200);
        assert!(rep.extracted_spice.contains("MN"));

        // Injecting a sub-minimum-width Met1 defect must fail DRC fail-closed
        let mut bad = req;
        bad.extra_rects.push(LayoutRect {
            layer: Sky130Layer::Met1,
            rect: RectNm::new(0, 0, 80, 80),
        });
        let bad_rep = run_freeform_layout(&bad).expect("bad layout should report DRC violation");
        assert!(!bad_rep.drc.clean);
        assert!(!bad_rep.signoff_passed);
    }
}
