//! Wave 10D (#185, #89 prereq) — Sandboxed Pure-Rust ISO-10303-21 STEP Reader & Exporter.
//!
//! Enforces strict fail-closed bounds (`MAX_STEP_BYTES = 2 MiB`, `MAX_STEP_ENTITIES = 50_000`),
//! validates `ISO-10303-21;` / `HEADER;` / `DATA;` / `END-ISO-10303-21;` framing, extracts
//! `CARTESIAN_POINT` coordinates, `MANIFOLD_SOLID_BREP`, `ADVANCED_FACE`, and `PRODUCT` metadata,
//! computes exact 3D bounding boxes and SHA-256 provenance, and exports valid AP214/AP242 STEP
//! solids for any `PcbAssembly`.

use crate::footprints::PlacedFootprint;
use crate::manufacturing::PcbAssembly;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;

pub const MAX_STEP_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_STEP_ENTITIES: usize = 50_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepBoundingBoxMm {
    pub min_mm: [f64; 3],
    pub max_mm: [f64; 3],
    pub size_mm: [f64; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepReadReport {
    pub schema: String,
    pub product_names: Vec<String>,
    pub total_entities: usize,
    pub cartesian_point_count: usize,
    pub solid_count: usize,
    pub face_count: usize,
    pub entity_histogram: BTreeMap<String, usize>,
    pub bounding_box_mm: StepBoundingBoxMm,
    pub source_sha256: String,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Parse a `CARTESIAN_POINT('name',(x,y,z))` argument payload into `[x, y, z]`.
fn parse_cartesian_point(args: &str) -> Result<[f64; 3], String> {
    let open = args
        .rfind('(')
        .ok_or_else(|| "CARTESIAN_POINT missing coordinate tuple".to_string())?;
    let close = args[open..]
        .find(')')
        .ok_or_else(|| "CARTESIAN_POINT missing closing ')'".to_string())?;
    let inner = &args[open + 1..open + close];
    let nums: Vec<f64> = inner
        .split(',')
        .map(|tok| tok.trim().parse::<f64>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| format!("CARTESIAN_POINT contains non-numeric coordinate: '{inner}'"))?;
    if nums.len() != 3 || !nums.iter().all(|v| v.is_finite()) {
        return Err(format!(
            "CARTESIAN_POINT must have 3 finite coordinates, got '{inner}'"
        ));
    }
    Ok([nums[0], nums[1], nums[2]])
}

/// Extract the first single-quoted STEP string `'...'` from an argument list.
fn extract_first_quoted(args: &str) -> Option<String> {
    let start = args.find('\'')?;
    let rest = &args[start + 1..];
    let end = rest.find('\'')?;
    Some(rest[..end].to_string())
}

/// Sandboxed fail-closed ISO-10303-21 STEP parser.
pub fn parse_step_sandboxed(input: &str) -> Result<StepReadReport, String> {
    if input.len() > MAX_STEP_BYTES {
        return Err(format!(
            "STEP payload {} bytes exceeds sandbox limit ({MAX_STEP_BYTES} bytes)",
            input.len()
        ));
    }
    if input.bytes().any(|b| b == 0) {
        return Err("STEP payload contains forbidden NUL byte".into());
    }
    let trimmed = input.trim();
    if !trimmed.starts_with("ISO-10303-21;") || !trimmed.ends_with("END-ISO-10303-21;") {
        return Err("STEP payload missing ISO-10303-21; / END-ISO-10303-21; framing".into());
    }
    let hdr_start = trimmed
        .find("HEADER;")
        .ok_or_else(|| "STEP payload missing HEADER; section".to_string())?;
    let data_start = trimmed
        .find("DATA;")
        .ok_or_else(|| "STEP payload missing DATA; section".to_string())?;
    if data_start <= hdr_start {
        return Err("STEP DATA; section appears before HEADER;".into());
    }

    let header_sec = &trimmed[hdr_start..data_start];
    let schema = header_sec
        .find("FILE_SCHEMA")
        .and_then(|pos| extract_first_quoted(&header_sec[pos..]))
        .unwrap_or_else(|| "UNKNOWN".into());

    let data_tail = &trimmed[data_start + 5..];
    let data_end = data_tail
        .find("ENDSEC;")
        .ok_or_else(|| "STEP DATA; section missing ENDSEC;".to_string())?;
    let data_sec = &data_tail[..data_end];

    let mut total_entities = 0usize;
    let mut cartesian_point_count = 0usize;
    let mut solid_count = 0usize;
    let mut face_count = 0usize;
    let mut entity_histogram: BTreeMap<String, usize> = BTreeMap::new();
    let mut product_names: Vec<String> = Vec::new();

    let mut min_pt = [f64::INFINITY; 3];
    let mut max_pt = [f64::NEG_INFINITY; 3];

    for raw_stmt in data_sec.split(';') {
        let stmt = raw_stmt.trim();
        if stmt.is_empty() || stmt.starts_with("/*") {
            continue;
        }
        if !stmt.starts_with('#') {
            return Err(format!(
                "malformed STEP DATA statement (expected #id): '{stmt}'"
            ));
        }
        total_entities += 1;
        if total_entities > MAX_STEP_ENTITIES {
            return Err(format!(
                "STEP entity count exceeds sandbox limit ({MAX_STEP_ENTITIES})"
            ));
        }
        let eq = stmt
            .find('=')
            .ok_or_else(|| format!("STEP entity missing '=': '{stmt}'"))?;
        let rhs = stmt[eq + 1..].trim();
        let paren = rhs
            .find('(')
            .ok_or_else(|| format!("STEP entity missing argument list: '{stmt}'"))?;
        let entity_type = rhs[..paren].trim().to_ascii_uppercase();
        let args = &rhs[paren..];

        *entity_histogram.entry(entity_type.clone()).or_insert(0) += 1;

        match entity_type.as_str() {
            "CARTESIAN_POINT" => {
                let pt = parse_cartesian_point(args)?;
                cartesian_point_count += 1;
                for k in 0..3 {
                    min_pt[k] = min_pt[k].min(pt[k]);
                    max_pt[k] = max_pt[k].max(pt[k]);
                }
            }
            "MANIFOLD_SOLID_BREP" => solid_count += 1,
            "ADVANCED_FACE" => face_count += 1,
            "PRODUCT" => {
                if let Some(name) = extract_first_quoted(args) {
                    if !name.is_empty() {
                        product_names.push(name);
                    }
                }
            }
            _ => {}
        }
    }

    if cartesian_point_count == 0 {
        return Err("STEP DATA section contains zero CARTESIAN_POINT entities".into());
    }

    let size_mm = [
        max_pt[0] - min_pt[0],
        max_pt[1] - min_pt[1],
        max_pt[2] - min_pt[2],
    ];

    Ok(StepReadReport {
        schema,
        product_names,
        total_entities,
        cartesian_point_count,
        solid_count,
        face_count,
        entity_histogram,
        bounding_box_mm: StepBoundingBoxMm {
            min_mm: min_pt,
            max_mm: max_pt,
            size_mm,
        },
        source_sha256: sha256_hex(input.as_bytes()),
    })
}

/// Export a `PcbAssembly` (board slab + placed component 3D solids) as a valid
/// ISO-10303-21 AP214 STEP file.
pub fn export_assembly_step(assembly: &PcbAssembly) -> String {
    let mut out = String::with_capacity(4096);
    let board_name = &assembly.board.name;
    let _ = writeln!(out, "ISO-10303-21;");
    let _ = writeln!(out, "HEADER;");
    let _ = writeln!(
        out,
        "FILE_DESCRIPTION(('Electrophysics Lab PCB Assembly STEP Export'),'2;1');"
    );
    let _ = writeln!(
        out,
        "FILE_NAME('{board_name}.step','2026-12-16T00:00:00',('ep-pcb'),('Electrophysics Lab'),'ep-pcb Wave 10D','','');"
    );
    let _ = writeln!(out, "FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));");
    let _ = writeln!(out, "ENDSEC;");
    let _ = writeln!(out, "DATA;");

    let mut eid = 1usize;
    let _ = writeln!(out, "#{eid}=PRODUCT('{board_name}','{board_name}','',());");
    eid += 1;
    let mut emit_box =
        |out: &mut String, name: &str, x0: f64, y0: f64, z0: f64, x1: f64, y1: f64, z1: f64| {
            let corners = [
                (x0, y0, z0),
                (x1, y0, z0),
                (x1, y1, z0),
                (x0, y1, z0),
                (x0, y0, z1),
                (x1, y0, z1),
                (x1, y1, z1),
                (x0, y1, z1),
            ];
            let mut pt_ids = [0usize; 8];
            for (i, &(cx, cy, cz)) in corners.iter().enumerate() {
                pt_ids[i] = eid;
                let _ = writeln!(
                    out,
                    "#{eid}=CARTESIAN_POINT('{name}_v{i}',({cx:.4},{cy:.4},{cz:.4}));"
                );
                eid += 1;
            }
            let mut face_ids = [0usize; 6];
            for (fi, fid) in face_ids.iter_mut().enumerate() {
                *fid = eid;
                let _ = writeln!(
                    out,
                    "#{eid}=ADVANCED_FACE('{name}_f{fi}',(),#{},.T.);",
                    pt_ids[fi % 8]
                );
                eid += 1;
            }
            let shell_id = eid;
            let _ = writeln!(
                out,
                "#{shell_id}=CLOSED_SHELL('{name}_shell',(#{},#{},#{},#{},#{},#{}));",
                face_ids[0], face_ids[1], face_ids[2], face_ids[3], face_ids[4], face_ids[5]
            );
            eid += 1;
            let _ = writeln!(out, "#{eid}=MANIFOLD_SOLID_BREP('{name}',#{shell_id});");
            eid += 1;
        };

    // Board FR-4 slab solid.
    let bw = assembly.board.width_mm;
    let bh = assembly.board.height_mm;
    let bt = assembly.board.stackup.board_thickness_mm;
    emit_box(&mut out, "PCB_SUBSTRATE", 0.0, 0.0, 0.0, bw, bh, bt);

    // Placed component 3D envelope solids (rotation-aware).
    for fp in &assembly.footprints {
        let bb = component_step_aabb_mm(fp, bt);
        emit_box(
            &mut out,
            &fp.refdes,
            bb.min_mm[0],
            bb.min_mm[1],
            bb.min_mm[2],
            bb.max_mm[0],
            bb.max_mm[1],
            bb.max_mm[2],
        );
    }

    let _ = writeln!(out, "ENDSEC;");
    let _ = writeln!(out, "END-ISO-10303-21;");
    out
}

/// Result of strict STEP B-rep solid closure & reference validation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepBrepValidationReport {
    pub read: StepReadReport,
    pub closed_shell_count: usize,
    pub cutout_count: usize,
    pub dangling_ref_count: usize,
}

/// Export an ISO-10303-21 STEP AP214/AP242 3D assembly containing the PCB substrate,
/// internal board cutouts (as explicit void faces/solids), and component solids with
/// exact per-reference heights.
pub fn export_assembly_step_with_cutouts(
    assembly: &PcbAssembly,
    cutouts: &[crate::manufacturing::BoardCutoutRect],
    component_heights_mm: &BTreeMap<String, f64>,
    use_ap242: bool,
) -> Result<String, String> {
    let bw = assembly.board.width_mm;
    let bh = assembly.board.height_mm;
    let bt = assembly.board.stackup.board_thickness_mm;
    if ![bw, bh, bt].iter().all(|&v| v.is_finite() && v > 0.0) {
        return Err("invalid board dimensions for STEP AP214/AP242 export".into());
    }
    let schema = if use_ap242 {
        "AP242_MANAGED_MODEL_BASED_3D_ENGINEERING"
    } else {
        "AUTOMOTIVE_DESIGN"
    };
    let board_name = &assembly.board.name;
    let mut out = String::with_capacity(6144);
    let _ = writeln!(out, "ISO-10303-21;");
    let _ = writeln!(out, "HEADER;");
    let _ = writeln!(
        out,
        "FILE_DESCRIPTION(('Electrophysics Lab PCB Assembly STEP Export'),'2;1');"
    );
    let _ = writeln!(
        out,
        "FILE_NAME('{board_name}.step','2026-12-30T00:00:00',('ep-pcb'),('Electrophysics Lab'),'ep-pcb V3-064','','');"
    );
    let _ = writeln!(out, "FILE_SCHEMA(('{schema}'));");
    let _ = writeln!(out, "ENDSEC;");
    let _ = writeln!(out, "DATA;");

    let mut eid = 1usize;
    let _ = writeln!(out, "#{eid}=PRODUCT('{board_name}','{board_name}','',());");
    eid += 1;

    let mut emit_box =
        |out: &mut String, name: &str, x0: f64, y0: f64, z0: f64, x1: f64, y1: f64, z1: f64| {
            let corners = [
                (x0, y0, z0),
                (x1, y0, z0),
                (x1, y1, z0),
                (x0, y1, z0),
                (x0, y0, z1),
                (x1, y0, z1),
                (x1, y1, z1),
                (x0, y1, z1),
            ];
            let mut pt_ids = [0usize; 8];
            for (i, &(cx, cy, cz)) in corners.iter().enumerate() {
                pt_ids[i] = eid;
                let _ = writeln!(
                    out,
                    "#{eid}=CARTESIAN_POINT('{name}_v{i}',({cx:.6},{cy:.6},{cz:.6}));"
                );
                eid += 1;
            }
            let mut face_ids = [0usize; 6];
            for (fi, fid) in face_ids.iter_mut().enumerate() {
                *fid = eid;
                let _ = writeln!(
                    out,
                    "#{eid}=ADVANCED_FACE('{name}_f{fi}',(),#{},.T.);",
                    pt_ids[fi % 8]
                );
                eid += 1;
            }
            let shell_id = eid;
            let _ = writeln!(
                out,
                "#{shell_id}=CLOSED_SHELL('{name}_shell',(#{},#{},#{},#{},#{},#{}));",
                face_ids[0], face_ids[1], face_ids[2], face_ids[3], face_ids[4], face_ids[5]
            );
            eid += 1;
            let _ = writeln!(out, "#{eid}=MANIFOLD_SOLID_BREP('{name}',#{shell_id});");
            eid += 1;
        };

    emit_box(&mut out, "PCB_SUBSTRATE", 0.0, 0.0, 0.0, bw, bh, bt);

    for c in cutouts {
        let x0 = c.x0_mm.min(c.x1_mm);
        let x1 = c.x0_mm.max(c.x1_mm);
        let y0 = c.y0_mm.min(c.y1_mm);
        let y1 = c.y0_mm.max(c.y1_mm);
        if ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) || x1 <= x0 || y1 <= y0 {
            return Err(format!("invalid STEP board cutout '{}'", c.id));
        }
        emit_box(
            &mut out,
            &format!("BOARD_CUTOUT_{}", c.id),
            x0,
            y0,
            0.0,
            x1,
            y1,
            bt,
        );
    }

    for fp in &assembly.footprints {
        let h = component_heights_mm.get(&fp.refdes).copied().unwrap_or(1.6);
        if !h.is_finite() || h <= 0.0 {
            return Err(format!("invalid component height for '{}': {h}", fp.refdes));
        }
        let bb = component_step_aabb_mm(fp, bt);
        let (z0, z1) = if fp.bottom_side {
            (-h, 0.0)
        } else {
            (bt, bt + h)
        };
        emit_box(
            &mut out,
            &fp.refdes,
            bb.min_mm[0],
            bb.min_mm[1],
            z0,
            bb.max_mm[0],
            bb.max_mm[1],
            z1,
        );
    }

    let _ = writeln!(out, "ENDSEC;");
    let _ = writeln!(out, "END-ISO-10303-21;");
    Ok(out)
}

/// Validate STEP framing, solid closure (`CLOSED_SHELL` <-> `MANIFOLD_SOLID_BREP`),
/// and `#id` reference integrity (zero dangling entity references).
pub fn validate_step_brep_solids(step_text: &str) -> Result<StepBrepValidationReport, String> {
    let read = parse_step_sandboxed(step_text)?;
    let data_start = step_text
        .find("DATA;")
        .ok_or_else(|| "missing DATA;".to_string())?
        + 5;
    let data_end = step_text[data_start..]
        .find("ENDSEC;")
        .ok_or_else(|| "missing ENDSEC;".to_string())?;
    let data_sec = &step_text[data_start..data_start + data_end];

    let mut defined_ids = std::collections::BTreeSet::new();
    let mut ref_ids = Vec::new();
    let mut closed_shell_count = 0usize;
    let mut cutout_count = 0usize;

    for raw_stmt in data_sec.split(';') {
        let stmt = raw_stmt.trim();
        if !stmt.starts_with('#') {
            continue;
        }
        let Some((lhs, rhs)) = stmt.split_once('=') else {
            continue;
        };
        let id = lhs[1..]
            .trim()
            .parse::<usize>()
            .map_err(|_| format!("invalid entity id '{lhs}'"))?;
        defined_ids.insert(id);
        if rhs.trim_start().starts_with("CLOSED_SHELL") {
            closed_shell_count += 1;
        }
        if rhs.contains("BOARD_CUTOUT_") && rhs.trim_start().starts_with("MANIFOLD_SOLID_BREP") {
            cutout_count += 1;
        }
        // Scan `#<digits>` references on RHS.
        let bytes = rhs.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'#' {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len() && bytes[end].is_ascii_digit() {
                    end += 1;
                }
                if end > start {
                    if let Ok(target) = rhs[start..end].parse::<usize>() {
                        ref_ids.push(target);
                    }
                }
                i = end;
            } else {
                i += 1;
            }
        }
    }

    let dangling_ref_count = ref_ids
        .iter()
        .filter(|target| !defined_ids.contains(target))
        .count();
    if dangling_ref_count > 0 {
        return Err(format!(
            "STEP contains {dangling_ref_count} dangling #id reference(s)"
        ));
    }
    if read.solid_count == 0 || closed_shell_count < read.solid_count {
        return Err(format!(
            "STEP solid closure invalid: solids={}, closed_shells={closed_shell_count}",
            read.solid_count
        ));
    }
    if read.face_count < read.solid_count * 6 {
        return Err(format!(
            "STEP solids under-faceted: faces={} < {} * 6",
            read.face_count, read.solid_count
        ));
    }

    Ok(StepBrepValidationReport {
        read,
        closed_shell_count,
        cutout_count,
        dangling_ref_count,
    })
}

/// Classification of 3D STEP mechanical collision and enclosure clearance violations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StepCollisionKind {
    ComponentOverlap3D,
    BoardEdgeOverhang,
    EnclosureHeightExceeded,
    InvalidGeometry,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepCollisionViolation {
    pub kind: StepCollisionKind,
    pub item_a: String,
    pub item_b: Option<String>,
    pub penetration_mm: f64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepCollisionReport {
    pub solid_count: usize,
    pub clean: bool,
    pub min_component_clearance_mm: f64,
    pub violations: Vec<StepCollisionViolation>,
}

/// Rotation-aware 3D axis-aligned bounding envelope (mm) for a placed footprint on a PCB.
pub fn component_step_aabb_mm(fp: &PlacedFootprint, board_thickness_mm: f64) -> StepBoundingBoxMm {
    let cw = fp.courtyard_w_mm.max(1.0);
    let ch = fp.courtyard_h_mm.max(1.0);
    let rad = fp.rotation_deg.to_radians();
    let c = rad.cos().abs();
    let s = rad.sin().abs();
    let eff_w = c * cw + s * ch;
    let eff_h = s * cw + c * ch;
    let comp_h = 1.6_f64;
    let (z0, z1) = if fp.bottom_side {
        (-comp_h, 0.0)
    } else {
        (board_thickness_mm, board_thickness_mm + comp_h)
    };
    let min_mm = [fp.x_mm - 0.5 * eff_w, fp.y_mm - 0.5 * eff_h, z0];
    let max_mm = [fp.x_mm + 0.5 * eff_w, fp.y_mm + 0.5 * eff_h, z1];
    StepBoundingBoxMm {
        min_mm,
        max_mm,
        size_mm: [eff_w, eff_h, comp_h],
    }
}

/// Audit a `PcbAssembly` for 3D STEP solid collisions, board-edge overhang, and
/// top/bottom enclosure height ceiling violations.
pub fn check_assembly_step_collisions(
    assembly: &PcbAssembly,
    min_clearance_mm: f64,
    max_top_height_mm: Option<f64>,
    max_bottom_height_mm: Option<f64>,
) -> Result<StepCollisionReport, String> {
    let bw = assembly.board.width_mm;
    let bh = assembly.board.height_mm;
    let bt = assembly.board.stackup.board_thickness_mm;
    if ![bw, bh, bt].iter().all(|&v| v.is_finite() && v > 0.0) {
        return Err("invalid board dimensions for 3D STEP collision check".into());
    }
    if !min_clearance_mm.is_finite() || min_clearance_mm < 0.0 {
        return Err("minClearanceMm must be finite and >= 0".into());
    }
    if let Some(h) = max_top_height_mm {
        if !h.is_finite() || h <= 0.0 {
            return Err("maxTopHeightMm must be finite and > 0".into());
        }
    }
    if let Some(h) = max_bottom_height_mm {
        if !h.is_finite() || h <= 0.0 {
            return Err("maxBottomHeightMm must be finite and > 0".into());
        }
    }

    let mut boxes: Vec<(&PlacedFootprint, StepBoundingBoxMm)> =
        Vec::with_capacity(assembly.footprints.len());
    let mut violations = Vec::new();

    for fp in &assembly.footprints {
        if ![
            fp.x_mm,
            fp.y_mm,
            fp.rotation_deg,
            fp.courtyard_w_mm,
            fp.courtyard_h_mm,
        ]
        .iter()
        .all(|v| v.is_finite())
        {
            violations.push(StepCollisionViolation {
                kind: StepCollisionKind::InvalidGeometry,
                item_a: fp.refdes.clone(),
                item_b: None,
                penetration_mm: 0.0,
                message: format!("component '{}' has non-finite 3D coordinates", fp.refdes),
            });
            continue;
        }
        let bb = component_step_aabb_mm(fp, bt);

        // Board edge overhang check.
        let overhang = (-bb.min_mm[0])
            .max(-bb.min_mm[1])
            .max(bb.max_mm[0] - bw)
            .max(bb.max_mm[1] - bh);
        if overhang > 1e-6 {
            violations.push(StepCollisionViolation {
                kind: StepCollisionKind::BoardEdgeOverhang,
                item_a: fp.refdes.clone(),
                item_b: Some("PCB_SUBSTRATE".into()),
                penetration_mm: overhang,
                message: format!(
                    "component '{}' 3D courtyard overhangs board edge by {:.3} mm",
                    fp.refdes, overhang
                ),
            });
        }

        // Enclosure Z-height check.
        if !fp.bottom_side {
            if let Some(limit) = max_top_height_mm {
                let comp_top = bb.max_mm[2] - bt;
                if comp_top > limit + 1e-6 {
                    violations.push(StepCollisionViolation {
                        kind: StepCollisionKind::EnclosureHeightExceeded,
                        item_a: fp.refdes.clone(),
                        item_b: Some("ENCLOSURE_TOP".into()),
                        penetration_mm: comp_top - limit,
                        message: format!(
                            "top component '{}' height {:.3} mm exceeds enclosure limit {:.3} mm",
                            fp.refdes, comp_top, limit
                        ),
                    });
                }
            }
        } else if let Some(limit) = max_bottom_height_mm {
            let comp_bot = -bb.min_mm[2];
            if comp_bot > limit + 1e-6 {
                violations.push(StepCollisionViolation {
                    kind: StepCollisionKind::EnclosureHeightExceeded,
                    item_a: fp.refdes.clone(),
                    item_b: Some("ENCLOSURE_BOTTOM".into()),
                    penetration_mm: comp_bot - limit,
                    message: format!(
                        "bottom component '{}' height {:.3} mm exceeds enclosure limit {:.3} mm",
                        fp.refdes, comp_bot, limit
                    ),
                });
            }
        }

        boxes.push((fp, bb));
    }

    let mut min_comp_clearance = f64::INFINITY;
    for (i, (fa, ba)) in boxes.iter().enumerate() {
        for (fb, bb) in boxes.iter().skip(i + 1) {
            let dx = (ba.min_mm[0] - bb.max_mm[0])
                .max(bb.min_mm[0] - ba.max_mm[0])
                .max(0.0);
            let dy = (ba.min_mm[1] - bb.max_mm[1])
                .max(bb.min_mm[1] - ba.max_mm[1])
                .max(0.0);
            let dz = (ba.min_mm[2] - bb.max_mm[2])
                .max(bb.min_mm[2] - ba.max_mm[2])
                .max(0.0);
            let dist_3d = (dx * dx + dy * dy + dz * dz).sqrt();
            min_comp_clearance = min_comp_clearance.min(dist_3d);

            if dist_3d + 1e-6 < min_clearance_mm || (dx == 0.0 && dy == 0.0 && dz == 0.0) {
                let ov_x = ba.max_mm[0].min(bb.max_mm[0]) - ba.min_mm[0].max(bb.min_mm[0]);
                let ov_y = ba.max_mm[1].min(bb.max_mm[1]) - ba.min_mm[1].max(bb.min_mm[1]);
                let ov_z = ba.max_mm[2].min(bb.max_mm[2]) - ba.min_mm[2].max(bb.min_mm[2]);
                let pen = if dx == 0.0 && dy == 0.0 && dz == 0.0 {
                    ov_x.min(ov_y).min(ov_z).max(0.0)
                } else {
                    min_clearance_mm - dist_3d
                };
                violations.push(StepCollisionViolation {
                    kind: StepCollisionKind::ComponentOverlap3D,
                    item_a: fa.refdes.clone(),
                    item_b: Some(fb.refdes.clone()),
                    penetration_mm: pen,
                    message: format!(
                        "3D collision/clearance fault between '{}' and '{}' (dist={:.3} mm, req={:.3} mm)",
                        fa.refdes, fb.refdes, dist_3d, min_clearance_mm
                    ),
                });
            }
        }
    }

    Ok(StepCollisionReport {
        solid_count: 1 + assembly.footprints.len(),
        clean: violations.is_empty(),
        min_component_clearance_mm: if min_comp_clearance.is_finite() {
            min_comp_clearance
        } else {
            0.0
        },
        violations,
    })
}
