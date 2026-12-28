//! TODO V3-030 — 3D Anisotropic Nonlinear Steady-State & Transient Heat Transfer FEM.
//!
//! Solves on a 3D graded hexahedral (H8) mesh:
//!   `rho * c_p * dT/dt = div(K(T) * grad(T)) + q_Joule(x, T)`
//! with nonlinear convective + Stefan-Boltzmann radiative boundary conditions:
//!   `-n . K(T) * grad(T) = h_conv * (T - T_inf) + emissivity * sigma_SB * (T^4 - T_inf^4)`
//!
//! Enforces strict steady-state conservation: total boundary heat outflow (convection +
//! radiation + consistent Dirichlet nodal reactions - prescribed inward heat flux) equals
//! integrated internal volumetric Joule heat generation to `< 1e-6` relative error.

use crate::pde::STEFAN_BOLTZMANN_W_M2_K4;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 3D orthotropic temperature-dependent thermal material model.
///
/// Diagonal conductivity components follow:
/// `k_i(T) = k_i_0 * (T / t_ref_k)^(-power_exp) * (1 + alpha_k_per_k * (T - t_ref_k))`
/// clamped above `1e-6 W/(m*K)` for thermodynamic positivity.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThermalMaterial3D {
    pub kx_0: f64,
    pub ky_0: f64,
    pub kz_0: f64,
    pub t_ref_k: f64,
    /// Linear temperature coefficient of thermal conductivity `(1/K)`.
    pub alpha_k_per_k: f64,
    /// Power-law phonon-scattering exponent (e.g., `~1.3` for Si; `0.0` for pure linear model).
    pub power_exp: f64,
    /// Volumetric heat capacity `rho * c_p` `(J / (m^3 * K))`.
    pub rho_cp: f64,
}

impl ThermalMaterial3D {
    pub fn isotropic_linear(k0: f64, alpha_k_per_k: f64, t_ref_k: f64, rho_cp: f64) -> Self {
        Self {
            kx_0: k0,
            ky_0: k0,
            kz_0: k0,
            t_ref_k,
            alpha_k_per_k,
            power_exp: 0.0,
            rho_cp,
        }
    }

    pub fn anisotropic_constant(kx: f64, ky: f64, kz: f64, rho_cp: f64) -> Self {
        Self {
            kx_0: kx,
            ky_0: ky,
            kz_0: kz,
            t_ref_k: 300.0,
            alpha_k_per_k: 0.0,
            power_exp: 0.0,
            rho_cp,
        }
    }

    /// Evaluate `(k_vec, dk_dT_vec)` at temperature `temp_k` (K).
    #[inline]
    pub fn conductivity_and_deriv(&self, temp_k: f64) -> ([f64; 3], [f64; 3]) {
        let t = temp_k.max(1.0);
        let tr = self.t_ref_k.max(1.0);
        let ratio = t / tr;
        let pow_fac = if self.power_exp == 0.0 {
            1.0
        } else {
            ratio.powf(-self.power_exp)
        };
        let dpow_dt = if self.power_exp == 0.0 {
            0.0
        } else {
            -self.power_exp * pow_fac / t
        };
        let lin_fac = 1.0 + self.alpha_k_per_k * (t - tr);
        let dlin_dt = self.alpha_k_per_k;

        let scale = (pow_fac * lin_fac).max(1e-6);
        let dscale_dt = if pow_fac * lin_fac > 1e-6 {
            dpow_dt * lin_fac + pow_fac * dlin_dt
        } else {
            0.0
        };
        let k = [self.kx_0 * scale, self.ky_0 * scale, self.kz_0 * scale];
        let dk = [
            self.kx_0 * dscale_dt,
            self.ky_0 * dscale_dt,
            self.kz_0 * dscale_dt,
        ];
        (k, dk)
    }

    pub fn validate(&self) -> Result<(), String> {
        if !self.kx_0.is_finite()
            || self.kx_0 <= 0.0
            || !self.ky_0.is_finite()
            || self.ky_0 <= 0.0
            || !self.kz_0.is_finite()
            || self.kz_0 <= 0.0
        {
            return Err("thermal conductivities kx_0, ky_0, kz_0 must be finite and > 0".into());
        }
        if !self.rho_cp.is_finite() || self.rho_cp <= 0.0 {
            return Err("volumetric heat capacity rho_cp must be finite and > 0".into());
        }
        if !self.t_ref_k.is_finite() || self.t_ref_k <= 0.0 {
            return Err("reference temperature t_ref_k must be > 0 K".into());
        }
        Ok(())
    }
}

/// Volumetric Joule heat generation inside one hexahedral element:
/// `q(T) = q0_w_per_m3 * (1 + tcr_per_k * (T - t_ref_k))`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumetricJouleHeat {
    pub q0_w_per_m3: f64,
    pub tcr_per_k: f64,
    pub t_ref_k: f64,
}

impl Default for VolumetricJouleHeat {
    fn default() -> Self {
        Self {
            q0_w_per_m3: 0.0,
            tcr_per_k: 0.0,
            t_ref_k: 300.0,
        }
    }
}

impl VolumetricJouleHeat {
    #[inline]
    pub fn eval_and_deriv(&self, temp_k: f64) -> (f64, f64) {
        let fac = (1.0 + self.tcr_per_k * (temp_k - self.t_ref_k)).max(0.0);
        let dfac = if fac > 0.0 { self.tcr_per_k } else { 0.0 };
        (self.q0_w_per_m3 * fac, self.q0_w_per_m3 * dfac)
    }
}

/// Outer domain face selector on a 3D structured hexahedral mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BoxFace {
    XMin,
    XMax,
    YMin,
    YMax,
    ZMin,
    ZMax,
}

/// Thermal boundary condition applied to an outer face of the 3D domain.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum ThermalFaceBc {
    /// Zero normal heat flux (`-n . K grad T = 0`).
    Insulated,
    /// Fixed uniform temperature `T = temp_k` (K).
    Dirichlet { temp_k: f64 },
    /// Nonlinear combined convective + Stefan-Boltzmann radiative boundary:
    /// `-n . K grad T = h_conv * (T - t_inf_k) + emissivity * sigma_SB * (T^4 - t_inf_k^4)`.
    ConvectiveRadiative {
        h_conv_w_m2_k: f64,
        emissivity: f64,
        t_inf_k: f64,
    },
    /// Prescribed inward surface heat flux `q_in` `(W/m^2)`.
    HeatFlux { q_in_w_per_m2: f64 },
}

/// Result of a 3D thermal FEM solve, including exact energy conservation telemetry.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThermalFemResult {
    pub temps_k: Vec<f64>,
    pub newton_iterations: usize,
    pub max_residual_w: f64,
    pub total_joule_heat_w: f64,
    pub total_boundary_outflow_w: f64,
    pub dirichlet_reaction_outflow_w: f64,
    pub convective_radiative_outflow_w: f64,
    pub prescribed_flux_inflow_w: f64,
    pub energy_balance_rel_error: f64,
}

/// 3D graded hexahedral (H8) finite-element thermal model.
#[derive(Debug, Clone)]
pub struct ThermalFem3D {
    pub xs: Vec<f64>,
    pub ys: Vec<f64>,
    pub zs: Vec<f64>,
    pub elem_materials: Vec<ThermalMaterial3D>,
    pub elem_joule: Vec<VolumetricJouleHeat>,
    pub face_bcs: [ThermalFaceBc; 6],
    /// Optional per-node Dirichlet overrides `node_idx -> temp_k` (takes precedence over face BCs).
    pub node_dirichlet: BTreeMap<usize, f64>,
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

const QUAD_CORNERS: [[f64; 2]; 4] = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];

fn face_index(face: BoxFace) -> usize {
    match face {
        BoxFace::XMin => 0,
        BoxFace::XMax => 1,
        BoxFace::YMin => 2,
        BoxFace::YMax => 3,
        BoxFace::ZMin => 4,
        BoxFace::ZMax => 5,
    }
}

/// Banded LU solver with partial pivoting (handles nonsymmetric Newton Jacobians in O(n * bw^2)).
struct PivotedBandedLu {
    n: usize,
    bw: usize,
    /// Storage size `n * (3 * bw + 1)`; entry `(i, j)` for `j - bw <= i <= j + bw` lives at
    /// `col = j, row = 2*bw + i - j` (column-major bands for fast pivoting along columns).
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
            if !max_abs.is_finite() || max_abs < 1e-24 {
                return Err(format!("singular banded Jacobian at column {k}"));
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

        // Forward elimination with row interchanges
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

        // Back substitution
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

impl ThermalFem3D {
    /// Construct a uniform 3D hexahedral thermal FEM model on `[0, lx] x [0, ly] x [0, lz]`.
    pub fn uniform_box(
        nx: usize,
        ny: usize,
        nz: usize,
        lx: f64,
        ly: f64,
        lz: f64,
        material: ThermalMaterial3D,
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

    /// Construct a graded 3D hexahedral thermal FEM model from strictly increasing axis coordinates.
    pub fn from_axes(
        xs: Vec<f64>,
        ys: Vec<f64>,
        zs: Vec<f64>,
        default_material: ThermalMaterial3D,
    ) -> Result<Self, String> {
        default_material.validate()?;
        for (name, ax) in [("xs", &xs), ("ys", &ys), ("zs", &zs)] {
            if ax.len() < 2 {
                return Err(format!("axis {name} must have at least 2 coordinates"));
            }
            for win in ax.windows(2) {
                if !win[0].is_finite() || !win[1].is_finite() || win[1] <= win[0] {
                    return Err(format!(
                        "axis {name} coordinates must be finite and strictly increasing"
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
            elem_joule: vec![VolumetricJouleHeat::default(); n_elems],
            face_bcs: [ThermalFaceBc::Insulated; 6],
            node_dirichlet: BTreeMap::new(),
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

    pub fn set_face_bc(&mut self, face: BoxFace, bc: ThermalFaceBc) -> Result<(), String> {
        match bc {
            ThermalFaceBc::Dirichlet { temp_k } => {
                if !temp_k.is_finite() || temp_k <= 0.0 {
                    return Err("Dirichlet temperature must be finite and > 0 K".into());
                }
            }
            ThermalFaceBc::ConvectiveRadiative {
                h_conv_w_m2_k,
                emissivity,
                t_inf_k,
            } => {
                if !h_conv_w_m2_k.is_finite() || h_conv_w_m2_k < 0.0 {
                    return Err("convection coefficient h_conv must be >= 0".into());
                }
                if !emissivity.is_finite() || !(0.0..=1.0).contains(&emissivity) {
                    return Err("surface emissivity must be in [0, 1]".into());
                }
                if !t_inf_k.is_finite() || t_inf_k <= 0.0 {
                    return Err("ambient temperature t_inf_k must be > 0 K".into());
                }
            }
            ThermalFaceBc::HeatFlux { q_in_w_per_m2 } => {
                if !q_in_w_per_m2.is_finite() {
                    return Err("heat flux must be finite".into());
                }
            }
            ThermalFaceBc::Insulated => {}
        }
        self.face_bcs[face_index(face)] = bc;
        Ok(())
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
        mat: ThermalMaterial3D,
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

    #[allow(clippy::too_many_arguments)]
    pub fn set_region_joule_heat(
        &mut self,
        ix0: usize,
        ix1: usize,
        iy0: usize,
        iy1: usize,
        iz0: usize,
        iz1: usize,
        joule: VolumetricJouleHeat,
    ) {
        for ix in ix0..ix1.min(self.nx()) {
            for iy in iy0..iy1.min(self.ny()) {
                for iz in iz0..iz1.min(self.nz()) {
                    let eid = self.elem_id(ix, iy, iz);
                    self.elem_joule[eid] = joule;
                }
            }
        }
    }

    fn collect_dirichlet_map(&self) -> Vec<Option<f64>> {
        let mut dir = vec![None; self.n_nodes()];
        let (nx, ny, nz) = (self.nx(), self.ny(), self.nz());
        for (f_idx, &bc) in self.face_bcs.iter().enumerate() {
            let ThermalFaceBc::Dirichlet { temp_k } = bc else {
                continue;
            };
            match f_idx {
                0 => {
                    for j in 0..=ny {
                        for k in 0..=nz {
                            dir[self.node_id(0, j, k)] = Some(temp_k);
                        }
                    }
                }
                1 => {
                    for j in 0..=ny {
                        for k in 0..=nz {
                            dir[self.node_id(nx, j, k)] = Some(temp_k);
                        }
                    }
                }
                2 => {
                    for i in 0..=nx {
                        for k in 0..=nz {
                            dir[self.node_id(i, 0, k)] = Some(temp_k);
                        }
                    }
                }
                3 => {
                    for i in 0..=nx {
                        for k in 0..=nz {
                            dir[self.node_id(i, ny, k)] = Some(temp_k);
                        }
                    }
                }
                4 => {
                    for i in 0..=nx {
                        for j in 0..=ny {
                            dir[self.node_id(i, j, 0)] = Some(temp_k);
                        }
                    }
                }
                _ => {
                    for i in 0..=nx {
                        for j in 0..=ny {
                            dir[self.node_id(i, j, nz)] = Some(temp_k);
                        }
                    }
                }
            }
        }
        for (&nid, &tk) in &self.node_dirichlet {
            if nid < dir.len() {
                dir[nid] = Some(tk);
            }
        }
        dir
    }

    /// Collect all boundary quad faces `(node_ids[4], area_m2, bc)` for non-Dirichlet active fluxes.
    fn collect_flux_quads(&self) -> Vec<([usize; 4], f64, ThermalFaceBc)> {
        let mut quads = Vec::new();
        let (nx, ny, nz) = (self.nx(), self.ny(), self.nz());
        for (f_idx, &bc) in self.face_bcs.iter().enumerate() {
            if matches!(
                bc,
                ThermalFaceBc::Insulated | ThermalFaceBc::Dirichlet { .. }
            ) {
                continue;
            }
            match f_idx {
                0 | 1 => {
                    let i = if f_idx == 0 { 0 } else { nx };
                    for j in 0..ny {
                        let dy = self.ys[j + 1] - self.ys[j];
                        for k in 0..nz {
                            let dz = self.zs[k + 1] - self.zs[k];
                            let n = [
                                self.node_id(i, j, k),
                                self.node_id(i, j + 1, k),
                                self.node_id(i, j + 1, k + 1),
                                self.node_id(i, j, k + 1),
                            ];
                            quads.push((n, dy * dz, bc));
                        }
                    }
                }
                2 | 3 => {
                    let j = if f_idx == 2 { 0 } else { ny };
                    for i in 0..nx {
                        let dx = self.xs[i + 1] - self.xs[i];
                        for k in 0..nz {
                            let dz = self.zs[k + 1] - self.zs[k];
                            let n = [
                                self.node_id(i, j, k),
                                self.node_id(i + 1, j, k),
                                self.node_id(i + 1, j, k + 1),
                                self.node_id(i, j, k + 1),
                            ];
                            quads.push((n, dx * dz, bc));
                        }
                    }
                }
                _ => {
                    let k = if f_idx == 4 { 0 } else { nz };
                    for i in 0..nx {
                        let dx = self.xs[i + 1] - self.xs[i];
                        for j in 0..ny {
                            let dy = self.ys[j + 1] - self.ys[j];
                            let n = [
                                self.node_id(i, j, k),
                                self.node_id(i + 1, j, k),
                                self.node_id(i + 1, j + 1, k),
                                self.node_id(i, j + 1, k),
                            ];
                            quads.push((n, dx * dy, bc));
                        }
                    }
                }
            }
        }
        quads
    }

    /// Assemble global nonlinear residual `R(T)` and exact tangent Jacobian `J = dR/dT`
    /// for either steady-state (`dt_opt = None`) or Backward-Euler transient (`dt_opt = Some((dt, T_prev))`).
    /// Also returns `(total_joule_w, conv_rad_outflow_w, prescribed_flux_inflow_w)`.
    #[allow(clippy::needless_range_loop)]
    fn assemble_system(
        &self,
        temps: &[f64],
        dt_prev: Option<(f64, &[f64])>,
        dirichlet: &[Option<f64>],
        flux_quads: &[([usize; 4], f64, ThermalFaceBc)],
    ) -> (Vec<f64>, PivotedBandedLu, f64, f64, f64) {
        let n_nodes = self.n_nodes();
        let bw = self.ys.len() * self.zs.len() + self.zs.len() + 1;
        let mut res = vec![0.0_f64; n_nodes];
        let mut jac = PivotedBandedLu::new(n_nodes, bw);

        let gp = [-1.0 / 3.0_f64.sqrt(), 1.0 / 3.0_f64.sqrt()];
        let mut total_joule_w = 0.0_f64;

        let (nx, ny, nz) = (self.nx(), self.ny(), self.nz());
        for ix in 0..nx {
            let dx = self.xs[ix + 1] - self.xs[ix];
            let inv_jx = 2.0 / dx;
            for iy in 0..ny {
                let dy = self.ys[iy + 1] - self.ys[iy];
                let inv_jy = 2.0 / dy;
                for iz in 0..nz {
                    let dz = self.zs[iz + 1] - self.zs[iz];
                    let inv_jz = 2.0 / dz;
                    let det_j = 0.125 * dx * dy * dz;

                    let eid = self.elem_id(ix, iy, iz);
                    let mat = self.elem_materials[eid];
                    let joule = self.elem_joule[eid];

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
                    let mut t_e = [0.0_f64; 8];
                    let mut t_prev_e = [0.0_f64; 8];
                    for a in 0..8 {
                        t_e[a] = temps[enodes[a]];
                        if let Some((_, tp)) = dt_prev {
                            t_prev_e[a] = tp[enodes[a]];
                        }
                    }

                    let mut r_e = [0.0_f64; 8];
                    let mut j_e = [[0.0_f64; 8]; 8];

                    for &xi in &gp {
                        for &eta in &gp {
                            for &zeta in &gp {
                                let mut n_val = [0.0_f64; 8];
                                let mut dn = [[0.0_f64; 3]; 8];
                                let mut t_gp = 0.0_f64;
                                let mut t_prev_gp = 0.0_f64;
                                let mut grad_t = [0.0_f64; 3];

                                for a in 0..8 {
                                    let [sx, sy, sz] = HEX_CORNERS[a];
                                    let ax = 1.0 + sx * xi;
                                    let ay = 1.0 + sy * eta;
                                    let az = 1.0 + sz * zeta;
                                    n_val[a] = 0.125 * ax * ay * az;
                                    dn[a][0] = 0.125 * sx * ay * az * inv_jx;
                                    dn[a][1] = 0.125 * ax * sy * az * inv_jy;
                                    dn[a][2] = 0.125 * ax * ay * sz * inv_jz;
                                    t_gp += n_val[a] * t_e[a];
                                    t_prev_gp += n_val[a] * t_prev_e[a];
                                    grad_t[0] += dn[a][0] * t_e[a];
                                    grad_t[1] += dn[a][1] * t_e[a];
                                    grad_t[2] += dn[a][2] * t_e[a];
                                }

                                let (k_vec, dk_dt) = mat.conductivity_and_deriv(t_gp);
                                let (q_val, dq_dt) = joule.eval_and_deriv(t_gp);
                                total_joule_w += q_val * det_j;

                                let transient_fac = dt_prev.map_or(0.0, |(dt, _)| mat.rho_cp / dt);
                                let transient_res = transient_fac * (t_gp - t_prev_gp);

                                for a in 0..8 {
                                    let cond_flux = dn[a][0] * k_vec[0] * grad_t[0]
                                        + dn[a][1] * k_vec[1] * grad_t[1]
                                        + dn[a][2] * k_vec[2] * grad_t[2];
                                    r_e[a] +=
                                        (cond_flux + n_val[a] * (transient_res - q_val)) * det_j;

                                    let dk_dot_grad = dn[a][0] * dk_dt[0] * grad_t[0]
                                        + dn[a][1] * dk_dt[1] * grad_t[1]
                                        + dn[a][2] * dk_dt[2] * grad_t[2];

                                    for b in 0..8 {
                                        let k_ab = dn[a][0] * k_vec[0] * dn[b][0]
                                            + dn[a][1] * k_vec[1] * dn[b][1]
                                            + dn[a][2] * k_vec[2] * dn[b][2];
                                        let nl_k = dk_dot_grad * n_val[b];
                                        let mass_src =
                                            (transient_fac - dq_dt) * n_val[a] * n_val[b];
                                        j_e[a][b] += (k_ab + nl_k + mass_src) * det_j;
                                    }
                                }
                            }
                        }
                    }

                    for a in 0..8 {
                        let na = enodes[a];
                        res[na] += r_e[a];
                        if dirichlet[na].is_none() {
                            for b in 0..8 {
                                let nb = enodes[b];
                                if dirichlet[nb].is_none() {
                                    jac.add(na, nb, j_e[a][b]);
                                }
                            }
                        }
                    }
                }
            }
        }

        // Nonlinear convective + Stefan-Boltzmann radiative & prescribed flux boundaries
        let mut conv_rad_outflow_w = 0.0_f64;
        let mut prescribed_flux_inflow_w = 0.0_f64;
        for &(qnodes, area, bc) in flux_quads {
            let det_js = 0.25 * area;
            for &xi in &gp {
                for &eta in &gp {
                    let mut n_q = [0.0_f64; 4];
                    let mut t_gp = 0.0_f64;
                    for a in 0..4 {
                        let [sx, sy] = QUAD_CORNERS[a];
                        n_q[a] = 0.25 * (1.0 + sx * xi) * (1.0 + sy * eta);
                        t_gp += n_q[a] * temps[qnodes[a]];
                    }
                    let (q_out, dq_out_dt) = match bc {
                        ThermalFaceBc::ConvectiveRadiative {
                            h_conv_w_m2_k,
                            emissivity,
                            t_inf_k,
                        } => {
                            let t = t_gp.max(1.0);
                            let t3 = t * t * t;
                            let t4 = t3 * t;
                            let tinf4 = t_inf_k.powi(4);
                            let q = h_conv_w_m2_k * (t - t_inf_k)
                                + emissivity * STEFAN_BOLTZMANN_W_M2_K4 * (t4 - tinf4);
                            let dq =
                                h_conv_w_m2_k + 4.0 * emissivity * STEFAN_BOLTZMANN_W_M2_K4 * t3;
                            conv_rad_outflow_w += q * det_js;
                            (q, dq)
                        }
                        ThermalFaceBc::HeatFlux { q_in_w_per_m2 } => {
                            prescribed_flux_inflow_w += q_in_w_per_m2 * det_js;
                            (-q_in_w_per_m2, 0.0)
                        }
                        _ => (0.0, 0.0),
                    };
                    for a in 0..4 {
                        let na = qnodes[a];
                        res[na] += n_q[a] * q_out * det_js;
                        if dirichlet[na].is_none() && dq_out_dt != 0.0 {
                            for b in 0..4 {
                                let nb = qnodes[b];
                                if dirichlet[nb].is_none() {
                                    jac.add(na, nb, dq_out_dt * n_q[a] * n_q[b] * det_js);
                                }
                            }
                        }
                    }
                }
            }
        }

        // Identity rows on Dirichlet nodes (leaving raw `res[i]` intact for exact reaction audit)
        for (i, d_opt) in dirichlet.iter().enumerate() {
            if d_opt.is_some() {
                jac.add(i, i, 1.0);
            }
        }

        (
            res,
            jac,
            total_joule_w,
            conv_rad_outflow_w,
            prescribed_flux_inflow_w,
        )
    }

    /// Solve steady-state nonlinear anisotropic 3D heat equation via damped Newton-Raphson.
    pub fn solve_steady_state(
        &self,
        initial_temp_k: f64,
        max_newton_iters: usize,
        tol_k: f64,
    ) -> Result<ThermalFemResult, String> {
        if !initial_temp_k.is_finite() || initial_temp_k <= 0.0 {
            return Err("initial_temp_k must be finite and > 0 K".into());
        }
        let dirichlet = self.collect_dirichlet_map();
        let flux_quads = self.collect_flux_quads();
        let mut temps = vec![initial_temp_k; self.n_nodes()];
        for (i, &d) in dirichlet.iter().enumerate() {
            if let Some(tk) = d {
                temps[i] = tk;
            }
        }

        let mut iters = 0usize;
        for it in 1..=max_newton_iters {
            iters = it;
            let (res, mut jac, _, _, _) =
                self.assemble_system(&temps, None, &dirichlet, &flux_quads);
            let mut rhs = vec![0.0_f64; temps.len()];
            let mut max_free_res = 0.0_f64;
            for i in 0..temps.len() {
                if dirichlet[i].is_none() {
                    rhs[i] = -res[i];
                    max_free_res = max_free_res.max(res[i].abs());
                }
            }
            if max_free_res < 1e-13 {
                break;
            }
            jac.factorize()?;
            let delta = jac.solve(&rhs);
            let max_step = delta.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
            let damp = if max_step > 200.0 {
                200.0 / max_step
            } else {
                1.0
            };
            for i in 0..temps.len() {
                if dirichlet[i].is_none() {
                    temps[i] = (temps[i] + damp * delta[i]).max(1.0);
                }
            }
            if max_step < tol_k {
                break;
            }
        }

        let (res, _, total_joule_w, conv_rad_outflow_w, prescribed_flux_inflow_w) =
            self.assemble_system(&temps, None, &dirichlet, &flux_quads);
        let mut max_free_res = 0.0_f64;
        let mut dir_react_outflow = 0.0_f64;
        for (i, &r_i) in res.iter().enumerate() {
            if dirichlet[i].is_some() {
                // Consistent FEM nodal reaction: R_i = int grad(N_i).K grad(T) dV - int N_i q dV
                // Positive R_i means heat is leaving the domain through the Dirichlet node into the sink.
                dir_react_outflow += -r_i;
            } else {
                max_free_res = max_free_res.max(r_i.abs());
            }
        }
        // Wait: check sign of consistent Dirichlet reaction!
        // In weak form: int grad(v).K grad(T) dV + int_{Gamma_CR} v q_out dA - int v q_gen dV - int_{Gamma_D} v (n.K grad T) dA = 0
        // Since outward flux at Gamma_D is q_out_D = -n.K grad T:
        //   int_{Gamma_D} v q_out_D dA = -(int grad(v).K grad(T) dV + int_{Gamma_CR} v q_out dA - int v q_gen dV) = -sum_{i in D} res[i]!
        // Sum over all nodes i of res[i] = 0 (since sum_i N_i = 1, grad(sum N_i) = 0) gives:
        //   sum_{all i} res[i] = conv_rad_outflow_w - prescribed_flux_inflow_w - total_joule_w
        // Since res[i] = 0 for free nodes:
        //   sum_{i in D} res[i] = conv_rad_outflow_w - prescribed_flux_inflow_w - total_joule_w
        //   => dir_react_outflow = -sum_{i in D} res[i] => dir_react_outflow + conv_rad_outflow_w - prescribed_flux_inflow_w = total_joule_w!
        let total_outflow = dir_react_outflow + conv_rad_outflow_w - prescribed_flux_inflow_w;
        let scale = total_joule_w.abs().max(total_outflow.abs()).max(1e-18);
        let rel_err = (total_outflow - total_joule_w).abs() / scale;

        Ok(ThermalFemResult {
            temps_k: temps,
            newton_iterations: iters,
            max_residual_w: max_free_res,
            total_joule_heat_w: total_joule_w,
            total_boundary_outflow_w: total_outflow,
            dirichlet_reaction_outflow_w: dir_react_outflow,
            convective_radiative_outflow_w: conv_rad_outflow_w,
            prescribed_flux_inflow_w,
            energy_balance_rel_error: rel_err,
        })
    }

    /// Advance 3D nonlinear anisotropic transient heat equation by `n_steps` implicit Backward-Euler steps.
    pub fn solve_transient(
        &self,
        t_init: &[f64],
        dt_s: f64,
        n_steps: usize,
        max_newton_iters: usize,
        tol_k: f64,
    ) -> Result<ThermalFemResult, String> {
        if t_init.len() != self.n_nodes() {
            return Err("t_init length must match n_nodes()".into());
        }
        if !dt_s.is_finite() || dt_s <= 0.0 {
            return Err("dt_s must be finite and > 0".into());
        }
        let dirichlet = self.collect_dirichlet_map();
        let flux_quads = self.collect_flux_quads();
        let mut temps = t_init.to_vec();
        for (i, &d) in dirichlet.iter().enumerate() {
            if let Some(tk) = d {
                temps[i] = tk;
            }
        }

        let mut total_iters = 0usize;
        for _ in 0..n_steps {
            let t_prev = temps.clone();
            for _ in 0..max_newton_iters {
                total_iters += 1;
                let (res, mut jac, _, _, _) =
                    self.assemble_system(&temps, Some((dt_s, &t_prev)), &dirichlet, &flux_quads);
                let mut rhs = vec![0.0_f64; temps.len()];
                let mut max_free_res = 0.0_f64;
                for i in 0..temps.len() {
                    if dirichlet[i].is_none() {
                        rhs[i] = -res[i];
                        max_free_res = max_free_res.max(res[i].abs());
                    }
                }
                if max_free_res < 1e-13 {
                    break;
                }
                jac.factorize()?;
                let delta = jac.solve(&rhs);
                let max_step = delta.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
                let damp = if max_step > 200.0 {
                    200.0 / max_step
                } else {
                    1.0
                };
                for i in 0..temps.len() {
                    if dirichlet[i].is_none() {
                        temps[i] = (temps[i] + damp * delta[i]).max(1.0);
                    }
                }
                if max_step < tol_k {
                    break;
                }
            }
        }

        let (res, _, total_joule_w, conv_rad_outflow_w, prescribed_flux_inflow_w) =
            self.assemble_system(&temps, None, &dirichlet, &flux_quads);
        let mut max_free_res = 0.0_f64;
        let mut dir_react_outflow = 0.0_f64;
        for (i, &r_i) in res.iter().enumerate() {
            if dirichlet[i].is_some() {
                dir_react_outflow += -r_i;
            } else {
                max_free_res = max_free_res.max(r_i.abs());
            }
        }
        let total_outflow = dir_react_outflow + conv_rad_outflow_w - prescribed_flux_inflow_w;
        let scale = total_joule_w.abs().max(total_outflow.abs()).max(1e-18);
        let rel_err = (total_outflow - total_joule_w).abs() / scale;

        Ok(ThermalFemResult {
            temps_k: temps,
            newton_iterations: total_iters,
            max_residual_w: max_free_res,
            total_joule_heat_w: total_joule_w,
            total_boundary_outflow_w: total_outflow,
            dirichlet_reaction_outflow_w: dir_react_outflow,
            convective_radiative_outflow_w: conv_rad_outflow_w,
            prescribed_flux_inflow_w,
            energy_balance_rel_error: rel_err,
        })
    }
}
