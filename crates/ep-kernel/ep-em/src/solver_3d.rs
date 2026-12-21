//! 3D non-uniform conservative Finite-Volume / FIT Laplace-Poisson electrostatic solver
//! with Jacobi-PCG and full Maxwell capacitance matrix extraction for 3D planar
//! superconducting transmon pads + coplanar ground pockets.

use crate::solver_2d::{build_snapped_axis, BoundaryKind, EPS0_F_PER_M};
use serde::{Deserialize, Serialize};

const MAX_3D_NODES: usize = 60_000;
const MAX_PCG_3D_ITERS: usize = 3_000;
const PCG_3D_REL_TOL: f64 = 1e-8;

#[derive(Debug, Clone)]
pub struct Grid3D {
    pub xs: Vec<f64>,
    pub ys: Vec<f64>,
    pub zs: Vec<f64>,
    /// Voxel relative permittivity: index (ck * (ny-1) + cj) * (nx-1) + ci.
    pub cell_er: Vec<f64>,
    /// Conductor ID per node: -1 = free, 0 = ground, 1..=M = signal conductor.
    pub node_cond: Vec<i32>,
    pub outer_bc: BoundaryKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaxwellCap3DReport {
    pub grid_dims: [usize; 3],
    pub n_conductors: usize,
    /// Full M x M Maxwell capacitance matrix in femtofarads (fF).
    pub cap_matrix_ff: Vec<Vec<f64>>,
    pub max_reciprocity_err: f64,
    pub total_pcg_iterations: usize,
    pub max_rel_residual: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transmon3DEmRequest {
    pub pad_w_um: f64,
    pub pad_h_um: f64,
    pub pad_gap_um: f64,
    pub substrate_er: f64,
    #[serde(default = "default_pocket_margin_um")]
    pub pocket_margin_um: f64,
    #[serde(default = "default_sub_thickness_um")]
    pub substrate_thickness_um: f64,
    #[serde(default = "default_air_height_um")]
    pub air_height_um: f64,
    #[serde(default = "default_grid_3d_xy")]
    pub grid_nxy: usize,
    #[serde(default = "default_grid_3d_z")]
    pub grid_nz: usize,
}

fn default_pocket_margin_um() -> f64 {
    120.0
}
fn default_sub_thickness_um() -> f64 {
    350.0
}
fn default_air_height_um() -> f64 {
    350.0
}
fn default_grid_3d_xy() -> usize {
    25
}
fn default_grid_3d_z() -> usize {
    15
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transmon3DEmReport {
    pub grid_dims: [usize; 3],
    pub maxwell_cap_matrix_ff: Vec<Vec<f64>>,
    pub c_pad_a_gnd_ff: f64,
    pub c_pad_b_gnd_ff: f64,
    pub c_interpad_ff: f64,
    /// Exact floating-island differential pad shunt capacitance seen across the JJ (fF).
    pub c_diff_ff: f64,
    pub max_reciprocity_err: f64,
    pub pcg_iterations: usize,
    pub max_rel_residual: f64,
}

impl Grid3D {
    fn nx(&self) -> usize {
        self.xs.len()
    }
    fn ny(&self) -> usize {
        self.ys.len()
    }
    fn nz(&self) -> usize {
        self.zs.len()
    }
    fn node_idx(&self, i: usize, j: usize, k: usize) -> usize {
        (k * self.ny() + j) * self.nx() + i
    }
    fn cell_idx(&self, ci: usize, cj: usize, ck: usize) -> usize {
        (ck * (self.ny() - 1) + cj) * (self.nx() - 1) + ci
    }

    fn validate(&self) -> Result<usize, String> {
        let (nx, ny, nz) = (self.nx(), self.ny(), self.nz());
        if nx < 3 || ny < 3 || nz < 3 {
            return Err(format!(
                "3D grid requires nx,ny,nz >= 3 (got {nx}x{ny}x{nz})"
            ));
        }
        let n = nx * ny * nz;
        if n > MAX_3D_NODES {
            return Err(format!(
                "3D grid node count {n} exceeds admission budget {MAX_3D_NODES}"
            ));
        }
        if self.cell_er.len() != (nx - 1) * (ny - 1) * (nz - 1) {
            return Err("3D cell_er length mismatch".into());
        }
        for axis in [&self.xs, &self.ys, &self.zs] {
            if axis
                .windows(2)
                .any(|w| !w[0].is_finite() || !w[1].is_finite() || w[1] <= w[0])
            {
                return Err("3D xs/ys/zs must be strictly increasing finite coordinates".into());
            }
        }
        if self.cell_er.iter().any(|&er| !er.is_finite() || er <= 0.0) {
            return Err("all 3D cell_er values must be finite and > 0".into());
        }
        if self.node_cond.len() != n {
            return Err("3D node_cond length mismatch".into());
        }
        let m = self.node_cond.iter().copied().max().unwrap_or(-1);
        if m < 1 {
            return Err("3D grid must contain at least one signal conductor".into());
        }
        Ok(m as usize)
    }
}

struct Stencil3D {
    nx: usize,
    ny: usize,
    nz: usize,
    w_xp: Vec<f64>,
    w_xm: Vec<f64>,
    w_yp: Vec<f64>,
    w_ym: Vec<f64>,
    w_zp: Vec<f64>,
    w_zm: Vec<f64>,
    diag: Vec<f64>,
}

impl Stencil3D {
    fn assemble(grid: &Grid3D) -> Self {
        let (nx, ny, nz) = (grid.nx(), grid.ny(), grid.nz());
        let n = nx * ny * nz;
        let mut w_xp = vec![0.0; n];
        let mut w_xm = vec![0.0; n];
        let mut w_yp = vec![0.0; n];
        let mut w_ym = vec![0.0; n];
        let mut w_zp = vec![0.0; n];
        let mut w_zm = vec![0.0; n];

        // X-edges: (i,j,k) <-> (i+1,j,k)
        for k in 0..nz {
            let dz_m = if k > 0 {
                0.5 * (grid.zs[k] - grid.zs[k - 1])
            } else {
                0.0
            };
            let dz_p = if k + 1 < nz {
                0.5 * (grid.zs[k + 1] - grid.zs[k])
            } else {
                0.0
            };
            for j in 0..ny {
                let dy_m = if j > 0 {
                    0.5 * (grid.ys[j] - grid.ys[j - 1])
                } else {
                    0.0
                };
                let dy_p = if j + 1 < ny {
                    0.5 * (grid.ys[j + 1] - grid.ys[j])
                } else {
                    0.0
                };
                for i in 0..(nx - 1) {
                    let dx = grid.xs[i + 1] - grid.xs[i];
                    let mut er_area = 0.0;
                    if j > 0 && k > 0 {
                        er_area += grid.cell_er[grid.cell_idx(i, j - 1, k - 1)] * dy_m * dz_m;
                    }
                    if j + 1 < ny && k > 0 {
                        er_area += grid.cell_er[grid.cell_idx(i, j, k - 1)] * dy_p * dz_m;
                    }
                    if j > 0 && k + 1 < nz {
                        er_area += grid.cell_er[grid.cell_idx(i, j - 1, k)] * dy_m * dz_p;
                    }
                    if j + 1 < ny && k + 1 < nz {
                        er_area += grid.cell_er[grid.cell_idx(i, j, k)] * dy_p * dz_p;
                    }
                    let w = EPS0_F_PER_M * er_area / dx;
                    let p = grid.node_idx(i, j, k);
                    let q = grid.node_idx(i + 1, j, k);
                    w_xp[p] = w;
                    w_xm[q] = w;
                }
            }
        }

        // Y-edges: (i,j,k) <-> (i,j+1,k)
        for k in 0..nz {
            let dz_m = if k > 0 {
                0.5 * (grid.zs[k] - grid.zs[k - 1])
            } else {
                0.0
            };
            let dz_p = if k + 1 < nz {
                0.5 * (grid.zs[k + 1] - grid.zs[k])
            } else {
                0.0
            };
            for j in 0..(ny - 1) {
                let dy = grid.ys[j + 1] - grid.ys[j];
                for i in 0..nx {
                    let dx_m = if i > 0 {
                        0.5 * (grid.xs[i] - grid.xs[i - 1])
                    } else {
                        0.0
                    };
                    let dx_p = if i + 1 < nx {
                        0.5 * (grid.xs[i + 1] - grid.xs[i])
                    } else {
                        0.0
                    };
                    let mut er_area = 0.0;
                    if i > 0 && k > 0 {
                        er_area += grid.cell_er[grid.cell_idx(i - 1, j, k - 1)] * dx_m * dz_m;
                    }
                    if i + 1 < nx && k > 0 {
                        er_area += grid.cell_er[grid.cell_idx(i, j, k - 1)] * dx_p * dz_m;
                    }
                    if i > 0 && k + 1 < nz {
                        er_area += grid.cell_er[grid.cell_idx(i - 1, j, k)] * dx_m * dz_p;
                    }
                    if i + 1 < nx && k + 1 < nz {
                        er_area += grid.cell_er[grid.cell_idx(i, j, k)] * dx_p * dz_p;
                    }
                    let w = EPS0_F_PER_M * er_area / dy;
                    let p = grid.node_idx(i, j, k);
                    let q = grid.node_idx(i, j + 1, k);
                    w_yp[p] = w;
                    w_ym[q] = w;
                }
            }
        }

        // Z-edges: (i,j,k) <-> (i,j,k+1)
        for k in 0..(nz - 1) {
            let dz = grid.zs[k + 1] - grid.zs[k];
            for j in 0..ny {
                let dy_m = if j > 0 {
                    0.5 * (grid.ys[j] - grid.ys[j - 1])
                } else {
                    0.0
                };
                let dy_p = if j + 1 < ny {
                    0.5 * (grid.ys[j + 1] - grid.ys[j])
                } else {
                    0.0
                };
                for i in 0..nx {
                    let dx_m = if i > 0 {
                        0.5 * (grid.xs[i] - grid.xs[i - 1])
                    } else {
                        0.0
                    };
                    let dx_p = if i + 1 < nx {
                        0.5 * (grid.xs[i + 1] - grid.xs[i])
                    } else {
                        0.0
                    };
                    let mut er_area = 0.0;
                    if i > 0 && j > 0 {
                        er_area += grid.cell_er[grid.cell_idx(i - 1, j - 1, k)] * dx_m * dy_m;
                    }
                    if i + 1 < nx && j > 0 {
                        er_area += grid.cell_er[grid.cell_idx(i, j - 1, k)] * dx_p * dy_m;
                    }
                    if i > 0 && j + 1 < ny {
                        er_area += grid.cell_er[grid.cell_idx(i - 1, j, k)] * dx_m * dy_p;
                    }
                    if i + 1 < nx && j + 1 < ny {
                        er_area += grid.cell_er[grid.cell_idx(i, j, k)] * dx_p * dy_p;
                    }
                    let w = EPS0_F_PER_M * er_area / dz;
                    let p = grid.node_idx(i, j, k);
                    let q = grid.node_idx(i, j, k + 1);
                    w_zp[p] = w;
                    w_zm[q] = w;
                }
            }
        }

        let mut diag = vec![0.0; n];
        for idx in 0..n {
            diag[idx] = w_xp[idx] + w_xm[idx] + w_yp[idx] + w_ym[idx] + w_zp[idx] + w_zm[idx];
        }

        Self {
            nx,
            ny,
            nz,
            w_xp,
            w_xm,
            w_yp,
            w_ym,
            w_zp,
            w_zm,
            diag,
        }
    }

    fn matvec(&self, x: &[f64], free: &[bool], only_free: bool, y: &mut [f64]) {
        let (nx, ny, nz) = (self.nx, self.ny, self.nz);
        let plane = nx * ny;
        for k in 0..nz {
            let k_off = k * plane;
            for j in 0..ny {
                let row = k_off + j * nx;
                for i in 0..nx {
                    let idx = row + i;
                    if only_free && !free[idx] {
                        y[idx] = 0.0;
                        continue;
                    }
                    let mut acc = self.diag[idx] * x[idx];
                    if i + 1 < nx {
                        acc -= self.w_xp[idx] * x[idx + 1];
                    }
                    if i > 0 {
                        acc -= self.w_xm[idx] * x[idx - 1];
                    }
                    if j + 1 < ny {
                        acc -= self.w_yp[idx] * x[idx + nx];
                    }
                    if j > 0 {
                        acc -= self.w_ym[idx] * x[idx - nx];
                    }
                    if k + 1 < nz {
                        acc -= self.w_zp[idx] * x[idx + plane];
                    }
                    if k > 0 {
                        acc -= self.w_zm[idx] * x[idx - plane];
                    }
                    y[idx] = acc;
                }
            }
        }
    }
}

fn solve_pcg_3d(
    stencil: &Stencil3D,
    free: &[bool],
    phi_fixed: &[f64],
) -> Result<(Vec<f64>, usize, f64), String> {
    let n = free.len();
    let mut phi = phi_fixed.to_vec();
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
                return Err("singular 3D Laplace stencil".into());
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

    for iter in 1..=MAX_PCG_3D_ITERS {
        iters = iter;
        stencil.matvec(&p, free, true, &mut ap);
        let mut pap = 0.0;
        for i in 0..n {
            if free[i] {
                pap += p[i] * ap[i];
            }
        }
        if !pap.is_finite() || pap <= 0.0 {
            return Err("3D PCG encountered non-positive-definite curvature".into());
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
        if rel_res <= PCG_3D_REL_TOL {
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

    if rel_res <= 1e-5 {
        Ok((phi, iters, rel_res))
    } else {
        Err(format!(
            "3D Laplace PCG failed to converge after {MAX_PCG_3D_ITERS} iters (rel_res={rel_res:.3e})"
        ))
    }
}

/// Extract full M x M 3D Maxwell capacitance matrix (in femtofarads).
pub fn extract_maxwell_capacitance_3d(grid: &Grid3D) -> Result<MaxwellCap3DReport, String> {
    let m = grid.validate()?;
    let (nx, ny, nz) = (grid.nx(), grid.ny(), grid.nz());
    let n = nx * ny * nz;

    let mut eff_cond = grid.node_cond.clone();
    if grid.outer_bc == BoundaryKind::DirichletGround {
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    if i == 0 || i + 1 == nx || j == 0 || j + 1 == ny || k == 0 || k + 1 == nz {
                        let idx = grid.node_idx(i, j, k);
                        if eff_cond[idx] < 0 {
                            eff_cond[idx] = 0;
                        }
                    }
                }
            }
        }
    }

    if !eff_cond.contains(&0) {
        return Err("3D electrostatic solve requires grounded reference boundary".into());
    }

    let free: Vec<bool> = eff_cond.iter().map(|&c| c < 0).collect();
    let stencil = Stencil3D::assemble(grid);

    let mut cap_f = vec![vec![0.0; m]; m];
    let mut total_iters = 0usize;
    let mut max_rel_res = 0.0_f64;
    let mut flux = vec![0.0; n];

    for c_id in 1..=m {
        let mut phi_fixed = vec![0.0; n];
        for idx in 0..n {
            if eff_cond[idx] == c_id as i32 {
                phi_fixed[idx] = 1.0;
            }
        }
        let (phi, iters, rel_res) = solve_pcg_3d(&stencil, &free, &phi_fixed)?;
        total_iters += iters;
        max_rel_res = max_rel_res.max(rel_res);

        stencil.matvec(&phi, &free, false, &mut flux);
        for (idx, &cid) in eff_cond.iter().enumerate() {
            if cid >= 1 && (cid as usize) <= m {
                cap_f[(cid as usize) - 1][c_id - 1] += flux[idx];
            }
        }
    }

    let mut max_asym = 0.0_f64;
    for i in 0..m {
        let (left, right) = cap_f.split_at_mut(i + 1);
        let row_i = &mut left[i];
        let diag_scale = row_i[i].abs().max(1e-20);
        for (offset, row_j) in right.iter_mut().enumerate() {
            let j = i + 1 + offset;
            let asym = (row_i[j] - row_j[i]).abs() / diag_scale;
            max_asym = max_asym.max(asym);
            let sym = 0.5 * (row_i[j] + row_j[i]);
            row_i[j] = sym;
            row_j[i] = sym;
        }
    }

    let cap_matrix_ff: Vec<Vec<f64>> = cap_f
        .iter()
        .map(|row| row.iter().map(|&v| v * 1e15).collect())
        .collect();

    Ok(MaxwellCap3DReport {
        grid_dims: [nx, ny, nz],
        n_conductors: m,
        cap_matrix_ff,
        max_reciprocity_err: max_asym,
        total_pcg_iterations: total_iters,
        max_rel_residual: max_rel_res,
    })
}

/// Construct the exact 3D FVM grid for a planar superconducting transmon pocket.
pub fn build_transmon_3d_grid(req: &Transmon3DEmRequest) -> Result<Grid3D, String> {
    if ![
        req.pad_w_um,
        req.pad_h_um,
        req.pad_gap_um,
        req.pocket_margin_um,
        req.substrate_thickness_um,
        req.air_height_um,
    ]
    .iter()
    .all(|&v| v.is_finite() && v > 0.0)
    {
        return Err(
            "transmon padWUm, padHUm, padGapUm, pocketMarginUm, substrateThicknessUm, and airHeightUm must be finite and > 0"
                .into(),
        );
    }
    if !req.substrate_er.is_finite() || req.substrate_er < 1.0 {
        return Err("substrateEr must be finite and >= 1.0".into());
    }
    let nxy = req.grid_nxy.clamp(13, 39);
    let nz = req.grid_nz.clamp(9, 25);

    let pw = req.pad_w_um * 1e-6;
    let ph = req.pad_h_um * 1e-6;
    let gap = req.pad_gap_um * 1e-6;
    let margin = req.pocket_margin_um.max(30.0) * 1e-6;
    let gnd_rim = 0.6 * margin;
    let t_sub = req.substrate_thickness_um.max(100.0) * 1e-6;
    let h_air = req.air_height_um.max(100.0) * 1e-6;

    let x_half_pad = 0.5 * pw;
    let x_half_pocket = x_half_pad + margin;
    let x_half_box = x_half_pocket + gnd_rim;

    let y_pad_in = 0.5 * gap;
    let y_pad_out = y_pad_in + ph;
    let y_pocket = y_pad_out + margin;
    let y_box = y_pocket + gnd_rim;

    let xs = build_snapped_axis(
        vec![
            -x_half_box,
            -x_half_pocket,
            -x_half_pad,
            x_half_pad,
            x_half_pocket,
            x_half_box,
        ],
        (gap * 0.25).max(5e-6),
        nxy,
    );
    let ys = build_snapped_axis(
        vec![
            -y_box, -y_pocket, -y_pad_out, -y_pad_in, y_pad_in, y_pad_out, y_pocket, y_box,
        ],
        (gap * 0.25).max(5e-6),
        nxy,
    );
    let zs = build_snapped_axis(vec![0.0, t_sub, t_sub + h_air], 10e-6, nz);

    let (nx, ny, nz_actual) = (xs.len(), ys.len(), zs.len());
    let mut cell_er = vec![1.0; (nx - 1) * (ny - 1) * (nz_actual - 1)];
    for ck in 0..(nz_actual - 1) {
        let zm = 0.5 * (zs[ck] + zs[ck + 1]);
        let er = if zm < t_sub { req.substrate_er } else { 1.0 };
        for cj in 0..(ny - 1) {
            for ci in 0..(nx - 1) {
                cell_er[(ck * (ny - 1) + cj) * (nx - 1) + ci] = er;
            }
        }
    }

    // Locate the exact substrate-surface plane index k_surf where zs[k] == t_sub
    let k_surf = zs
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| ((**a - t_sub).abs()).total_cmp(&((**b - t_sub).abs())))
        .map(|(k, _)| k)
        .unwrap_or(nz_actual / 2);

    let eps = 1e-12;
    let mut node_cond = vec![-1i32; nx * ny * nz_actual];
    for (j, &y) in ys.iter().enumerate() {
        for (i, &x) in xs.iter().enumerate() {
            let idx = (k_surf * ny + j) * nx + i;
            let in_pad_a = x >= -x_half_pad - eps
                && x <= x_half_pad + eps
                && y >= y_pad_in - eps
                && y <= y_pad_out + eps;
            let in_pad_b = x >= -x_half_pad - eps
                && x <= x_half_pad + eps
                && y >= -y_pad_out - eps
                && y <= -y_pad_in + eps;
            let outside_pocket = x.abs() >= x_half_pocket - eps || y.abs() >= y_pocket - eps;

            if in_pad_a {
                node_cond[idx] = 1;
            } else if in_pad_b {
                node_cond[idx] = 2;
            } else if outside_pocket {
                node_cond[idx] = 0;
            }
        }
    }

    Ok(Grid3D {
        xs,
        ys,
        zs,
        cell_er,
        node_cond,
        outer_bc: BoundaryKind::DirichletGround,
    })
}

/// Extract physical 3D Maxwell capacitance matrix and differential shunt capacitance
/// for a planar superconducting transmon (2 pads + coplanar ground pocket on dielectric substrate).
pub fn extract_transmon_3d_capacitance(
    req: &Transmon3DEmRequest,
) -> Result<Transmon3DEmReport, String> {
    let grid = build_transmon_3d_grid(req)?;
    let rep = extract_maxwell_capacitance_3d(&grid)?;
    let c11 = rep.cap_matrix_ff[0][0];
    let c12 = rep.cap_matrix_ff[0][1]; // <= 0
    let c22 = rep.cap_matrix_ff[1][1];

    let c_interpad_ff = (-c12).max(0.0);
    let c_pad_a_gnd_ff = (c11 + c12).max(0.0);
    let c_pad_b_gnd_ff = (c22 + c12).max(0.0);
    let c_series_gnd = if c_pad_a_gnd_ff + c_pad_b_gnd_ff > 1e-12 {
        (c_pad_a_gnd_ff * c_pad_b_gnd_ff) / (c_pad_a_gnd_ff + c_pad_b_gnd_ff)
    } else {
        0.0
    };
    let c_diff_ff = c_interpad_ff + c_series_gnd;

    Ok(Transmon3DEmReport {
        grid_dims: rep.grid_dims,
        maxwell_cap_matrix_ff: rep.cap_matrix_ff,
        c_pad_a_gnd_ff,
        c_pad_b_gnd_ff,
        c_interpad_ff,
        c_diff_ff,
        max_reciprocity_err: rep.max_reciprocity_err,
        pcg_iterations: rep.total_pcg_iterations,
        max_rel_residual: rep.max_rel_residual,
    })
}
