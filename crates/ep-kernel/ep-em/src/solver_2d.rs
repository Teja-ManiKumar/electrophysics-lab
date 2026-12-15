//! 2D non-uniform conservative Finite-Volume / Finite-Integration-Technique (FIT)
//! Laplace-Poisson electrostatic solver with Jacobi-preconditioned Conjugate Gradient (PCG)
//! and exact symmetric Maxwell capacitance matrix extraction.

use serde::{Deserialize, Serialize};

pub const EPS0_F_PER_M: f64 = 8.854_187_812_8e-12;
pub const MU0_H_PER_M: f64 = 1.256_637_062_12e-6;
pub const C0_M_PER_S: f64 = 299_792_458.0;

const MAX_2D_NODES: usize = 40_000;
const MAX_PCG_ITERS: usize = 6_000;
const PCG_REL_TOL: f64 = 1e-10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryKind {
    DirichletGround,
    NeumannOpen,
}

#[derive(Debug, Clone)]
pub struct Grid2D {
    /// Monotonically increasing node x-coordinates in meters (length nx >= 3).
    pub xs: Vec<f64>,
    /// Monotonically increasing node y-coordinates in meters (length ny >= 3).
    pub ys: Vec<f64>,
    /// Relative permittivity per voxel cell: length (nx - 1) * (ny - 1), index cj * (nx - 1) + ci.
    pub cell_er: Vec<f64>,
    /// Conductor ID per node: -1 = free node, 0 = ground (0 V), 1..=M = signal conductor k.
    pub node_cond: Vec<i32>,
    pub left_bc: BoundaryKind,
    pub right_bc: BoundaryKind,
    pub bottom_bc: BoundaryKind,
    pub top_bc: BoundaryKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaxwellCap2DReport {
    pub nx: usize,
    pub ny: usize,
    pub n_conductors: usize,
    /// M x M Maxwell capacitance matrix in Farads per meter (row-major).
    pub cap_matrix_f_per_m: Vec<Vec<f64>>,
    /// Maximum relative reciprocity asymmetry |C_ij - C_ji| / max(|C_ii|, 1e-18).
    pub max_reciprocity_err: f64,
    pub total_pcg_iterations: usize,
    pub max_rel_residual: f64,
}

impl Grid2D {
    pub fn nx(&self) -> usize {
        self.xs.len()
    }
    pub fn ny(&self) -> usize {
        self.ys.len()
    }
    pub fn node_idx(&self, i: usize, j: usize) -> usize {
        j * self.xs.len() + i
    }
    pub fn cell_idx(&self, ci: usize, cj: usize) -> usize {
        cj * (self.xs.len() - 1) + ci
    }

    pub fn validate(&self) -> Result<usize, String> {
        let nx = self.xs.len();
        let ny = self.ys.len();
        if nx < 3 || ny < 3 {
            return Err(format!("2D grid requires nx, ny >= 3 (got {nx}x{ny})"));
        }
        if nx * ny > MAX_2D_NODES {
            return Err(format!(
                "2D grid node count {} exceeds admission budget {MAX_2D_NODES}",
                nx * ny
            ));
        }
        if self
            .xs
            .windows(2)
            .any(|w| !w[0].is_finite() || !w[1].is_finite() || w[1] <= w[0])
        {
            return Err("xs must be strictly increasing finite coordinates".into());
        }
        if self
            .ys
            .windows(2)
            .any(|w| !w[0].is_finite() || !w[1].is_finite() || w[1] <= w[0])
        {
            return Err("ys must be strictly increasing finite coordinates".into());
        }
        if self.cell_er.len() != (nx - 1) * (ny - 1) {
            return Err("cell_er length mismatch with (nx-1)*(ny-1)".into());
        }
        if self.cell_er.iter().any(|&er| !er.is_finite() || er <= 0.0) {
            return Err("all cell_er values must be finite and > 0".into());
        }
        if self.node_cond.len() != nx * ny {
            return Err("node_cond length mismatch with nx*ny".into());
        }
        let max_cond = self.node_cond.iter().copied().max().unwrap_or(-1);
        if max_cond < 1 {
            return Err("grid must contain at least one signal conductor (id >= 1)".into());
        }
        Ok(max_cond as usize)
    }
}

/// Build symmetric FIT/FVM edge conductances for every node (east, west, north, south).
/// Using voxel-based half-cell flux tubes handles both tangential (parallel/arithmetic)
/// and normal (series/harmonic) dielectric interfaces exactly while guaranteeing A = A^T.
struct Stencil2D {
    nx: usize,
    ny: usize,
    w_east: Vec<f64>,
    w_west: Vec<f64>,
    w_north: Vec<f64>,
    w_south: Vec<f64>,
    diag: Vec<f64>,
}

impl Stencil2D {
    fn assemble(grid: &Grid2D) -> Self {
        let nx = grid.nx();
        let ny = grid.ny();
        let n = nx * ny;
        let mut w_east = vec![0.0; n];
        let mut w_west = vec![0.0; n];
        let mut w_north = vec![0.0; n];
        let mut w_south = vec![0.0; n];

        // Horizontal edges: (i, j) <-> (i+1, j)
        for j in 0..ny {
            let dy_s = if j > 0 {
                0.5 * (grid.ys[j] - grid.ys[j - 1])
            } else {
                0.0
            };
            let dy_n = if j + 1 < ny {
                0.5 * (grid.ys[j + 1] - grid.ys[j])
            } else {
                0.0
            };
            for i in 0..(nx - 1) {
                let dx = grid.xs[i + 1] - grid.xs[i];
                let mut er_dy = 0.0;
                if j > 0 {
                    er_dy += grid.cell_er[grid.cell_idx(i, j - 1)] * dy_s;
                }
                if j + 1 < ny {
                    er_dy += grid.cell_er[grid.cell_idx(i, j)] * dy_n;
                }
                let w = EPS0_F_PER_M * er_dy / dx;
                let p = grid.node_idx(i, j);
                let q = grid.node_idx(i + 1, j);
                w_east[p] = w;
                w_west[q] = w;
            }
        }

        // Vertical edges: (i, j) <-> (i, j+1)
        for j in 0..(ny - 1) {
            let dy = grid.ys[j + 1] - grid.ys[j];
            for i in 0..nx {
                let dx_w = if i > 0 {
                    0.5 * (grid.xs[i] - grid.xs[i - 1])
                } else {
                    0.0
                };
                let dx_e = if i + 1 < nx {
                    0.5 * (grid.xs[i + 1] - grid.xs[i])
                } else {
                    0.0
                };
                let mut er_dx = 0.0;
                if i > 0 {
                    er_dx += grid.cell_er[grid.cell_idx(i - 1, j)] * dx_w;
                }
                if i + 1 < nx {
                    er_dx += grid.cell_er[grid.cell_idx(i, j)] * dx_e;
                }
                let w = EPS0_F_PER_M * er_dx / dy;
                let p = grid.node_idx(i, j);
                let q = grid.node_idx(i, j + 1);
                w_north[p] = w;
                w_south[q] = w;
            }
        }

        let mut diag = vec![0.0; n];
        for idx in 0..n {
            diag[idx] = w_east[idx] + w_west[idx] + w_north[idx] + w_south[idx];
        }

        Self {
            nx,
            ny,
            w_east,
            w_west,
            w_north,
            w_south,
            diag,
        }
    }

    /// Compute y = A * x over all nodes (restricted to `free` mask when `only_free` is true).
    fn matvec(&self, x: &[f64], free: &[bool], only_free: bool, y: &mut [f64]) {
        let nx = self.nx;
        let ny = self.ny;
        for j in 0..ny {
            let row = j * nx;
            for i in 0..nx {
                let idx = row + i;
                if only_free && !free[idx] {
                    y[idx] = 0.0;
                    continue;
                }
                let mut acc = self.diag[idx] * x[idx];
                if i + 1 < nx {
                    acc -= self.w_east[idx] * x[idx + 1];
                }
                if i > 0 {
                    acc -= self.w_west[idx] * x[idx - 1];
                }
                if j + 1 < ny {
                    acc -= self.w_north[idx] * x[idx + nx];
                }
                if j > 0 {
                    acc -= self.w_south[idx] * x[idx - nx];
                }
                y[idx] = acc;
            }
        }
    }
}

fn solve_pcg_2d(
    stencil: &Stencil2D,
    free: &[bool],
    phi_fixed: &[f64],
) -> Result<(Vec<f64>, usize, f64), String> {
    let n = free.len();
    let mut phi = phi_fixed.to_vec();

    // Right-hand side b = -(A * phi_fixed) on free nodes
    let mut ax0 = vec![0.0; n];
    stencil.matvec(phi_fixed, free, true, &mut ax0);
    let mut r = vec![0.0; n];
    let mut b_norm_sq = 0.0;
    for i in 0..n {
        if free[i] {
            r[i] = -ax0[i];
            b_norm_sq += r[i] * r[i];
        }
    }
    let b_norm = b_norm_sq.sqrt();
    if b_norm == 0.0 {
        return Ok((phi, 0, 0.0));
    }

    let mut inv_diag = vec![0.0; n];
    let mut z = vec![0.0; n];
    let mut p = vec![0.0; n];
    let mut rz = 0.0;
    for i in 0..n {
        if free[i] {
            let d = stencil.diag[i];
            if d <= 0.0 {
                return Err("singular 2D Laplace stencil (zero diagonal on free node)".into());
            }
            inv_diag[i] = 1.0 / d;
            z[i] = inv_diag[i] * r[i];
            p[i] = z[i];
            rz += r[i] * z[i];
        }
    }

    let mut ap = vec![0.0; n];
    let mut rel_res = 1.0;
    let mut iters = 0;

    for iter in 1..=MAX_PCG_ITERS {
        iters = iter;
        stencil.matvec(&p, free, true, &mut ap);
        let mut pap = 0.0;
        for i in 0..n {
            if free[i] {
                pap += p[i] * ap[i];
            }
        }
        if !pap.is_finite() || pap <= 0.0 {
            return Err("2D PCG encountered non-positive-definite curvature".into());
        }
        let alpha = rz / pap;
        let mut r_norm_sq = 0.0;
        for i in 0..n {
            if free[i] {
                phi[i] += alpha * p[i];
                r[i] -= alpha * ap[i];
                r_norm_sq += r[i] * r[i];
            }
        }
        rel_res = r_norm_sq.sqrt() / b_norm;
        if rel_res <= PCG_REL_TOL {
            return Ok((phi, iters, rel_res));
        }

        let mut rz_new = 0.0;
        for i in 0..n {
            if free[i] {
                z[i] = inv_diag[i] * r[i];
                rz_new += r[i] * z[i];
            }
        }
        let beta = rz_new / rz;
        for i in 0..n {
            if free[i] {
                p[i] = z[i] + beta * p[i];
            }
        }
        rz = rz_new;
    }

    if rel_res <= 1e-6 {
        Ok((phi, iters, rel_res))
    } else {
        Err(format!(
            "2D Laplace PCG failed to converge after {MAX_PCG_ITERS} iters (rel_res={rel_res:.3e})"
        ))
    }
}

/// Extract the full M x M Maxwell capacitance matrix (F/m) for a 2D cross-section.
pub fn extract_maxwell_capacitance_2d(grid: &Grid2D) -> Result<MaxwellCap2DReport, String> {
    let m = grid.validate()?;
    let nx = grid.nx();
    let ny = grid.ny();
    let n = nx * ny;

    // Resolve Dirichlet mask (conductors + grounded outer boundaries)
    let mut eff_cond = grid.node_cond.clone();
    for j in 0..ny {
        for i in 0..nx {
            let idx = grid.node_idx(i, j);
            if eff_cond[idx] >= 0 {
                continue;
            }
            let on_ground_wall = (i == 0 && grid.left_bc == BoundaryKind::DirichletGround)
                || (i + 1 == nx && grid.right_bc == BoundaryKind::DirichletGround)
                || (j == 0 && grid.bottom_bc == BoundaryKind::DirichletGround)
                || (j + 1 == ny && grid.top_bc == BoundaryKind::DirichletGround);
            if on_ground_wall {
                eff_cond[idx] = 0;
            }
        }
    }

    if !eff_cond.contains(&0) {
        return Err(
            "2D electrostatic problem requires at least one grounded reference node".into(),
        );
    }

    let free: Vec<bool> = eff_cond.iter().map(|&c| c < 0).collect();
    let stencil = Stencil2D::assemble(grid);

    let mut cap = vec![vec![0.0; m]; m];
    let mut total_iters = 0usize;
    let mut max_rel_res = 0.0_f64;
    let mut flux = vec![0.0; n];

    for k in 1..=m {
        let mut phi_fixed = vec![0.0; n];
        for idx in 0..n {
            if eff_cond[idx] == k as i32 {
                phi_fixed[idx] = 1.0;
            }
        }
        let (phi, iters, rel_res) = solve_pcg_2d(&stencil, &free, &phi_fixed)?;
        total_iters += iters;
        max_rel_res = max_rel_res.max(rel_res);

        // Net outward electric flux at every node = (A * phi)_idx
        stencil.matvec(&phi, &free, false, &mut flux);
        for (idx, &cid) in eff_cond.iter().enumerate() {
            if cid >= 1 && (cid as usize) <= m {
                cap[(cid as usize) - 1][k - 1] += flux[idx];
            }
        }
    }

    let mut max_asym = 0.0_f64;
    for i in 0..m {
        let (left, right) = cap.split_at_mut(i + 1);
        let row_i = &mut left[i];
        let diag_scale = row_i[i].abs().max(1e-18);
        for (offset, row_j) in right.iter_mut().enumerate() {
            let j = i + 1 + offset;
            let asym = (row_i[j] - row_j[i]).abs() / diag_scale;
            max_asym = max_asym.max(asym);
            let sym = 0.5 * (row_i[j] + row_j[i]);
            row_i[j] = sym;
            row_j[i] = sym;
        }
    }

    Ok(MaxwellCap2DReport {
        nx,
        ny,
        n_conductors: m,
        cap_matrix_f_per_m: cap,
        max_reciprocity_err: max_asym,
        total_pcg_iterations: total_iters,
        max_rel_residual: max_rel_res,
    })
}

/// Build a non-uniform 1D coordinate array snapped strictly onto `key_points` with
/// approximately `subdivs_per_span` subdivisions inside each interval.
pub fn build_snapped_axis(
    mut key_points: Vec<f64>,
    min_step: f64,
    target_points: usize,
) -> Vec<f64> {
    key_points.sort_by(|a, b| a.total_cmp(b));
    let mut dedup: Vec<f64> = Vec::with_capacity(key_points.len());
    for v in key_points {
        if dedup
            .last()
            .is_none_or(|&prev| (v - prev).abs() > min_step * 0.05)
        {
            dedup.push(v);
        }
    }
    if dedup.len() < 2 {
        return dedup;
    }
    let total_len = dedup[dedup.len() - 1] - dedup[0];
    let n_spans = dedup.len() - 1;
    let extra_budget = target_points.saturating_sub(dedup.len());

    let mut out = Vec::with_capacity(target_points + 4);
    for s in 0..n_spans {
        let a = dedup[s];
        let b = dedup[s + 1];
        let span = b - a;
        // Allocate at least 2 intervals per key span, plus proportional budget
        let prop = ((span / total_len) * extra_budget as f64).round() as usize;
        let sub = (prop.max(2)).min(((span / min_step).ceil() as usize).max(2));
        for k in 0..sub {
            out.push(a + span * (k as f64 / sub as f64));
        }
    }
    out.push(*dedup.last().unwrap());
    out
}
