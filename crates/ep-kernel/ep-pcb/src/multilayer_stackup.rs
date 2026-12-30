//! TODO V3-058 — High-Layer 2L–16L+ PCB Stackup, Causal Djordjevic-Sarkar Dielectrics,
//! Hammerstad-Jensen & Huray Snowball Copper Roughness, Via-Stub Resonance & Back-Drill,
//! Single/Differential Impedance Synthesis, and Lossless JSON / S-Expression Interchange.
//!
//! Pure Rust, `#![forbid(unsafe_code)]`, deterministic, and `wasm32-unknown-unknown`-compatible.
//! Zero third-party EDA/CAD brand names anywhere in identifiers or serialized formats.

#![forbid(unsafe_code)]

use crate::drc_rules_engine::{parse_sexpr_document, SExpr};
use crate::parasitics::{ALPHA_CU_PER_K, C0_M_PER_S, MU0_H_PER_M, RHO_CU_20C};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

/// Physical copper thickness per ounce of copper weight (1 oz/ft^2 = 34.8 um).
pub const UM_PER_CU_OZ: f64 = 34.8;
const EPS0_F_PER_M: f64 = 8.854_187_812_8e-12;
const DS_F1_HZ: f64 = 1.0e4;
const DS_F2_HZ: f64 = 1.0e12;

/// Physical layer material classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerMaterialKind {
    Copper,
    Core,
    Prepreg,
    Soldermask,
}

impl LayerMaterialKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Copper => "copper",
            Self::Core => "core",
            Self::Prepreg => "prepreg",
            Self::Soldermask => "soldermask",
        }
    }

    fn parse(s: &str) -> Result<Self, String> {
        match s {
            "copper" => Ok(Self::Copper),
            "core" => Ok(Self::Core),
            "prepreg" => Ok(Self::Prepreg),
            "soldermask" => Ok(Self::Soldermask),
            other => Err(format!("unknown layer material kind '{other}'")),
        }
    }
}

/// Single physical material layer inside a 2L–16L+ stackup ordered top-to-bottom.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StackupLayerEntry {
    pub index: usize,
    pub name: String,
    pub kind: LayerMaterialKind,
    pub thickness_um: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copper_weight_oz: Option<f64>,
    /// Trapezoidal etch wall angle in degrees (`45..=90`; `90` = ideal rectangle).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etch_factor_deg: Option<f64>,
    pub is_reference_plane: bool,
    pub er_ref: f64,
    pub tan_delta_ref: f64,
    pub f_ref_ghz: f64,
    /// RMS surface roughness `R_q` (um) for Hammerstad-Jensen correction.
    pub roughness_rq_um: f64,
    /// Huray snowball sphere radius `a` (um).
    pub huray_radius_um: f64,
    /// Huray snowball area ratio `N * 4*pi*a^2 / A_flat`.
    pub huray_ratio_n_a: f64,
}

impl StackupLayerEntry {
    pub fn copper(index: usize, name: &str, oz: f64, is_plane: bool, rq_um: f64) -> Self {
        Self {
            index,
            name: name.into(),
            kind: LayerMaterialKind::Copper,
            thickness_um: oz * UM_PER_CU_OZ,
            copper_weight_oz: Some(oz),
            etch_factor_deg: Some(72.0),
            is_reference_plane: is_plane,
            er_ref: 1.0,
            tan_delta_ref: 0.0,
            f_ref_ghz: 1.0,
            roughness_rq_um: rq_um,
            huray_radius_um: 0.5,
            huray_ratio_n_a: (rq_um * 0.45).clamp(0.0, 4.0),
        }
    }

    pub fn dielectric(
        index: usize,
        name: &str,
        kind: LayerMaterialKind,
        thickness_um: f64,
        er_ref: f64,
        tan_delta_ref: f64,
    ) -> Self {
        Self {
            index,
            name: name.into(),
            kind,
            thickness_um,
            copper_weight_oz: None,
            etch_factor_deg: None,
            is_reference_plane: false,
            er_ref,
            tan_delta_ref,
            f_ref_ghz: 1.0,
            roughness_rq_um: 0.0,
            huray_radius_um: 0.0,
            huray_ratio_n_a: 0.0,
        }
    }

    /// Trapezoidal effective etched conductor width (mm) given nominal top width (mm).
    pub fn effective_etched_width_mm(&self, top_width_mm: f64) -> f64 {
        let theta_rad = self.etch_factor_deg.unwrap_or(90.0).clamp(45.0, 90.0) * PI / 180.0;
        let t_mm = self.thickness_um * 1e-3;
        let dx = if (theta_rad - PI * 0.5).abs() < 1e-6 {
            0.0
        } else {
            t_mm / theta_rad.tan()
        };
        (top_width_mm + dx).max(0.01)
    }
}

/// Via drill-span classification for multi-lamination HDI stackups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViaSpanKind {
    ThroughHole,
    Blind,
    Buried,
    Microvia,
}

impl ViaSpanKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ThroughHole => "through_hole",
            Self::Blind => "blind",
            Self::Buried => "buried",
            Self::Microvia => "microvia",
        }
    }

    fn parse(s: &str) -> Result<Self, String> {
        match s {
            "through_hole" => Ok(Self::ThroughHole),
            "blind" => Ok(Self::Blind),
            "buried" => Ok(Self::Buried),
            "microvia" => Ok(Self::Microvia),
            other => Err(format!("unknown via span kind '{other}'")),
        }
    }
}

/// Drill span and controlled-depth back-drill definition across copper layers (1-based).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViaSpanDef {
    pub name: String,
    pub kind: ViaSpanKind,
    pub start_copper_layer: usize,
    pub end_copper_layer: usize,
    pub drill_mm: f64,
    pub pad_mm: f64,
    pub antipad_mm: f64,
    pub plating_um: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrill_remaining_stub_mm: Option<f64>,
    pub lamination_cycle: u8,
}

/// Complete high-layer (2L–16L+) PCB stackup definition with lossless JSON & S-expr interchange.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiLayerStackup {
    pub name: String,
    pub lamination_cycles: u8,
    pub layers: Vec<StackupLayerEntry>,
    pub via_spans: Vec<ViaSpanDef>,
}

/// Top/bottom copper symmetry and bow/twist warpage risk summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WarpageAuditReport {
    pub top_copper_um: f64,
    pub bottom_copper_um: f64,
    pub asymmetry_pct: f64,
    pub warpage_warning: bool,
    pub total_thickness_mm: f64,
    pub copper_layer_count: usize,
}

/// Complex dispersive permittivity sample at a single frequency.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DispersiveEpsSample {
    pub freq_hz: f64,
    pub eps_real: f64,
    pub eps_imag: f64,
    pub tan_delta: f64,
}

/// Copper roughness attenuation multipliers at a single frequency.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoughnessSample {
    pub freq_hz: f64,
    pub skin_depth_um: f64,
    pub hammerstad_factor: f64,
    pub huray_factor: f64,
}

/// Via barrel parasitic & quarter-wave open-stub resonance report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViaStubAnalysisReport {
    pub via_name: String,
    pub active_len_mm: f64,
    pub stub_len_mm: f64,
    pub c_via_pf: f64,
    pub l_via_nh: f64,
    pub z_stub_ohm: f64,
    pub f_stub_analytic_ghz: f64,
    pub f_notch_s21_ghz: f64,
    pub notch_s21_db: f64,
    pub sweep_freqs_ghz: Vec<f64>,
    pub sweep_s21_db: Vec<f64>,
}

/// Single-ended or differential impedance synthesis result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImpedanceSynthesisResult {
    pub mode: String,
    pub target_ohm: f64,
    pub achieved_ohm: f64,
    pub synthesized_width_mm: f64,
    pub spacing_mm: Option<f64>,
    pub eps_eff: f64,
    pub error_pct: f64,
}

impl MultiLayerStackup {
    /// Build a symmetric standard stackup for `copper_layers` in `2..=16` (even).
    pub fn symmetric_preset(copper_layers: usize, high_speed: bool) -> Result<Self, String> {
        if !matches!(copper_layers, 2 | 4 | 6 | 8 | 10 | 12 | 14 | 16) {
            return Err(format!(
                "unsupported preset copper_layers={copper_layers} (expected even 2..=16)"
            ));
        }
        let (er, td, rq) = if high_speed {
            (3.65, 0.0045, 0.45)
        } else {
            (4.35, 0.018, 1.40)
        };
        let mut layers = Vec::new();
        let mut idx = 0usize;
        layers.push(StackupLayerEntry::dielectric(
            idx,
            "TopMask",
            LayerMaterialKind::Soldermask,
            20.0,
            3.8,
            0.025,
        ));
        idx += 1;

        for cu in 1..=copper_layers {
            let is_outer = cu == 1 || cu == copper_layers;
            let oz = if is_outer { 1.0 } else { 0.5 };
            let is_plane = !is_outer && cu % 2 == 0;
            let name = if cu == 1 {
                "L1_Top".into()
            } else if cu == copper_layers {
                format!("L{cu}_Bot")
            } else if is_plane {
                format!("L{cu}_Ref")
            } else {
                format!("L{cu}_Sig")
            };
            layers.push(StackupLayerEntry::copper(idx, &name, oz, is_plane, rq));
            idx += 1;

            if cu < copper_layers {
                let is_core = cu % 2 == 0;
                let (kind, th_um) = if copper_layers == 2 {
                    (LayerMaterialKind::Core, 1500.0)
                } else if is_core {
                    (LayerMaterialKind::Core, 180.0)
                } else {
                    (LayerMaterialKind::Prepreg, 125.0)
                };
                layers.push(StackupLayerEntry::dielectric(
                    idx,
                    &format!("Diel_{cu}_{}", cu + 1),
                    kind,
                    th_um,
                    er,
                    td,
                ));
                idx += 1;
            }
        }

        layers.push(StackupLayerEntry::dielectric(
            idx,
            "BotMask",
            LayerMaterialKind::Soldermask,
            20.0,
            3.8,
            0.025,
        ));

        let mut via_spans = vec![ViaSpanDef {
            name: "V_THRU".into(),
            kind: ViaSpanKind::ThroughHole,
            start_copper_layer: 1,
            end_copper_layer: copper_layers,
            drill_mm: 0.25,
            pad_mm: 0.50,
            antipad_mm: 0.90,
            plating_um: 25.0,
            backdrill_remaining_stub_mm: None,
            lamination_cycle: 1,
        }];
        if copper_layers >= 4 {
            via_spans.push(ViaSpanDef {
                name: "V_UVIA_1_2".into(),
                kind: ViaSpanKind::Microvia,
                start_copper_layer: 1,
                end_copper_layer: 2,
                drill_mm: 0.10,
                pad_mm: 0.25,
                antipad_mm: 0.50,
                plating_um: 20.0,
                backdrill_remaining_stub_mm: None,
                lamination_cycle: 1,
            });
            via_spans.push(ViaSpanDef {
                name: "V_BLIND_1_2".into(),
                kind: ViaSpanKind::Blind,
                start_copper_layer: 1,
                end_copper_layer: 2,
                drill_mm: 0.15,
                pad_mm: 0.35,
                antipad_mm: 0.65,
                plating_um: 22.0,
                backdrill_remaining_stub_mm: None,
                lamination_cycle: 1,
            });
        }
        if copper_layers >= 6 {
            via_spans.push(ViaSpanDef {
                name: "V_BURIED_2_3".into(),
                kind: ViaSpanKind::Buried,
                start_copper_layer: 2,
                end_copper_layer: copper_layers - 1,
                drill_mm: 0.20,
                pad_mm: 0.40,
                antipad_mm: 0.75,
                plating_um: 22.0,
                backdrill_remaining_stub_mm: None,
                lamination_cycle: 1,
            });
        }

        let stack = Self {
            name: format!(
                "{}-{}L",
                if high_speed { "LowLoss" } else { "FR4" },
                copper_layers
            ),
            lamination_cycles: if copper_layers >= 8 { 2 } else { 1 },
            layers,
            via_spans,
        };
        stack.validate()?;
        Ok(stack)
    }

    pub fn copper_layer_count(&self) -> usize {
        self.layers
            .iter()
            .filter(|l| l.kind == LayerMaterialKind::Copper)
            .count()
    }

    pub fn total_thickness_mm(&self) -> f64 {
        self.layers.iter().map(|l| l.thickness_um).sum::<f64>() * 1e-3
    }

    /// Vertical z-span (mm) from start copper center to end copper center (1-based).
    pub fn copper_span_height_mm(&self, start_cu: usize, end_cu: usize) -> Result<f64, String> {
        let centers = self.copper_center_depths_mm();
        if start_cu == 0 || end_cu == 0 || start_cu > centers.len() || end_cu > centers.len() {
            return Err(format!(
                "copper layer span {start_cu}..{end_cu} out of range 1..={}",
                centers.len()
            ));
        }
        Ok((centers[end_cu - 1] - centers[start_cu - 1]).abs())
    }

    fn copper_center_depths_mm(&self) -> Vec<f64> {
        let mut z_um = 0.0_f64;
        let mut out = Vec::new();
        for l in &self.layers {
            if l.kind == LayerMaterialKind::Copper {
                out.push((z_um + 0.5 * l.thickness_um) * 1e-3);
            }
            z_um += l.thickness_um;
        }
        out
    }

    /// Fail-closed validation of physical stackup dimensions, materials, and via spans.
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("stackup name must not be empty".into());
        }
        if self.lamination_cycles == 0 {
            return Err("lamination_cycles must be >= 1".into());
        }
        let cu_count = self.copper_layer_count();
        if !(2..=32).contains(&cu_count) {
            return Err(format!("copper_layer_count {cu_count} out of range 2..=32"));
        }
        for (i, l) in self.layers.iter().enumerate() {
            if l.index != i {
                return Err(format!(
                    "layer '{}' index {} != position {i}",
                    l.name, l.index
                ));
            }
            if !l.thickness_um.is_finite() || l.thickness_um <= 0.0 {
                return Err(format!("layer '{}' thickness_um must be > 0", l.name));
            }
            if !l.er_ref.is_finite() || l.er_ref < 1.0 {
                return Err(format!("layer '{}' er_ref must be >= 1.0", l.name));
            }
            if !l.tan_delta_ref.is_finite() || l.tan_delta_ref < 0.0 {
                return Err(format!("layer '{}' tan_delta_ref must be >= 0.0", l.name));
            }
            if !l.f_ref_ghz.is_finite() || l.f_ref_ghz <= 0.0 {
                return Err(format!("layer '{}' f_ref_ghz must be > 0", l.name));
            }
            if !l.roughness_rq_um.is_finite() || l.roughness_rq_um < 0.0 {
                return Err(format!("layer '{}' roughness_rq_um must be >= 0", l.name));
            }
        }
        let total_mm = self.total_thickness_mm();
        for vs in &self.via_spans {
            if vs.start_copper_layer == 0
                || vs.end_copper_layer > cu_count
                || vs.start_copper_layer >= vs.end_copper_layer
            {
                return Err(format!(
                    "via '{}' invalid copper span {}..={} (total copper={cu_count})",
                    vs.name, vs.start_copper_layer, vs.end_copper_layer
                ));
            }
            if vs.lamination_cycle == 0 || vs.lamination_cycle > self.lamination_cycles {
                return Err(format!(
                    "via '{}' lamination_cycle {} out of 1..={}",
                    vs.name, vs.lamination_cycle, self.lamination_cycles
                ));
            }
            if !vs.drill_mm.is_finite()
                || !vs.pad_mm.is_finite()
                || !vs.antipad_mm.is_finite()
                || vs.drill_mm <= 0.0
                || vs.pad_mm <= vs.drill_mm
                || vs.antipad_mm <= vs.pad_mm
            {
                return Err(format!(
                    "via '{}' requires 0 < drill ({}) < pad ({}) < antipad ({})",
                    vs.name, vs.drill_mm, vs.pad_mm, vs.antipad_mm
                ));
            }
            match vs.kind {
                ViaSpanKind::ThroughHole => {
                    if vs.start_copper_layer != 1 || vs.end_copper_layer != cu_count {
                        return Err(format!(
                            "through_hole via '{}' must span 1..={cu_count}",
                            vs.name
                        ));
                    }
                }
                ViaSpanKind::Blind => {
                    let touches_top = vs.start_copper_layer == 1;
                    let touches_bot = vs.end_copper_layer == cu_count;
                    if touches_top == touches_bot {
                        return Err(format!(
                            "blind via '{}' must terminate on exactly one outer layer",
                            vs.name
                        ));
                    }
                }
                ViaSpanKind::Buried => {
                    if vs.start_copper_layer <= 1 || vs.end_copper_layer >= cu_count {
                        return Err(format!(
                            "buried via '{}' must lie strictly inside outer layers 1..{cu_count}",
                            vs.name
                        ));
                    }
                }
                ViaSpanKind::Microvia => {
                    if vs.end_copper_layer - vs.start_copper_layer > 2 || vs.drill_mm > 0.25 {
                        return Err(format!(
                            "microvia '{}' invalid span ({}) or drill {}mm > 0.25mm",
                            vs.name,
                            vs.end_copper_layer - vs.start_copper_layer,
                            vs.drill_mm
                        ));
                    }
                }
            }
            if let Some(stub) = vs.backdrill_remaining_stub_mm {
                if !stub.is_finite() || stub < 0.0 || stub > total_mm {
                    return Err(format!(
                        "via '{}' backdrill_remaining_stub_mm {stub} out of range 0..={total_mm:.3}",
                        vs.name
                    ));
                }
            }
        }
        Ok(())
    }

    /// Audit top-vs-bottom copper thickness asymmetry (warpage risk warning at `> 15%`).
    pub fn audit_warpage(&self) -> WarpageAuditReport {
        let total_um: f64 = self.layers.iter().map(|l| l.thickness_um).sum();
        let mid_um = 0.5 * total_um;
        let mut top_cu = 0.0_f64;
        let mut bot_cu = 0.0_f64;
        let mut z = 0.0_f64;
        for l in &self.layers {
            let z_end = z + l.thickness_um;
            if l.kind == LayerMaterialKind::Copper {
                let top_part = (z_end.min(mid_um) - z).max(0.0);
                let bot_part = (z_end - z.max(mid_um)).max(0.0);
                top_cu += top_part;
                bot_cu += bot_part;
            }
            z = z_end;
        }
        let avg = (0.5 * (top_cu + bot_cu)).max(1e-9);
        let asymmetry_pct = (top_cu - bot_cu).abs() / avg * 100.0;
        WarpageAuditReport {
            top_copper_um: top_cu,
            bottom_copper_um: bot_cu,
            asymmetry_pct,
            warpage_warning: asymmetry_pct > 15.0,
            total_thickness_mm: total_um * 1e-3,
            copper_layer_count: self.copper_layer_count(),
        }
    }

    /// Lossless deterministic S-expression serializer.
    pub fn to_sexpr(&self) -> String {
        let mut s = format!(
            "(ep_stackup\n  (version 1)\n  (name \"{}\")\n  (lamination_cycles {})\n",
            self.name, self.lamination_cycles
        );
        for l in &self.layers {
            let oz = l
                .copper_weight_oz
                .map_or_else(|| "none".into(), |v| format!("{v:.6}"));
            let etch = l
                .etch_factor_deg
                .map_or_else(|| "none".into(), |v| format!("{v:.6}"));
            s.push_str(&format!(
                "  (layer {} \"{}\" {} {:.6} {} {} {} {:.6} {:.6} {:.6} {:.6} {:.6} {:.6})\n",
                l.index,
                l.name,
                l.kind.as_str(),
                l.thickness_um,
                oz,
                etch,
                if l.is_reference_plane {
                    "true"
                } else {
                    "false"
                },
                l.er_ref,
                l.tan_delta_ref,
                l.f_ref_ghz,
                l.roughness_rq_um,
                l.huray_radius_um,
                l.huray_ratio_n_a,
            ));
        }
        for v in &self.via_spans {
            let stub = v
                .backdrill_remaining_stub_mm
                .map_or_else(|| "none".into(), |x| format!("{x:.6}"));
            s.push_str(&format!(
                "  (via_span \"{}\" {} {} {} {:.6} {:.6} {:.6} {:.6} {} {})\n",
                v.name,
                v.kind.as_str(),
                v.start_copper_layer,
                v.end_copper_layer,
                v.drill_mm,
                v.pad_mm,
                v.antipad_mm,
                v.plating_um,
                stub,
                v.lamination_cycle,
            ));
        }
        s.push_str(")\n");
        s
    }

    /// Lossless S-expression parser reusing `drc_rules_engine::parse_sexpr_document`.
    pub fn from_sexpr(src: &str) -> Result<Self, String> {
        let forms = parse_sexpr_document(src)?;
        let root = forms
            .first()
            .ok_or_else(|| "empty stackup S-expression".to_string())?;
        let items = match root {
            SExpr::List(v) if !v.is_empty() => v,
            _ => return Err("stackup S-expression root must be a list".into()),
        };
        if items[0].as_atom() != Some("ep_stackup") {
            return Err("stackup S-expression must start with (ep_stackup ...)".into());
        }
        let mut name = String::new();
        let mut lamination_cycles = 1u8;
        let mut layers = Vec::new();
        let mut via_spans = Vec::new();

        for node in &items[1..] {
            let SExpr::List(fields) = node else {
                continue;
            };
            let Some(head) = fields.first().and_then(SExpr::as_atom) else {
                continue;
            };
            match head {
                "name" => {
                    name = atom_req(fields, 1, "name")?.to_string();
                }
                "lamination_cycles" => {
                    lamination_cycles = parse_u64(fields, 1, "lamination_cycles")? as u8;
                }
                "layer" => {
                    if fields.len() != 14 {
                        return Err(format!(
                            "(layer ...) expects 14 items, got {}",
                            fields.len()
                        ));
                    }
                    layers.push(StackupLayerEntry {
                        index: parse_u64(fields, 1, "index")? as usize,
                        name: atom_req(fields, 2, "layer.name")?.to_string(),
                        kind: LayerMaterialKind::parse(atom_req(fields, 3, "layer.kind")?)?,
                        thickness_um: parse_f64(fields, 4, "thickness_um")?,
                        copper_weight_oz: parse_opt_f64(fields, 5, "copper_weight_oz")?,
                        etch_factor_deg: parse_opt_f64(fields, 6, "etch_factor_deg")?,
                        is_reference_plane: atom_req(fields, 7, "is_reference_plane")? == "true",
                        er_ref: parse_f64(fields, 8, "er_ref")?,
                        tan_delta_ref: parse_f64(fields, 9, "tan_delta_ref")?,
                        f_ref_ghz: parse_f64(fields, 10, "f_ref_ghz")?,
                        roughness_rq_um: parse_f64(fields, 11, "roughness_rq_um")?,
                        huray_radius_um: parse_f64(fields, 12, "huray_radius_um")?,
                        huray_ratio_n_a: parse_f64(fields, 13, "huray_ratio_n_a")?,
                    });
                }
                "via_span" => {
                    if fields.len() != 11 {
                        return Err(format!(
                            "(via_span ...) expects 11 items, got {}",
                            fields.len()
                        ));
                    }
                    via_spans.push(ViaSpanDef {
                        name: atom_req(fields, 1, "via.name")?.to_string(),
                        kind: ViaSpanKind::parse(atom_req(fields, 2, "via.kind")?)?,
                        start_copper_layer: parse_u64(fields, 3, "start_copper_layer")? as usize,
                        end_copper_layer: parse_u64(fields, 4, "end_copper_layer")? as usize,
                        drill_mm: parse_f64(fields, 5, "drill_mm")?,
                        pad_mm: parse_f64(fields, 6, "pad_mm")?,
                        antipad_mm: parse_f64(fields, 7, "antipad_mm")?,
                        plating_um: parse_f64(fields, 8, "plating_um")?,
                        backdrill_remaining_stub_mm: parse_opt_f64(
                            fields,
                            9,
                            "backdrill_remaining_stub_mm",
                        )?,
                        lamination_cycle: parse_u64(fields, 10, "lamination_cycle")? as u8,
                    });
                }
                _ => {}
            }
        }
        let stack = Self {
            name,
            lamination_cycles,
            layers,
            via_spans,
        };
        stack.validate()?;
        Ok(stack)
    }
}

fn atom_req<'a>(fields: &'a [SExpr], idx: usize, label: &str) -> Result<&'a str, String> {
    fields
        .get(idx)
        .and_then(SExpr::as_atom)
        .ok_or_else(|| format!("missing atom '{label}' at field {idx}"))
}

fn parse_u64(fields: &[SExpr], idx: usize, label: &str) -> Result<u64, String> {
    atom_req(fields, idx, label)?
        .parse::<u64>()
        .map_err(|e| format!("invalid integer for '{label}': {e}"))
}

fn parse_f64(fields: &[SExpr], idx: usize, label: &str) -> Result<f64, String> {
    atom_req(fields, idx, label)?
        .parse::<f64>()
        .map_err(|e| format!("invalid float for '{label}': {e}"))
}

fn parse_opt_f64(fields: &[SExpr], idx: usize, label: &str) -> Result<Option<f64>, String> {
    let raw = atom_req(fields, idx, label)?;
    if raw == "none" {
        Ok(None)
    } else {
        raw.parse::<f64>()
            .map(Some)
            .map_err(|e| format!("invalid optional float for '{label}': {e}"))
    }
}

/// Causal Djordjevic-Sarkar complex relative permittivity `(eps', eps'', tan_delta)`.
///
/// Follows the Kramers-Kronig causal logarithmic dispersion law anchored at `(er_ref, tan_delta_ref, f_ref_hz)`:
/// `eps(w) = eps_inf + (delta_eps / ln(w2/w1)) * ln((w2 + j*w) / (w1 + j*w))`
/// under `e^{+j w t}` convention (`eps = eps' - j*eps''`, `eps'' >= 0`).
pub fn djordjevic_sarkar_eps(
    er_ref: f64,
    tan_delta_ref: f64,
    f_ref_hz: f64,
    freq_hz: f64,
) -> Result<DispersiveEpsSample, String> {
    if !er_ref.is_finite()
        || er_ref < 1.0
        || !tan_delta_ref.is_finite()
        || tan_delta_ref < 0.0
        || !f_ref_hz.is_finite()
        || f_ref_hz <= 0.0
        || !freq_hz.is_finite()
        || freq_hz <= 0.0
    {
        return Err("invalid Djordjevic-Sarkar parameters".into());
    }
    let w1 = 2.0 * PI * DS_F1_HZ;
    let w2 = 2.0 * PI * DS_F2_HZ;
    let w_ref = 2.0 * PI * f_ref_hz;
    let w = 2.0 * PI * freq_hz;
    let log_span = ep_core::det_ln(w2 / w1);
    let delta_eps = (2.0 / PI) * er_ref * tan_delta_ref * log_span;
    let ref_re = 0.5 * ep_core::det_ln((w2 * w2 + w_ref * w_ref) / (w1 * w1 + w_ref * w_ref));
    let eps_inf = er_ref - (delta_eps / log_span) * ref_re;

    let re_term = 0.5 * ep_core::det_ln((w2 * w2 + w * w) / (w1 * w1 + w * w));
    let im_term = (w / w1).atan() - (w / w2).atan();
    let eps_real = (eps_inf + (delta_eps / log_span) * re_term).max(1.0);
    let eps_imag = ((delta_eps / log_span) * im_term).max(0.0);
    Ok(DispersiveEpsSample {
        freq_hz,
        eps_real,
        eps_imag,
        tan_delta: eps_imag / eps_real,
    })
}

/// Hammerstad-Jensen and Huray Snowball copper surface-roughness conductor loss multipliers.
pub fn compute_copper_roughness(
    freq_hz: f64,
    temp_c: f64,
    rq_um: f64,
    huray_radius_um: f64,
    huray_ratio_n_a: f64,
) -> Result<RoughnessSample, String> {
    if !freq_hz.is_finite() || freq_hz <= 0.0 || !rq_um.is_finite() || rq_um < 0.0 {
        return Err("invalid frequency or roughness_rq_um".into());
    }
    let rho = RHO_CU_20C * (1.0 + ALPHA_CU_PER_K * (temp_c - 20.0)).max(0.1);
    let skin_depth_m = (rho / (PI * freq_hz * MU0_H_PER_M)).sqrt();
    let skin_depth_um = skin_depth_m * 1e6;
    let hj_ratio = rq_um / skin_depth_um.max(1e-6);
    let hammerstad_factor = 1.0 + (2.0 / PI) * (1.4 * hj_ratio * hj_ratio).atan();
    let huray_factor = if huray_radius_um <= 0.0 || huray_ratio_n_a <= 0.0 {
        1.0
    } else {
        let d_over_a = skin_depth_um / huray_radius_um;
        1.0 + 1.5 * huray_ratio_n_a / (1.0 + d_over_a + 0.5 * d_over_a * d_over_a)
    };
    Ok(RoughnessSample {
        freq_hz,
        skin_depth_um,
        hammerstad_factor,
        huray_factor,
    })
}

/// Thick-conductor Hammerstad-Jensen 1980 (IEEE MTT-S) microstrip `(eps_eff, Z0_ohm)`.
pub fn microstrip_thick_z0(w_m: f64, h_m: f64, t_m: f64, er: f64) -> (f64, f64) {
    let t_over_h = (t_m / h_m).clamp(0.0, 0.5);
    let u_raw = (w_m / h_m).max(1e-4);
    let coth_arg = (6.517 * u_raw).sqrt();
    let coth_val = if coth_arg > 10.0 {
        1.0
    } else {
        coth_arg.cosh() / coth_arg.sinh().max(1e-9)
    };
    let delta_u1 = if t_over_h > 0.0 {
        (t_over_h / PI)
            * ep_core::det_ln(1.0 + 4.0 * std::f64::consts::E / (t_over_h * coth_val * coth_val))
    } else {
        0.0
    };
    let delta_ur = 0.5 * (1.0 + 1.0 / (er - 1.0).max(0.0).sqrt().cosh()) * delta_u1;
    let u_1 = (u_raw + delta_u1).max(1e-4);
    let u_r = (u_raw + delta_ur).max(1e-4);
    let z0_air_u1 = 60.0
        * ep_core::det_ln(
            (6.0 + (2.0 * PI - 6.0) * ep_core::det_exp(-(30.666 / u_1).powf(0.7528))) / u_1
                + (1.0 + (2.0 / u_1).powi(2)).sqrt(),
        );
    let z0_air_ur = 60.0
        * ep_core::det_ln(
            (6.0 + (2.0 * PI - 6.0) * ep_core::det_exp(-(30.666 / u_r).powf(0.7528))) / u_r
                + (1.0 + (2.0 / u_r).powi(2)).sqrt(),
        );
    let b = (0.564 * ((er - 0.9) / (er + 3.0)).powf(0.053)).max(0.0);
    let a = 1.0
        + (1.0 / 49.0)
            * ep_core::det_ln((u_r.powi(4) + (u_r / 52.0).powi(2)) / (u_r.powi(4) + 0.432))
        + (1.0 / 18.7) * ep_core::det_ln(1.0 + (u_r / 18.1).powi(3));
    let eps_eff_thin = 0.5 * (er + 1.0) + 0.5 * (er - 1.0) * (1.0 + 10.0 / u_r).powf(-a * b);
    // Hammerstad-Jensen 1980: vacuum impedance uses thick effective width u_1,
    // and effective permittivity reflects air-gap flux around strip sidewalls.
    let eps_eff = (eps_eff_thin * (z0_air_u1 / z0_air_ur).powi(2)).clamp(1.0, er);
    let z0 = z0_air_u1 / eps_eff_thin.sqrt();
    (eps_eff, z0)
}

/// Cohn/Wadell thick-conductor symmetric stripline `(eps_eff, Z0_ohm)`.
pub fn stripline_thick_z0(w_m: f64, b_m: f64, t_m: f64, er: f64) -> (f64, f64) {
    let denom = (b_m - t_m).max(1e-9);
    let w_eff = if (w_m / denom) < 0.35 {
        w_m - (0.35 - w_m / denom).powi(2) * denom
    } else {
        w_m
    };
    let z0 = (60.0 / er.sqrt())
        * ep_core::det_ln(4.0 * b_m / (0.67 * PI * (0.8 * w_eff.max(1e-6) + t_m)));
    (er, z0.max(1.0))
}

/// Coupled microstrip differential impedance `Z_diff = 2 * Z_odd` (Kirschning-Jansen 1984).
pub fn coupled_microstrip_zdiff(w_m: f64, s_m: f64, h_m: f64, t_m: f64, er: f64) -> (f64, f64) {
    let t_over_h = (t_m / h_m).clamp(0.0, 0.5);
    let u_raw = (w_m / h_m).max(1e-4);
    let coth_arg = (6.517 * u_raw).sqrt();
    let coth_val = if coth_arg > 10.0 {
        1.0
    } else {
        coth_arg.cosh() / coth_arg.sinh().max(1e-9)
    };
    let delta_u1 = if t_over_h > 0.0 {
        (t_over_h / PI)
            * ep_core::det_ln(1.0 + 4.0 * std::f64::consts::E / (t_over_h * coth_val * coth_val))
    } else {
        0.0
    };
    let delta_ur = 0.5 * (1.0 + 1.0 / (er - 1.0).max(0.0).sqrt().cosh()) * delta_u1;
    let u = (u_raw + delta_ur).max(1e-4);
    // Keep physical gap g = s/h; sidewall capacitance is added explicitly via c_wall_odd below
    // (narrowing g by delta_u1 as well would double-count the facing conductor sidewalls).
    let g = (s_m / h_m).max(0.05);

    let (eps_eff, z0) = microstrip_thick_z0(w_m, h_m, t_m, er);
    // Kirschning-Jansen 1984 odd-mode effective permittivity & characteristic impedance.
    let a_o = 0.7287 * (eps_eff - 0.5 * (er + 1.0)) * (1.0 - ep_core::det_exp(-0.179 * u));
    let b_o = 0.747 * er / (0.15 + er);
    let c_o = b_o - (b_o - 0.207) * ep_core::det_exp(-0.414 * u);
    let d_o = 0.593 + 0.694 * ep_core::det_exp(-0.562 * u);
    let eps_eff_o =
        (0.5 * (er + 1.0) + a_o - eps_eff) * ep_core::det_exp(-c_o * g.powf(d_o)) + eps_eff;

    let q1 = 0.8695 * u.powf(0.194);
    let q2 = 1.0 + 0.7519 * g + 0.189 * g.powf(2.31);
    let q3 = 0.1975
        + (16.6 + (8.4 / g).powf(6.0)).powf(-0.387)
        + (1.0 / 241.0) * ep_core::det_ln(g.powf(10.0) / (1.0 + (g / 3.4).powf(10.0)));
    let q4 = (2.0 * q1 / q2)
        * (ep_core::det_exp(-g) * u.powf(q3) + (2.0 - ep_core::det_exp(-g)) * u.powf(-q3)).recip();
    let q5 = 1.794 + 1.14 * ep_core::det_ln(1.0 + 0.638 / (g + 0.517 * g.powf(2.43)));
    let q6 = 0.2305
        + (1.0 / 281.3) * ep_core::det_ln(g.powf(10.0) / (1.0 + (g / 5.8).powf(10.0)))
        + (1.0 / 5.1) * ep_core::det_ln(1.0 + 0.598 * g.powf(1.154));
    let q7 = (10.0 + 190.0 * g * g) / (1.0 + 82.3 * g.powf(3.0));
    let q8 = ep_core::det_exp(-6.5 - 0.95 * ep_core::det_ln(g) - (g / 0.15).powf(5.0));
    let q9 = ep_core::det_ln(q7) * (q8 + 1.0 / 16.5);
    let q10 = (1.0 / q2) * (q2 * q4 - q5 * ep_core::det_exp(ep_core::det_ln(u) * q6 * u.powf(-q9)));
    let z_odd_kj = z0 * (eps_eff / eps_eff_o.max(1.0)).sqrt()
        / (1.0 - (z0 / (120.0 * PI)) * eps_eff.sqrt() * q10).max(0.2);
    // First-order odd-mode sidewall capacitance to symmetry plane at s/2 (air gap er=1):
    // Y_odd = c0 * sqrt(C_odd * C0_odd) -> dY = c0 * c_wall_odd * 0.5*(sqrt(er_o) + 1/sqrt(er_o)).
    let s_er = eps_eff_o.max(1.0).sqrt();
    let c_wall_odd = if t_over_h > 0.0 && s_m > 0.0 {
        2.0 * EPS0_F_PER_M * (t_m / s_m)
    } else {
        0.0
    };
    let y_odd = 1.0 / z_odd_kj.max(1.0) + C0_M_PER_S * c_wall_odd * 0.5 * (s_er + 1.0 / s_er);
    (eps_eff_o, 2.0 / y_odd)
}

/// Synthesize trace width (mm) achieving `target_z0_ohm` on microstrip or stripline via bisection.
pub fn synthesize_single_ended_width(
    is_stripline: bool,
    target_z0_ohm: f64,
    h_mm: f64,
    t_mm: f64,
    er: f64,
) -> Result<ImpedanceSynthesisResult, String> {
    if !target_z0_ohm.is_finite()
        || !(10.0..=200.0).contains(&target_z0_ohm)
        || !h_mm.is_finite()
        || h_mm <= 0.0
        || !t_mm.is_finite()
        || t_mm <= 0.0
        || !er.is_finite()
        || er < 1.0
    {
        return Err("invalid impedance synthesis parameters".into());
    }
    let mut lo = 0.01_f64;
    let mut hi = 8.0 * h_mm;
    let eval = |w_mm: f64| {
        if is_stripline {
            stripline_thick_z0(w_mm * 1e-3, (2.0 * h_mm + t_mm) * 1e-3, t_mm * 1e-3, er)
        } else {
            microstrip_thick_z0(w_mm * 1e-3, h_mm * 1e-3, t_mm * 1e-3, er)
        }
    };
    for _ in 0..48 {
        let mid = 0.5 * (lo + hi);
        let (_, z) = eval(mid);
        if z > target_z0_ohm {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let w = 0.5 * (lo + hi);
    let (eps_eff, achieved) = eval(w);
    Ok(ImpedanceSynthesisResult {
        mode: if is_stripline {
            "stripline".into()
        } else {
            "microstrip".into()
        },
        target_ohm: target_z0_ohm,
        achieved_ohm: achieved,
        synthesized_width_mm: w,
        spacing_mm: None,
        eps_eff,
        error_pct: ((achieved - target_z0_ohm).abs() / target_z0_ohm) * 100.0,
    })
}

/// Synthesize trace width (mm) for a coupled differential pair targeting `90 Ω` or `100 Ω`.
pub fn synthesize_diff_pair_width(
    target_z_diff_ohm: f64,
    spacing_mm: f64,
    h_mm: f64,
    t_mm: f64,
    er: f64,
) -> Result<ImpedanceSynthesisResult, String> {
    if !target_z_diff_ohm.is_finite()
        || !(40.0..=200.0).contains(&target_z_diff_ohm)
        || !spacing_mm.is_finite()
        || spacing_mm <= 0.0
        || !h_mm.is_finite()
        || h_mm <= 0.0
    {
        return Err("invalid differential impedance synthesis parameters".into());
    }
    let mut lo = 0.01_f64;
    let mut hi = 8.0 * h_mm;
    for _ in 0..48 {
        let mid = 0.5 * (lo + hi);
        let (_, zd) =
            coupled_microstrip_zdiff(mid * 1e-3, spacing_mm * 1e-3, h_mm * 1e-3, t_mm * 1e-3, er);
        if zd > target_z_diff_ohm {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let w = 0.5 * (lo + hi);
    let (eps_eff, achieved) =
        coupled_microstrip_zdiff(w * 1e-3, spacing_mm * 1e-3, h_mm * 1e-3, t_mm * 1e-3, er);
    Ok(ImpedanceSynthesisResult {
        mode: "diff_microstrip".into(),
        target_ohm: target_z_diff_ohm,
        achieved_ohm: achieved,
        synthesized_width_mm: w,
        spacing_mm: Some(spacing_mm),
        eps_eff,
        error_pct: ((achieved - target_z_diff_ohm).abs() / target_z_diff_ohm) * 100.0,
    })
}

/// Compute via barrel parasitics (`C_via`, `L_via`), quarter-wave stub resonance `f_stub`,
/// and exact swept open-stub notch `S21(f)` response.
pub fn analyze_via_stub(
    stackup: &MultiLayerStackup,
    via: &ViaSpanDef,
    exit_copper_layer: usize,
    z_line_ohm: f64,
    er_eff: f64,
    max_freq_ghz: f64,
    points: usize,
) -> Result<ViaStubAnalysisReport, String> {
    stackup.validate()?;
    let cu_count = stackup.copper_layer_count();
    if exit_copper_layer < via.start_copper_layer || exit_copper_layer > via.end_copper_layer {
        return Err(format!(
            "exit_copper_layer {exit_copper_layer} outside via '{}' span {}..={}",
            via.name, via.start_copper_layer, via.end_copper_layer
        ));
    }
    let active_len_mm = stackup
        .copper_span_height_mm(via.start_copper_layer, exit_copper_layer)?
        .max(0.05);
    let raw_stub_mm = stackup.copper_span_height_mm(exit_copper_layer, via.end_copper_layer)?;
    let stub_len_mm = via
        .backdrill_remaining_stub_mm
        .map_or(raw_stub_mm, |bd| bd.min(raw_stub_mm));

    let h_act_m = active_len_mm * 1e-3;
    let d_m = via.drill_mm * 1e-3;
    let ln_ap = ep_core::det_ln((via.antipad_mm / via.pad_mm).max(1.05));
    let c_via_f = (2.0 * PI * EPS0_F_PER_M * er_eff * h_act_m) / ln_ap;
    let l_via_h = (MU0_H_PER_M * h_act_m / (2.0 * PI))
        * (ep_core::det_ln((4.0 * h_act_m / d_m).max(1.1)) + 1.0);

    // Effective open-stub transmission-line impedance (coaxial drill-in-antipad approximation).
    let z_stub_ohm =
        (60.0 / er_eff.sqrt()) * ep_core::det_ln((via.antipad_mm / via.drill_mm).max(1.1));
    let f_stub_analytic_ghz = if stub_len_mm > 1e-4 {
        (C0_M_PER_S / (4.0 * (stub_len_mm * 1e-3) * er_eff.sqrt())) * 1e-9
    } else {
        f64::INFINITY
    };

    let n_pts = points.max(16);
    let mut sweep_freqs_ghz = Vec::with_capacity(n_pts);
    let mut sweep_s21_db = Vec::with_capacity(n_pts);
    let mut f_notch_s21_ghz = max_freq_ghz;
    let mut notch_s21_db = 0.0_f64;

    for i in 1..=n_pts {
        let f_ghz = max_freq_ghz * (i as f64) / (n_pts as f64);
        let f_hz = f_ghz * 1e9;
        let omega = 2.0 * PI * f_hz;
        // Shunt admittance of open-circuited stub: Y_stub = j * tan(beta * L_stub) / Z_stub.
        let stub_loss_alpha = 0.04 * f_ghz; // mild loss keeps notch finite yet deep
        let beta_l = omega * (stub_len_mm * 1e-3) * er_eff.sqrt() / C0_M_PER_S;
        let (re_t, im_t) = complex_tanh_re_im(stub_loss_alpha * stub_len_mm * 1e-3, beta_l);
        // Shunt admittance Y = Y0_stub * tanh(gamma * L)
        let y_re = re_t / z_stub_ohm.max(1.0);
        let y_im = im_t / z_stub_ohm.max(1.0);
        // Shunt insertion loss: S21 = 2 / (2 + Z_line * Y_stub)
        let dr = 2.0 + z_line_ohm * y_re;
        let di = z_line_ohm * y_im;
        let s21_mag = 2.0 / dr.hypot(di).max(1e-12);
        let s21_db = 20.0 * s21_mag.max(1e-9).log10();
        if s21_db < notch_s21_db {
            notch_s21_db = s21_db;
            f_notch_s21_ghz = f_ghz;
        }
        sweep_freqs_ghz.push(f_ghz);
        sweep_s21_db.push(s21_db);
    }
    let _ = cu_count;

    Ok(ViaStubAnalysisReport {
        via_name: via.name.clone(),
        active_len_mm,
        stub_len_mm,
        c_via_pf: c_via_f * 1e12,
        l_via_nh: l_via_h * 1e9,
        z_stub_ohm,
        f_stub_analytic_ghz,
        f_notch_s21_ghz,
        notch_s21_db,
        sweep_freqs_ghz,
        sweep_s21_db,
    })
}

fn complex_tanh_re_im(a: f64, b: f64) -> (f64, f64) {
    let sh_r = a.sinh() * b.cos();
    let sh_i = a.cosh() * b.sin();
    let ch_r = a.cosh() * b.cos();
    let ch_i = a.sinh() * b.sin();
    let denom = (ch_r * ch_r + ch_i * ch_i).max(1e-30);
    (
        (sh_r * ch_r + sh_i * ch_i) / denom,
        (sh_i * ch_r - sh_r * ch_i) / denom,
    )
}
