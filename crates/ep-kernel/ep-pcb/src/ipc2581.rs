//! TODO V3-064 — IPC-2581B Unified XML Manufacturing/Assembly/Stackup Exporter & Validator.
//!
//! Pure-Rust, zero external dependencies, deterministic `BTreeMap`/`BTreeSet` output,
//! wasm32-compatible, `#![forbid(unsafe_code)]`.

use crate::footprints::{PadKind, PadShape};
use crate::manufacturing::{BoardCutoutRect, BoardSlot, PcbAssembly};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ipc2581ExportOptions {
    pub revision: String,
    pub part_name: String,
    pub layer_names: Vec<String>,
    pub cutouts: Vec<BoardCutoutRect>,
    pub slots: Vec<BoardSlot>,
    pub component_heights_mm: BTreeMap<String, f64>,
}

impl Ipc2581ExportOptions {
    pub fn from_assembly(assembly: &PcbAssembly) -> Self {
        let count = (assembly.board.stackup.layer_count as usize).max(2);
        let layer_names = default_copper_layer_names(count);
        Self {
            revision: "B".into(),
            part_name: assembly.board.name.clone(),
            layer_names,
            cutouts: Vec::new(),
            slots: Vec::new(),
            component_heights_mm: BTreeMap::new(),
        }
    }
}

pub fn default_copper_layer_names(count: usize) -> Vec<String> {
    let n = count.clamp(2, 16);
    let mut out = Vec::with_capacity(n);
    out.push("F.Cu".to_string());
    for i in 1..(n - 1) {
        out.push(format!("In{i}.Cu"));
    }
    out.push("B.Cu".to_string());
    out
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

fn fmt_coord(v: f64) -> Result<String, String> {
    if !v.is_finite() {
        return Err(format!("non-finite IPC-2581 coordinate: {v}"));
    }
    Ok(format!("{v:.6}"))
}

/// Emit a well-formed IPC-2581B unified XML manufacturing, assembly, and stackup archive.
pub fn export_ipc2581_xml(
    assembly: &PcbAssembly,
    opts: &Ipc2581ExportOptions,
) -> Result<String, String> {
    if opts.layer_names.len() < 2 || opts.layer_names.len() > 16 {
        return Err(format!(
            "IPC-2581 layer count must be in 2..=16 (got {})",
            opts.layer_names.len()
        ));
    }
    let bw = assembly.board.width_mm;
    let bh = assembly.board.height_mm;
    let bt = assembly.board.stackup.board_thickness_mm;
    if ![bw, bh, bt].iter().all(|v| v.is_finite() && *v > 0.0) {
        return Err("invalid board dimensions for IPC-2581 export".into());
    }
    let cu_outer_mm = (assembly.board.stackup.outer_copper_um * 1e-3).max(0.0175);
    let cu_inner_mm = (assembly.board.stackup.inner_copper_um * 1e-3).max(0.0175);
    let n_cu = opts.layer_names.len();
    let n_diel = n_cu - 1;
    let total_cu =
        2.0 * cu_outer_mm + ((n_cu.saturating_sub(2)) as f64) * cu_inner_mm.max(cu_outer_mm);
    let diel_mm = ((bt - total_cu) / (n_diel as f64)).max(0.05);

    // Collect deterministic set of nets.
    let mut nets: BTreeSet<String> = BTreeSet::new();
    for seg in &assembly.board.segments {
        if !seg.net.trim().is_empty() {
            nets.insert(seg.net.clone());
        }
    }
    for v in &assembly.board.vias {
        if !v.net.trim().is_empty() {
            nets.insert(v.net.clone());
        }
    }
    for fp in &assembly.footprints {
        for net in fp.pin_nets.values() {
            if !net.trim().is_empty() {
                nets.insert(net.clone());
            }
        }
    }
    if nets.is_empty() {
        nets.insert("UNCONNECTED".into());
    }

    let mut out = String::with_capacity(8192);
    let rev = xml_escape(&opts.revision);
    let part = xml_escape(&opts.part_name);
    let _ = writeln!(out, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(out, r#"<IPC-2581 revision="{rev}">"#);
    let _ = writeln!(out, r#"  <Content roleRef="Owner">"#);
    let _ = writeln!(out, r#"    <FunctionMode mode="ASSEMBLY"/>"#);
    let _ = writeln!(out, r#"    <FunctionMode mode="FABRICATION"/>"#);
    for lyr in &opts.layer_names {
        let _ = writeln!(out, r#"    <LayerRef name="{}"/>"#, xml_escape(lyr));
    }
    let _ = writeln!(out, r#"    <BomRef name="{part}_BOM"/>"#);
    let _ = writeln!(out, r#"  </Content>"#);
    let _ = writeln!(out, r#"  <LogisticHeader>"#);
    let _ = writeln!(
        out,
        r#"    <Role id="Owner" description="Electrophysics Lab Sovereign PCB Engine"/>"#
    );
    let _ = writeln!(
        out,
        r#"    <Enterprise id="EP-LAB" name="ElectrophysicsLab"/>"#
    );
    let _ = writeln!(out, r#"  </LogisticHeader>"#);

    // BOM section grouped deterministically.
    let mut bom_groups: BTreeMap<(String, String, String), Vec<String>> = BTreeMap::new();
    for fp in &assembly.footprints {
        bom_groups
            .entry((
                fp.value.clone(),
                fp.package.canonical_name(),
                fp.mpn.clone(),
            ))
            .or_default()
            .push(fp.refdes.clone());
    }
    let _ = writeln!(out, r#"  <Bom name="{part}_BOM">"#);
    let _ = writeln!(out, r#"    <BomHeader assembly="{part}" revision="1"/>"#);
    for ((val, pkg, mpn), mut refs) in bom_groups {
        refs.sort();
        let _ = writeln!(
            out,
            r#"    <BomItem OEMDesignNumberRef="{}" quantity="{}" category="{}" description="{}">"#,
            xml_escape(&mpn),
            refs.len(),
            xml_escape(&pkg),
            xml_escape(&val)
        );
        for r in refs {
            let _ = writeln!(out, r#"      <RefDes name="{}"/>"#, xml_escape(&r));
        }
        let _ = writeln!(out, r#"    </BomItem>"#);
    }
    let _ = writeln!(out, r#"  </Bom>"#);

    // ECAD section: CadHeader + CadData (Layers, Stackup, Step).
    let _ = writeln!(out, r#"  <Ecad name="{part}">"#);
    let _ = writeln!(out, r#"    <CadHeader units="MILLIMETER">"#);
    let _ = writeln!(
        out,
        r#"      <Spec name="BASE_SUBSTRATE" er="{:.4}" tanDelta="{:.5}"/>"#,
        assembly.board.stackup.er, assembly.board.stackup.tan_delta
    );
    let _ = writeln!(out, r#"    </CadHeader>"#);
    let _ = writeln!(out, r#"    <CadData>"#);

    // Layer definitions (copper + dielectric).
    let mut stackup_entries: Vec<(String, f64)> = Vec::with_capacity(n_cu + n_diel);
    for (idx, lyr) in opts.layer_names.iter().enumerate() {
        let side = if idx == 0 {
            "TOP"
        } else if idx + 1 == n_cu {
            "BOTTOM"
        } else {
            "INTERNAL"
        };
        let t_mm = if idx == 0 || idx + 1 == n_cu {
            cu_outer_mm
        } else {
            cu_inner_mm
        };
        let _ = writeln!(
            out,
            r#"      <Layer name="{}" layerFunction="CONDUCTOR" side="{side}" polarity="POSITIVE"/>"#,
            xml_escape(lyr)
        );
        stackup_entries.push((lyr.clone(), t_mm));
        if idx < n_diel {
            let d_name = format!("DIEL_{}", idx + 1);
            let _ = writeln!(
                out,
                r#"      <Layer name="{d_name}" layerFunction="DIELCORE" side="INTERNAL" polarity="POSITIVE"/>"#
            );
            stackup_entries.push((d_name, diel_mm));
        }
    }

    let _ = writeln!(out, r#"      <Stackup name="{part}_STACKUP">"#);
    let _ = writeln!(
        out,
        r#"        <StackupGroup name="CORE_GROUP" thickness="{}">"#,
        fmt_coord(bt)?
    );
    for (l_name, thick) in &stackup_entries {
        let _ = writeln!(
            out,
            r#"          <StackupLayer layerOrGroupRef="{}" thickness="{}"/>"#,
            xml_escape(l_name),
            fmt_coord(*thick)?
        );
    }
    let _ = writeln!(out, r#"        </StackupGroup>"#);
    let _ = writeln!(out, r#"      </Stackup>"#);

    let _ = writeln!(out, r#"      <Step name="{part}_STEP">"#);
    let _ = writeln!(out, r#"        <Datum x="0.000000" y="0.000000"/>"#);
    let _ = writeln!(out, r#"        <Profile>"#);
    let _ = writeln!(out, r#"          <Polygon>"#);
    let _ = writeln!(out, r#"            <PolyBegin x="0.000000" y="0.000000"/>"#);
    let _ = writeln!(
        out,
        r#"            <PolyStepSegment x="{}" y="0.000000"/>"#,
        fmt_coord(bw)?
    );
    let _ = writeln!(
        out,
        r#"            <PolyStepSegment x="{}" y="{}"/>"#,
        fmt_coord(bw)?,
        fmt_coord(bh)?
    );
    let _ = writeln!(
        out,
        r#"            <PolyStepSegment x="0.000000" y="{}"/>"#,
        fmt_coord(bh)?
    );
    let _ = writeln!(
        out,
        r#"            <PolyStepSegment x="0.000000" y="0.000000"/>"#
    );
    let _ = writeln!(out, r#"          </Polygon>"#);
    let _ = writeln!(out, r#"        </Profile>"#);

    // Internal cutouts.
    for c in &opts.cutouts {
        let _ = writeln!(out, r#"        <Cutout id="{}">"#, xml_escape(&c.id));
        let _ = writeln!(out, r#"          <Polygon>"#);
        let _ = writeln!(
            out,
            r#"            <PolyBegin x="{}" y="{}"/>"#,
            fmt_coord(c.x0_mm)?,
            fmt_coord(c.y0_mm)?
        );
        let _ = writeln!(
            out,
            r#"            <PolyStepSegment x="{}" y="{}"/>"#,
            fmt_coord(c.x1_mm)?,
            fmt_coord(c.y0_mm)?
        );
        let _ = writeln!(
            out,
            r#"            <PolyStepSegment x="{}" y="{}"/>"#,
            fmt_coord(c.x1_mm)?,
            fmt_coord(c.y1_mm)?
        );
        let _ = writeln!(
            out,
            r#"            <PolyStepSegment x="{}" y="{}"/>"#,
            fmt_coord(c.x0_mm)?,
            fmt_coord(c.y1_mm)?
        );
        let _ = writeln!(
            out,
            r#"            <PolyStepSegment x="{}" y="{}"/>"#,
            fmt_coord(c.x0_mm)?,
            fmt_coord(c.y0_mm)?
        );
        let _ = writeln!(out, r#"          </Polygon>"#);
        let _ = writeln!(out, r#"        </Cutout>"#);
    }

    // Packages (unique by canonical name).
    let mut pkgs: BTreeMap<String, (f64, f64, f64)> = BTreeMap::new();
    for fp in &assembly.footprints {
        let h = opts
            .component_heights_mm
            .get(&fp.refdes)
            .copied()
            .unwrap_or(1.6);
        pkgs.entry(fp.package.canonical_name()).or_insert((
            fp.courtyard_w_mm,
            fp.courtyard_h_mm,
            h,
        ));
    }
    for (name, (cw, ch, h)) in &pkgs {
        let _ = writeln!(
            out,
            r#"        <Package name="{}" type="DISCRETE" width="{}" length="{}" height="{}"/>"#,
            xml_escape(name),
            fmt_coord(*cw)?,
            fmt_coord(*ch)?,
            fmt_coord(*h)?
        );
    }

    // Components.
    for fp in &assembly.footprints {
        let layer_ref = if fp.bottom_side {
            opts.layer_names
                .last()
                .map(String::as_str)
                .unwrap_or("B.Cu")
        } else {
            opts.layer_names
                .first()
                .map(String::as_str)
                .unwrap_or("F.Cu")
        };
        let height_mm = opts
            .component_heights_mm
            .get(&fp.refdes)
            .copied()
            .unwrap_or(1.6);
        let _ = writeln!(
            out,
            r#"        <Component refDes="{}" packageRef="{}" layerRef="{}" mountType="{}" height="{}">"#,
            xml_escape(&fp.refdes),
            xml_escape(&fp.package.canonical_name()),
            xml_escape(layer_ref),
            fp.package.mount_type(),
            fmt_coord(height_mm)?
        );
        let _ = writeln!(
            out,
            r#"          <Location x="{}" y="{}"/>"#,
            fmt_coord(fp.x_mm)?,
            fmt_coord(fp.y_mm)?
        );
        let _ = writeln!(
            out,
            r#"          <Xform rotation="{}"/>"#,
            fmt_coord(fp.rotation_deg.rem_euclid(360.0))?
        );
        let _ = writeln!(out, r#"        </Component>"#);
    }

    // Logical net definitions.
    for net in &nets {
        let _ = writeln!(out, r#"        <LogicalNet name="{}"/>"#, xml_escape(net));
    }

    // Layer features per copper layer.
    for (idx, lyr_name) in opts.layer_names.iter().enumerate() {
        let _ = writeln!(
            out,
            r#"        <LayerFeature layerRef="{}">"#,
            xml_escape(lyr_name)
        );
        for seg in &assembly.board.segments {
            if seg.layer.kicad_name() == lyr_name {
                let net_ref = if seg.net.trim().is_empty() {
                    "UNCONNECTED"
                } else {
                    seg.net.as_str()
                };
                let _ = writeln!(out, r#"          <Set net="{}">"#, xml_escape(net_ref));
                let _ = writeln!(
                    out,
                    r#"            <Line startX="{}" startY="{}" endX="{}" endY="{}" lineWidth="{}"/>"#,
                    fmt_coord(seg.x1_mm)?,
                    fmt_coord(seg.y1_mm)?,
                    fmt_coord(seg.x2_mm)?,
                    fmt_coord(seg.y2_mm)?,
                    fmt_coord(seg.width_mm)?
                );
                let _ = writeln!(out, r#"          </Set>"#);
            }
        }
        // Emit component pads belonging to this layer.
        for fp in &assembly.footprints {
            for pad in fp.absolute_pads() {
                let matches_layer = match (idx, idx + 1 == n_cu) {
                    (0, _) => !pad.bottom_side || pad.kind == PadKind::ThroughHole,
                    (_, true) => pad.bottom_side || pad.kind == PadKind::ThroughHole,
                    _ => pad.kind == PadKind::ThroughHole,
                };
                if matches_layer {
                    let net_ref = if pad.net.trim().is_empty() {
                        "UNCONNECTED"
                    } else {
                        pad.net.as_str()
                    };
                    let shape_str = match pad.shape {
                        PadShape::Circle => "CIRCLE",
                        PadShape::Rect => "RECT",
                        PadShape::Oval => "OVAL",
                    };
                    let _ = writeln!(out, r#"          <Set net="{}">"#, xml_escape(net_ref));
                    let _ = writeln!(
                        out,
                        r#"            <Pad padstackDefRef="{}_{}" x="{}" y="{}" width="{}" height="{}"/>"#,
                        xml_escape(&fp.refdes),
                        shape_str,
                        fmt_coord(pad.x_mm)?,
                        fmt_coord(pad.y_mm)?,
                        fmt_coord(pad.width_mm)?,
                        fmt_coord(pad.height_mm)?
                    );
                    let _ = writeln!(out, r#"          </Set>"#);
                }
            }
        }
        let _ = writeln!(out, r#"        </LayerFeature>"#);
    }

    // Holes: vias + THT pads + routed slots.
    for v in &assembly.board.vias {
        let _ = writeln!(
            out,
            r#"        <Hole name="{}" diameter="{}" platingStatus="PLATED" x="{}" y="{}"/>"#,
            xml_escape(&v.id),
            fmt_coord(v.drill_mm)?,
            fmt_coord(v.x_mm)?,
            fmt_coord(v.y_mm)?
        );
    }
    for fp in &assembly.footprints {
        for pad in fp.absolute_pads() {
            if pad.kind == PadKind::ThroughHole && pad.drill_mm > 0.0 {
                let _ = writeln!(
                    out,
                    r#"        <Hole name="{}_{}" diameter="{}" platingStatus="PLATED" x="{}" y="{}"/>"#,
                    xml_escape(&fp.refdes),
                    xml_escape(&pad.pin),
                    fmt_coord(pad.drill_mm)?,
                    fmt_coord(pad.x_mm)?,
                    fmt_coord(pad.y_mm)?
                );
            }
        }
    }
    for s in &opts.slots {
        let status = if s.plated { "PLATED" } else { "NONPLATED" };
        let _ = writeln!(
            out,
            r#"        <Hole name="{}" diameter="{}" platingStatus="{status}" x="{}" y="{}" endX="{}" endY="{}"/>"#,
            xml_escape(&s.id),
            fmt_coord(s.width_mm)?,
            fmt_coord(s.x1_mm)?,
            fmt_coord(s.y1_mm)?,
            fmt_coord(s.x2_mm)?,
            fmt_coord(s.y2_mm)?
        );
    }

    let _ = writeln!(out, r#"      </Step>"#);
    let _ = writeln!(out, r#"    </CadData>"#);
    let _ = writeln!(out, r#"  </Ecad>"#);
    let _ = writeln!(out, r#"</IPC-2581>"#);
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ipc2581ValidationReport {
    pub revision: String,
    pub layer_count: usize,
    pub stackup_layer_count: usize,
    pub net_count: usize,
    pub component_count: usize,
    pub hole_count: usize,
    pub cutout_count: usize,
    pub tag_count: usize,
}

fn parse_xml_attrs(raw: &str) -> Result<BTreeMap<String, String>, String> {
    let mut attrs = BTreeMap::new();
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let k_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let key = raw[k_start..i].to_string();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            return Err(format!("malformed XML attribute '{key}' missing '='"));
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'"' {
            return Err(format!("XML attribute '{key}' missing opening quote"));
        }
        i += 1;
        let v_start = i;
        while i < bytes.len() && bytes[i] != b'"' {
            i += 1;
        }
        if i >= bytes.len() {
            return Err(format!("XML attribute '{key}' missing closing quote"));
        }
        let val = raw[v_start..i].to_string();
        i += 1;
        attrs.insert(key, val);
    }
    Ok(attrs)
}

/// Structural IPC-2581B XML validator: enforces balanced tag nesting, required sections,
/// stackup-to-layer consistency, net/pad reference integrity, and finite coordinates.
pub fn validate_ipc2581_xml(xml: &str) -> Result<Ipc2581ValidationReport, String> {
    let mut stack: Vec<String> = Vec::new();
    let mut seen_tags: BTreeSet<String> = BTreeSet::new();
    let mut defined_layers: BTreeSet<String> = BTreeSet::new();
    let mut stackup_refs: Vec<String> = Vec::new();
    let mut logical_nets: BTreeSet<String> = BTreeSet::new();
    let mut feature_nets: Vec<String> = Vec::new();
    let mut revision = String::new();
    let mut component_count = 0usize;
    let mut hole_count = 0usize;
    let mut cutout_count = 0usize;
    let mut tag_count = 0usize;

    let mut rest = xml;
    while let Some(lt) = rest.find('<') {
        let after_lt = &rest[lt + 1..];
        let Some(gt) = after_lt.find('>') else {
            return Err("unclosed XML '<' tag".into());
        };
        let token = after_lt[..gt].trim();
        rest = &after_lt[gt + 1..];
        if token.is_empty() {
            return Err("empty XML tag '<>'".into());
        }
        if token.starts_with('?') && token.ends_with('?') {
            continue;
        }
        if token.starts_with("!--") && token.ends_with("--") {
            continue;
        }
        if let Some(close_name) = token.strip_prefix('/') {
            let close_name = close_name.trim();
            let Some(expected) = stack.pop() else {
                return Err(format!("unexpected closing XML tag '</{close_name}>'"));
            };
            if expected != close_name {
                return Err(format!(
                    "mismatched XML closing tag: expected '</{expected}>', got '</{close_name}>'"
                ));
            }
            continue;
        }

        let (body, self_closing) = if let Some(b) = token.strip_suffix('/') {
            (b.trim(), true)
        } else {
            (token, false)
        };
        let (tag_name, attr_raw) = match body.find(|c: char| c.is_ascii_whitespace()) {
            Some(pos) => (&body[..pos], body[pos..].trim()),
            None => (body, ""),
        };
        let attrs = parse_xml_attrs(attr_raw)?;
        tag_count += 1;
        seen_tags.insert(tag_name.to_string());

        // Validate all numeric coordinate/dimension attributes are non-empty and finite.
        for key in [
            "x",
            "y",
            "startX",
            "startY",
            "endX",
            "endY",
            "width",
            "height",
            "length",
            "thickness",
            "diameter",
            "lineWidth",
            "rotation",
        ] {
            if let Some(val) = attrs.get(key) {
                let n = val
                    .parse::<f64>()
                    .map_err(|_| format!("invalid numeric IPC-2581 attr {key}='{val}'"))?;
                if !n.is_finite() {
                    return Err(format!("non-finite IPC-2581 attr {key}='{val}'"));
                }
            }
        }

        match tag_name {
            "IPC-2581" => {
                revision = attrs.get("revision").cloned().unwrap_or_default();
                if revision != "B" {
                    return Err(format!(
                        "expected IPC-2581 revision=\"B\", got '{revision}'"
                    ));
                }
            }
            "Layer" => {
                let name = attrs.get("name").cloned().unwrap_or_default();
                if name.is_empty() {
                    return Err("IPC-2581 <Layer> missing name".into());
                }
                defined_layers.insert(name);
            }
            "StackupLayer" => {
                let lref = attrs.get("layerOrGroupRef").cloned().unwrap_or_default();
                if lref.is_empty() {
                    return Err("IPC-2581 <StackupLayer> missing layerOrGroupRef".into());
                }
                stackup_refs.push(lref);
            }
            "LogicalNet" => {
                let net = attrs.get("name").cloned().unwrap_or_default();
                if net.is_empty() {
                    return Err("IPC-2581 <LogicalNet> missing name".into());
                }
                logical_nets.insert(net);
            }
            "Set" => {
                if let Some(net) = attrs.get("net") {
                    feature_nets.push(net.clone());
                }
            }
            "Component" => component_count += 1,
            "Hole" => hole_count += 1,
            "Cutout" => cutout_count += 1,
            _ => {}
        }

        if !self_closing {
            stack.push(tag_name.to_string());
        }
    }

    if !stack.is_empty() {
        return Err(format!("unclosed IPC-2581 XML tags at EOF: {:?}", stack));
    }

    for req in [
        "IPC-2581",
        "Content",
        "LogisticHeader",
        "Bom",
        "Ecad",
        "CadHeader",
        "CadData",
        "Layer",
        "Stackup",
        "Step",
        "Profile",
    ] {
        if !seen_tags.contains(req) {
            return Err(format!("missing required IPC-2581B section <{req}>"));
        }
    }

    for lref in &stackup_refs {
        if !defined_layers.contains(lref) {
            return Err(format!(
                "IPC-2581 stackup references undefined layer '{lref}'"
            ));
        }
    }
    for net in &feature_nets {
        if net.is_empty() || !logical_nets.contains(net) {
            return Err(format!(
                "IPC-2581 LayerFeature references undefined LogicalNet '{net}'"
            ));
        }
    }

    Ok(Ipc2581ValidationReport {
        revision,
        layer_count: defined_layers.len(),
        stackup_layer_count: stackup_refs.len(),
        net_count: logical_nets.len(),
        component_count,
        hole_count,
        cutout_count,
        tag_count,
    })
}
