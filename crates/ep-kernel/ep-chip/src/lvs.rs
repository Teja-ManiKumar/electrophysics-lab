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
