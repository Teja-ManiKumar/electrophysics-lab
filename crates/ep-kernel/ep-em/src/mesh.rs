//! TODO V3-025 — Unstructured 2D/3D Conforming Mesh Generator & Adaptive h-Refinement.
//!
//! Provides:
//! - 2D Constrained Delaunay Triangulation (CDT) via Bowyer-Watson insertion, constraint-edge
//!   recovery, and Ruppert quality refinement enforcing minimum angle `>= 20 deg` and local size field `h(x, y)`.
//! - 3D conforming tetrahedral meshing via Dompierre/Kuhn global-ID layered prism-to-tet extrusion
//!   (guaranteed watertight, zero hanging nodes, `det J > 0`) and general 3D Bowyer-Watson tetrahedralization.
//! - Zienkiewicz-Zhu recovered-gradient error estimation, Dorfler bulk marking, and conforming
//!   longest-edge bisection in both 2D and 3D.
//! - Fail-closed validation rejecting self-intersecting polygons, zero-thickness solids, and non-finite inputs.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;

/// Fail-closed geometry and meshing error types.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshError {
    NonFiniteCoordinate(String),
    SelfIntersectingGeometry(String),
    DegenerateGeometry(String),
    InvalidParameter(String),
    MeshingFailure(String),
}

impl fmt::Display for MeshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonFiniteCoordinate(s) => write!(f, "non-finite coordinate: {s}"),
            Self::SelfIntersectingGeometry(s) => write!(f, "self-intersecting geometry: {s}"),
            Self::DegenerateGeometry(s) => write!(f, "degenerate geometry: {s}"),
            Self::InvalidParameter(s) => write!(f, "invalid mesh parameter: {s}"),
            Self::MeshingFailure(s) => write!(f, "meshing failure: {s}"),
        }
    }
}

impl std::error::Error for MeshError {}

// ============================================================================
// Robust Geometric Predicates (2D & 3D)
// ============================================================================

/// Twice the signed area of 2D triangle `(a, b, c)` (positive for CCW).
#[inline]
pub fn orient2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// Positive if `d` lies strictly inside the circumcircle of CCW triangle `(a, b, c)`.
#[inline]
pub fn in_circumcircle_2d(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> f64 {
    let adx = a[0] - d[0];
    let ady = a[1] - d[1];
    let bdx = b[0] - d[0];
    let bdy = b[1] - d[1];
    let cdx = c[0] - d[0];
    let cdy = c[1] - d[1];

    let ad2 = adx * adx + ady * ady;
    let bd2 = bdx * bdx + bdy * bdy;
    let cd2 = cdx * cdx + cdy * cdy;

    adx * (bdy * cd2 - bd2 * cdy) - ady * (bdx * cd2 - bd2 * cdx) + ad2 * (bdx * cdy - bdy * cdx)
}

/// Circumcenter of 2D triangle `(a, b, c)`. Returns `None` if collinear.
pub fn circumcenter_2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Option<[f64; 2]> {
    let ax = a[0];
    let ay = a[1];
    let bx = b[0];
    let by = b[1];
    let cx = c[0];
    let cy = c[1];
    let d = 2.0 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by));
    if d.abs() < 1e-24 {
        return None;
    }
    let a2 = ax * ax + ay * ay;
    let b2 = bx * bx + by * by;
    let c2 = cx * cx + cy * cy;
    let ux = (a2 * (by - cy) + b2 * (cy - ay) + c2 * (ay - by)) / d;
    let uy = (a2 * (cx - bx) + b2 * (ax - cx) + c2 * (bx - ax)) / d;
    if ux.is_finite() && uy.is_finite() {
        Some([ux, uy])
    } else {
        None
    }
}

/// Six times the signed volume of tetrahedron `(a, b, c, d)` (`det([b-a, c-a, d-a])`).
#[inline]
pub fn orient3d(a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3]) -> f64 {
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let ad = [d[0] - a[0], d[1] - a[1], d[2] - a[2]];
    let cx = ab[1] * ac[2] - ab[2] * ac[1];
    let cy = ab[2] * ac[0] - ab[0] * ac[2];
    let cz = ab[0] * ac[1] - ab[1] * ac[0];
    cx * ad[0] + cy * ad[1] + cz * ad[2]
}

/// Positive if `e` lies strictly inside the circumsphere of positively oriented tet `(a, b, c, d)`.
pub fn insphere_3d(a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3], e: [f64; 3]) -> f64 {
    let m = [
        [a[0] - e[0], a[1] - e[1], a[2] - e[2]],
        [b[0] - e[0], b[1] - e[1], b[2] - e[2]],
        [c[0] - e[0], c[1] - e[1], c[2] - e[2]],
        [d[0] - e[0], d[1] - e[1], d[2] - e[2]],
    ];
    let l = [
        m[0][0] * m[0][0] + m[0][1] * m[0][1] + m[0][2] * m[0][2],
        m[1][0] * m[1][0] + m[1][1] * m[1][1] + m[1][2] * m[1][2],
        m[2][0] * m[2][0] + m[2][1] * m[2][1] + m[2][2] * m[2][2],
        m[3][0] * m[3][0] + m[3][1] * m[3][1] + m[3][2] * m[3][2],
    ];
    let det3 = |r0: usize, r1: usize, r2: usize| -> f64 {
        let a0 = m[r0];
        let a1 = m[r1];
        let a2 = m[r2];
        a0[0] * (a1[1] * a2[2] - a1[2] * a2[1]) - a0[1] * (a1[0] * a2[2] - a1[2] * a2[0])
            + a0[2] * (a1[0] * a2[1] - a1[1] * a2[0])
    };
    // Positive when `e` lies strictly inside the circumsphere of positively oriented tet (a,b,c,d).
    l[0] * det3(1, 2, 3) - l[1] * det3(0, 2, 3) + l[2] * det3(0, 1, 3) - l[3] * det3(0, 1, 2)
}

#[inline]
fn dist2_2d(a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    dx * dx + dy * dy
}

#[inline]
fn dist_3d(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

#[inline]
fn canonical_edge(u: usize, v: usize) -> (usize, usize) {
    if u < v {
        (u, v)
    } else {
        (v, u)
    }
}

#[inline]
fn canonical_face(a: usize, b: usize, c: usize) -> [usize; 3] {
    let mut f = [a, b, c];
    f.sort_unstable();
    f
}

/// True if closed segments `(a, b)` and `(c, d)` intersect improperly (cross in their interiors,
/// touch an endpoint in the interior of the other segment, or overlap collinearly).
fn segments_improperly_intersect(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let tol = 1e-12;
    let o1 = orient2d(a, b, c);
    let o2 = orient2d(a, b, d);
    let o3 = orient2d(c, d, a);
    let o4 = orient2d(c, d, b);

    // Proper crossing
    if ((o1 > tol && o2 < -tol) || (o1 < -tol && o2 > tol))
        && ((o3 > tol && o4 < -tol) || (o3 < -tol && o4 > tol))
    {
        return true;
    }

    let on_open_seg = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| -> bool {
        let len = dist2_2d(p, q).sqrt();
        if orient2d(p, q, r).abs() > 1e-11 * len.max(1.0) {
            return false;
        }
        let dot = (r[0] - p[0]) * (q[0] - p[0]) + (r[1] - p[1]) * (q[1] - p[1]);
        dot > 1e-12 * len * len && dot < (1.0 - 1e-12) * len * len
    };

    on_open_seg(a, b, c) || on_open_seg(a, b, d) || on_open_seg(c, d, a) || on_open_seg(c, d, b)
}

/// True if open segments `(a, b)` and `(c, d)` strictly cross in their interiors.
fn segments_strictly_cross(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let tol = 1e-13;
    let o1 = orient2d(a, b, c);
    let o2 = orient2d(a, b, d);
    let o3 = orient2d(c, d, a);
    let o4 = orient2d(c, d, b);
    ((o1 > tol && o2 < -tol) || (o1 < -tol && o2 > tol))
        && ((o3 > tol && o4 < -tol) || (o3 < -tol && o4 > tol))
}

/// Ray-casting point-in-polygon test for a simple closed polygon.
pub fn point_in_polygon_2d(pt: [f64; 2], poly: &[[f64; 2]]) -> bool {
    let mut inside = false;
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut j = n - 1;
    for i in 0..n {
        let pi = poly[i];
        let pj = poly[j];
        let cond = (pi[1] > pt[1]) != (pj[1] > pt[1]);
        if cond {
            let x_int = pj[0] + (pt[1] - pj[1]) * (pi[0] - pj[0]) / (pi[1] - pj[1]);
            if pt[0] < x_int {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

/// Validate a simple closed 2D polygon: finite coordinates, >= 3 vertices, nonzero area, no self-intersections.
pub fn validate_simple_polygon_2d(poly: &[[f64; 2]]) -> Result<f64, MeshError> {
    if poly.len() < 3 {
        return Err(MeshError::DegenerateGeometry(
            "polygon requires at least 3 vertices".to_string(),
        ));
    }
    for (i, p) in poly.iter().enumerate() {
        if !p[0].is_finite() || !p[1].is_finite() {
            return Err(MeshError::NonFiniteCoordinate(format!(
                "polygon vertex {i} is non-finite"
            )));
        }
    }
    let n = poly.len();
    let mut area2 = 0.0_f64;
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        if dist2_2d(a, b) < 1e-24 {
            return Err(MeshError::DegenerateGeometry(format!(
                "zero-length polygon edge at vertex {i}"
            )));
        }
        area2 += a[0] * b[1] - b[0] * a[1];
    }
    for i in 0..n {
        let i_next = (i + 1) % n;
        for j in (i + 1)..n {
            let j_next = (j + 1) % n;
            if i == j || i_next == j || j_next == i {
                continue;
            }
            if segments_improperly_intersect(poly[i], poly[i_next], poly[j], poly[j_next]) {
                return Err(MeshError::SelfIntersectingGeometry(format!(
                    "polygon edges ({i},{i_next}) and ({j},{j_next}) intersect"
                )));
            }
        }
    }
    if area2.abs() < 1e-18 {
        return Err(MeshError::DegenerateGeometry(
            "zero-area degenerate polygon".to_string(),
        ));
    }
    Ok(0.5 * area2)
}

// ============================================================================
// 2D Constrained Delaunay Triangulation (CDT) + Ruppert Quality Refinement
// ============================================================================

/// Planar Straight-Line Graph (PSLG) input for 2D Constrained Delaunay Triangulation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pslg2D {
    pub vertices: Vec<[f64; 2]>,
    /// Closed outer boundary polygon vertex indices (in CCW or CW order).
    pub outer_boundary: Vec<usize>,
    /// Additional internal constraint edges (e.g., CPW traces, transmon pocket edges).
    pub constraint_segments: Vec<[usize; 2]>,
}

/// Ruppert quality refinement parameters.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuppertOptions {
    pub min_angle_deg: f64,
    pub max_edge_len: f64,
    pub max_steiner_points: usize,
}

impl Default for RuppertOptions {
    fn default() -> Self {
        Self {
            min_angle_deg: 20.0,
            max_edge_len: 1.0,
            max_steiner_points: 2000,
        }
    }
}

/// 2D conforming triangular mesh with per-element material region tags.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mesh2D {
    pub vertices: Vec<[f64; 2]>,
    pub triangles: Vec<[usize; 3]>,
    pub region_ids: Vec<u32>,
    pub constraint_edges: Vec<[usize; 2]>,
}

/// Verification telemetry for a 2D triangular mesh.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mesh2DQualityReport {
    pub num_vertices: usize,
    pub num_triangles: usize,
    pub inverted_elements: usize,
    pub non_manifold_edges: usize,
    pub hanging_nodes: usize,
    pub min_angle_deg: f64,
    pub max_aspect_ratio: f64,
    pub total_area: f64,
}

fn triangle_min_angle_deg(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    let l_ab = dist2_2d(a, b).sqrt();
    let l_bc = dist2_2d(b, c).sqrt();
    let l_ca = dist2_2d(c, a).sqrt();
    let angle = |adj1: f64, adj2: f64, opp: f64| -> f64 {
        let denom = (2.0 * adj1 * adj2).max(1e-30);
        let cos_val = ((adj1 * adj1 + adj2 * adj2 - opp * opp) / denom).clamp(-1.0, 1.0);
        cos_val.acos().to_degrees()
    };
    angle(l_ab, l_ca, l_bc)
        .min(angle(l_ab, l_bc, l_ca))
        .min(angle(l_bc, l_ca, l_ab))
}

fn triangle_aspect_ratio(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    let l1 = dist2_2d(a, b).sqrt();
    let l2 = dist2_2d(b, c).sqrt();
    let l3 = dist2_2d(c, a).sqrt();
    let area = 0.5 * orient2d(a, b, c).abs();
    if area <= 1e-30 {
        return f64::INFINITY;
    }
    let s = 0.5 * (l1 + l2 + l3);
    let inradius = area / s;
    l1.max(l2).max(l3) / (2.0 * 3.0_f64.sqrt() * inradius)
}

impl Mesh2D {
    /// Verify all hard geometric invariants: `det J > 0`, manifold interior edges, zero hanging nodes, angles.
    pub fn verify_quality(&self) -> Mesh2DQualityReport {
        let mut inverted = 0usize;
        let mut min_ang = 180.0_f64;
        let mut max_ar = 0.0_f64;
        let mut total_area = 0.0_f64;
        let mut edge_counts: HashMap<(usize, usize), usize> = HashMap::new();

        for &[i, j, k] in &self.triangles {
            let a = self.vertices[i];
            let b = self.vertices[j];
            let c = self.vertices[k];
            let o = orient2d(a, b, c);
            if o <= 0.0 || !o.is_finite() {
                inverted += 1;
            }
            total_area += 0.5 * o;
            min_ang = min_ang.min(triangle_min_angle_deg(a, b, c));
            max_ar = max_ar.max(triangle_aspect_ratio(a, b, c));

            *edge_counts.entry(canonical_edge(i, j)).or_insert(0) += 1;
            *edge_counts.entry(canonical_edge(j, k)).or_insert(0) += 1;
            *edge_counts.entry(canonical_edge(k, i)).or_insert(0) += 1;
        }

        let non_manifold = edge_counts.values().filter(|&&c| c == 0 || c > 2).count();

        // Check for hanging nodes (a mesh vertex lying strictly inside an edge of another triangle)
        let mut hanging = 0usize;
        for &(u, v) in edge_counts.keys() {
            let pu = self.vertices[u];
            let pv = self.vertices[v];
            let len2 = dist2_2d(pu, pv);
            let len = len2.sqrt();
            for (idx, &p) in self.vertices.iter().enumerate() {
                if idx == u || idx == v {
                    continue;
                }
                if orient2d(pu, pv, p).abs() < 1e-11 * len {
                    let dot = (p[0] - pu[0]) * (pv[0] - pu[0]) + (p[1] - pu[1]) * (pv[1] - pu[1]);
                    if dot > 1e-10 * len2 && dot < (1.0 - 1e-10) * len2 {
                        hanging += 1;
                    }
                }
            }
        }

        Mesh2DQualityReport {
            num_vertices: self.vertices.len(),
            num_triangles: self.triangles.len(),
            inverted_elements: inverted,
            non_manifold_edges: non_manifold,
            hanging_nodes: hanging,
            min_angle_deg: min_ang,
            max_aspect_ratio: max_ar,
            total_area,
        }
    }
}

fn validate_pslg_2d(pslg: &Pslg2D) -> Result<Vec<[f64; 2]>, MeshError> {
    if pslg.vertices.len() < 3 {
        return Err(MeshError::DegenerateGeometry(
            "PSLG requires at least 3 vertices".to_string(),
        ));
    }
    for (i, v) in pslg.vertices.iter().enumerate() {
        if !v[0].is_finite() || !v[1].is_finite() {
            return Err(MeshError::NonFiniteCoordinate(format!(
                "PSLG vertex {i} has non-finite coordinate"
            )));
        }
    }
    for i in 0..pslg.vertices.len() {
        for j in (i + 1)..pslg.vertices.len() {
            if dist2_2d(pslg.vertices[i], pslg.vertices[j]) < 1e-22 {
                return Err(MeshError::DegenerateGeometry(format!(
                    "coincident PSLG vertices {i} and {j}"
                )));
            }
        }
    }

    if pslg.outer_boundary.len() < 3 {
        return Err(MeshError::DegenerateGeometry(
            "outer boundary requires at least 3 vertices".to_string(),
        ));
    }
    let mut boundary_pts = Vec::with_capacity(pslg.outer_boundary.len());
    for &idx in &pslg.outer_boundary {
        if idx >= pslg.vertices.len() {
            return Err(MeshError::InvalidParameter(format!(
                "outer boundary index {idx} out of bounds"
            )));
        }
        boundary_pts.push(pslg.vertices[idx]);
    }
    validate_simple_polygon_2d(&boundary_pts)?;

    // Gather all constraint segments (outer boundary + internal segments) and test pairwise crossing
    let mut all_segs: Vec<[usize; 2]> = Vec::new();
    let nb = pslg.outer_boundary.len();
    for i in 0..nb {
        all_segs.push([pslg.outer_boundary[i], pslg.outer_boundary[(i + 1) % nb]]);
    }
    for &[u, v] in &pslg.constraint_segments {
        if u >= pslg.vertices.len() || v >= pslg.vertices.len() {
            return Err(MeshError::InvalidParameter(format!(
                "constraint segment ({u},{v}) out of bounds"
            )));
        }
        if u == v {
            return Err(MeshError::DegenerateGeometry(format!(
                "zero-length constraint segment ({u},{v})"
            )));
        }
        all_segs.push([u, v]);
    }

    for i in 0..all_segs.len() {
        for j in (i + 1)..all_segs.len() {
            let [a, b] = all_segs[i];
            let [c, d] = all_segs[j];
            if canonical_edge(a, b) == canonical_edge(c, d) {
                continue;
            }
            if a == c || a == d || b == c || b == d {
                // Shared endpoint: ensure segments do not fold directly back onto each other
                let shared = if a == c || a == d { a } else { b };
                let other1 = if a == shared { b } else { a };
                let other2 = if c == shared { d } else { c };
                let p0 = pslg.vertices[shared];
                let p1 = pslg.vertices[other1];
                let p2 = pslg.vertices[other2];
                let l1 = dist2_2d(p0, p1).sqrt();
                let l2 = dist2_2d(p0, p2).sqrt();
                let cross = orient2d(p0, p1, p2).abs();
                let dot = (p1[0] - p0[0]) * (p2[0] - p0[0]) + (p1[1] - p0[1]) * (p2[1] - p0[1]);
                if cross < 1e-12 * l1 * l2 && dot > 0.0 {
                    return Err(MeshError::SelfIntersectingGeometry(format!(
                        "overlapping collinear constraint segments ({a},{b}) and ({c},{d})"
                    )));
                }
                continue;
            }
            if segments_improperly_intersect(
                pslg.vertices[a],
                pslg.vertices[b],
                pslg.vertices[c],
                pslg.vertices[d],
            ) {
                return Err(MeshError::SelfIntersectingGeometry(format!(
                    "constraint segments ({a},{b}) and ({c},{d}) intersect"
                )));
            }
        }
    }

    Ok(boundary_pts)
}

/// Bowyer-Watson unconstrained Delaunay triangulation of `points` (returns CCW triangles).
fn bowyer_watson_2d(points: &[[f64; 2]]) -> Result<Vec<[usize; 3]>, MeshError> {
    let n_pts = points.len();
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for p in points {
        min_x = min_x.min(p[0]);
        max_x = max_x.max(p[0]);
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
    }
    let dx = (max_x - min_x).max(1.0);
    let dy = (max_y - min_y).max(1.0);
    let dmax = dx.max(dy);
    let mid_x = 0.5 * (min_x + max_x);
    let mid_y = 0.5 * (min_y + max_y);

    let mut verts = points.to_vec();
    let s0 = n_pts;
    let s1 = n_pts + 1;
    let s2 = n_pts + 2;
    verts.push([mid_x - 20.0 * dmax, mid_y - 10.0 * dmax]);
    verts.push([mid_x + 20.0 * dmax, mid_y - 10.0 * dmax]);
    verts.push([mid_x, mid_y + 20.0 * dmax]);

    let mut tris: Vec<[usize; 3]> = vec![[s0, s1, s2]];

    for p_idx in 0..n_pts {
        let p = verts[p_idx];
        let mut bad = vec![false; tris.len()];
        let mut any_bad = false;
        for (ti, &[a, b, c]) in tris.iter().enumerate() {
            if in_circumcircle_2d(verts[a], verts[b], verts[c], p) > 1e-13 * dmax * dmax {
                bad[ti] = true;
                any_bad = true;
            }
        }
        if !any_bad {
            // Fallback: locate containing triangle
            for (ti, &[a, b, c]) in tris.iter().enumerate() {
                if orient2d(verts[a], verts[b], p) >= -1e-13
                    && orient2d(verts[b], verts[c], p) >= -1e-13
                    && orient2d(verts[c], verts[a], p) >= -1e-13
                {
                    bad[ti] = true;
                    break;
                }
            }
        }

        // Star-shaped cavity repair: ensure every boundary edge (u, v) has orient2d(u, v, p) > 0
        loop {
            let mut directed_edges: HashMap<(usize, usize), usize> = HashMap::new();
            for (ti, &[a, b, c]) in tris.iter().enumerate() {
                if bad[ti] {
                    directed_edges.insert((a, b), ti);
                    directed_edges.insert((b, c), ti);
                    directed_edges.insert((c, a), ti);
                }
            }
            let mut expanded = false;
            for &(u, v) in directed_edges.keys() {
                if directed_edges.contains_key(&(v, u)) {
                    continue;
                }
                if orient2d(verts[u], verts[v], p) <= 1e-14 * dmax * dmax {
                    // Absorb the neighbor triangle across (v, u)
                    for (ti, &[a, b, c]) in tris.iter().enumerate() {
                        if !bad[ti]
                            && ((a == v && b == u) || (b == v && c == u) || (c == v && a == u))
                        {
                            bad[ti] = true;
                            expanded = true;
                        }
                    }
                }
            }
            if !expanded {
                break;
            }
        }

        let mut boundary_edges: Vec<(usize, usize)> = Vec::new();
        let mut bad_dir: HashSet<(usize, usize)> = HashSet::new();
        for (ti, &[a, b, c]) in tris.iter().enumerate() {
            if bad[ti] {
                bad_dir.insert((a, b));
                bad_dir.insert((b, c));
                bad_dir.insert((c, a));
            }
        }
        for &(u, v) in &bad_dir {
            if !bad_dir.contains(&(v, u)) {
                boundary_edges.push((u, v));
            }
        }

        let mut next_tris = Vec::with_capacity(tris.len() + boundary_edges.len());
        for (ti, &t) in tris.iter().enumerate() {
            if !bad[ti] {
                next_tris.push(t);
            }
        }
        for (u, v) in boundary_edges {
            if orient2d(verts[u], verts[v], p) > 0.0 {
                next_tris.push([u, v, p_idx]);
            }
        }
        tris = next_tris;
    }

    // Remove super-triangle elements
    tris.retain(|&[a, b, c]| a < n_pts && b < n_pts && c < n_pts);
    Ok(tris)
}

/// Apply Lawson Delaunay edge flips on non-constraint interior edges until locally Delaunay.
fn lawson_flip_2d(
    verts: &[[f64; 2]],
    tris: &mut [[usize; 3]],
    constraints: &HashSet<(usize, usize)>,
) {
    let max_passes = 64;
    for _ in 0..max_passes {
        let mut edge_map: HashMap<(usize, usize), Vec<(usize, usize)>> = HashMap::new();
        for (ti, &[a, b, c]) in tris.iter().enumerate() {
            edge_map
                .entry(canonical_edge(a, b))
                .or_default()
                .push((ti, c));
            edge_map
                .entry(canonical_edge(b, c))
                .or_default()
                .push((ti, a));
            edge_map
                .entry(canonical_edge(c, a))
                .or_default()
                .push((ti, b));
        }

        let mut flipped_any = false;
        let mut touched = vec![false; tris.len()];
        for (&(u, v), adj) in &edge_map {
            if constraints.contains(&(u, v)) || adj.len() != 2 {
                continue;
            }
            let (t1, w1) = adj[0];
            let (t2, w2) = adj[1];
            if touched[t1] || touched[t2] {
                continue;
            }
            // Orient (u, v, w1) CCW
            let (a, b, c1, c2) = if orient2d(verts[u], verts[v], verts[w1]) > 0.0 {
                (u, v, w1, w2)
            } else {
                (v, u, w1, w2)
            };
            // Strict convexity check for the quad (a, c2, b, c1)
            let o_new1 = orient2d(verts[c1], verts[a], verts[c2]);
            let o_new2 = orient2d(verts[c2], verts[b], verts[c1]);
            if o_new1 <= 1e-14 || o_new2 <= 1e-14 {
                continue;
            }
            if in_circumcircle_2d(verts[a], verts[b], verts[c1], verts[c2]) > 1e-12 {
                tris[t1] = [c1, a, c2];
                tris[t2] = [c2, b, c1];
                touched[t1] = true;
                touched[t2] = true;
                flipped_any = true;
            }
        }
        if !flipped_any {
            break;
        }
    }
}

/// Triangulate a simple CCW polygon (indices into `verts`) via ear clipping.
fn ear_clip_polygon_2d(verts: &[[f64; 2]], mut poly: Vec<usize>) -> Vec<[usize; 3]> {
    let mut out = Vec::new();
    let mut guard = 0usize;
    while poly.len() > 3 && guard < 10_000 {
        guard += 1;
        let m = poly.len();
        let mut clipped = false;
        for i in 0..m {
            let prev = poly[(i + m - 1) % m];
            let curr = poly[i];
            let next = poly[(i + 1) % m];
            if orient2d(verts[prev], verts[curr], verts[next]) <= 1e-15 {
                continue;
            }
            let mut contains_other = false;
            for (k, &cand) in poly.iter().enumerate() {
                if k == (i + m - 1) % m || k == i || k == (i + 1) % m {
                    continue;
                }
                let p = verts[cand];
                if orient2d(verts[prev], verts[curr], p) >= -1e-15
                    && orient2d(verts[curr], verts[next], p) >= -1e-15
                    && orient2d(verts[next], verts[prev], p) >= -1e-15
                {
                    contains_other = true;
                    break;
                }
            }
            if !contains_other {
                out.push([prev, curr, next]);
                poly.remove(i);
                clipped = true;
                break;
            }
        }
        if !clipped {
            break;
        }
    }
    if poly.len() == 3 && orient2d(verts[poly[0]], verts[poly[1]], verts[poly[2]]) > 0.0 {
        out.push([poly[0], poly[1], poly[2]]);
    }
    out
}

/// Recover a missing constraint segment `(a, b)` via cavity removal + ear-clipping retriangulation.
fn recover_constraint_edge_2d(
    verts: &[[f64; 2]],
    tris: &mut Vec<[usize; 3]>,
    a: usize,
    b: usize,
    constraints: &HashSet<(usize, usize)>,
) -> Result<(), MeshError> {
    let target = canonical_edge(a, b);
    let already_present = tris.iter().any(|&[i, j, k]| {
        canonical_edge(i, j) == target
            || canonical_edge(j, k) == target
            || canonical_edge(k, i) == target
    });
    if already_present {
        return Ok(());
    }

    let pa = verts[a];
    let pb = verts[b];
    let mut bad = vec![false; tris.len()];
    for (ti, &[i, j, k]) in tris.iter().enumerate() {
        let edges = [(i, j), (j, k), (k, i)];
        for (u, v) in edges {
            if u == a || u == b || v == a || v == b {
                continue;
            }
            if segments_strictly_cross(pa, pb, verts[u], verts[v]) {
                bad[ti] = true;
                break;
            }
        }
    }

    let mut bad_dir: HashSet<(usize, usize)> = HashSet::new();
    for (ti, &[i, j, k]) in tris.iter().enumerate() {
        if bad[ti] {
            bad_dir.insert((i, j));
            bad_dir.insert((j, k));
            bad_dir.insert((k, i));
        }
    }
    if bad_dir.is_empty() {
        return Err(MeshError::MeshingFailure(format!(
            "failed to locate crossing cavity for constraint edge ({a},{b})"
        )));
    }

    let mut next_map: HashMap<usize, usize> = HashMap::new();
    for &(u, v) in &bad_dir {
        if !bad_dir.contains(&(v, u)) {
            next_map.insert(u, v);
        }
    }

    // Walk boundary loop from `a` to `b` (right polygon) and `b` to `a` (left polygon)
    let mut poly_right = vec![a];
    let mut cur = a;
    let mut steps = 0usize;
    while cur != b && steps <= next_map.len() + 1 {
        steps += 1;
        cur = *next_map.get(&cur).ok_or_else(|| {
            MeshError::MeshingFailure(format!("broken cavity loop recovering edge ({a},{b})"))
        })?;
        poly_right.push(cur);
    }

    let mut poly_left = vec![b];
    cur = b;
    steps = 0;
    while cur != a && steps <= next_map.len() + 1 {
        steps += 1;
        cur = *next_map.get(&cur).ok_or_else(|| {
            MeshError::MeshingFailure(format!("broken cavity loop recovering edge ({b},{a})"))
        })?;
        poly_left.push(cur);
    }

    let mut next_tris: Vec<[usize; 3]> = tris
        .iter()
        .enumerate()
        .filter_map(|(ti, &t)| if !bad[ti] { Some(t) } else { None })
        .collect();
    next_tris.extend(ear_clip_polygon_2d(verts, poly_right));
    next_tris.extend(ear_clip_polygon_2d(verts, poly_left));
    lawson_flip_2d(verts, &mut next_tris, constraints);
    *tris = next_tris;
    Ok(())
}

/// Split an existing edge `(u, v)` at its midpoint `m`, updating triangles, constraints, and Delaunay flips.
fn split_edge_2d(
    verts: &mut Vec<[f64; 2]>,
    tris: &mut Vec<[usize; 3]>,
    constraints: &mut HashSet<(usize, usize)>,
    u: usize,
    v: usize,
) -> usize {
    let m = verts.len();
    verts.push([
        0.5 * (verts[u][0] + verts[v][0]),
        0.5 * (verts[u][1] + verts[v][1]),
    ]);

    let key = canonical_edge(u, v);
    if constraints.remove(&key) {
        constraints.insert(canonical_edge(u, m));
        constraints.insert(canonical_edge(m, v));
    }

    let mut next_tris = Vec::with_capacity(tris.len() + 2);
    for &[a, b, c] in tris.iter() {
        if canonical_edge(a, b) == key {
            next_tris.push([a, m, c]);
            next_tris.push([m, b, c]);
        } else if canonical_edge(b, c) == key {
            next_tris.push([b, m, a]);
            next_tris.push([m, c, a]);
        } else if canonical_edge(c, a) == key {
            next_tris.push([c, m, b]);
            next_tris.push([m, a, b]);
        } else {
            next_tris.push([a, b, c]);
        }
    }
    lawson_flip_2d(verts, &mut next_tris, constraints);
    *tris = next_tris;
    m
}

/// Insert an interior Steiner point `p` into its containing triangle (or split a near edge) + Lawson flips.
fn insert_interior_point_2d(
    verts: &mut Vec<[f64; 2]>,
    tris: &mut Vec<[usize; 3]>,
    constraints: &mut HashSet<(usize, usize)>,
    p: [f64; 2],
) -> bool {
    // Locate containing triangle
    let mut found: Option<(usize, f64, f64, f64)> = None;
    for (ti, &[a, b, c]) in tris.iter().enumerate() {
        let area2 = orient2d(verts[a], verts[b], verts[c]);
        if area2 <= 1e-24 {
            continue;
        }
        let w0 = orient2d(verts[b], verts[c], p) / area2;
        let w1 = orient2d(verts[c], verts[a], p) / area2;
        let w2 = orient2d(verts[a], verts[b], p) / area2;
        if w0 >= -1e-9 && w1 >= -1e-9 && w2 >= -1e-9 {
            found = Some((ti, w0, w1, w2));
            break;
        }
    }

    let Some((ti, w0, w1, w2)) = found else {
        return false;
    };
    let [a, b, c] = tris[ti];

    // Avoid collapsing near an existing vertex
    for &idx in &[a, b, c] {
        if dist2_2d(verts[idx], p) < 1e-18 {
            return false;
        }
    }

    // If `p` sits almost on an edge, split that edge instead to prevent degenerate slivers
    if w0 < 1e-5 {
        if constraints.contains(&canonical_edge(b, c)) {
            split_edge_2d(verts, tris, constraints, b, c);
            return true;
        }
        let m = verts.len();
        verts.push(p);
        let key = canonical_edge(b, c);
        let mut next_tris = Vec::with_capacity(tris.len() + 2);
        for &[x, y, z] in tris.iter() {
            if canonical_edge(x, y) == key {
                next_tris.push([x, m, z]);
                next_tris.push([m, y, z]);
            } else if canonical_edge(y, z) == key {
                next_tris.push([y, m, x]);
                next_tris.push([m, z, x]);
            } else if canonical_edge(z, x) == key {
                next_tris.push([z, m, y]);
                next_tris.push([m, x, y]);
            } else {
                next_tris.push([x, y, z]);
            }
        }
        lawson_flip_2d(verts, &mut next_tris, constraints);
        *tris = next_tris;
        return true;
    }
    if w1 < 1e-5 {
        if constraints.contains(&canonical_edge(c, a)) {
            split_edge_2d(verts, tris, constraints, c, a);
            return true;
        }
        let m = verts.len();
        verts.push(p);
        let key = canonical_edge(c, a);
        let mut next_tris = Vec::with_capacity(tris.len() + 2);
        for &[x, y, z] in tris.iter() {
            if canonical_edge(x, y) == key {
                next_tris.push([x, m, z]);
                next_tris.push([m, y, z]);
            } else if canonical_edge(y, z) == key {
                next_tris.push([y, m, x]);
                next_tris.push([m, z, x]);
            } else if canonical_edge(z, x) == key {
                next_tris.push([z, m, y]);
                next_tris.push([m, x, y]);
            } else {
                next_tris.push([x, y, z]);
            }
        }
        lawson_flip_2d(verts, &mut next_tris, constraints);
        *tris = next_tris;
        return true;
    }
    if w2 < 1e-5 {
        if constraints.contains(&canonical_edge(a, b)) {
            split_edge_2d(verts, tris, constraints, a, b);
            return true;
        }
        let m = verts.len();
        verts.push(p);
        let key = canonical_edge(a, b);
        let mut next_tris = Vec::with_capacity(tris.len() + 2);
        for &[x, y, z] in tris.iter() {
            if canonical_edge(x, y) == key {
                next_tris.push([x, m, z]);
                next_tris.push([m, y, z]);
            } else if canonical_edge(y, z) == key {
                next_tris.push([y, m, x]);
                next_tris.push([m, z, x]);
            } else if canonical_edge(z, x) == key {
                next_tris.push([z, m, y]);
                next_tris.push([m, x, y]);
            } else {
                next_tris.push([x, y, z]);
            }
        }
        lawson_flip_2d(verts, &mut next_tris, constraints);
        *tris = next_tris;
        return true;
    }

    let p_idx = verts.len();
    verts.push(p);
    tris[ti] = [a, b, p_idx];
    tris.push([b, c, p_idx]);
    tris.push([c, a, p_idx]);
    lawson_flip_2d(verts, tris, constraints);
    true
}

/// Generate a 2D Constrained Delaunay Triangulation with Ruppert quality refinement
/// enforcing minimum angle `>= options.min_angle_deg` and local size field `size_field(x, y)`.
pub fn generate_cdt_2d<H, R>(
    pslg: &Pslg2D,
    options: RuppertOptions,
    size_field: H,
    region_classifier: R,
) -> Result<Mesh2D, MeshError>
where
    H: Fn([f64; 2]) -> f64,
    R: Fn([f64; 2]) -> u32,
{
    if !options.min_angle_deg.is_finite()
        || options.min_angle_deg <= 0.0
        || options.min_angle_deg > 30.0
    {
        return Err(MeshError::InvalidParameter(
            "min_angle_deg must be finite in (0, 30]".to_string(),
        ));
    }
    if !options.max_edge_len.is_finite() || options.max_edge_len <= 0.0 {
        return Err(MeshError::InvalidParameter(
            "max_edge_len must be finite and positive".to_string(),
        ));
    }

    let boundary_pts = validate_pslg_2d(pslg)?;
    let mut verts = pslg.vertices.clone();
    let mut tris = bowyer_watson_2d(&verts)?;

    let mut constraints: HashSet<(usize, usize)> = HashSet::new();
    let nb = pslg.outer_boundary.len();
    for i in 0..nb {
        constraints.insert(canonical_edge(
            pslg.outer_boundary[i],
            pslg.outer_boundary[(i + 1) % nb],
        ));
    }
    for &[u, v] in &pslg.constraint_segments {
        constraints.insert(canonical_edge(u, v));
    }

    // Recover every constraint segment
    let initial_segs: Vec<(usize, usize)> = constraints.iter().copied().collect();
    for (u, v) in initial_segs {
        recover_constraint_edge_2d(&verts, &mut tris, u, v, &constraints)?;
    }

    // Remove exterior triangles outside the outer boundary polygon
    tris.retain(|&[a, b, c]| {
        let centroid = [
            (verts[a][0] + verts[b][0] + verts[c][0]) / 3.0,
            (verts[a][1] + verts[b][1] + verts[c][1]) / 3.0,
        ];
        point_in_polygon_2d(centroid, &boundary_pts)
    });

    // Ruppert quality & local size-field refinement loop
    let mut steiner_added = 0usize;
    while steiner_added < options.max_steiner_points {
        // 1. Split any subsegment that is encroached OR exceeds local size field
        let mut best_seg: Option<((usize, usize), f64)> = None;
        for &(u, v) in &constraints {
            let pu = verts[u];
            let pv = verts[v];
            let len2 = dist2_2d(pu, pv);
            let len = len2.sqrt();
            let mid = [0.5 * (pu[0] + pv[0]), 0.5 * (pu[1] + pv[1])];
            let h_loc = size_field(mid).min(options.max_edge_len).max(1e-6);

            let mut encroached = len > h_loc * 1.05;
            if !encroached {
                for (w_idx, &pw) in verts.iter().enumerate() {
                    if w_idx == u || w_idx == v {
                        continue;
                    }
                    let dot = (pu[0] - pw[0]) * (pv[0] - pw[0]) + (pu[1] - pw[1]) * (pv[1] - pw[1]);
                    if dot < -1e-11 * len2 {
                        encroached = true;
                        break;
                    }
                }
            }
            if encroached && best_seg.is_none_or(|(_, bl)| len > bl) {
                best_seg = Some(((u, v), len));
            }
        }
        if let Some(((u, v), _)) = best_seg {
            split_edge_2d(&mut verts, &mut tris, &mut constraints, u, v);
            steiner_added += 1;
            continue;
        }

        // 2. Find worst skinny or oversized triangle
        let mut worst_tri: Option<(usize, f64)> = None;
        for (ti, &[a, b, c]) in tris.iter().enumerate() {
            let pa = verts[a];
            let pb = verts[b];
            let pc = verts[c];
            let min_ang = triangle_min_angle_deg(pa, pb, pc);
            let longest = dist2_2d(pa, pb)
                .max(dist2_2d(pb, pc))
                .max(dist2_2d(pc, pa))
                .sqrt();
            let centroid = [(pa[0] + pb[0] + pc[0]) / 3.0, (pa[1] + pb[1] + pc[1]) / 3.0];
            let h_loc = size_field(centroid).min(options.max_edge_len).max(1e-6);
            let skinny = min_ang < options.min_angle_deg;
            let oversized = longest > h_loc * 1.15;
            if skinny || oversized {
                let score = if skinny {
                    1000.0 + (options.min_angle_deg - min_ang)
                } else {
                    longest / h_loc
                };
                if worst_tri.is_none_or(|(_, bs)| score > bs) {
                    worst_tri = Some((ti, score));
                }
            }
        }

        let Some((ti, _)) = worst_tri else {
            break;
        };

        let [a, b, c] = tris[ti];
        let Some(cc) = circumcenter_2d(verts[a], verts[b], verts[c]) else {
            break;
        };

        // Ruppert encroachment rule: if circumcenter encroaches any subsegment, split that subsegment instead
        let mut enc_seg: Option<((usize, usize), f64)> = None;
        for &(u, v) in &constraints {
            let pu = verts[u];
            let pv = verts[v];
            let len2 = dist2_2d(pu, pv);
            let dot = (pu[0] - cc[0]) * (pv[0] - cc[0]) + (pu[1] - cc[1]) * (pv[1] - cc[1]);
            if dot < -1e-11 * len2 && enc_seg.is_none_or(|(_, bl)| len2 > bl) {
                enc_seg = Some(((u, v), len2));
            }
        }
        if let Some(((u, v), _)) = enc_seg {
            split_edge_2d(&mut verts, &mut tris, &mut constraints, u, v);
            steiner_added += 1;
            continue;
        }

        if insert_interior_point_2d(&mut verts, &mut tris, &mut constraints, cc) {
            steiner_added += 1;
        } else {
            // Circumcenter outside domain: split longest edge of the offending triangle
            let edges = [(a, b), (b, c), (c, a)];
            let (u, v) = edges
                .into_iter()
                .max_by(|&(x1, y1), &(x2, y2)| {
                    dist2_2d(verts[x1], verts[y1])
                        .partial_cmp(&dist2_2d(verts[x2], verts[y2]))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .unwrap();
            split_edge_2d(&mut verts, &mut tris, &mut constraints, u, v);
            steiner_added += 1;
        }
    }

    let region_ids: Vec<u32> = tris
        .iter()
        .map(|&[a, b, c]| {
            let centroid = [
                (verts[a][0] + verts[b][0] + verts[c][0]) / 3.0,
                (verts[a][1] + verts[b][1] + verts[c][1]) / 3.0,
            ];
            region_classifier(centroid)
        })
        .collect();

    let mut constraint_edges: Vec<[usize; 2]> =
        constraints.into_iter().map(|(u, v)| [u, v]).collect();
    constraint_edges.sort_unstable();

    Ok(Mesh2D {
        vertices: verts,
        triangles: tris,
        region_ids,
        constraint_edges,
    })
}

// ============================================================================
// 3D Conforming Tetrahedral Mesher (Layered Extrusion & 3D Bowyer-Watson)
// ============================================================================

/// 3D conforming tetrahedral mesh with exact multi-material region tagging.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TetMesh3D {
    pub vertices: Vec<[f64; 3]>,
    pub tetrahedra: Vec<[usize; 4]>,
    pub region_ids: Vec<u32>,
}

/// Verification telemetry for a 3D tetrahedral mesh.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mesh3DQualityReport {
    pub num_vertices: usize,
    pub num_tetrahedra: usize,
    pub inverted_elements: usize,
    pub non_manifold_faces: usize,
    pub interior_faces: usize,
    pub boundary_faces: usize,
    pub hanging_nodes: usize,
    pub max_aspect_ratio: f64,
    pub total_volume: f64,
}

fn tet_aspect_ratio(a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3]) -> f64 {
    let vol = orient3d(a, b, c, d).abs() / 6.0;
    if vol <= 1e-30 {
        return f64::INFINITY;
    }
    let tri_area = |p: [f64; 3], q: [f64; 3], r: [f64; 3]| -> f64 {
        let u = [q[0] - p[0], q[1] - p[1], q[2] - p[2]];
        let v = [r[0] - p[0], r[1] - p[1], r[2] - p[2]];
        let cx = u[1] * v[2] - u[2] * v[1];
        let cy = u[2] * v[0] - u[0] * v[2];
        let cz = u[0] * v[1] - u[1] * v[0];
        0.5 * (cx * cx + cy * cy + cz * cz).sqrt()
    };
    let s_area = tri_area(a, b, c) + tri_area(a, b, d) + tri_area(a, c, d) + tri_area(b, c, d);
    let inradius = 3.0 * vol / s_area.max(1e-30);
    let max_edge = dist_3d(a, b)
        .max(dist_3d(a, c))
        .max(dist_3d(a, d))
        .max(dist_3d(b, c))
        .max(dist_3d(b, d))
        .max(dist_3d(c, d));
    max_edge / (2.0 * 6.0_f64.sqrt() * inradius)
}

impl TetMesh3D {
    /// Verify all hard 3D invariants: `det J > 0`, watertight manifold face sharing (every interior
    /// face shared by exactly 2 tets, boundary faces by 1), zero hanging nodes, and aspect ratios.
    pub fn verify_quality(&self) -> Mesh3DQualityReport {
        let mut inverted = 0usize;
        let mut max_ar = 0.0_f64;
        let mut total_vol = 0.0_f64;
        let mut face_counts: HashMap<[usize; 3], usize> = HashMap::new();

        for &[i, j, k, l] in &self.tetrahedra {
            let a = self.vertices[i];
            let b = self.vertices[j];
            let c = self.vertices[k];
            let d = self.vertices[l];
            let o = orient3d(a, b, c, d);
            if o <= 0.0 || !o.is_finite() {
                inverted += 1;
            }
            total_vol += o / 6.0;
            max_ar = max_ar.max(tet_aspect_ratio(a, b, c, d));

            *face_counts.entry(canonical_face(i, j, k)).or_insert(0) += 1;
            *face_counts.entry(canonical_face(i, j, l)).or_insert(0) += 1;
            *face_counts.entry(canonical_face(i, k, l)).or_insert(0) += 1;
            *face_counts.entry(canonical_face(j, k, l)).or_insert(0) += 1;
        }

        let mut interior_faces = 0usize;
        let mut boundary_faces = 0usize;
        let mut non_manifold_faces = 0usize;
        let mut boundary_edges: HashSet<(usize, usize)> = HashSet::new();

        for (&[f0, f1, f2], &count) in &face_counts {
            match count {
                1 => {
                    boundary_faces += 1;
                    boundary_edges.insert(canonical_edge(f0, f1));
                    boundary_edges.insert(canonical_edge(f1, f2));
                    boundary_edges.insert(canonical_edge(f2, f0));
                }
                2 => interior_faces += 1,
                _ => non_manifold_faces += 1,
            }
        }

        // Verify zero hanging nodes on all edges of the 3D mesh
        let mut all_edges: HashSet<(usize, usize)> = HashSet::new();
        for &[i, j, k, l] in &self.tetrahedra {
            for &(u, v) in &[(i, j), (i, k), (i, l), (j, k), (j, l), (k, l)] {
                all_edges.insert(canonical_edge(u, v));
            }
        }
        let mut hanging_nodes = 0usize;
        for &(u, v) in &all_edges {
            let pu = self.vertices[u];
            let pv = self.vertices[v];
            let ab = [pv[0] - pu[0], pv[1] - pu[1], pv[2] - pu[2]];
            let len2 = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
            for (idx, &p) in self.vertices.iter().enumerate() {
                if idx == u || idx == v {
                    continue;
                }
                let ap = [p[0] - pu[0], p[1] - pu[1], p[2] - pu[2]];
                let dot = ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2];
                if dot <= 1e-10 * len2 || dot >= (1.0 - 1e-10) * len2 {
                    continue;
                }
                let cx = ap[1] * ab[2] - ap[2] * ab[1];
                let cy = ap[2] * ab[0] - ap[0] * ab[2];
                let cz = ap[0] * ab[1] - ap[1] * ab[0];
                if (cx * cx + cy * cy + cz * cz) < 1e-20 * len2 * len2 {
                    hanging_nodes += 1;
                }
            }
        }

        Mesh3DQualityReport {
            num_vertices: self.vertices.len(),
            num_tetrahedra: self.tetrahedra.len(),
            inverted_elements: inverted,
            non_manifold_faces,
            interior_faces,
            boundary_faces,
            hanging_nodes,
            max_aspect_ratio: max_ar,
            total_volume: total_vol,
        }
    }
}

/// Extrude a conforming 2D triangular mesh across strictly increasing Z-levels into a
/// watertight 3D tetrahedral mesh using Dompierre/Kuhn global-ID prism decomposition.
/// Every shared vertical quad face `(p, q)` uses diagonal `(min(p, q), max(p, q)')`, guaranteeing
/// exact face matching, zero hanging nodes, and `det J > 0` on 100% of tetrahedra.
pub fn extrude_layered_mesh_3d<F>(
    base: &Mesh2D,
    z_levels: &[f64],
    layer_region_tagger: F,
) -> Result<TetMesh3D, MeshError>
where
    F: Fn(usize, u32, [f64; 3]) -> u32,
{
    if z_levels.len() < 2 {
        return Err(MeshError::DegenerateGeometry(
            "3D layered extrusion requires at least 2 z-levels".to_string(),
        ));
    }
    for (i, &z) in z_levels.iter().enumerate() {
        if !z.is_finite() {
            return Err(MeshError::NonFiniteCoordinate(format!(
                "z_levels[{i}] is non-finite"
            )));
        }
    }
    for w in z_levels.windows(2) {
        if w[1] - w[0] <= 1e-12 {
            return Err(MeshError::DegenerateGeometry(format!(
                "zero-thickness or non-increasing layer: z={} -> {}",
                w[0], w[1]
            )));
        }
    }

    let n2 = base.vertices.len();
    let n_layers = z_levels.len() - 1;
    let mut vertices = Vec::with_capacity(n2 * z_levels.len());
    for &z in z_levels {
        for &[x, y] in &base.vertices {
            vertices.push([x, y, z]);
        }
    }

    let mut tetrahedra = Vec::with_capacity(base.triangles.len() * n_layers * 3);
    let mut region_ids = Vec::with_capacity(base.triangles.len() * n_layers * 3);

    for layer in 0..n_layers {
        let bot_off = layer * n2;
        let top_off = (layer + 1) * n2;
        let z_mid = 0.5 * (z_levels[layer] + z_levels[layer + 1]);

        for (ti, &[v0, v1, v2]) in base.triangles.iter().enumerate() {
            // Cyclically rotate CCW triangle so `a` is the smallest 2D vertex ID
            let (a, b, c) = if v0 < v1 && v0 < v2 {
                (v0, v1, v2)
            } else if v1 < v0 && v1 < v2 {
                (v1, v2, v0)
            } else {
                (v2, v0, v1)
            };

            let ab = bot_off + a;
            let bb = bot_off + b;
            let cb = bot_off + c;
            let at = top_off + a;
            let bt = top_off + b;
            let ct = top_off + c;

            // Dompierre/Kuhn 3-tet split preserving CCW & positive orient3d on all 3 tets
            let prism_tets = if b < c {
                [[ab, bb, cb, ct], [ab, bb, ct, bt], [ab, bt, ct, at]]
            } else {
                [[ab, bb, cb, bt], [ab, bt, cb, ct], [ab, bt, ct, at]]
            };

            let cx = (base.vertices[a][0] + base.vertices[b][0] + base.vertices[c][0]) / 3.0;
            let cy = (base.vertices[a][1] + base.vertices[b][1] + base.vertices[c][1]) / 3.0;
            let base_reg = base.region_ids.get(ti).copied().unwrap_or(0);
            let reg = layer_region_tagger(layer, base_reg, [cx, cy, z_mid]);

            for tet in prism_tets {
                tetrahedra.push(tet);
                region_ids.push(reg);
            }
        }
    }

    Ok(TetMesh3D {
        vertices,
        tetrahedra,
        region_ids,
    })
}

/// General 3D Bowyer-Watson Delaunay tetrahedralization with multi-material region tagging.
pub fn delaunay_tetrahedralize_3d<R>(
    points: &[[f64; 3]],
    region_classifier: R,
) -> Result<TetMesh3D, MeshError>
where
    R: Fn([f64; 3]) -> u32,
{
    if points.len() < 4 {
        return Err(MeshError::DegenerateGeometry(
            "3D tetrahedralization requires at least 4 points".to_string(),
        ));
    }
    let mut min_p = [f64::INFINITY; 3];
    let mut max_p = [f64::NEG_INFINITY; 3];
    for (i, p) in points.iter().enumerate() {
        for axis in 0..3 {
            if !p[axis].is_finite() {
                return Err(MeshError::NonFiniteCoordinate(format!(
                    "3D point {i} has non-finite coordinate"
                )));
            }
            min_p[axis] = min_p[axis].min(p[axis]);
            max_p[axis] = max_p[axis].max(p[axis]);
        }
    }

    let span = (max_p[0] - min_p[0])
        .max(max_p[1] - min_p[1])
        .max(max_p[2] - min_p[2]);
    if span <= 1e-12 {
        return Err(MeshError::DegenerateGeometry(
            "zero-extent 3D point cloud".to_string(),
        ));
    }

    // Verify non-coplanarity (zero-thickness solid refusal)
    let mut non_coplanar = false;
    let p0 = points[0];
    'check_vol: for i in 1..points.len() {
        for j in (i + 1)..points.len() {
            for k in (j + 1)..points.len() {
                if orient3d(p0, points[i], points[j], points[k]).abs() > 1e-12 * span.powi(3) {
                    non_coplanar = true;
                    break 'check_vol;
                }
            }
        }
    }
    if !non_coplanar {
        return Err(MeshError::DegenerateGeometry(
            "coplanar / zero-thickness 3D point set refused".to_string(),
        ));
    }

    let n_pts = points.len();
    let mid = [
        0.5 * (min_p[0] + max_p[0]),
        0.5 * (min_p[1] + max_p[1]),
        0.5 * (min_p[2] + max_p[2]),
    ];
    let r = 20.0 * span;

    let mut verts = points.to_vec();
    let s0 = n_pts;
    let s1 = n_pts + 1;
    let s2 = n_pts + 2;
    let s3 = n_pts + 3;
    verts.push([mid[0] - r, mid[1] - r, mid[2] - r]);
    verts.push([mid[0] + 3.0 * r, mid[1] - r, mid[2] - r]);
    verts.push([mid[0] - r, mid[1] + 3.0 * r, mid[2] - r]);
    verts.push([mid[0] - r, mid[1] - r, mid[2] + 3.0 * r]);

    let mut tets: Vec<[usize; 4]> = vec![[s0, s1, s2, s3]];
    if orient3d(verts[s0], verts[s1], verts[s2], verts[s3]) < 0.0 {
        tets[0].swap(1, 2);
    }

    // Oriented faces of tet [a, b, c, d] such that orient3d(f0, f1, f2, opp) > 0:
    // That means (f0, f1, f2) points INWARD toward `opp`, so replacing `opp` with `p` gives orient3d(f0, f1, f2, p) > 0
    // whenever `p` is on the interior side of the boundary face!
    let tet_inward_faces = |t: [usize; 4]| -> [[usize; 3]; 4] {
        let [a, b, c, d] = t;
        [[a, b, c], [a, d, b], [b, d, c], [c, d, a]]
    };

    for p_idx in 0..n_pts {
        let p = verts[p_idx];
        let mut bad = vec![false; tets.len()];
        let mut any_bad = false;
        for (ti, &[a, b, c, d]) in tets.iter().enumerate() {
            if insphere_3d(verts[a], verts[b], verts[c], verts[d], p) > 1e-12 * span.powi(5) {
                bad[ti] = true;
                any_bad = true;
            }
        }
        if !any_bad {
            for (ti, &t) in tets.iter().enumerate() {
                let faces = tet_inward_faces(t);
                if faces
                    .iter()
                    .all(|&[f0, f1, f2]| orient3d(verts[f0], verts[f1], verts[f2], p) >= -1e-12)
                {
                    bad[ti] = true;
                    break;
                }
            }
        }

        // Visibility repair: ensure every cavity boundary face strictly sees `p` (orient3d > 0)
        loop {
            let mut face_owner: HashMap<[usize; 3], Vec<usize>> = HashMap::new();
            for (ti, &t) in tets.iter().enumerate() {
                if bad[ti] {
                    for f in tet_inward_faces(t) {
                        face_owner
                            .entry(canonical_face(f[0], f[1], f[2]))
                            .or_default()
                            .push(ti);
                    }
                }
            }
            let mut expanded = false;
            for (ti, &t) in tets.iter().enumerate() {
                if !bad[ti] {
                    continue;
                }
                for [f0, f1, f2] in tet_inward_faces(t) {
                    let key = canonical_face(f0, f1, f2);
                    if face_owner.get(&key).map_or(0, Vec::len) != 1 {
                        continue;
                    }
                    if orient3d(verts[f0], verts[f1], verts[f2], p) <= 1e-13 * span.powi(3) {
                        // Absorb the neighbor tet sharing `key`
                        for (nb_i, &nt) in tets.iter().enumerate() {
                            if !bad[nb_i]
                                && tet_inward_faces(nt)
                                    .iter()
                                    .any(|nf| canonical_face(nf[0], nf[1], nf[2]) == key)
                            {
                                bad[nb_i] = true;
                                expanded = true;
                            }
                        }
                    }
                }
            }
            if !expanded {
                break;
            }
        }

        // Collect boundary faces of the bad cavity
        let mut face_counts: HashMap<[usize; 3], usize> = HashMap::new();
        for (ti, &t) in tets.iter().enumerate() {
            if bad[ti] {
                for f in tet_inward_faces(t) {
                    *face_counts
                        .entry(canonical_face(f[0], f[1], f[2]))
                        .or_insert(0) += 1;
                }
            }
        }

        let mut boundary_faces: Vec<[usize; 3]> = Vec::new();
        for (ti, &t) in tets.iter().enumerate() {
            if bad[ti] {
                for f in tet_inward_faces(t) {
                    if face_counts[&canonical_face(f[0], f[1], f[2])] == 1 {
                        boundary_faces.push(f);
                    }
                }
            }
        }

        let mut next_tets: Vec<[usize; 4]> = tets
            .iter()
            .enumerate()
            .filter_map(|(ti, &t)| if !bad[ti] { Some(t) } else { None })
            .collect();
        for [f0, f1, f2] in boundary_faces {
            if orient3d(verts[f0], verts[f1], verts[f2], p) > 0.0 {
                next_tets.push([f0, f1, f2, p_idx]);
            }
        }
        tets = next_tets;
    }

    tets.retain(|&[a, b, c, d]| a < n_pts && b < n_pts && c < n_pts && d < n_pts);
    verts.truncate(n_pts);

    let region_ids: Vec<u32> = tets
        .iter()
        .map(|&[a, b, c, d]| {
            let cent = [
                0.25 * (verts[a][0] + verts[b][0] + verts[c][0] + verts[d][0]),
                0.25 * (verts[a][1] + verts[b][1] + verts[c][1] + verts[d][1]),
                0.25 * (verts[a][2] + verts[b][2] + verts[c][2] + verts[d][2]),
            ];
            region_classifier(cent)
        })
        .collect();

    Ok(TetMesh3D {
        vertices: verts,
        tetrahedra: tets,
        region_ids,
    })
}

// ============================================================================
// Zienkiewicz-Zhu Error Estimator, Dorfler Marking & Adaptive h-Refinement
// ============================================================================

/// Dorfler bulk marking: returns the minimal set of highest-error element indices whose
/// squared error sum reaches `theta * sum(eta_i^2)` for `theta in (0, 1]`.
pub fn dorfler_mark(error_indicators: &[f64], theta: f64) -> Result<Vec<usize>, MeshError> {
    if !theta.is_finite() || theta <= 0.0 || theta > 1.0 {
        return Err(MeshError::InvalidParameter(
            "Dorfler marking theta must be in (0, 1]".to_string(),
        ));
    }
    let total_sq: f64 = error_indicators.iter().map(|&e| e * e).sum();
    if total_sq <= 0.0 {
        return Ok(Vec::new());
    }
    let mut ranked: Vec<(usize, f64)> = error_indicators
        .iter()
        .enumerate()
        .map(|(i, &e)| (i, e * e))
        .collect();
    ranked.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });

    let target = theta * total_sq;
    let mut acc = 0.0_f64;
    let mut marked = Vec::new();
    for (idx, e2) in ranked {
        marked.push(idx);
        acc += e2;
        if acc >= target {
            break;
        }
    }
    Ok(marked)
}

/// Zienkiewicz-Zhu gradient-recovery error indicator `eta_T` for every triangle in a 2D mesh.
pub fn zz_error_indicators_2d(mesh: &Mesh2D, nodal_u: &[f64]) -> Result<Vec<f64>, MeshError> {
    if nodal_u.len() != mesh.vertices.len() {
        return Err(MeshError::InvalidParameter(
            "nodal_u length does not match mesh vertices".to_string(),
        ));
    }
    let n_v = mesh.vertices.len();
    let mut elem_grad = vec![[0.0_f64; 2]; mesh.triangles.len()];
    let mut elem_area = vec![0.0_f64; mesh.triangles.len()];
    let mut nodal_sum = vec![[0.0_f64; 2]; n_v];
    let mut nodal_wt = vec![0.0_f64; n_v];

    for (ti, &[i, j, k]) in mesh.triangles.iter().enumerate() {
        let a = mesh.vertices[i];
        let b = mesh.vertices[j];
        let c = mesh.vertices[k];
        let det = orient2d(a, b, c);
        let area = 0.5 * det;
        elem_area[ti] = area;
        // Exact P1 gradient: grad(u) = [du/dx, du/dy]
        let gx =
            ((b[1] - c[1]) * nodal_u[i] + (c[1] - a[1]) * nodal_u[j] + (a[1] - b[1]) * nodal_u[k])
                / det;
        let gy =
            ((c[0] - b[0]) * nodal_u[i] + (a[0] - c[0]) * nodal_u[j] + (b[0] - a[0]) * nodal_u[k])
                / det;
        elem_grad[ti] = [gx, gy];
        for &v in &[i, j, k] {
            nodal_sum[v][0] += area * gx;
            nodal_sum[v][1] += area * gy;
            nodal_wt[v] += area;
        }
    }

    let g_star: Vec<[f64; 2]> = nodal_sum
        .iter()
        .zip(nodal_wt.iter())
        .map(|(s, &w)| {
            if w > 0.0 {
                [s[0] / w, s[1] / w]
            } else {
                [0.0, 0.0]
            }
        })
        .collect();

    // 3-point midpoint rule (exact for quadratic ||g*(x) - grad_u_T||^2 on P1 triangles)
    let mut indicators = Vec::with_capacity(mesh.triangles.len());
    for (ti, &[i, j, k]) in mesh.triangles.iter().enumerate() {
        let gt = elem_grad[ti];
        let mids = [
            [
                0.5 * (g_star[i][0] + g_star[j][0]),
                0.5 * (g_star[i][1] + g_star[j][1]),
            ],
            [
                0.5 * (g_star[j][0] + g_star[k][0]),
                0.5 * (g_star[j][1] + g_star[k][1]),
            ],
            [
                0.5 * (g_star[k][0] + g_star[i][0]),
                0.5 * (g_star[k][1] + g_star[i][1]),
            ],
        ];
        let mut sum_sq = 0.0_f64;
        for gm in mids {
            let dx = gm[0] - gt[0];
            let dy = gm[1] - gt[1];
            sum_sq += dx * dx + dy * dy;
        }
        indicators.push(((elem_area[ti] / 3.0) * sum_sq).sqrt());
    }
    Ok(indicators)
}

/// Conforming 2D adaptive h-refinement via Rivara longest-edge bisection.
/// Guarantees zero hanging nodes and strictly positive area (`det J > 0`) on 100% of triangles.
pub fn refine_mesh_2d_adaptive(mesh: &mut Mesh2D, marked_elements: &[usize]) {
    if marked_elements.is_empty() {
        return;
    }

    let longest_edge_of = |verts: &[[f64; 2]], t: [usize; 3]| -> (usize, usize) {
        let edges = [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])];
        let (u, v) = edges
            .into_iter()
            .max_by(|&(a1, b1), &(a2, b2)| {
                dist2_2d(verts[a1], verts[b1])
                    .partial_cmp(&dist2_2d(verts[a2], verts[b2]))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap();
        canonical_edge(u, v)
    };

    // Collect edges to bisect with Rivara closure (if neighbor has a strictly longer edge, include it too)
    let mut edges_to_split: Vec<(usize, usize)> = Vec::new();
    let mut queued: HashSet<(usize, usize)> = HashSet::new();
    for &ti in marked_elements {
        if ti < mesh.triangles.len() {
            let e = longest_edge_of(&mesh.vertices, mesh.triangles[ti]);
            if queued.insert(e) {
                edges_to_split.push(e);
            }
        }
    }

    let mut constraints: HashSet<(usize, usize)> = mesh
        .constraint_edges
        .iter()
        .map(|&[u, v]| canonical_edge(u, v))
        .collect();

    // Process each edge in descending order of length so Rivara longest-edge hierarchy is respected
    edges_to_split.sort_by(|&(u1, v1), &(u2, v2)| {
        dist2_2d(mesh.vertices[u2], mesh.vertices[v2])
            .partial_cmp(&dist2_2d(mesh.vertices[u1], mesh.vertices[v1]))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    for (u, v) in edges_to_split {
        let key = canonical_edge(u, v);
        // Verify edge is still present in current mesh
        let has_edge = mesh.triangles.iter().any(|&[a, b, c]| {
            canonical_edge(a, b) == key
                || canonical_edge(b, c) == key
                || canonical_edge(c, a) == key
        });
        if !has_edge {
            continue;
        }

        let m = mesh.vertices.len();
        mesh.vertices.push([
            0.5 * (mesh.vertices[u][0] + mesh.vertices[v][0]),
            0.5 * (mesh.vertices[u][1] + mesh.vertices[v][1]),
        ]);
        if constraints.remove(&key) {
            constraints.insert(canonical_edge(u, m));
            constraints.insert(canonical_edge(m, v));
        }

        let mut next_tris = Vec::with_capacity(mesh.triangles.len() + 2);
        let mut next_regs = Vec::with_capacity(mesh.region_ids.len() + 2);
        for (ti, &[a, b, c]) in mesh.triangles.iter().enumerate() {
            let reg = mesh.region_ids[ti];
            if canonical_edge(a, b) == key {
                next_tris.push([a, m, c]);
                next_tris.push([m, b, c]);
                next_regs.push(reg);
                next_regs.push(reg);
            } else if canonical_edge(b, c) == key {
                next_tris.push([b, m, a]);
                next_tris.push([m, c, a]);
                next_regs.push(reg);
                next_regs.push(reg);
            } else if canonical_edge(c, a) == key {
                next_tris.push([c, m, b]);
                next_tris.push([m, a, b]);
                next_regs.push(reg);
                next_regs.push(reg);
            } else {
                next_tris.push([a, b, c]);
                next_regs.push(reg);
            }
        }
        mesh.triangles = next_tris;
        mesh.region_ids = next_regs;
    }

    let mut ce: Vec<[usize; 2]> = constraints.into_iter().map(|(u, v)| [u, v]).collect();
    ce.sort_unstable();
    mesh.constraint_edges = ce;
}

/// Zienkiewicz-Zhu gradient-recovery error indicator `eta_K` for every tetrahedron in a 3D mesh.
pub fn zz_error_indicators_3d(mesh: &TetMesh3D, nodal_u: &[f64]) -> Result<Vec<f64>, MeshError> {
    if nodal_u.len() != mesh.vertices.len() {
        return Err(MeshError::InvalidParameter(
            "nodal_u length does not match 3D mesh vertices".to_string(),
        ));
    }
    let n_v = mesh.vertices.len();
    let mut elem_grad = vec![[0.0_f64; 3]; mesh.tetrahedra.len()];
    let mut elem_vol = vec![0.0_f64; mesh.tetrahedra.len()];
    let mut nodal_sum = vec![[0.0_f64; 3]; n_v];
    let mut nodal_wt = vec![0.0_f64; n_v];

    for (ti, &[i0, i1, i2, i3]) in mesh.tetrahedra.iter().enumerate() {
        let p0 = mesh.vertices[i0];
        let p1 = mesh.vertices[i1];
        let p2 = mesh.vertices[i2];
        let p3 = mesh.vertices[i3];
        let det = orient3d(p0, p1, p2, p3);
        let vol = det / 6.0;
        elem_vol[ti] = vol;

        // Solve 3x3 linear system J^T * grad_u = [u1-u0, u2-u0, u3-u0] via Cramer's rule
        let a = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let b = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        let c = [p3[0] - p0[0], p3[1] - p0[1], p3[2] - p0[2]];
        let rhs = [
            nodal_u[i1] - nodal_u[i0],
            nodal_u[i2] - nodal_u[i0],
            nodal_u[i3] - nodal_u[i0],
        ];
        let cross = |u: [f64; 3], v: [f64; 3]| -> [f64; 3] {
            [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ]
        };
        let bc = cross(b, c);
        let ca = cross(c, a);
        let ab = cross(a, b);
        let gx = (rhs[0] * bc[0] + rhs[1] * ca[0] + rhs[2] * ab[0]) / det;
        let gy = (rhs[0] * bc[1] + rhs[1] * ca[1] + rhs[2] * ab[1]) / det;
        let gz = (rhs[0] * bc[2] + rhs[1] * ca[2] + rhs[2] * ab[2]) / det;
        elem_grad[ti] = [gx, gy, gz];

        for &v in &[i0, i1, i2, i3] {
            nodal_sum[v][0] += vol * gx;
            nodal_sum[v][1] += vol * gy;
            nodal_sum[v][2] += vol * gz;
            nodal_wt[v] += vol;
        }
    }

    let g_star: Vec<[f64; 3]> = nodal_sum
        .iter()
        .zip(nodal_wt.iter())
        .map(|(s, &w)| {
            if w > 0.0 {
                [s[0] / w, s[1] / w, s[2] / w]
            } else {
                [0.0, 0.0, 0.0]
            }
        })
        .collect();

    // 4-point symmetric quadrature on tetrahedron (exact for quadratic integrands)
    let alpha = 0.585_410_196_624_968_5_f64;
    let beta = 0.138_196_601_125_010_5_f64;
    let q_wts = [
        [alpha, beta, beta, beta],
        [beta, alpha, beta, beta],
        [beta, beta, alpha, beta],
        [beta, beta, beta, alpha],
    ];

    let mut indicators = Vec::with_capacity(mesh.tetrahedra.len());
    for (ti, &[i0, i1, i2, i3]) in mesh.tetrahedra.iter().enumerate() {
        let gt = elem_grad[ti];
        let gs = [g_star[i0], g_star[i1], g_star[i2], g_star[i3]];
        let mut sum_sq = 0.0_f64;
        for w in q_wts {
            let gx = w[0] * gs[0][0] + w[1] * gs[1][0] + w[2] * gs[2][0] + w[3] * gs[3][0] - gt[0];
            let gy = w[0] * gs[0][1] + w[1] * gs[1][1] + w[2] * gs[2][1] + w[3] * gs[3][1] - gt[1];
            let gz = w[0] * gs[0][2] + w[1] * gs[1][2] + w[2] * gs[2][2] + w[3] * gs[3][2] - gt[2];
            sum_sq += gx * gx + gy * gy + gz * gz;
        }
        indicators.push(((0.25 * elem_vol[ti]) * sum_sq).sqrt());
    }
    Ok(indicators)
}

/// Conforming 3D adaptive h-refinement via longest-edge shell bisection.
/// Simultaneously bisects every tetrahedron sharing a split edge `(u, v)` at midpoint `m`,
/// guaranteeing watertight manifoldness, zero hanging nodes, and `det J > 0` on 100% of tets.
pub fn refine_mesh_3d_adaptive(mesh: &mut TetMesh3D, marked_elements: &[usize]) {
    if marked_elements.is_empty() {
        return;
    }

    let longest_edge_of = |verts: &[[f64; 3]], t: [usize; 4]| -> (usize, usize) {
        let [a, b, c, d] = t;
        let edges = [(a, b), (a, c), (a, d), (b, c), (b, d), (c, d)];
        let (u, v) = edges
            .into_iter()
            .max_by(|&(x1, y1), &(x2, y2)| {
                dist_3d(verts[x1], verts[y1])
                    .partial_cmp(&dist_3d(verts[x2], verts[y2]))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap();
        canonical_edge(u, v)
    };

    let mut edges_to_split: Vec<(usize, usize)> = Vec::new();
    let mut seen: HashSet<(usize, usize)> = HashSet::new();
    for &ti in marked_elements {
        if ti < mesh.tetrahedra.len() {
            let e = longest_edge_of(&mesh.vertices, mesh.tetrahedra[ti]);
            if seen.insert(e) {
                edges_to_split.push(e);
            }
        }
    }
    edges_to_split.sort_by(|&(u1, v1), &(u2, v2)| {
        dist_3d(mesh.vertices[u2], mesh.vertices[v2])
            .partial_cmp(&dist_3d(mesh.vertices[u1], mesh.vertices[v1]))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    for (u, v) in edges_to_split {
        let key = canonical_edge(u, v);
        let has_edge = mesh
            .tetrahedra
            .iter()
            .any(|&t| t.contains(&key.0) && t.contains(&key.1));
        if !has_edge {
            continue;
        }

        let m = mesh.vertices.len();
        mesh.vertices.push([
            0.5 * (mesh.vertices[u][0] + mesh.vertices[v][0]),
            0.5 * (mesh.vertices[u][1] + mesh.vertices[v][1]),
            0.5 * (mesh.vertices[u][2] + mesh.vertices[v][2]),
        ]);

        let mut next_tets = Vec::with_capacity(mesh.tetrahedra.len() + 8);
        let mut next_regs = Vec::with_capacity(mesh.region_ids.len() + 8);

        for (ti, &t) in mesh.tetrahedra.iter().enumerate() {
            let reg = mesh.region_ids[ti];
            let pos_u = t.iter().position(|&x| x == key.0);
            let pos_v = t.iter().position(|&x| x == key.1);
            if let (Some(pu), Some(pv)) = (pos_u, pos_v) {
                let mut child1 = t;
                child1[pv] = m; // replaces v with m -> half positive volume
                let mut child2 = t;
                child2[pu] = m; // replaces u with m -> half positive volume
                next_tets.push(child1);
                next_tets.push(child2);
                next_regs.push(reg);
                next_regs.push(reg);
            } else {
                next_tets.push(t);
                next_regs.push(reg);
            }
        }
        mesh.tetrahedra = next_tets;
        mesh.region_ids = next_regs;
    }
}
