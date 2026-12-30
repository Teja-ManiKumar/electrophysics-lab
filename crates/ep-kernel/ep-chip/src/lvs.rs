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
    /// Per-net upper-metal via cut counts `(Via2, Via3)` (Wave 10C Met1-Met4 stack).
    #[serde(default)]
    pub net_upper_vias: BTreeMap<String, (usize, usize)>,
    /// Per-net top-metal Via4 cut counts (V2-1.1 Met1-Met5 stack).
    #[serde(default)]
    pub net_top_via4: BTreeMap<String, usize>,
    /// Distinct labels colliding on the same electrical net (e.g. shorted VDD/VSS rails).
    #[serde(default)]
    pub shorted_labels: Vec<(String, String)>,
    /// Contact/via cuts missing either their lower or upper conductive landing layer.
    #[serde(default)]
    pub orphaned_vias: usize,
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
    let mut met3_indices: Vec<usize> = Vec::new();
    let mut met4_indices: Vec<usize> = Vec::new();
    let mut met5_indices: Vec<usize> = Vec::new();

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
            Sky130Layer::Met3 => {
                met3_indices.push(shapes.len());
                shapes.push(ConductiveShape {
                    layer: lr.layer,
                    rect: lr.rect,
                });
            }
            Sky130Layer::Met4 => {
                met4_indices.push(shapes.len());
                shapes.push(ConductiveShape {
                    layer: lr.layer,
                    rect: lr.rect,
                });
            }
            Sky130Layer::Met5 => {
                met5_indices.push(shapes.len());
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
        &met3_indices,
        &met4_indices,
        &met5_indices,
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
    let mut orphaned_vias: usize = 0;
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
                if li_hit.is_empty() || bot_hit.is_empty() {
                    orphaned_vias += 1;
                } else if let Some(&anchor) = li_hit.first() {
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
                if li_hit.is_empty() || m1_hit.is_empty() {
                    orphaned_vias += 1;
                } else if let Some(&anchor) = m1_hit.first() {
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
                if m1_hit.is_empty() || m2_hit.is_empty() {
                    orphaned_vias += 1;
                } else if let Some(&anchor) = m2_hit.first() {
                    via_cuts.push((Sky130Layer::Via1, anchor));
                }
            }
            Sky130Layer::Via2 => {
                let m2_hit: Vec<usize> = met2_indices
                    .iter()
                    .copied()
                    .filter(|&i| shapes[i].rect.overlaps(lr.rect))
                    .collect();
                let m3_hit: Vec<usize> = met3_indices
                    .iter()
                    .copied()
                    .filter(|&i| shapes[i].rect.overlaps(lr.rect))
                    .collect();
                for &a in &m2_hit {
                    for &b in &m3_hit {
                        uf.union(a, b);
                    }
                }
                if m2_hit.is_empty() || m3_hit.is_empty() {
                    orphaned_vias += 1;
                } else if let Some(&anchor) = m3_hit.first() {
                    via_cuts.push((Sky130Layer::Via2, anchor));
                }
            }
            Sky130Layer::Via3 => {
                let m3_hit: Vec<usize> = met3_indices
                    .iter()
                    .copied()
                    .filter(|&i| shapes[i].rect.overlaps(lr.rect))
                    .collect();
                let m4_hit: Vec<usize> = met4_indices
                    .iter()
                    .copied()
                    .filter(|&i| shapes[i].rect.overlaps(lr.rect))
                    .collect();
                for &a in &m3_hit {
                    for &b in &m4_hit {
                        uf.union(a, b);
                    }
                }
                if m3_hit.is_empty() || m4_hit.is_empty() {
                    orphaned_vias += 1;
                } else if let Some(&anchor) = m4_hit.first() {
                    via_cuts.push((Sky130Layer::Via3, anchor));
                }
            }
            Sky130Layer::Via4 => {
                let m4_hit: Vec<usize> = met4_indices
                    .iter()
                    .copied()
                    .filter(|&i| shapes[i].rect.overlaps(lr.rect))
                    .collect();
                let m5_hit: Vec<usize> = met5_indices
                    .iter()
                    .copied()
                    .filter(|&i| shapes[i].rect.overlaps(lr.rect))
                    .collect();
                for &a in &m4_hit {
                    for &b in &m5_hit {
                        uf.union(a, b);
                    }
                }
                if m4_hit.is_empty() || m5_hit.is_empty() {
                    orphaned_vias += 1;
                } else if let Some(&anchor) = m5_hit.first() {
                    via_cuts.push((Sky130Layer::Via4, anchor));
                }
            }
            _ => {}
        }
    }

    // 4. Assign net names from labels; unlabeled islands get deterministic `net_N`
    let mut root_names: HashMap<usize, String> = HashMap::new();
    let mut root_all_labels: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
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
            root_all_labels
                .entry(root)
                .or_default()
                .insert(lbl.text.clone());
        }
    }

    let mut shorted_labels: Vec<(String, String)> = Vec::new();
    for labels in root_all_labels.values() {
        if labels.len() >= 2 {
            let list: Vec<&String> = labels.iter().collect();
            for (i, a) in list.iter().enumerate() {
                for b in list.iter().skip(i + 1) {
                    let pair = ((*a).clone(), (*b).clone());
                    if !shorted_labels.contains(&pair) {
                        shorted_labels.push(pair);
                    }
                }
            }
        }
    }
    shorted_labels.sort();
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
    let mut net_upper_vias: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut net_top_via4: BTreeMap<String, usize> = BTreeMap::new();
    for (vlayer, anchor) in via_cuts {
        let name = root_names[&uf.find(anchor)].clone();
        match vlayer {
            Sky130Layer::Licon => net_vias.entry(name).or_insert((0, 0, 0)).0 += 1,
            Sky130Layer::Mcon => net_vias.entry(name).or_insert((0, 0, 0)).1 += 1,
            Sky130Layer::Via1 => net_vias.entry(name).or_insert((0, 0, 0)).2 += 1,
            Sky130Layer::Via2 => net_upper_vias.entry(name).or_insert((0, 0)).0 += 1,
            Sky130Layer::Via3 => net_upper_vias.entry(name).or_insert((0, 0)).1 += 1,
            Sky130Layer::Via4 => *net_top_via4.entry(name).or_insert(0) += 1,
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
        net_upper_vias,
        net_top_via4,
        shorted_labels,
        orphaned_vias,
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

/// Verify canonical netlist isomorphism between schematic and extracted layout
/// via Weisfeiler-Lehman bipartite color refinement + individualization-refinement.
pub fn run_lvs(
    schematic: &LvsSchematic,
    extracted: &ExtractedNetlist,
    opts: LvsOptions,
) -> LvsReport {
    let mut mismatches = Vec::new();

    for (a, b) in &extracted.shorted_labels {
        mismatches.push(format!(
            "shorted net labels detected: '{a}' is electrically shorted to '{b}'"
        ));
    }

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

    // Collect all active schematic and extracted nets participating in ports or devices.
    let mut sch_net_set: BTreeSet<String> = fixed_map.keys().cloned().collect();
    for d in &schematic.devices {
        sch_net_set.insert(d.gate.clone());
        sch_net_set.insert(d.src.clone());
        sch_net_set.insert(d.drn.clone());
    }
    let mut ext_net_active: BTreeSet<String> = fixed_map.values().cloned().collect();
    for d in &extracted.devices {
        ext_net_active.insert(d.gate.clone());
        ext_net_active.insert(d.src.clone());
        ext_net_active.insert(d.drn.clone());
    }

    let sch_nets: Vec<String> = sch_net_set.into_iter().collect();
    let ext_nets: Vec<String> = ext_net_active.into_iter().collect();

    if sch_nets.len() != ext_nets.len() {
        mismatches.push(format!(
            "active net count mismatch: schematic has {}, layout extracted {}",
            sch_nets.len(),
            ext_nets.len()
        ));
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

    let sch_idx: HashMap<&str, usize> = sch_nets
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();
    let ext_idx: HashMap<&str, usize> = ext_nets
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();

    struct IdxDev {
        channel: u8,
        gate: usize,
        src: usize,
        drn: usize,
        w_nm: i32,
        l_nm: i32,
    }

    let build_idx_devs = |devs: &[LvsDevice], imap: &HashMap<&str, usize>| -> Vec<IdxDev> {
        devs.iter()
            .map(|d| IdxDev {
                channel: if d.channel == MosChannelType::Nmos {
                    0
                } else {
                    1
                },
                gate: imap[d.gate.as_str()],
                src: imap[d.src.as_str()],
                drn: imap[d.drn.as_str()],
                w_nm: d.w_nm,
                l_nm: d.l_nm,
            })
            .collect()
    };

    let s_devs = build_idx_devs(&schematic.devices, &sch_idx);
    let e_devs = build_idx_devs(&extracted.devices, &ext_idx);
    let n_nets = sch_nets.len();

    // Precompute per-net incident device lists `(dev_idx, role)` where role 0=G, 1=S/D.
    let build_inc = |devs: &[IdxDev]| -> Vec<Vec<(usize, u8)>> {
        let mut inc = vec![Vec::new(); n_nets];
        for (di, d) in devs.iter().enumerate() {
            inc[d.gate].push((di, 0));
            inc[d.src].push((di, 1));
            inc[d.drn].push((di, 1));
        }
        inc
    };
    let s_inc = build_inc(&s_devs);
    let e_inc = build_inc(&e_devs);

    fn verify_indexed_bijection(
        s_devs: &[IdxDev],
        e_devs: &[IdxDev],
        perm: &[usize],
        tol_pct: f64,
    ) -> bool {
        let mut buckets: HashMap<(u8, usize, usize, usize), Vec<usize>> =
            HashMap::with_capacity(e_devs.len());
        for (ei, ed) in e_devs.iter().enumerate() {
            let (t0, t1) = if ed.src <= ed.drn {
                (ed.src, ed.drn)
            } else {
                (ed.drn, ed.src)
            };
            buckets
                .entry((ed.channel, ed.gate, t0, t1))
                .or_default()
                .push(ei);
        }
        let mut used = vec![false; e_devs.len()];
        for sd in s_devs {
            let mg = perm[sd.gate];
            let ms = perm[sd.src];
            let md = perm[sd.drn];
            let (t0, t1) = if ms <= md { (ms, md) } else { (md, ms) };
            let Some(cands) = buckets.get(&(sd.channel, mg, t0, t1)) else {
                return false;
            };
            let mut matched = false;
            for &ei in cands {
                if !used[ei]
                    && size_matches(sd.w_nm, e_devs[ei].w_nm, tol_pct)
                    && size_matches(sd.l_nm, e_devs[ei].l_nm, tol_pct)
                {
                    used[ei] = true;
                    matched = true;
                    break;
                }
            }
            if !matched {
                return false;
            }
        }
        true
    }

    type DevSig = (u8, usize, usize, usize);
    type NetSig = (usize, Vec<(u8, DevSig)>);

    fn refine_colors(
        s_col: &mut [usize],
        e_col: &mut [usize],
        s_devs: &[IdxDev],
        e_devs: &[IdxDev],
        s_inc: &[Vec<(usize, u8)>],
        e_inc: &[Vec<(usize, u8)>],
    ) -> Option<usize> {
        let n = s_col.len();
        let mut prev_classes = 0usize;
        for _round in 0..(n + 2) {
            let s_dsig: Vec<DevSig> = s_devs
                .iter()
                .map(|d| {
                    let cs = s_col[d.src];
                    let cd = s_col[d.drn];
                    (d.channel, s_col[d.gate], cs.min(cd), cs.max(cd))
                })
                .collect();
            let e_dsig: Vec<DevSig> = e_devs
                .iter()
                .map(|d| {
                    let cs = e_col[d.src];
                    let cd = e_col[d.drn];
                    (d.channel, e_col[d.gate], cs.min(cd), cs.max(cd))
                })
                .collect();

            let mut sig_to_id: BTreeMap<NetSig, usize> = BTreeMap::new();
            let mut next_s = vec![0usize; n];
            let mut next_e = vec![0usize; n];

            for u in 0..n {
                let mut nbrs: Vec<(u8, DevSig)> = s_inc[u]
                    .iter()
                    .map(|&(di, role)| (role, s_dsig[di]))
                    .collect();
                nbrs.sort_unstable();
                let key = (s_col[u], nbrs);
                let next_id = sig_to_id.len();
                let id = *sig_to_id.entry(key).or_insert(next_id);
                next_s[u] = id;
            }
            for u in 0..n {
                let mut nbrs: Vec<(u8, DevSig)> = e_inc[u]
                    .iter()
                    .map(|&(di, role)| (role, e_dsig[di]))
                    .collect();
                nbrs.sort_unstable();
                let key = (e_col[u], nbrs);
                let &id = sig_to_id.get(&key)?;
                next_e[u] = id;
            }

            let num_classes = sig_to_id.len();
            let mut s_counts = vec![0usize; num_classes];
            let mut e_counts = vec![0usize; num_classes];
            for &c in &next_s {
                s_counts[c] += 1;
            }
            for &c in &next_e {
                e_counts[c] += 1;
            }
            if s_counts != e_counts {
                return None;
            }

            s_col.copy_from_slice(&next_s);
            e_col.copy_from_slice(&next_e);
            if num_classes == prev_classes || num_classes == n {
                return Some(num_classes);
            }
            prev_classes = num_classes;
        }
        Some(prev_classes)
    }

    #[allow(clippy::too_many_arguments)]
    fn solve_iso(
        mut s_col: Vec<usize>,
        mut e_col: Vec<usize>,
        s_devs: &[IdxDev],
        e_devs: &[IdxDev],
        s_inc: &[Vec<(usize, u8)>],
        e_inc: &[Vec<(usize, u8)>],
        tol_pct: f64,
        budget: &mut usize,
    ) -> Option<Vec<usize>> {
        if *budget == 0 {
            return None;
        }
        *budget -= 1;

        let num_classes = refine_colors(&mut s_col, &mut e_col, s_devs, e_devs, s_inc, e_inc)?;
        let n = s_col.len();
        if num_classes == n {
            let mut e_by_col = vec![0usize; n];
            for (ei, &c) in e_col.iter().enumerate() {
                e_by_col[c] = ei;
            }
            let perm: Vec<usize> = s_col.iter().map(|&c| e_by_col[c]).collect();
            return if verify_indexed_bijection(s_devs, e_devs, &perm, tol_pct) {
                Some(perm)
            } else {
                None
            };
        }

        // Branch on the smallest non-singleton color class (MRV individualization).
        let mut s_groups: Vec<Vec<usize>> = vec![Vec::new(); num_classes];
        let mut e_groups: Vec<Vec<usize>> = vec![Vec::new(); num_classes];
        for (i, &c) in s_col.iter().enumerate() {
            s_groups[c].push(i);
        }
        for (i, &c) in e_col.iter().enumerate() {
            e_groups[c].push(i);
        }

        let target_c = (0..num_classes)
            .filter(|&c| s_groups[c].len() >= 2)
            .min_by_key(|&c| s_groups[c].len())?;

        let s_pick = s_groups[target_c][0];
        let fresh_col = num_classes;
        for &e_cand in &e_groups[target_c] {
            let mut ns = s_col.clone();
            let mut ne = e_col.clone();
            ns[s_pick] = fresh_col;
            ne[e_cand] = fresh_col;
            if let Some(perm) = solve_iso(ns, ne, s_devs, e_devs, s_inc, e_inc, tol_pct, budget) {
                return Some(perm);
            }
        }
        None
    }

    // Seed initial colors: 0 for unmapped internal nets, unique 1..=P for fixed ports.
    let mut s_col = vec![0usize; n_nets];
    let mut e_col = vec![0usize; n_nets];
    for (next_port_col, (sp, ep)) in (1usize..).zip(fixed_map.iter()) {
        s_col[sch_idx[sp.as_str()]] = next_port_col;
        e_col[ext_idx[ep.as_str()]] = next_port_col;
    }

    let mut budget = 4_096usize;
    if let Some(perm) = solve_iso(
        s_col,
        e_col,
        &s_devs,
        &e_devs,
        &s_inc,
        &e_inc,
        opts.size_tol_pct,
        &mut budget,
    ) {
        let mut full_map = BTreeMap::new();
        for (si, &ei) in perm.iter().enumerate() {
            full_map.insert(sch_nets[si].clone(), ext_nets[ei].clone());
        }
        LvsReport {
            cell_name: schematic.cell_name.clone(),
            clean: true,
            schematic_devices: schematic.devices.len(),
            layout_devices: extracted.devices.len(),
            matched_devices: schematic.devices.len(),
            net_mapping: full_map,
            mismatches: Vec::new(),
        }
    } else {
        mismatches.push(
            "no valid topological net mapping matches schematic and extracted MOSFETs (within W/L tolerance)"
                .into(),
        );
        LvsReport {
            cell_name: schematic.cell_name.clone(),
            clean: false,
            schematic_devices: schematic.devices.len(),
            layout_devices: extracted.devices.len(),
            matched_devices: 0,
            net_mapping: fixed_map,
            mismatches,
        }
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

/// Section 3.1.3 — Adversarial Physical Layout Topology Audit Report.
/// Flags floating N-wells (missing `Tap` + `Licon` tie to power), shorted `VDD`/`VSS`
/// power rails, colliding net labels, and orphaned/incomplete via stacks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutTopologyAudit {
    pub cell_name: String,
    pub clean: bool,
    pub nwell_islands: usize,
    pub floating_nwells: usize,
    pub shorted_power_rails: bool,
    pub shorted_label_pairs: Vec<(String, String)>,
    pub orphaned_vias: usize,
    pub findings: Vec<String>,
}

/// Audit a flat `LayoutCell` and its `ExtractedNetlist` for adversarial physical defects:
/// floating N-well islands, shorted power rails (`VDD`/`VSS`/`GND`), colliding labels,
/// and orphaned via cuts missing top or bottom metal landing pads.
pub fn audit_layout_topology(
    cell: &LayoutCell,
    extracted: &ExtractedNetlist,
) -> LayoutTopologyAudit {
    let mut findings = Vec::new();

    // 1. Merge touching/overlapping Nwell rectangles into electrical Nwell islands
    let nwells: Vec<RectNm> = cell
        .rects
        .iter()
        .filter(|r| r.layer == Sky130Layer::Nwell)
        .map(|r| r.rect)
        .collect();
    let taps: Vec<RectNm> = cell
        .rects
        .iter()
        .filter(|r| r.layer == Sky130Layer::Tap)
        .map(|r| r.rect)
        .collect();
    let licons: Vec<RectNm> = cell
        .rects
        .iter()
        .filter(|r| r.layer == Sky130Layer::Licon)
        .map(|r| r.rect)
        .collect();

    let mut nw_uf = UnionFind::new(nwells.len());
    for i in 0..nwells.len() {
        for j in (i + 1)..nwells.len() {
            if nwells[i].touches_or_overlaps(nwells[j]) {
                nw_uf.union(i, j);
            }
        }
    }
    let mut islands: BTreeMap<usize, Vec<RectNm>> = BTreeMap::new();
    for (i, &rect) in nwells.iter().enumerate() {
        islands.entry(nw_uf.find(i)).or_default().push(rect);
    }

    let mut floating_nwells = 0usize;
    for (island_idx, rects) in islands.values().enumerate() {
        // An N-well island is properly tied only if it contains a Tap contacted by a Licon
        let has_contacted_tap = rects.iter().any(|nw| {
            taps.iter()
                .any(|tap| nw.overlaps(*tap) && licons.iter().any(|lic| tap.overlaps(*lic)))
        });
        if !has_contacted_tap {
            floating_nwells += 1;
            findings.push(format!(
                "floating N-well island #{island_idx}: no contacted Tap tie found"
            ));
        }
    }

    // 2. Detect shorted power rails and colliding net labels
    let is_pwr = |s: &str| matches!(s, "VDD" | "VPWR" | "VCC");
    let is_gnd = |s: &str| matches!(s, "VSS" | "VGND" | "GND");
    let mut shorted_power_rails = false;
    for (a, b) in &extracted.shorted_labels {
        if (is_pwr(a) && is_gnd(b)) || (is_gnd(a) && is_pwr(b)) {
            shorted_power_rails = true;
            findings.push(format!("shorted power rails: '{a}' shorted to '{b}'"));
        } else {
            findings.push(format!("shorted net labels: '{a}' shorted to '{b}'"));
        }
    }

    // 3. Report orphaned contact/via cuts
    if extracted.orphaned_vias > 0 {
        findings.push(format!(
            "{} orphaned contact/via cut(s) missing lower or upper metal landing pad",
            extracted.orphaned_vias
        ));
    }

    let clean = floating_nwells == 0
        && !shorted_power_rails
        && extracted.shorted_labels.is_empty()
        && extracted.orphaned_vias == 0;

    LayoutTopologyAudit {
        cell_name: cell.name.clone(),
        clean,
        nwell_islands: islands.len(),
        floating_nwells,
        shorted_power_rails,
        shorted_label_pairs: extracted.shorted_labels.clone(),
        orphaned_vias: extracted.orphaned_vias,
        findings,
    }
}

// ============================================================================
// TODO V3-046 — Multi-Device Polygon-Connectivity Extractor, Series/Parallel
// Reduction, Hierarchical Bottom-Up 1-WL + Backtracking LVS & Diagnostics
// ============================================================================

use crate::alu_pnr::{
    alu_cell_height_nm, alu_cell_pin_offsets, alu_cell_width_nm, alu_std_cell_masters,
    build_sky130_well_tap, StdCellKind,
};
use crate::drc_geometry::{BBoxNm, OrthoRegion, RTreeNm};
use ep_circuit::foundry_models::{
    lookup_foundry_device, FoundryDeviceClass, FoundryPdk, GF180MCU_FAMILIES, SKY130A_FAMILIES,
};

/// Primitive device class for multi-device foundry LVS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LvsPrimitiveKind {
    Mosfet,
    Bjt,
    Resistor,
    Capacitor,
    Diode,
}

/// Canonical foundry LVS family descriptor backed directly by `ep-circuit::foundry_models`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundryLvsFamilySpec {
    pub family: String,
    pub pdk: String,
    pub kind: LvsPrimitiveKind,
    pub primary_param: f64,
}

/// Return all 29 SKY130A + 11 GF180MCU foundry LVS device family descriptors.
pub fn foundry_lvs_device_families() -> Vec<FoundryLvsFamilySpec> {
    SKY130A_FAMILIES
        .iter()
        .chain(GF180MCU_FAMILIES.iter())
        .map(|spec| {
            let kind = match spec.class {
                FoundryDeviceClass::Nfet
                | FoundryDeviceClass::Pfet
                | FoundryDeviceClass::EsdNfet
                | FoundryDeviceClass::SpecialSonos => LvsPrimitiveKind::Mosfet,
                FoundryDeviceClass::Npn | FoundryDeviceClass::Pnp => LvsPrimitiveKind::Bjt,
                FoundryDeviceClass::Diode => LvsPrimitiveKind::Diode,
                FoundryDeviceClass::CapMim
                | FoundryDeviceClass::CapVpp
                | FoundryDeviceClass::CapVaractor => LvsPrimitiveKind::Capacitor,
                FoundryDeviceClass::Resistor => LvsPrimitiveKind::Resistor,
            };
            let pdk = match spec.pdk {
                FoundryPdk::Sky130a => "SKY130A",
                FoundryPdk::Gf180mcu => "GF180MCU",
            };
            FoundryLvsFamilySpec {
                family: spec.family.to_string(),
                pdk: pdk.to_string(),
                kind,
                primary_param: spec.primary_param,
            }
        })
        .collect()
}

/// Optional recognition marker classifying multi-voltage, LVT/HVT, resistor,
/// varactor, VPP cap, diode, ESD, SRAM, SONOS, or BJT layout regions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceMarker {
    pub bbox_nm: BBoxNm,
    pub family: String,
    #[serde(default)]
    pub sheet_r_ohm_sq: Option<f64>,
    #[serde(default)]
    pub cap_ff_per_um2: Option<f64>,
}

/// Multi-device extracted primitive or verified black-box subcircuit instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ExtractedDeviceKind {
    Mosfet {
        channel: MosChannelType,
        family: String,
        gate: String,
        src: String,
        drn: String,
        bulk: String,
        w_nm: i64,
        l_nm: i64,
        as_nm2: i128,
        ad_nm2: i128,
        ps_nm: i64,
        pd_nm: i64,
        fingers: usize,
    },
    Bjt {
        is_pnp: bool,
        family: String,
        collector: String,
        base: String,
        emitter: String,
        emitter_area_nm2: i128,
    },
    Resistor {
        family: String,
        p: String,
        n: String,
        length_nm: i64,
        width_nm: i64,
        r_ohm: f64,
    },
    Capacitor {
        family: String,
        p: String,
        n: String,
        area_nm2: i128,
        c_ff: f64,
    },
    Diode {
        family: String,
        anode: String,
        cathode: String,
        area_nm2: i128,
        perim_nm: i64,
    },
    Subckt {
        cell_name: String,
        ports: BTreeMap<String, String>,
    },
}

impl ExtractedDeviceKind {
    fn family_key(&self) -> String {
        match self {
            Self::Mosfet { family, .. }
            | Self::Bjt { family, .. }
            | Self::Resistor { family, .. }
            | Self::Capacitor { family, .. }
            | Self::Diode { family, .. } => family.clone(),
            Self::Subckt { cell_name, .. } => format!("subckt::{cell_name}"),
        }
    }

    fn channel_mismatch_tag(&self) -> &'static str {
        match self {
            Self::Mosfet {
                channel: MosChannelType::Nmos,
                ..
            } => "NMOS",
            Self::Mosfet {
                channel: MosChannelType::Pmos,
                ..
            } => "PMOS",
            Self::Bjt { is_pnp: false, .. } => "NPN",
            Self::Bjt { is_pnp: true, .. } => "PNP",
            Self::Resistor { .. } => "RES",
            Self::Capacitor { .. } => "CAP",
            Self::Diode { .. } => "DIODE",
            Self::Subckt { .. } => "SUBCKT",
        }
    }

    fn pins_with_roles(&self) -> Vec<(String, String)> {
        match self {
            Self::Mosfet {
                gate,
                src,
                drn,
                bulk,
                ..
            } => vec![
                (gate.clone(), "gate".into()),
                (src.clone(), "sd".into()),
                (drn.clone(), "sd".into()),
                (bulk.clone(), "bulk".into()),
            ],
            Self::Bjt {
                collector,
                base,
                emitter,
                ..
            } => vec![
                (collector.clone(), "collector".into()),
                (base.clone(), "base".into()),
                (emitter.clone(), "emitter".into()),
            ],
            Self::Resistor { p, n, .. } | Self::Capacitor { p, n, .. } => {
                vec![(p.clone(), "passive".into()), (n.clone(), "passive".into())]
            }
            Self::Diode { anode, cathode, .. } => vec![
                (anode.clone(), "anode".into()),
                (cathode.clone(), "cathode".into()),
            ],
            Self::Subckt { ports, .. } => ports
                .iter()
                .map(|(pname, net)| (net.clone(), format!("sub:{pname}")))
                .collect(),
        }
    }

    fn remap_net(&mut self, from: &str, to: &str) {
        let rep = |s: &mut String| {
            if s == from {
                *s = to.to_string();
            }
        };
        match self {
            Self::Mosfet {
                gate,
                src,
                drn,
                bulk,
                ..
            } => {
                rep(gate);
                rep(src);
                rep(drn);
                rep(bulk);
            }
            Self::Bjt {
                collector,
                base,
                emitter,
                ..
            } => {
                rep(collector);
                rep(base);
                rep(emitter);
            }
            Self::Resistor { p, n, .. } | Self::Capacitor { p, n, .. } => {
                rep(p);
                rep(n);
            }
            Self::Diode { anode, cathode, .. } => {
                rep(anode);
                rep(cathode);
            }
            Self::Subckt { ports, .. } => {
                for v in ports.values_mut() {
                    rep(v);
                }
            }
        }
    }
}

/// Extracted or schematic multi-device instance with exact bounding box.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiDevice {
    pub name: String,
    pub kind: ExtractedDeviceKind,
    pub bbox_nm: BBoxNm,
}

/// Multi-device extracted layout netlist or golden schematic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiDeviceNetlist {
    pub cell_name: String,
    pub ports: Vec<String>,
    pub nets: Vec<String>,
    pub devices: Vec<MultiDevice>,
    #[serde(default)]
    pub shorted_labels: Vec<(String, String)>,
    #[serde(default)]
    pub floating_wells: Vec<BBoxNm>,
    #[serde(default)]
    pub orphaned_vias: usize,
    #[serde(default)]
    pub orphaned_via_boxes: Vec<BBoxNm>,
}

/// Configuration for series/parallel network reduction and parametric tolerance checks.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LvsReductionConfig {
    pub merge_parallel_mosfets: bool,
    pub merge_series_resistors: bool,
    pub merge_parallel_resistors: bool,
    pub merge_series_capacitors: bool,
    pub merge_parallel_capacitors: bool,
    pub merge_parallel_diodes: bool,
    pub param_tolerance_pct: f64,
}

impl Default for LvsReductionConfig {
    fn default() -> Self {
        Self {
            merge_parallel_mosfets: true,
            merge_series_resistors: true,
            merge_parallel_resistors: true,
            merge_series_capacitors: true,
            merge_parallel_capacitors: true,
            merge_parallel_diodes: true,
            param_tolerance_pct: 1.0,
        }
    }
}

/// Exact mismatch taxonomy emitted on failed multi-device or hierarchical LVS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LvsMismatchKind {
    SwappedNet,
    DeviceTypeMismatch,
    PropertyOutOfTolerance,
    MissingDevice,
    ExtraDevice,
    ShortedNets,
    OpenNet,
}

/// Detailed, coordinate-pinpointed LVS mismatch record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LvsMismatchDetail {
    pub kind: LvsMismatchKind,
    pub cell_name: String,
    pub message: String,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub expected_family: Option<String>,
    #[serde(default)]
    pub actual_family: Option<String>,
    #[serde(default)]
    pub nets: Vec<String>,
    #[serde(default)]
    pub expected_value: Option<f64>,
    #[serde(default)]
    pub actual_value: Option<f64>,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub bbox_nm: Option<BBoxNm>,
}

/// Report returned by `run_multi_device_lvs`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiDeviceLvsReport {
    pub cell_name: String,
    pub clean: bool,
    pub schematic_devices_raw: usize,
    pub layout_devices_raw: usize,
    pub schematic_devices_reduced: usize,
    pub layout_devices_reduced: usize,
    pub matched_devices: usize,
    pub net_mapping: BTreeMap<String, String>,
    pub mismatches: Vec<LvsMismatchDetail>,
    pub flattened_fallback: bool,
}

/// Subcell instance placed in a `HierarchicalLvsCell`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HierarchicalSubcellInst {
    pub inst_name: String,
    pub cell_name: String,
    pub origin_x_nm: i32,
    pub origin_y_nm: i32,
    /// Map of `subcell_port_name -> parent_net_name` for the golden schematic view.
    pub port_map: BTreeMap<String, String>,
    /// Local `(port_name, layer, x_nm, y_nm)` landing pin locations inside the child master.
    pub port_pins: Vec<(String, Sky130Layer, i32, i32)>,
}

/// One cell in a hierarchical LVS design.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HierarchicalLvsCell {
    pub name: String,
    pub ports: Vec<String>,
    pub layout: LayoutCell,
    #[serde(default)]
    pub markers: Vec<DeviceMarker>,
    pub schematic: MultiDeviceNetlist,
    #[serde(default)]
    pub subcell_instances: Vec<HierarchicalSubcellInst>,
}

/// Complete hierarchical layout + golden schematic design.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HierarchicalLvsDesign {
    pub top_cell: String,
    pub cells: BTreeMap<String, HierarchicalLvsCell>,
}

/// Result of hierarchical bottom-up LVS verification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HierarchicalLvsReport {
    pub top_cell: String,
    pub clean: bool,
    pub cell_reports: BTreeMap<String, MultiDeviceLvsReport>,
    pub verified_blackboxes: Vec<String>,
    pub flattened_cells: Vec<String>,
    pub top_report: MultiDeviceLvsReport,
}

#[inline]
fn rect_to_bbox(r: RectNm) -> BBoxNm {
    BBoxNm::new(
        i64::from(r.x0),
        i64::from(r.y0),
        i64::from(r.x1),
        i64::from(r.y1),
    )
}

#[inline]
fn f64_within_tol(expected: f64, actual: f64, tol_pct: f64) -> bool {
    if !expected.is_finite() || !actual.is_finite() {
        return false;
    }
    let denom = expected.abs().max(actual.abs()).max(1e-30);
    ((expected - actual).abs() / denom) * 100.0 <= tol_pct
}

#[inline]
fn i64_within_tol(expected: i64, actual: i64, tol_pct: f64) -> bool {
    f64_within_tol(expected as f64, actual as f64, tol_pct)
}

/// Split an `OrthoRegion` into its 4-connected/edge-touching polygon islands as `(BBoxNm, OrthoRegion)`.
fn ortho_connected_components(region: &OrthoRegion) -> Vec<OrthoRegion> {
    let rects = region.rects();
    if rects.is_empty() {
        return Vec::new();
    }
    let indexed: Vec<(BBoxNm, usize)> = rects.iter().enumerate().map(|(i, &b)| (b, i)).collect();
    let tree = RTreeNm::bulk_load(indexed);
    let mut uf = UnionFind::new(rects.len());
    for (i, &b) in rects.iter().enumerate() {
        for (_, j) in tree.query_bbox(b) {
            if j > i {
                uf.union(i, j);
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<BBoxNm>> = BTreeMap::new();
    for (i, &b) in rects.iter().enumerate() {
        groups.entry(uf.find(i)).or_default().push(b);
    }
    groups
        .into_values()
        .map(|rs| OrthoRegion::from_rects(&rs))
        .collect()
}

/// Return true if two `OrthoRegion`s share any positive-length edge or overlap.
fn ortho_touches_bbox(region: &OrthoRegion, b: BBoxNm) -> bool {
    region
        .rects()
        .into_iter()
        .any(|r| r.touches_or_intersects(b))
}

#[derive(Debug, Clone)]
struct MultiCondShape {
    layer: Sky130Layer,
    bbox: BBoxNm,
}

/// Extract multi-device primitive netlist from a flat `LayoutCell` and optional `DeviceMarker`s.
pub fn extract_multi_device_netlist(
    cell: &LayoutCell,
    markers: &[DeviceMarker],
) -> Result<MultiDeviceNetlist, String> {
    extract_multi_device_with_blackboxes(cell, markers, &[])
}

fn extract_multi_device_with_blackboxes(
    cell: &LayoutCell,
    markers: &[DeviceMarker],
    blackboxes: &[HierarchicalSubcellInst],
) -> Result<MultiDeviceNetlist, String> {
    // Validate marker families upfront (fail closed on unknown foundry cards).
    for m in markers {
        if m.bbox_nm.is_empty() {
            return Err(format!("device marker for '{}' has empty bbox", m.family));
        }
        lookup_foundry_device(&m.family)
            .map_err(|e| format!("invalid device marker in '{}': {e}", cell.name))?;
        if let Some(sr) = m.sheet_r_ohm_sq {
            if !sr.is_finite() || sr <= 0.0 {
                return Err(format!(
                    "device marker '{}' has invalid sheet resistance {sr}",
                    m.family
                ));
            }
        }
        if let Some(cf) = m.cap_ff_per_um2 {
            if !cf.is_finite() || cf <= 0.0 {
                return Err(format!(
                    "device marker '{}' has invalid capacitance density {cf}",
                    m.family
                ));
            }
        }
    }

    let mut raw_nwell: Vec<BBoxNm> = Vec::new();
    let mut raw_dnwell: Vec<BBoxNm> = Vec::new();
    let mut raw_diff: Vec<BBoxNm> = Vec::new();
    let mut raw_tap: Vec<BBoxNm> = Vec::new();
    let mut raw_nsdm: Vec<BBoxNm> = Vec::new();
    let mut raw_psdm: Vec<BBoxNm> = Vec::new();
    let mut raw_poly: Vec<BBoxNm> = Vec::new();
    let mut raw_capm: Vec<BBoxNm> = Vec::new();
    let mut raw_by_metal: BTreeMap<Sky130Layer, Vec<BBoxNm>> = BTreeMap::new();
    let mut raw_vias: Vec<(Sky130Layer, BBoxNm)> = Vec::new();

    for lr in &cell.rects {
        let bb = rect_to_bbox(lr.rect);
        if bb.is_empty() {
            continue;
        }
        match lr.layer {
            Sky130Layer::Nwell => raw_nwell.push(bb),
            Sky130Layer::Dnwell => raw_dnwell.push(bb),
            Sky130Layer::Diff => raw_diff.push(bb),
            Sky130Layer::Tap => raw_tap.push(bb),
            Sky130Layer::Nsdm => raw_nsdm.push(bb),
            Sky130Layer::Psdm => raw_psdm.push(bb),
            Sky130Layer::Poly => raw_poly.push(bb),
            Sky130Layer::Capm => raw_capm.push(bb),
            Sky130Layer::Li1
            | Sky130Layer::Met1
            | Sky130Layer::Met2
            | Sky130Layer::Met3
            | Sky130Layer::Met4
            | Sky130Layer::Met5 => raw_by_metal.entry(lr.layer).or_default().push(bb),
            Sky130Layer::Licon
            | Sky130Layer::Mcon
            | Sky130Layer::Via1
            | Sky130Layer::Via2
            | Sky130Layer::Via3
            | Sky130Layer::Via4 => raw_vias.push((lr.layer, bb)),
            _ => {}
        }
    }

    let nwell_reg = OrthoRegion::from_rects(&raw_nwell);
    let dnwell_reg = OrthoRegion::from_rects(&raw_dnwell);
    let nsdm_reg = OrthoRegion::from_rects(&raw_nsdm);
    let psdm_reg = OrthoRegion::from_rects(&raw_psdm);
    let diff_reg = OrthoRegion::from_rects(&raw_diff);
    let poly_reg = OrthoRegion::from_rects(&raw_poly);
    let tap_reg = OrthoRegion::from_rects(&raw_tap);
    let capm_reg = OrthoRegion::from_rects(&raw_capm);

    // Partition markers by primitive class.
    let mut res_markers: Vec<(&DeviceMarker, f64)> = Vec::new();
    let mut bjt_markers: Vec<(&DeviceMarker, bool)> = Vec::new();
    let mut dio_markers: Vec<&DeviceMarker> = Vec::new();
    let mut cap_markers: Vec<(&DeviceMarker, f64, bool)> = Vec::new(); // (marker, c_ff_um2, is_varactor)
    let mut mos_markers: Vec<(&DeviceMarker, FoundryDeviceClass)> = Vec::new();

    for m in markers {
        let spec = lookup_foundry_device(&m.family).expect("validated");
        match spec.class {
            FoundryDeviceClass::Resistor => {
                res_markers.push((m, m.sheet_r_ohm_sq.unwrap_or(spec.primary_param)));
            }
            FoundryDeviceClass::Npn => bjt_markers.push((m, false)),
            FoundryDeviceClass::Pnp => bjt_markers.push((m, true)),
            FoundryDeviceClass::Diode => dio_markers.push(m),
            FoundryDeviceClass::CapMim | FoundryDeviceClass::CapVpp => {
                let c_dens = m.cap_ff_per_um2.unwrap_or(spec.primary_param * 1.0e3);
                cap_markers.push((m, c_dens, false));
            }
            FoundryDeviceClass::CapVaractor => {
                let c_dens = m.cap_ff_per_um2.unwrap_or(spec.primary_param * 1.0e3);
                cap_markers.push((m, c_dens, true));
            }
            FoundryDeviceClass::Nfet
            | FoundryDeviceClass::Pfet
            | FoundryDeviceClass::EsdNfet
            | FoundryDeviceClass::SpecialSonos => {
                mos_markers.push((m, spec.class));
            }
        }
    }

    // Subtract resistor marker bodies from conductive Poly/Diff BEFORE Union-Find so terminals stay distinct.
    let res_marker_region = OrthoRegion::from_rects(
        &res_markers
            .iter()
            .map(|(m, _)| m.bbox_nm)
            .collect::<Vec<_>>(),
    );
    let bjt_marker_region = OrthoRegion::from_rects(
        &bjt_markers
            .iter()
            .map(|(m, _)| m.bbox_nm)
            .collect::<Vec<_>>(),
    );
    let cond_poly_reg = poly_reg.subtract(&res_marker_region);

    // Exact Boolean MOSFET channel & S/D diffusion extraction (`poly AND diff`, `diff NOT poly`).
    let channels_reg = cond_poly_reg.intersect(&diff_reg);
    let sd_diff_reg = diff_reg
        .subtract(&cond_poly_reg)
        .subtract(&res_marker_region);

    let channel_islands = ortho_connected_components(&channels_reg);
    let sd_islands = ortho_connected_components(&sd_diff_reg);
    let tap_islands = ortho_connected_components(&tap_reg);

    // Register all conductive shapes into a unified array indexed by R-trees per layer.
    let mut shapes: Vec<MultiCondShape> = Vec::new();
    let mut layer_indices: BTreeMap<Sky130Layer, Vec<usize>> = BTreeMap::new();

    for poly_box in cond_poly_reg.rects() {
        let idx = shapes.len();
        shapes.push(MultiCondShape {
            layer: Sky130Layer::Poly,
            bbox: poly_box,
        });
        layer_indices
            .entry(Sky130Layer::Poly)
            .or_default()
            .push(idx);
    }

    let mut sd_island_shape_nodes: Vec<usize> = Vec::with_capacity(sd_islands.len());
    for isl in &sd_islands {
        let first_idx = shapes.len();
        for b in isl.rects() {
            let idx = shapes.len();
            shapes.push(MultiCondShape {
                layer: Sky130Layer::Diff,
                bbox: b,
            });
            layer_indices
                .entry(Sky130Layer::Diff)
                .or_default()
                .push(idx);
        }
        sd_island_shape_nodes.push(first_idx);
    }

    let mut tap_island_shape_nodes: Vec<usize> = Vec::with_capacity(tap_islands.len());
    for isl in &tap_islands {
        let first_idx = shapes.len();
        for b in isl.rects() {
            let idx = shapes.len();
            shapes.push(MultiCondShape {
                layer: Sky130Layer::Tap,
                bbox: b,
            });
            layer_indices.entry(Sky130Layer::Tap).or_default().push(idx);
        }
        tap_island_shape_nodes.push(first_idx);
    }

    for (&layer, boxes) in &raw_by_metal {
        for &b in boxes {
            let idx = shapes.len();
            shapes.push(MultiCondShape { layer, bbox: b });
            layer_indices.entry(layer).or_default().push(idx);
        }
    }

    // Build per-layer STR R-Trees for O(N log N) connectivity.
    let mut trees: BTreeMap<Sky130Layer, RTreeNm<usize>> = BTreeMap::new();
    for (&layer, idxs) in &layer_indices {
        let entries: Vec<(BBoxNm, usize)> = idxs.iter().map(|&i| (shapes[i].bbox, i)).collect();
        trees.insert(layer, RTreeNm::bulk_load(entries));
    }

    // Extra virtual nodes for black-box subcell pins so connectivity flows cleanly through pins.
    let mut uf = UnionFind::new(shapes.len());

    // Union same-layer touching/overlapping conductive shapes (and connect slabs of each SD/Tap island).
    for idxs in layer_indices.values() {
        if idxs.len() < 2 {
            continue;
        }
        let layer = shapes[idxs[0]].layer;
        if let Some(tree) = trees.get(&layer) {
            for &i in idxs {
                for (_, j) in tree.query_bbox(shapes[i].bbox) {
                    if j > i {
                        uf.union(i, j);
                    }
                }
            }
        }
    }

    // Vertical contact/via cut connectivity with exact orphaned-via tracking.
    let mut orphaned_vias = 0usize;
    let mut orphaned_via_boxes: Vec<BBoxNm> = Vec::new();
    let query_layers = |tmap: &BTreeMap<Sky130Layer, RTreeNm<usize>>,
                        layers: &[Sky130Layer],
                        vb: BBoxNm|
     -> Vec<usize> {
        let mut hits = Vec::new();
        for &l in layers {
            if let Some(tr) = tmap.get(&l) {
                for (_, idx) in tr.query_bbox(vb) {
                    if shapes[idx].bbox.intersects_strict(vb) {
                        hits.push(idx);
                    }
                }
            }
        }
        hits
    };

    for &(vlayer, vb) in &raw_vias {
        let (bot_layers, top_layers): (&[Sky130Layer], &[Sky130Layer]) = match vlayer {
            Sky130Layer::Licon => (
                &[Sky130Layer::Poly, Sky130Layer::Diff, Sky130Layer::Tap],
                &[Sky130Layer::Li1],
            ),
            Sky130Layer::Mcon => (&[Sky130Layer::Li1], &[Sky130Layer::Met1]),
            Sky130Layer::Via1 => (&[Sky130Layer::Met1], &[Sky130Layer::Met2]),
            Sky130Layer::Via2 => (&[Sky130Layer::Met2], &[Sky130Layer::Met3]),
            Sky130Layer::Via3 => (&[Sky130Layer::Met3], &[Sky130Layer::Met4]),
            Sky130Layer::Via4 => (&[Sky130Layer::Met4], &[Sky130Layer::Met5]),
            _ => continue,
        };
        let bot_hits = query_layers(&trees, bot_layers, vb);
        let top_hits = query_layers(&trees, top_layers, vb);
        if bot_hits.is_empty() || top_hits.is_empty() {
            orphaned_vias += 1;
            orphaned_via_boxes.push(vb);
        } else {
            let anchor = top_hits[0];
            for &h in bot_hits.iter().chain(top_hits.iter()) {
                uf.union(anchor, h);
            }
        }
    }

    // Track black-box subcell pin attachments to conductive shape indices.
    type BbPinAnchor = (usize, String, Vec<(String, usize)>);
    let mut bb_pin_anchors: Vec<BbPinAnchor> = Vec::new();
    for (bi, bb) in blackboxes.iter().enumerate() {
        let mut pins_out = Vec::new();
        for &(ref pname, player, lx, ly) in &bb.port_pins {
            let gx = i64::from(bb.origin_x_nm + lx);
            let gy = i64::from(bb.origin_y_nm + ly);
            let q = BBoxNm::new(gx - 1, gy - 1, gx + 1, gy + 1);
            let mut matched = None;
            if let Some(tr) = trees.get(&player) {
                if let Some((_, s_idx)) = tr.query_bbox(q).into_iter().next() {
                    matched = Some(s_idx);
                }
            }
            if matched.is_none() {
                // Fallback: search adjacent metal layer at exact coordinate if pin pad was placed on Met1/Met2.
                for &fl in &[Sky130Layer::Met1, Sky130Layer::Met2, Sky130Layer::Li1] {
                    if let Some(tr) = trees.get(&fl) {
                        if let Some((_, s_idx)) = tr.query_bbox(q).into_iter().next() {
                            matched = Some(s_idx);
                            break;
                        }
                    }
                }
            }
            if let Some(s_idx) = matched {
                pins_out.push((pname.clone(), s_idx));
            } else {
                // Disconnected subcell pin -> record floating pin sentinel.
                pins_out.push((pname.clone(), usize::MAX));
            }
        }
        bb_pin_anchors.push((bi, bb.inst_name.clone(), pins_out));
    }

    // Assign net names deterministically from labels, flagging colliding shorted labels.
    let mut root_names: BTreeMap<usize, String> = BTreeMap::new();
    let mut root_all_labels: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    let mut port_order: Vec<String> = Vec::new();
    for lbl in &cell.labels {
        let target_layer = match lbl.layer {
            Sky130Layer::Met1Label => Sky130Layer::Met1,
            other => other,
        };
        let lx = i64::from(lbl.x_nm);
        let ly = i64::from(lbl.y_nm);
        let q = BBoxNm::new(lx, ly, lx, ly);
        let found = trees
            .get(&target_layer)
            .and_then(|tr| tr.query_bbox(q).into_iter().map(|(_, idx)| idx).min());
        if let Some(idx) = found {
            let root = uf.find(idx);
            root_names.entry(root).or_insert_with(|| lbl.text.clone());
            root_all_labels
                .entry(root)
                .or_default()
                .insert(lbl.text.clone());
            if !port_order.contains(&lbl.text) {
                port_order.push(lbl.text.clone());
            }
        }
    }

    let mut shorted_labels: Vec<(String, String)> = Vec::new();
    for labels in root_all_labels.values() {
        if labels.len() >= 2 {
            let list: Vec<&String> = labels.iter().collect();
            for (i, a) in list.iter().enumerate() {
                for b in list.iter().skip(i + 1) {
                    shorted_labels.push(((*a).clone(), (*b).clone()));
                }
            }
        }
    }
    shorted_labels.sort();
    shorted_labels.dedup();

    // Assign deterministic names to unlabeled islands.
    let mut all_roots: BTreeSet<usize> = BTreeSet::new();
    for i in 0..shapes.len() {
        all_roots.insert(uf.find(i));
    }
    let mut auto_idx = 0usize;
    for root in &all_roots {
        if !root_names.contains_key(root) {
            root_names.insert(*root, format!("net_{auto_idx}"));
            auto_idx += 1;
        }
    }
    let net_of = |node: usize,
                  rnames: &BTreeMap<usize, String>,
                  uf_ref: &mut UnionFind|
     -> String { rnames[&uf_ref.find(node)].clone() };

    // Detect well islands and their tapped bulk nets.
    let nwell_islands = ortho_connected_components(&nwell_reg);
    let mut floating_wells: Vec<BBoxNm> = Vec::new();
    let mut nwell_bulk_nets: Vec<(OrthoRegion, String)> = Vec::new();
    for nw in &nwell_islands {
        let nw_bb = nw.bbox().unwrap_or(BBoxNm::new(0, 0, 0, 0));
        let mut tied_net = None;
        for (ti, tisl) in tap_islands.iter().enumerate() {
            let tbb = tisl.bbox().unwrap_or(BBoxNm::new(0, 0, 0, 0));
            if nw.intersect(tisl).area_nm2() > 0 && ortho_touches_bbox(&tap_reg, tbb) {
                let s_idx = tap_island_shape_nodes[ti];
                tied_net = Some(net_of(s_idx, &root_names, &mut uf));
                break;
            }
        }
        if let Some(bn) = tied_net {
            nwell_bulk_nets.push((nw.clone(), bn));
        } else {
            floating_wells.push(nw_bb);
            let fallback = if root_names.values().any(|n| n == "VDD") {
                "VDD".to_string()
            } else {
                "vdd_well".to_string()
            };
            nwell_bulk_nets.push((nw.clone(), fallback));
        }
    }

    // P-substrate bulk net (first P-sub Tap outside Nwell, else "VSS" if present).
    let mut psub_bulk_net: Option<String> = None;
    for (ti, tisl) in tap_islands.iter().enumerate() {
        if nwell_reg.intersect(tisl).area_nm2() == 0 {
            psub_bulk_net = Some(net_of(tap_island_shape_nodes[ti], &root_names, &mut uf));
            break;
        }
    }
    let psub_bulk = psub_bulk_net.unwrap_or_else(|| {
        if root_names.values().any(|n| n == "VSS") {
            "VSS".to_string()
        } else {
            "vss_sub".to_string()
        }
    });

    // Helper: compute how many channels touch each SD island so shared S/D diffusion divides evenly.
    let mut sd_touch_counts: Vec<usize> = vec![0; sd_islands.len()];
    let mut channel_sd_links: Vec<Vec<usize>> = Vec::with_capacity(channel_islands.len());
    for ch in &channel_islands {
        let ch_bb = ch.bbox().unwrap_or(BBoxNm::new(0, 0, 0, 0));
        let mut linked = Vec::new();
        for (si, sisl) in sd_islands.iter().enumerate() {
            if ortho_touches_bbox(sisl, ch_bb) && sisl.intersect(ch).area_nm2() == 0 {
                // Confirm real positive-length edge abutment (not just corner point).
                let shares_edge = sisl.rects().into_iter().any(|sr| {
                    let x_ov = sr.x1.min(ch_bb.x1) - sr.x0.max(ch_bb.x0);
                    let y_ov = sr.y1.min(ch_bb.y1) - sr.y0.max(ch_bb.y0);
                    (sr.x1 == ch_bb.x0 || sr.x0 == ch_bb.x1) && y_ov > 0
                        || (sr.y1 == ch_bb.y0 || sr.y0 == ch_bb.y1) && x_ov > 0
                });
                if shares_edge {
                    linked.push(si);
                    sd_touch_counts[si] += 1;
                }
            }
        }
        channel_sd_links.push(linked);
    }

    let mut used_sd_islands: BTreeSet<usize> = BTreeSet::new();
    let mut devices: Vec<MultiDevice> = Vec::new();

    // 1. Extract MOSFETs and MOS varactors from `poly AND diff`.
    let poly_tree = trees.get(&Sky130Layer::Poly);
    for (ci, ch) in channel_islands.iter().enumerate() {
        let linked = &channel_sd_links[ci];
        if linked.len() < 2 {
            continue;
        }
        let ch_bb = ch.bbox().unwrap();
        let sa = linked[0];
        let sb = linked[1];
        used_sd_islands.insert(sa);
        used_sd_islands.insert(sb);

        // Determine gate orientation from S/D contact edges (exact W and L!).
        let sa_bb = sd_islands[sa].bbox().unwrap();
        let vertical_gate = sa_bb.x1 == ch_bb.x0 || sa_bb.x0 == ch_bb.x1;
        let (w_nm, l_nm) = if vertical_gate {
            (ch_bb.height(), ch_bb.width())
        } else {
            (ch_bb.width(), ch_bb.height())
        };

        let deg_a = sd_touch_counts[sa].max(1) as i128;
        let deg_b = sd_touch_counts[sb].max(1) as i128;
        let as_nm2 = sd_islands[sa].area_nm2() / deg_a;
        let ad_nm2 = sd_islands[sb].area_nm2() / deg_b;
        let ps_nm = (sd_islands[sa].perimeter_nm() / deg_a) as i64;
        let pd_nm = (sd_islands[sb].perimeter_nm() / deg_b) as i64;

        let gate_node = poly_tree
            .and_then(|tr| tr.query_bbox(ch_bb).into_iter().map(|(_, i)| i).next())
            .ok_or_else(|| format!("MOSFET channel {:?} missing poly gate node", ch_bb))?;
        let gate_net = net_of(gate_node, &root_names, &mut uf);
        let src_net = net_of(sd_island_shape_nodes[sa], &root_names, &mut uf);
        let drn_net = net_of(sd_island_shape_nodes[sb], &root_names, &mut uf);

        // Check varactor marker first.
        if let Some((vm, c_dens, _)) = cap_markers
            .iter()
            .find(|(m, _, is_var)| *is_var && m.bbox_nm.intersects_strict(ch_bb))
        {
            let area = ch.area_nm2();
            devices.push(MultiDevice {
                name: format!("CVAR{}", devices.len()),
                kind: ExtractedDeviceKind::Capacitor {
                    family: vm.family.clone(),
                    p: gate_net,
                    n: src_net,
                    area_nm2: area,
                    c_ff: (area as f64 / 1.0e6) * *c_dens,
                },
                bbox_nm: ch_bb,
            });
            continue;
        }

        // Classify channel & foundry family from overlapping marker or Nwell/implant.
        let in_nwell = nwell_reg.intersect(ch).area_nm2() > 0;
        let in_dnwell = dnwell_reg.intersect(ch).area_nm2() > 0;
        let (channel, family) = if let Some((mm, mclass)) = mos_markers
            .iter()
            .find(|(m, _)| m.bbox_nm.intersects_strict(ch_bb))
        {
            let ch_t = if *mclass == FoundryDeviceClass::Pfet {
                MosChannelType::Pmos
            } else {
                MosChannelType::Nmos
            };
            (ch_t, mm.family.clone())
        } else if in_nwell && !in_dnwell {
            (MosChannelType::Pmos, "sky130_fd_pr__pfet_01v8".to_string())
        } else {
            (MosChannelType::Nmos, "sky130_fd_pr__nfet_01v8".to_string())
        };

        let bulk = if channel == MosChannelType::Pmos {
            nwell_bulk_nets
                .iter()
                .find(|(nw, _)| nw.intersect(ch).area_nm2() > 0)
                .map(|(_, bn)| bn.clone())
                .unwrap_or_else(|| "VDD".to_string())
        } else {
            psub_bulk.clone()
        };

        let prefix = if channel == MosChannelType::Nmos {
            "MN"
        } else {
            "MP"
        };
        devices.push(MultiDevice {
            name: format!("{prefix}{}", devices.len()),
            kind: ExtractedDeviceKind::Mosfet {
                channel,
                family,
                gate: gate_net,
                src: src_net,
                drn: drn_net,
                bulk,
                w_nm,
                l_nm,
                as_nm2,
                ad_nm2,
                ps_nm,
                pd_nm,
                fingers: 1,
            },
            bbox_nm: ch_bb,
        });
    }

    // 2. Extract Poly & Diff resistors from resistor marker bodies.
    for (rm, sheet_r) in &res_markers {
        let mreg = OrthoRegion::from_rects(&[rm.bbox_nm]);
        let poly_body = poly_reg.intersect(&mreg);
        let diff_body = diff_reg.intersect(&mreg);
        let (body, body_layer) = if poly_body.area_nm2() >= diff_body.area_nm2() {
            (poly_body, Sky130Layer::Poly)
        } else {
            (diff_body, Sky130Layer::Diff)
        };
        if body.is_empty() {
            continue;
        }
        let bb = body.bbox().unwrap();
        let (length_nm, width_nm) = if bb.width() >= bb.height() {
            (bb.width(), bb.height())
        } else {
            (bb.height(), bb.width())
        };
        let r_ohm = sheet_r * (length_nm as f64 / width_nm.max(1) as f64);

        // Locate the two terminal conductive islands touching opposite ends of the resistor body.
        let mut term_nets: Vec<String> = Vec::new();
        if let Some(tr) = trees.get(&body_layer) {
            let mut hits: Vec<(BBoxNm, usize)> = tr.query_bbox(bb.grow(1));
            hits.sort_by_key(|(hb, _)| (hb.x0, hb.y0));
            let mut seen_roots: BTreeSet<usize> = BTreeSet::new();
            for (_, s_idx) in hits {
                let root = uf.find(s_idx);
                if seen_roots.insert(root) {
                    term_nets.push(net_of(s_idx, &root_names, &mut uf));
                }
                if term_nets.len() == 2 {
                    break;
                }
            }
        }
        if term_nets.len() == 2 {
            devices.push(MultiDevice {
                name: format!("R{}", devices.len()),
                kind: ExtractedDeviceKind::Resistor {
                    family: rm.family.clone(),
                    p: term_nets[0].clone(),
                    n: term_nets[1].clone(),
                    length_nm,
                    width_nm,
                    r_ohm,
                },
                bbox_nm: bb,
            });
        }
    }

    // 3. Extract BJTs (NPN/PNP concentric Diff emitter + Tap base/collector).
    for &(bm, is_pnp) in &bjt_markers {
        let mreg = OrthoRegion::from_rects(&[bm.bbox_nm]);
        let emitter_isl = sd_islands
            .iter()
            .enumerate()
            .find(|(_, isl)| isl.intersect(&mreg).area_nm2() > 0);
        let Some((em_si, em_reg)) = emitter_isl else {
            continue;
        };
        used_sd_islands.insert(em_si);
        let em_bb = em_reg.bbox().unwrap();
        let em_cx = (em_bb.x0 + em_bb.x1) / 2;
        let em_cy = (em_bb.y0 + em_bb.y1) / 2;
        let emitter_net = net_of(sd_island_shape_nodes[em_si], &root_names, &mut uf);

        let mut taps_in_marker: Vec<(i128, i64, String)> = Vec::new();
        for (ti, tisl) in tap_islands.iter().enumerate() {
            if tisl.intersect(&mreg).area_nm2() > 0 {
                let tb = tisl.bbox().unwrap();
                let tcx = (tb.x0 + tb.x1) / 2;
                let tcy = (tb.y0 + tb.y1) / 2;
                let dx = (tcx - em_cx) as i128;
                let dy = (tcy - em_cy) as i128;
                let dist_sq = dx * dx + dy * dy;
                taps_in_marker.push((
                    dist_sq,
                    tb.x0,
                    net_of(tap_island_shape_nodes[ti], &root_names, &mut uf),
                ));
            }
        }
        taps_in_marker.sort_by_key(|&(d, x, _)| (d, x));
        if taps_in_marker.len() >= 2 {
            let base_net = taps_in_marker[0].2.clone();
            let col_net = taps_in_marker[1].2.clone();
            devices.push(MultiDevice {
                name: format!("Q{}", devices.len()),
                kind: ExtractedDeviceKind::Bjt {
                    is_pnp,
                    family: bm.family.clone(),
                    collector: col_net,
                    base: base_net,
                    emitter: emitter_net,
                    emitter_area_nm2: em_reg.area_nm2(),
                },
                bbox_nm: bm.bbox_nm,
            });
        }
    }

    // 4. Extract MIM and VPP capacitors from `Capm` overlapping adjacent metals.
    if !capm_reg.is_empty() {
        for c_isl in ortho_connected_components(&capm_reg) {
            let cbb = c_isl.bbox().unwrap();
            let lower_layer = if trees
                .get(&Sky130Layer::Met3)
                .is_some_and(|t| !t.query_bbox(cbb).is_empty())
            {
                Sky130Layer::Met3
            } else {
                Sky130Layer::Met2
            };
            let upper_layer = if trees
                .get(&Sky130Layer::Met4)
                .is_some_and(|t| !t.query_bbox(cbb).is_empty())
            {
                Sky130Layer::Met4
            } else {
                Sky130Layer::Met3
            };
            let bot_idx = trees
                .get(&lower_layer)
                .and_then(|t| t.query_bbox(cbb).into_iter().map(|(_, i)| i).next());
            let top_idx = trees
                .get(&upper_layer)
                .and_then(|t| t.query_bbox(cbb).into_iter().map(|(_, i)| i).next());
            if let (Some(bi), Some(ti)) = (bot_idx, top_idx) {
                let area = c_isl.area_nm2();
                let (family, c_dens) = cap_markers
                    .iter()
                    .find(|(m, _, is_var)| !*is_var && m.bbox_nm.intersects_strict(cbb))
                    .map(|(m, cd, _)| (m.family.clone(), *cd))
                    .unwrap_or_else(|| ("sky130_fd_pr__cap_mim".to_string(), 2.0));
                devices.push(MultiDevice {
                    name: format!("C{}", devices.len()),
                    kind: ExtractedDeviceKind::Capacitor {
                        family,
                        p: net_of(ti, &root_names, &mut uf),
                        n: net_of(bi, &root_names, &mut uf),
                        area_nm2: area,
                        c_ff: (area as f64 / 1.0e6) * c_dens,
                    },
                    bbox_nm: cbb,
                });
            }
        }
    }

    // 5. Extract diodes from non-gated, non-MOS, non-BJT `Diff` islands carrying diode markers
    //    (or isolated N+/P-sub & P+/N-well diff islands with explicit implant + tap).
    for (si, sisl) in sd_islands.iter().enumerate() {
        if used_sd_islands.contains(&si) {
            continue;
        }
        let sbb = sisl.bbox().unwrap();
        if bjt_marker_region.intersect(sisl).area_nm2() > 0 {
            continue;
        }
        let marker_hit = dio_markers
            .iter()
            .find(|m| m.bbox_nm.intersects_strict(sbb));
        let in_nwell = nwell_reg.intersect(sisl).area_nm2() > 0;
        let has_nsdm = nsdm_reg.intersect(sisl).area_nm2() > 0;
        let has_psdm = psdm_reg.intersect(sisl).area_nm2() > 0;
        if marker_hit.is_none() && !((in_nwell && has_psdm) || (!in_nwell && has_nsdm)) {
            continue;
        }
        let family = marker_hit
            .map(|m| m.family.clone())
            .unwrap_or_else(|| "sky130_fd_pr__diodes".to_string());
        let diff_net = net_of(sd_island_shape_nodes[si], &root_names, &mut uf);
        let (anode, cathode) = if in_nwell && has_psdm {
            let nw_net = nwell_bulk_nets
                .iter()
                .find(|(nw, _)| nw.intersect(sisl).area_nm2() > 0)
                .map(|(_, bn)| bn.clone())
                .unwrap_or_else(|| "VDD".to_string());
            (diff_net, nw_net)
        } else {
            (psub_bulk.clone(), diff_net)
        };
        devices.push(MultiDevice {
            name: format!("D{}", devices.len()),
            kind: ExtractedDeviceKind::Diode {
                family,
                anode,
                cathode,
                area_nm2: sisl.area_nm2(),
                perim_nm: sisl.perimeter_nm() as i64,
            },
            bbox_nm: sbb,
        });
    }

    // 6. Emit verified black-box Subckt instances.
    let mut float_seq = 0usize;
    for (bi, inst_name, pin_anchors) in bb_pin_anchors {
        let bb = &blackboxes[bi];
        let mut ports = BTreeMap::new();
        for (pname, s_idx) in pin_anchors {
            let net = if s_idx == usize::MAX {
                float_seq += 1;
                format!("unconn_{float_seq}")
            } else {
                net_of(s_idx, &root_names, &mut uf)
            };
            ports.insert(pname, net);
        }
        devices.push(MultiDevice {
            name: inst_name,
            kind: ExtractedDeviceKind::Subckt {
                cell_name: bb.cell_name.clone(),
                ports,
            },
            bbox_nm: BBoxNm::new(
                i64::from(bb.origin_x_nm),
                i64::from(bb.origin_y_nm),
                i64::from(bb.origin_x_nm + 100),
                i64::from(bb.origin_y_nm + 100),
            ),
        });
    }

    let mut net_set: BTreeSet<String> = root_names.values().cloned().collect();
    for d in &devices {
        for (n, _) in d.kind.pins_with_roles() {
            net_set.insert(n);
        }
    }

    Ok(MultiDeviceNetlist {
        cell_name: cell.name.clone(),
        ports: port_order,
        nets: net_set.into_iter().collect(),
        devices,
        shorted_labels,
        floating_wells,
        orphaned_vias,
        orphaned_via_boxes,
    })
}

/// Apply configurable parallel/series reduction (fingered MOSFETs, R, C, diodes).
pub fn reduce_multi_device_netlist(
    netlist: &MultiDeviceNetlist,
    cfg: &LvsReductionConfig,
) -> MultiDeviceNetlist {
    let port_set: BTreeSet<&str> = netlist.ports.iter().map(String::as_str).collect();
    let mut devs = netlist.devices.clone();

    loop {
        let mut changed = false;

        // 1. Parallel MOSFET merging (symmetric S/D, matching family, channel, gate, bulk, L).
        if cfg.merge_parallel_mosfets {
            let mut next: Vec<MultiDevice> = Vec::with_capacity(devs.len());
            let mut used = vec![false; devs.len()];
            for i in 0..devs.len() {
                if used[i] {
                    continue;
                }
                let mut acc = devs[i].clone();
                used[i] = true;
                if let ExtractedDeviceKind::Mosfet {
                    channel,
                    ref family,
                    ref gate,
                    ref src,
                    ref drn,
                    ref bulk,
                    ref mut w_nm,
                    l_nm,
                    ref mut as_nm2,
                    ref mut ad_nm2,
                    ref mut ps_nm,
                    ref mut pd_nm,
                    ref mut fingers,
                } = acc.kind
                {
                    let (t0, t1) = if src <= drn { (src, drn) } else { (drn, src) };
                    for j in (i + 1)..devs.len() {
                        if used[j] {
                            continue;
                        }
                        if let ExtractedDeviceKind::Mosfet {
                            channel: ch2,
                            family: ref fam2,
                            gate: ref g2,
                            src: ref s2,
                            drn: ref d2,
                            bulk: ref b2,
                            w_nm: w2,
                            l_nm: l2,
                            as_nm2: as2,
                            ad_nm2: ad2,
                            ps_nm: ps2,
                            pd_nm: pd2,
                            fingers: f2,
                        } = devs[j].kind
                        {
                            let (u0, u1) = if s2 <= d2 { (s2, d2) } else { (d2, s2) };
                            if ch2 == channel
                                && fam2 == family
                                && g2 == gate
                                && u0 == t0
                                && u1 == t1
                                && b2 == bulk
                                && i64_within_tol(l_nm, l2, cfg.param_tolerance_pct)
                            {
                                *w_nm += w2;
                                *as_nm2 += as2;
                                *ad_nm2 += ad2;
                                *ps_nm += ps2;
                                *pd_nm += pd2;
                                *fingers += f2;
                                acc.bbox_nm = acc.bbox_nm.union(devs[j].bbox_nm);
                                used[j] = true;
                                changed = true;
                            }
                        }
                    }
                }
                next.push(acc);
            }
            devs = next;
        }

        // 2. Parallel resistor merging.
        if cfg.merge_parallel_resistors {
            let mut next = Vec::with_capacity(devs.len());
            let mut used = vec![false; devs.len()];
            for i in 0..devs.len() {
                if used[i] {
                    continue;
                }
                let mut acc = devs[i].clone();
                used[i] = true;
                if let ExtractedDeviceKind::Resistor {
                    ref family,
                    ref p,
                    ref n,
                    ref mut r_ohm,
                    ..
                } = acc.kind
                {
                    let (t0, t1) = if p <= n { (p, n) } else { (n, p) };
                    let mut g_sum = 1.0 / (*r_ohm).max(1e-12);
                    for j in (i + 1)..devs.len() {
                        if used[j] {
                            continue;
                        }
                        if let ExtractedDeviceKind::Resistor {
                            family: ref fam2,
                            p: ref p2,
                            n: ref n2,
                            r_ohm: r2,
                            ..
                        } = devs[j].kind
                        {
                            let (u0, u1) = if p2 <= n2 { (p2, n2) } else { (n2, p2) };
                            if fam2 == family && u0 == t0 && u1 == t1 {
                                g_sum += 1.0 / r2.max(1e-12);
                                acc.bbox_nm = acc.bbox_nm.union(devs[j].bbox_nm);
                                used[j] = true;
                                changed = true;
                            }
                        }
                    }
                    *r_ohm = 1.0 / g_sum;
                }
                next.push(acc);
            }
            devs = next;
        }

        // 3. Parallel capacitor merging.
        if cfg.merge_parallel_capacitors {
            let mut next = Vec::with_capacity(devs.len());
            let mut used = vec![false; devs.len()];
            for i in 0..devs.len() {
                if used[i] {
                    continue;
                }
                let mut acc = devs[i].clone();
                used[i] = true;
                if let ExtractedDeviceKind::Capacitor {
                    ref family,
                    ref p,
                    ref n,
                    ref mut area_nm2,
                    ref mut c_ff,
                } = acc.kind
                {
                    let (t0, t1) = if p <= n { (p, n) } else { (n, p) };
                    for j in (i + 1)..devs.len() {
                        if used[j] {
                            continue;
                        }
                        if let ExtractedDeviceKind::Capacitor {
                            family: ref fam2,
                            p: ref p2,
                            n: ref n2,
                            area_nm2: a2,
                            c_ff: c2,
                        } = devs[j].kind
                        {
                            let (u0, u1) = if p2 <= n2 { (p2, n2) } else { (n2, p2) };
                            if fam2 == family && u0 == t0 && u1 == t1 {
                                *area_nm2 += a2;
                                *c_ff += c2;
                                acc.bbox_nm = acc.bbox_nm.union(devs[j].bbox_nm);
                                used[j] = true;
                                changed = true;
                            }
                        }
                    }
                }
                next.push(acc);
            }
            devs = next;
        }

        // 4. Parallel diode merging (ordered anode/cathode!).
        if cfg.merge_parallel_diodes {
            let mut next = Vec::with_capacity(devs.len());
            let mut used = vec![false; devs.len()];
            for i in 0..devs.len() {
                if used[i] {
                    continue;
                }
                let mut acc = devs[i].clone();
                used[i] = true;
                if let ExtractedDeviceKind::Diode {
                    ref family,
                    ref anode,
                    ref cathode,
                    ref mut area_nm2,
                    ref mut perim_nm,
                } = acc.kind
                {
                    for j in (i + 1)..devs.len() {
                        if used[j] {
                            continue;
                        }
                        if let ExtractedDeviceKind::Diode {
                            family: ref fam2,
                            anode: ref a2,
                            cathode: ref k2,
                            area_nm2: ar2,
                            perim_nm: p2,
                        } = devs[j].kind
                        {
                            if fam2 == family && a2 == anode && k2 == cathode {
                                *area_nm2 += ar2;
                                *perim_nm += p2;
                                acc.bbox_nm = acc.bbox_nm.union(devs[j].bbox_nm);
                                used[j] = true;
                                changed = true;
                            }
                        }
                    }
                }
                next.push(acc);
            }
            devs = next;
        }

        // 5. Series resistor / capacitor elimination at degree-2 non-port internal nets.
        if cfg.merge_series_resistors || cfg.merge_series_capacitors {
            let mut net_inc: BTreeMap<String, Vec<usize>> = BTreeMap::new();
            for (di, d) in devs.iter().enumerate() {
                for (n, _) in d.kind.pins_with_roles() {
                    net_inc.entry(n).or_default().push(di);
                }
            }
            let mut merged_pair = false;
            for (mid_net, inc) in &net_inc {
                if port_set.contains(mid_net.as_str()) || inc.len() != 2 || inc[0] == inc[1] {
                    continue;
                }
                let (i0, i1) = (inc[0], inc[1]);
                let pair_r = match (&devs[i0].kind, &devs[i1].kind) {
                    (
                        ExtractedDeviceKind::Resistor {
                            family: f0,
                            p: p0,
                            n: n0,
                            length_nm: l0,
                            width_nm: w0,
                            r_ohm: r0,
                        },
                        ExtractedDeviceKind::Resistor {
                            family: f1,
                            p: p1,
                            n: n1,
                            length_nm: l1,
                            r_ohm: r1,
                            ..
                        },
                    ) if cfg.merge_series_resistors && f0 == f1 => {
                        let e0 = if p0 == mid_net { n0 } else { p0 };
                        let e1 = if p1 == mid_net { n1 } else { p1 };
                        if e0 != e1 {
                            Some(ExtractedDeviceKind::Resistor {
                                family: f0.clone(),
                                p: e0.clone(),
                                n: e1.clone(),
                                length_nm: l0 + l1,
                                width_nm: *w0,
                                r_ohm: r0 + r1,
                            })
                        } else {
                            None
                        }
                    }
                    (
                        ExtractedDeviceKind::Capacitor {
                            family: f0,
                            p: p0,
                            n: n0,
                            area_nm2: a0,
                            c_ff: c0,
                        },
                        ExtractedDeviceKind::Capacitor {
                            family: f1,
                            p: p1,
                            n: n1,
                            area_nm2: a1,
                            c_ff: c1,
                        },
                    ) if cfg.merge_series_capacitors && f0 == f1 => {
                        let e0 = if p0 == mid_net { n0 } else { p0 };
                        let e1 = if p1 == mid_net { n1 } else { p1 };
                        if e0 != e1 && *c0 > 0.0 && *c1 > 0.0 {
                            Some(ExtractedDeviceKind::Capacitor {
                                family: f0.clone(),
                                p: e0.clone(),
                                n: e1.clone(),
                                area_nm2: (*a0).min(*a1),
                                c_ff: (c0 * c1) / (c0 + c1),
                            })
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                if let Some(new_kind) = pair_r {
                    devs[i0].kind = new_kind;
                    devs[i0].bbox_nm = devs[i0].bbox_nm.union(devs[i1].bbox_nm);
                    devs.remove(i1);
                    changed = true;
                    merged_pair = true;
                    break;
                }
            }
            if merged_pair {
                continue;
            }
        }

        if !changed {
            break;
        }
    }

    // Recompute active nets.
    let mut nets: BTreeSet<String> = netlist.ports.iter().cloned().collect();
    for d in &devs {
        for (n, _) in d.kind.pins_with_roles() {
            nets.insert(n);
        }
    }
    let mut out = netlist.clone();
    out.devices = devs;
    out.nets = nets.into_iter().collect();
    out
}

fn device_params_match(
    s: &ExtractedDeviceKind,
    e: &ExtractedDeviceKind,
    tol_pct: f64,
) -> Option<LvsMismatchDetail> {
    match (s, e) {
        (
            ExtractedDeviceKind::Mosfet {
                w_nm: sw, l_nm: sl, ..
            },
            ExtractedDeviceKind::Mosfet {
                w_nm: ew, l_nm: el, ..
            },
        ) => {
            if !i64_within_tol(*sw, *ew, tol_pct) {
                return Some(LvsMismatchDetail {
                    kind: LvsMismatchKind::PropertyOutOfTolerance,
                    cell_name: String::new(),
                    message: format!("MOSFET W out of tolerance: expected {sw} nm, layout {ew} nm"),
                    device_id: None,
                    expected_family: None,
                    actual_family: None,
                    nets: Vec::new(),
                    expected_value: Some(*sw as f64),
                    actual_value: Some(*ew as f64),
                    unit: Some("nm".into()),
                    bbox_nm: None,
                });
            }
            if !i64_within_tol(*sl, *el, tol_pct) {
                return Some(LvsMismatchDetail {
                    kind: LvsMismatchKind::PropertyOutOfTolerance,
                    cell_name: String::new(),
                    message: format!("MOSFET L out of tolerance: expected {sl} nm, layout {el} nm"),
                    device_id: None,
                    expected_family: None,
                    actual_family: None,
                    nets: Vec::new(),
                    expected_value: Some(*sl as f64),
                    actual_value: Some(*el as f64),
                    unit: Some("nm".into()),
                    bbox_nm: None,
                });
            }
            None
        }
        (
            ExtractedDeviceKind::Resistor { r_ohm: sr, .. },
            ExtractedDeviceKind::Resistor { r_ohm: er, .. },
        ) => {
            if !f64_within_tol(*sr, *er, tol_pct) {
                Some(LvsMismatchDetail {
                    kind: LvsMismatchKind::PropertyOutOfTolerance,
                    cell_name: String::new(),
                    message: format!(
                        "Resistor R out of tolerance: expected {sr:.2} ohm, layout {er:.2} ohm"
                    ),
                    device_id: None,
                    expected_family: None,
                    actual_family: None,
                    nets: Vec::new(),
                    expected_value: Some(*sr),
                    actual_value: Some(*er),
                    unit: Some("ohm".into()),
                    bbox_nm: None,
                })
            } else {
                None
            }
        }
        (
            ExtractedDeviceKind::Capacitor { c_ff: sc, .. },
            ExtractedDeviceKind::Capacitor { c_ff: ec, .. },
        ) => {
            if !f64_within_tol(*sc, *ec, tol_pct) {
                Some(LvsMismatchDetail {
                    kind: LvsMismatchKind::PropertyOutOfTolerance,
                    cell_name: String::new(),
                    message: format!(
                        "Capacitor C out of tolerance: expected {sc:.3} fF, layout {ec:.3} fF"
                    ),
                    device_id: None,
                    expected_family: None,
                    actual_family: None,
                    nets: Vec::new(),
                    expected_value: Some(*sc),
                    actual_value: Some(*ec),
                    unit: Some("fF".into()),
                    bbox_nm: None,
                })
            } else {
                None
            }
        }
        (
            ExtractedDeviceKind::Bjt {
                emitter_area_nm2: sa,
                ..
            },
            ExtractedDeviceKind::Bjt {
                emitter_area_nm2: ea,
                ..
            },
        ) => {
            if !f64_within_tol(*sa as f64, *ea as f64, tol_pct) {
                Some(LvsMismatchDetail {
                    kind: LvsMismatchKind::PropertyOutOfTolerance,
                    cell_name: String::new(),
                    message: format!(
                        "BJT emitter area out of tolerance: expected {sa} nm^2, layout {ea} nm^2"
                    ),
                    device_id: None,
                    expected_family: None,
                    actual_family: None,
                    nets: Vec::new(),
                    expected_value: Some(*sa as f64),
                    actual_value: Some(*ea as f64),
                    unit: Some("nm2".into()),
                    bbox_nm: None,
                })
            } else {
                None
            }
        }
        (
            ExtractedDeviceKind::Diode { area_nm2: sa, .. },
            ExtractedDeviceKind::Diode { area_nm2: ea, .. },
        ) => {
            if !f64_within_tol(*sa as f64, *ea as f64, tol_pct) {
                Some(LvsMismatchDetail {
                    kind: LvsMismatchKind::PropertyOutOfTolerance,
                    cell_name: String::new(),
                    message: format!(
                        "Diode area out of tolerance: expected {sa} nm^2, layout {ea} nm^2"
                    ),
                    device_id: None,
                    expected_family: None,
                    actual_family: None,
                    nets: Vec::new(),
                    expected_value: Some(*sa as f64),
                    actual_value: Some(*ea as f64),
                    unit: Some("nm2".into()),
                    bbox_nm: None,
                })
            } else {
                None
            }
        }
        _ => None,
    }
}

#[derive(Clone)]
struct MdIdxDev {
    fam_id: usize,
    pins: Vec<(usize, String)>, // (net_idx, canonical_role)
    sig_key: (usize, Vec<(String, usize)>),
}

fn canonical_dev_key(fam_id: usize, pins: &[(usize, String)], colors: &[usize]) -> MdDevKey {
    let mut mapped: Vec<(String, usize)> = pins
        .iter()
        .map(|(ni, role)| (role.clone(), colors[*ni]))
        .collect();
    mapped.sort();
    (fam_id, mapped)
}

type MdDevKey = (usize, Vec<(String, usize)>);
type MdNetSig = (usize, Vec<(String, MdDevKey)>);
type MdIsoSolution = (Vec<usize>, Vec<(usize, usize)>, Vec<LvsMismatchDetail>);

struct MdIsoCtx<'a> {
    s_devs: &'a [MdIdxDev],
    e_devs: &'a [MdIdxDev],
    s_raw: &'a [MultiDevice],
    e_raw: &'a [MultiDevice],
    s_inc: &'a [Vec<(usize, String)>],
    e_inc: &'a [Vec<(usize, String)>],
    check_params: bool,
    tol_pct: f64,
    cell_name: &'a str,
}

fn md_refine_colors(s_col: &mut [usize], e_col: &mut [usize], ctx: &MdIsoCtx<'_>) -> Option<usize> {
    let n = s_col.len();
    let mut prev = 0usize;
    for _ in 0..(n + 2) {
        let s_dsig: Vec<MdDevKey> = ctx
            .s_devs
            .iter()
            .map(|d| canonical_dev_key(d.fam_id, &d.pins, s_col))
            .collect();
        let e_dsig: Vec<MdDevKey> = ctx
            .e_devs
            .iter()
            .map(|d| canonical_dev_key(d.fam_id, &d.pins, e_col))
            .collect();

        let mut sig_to_id: BTreeMap<MdNetSig, usize> = BTreeMap::new();
        let mut next_s = vec![0usize; n];
        let mut next_e = vec![0usize; n];

        for u in 0..n {
            let mut nbrs: Vec<(String, MdDevKey)> = ctx.s_inc[u]
                .iter()
                .map(|(di, role)| (role.clone(), s_dsig[*di].clone()))
                .collect();
            nbrs.sort();
            let next_id = sig_to_id.len();
            let id = *sig_to_id.entry((s_col[u], nbrs)).or_insert(next_id);
            next_s[u] = id;
        }
        for u in 0..n {
            let mut nbrs: Vec<(String, MdDevKey)> = ctx.e_inc[u]
                .iter()
                .map(|(di, role)| (role.clone(), e_dsig[*di].clone()))
                .collect();
            nbrs.sort();
            let &id = sig_to_id.get(&(e_col[u], nbrs))?;
            next_e[u] = id;
        }

        let num_classes = sig_to_id.len();
        let mut sc = vec![0usize; num_classes];
        let mut ec = vec![0usize; num_classes];
        for &c in &next_s {
            sc[c] += 1;
        }
        for &c in &next_e {
            ec[c] += 1;
        }
        if sc != ec {
            return None;
        }
        s_col.copy_from_slice(&next_s);
        e_col.copy_from_slice(&next_e);
        if num_classes == prev || num_classes == n {
            return Some(num_classes);
        }
        prev = num_classes;
    }
    Some(prev)
}

fn verify_md_perm(
    ctx: &MdIsoCtx<'_>,
    perm: &[usize],
) -> (bool, Vec<(usize, usize)>, Vec<LvsMismatchDetail>) {
    let mut e_buckets: BTreeMap<MdDevKey, Vec<usize>> = BTreeMap::new();
    for (ei, ed) in ctx.e_devs.iter().enumerate() {
        e_buckets.entry(ed.sig_key.clone()).or_default().push(ei);
    }
    let mut used = vec![false; ctx.e_devs.len()];
    let mut pairs = Vec::with_capacity(ctx.s_devs.len());
    let mut param_errs = Vec::new();
    for (si, sd) in ctx.s_devs.iter().enumerate() {
        let mut mapped_pins: Vec<(String, usize)> = sd
            .pins
            .iter()
            .map(|(ni, role)| (role.clone(), perm[*ni]))
            .collect();
        mapped_pins.sort();
        let key = (sd.fam_id, mapped_pins);
        let Some(cands) = e_buckets.get(&key) else {
            return (false, Vec::new(), Vec::new());
        };
        let mut found = None;
        if ctx.check_params {
            for &ei in cands {
                if !used[ei]
                    && device_params_match(&ctx.s_raw[si].kind, &ctx.e_raw[ei].kind, ctx.tol_pct)
                        .is_none()
                {
                    found = Some(ei);
                    break;
                }
            }
        } else {
            found = cands.iter().copied().find(|&ei| !used[ei]);
        }
        let Some(ei) = found else {
            return (false, Vec::new(), Vec::new());
        };
        used[ei] = true;
        pairs.push((si, ei));
        if !ctx.check_params {
            if let Some(mut det) =
                device_params_match(&ctx.s_raw[si].kind, &ctx.e_raw[ei].kind, ctx.tol_pct)
            {
                det.cell_name = ctx.cell_name.to_string();
                det.device_id = Some(ctx.s_raw[si].name.clone());
                det.expected_family = Some(ctx.s_raw[si].kind.family_key());
                det.actual_family = Some(ctx.e_raw[ei].kind.family_key());
                det.bbox_nm = Some(ctx.e_raw[ei].bbox_nm);
                param_errs.push(det);
            }
        }
    }
    (true, pairs, param_errs)
}

fn solve_md_iso(
    mut s_col: Vec<usize>,
    mut e_col: Vec<usize>,
    ctx: &MdIsoCtx<'_>,
    budget: &mut usize,
) -> Option<MdIsoSolution> {
    if *budget == 0 {
        return None;
    }
    *budget -= 1;

    let num_classes = md_refine_colors(&mut s_col, &mut e_col, ctx)?;
    let n = s_col.len();
    if num_classes == n {
        let mut e_by_col = vec![0usize; n];
        for (ei, &c) in e_col.iter().enumerate() {
            e_by_col[c] = ei;
        }
        let perm: Vec<usize> = s_col.iter().map(|&c| e_by_col[c]).collect();
        let (ok, pairs, param_errs) = verify_md_perm(ctx, &perm);
        return if ok {
            Some((perm, pairs, param_errs))
        } else {
            None
        };
    }

    let mut s_groups = vec![Vec::new(); num_classes];
    let mut e_groups = vec![Vec::new(); num_classes];
    for (i, &c) in s_col.iter().enumerate() {
        s_groups[c].push(i);
    }
    for (i, &c) in e_col.iter().enumerate() {
        e_groups[c].push(i);
    }
    let target_c = (0..num_classes)
        .filter(|&c| s_groups[c].len() >= 2)
        .min_by_key(|&c| s_groups[c].len())?;
    let s_pick = s_groups[target_c][0];
    let fresh = num_classes;
    for &e_cand in &e_groups[target_c] {
        let mut ns = s_col.clone();
        let mut ne = e_col.clone();
        ns[s_pick] = fresh;
        ne[e_cand] = fresh;
        if let Some(sol) = solve_md_iso(ns, ne, ctx, budget) {
            return Some(sol);
        }
    }
    None
}

/// Run multi-device LVS with series/parallel reduction, 1-WL + backtracking graph isomorphism,
/// and exact pinpointed mismatch diagnostics (`SwappedNet`, `DeviceTypeMismatch`,
/// `PropertyOutOfTolerance`, `MissingDevice`, `ExtraDevice`, `ShortedNets`, `OpenNet`).
pub fn run_multi_device_lvs(
    schematic: &MultiDeviceNetlist,
    extracted: &MultiDeviceNetlist,
    cfg: &LvsReductionConfig,
) -> Result<MultiDeviceLvsReport, String> {
    if !cfg.param_tolerance_pct.is_finite() || cfg.param_tolerance_pct < 0.0 {
        return Err(format!(
            "invalid LVS param_tolerance_pct {}",
            cfg.param_tolerance_pct
        ));
    }
    let sch_red = reduce_multi_device_netlist(schematic, cfg);
    let ext_red = reduce_multi_device_netlist(extracted, cfg);
    let mut mismatches: Vec<LvsMismatchDetail> = Vec::new();
    let cell = &schematic.cell_name;

    // 1. Shorted labels / rails.
    for (a, b) in &extracted.shorted_labels {
        mismatches.push(LvsMismatchDetail {
            kind: LvsMismatchKind::ShortedNets,
            cell_name: cell.clone(),
            message: format!("shorted nets/labels detected: '{a}' shorted to '{b}'"),
            device_id: None,
            expected_family: None,
            actual_family: None,
            nets: vec![a.clone(), b.clone()],
            expected_value: None,
            actual_value: None,
            unit: None,
            bbox_nm: None,
        });
    }

    // 2. Orphaned vias / open nets & disconnected schematic ports.
    let mut ext_dev_nets: BTreeSet<String> = BTreeSet::new();
    for d in &ext_red.devices {
        for (n, _) in d.kind.pins_with_roles() {
            ext_dev_nets.insert(n);
        }
    }
    let mut sch_dev_nets: BTreeSet<String> = BTreeSet::new();
    for d in &sch_red.devices {
        for (n, _) in d.kind.pins_with_roles() {
            sch_dev_nets.insert(n);
        }
    }

    let mut fixed_map: BTreeMap<String, String> = BTreeMap::new();
    for p in &sch_red.ports {
        if ext_dev_nets.contains(p) {
            fixed_map.insert(p.clone(), p.clone());
        } else if sch_dev_nets.contains(p) {
            mismatches.push(LvsMismatchDetail {
                kind: LvsMismatchKind::OpenNet,
                cell_name: cell.clone(),
                message: format!(
                    "open net: schematic port '{p}' is disconnected from all extracted devices"
                ),
                device_id: None,
                expected_family: None,
                actual_family: None,
                nets: vec![p.clone()],
                expected_value: None,
                actual_value: None,
                unit: None,
                bbox_nm: extracted.orphaned_via_boxes.first().copied(),
            });
        }
    }
    if extracted.orphaned_vias > 0 {
        mismatches.push(LvsMismatchDetail {
            kind: LvsMismatchKind::OpenNet,
            cell_name: cell.clone(),
            message: format!(
                "{} orphaned contact/via cut(s) creating open connection(s)",
                extracted.orphaned_vias
            ),
            device_id: None,
            expected_family: None,
            actual_family: None,
            nets: Vec::new(),
            expected_value: Some(0.0),
            actual_value: Some(extracted.orphaned_vias as f64),
            unit: Some("vias".into()),
            bbox_nm: extracted.orphaned_via_boxes.first().copied(),
        });
    }

    // 3. Device count & family distribution mismatches.
    let mut sch_fams: BTreeMap<String, usize> = BTreeMap::new();
    let mut ext_fams: BTreeMap<String, usize> = BTreeMap::new();
    for d in &sch_red.devices {
        *sch_fams.entry(d.kind.family_key()).or_insert(0) += 1;
    }
    for d in &ext_red.devices {
        *ext_fams.entry(d.kind.family_key()).or_insert(0) += 1;
    }

    if sch_red.devices.len() > ext_red.devices.len() {
        for d in &sch_red.devices {
            let fk = d.kind.family_key();
            if sch_fams.get(&fk).copied().unwrap_or(0) > ext_fams.get(&fk).copied().unwrap_or(0) {
                mismatches.push(LvsMismatchDetail {
                    kind: LvsMismatchKind::MissingDevice,
                    cell_name: cell.clone(),
                    message: format!(
                        "missing layout device matching schematic '{}' ({fk})",
                        d.name
                    ),
                    device_id: Some(d.name.clone()),
                    expected_family: Some(fk),
                    actual_family: None,
                    nets: d
                        .kind
                        .pins_with_roles()
                        .into_iter()
                        .map(|(n, _)| n)
                        .collect(),
                    expected_value: None,
                    actual_value: None,
                    unit: None,
                    bbox_nm: Some(d.bbox_nm),
                });
                break;
            }
        }
    } else if ext_red.devices.len() > sch_red.devices.len() {
        for d in &ext_red.devices {
            let fk = d.kind.family_key();
            if ext_fams.get(&fk).copied().unwrap_or(0) > sch_fams.get(&fk).copied().unwrap_or(0) {
                mismatches.push(LvsMismatchDetail {
                    kind: LvsMismatchKind::ExtraDevice,
                    cell_name: cell.clone(),
                    message: format!("extra layout device '{}' ({fk}) not in schematic", d.name),
                    device_id: Some(d.name.clone()),
                    expected_family: None,
                    actual_family: Some(fk),
                    nets: d
                        .kind
                        .pins_with_roles()
                        .into_iter()
                        .map(|(n, _)| n)
                        .collect(),
                    expected_value: None,
                    actual_value: None,
                    unit: None,
                    bbox_nm: Some(d.bbox_nm),
                });
                break;
            }
        }
    } else if sch_fams != ext_fams {
        // Same total device count, different family/channel types (e.g. NMOS vs PMOS swap).
        let exp = sch_fams
            .iter()
            .find(|(k, v)| ext_fams.get(*k).copied().unwrap_or(0) < **v)
            .map(|(k, _)| k.clone());
        let act = ext_fams
            .iter()
            .find(|(k, v)| sch_fams.get(*k).copied().unwrap_or(0) < **v)
            .map(|(k, _)| k.clone());
        let tag = sch_red
            .devices
            .iter()
            .find(|d| Some(d.kind.family_key()) == exp)
            .map(|d| d.kind.channel_mismatch_tag())
            .unwrap_or("DEV");
        let act_tag = ext_red
            .devices
            .iter()
            .find(|d| Some(d.kind.family_key()) == act)
            .map(|d| d.kind.channel_mismatch_tag())
            .unwrap_or("DEV");
        mismatches.push(LvsMismatchDetail {
            kind: LvsMismatchKind::DeviceTypeMismatch,
            cell_name: cell.clone(),
            message: format!(
                "device type mismatch: schematic expects {tag} ({:?}), layout extracted {act_tag} ({:?})",
                exp, act
            ),
            device_id: None,
            expected_family: exp,
            actual_family: act,
            nets: Vec::new(),
            expected_value: None,
            actual_value: None,
            unit: None,
            bbox_nm: ext_red.devices.first().map(|d| d.bbox_nm),
        });
    }

    if !mismatches.is_empty() {
        return Ok(MultiDeviceLvsReport {
            cell_name: cell.clone(),
            clean: false,
            schematic_devices_raw: schematic.devices.len(),
            layout_devices_raw: extracted.devices.len(),
            schematic_devices_reduced: sch_red.devices.len(),
            layout_devices_reduced: ext_red.devices.len(),
            matched_devices: 0,
            net_mapping: fixed_map,
            mismatches,
            flattened_fallback: false,
        });
    }

    // 4. Build bipartite graph for 1-WL + MRV backtracking isomorphism.
    let mut sch_net_set: BTreeSet<String> = fixed_map.keys().cloned().collect();
    for n in sch_dev_nets {
        sch_net_set.insert(n);
    }
    let mut ext_net_set: BTreeSet<String> = fixed_map.values().cloned().collect();
    for n in ext_dev_nets {
        ext_net_set.insert(n);
    }

    if sch_net_set.len() != ext_net_set.len() {
        mismatches.push(LvsMismatchDetail {
            kind: LvsMismatchKind::OpenNet,
            cell_name: cell.clone(),
            message: format!(
                "active net count mismatch: schematic has {}, layout extracted {}",
                sch_net_set.len(),
                ext_net_set.len()
            ),
            device_id: None,
            expected_family: None,
            actual_family: None,
            nets: Vec::new(),
            expected_value: Some(sch_net_set.len() as f64),
            actual_value: Some(ext_net_set.len() as f64),
            unit: Some("nets".into()),
            bbox_nm: None,
        });
        return Ok(MultiDeviceLvsReport {
            cell_name: cell.clone(),
            clean: false,
            schematic_devices_raw: schematic.devices.len(),
            layout_devices_raw: extracted.devices.len(),
            schematic_devices_reduced: sch_red.devices.len(),
            layout_devices_reduced: ext_red.devices.len(),
            matched_devices: 0,
            net_mapping: fixed_map,
            mismatches,
            flattened_fallback: false,
        });
    }

    let sch_nets: Vec<String> = sch_net_set.into_iter().collect();
    let ext_nets: Vec<String> = ext_net_set.into_iter().collect();
    let sch_idx: BTreeMap<&str, usize> = sch_nets
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();
    let ext_idx: BTreeMap<&str, usize> = ext_nets
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();

    let mut fam_ids: BTreeMap<String, usize> = BTreeMap::new();
    for fk in sch_fams.keys().chain(ext_fams.keys()) {
        let next_id = fam_ids.len();
        fam_ids.entry(fk.clone()).or_insert(next_id);
    }

    let build_devs = |raw: &[MultiDevice], imap: &BTreeMap<&str, usize>| -> Vec<MdIdxDev> {
        raw.iter()
            .map(|d| {
                let fid = fam_ids[&d.kind.family_key()];
                let mut pins: Vec<(usize, String)> = d
                    .kind
                    .pins_with_roles()
                    .into_iter()
                    .map(|(n, r)| (imap[n.as_str()], r))
                    .collect();
                pins.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
                let mut sig_pins: Vec<(String, usize)> =
                    pins.iter().map(|(ni, r)| (r.clone(), *ni)).collect();
                sig_pins.sort();
                MdIdxDev {
                    fam_id: fid,
                    pins,
                    sig_key: (fid, sig_pins),
                }
            })
            .collect()
    };

    let s_devs = build_devs(&sch_red.devices, &sch_idx);
    let e_devs = build_devs(&ext_red.devices, &ext_idx);
    let n_nets = sch_nets.len();

    let build_inc = |devs: &[MdIdxDev]| -> Vec<Vec<(usize, String)>> {
        let mut inc = vec![Vec::new(); n_nets];
        for (di, d) in devs.iter().enumerate() {
            for (ni, role) in &d.pins {
                inc[*ni].push((di, role.clone()));
            }
        }
        inc
    };
    let s_inc = build_inc(&s_devs);
    let e_inc = build_inc(&e_devs);

    let mut s_col = vec![0usize; n_nets];
    let mut e_col = vec![0usize; n_nets];
    for (pcol, (sp, ep)) in (1usize..).zip(fixed_map.iter()) {
        s_col[sch_idx[sp.as_str()]] = pcol;
        e_col[ext_idx[ep.as_str()]] = pcol;
    }

    // Pass A: strict topology + parameter tolerance check.
    let mut budget = 8_192usize;
    let ctx_strict = MdIsoCtx {
        s_devs: &s_devs,
        e_devs: &e_devs,
        s_raw: &sch_red.devices,
        e_raw: &ext_red.devices,
        s_inc: &s_inc,
        e_inc: &e_inc,
        check_params: true,
        tol_pct: cfg.param_tolerance_pct,
        cell_name: cell,
    };
    if let Some((perm, pairs, _)) =
        solve_md_iso(s_col.clone(), e_col.clone(), &ctx_strict, &mut budget)
    {
        let mut full_map = BTreeMap::new();
        for (si, &ei) in perm.iter().enumerate() {
            full_map.insert(sch_nets[si].clone(), ext_nets[ei].clone());
        }
        return Ok(MultiDeviceLvsReport {
            cell_name: cell.clone(),
            clean: true,
            schematic_devices_raw: schematic.devices.len(),
            layout_devices_raw: extracted.devices.len(),
            schematic_devices_reduced: sch_red.devices.len(),
            layout_devices_reduced: ext_red.devices.len(),
            matched_devices: pairs.len(),
            net_mapping: full_map,
            mismatches: Vec::new(),
            flattened_fallback: false,
        });
    }

    // Pass B: topology-only match to pinpoint exact PropertyOutOfTolerance!
    let mut budget_topo = 8_192usize;
    let ctx_topo = MdIsoCtx {
        check_params: false,
        ..ctx_strict
    };
    if let Some((perm, pairs, param_errs)) = solve_md_iso(s_col, e_col, &ctx_topo, &mut budget_topo)
    {
        let mut full_map = BTreeMap::new();
        for (si, &ei) in perm.iter().enumerate() {
            full_map.insert(sch_nets[si].clone(), ext_nets[ei].clone());
        }
        return Ok(MultiDeviceLvsReport {
            cell_name: cell.clone(),
            clean: param_errs.is_empty(),
            schematic_devices_raw: schematic.devices.len(),
            layout_devices_raw: extracted.devices.len(),
            schematic_devices_reduced: sch_red.devices.len(),
            layout_devices_reduced: ext_red.devices.len(),
            matched_devices: pairs.len(),
            net_mapping: full_map,
            mismatches: param_errs,
            flattened_fallback: false,
        });
    }

    // Pass C: topology mismatch with matching counts & families -> pinpoint SwappedNet!
    let mut bad_nets = Vec::new();
    for sd in &sch_red.devices {
        let s_pins: BTreeMap<String, String> = sd
            .kind
            .pins_with_roles()
            .into_iter()
            .map(|(n, r)| (r, n))
            .collect();
        let best_ext = ext_red
            .devices
            .iter()
            .find(|ed| ed.kind.family_key() == sd.kind.family_key());
        if let Some(ed) = best_ext {
            for (en, er) in ed.kind.pins_with_roles() {
                if let Some(sn) = s_pins.get(&er) {
                    if sn != &en && !bad_nets.contains(sn) {
                        bad_nets.push(sn.clone());
                    }
                    if sn != &en && !bad_nets.contains(&en) {
                        bad_nets.push(en);
                    }
                }
            }
        }
    }
    mismatches.push(LvsMismatchDetail {
        kind: LvsMismatchKind::SwappedNet,
        cell_name: cell.clone(),
        message: format!(
            "topological pin/net mismatch (possible swapped net(s): {})",
            if bad_nets.is_empty() {
                "unknown".to_string()
            } else {
                bad_nets.join(", ")
            }
        ),
        device_id: sch_red.devices.first().map(|d| d.name.clone()),
        expected_family: None,
        actual_family: None,
        nets: bad_nets,
        expected_value: None,
        actual_value: None,
        unit: None,
        bbox_nm: ext_red.devices.first().map(|d| d.bbox_nm),
    });

    Ok(MultiDeviceLvsReport {
        cell_name: cell.clone(),
        clean: false,
        schematic_devices_raw: schematic.devices.len(),
        layout_devices_raw: extracted.devices.len(),
        schematic_devices_reduced: sch_red.devices.len(),
        layout_devices_reduced: ext_red.devices.len(),
        matched_devices: 0,
        net_mapping: fixed_map,
        mismatches,
        flattened_fallback: false,
    })
}

struct FlattenCtx<'a> {
    design: &'a HierarchicalLvsDesign,
    out_layout: LayoutCell,
    out_markers: Vec<DeviceMarker>,
    out_sch_devs: Vec<MultiDevice>,
    stack: Vec<String>,
}

fn flatten_hier_cell(
    ctx: &mut FlattenCtx<'_>,
    cell_name: &str,
    dx: i32,
    dy: i32,
    prefix: &str,
    depth: usize,
    port_remap: Option<&BTreeMap<String, String>>,
) -> Result<(), String> {
    if ctx.stack.iter().any(|s| s == cell_name) {
        return Err(format!("cyclic hierarchical LVS cell '{cell_name}'"));
    }
    let Some(cell) = ctx.design.cells.get(cell_name) else {
        return Err(format!("missing hierarchical LVS cell '{cell_name}'"));
    };
    ctx.stack.push(cell_name.to_string());
    for lr in &cell.layout.rects {
        ctx.out_layout.rects.push(crate::layout::LayoutRect {
            layer: lr.layer,
            rect: lr.rect.translate(dx, dy),
        });
    }
    for lbl in &cell.layout.labels {
        if depth == 0 || matches!(lbl.text.as_str(), "VDD" | "VSS" | "GND") {
            ctx.out_layout.labels.push(crate::layout::LayoutLabel {
                layer: lbl.layer,
                x_nm: lbl.x_nm + dx,
                y_nm: lbl.y_nm + dy,
                text: lbl.text.clone(),
            });
        }
    }
    for m in &cell.markers {
        ctx.out_markers.push(DeviceMarker {
            bbox_nm: BBoxNm::new(
                m.bbox_nm.x0 + i64::from(dx),
                m.bbox_nm.y0 + i64::from(dy),
                m.bbox_nm.x1 + i64::from(dx),
                m.bbox_nm.y1 + i64::from(dy),
            ),
            family: m.family.clone(),
            sheet_r_ohm_sq: m.sheet_r_ohm_sq,
            cap_ff_per_um2: m.cap_ff_per_um2,
        });
    }
    for d in &cell.schematic.devices {
        if !matches!(d.kind, ExtractedDeviceKind::Subckt { .. }) {
            let mut dc = d.clone();
            dc.name = if prefix.is_empty() {
                d.name.clone()
            } else {
                format!("{prefix}/{}", d.name)
            };
            if let Some(rmap) = port_remap {
                for (old_n, _) in dc.kind.pins_with_roles() {
                    if let Some(new_n) = rmap.get(&old_n) {
                        dc.kind.remap_net(&old_n, new_n);
                    } else if !matches!(old_n.as_str(), "VDD" | "VSS" | "GND") {
                        let scoped = format!("{prefix}::{old_n}");
                        dc.kind.remap_net(&old_n, &scoped);
                    }
                }
            }
            ctx.out_sch_devs.push(dc);
        }
    }
    for inst in &cell.subcell_instances {
        let mut child_map = BTreeMap::new();
        for (cp, pn) in &inst.port_map {
            let mapped = if let Some(rmap) = port_remap {
                rmap.get(pn).cloned().unwrap_or_else(|| {
                    if matches!(pn.as_str(), "VDD" | "VSS" | "GND") {
                        pn.clone()
                    } else {
                        format!("{prefix}::{pn}")
                    }
                })
            } else {
                pn.clone()
            };
            child_map.insert(cp.clone(), mapped);
        }
        let child_prefix = if prefix.is_empty() {
            inst.inst_name.clone()
        } else {
            format!("{prefix}/{}", inst.inst_name)
        };
        flatten_hier_cell(
            ctx,
            &inst.cell_name,
            dx + inst.origin_x_nm,
            dy + inst.origin_y_nm,
            &child_prefix,
            depth + 1,
            Some(&child_map),
        )?;
    }
    ctx.stack.pop();
    Ok(())
}

/// Run hierarchical bottom-up LVS across a `HierarchicalLvsDesign`, abstracting verified
/// subcells as black boxes and selectively flattening only on mismatch for exact diagnostics.
pub fn run_hierarchical_lvs(
    design: &HierarchicalLvsDesign,
    cfg: &LvsReductionConfig,
) -> Result<HierarchicalLvsReport, String> {
    if !design.cells.contains_key(&design.top_cell) {
        return Err(format!(
            "top cell '{}' not found in hierarchical LVS design",
            design.top_cell
        ));
    }

    // Topological bottom-up order.
    let mut visited = BTreeSet::new();
    let mut visiting = BTreeSet::new();
    let mut order = Vec::new();
    fn dfs(
        name: &str,
        design: &HierarchicalLvsDesign,
        visiting: &mut BTreeSet<String>,
        visited: &mut BTreeSet<String>,
        order: &mut Vec<String>,
    ) -> Result<(), String> {
        if visited.contains(name) {
            return Ok(());
        }
        if !visiting.insert(name.to_string()) {
            return Err(format!("cyclic subcell dependency at '{name}'"));
        }
        let cell = design
            .cells
            .get(name)
            .ok_or_else(|| format!("undefined subcell '{name}'"))?;
        let mut children: Vec<String> = cell
            .subcell_instances
            .iter()
            .map(|i| i.cell_name.clone())
            .collect();
        children.sort();
        children.dedup();
        for ch in children {
            dfs(&ch, design, visiting, visited, order)?;
        }
        visiting.remove(name);
        visited.insert(name.to_string());
        order.push(name.to_string());
        Ok(())
    }
    dfs(
        &design.top_cell,
        design,
        &mut visiting,
        &mut visited,
        &mut order,
    )?;

    let mut cell_reports: BTreeMap<String, MultiDeviceLvsReport> = BTreeMap::new();
    let mut verified_blackboxes: BTreeSet<String> = BTreeSet::new();
    let mut flattened_cells: Vec<String> = Vec::new();

    for cname in &order {
        let cell = &design.cells[cname];
        let all_children_verified = cell
            .subcell_instances
            .iter()
            .all(|i| verified_blackboxes.contains(&i.cell_name));

        if all_children_verified {
            let ext = extract_multi_device_with_blackboxes(
                &cell.layout,
                &cell.markers,
                &cell.subcell_instances,
            )?;
            let rep = run_multi_device_lvs(&cell.schematic, &ext, cfg)?;
            if rep.clean {
                if cname != &design.top_cell {
                    verified_blackboxes.insert(cname.clone());
                }
                cell_reports.insert(cname.clone(), rep);
                continue;
            }
        }

        // Selective flattening fallback to pinpoint root-cause transistor/net/property defect.
        flattened_cells.push(cname.clone());
        let mut fctx = FlattenCtx {
            design,
            out_layout: LayoutCell::new(cname),
            out_markers: Vec::new(),
            out_sch_devs: Vec::new(),
            stack: Vec::new(),
        };
        flatten_hier_cell(&mut fctx, cname, 0, 0, "", 0, None)?;
        let flat_layout = fctx.out_layout;
        let flat_markers = fctx.out_markers;
        let flat_sch_devs = fctx.out_sch_devs;
        let flat_ext = extract_multi_device_netlist(&flat_layout, &flat_markers)?;
        let mut flat_nets: BTreeSet<String> = cell.ports.iter().cloned().collect();
        for d in &flat_sch_devs {
            for (n, _) in d.kind.pins_with_roles() {
                flat_nets.insert(n);
            }
        }
        let flat_sch = MultiDeviceNetlist {
            cell_name: cname.clone(),
            ports: cell.ports.clone(),
            nets: flat_nets.into_iter().collect(),
            devices: flat_sch_devs,
            shorted_labels: Vec::new(),
            floating_wells: Vec::new(),
            orphaned_vias: 0,
            orphaned_via_boxes: Vec::new(),
        };
        let mut rep = run_multi_device_lvs(&flat_sch, &flat_ext, cfg)?;
        rep.flattened_fallback = true;
        cell_reports.insert(cname.clone(), rep);
    }

    let top_report = cell_reports[&design.top_cell].clone();
    let clean = top_report.clean && cell_reports.values().all(|r| r.clean);
    Ok(HierarchicalLvsReport {
        top_cell: design.top_cell.clone(),
        clean,
        cell_reports,
        verified_blackboxes: verified_blackboxes.into_iter().collect(),
        flattened_cells,
        top_report,
    })
}

/// Build a showcase silicon coupon containing all 5 primitive device classes
/// (MOSFET + BJT + poly resistor + MIM capacitor + diffusion diode) with matching golden netlist.
pub fn build_multi_device_showcase_coupon(
) -> Result<(LayoutCell, Vec<DeviceMarker>, MultiDeviceNetlist), String> {
    let mut cell = LayoutCell::new("sky130_multi_device_showcase");
    let mut markers = Vec::new();

    // 1. NMOS FET at x=0..4000, y=0..3000
    cell.add_rect(Sky130Layer::Tap, 0, 0, 600, 500);
    cell.add_rect(Sky130Layer::Psdm, 0, 0, 600, 500);
    cell.add_rect(Sky130Layer::Licon, 200, 150, 400, 350);
    cell.add_rect(Sky130Layer::Li1, 150, 100, 450, 400);
    cell.add_label(Sky130Layer::Li1, 300, 250, "VSS");

    cell.add_rect(Sky130Layer::Diff, 800, 800, 3_600, 1_800);
    cell.add_rect(Sky130Layer::Nsdm, 700, 700, 3_700, 1_900);
    cell.add_rect(Sky130Layer::Poly, 2_000, 500, 2_300, 2_300);
    cell.add_rect(Sky130Layer::Licon, 1_000, 1_100, 1_400, 1_500);
    cell.add_rect(Sky130Layer::Li1, 900, 1_000, 1_500, 1_600);
    cell.add_label(Sky130Layer::Li1, 1_200, 1_300, "S_M");
    cell.add_rect(Sky130Layer::Licon, 2_900, 1_100, 3_300, 1_500);
    cell.add_rect(Sky130Layer::Li1, 2_800, 1_000, 3_400, 1_600);
    cell.add_label(Sky130Layer::Li1, 3_100, 1_300, "D_M");
    cell.add_rect(Sky130Layer::Licon, 2_050, 2_050, 2_250, 2_250);
    cell.add_rect(Sky130Layer::Li1, 2_000, 2_000, 2_300, 2_300);
    cell.add_label(Sky130Layer::Li1, 2_150, 2_150, "G_M");

    // 2. High-sheet poly resistor at x=6000..12000, y=500..1000
    cell.add_rect(Sky130Layer::Poly, 6_000, 500, 12_000, 1_000);
    cell.add_rect(Sky130Layer::Licon, 6_100, 600, 6_400, 900);
    cell.add_rect(Sky130Layer::Li1, 6_050, 550, 6_450, 950);
    cell.add_label(Sky130Layer::Li1, 6_250, 750, "R_P");
    cell.add_rect(Sky130Layer::Licon, 11_600, 600, 11_900, 900);
    cell.add_rect(Sky130Layer::Li1, 11_550, 550, 11_950, 950);
    cell.add_label(Sky130Layer::Li1, 11_750, 750, "R_N");
    markers.push(DeviceMarker {
        bbox_nm: BBoxNm::new(7_000, 500, 11_000, 1_000),
        family: "sky130_fd_pr__res_high".into(),
        sheet_r_ohm_sq: None,
        cap_ff_per_um2: None,
    });

    // 3. MIM capacitor at x=14000..19000, y=0..5000 (4000x4000 nm^2 = 16 um^2 * 2 fF/um^2 = 32 fF)
    cell.add_rect(Sky130Layer::Met3, 14_000, 0, 19_000, 5_000);
    cell.add_rect(Sky130Layer::Capm, 14_500, 500, 18_500, 4_500);
    cell.add_rect(Sky130Layer::Met4, 14_500, 500, 18_500, 4_500);
    cell.add_label(Sky130Layer::Met3, 14_200, 200, "C_BOT");
    cell.add_label(Sky130Layer::Met4, 16_500, 2_500, "C_TOP");

    // 4. Vertical NPN BJT at x=22000..28000, y=0..6000
    cell.add_rect(Sky130Layer::Nwell, 22_000, 0, 28_000, 6_000);
    cell.add_rect(Sky130Layer::Diff, 24_000, 2_000, 26_000, 4_000);
    cell.add_rect(Sky130Layer::Tap, 23_000, 1_000, 23_800, 5_000);
    cell.add_rect(Sky130Layer::Tap, 26_600, 1_000, 27_400, 5_000);
    cell.add_rect(Sky130Layer::Licon, 24_500, 2_500, 25_500, 3_500);
    cell.add_rect(Sky130Layer::Li1, 24_400, 2_400, 25_600, 3_600);
    cell.add_label(Sky130Layer::Li1, 25_000, 3_000, "Q_E");
    cell.add_rect(Sky130Layer::Licon, 23_200, 2_500, 23_600, 3_500);
    cell.add_rect(Sky130Layer::Li1, 23_100, 2_400, 23_700, 3_600);
    cell.add_label(Sky130Layer::Li1, 23_400, 3_000, "Q_B");
    cell.add_rect(Sky130Layer::Licon, 26_800, 2_500, 27_200, 3_500);
    cell.add_rect(Sky130Layer::Li1, 26_700, 2_400, 27_300, 3_600);
    cell.add_label(Sky130Layer::Li1, 27_000, 3_000, "Q_C");
    markers.push(DeviceMarker {
        bbox_nm: BBoxNm::new(22_500, 500, 27_500, 5_500),
        family: "sky130_fd_pr__npn_05v0".into(),
        sheet_r_ohm_sq: None,
        cap_ff_per_um2: None,
    });

    // 5. Diffusion diode (N+/P-sub) at x=31000..33000, y=1000..3000
    cell.add_rect(Sky130Layer::Diff, 31_000, 1_000, 33_000, 3_000);
    cell.add_rect(Sky130Layer::Nsdm, 30_900, 900, 33_100, 3_100);
    cell.add_rect(Sky130Layer::Licon, 31_500, 1_500, 32_500, 2_500);
    cell.add_rect(Sky130Layer::Li1, 31_400, 1_400, 32_600, 2_600);
    cell.add_label(Sky130Layer::Li1, 32_000, 2_000, "D_K");
    markers.push(DeviceMarker {
        bbox_nm: BBoxNm::new(30_800, 800, 33_200, 3_200),
        family: "sky130_fd_pr__diodes".into(),
        sheet_r_ohm_sq: None,
        cap_ff_per_um2: None,
    });

    let golden = MultiDeviceNetlist {
        cell_name: "sky130_multi_device_showcase".into(),
        ports: vec![
            "VSS".into(),
            "S_M".into(),
            "D_M".into(),
            "G_M".into(),
            "R_P".into(),
            "R_N".into(),
            "C_BOT".into(),
            "C_TOP".into(),
            "Q_E".into(),
            "Q_B".into(),
            "Q_C".into(),
            "D_K".into(),
        ],
        nets: vec![
            "VSS".into(),
            "S_M".into(),
            "D_M".into(),
            "G_M".into(),
            "R_P".into(),
            "R_N".into(),
            "C_BOT".into(),
            "C_TOP".into(),
            "Q_E".into(),
            "Q_B".into(),
            "Q_C".into(),
            "D_K".into(),
        ],
        devices: vec![
            MultiDevice {
                name: "MN0".into(),
                kind: ExtractedDeviceKind::Mosfet {
                    channel: MosChannelType::Nmos,
                    family: "sky130_fd_pr__nfet_01v8".into(),
                    gate: "G_M".into(),
                    src: "S_M".into(),
                    drn: "D_M".into(),
                    bulk: "VSS".into(),
                    w_nm: 1_000,
                    l_nm: 300,
                    as_nm2: 1_200_000,
                    ad_nm2: 1_300_000,
                    ps_nm: 4_400,
                    pd_nm: 4_600,
                    fingers: 1,
                },
                bbox_nm: BBoxNm::new(2_000, 800, 2_300, 1_800),
            },
            MultiDevice {
                name: "R0".into(),
                kind: ExtractedDeviceKind::Resistor {
                    family: "sky130_fd_pr__res_high".into(),
                    p: "R_P".into(),
                    n: "R_N".into(),
                    length_nm: 4_000,
                    width_nm: 500,
                    r_ohm: 2_400.0,
                },
                bbox_nm: BBoxNm::new(7_000, 500, 11_000, 1_000),
            },
            MultiDevice {
                name: "C0".into(),
                kind: ExtractedDeviceKind::Capacitor {
                    family: "sky130_fd_pr__cap_mim".into(),
                    p: "C_TOP".into(),
                    n: "C_BOT".into(),
                    area_nm2: 16_000_000,
                    c_ff: 32.0,
                },
                bbox_nm: BBoxNm::new(14_500, 500, 18_500, 4_500),
            },
            MultiDevice {
                name: "Q0".into(),
                kind: ExtractedDeviceKind::Bjt {
                    is_pnp: false,
                    family: "sky130_fd_pr__npn_05v0".into(),
                    collector: "Q_C".into(),
                    base: "Q_B".into(),
                    emitter: "Q_E".into(),
                    emitter_area_nm2: 4_000_000,
                },
                bbox_nm: BBoxNm::new(22_500, 500, 27_500, 5_500),
            },
            MultiDevice {
                name: "D0".into(),
                kind: ExtractedDeviceKind::Diode {
                    family: "sky130_fd_pr__diodes".into(),
                    anode: "VSS".into(),
                    cathode: "D_K".into(),
                    area_nm2: 4_000_000,
                    perim_nm: 8_000,
                },
                bbox_nm: BBoxNm::new(31_000, 1_000, 33_000, 3_000),
            },
        ],
        shorted_labels: Vec::new(),
        floating_wells: Vec::new(),
        orphaned_vias: 0,
        orphaned_via_boxes: Vec::new(),
    };

    Ok((cell, markers, golden))
}

/// Build a genuine hierarchical 4-op SKY130A ALU LVS design (`inv_1`, `nand2_1`, `nor2_1`,
/// `alu_bit_slice`, and `alu{bit_width}`) supporting 8, 16, 32, or arbitrary widths >= 1.
pub fn build_hierarchical_alu_lvs_design(
    bit_width: usize,
) -> Result<HierarchicalLvsDesign, String> {
    if bit_width == 0 || bit_width > 64 {
        return Err(format!(
            "hierarchical ALU LVS bit_width {bit_width} out of range 1..=64"
        ));
    }

    let (mut inv_cell, mut nand_cell, mut nor_cell) = alu_std_cell_masters();
    let cell_h = alu_cell_height_nm();

    let add_std_labels = |cell: &mut LayoutCell, kind: StdCellKind| {
        let w = alu_cell_width_nm(kind);
        let ((ax, ay), b_opt, (yx, yy)) = alu_cell_pin_offsets(kind);
        cell.add_label(Sky130Layer::Met1Label, ax, ay, "A");
        if let Some((bx, by)) = b_opt {
            cell.add_label(Sky130Layer::Met1Label, bx, by, "B");
        }
        cell.add_label(Sky130Layer::Met1Label, yx, yy, "Y");
        cell.add_label(Sky130Layer::Met1Label, w / 2, 120, "VSS");
        cell.add_label(Sky130Layer::Met1Label, w / 2, cell_h - 120, "VDD");
    };
    add_std_labels(&mut inv_cell, StdCellKind::Inv1);
    add_std_labels(&mut nand_cell, StdCellKind::Nand2);
    add_std_labels(&mut nor_cell, StdCellKind::Nor2);

    let mut cells: BTreeMap<String, HierarchicalLvsCell> = BTreeMap::new();

    // Leaf masters (exact transistor-level schematics).
    let inv_sch_raw = schematic_inv1(420, 840, 150);
    let nand_sch_raw = schematic_nand2(420, 840, 150);
    let nor_sch_raw = schematic_nor2(420, 840, 150);
    let lift_leaf = |s: &LvsSchematic, name: &str| -> MultiDeviceNetlist {
        let devs = s
            .devices
            .iter()
            .map(|d| MultiDevice {
                name: d.name.clone(),
                kind: ExtractedDeviceKind::Mosfet {
                    channel: d.channel,
                    family: if d.channel == MosChannelType::Nmos {
                        "sky130_fd_pr__nfet_01v8".into()
                    } else {
                        "sky130_fd_pr__pfet_01v8".into()
                    },
                    gate: d.gate.clone(),
                    src: d.src.clone(),
                    drn: d.drn.clone(),
                    bulk: if d.channel == MosChannelType::Nmos {
                        "VSS".into()
                    } else {
                        "VDD".into()
                    },
                    w_nm: i64::from(d.w_nm),
                    l_nm: i64::from(d.l_nm),
                    as_nm2: 100_000,
                    ad_nm2: 100_000,
                    ps_nm: 1_000,
                    pd_nm: 1_000,
                    fingers: 1,
                },
                bbox_nm: BBoxNm::new(0, 0, 1_000, 1_000),
            })
            .collect();
        let mut nets: BTreeSet<String> = s.ports.iter().cloned().collect();
        for d in &s.devices {
            nets.insert(d.gate.clone());
            nets.insert(d.src.clone());
            nets.insert(d.drn.clone());
        }
        MultiDeviceNetlist {
            cell_name: name.to_string(),
            ports: s.ports.clone(),
            nets: nets.into_iter().collect(),
            devices: devs,
            shorted_labels: Vec::new(),
            floating_wells: Vec::new(),
            orphaned_vias: 0,
            orphaned_via_boxes: Vec::new(),
        }
    };

    let inv_name = StdCellKind::Inv1.cell_name();
    let nand_name = StdCellKind::Nand2.cell_name();
    let nor_name = StdCellKind::Nor2.cell_name();

    cells.insert(
        inv_name.into(),
        HierarchicalLvsCell {
            name: inv_name.into(),
            ports: inv_sch_raw.ports.clone(),
            layout: inv_cell,
            markers: Vec::new(),
            schematic: lift_leaf(&inv_sch_raw, inv_name),
            subcell_instances: Vec::new(),
        },
    );
    cells.insert(
        nand_name.into(),
        HierarchicalLvsCell {
            name: nand_name.into(),
            ports: nand_sch_raw.ports.clone(),
            layout: nand_cell,
            markers: Vec::new(),
            schematic: lift_leaf(&nand_sch_raw, nand_name),
            subcell_instances: Vec::new(),
        },
    );
    cells.insert(
        nor_name.into(),
        HierarchicalLvsCell {
            name: nor_name.into(),
            ports: nor_sch_raw.ports.clone(),
            layout: nor_cell,
            markers: Vec::new(),
            schematic: lift_leaf(&nor_sch_raw, nor_name),
            subcell_instances: Vec::new(),
        },
    );

    // Helper: route a horizontal Met1 track + Met2 risers + Via1 pins for a net inside a parent cell.
    let route_net_m1_m2 = |cell: &mut LayoutCell,
                           net: &str,
                           pins: &[(i32, i32)],
                           track_y: i32,
                           label_on_first: bool| {
        if pins.is_empty() {
            return;
        }
        let min_x = pins.iter().map(|p| p.0).min().unwrap();
        let max_x = pins.iter().map(|p| p.0).max().unwrap();
        cell.add_rect(
            Sky130Layer::Met1,
            min_x - 105,
            track_y - 95,
            max_x + 105,
            track_y + 95,
        );
        for &(px, py) in pins {
            let y0 = py.min(track_y) - 100;
            let y1 = py.max(track_y) + 100;
            cell.add_rect(Sky130Layer::Met1, px - 105, py - 105, px + 105, py + 105);
            cell.add_rect(Sky130Layer::Via1, px - 75, py - 75, px + 75, py + 75);
            cell.add_rect(Sky130Layer::Met2, px - 105, y0, px + 105, y1);
            cell.add_rect(
                Sky130Layer::Via1,
                px - 75,
                track_y - 75,
                px + 75,
                track_y + 75,
            );
        }
        if label_on_first {
            cell.add_label(Sky130Layer::Met1Label, (min_x + max_x) / 2, track_y, net);
        }
    };

    // 1-bit ALU slice (`alu_bit_slice`) with 21 real standard-cell instances + well taps.
    let slice_gates: Vec<(&str, StdCellKind, &str, Option<&str>, &str)> = vec![
        ("G01", StdCellKind::Nand2, "a", Some("b"), "nand_ab"),
        ("G02", StdCellKind::Inv1, "nand_ab", None, "and_ab"),
        ("G03", StdCellKind::Nor2, "a", Some("b"), "nor_ab"),
        ("G04", StdCellKind::Inv1, "nor_ab", None, "or_ab"),
        ("G05", StdCellKind::Nand2, "a", Some("nand_ab"), "xt1"),
        ("G06", StdCellKind::Nand2, "b", Some("nand_ab"), "xt2"),
        ("G07", StdCellKind::Nand2, "xt1", Some("xt2"), "xor_ab"),
        ("G08", StdCellKind::Nand2, "xor_ab", Some("cin"), "st0"),
        ("G09", StdCellKind::Nand2, "xor_ab", Some("st0"), "st1"),
        ("G10", StdCellKind::Nand2, "cin", Some("st0"), "st2"),
        ("G11", StdCellKind::Nand2, "st1", Some("st2"), "sum_k"),
        ("G12", StdCellKind::Nand2, "st0", Some("nand_ab"), "cout"),
        ("G13", StdCellKind::Nand2, "sum_k", Some("op0_n"), "m0a"),
        ("G14", StdCellKind::Nand2, "and_ab", Some("op0"), "m0b"),
        ("G15", StdCellKind::Nand2, "m0a", Some("m0b"), "m01"),
        ("G16", StdCellKind::Nand2, "or_ab", Some("op0_n"), "m1a"),
        ("G17", StdCellKind::Nand2, "xor_ab", Some("op0"), "m1b"),
        ("G18", StdCellKind::Nand2, "m1a", Some("m1b"), "m12"),
        ("G19", StdCellKind::Nand2, "m01", Some("op1_n"), "mfa"),
        ("G20", StdCellKind::Nand2, "m12", Some("op1"), "mfb"),
        ("G21", StdCellKind::Nand2, "mfa", Some("mfb"), "y"),
    ];
    let slice_ports = vec![
        "VDD".into(),
        "VSS".into(),
        "a".into(),
        "b".into(),
        "cin".into(),
        "op0".into(),
        "op0_n".into(),
        "op1".into(),
        "op1_n".into(),
        "cout".into(),
        "y".into(),
    ];
    let mut slice_layout = LayoutCell::new("alu_bit_slice");
    let tap = build_sky130_well_tap();
    // Place leading well-tap so slice Nwell is properly tied to VDD.
    for lr in &tap.rects {
        slice_layout.rects.push(lr.clone());
    }
    let mut cursor_x = 1_360i32;
    let mut slice_insts = Vec::new();
    let mut slice_sch_devs = Vec::new();
    let mut slice_net_pins: BTreeMap<String, Vec<(i32, i32)>> = BTreeMap::new();
    let mut slice_all_nets: BTreeSet<String> = slice_ports.iter().cloned().collect();

    for &(iname, kind, a, b_opt, y) in &slice_gates {
        let w = alu_cell_width_nm(kind);
        let ((ax, ay), b_pin, (yx, yy)) = alu_cell_pin_offsets(kind);
        let mut pmap = BTreeMap::new();
        pmap.insert("VDD".into(), "VDD".into());
        pmap.insert("VSS".into(), "VSS".into());
        pmap.insert("A".into(), a.into());
        pmap.insert("Y".into(), y.into());
        let mut ppins = vec![
            ("VSS".into(), Sky130Layer::Met1, w / 2, 120),
            ("VDD".into(), Sky130Layer::Met1, w / 2, cell_h - 120),
            ("A".into(), Sky130Layer::Met1, ax, ay),
            ("Y".into(), Sky130Layer::Met1, yx, yy),
        ];
        slice_net_pins
            .entry(a.into())
            .or_default()
            .push((cursor_x + ax, ay));
        slice_net_pins
            .entry(y.into())
            .or_default()
            .push((cursor_x + yx, yy));
        slice_all_nets.insert(a.into());
        slice_all_nets.insert(y.into());
        if let (Some(bn), Some((bx, by))) = (b_opt, b_pin) {
            pmap.insert("B".into(), bn.into());
            ppins.push(("B".into(), Sky130Layer::Met1, bx, by));
            slice_net_pins
                .entry(bn.into())
                .or_default()
                .push((cursor_x + bx, by));
            slice_all_nets.insert(bn.into());
        }
        slice_layout.add_ref(kind.cell_name(), cursor_x, 0);
        slice_insts.push(HierarchicalSubcellInst {
            inst_name: iname.into(),
            cell_name: kind.cell_name().into(),
            origin_x_nm: cursor_x,
            origin_y_nm: 0,
            port_map: pmap.clone(),
            port_pins: ppins,
        });
        slice_sch_devs.push(MultiDevice {
            name: iname.into(),
            kind: ExtractedDeviceKind::Subckt {
                cell_name: kind.cell_name().into(),
                ports: pmap,
            },
            bbox_nm: BBoxNm::new(
                i64::from(cursor_x),
                0,
                i64::from(cursor_x + w),
                i64::from(cell_h),
            ),
        });
        cursor_x += w + 400;
    }

    // Continuous VDD/VSS Met1 rails across the whole slice (connecting tap + all subcell rails).
    slice_layout.add_rect(Sky130Layer::Met1, 0, 0, cursor_x, 240);
    slice_layout.add_rect(Sky130Layer::Met1, 0, cell_h - 240, cursor_x, cell_h);
    slice_layout.add_label(Sky130Layer::Met1Label, cursor_x / 2, 120, "VSS");
    slice_layout.add_label(Sky130Layer::Met1Label, cursor_x / 2, cell_h - 120, "VDD");

    // Dedicated horizontal Met1 routing tracks above cell row for every signal net in slice.
    let slice_port_set: BTreeSet<&str> = slice_ports.iter().map(String::as_str).collect();
    let mut slice_port_pins: Vec<(String, Sky130Layer, i32, i32)> = vec![
        ("VSS".into(), Sky130Layer::Met1, 680, 120),
        ("VDD".into(), Sky130Layer::Met1, 680, cell_h - 120),
    ];
    for (track_idx, (net, pins)) in slice_net_pins.iter().enumerate() {
        let ty = cell_h + 600 + (track_idx as i32) * 480;
        let is_port = slice_port_set.contains(net.as_str());
        route_net_m1_m2(&mut slice_layout, net, pins, ty, is_port);
        if is_port {
            let min_x = pins.iter().map(|p| p.0).min().unwrap();
            let max_x = pins.iter().map(|p| p.0).max().unwrap();
            slice_port_pins.push((net.clone(), Sky130Layer::Met1, (min_x + max_x) / 2, ty));
        }
    }

    cells.insert(
        "alu_bit_slice".into(),
        HierarchicalLvsCell {
            name: "alu_bit_slice".into(),
            ports: slice_ports.clone(),
            layout: slice_layout,
            markers: Vec::new(),
            schematic: MultiDeviceNetlist {
                cell_name: "alu_bit_slice".into(),
                ports: slice_ports,
                nets: slice_all_nets.into_iter().collect(),
                devices: slice_sch_devs,
                shorted_labels: Vec::new(),
                floating_wells: Vec::new(),
                orphaned_vias: 0,
                orphaned_via_boxes: Vec::new(),
            },
            subcell_instances: slice_insts,
        },
    );

    // Top-level `alu{bit_width}`: 2 opcode inverters + `bit_width` `alu_bit_slice` instances.
    let top_name = format!("alu{bit_width}");
    let mut top_ports = vec![
        "VDD".into(),
        "VSS".into(),
        "op0".into(),
        "op1".into(),
        "cin".into(),
        "cout".into(),
    ];
    for k in 0..bit_width {
        top_ports.push(format!("a{k}"));
        top_ports.push(format!("b{k}"));
        top_ports.push(format!("y{k}"));
    }
    let mut top_layout = LayoutCell::new(&top_name);
    let mut top_insts = Vec::new();
    let mut top_sch_devs = Vec::new();
    let mut top_nets: BTreeSet<String> = top_ports.iter().cloned().collect();
    top_nets.insert("op0_n".into());
    top_nets.insert("op1_n".into());
    for k in 1..bit_width {
        top_nets.insert(format!("c{k}"));
    }

    let inv_w = alu_cell_width_nm(StdCellKind::Inv1);
    let ((iax, iay), _, (iyx, iyy)) = alu_cell_pin_offsets(StdCellKind::Inv1);
    let mut top_net_pins: BTreeMap<String, Vec<(i32, i32)>> = BTreeMap::new();
    let mut top_inv_rail_ys: Vec<(i32, i32)> = Vec::new();

    for (idx, (iname, pin_a, pin_y)) in [("U_OP0N", "op0", "op0_n"), ("U_OP1N", "op1", "op1_n")]
        .into_iter()
        .enumerate()
    {
        let ox = 200;
        let oy = (idx as i32) * 5_000;
        top_inv_rail_ys.push((ox + inv_w / 2, oy));
        let mut pmap = BTreeMap::new();
        pmap.insert("VDD".into(), "VDD".into());
        pmap.insert("VSS".into(), "VSS".into());
        pmap.insert("A".into(), pin_a.into());
        pmap.insert("Y".into(), pin_y.into());
        let ppins = vec![
            ("VSS".into(), Sky130Layer::Met1, inv_w / 2, 120),
            ("VDD".into(), Sky130Layer::Met1, inv_w / 2, cell_h - 120),
            ("A".into(), Sky130Layer::Met1, iax, iay),
            ("Y".into(), Sky130Layer::Met1, iyx, iyy),
        ];
        // Dogleg A down to oy+600 and Y up to oy+2100 on Met2 so their Met3 stubs stay separated.
        let a_stub_y = oy + 600;
        let y_stub_y = oy + 2_100;
        top_layout.add_rect(
            Sky130Layer::Met1,
            ox + iax - 105,
            oy + iay - 105,
            ox + iax + 105,
            oy + iay + 105,
        );
        top_layout.add_rect(
            Sky130Layer::Via1,
            ox + iax - 75,
            oy + iay - 75,
            ox + iax + 75,
            oy + iay + 75,
        );
        top_layout.add_rect(
            Sky130Layer::Met2,
            ox + iax - 105,
            a_stub_y - 105,
            ox + iax + 105,
            oy + iay + 105,
        );
        top_layout.add_rect(
            Sky130Layer::Met1,
            ox + iyx - 105,
            oy + iyy - 105,
            ox + iyx + 105,
            oy + iyy + 105,
        );
        top_layout.add_rect(
            Sky130Layer::Via1,
            ox + iyx - 75,
            oy + iyy - 75,
            ox + iyx + 75,
            oy + iyy + 75,
        );
        top_layout.add_rect(
            Sky130Layer::Met2,
            ox + iyx - 105,
            oy + iyy - 105,
            ox + iyx + 105,
            y_stub_y + 105,
        );
        top_net_pins
            .entry(pin_a.into())
            .or_default()
            .push((ox + iax, a_stub_y));
        top_net_pins
            .entry(pin_y.into())
            .or_default()
            .push((ox + iyx, y_stub_y));
        top_layout.add_ref(inv_name, ox, oy);
        top_insts.push(HierarchicalSubcellInst {
            inst_name: iname.into(),
            cell_name: inv_name.into(),
            origin_x_nm: ox,
            origin_y_nm: oy,
            port_map: pmap.clone(),
            port_pins: ppins,
        });
        top_sch_devs.push(MultiDevice {
            name: iname.into(),
            kind: ExtractedDeviceKind::Subckt {
                cell_name: inv_name.into(),
                ports: pmap,
            },
            bbox_nm: BBoxNm::new(
                i64::from(ox),
                i64::from(oy),
                i64::from(ox + inv_w),
                i64::from(oy + cell_h),
            ),
        });
    }

    let row_base_y = 12_000i32;
    let row_pitch_y = 20_000i32;
    for k in 0..bit_width {
        let oy = row_base_y + (k as i32) * row_pitch_y;
        let a_n = format!("a{k}");
        let b_n = format!("b{k}");
        let y_n = format!("y{k}");
        let cin_n = if k == 0 {
            "cin".to_string()
        } else {
            format!("c{k}")
        };
        let cout_n = if k + 1 == bit_width {
            "cout".to_string()
        } else {
            format!("c{}", k + 1)
        };
        let mut pmap = BTreeMap::new();
        pmap.insert("VDD".into(), "VDD".into());
        pmap.insert("VSS".into(), "VSS".into());
        pmap.insert("a".into(), a_n.clone());
        pmap.insert("b".into(), b_n.clone());
        pmap.insert("y".into(), y_n.clone());
        pmap.insert("cin".into(), cin_n.clone());
        pmap.insert("cout".into(), cout_n.clone());
        pmap.insert("op0".into(), "op0".into());
        pmap.insert("op0_n".into(), "op0_n".into());
        pmap.insert("op1".into(), "op1".into());
        pmap.insert("op1_n".into(), "op1_n".into());

        for (sp, _, lx, ly) in &slice_port_pins {
            if let Some(pn) = pmap.get(sp) {
                if !matches!(pn.as_str(), "VDD" | "VSS") {
                    top_net_pins
                        .entry(pn.clone())
                        .or_default()
                        .push((*lx, oy + *ly));
                }
            }
        }
        top_layout.add_ref("alu_bit_slice", 0, oy);
        top_insts.push(HierarchicalSubcellInst {
            inst_name: format!("SLICE_{k}"),
            cell_name: "alu_bit_slice".into(),
            origin_x_nm: 0,
            origin_y_nm: oy,
            port_map: pmap.clone(),
            port_pins: slice_port_pins.clone(),
        });
        top_sch_devs.push(MultiDevice {
            name: format!("SLICE_{k}"),
            kind: ExtractedDeviceKind::Subckt {
                cell_name: "alu_bit_slice".into(),
                ports: pmap,
            },
            bbox_nm: BBoxNm::new(
                0,
                i64::from(oy),
                i64::from(cursor_x),
                i64::from(oy + cell_h),
            ),
        });
    }

    // Dedicated left-side Met4 power spines for VSS (x=-700) and VDD (x=-1300) — zero signal collisions!
    let max_y = row_base_y + (bit_width as i32) * row_pitch_y;
    let x_vss = -700i32;
    let x_vdd = -1_300i32;
    top_layout.add_rect(Sky130Layer::Met4, x_vss - 200, 0, x_vss + 200, max_y);
    top_layout.add_rect(Sky130Layer::Met4, x_vdd - 200, 0, x_vdd + 200, max_y);
    let mut stitch_rail = |pin_x: i32, y_cy: i32, x_pg: i32| {
        top_layout.add_rect(
            Sky130Layer::Met1,
            x_pg - 160,
            y_cy - 105,
            pin_x + 105,
            y_cy + 105,
        );
        top_layout.add_rect(
            Sky130Layer::Via1,
            x_pg - 75,
            y_cy - 75,
            x_pg + 75,
            y_cy + 75,
        );
        top_layout.add_rect(
            Sky130Layer::Met2,
            x_pg - 160,
            y_cy - 160,
            x_pg + 160,
            y_cy + 160,
        );
        top_layout.add_rect(
            Sky130Layer::Via2,
            x_pg - 100,
            y_cy - 100,
            x_pg + 100,
            y_cy + 100,
        );
        top_layout.add_rect(
            Sky130Layer::Met3,
            x_pg - 160,
            y_cy - 160,
            x_pg + 160,
            y_cy + 160,
        );
        top_layout.add_rect(
            Sky130Layer::Via3,
            x_pg - 100,
            y_cy - 100,
            x_pg + 100,
            y_cy + 100,
        );
    };
    for &(px, oy) in &top_inv_rail_ys {
        stitch_rail(px, oy + 120, x_vss);
        stitch_rail(px, oy + cell_h - 120, x_vdd);
    }
    for k in 0..bit_width {
        let oy = row_base_y + (k as i32) * row_pitch_y;
        stitch_rail(680, oy + 120, x_vss);
        stitch_rail(680, oy + cell_h - 120, x_vdd);
    }
    top_layout.add_label(Sky130Layer::Met1Label, x_vss, 120, "VSS");
    top_layout.add_label(Sky130Layer::Met1Label, x_vdd, cell_h - 120, "VDD");

    // Route every top-level signal net cleanly on its own horizontal Met1 bus + vertical Met2 risers.
    let top_port_set: BTreeSet<&str> = top_ports.iter().map(String::as_str).collect();
    let mut top_bus_x = cursor_x + 1_200;
    for (net, pins) in &top_net_pins {
        let is_port = top_port_set.contains(net.as_str());
        if pins.len() == 1 {
            let (px, py) = pins[0];
            top_layout.add_rect(Sky130Layer::Met1, px - 105, py - 105, px + 105, py + 105);
            if is_port {
                top_layout.add_label(Sky130Layer::Met1Label, px, py, net);
            }
            continue;
        }
        // Dedicated vertical Met2 spine at `top_bus_x` connected to every pin via Met3/Via2 stubs!
        // Note: use Met2 spine + Met3 horizontal stubs + Via1/Via2 so crossing vertical/horizontal nets NEVER short!
        let min_y = pins.iter().map(|p| p.1).min().unwrap();
        let max_y_p = pins.iter().map(|p| p.1).max().unwrap();
        let sx = top_bus_x;
        top_bus_x += 700;
        top_layout.add_rect(
            Sky130Layer::Met2,
            sx - 105,
            min_y - 105,
            sx + 105,
            max_y_p + 105,
        );
        for &(px, py) in pins {
            top_layout.add_rect(Sky130Layer::Met1, px - 105, py - 105, px + 105, py + 105);
            top_layout.add_rect(Sky130Layer::Via1, px - 75, py - 75, px + 75, py + 75);
            top_layout.add_rect(Sky130Layer::Met2, px - 105, py - 105, px + 105, py + 105);
            top_layout.add_rect(Sky130Layer::Via2, px - 100, py - 100, px + 100, py + 100);
            top_layout.add_rect(
                Sky130Layer::Met3,
                px.min(sx) - 160,
                py - 160,
                px.max(sx) + 160,
                py + 160,
            );
            top_layout.add_rect(Sky130Layer::Via2, sx - 100, py - 100, sx + 100, py + 100);
        }
        if is_port {
            let (p0x, p0y) = pins[0];
            top_layout.add_label(Sky130Layer::Met1Label, p0x, p0y, net);
        }
    }

    cells.insert(
        top_name.clone(),
        HierarchicalLvsCell {
            name: top_name.clone(),
            ports: top_ports.clone(),
            layout: top_layout,
            markers: Vec::new(),
            schematic: MultiDeviceNetlist {
                cell_name: top_name.clone(),
                ports: top_ports,
                nets: top_nets.into_iter().collect(),
                devices: top_sch_devs,
                shorted_labels: Vec::new(),
                floating_wells: Vec::new(),
                orphaned_vias: 0,
                orphaned_via_boxes: Vec::new(),
            },
            subcell_instances: top_insts,
        },
    );

    Ok(HierarchicalLvsDesign {
        top_cell: top_name,
        cells,
    })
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
