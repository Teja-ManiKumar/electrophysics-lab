//! TODO V3-030 — 3D Linear Thermo-Elastic Navier-Cauchy FEM, Package Warpage & Solder Fatigue.
//!
//! Solves static 3D thermo-elastic equilibrium on graded hexahedral meshes:
//!   `div(sigma) = 0`,  `sigma = C : (eps(u) - alpha_CTE * (T - T_ref) * I)`
//! using Wilson-Taylor incompatible-mode 8-node hexahedral elements (`H8-IM9`) with
//! exact element-level static condensation of the 9 internal bubble modes (locking-free
//! bending on thin silicon-die / copper / FR-4 stacks).
//!
//! Computes:
//! - Full 3D nodal displacement field `(u_x, u_y, u_z)` and die/PCB warpage deflection `Delta z`.
//! - Element-centroid Cauchy stress tensor and von Mises equivalent stress `sigma_vM`.
//! - Consistent nodal reaction forces verifying rigid-body force & moment equilibrium
//!   (`integral_{dOmega} t dA = 0` and `integral_{dOmega} r x t dA = 0`).
//! - Analytic Timoshenko (1925) bi-material strip curvature reference.
//! - Coffin-Manson and Engelmaier solder-joint thermal-cycling fatigue life `N_f`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Isotropic linear thermo-elastic material parameters.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThermoElasticMaterial {
    /// Young's modulus `E` (Pa).
    pub youngs_modulus_pa: f64,
    /// Poisson's ratio `nu` in `(-1, 0.5)`.
    pub poissons_ratio: f64,
    /// Coefficient of thermal expansion `alpha_CTE` `(1/K)`.
    pub cte_per_k: f64,
}

impl ThermoElasticMaterial {
    pub fn silicon_die() -> Self {
        Self {
            youngs_modulus_pa: 130.0e9,
            poissons_ratio: 0.28,
            cte_per_k: 2.6e-6,
        }
    }

    pub fn copper() -> Self {
        Self {
            youngs_modulus_pa: 110.0e9,
            poissons_ratio: 0.34,
            cte_per_k: 16.5e-6,
        }
    }

    pub fn fr4_pcb() -> Self {
        Self {
            youngs_modulus_pa: 22.0e9,
            poissons_ratio: 0.18,
            cte_per_k: 17.0e-6,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if !self.youngs_modulus_pa.is_finite() || self.youngs_modulus_pa <= 0.0 {
            return Err("Young's modulus must be finite and > 0 Pa".into());
        }
        if !self.poissons_ratio.is_finite()
            || self.poissons_ratio <= -1.0
            || self.poissons_ratio >= 0.5
        {
            return Err("Poisson's ratio must be finite and in (-1, 0.5)".into());
        }
        if !self.cte_per_k.is_finite() {
            return Err("CTE must be finite".into());
        }
        Ok(())
    }

    /// 6x6 isotropic elasticity matrix `C` in Voigt engineering shear order
    /// `[exx, eyy, ezz, gamma_xy, gamma_yz, gamma_zx]`.
    pub fn elasticity_voigt(&self) -> [[f64; 6]; 6] {
        let e = self.youngs_modulus_pa;
        let nu = self.poissons_ratio;
        let lam = e * nu / ((1.0 + nu) * (1.0 - 2.0 * nu));
        let mu = e / (2.0 * (1.0 + nu));
        let c11 = lam + 2.0 * mu;
        [
            [c11, lam, lam, 0.0, 0.0, 0.0],
            [lam, c11, lam, 0.0, 0.0, 0.0],
            [lam, lam, c11, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, mu, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0, mu, 0.0],
            [0.0, 0.0, 0.0, 0.0, 0.0, mu],
        ]
    }
}

/// Cartesian displacement component selector (`0 = x, 1 = y, 2 = z`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DispAxis {
    X = 0,
    Y = 1,
    Z = 2,
}

/// Cauchy stress tensor (Pa) and von Mises equivalent stress at an element centroid.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElementStress {
    pub s_xx_pa: f64,
    pub s_yy_pa: f64,
    pub s_zz_pa: f64,
    pub t_xy_pa: f64,
    pub t_yz_pa: f64,
    pub t_zx_pa: f64,
    pub von_mises_pa: f64,
}

impl ElementStress {
    pub fn from_voigt(s: [f64; 6]) -> Self {
        let d1 = s[0] - s[1];
        let d2 = s[1] - s[2];
        let d3 = s[2] - s[0];
        let vm = (0.5
            * (d1 * d1 + d2 * d2 + d3 * d3 + 6.0 * (s[3] * s[3] + s[4] * s[4] + s[5] * s[5])))
            .max(0.0)
            .sqrt();
        Self {
            s_xx_pa: s[0],
            s_yy_pa: s[1],
            s_zz_pa: s[2],
            t_xy_pa: s[3],
            t_yz_pa: s[4],
            t_zx_pa: s[5],
            von_mises_pa: vm,
        }
    }
}

/// Complete 3D thermo-mechanical FEM solution, warpage metrics, and rigid-body equilibrium audit.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThermoMechResult {
    /// Nodal displacements `[ux_0, uy_0, uz_0, ux_1, ...]`, length `3 * n_nodes`.
    pub displacements_m: Vec<f64>,
    /// Element-centroid stress tensors and von Mises stresses, length `n_elems`.
    pub element_stresses: Vec<ElementStress>,
    /// Maximum von Mises equivalent stress across the entire 3D stack (Pa).
    pub max_von_mises_pa: f64,
    /// Global out-of-plane warpage `max(u_z) - min(u_z)` (m).
    pub warpage_delta_z_m: f64,
    /// Sum of all nodal reaction forces `[sum Rx, sum Ry, sum Rz]` (N); must be ~0 by equilibrium.
    pub reaction_force_sum_n: [f64; 3],
    /// Sum of all nodal reaction moments `[sum Mx, sum My, sum Mz]` (N*m); must be ~0 by equilibrium.
    pub reaction_moment_sum_nm: [f64; 3],
    /// Characteristic internal thermal force scale `||f_thermal||_2` (N) for relative equilibrium checks.
    pub thermal_load_norm_n: f64,
}

const HEX_CORNERS: [[f64; 3]; 8] = [
    [-1.0, -1.0, -1.0],
    [1.0, -1.0, -1.0],
    [1.0, 1.0, -1.0],
    [-1.0, 1.0, -1.0],
    [-1.0, -1.0, 1.0],
    [1.0, -1.0, 1.0],
    [1.0, 1.0, 1.0],
    [-1.0, 1.0, 1.0],
];

/// Small dense 9x9 Gauss-Jordan linear solver `A * X = B` for static condensation of H8-IM9 bubble modes.
#[allow(clippy::needless_range_loop)]
fn solve_9x9_multi(
    a_in: &[[f64; 9]; 9],
    b_in: &[[f64; 25]; 9],
    m_cols: usize,
) -> Result<[[f64; 25]; 9], String> {
    let mut a = *a_in;
    let mut b = *b_in;
    for col in 0..9 {
        let mut piv = col;
        let mut max_abs = a[col][col].abs();
        for r in (col + 1)..9 {
            if a[r][col].abs() > max_abs {
                max_abs = a[r][col].abs();
                piv = r;
            }
        }
        if !max_abs.is_finite() || max_abs < 1e-24 {
            return Err("singular H8-IM9 internal bubble stiffness K_aa".into());
        }
        if piv != col {
            a.swap(col, piv);
            b.swap(col, piv);
        }
        let diag = a[col][col];
        for c in col..9 {
            a[col][c] /= diag;
        }
        for c in 0..m_cols {
            b[col][c] /= diag;
        }
        for r in 0..9 {
            if r == col {
                continue;
            }
            let f = a[r][col];
            if f == 0.0 {
                continue;
            }
            for c in col..9 {
                a[r][c] -= f * a[col][c];
            }
            for c in 0..m_cols {
                b[r][c] -= f * b[col][c];
            }
        }
    }
    Ok(b)
}

/// Pivoted banded LU solver for global 3D structural stiffness systems.
struct PivotedBandedLu {
    n: usize,
    bw: usize,
    ab: Vec<f64>,
    ipiv: Vec<usize>,
}

impl PivotedBandedLu {
    fn new(n: usize, bw: usize) -> Self {
        let ld = 3 * bw + 1;
        Self {
            n,
            bw,
            ab: vec![0.0; n * ld],
            ipiv: vec![0; n],
        }
    }

    #[inline]
    fn idx(&self, i: usize, j: usize) -> usize {
        let ld = 3 * self.bw + 1;
        let row = (2 * self.bw) as isize + (i as isize) - (j as isize);
        debug_assert!(row >= 0 && (row as usize) < ld);
        j * ld + (row as usize)
    }

    #[inline]
    fn add(&mut self, i: usize, j: usize, val: f64) {
        let k = self.idx(i, j);
        self.ab[k] += val;
    }

    fn factorize(&mut self) -> Result<(), String> {
        let n = self.n;
        let bw = self.bw;
        let ld = 3 * bw + 1;

        for k in 0..n {
            let row_end = (k + bw).min(n - 1);
            let mut piv = k;
            let mut max_abs = self.ab[k * ld + 2 * bw].abs();
            for i in (k + 1)..=row_end {
                let v = self.ab[k * ld + (2 * bw + i - k)].abs();
                if v > max_abs {
                    max_abs = v;
                    piv = i;
                }
            }
            if !max_abs.is_finite() || max_abs < 1e-18 {
                return Err(format!(
                    "singular structural stiffness matrix at DOF {k} (check rigid-body kinematic constraints)"
                ));
            }
            self.ipiv[k] = piv;

            let col_end = (k + 2 * bw).min(n - 1);
            if piv != k {
                for j in k..=col_end {
                    let r1 = (2 * bw) as isize + (k as isize) - (j as isize);
                    let r2 = (2 * bw) as isize + (piv as isize) - (j as isize);
                    self.ab.swap(j * ld + (r1 as usize), j * ld + (r2 as usize));
                }
            }

            let diag = self.ab[k * ld + 2 * bw];
            for i in (k + 1)..=row_end {
                let lik_pos = k * ld + (2 * bw + i - k);
                let mult = self.ab[lik_pos] / diag;
                self.ab[lik_pos] = mult;
                if mult == 0.0 {
                    continue;
                }
                for j in (k + 1)..=col_end {
                    let rk = (2 * bw) as isize + (k as isize) - (j as isize);
                    let ri = (2 * bw) as isize + (i as isize) - (j as isize);
                    let ukj = self.ab[j * ld + (rk as usize)];
                    if ukj != 0.0 {
                        self.ab[j * ld + (ri as usize)] -= mult * ukj;
                    }
                }
            }
        }
        Ok(())
    }

    fn solve(&self, rhs: &[f64]) -> Vec<f64> {
        let n = self.n;
        let bw = self.bw;
        let ld = 3 * bw + 1;
        let mut x = rhs.to_vec();

        for k in 0..n {
            let piv = self.ipiv[k];
            if piv != k {
                x.swap(k, piv);
            }
            let xk = x[k];
            if xk == 0.0 {
                continue;
            }
            let row_end = (k + bw).min(n - 1);
            for i in (k + 1)..=row_end {
                let lik = self.ab[k * ld + (2 * bw + i - k)];
                x[i] -= lik * xk;
            }
        }

        for k in (0..n).rev() {
            let mut sum = x[k];
            let col_end = (k + 2 * bw).min(n - 1);
            for j in (k + 1)..=col_end {
                let rk = (2 * bw) as isize + (k as isize) - (j as isize);
                sum -= self.ab[j * ld + (rk as usize)] * x[j];
            }
            x[k] = sum / self.ab[k * ld + 2 * bw];
        }
        x
    }
}

/// Condensed H8-IM9 element data cached for assembly, reaction audit, and bubble stress recovery.
struct H8Im9Element {
    k_eff: [[f64; 24]; 24],
    f_eff: [f64; 24],
    /// `K_aa^{-1} * K_au` (`9 x 24`) for exact post-solve internal bubble recovery.
    kaa_inv_kau: [[f64; 24]; 9],
    /// `K_aa^{-1} * f_a` (`9`) for exact post-solve internal bubble recovery.
    kaa_inv_fa: [f64; 9],
}

#[allow(clippy::needless_range_loop)]
fn build_h8_im9_element(
    dx: f64,
    dy: f64,
    dz: f64,
    mat: ThermoElasticMaterial,
    dt_nodes: [f64; 8],
) -> Result<H8Im9Element, String> {
    let c_mat = mat.elasticity_voigt();
    let alpha = mat.cte_per_k;
    let det_j = 0.125 * dx * dy * dz;
    let inv_j = [2.0 / dx, 2.0 / dy, 2.0 / dz];
    let gp = [-1.0 / 3.0_f64.sqrt(), 1.0 / 3.0_f64.sqrt()];

    let mut k_uu = [[0.0_f64; 24]; 24];
    let mut k_ua = [[0.0_f64; 9]; 24];
    let mut k_aa = [[0.0_f64; 9]; 9];
    let mut f_u = [0.0_f64; 24];
    let mut f_a = [0.0_f64; 9];

    for &xi in &gp {
        for &eta in &gp {
            for &zeta in &gp {
                let mut b_u = [[0.0_f64; 24]; 6];
                let mut dt_gp = 0.0_f64;
                for a in 0..8 {
                    let [sx, sy, sz] = HEX_CORNERS[a];
                    let ax = 1.0 + sx * xi;
                    let ay = 1.0 + sy * eta;
                    let az = 1.0 + sz * zeta;
                    let n_a = 0.125 * ax * ay * az;
                    dt_gp += n_a * dt_nodes[a];

                    let dnx = 0.125 * sx * ay * az * inv_j[0];
                    let dny = 0.125 * ax * sy * az * inv_j[1];
                    let dnz = 0.125 * ax * ay * sz * inv_j[2];
                    let col = 3 * a;
                    b_u[0][col] = dnx;
                    b_u[1][col + 1] = dny;
                    b_u[2][col + 2] = dnz;
                    b_u[3][col] = dny;
                    b_u[3][col + 1] = dnx;
                    b_u[4][col + 1] = dnz;
                    b_u[4][col + 2] = dny;
                    b_u[5][col] = dnz;
                    b_u[5][col + 2] = dnx;
                }

                // Wilson-Taylor 3x3 incompatible bubble strain-displacement matrix B_a
                let dm = [
                    -2.0 * xi * inv_j[0],
                    -2.0 * eta * inv_j[1],
                    -2.0 * zeta * inv_j[2],
                ];
                let mut b_a = [[0.0_f64; 9]; 6];
                b_a[0][0] = dm[0];
                b_a[3][1] = dm[0];
                b_a[5][2] = dm[0];
                b_a[3][3] = dm[1];
                b_a[1][4] = dm[1];
                b_a[4][5] = dm[1];
                b_a[5][6] = dm[2];
                b_a[4][7] = dm[2];
                b_a[2][8] = dm[2];

                let e_th = alpha * dt_gp;
                let mut sig_th = [0.0_f64; 6];
                for i in 0..6 {
                    sig_th[i] = (c_mat[i][0] + c_mat[i][1] + c_mat[i][2]) * e_th;
                }

                // C * B_u (6 x 24) and C * B_a (6 x 9)
                let mut cb_u = [[0.0_f64; 24]; 6];
                let mut cb_a = [[0.0_f64; 9]; 6];
                for i in 0..6 {
                    for c in 0..24 {
                        let mut s = 0.0;
                        for k in 0..6 {
                            s += c_mat[i][k] * b_u[k][c];
                        }
                        cb_u[i][c] = s;
                    }
                    for c in 0..9 {
                        let mut s = 0.0;
                        for k in 0..6 {
                            s += c_mat[i][k] * b_a[k][c];
                        }
                        cb_a[i][c] = s;
                    }
                }

                for r in 0..24 {
                    let mut fu_inc = 0.0;
                    for k in 0..6 {
                        fu_inc += b_u[k][r] * sig_th[k];
                    }
                    f_u[r] += fu_inc * det_j;

                    for c in 0..24 {
                        let mut s = 0.0;
                        for k in 0..6 {
                            s += b_u[k][r] * cb_u[k][c];
                        }
                        k_uu[r][c] += s * det_j;
                    }
                    for c in 0..9 {
                        let mut s = 0.0;
                        for k in 0..6 {
                            s += b_u[k][r] * cb_a[k][c];
                        }
                        k_ua[r][c] += s * det_j;
                    }
                }

                for r in 0..9 {
                    let mut fa_inc = 0.0;
                    for k in 0..6 {
                        fa_inc += b_a[k][r] * sig_th[k];
                    }
                    f_a[r] += fa_inc * det_j;

                    for c in 0..9 {
                        let mut s = 0.0;
                        for k in 0..6 {
                            s += b_a[k][r] * cb_a[k][c];
                        }
                        k_aa[r][c] += s * det_j;
                    }
                }
            }
        }
    }

    // Solve K_aa * [K_aa^{-1} K_au | K_aa^{-1} f_a] = [K_ua^T | f_a]
    let mut rhs_aa = [[0.0_f64; 25]; 9];
    for r in 0..9 {
        for c in 0..24 {
            rhs_aa[r][c] = k_ua[c][r];
        }
        rhs_aa[r][24] = f_a[r];
    }
    let sol_aa = solve_9x9_multi(&k_aa, &rhs_aa, 25)?;

    let mut kaa_inv_kau = [[0.0_f64; 24]; 9];
    let mut kaa_inv_fa = [0.0_f64; 9];
    for r in 0..9 {
        for c in 0..24 {
            kaa_inv_kau[r][c] = sol_aa[r][c];
        }
        kaa_inv_fa[r] = sol_aa[r][24];
    }

    let mut k_eff = k_uu;
    let mut f_eff = f_u;
    for r in 0..24 {
        let mut f_sub = 0.0;
        for m in 0..9 {
            f_sub += k_ua[r][m] * kaa_inv_fa[m];
        }
        f_eff[r] -= f_sub;
        for c in 0..24 {
            let mut k_sub = 0.0;
            for m in 0..9 {
                k_sub += k_ua[r][m] * kaa_inv_kau[m][c];
            }
            k_eff[r][c] -= k_sub;
        }
    }

    Ok(H8Im9Element {
        k_eff,
        f_eff,
        kaa_inv_kau,
        kaa_inv_fa,
    })
}

/// 3D graded hexahedral thermo-elastic structural FEM solver (`H8-IM9`).
#[derive(Debug, Clone)]
pub struct ThermoMechFem3D {
    pub xs: Vec<f64>,
    pub ys: Vec<f64>,
    pub zs: Vec<f64>,
    pub elem_materials: Vec<ThermoElasticMaterial>,
    /// Fixed displacement boundary conditions `(node_id, axis) -> prescribed_disp_m`.
    pub fixed_dofs: BTreeMap<(usize, DispAxis), f64>,
}

impl ThermoMechFem3D {
    pub fn uniform_box(
        nx: usize,
        ny: usize,
        nz: usize,
        lx: f64,
        ly: f64,
        lz: f64,
        material: ThermoElasticMaterial,
    ) -> Result<Self, String> {
        if nx == 0 || ny == 0 || nz == 0 {
            return Err("hex mesh requires nx, ny, nz >= 1".into());
        }
        if lx <= 0.0 || ly <= 0.0 || lz <= 0.0 {
            return Err("box dimensions lx, ly, lz must be > 0".into());
        }
        let xs: Vec<f64> = (0..=nx).map(|i| lx * (i as f64) / (nx as f64)).collect();
        let ys: Vec<f64> = (0..=ny).map(|j| ly * (j as f64) / (ny as f64)).collect();
        let zs: Vec<f64> = (0..=nz).map(|k| lz * (k as f64) / (nz as f64)).collect();
        Self::from_axes(xs, ys, zs, material)
    }

    pub fn from_axes(
        xs: Vec<f64>,
        ys: Vec<f64>,
        zs: Vec<f64>,
        default_material: ThermoElasticMaterial,
    ) -> Result<Self, String> {
        default_material.validate()?;
        for (name, ax) in [("xs", &xs), ("ys", &ys), ("zs", &zs)] {
            if ax.len() < 2 {
                return Err(format!("axis {name} must have at least 2 coordinates"));
            }
            for win in ax.windows(2) {
                if !win[0].is_finite() || !win[1].is_finite() || win[1] <= win[0] {
                    return Err(format!(
                        "axis {name} must be finite and strictly increasing"
                    ));
                }
            }
        }
        let n_elems = (xs.len() - 1) * (ys.len() - 1) * (zs.len() - 1);
        Ok(Self {
            xs,
            ys,
            zs,
            elem_materials: vec![default_material; n_elems],
            fixed_dofs: BTreeMap::new(),
        })
    }

    #[inline]
    pub fn nx(&self) -> usize {
        self.xs.len() - 1
    }
    #[inline]
    pub fn ny(&self) -> usize {
        self.ys.len() - 1
    }
    #[inline]
    pub fn nz(&self) -> usize {
        self.zs.len() - 1
    }
    #[inline]
    pub fn n_nodes(&self) -> usize {
        self.xs.len() * self.ys.len() * self.zs.len()
    }
    #[inline]
    pub fn node_id(&self, i: usize, j: usize, k: usize) -> usize {
        (i * self.ys.len() + j) * self.zs.len() + k
    }
    #[inline]
    pub fn elem_id(&self, ix: usize, iy: usize, iz: usize) -> usize {
        (ix * self.ny() + iy) * self.nz() + iz
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set_region_material(
        &mut self,
        ix0: usize,
        ix1: usize,
        iy0: usize,
        iy1: usize,
        iz0: usize,
        iz1: usize,
        mat: ThermoElasticMaterial,
    ) -> Result<(), String> {
        mat.validate()?;
        for ix in ix0..ix1.min(self.nx()) {
            for iy in iy0..iy1.min(self.ny()) {
                for iz in iz0..iz1.min(self.nz()) {
                    let eid = self.elem_id(ix, iy, iz);
                    self.elem_materials[eid] = mat;
                }
            }
        }
        Ok(())
    }

    pub fn fix_node_dof(&mut self, i: usize, j: usize, k: usize, axis: DispAxis, value_m: f64) {
        let nid = self.node_id(i, j, k);
        self.fixed_dofs.insert((nid, axis), value_m);
    }

    /// Apply minimal 6-DOF isostatic kinematic constraints (3-2-1 rule) at the bottom corner
    /// so the structure expands and warps freely under thermal loads with zero artificial clamping stress.
    pub fn apply_isostatic_321_support(&mut self) {
        let (nx, ny) = (self.nx(), self.ny());
        // Node (0,0,0): ux = uy = uz = 0
        self.fix_node_dof(0, 0, 0, DispAxis::X, 0.0);
        self.fix_node_dof(0, 0, 0, DispAxis::Y, 0.0);
        self.fix_node_dof(0, 0, 0, DispAxis::Z, 0.0);
        // Node (nx,0,0): uy = uz = 0 (blocks yaw around z & pitch around y)
        self.fix_node_dof(nx, 0, 0, DispAxis::Y, 0.0);
        self.fix_node_dof(nx, 0, 0, DispAxis::Z, 0.0);
        // Node (0,ny,0): uz = 0 (blocks roll around x)
        self.fix_node_dof(0, ny, 0, DispAxis::Z, 0.0);
    }

    /// Solve 3D thermo-elastic equilibrium for nodal temperature field `temps_k` relative to `t_ref_k`.
    #[allow(clippy::needless_range_loop)]
    pub fn solve_thermal_stress(
        &self,
        temps_k: &[f64],
        t_ref_k: f64,
    ) -> Result<ThermoMechResult, String> {
        let n_nodes = self.n_nodes();
        if temps_k.len() != n_nodes {
            return Err(format!(
                "temps_k length {} does not match mesh n_nodes {n_nodes}",
                temps_k.len()
            ));
        }
        if !t_ref_k.is_finite() || t_ref_k <= 0.0 {
            return Err("t_ref_k must be finite and > 0 K".into());
        }
        if temps_k.iter().any(|t| !t.is_finite()) {
            return Err("temps_k contains non-finite value".into());
        }

        let n_dof = 3 * n_nodes;
        let mut dirichlet = vec![None; n_dof];
        for (&(nid, ax), &val) in &self.fixed_dofs {
            let dof = 3 * nid + (ax as usize);
            if dof < n_dof {
                dirichlet[dof] = Some(val);
            }
        }

        let bw = 3 * (self.ys.len() * self.zs.len() + self.zs.len() + 1) + 2;
        let mut k_lu = PivotedBandedLu::new(n_dof, bw);
        let mut f_global = vec![0.0_f64; n_dof];

        let (nx, ny, nz) = (self.nx(), self.ny(), self.nz());
        let mut elems_cached = Vec::with_capacity(nx * ny * nz);

        for ix in 0..nx {
            let dx = self.xs[ix + 1] - self.xs[ix];
            for iy in 0..ny {
                let dy = self.ys[iy + 1] - self.ys[iy];
                for iz in 0..nz {
                    let dz = self.zs[iz + 1] - self.zs[iz];
                    let eid = self.elem_id(ix, iy, iz);
                    let mat = self.elem_materials[eid];
                    let enodes = [
                        self.node_id(ix, iy, iz),
                        self.node_id(ix + 1, iy, iz),
                        self.node_id(ix + 1, iy + 1, iz),
                        self.node_id(ix, iy + 1, iz),
                        self.node_id(ix, iy, iz + 1),
                        self.node_id(ix + 1, iy, iz + 1),
                        self.node_id(ix + 1, iy + 1, iz + 1),
                        self.node_id(ix, iy + 1, iz + 1),
                    ];
                    let mut dt_e = [0.0_f64; 8];
                    for a in 0..8 {
                        dt_e[a] = temps_k[enodes[a]] - t_ref_k;
                    }

                    let elem = build_h8_im9_element(dx, dy, dz, mat, dt_e)?;
                    let mut edofs = [0usize; 24];
                    for a in 0..8 {
                        edofs[3 * a] = 3 * enodes[a];
                        edofs[3 * a + 1] = 3 * enodes[a] + 1;
                        edofs[3 * a + 2] = 3 * enodes[a] + 2;
                    }

                    for r in 0..24 {
                        let gr = edofs[r];
                        f_global[gr] += elem.f_eff[r];
                    }

                    // Assemble free rows into banded LU with Dirichlet column elimination
                    for r in 0..24 {
                        let gr = edofs[r];
                        if dirichlet[gr].is_some() {
                            continue;
                        }
                        for c in 0..24 {
                            let gc = edofs[c];
                            let val = elem.k_eff[r][c];
                            if let Some(u_fix) = dirichlet[gc] {
                                f_global[gr] -= val * u_fix;
                            } else {
                                k_lu.add(gr, gc, val);
                            }
                        }
                    }

                    elems_cached.push((elem, enodes, dt_e, [dx, dy, dz], mat));
                }
            }
        }

        let thermal_load_norm_n = f_global.iter().map(|v| v * v).sum::<f64>().sqrt();

        let mut rhs = f_global.clone();
        for (dof, d_opt) in dirichlet.iter().enumerate() {
            if let Some(u_fix) = *d_opt {
                k_lu.add(dof, dof, 1.0);
                rhs[dof] = u_fix;
            }
        }

        k_lu.factorize()?;
        let u = k_lu.solve(&rhs);

        // Compute exact consistent nodal reactions R = sum_e (K_eff * u_e - f_eff)
        let mut reactions = vec![0.0_f64; n_dof];
        let mut element_stresses = Vec::with_capacity(elems_cached.len());
        let mut max_vm = 0.0_f64;

        for (elem, enodes, dt_e, [dx, dy, dz], mat) in &elems_cached {
            let mut u_e = [0.0_f64; 24];
            let mut edofs = [0usize; 24];
            for a in 0..8 {
                let base = 3 * enodes[a];
                edofs[3 * a] = base;
                edofs[3 * a + 1] = base + 1;
                edofs[3 * a + 2] = base + 2;
                u_e[3 * a] = u[base];
                u_e[3 * a + 1] = u[base + 1];
                u_e[3 * a + 2] = u[base + 2];
            }

            for r in 0..24 {
                let mut ku = 0.0;
                for c in 0..24 {
                    ku += elem.k_eff[r][c] * u_e[c];
                }
                reactions[edofs[r]] += ku - elem.f_eff[r];
            }

            // Centroid stress recovery at (xi, eta, zeta) = (0, 0, 0) (B_a = 0 at centroid,
            // and evaluate average across 2x2x2 Gauss points including exact bubble mode a_e!)
            let mut a_e = [0.0_f64; 9];
            for m in 0..9 {
                let mut sub = 0.0;
                for c in 0..24 {
                    sub += elem.kaa_inv_kau[m][c] * u_e[c];
                }
                a_e[m] = elem.kaa_inv_fa[m] - sub;
            }

            let c_mat = mat.elasticity_voigt();
            let inv_j = [2.0 / *dx, 2.0 / *dy, 2.0 / *dz];
            let gp = [-1.0 / 3.0_f64.sqrt(), 1.0 / 3.0_f64.sqrt()];
            let mut s_avg = [0.0_f64; 6];
            for &xi in &gp {
                for &eta in &gp {
                    for &zeta in &gp {
                        let mut eps = [0.0_f64; 6];
                        let mut dt_gp = 0.0_f64;
                        for a in 0..8 {
                            let [sx, sy, sz] = HEX_CORNERS[a];
                            let ax = 1.0 + sx * xi;
                            let ay = 1.0 + sy * eta;
                            let az = 1.0 + sz * zeta;
                            dt_gp += 0.125 * ax * ay * az * dt_e[a];

                            let dnx = 0.125 * sx * ay * az * inv_j[0];
                            let dny = 0.125 * ax * sy * az * inv_j[1];
                            let dnz = 0.125 * ax * ay * sz * inv_j[2];
                            let ux = u_e[3 * a];
                            let uy = u_e[3 * a + 1];
                            let uz = u_e[3 * a + 2];
                            eps[0] += dnx * ux;
                            eps[1] += dny * uy;
                            eps[2] += dnz * uz;
                            eps[3] += dny * ux + dnx * uy;
                            eps[4] += dnz * uy + dny * uz;
                            eps[5] += dnz * ux + dnx * uz;
                        }
                        // Add incompatible bubble strain B_a * a_e
                        let dm = [
                            -2.0 * xi * inv_j[0],
                            -2.0 * eta * inv_j[1],
                            -2.0 * zeta * inv_j[2],
                        ];
                        eps[0] += dm[0] * a_e[0];
                        eps[3] += dm[0] * a_e[1] + dm[1] * a_e[3];
                        eps[5] += dm[0] * a_e[2] + dm[2] * a_e[6];
                        eps[1] += dm[1] * a_e[4];
                        eps[4] += dm[1] * a_e[5] + dm[2] * a_e[7];
                        eps[2] += dm[2] * a_e[8];

                        let e_th = mat.cte_per_k * dt_gp;
                        eps[0] -= e_th;
                        eps[1] -= e_th;
                        eps[2] -= e_th;

                        for i in 0..6 {
                            let mut si = 0.0;
                            for k in 0..6 {
                                si += c_mat[i][k] * eps[k];
                            }
                            s_avg[i] += 0.125 * si;
                        }
                    }
                }
            }
            let st = ElementStress::from_voigt(s_avg);
            max_vm = max_vm.max(st.von_mises_pa);
            element_stresses.push(st);
        }

        // Audit global rigid-body force and moment equilibrium across all nodes
        let mut r_sum = [0.0_f64; 3];
        let mut m_sum = [0.0_f64; 3];
        let mut z_min = f64::INFINITY;
        let mut z_max = f64::NEG_INFINITY;

        for i in 0..self.xs.len() {
            let x = self.xs[i];
            for j in 0..self.ys.len() {
                let y = self.ys[j];
                for k in 0..self.zs.len() {
                    let z = self.zs[k];
                    let nid = self.node_id(i, j, k);
                    let uz = u[3 * nid + 2];
                    z_min = z_min.min(uz);
                    z_max = z_max.max(uz);

                    let rx = reactions[3 * nid];
                    let ry = reactions[3 * nid + 1];
                    let rz = reactions[3 * nid + 2];
                    r_sum[0] += rx;
                    r_sum[1] += ry;
                    r_sum[2] += rz;
                    m_sum[0] += y * rz - z * ry;
                    m_sum[1] += z * rx - x * rz;
                    m_sum[2] += x * ry - y * rx;
                }
            }
        }

        Ok(ThermoMechResult {
            displacements_m: u,
            element_stresses,
            max_von_mises_pa: max_vm,
            warpage_delta_z_m: (z_max - z_min).max(0.0),
            reaction_force_sum_n: r_sum,
            reaction_moment_sum_nm: m_sum,
            thermal_load_norm_n,
        })
    }
}

/// Exact Timoshenko (1925) curvature `1/R` `(1/m)` of a heated bi-material strip
/// (layer 1 bottom: `e1, h1, alpha1`; layer 2 top: `e2, h2, alpha2`) under uniform `delta_t_k`.
/// Positive curvature corresponds to downward bowing (`u_z(x) = -x^2 / (2R)`) when `alpha2 > alpha1` and `delta_t_k > 0`.
pub fn timoshenko_bimaterial_curvature(
    e1_pa: f64,
    h1_m: f64,
    alpha1_per_k: f64,
    e2_pa: f64,
    h2_m: f64,
    alpha2_per_k: f64,
    delta_t_k: f64,
) -> Result<f64, String> {
    if e1_pa <= 0.0 || e2_pa <= 0.0 || h1_m <= 0.0 || h2_m <= 0.0 {
        return Err("Timoshenko moduli and layer thicknesses must be > 0".into());
    }
    let h = h1_m + h2_m;
    let m = h1_m / h2_m;
    let n = e1_pa / e2_pa;
    let num = 6.0 * (alpha2_per_k - alpha1_per_k) * delta_t_k * (1.0 + m).powi(2);
    let den = h * (3.0 * (1.0 + m).powi(2) + (1.0 + m * n) * (m * m + 1.0 / (m * n)));
    Ok(num / den)
}

/// Coffin-Manson low-cycle fatigue life `N_f` (cycles to failure):
/// `N_f = 0.5 * (delta_gamma_p / (2 * eps_f_prime))^(1 / c_exp)` with `c_exp < 0`.
pub fn coffin_manson_fatigue_cycles(
    delta_gamma_p: f64,
    eps_f_prime: f64,
    c_exp: f64,
) -> Result<f64, String> {
    if !delta_gamma_p.is_finite() || delta_gamma_p <= 0.0 {
        return Err("plastic shear strain range delta_gamma_p must be > 0".into());
    }
    if !eps_f_prime.is_finite() || eps_f_prime <= 0.0 {
        return Err("fatigue ductility coefficient eps_f_prime must be > 0".into());
    }
    if !c_exp.is_finite() || c_exp >= 0.0 {
        return Err("fatigue ductility exponent c_exp must be strictly negative".into());
    }
    Ok(0.5 * (delta_gamma_p / (2.0 * eps_f_prime)).powf(1.0 / c_exp))
}

/// Engelmaier solder-joint thermal-cycling fatigue inputs (IPC-D-279 / SnPb & SAC305 BGA/QFN).
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngelmaierInputs {
    /// Distance to Neutral Point `L_DNP` (m) from package center to corner solder joint.
    pub dnp_m: f64,
    /// Solder joint standoff height `h_s` (m).
    pub solder_height_m: f64,
    /// CTE mismatch `|alpha_pcb - alpha_pkg|` `(1/K)`.
    pub delta_cte_per_k: f64,
    /// Thermal cycle swing `Delta T` (K).
    pub delta_t_k: f64,
    /// Mean cyclic solder joint temperature `T_s_mean` (°C).
    pub mean_temp_c: f64,
    /// Thermal cycling frequency `f` (cycles per day, `> 0`).
    pub cycles_per_day: f64,
    /// Empirical non-ideal assembly factor `F` (typically `1.0` for leadless/BGA, `0.7..1.5`).
    pub empirical_factor_f: f64,
    /// Fatigue ductility coefficient `eps_f'` (SnPb eutectic `0.325`; SAC305 `~0.325..0.48`).
    pub eps_f_prime: f64,
}

/// Engelmaier solder-joint thermal-cycling fatigue output.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngelmaierReport {
    pub cyclic_shear_strain: f64,
    pub fatigue_exponent_c: f64,
    pub cycles_to_failure_nf: f64,
}

/// Compute solder-joint thermal-cycling fatigue life via Engelmaier's model.
pub fn engelmaier_solder_fatigue_cycles(
    inp: &EngelmaierInputs,
) -> Result<EngelmaierReport, String> {
    if inp.dnp_m <= 0.0 || inp.solder_height_m <= 0.0 {
        return Err("dnp_m and solder_height_m must be > 0".into());
    }
    if inp.delta_cte_per_k <= 0.0 || inp.delta_t_k <= 0.0 {
        return Err("delta_cte_per_k and delta_t_k must be > 0".into());
    }
    if inp.cycles_per_day <= 0.0 || inp.empirical_factor_f <= 0.0 || inp.eps_f_prime <= 0.0 {
        return Err("cycles_per_day, empirical_factor_f, and eps_f_prime must be > 0".into());
    }
    let delta_gamma = inp.empirical_factor_f
        * (inp.dnp_m / inp.solder_height_m)
        * inp.delta_cte_per_k
        * inp.delta_t_k;
    let c_exp = -0.442 - 6.0e-4 * inp.mean_temp_c + 1.74e-2 * (1.0 + inp.cycles_per_day).ln();
    let nf = coffin_manson_fatigue_cycles(delta_gamma, inp.eps_f_prime, c_exp)?;
    Ok(EngelmaierReport {
        cyclic_shear_strain: delta_gamma,
        fatigue_exponent_c: c_exp,
        cycles_to_failure_nf: nf,
    })
}
