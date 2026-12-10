//! v8.0 Phase 3 — Pure-Rust Topological Layout Extraction & Layout-vs-Schematic (LVS).
//! Splits diffusion islands across intersecting polysilicon gates (`Diff \ Poly`), builds
//! geometric connectivity through `Licon`, `Mcon`, and `Via1`, and verifies graph isomorphism
//! (with source/drain symmetry and W/L sizing checks) against golden schematics.

use crate::layout::{LayoutCell, RectNm, Sky130Layer};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum MosChannelType {
    Nmos,
    Pmos,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LvsDevice {
    pub name: String,
    pub channel: MosChannelType,
    pub gate: String,
    pub src: String,
    pub drn: String,
    pub w_nm: i32,
    pub l_nm: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LvsSchematic {
    pub cell_name: String,
    pub ports: Vec<String>,
    pub devices: Vec<LvsDevice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedNetlist {
    pub cell_name: String,
    pub nets: Vec<String>,
    pub devices: Vec<LvsDevice>,
    /// Per-net geometry slices `(layer, rect)` used by `rcx` for physical RC extraction.
    pub net_shapes: BTreeMap<String, Vec<(Sky130Layer, RectNm)>>,
    /// Per-net via/contact cut counts `(Licon, Mcon, Via1)`.
    pub net_vias: BTreeMap<String, (usize, usize, usize)>,
}

struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
        }
    }

    fn find(&mut self, x: usize) -> usize {
        if self.parent[x] != x {
            self.parent[x] = self.find(self.parent[x]);
        }
        self.parent[x]
    }

    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb {
            self.parent[rb] = ra;
        }
    }
}

#[derive(Debug, Clone)]
struct ConductiveShape {
    layer: Sky130Layer,
    rect: RectNm,
}

struct RawTransistor {
    channel: MosChannelType,
    gate_node: usize,
    term_a_node: usize,
    term_b_node: usize,
    w_nm: i32,
    l_nm: i32,
}

/// Extract transistors and connected conductive nets directly from a flat `LayoutCell`.
pub fn extract_layout_netlist(cell: &LayoutCell) -> ExtractedNetlist {
    let mut shapes: Vec<ConductiveShape> = Vec::new();
    let mut poly_indices: Vec<usize> = Vec::new();
    let mut diff_seg_indices: Vec<usize> = Vec::new();
    let mut li1_indices: Vec<usize> = Vec::new();
    let mut met1_indices: Vec<usize> = Vec::new();
    let mut met2_indices: Vec<usize> = Vec::new();

    let nwells: Vec<RectNm> = cell
        .rects
        .iter()
        .filter(|r| r.layer == Sky130Layer::Nwell)
        .map(|r| r.rect)
        .collect();
    let polys_raw: Vec<RectNm> = cell
        .rects
        .iter()
        .filter(|r| r.layer == Sky130Layer::Poly)
        .map(|r| r.rect)
        .collect();
    let diffs_raw: Vec<RectNm> = cell
        .rects
        .iter()
        .filter(|r| r.layer == Sky130Layer::Diff)
        .map(|r| r.rect)
        .collect();

    // 1. Register Poly, Li1, Met1, Met2 conductive shapes
    for lr in &cell.rects {
        match lr.layer {
            Sky130Layer::Poly => {
                poly_indices.push(shapes.len());
                shapes.push(ConductiveShape {
                    layer: lr.layer,
                    rect: lr.rect,
                });
            }
            Sky130Layer::Li1 => {
                li1_indices.push(shapes.len());
                shapes.push(ConductiveShape {
                    layer: lr.layer,
                    rect: lr.rect,
                });
            }
            Sky130Layer::Met1 => {
                met1_indices.push(shapes.len());
                shapes.push(ConductiveShape {
                    layer: lr.layer,
                    rect: lr.rect,
                });
            }
            Sky130Layer::Met2 => {
                met2_indices.push(shapes.len());
                shapes.push(ConductiveShape {
                    layer: lr.layer,
                    rect: lr.rect,
                });
            }
            _ => {}
        }
    }

    // 2. Split each Diff rectangle along intersecting Poly gates (`Diff \ Poly`)
    //    and collect MOSFET channels bridging adjacent diffusion segments.
    let mut raw_mos: Vec<RawTransistor> = Vec::new();
    for d in &diffs_raw {
        let mut cuts: Vec<(RectNm, usize)> = Vec::new();
        for (p_idx_pos, p_rect) in polys_raw.iter().enumerate() {
            if let Some(inter) = d.intersection(*p_rect) {
                cuts.push((inter, poly_indices[p_idx_pos]));
            }
        }
        if cuts.is_empty() {
            diff_seg_indices.push(shapes.len());
            shapes.push(ConductiveShape {
                layer: Sky130Layer::Diff,
                rect: *d,
            });
            continue;
        }

        // Determine gate orientation (vertical poly slicing horizontal diff along X)
        cuts.sort_by_key(|(r, _)| r.x0);
        let mut segs: Vec<(RectNm, usize)> = Vec::new();
        let mut cursor_x = d.x0;
        for (inter, _pnode) in &cuts {
            if inter.x0 > cursor_x {
                let r = RectNm::new(cursor_x, d.y0, inter.x0, d.y1);
                let idx = shapes.len();
                diff_seg_indices.push(idx);
                shapes.push(ConductiveShape {
                    layer: Sky130Layer::Diff,
                    rect: r,
                });
                segs.push((r, idx));
            }
            cursor_x = cursor_x.max(inter.x1);
        }
        if d.x1 > cursor_x {
            let r = RectNm::new(cursor_x, d.y0, d.x1, d.y1);
            let idx = shapes.len();
            diff_seg_indices.push(idx);
            shapes.push(ConductiveShape {
                layer: Sky130Layer::Diff,
                rect: r,
            });
            segs.push((r, idx));
        }

        for (inter, pnode) in cuts {
            let left_seg = segs.iter().find(|(r, _)| r.x1 == inter.x0);
            let right_seg = segs.iter().find(|(r, _)| r.x0 == inter.x1);
            if let (Some(&(_, l_node)), Some(&(_, r_node))) = (left_seg, right_seg) {
                let in_nwell = nwells.iter().any(|nw| nw.overlaps(inter));
                raw_mos.push(RawTransistor {
                    channel: if in_nwell {
                        MosChannelType::Pmos
                    } else {
                        MosChannelType::Nmos
                    },
                    gate_node: pnode,
                    term_a_node: l_node,
                    term_b_node: r_node,
                    w_nm: inter.height(),
                    l_nm: inter.width(),
                });
            }
        }
    }

    // 3. Build connectivity via Union-Find: same-layer touching shapes + vertical cuts
    let mut uf = UnionFind::new(shapes.len());

    for group in [
        &poly_indices,
        &diff_seg_indices,
        &li1_indices,
        &met1_indices,
        &met2_indices,
    ] {
        for i in 0..group.len() {
            for j in (i + 1)..group.len() {
                if shapes[group[i]]
                    .rect
                    .touches_or_overlaps(shapes[group[j]].rect)
                {
                    uf.union(group[i], group[j]);
                }
            }
        }
    }

    let mut via_cuts: Vec<(Sky130Layer, usize)> = Vec::new();
    for lr in &cell.rects {
        match lr.layer {
            Sky130Layer::Licon => {
                let li_hit: Vec<usize> = li1_indices
                    .iter()
                    .copied()
                    .filter(|&i| shapes[i].rect.overlaps(lr.rect))
                    .collect();
                let bot_hit: Vec<usize> = poly_indices
                    .iter()
                    .chain(diff_seg_indices.iter())
                    .copied()
                    .filter(|&i| shapes[i].rect.overlaps(lr.rect))
                    .collect();
                for &a in &li_hit {
                    for &b in &bot_hit {
                        uf.union(a, b);
                    }
                }
                if let Some(&anchor) = li_hit.first().or_else(|| bot_hit.first()) {
                    via_cuts.push((Sky130Layer::Licon, anchor));
                }
            }
            Sky130Layer::Mcon => {
                let li_hit: Vec<usize> = li1_indices
                    .iter()
                    .copied()
                    .filter(|&i| shapes[i].rect.overlaps(lr.rect))
                    .collect();
                let m1_hit: Vec<usize> = met1_indices
                    .iter()
                    .copied()
                    .filter(|&i| shapes[i].rect.overlaps(lr.rect))
                    .collect();
                for &a in &li_hit {
                    for &b in &m1_hit {
                        uf.union(a, b);
                    }
                }
                if let Some(&anchor) = m1_hit.first().or_else(|| li_hit.first()) {
                    via_cuts.push((Sky130Layer::Mcon, anchor));
                }
            }
            Sky130Layer::Via1 => {
                let m1_hit: Vec<usize> = met1_indices
                    .iter()
                    .copied()
                    .filter(|&i| shapes[i].rect.overlaps(lr.rect))
                    .collect();
                let m2_hit: Vec<usize> = met2_indices
                    .iter()
                    .copied()
                    .filter(|&i| shapes[i].rect.overlaps(lr.rect))
                    .collect();
                for &a in &m1_hit {
                    for &b in &m2_hit {
                        uf.union(a, b);
                    }
                }
                if let Some(&anchor) = m2_hit.first().or_else(|| m1_hit.first()) {
                    via_cuts.push((Sky130Layer::Via1, anchor));
                }
            }
            _ => {}
        }
    }

    // 4. Assign net names from labels; unlabeled islands get deterministic `net_N`
    let mut root_names: HashMap<usize, String> = HashMap::new();
    for lbl in &cell.labels {
        let target_layer = match lbl.layer {
            Sky130Layer::Met1Label => Sky130Layer::Met1,
            other => other,
        };
        if let Some((idx, _)) = shapes
            .iter()
            .enumerate()
            .find(|(_, s)| s.layer == target_layer && s.rect.contains_point(lbl.x_nm, lbl.y_nm))
        {
            let root = uf.find(idx);
            root_names.entry(root).or_insert_with(|| lbl.text.clone());
        }
    }

    let mut auto_idx = 0usize;
    let mut all_roots: BTreeSet<usize> = BTreeSet::new();
    for i in 0..shapes.len() {
        all_roots.insert(uf.find(i));
    }
    for root in &all_roots {
        if !root_names.contains_key(root) {
            root_names.insert(*root, format!("net_{auto_idx}"));
            auto_idx += 1;
        }
    }

    let mut net_shapes: BTreeMap<String, Vec<(Sky130Layer, RectNm)>> = BTreeMap::new();
    for (idx, s) in shapes.iter().enumerate() {
        let name = root_names[&uf.find(idx)].clone();
        net_shapes.entry(name).or_default().push((s.layer, s.rect));
    }

    let mut net_vias: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    for (vlayer, anchor) in via_cuts {
        let name = root_names[&uf.find(anchor)].clone();
        let entry = net_vias.entry(name).or_insert((0, 0, 0));
        match vlayer {
            Sky130Layer::Licon => entry.0 += 1,
            Sky130Layer::Mcon => entry.1 += 1,
            Sky130Layer::Via1 => entry.2 += 1,
            _ => {}
        }
    }

    let mut devices = Vec::with_capacity(raw_mos.len());
    for (i, m) in raw_mos.into_iter().enumerate() {
        let prefix = if m.channel == MosChannelType::Nmos {
            "MN"
        } else {
            "MP"
        };
        devices.push(LvsDevice {
            name: format!("{prefix}{i}"),
            channel: m.channel,
            gate: root_names[&uf.find(m.gate_node)].clone(),
            src: root_names[&uf.find(m.term_a_node)].clone(),
            drn: root_names[&uf.find(m.term_b_node)].clone(),
            w_nm: m.w_nm,
            l_nm: m.l_nm,
        });
    }

    let nets: Vec<String> = net_shapes.keys().cloned().collect();
    ExtractedNetlist {
        cell_name: cell.name.clone(),
        nets,
        devices,
        net_shapes,
        net_vias,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LvsOptions {
    /// Allowed relative W/L sizing discrepancy in percent (default 1.0%).
    pub size_tol_pct: f64,
}

impl Default for LvsOptions {
    fn default() -> Self {
        Self { size_tol_pct: 1.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LvsReport {
    pub cell_name: String,
    pub clean: bool,
    pub schematic_devices: usize,
    pub layout_devices: usize,
    pub matched_devices: usize,
    pub net_mapping: BTreeMap<String, String>,
    pub mismatches: Vec<String>,
}

fn size_matches(a: i32, b: i32, tol_pct: f64) -> bool {
    let denom = a.max(b).max(1) as f64;
    ((a - b).abs() as f64 / denom) * 100.0 <= tol_pct
}

/// Verify canonical netlist isomorphism between schematic and extracted layout.
pub fn run_lvs(
    schematic: &LvsSchematic,
    extracted: &ExtractedNetlist,
    opts: LvsOptions,
) -> LvsReport {
    let mut mismatches = Vec::new();

    if schematic.devices.len() != extracted.devices.len() {
        mismatches.push(format!(
            "device count mismatch: schematic has {}, layout extracted {}",
            schematic.devices.len(),
            extracted.devices.len()
        ));
    }

    let sch_n = schematic
        .devices
        .iter()
        .filter(|d| d.channel == MosChannelType::Nmos)
        .count();
    let ext_n = extracted
        .devices
        .iter()
        .filter(|d| d.channel == MosChannelType::Nmos)
        .count();
    if sch_n != ext_n {
        mismatches.push(format!(
            "NMOS count mismatch: schematic has {sch_n}, layout extracted {ext_n}"
        ));
    }

    let ext_net_set: BTreeSet<&str> = extracted.nets.iter().map(String::as_str).collect();
    let mut fixed_map: BTreeMap<String, String> = BTreeMap::new();
    for port in &schematic.ports {
        if ext_net_set.contains(port.as_str()) {
            fixed_map.insert(port.clone(), port.clone());
        } else {
            mismatches.push(format!(
                "schematic port '{port}' missing from extracted layout nets"
            ));
        }
    }

    if !mismatches.is_empty() {
        return LvsReport {
            cell_name: schematic.cell_name.clone(),
            clean: false,
            schematic_devices: schematic.devices.len(),
            layout_devices: extracted.devices.len(),
            matched_devices: 0,
            net_mapping: fixed_map,
            mismatches,
        };
    }

    // Collect unmapped internal schematic nets and unmapped internal layout nets
    let mut sch_internal: BTreeSet<String> = BTreeSet::new();
    for d in &schematic.devices {
        for n in [&d.gate, &d.src, &d.drn] {
            if !fixed_map.contains_key(n) {
                sch_internal.insert(n.clone());
            }
        }
    }
    let used_ext: BTreeSet<String> = fixed_map.values().cloned().collect();
    let mut ext_internal: Vec<String> = extracted
        .nets
        .iter()
        .filter(|n| !used_ext.contains(*n))
        .cloned()
        .collect();
    ext_internal.sort();
    let sch_internal_vec: Vec<String> = sch_internal.into_iter().collect();

    fn verify_mapping(
        sch_devs: &[LvsDevice],
        ext_devs: &[LvsDevice],
        map: &BTreeMap<String, String>,
        tol_pct: f64,
    ) -> bool {
        let mut used = vec![false; ext_devs.len()];
        for sd in sch_devs {
            let Some(mg) = map.get(&sd.gate) else {
                return false;
            };
            let Some(ms) = map.get(&sd.src) else {
                return false;
            };
            let Some(md) = map.get(&sd.drn) else {
                return false;
            };
            let mut found = false;
            for (ei, ed) in ext_devs.iter().enumerate() {
                if used[ei] || ed.channel != sd.channel {
                    continue;
                }
                if ed.gate != *mg {
                    continue;
                }
                let sd_match = (ed.src == *ms && ed.drn == *md) || (ed.src == *md && ed.drn == *ms);
                if !sd_match {
                    continue;
                }
                if size_matches(sd.w_nm, ed.w_nm, tol_pct)
                    && size_matches(sd.l_nm, ed.l_nm, tol_pct)
                {
                    used[ei] = true;
                    found = true;
                    break;
                }
            }
            if !found {
                return false;
            }
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn search_internal(
        idx: usize,
        sch_int: &[String],
        ext_int: &[String],
        ext_used: &mut [bool],
        map: &mut BTreeMap<String, String>,
        sch_devs: &[LvsDevice],
        ext_devs: &[LvsDevice],
        tol_pct: f64,
    ) -> bool {
        if idx == sch_int.len() {
            return verify_mapping(sch_devs, ext_devs, map, tol_pct);
        }
        for j in 0..ext_int.len() {
            if ext_used[j] {
                continue;
            }
            ext_used[j] = true;
            map.insert(sch_int[idx].clone(), ext_int[j].clone());
            if search_internal(
                idx + 1,
                sch_int,
                ext_int,
                ext_used,
                map,
                sch_devs,
                ext_devs,
                tol_pct,
            ) {
                return true;
            }
            map.remove(&sch_int[idx]);
            ext_used[j] = false;
        }
        false
    }

    let mut ext_used = vec![false; ext_internal.len()];
    let matched = search_internal(
        0,
        &sch_internal_vec,
        &ext_internal,
        &mut ext_used,
        &mut fixed_map,
        &schematic.devices,
        &extracted.devices,
        opts.size_tol_pct,
    );

    if !matched {
        mismatches.push(
            "topology or W/L sizing mismatch: no valid net/device isomorphism found between schematic and extracted layout".into()
        );
    }

    LvsReport {
        cell_name: schematic.cell_name.clone(),
        clean: matched,
        schematic_devices: schematic.devices.len(),
        layout_devices: extracted.devices.len(),
        matched_devices: if matched { schematic.devices.len() } else { 0 },
        net_mapping: fixed_map,
        mismatches,
    }
}

/// Golden schematic for `sky130_inv1`.
pub fn schematic_inv1(w_n_nm: i32, w_p_nm: i32, l_nm: i32) -> LvsSchematic {
    LvsSchematic {
        cell_name: "sky130_inv1".into(),
        ports: vec!["VDD".into(), "VSS".into(), "A".into(), "Y".into()],
        devices: vec![
            LvsDevice {
                name: "MN0".into(),
                channel: MosChannelType::Nmos,
                gate: "A".into(),
                src: "VSS".into(),
                drn: "Y".into(),
                w_nm: w_n_nm,
                l_nm,
            },
            LvsDevice {
                name: "MP0".into(),
                channel: MosChannelType::Pmos,
                gate: "A".into(),
                src: "VDD".into(),
                drn: "Y".into(),
                w_nm: w_p_nm,
                l_nm,
            },
        ],
    }
}

/// Golden schematic for `sky130_nand2`.
pub fn schematic_nand2(w_n_nm: i32, w_p_nm: i32, l_nm: i32) -> LvsSchematic {
    LvsSchematic {
        cell_name: "sky130_nand2".into(),
        ports: vec![
            "VDD".into(),
            "VSS".into(),
            "A".into(),
            "B".into(),
            "Y".into(),
        ],
        devices: vec![
            LvsDevice {
                name: "MN_A".into(),
                channel: MosChannelType::Nmos,
                gate: "A".into(),
                src: "VSS".into(),
                drn: "n_mid".into(),
                w_nm: w_n_nm,
                l_nm,
            },
            LvsDevice {
                name: "MN_B".into(),
                channel: MosChannelType::Nmos,
                gate: "B".into(),
                src: "n_mid".into(),
                drn: "Y".into(),
                w_nm: w_n_nm,
                l_nm,
            },
            LvsDevice {
                name: "MP_A".into(),
                channel: MosChannelType::Pmos,
                gate: "A".into(),
                src: "VDD".into(),
                drn: "Y".into(),
                w_nm: w_p_nm,
                l_nm,
            },
            LvsDevice {
                name: "MP_B".into(),
                channel: MosChannelType::Pmos,
                gate: "B".into(),
                src: "VDD".into(),
                drn: "Y".into(),
                w_nm: w_p_nm,
                l_nm,
            },
        ],
    }
}

/// Golden schematic for `sky130_nor2`.
pub fn schematic_nor2(w_n_nm: i32, w_p_nm: i32, l_nm: i32) -> LvsSchematic {
    LvsSchematic {
        cell_name: "sky130_nor2".into(),
        ports: vec![
            "VDD".into(),
            "VSS".into(),
            "A".into(),
            "B".into(),
            "Y".into(),
        ],
        devices: vec![
            LvsDevice {
                name: "MN_A".into(),
                channel: MosChannelType::Nmos,
                gate: "A".into(),
                src: "VSS".into(),
                drn: "Y".into(),
                w_nm: w_n_nm,
                l_nm,
            },
            LvsDevice {
                name: "MN_B".into(),
                channel: MosChannelType::Nmos,
                gate: "B".into(),
                src: "VSS".into(),
                drn: "Y".into(),
                w_nm: w_n_nm,
                l_nm,
            },
            LvsDevice {
                name: "MP_A".into(),
                channel: MosChannelType::Pmos,
                gate: "A".into(),
                src: "VDD".into(),
                drn: "p_mid".into(),
                w_nm: w_p_nm,
                l_nm,
            },
            LvsDevice {
                name: "MP_B".into(),
                channel: MosChannelType::Pmos,
                gate: "B".into(),
                src: "p_mid".into(),
                drn: "Y".into(),
                w_nm: w_p_nm,
                l_nm,
            },
        ],
    }
}

/// Golden schematic for hierarchical 2-stage buffer `sky130_buf2`.
pub fn schematic_buf2(w_n_nm: i32, w_p_nm: i32, l_nm: i32) -> LvsSchematic {
    LvsSchematic {
        cell_name: "sky130_buf2".into(),
        ports: vec!["VDD".into(), "VSS".into(), "A".into(), "Y".into()],
        devices: vec![
            LvsDevice {
                name: "MN0".into(),
                channel: MosChannelType::Nmos,
                gate: "A".into(),
                src: "VSS".into(),
                drn: "mid".into(),
                w_nm: w_n_nm,
                l_nm,
            },
            LvsDevice {
                name: "MP0".into(),
                channel: MosChannelType::Pmos,
                gate: "A".into(),
                src: "VDD".into(),
                drn: "mid".into(),
                w_nm: w_p_nm,
                l_nm,
            },
            LvsDevice {
                name: "MN1".into(),
                channel: MosChannelType::Nmos,
                gate: "mid".into(),
                src: "VSS".into(),
                drn: "Y".into(),
                w_nm: w_n_nm,
                l_nm,
            },
            LvsDevice {
                name: "MP1".into(),
                channel: MosChannelType::Pmos,
                gate: "mid".into(),
                src: "VDD".into(),
                drn: "Y".into(),
                w_nm: w_p_nm,
                l_nm,
            },
        ],
    }
}

/// Golden schematic for hierarchical 2-input AND `sky130_and2` (NAND2 + INV1).
pub fn schematic_and2(w_n_nm: i32, w_p_nm: i32, l_nm: i32) -> LvsSchematic {
    LvsSchematic {
        cell_name: "sky130_and2".into(),
        ports: vec![
            "VDD".into(),
            "VSS".into(),
            "A".into(),
            "B".into(),
            "Y".into(),
        ],
        devices: vec![
            LvsDevice {
                name: "MN0".into(),
                channel: MosChannelType::Nmos,
                gate: "A".into(),
                src: "VSS".into(),
                drn: "n_ser".into(),
                w_nm: w_n_nm,
                l_nm,
            },
            LvsDevice {
                name: "MN1".into(),
                channel: MosChannelType::Nmos,
                gate: "B".into(),
                src: "n_ser".into(),
                drn: "n_nand".into(),
                w_nm: w_n_nm,
                l_nm,
            },
            LvsDevice {
                name: "MP0".into(),
                channel: MosChannelType::Pmos,
                gate: "A".into(),
                src: "VDD".into(),
                drn: "n_nand".into(),
                w_nm: w_p_nm,
                l_nm,
            },
            LvsDevice {
                name: "MP1".into(),
                channel: MosChannelType::Pmos,
                gate: "B".into(),
                src: "VDD".into(),
                drn: "n_nand".into(),
                w_nm: w_p_nm,
                l_nm,
            },
            LvsDevice {
                name: "MN2".into(),
                channel: MosChannelType::Nmos,
                gate: "n_nand".into(),
                src: "VSS".into(),
                drn: "Y".into(),
                w_nm: w_n_nm,
                l_nm,
            },
            LvsDevice {
                name: "MP2".into(),
                channel: MosChannelType::Pmos,
                gate: "n_nand".into(),
                src: "VDD".into(),
                drn: "Y".into(),
                w_nm: w_p_nm,
                l_nm,
            },
        ],
    }
}

/// Golden schematic for hierarchical 2-input OR `sky130_or2` (NOR2 + INV1).
pub fn schematic_or2(w_n_nm: i32, w_p_nm: i32, l_nm: i32) -> LvsSchematic {
    LvsSchematic {
        cell_name: "sky130_or2".into(),
        ports: vec![
            "VDD".into(),
            "VSS".into(),
            "A".into(),
            "B".into(),
            "Y".into(),
        ],
        devices: vec![
            LvsDevice {
                name: "MN0".into(),
                channel: MosChannelType::Nmos,
                gate: "A".into(),
                src: "VSS".into(),
                drn: "n_nor".into(),
                w_nm: w_n_nm,
                l_nm,
            },
            LvsDevice {
                name: "MN1".into(),
                channel: MosChannelType::Nmos,
                gate: "B".into(),
                src: "VSS".into(),
                drn: "n_nor".into(),
                w_nm: w_n_nm,
                l_nm,
            },
            LvsDevice {
                name: "MP0".into(),
                channel: MosChannelType::Pmos,
                gate: "A".into(),
                src: "VDD".into(),
                drn: "p_ser".into(),
                w_nm: w_p_nm,
                l_nm,
            },
            LvsDevice {
                name: "MP1".into(),
                channel: MosChannelType::Pmos,
                gate: "B".into(),
                src: "p_ser".into(),
                drn: "n_nor".into(),
                w_nm: w_p_nm,
                l_nm,
            },
            LvsDevice {
                name: "MN2".into(),
                channel: MosChannelType::Nmos,
                gate: "n_nor".into(),
                src: "VSS".into(),
                drn: "Y".into(),
                w_nm: w_n_nm,
                l_nm,
            },
            LvsDevice {
                name: "MP2".into(),
                channel: MosChannelType::Pmos,
                gate: "n_nor".into(),
                src: "VDD".into(),
                drn: "Y".into(),
                w_nm: w_p_nm,
                l_nm,
            },
        ],
    }
}

/// Golden schematic for hierarchical 3-stage inverter chain `sky130_inv3_chain`.
pub fn schematic_inv3_chain(w_n_nm: i32, w_p_nm: i32, l_nm: i32) -> LvsSchematic {
    LvsSchematic {
        cell_name: "sky130_inv3_chain".into(),
        ports: vec!["VDD".into(), "VSS".into(), "A".into(), "Y".into()],
        devices: vec![
            LvsDevice {
                name: "MN0".into(),
                channel: MosChannelType::Nmos,
                gate: "A".into(),
                src: "VSS".into(),
                drn: "n1".into(),
                w_nm: w_n_nm,
                l_nm,
            },
            LvsDevice {
                name: "MP0".into(),
                channel: MosChannelType::Pmos,
                gate: "A".into(),
                src: "VDD".into(),
                drn: "n1".into(),
                w_nm: w_p_nm,
                l_nm,
            },
            LvsDevice {
                name: "MN1".into(),
                channel: MosChannelType::Nmos,
                gate: "n1".into(),
                src: "VSS".into(),
                drn: "n2".into(),
                w_nm: w_n_nm,
                l_nm,
            },
            LvsDevice {
                name: "MP1".into(),
                channel: MosChannelType::Pmos,
                gate: "n1".into(),
                src: "VDD".into(),
                drn: "n2".into(),
                w_nm: w_p_nm,
                l_nm,
            },
            LvsDevice {
                name: "MN2".into(),
                channel: MosChannelType::Nmos,
                gate: "n2".into(),
                src: "VSS".into(),
                drn: "Y".into(),
                w_nm: w_n_nm,
                l_nm,
            },
            LvsDevice {
                name: "MP2".into(),
                channel: MosChannelType::Pmos,
                gate: "n2".into(),
                src: "VDD".into(),
                drn: "Y".into(),
                w_nm: w_p_nm,
                l_nm,
            },
        ],
    }
}

#[cfg(test)]
mod track4b_multicell_tests {
    use super::*;
    use crate::gdsii::{build_fabrication_bundle, read_gdsii};
    use crate::layout::{
        build_sky130_and2_library, build_sky130_inv3_chain_library, build_sky130_or2_library,
    };

    #[test]
    fn multicell_and2_or2_inv3_pass_drc_lvs_rcx_and_gds_roundtrip() {
        let cases = vec![
            (
                "sky130_and2",
                build_sky130_and2_library(420, 840, 150),
                schematic_and2(420, 840, 150),
            ),
            (
                "sky130_or2",
                build_sky130_or2_library(420, 840, 150),
                schematic_or2(420, 840, 150),
            ),
            (
                "sky130_inv3_chain",
                build_sky130_inv3_chain_library(480, 960, 150),
                schematic_inv3_chain(480, 960, 150),
            ),
        ];
        for (top, lib, sch) in cases {
            let bundle = build_fabrication_bundle(&lib, top, &sch).expect("bundle");
            assert!(
                bundle.drc.clean,
                "{top} DRC failed: {:?}",
                bundle.drc.violations
            );
            assert!(
                bundle.lvs.clean,
                "{top} LVS failed: {:?}",
                bundle.lvs.mismatches
            );
            assert!(bundle.signoff_pass, "{top} signoff failed");
            assert_eq!(
                bundle.lvs.matched_devices, 6,
                "{top} expected 6 matched FETs"
            );
            assert!(bundle.rcx.total_capacitance_ff > 0.0);
            let parsed = read_gdsii(&bundle.gdsii_bytes).expect("gds roundtrip");
            assert_eq!(
                parsed.cells.len(),
                lib.cells.len(),
                "{top} cell count mismatch"
            );
        }
    }
}
