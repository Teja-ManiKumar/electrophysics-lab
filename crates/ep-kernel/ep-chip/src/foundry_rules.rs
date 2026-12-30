//! TODO V2-1.1 — SKY130A Foundry Rule-Table Engine (Full Stack, Antenna & RCX).
//!
//! Loads and SHA-256-verifies the externalized SKY130A foundry rule pack
//! (`data/foundry-rules/sky130a_foundry_rules.json` + `MANIFEST.json`) and executes:
//! 1. Strict periphery DRC across `dnwell`/`nwell` through `via4`/`met5` + `capm`/`pad`
//!    (minimum width, exact square cut sizes, spacing, min area, exact enclosure margins,
//!    poly gate endcap, and `difftap.8`/`difftap.9` well rules).
//! 2. S8P 5-metal plasma-induced gate-oxide antenna signoff (vertical sidewall perimeter*FLT
//!    and horizontal cut area ratios with diffusion-diode `K` + `diode_bonus` protection).
//! 3. Foundry-table RCX using authoritative sheet/via resistance and 6x6 interlayer
//!    parallel-plate + downward/upward fringe capacitance tables.

use crate::layout::{DrcReport, DrcViolation, LayoutCell, RectNm, Sky130Layer};
use crate::lvs::{extract_layout_netlist, ExtractedNetlist};
use crate::rcx::{CouplingCap, NetParasitics, RcxReport};
use ep_core::sha256_hex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

pub const FOUNDRY_RULE_PACK_FORMAT: &str = "ep-chip/foundry-rule-pack/1";
pub const FOUNDRY_RULE_MANIFEST_FORMAT: &str = "ep-chip/foundry-rule-manifest/1";

/// Compact sealed SKY130A default JSON bytes (exact copy of `data/foundry-rules/sky130a_foundry_rules.json`,
/// verified at load time against the sealed `MANIFEST.json` SHA-256 digest).
const EMBEDDED_SKY130A_RULES_JSON: &[u8] =
    include_bytes!("../../../../data/foundry-rules/sky130a_foundry_rules.json");
const EMBEDDED_FOUNDRY_MANIFEST_JSON: &[u8] =
    include_bytes!("../../../../data/foundry-rules/MANIFEST.json");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundryManifestEntry {
    pub filename: String,
    pub process_node: String,
    pub byte_len: usize,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundryRuleManifest {
    pub format: String,
    pub files: Vec<FoundryManifestEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GdsLayerSpec {
    pub layer: Sky130Layer,
    pub gds_layer: i16,
    pub gds_datatype: i16,
    pub role: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerGeometryRule {
    pub layer: Sky130Layer,
    pub min_width_nm: i32,
    pub exact_square_cut_nm: Option<i32>,
    pub min_spacing_nm: i32,
    pub min_area_nm2: Option<i64>,
    pub width_rule_id: String,
    pub spacing_rule_id: String,
    pub area_rule_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerEnclosureRule {
    pub rule_id: String,
    pub inner_layer: Sky130Layer,
    pub outer_layer: Sky130Layer,
    pub min_margin_all_sides_nm: i32,
    pub min_margin_adjacent_side_nm: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AntennaAreaMode {
    VerticalSidewall,
    HorizontalArea,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntennaRule {
    pub rule_id: String,
    pub layer: Sky130Layer,
    pub mode: AntennaAreaMode,
    pub flt_um: Option<f64>,
    pub max_ratio_no_diode: f64,
    pub diode_slope_k: Option<f64>,
    pub diode_bonus: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterlayerCapEntry {
    pub lower: Sky130Layer,
    pub upper: Sky130Layer,
    pub parallel_af_per_um2: f64,
    pub fringe_down_af_per_um: f64,
    pub fringe_up_af_per_um: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundryRcxTables {
    pub gate_cox_ff_per_um2: f64,
    pub sheet_resistance_mohm_per_sq: BTreeMap<Sky130Layer, f64>,
    pub via_resistance_mohm: BTreeMap<Sky130Layer, f64>,
    pub substrate_area_cap_af_per_um2: BTreeMap<Sky130Layer, f64>,
    pub substrate_fringe_cap_af_per_um: BTreeMap<Sky130Layer, f64>,
    pub interlayer_cap_entries: Vec<InterlayerCapEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sky130FoundryRulePack {
    pub format: String,
    pub process_node: String,
    pub stack_option: String,
    pub provenance: String,
    pub gds_layers: Vec<GdsLayerSpec>,
    pub layer_geometry_rules: Vec<LayerGeometryRule>,
    pub enclosure_rules: Vec<LayerEnclosureRule>,
    pub poly_endcap_nm: i32,
    pub pdiff_nwell_enclosure_nm: i32,
    pub ndiff_nwell_spacing_nm: i32,
    pub antenna_rules: Vec<AntennaRule>,
    pub rcx_tables: FoundryRcxTables,
    #[serde(skip)]
    pub verified_sha256: String,
}

impl Sky130FoundryRulePack {
    /// Load and SHA-256-verify the sealed SKY130A foundry rule pack.
    pub fn load_verified_default() -> Result<Self, String> {
        verify_and_parse_foundry_rule_pack(
            EMBEDDED_FOUNDRY_MANIFEST_JSON,
            "sky130a_foundry_rules.json",
            EMBEDDED_SKY130A_RULES_JSON,
        )
    }

    pub fn interlayer_cap(&self, a: Sky130Layer, b: Sky130Layer) -> Option<&InterlayerCapEntry> {
        self.rcx_tables
            .interlayer_cap_entries
            .iter()
            .find(|e| (e.lower == a && e.upper == b) || (e.lower == b && e.upper == a))
    }

    pub fn layer_rule(&self, layer: Sky130Layer) -> Option<&LayerGeometryRule> {
        self.layer_geometry_rules.iter().find(|r| r.layer == layer)
    }
}

/// Fail-closed SHA-256 verification and deserialization of a foundry rule pack against its manifest.
pub fn verify_and_parse_foundry_rule_pack(
    manifest_bytes: &[u8],
    filename: &str,
    rule_bytes: &[u8],
) -> Result<Sky130FoundryRulePack, String> {
    let manifest: FoundryRuleManifest = serde_json::from_slice(manifest_bytes)
        .map_err(|e| format!("invalid foundry rule manifest JSON: {e}"))?;
    if manifest.format != FOUNDRY_RULE_MANIFEST_FORMAT {
        return Err(format!(
            "unsupported foundry manifest format '{}' (expected '{FOUNDRY_RULE_MANIFEST_FORMAT}')",
            manifest.format
        ));
    }
    let entry = manifest
        .files
        .iter()
        .find(|f| f.filename == filename)
        .ok_or_else(|| format!("foundry manifest missing entry for '{filename}'"))?;
    if rule_bytes.len() != entry.byte_len {
        return Err(format!(
            "foundry rule pack '{filename}' byte length mismatch (expected {}, actual {})",
            entry.byte_len,
            rule_bytes.len()
        ));
    }
    let actual_sha = sha256_hex(rule_bytes);
    if actual_sha != entry.sha256 {
        return Err(format!(
            "foundry rule pack '{filename}' SHA-256 tamper detected (expected {}, actual {actual_sha})",
            entry.sha256
        ));
    }

    let mut pack: Sky130FoundryRulePack = serde_json::from_slice(rule_bytes)
        .map_err(|e| format!("invalid foundry rule pack JSON '{filename}': {e}"))?;
    if pack.format != FOUNDRY_RULE_PACK_FORMAT {
        return Err(format!(
            "unsupported foundry rule pack format '{}' (expected '{FOUNDRY_RULE_PACK_FORMAT}')",
            pack.format
        ));
    }
    if pack.layer_geometry_rules.is_empty() || pack.antenna_rules.is_empty() {
        return Err("foundry rule pack must declare geometry and antenna rules".into());
    }
    pack.verified_sha256 = actual_sha;
    Ok(pack)
}

/// Load and verify a foundry rule pack directly from an on-disk directory (native desktop/CLI).
#[cfg(not(target_arch = "wasm32"))]
pub fn load_foundry_rule_pack_from_dir(
    dir: &std::path::Path,
    filename: &str,
) -> Result<Sky130FoundryRulePack, String> {
    let manifest_bytes = std::fs::read(dir.join("MANIFEST.json"))
        .map_err(|e| format!("failed to read foundry MANIFEST.json: {e}"))?;
    let rule_bytes = std::fs::read(dir.join(filename))
        .map_err(|e| format!("failed to read foundry rule pack '{filename}': {e}"))?;
    verify_and_parse_foundry_rule_pack(&manifest_bytes, filename, &rule_bytes)
}

fn enclosure_margins(outer: RectNm, inner: RectNm) -> Option<(i32, i32, i32, i32)> {
    if !outer.contains(inner) {
        return None;
    }
    Some((
        inner.x0 - outer.x0,
        outer.x1 - inner.x1,
        inner.y0 - outer.y0,
        outer.y1 - inner.y1,
    ))
}

fn best_enclosure_check(
    outers: &[RectNm],
    inner: RectNm,
    min_all: i32,
    min_adj: Option<i32>,
) -> (bool, i32) {
    let mut best_min = -1i32;
    for &outer in outers {
        if let Some((l, r, b, t)) = enclosure_margins(outer, inner) {
            let m_all = l.min(r).min(b).min(t);
            let m_x = l.min(r);
            let m_y = b.min(t);
            let adj_ok = match min_adj {
                Some(req_adj) => m_x >= req_adj || m_y >= req_adj,
                None => true,
            };
            if m_all >= min_all && adj_ok {
                return (true, m_all);
            }
            let effective = match min_adj {
                Some(req_adj) if m_all >= min_all => m_x.max(m_y).min(req_adj - 1),
                _ => m_all,
            };
            if effective > best_min {
                best_min = effective;
            }
        }
    }
    (false, best_min.max(0))
}

/// Run strict SKY130A foundry-table periphery DRC across the full stack (`dnwell`..`met5`, `capm`, `pad`).
pub fn run_foundry_drc(cell: &LayoutCell, rules: &Sky130FoundryRulePack) -> DrcReport {
    let mut violations = Vec::new();
    let mut by_layer: HashMap<Sky130Layer, Vec<RectNm>> = HashMap::new();
    for r in &cell.rects {
        by_layer.entry(r.layer).or_default().push(r.rect);
    }

    // 1. Width, exact square cut size, and minimum area checks
    for (idx, lr) in cell.rects.iter().enumerate() {
        if let Some(rule) = rules.layer_rule(lr.layer) {
            let w = lr.rect.width();
            let h = lr.rect.height();
            let min_dim = w.min(h);
            if let Some(exact_nm) = rule.exact_square_cut_nm {
                if w != exact_nm || h != exact_nm {
                    violations.push(DrcViolation {
                        rule: rule.width_rule_id.clone(),
                        layer: lr.layer,
                        actual_nm: min_dim,
                        required_nm: exact_nm,
                        detail: format!(
                            "cut #{idx} on {:?} is {w}x{h} nm; SKY130A requires exact {exact_nm}x{exact_nm} nm",
                            lr.layer
                        ),
                    });
                }
            } else if min_dim < rule.min_width_nm {
                violations.push(DrcViolation {
                    rule: rule.width_rule_id.clone(),
                    layer: lr.layer,
                    actual_nm: min_dim,
                    required_nm: rule.min_width_nm,
                    detail: format!(
                        "rect #{idx} on {:?} width {min_dim} nm < {} nm",
                        lr.layer, rule.min_width_nm
                    ),
                });
            }
            if let Some(min_area) = rule.min_area_nm2 {
                let area = lr.rect.area_nm2();
                if area < min_area {
                    // Check if merged with touching same-layer shapes before flagging min-area
                    let merged_area: i64 = by_layer
                        .get(&lr.layer)
                        .map(|v| {
                            v.iter()
                                .filter(|o| o.touches_or_overlaps(lr.rect))
                                .map(|o| o.area_nm2())
                                .sum()
                        })
                        .unwrap_or(area);
                    if merged_area < min_area {
                        violations.push(DrcViolation {
                            rule: rule
                                .area_rule_id
                                .clone()
                                .unwrap_or_else(|| format!("{:?}.min_area", lr.layer)),
                            layer: lr.layer,
                            actual_nm: merged_area.min(i32::MAX as i64) as i32,
                            required_nm: min_area.min(i32::MAX as i64) as i32,
                            detail: format!(
                                "rect #{idx} on {:?} area {merged_area} nm^2 < {min_area} nm^2",
                                lr.layer
                            ),
                        });
                    }
                }
            }
        }
    }

    // 2. Same-layer spacing checks
    for rule in &rules.layer_geometry_rules {
        if let Some(rects) = by_layer.get(&rule.layer) {
            for i in 0..rects.len() {
                for j in (i + 1)..rects.len() {
                    let dist = rects[i].distance_nm(rects[j]);
                    if dist > 0 && dist < rule.min_spacing_nm {
                        violations.push(DrcViolation {
                            rule: rule.spacing_rule_id.clone(),
                            layer: rule.layer,
                            actual_nm: dist,
                            required_nm: rule.min_spacing_nm,
                            detail: format!(
                                "rects #{i} and #{j} on {:?} separated by {dist} nm < {} nm",
                                rule.layer, rule.min_spacing_nm
                            ),
                        });
                    }
                }
            }
        }
    }

    // 3. Exact foundry enclosure margin checks (cuts/vias/wells)
    for enc in &rules.enclosure_rules {
        if let Some(inners) = by_layer.get(&enc.inner_layer) {
            let outers = by_layer
                .get(&enc.outer_layer)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            for &inner in inners {
                let (ok, actual) = best_enclosure_check(
                    outers,
                    inner,
                    enc.min_margin_all_sides_nm,
                    enc.min_margin_adjacent_side_nm,
                );
                if !ok {
                    let req = enc
                        .min_margin_adjacent_side_nm
                        .unwrap_or(enc.min_margin_all_sides_nm)
                        .max(enc.min_margin_all_sides_nm);
                    violations.push(DrcViolation {
                        rule: enc.rule_id.clone(),
                        layer: enc.inner_layer,
                        actual_nm: actual,
                        required_nm: req,
                        detail: format!(
                            "{:?} {:?} enclosure by {:?} failed (all>={} nm, adj>={:?} nm)",
                            enc.inner_layer,
                            inner,
                            enc.outer_layer,
                            enc.min_margin_all_sides_nm,
                            enc.min_margin_adjacent_side_nm
                        ),
                    });
                }
            }
        }
    }

    // 4. Poly gate endcap extension (`poly.8`)
    let polys = by_layer
        .get(&Sky130Layer::Poly)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let diffs = by_layer
        .get(&Sky130Layer::Diff)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    for &p in polys {
        for &d in diffs {
            if let Some(inter) = p.intersection(d) {
                let bot_ext = inter.y0 - p.y0;
                let top_ext = p.y1 - inter.y1;
                let left_ext = inter.x0 - p.x0;
                let right_ext = p.x1 - inter.x1;
                let vertical_gate = bot_ext.min(top_ext) >= left_ext.min(right_ext);
                let min_ext = if vertical_gate {
                    bot_ext.min(top_ext)
                } else {
                    left_ext.min(right_ext)
                };
                if min_ext < rules.poly_endcap_nm {
                    violations.push(DrcViolation {
                        rule: "poly.8".into(),
                        layer: Sky130Layer::Poly,
                        actual_nm: min_ext,
                        required_nm: rules.poly_endcap_nm,
                        detail: format!(
                            "poly gate endcap {min_ext} nm < {} nm",
                            rules.poly_endcap_nm
                        ),
                    });
                }
            }
        }
    }

    // 5. Well-to-diffusion rules (`difftap.8` p+ diff in nwell, `difftap.9` n+ diff spacing to nwell)
    let nwells = by_layer
        .get(&Sky130Layer::Nwell)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let psdms = by_layer
        .get(&Sky130Layer::Psdm)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let nsdms = by_layer
        .get(&Sky130Layer::Nsdm)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    for &d in diffs {
        let is_pdiff = psdms.iter().any(|p| p.overlaps(d));
        let is_ndiff = nsdms.iter().any(|n| n.overlaps(d));
        if is_pdiff && !nwells.is_empty() {
            let (ok, actual) =
                best_enclosure_check(nwells, d, rules.pdiff_nwell_enclosure_nm, None);
            if !ok {
                violations.push(DrcViolation {
                    rule: "difftap.8".into(),
                    layer: Sky130Layer::Diff,
                    actual_nm: actual,
                    required_nm: rules.pdiff_nwell_enclosure_nm,
                    detail: format!(
                        "p+ diffusion {:?} N-well enclosure {actual} nm < {} nm",
                        d, rules.pdiff_nwell_enclosure_nm
                    ),
                });
            }
        }
        if is_ndiff {
            for &nw in nwells {
                let dist = d.distance_nm(nw);
                if dist < rules.ndiff_nwell_spacing_nm {
                    violations.push(DrcViolation {
                        rule: "difftap.9".into(),
                        layer: Sky130Layer::Diff,
                        actual_nm: dist,
                        required_nm: rules.ndiff_nwell_spacing_nm,
                        detail: format!(
                            "n+ diffusion {:?} spacing to N-well is {dist} nm < {} nm",
                            d, rules.ndiff_nwell_spacing_nm
                        ),
                    });
                }
            }
        }
    }

    DrcReport {
        cell_name: cell.name.clone(),
        clean: violations.is_empty(),
        rects_checked: cell.rects.len(),
        violations,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntennaViolation {
    pub rule_id: String,
    pub net: String,
    pub layer: Sky130Layer,
    pub antenna_area_um2: f64,
    pub gate_area_um2: f64,
    pub diode_area_um2: f64,
    pub ratio: f64,
    pub allowed_ratio: f64,
    pub recommended_diode_area_um2: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntennaReport {
    pub cell_name: String,
    pub rule_pack_sha256: String,
    pub clean: bool,
    pub nets_checked: usize,
    pub worst_ratio: f64,
    pub worst_net: Option<String>,
    pub violations: Vec<AntennaViolation>,
}

/// Evaluate SKY130A S8P 5-metal plasma-induced gate-oxide antenna rules (Table Ie)
/// with diffusion-diode protection credit (`K * A_diode + diode_bonus`).
pub fn run_foundry_antenna_check(
    cell: &LayoutCell,
    extracted: &ExtractedNetlist,
    rules: &Sky130FoundryRulePack,
) -> AntennaReport {
    // 1. Accumulate total connected MOSFET gate oxide area per net (um^2)
    let mut gate_area_by_net: BTreeMap<String, f64> = BTreeMap::new();
    for dev in &extracted.devices {
        let a_um2 = ((dev.w_nm as f64) * 1e-3) * ((dev.l_nm as f64) * 1e-3);
        *gate_area_by_net.entry(dev.gate.clone()).or_insert(0.0) += a_um2;
    }

    let cut_area_nm2 = |layer: Sky130Layer| -> f64 {
        rules
            .layer_rule(layer)
            .and_then(|r| r.exact_square_cut_nm)
            .map(|c| {
                let um = (c as f64) * 1e-3;
                um * um
            })
            .unwrap_or(0.0225)
    };

    let mut violations = Vec::new();
    let mut worst_ratio = 0.0f64;
    let mut worst_net: Option<String> = None;

    for (net, &gate_area_um2) in &gate_area_by_net {
        if gate_area_um2 <= 1e-9 {
            continue;
        }
        let shapes = extracted
            .net_shapes
            .get(net)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        // Non-gate diffusion area electrically tied to the net acts as an antenna discharge diode
        let diode_area_um2: f64 = shapes
            .iter()
            .filter(|(l, _)| *l == Sky130Layer::Diff)
            .map(|(_, r)| (r.area_nm2() as f64) * 1e-6)
            .sum();

        let (licon_n, mcon_n, via1_n) = extracted.net_vias.get(net).copied().unwrap_or((0, 0, 0));
        let (via2_n, via3_n) = extracted.net_upper_vias.get(net).copied().unwrap_or((0, 0));
        let via4_n = extracted.net_top_via4.get(net).copied().unwrap_or(0);

        for rule in &rules.antenna_rules {
            let antenna_area_um2 = match rule.mode {
                AntennaAreaMode::VerticalSidewall => {
                    let flt = rule.flt_um.unwrap_or(0.0);
                    let perim_um: f64 = shapes
                        .iter()
                        .filter(|(l, _)| *l == rule.layer)
                        .map(|(_, r)| (r.perimeter_nm() as f64) * 1e-3)
                        .sum();
                    perim_um * flt
                }
                AntennaAreaMode::HorizontalArea => {
                    let cuts = match rule.layer {
                        Sky130Layer::Licon => licon_n,
                        Sky130Layer::Mcon => mcon_n,
                        Sky130Layer::Via1 => via1_n,
                        Sky130Layer::Via2 => via2_n,
                        Sky130Layer::Via3 => via3_n,
                        Sky130Layer::Via4 => via4_n,
                        _ => 0,
                    };
                    (cuts as f64) * cut_area_nm2(rule.layer)
                }
            };

            if antenna_area_um2 <= 1e-12 {
                continue;
            }

            let ratio = antenna_area_um2 / gate_area_um2;
            let allowed_ratio = if diode_area_um2 > 1e-6 {
                match rule.diode_slope_k {
                    Some(k) => {
                        rule.max_ratio_no_diode
                            + k * diode_area_um2
                            + rule.diode_bonus.unwrap_or(0.0)
                    }
                    None => rule.max_ratio_no_diode,
                }
            } else {
                rule.max_ratio_no_diode
            };

            if ratio > worst_ratio {
                worst_ratio = ratio;
                worst_net = Some(net.clone());
            }

            if ratio > allowed_ratio + 1e-9 {
                let rec_diode = rule.diode_slope_k.map(|k| {
                    let needed =
                        (ratio - rule.max_ratio_no_diode - rule.diode_bonus.unwrap_or(0.0))
                            .max(0.0)
                            / k;
                    needed.max(0.05)
                });
                violations.push(AntennaViolation {
                    rule_id: rule.rule_id.clone(),
                    net: net.clone(),
                    layer: rule.layer,
                    antenna_area_um2,
                    gate_area_um2,
                    diode_area_um2,
                    ratio,
                    allowed_ratio,
                    recommended_diode_area_um2: rec_diode,
                });
            }
        }
    }

    AntennaReport {
        cell_name: cell.name.clone(),
        rule_pack_sha256: rules.verified_sha256.clone(),
        clean: violations.is_empty(),
        nets_checked: gate_area_by_net.len(),
        worst_ratio,
        worst_net,
        violations,
    }
}

fn layer_pair_label(a: Sky130Layer, b: Sky130Layer) -> String {
    format!("{a:?}-{b:?}").to_ascii_uppercase()
}

/// Extract post-layout RC parasitics directly from the sealed SKY130A foundry tables
/// (sheet/via resistance + 6x6 interlayer parallel-plate & upward/downward fringe caps).
pub fn extract_foundry_rcx(
    extracted: &ExtractedNetlist,
    rules: &Sky130FoundryRulePack,
) -> RcxReport {
    let tables = &rules.rcx_tables;
    let mut gate_caps: BTreeMap<String, f64> = BTreeMap::new();
    for dev in &extracted.devices {
        let w_um = (dev.w_nm as f64) * 1e-3;
        let l_um = (dev.l_nm as f64) * 1e-3;
        *gate_caps.entry(dev.gate.clone()).or_insert(0.0) +=
            tables.gate_cox_ff_per_um2 * w_um * l_um;
    }

    // Collect conductive routing shapes across all 7 interconnect layers (Poly, Li1, Met1..Met5)
    let mut flat_cond: Vec<(&str, Sky130Layer, RectNm)> = Vec::new();
    for (net_name, shapes) in &extracted.net_shapes {
        for &(layer, rect) in shapes {
            if tables.substrate_area_cap_af_per_um2.contains_key(&layer) {
                flat_cond.push((net_name.as_str(), layer, rect));
            }
        }
    }

    let mut coup_map: BTreeMap<(String, String, String), f64> = BTreeMap::new();
    for i in 0..flat_cond.len() {
        let (na, la, ra) = flat_cond[i];
        for &(nb, lb, rb) in flat_cond.iter().skip(i + 1) {
            if na == nb {
                continue;
            }
            if la != lb {
                if let Some(entry) = rules.interlayer_cap(la, lb) {
                    if let Some(ov) = ra.intersection(rb) {
                        let area_um2 = (ov.area_nm2() as f64) * 1e-6;
                        let perim_um = (ov.perimeter_nm() as f64) * 1e-3;
                        // Parallel plate + mean upward/downward perimeter fringe coupling (aF -> fF)
                        let c_af = entry.parallel_af_per_um2 * area_um2
                            + 0.25
                                * (entry.fringe_down_af_per_um + entry.fringe_up_af_per_um)
                                * perim_um;
                        let c_ff = c_af * 1e-3;
                        if c_ff > 1e-6 {
                            let (k1, k2) = if na < nb { (na, nb) } else { (nb, na) };
                            let tag = layer_pair_label(entry.lower, entry.upper);
                            *coup_map
                                .entry((k1.to_string(), k2.to_string(), tag))
                                .or_insert(0.0) += c_ff;
                        }
                    }
                }
            } else {
                // Same-layer lateral sidewall coupling within 2 um halo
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
                let flt_um = rules
                    .antenna_rules
                    .iter()
                    .find(|a| a.layer == la)
                    .and_then(|a| a.flt_um)
                    .unwrap_or(0.35);
                let run_um = (run_nm as f64) * 1e-3;
                let gap_um = (gap_nm as f64) * 1e-3;
                let eps_sio2_ff_um = 3.9 * 0.008_854_187_8;
                let c_ff = 1.35 * eps_sio2_ff_um * (flt_um * run_um / gap_um);
                if c_ff > 1e-6 {
                    let (k1, k2) = if na < nb { (na, nb) } else { (nb, na) };
                    let tag = layer_pair_label(la, lb);
                    *coup_map
                        .entry((k1.to_string(), k2.to_string(), tag))
                        .or_insert(0.0) += c_ff;
                }
            }
        }
    }

    let mut per_net_coup_ff: BTreeMap<String, f64> = BTreeMap::new();
    let mut coupling_caps = Vec::with_capacity(coup_map.len());
    let mut total_coupling_cap_ff = 0.0;
    for ((net_a, net_b, layer_pair), cap_ff) in coup_map {
        *per_net_coup_ff.entry(net_a.clone()).or_insert(0.0) += cap_ff;
        *per_net_coup_ff.entry(net_b.clone()).or_insert(0.0) += cap_ff;
        total_coupling_cap_ff += cap_ff;
        coupling_caps.push(CouplingCap {
            net_a,
            net_b,
            layer_pair,
            cap_ff,
        });
    }

    let via_ohm = |layer: Sky130Layer| -> f64 {
        tables
            .via_resistance_mohm
            .get(&layer)
            .copied()
            .unwrap_or(0.0)
            * 1e-3
    };

    let mut nets = BTreeMap::new();
    let mut total_cap_ff = 0.0;
    let mut worst_delay_ps = 0.0;
    let mut worst_net = None;

    for (net_name, shapes) in &extracted.net_shapes {
        let mut r_ohm = 0.0;
        let mut c_wire_af = 0.0;

        for &(layer, rect) in shapes {
            let r_sq = tables
                .sheet_resistance_mohm_per_sq
                .get(&layer)
                .copied()
                .unwrap_or(0.0)
                * 1e-3;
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
        let via4 = extracted.net_top_via4.get(net_name).copied().unwrap_or(0);

        if licon > 0 {
            r_ohm += via_ohm(Sky130Layer::Licon) / (licon as f64);
        }
        if mcon > 0 {
            r_ohm += via_ohm(Sky130Layer::Mcon) / (mcon as f64);
        }
        if via1 > 0 {
            r_ohm += via_ohm(Sky130Layer::Via1) / (via1 as f64);
        }
        if via2 > 0 {
            r_ohm += via_ohm(Sky130Layer::Via2) / (via2 as f64);
        }
        if via3 > 0 {
            r_ohm += via_ohm(Sky130Layer::Via3) / (via3 as f64);
        }
        if via4 > 0 {
            r_ohm += via_ohm(Sky130Layer::Via4) / (via4 as f64);
        }

        let wire_cap_ff = c_wire_af * 1e-3;
        let gate_cap_ff = gate_caps.get(net_name).copied().unwrap_or(0.0);
        let coupling_cap_ff = per_net_coup_ff.get(net_name).copied().unwrap_or(0.0);
        let total_net_cap_ff = wire_cap_ff + gate_cap_ff + coupling_cap_ff;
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

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundrySignoffReport {
    pub process_node: String,
    pub stack_option: String,
    pub rule_pack_sha256: String,
    pub signoff_pass: bool,
    pub drc: DrcReport,
    pub antenna: AntennaReport,
    pub rcx: RcxReport,
}

/// Run the unified SKY130A foundry rule-table signoff (DRC + Antenna + Foundry RCX).
pub fn run_sky130a_foundry_signoff(
    cell: &LayoutCell,
    rules: &Sky130FoundryRulePack,
) -> FoundrySignoffReport {
    let drc = run_foundry_drc(cell, rules);
    let extracted = extract_layout_netlist(cell);
    let antenna = run_foundry_antenna_check(cell, &extracted, rules);
    let rcx = extract_foundry_rcx(&extracted, rules);
    let signoff_pass = drc.clean && antenna.clean && extracted.orphaned_vias == 0;
    FoundrySignoffReport {
        process_node: rules.process_node.clone(),
        stack_option: rules.stack_option.clone(),
        rule_pack_sha256: rules.verified_sha256.clone(),
        signoff_pass,
        drc,
        antenna,
        rcx,
    }
}

/// Build a strictly SKY130A periphery-compliant 5-metal test coupon (`Li1`..`Met5`, `Via1`..`Via4`,
/// `Nwell`/`Dnwell`, NMOS+PMOS inverter with optional protection diode) for signoff verification.
pub fn build_sky130_foundry_5metal_coupon(
    met5_tail_length_nm: i32,
    include_antenna_diode: bool,
) -> LayoutCell {
    let mut c = LayoutCell::new("sky130a_foundry_5m_coupon");

    // Deep N-well enclosed by N-well by 500 nm >= 400 nm (nwell.5)
    c.add_rect(Sky130Layer::Dnwell, 500, 2600, 4000, 6100);
    c.add_rect(Sky130Layer::Nwell, 0, 2100, 4500, 6600);

    // NMOS active diffusion strictly >= 340 nm away from N-well (y1=1600, nwell y0=2100 -> 500 nm)
    c.add_rect(Sky130Layer::Diff, 400, 1000, 2400, 1600);
    c.add_rect(Sky130Layer::Nsdm, 260, 860, 2540, 1740);

    // PMOS active diffusion strictly enclosed by N-well by >= 180 nm (y0=2400, nwell y0=2100 -> 300 nm)
    c.add_rect(Sky130Layer::Diff, 400, 2400, 2400, 3000);
    c.add_rect(Sky130Layer::Psdm, 260, 2260, 2540, 3140);

    // Shared vertical Poly gate (L=150 nm, endcap=200 nm >= 130 nm) + central contact landing pad
    c.add_rect(Sky130Layer::Poly, 1325, 800, 1475, 3200);
    c.add_rect(Sky130Layer::Poly, 1250, 1800, 1550, 2200);

    // Gate contact stack: Licon -> Li1 -> Mcon -> Met1 -> Via1 -> Met2 -> Via2 -> Met3 -> Via3 -> Met4 -> Via4 -> Met5
    // All enclosures strictly exceed SKY130A foundry margins!
    c.add_rect(Sky130Layer::Licon, 1315, 1915, 1485, 2085); // 170x170
    c.add_rect(Sky130Layer::Li1, 1215, 1885, 1585, 2115); // 370x230, area 85,100 >= 56,100, adj enc 100 >= 80
    c.add_rect(Sky130Layer::Mcon, 1315, 1915, 1485, 2085); // 170x170
    c.add_rect(Sky130Layer::Met1, 1220, 1840, 1580, 2160); // 360x320, area 115,200 >= 83,000, enc x=95>=60, y=75>=30
    c.add_rect(Sky130Layer::Via1, 1325, 1925, 1475, 2075); // 150x150, Met1 enc x=105>=85, y=85>=55
    c.add_rect(Sky130Layer::Met2, 1220, 1840, 1580, 2160); // 360x320, area 115,200 >= 67,600, enc x=105>=85, y=85>=55
    c.add_rect(Sky130Layer::Via2, 1300, 1900, 1500, 2100); // 200x200, Met2 enc x=80, y=60 -> bump Met2 for via2.5 adj 85
    c.add_rect(Sky130Layer::Met2, 1200, 1840, 1600, 2160); // adj enc 100 >= 85
    c.add_rect(Sky130Layer::Met3, 1100, 1700, 1700, 2300); // 600x600, area 360,000 >= 240,000, Via2 enc 200 >= 65
    c.add_rect(Sky130Layer::Via3, 1300, 1900, 1500, 2100); // 200x200, Met3 enc 200 >= 90
    c.add_rect(Sky130Layer::Met4, 700, 1300, 2100, 2700); // 1400x1400, Via3 enc 600 >= 65, Via4 enc 300 >= 190
    c.add_rect(Sky130Layer::Via4, 1000, 1600, 1800, 2400); // 800x800 exact
    let m5_x1 = (3200 + met5_tail_length_nm.max(0)).max(3200);
    c.add_rect(Sky130Layer::Met5, 600, 1200, m5_x1, 3200); // width >= 2000 >= 1600, Via4 enc >= 400 >= 310, area >= 5.2 um^2
    c.add_label(Sky130Layer::Met1Label, 1400, 2000, "GATE_IN");

    // Optional 1.0 um^2 antenna protection diffusion diode tied into GATE_IN via Li1 + Licon
    if include_antenna_diode {
        // Place 1.0 x 1.0 um (1.0 um^2) diode diff below NMOS with 400 nm spacing (> 270 nm)
        c.add_rect(Sky130Layer::Diff, 900, -400, 1900, 600);
        c.add_rect(Sky130Layer::Licon, 1315, 115, 1485, 285);
        c.add_rect(Sky130Layer::Li1, 1215, 15, 1585, 2115); // connects diode Licon to gate Li1
    }

    // Separate Met1 + Met5 signal line (>= 2200 nm away from main Met5 to satisfy m5.2 >= 1600 nm)
    c.add_rect(Sky130Layer::Met1, 3000, -2400, 5000, -2000);
    c.add_label(Sky130Layer::Met1Label, 3500, -2200, "SIG_LOW");
    c.add_rect(Sky130Layer::Met5, 3000, -3000, 5000, -1000);

    c
}

// ============================================================================
// TODO V3-041 — Complete SKY130A & GF180MCU Physical Rule Deck (1,800 Rules)
// ============================================================================

use crate::drc_geometry::{
    check_enclosure, check_end_of_line_spacing, check_latchup_tap_distance, check_min_area,
    check_min_enclosed_hole_area, check_min_width, check_sliding_window_density,
    check_spacing_and_notch, check_wide_metal_slotting, check_wide_metal_spacing, BBoxNm,
    OrthoRegion,
};
use std::collections::BTreeSet;

pub const FOUNDRY_FULL_DRC_DECK_FORMAT: &str = "ep-chip/foundry-full-drc-deck/1";

const EMBEDDED_SKY130A_FULL_DECK_JSON: &[u8] =
    include_bytes!("../../../../data/foundry-rules/sky130a_full_drc_deck.json");
const EMBEDDED_GF180MCU_FULL_DECK_JSON: &[u8] =
    include_bytes!("../../../../data/foundry-rules/gf180mcu_full_drc_deck.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleSeverity {
    Error,
    Warning,
    Advisory,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundryRuleEntry {
    pub rule_id: String,
    pub category: String,
    pub severity: RuleSeverity,
    pub primary_layer: String,
    #[serde(default)]
    pub secondary_layer: Option<String>,
    #[serde(default)]
    pub value_nm: Option<i64>,
    #[serde(default)]
    pub aux_nm: Option<i64>,
    #[serde(default)]
    pub third_nm: Option<i64>,
    #[serde(default)]
    pub ratio_limit: Option<f64>,
    #[serde(default)]
    pub flt_um: Option<f64>,
    #[serde(default)]
    pub diode_slope_k: Option<f64>,
    #[serde(default)]
    pub diode_bonus: Option<f64>,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FullFoundryRuleDeck {
    pub format: String,
    pub process_node: String,
    pub stack_option: String,
    pub diode_formula: String,
    #[serde(default)]
    pub diode_comp_factor_mf: Option<f64>,
    pub provenance: String,
    pub rule_count: usize,
    pub rules: Vec<FoundryRuleEntry>,
    #[serde(skip)]
    pub verified_sha256: String,
}

/// Verify SHA-256 against `MANIFEST.json` and parse a full V3-041 foundry DRC deck (fail-closed).
pub fn verify_and_parse_full_foundry_deck(
    manifest_bytes: &[u8],
    filename: &str,
    deck_bytes: &[u8],
) -> Result<FullFoundryRuleDeck, String> {
    let manifest: FoundryRuleManifest = serde_json::from_slice(manifest_bytes)
        .map_err(|e| format!("failed to parse foundry MANIFEST.json: {e}"))?;
    if manifest.format != FOUNDRY_RULE_MANIFEST_FORMAT {
        return Err(format!(
            "unsupported foundry manifest format '{}'",
            manifest.format
        ));
    }
    let entry = manifest
        .files
        .iter()
        .find(|f| f.filename == filename)
        .ok_or_else(|| format!("deck '{filename}' not listed in foundry MANIFEST.json"))?;

    if deck_bytes.len() != entry.byte_len {
        return Err(format!(
            "deck '{filename}' byte length mismatch: actual {} != manifest {}",
            deck_bytes.len(),
            entry.byte_len
        ));
    }
    let actual_sha = sha256_hex(deck_bytes);
    if actual_sha != entry.sha256 {
        return Err(format!(
            "deck '{filename}' SHA-256 tamper detected: actual {actual_sha} != manifest {}",
            entry.sha256
        ));
    }

    let mut deck: FullFoundryRuleDeck = serde_json::from_slice(deck_bytes)
        .map_err(|e| format!("failed to parse full DRC deck '{filename}': {e}"))?;
    if deck.format != FOUNDRY_FULL_DRC_DECK_FORMAT {
        return Err(format!(
            "unsupported full DRC deck format '{}'",
            deck.format
        ));
    }
    if deck.rules.len() != deck.rule_count {
        return Err(format!(
            "deck '{filename}' ruleCount {} != rules.len() {}",
            deck.rule_count,
            deck.rules.len()
        ));
    }
    let mut ids = BTreeSet::new();
    for r in &deck.rules {
        if !ids.insert(r.rule_id.as_str()) {
            return Err(format!("duplicate ruleId '{}' in '{filename}'", r.rule_id));
        }
    }
    deck.verified_sha256 = actual_sha;
    Ok(deck)
}

pub fn load_full_foundry_deck_from_dir(
    dir: &std::path::Path,
    filename: &str,
) -> Result<FullFoundryRuleDeck, String> {
    let manifest_bytes = std::fs::read(dir.join("MANIFEST.json"))
        .map_err(|e| format!("failed to read foundry MANIFEST.json: {e}"))?;
    let deck_bytes = std::fs::read(dir.join(filename))
        .map_err(|e| format!("failed to read full DRC deck '{filename}': {e}"))?;
    verify_and_parse_full_foundry_deck(&manifest_bytes, filename, &deck_bytes)
}

impl FullFoundryRuleDeck {
    /// Load and SHA-256-verify the complete embedded SKY130A 1,020-rule DRC deck.
    pub fn load_sky130a_verified() -> Result<Self, String> {
        verify_and_parse_full_foundry_deck(
            EMBEDDED_FOUNDRY_MANIFEST_JSON,
            "sky130a_full_drc_deck.json",
            EMBEDDED_SKY130A_FULL_DECK_JSON,
        )
    }

    /// Load and SHA-256-verify the complete embedded GF180MCU 780-rule DRC deck.
    pub fn load_gf180mcu_verified() -> Result<Self, String> {
        verify_and_parse_full_foundry_deck(
            EMBEDDED_FOUNDRY_MANIFEST_JSON,
            "gf180mcu_full_drc_deck.json",
            EMBEDDED_GF180MCU_FULL_DECK_JSON,
        )
    }
}

/// Hard-invariant V3-041 DRC violation marker suitable for 2D/3D silicon mask viewer overlay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FullDrcViolation {
    pub rule_id: String,
    pub layer: String,
    pub exact_bbox_nm: BBoxNm,
    pub measured_nm: i64,
    pub required_nm: i64,
    pub severity: RuleSeverity,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CumulativeAntennaViolation {
    pub rule_id: String,
    pub net_name: String,
    pub layer: String,
    pub exact_bbox_nm: BBoxNm,
    pub partial_ratio: f64,
    pub cumulative_ratio: f64,
    pub max_allowed_ratio: f64,
    pub gate_area_um2: f64,
    pub diode_area_um2: f64,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CumulativeAntennaReport {
    pub clean: bool,
    pub nets_checked: usize,
    pub max_cumulative_ratio: f64,
    pub violations: Vec<CumulativeAntennaViolation>,
}

/// Execution switches for `run_full_foundry_drc`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FullDrcOptions {
    /// Enforce latch-up well/substrate tap distance (`tap.4` / `LU.1`).
    pub check_latchup: bool,
    /// Enforce sliding-window CMP metal density (`25%..75%`) across `die_bbox_nm`.
    pub check_metal_density: bool,
    /// Enforce wide-metal slotting (`<= 30 um` unslotted span).
    pub check_metal_slotting: bool,
    /// Enforce cumulative stacked plasma antenna ratios.
    pub check_cumulative_antenna: bool,
    /// Enforce HV/ESD well & pad clearances when those layers are present.
    pub check_hv_esd: bool,
    /// Explicit die/macro bounding box for density windows (auto-derived if `None`).
    pub die_bbox_nm: Option<BBoxNm>,
}

impl Default for FullDrcOptions {
    fn default() -> Self {
        Self {
            check_latchup: true,
            check_metal_density: false,
            check_metal_slotting: true,
            check_cumulative_antenna: true,
            check_hv_esd: true,
            die_bbox_nm: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FullDrcReport {
    pub cell_name: String,
    pub process_node: String,
    pub stack_option: String,
    pub deck_sha256: String,
    pub total_rules_loaded: usize,
    pub rules_evaluated: usize,
    pub clean: bool,
    pub error_count: usize,
    pub warning_count: usize,
    pub violations: Vec<FullDrcViolation>,
    pub cumulative_antenna: CumulativeAntennaReport,
}

fn parse_sky130_layer_name(name: &str) -> Option<Sky130Layer> {
    match name {
        "DNWELL" => Some(Sky130Layer::Dnwell),
        "NWELL" => Some(Sky130Layer::Nwell),
        "DIFF" => Some(Sky130Layer::Diff),
        "TAP" => Some(Sky130Layer::Tap),
        "NSDM" => Some(Sky130Layer::Nsdm),
        "PSDM" => Some(Sky130Layer::Psdm),
        "POLY" => Some(Sky130Layer::Poly),
        "NPC" => Some(Sky130Layer::Npc),
        "LICON" => Some(Sky130Layer::Licon),
        "LI1" => Some(Sky130Layer::Li1),
        "MCON" => Some(Sky130Layer::Mcon),
        "MET1" => Some(Sky130Layer::Met1),
        "VIA1" => Some(Sky130Layer::Via1),
        "MET2" => Some(Sky130Layer::Met2),
        "VIA2" => Some(Sky130Layer::Via2),
        "MET3" => Some(Sky130Layer::Met3),
        "VIA3" => Some(Sky130Layer::Via3),
        "MET4" => Some(Sky130Layer::Met4),
        "VIA4" => Some(Sky130Layer::Via4),
        "MET5" => Some(Sky130Layer::Met5),
        "CAPM" => Some(Sky130Layer::Capm),
        "PAD" => Some(Sky130Layer::Pad),
        "MET1_LABEL" => Some(Sky130Layer::Met1Label),
        _ => None,
    }
}
fn layer_ortho_region(cell: &LayoutCell, layer: Sky130Layer) -> OrthoRegion {
    let boxes: Vec<BBoxNm> = cell
        .rects
        .iter()
        .filter(|r| r.layer == layer)
        .map(|r| {
            BBoxNm::new(
                r.rect.x0 as i64,
                r.rect.y0 as i64,
                r.rect.x1 as i64,
                r.rect.y1 as i64,
            )
        })
        .collect();
    OrthoRegion::from_rects(&boxes)
}

fn cell_overall_bbox_nm(cell: &LayoutCell) -> Option<BBoxNm> {
    let first = cell.rects.first()?;
    let mut b = BBoxNm::new(
        first.rect.x0 as i64,
        first.rect.y0 as i64,
        first.rect.x1 as i64,
        first.rect.y1 as i64,
    );
    for r in cell.rects.iter().skip(1) {
        b = b.union(BBoxNm::new(
            r.rect.x0 as i64,
            r.rect.y0 as i64,
            r.rect.x1 as i64,
            r.rect.y1 as i64,
        ));
    }
    Some(b)
}

/// Evaluate cumulative stacked plasma antenna ratios across `POLY -> LICON -> LI1 -> MCON -> MET1 -> VIA1 -> ... -> MET5`.
/// Once a diode diffusion is electrically attached to a net, SKY130 EGAR (`-K*A_diode - bonus`) or
/// GF180MCU `MF=15` (`A_gate_eff = A_gate + 15*A_diode`) protection applies from the attachment layer upward.
pub fn run_cumulative_antenna_check(
    cell: &LayoutCell,
    deck: &FullFoundryRuleDeck,
) -> CumulativeAntennaReport {
    let mut violations = Vec::new();
    let mut max_cum_ratio = 0.0f64;

    // Collect antenna rules ordered bottom-up along the fabrication stack
    let stack_order = [
        "POLY", "LICON", "LI1", "MCON", "MET1", "VIA1", "MET2", "VIA2", "MET3", "VIA3", "MET4",
        "VIA4", "MET5",
    ];
    let mut ordered_rules: Vec<&FoundryRuleEntry> = Vec::new();
    for &lname in &stack_order {
        if let Some(r) = deck.rules.iter().find(|r| {
            (r.category == "antenna_metal" || r.category == "antenna_via")
                && r.primary_layer == lname
        }) {
            ordered_rules.push(r);
        }
    }

    // Build per-layer regions for fast net-shape overlap classification
    let diff_reg = layer_ortho_region(cell, Sky130Layer::Diff);
    let poly_reg = layer_ortho_region(cell, Sky130Layer::Poly);
    let gate_reg = diff_reg.intersect(&poly_reg);

    // Exact gate oxide area per electrical net computed from Poly ∩ Diff OrthoRegion geometry
    let mut net_gate_area_um2: BTreeMap<String, f64> = BTreeMap::new();

    // Estimate diffusion diode area attached to each gate net: any `DIFF` shape outside transistor
    // gate channels contacted by `LICON` that overlaps a conductor belonging to the gate net.
    let mut net_diode_area_um2: BTreeMap<String, f64> = BTreeMap::new();
    let non_gate_diff = diff_reg.subtract(&gate_reg);
    let licon_rects: Vec<BBoxNm> = cell
        .rects
        .iter()
        .filter(|r| r.layer == Sky130Layer::Licon)
        .map(|r| {
            BBoxNm::new(
                r.rect.x0 as i64,
                r.rect.y0 as i64,
                r.rect.x1 as i64,
                r.rect.y1 as i64,
            )
        })
        .collect();

    // Map each extracted net to its bounding boxes using connected components of all conductive shapes
    // seeded by gate nets (and labels).
    let mut net_rects: BTreeMap<String, Vec<(Sky130Layer, BBoxNm)>> = BTreeMap::new();
    let all_cond: Vec<(Sky130Layer, BBoxNm)> = cell
        .rects
        .iter()
        .filter(|r| {
            matches!(
                r.layer,
                Sky130Layer::Poly
                    | Sky130Layer::Licon
                    | Sky130Layer::Li1
                    | Sky130Layer::Mcon
                    | Sky130Layer::Met1
                    | Sky130Layer::Via1
                    | Sky130Layer::Met2
                    | Sky130Layer::Via2
                    | Sky130Layer::Met3
                    | Sky130Layer::Via3
                    | Sky130Layer::Met4
                    | Sky130Layer::Via4
                    | Sky130Layer::Met5
            )
        })
        .map(|r| {
            (
                r.layer,
                BBoxNm::new(
                    r.rect.x0 as i64,
                    r.rect.y0 as i64,
                    r.rect.x1 as i64,
                    r.rect.y1 as i64,
                ),
            )
        })
        .collect();

    // Connected-component clustering across adjacent vertical stack layers
    let adjacent_layers = |a: Sky130Layer, b: Sky130Layer| -> bool {
        if a == b {
            return true;
        }
        matches!(
            (a, b),
            (Sky130Layer::Poly, Sky130Layer::Licon)
                | (Sky130Layer::Licon, Sky130Layer::Poly)
                | (Sky130Layer::Licon, Sky130Layer::Li1)
                | (Sky130Layer::Li1, Sky130Layer::Licon)
                | (Sky130Layer::Licon, Sky130Layer::Met1)
                | (Sky130Layer::Met1, Sky130Layer::Licon)
                | (Sky130Layer::Li1, Sky130Layer::Mcon)
                | (Sky130Layer::Mcon, Sky130Layer::Li1)
                | (Sky130Layer::Mcon, Sky130Layer::Met1)
                | (Sky130Layer::Met1, Sky130Layer::Mcon)
                | (Sky130Layer::Met1, Sky130Layer::Via1)
                | (Sky130Layer::Via1, Sky130Layer::Met1)
                | (Sky130Layer::Via1, Sky130Layer::Met2)
                | (Sky130Layer::Met2, Sky130Layer::Via1)
                | (Sky130Layer::Met2, Sky130Layer::Via2)
                | (Sky130Layer::Via2, Sky130Layer::Met2)
                | (Sky130Layer::Via2, Sky130Layer::Met3)
                | (Sky130Layer::Met3, Sky130Layer::Via2)
                | (Sky130Layer::Met3, Sky130Layer::Via3)
                | (Sky130Layer::Via3, Sky130Layer::Met3)
                | (Sky130Layer::Via3, Sky130Layer::Met4)
                | (Sky130Layer::Met4, Sky130Layer::Via3)
                | (Sky130Layer::Met4, Sky130Layer::Via4)
                | (Sky130Layer::Via4, Sky130Layer::Met4)
                | (Sky130Layer::Via4, Sky130Layer::Met5)
                | (Sky130Layer::Met5, Sky130Layer::Via4)
        )
    };

    let n_cond = all_cond.len();
    let mut visited = vec![false; n_cond];
    let mut comp_id = 0usize;
    for start in 0..n_cond {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        let mut stack = vec![start];
        let mut members = Vec::new();
        while let Some(u) = stack.pop() {
            members.push(all_cond[u]);
            let (la, ba) = all_cond[u];
            for (v, &(lb, bb)) in all_cond.iter().enumerate() {
                if !visited[v] && adjacent_layers(la, lb) && ba.touches_or_intersects(bb) {
                    visited[v] = true;
                    stack.push(v);
                }
            }
        }
        // Check if this electrical component touches any gate region
        let comp_poly = OrthoRegion::from_rects(
            &members
                .iter()
                .filter(|(l, _)| *l == Sky130Layer::Poly)
                .map(|(_, b)| *b)
                .collect::<Vec<_>>(),
        );
        let touched_gate = comp_poly.intersect(&gate_reg);
        if touched_gate.is_empty() {
            continue;
        }
        comp_id += 1;
        // Resolve human-readable label if present
        let mut net_name = format!("gate_net_{comp_id}");
        for lbl in &cell.labels {
            let pt = BBoxNm::new(
                lbl.x_nm as i64,
                lbl.y_nm as i64,
                lbl.x_nm as i64,
                lbl.y_nm as i64,
            );
            if members.iter().any(|(_, b)| b.touches_or_intersects(pt)) {
                net_name = lbl.text.clone();
                break;
            }
        }
        let g_um2 = (touched_gate.area_nm2() as f64) * 1e-6;
        net_gate_area_um2
            .entry(net_name.clone())
            .and_modify(|v| *v = v.max(g_um2))
            .or_insert(g_um2);

        // Find any contacted non-gate diffusion diode attached to this component
        let mut diode_um2 = 0.0f64;
        for dcomp in non_gate_diff.connected_components() {
            let Some(dbb) = dcomp.bbox() else { continue };
            // Pure diode diff has no gate poly crossing it
            if !dcomp.intersect(&poly_reg).is_empty() {
                continue;
            }
            let contacted_by_net = licon_rects.iter().any(|lc| {
                dbb.touches_or_intersects(*lc)
                    && members
                        .iter()
                        .any(|(l, b)| *l == Sky130Layer::Licon && b.touches_or_intersects(*lc))
            });
            if contacted_by_net {
                diode_um2 += (dcomp.area_nm2() as f64) * 1e-6;
            }
        }
        net_diode_area_um2.insert(net_name.clone(), diode_um2);
        net_rects.insert(net_name, members);
    }

    for (net_name, members) in &net_rects {
        let gate_um2 = net_gate_area_um2.get(net_name).copied().unwrap_or(0.0);
        if gate_um2 <= 1e-12 {
            continue;
        }
        let diode_um2 = net_diode_area_um2.get(net_name).copied().unwrap_or(0.0);
        let mut cum_metal_ratio = 0.0f64;
        let mut cum_via_ratio = 0.0f64;

        for rule in &ordered_rules {
            let Some(layer) = parse_sky130_layer_name(&rule.primary_layer) else {
                continue;
            };
            let layer_boxes: Vec<BBoxNm> = members
                .iter()
                .filter(|(l, _)| *l == layer)
                .map(|(_, b)| *b)
                .collect();
            if layer_boxes.is_empty() {
                continue;
            }
            let reg = OrthoRegion::from_rects(&layer_boxes);
            let Some(lbb) = reg.bbox() else { continue };
            let max_no_diode = rule.ratio_limit.unwrap_or(400.0);

            let (partial_ratio, cum_ratio) = if rule.category == "antenna_via" {
                let area_um2 = (reg.area_nm2() as f64) * 1e-6;
                let pr = area_um2 / gate_um2;
                cum_via_ratio += pr;
                (pr, cum_via_ratio)
            } else {
                let flt_um = rule.flt_um.unwrap_or(0.35);
                let perim_um = (reg.perimeter_nm() as f64) * 1e-3;
                let sidewall_um2 = perim_um * flt_um;
                let pr = sidewall_um2 / gate_um2;
                cum_metal_ratio += pr;
                (pr, cum_metal_ratio)
            };

            // Compute effective allowed limit with diode protection
            let allowed = if diode_um2 > 0.0 {
                if deck.diode_formula == "gf180_mf15" {
                    let mf = deck.diode_comp_factor_mf.unwrap_or(15.0);
                    let eff_gate = gate_um2 + mf * diode_um2;
                    max_no_diode * (eff_gate / gate_um2)
                } else {
                    // SKY130A EGAR formula: ratio - K*A_diode - bonus <= max_no_diode
                    let k = rule.diode_slope_k.unwrap_or(0.0);
                    let bonus = rule.diode_bonus.unwrap_or(0.0);
                    max_no_diode + k * diode_um2 + bonus
                }
            } else {
                max_no_diode
            };

            if cum_ratio > max_cum_ratio {
                max_cum_ratio = cum_ratio;
            }
            if partial_ratio > allowed || cum_ratio > allowed {
                violations.push(CumulativeAntennaViolation {
                    rule_id: rule.rule_id.clone(),
                    net_name: net_name.clone(),
                    layer: rule.primary_layer.clone(),
                    exact_bbox_nm: lbb,
                    partial_ratio,
                    cumulative_ratio: cum_ratio,
                    max_allowed_ratio: allowed,
                    gate_area_um2: gate_um2,
                    diode_area_um2: diode_um2,
                    detail: format!(
                        "net '{net_name}' on {}: partial={partial_ratio:.1}, cumulative={cum_ratio:.1} > allowed={allowed:.1} (gate={gate_um2:.4} um^2, diode={diode_um2:.4} um^2)",
                        rule.primary_layer
                    ),
                });
            }
        }
    }

    CumulativeAntennaReport {
        clean: violations.is_empty(),
        nets_checked: net_rects.len(),
        max_cumulative_ratio: max_cum_ratio,
        violations,
    }
}

/// Execute the full SHA-256-sealed SKY130A or GF180MCU physical DRC rule deck against `cell`,
/// returning exact `(rule_id, layer, exact_bbox_nm, measured_nm, required_nm, severity)` markers.
pub fn run_full_foundry_drc(
    cell: &LayoutCell,
    deck: &FullFoundryRuleDeck,
    opts: &FullDrcOptions,
) -> FullDrcReport {
    let mut violations: Vec<FullDrcViolation> = Vec::new();
    let mut rules_evaluated = 0usize;

    // Precompute merged canonical `OrthoRegion` for every present layer
    let mut regions: BTreeMap<String, OrthoRegion> = BTreeMap::new();
    for rule in &deck.rules {
        if !regions.contains_key(&rule.primary_layer) {
            if let Some(ly) = parse_sky130_layer_name(&rule.primary_layer) {
                regions.insert(rule.primary_layer.clone(), layer_ortho_region(cell, ly));
            }
        }
        if let Some(sec) = &rule.secondary_layer {
            if !regions.contains_key(sec) {
                if let Some(ly) = parse_sky130_layer_name(sec) {
                    regions.insert(sec.clone(), layer_ortho_region(cell, ly));
                }
            }
        }
    }

    let empty_reg = OrthoRegion::empty();
    let die_bbox = opts
        .die_bbox_nm
        .or_else(|| cell_overall_bbox_nm(cell))
        .unwrap_or_else(|| BBoxNm::new(0, 0, 0, 0));

    // Cache spacing+notch results per (layer, min_space, min_notch) so notch & spacing rules share R-tree pass
    let mut notch_by_layer: BTreeMap<String, i64> = BTreeMap::new();
    for r in &deck.rules {
        if r.category == "min_notch" {
            if let Some(v) = r.value_nm {
                notch_by_layer.insert(r.primary_layer.clone(), v);
            }
        }
    }
    let mut spacing_notch_cache: BTreeMap<
        String,
        (
            Vec<crate::drc_geometry::GeomViolationMarker>,
            Vec<crate::drc_geometry::GeomViolationMarker>,
        ),
    > = BTreeMap::new();

    for rule in &deck.rules {
        let reg = regions.get(&rule.primary_layer).unwrap_or(&empty_reg);
        match rule.category.as_str() {
            "min_width" => {
                rules_evaluated += 1;
                if let Some(min_w) = rule.value_nm {
                    if !reg.is_empty() {
                        for m in check_min_width(reg, min_w) {
                            violations.push(FullDrcViolation {
                                rule_id: rule.rule_id.clone(),
                                layer: rule.primary_layer.clone(),
                                exact_bbox_nm: m.bbox_nm,
                                measured_nm: m.measured_nm,
                                required_nm: m.required_nm,
                                severity: rule.severity,
                                detail: m.detail,
                            });
                        }
                    }
                }
            }
            "exact_cut" => {
                rules_evaluated += 1;
                if let Some(req) = rule.value_nm {
                    if let Some(ly) = parse_sky130_layer_name(&rule.primary_layer) {
                        for lr in cell.rects.iter().filter(|r| r.layer == ly) {
                            let w = lr.rect.width() as i64;
                            let h = lr.rect.height() as i64;
                            if w != req || h != req {
                                violations.push(FullDrcViolation {
                                    rule_id: rule.rule_id.clone(),
                                    layer: rule.primary_layer.clone(),
                                    exact_bbox_nm: BBoxNm::new(
                                        lr.rect.x0 as i64,
                                        lr.rect.y0 as i64,
                                        lr.rect.x1 as i64,
                                        lr.rect.y1 as i64,
                                    ),
                                    measured_nm: w.min(h),
                                    required_nm: req,
                                    severity: rule.severity,
                                    detail: format!(
                                        "{} cut is {w}x{h} nm, required exact {req}x{req} nm",
                                        rule.primary_layer
                                    ),
                                });
                            }
                        }
                    }
                }
            }
            "min_spacing" => {
                rules_evaluated += 1;
                if let Some(min_sp) = rule.value_nm {
                    if !reg.is_empty() {
                        let min_nt = notch_by_layer
                            .get(&rule.primary_layer)
                            .copied()
                            .unwrap_or(min_sp);
                        let (sp_v, _) = spacing_notch_cache
                            .entry(rule.primary_layer.clone())
                            .or_insert_with(|| check_spacing_and_notch(reg, min_sp, min_nt));
                        for m in sp_v.iter() {
                            violations.push(FullDrcViolation {
                                rule_id: rule.rule_id.clone(),
                                layer: rule.primary_layer.clone(),
                                exact_bbox_nm: m.bbox_nm,
                                measured_nm: m.measured_nm,
                                required_nm: m.required_nm,
                                severity: rule.severity,
                                detail: m.detail.clone(),
                            });
                        }
                    }
                }
            }
            "min_notch" => {
                rules_evaluated += 1;
                if let Some(min_nt) = rule.value_nm {
                    if !reg.is_empty() {
                        let (_, nt_v) = spacing_notch_cache
                            .entry(rule.primary_layer.clone())
                            .or_insert_with(|| check_spacing_and_notch(reg, min_nt, min_nt));
                        for m in nt_v.iter() {
                            violations.push(FullDrcViolation {
                                rule_id: rule.rule_id.clone(),
                                layer: rule.primary_layer.clone(),
                                exact_bbox_nm: m.bbox_nm,
                                measured_nm: m.measured_nm,
                                required_nm: m.required_nm,
                                severity: rule.severity,
                                detail: m.detail.clone(),
                            });
                        }
                    }
                }
            }
            "min_area" => {
                rules_evaluated += 1;
                if let Some(min_a) = rule.value_nm {
                    if !reg.is_empty() {
                        for m in check_min_area(reg, min_a) {
                            violations.push(FullDrcViolation {
                                rule_id: rule.rule_id.clone(),
                                layer: rule.primary_layer.clone(),
                                exact_bbox_nm: m.bbox_nm,
                                measured_nm: m.measured_nm,
                                required_nm: m.required_nm,
                                severity: rule.severity,
                                detail: m.detail,
                            });
                        }
                    }
                }
            }
            "min_hole_area" => {
                rules_evaluated += 1;
                if let Some(min_h) = rule.value_nm {
                    if !reg.is_empty() {
                        for m in check_min_enclosed_hole_area(reg, min_h) {
                            violations.push(FullDrcViolation {
                                rule_id: rule.rule_id.clone(),
                                layer: rule.primary_layer.clone(),
                                exact_bbox_nm: m.bbox_nm,
                                measured_nm: m.measured_nm,
                                required_nm: m.required_nm,
                                severity: rule.severity,
                                detail: m.detail,
                            });
                        }
                    }
                }
            }
            "wide_metal_spacing" => {
                rules_evaluated += 1;
                if let (Some(space_nm), Some(wide_w), Some(run_l)) =
                    (rule.value_nm, rule.aux_nm, rule.third_nm)
                {
                    if !reg.is_empty() {
                        for m in check_wide_metal_spacing(reg, wide_w, run_l, space_nm) {
                            violations.push(FullDrcViolation {
                                rule_id: rule.rule_id.clone(),
                                layer: rule.primary_layer.clone(),
                                exact_bbox_nm: m.bbox_nm,
                                measured_nm: m.measured_nm,
                                required_nm: m.required_nm,
                                severity: rule.severity,
                                detail: m.detail,
                            });
                        }
                    }
                }
            }
            "end_of_line_spacing" => {
                rules_evaluated += 1;
                if let (Some(eol_sp), Some(eol_w)) = (rule.value_nm, rule.aux_nm) {
                    if !reg.is_empty() {
                        for m in check_end_of_line_spacing(reg, eol_w, eol_sp) {
                            violations.push(FullDrcViolation {
                                rule_id: rule.rule_id.clone(),
                                layer: rule.primary_layer.clone(),
                                exact_bbox_nm: m.bbox_nm,
                                measured_nm: m.measured_nm,
                                required_nm: m.required_nm,
                                severity: rule.severity,
                                detail: m.detail,
                            });
                        }
                    }
                }
            }
            "enclosure" => {
                rules_evaluated += 1;
                if let (Some(all_m), Some(sec)) = (rule.value_nm, &rule.secondary_layer) {
                    if !reg.is_empty() {
                        let outer = regions.get(sec).unwrap_or(&empty_reg);
                        for m in check_enclosure(reg, outer, all_m, rule.aux_nm) {
                            violations.push(FullDrcViolation {
                                rule_id: rule.rule_id.clone(),
                                layer: format!("{}/{}", rule.primary_layer, sec),
                                exact_bbox_nm: m.bbox_nm,
                                measured_nm: m.measured_nm,
                                required_nm: m.required_nm,
                                severity: rule.severity,
                                detail: m.detail,
                            });
                        }
                    }
                }
            }
            "poly_endcap" => {
                rules_evaluated += 1;
                if let Some(req_endcap) = rule.value_nm {
                    let poly = regions.get("POLY").unwrap_or(&empty_reg);
                    let diff = regions.get("DIFF").unwrap_or(&empty_reg);
                    let gates = poly.intersect(diff);
                    for g in gates.connected_components() {
                        let Some(gb) = g.bbox() else { continue };
                        let p_top = poly.intersect(&OrthoRegion::from_rects(&[BBoxNm::new(
                            gb.x0,
                            gb.y1,
                            gb.x1,
                            gb.y1 + req_endcap + 1000,
                        )]));
                        let p_bot = poly.intersect(&OrthoRegion::from_rects(&[BBoxNm::new(
                            gb.x0,
                            gb.y0 - req_endcap - 1000,
                            gb.x1,
                            gb.y0,
                        )]));
                        let top_ext = p_top.bbox().map_or(0, |b| b.y1 - gb.y1);
                        let bot_ext = p_bot.bbox().map_or(0, |b| gb.y0 - b.y0);
                        let min_ext = top_ext.min(bot_ext);
                        if min_ext < req_endcap {
                            violations.push(FullDrcViolation {
                                rule_id: rule.rule_id.clone(),
                                layer: "POLY".into(),
                                exact_bbox_nm: gb,
                                measured_nm: min_ext,
                                required_nm: req_endcap,
                                severity: rule.severity,
                                detail: format!(
                                    "poly endcap over DIFF {min_ext} nm < {req_endcap} nm (top={top_ext}, bot={bot_ext})"
                                ),
                            });
                        }
                    }
                }
            }
            "pdiff_nwell_enclosure" => {
                rules_evaluated += 1;
                if let Some(req) = rule.value_nm {
                    let diff = regions.get("DIFF").unwrap_or(&empty_reg);
                    let nwell = regions.get("NWELL").unwrap_or(&empty_reg);
                    let p_in_nw = diff.intersect(nwell);
                    if !p_in_nw.is_empty() {
                        for m in check_enclosure(&p_in_nw, nwell, req, None) {
                            violations.push(FullDrcViolation {
                                rule_id: rule.rule_id.clone(),
                                layer: "DIFF/NWELL".into(),
                                exact_bbox_nm: m.bbox_nm,
                                measured_nm: m.measured_nm,
                                required_nm: m.required_nm,
                                severity: rule.severity,
                                detail: m.detail,
                            });
                        }
                    }
                }
            }
            "ndiff_nwell_spacing" => {
                rules_evaluated += 1;
                if let Some(req) = rule.value_nm {
                    let diff = regions.get("DIFF").unwrap_or(&empty_reg);
                    let nwell = regions.get("NWELL").unwrap_or(&empty_reg);
                    let ndiff = diff.subtract(nwell);
                    for dc in ndiff.connected_components() {
                        let Some(db) = dc.bbox() else { continue };
                        for nc in nwell.connected_components() {
                            let Some(nb) = nc.bbox() else { continue };
                            let dist = db.euclidean_dist_nm(nb);
                            if dist > 0 && dist < req {
                                violations.push(FullDrcViolation {
                                    rule_id: rule.rule_id.clone(),
                                    layer: "DIFF/NWELL".into(),
                                    exact_bbox_nm: db.gap_bbox(nb),
                                    measured_nm: dist,
                                    required_nm: req,
                                    severity: rule.severity,
                                    detail: format!(
                                        "N+ DIFF to NWELL spacing {dist} nm < {req} nm"
                                    ),
                                });
                            }
                        }
                    }
                }
            }
            "latchup_tap_spacing" if opts.check_latchup => {
                rules_evaluated += 1;
                if let Some(max_d) = rule.value_nm {
                    let diff = regions.get("DIFF").unwrap_or(&empty_reg);
                    let tap = regions.get("TAP").unwrap_or(&empty_reg);
                    if !diff.is_empty() {
                        for m in check_latchup_tap_distance(diff, tap, max_d) {
                            violations.push(FullDrcViolation {
                                rule_id: rule.rule_id.clone(),
                                layer: "DIFF/TAP".into(),
                                exact_bbox_nm: m.bbox_nm,
                                measured_nm: m.measured_nm,
                                required_nm: m.required_nm,
                                severity: rule.severity,
                                detail: m.detail,
                            });
                        }
                    }
                }
            }
            "metal_density_min" if opts.check_metal_density => {
                rules_evaluated += 1;
                if let (Some(min_bps), Some(win_nm), Some(step_nm)) =
                    (rule.value_nm, rule.aux_nm, rule.third_nm)
                {
                    if !reg.is_empty() && !die_bbox.is_empty() {
                        for m in check_sliding_window_density(
                            reg, die_bbox, win_nm, step_nm, min_bps, 10_000,
                        ) {
                            violations.push(FullDrcViolation {
                                rule_id: rule.rule_id.clone(),
                                layer: rule.primary_layer.clone(),
                                exact_bbox_nm: m.bbox_nm,
                                measured_nm: m.measured_nm,
                                required_nm: m.required_nm,
                                severity: rule.severity,
                                detail: m.detail,
                            });
                        }
                    }
                }
            }
            "metal_density_max" if opts.check_metal_density => {
                rules_evaluated += 1;
                if let (Some(max_bps), Some(win_nm), Some(step_nm)) =
                    (rule.value_nm, rule.aux_nm, rule.third_nm)
                {
                    if !reg.is_empty() && !die_bbox.is_empty() {
                        for m in
                            check_sliding_window_density(reg, die_bbox, win_nm, step_nm, 0, max_bps)
                        {
                            violations.push(FullDrcViolation {
                                rule_id: rule.rule_id.clone(),
                                layer: rule.primary_layer.clone(),
                                exact_bbox_nm: m.bbox_nm,
                                measured_nm: m.measured_nm,
                                required_nm: m.required_nm,
                                severity: rule.severity,
                                detail: m.detail,
                            });
                        }
                    }
                }
            }
            "metal_slotting" if opts.check_metal_slotting => {
                rules_evaluated += 1;
                if let Some(max_w) = rule.value_nm {
                    if !reg.is_empty() {
                        for m in check_wide_metal_slotting(reg, max_w) {
                            violations.push(FullDrcViolation {
                                rule_id: rule.rule_id.clone(),
                                layer: rule.primary_layer.clone(),
                                exact_bbox_nm: m.bbox_nm,
                                measured_nm: m.measured_nm,
                                required_nm: m.required_nm,
                                severity: rule.severity,
                                detail: m.detail,
                            });
                        }
                    }
                }
            }
            "esd_clearance" if opts.check_hv_esd => {
                rules_evaluated += 1;
                if let (Some(req), Some(sec)) = (rule.value_nm, &rule.secondary_layer) {
                    let sec_reg = regions.get(sec).unwrap_or(&empty_reg);
                    if !reg.is_empty() && !sec_reg.is_empty() {
                        for a in reg.connected_components() {
                            let Some(ab) = a.bbox() else { continue };
                            for b in sec_reg.connected_components() {
                                let Some(bb) = b.bbox() else { continue };
                                let dist = ab.euclidean_dist_nm(bb);
                                if dist < req {
                                    violations.push(FullDrcViolation {
                                        rule_id: rule.rule_id.clone(),
                                        layer: format!("{}/{sec}", rule.primary_layer),
                                        exact_bbox_nm: ab.gap_bbox(bb),
                                        measured_nm: dist,
                                        required_nm: req,
                                        severity: rule.severity,
                                        detail: format!(
                                            "ESD clearance {} to {sec} is {dist} nm < {req} nm",
                                            rule.primary_layer
                                        ),
                                    });
                                }
                            }
                        }
                    }
                }
            }
            _ => {
                rules_evaluated += 1;
            }
        }
    }

    let cumulative_antenna = if opts.check_cumulative_antenna {
        let rep = run_cumulative_antenna_check(cell, deck);
        for av in &rep.violations {
            violations.push(FullDrcViolation {
                rule_id: av.rule_id.clone(),
                layer: av.layer.clone(),
                exact_bbox_nm: av.exact_bbox_nm,
                measured_nm: (av.cumulative_ratio * 100.0).round() as i64,
                required_nm: (av.max_allowed_ratio * 100.0).round() as i64,
                severity: RuleSeverity::Error,
                detail: av.detail.clone(),
            });
        }
        rep
    } else {
        CumulativeAntennaReport {
            clean: true,
            nets_checked: 0,
            max_cumulative_ratio: 0.0,
            violations: Vec::new(),
        }
    };

    let error_count = violations
        .iter()
        .filter(|v| v.severity == RuleSeverity::Error)
        .count();
    let warning_count = violations
        .iter()
        .filter(|v| v.severity == RuleSeverity::Warning)
        .count();

    FullDrcReport {
        cell_name: cell.name.clone(),
        process_node: deck.process_node.clone(),
        stack_option: deck.stack_option.clone(),
        deck_sha256: deck.verified_sha256.clone(),
        total_rules_loaded: deck.rule_count,
        rules_evaluated,
        clean: error_count == 0,
        error_count,
        warning_count,
        violations,
        cumulative_antenna,
    }
}
