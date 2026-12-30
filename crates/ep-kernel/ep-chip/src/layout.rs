//! v8.0 Phase 3 — SKY130A-Compatible Physical Layout Geometry, Hierarchy & DRC.
//! Integer nanometer (1 nm = 1e-9 m) database units for exact, drift-free GDSII tape-out.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// SKY130A GDSII layer definitions with canonical `(layer, datatype)` pairs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Sky130Layer {
    Dnwell,
    Nwell,
    Diff,
    Tap,
    Nsdm,
    Psdm,
    Poly,
    Npc,
    Licon,
    Li1,
    Mcon,
    Met1,
    Via1,
    Met2,
    Via2,
    Met3,
    Via3,
    Met4,
    Via4,
    Met5,
    Capm,
    Pad,
    Met1Label,
}

impl Sky130Layer {
    /// Canonical SKY130A GDSII `(layer, datatype)` numbers.
    pub fn gds_pair(self) -> (i16, i16) {
        match self {
            Self::Dnwell => (64, 18),
            Self::Nwell => (64, 20),
            Self::Diff => (65, 20),
            Self::Tap => (65, 44),
            Self::Nsdm => (93, 44),
            Self::Psdm => (94, 20),
            Self::Poly => (66, 20),
            Self::Npc => (95, 20),
            Self::Licon => (66, 44),
            Self::Li1 => (67, 20),
            Self::Mcon => (67, 44),
            Self::Met1 => (68, 20),
            Self::Via1 => (68, 44),
            Self::Met2 => (69, 20),
            Self::Via2 => (69, 44),
            Self::Met3 => (70, 20),
            Self::Via3 => (70, 44),
            Self::Met4 => (71, 20),
            Self::Via4 => (71, 44),
            Self::Met5 => (72, 20),
            Self::Capm => (89, 44),
            Self::Pad => (76, 20),
            Self::Met1Label => (68, 5),
        }
    }

    pub fn from_gds_pair(layer: i16, datatype: i16) -> Option<Self> {
        Some(match (layer, datatype) {
            (64, 18) => Self::Dnwell,
            (64, 20) => Self::Nwell,
            (65, 20) => Self::Diff,
            (65, 44) => Self::Tap,
            (93, 44) => Self::Nsdm,
            (94, 20) => Self::Psdm,
            (66, 20) => Self::Poly,
            (95, 20) => Self::Npc,
            (66, 44) => Self::Licon,
            (67, 20) => Self::Li1,
            (67, 44) => Self::Mcon,
            (68, 20) => Self::Met1,
            (68, 44) => Self::Via1,
            (69, 20) => Self::Met2,
            (69, 44) => Self::Via2,
            (70, 20) => Self::Met3,
            (70, 44) => Self::Via3,
            (71, 20) => Self::Met4,
            (71, 44) => Self::Via4,
            (72, 20) => Self::Met5,
            (89, 44) => Self::Capm,
            (76, 20) => Self::Pad,
            (68, 5) => Self::Met1Label,
            _ => return None,
        })
    }

    /// SKY130A minimum drawn width in nanometers.
    pub fn min_width_nm(self) -> Option<i32> {
        Some(match self {
            Self::Dnwell => 3000,
            Self::Nwell => 840,
            Self::Diff => 150,
            Self::Tap => 150,
            Self::Poly => 150,
            Self::Npc => 270,
            Self::Licon => 170,
            Self::Li1 => 170,
            Self::Mcon => 170,
            Self::Met1 => 140,
            Self::Via1 => 150,
            Self::Met2 => 140,
            Self::Via2 => 200,
            Self::Met3 => 300,
            Self::Via3 => 200,
            Self::Met4 => 300,
            Self::Via4 => 800,
            Self::Met5 => 1600,
            Self::Capm => 2000,
            Self::Pad => 1200,
            _ => return None,
        })
    }

    /// SKY130A minimum same-layer spacing between disjoint polygons in nanometers.
    pub fn min_spacing_nm(self) -> Option<i32> {
        Some(match self {
            Self::Dnwell => 6300,
            Self::Nwell => 1270,
            Self::Diff => 270,
            Self::Tap => 270,
            Self::Poly => 210,
            Self::Npc => 270,
            Self::Licon => 170,
            Self::Li1 => 170,
            Self::Mcon => 190,
            Self::Met1 => 140,
            Self::Via1 => 170,
            Self::Met2 => 140,
            Self::Via2 => 200,
            Self::Met3 => 300,
            Self::Via3 => 200,
            Self::Met4 => 300,
            Self::Via4 => 800,
            Self::Met5 => 1600,
            Self::Capm => 840,
            Self::Pad => 1270,
            _ => return None,
        })
    }
}

/// Axis-aligned rectangle in integer nanometers (`x0 <= x1`, `y0 <= y1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RectNm {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl RectNm {
    pub fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self {
            x0: x0.min(x1),
            y0: y0.min(y1),
            x1: x0.max(x1),
            y1: y0.max(y1),
        }
    }

    #[inline]
    pub fn width(self) -> i32 {
        self.x1 - self.x0
    }

    #[inline]
    pub fn height(self) -> i32 {
        self.y1 - self.y0
    }

    #[inline]
    pub fn area_nm2(self) -> i64 {
        i64::from(self.width()) * i64::from(self.height())
    }

    #[inline]
    pub fn perimeter_nm(self) -> i64 {
        2 * (i64::from(self.width()) + i64::from(self.height()))
    }

    #[inline]
    pub fn translate(self, dx: i32, dy: i32) -> Self {
        Self {
            x0: self.x0 + dx,
            y0: self.y0 + dy,
            x1: self.x1 + dx,
            y1: self.y1 + dy,
        }
    }

    /// True if interiors strictly overlap (positive intersection area).
    #[inline]
    pub fn overlaps(self, other: Self) -> bool {
        self.x0 < other.x1 && self.x1 > other.x0 && self.y0 < other.y1 && self.y1 > other.y0
    }

    /// True if rectangles touch along an edge/corner or overlap.
    #[inline]
    pub fn touches_or_overlaps(self, other: Self) -> bool {
        self.x0 <= other.x1 && self.x1 >= other.x0 && self.y0 <= other.y1 && self.y1 >= other.y0
    }

    /// True if `self` completely encloses `other` (including boundary equality).
    #[inline]
    pub fn contains(self, other: Self) -> bool {
        self.x0 <= other.x0 && self.x1 >= other.x1 && self.y0 <= other.y0 && self.y1 >= other.y1
    }

    /// True if point `(x, y)` lies inside or on the boundary of `self`.
    #[inline]
    pub fn contains_point(self, x: i32, y: i32) -> bool {
        x >= self.x0 && x <= self.x1 && y >= self.y0 && y <= self.y1
    }

    /// Strict interior intersection rectangle, if non-empty.
    pub fn intersection(self, other: Self) -> Option<Self> {
        let x0 = self.x0.max(other.x0);
        let y0 = self.y0.max(other.y0);
        let x1 = self.x1.min(other.x1);
        let y1 = self.y1.min(other.y1);
        if x0 < x1 && y0 < y1 {
            Some(Self { x0, y0, x1, y1 })
        } else {
            None
        }
    }

    /// Euclidean separation distance between two rectangles in nm (0 if touching/overlapping).
    pub fn distance_nm(self, other: Self) -> i32 {
        let dx = (self.x0 - other.x1).max(other.x0 - self.x1).max(0);
        let dy = (self.y0 - other.y1).max(other.y0 - self.y1).max(0);
        ((dx as f64).hypot(dy as f64)).floor() as i32
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutRect {
    pub layer: Sky130Layer,
    pub rect: RectNm,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutLabel {
    pub layer: Sky130Layer,
    pub x_nm: i32,
    pub y_nm: i32,
    pub text: String,
}

/// Hierarchical cell placement (`GDSII SREF`) with optional reflection/rotation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellRef {
    pub cell_name: String,
    pub origin_x_nm: i32,
    pub origin_y_nm: i32,
    /// GDSII `STRANS` flags (`0x8000` = reflection about X axis).
    #[serde(default)]
    pub strans: u16,
    /// Exact integer rotation angle in millidegrees (e.g., `90_000` = `90.0°`).
    #[serde(default)]
    pub angle_mdeg: i32,
}

/// Hierarchical 2D array cell placement (`GDSII AREF`) in exact integer nm.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArrayRef {
    pub cell_name: String,
    pub origin_x_nm: i32,
    pub origin_y_nm: i32,
    pub cols: i16,
    pub rows: i16,
    pub col_step_x_nm: i32,
    pub col_step_y_nm: i32,
    pub row_step_x_nm: i32,
    pub row_step_y_nm: i32,
    #[serde(default)]
    pub strans: u16,
    #[serde(default)]
    pub angle_mdeg: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutCell {
    pub name: String,
    pub rects: Vec<LayoutRect>,
    pub labels: Vec<LayoutLabel>,
    pub refs: Vec<CellRef>,
    #[serde(default)]
    pub arefs: Vec<ArrayRef>,
}

impl LayoutCell {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            rects: Vec::new(),
            labels: Vec::new(),
            refs: Vec::new(),
            arefs: Vec::new(),
        }
    }

    pub fn add_rect(&mut self, layer: Sky130Layer, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.rects.push(LayoutRect {
            layer,
            rect: RectNm::new(x0, y0, x1, y1),
        });
    }

    pub fn add_label(&mut self, layer: Sky130Layer, x_nm: i32, y_nm: i32, text: impl Into<String>) {
        self.labels.push(LayoutLabel {
            layer,
            x_nm,
            y_nm,
            text: text.into(),
        });
    }

    pub fn add_ref(&mut self, cell_name: impl Into<String>, origin_x_nm: i32, origin_y_nm: i32) {
        self.refs.push(CellRef {
            cell_name: cell_name.into(),
            origin_x_nm,
            origin_y_nm,
            strans: 0,
            angle_mdeg: 0,
        });
    }

    pub fn add_ref_transformed(
        &mut self,
        cell_name: impl Into<String>,
        origin_x_nm: i32,
        origin_y_nm: i32,
        strans: u16,
        angle_mdeg: i32,
    ) {
        self.refs.push(CellRef {
            cell_name: cell_name.into(),
            origin_x_nm,
            origin_y_nm,
            strans,
            angle_mdeg,
        });
    }

    pub fn add_aref(&mut self, aref: ArrayRef) {
        self.arefs.push(aref);
    }

    pub fn bounding_box(&self) -> Option<RectNm> {
        let mut iter = self.rects.iter().map(|r| r.rect);
        let first = iter.next()?;
        let mut bb = first;
        for r in iter {
            bb.x0 = bb.x0.min(r.x0);
            bb.y0 = bb.y0.min(r.y0);
            bb.x1 = bb.x1.max(r.x1);
            bb.y1 = bb.y1.max(r.y1);
        }
        Some(bb)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutLibrary {
    pub name: String,
    pub cells: Vec<LayoutCell>,
}

impl LayoutLibrary {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            cells: Vec::new(),
        }
    }

    pub fn add_cell(&mut self, cell: LayoutCell) {
        self.cells.push(cell);
    }

    pub fn cell(&self, name: &str) -> Option<&LayoutCell> {
        self.cells.iter().find(|c| c.name == name)
    }

    /// Flatten a hierarchical cell into a single `LayoutCell` for DRC, LVS, and RCX.
    /// Top-level labels are preserved verbatim; child non-power labels are omitted so
    /// parent signal pins govern net naming cleanly.
    pub fn flatten(&self, top_name: &str) -> Result<LayoutCell, String> {
        let map: HashMap<&str, &LayoutCell> =
            self.cells.iter().map(|c| (c.name.as_str(), c)).collect();
        let mut out = LayoutCell::new(top_name);
        let mut stack: Vec<String> = Vec::new();

        fn transform_pt(
            x: i32,
            y: i32,
            strans: u16,
            angle_mdeg: i32,
            dx: i32,
            dy: i32,
        ) -> (i32, i32) {
            let rx = x;
            let ry = if (strans & 0x8000) != 0 { -y } else { y };
            let ang = angle_mdeg.rem_euclid(360_000);
            let (tx, ty) = match ang {
                0 => (rx, ry),
                90_000 => (-ry, rx),
                180_000 => (-rx, -ry),
                270_000 => (ry, -rx),
                _ => {
                    let rad = (ang as f64) * std::f64::consts::PI / 180_000.0;
                    let (s, c) = rad.sin_cos();
                    (
                        (rx as f64 * c - ry as f64 * s).round() as i32,
                        (rx as f64 * s + ry as f64 * c).round() as i32,
                    )
                }
            };
            (tx + dx, ty + dy)
        }

        #[derive(Clone, Copy)]
        struct Xform {
            dx: i32,
            dy: i32,
            strans: u16,
            angle_mdeg: i32,
        }

        fn visit(
            name: &str,
            xf: Xform,
            depth: usize,
            map: &HashMap<&str, &LayoutCell>,
            stack: &mut Vec<String>,
            out: &mut LayoutCell,
        ) -> Result<(), String> {
            let Xform {
                dx,
                dy,
                strans,
                angle_mdeg,
            } = xf;
            if stack.iter().any(|s| s == name) {
                return Err(format!("cyclic cell hierarchy detected at '{name}'"));
            }
            let Some(&cell) = map.get(name) else {
                return Err(format!("unresolved cell reference '{name}'"));
            };
            stack.push(name.to_string());
            for r in &cell.rects {
                let (x0, y0) = transform_pt(r.rect.x0, r.rect.y0, strans, angle_mdeg, dx, dy);
                let (x1, y1) = transform_pt(r.rect.x1, r.rect.y1, strans, angle_mdeg, dx, dy);
                out.rects.push(LayoutRect {
                    layer: r.layer,
                    rect: RectNm::new(x0, y0, x1, y1),
                });
            }
            for lbl in &cell.labels {
                let keep = depth == 0 || matches!(lbl.text.as_str(), "VDD" | "VSS" | "GND");
                if keep {
                    let (lx, ly) = transform_pt(lbl.x_nm, lbl.y_nm, strans, angle_mdeg, dx, dy);
                    out.labels.push(LayoutLabel {
                        layer: lbl.layer,
                        x_nm: lx,
                        y_nm: ly,
                        text: lbl.text.clone(),
                    });
                }
            }
            for cref in &cell.refs {
                let (ox, oy) = transform_pt(
                    cref.origin_x_nm,
                    cref.origin_y_nm,
                    strans,
                    angle_mdeg,
                    dx,
                    dy,
                );
                let eff_strans = strans ^ (cref.strans & 0x8000);
                let eff_ang = if (strans & 0x8000) != 0 {
                    (angle_mdeg - cref.angle_mdeg).rem_euclid(360_000)
                } else {
                    (angle_mdeg + cref.angle_mdeg).rem_euclid(360_000)
                };
                visit(
                    &cref.cell_name,
                    Xform {
                        dx: ox,
                        dy: oy,
                        strans: eff_strans,
                        angle_mdeg: eff_ang,
                    },
                    depth + 1,
                    map,
                    stack,
                    out,
                )?;
            }
            for aref in &cell.arefs {
                if aref.cols <= 0 || aref.rows <= 0 {
                    return Err(format!(
                        "invalid AREF dimensions {}x{} in '{name}'",
                        aref.cols, aref.rows
                    ));
                }
                let eff_strans = strans ^ (aref.strans & 0x8000);
                let eff_ang = if (strans & 0x8000) != 0 {
                    (angle_mdeg - aref.angle_mdeg).rem_euclid(360_000)
                } else {
                    (angle_mdeg + aref.angle_mdeg).rem_euclid(360_000)
                };
                for r in 0..i32::from(aref.rows) {
                    for c in 0..i32::from(aref.cols) {
                        let lx = aref.origin_x_nm + c * aref.col_step_x_nm + r * aref.row_step_x_nm;
                        let ly = aref.origin_y_nm + c * aref.col_step_y_nm + r * aref.row_step_y_nm;
                        let (ox, oy) = transform_pt(lx, ly, strans, angle_mdeg, dx, dy);
                        visit(
                            &aref.cell_name,
                            Xform {
                                dx: ox,
                                dy: oy,
                                strans: eff_strans,
                                angle_mdeg: eff_ang,
                            },
                            depth + 1,
                            map,
                            stack,
                            out,
                        )?;
                    }
                }
            }
            stack.pop();
            Ok(())
        }

        visit(
            top_name,
            Xform {
                dx: 0,
                dy: 0,
                strans: 0,
                angle_mdeg: 0,
            },
            0,
            &map,
            &mut stack,
            &mut out,
        )?;
        Ok(out)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DrcViolation {
    pub rule: String,
    pub layer: Sky130Layer,
    pub actual_nm: i32,
    pub required_nm: i32,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DrcReport {
    pub cell_name: String,
    pub clean: bool,
    pub rects_checked: usize,
    pub violations: Vec<DrcViolation>,
}

/// Run SKY130A design rule checks (min width, min spacing, poly gate endcap, via enclosure).
pub fn run_drc(cell: &LayoutCell) -> DrcReport {
    let mut violations = Vec::new();

    // 1. Minimum width checks
    for (idx, lr) in cell.rects.iter().enumerate() {
        if let Some(min_w) = lr.layer.min_width_nm() {
            let actual = lr.rect.width().min(lr.rect.height());
            if actual < min_w {
                violations.push(DrcViolation {
                    rule: format!("{:?}.min_width", lr.layer),
                    layer: lr.layer,
                    actual_nm: actual,
                    required_nm: min_w,
                    detail: format!(
                        "rect #{idx} ({:?}) has min dimension {actual} nm < {min_w} nm",
                        lr.rect
                    ),
                });
            }
        }
    }

    // 2. Minimum spacing between disjoint same-layer shapes (bucketed by layer)
    let mut by_layer: HashMap<Sky130Layer, Vec<(usize, RectNm)>> = HashMap::new();
    for (idx, lr) in cell.rects.iter().enumerate() {
        if lr.layer.min_spacing_nm().is_some() {
            by_layer.entry(lr.layer).or_default().push((idx, lr.rect));
        }
    }
    for (layer, items) in &by_layer {
        let min_sp = layer.min_spacing_nm().unwrap();
        for a_pos in 0..items.len() {
            let (i, ra) = items[a_pos];
            for &(j, rb) in items.iter().skip(a_pos + 1) {
                if ra.touches_or_overlaps(rb) {
                    continue;
                }
                let dist = ra.distance_nm(rb);
                if dist < min_sp {
                    violations.push(DrcViolation {
                        rule: format!("{layer:?}.min_spacing"),
                        layer: *layer,
                        actual_nm: dist,
                        required_nm: min_sp,
                        detail: format!(
                            "rects #{i} and #{j} on {layer:?} separated by {dist} nm < {min_sp} nm"
                        ),
                    });
                }
            }
        }
    }

    // 3. Poly gate endcap extension beyond diffusion (SKY130 poly.8 >= 130 nm)
    const POLY_ENDCAP_NM: i32 = 130;
    for p in cell.rects.iter().filter(|r| r.layer == Sky130Layer::Poly) {
        for d in cell.rects.iter().filter(|r| r.layer == Sky130Layer::Diff) {
            if let Some(inter) = p.rect.intersection(d.rect) {
                let bot_ext = inter.y0 - p.rect.y0;
                let top_ext = p.rect.y1 - inter.y1;
                let left_ext = inter.x0 - p.rect.x0;
                let right_ext = p.rect.x1 - inter.x1;
                let vertical_gate = bot_ext.min(top_ext) >= left_ext.min(right_ext);
                let min_ext = if vertical_gate {
                    bot_ext.min(top_ext)
                } else {
                    left_ext.min(right_ext)
                };
                if min_ext < POLY_ENDCAP_NM {
                    violations.push(DrcViolation {
                        rule: "Poly.gate_endcap".into(),
                        layer: Sky130Layer::Poly,
                        actual_nm: min_ext,
                        required_nm: POLY_ENDCAP_NM,
                        detail: format!(
                            "poly gate overhang beyond diff is {min_ext} nm < {POLY_ENDCAP_NM} nm"
                        ),
                    });
                }
            }
        }
    }

    // 4. Contact & via metal enclosure checks
    let li1s: Vec<RectNm> = cell
        .rects
        .iter()
        .filter(|r| r.layer == Sky130Layer::Li1)
        .map(|r| r.rect)
        .collect();
    let met1s: Vec<RectNm> = cell
        .rects
        .iter()
        .filter(|r| r.layer == Sky130Layer::Met1)
        .map(|r| r.rect)
        .collect();
    let met2s: Vec<RectNm> = cell
        .rects
        .iter()
        .filter(|r| r.layer == Sky130Layer::Met2)
        .map(|r| r.rect)
        .collect();
    let met3s: Vec<RectNm> = cell
        .rects
        .iter()
        .filter(|r| r.layer == Sky130Layer::Met3)
        .map(|r| r.rect)
        .collect();
    let met4s: Vec<RectNm> = cell
        .rects
        .iter()
        .filter(|r| r.layer == Sky130Layer::Met4)
        .map(|r| r.rect)
        .collect();
    let met5s: Vec<RectNm> = cell
        .rects
        .iter()
        .filter(|r| r.layer == Sky130Layer::Met5)
        .map(|r| r.rect)
        .collect();

    for r in &cell.rects {
        match r.layer {
            Sky130Layer::Licon => {
                if !li1s.iter().any(|m| m.contains(r.rect)) {
                    violations.push(DrcViolation {
                        rule: "Licon.li1_enclosure".into(),
                        layer: Sky130Layer::Licon,
                        actual_nm: 0,
                        required_nm: 1,
                        detail: format!("Licon {:?} is not enclosed by Li1", r.rect),
                    });
                }
            }
            Sky130Layer::Mcon => {
                if !li1s.iter().any(|m| m.contains(r.rect))
                    || !met1s.iter().any(|m| m.contains(r.rect))
                {
                    violations.push(DrcViolation {
                        rule: "Mcon.enclosure".into(),
                        layer: Sky130Layer::Mcon,
                        actual_nm: 0,
                        required_nm: 1,
                        detail: format!("Mcon {:?} is not enclosed by both Li1 and Met1", r.rect),
                    });
                }
            }
            Sky130Layer::Via1
                if !met1s.iter().any(|m| m.contains(r.rect))
                    || !met2s.iter().any(|m| m.contains(r.rect)) =>
            {
                violations.push(DrcViolation {
                    rule: "Via1.enclosure".into(),
                    layer: Sky130Layer::Via1,
                    actual_nm: 0,
                    required_nm: 1,
                    detail: format!("Via1 {:?} is not enclosed by both Met1 and Met2", r.rect),
                });
            }
            Sky130Layer::Via2
                if !met2s.iter().any(|m| m.contains(r.rect))
                    || !met3s.iter().any(|m| m.contains(r.rect)) =>
            {
                violations.push(DrcViolation {
                    rule: "Via2.enclosure".into(),
                    layer: Sky130Layer::Via2,
                    actual_nm: 0,
                    required_nm: 1,
                    detail: format!("Via2 {:?} is not enclosed by both Met2 and Met3", r.rect),
                });
            }
            Sky130Layer::Via3
                if !met3s.iter().any(|m| m.contains(r.rect))
                    || !met4s.iter().any(|m| m.contains(r.rect)) =>
            {
                violations.push(DrcViolation {
                    rule: "Via3.enclosure".into(),
                    layer: Sky130Layer::Via3,
                    actual_nm: 0,
                    required_nm: 1,
                    detail: format!("Via3 {:?} is not enclosed by both Met3 and Met4", r.rect),
                });
            }
            Sky130Layer::Via4
                if !met4s.iter().any(|m| m.contains(r.rect))
                    || !met5s.iter().any(|m| m.contains(r.rect)) =>
            {
                violations.push(DrcViolation {
                    rule: "Via4.enclosure".into(),
                    layer: Sky130Layer::Via4,
                    actual_nm: 0,
                    required_nm: 1,
                    detail: format!("Via4 {:?} is not enclosed by both Met4 and Met5", r.rect),
                });
            }
            _ => {}
        }
    }

    DrcReport {
        cell_name: cell.name.clone(),
        clean: violations.is_empty(),
        rects_checked: cell.rects.len(),
        violations,
    }
}

/// Parametric SKY130A CMOS Inverter (`sky130_inv1`) — DRC-clean & LVS-clean.
pub fn build_sky130_inv1(w_n_nm: i32, w_p_nm: i32, l_nm: i32) -> LayoutCell {
    let wn = w_n_nm.max(240);
    let wp = w_p_nm.max(420);
    let l = l_nm.max(150);

    let cell_w = 1360 + l;
    let y_n0 = 500;
    let y_n1 = y_n0 + wn;
    let gap = 420;
    let y_p0 = y_n1 + gap;
    let y_p1 = y_p0 + wp;
    let y_vdd0 = y_p1 + 260;
    let y_vdd1 = y_vdd0 + 240;

    let mut c = LayoutCell::new("sky130_inv1");

    // NWELL surrounding PMOS (width >= 1510, height >= 860 >= 840 nm)
    c.add_rect(Sky130Layer::Nwell, 0, y_p0 - 220, cell_w, y_p1 + 220);

    // NMOS & PMOS active diffusions
    c.add_rect(Sky130Layer::Diff, 180, y_n0, 1180 + l, y_n1);
    c.add_rect(Sky130Layer::Nsdm, 120, y_n0 - 60, 1240 + l, y_n1 + 60);
    c.add_rect(Sky130Layer::Diff, 180, y_p0, 1180 + l, y_p1);
    c.add_rect(Sky130Layer::Psdm, 120, y_p0 - 60, 1240 + l, y_p1 + 60);

    // Continuous vertical Poly gate (160 nm endcap >= 130 nm) + central contact landing pad
    let gx0 = 680;
    let gx1 = gx0 + l;
    let gcx = gx0 + l / 2;
    let gcy = y_n1 + gap / 2;
    c.add_rect(Sky130Layer::Poly, gx0, y_n0 - 160, gx1, y_p1 + 160);
    c.add_rect(
        Sky130Layer::Poly,
        gcx - 115,
        gcy - 110,
        gcx + 115,
        gcy + 110,
    );

    // Gate A contacts & pin (Licon -> Li1 -> Mcon -> Met1)
    c.add_rect(Sky130Layer::Licon, gcx - 85, gcy - 85, gcx + 85, gcy + 85);
    c.add_rect(Sky130Layer::Li1, gcx - 120, gcy - 105, gcx + 120, gcy + 105);
    c.add_rect(Sky130Layer::Mcon, gcx - 85, gcy - 85, gcx + 85, gcy + 85);
    c.add_rect(
        Sky130Layer::Met1,
        gcx - 120,
        gcy - 105,
        gcx + 120,
        gcy + 105,
    );
    c.add_label(Sky130Layer::Met1Label, gcx, gcy, "A");

    // Left Source connections: NMOS -> VSS rail, PMOS -> VDD rail
    let sx0 = 180;
    let sx1 = 420;
    let scx = 300;
    let n_cy = (y_n0 + y_n1) / 2;
    let p_cy = (y_p0 + y_p1) / 2;

    c.add_rect(Sky130Layer::Licon, scx - 85, n_cy - 85, scx + 85, n_cy + 85);
    c.add_rect(Sky130Layer::Li1, sx0, 0, sx1, y_n1);
    c.add_rect(Sky130Layer::Mcon, scx - 85, 35, scx + 85, 205);

    c.add_rect(Sky130Layer::Licon, scx - 85, p_cy - 85, scx + 85, p_cy + 85);
    c.add_rect(Sky130Layer::Li1, sx0, y_p0, sx1, y_vdd1);
    c.add_rect(
        Sky130Layer::Mcon,
        scx - 85,
        y_vdd0 + 35,
        scx + 85,
        y_vdd0 + 205,
    );

    // Right Drain connection: NMOS drain + PMOS drain -> Y output pin
    let dx0 = 940 + l;
    let dx1 = 1180 + l;
    let dcx = 1060 + l;
    c.add_rect(Sky130Layer::Licon, dcx - 85, n_cy - 85, dcx + 85, n_cy + 85);
    c.add_rect(Sky130Layer::Licon, dcx - 85, p_cy - 85, dcx + 85, p_cy + 85);
    c.add_rect(Sky130Layer::Li1, dx0, y_n0, dx1, y_p1);
    c.add_rect(Sky130Layer::Mcon, dcx - 85, gcy - 85, dcx + 85, gcy + 85);
    c.add_rect(Sky130Layer::Met1, dx0, gcy - 105, dx1, gcy + 105);
    c.add_label(Sky130Layer::Met1Label, dcx, gcy, "Y");

    // Full-width VSS & VDD Met1 power rails
    c.add_rect(Sky130Layer::Met1, 0, 0, cell_w, 240);
    c.add_label(Sky130Layer::Met1Label, cell_w / 2, 120, "VSS");
    c.add_rect(Sky130Layer::Met1, 0, y_vdd0, cell_w, y_vdd1);
    c.add_label(
        Sky130Layer::Met1Label,
        cell_w / 2,
        (y_vdd0 + y_vdd1) / 2,
        "VDD",
    );

    c
}

/// Parametric SKY130A 2-Input CMOS NAND (`sky130_nand2`) — 2 series NMOS, 2 parallel PMOS.
pub fn build_sky130_nand2(w_n_nm: i32, w_p_nm: i32, l_nm: i32) -> LayoutCell {
    let wn = w_n_nm.max(240);
    let wp = w_p_nm.max(420);
    let l = l_nm.max(150);

    let ga0 = 680;
    let ga1 = ga0 + l;
    let mid_gap = 640; // generous room for center PMOS Y contact & gate A/B pads
    let gb0 = ga1 + mid_gap;
    let gb1 = gb0 + l;
    let cell_w = gb1 + 680;

    let y_n0 = 500;
    let y_n1 = y_n0 + wn;
    let y_p0 = y_n1 + 860;
    let y_p1 = y_p0 + wp;
    let y_vdd0 = y_p1 + 260;
    let y_vdd1 = y_vdd0 + 240;

    let mut c = LayoutCell::new("sky130_nand2");

    // NWELL + continuous NMOS/PMOS diffusions
    c.add_rect(Sky130Layer::Nwell, 0, y_p0 - 220, cell_w, y_p1 + 220);
    c.add_rect(Sky130Layer::Diff, 180, y_n0, gb1 + 500, y_n1);
    c.add_rect(Sky130Layer::Nsdm, 120, y_n0 - 60, gb1 + 560, y_n1 + 60);
    c.add_rect(Sky130Layer::Diff, 180, y_p0, gb1 + 500, y_p1);
    c.add_rect(Sky130Layer::Psdm, 120, y_p0 - 60, gb1 + 560, y_p1 + 60);

    // Gate A & Gate B vertical Poly + contact pads at y_gcy = y_n1 + 200
    let y_gcy = y_n1 + 200;
    for (gx0, gx1, pin) in [(ga0, ga1, "A"), (gb0, gb1, "B")] {
        let cx = gx0 + l / 2;
        c.add_rect(Sky130Layer::Poly, gx0, y_n0 - 160, gx1, y_p1 + 160);
        c.add_rect(
            Sky130Layer::Poly,
            cx - 115,
            y_gcy - 105,
            cx + 115,
            y_gcy + 105,
        );
        c.add_rect(Sky130Layer::Licon, cx - 85, y_gcy - 85, cx + 85, y_gcy + 85);
        c.add_rect(
            Sky130Layer::Li1,
            cx - 115,
            y_gcy - 105,
            cx + 115,
            y_gcy + 105,
        );
        c.add_rect(Sky130Layer::Mcon, cx - 85, y_gcy - 85, cx + 85, y_gcy + 85);
        c.add_rect(
            Sky130Layer::Met1,
            cx - 115,
            y_gcy - 105,
            cx + 115,
            y_gcy + 105,
        );
        c.add_label(Sky130Layer::Met1Label, cx, y_gcy, pin);
    }

    let n_cy = (y_n0 + y_n1) / 2;
    let p_cy = (y_p0 + y_p1) / 2;

    // Left NMOS source -> VSS
    c.add_rect(Sky130Layer::Licon, 215, n_cy - 85, 385, n_cy + 85);
    c.add_rect(Sky130Layer::Li1, 180, 0, 420, y_n1);
    c.add_rect(Sky130Layer::Mcon, 215, 35, 385, 205);

    // Left & Right PMOS sources -> VDD (2 parallel PMOS)
    let rx0 = gb1 + 260;
    let rx1 = gb1 + 500;
    let rcx = gb1 + 380;
    c.add_rect(Sky130Layer::Licon, 215, p_cy - 85, 385, p_cy + 85);
    c.add_rect(Sky130Layer::Li1, 180, y_p0, 420, y_vdd1);
    c.add_rect(Sky130Layer::Mcon, 215, y_vdd0 + 35, 385, y_vdd0 + 205);

    c.add_rect(Sky130Layer::Licon, rcx - 85, p_cy - 85, rcx + 85, p_cy + 85);
    c.add_rect(Sky130Layer::Li1, rx0, y_p0, rx1, y_vdd1);
    c.add_rect(
        Sky130Layer::Mcon,
        rcx - 85,
        y_vdd0 + 35,
        rcx + 85,
        y_vdd0 + 205,
    );

    // Output Y: connects center PMOS drain + right NMOS drain via horizontal Met1 bus
    let mcx = ga1 + mid_gap / 2;
    let y_bus0 = y_n1 + 480;
    let y_bus1 = y_n1 + 660;
    let y_bus_cy = (y_bus0 + y_bus1) / 2;

    // Center PMOS drain down to Y Met1 bus
    c.add_rect(Sky130Layer::Licon, mcx - 85, p_cy - 85, mcx + 85, p_cy + 85);
    c.add_rect(Sky130Layer::Li1, mcx - 110, y_bus0, mcx + 110, y_p1);
    c.add_rect(
        Sky130Layer::Mcon,
        mcx - 85,
        y_bus_cy - 85,
        mcx + 85,
        y_bus_cy + 85,
    );

    // Right NMOS drain up to Y Met1 bus (leaves 200 nm Li1 clearance below y_p0)
    c.add_rect(Sky130Layer::Licon, rcx - 85, n_cy - 85, rcx + 85, n_cy + 85);
    c.add_rect(Sky130Layer::Li1, rx0, y_n0, rx1, y_bus1);
    c.add_rect(
        Sky130Layer::Mcon,
        rcx - 85,
        y_bus_cy - 85,
        rcx + 85,
        y_bus_cy + 85,
    );

    // Horizontal Y Met1 bus linking center PMOS drain and right NMOS drain
    c.add_rect(Sky130Layer::Met1, mcx - 110, y_bus0, rx1, y_bus1);
    c.add_label(Sky130Layer::Met1Label, (mcx + rcx) / 2, y_bus_cy, "Y");

    // Power rails
    c.add_rect(Sky130Layer::Met1, 0, 0, cell_w, 240);
    c.add_label(Sky130Layer::Met1Label, cell_w / 2, 120, "VSS");
    c.add_rect(Sky130Layer::Met1, 0, y_vdd0, cell_w, y_vdd1);
    c.add_label(
        Sky130Layer::Met1Label,
        cell_w / 2,
        (y_vdd0 + y_vdd1) / 2,
        "VDD",
    );

    c
}

/// Parametric SKY130A 2-Input CMOS NOR (`sky130_nor2`) — 2 parallel NMOS, 2 series PMOS.
pub fn build_sky130_nor2(w_n_nm: i32, w_p_nm: i32, l_nm: i32) -> LayoutCell {
    let wn = w_n_nm.max(240);
    let wp = w_p_nm.max(420);
    let l = l_nm.max(150);

    let ga0 = 680;
    let ga1 = ga0 + l;
    let mid_gap = 640;
    let gb0 = ga1 + mid_gap;
    let gb1 = gb0 + l;
    let cell_w = gb1 + 680;

    let y_n0 = 500;
    let y_n1 = y_n0 + wn;
    let y_p0 = y_n1 + 860;
    let y_p1 = y_p0 + wp;
    let y_vdd0 = y_p1 + 260;
    let y_vdd1 = y_vdd0 + 240;

    let mut c = LayoutCell::new("sky130_nor2");

    c.add_rect(Sky130Layer::Nwell, 0, y_p0 - 220, cell_w, y_p1 + 220);
    c.add_rect(Sky130Layer::Diff, 180, y_n0, gb1 + 500, y_n1);
    c.add_rect(Sky130Layer::Nsdm, 120, y_n0 - 60, gb1 + 560, y_n1 + 60);
    c.add_rect(Sky130Layer::Diff, 180, y_p0, gb1 + 500, y_p1);
    c.add_rect(Sky130Layer::Psdm, 120, y_p0 - 60, gb1 + 560, y_p1 + 60);

    // Gate A & Gate B pads in upper gap (y_gcy = y_n1 + 660) leaving lower gap for Y bus
    let y_gcy = y_n1 + 660;
    for (gx0, gx1, pin) in [(ga0, ga1, "A"), (gb0, gb1, "B")] {
        let cx = gx0 + l / 2;
        c.add_rect(Sky130Layer::Poly, gx0, y_n0 - 160, gx1, y_p1 + 160);
        c.add_rect(
            Sky130Layer::Poly,
            cx - 115,
            y_gcy - 105,
            cx + 115,
            y_gcy + 105,
        );
        c.add_rect(Sky130Layer::Licon, cx - 85, y_gcy - 85, cx + 85, y_gcy + 85);
        c.add_rect(
            Sky130Layer::Li1,
            cx - 115,
            y_gcy - 105,
            cx + 115,
            y_gcy + 105,
        );
        c.add_rect(Sky130Layer::Mcon, cx - 85, y_gcy - 85, cx + 85, y_gcy + 85);
        c.add_rect(
            Sky130Layer::Met1,
            cx - 115,
            y_gcy - 105,
            cx + 115,
            y_gcy + 105,
        );
        c.add_label(Sky130Layer::Met1Label, cx, y_gcy, pin);
    }

    let n_cy = (y_n0 + y_n1) / 2;
    let p_cy = (y_p0 + y_p1) / 2;
    let rx0 = gb1 + 260;
    let rx1 = gb1 + 500;
    let rcx = gb1 + 380;

    // Left & Right NMOS sources -> VSS (2 parallel NMOS)
    c.add_rect(Sky130Layer::Licon, 215, n_cy - 85, 385, n_cy + 85);
    c.add_rect(Sky130Layer::Li1, 180, 0, 420, y_n1);
    c.add_rect(Sky130Layer::Mcon, 215, 35, 385, 205);

    c.add_rect(Sky130Layer::Licon, rcx - 85, n_cy - 85, rcx + 85, n_cy + 85);
    c.add_rect(Sky130Layer::Li1, rx0, 0, rx1, y_n1);
    c.add_rect(Sky130Layer::Mcon, rcx - 85, 35, rcx + 85, 205);

    // Left PMOS source -> VDD (2 series PMOS share uncontacted middle diffusion)
    c.add_rect(Sky130Layer::Licon, 215, p_cy - 85, 385, p_cy + 85);
    c.add_rect(Sky130Layer::Li1, 180, y_p0, 420, y_vdd1);
    c.add_rect(Sky130Layer::Mcon, 215, y_vdd0 + 35, 385, y_vdd0 + 205);

    // Output Y bus in lower gap (y_n1 + 200 .. y_n1 + 380), 175 nm below Gate A/B pads
    let mcx = ga1 + mid_gap / 2;
    let y_bus0 = y_n1 + 200;
    let y_bus1 = y_n1 + 380;
    let y_bus_cy = (y_bus0 + y_bus1) / 2;

    // Center NMOS drain up to Y bus
    c.add_rect(Sky130Layer::Licon, mcx - 85, n_cy - 85, mcx + 85, n_cy + 85);
    c.add_rect(Sky130Layer::Li1, mcx - 110, y_n0, mcx + 110, y_bus1);
    c.add_rect(
        Sky130Layer::Mcon,
        mcx - 85,
        y_bus_cy - 85,
        mcx + 85,
        y_bus_cy + 85,
    );

    // Right PMOS drain down to Y bus (leaves 200 nm Li1 clearance above y_n1)
    c.add_rect(Sky130Layer::Licon, rcx - 85, p_cy - 85, rcx + 85, p_cy + 85);
    c.add_rect(Sky130Layer::Li1, rx0, y_bus0, rx1, y_p1);
    c.add_rect(
        Sky130Layer::Mcon,
        rcx - 85,
        y_bus_cy - 85,
        rcx + 85,
        y_bus_cy + 85,
    );

    c.add_rect(Sky130Layer::Met1, mcx - 110, y_bus0, rx1, y_bus1);
    c.add_label(Sky130Layer::Met1Label, (mcx + rcx) / 2, y_bus_cy, "Y");

    c.add_rect(Sky130Layer::Met1, 0, 0, cell_w, 240);
    c.add_label(Sky130Layer::Met1Label, cell_w / 2, 120, "VSS");
    c.add_rect(Sky130Layer::Met1, 0, y_vdd0, cell_w, y_vdd1);
    c.add_label(
        Sky130Layer::Met1Label,
        cell_w / 2,
        (y_vdd0 + y_vdd1) / 2,
        "VDD",
    );

    c
}

/// Hierarchical 2-stage CMOS Buffer library (`sky130_buf2` instantiating two `sky130_inv1` SREFs
/// connected via `Via1` + `Met2`).
pub fn build_sky130_buf2_library() -> LayoutLibrary {
    let wn = 420;
    let wp = 840;
    let l = 150;
    let inv = build_sky130_inv1(wn, wp, l);
    let cell_w = 1360 + l;
    let gcy = 500 + wn + 420 / 2;

    let mut top = LayoutCell::new("sky130_buf2");
    top.add_ref("sky130_inv1", 0, 0);
    top.add_ref("sky130_inv1", cell_w, 0);

    // Connect U0.Y (dcx = 1060 + l) to U1.A (cell_w + 680 + l/2) via Via1 + Met2
    let u0_y_x = 1060 + l;
    let u1_a_x = cell_w + 680 + l / 2;
    top.add_rect(
        Sky130Layer::Via1,
        u0_y_x - 75,
        gcy - 75,
        u0_y_x + 75,
        gcy + 75,
    );
    top.add_rect(
        Sky130Layer::Via1,
        u1_a_x - 75,
        gcy - 75,
        u1_a_x + 75,
        gcy + 75,
    );
    top.add_rect(
        Sky130Layer::Met2,
        u0_y_x - 105,
        gcy - 105,
        u1_a_x + 105,
        gcy + 105,
    );

    // Top-level I/O labels
    top.add_label(Sky130Layer::Met1Label, 680 + l / 2, gcy, "A");
    top.add_label(Sky130Layer::Met1Label, cell_w + 1060 + l, gcy, "Y");

    let mut lib = LayoutLibrary::new("EP_SKY130_LIB");
    lib.add_cell(inv);
    lib.add_cell(top);
    lib
}

/// Pitch-matched inverter subcell for multi-cell standard-cell composition (`gap_nm` aligns NWELL/VDD).
fn build_sky130_inv1_stage(
    cell_name: &str,
    w_n_nm: i32,
    w_p_nm: i32,
    l_nm: i32,
    gap_nm: i32,
    gate_y_offset_nm: i32,
) -> LayoutCell {
    let wn = w_n_nm.max(240);
    let wp = w_p_nm.max(420);
    let l = l_nm.max(150);

    let cell_w = 1360 + l;
    let y_n0 = 500;
    let y_n1 = y_n0 + wn;
    let y_p0 = y_n1 + gap_nm;
    let y_p1 = y_p0 + wp;
    let y_vdd0 = y_p1 + 260;
    let y_vdd1 = y_vdd0 + 240;

    let mut c = LayoutCell::new(cell_name);

    c.add_rect(Sky130Layer::Nwell, 0, y_p0 - 220, cell_w, y_p1 + 220);
    c.add_rect(Sky130Layer::Diff, 180, y_n0, 1180 + l, y_n1);
    c.add_rect(Sky130Layer::Nsdm, 120, y_n0 - 60, 1240 + l, y_n1 + 60);
    c.add_rect(Sky130Layer::Diff, 180, y_p0, 1180 + l, y_p1);
    c.add_rect(Sky130Layer::Psdm, 120, y_p0 - 60, 1240 + l, y_p1 + 60);

    let gx0 = 680;
    let gx1 = gx0 + l;
    let gcx = gx0 + l / 2;
    let gcy = y_n1 + gate_y_offset_nm;
    c.add_rect(Sky130Layer::Poly, gx0, y_n0 - 160, gx1, y_p1 + 160);
    c.add_rect(
        Sky130Layer::Poly,
        gcx - 115,
        gcy - 110,
        gcx + 115,
        gcy + 110,
    );

    c.add_rect(Sky130Layer::Licon, gcx - 85, gcy - 85, gcx + 85, gcy + 85);
    c.add_rect(Sky130Layer::Li1, gcx - 120, gcy - 105, gcx + 120, gcy + 105);
    c.add_rect(Sky130Layer::Mcon, gcx - 85, gcy - 85, gcx + 85, gcy + 85);
    c.add_rect(
        Sky130Layer::Met1,
        gcx - 120,
        gcy - 105,
        gcx + 120,
        gcy + 105,
    );

    let sx0 = 180;
    let sx1 = 420;
    let scx = 300;
    let n_cy = (y_n0 + y_n1) / 2;
    let p_cy = (y_p0 + y_p1) / 2;

    c.add_rect(Sky130Layer::Licon, scx - 85, n_cy - 85, scx + 85, n_cy + 85);
    c.add_rect(Sky130Layer::Li1, sx0, 0, sx1, y_n1);
    c.add_rect(Sky130Layer::Mcon, scx - 85, 35, scx + 85, 205);

    c.add_rect(Sky130Layer::Licon, scx - 85, p_cy - 85, scx + 85, p_cy + 85);
    c.add_rect(Sky130Layer::Li1, sx0, y_p0, sx1, y_vdd1);
    c.add_rect(
        Sky130Layer::Mcon,
        scx - 85,
        y_vdd0 + 35,
        scx + 85,
        y_vdd0 + 205,
    );

    let dx0 = 940 + l;
    let dx1 = 1180 + l;
    let dcx = 1060 + l;
    c.add_rect(Sky130Layer::Licon, dcx - 85, n_cy - 85, dcx + 85, n_cy + 85);
    c.add_rect(Sky130Layer::Licon, dcx - 85, p_cy - 85, dcx + 85, p_cy + 85);
    c.add_rect(Sky130Layer::Li1, dx0, y_n0, dx1, y_p1);
    c.add_rect(Sky130Layer::Mcon, dcx - 85, gcy - 85, dcx + 85, gcy + 85);
    c.add_rect(Sky130Layer::Met1, dx0, gcy - 105, dx1, gcy + 105);

    c.add_rect(Sky130Layer::Met1, 0, 0, cell_w, 240);
    c.add_rect(Sky130Layer::Met1, 0, y_vdd0, cell_w, y_vdd1);
    c
}

/// Hierarchical SKY130A 2-Input CMOS AND (`sky130_and2` = `sky130_nand2_stage` + `sky130_inv1_stage`).
pub fn build_sky130_and2_library(w_n_nm: i32, w_p_nm: i32, l_nm: i32) -> LayoutLibrary {
    let wn = w_n_nm.max(240);
    let wp = w_p_nm.max(420);
    let l = l_nm.max(150);

    let mut stage0 = build_sky130_nand2(wn, wp, l);
    stage0.name = "sky130_nand2_stage".to_string();
    let y_n1 = 500 + wn;
    let y_bus_cy = stage0
        .labels
        .iter()
        .find(|lb| lb.text == "Y")
        .map(|lb| lb.y_nm)
        .unwrap_or(y_n1 + 570);
    let ab_labels: Vec<LayoutLabel> = stage0
        .labels
        .iter()
        .filter(|lb| lb.text == "A" || lb.text == "B")
        .cloned()
        .collect();
    stage0
        .labels
        .retain(|lb| lb.text == "VDD" || lb.text == "VSS");
    let stage1 = build_sky130_inv1_stage("sky130_inv1_stage", wn, wp, l, 860, y_bus_cy - y_n1);

    let gb1 = 680 + l + 640 + l;
    let nand_w = gb1 + 680;

    let mut top = LayoutCell::new("sky130_and2");
    top.add_ref("sky130_nand2_stage", 0, 0);
    top.add_ref("sky130_inv1_stage", nand_w, 0);

    let u0_y_x = gb1 + 380;
    let u1_a_x = nand_w + 680 + l / 2;
    top.add_rect(
        Sky130Layer::Met1,
        u0_y_x - 105,
        y_bus_cy - 105,
        u0_y_x + 105,
        y_bus_cy + 105,
    );
    top.add_rect(
        Sky130Layer::Via1,
        u0_y_x - 75,
        y_bus_cy - 75,
        u0_y_x + 75,
        y_bus_cy + 75,
    );
    top.add_rect(
        Sky130Layer::Via1,
        u1_a_x - 75,
        y_bus_cy - 75,
        u1_a_x + 75,
        y_bus_cy + 75,
    );
    top.add_rect(
        Sky130Layer::Met2,
        u0_y_x - 105,
        y_bus_cy - 105,
        u1_a_x + 105,
        y_bus_cy + 105,
    );
    for lb in ab_labels {
        top.add_label(lb.layer, lb.x_nm, lb.y_nm, lb.text);
    }
    top.add_label(Sky130Layer::Met1Label, nand_w + 1060 + l, y_bus_cy, "Y");

    let mut lib = LayoutLibrary::new("EP_SKY130_LIB");
    lib.add_cell(stage0);
    lib.add_cell(stage1);
    lib.add_cell(top);
    lib
}

/// Hierarchical SKY130A 2-Input CMOS OR (`sky130_or2` = `sky130_nor2_stage` + `sky130_inv1_stage`).
pub fn build_sky130_or2_library(w_n_nm: i32, w_p_nm: i32, l_nm: i32) -> LayoutLibrary {
    let wn = w_n_nm.max(240);
    let wp = w_p_nm.max(420);
    let l = l_nm.max(150);

    let mut stage0 = build_sky130_nor2(wn, wp, l);
    stage0.name = "sky130_nor2_stage".to_string();
    let y_n1 = 500 + wn;
    let y_bus_cy = stage0
        .labels
        .iter()
        .find(|lb| lb.text == "Y")
        .map(|lb| lb.y_nm)
        .unwrap_or(y_n1 + 290);
    let ab_labels: Vec<LayoutLabel> = stage0
        .labels
        .iter()
        .filter(|lb| lb.text == "A" || lb.text == "B")
        .cloned()
        .collect();
    stage0
        .labels
        .retain(|lb| lb.text == "VDD" || lb.text == "VSS");
    let stage1 = build_sky130_inv1_stage("sky130_inv1_stage", wn, wp, l, 860, y_bus_cy - y_n1);

    let gb1 = 680 + l + 640 + l;
    let nor_w = gb1 + 680;

    let mut top = LayoutCell::new("sky130_or2");
    top.add_ref("sky130_nor2_stage", 0, 0);
    top.add_ref("sky130_inv1_stage", nor_w, 0);

    let u0_y_x = gb1 + 380;
    let u1_a_x = nor_w + 680 + l / 2;
    top.add_rect(
        Sky130Layer::Met1,
        u0_y_x - 105,
        y_bus_cy - 105,
        u0_y_x + 105,
        y_bus_cy + 105,
    );
    top.add_rect(
        Sky130Layer::Via1,
        u0_y_x - 75,
        y_bus_cy - 75,
        u0_y_x + 75,
        y_bus_cy + 75,
    );
    top.add_rect(
        Sky130Layer::Via1,
        u1_a_x - 75,
        y_bus_cy - 75,
        u1_a_x + 75,
        y_bus_cy + 75,
    );
    top.add_rect(
        Sky130Layer::Met2,
        u0_y_x - 105,
        y_bus_cy - 105,
        u1_a_x + 105,
        y_bus_cy + 105,
    );
    for lb in ab_labels {
        top.add_label(lb.layer, lb.x_nm, lb.y_nm, lb.text);
    }
    top.add_label(Sky130Layer::Met1Label, nor_w + 1060 + l, y_bus_cy, "Y");

    let mut lib = LayoutLibrary::new("EP_SKY130_LIB");
    lib.add_cell(stage0);
    lib.add_cell(stage1);
    lib.add_cell(top);
    lib
}
/// Hierarchical 3-stage SKY130A Inverter Chain (`sky130_inv3_chain` = 3x `sky130_inv1_unit`).
pub fn build_sky130_inv3_chain_library(w_n_nm: i32, w_p_nm: i32, l_nm: i32) -> LayoutLibrary {
    let wn = w_n_nm.max(240);
    let wp = w_p_nm.max(420);
    let l = l_nm.max(150);

    let mut unit = build_sky130_inv1(wn, wp, l);
    unit.name = "sky130_inv1_unit".to_string();
    unit.labels.retain(|lb| lb.text != "A" && lb.text != "Y");

    let cell_w = 1360 + l;
    let gcy = 500 + wn + 210;

    let mut top = LayoutCell::new("sky130_inv3_chain");
    top.add_ref("sky130_inv1_unit", 0, 0);
    top.add_ref("sky130_inv1_unit", cell_w, 0);
    top.add_ref("sky130_inv1_unit", 2 * cell_w, 0);

    for stage in 0..2 {
        let x_out = stage * cell_w + 1060 + l;
        let x_in = (stage + 1) * cell_w + 680 + l / 2;
        top.add_rect(
            Sky130Layer::Via1,
            x_out - 75,
            gcy - 75,
            x_out + 75,
            gcy + 75,
        );
        top.add_rect(Sky130Layer::Via1, x_in - 75, gcy - 75, x_in + 75, gcy + 75);
        top.add_rect(
            Sky130Layer::Met2,
            x_out - 105,
            gcy - 105,
            x_in + 105,
            gcy + 105,
        );
    }

    top.add_label(Sky130Layer::Met1Label, 680 + l / 2, gcy, "A");
    top.add_label(Sky130Layer::Met1Label, 2 * cell_w + 1060 + l, gcy, "Y");

    let mut lib = LayoutLibrary::new("EP_SKY130_LIB");
    lib.add_cell(unit);
    lib.add_cell(top);
    lib
}
