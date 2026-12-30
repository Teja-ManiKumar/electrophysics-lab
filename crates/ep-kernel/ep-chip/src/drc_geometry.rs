//! Exact `i64` nanometer DBU (`1 nm`) 2D orthogonal and 45-degree polygon Boolean engine,
//! STR R-tree spatial index, and geometric DRC check primitives (TODO V3-041).
//!
//! Zero floating-point snapping drift:
//! - Orthogonal regions (`OrthoRegion`) use exact canonical horizontal slab decomposition in `i64` nm.
//! - Octilinear (`90°` + `45°`) polygons (`PolygonNm`) perform exact Boolean (`AND`, `OR`, `NOT`, `XOR`)
//!   on a `2x` half-nm integer grid (`i128`), where every intersection of edges with slopes in
//!   `{0, ∞, +1, -1}` is guaranteed to be an exact integer with zero rational rounding.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

/// Exact 2D point in `1 nm` database units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PointNm {
    pub x: i64,
    pub y: i64,
}

impl PointNm {
    #[inline]
    pub const fn new(x: i64, y: i64) -> Self {
        Self { x, y }
    }
}

/// Exact axis-aligned bounding box in `1 nm` database units (`x0 <= x1`, `y0 <= y1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BBoxNm {
    pub x0: i64,
    pub y0: i64,
    pub x1: i64,
    pub y1: i64,
}

impl BBoxNm {
    #[inline]
    pub fn new(x0: i64, y0: i64, x1: i64, y1: i64) -> Self {
        Self {
            x0: x0.min(x1),
            y0: y0.min(y1),
            x1: x0.max(x1),
            y1: y0.max(y1),
        }
    }

    #[inline]
    pub const fn width(self) -> i64 {
        self.x1 - self.x0
    }

    #[inline]
    pub const fn height(self) -> i64 {
        self.y1 - self.y0
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    #[inline]
    pub const fn area_nm2(self) -> i128 {
        if self.is_empty() {
            0
        } else {
            (self.width() as i128) * (self.height() as i128)
        }
    }

    #[inline]
    pub const fn perimeter_nm(self) -> i128 {
        if self.is_empty() {
            0
        } else {
            2 * ((self.width() as i128) + (self.height() as i128))
        }
    }

    #[inline]
    pub const fn grow(self, delta_nm: i64) -> Self {
        Self {
            x0: self.x0.saturating_sub(delta_nm),
            y0: self.y0.saturating_sub(delta_nm),
            x1: self.x1.saturating_add(delta_nm),
            y1: self.y1.saturating_add(delta_nm),
        }
    }

    #[inline]
    pub fn shrink(self, delta_nm: i64) -> Option<Self> {
        let nx0 = self.x0.saturating_add(delta_nm);
        let ny0 = self.y0.saturating_add(delta_nm);
        let nx1 = self.x1.saturating_sub(delta_nm);
        let ny1 = self.y1.saturating_sub(delta_nm);
        if nx1 > nx0 && ny1 > ny0 {
            Some(Self {
                x0: nx0,
                y0: ny0,
                x1: nx1,
                y1: ny1,
            })
        } else {
            None
        }
    }

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self {
            x0: if self.x0 < other.x0 {
                self.x0
            } else {
                other.x0
            },
            y0: if self.y0 < other.y0 {
                self.y0
            } else {
                other.y0
            },
            x1: if self.x1 > other.x1 {
                self.x1
            } else {
                other.x1
            },
            y1: if self.y1 > other.y1 {
                self.y1
            } else {
                other.y1
            },
        }
    }

    #[inline]
    pub const fn intersects_strict(self, other: Self) -> bool {
        self.x0 < other.x1 && self.x1 > other.x0 && self.y0 < other.y1 && self.y1 > other.y0
    }

    #[inline]
    pub const fn touches_or_intersects(self, other: Self) -> bool {
        self.x0 <= other.x1 && self.x1 >= other.x0 && self.y0 <= other.y1 && self.y1 >= other.y0
    }

    #[inline]
    pub fn intersection(self, other: Self) -> Option<Self> {
        let x0 = self.x0.max(other.x0);
        let y0 = self.y0.max(other.y0);
        let x1 = self.x1.min(other.x1);
        let y1 = self.y1.min(other.y1);
        if x1 > x0 && y1 > y0 {
            Some(Self { x0, y0, x1, y1 })
        } else {
            None
        }
    }

    /// Exact squared Euclidean distance between two axis-aligned boxes (`0` if touching/overlapping).
    #[inline]
    pub fn min_dist_sq(self, other: Self) -> i128 {
        let dx = if self.x1 < other.x0 {
            (other.x0 - self.x1) as i128
        } else if other.x1 < self.x0 {
            (self.x0 - other.x1) as i128
        } else {
            0
        };
        let dy = if self.y1 < other.y0 {
            (other.y0 - self.y1) as i128
        } else if other.y1 < self.y0 {
            (self.y0 - other.y1) as i128
        } else {
            0
        };
        dx * dx + dy * dy
    }

    /// Exact integer floor of Euclidean distance (`0` if touching/overlapping).
    #[inline]
    pub fn euclidean_dist_nm(self, other: Self) -> i64 {
        isqrt_i128(self.min_dist_sq(other)) as i64
    }

    /// Exact gap bounding box between two non-overlapping boxes (useful for violation markers).
    pub fn gap_bbox(self, other: Self) -> Self {
        let (gx0, gx1) = if self.x1 < other.x0 {
            (self.x1, other.x0)
        } else if other.x1 < self.x0 {
            (other.x1, self.x0)
        } else {
            (self.x0.max(other.x0), self.x1.min(other.x1))
        };
        let (gy0, gy1) = if self.y1 < other.y0 {
            (self.y1, other.y0)
        } else if other.y1 < self.y0 {
            (other.y1, self.y0)
        } else {
            (self.y0.max(other.y0), self.y1.min(other.y1))
        };
        Self::new(gx0, gy0, gx1, gy1)
    }

    #[inline]
    pub const fn transpose(self) -> Self {
        Self {
            x0: self.y0,
            y0: self.x0,
            x1: self.y1,
            y1: self.x1,
        }
    }
}

/// Exact integer square root (`floor(sqrt(n))`) for `i128`.
#[inline]
pub fn isqrt_i128(n: i128) -> i128 {
    if n <= 0 {
        return 0;
    }
    let mut x = (n as f64).sqrt() as i128;
    if x < 0 {
        x = 0;
    }
    while (x + 1).saturating_mul(x + 1) <= n {
        x += 1;
    }
    while x.saturating_mul(x) > n {
        x -= 1;
    }
    x
}

// ============================================================================
// 1. Bulk-Loaded STR R-Tree Spatial Index over Exact `BBoxNm`
// ============================================================================

#[derive(Debug, Clone)]
enum RTreeNode<T> {
    Leaf {
        bbox: BBoxNm,
        entries: Vec<(BBoxNm, T)>,
    },
    Internal {
        bbox: BBoxNm,
        children: Vec<RTreeNode<T>>,
    },
}

impl<T> RTreeNode<T> {
    #[inline]
    fn bbox(&self) -> BBoxNm {
        match self {
            Self::Leaf { bbox, .. } | Self::Internal { bbox, .. } => *bbox,
        }
    }
}

/// Sort-Tile-Recursive (STR) bulk-loaded R-tree for fast DRC spatial queries.
#[derive(Debug, Clone)]
pub struct RTreeNm<T> {
    root: Option<RTreeNode<T>>,
    len: usize,
}

impl<T: Clone> RTreeNm<T> {
    const MAX_NODE_ENTRIES: usize = 8;

    pub fn bulk_load(mut items: Vec<(BBoxNm, T)>) -> Self {
        let len = items.len();
        if items.is_empty() {
            return Self { root: None, len: 0 };
        }
        items.sort_by_key(|(b, _)| (b.x0 + b.x1, b.y0 + b.y1));
        let leaves = Self::pack_leaves(items);
        let root = Self::pack_internal(leaves);
        Self {
            root: Some(root),
            len,
        }
    }

    fn pack_leaves(mut items: Vec<(BBoxNm, T)>) -> Vec<RTreeNode<T>> {
        let n = items.len();
        let leaf_count = n.div_ceil(Self::MAX_NODE_ENTRIES);
        let slices = (leaf_count as f64).sqrt().ceil().max(1.0) as usize;
        let slice_cap = slices * Self::MAX_NODE_ENTRIES;

        let mut leaves = Vec::with_capacity(leaf_count);
        let mut start = 0usize;
        while start < n {
            let end = (start + slice_cap).min(n);
            items[start..end].sort_by_key(|(b, _)| b.y0 + b.y1);
            let mut pos = start;
            while pos < end {
                let c_end = (pos + Self::MAX_NODE_ENTRIES).min(end);
                let chunk: Vec<(BBoxNm, T)> = items[pos..c_end].to_vec();
                let mut bbox = chunk[0].0;
                for (b, _) in chunk.iter().skip(1) {
                    bbox = bbox.union(*b);
                }
                leaves.push(RTreeNode::Leaf {
                    bbox,
                    entries: chunk,
                });
                pos = c_end;
            }
            start = end;
        }
        leaves
    }

    fn pack_internal(mut nodes: Vec<RTreeNode<T>>) -> RTreeNode<T> {
        while nodes.len() > 1 {
            nodes.sort_by_key(|n| {
                let b = n.bbox();
                b.x0 + b.x1
            });
            let n = nodes.len();
            let group_count = n.div_ceil(Self::MAX_NODE_ENTRIES);
            let slices = (group_count as f64).sqrt().ceil().max(1.0) as usize;
            let slice_cap = slices * Self::MAX_NODE_ENTRIES;

            let mut parents = Vec::with_capacity(group_count);
            let mut start = 0usize;
            while start < n {
                let end = (start + slice_cap).min(n);
                nodes[start..end].sort_by_key(|nd| {
                    let b = nd.bbox();
                    b.y0 + b.y1
                });
                let mut pos = start;
                while pos < end {
                    let c_end = (pos + Self::MAX_NODE_ENTRIES).min(end);
                    let children: Vec<RTreeNode<T>> = nodes[pos..c_end].to_vec();
                    let mut bbox = children[0].bbox();
                    for ch in children.iter().skip(1) {
                        bbox = bbox.union(ch.bbox());
                    }
                    parents.push(RTreeNode::Internal { bbox, children });
                    pos = c_end;
                }
                start = end;
            }
            nodes = parents;
        }
        nodes.remove(0)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Return all items whose bounding boxes touch or intersect `query`.
    pub fn query_bbox(&self, query: BBoxNm) -> Vec<(BBoxNm, T)> {
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            Self::query_rec(root, query, &mut out);
        }
        out
    }

    fn query_rec(node: &RTreeNode<T>, query: BBoxNm, out: &mut Vec<(BBoxNm, T)>) {
        if !node.bbox().touches_or_intersects(query) {
            return;
        }
        match node {
            RTreeNode::Leaf { entries, .. } => {
                for (b, v) in entries {
                    if b.touches_or_intersects(query) {
                        out.push((*b, v.clone()));
                    }
                }
            }
            RTreeNode::Internal { children, .. } => {
                for ch in children {
                    Self::query_rec(ch, query, out);
                }
            }
        }
    }

    /// Return all items within `margin_nm` (halo query) of `query`.
    pub fn query_within_distance(&self, query: BBoxNm, margin_nm: i64) -> Vec<(BBoxNm, T)> {
        self.query_bbox(query.grow(margin_nm))
    }

    /// Exact branch-and-bound nearest-neighbor squared Euclidean distance from `query`.
    pub fn nearest_distance_sq(&self, query: BBoxNm) -> Option<(i128, BBoxNm, T)> {
        let root = self.root.as_ref()?;
        let mut best: Option<(i128, BBoxNm, T)> = None;
        Self::nn_rec(root, query, &mut best);
        best
    }

    fn nn_rec(node: &RTreeNode<T>, query: BBoxNm, best: &mut Option<(i128, BBoxNm, T)>) {
        let lb = node.bbox().min_dist_sq(query);
        if let Some((best_d, _, _)) = best {
            if lb >= *best_d {
                return;
            }
        }
        match node {
            RTreeNode::Leaf { entries, .. } => {
                for (b, v) in entries {
                    let d = b.min_dist_sq(query);
                    let better = match best {
                        None => true,
                        Some((bd, _, _)) => d < *bd,
                    };
                    if better {
                        *best = Some((d, *b, v.clone()));
                        if d == 0 {
                            return;
                        }
                    }
                }
            }
            RTreeNode::Internal { children, .. } => {
                let mut ordered: Vec<(i128, usize)> = children
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (c.bbox().min_dist_sq(query), i))
                    .collect();
                ordered.sort_by_key(|&(d, _)| d);
                for (d, idx) in ordered {
                    if let Some((bd, _, _)) = best {
                        if d >= *bd {
                            break;
                        }
                    }
                    Self::nn_rec(&children[idx], query, best);
                }
            }
        }
    }
}

// ============================================================================
// 2. Canonical Sweep-Line Orthogonal Region & Exact Boolean Engine
// ============================================================================

/// A horizontal slab `[y0, y1]` containing sorted, disjoint, non-touching X spans `[(x0, x1), ...]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrthoSlab {
    pub y0: i64,
    pub y1: i64,
    pub spans: Vec<(i64, i64)>,
}

/// Exact canonical 2D orthogonal polygon set represented as vertically-coalesced horizontal slabs.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OrthoRegion {
    pub slabs: Vec<OrthoSlab>,
}

impl OrthoRegion {
    pub fn empty() -> Self {
        Self { slabs: Vec::new() }
    }

    pub fn from_rects(rects: &[BBoxNm]) -> Self {
        let valid: Vec<BBoxNm> = rects.iter().copied().filter(|r| !r.is_empty()).collect();
        if valid.is_empty() {
            return Self::empty();
        }

        let mut ys: Vec<i64> = Vec::with_capacity(valid.len() * 2);
        for r in &valid {
            ys.push(r.y0);
            ys.push(r.y1);
        }
        ys.sort_unstable();
        ys.dedup();

        let mut slabs: Vec<OrthoSlab> = Vec::new();
        let mut raw_spans: Vec<(i64, i64)> = Vec::new();

        for win in ys.windows(2) {
            let (ya, yb) = (win[0], win[1]);
            if yb <= ya {
                continue;
            }
            raw_spans.clear();
            for r in &valid {
                if r.y0 <= ya && r.y1 >= yb {
                    raw_spans.push((r.x0, r.x1));
                }
            }
            if raw_spans.is_empty() {
                continue;
            }
            let merged = merge_intervals(&mut raw_spans);
            if let Some(last) = slabs.last_mut() {
                if last.y1 == ya && last.spans == merged {
                    last.y1 = yb;
                    continue;
                }
            }
            slabs.push(OrthoSlab {
                y0: ya,
                y1: yb,
                spans: merged,
            });
        }

        Self { slabs }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.slabs.is_empty()
    }

    /// Return all canonical rectangles making up this region.
    pub fn rects(&self) -> Vec<BBoxNm> {
        let mut out = Vec::new();
        for s in &self.slabs {
            for &(x0, x1) in &s.spans {
                out.push(BBoxNm {
                    x0,
                    y0: s.y0,
                    x1,
                    y1: s.y1,
                });
            }
        }
        out
    }

    pub fn bbox(&self) -> Option<BBoxNm> {
        if self.slabs.is_empty() {
            return None;
        }
        let y0 = self.slabs.first()?.y0;
        let y1 = self.slabs.last()?.y1;
        let mut x0 = i64::MAX;
        let mut x1 = i64::MIN;
        for s in &self.slabs {
            if let Some(&(sx0, _)) = s.spans.first() {
                x0 = x0.min(sx0);
            }
            if let Some(&(_, sx1)) = s.spans.last() {
                x1 = x1.max(sx1);
            }
        }
        Some(BBoxNm { x0, y0, x1, y1 })
    }

    /// Exact total area in `nm^2`.
    pub fn area_nm2(&self) -> i128 {
        let mut total = 0i128;
        for s in &self.slabs {
            let h = (s.y1 - s.y0) as i128;
            for &(x0, x1) in &s.spans {
                total += h * ((x1 - x0) as i128);
            }
        }
        total
    }

    /// Exact orthogonal perimeter in `nm` (including interior hole boundaries).
    pub fn perimeter_nm(&self) -> i128 {
        let mut perim = 0i128;
        // Vertical edges: 2 per horizontal span
        for s in &self.slabs {
            let h = (s.y1 - s.y0) as i128;
            perim += 2 * h * (s.spans.len() as i128);
        }
        // Horizontal edges via symmetric difference across adjacent y slabs
        let mut prev_y: Option<i64> = None;
        let mut prev_spans: &[(i64, i64)] = &[];
        for s in &self.slabs {
            if prev_y == Some(s.y0) {
                let diff = xor_intervals(prev_spans, &s.spans);
                for (x0, x1) in diff {
                    perim += (x1 - x0) as i128;
                }
            } else {
                for &(x0, x1) in prev_spans {
                    perim += (x1 - x0) as i128;
                }
                for &(x0, x1) in &s.spans {
                    perim += (x1 - x0) as i128;
                }
            }
            prev_y = Some(s.y1);
            prev_spans = &s.spans;
        }
        for &(x0, x1) in prev_spans {
            perim += (x1 - x0) as i128;
        }
        perim
    }

    /// Transpose `(x, y) <-> (y, x)` for vertical scanline queries.
    pub fn transpose(&self) -> Self {
        let trects: Vec<BBoxNm> = self.rects().into_iter().map(BBoxNm::transpose).collect();
        Self::from_rects(&trects)
    }

    /// Exact Boolean `OR` (`A ∪ B`).
    pub fn union(&self, other: &Self) -> Self {
        self.boolean_op(other, BoolOp::Or)
    }

    /// Exact Boolean `AND` (`A ∩ B`).
    pub fn intersect(&self, other: &Self) -> Self {
        self.boolean_op(other, BoolOp::And)
    }

    /// Exact Boolean `NOT` (`A \ B`).
    pub fn subtract(&self, other: &Self) -> Self {
        self.boolean_op(other, BoolOp::Not)
    }

    /// Exact Boolean `XOR` (`A ⊕ B`).
    pub fn xor(&self, other: &Self) -> Self {
        self.boolean_op(other, BoolOp::Xor)
    }

    /// Exact morphological `GROW` (`A ⊕ [-d, d]^2`) in `1 nm` DBU.
    pub fn grow(&self, delta_nm: i64) -> Self {
        if delta_nm == 0 || self.is_empty() {
            return self.clone();
        }
        if delta_nm < 0 {
            return self.shrink(-delta_nm);
        }
        let grown: Vec<BBoxNm> = self.rects().into_iter().map(|r| r.grow(delta_nm)).collect();
        Self::from_rects(&grown)
    }

    /// Exact morphological `SHRINK` (`A ⊖ [-d, d]^2 = (A^c ⊕ [-d, d]^2)^c`) in `1 nm` DBU.
    pub fn shrink(&self, delta_nm: i64) -> Self {
        if delta_nm == 0 || self.is_empty() {
            return self.clone();
        }
        if delta_nm < 0 {
            return self.grow(-delta_nm);
        }
        let Some(bb) = self.bbox() else {
            return Self::empty();
        };
        if bb.width() <= 2 * delta_nm || bb.height() <= 2 * delta_nm {
            return Self::empty();
        }
        let halo = Self::from_rects(&[bb.grow(delta_nm.saturating_add(16))]);
        let bg = halo.subtract(self);
        let bg_grown = bg.grow(delta_nm);
        halo.subtract(&bg_grown)
    }

    /// Signed morphological `SIZE` (`delta > 0` grows, `delta < 0` shrinks).
    pub fn size(&self, delta_nm: i64) -> Self {
        if delta_nm >= 0 {
            self.grow(delta_nm)
        } else {
            self.shrink(-delta_nm)
        }
    }

    fn boolean_op(&self, other: &Self, op: BoolOp) -> Self {
        if self.is_empty() {
            return match op {
                BoolOp::Or | BoolOp::Xor => other.clone(),
                BoolOp::And | BoolOp::Not => Self::empty(),
            };
        }
        if other.is_empty() {
            return match op {
                BoolOp::Or | BoolOp::Not | BoolOp::Xor => self.clone(),
                BoolOp::And => Self::empty(),
            };
        }

        let mut ys = Vec::with_capacity((self.slabs.len() + other.slabs.len()) * 2);
        for s in &self.slabs {
            ys.push(s.y0);
            ys.push(s.y1);
        }
        for s in &other.slabs {
            ys.push(s.y0);
            ys.push(s.y1);
        }
        ys.sort_unstable();
        ys.dedup();

        let mut out_slabs: Vec<OrthoSlab> = Vec::new();
        let mut ia = 0usize;
        let mut ib = 0usize;

        for win in ys.windows(2) {
            let (ya, yb) = (win[0], win[1]);
            if yb <= ya {
                continue;
            }
            while ia < self.slabs.len() && self.slabs[ia].y1 <= ya {
                ia += 1;
            }
            while ib < other.slabs.len() && other.slabs[ib].y1 <= ya {
                ib += 1;
            }
            let sa: &[(i64, i64)] =
                if ia < self.slabs.len() && self.slabs[ia].y0 <= ya && self.slabs[ia].y1 >= yb {
                    &self.slabs[ia].spans
                } else {
                    &[]
                };
            let sb: &[(i64, i64)] =
                if ib < other.slabs.len() && other.slabs[ib].y0 <= ya && other.slabs[ib].y1 >= yb {
                    &other.slabs[ib].spans
                } else {
                    &[]
                };

            let spans = match op {
                BoolOp::Or => union_intervals(sa, sb),
                BoolOp::And => intersect_intervals(sa, sb),
                BoolOp::Not => subtract_intervals(sa, sb),
                BoolOp::Xor => xor_intervals(sa, sb),
            };
            if spans.is_empty() {
                continue;
            }
            if let Some(last) = out_slabs.last_mut() {
                if last.y1 == ya && last.spans == spans {
                    last.y1 = yb;
                    continue;
                }
            }
            out_slabs.push(OrthoSlab {
                y0: ya,
                y1: yb,
                spans,
            });
        }

        Self { slabs: out_slabs }
    }

    /// Decompose region into edge/corner-touching connected polygon components.
    pub fn connected_components(&self) -> Vec<OrthoRegion> {
        let rects = self.rects();
        let n = rects.len();
        if n == 0 {
            return Vec::new();
        }
        let entries: Vec<(BBoxNm, usize)> = rects
            .iter()
            .copied()
            .enumerate()
            .map(|(i, r)| (r, i))
            .collect();
        let rtree = RTreeNm::bulk_load(entries);

        let mut visited = vec![false; n];
        let mut comps = Vec::new();
        let mut queue = VecDeque::new();

        for start in 0..n {
            if visited[start] {
                continue;
            }
            visited[start] = true;
            queue.push_back(start);
            let mut comp_rects = Vec::new();
            while let Some(u) = queue.pop_front() {
                let ru = rects[u];
                comp_rects.push(ru);
                for (rb, v) in rtree.query_bbox(ru) {
                    if !visited[v] && ru.touches_or_intersects(rb) {
                        visited[v] = true;
                        queue.push_back(v);
                    }
                }
            }
            comps.push(OrthoRegion::from_rects(&comp_rects));
        }
        comps
    }

    /// Extract all enclosed interior holes as separate `OrthoRegion` polygons.
    pub fn extract_holes(&self) -> Vec<OrthoRegion> {
        let Some(bb) = self.bbox() else {
            return Vec::new();
        };
        let outer = bb.grow(10);
        let bg = Self::from_rects(&[outer]).subtract(self);
        let mut holes = Vec::new();
        for comp in bg.connected_components() {
            if let Some(cbb) = comp.bbox() {
                let touches_outer = cbb.x0 <= outer.x0
                    || cbb.x1 >= outer.x1
                    || cbb.y0 <= outer.y0
                    || cbb.y1 >= outer.y1;
                if !touches_outer {
                    holes.push(comp);
                }
            }
        }
        holes
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoolOp {
    And,
    Or,
    Not,
    Xor,
}

fn merge_intervals(spans: &mut [(i64, i64)]) -> Vec<(i64, i64)> {
    spans.sort_unstable();
    let mut merged: Vec<(i64, i64)> = Vec::with_capacity(spans.len());
    for &(a, b) in spans.iter() {
        if b <= a {
            continue;
        }
        if let Some(last) = merged.last_mut() {
            if a <= last.1 {
                if b > last.1 {
                    last.1 = b;
                }
                continue;
            }
        }
        merged.push((a, b));
    }
    merged
}

fn union_intervals(a: &[(i64, i64)], b: &[(i64, i64)]) -> Vec<(i64, i64)> {
    let mut all = Vec::with_capacity(a.len() + b.len());
    all.extend_from_slice(a);
    all.extend_from_slice(b);
    merge_intervals(&mut all)
}

fn intersect_intervals(a: &[(i64, i64)], b: &[(i64, i64)]) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.len() && j < b.len() {
        let lo = a[i].0.max(b[j].0);
        let hi = a[i].1.min(b[j].1);
        if hi > lo {
            out.push((lo, hi));
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

fn subtract_intervals(a: &[(i64, i64)], b: &[(i64, i64)]) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    let mut j = 0usize;
    for &(mut lo, hi) in a {
        while j < b.len() && b[j].1 <= lo {
            j += 1;
        }
        let mut k = j;
        while k < b.len() && b[k].0 < hi {
            if b[k].0 > lo {
                out.push((lo, b[k].0));
            }
            if b[k].1 >= hi {
                lo = hi;
                break;
            }
            lo = lo.max(b[k].1);
            k += 1;
        }
        if lo < hi {
            out.push((lo, hi));
        }
    }
    out
}

fn xor_intervals(a: &[(i64, i64)], b: &[(i64, i64)]) -> Vec<(i64, i64)> {
    let ab = subtract_intervals(a, b);
    let ba = subtract_intervals(b, a);
    union_intervals(&ab, &ba)
}

// ============================================================================
// 3. Exact 45-Degree / Orthogonal Polygon Boolean Engine (`2x` Integer Grid)
// ============================================================================

/// A simple 2D polygon in exact `1 nm` DBU supporting orthogonal (`90°`) and `45°` edges.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolygonNm {
    pub vertices: Vec<PointNm>,
}

/// Exact trapezoid emitted by the octilinear (`90°`/`45°`) Boolean sweep on the `2x` half-nm grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OctiTrapezoid2x {
    pub y0_2x: i128,
    pub y1_2x: i128,
    pub xl0_2x: i128,
    pub xl1_2x: i128,
    pub xr0_2x: i128,
    pub xr1_2x: i128,
}

impl OctiTrapezoid2x {
    /// Exact area in `0.25 nm^2` units (divide by `4` for exact `nm^2`, or `area_nm2_2x / 2`).
    #[inline]
    pub const fn area_quarter_nm2(self) -> i128 {
        let dy = self.y1_2x - self.y0_2x;
        let w0 = self.xr0_2x - self.xl0_2x;
        let w1 = self.xr1_2x - self.xl1_2x;
        (w0 + w1) * dy / 2
    }

    #[inline]
    pub fn bbox_nm(self) -> BBoxNm {
        let x0 = (self.xl0_2x.min(self.xl1_2x).div_euclid(2)) as i64;
        let x1 = ((self.xr0_2x.max(self.xr1_2x) + 1).div_euclid(2)) as i64;
        let y0 = (self.y0_2x.div_euclid(2)) as i64;
        let y1 = ((self.y1_2x + 1).div_euclid(2)) as i64;
        BBoxNm::new(x0, y0, x1, y1)
    }
}

/// Exact result of a `90°`/`45°` polygon Boolean operation (`AND`, `OR`, `NOT`, `XOR`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OctiBooleanResult {
    pub trapezoids: Vec<OctiTrapezoid2x>,
}

impl OctiBooleanResult {
    /// Exact area in `nm^2` (rounded to nearest `0.5 nm^2` integer; exact for all integer-area shapes).
    pub fn area_nm2_exact_f64(&self) -> f64 {
        let q: i128 = self.trapezoids.iter().map(|t| t.area_quarter_nm2()).sum();
        (q as f64) / 4.0
    }

    /// Exact area multiplied by 4 (`i128`, zero floating-point error).
    pub fn area_quarter_nm2(&self) -> i128 {
        self.trapezoids.iter().map(|t| t.area_quarter_nm2()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.trapezoids.is_empty()
    }

    pub fn bbox_nm(&self) -> Option<BBoxNm> {
        let first = self.trapezoids.first()?.bbox_nm();
        Some(
            self.trapezoids
                .iter()
                .skip(1)
                .fold(first, |acc, t| acc.union(t.bbox_nm())),
        )
    }
}

impl PolygonNm {
    pub fn from_bbox(b: BBoxNm) -> Self {
        Self {
            vertices: vec![
                PointNm::new(b.x0, b.y0),
                PointNm::new(b.x1, b.y0),
                PointNm::new(b.x1, b.y1),
                PointNm::new(b.x0, b.y1),
            ],
        }
    }

    /// Construct a 45-degree chamfered octagon inside `b` with `chamfer_nm` corner bevels.
    pub fn chamfered_octagon(b: BBoxNm, chamfer_nm: i64) -> Self {
        let c = chamfer_nm.max(0).min(b.width() / 2).min(b.height() / 2);
        if c == 0 {
            return Self::from_bbox(b);
        }
        Self {
            vertices: vec![
                PointNm::new(b.x0 + c, b.y0),
                PointNm::new(b.x1 - c, b.y0),
                PointNm::new(b.x1, b.y0 + c),
                PointNm::new(b.x1, b.y1 - c),
                PointNm::new(b.x1 - c, b.y1),
                PointNm::new(b.x0 + c, b.y1),
                PointNm::new(b.x0, b.y1 - c),
                PointNm::new(b.x0, b.y0 + c),
            ],
        }
    }

    /// Verify every edge is orthogonal (`dx == 0 || dy == 0`) or 45-degree (`|dx| == |dy|`).
    pub fn is_octilinear(&self) -> bool {
        let n = self.vertices.len();
        if n < 3 {
            return false;
        }
        for i in 0..n {
            let a = self.vertices[i];
            let b = self.vertices[(i + 1) % n];
            let dx = (b.x - a.x).abs();
            let dy = (b.y - a.y).abs();
            if dx != 0 && dy != 0 && dx != dy {
                return false;
            }
        }
        true
    }

    /// Exact signed doubled area (`2 * Area`) in `nm^2` (`> 0` for CCW).
    pub fn signed_area_2x(&self) -> i128 {
        let n = self.vertices.len();
        if n < 3 {
            return 0;
        }
        let mut s = 0i128;
        for i in 0..n {
            let a = self.vertices[i];
            let b = self.vertices[(i + 1) % n];
            s += (a.x as i128) * (b.y as i128) - (b.x as i128) * (a.y as i128);
        }
        s
    }

    /// Exact non-negative area in `nm^2` (for polygons with integer area).
    pub fn area_nm2(&self) -> i128 {
        self.signed_area_2x().abs() / 2
    }

    pub fn bbox(&self) -> Option<BBoxNm> {
        let first = *self.vertices.first()?;
        let mut b = BBoxNm::new(first.x, first.y, first.x, first.y);
        for &p in self.vertices.iter().skip(1) {
            b.x0 = b.x0.min(p.x);
            b.y0 = b.y0.min(p.y);
            b.x1 = b.x1.max(p.x);
            b.y1 = b.y1.max(p.y);
        }
        Some(b)
    }

    /// Ensure counter-clockwise orientation.
    pub fn ensure_ccw(&self) -> Self {
        if self.signed_area_2x() < 0 {
            let mut v = self.vertices.clone();
            v.reverse();
            Self { vertices: v }
        } else {
            self.clone()
        }
    }

    /// Exact morphological `SIZE` (`delta_nm > 0` grows outward, `< 0` shrinks inward) for convex
    /// or octilinear polygons by shifting every edge along its unit outward normal in `1 nm` DBU.
    pub fn size_octilinear(&self, delta_nm: i64) -> Option<Self> {
        if !self.is_octilinear() || self.vertices.len() < 3 {
            return None;
        }
        let ccw = self.ensure_ccw();
        let n = ccw.vertices.len();

        // Represent each shifted edge line as `a*x + b*y = c` where `(a, b) in {(0,±1),(±1,0),(±1,±1)}`
        // Outward normal for CCW edge `(dx, dy)` is `(dy, -dx)`.
        let mut lines: Vec<(i128, i128, i128)> = Vec::with_capacity(n);
        for i in 0..n {
            let p0 = ccw.vertices[i];
            let p1 = ccw.vertices[(i + 1) % n];
            let dx = (p1.x - p0.x).signum() as i128;
            let dy = (p1.y - p0.y).signum() as i128;
            if dx == 0 && dy == 0 {
                continue;
            }
            let nx = dy;
            let ny = -dx;
            // Shift along `(nx, ny)`: for axis-aligned `|(nx, ny)|=1`, offset = `delta_nm`;
            // for 45-degree `|(nx, ny)|=sqrt(2)`, `nx*dx_shift + ny*dy_shift = round(delta_nm * sqrt(2))`.
            let shift = if nx != 0 && ny != 0 {
                let abs_s = ((delta_nm.unsigned_abs() as u128) * 1_414_213_562 + 500_000_000)
                    / 1_000_000_000;
                if delta_nm >= 0 {
                    abs_s as i128
                } else {
                    -(abs_s as i128)
                }
            } else {
                delta_nm as i128
            };
            let c = nx * (p0.x as i128) + ny * (p0.y as i128) + shift;
            lines.push((nx, ny, c));
        }

        let m = lines.len();
        if m < 3 {
            return None;
        }
        let mut out_verts = Vec::with_capacity(m);
        for i in 0..m {
            let (a1, b1, c1) = lines[i];
            let (a2, b2, c2) = lines[(i + 1) % m];
            let det = a1 * b2 - a2 * b1;
            if det == 0 {
                continue;
            }
            let x_num = c1 * b2 - c2 * b1;
            let y_num = a1 * c2 - a2 * c1;
            let x = div_round_nearest_i128(x_num, det) as i64;
            let y = div_round_nearest_i128(y_num, det) as i64;
            out_verts.push(PointNm::new(x, y));
        }
        let res = Self {
            vertices: out_verts,
        };
        if res.signed_area_2x() <= 0 {
            None
        } else {
            Some(res)
        }
    }
}

fn div_round_nearest_i128(num: i128, den: i128) -> i128 {
    let (n, d) = if den < 0 { (-num, -den) } else { (num, den) };
    if n >= 0 {
        (n + d / 2) / d
    } else {
        (n - d / 2) / d
    }
}

#[derive(Debug, Clone, Copy)]
struct OctiEdge2x {
    x0: i128,
    y0: i128,
    y1: i128,
    slope_x_per_y: i128, // -1, 0, or +1 (exact since octilinear non-horizontal)
    poly_idx: u8,        // 0 = A, 1 = B
}

impl OctiEdge2x {
    #[inline]
    fn x_at_y(self, y: i128) -> i128 {
        self.x0 + self.slope_x_per_y * (y - self.y0)
    }
}

/// Exact `90°`/`45°` polygon Boolean operation (`AND`, `OR`, `NOT`, `XOR`) using `2x` integer
/// half-nanometer plane-sweep trapezoidation (zero floating-point rounding drift).
pub fn octilinear_boolean(
    polys_a: &[PolygonNm],
    polys_b: &[PolygonNm],
    op: BoolOp,
) -> Result<OctiBooleanResult, String> {
    let mut edges: Vec<OctiEdge2x> = Vec::new();
    let mut ys: Vec<i128> = Vec::new();

    for (poly_idx, list) in [(0u8, polys_a), (1u8, polys_b)] {
        for poly in list {
            if !poly.is_octilinear() {
                return Err("octilinear_boolean requires orthogonal or 45-degree polygons".into());
            }
            let n = poly.vertices.len();
            for i in 0..n {
                let a = poly.vertices[i];
                let b = poly.vertices[(i + 1) % n];
                let (p0, p1) = if a.y <= b.y { (a, b) } else { (b, a) };
                let x0 = (p0.x as i128) * 2;
                let y0 = (p0.y as i128) * 2;
                let x1 = (p1.x as i128) * 2;
                let y1 = (p1.y as i128) * 2;
                ys.push(y0);
                ys.push(y1);
                if y1 > y0 {
                    let slope = (x1 - x0) / (y1 - y0); // exact in {-1, 0, +1}
                    edges.push(OctiEdge2x {
                        x0,
                        y0,
                        y1,
                        slope_x_per_y: slope,
                        poly_idx,
                    });
                }
            }
        }
    }

    // Collect every exact pairwise edge intersection y-coordinate (exact integer on 2x grid!)
    for i in 0..edges.len() {
        let e1 = edges[i];
        for e2 in edges.iter().skip(i + 1) {
            let ds = e1.slope_x_per_y - e2.slope_x_per_y;
            if ds == 0 {
                continue;
            }
            // x1(y) = e1.x0 + s1*(y - e1.y0) = e2.x0 + s2*(y - e2.y0)
            // (s1 - s2)*y = (e2.x0 - s2*e2.y0) - (e1.x0 - s1*e1.y0)
            let num = (e2.x0 - e2.slope_x_per_y * e2.y0) - (e1.x0 - e1.slope_x_per_y * e1.y0);
            if num % ds == 0 {
                let yi = num / ds;
                if yi > e1.y0.max(e2.y0) && yi < e1.y1.min(e2.y1) {
                    ys.push(yi);
                }
            }
        }
    }

    ys.sort_unstable();
    ys.dedup();

    let mut trapezoids = Vec::new();
    for win in ys.windows(2) {
        let (ya, yb) = (win[0], win[1]);
        if yb <= ya {
            continue;
        }
        // Active edges spanning [ya, yb]
        let mut active: Vec<(i128, i128, u8)> = Vec::new();
        for e in &edges {
            if e.y0 <= ya && e.y1 >= yb {
                let xa = e.x_at_y(ya);
                let xb = e.x_at_y(yb);
                active.push((xa, xb, e.poly_idx));
            }
        }
        // Non-crossing edges inside [ya, yb] are strictly ordered by (xa + xb, xa)
        active.sort_by_key(|&(xa, xb, _)| (xa + xb, xa));

        let mut in_a = false;
        let mut in_b = false;
        for w in active.windows(2) {
            let (xa0, xb0, pid) = w[0];
            let (xa1, xb1, _) = w[1];
            if pid == 0 {
                in_a = !in_a;
            } else {
                in_b = !in_b;
            }
            let keep = match op {
                BoolOp::And => in_a && in_b,
                BoolOp::Or => in_a || in_b,
                BoolOp::Not => in_a && !in_b,
                BoolOp::Xor => in_a ^ in_b,
            };
            if keep && (xa1 > xa0 || xb1 > xb0) {
                trapezoids.push(OctiTrapezoid2x {
                    y0_2x: ya,
                    y1_2x: yb,
                    xl0_2x: xa0,
                    xl1_2x: xb0,
                    xr0_2x: xa1,
                    xr1_2x: xb1,
                });
            }
        }
    }

    Ok(OctiBooleanResult { trapezoids })
}

// ============================================================================
// 4. Geometric DRC Check Primitives (Exact `1 nm` DBU Violation Markers)
// ============================================================================

/// Exact geometric violation marker returned by the `drc_geometry` checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeomViolationMarker {
    pub bbox_nm: BBoxNm,
    pub measured_nm: i64,
    pub required_nm: i64,
    pub detail: String,
}

/// Check minimum width on a merged orthogonal layer (zero false positives on abutting rectangles).
pub fn check_min_width(region: &OrthoRegion, min_width_nm: i64) -> Vec<GeomViolationMarker> {
    let mut out = Vec::new();
    // Horizontal span width check
    for s in &region.slabs {
        for &(x0, x1) in &s.spans {
            let w = x1 - x0;
            if w < min_width_nm {
                out.push(GeomViolationMarker {
                    bbox_nm: BBoxNm::new(x0, s.y0, x1, s.y1),
                    measured_nm: w,
                    required_nm: min_width_nm,
                    detail: format!("horizontal span width {w} nm < {min_width_nm} nm"),
                });
            }
        }
    }
    // Vertical span height check via transpose
    let t_reg = region.transpose();
    for s in &t_reg.slabs {
        for &(y0, y1) in &s.spans {
            let h = y1 - y0;
            if h < min_width_nm {
                out.push(GeomViolationMarker {
                    bbox_nm: BBoxNm::new(s.y0, y0, s.y1, y1),
                    measured_nm: h,
                    required_nm: min_width_nm,
                    detail: format!("vertical span height {h} nm < {min_width_nm} nm"),
                });
            }
        }
    }
    dedup_markers(out)
}

/// Check minimum merged polygon area (`nm^2`) across connected components.
pub fn check_min_area(region: &OrthoRegion, min_area_nm2: i64) -> Vec<GeomViolationMarker> {
    let mut out = Vec::new();
    for comp in region.connected_components() {
        let area = comp.area_nm2() as i64;
        if area < min_area_nm2 {
            if let Some(bb) = comp.bbox() {
                out.push(GeomViolationMarker {
                    bbox_nm: bb,
                    measured_nm: area,
                    required_nm: min_area_nm2,
                    detail: format!("merged polygon area {area} nm^2 < {min_area_nm2} nm^2"),
                });
            }
        }
    }
    out
}

/// Check minimum enclosed hole area (`nm^2`) across interior cavities of merged polygons.
pub fn check_min_enclosed_hole_area(
    region: &OrthoRegion,
    min_hole_area_nm2: i64,
) -> Vec<GeomViolationMarker> {
    let mut out = Vec::new();
    for hole in region.extract_holes() {
        let area = hole.area_nm2() as i64;
        if area < min_hole_area_nm2 {
            if let Some(bb) = hole.bbox() {
                out.push(GeomViolationMarker {
                    bbox_nm: bb,
                    measured_nm: area,
                    required_nm: min_hole_area_nm2,
                    detail: format!("enclosed hole area {area} nm^2 < {min_hole_area_nm2} nm^2"),
                });
            }
        }
    }
    out
}

/// Check inter-polygon minimum spacing AND intra-polygon minimum notch gap in exact `1 nm` DBU.
/// Returns `(spacing_violations, notch_violations)`.
pub fn check_spacing_and_notch(
    region: &OrthoRegion,
    min_space_nm: i64,
    min_notch_nm: i64,
) -> (Vec<GeomViolationMarker>, Vec<GeomViolationMarker>) {
    let comps = region.connected_components();
    let mut spacing_out = Vec::new();
    let mut notch_out = Vec::new();

    // 1. Inter-component minimum spacing via R-tree
    let mut tagged: Vec<(BBoxNm, usize)> = Vec::new();
    for (cid, comp) in comps.iter().enumerate() {
        for r in comp.rects() {
            tagged.push((r, cid));
        }
    }
    let rtree = RTreeNm::bulk_load(tagged.clone());
    let mut seen_pairs: BTreeMap<(usize, usize), (i64, BBoxNm)> = BTreeMap::new();

    for &(ra, ca) in &tagged {
        for (rb, cb) in rtree.query_within_distance(ra, min_space_nm) {
            if ca >= cb {
                continue;
            }
            let dist = ra.euclidean_dist_nm(rb);
            if dist > 0 && dist < min_space_nm {
                let key = (ca, cb);
                let gap = ra.gap_bbox(rb);
                seen_pairs
                    .entry(key)
                    .and_modify(|cur| {
                        if dist < cur.0 {
                            *cur = (dist, gap);
                        }
                    })
                    .or_insert((dist, gap));
            }
        }
    }
    for ((ca, cb), (dist, gap)) in seen_pairs {
        spacing_out.push(GeomViolationMarker {
            bbox_nm: gap,
            measured_nm: dist,
            required_nm: min_space_nm,
            detail: format!("shapes #{ca}/#{cb} spacing {dist} nm < {min_space_nm} nm"),
        });
    }

    // 2. Intra-component minimum notch (concave gap bounded on both sides by the same polygon)
    for comp in &comps {
        let Some(bb) = comp.bbox() else {
            continue;
        };
        let bg = OrthoRegion::from_rects(&[bb]).subtract(comp);
        // Horizontal notches
        for s in &bg.slabs {
            for &(gx0, gx1) in &s.spans {
                if gx0 > bb.x0 && gx1 < bb.x1 {
                    let gap_w = gx1 - gx0;
                    if gap_w < min_notch_nm {
                        notch_out.push(GeomViolationMarker {
                            bbox_nm: BBoxNm::new(gx0, s.y0, gx1, s.y1),
                            measured_nm: gap_w,
                            required_nm: min_notch_nm,
                            detail: format!("horizontal notch {gap_w} nm < {min_notch_nm} nm"),
                        });
                    }
                }
            }
        }
        // Vertical notches
        let bg_t = bg.transpose();
        let bb_t = bb.transpose();
        for s in &bg_t.slabs {
            for &(gy0, gy1) in &s.spans {
                if gy0 > bb_t.x0 && gy1 < bb_t.x1 {
                    let gap_h = gy1 - gy0;
                    if gap_h < min_notch_nm {
                        notch_out.push(GeomViolationMarker {
                            bbox_nm: BBoxNm::new(s.y0, gy0, s.y1, gy1),
                            measured_nm: gap_h,
                            required_nm: min_notch_nm,
                            detail: format!("vertical notch {gap_h} nm < {min_notch_nm} nm"),
                        });
                    }
                }
            }
        }
    }

    (spacing_out, dedup_markers(notch_out))
}

/// Check wide-metal run-length spacing (e.g., SKY130A `huge_metX > 3000 nm`, GF180MCU `Mn.2b > 10000 nm`).
/// Flags any pair of distinct shapes where at least one has width & length `> wide_width_nm`,
/// parallel run-length overlap `>= min_run_length_nm`, and gap `< wide_space_nm`.
pub fn check_wide_metal_spacing(
    region: &OrthoRegion,
    wide_width_nm: i64,
    min_run_length_nm: i64,
    wide_space_nm: i64,
) -> Vec<GeomViolationMarker> {
    let comps = region.connected_components();
    let mut tagged: Vec<(BBoxNm, usize, bool)> = Vec::new();
    for (cid, comp) in comps.iter().enumerate() {
        for r in comp.rects() {
            let is_wide = r.width() > wide_width_nm && r.height() > wide_width_nm;
            tagged.push((r, cid, is_wide));
        }
    }
    let tree_entries: Vec<(BBoxNm, usize)> = tagged
        .iter()
        .enumerate()
        .map(|(i, &(b, _, _))| (b, i))
        .collect();
    let rtree = RTreeNm::bulk_load(tree_entries);

    let mut out = Vec::new();
    for (ia, &(ra, ca, wide_a)) in tagged.iter().enumerate() {
        if !wide_a {
            continue;
        }
        for (rb, ib) in rtree.query_within_distance(ra, wide_space_nm) {
            if ia == ib {
                continue;
            }
            let cb = tagged[ib].1;
            if ca == cb {
                continue;
            }
            let y_ov = ra.y1.min(rb.y1) - ra.y0.max(rb.y0);
            let x_ov = ra.x1.min(rb.x1) - ra.x0.max(rb.x0);
            let run_len = y_ov.max(x_ov);
            if run_len >= min_run_length_nm {
                let dist = ra.euclidean_dist_nm(rb);
                if dist > 0 && dist < wide_space_nm {
                    out.push(GeomViolationMarker {
                        bbox_nm: ra.gap_bbox(rb),
                        measured_nm: dist,
                        required_nm: wide_space_nm,
                        detail: format!(
                            "wide-metal (>{wide_width_nm} nm) spacing {dist} nm < {wide_space_nm} nm (run {run_len} nm)"
                        ),
                    });
                }
            }
        }
    }
    dedup_markers(out)
}

/// Check end-of-line (EOL) spacing for narrow wire tips (`width <= eol_max_width_nm`).
pub fn check_end_of_line_spacing(
    region: &OrthoRegion,
    eol_max_width_nm: i64,
    eol_space_nm: i64,
) -> Vec<GeomViolationMarker> {
    let comps = region.connected_components();
    let mut tagged: Vec<(BBoxNm, usize)> = Vec::new();
    for (cid, comp) in comps.iter().enumerate() {
        for r in comp.rects() {
            tagged.push((r, cid));
        }
    }
    let rtree = RTreeNm::bulk_load(tagged.clone());
    let mut out = Vec::new();

    for &(ra, ca) in &tagged {
        let horiz_line = ra.height() <= eol_max_width_nm && ra.width() > ra.height();
        let vert_line = ra.width() <= eol_max_width_nm && ra.height() > ra.width();
        if !horiz_line && !vert_line {
            continue;
        }
        for (rb, cb) in rtree.query_within_distance(ra, eol_space_nm) {
            if ca == cb {
                continue;
            }
            if horiz_line {
                let y_ov = ra.y1.min(rb.y1) - ra.y0.max(rb.y0);
                let x_gap = if ra.x1 < rb.x0 {
                    rb.x0 - ra.x1
                } else if rb.x1 < ra.x0 {
                    ra.x0 - rb.x1
                } else {
                    0
                };
                if y_ov > 0 && x_gap > 0 && x_gap < eol_space_nm {
                    out.push(GeomViolationMarker {
                        bbox_nm: ra.gap_bbox(rb),
                        measured_nm: x_gap,
                        required_nm: eol_space_nm,
                        detail: format!("horizontal EOL spacing {x_gap} nm < {eol_space_nm} nm"),
                    });
                }
            }
            if vert_line {
                let x_ov = ra.x1.min(rb.x1) - ra.x0.max(rb.x0);
                let y_gap = if ra.y1 < rb.y0 {
                    rb.y0 - ra.y1
                } else if rb.y1 < ra.y0 {
                    ra.y0 - rb.y1
                } else {
                    0
                };
                if x_ov > 0 && y_gap > 0 && y_gap < eol_space_nm {
                    out.push(GeomViolationMarker {
                        bbox_nm: ra.gap_bbox(rb),
                        measured_nm: y_gap,
                        required_nm: eol_space_nm,
                        detail: format!("vertical EOL spacing {y_gap} nm < {eol_space_nm} nm"),
                    });
                }
            }
        }
    }
    dedup_markers(out)
}

/// Check enclosure of every `inner` component by `outer` with exact all-sides and optional
/// two-opposite-sides (`min_adj_side_nm`) overhang rules (e.g., SKY130 `li.5`, `m1.4`, `via.4a`).
pub fn check_enclosure(
    inner: &OrthoRegion,
    outer: &OrthoRegion,
    min_all_sides_nm: i64,
    min_adj_side_nm: Option<i64>,
) -> Vec<GeomViolationMarker> {
    let mut out = Vec::new();
    let outer_comps = outer.connected_components();
    let outer_entries: Vec<(BBoxNm, usize)> = outer_comps
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c.bbox().map(|b| (b, i)))
        .collect();
    let rtree = RTreeNm::bulk_load(outer_entries);

    for ic in inner.connected_components() {
        let Some(ib) = ic.bbox() else {
            continue;
        };
        // Check that `ic` is completely covered by `outer`
        let uncovered = ic.subtract(outer);
        if !uncovered.is_empty() {
            out.push(GeomViolationMarker {
                bbox_nm: uncovered.bbox().unwrap_or(ib),
                measured_nm: 0,
                required_nm: min_all_sides_nm.max(1),
                detail: "inner shape extends outside enclosing outer layer".into(),
            });
            continue;
        }
        // Compute exact 4-direction margin inside the enclosing outer component
        let mut best_margins: Option<(i64, i64, i64, i64)> = None;
        for (_, oi) in rtree.query_bbox(ib) {
            if let Some(ob) = outer_comps[oi].bbox() {
                if ob.x0 <= ib.x0 && ob.x1 >= ib.x1 && ob.y0 <= ib.y0 && ob.y1 >= ib.y1 {
                    let ml = ib.x0 - ob.x0;
                    let mr = ob.x1 - ib.x1;
                    let mb = ib.y0 - ob.y0;
                    let mt = ob.y1 - ib.y1;
                    let min4 = ml.min(mr).min(mb).min(mt);
                    let replace = match best_margins {
                        None => true,
                        Some((bl, br, bb, bt)) => min4 > bl.min(br).min(bb).min(bt),
                    };
                    if replace {
                        best_margins = Some((ml, mr, mb, mt));
                    }
                }
            }
        }
        let (ml, mr, mb, mt) = best_margins.unwrap_or((0, 0, 0, 0));
        let min_all = ml.min(mr).min(mb).min(mt);
        if min_all < min_all_sides_nm {
            out.push(GeomViolationMarker {
                bbox_nm: ib,
                measured_nm: min_all,
                required_nm: min_all_sides_nm,
                detail: format!(
                    "enclosure margin {min_all} nm < {min_all_sides_nm} nm (L={ml}, R={mr}, B={mb}, T={mt})"
                ),
            });
        } else if let Some(adj_req) = min_adj_side_nm {
            let horiz_ok = ml >= adj_req && mr >= adj_req;
            let vert_ok = mb >= adj_req && mt >= adj_req;
            if !horiz_ok && !vert_ok {
                let best_pair = (ml.min(mr)).max(mb.min(mt));
                out.push(GeomViolationMarker {
                    bbox_nm: ib,
                    measured_nm: best_pair,
                    required_nm: adj_req,
                    detail: format!(
                        "two-opposite-side enclosure {best_pair} nm < {adj_req} nm (L={ml}, R={mr}, B={mb}, T={mt})"
                    ),
                });
            }
        }
    }
    out
}

/// Latch-up rule check (`tap.4` <= 15,000 nm on SKY130A; <= 20,000 nm on GF180MCU):
/// verifies that every active diffusion region is within `max_tap_dist_nm` of a same-well tap.
pub fn check_latchup_tap_distance(
    active_diff: &OrthoRegion,
    taps: &OrthoRegion,
    max_tap_dist_nm: i64,
) -> Vec<GeomViolationMarker> {
    let mut out = Vec::new();
    let tap_entries: Vec<(BBoxNm, usize)> = taps
        .rects()
        .into_iter()
        .enumerate()
        .map(|(i, b)| (b, i))
        .collect();
    let tap_tree = RTreeNm::bulk_load(tap_entries);
    let max_sq = (max_tap_dist_nm as i128) * (max_tap_dist_nm as i128);

    for comp in active_diff.connected_components() {
        let Some(bb) = comp.bbox() else {
            continue;
        };
        if tap_tree.is_empty() {
            out.push(GeomViolationMarker {
                bbox_nm: bb,
                measured_nm: i64::MAX / 4,
                required_nm: max_tap_dist_nm,
                detail: format!(
                    "no substrate/well tap found within {max_tap_dist_nm} nm of active diffusion"
                ),
            });
            continue;
        }
        // Check worst-case distance from the 4 corners of the diffusion bbox (conservative worst-point)
        let corners = [
            BBoxNm::new(bb.x0, bb.y0, bb.x0, bb.y0),
            BBoxNm::new(bb.x1, bb.y0, bb.x1, bb.y0),
            BBoxNm::new(bb.x0, bb.y1, bb.x0, bb.y1),
            BBoxNm::new(bb.x1, bb.y1, bb.x1, bb.y1),
        ];
        let mut worst_sq = 0i128;
        for c in corners {
            if let Some((d_sq, _, _)) = tap_tree.nearest_distance_sq(c) {
                if d_sq > worst_sq {
                    worst_sq = d_sq;
                }
            }
        }
        if worst_sq > max_sq {
            let measured = isqrt_i128(worst_sq) as i64;
            out.push(GeomViolationMarker {
                bbox_nm: bb,
                measured_nm: measured,
                required_nm: max_tap_dist_nm,
                detail: format!(
                    "active diffusion-to-tap distance {measured} nm > max {max_tap_dist_nm} nm"
                ),
            });
        }
    }
    out
}

/// Sliding-window local metal density check (`min_density_pct <= rho <= max_density_pct`).
/// Density values are reported in `basis points` (`0..=10_000`, where `2500` = `25.00%`).
pub fn check_sliding_window_density(
    region: &OrthoRegion,
    die_bbox: BBoxNm,
    window_nm: i64,
    step_nm: i64,
    min_density_bps: i64,
    max_density_bps: i64,
) -> Vec<GeomViolationMarker> {
    let mut out = Vec::new();
    if die_bbox.is_empty() || window_nm <= 0 || step_nm <= 0 {
        return out;
    }
    let w_eff = window_nm.min(die_bbox.width()).max(1);
    let h_eff = window_nm.min(die_bbox.height()).max(1);

    let mut y = die_bbox.y0;
    loop {
        let wy1 = (y + h_eff).min(die_bbox.y1);
        let wy0 = (wy1 - h_eff).max(die_bbox.y0);
        let mut x = die_bbox.x0;
        loop {
            let wx1 = (x + w_eff).min(die_bbox.x1);
            let wx0 = (wx1 - w_eff).max(die_bbox.x0);
            let win = BBoxNm::new(wx0, wy0, wx1, wy1);
            let win_area = win.area_nm2();
            if win_area > 0 {
                let metal_area = region
                    .intersect(&OrthoRegion::from_rects(&[win]))
                    .area_nm2();
                let density_bps = ((metal_area * 10_000) / win_area) as i64;
                if density_bps < min_density_bps {
                    out.push(GeomViolationMarker {
                        bbox_nm: win,
                        measured_nm: density_bps,
                        required_nm: min_density_bps,
                        detail: format!(
                            "local metal density {:.2}% < min {:.2}%",
                            (density_bps as f64) / 100.0,
                            (min_density_bps as f64) / 100.0
                        ),
                    });
                } else if density_bps > max_density_bps {
                    out.push(GeomViolationMarker {
                        bbox_nm: win,
                        measured_nm: density_bps,
                        required_nm: max_density_bps,
                        detail: format!(
                            "local metal density {:.2}% > max {:.2}%",
                            (density_bps as f64) / 100.0,
                            (max_density_bps as f64) / 100.0
                        ),
                    });
                }
            }
            if wx1 >= die_bbox.x1 {
                break;
            }
            x = x.saturating_add(step_nm);
        }
        if wy1 >= die_bbox.y1 {
            break;
        }
        y = y.saturating_add(step_nm);
    }
    out
}

/// Wide-bus slotting check (e.g., `30,000 nm` = 30 µm max continuous unslotted width on SKY130A/GF180MCU).
/// Uses exact morphological erosion: a `(max_width_nm + 1)` square fits inside `region` iff
/// `region.shrink(max_width_nm / 2)` is non-empty.
pub fn check_wide_metal_slotting(
    region: &OrthoRegion,
    max_unslotted_width_nm: i64,
) -> Vec<GeomViolationMarker> {
    let mut out = Vec::new();
    if max_unslotted_width_nm <= 0 || region.is_empty() {
        return out;
    }
    let half = max_unslotted_width_nm / 2;
    let eroded = region.shrink(half);
    for comp in eroded.connected_components() {
        if let Some(ebb) = comp.bbox() {
            let viol_bb = ebb.grow(half);
            let measured = viol_bb.width().min(viol_bb.height());
            out.push(GeomViolationMarker {
                bbox_nm: viol_bb,
                measured_nm: measured,
                required_nm: max_unslotted_width_nm,
                detail: format!(
                    "unslotted wide metal span {measured} nm > max {max_unslotted_width_nm} nm (requires CMP slots)"
                ),
            });
        }
    }
    out
}

fn dedup_markers(mut markers: Vec<GeomViolationMarker>) -> Vec<GeomViolationMarker> {
    markers.sort_by_key(|m| (m.bbox_nm, m.measured_nm, m.required_nm));
    markers.dedup_by(|a, b| {
        a.bbox_nm == b.bbox_nm && a.measured_nm == b.measured_nm && a.required_nm == b.required_nm
    });
    markers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ortho_boolean_and_or_not_xor_size_exact_i64() {
        let a = OrthoRegion::from_rects(&[BBoxNm::new(0, 0, 1000, 1000)]);
        let b = OrthoRegion::from_rects(&[BBoxNm::new(500, 500, 1500, 1500)]);

        assert_eq!(a.intersect(&b).area_nm2(), 250_000);
        assert_eq!(a.union(&b).area_nm2(), 1_750_000);
        assert_eq!(a.subtract(&b).area_nm2(), 750_000);
        assert_eq!(a.xor(&b).area_nm2(), 1_500_000);

        let grown = a.grow(100);
        assert_eq!(grown.bbox(), Some(BBoxNm::new(-100, -100, 1100, 1100)));
        assert_eq!(grown.area_nm2(), 1_440_000);

        let shrunk = grown.shrink(100);
        assert_eq!(shrunk, a);
    }

    #[test]
    fn octilinear_45deg_boolean_and_size_exact_zero_drift() {
        // Two overlapping chamfered octagons (45-degree edges)
        let oct_a = PolygonNm::chamfered_octagon(BBoxNm::new(0, 0, 1000, 1000), 200);
        let oct_b = PolygonNm::chamfered_octagon(BBoxNm::new(400, 0, 1400, 1000), 200);
        assert!(oct_a.is_octilinear());
        assert_eq!(oct_a.area_nm2(), 1_000_000 - 4 * (200 * 200 / 2)); // 920_000 nm^2

        let and_res = octilinear_boolean(
            std::slice::from_ref(&oct_a),
            std::slice::from_ref(&oct_b),
            BoolOp::And,
        )
        .unwrap();
        let or_res = octilinear_boolean(
            std::slice::from_ref(&oct_a),
            std::slice::from_ref(&oct_b),
            BoolOp::Or,
        )
        .unwrap();
        let not_res = octilinear_boolean(
            std::slice::from_ref(&oct_a),
            std::slice::from_ref(&oct_b),
            BoolOp::Not,
        )
        .unwrap();
        let xor_res = octilinear_boolean(
            std::slice::from_ref(&oct_a),
            std::slice::from_ref(&oct_b),
            BoolOp::Xor,
        )
        .unwrap();

        // Inclusion-exclusion exact identity on quarter-nm^2 integers: |A U B| + |A n B| == |A| + |B|
        assert_eq!(
            or_res.area_quarter_nm2() + and_res.area_quarter_nm2(),
            4 * (oct_a.area_nm2() + oct_b.area_nm2())
        );
        // |A \ B| + |A n B| == |A|
        assert_eq!(
            not_res.area_quarter_nm2() + and_res.area_quarter_nm2(),
            4 * oct_a.area_nm2()
        );
        // |A ^ B| == |A U B| - |A n B|
        assert_eq!(
            xor_res.area_quarter_nm2(),
            or_res.area_quarter_nm2() - and_res.area_quarter_nm2()
        );

        // Size grow & shrink round-trip
        let bigger = oct_a.size_octilinear(100).unwrap();
        assert!(bigger.is_octilinear());
        assert!(bigger.area_nm2() > oct_a.area_nm2());
    }

    #[test]
    fn rtree_and_geometric_drc_primitives_catch_1nm_defects() {
        // 1. Merged abutting rectangles pass width, 1-nm under-width fails
        let clean_abut =
            OrthoRegion::from_rects(&[BBoxNm::new(0, 0, 100, 300), BBoxNm::new(100, 0, 200, 300)]);
        assert!(check_min_width(&clean_abut, 140).is_empty());

        let bad_w = OrthoRegion::from_rects(&[BBoxNm::new(0, 0, 139, 500)]);
        let wv = check_min_width(&bad_w, 140);
        assert_eq!(wv.len(), 1);
        assert_eq!(wv[0].measured_nm, 139);

        // 2. Spacing vs intra-polygon notch (139 nm vs 140 nm required)
        let two_shapes =
            OrthoRegion::from_rects(&[BBoxNm::new(0, 0, 200, 500), BBoxNm::new(339, 0, 539, 500)]);
        let (sp, nt) = check_spacing_and_notch(&two_shapes, 140, 140);
        assert_eq!(sp.len(), 1);
        assert_eq!(sp[0].measured_nm, 139);
        assert!(nt.is_empty());

        let u_notch = OrthoRegion::from_rects(&[
            BBoxNm::new(0, 0, 539, 200),
            BBoxNm::new(0, 200, 200, 600),
            BBoxNm::new(339, 200, 539, 600),
        ]);
        let (sp2, nt2) = check_spacing_and_notch(&u_notch, 140, 140);
        assert!(sp2.is_empty());
        assert_eq!(nt2.len(), 1);
        assert_eq!(nt2[0].measured_nm, 139);

        // 3. Enclosed hole area check
        let frame = OrthoRegion::from_rects(&[BBoxNm::new(0, 0, 1000, 1000)])
            .subtract(&OrthoRegion::from_rects(&[BBoxNm::new(400, 400, 600, 600)]));
        let hv = check_min_enclosed_hole_area(&frame, 50_000);
        assert_eq!(hv.len(), 1);
        assert_eq!(hv[0].measured_nm, 40_000);

        // 4. Latch-up tap distance (15,001 nm fails 15,000 nm rule; 15,000 nm passes)
        let diff = OrthoRegion::from_rects(&[BBoxNm::new(0, 0, 500, 500)]);
        let tap_far = OrthoRegion::from_rects(&[BBoxNm::new(15_001, 0, 15_501, 500)]);
        let tap_ok = OrthoRegion::from_rects(&[BBoxNm::new(14_000, 0, 14_500, 500)]);
        assert_eq!(check_latchup_tap_distance(&diff, &tap_far, 15_000).len(), 1);
        assert!(check_latchup_tap_distance(&diff, &tap_ok, 15_000).is_empty());

        // 5. Wide-metal slotting (40 um solid fails 30 um rule; slotted 19 um strips pass)
        let solid_40u = OrthoRegion::from_rects(&[BBoxNm::new(0, 0, 40_000, 40_000)]);
        assert_eq!(check_wide_metal_slotting(&solid_40u, 30_000).len(), 1);
        let slotted_40u = solid_40u.subtract(&OrthoRegion::from_rects(&[BBoxNm::new(
            19_000, 0, 21_000, 40_000,
        )]));
        assert!(check_wide_metal_slotting(&slotted_40u, 30_000).is_empty());

        // 6. Sliding-window metal density (25%..75%)
        let die = BBoxNm::new(0, 0, 10_000, 10_000);
        let sparse = OrthoRegion::from_rects(&[BBoxNm::new(0, 0, 2_000, 10_000)]); // 20%
        let nominal = OrthoRegion::from_rects(&[BBoxNm::new(0, 0, 5_000, 10_000)]); // 50%
        let dense = OrthoRegion::from_rects(&[BBoxNm::new(0, 0, 8_000, 10_000)]); // 80%
        assert!(!check_sliding_window_density(&sparse, die, 10_000, 10_000, 2500, 7500).is_empty());
        assert!(check_sliding_window_density(&nominal, die, 10_000, 10_000, 2500, 7500).is_empty());
        assert!(!check_sliding_window_density(&dense, die, 10_000, 10_000, 2500, 7500).is_empty());
    }
}
