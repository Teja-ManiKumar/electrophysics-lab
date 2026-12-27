//! TODO V3-026 — 3D Frequency-Domain Curl-Curl Full-Wave Maxwell Vector FEM.
//!
//! Solves the time-harmonic vector Helmholtz / curl-curl equation:
//!   `curl(mu_r^{-1} * curl(E)) - k0^2 * (eps_r - j * sigma / (omega * eps_0)) * E = -j * omega * mu_0 * J_imp`
//!
//! Discretization & Solvers:
//! - First-order (and optional second-order hierarchical) Nedelec H(curl) curl-conforming
//!   tetrahedral basis functions `N_ij = lambda_i * grad(lambda_j) - lambda_j * grad(lambda_i)`.
//! - Boundary conditions: PEC, PMC, Leontovich surface impedance `Z_s = (1+j)*sqrt(omega*mu/(2*sigma))`,
//!   anisotropic uniaxial PML absorbing layers, and modal waveguide / lumped ports.
//! - Complex sparse direct LU (RCM-ordered left-looking CSC LU with partial pivoting) and
//!   right-preconditioned Shifted-Laplacian GMRES powered by `ep_core::compute::spmv_csr_complex`.
//! - Hard physical invariants: weak discrete divergence-free property in source-free regions and
//!   exact Poynting power conservation `Re(P_in) = Re(P_out) + P_loss`.

use crate::mesh::{orient3d, TetMesh3D};
use ep_core::compute::{
    complex_axpy, complex_dot_conj, spmv_csr_complex, ComplexCsrMatrixRef, ComplexSoaMut,
    ComplexSoaSlice, ComputeConfig,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::f64::consts::PI;

/// Speed of light in vacuum `c_0` (m/s).
pub const C0: f64 = 299_792_458.0;
/// Vacuum permeability `mu_0` (H/m).
pub const MU0: f64 = 4.0e-7 * PI;
/// Vacuum permittivity `eps_0` (F/m).
pub const EPS0: f64 = 1.0 / (MU0 * C0 * C0);
/// Free-space wave impedance `eta_0 = sqrt(mu_0 / eps_0)` (Ohm).
pub const ETA0: f64 = MU0 * C0;

/// Compact complex number `re + j * im` for frequency-domain EM assembly.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct C64 {
    pub re: f64,
    pub im: f64,
}

impl C64 {
    #[inline]
    pub const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }
    #[inline]
    pub const fn zero() -> Self {
        Self { re: 0.0, im: 0.0 }
    }
    #[inline]
    pub const fn one() -> Self {
        Self { re: 1.0, im: 0.0 }
    }
    #[inline]
    pub const fn j() -> Self {
        Self { re: 0.0, im: 1.0 }
    }
    #[inline]
    pub fn conj(self) -> Self {
        Self::new(self.re, -self.im)
    }
    #[inline]
    pub fn norm_sq(self) -> f64 {
        self.re * self.re + self.im * self.im
    }
    #[inline]
    pub fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }
    #[inline]
    pub fn arg(self) -> f64 {
        self.im.atan2(self.re)
    }
    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn add(self, o: Self) -> Self {
        Self::new(self.re + o.re, self.im + o.im)
    }
    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn sub(self, o: Self) -> Self {
        Self::new(self.re - o.re, self.im - o.im)
    }
    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn mul(self, o: Self) -> Self {
        Self::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
    #[inline]
    pub fn scale(self, s: f64) -> Self {
        Self::new(self.re * s, self.im * s)
    }
    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn div(self, o: Self) -> Self {
        let d = o.re * o.re + o.im * o.im;
        Self::new(
            (self.re * o.re + self.im * o.im) / d,
            (self.im * o.re - self.re * o.im) / d,
        )
    }
    #[inline]
    pub fn sqrt(self) -> Self {
        let r = self.abs();
        let re = (0.5 * (r + self.re)).max(0.0).sqrt();
        let im_mag = (0.5 * (r - self.re)).max(0.0).sqrt();
        let im = if self.im < 0.0 { -im_mag } else { im_mag };
        Self::new(re, im)
    }
    #[inline]
    pub fn exp(self) -> Self {
        let e = self.re.exp();
        Self::new(e * self.im.cos(), e * self.im.sin())
    }
    #[inline]
    pub fn tanh(self) -> Self {
        let ep = self.exp();
        let em = Self::new(-self.re, -self.im).exp();
        ep.sub(em).div(ep.add(em))
    }
}

/// Nedelec H(curl) tetrahedral finite-element order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ElementOrder {
    /// First-order Whitney 1-forms (6 edge DOFs per tet).
    FirstOrder,
    /// Second-order hierarchical H(curl) (6 edge + 6 edge-gradient + 8 face DOFs per tet).
    SecondOrder,
}

/// Linear solver choice for the complex curl-curl FEM system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FemLinearSolver {
    /// Fill-reducing RCM-ordered complex sparse direct LU factorization.
    DirectLu,
    /// Right-preconditioned Shifted-Laplacian GMRES using `ep_core::compute::spmv_csr_complex`.
    ShiftedLaplacianGmres,
}

/// Material definition with optional uniaxial PML stretching factors `(sx, sy, sz)`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmMaterial {
    pub eps_r: f64,
    pub mu_r: f64,
    pub sigma_s_per_m: f64,
    /// Complex uniaxial PML stretch factors `(sx, sy, sz)`; `(1, 1, 1)` for non-PML media.
    pub pml_s: [C64; 3],
}

impl EmMaterial {
    pub fn vacuum() -> Self {
        Self {
            eps_r: 1.0,
            mu_r: 1.0,
            sigma_s_per_m: 0.0,
            pml_s: [C64::one(); 3],
        }
    }

    pub fn dielectric(eps_r: f64, mu_r: f64, sigma_s_per_m: f64) -> Self {
        Self {
            eps_r,
            mu_r,
            sigma_s_per_m,
            pml_s: [C64::one(); 3],
        }
    }

    /// Construct a uniaxial PML material with conductivity profile `(sigma_x, sigma_y, sigma_z)`
    /// at angular frequency `omega`, where `s_a = 1 - j * sigma_a / (omega * eps_0)`.
    pub fn uniaxial_pml(eps_r: f64, mu_r: f64, sigma_pml: [f64; 3], omega: f64) -> Self {
        let s = |sig: f64| C64::new(1.0, -sig / (omega * EPS0));
        Self {
            eps_r,
            mu_r,
            sigma_s_per_m: 0.0,
            pml_s: [s(sigma_pml[0]), s(sigma_pml[1]), s(sigma_pml[2])],
        }
    }

    /// Diagonal uniaxial tensor `Lambda = diag(sy*sz/sx, sz*sx/sy, sx*sy/sz)`.
    pub fn pml_lambda_diag(&self) -> [C64; 3] {
        let [sx, sy, sz] = self.pml_s;
        [sy.mul(sz).div(sx), sz.mul(sx).div(sy), sx.mul(sy).div(sz)]
    }

    /// Diagonal `mu_r^{-1} * Lambda^{-1}` for the curl-curl stiffness term.
    pub fn inv_mu_tensor_diag(&self) -> [C64; 3] {
        let lam = self.pml_lambda_diag();
        let inv_mu = 1.0 / self.mu_r;
        [
            C64::new(inv_mu, 0.0).div(lam[0]),
            C64::new(inv_mu, 0.0).div(lam[1]),
            C64::new(inv_mu, 0.0).div(lam[2]),
        ]
    }

    /// Diagonal `(eps_r - j * sigma / (omega * eps_0)) * Lambda` for the mass term.
    pub fn eps_eff_tensor_diag(&self, omega: f64) -> [C64; 3] {
        let lam = self.pml_lambda_diag();
        let eps_c = C64::new(self.eps_r, -self.sigma_s_per_m / (omega * EPS0));
        [eps_c.mul(lam[0]), eps_c.mul(lam[1]), eps_c.mul(lam[2])]
    }
}

/// Leontovich surface impedance `Z_s = (1 + j) * sqrt(omega * mu / (2 * sigma))` (Ohm).
pub fn leontovich_surface_impedance(omega: f64, mu_r: f64, sigma_s_per_m: f64) -> C64 {
    let rs = (omega * MU0 * mu_r / (2.0 * sigma_s_per_m.max(1e-30))).sqrt();
    C64::new(rs, rs)
}

/// Incident tangential electric field profile evaluated at port quadrature points.
#[derive(Debug, Clone, Copy)]
pub enum PortIncidentField {
    /// Passive matched load port (`E_inc = 0`).
    None,
    /// Spatially uniform incident electric field (V/m).
    Uniform([C64; 3]),
    /// Rectangular waveguide TE10 mode: `amplitude * sin(pi * x / width_a) * y_hat`.
    Te10 { width_a: f64, amplitude: C64 },
}

impl PortIncidentField {
    #[inline]
    pub fn is_active(&self) -> bool {
        match *self {
            Self::None => false,
            Self::Uniform(e) => e.iter().any(|c| c.norm_sq() > 0.0),
            Self::Te10 { amplitude, .. } => amplitude.norm_sq() > 0.0,
        }
    }

    #[inline]
    pub fn eval(&self, pos: [f64; 3]) -> [C64; 3] {
        match *self {
            Self::None => [C64::zero(); 3],
            Self::Uniform(e) => e,
            Self::Te10 { width_a, amplitude } => {
                let s = (PI * pos[0] / width_a).sin();
                [C64::zero(), amplitude.scale(s), C64::zero()]
            }
        }
    }
}

/// Boundary condition applied to a boundary triangle face of a 3D tetrahedral mesh.
#[derive(Debug, Clone)]
pub enum FaceBoundaryCondition {
    /// Perfect Electric Conductor: `n x E = 0` (Dirichlet elimination).
    Pec,
    /// Perfect Magnetic Conductor: `n x H = 0` (natural Neumann).
    Pmc,
    /// Leontovich surface impedance boundary `E_t = Z_s (H x n)`.
    SurfaceImpedance { z_s_ohm: C64 },
    /// Waveguide / coaxial / lumped port with modal admittance `y_port` (S) and optional incident E-field.
    Port {
        port_id: usize,
        y_port: C64,
        e_inc: PortIncidentField,
    },
}

/// Complete boundary face descriptor referencing three vertex indices of `TetMesh3D`.
#[derive(Debug, Clone)]
pub struct BoundaryFaceBc {
    pub vertices: [usize; 3],
    pub bc: FaceBoundaryCondition,
}

/// Complex sparse matrix in Compressed Sparse Column (CSC) format for direct LU.
#[derive(Debug, Clone)]
pub struct ComplexSparseCsc {
    pub n: usize,
    pub col_ptr: Vec<usize>,
    pub row_idx: Vec<usize>,
    pub values: Vec<C64>,
}

/// Complex sparse matrix in SoA Compressed Sparse Row (CSR) format compatible with `ep_core::compute`.
#[derive(Debug, Clone)]
pub struct ComplexSparseCsrSoa {
    pub n: usize,
    pub row_ptr: Vec<usize>,
    pub col_idx: Vec<usize>,
    pub val_re: Vec<f64>,
    pub val_im: Vec<f64>,
}

/// Builder that accumulates duplicate complex triplets into CSC or CSR-SoA matrices.
#[derive(Debug, Clone)]
pub struct ComplexSparseBuilder {
    n: usize,
    cols: Vec<Vec<(usize, C64)>>,
}

impl ComplexSparseBuilder {
    pub fn new(n: usize) -> Self {
        Self {
            n,
            cols: vec![Vec::new(); n],
        }
    }

    #[inline]
    pub fn add(&mut self, row: usize, col: usize, val: C64) {
        if val.re != 0.0 || val.im != 0.0 {
            self.cols[col].push((row, val));
        }
    }

    pub fn to_csc(&self) -> ComplexSparseCsc {
        let mut col_ptr = Vec::with_capacity(self.n + 1);
        let mut row_idx = Vec::new();
        let mut values = Vec::new();
        col_ptr.push(0);

        for col in &self.cols {
            if col.is_empty() {
                col_ptr.push(row_idx.len());
                continue;
            }
            let mut sorted = col.clone();
            sorted.sort_unstable_by_key(|&(r, _)| r);
            let mut cur_r = sorted[0].0;
            let mut acc = sorted[0].1;
            for &(r, v) in sorted.iter().skip(1) {
                if r == cur_r {
                    acc = acc.add(v);
                } else {
                    if acc.norm_sq() > 0.0 {
                        row_idx.push(cur_r);
                        values.push(acc);
                    }
                    cur_r = r;
                    acc = v;
                }
            }
            if acc.norm_sq() > 0.0 {
                row_idx.push(cur_r);
                values.push(acc);
            }
            col_ptr.push(row_idx.len());
        }

        ComplexSparseCsc {
            n: self.n,
            col_ptr,
            row_idx,
            values,
        }
    }
}

impl ComplexSparseCsc {
    pub fn to_csr_soa(&self) -> ComplexSparseCsrSoa {
        let n = self.n;
        let nnz = self.values.len();
        let mut row_counts = vec![0usize; n];
        for &r in &self.row_idx {
            row_counts[r] += 1;
        }
        let mut row_ptr = vec![0usize; n + 1];
        for i in 0..n {
            row_ptr[i + 1] = row_ptr[i] + row_counts[i];
        }
        let mut next_pos = row_ptr[..n].to_vec();
        let mut col_idx = vec![0usize; nnz];
        let mut val_re = vec![0.0_f64; nnz];
        let mut val_im = vec![0.0_f64; nnz];

        for c in 0..n {
            for idx in self.col_ptr[c]..self.col_ptr[c + 1] {
                let r = self.row_idx[idx];
                let p = next_pos[r];
                col_idx[p] = c;
                val_re[p] = self.values[idx].re;
                val_im[p] = self.values[idx].im;
                next_pos[r] += 1;
            }
        }

        ComplexSparseCsrSoa {
            n,
            row_ptr,
            col_idx,
            val_re,
            val_im,
        }
    }

    pub fn matvec(&self, x: &[C64]) -> Vec<C64> {
        let mut y = vec![C64::zero(); self.n];
        for (c, &xc) in x.iter().enumerate() {
            if xc.norm_sq() == 0.0 {
                continue;
            }
            for idx in self.col_ptr[c]..self.col_ptr[c + 1] {
                let r = self.row_idx[idx];
                y[r] = y[r].add(self.values[idx].mul(xc));
            }
        }
        y
    }

    /// Reverse Cuthill-McKee symmetric fill-reducing ordering.
    pub fn rcm_ordering(&self) -> Vec<usize> {
        let n = self.n;
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
        for c in 0..n {
            for &r in &self.row_idx[self.col_ptr[c]..self.col_ptr[c + 1]] {
                if r != c {
                    adj[c].push(r);
                    adj[r].push(c);
                }
            }
        }
        for nb in &mut adj {
            nb.sort_unstable();
            nb.dedup();
        }
        let deg: Vec<usize> = adj.iter().map(Vec::len).collect();
        for nb in &mut adj {
            nb.sort_unstable_by_key(|&v| deg[v]);
        }

        let mut visited = vec![false; n];
        let mut order = Vec::with_capacity(n);
        let mut queue = VecDeque::new();

        while order.len() < n {
            let mut start = 0usize;
            let mut best_deg = usize::MAX;
            for v in 0..n {
                if !visited[v] && deg[v] < best_deg {
                    best_deg = deg[v];
                    start = v;
                    if best_deg == 0 {
                        break;
                    }
                }
            }
            visited[start] = true;
            queue.push_back(start);
            while let Some(u) = queue.pop_front() {
                order.push(u);
                for &w in &adj[u] {
                    if !visited[w] {
                        visited[w] = true;
                        queue.push_back(w);
                    }
                }
            }
        }
        order.reverse();
        order
    }
    pub fn permute_symmetric(&self, perm: &[usize]) -> ComplexSparseCsc {
        let n = self.n;
        let mut inv = vec![0usize; n];
        for (new_i, &old_i) in perm.iter().enumerate() {
            inv[old_i] = new_i;
        }
        let mut bld = ComplexSparseBuilder::new(n);
        for old_c in 0..n {
            let new_c = inv[old_c];
            for idx in self.col_ptr[old_c]..self.col_ptr[old_c + 1] {
                let new_r = inv[self.row_idx[idx]];
                bld.add(new_r, new_c, self.values[idx]);
            }
        }
        bld.to_csc()
    }
}

/// Complex sparse direct LU factorization (RCM-ordered left-looking sparse LU with partial pivoting).
#[derive(Debug, Clone)]
pub struct ComplexSparseLu {
    n: usize,
    perm: Vec<usize>,
    row_perm: Vec<usize>,
    l_cols: Vec<Vec<(usize, C64)>>,
    u_cols: Vec<Vec<(usize, C64)>>,
    u_diag: Vec<C64>,
}

impl ComplexSparseLu {
    pub fn factorize(a: &ComplexSparseCsc) -> Result<Self, String> {
        let n = a.n;
        let perm = a.rcm_ordering();
        let ap = a.permute_symmetric(&perm);

        let mut l_cols: Vec<Vec<(usize, C64)>> = vec![Vec::new(); n];
        let mut u_cols: Vec<Vec<(usize, C64)>> = vec![Vec::new(); n];
        let mut u_diag = vec![C64::zero(); n];

        let mut row_perm: Vec<usize> = (0..n).collect();
        let mut inv_row_perm: Vec<usize> = (0..n).collect();

        let mut x = vec![C64::zero(); n];
        let mut mark = vec![0usize; n];
        let mut active_rows: Vec<usize> = Vec::new();
        let mut stack: Vec<(usize, usize)> = Vec::new();

        for k in 0..n {
            let stamp = k + 1;
            active_rows.clear();

            // Load column k of permuted A into dense workspace `x`
            for idx in ap.col_ptr[k]..ap.col_ptr[k + 1] {
                let r = inv_row_perm[ap.row_idx[idx]];
                x[r] = ap.values[idx];
                if mark[r] != stamp {
                    mark[r] = stamp;
                    active_rows.push(r);
                }
            }

            // Compute topological reach in L(:, 0..k) via iterative DFS
            let mut topo: Vec<usize> = Vec::new();
            let mut dfs_mark: HashMap<usize, bool> = HashMap::new();
            for &start_r in &active_rows {
                if start_r >= k || dfs_mark.contains_key(&start_r) {
                    continue;
                }
                stack.clear();
                stack.push((start_r, 0));
                dfs_mark.insert(start_r, false);
                while let Some((node, pos)) = stack.last_mut() {
                    let cur = *node;
                    if *pos < l_cols[cur].len() {
                        let next_r = inv_row_perm[l_cols[cur][*pos].0];
                        *pos += 1;
                        if next_r < k && !dfs_mark.contains_key(&next_r) {
                            dfs_mark.insert(next_r, false);
                            stack.push((next_r, 0));
                        }
                    } else {
                        topo.push(cur);
                        stack.pop();
                    }
                }
            }
            topo.reverse();

            // Sparse lower-triangular solve L(0..k, 0..k) * u = a_k and Schur update
            for &j in &topo {
                let xj = x[j];
                if xj.norm_sq() == 0.0 {
                    continue;
                }
                for &(orig_r, lij) in &l_cols[j] {
                    let r = inv_row_perm[orig_r];
                    if mark[r] != stamp {
                        mark[r] = stamp;
                        x[r] = C64::zero();
                        active_rows.push(r);
                    }
                    x[r] = x[r].sub(lij.mul(xj));
                }
            }

            // Partial pivoting among active rows r >= k
            let mut piv_r = k;
            let mut max_abs = if mark[k] == stamp { x[k].abs() } else { 0.0 };
            for &r in &active_rows {
                if r >= k {
                    let a_val = x[r].abs();
                    if a_val > max_abs {
                        max_abs = a_val;
                        piv_r = r;
                    }
                }
            }
            if max_abs < 1e-18 {
                return Err(format!("ComplexSparseLu singular pivot at column {k}"));
            }

            if piv_r != k {
                let orig_k = row_perm[k];
                let orig_p = row_perm[piv_r];
                row_perm.swap(k, piv_r);
                inv_row_perm[orig_k] = piv_r;
                inv_row_perm[orig_p] = k;

                let xk = if mark[k] == stamp { x[k] } else { C64::zero() };
                let xp = x[piv_r];
                x[k] = xp;
                x[piv_r] = xk;
                if mark[k] != stamp {
                    mark[k] = stamp;
                    active_rows.push(k);
                }
            }

            let diag = x[k];
            u_diag[k] = diag;

            for &r in &active_rows {
                let val = x[r];
                x[r] = C64::zero();
                if val.norm_sq() < 1e-36 {
                    continue;
                }
                if r < k {
                    u_cols[k].push((r, val));
                } else if r > k {
                    l_cols[k].push((row_perm[r], val.div(diag)));
                }
            }
        }

        Ok(Self {
            n,
            perm,
            row_perm,
            l_cols,
            u_cols,
            u_diag,
        })
    }

    pub fn solve(&self, rhs: &[C64]) -> Vec<C64> {
        let n = self.n;
        // Apply symmetric permutation + partial-pivot row permutation
        let mut y = vec![C64::zero(); n];
        for i in 0..n {
            y[i] = rhs[self.perm[self.row_perm[i]]];
        }

        // Forward substitution with L (stored with original permuted row indices -> remap via inv_row_perm)
        let mut inv_rp = vec![0usize; n];
        for (i, &orig) in self.row_perm.iter().enumerate() {
            inv_rp[orig] = i;
        }
        for j in 0..n {
            let yj = y[j];
            if yj.norm_sq() == 0.0 {
                continue;
            }
            for &(orig_r, lij) in &self.l_cols[j] {
                let r = inv_rp[orig_r];
                y[r] = y[r].sub(lij.mul(yj));
            }
        }

        // Backward substitution with U
        for j in (0..n).rev() {
            y[j] = y[j].div(self.u_diag[j]);
            let yj = y[j];
            for &(r, uij) in &self.u_cols[j] {
                y[r] = y[r].sub(uij.mul(yj));
            }
        }

        // Unpermute back to original DOF ordering
        let mut out = vec![C64::zero(); n];
        for i in 0..n {
            out[self.perm[i]] = y[i];
        }
        out
    }
}

/// Right-preconditioned complex GMRES using `ep_core::compute::spmv_csr_complex`,
/// `complex_dot_conj`, and `complex_axpy` with a Shifted-Laplacian preconditioner `M_SL`.
pub fn solve_shifted_laplacian_gmres(
    a_csr: &ComplexSparseCsrSoa,
    precond_lu: &ComplexSparseLu,
    rhs: &[C64],
    max_iters: usize,
    tol: f64,
) -> Result<(Vec<C64>, usize, f64), String> {
    let n = a_csr.n;
    let cfg = ComputeConfig::default();
    let mat_ref = ComplexCsrMatrixRef::new(
        n,
        n,
        &a_csr.row_ptr,
        &a_csr.col_idx,
        &a_csr.val_re,
        &a_csr.val_im,
    )
    .map_err(|e| format!("ComplexCsrMatrixRef error: {e}"))?;

    let b_re: Vec<f64> = rhs.iter().map(|c| c.re).collect();
    let b_im: Vec<f64> = rhs.iter().map(|c| c.im).collect();
    let (b_norm_sq, _) = complex_dot_conj(
        ComplexSoaSlice::new(&b_re, &b_im).map_err(|e| e.to_string())?,
        ComplexSoaSlice::new(&b_re, &b_im).map_err(|e| e.to_string())?,
        &cfg,
    )
    .map_err(|e| e.to_string())?;
    let b_norm = b_norm_sq.max(0.0).sqrt();
    if b_norm <= 1e-30 {
        return Ok((vec![C64::zero(); n], 0, 0.0));
    }

    let m_max = max_iters.clamp(1, n.min(200));
    let mut v_re: Vec<Vec<f64>> = Vec::with_capacity(m_max + 1);
    let mut v_im: Vec<Vec<f64>> = Vec::with_capacity(m_max + 1);
    let mut z_basis: Vec<Vec<C64>> = Vec::with_capacity(m_max);

    v_re.push(b_re.iter().map(|&v| v / b_norm).collect());
    v_im.push(b_im.iter().map(|&v| v / b_norm).collect());

    let mut h = vec![vec![C64::zero(); m_max]; m_max + 1];
    let mut cs = vec![C64::zero(); m_max];
    let mut sn = vec![C64::zero(); m_max];
    let mut g = vec![C64::zero(); m_max + 1];
    g[0] = C64::new(b_norm, 0.0);

    let mut final_k = 0usize;
    let mut rel_res = 1.0_f64;

    for k in 0..m_max {
        // Right preconditioning: z_k = M_SL^{-1} * v_k
        let vk_c64: Vec<C64> = v_re[k]
            .iter()
            .zip(v_im[k].iter())
            .map(|(&re, &im)| C64::new(re, im))
            .collect();
        let zk = precond_lu.solve(&vk_c64);

        let zk_re: Vec<f64> = zk.iter().map(|c| c.re).collect();
        let zk_im: Vec<f64> = zk.iter().map(|c| c.im).collect();
        let mut w_re = vec![0.0_f64; n];
        let mut w_im = vec![0.0_f64; n];
        {
            let x_soa = ComplexSoaSlice::new(&zk_re, &zk_im).map_err(|e| e.to_string())?;
            let y_soa = ComplexSoaMut::new(&mut w_re, &mut w_im).map_err(|e| e.to_string())?;
            spmv_csr_complex(&mat_ref, x_soa, y_soa, &cfg).map_err(|e| e.to_string())?;
        }
        z_basis.push(zk);

        // Modified Gram-Schmidt using ep_core::compute complex_dot_conj & complex_axpy
        for i in 0..=k {
            let (h_re, h_im) = {
                let vi = ComplexSoaSlice::new(&v_re[i], &v_im[i]).map_err(|e| e.to_string())?;
                let w_s = ComplexSoaSlice::new(&w_re, &w_im).map_err(|e| e.to_string())?;
                complex_dot_conj(vi, w_s, &cfg).map_err(|e| e.to_string())?
            };
            h[i][k] = C64::new(h_re, h_im);
            let vi = ComplexSoaSlice::new(&v_re[i], &v_im[i]).map_err(|e| e.to_string())?;
            let w_m = ComplexSoaMut::new(&mut w_re, &mut w_im).map_err(|e| e.to_string())?;
            complex_axpy(-h_re, -h_im, vi, w_m, &cfg).map_err(|e| e.to_string())?;
        }

        let (w_norm_sq, _) = complex_dot_conj(
            ComplexSoaSlice::new(&w_re, &w_im).map_err(|e| e.to_string())?,
            ComplexSoaSlice::new(&w_re, &w_im).map_err(|e| e.to_string())?,
            &cfg,
        )
        .map_err(|e| e.to_string())?;
        let h_next = w_norm_sq.max(0.0).sqrt();
        h[k + 1][k] = C64::new(h_next, 0.0);
        if h_next > 1e-30 {
            v_re.push(w_re.iter().map(|&v| v / h_next).collect());
            v_im.push(w_im.iter().map(|&v| v / h_next).collect());
        } else {
            v_re.push(vec![0.0; n]);
            v_im.push(vec![0.0; n]);
        }

        // Apply previous complex Givens rotations
        for i in 0..k {
            let tmp = cs[i].conj().mul(h[i][k]).add(sn[i].conj().mul(h[i + 1][k]));
            h[i + 1][k] = C64::new(-sn[i].re, -sn[i].im)
                .mul(h[i][k])
                .add(cs[i].mul(h[i + 1][k]));
            h[i][k] = tmp;
        }

        // New complex Givens rotation eliminating h[k+1][k]
        let r = (h[k][k].norm_sq() + h[k + 1][k].norm_sq()).sqrt();
        if r > 1e-30 {
            cs[k] = h[k][k].scale(1.0 / r);
            sn[k] = h[k + 1][k].scale(1.0 / r);
        } else {
            cs[k] = C64::one();
            sn[k] = C64::zero();
        }
        h[k][k] = cs[k].conj().mul(h[k][k]).add(sn[k].conj().mul(h[k + 1][k]));
        h[k + 1][k] = C64::zero();

        let gk = g[k];
        g[k] = cs[k].conj().mul(gk);
        g[k + 1] = C64::new(-sn[k].re, -sn[k].im).mul(gk);

        final_k = k + 1;
        rel_res = g[k + 1].abs() / b_norm;
        if rel_res <= tol || h_next <= 1e-30 {
            break;
        }
    }

    // Back-substitution on upper-triangular H
    let mut y = vec![C64::zero(); final_k];
    for i in (0..final_k).rev() {
        let mut s = g[i];
        for j in (i + 1)..final_k {
            s = s.sub(h[i][j].mul(y[j]));
        }
        y[i] = s.div(h[i][i]);
    }

    let mut x = vec![C64::zero(); n];
    for (k, &yk) in y.iter().enumerate() {
        for (xi, &zki) in x.iter_mut().zip(z_basis[k].iter()) {
            *xi = xi.add(zki.mul(yk));
        }
    }

    Ok((x, final_k, rel_res))
}
// ============================================================================
// Nedelec H(curl) Topology, Reference Geometry & Element Matrices
// ============================================================================

#[inline]
pub(crate) fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
pub(crate) fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
pub(crate) fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
pub(crate) fn canon_edge(u: usize, v: usize) -> (usize, usize) {
    if u < v {
        (u, v)
    } else {
        (v, u)
    }
}

#[inline]
pub(crate) fn canon_face(a: usize, b: usize, c: usize) -> [usize; 3] {
    let mut f = [a, b, c];
    f.sort_unstable();
    f
}

/// Local edge vertex pairs on a tetrahedron `(0, 1, 2, 3)`.
pub(crate) const TET_LOCAL_EDGES: [(usize, usize); 6] =
    [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)];
/// Local face vertex triples on a tetrahedron.
pub(crate) const TET_LOCAL_FACES: [[usize; 3]; 4] = [[0, 1, 2], [0, 1, 3], [0, 2, 3], [1, 2, 3]];

/// Global H(curl) DOF numbering for a 3D tetrahedral mesh.
#[derive(Debug, Clone)]
pub struct NedelecDofMap {
    pub order: ElementOrder,
    pub edges: Vec<(usize, usize)>,
    pub edge_lookup: HashMap<(usize, usize), usize>,
    pub faces: Vec<[usize; 3]>,
    pub face_lookup: HashMap<[usize; 3], usize>,
    pub num_dofs: usize,
}

impl NedelecDofMap {
    pub fn build(mesh: &TetMesh3D, order: ElementOrder) -> Self {
        let mut edge_lookup: HashMap<(usize, usize), usize> = HashMap::new();
        let mut edges: Vec<(usize, usize)> = Vec::new();
        let mut face_lookup: HashMap<[usize; 3], usize> = HashMap::new();
        let mut faces: Vec<[usize; 3]> = Vec::new();

        for &t in &mesh.tetrahedra {
            for &(a, b) in &TET_LOCAL_EDGES {
                let key = canon_edge(t[a], t[b]);
                if let std::collections::hash_map::Entry::Vacant(e) = edge_lookup.entry(key) {
                    let id = edges.len();
                    e.insert(id);
                    edges.push(key);
                }
            }
            if order == ElementOrder::SecondOrder {
                for &[a, b, c] in &TET_LOCAL_FACES {
                    let fkey = canon_face(t[a], t[b], t[c]);
                    if let std::collections::hash_map::Entry::Vacant(e) = face_lookup.entry(fkey) {
                        let id = faces.len();
                        e.insert(id);
                        faces.push(fkey);
                    }
                }
            }
        }

        let n_edges = edges.len();
        let num_dofs = match order {
            ElementOrder::FirstOrder => n_edges,
            ElementOrder::SecondOrder => 2 * n_edges + 2 * faces.len(),
        };

        Self {
            order,
            edges,
            edge_lookup,
            faces,
            face_lookup,
            num_dofs,
        }
    }

    /// Global DOF indices and orientation signs for a tetrahedron `t`.
    pub fn tet_dofs(&self, t: [usize; 4]) -> (Vec<usize>, Vec<f64>) {
        let n_edges = self.edges.len();
        match self.order {
            ElementOrder::FirstOrder => {
                let mut dofs = Vec::with_capacity(6);
                let mut signs = Vec::with_capacity(6);
                for &(a, b) in &TET_LOCAL_EDGES {
                    let va = t[a];
                    let vb = t[b];
                    let key = canon_edge(va, vb);
                    dofs.push(self.edge_lookup[&key]);
                    signs.push(if va < vb { 1.0 } else { -1.0 });
                }
                (dofs, signs)
            }
            ElementOrder::SecondOrder => {
                let mut dofs = Vec::with_capacity(20);
                let mut signs = Vec::with_capacity(20);
                // 6 Whitney edge DOFs
                for &(a, b) in &TET_LOCAL_EDGES {
                    let va = t[a];
                    let vb = t[b];
                    let key = canon_edge(va, vb);
                    dofs.push(self.edge_lookup[&key]);
                    signs.push(if va < vb { 1.0 } else { -1.0 });
                }
                // 6 symmetric 2nd-order edge-gradient DOFs: grad(lambda_i * lambda_j)
                for &(a, b) in &TET_LOCAL_EDGES {
                    let key = canon_edge(t[a], t[b]);
                    dofs.push(n_edges + self.edge_lookup[&key]);
                    signs.push(1.0);
                }
                // 8 face bubble DOFs (2 per face, ordered by canonical global vertex IDs)
                for &[a, b, c] in &TET_LOCAL_FACES {
                    let fkey = canon_face(t[a], t[b], t[c]);
                    let fid = self.face_lookup[&fkey];
                    dofs.push(2 * n_edges + 2 * fid);
                    signs.push(1.0);
                    dofs.push(2 * n_edges + 2 * fid + 1);
                    signs.push(1.0);
                }
                (dofs, signs)
            }
        }
    }

    /// Global DOFs residing on a triangular boundary face `[v0, v1, v2]`.
    pub fn face_dofs(&self, tri: [usize; 3]) -> Vec<usize> {
        let n_edges = self.edges.len();
        let mut out = Vec::new();
        for &(u, v) in &[(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
            let key = canon_edge(u, v);
            if let Some(&eid) = self.edge_lookup.get(&key) {
                out.push(eid);
                if self.order == ElementOrder::SecondOrder {
                    out.push(n_edges + eid);
                }
            }
        }
        if self.order == ElementOrder::SecondOrder {
            let fkey = canon_face(tri[0], tri[1], tri[2]);
            if let Some(&fid) = self.face_lookup.get(&fkey) {
                out.push(2 * n_edges + 2 * fid);
                out.push(2 * n_edges + 2 * fid + 1);
            }
        }
        out
    }
}

/// Exact barycentric gradients `grad(lambda_0..3)` and volume `V` of positively oriented tet `(p0,p1,p2,p3)`.
pub(crate) fn tet_barycentric_gradients(p: [[f64; 3]; 4]) -> ([[f64; 3]; 4], f64) {
    let det = orient3d(p[0], p[1], p[2], p[3]);
    let inv_det = 1.0 / det;
    let e01 = sub3(p[1], p[0]);
    let e02 = sub3(p[2], p[0]);
    let e03 = sub3(p[3], p[0]);
    let g1_raw = cross3(e02, e03);
    let g2_raw = cross3(e03, e01);
    let g3_raw = cross3(e01, e02);
    let g1 = [
        g1_raw[0] * inv_det,
        g1_raw[1] * inv_det,
        g1_raw[2] * inv_det,
    ];
    let g2 = [
        g2_raw[0] * inv_det,
        g2_raw[1] * inv_det,
        g2_raw[2] * inv_det,
    ];
    let g3 = [
        g3_raw[0] * inv_det,
        g3_raw[1] * inv_det,
        g3_raw[2] * inv_det,
    ];
    let g0 = [
        -(g1[0] + g2[0] + g3[0]),
        -(g1[1] + g2[1] + g3[1]),
        -(g1[2] + g2[2] + g3[2]),
    ];
    ([g0, g1, g2, g3], det / 6.0)
}

#[inline]
fn dot_diag_c64(u: [f64; 3], d: [C64; 3], v: [f64; 3]) -> C64 {
    C64::new(
        u[0] * d[0].re * v[0] + u[1] * d[1].re * v[1] + u[2] * d[2].re * v[2],
        u[0] * d[0].im * v[0] + u[1] * d[1].im * v[1] + u[2] * d[2].im * v[2],
    )
}

/// Evaluate exact first-order Nedelec element stiffness `S_e` (curl-curl) and mass `M_e` matrices.
pub(crate) fn tet_nedelec_order1_matrices(
    p: [[f64; 3]; 4],
    inv_mu: [C64; 3],
    eps_eff: [C64; 3],
) -> ([[C64; 6]; 6], [[C64; 6]; 6]) {
    let (g, vol) = tet_barycentric_gradients(p);
    let mut curls = [[0.0_f64; 3]; 6];
    for (a, &(i, j)) in TET_LOCAL_EDGES.iter().enumerate() {
        let c = cross3(g[i], g[j]);
        curls[a] = [2.0 * c[0], 2.0 * c[1], 2.0 * c[2]];
    }

    let mut s_mat = [[C64::zero(); 6]; 6];
    let mut m_mat = [[C64::zero(); 6]; 6];

    for (a, &(i, j)) in TET_LOCAL_EDGES.iter().enumerate() {
        for (b, &(k, l)) in TET_LOCAL_EDGES.iter().enumerate() {
            s_mat[a][b] = dot_diag_c64(curls[a], inv_mu, curls[b]).scale(vol);

            // Exact barycentric integral: int_K (lambda_i grad_j - lambda_j grad_i) . D (lambda_k grad_l - lambda_l grad_k) dV
            let d_ik = if i == k { 2.0 } else { 1.0 };
            let d_il = if i == l { 2.0 } else { 1.0 };
            let d_jk = if j == k { 2.0 } else { 1.0 };
            let d_jl = if j == l { 2.0 } else { 1.0 };
            let t1 = dot_diag_c64(g[j], eps_eff, g[l]).scale(d_ik);
            let t2 = dot_diag_c64(g[j], eps_eff, g[k]).scale(d_il);
            let t3 = dot_diag_c64(g[i], eps_eff, g[l]).scale(d_jk);
            let t4 = dot_diag_c64(g[i], eps_eff, g[k]).scale(d_jl);
            m_mat[a][b] = t1.sub(t2).sub(t3).add(t4).scale(vol / 20.0);
        }
    }

    (s_mat, m_mat)
}

/// 11-point Keast degree-4 exact quadrature rule on a reference tetrahedron (barycentric coords, weight).
fn tet_quad_deg4() -> Vec<([f64; 4], f64)> {
    let mut pts = Vec::with_capacity(11);
    pts.push(([0.25, 0.25, 0.25, 0.25], -0.078_933_333_333_333_33));

    let a1 = 0.785_714_285_714_285_7;
    let b1 = 0.071_428_571_428_571_42;
    let w1 = 0.045_733_333_333_333_33;
    pts.push(([a1, b1, b1, b1], w1));
    pts.push(([b1, a1, b1, b1], w1));
    pts.push(([b1, b1, a1, b1], w1));
    pts.push(([b1, b1, b1, a1], w1));

    let a2 = 0.399_403_576_166_799_2;
    let b2 = 0.100_596_423_833_200_78;
    let w2 = 0.149_333_333_333_333_32;
    pts.push(([a2, a2, b2, b2], w2));
    pts.push(([a2, b2, a2, b2], w2));
    pts.push(([a2, b2, b2, a2], w2));
    pts.push(([b2, a2, a2, b2], w2));
    pts.push(([b2, a2, b2, a2], w2));
    pts.push(([b2, b2, a2, a2], w2));
    pts
}

/// Evaluate all 20 second-order hierarchical Nedelec basis values & curls at barycentric point `lam`.
pub(crate) fn eval_nedelec_order2_at(
    t: [usize; 4],
    g: &[[f64; 3]; 4],
    lam: [f64; 4],
) -> ([[f64; 3]; 20], [[f64; 3]; 20]) {
    let mut val = [[0.0_f64; 3]; 20];
    let mut curl = [[0.0_f64; 3]; 20];

    // 0..6: Whitney 1-forms N_ij = lam_i g_j - lam_j g_i
    for (idx, &(i, j)) in TET_LOCAL_EDGES.iter().enumerate() {
        val[idx] = [
            lam[i] * g[j][0] - lam[j] * g[i][0],
            lam[i] * g[j][1] - lam[j] * g[i][1],
            lam[i] * g[j][2] - lam[j] * g[i][2],
        ];
        let c = cross3(g[i], g[j]);
        curl[idx] = [2.0 * c[0], 2.0 * c[1], 2.0 * c[2]];
    }

    // 6..12: Edge gradients G_ij = lam_i g_j + lam_j g_i (curl = 0)
    for (idx, &(i, j)) in TET_LOCAL_EDGES.iter().enumerate() {
        val[6 + idx] = [
            lam[i] * g[j][0] + lam[j] * g[i][0],
            lam[i] * g[j][1] + lam[j] * g[i][1],
            lam[i] * g[j][2] + lam[j] * g[i][2],
        ];
    }

    // 12..20: Face bubbles (2 per face, canonically sorted by global vertex ID so traces match across tets)
    for (fi, &face_loc) in TET_LOCAL_FACES.iter().enumerate() {
        let mut sorted_loc = face_loc;
        sorted_loc.sort_unstable_by_key(|&l| t[l]);
        let [i, j, k] = sorted_loc;

        // F1 = lam_k * (lam_i g_j - lam_j g_i)
        let w_ij = [
            lam[i] * g[j][0] - lam[j] * g[i][0],
            lam[i] * g[j][1] - lam[j] * g[i][1],
            lam[i] * g[j][2] - lam[j] * g[i][2],
        ];
        val[12 + 2 * fi] = [lam[k] * w_ij[0], lam[k] * w_ij[1], lam[k] * w_ij[2]];
        let c1a = cross3(g[k], w_ij);
        let c1b = cross3(g[i], g[j]);
        curl[12 + 2 * fi] = [
            c1a[0] + 2.0 * lam[k] * c1b[0],
            c1a[1] + 2.0 * lam[k] * c1b[1],
            c1a[2] + 2.0 * lam[k] * c1b[2],
        ];

        // F2 = lam_j * (lam_i g_k - lam_k g_i)
        let w_ik = [
            lam[i] * g[k][0] - lam[k] * g[i][0],
            lam[i] * g[k][1] - lam[k] * g[i][1],
            lam[i] * g[k][2] - lam[k] * g[i][2],
        ];
        val[12 + 2 * fi + 1] = [lam[j] * w_ik[0], lam[j] * w_ik[1], lam[j] * w_ik[2]];
        let c2a = cross3(g[j], w_ik);
        let c2b = cross3(g[i], g[k]);
        curl[12 + 2 * fi + 1] = [
            c2a[0] + 2.0 * lam[j] * c2b[0],
            c2a[1] + 2.0 * lam[j] * c2b[1],
            c2a[2] + 2.0 * lam[j] * c2b[2],
        ];
    }

    (val, curl)
}

/// Evaluate second-order Nedelec element stiffness `S_e` and mass `M_e` matrices via exact degree-4 quadrature.
pub(crate) fn tet_nedelec_order2_matrices(
    t: [usize; 4],
    p: [[f64; 3]; 4],
    inv_mu: [C64; 3],
    eps_eff: [C64; 3],
) -> ([[C64; 20]; 20], [[C64; 20]; 20]) {
    let (g, vol) = tet_barycentric_gradients(p);
    let qpts = tet_quad_deg4();
    let mut s_mat = [[C64::zero(); 20]; 20];
    let mut m_mat = [[C64::zero(); 20]; 20];

    for (lam, w) in qpts {
        let vw = vol * w;
        let (val, curl) = eval_nedelec_order2_at(t, &g, lam);
        for a in 0..20 {
            for b in 0..20 {
                s_mat[a][b] = s_mat[a][b].add(dot_diag_c64(curl[a], inv_mu, curl[b]).scale(vw));
                m_mat[a][b] = m_mat[a][b].add(dot_diag_c64(val[a], eps_eff, val[b]).scale(vw));
            }
        }
    }

    (s_mat, m_mat)
}

/// 7-point degree-5 exact quadrature rule on a reference triangle.
pub(crate) fn tri_quad_deg5() -> [([f64; 3], f64); 7] {
    let a1 = 0.059_715_871_789_769_82;
    let b1 = 0.470_142_064_105_115_1;
    let w1 = 0.132_394_152_788_506_2;
    let a2 = 0.797_426_985_353_087_3;
    let b2 = 0.101_286_507_323_456_33;
    let w2 = 0.125_939_180_544_827_15;
    [
        ([1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0], 0.225),
        ([a1, b1, b1], w1),
        ([b1, a1, b1], w1),
        ([b1, b1, a1], w1),
        ([a2, b2, b2], w2),
        ([b2, a2, b2], w2),
        ([b2, b2, a2], w2),
    ]
}

/// Evaluate tangential surface gradients `grad_S(lambda_0..2)` and area on triangle `(p0, p1, p2)`.
pub(crate) fn tri_surface_gradients(p: [[f64; 3]; 3]) -> ([[f64; 3]; 3], f64) {
    let e01 = sub3(p[1], p[0]);
    let e02 = sub3(p[2], p[0]);
    let n_raw = cross3(e01, e02);
    let two_a = dot3(n_raw, n_raw).sqrt();
    let n_hat = [n_raw[0] / two_a, n_raw[1] / two_a, n_raw[2] / two_a];
    let inv_2a = 1.0 / two_a;
    let g0 = cross3(n_hat, sub3(p[2], p[1]));
    let g1 = cross3(n_hat, sub3(p[0], p[2]));
    let g2 = cross3(n_hat, sub3(p[1], p[0]));
    (
        [
            [g0[0] * inv_2a, g0[1] * inv_2a, g0[2] * inv_2a],
            [g1[0] * inv_2a, g1[1] * inv_2a, g1[2] * inv_2a],
            [g2[0] * inv_2a, g2[1] * inv_2a, g2[2] * inv_2a],
        ],
        0.5 * two_a,
    )
}

/// Evaluate tangential basis vectors on boundary face `tri` (sorted canonically by global vertex IDs).
fn face_basis_at(
    tri_sorted: [usize; 3],
    gs: &[[f64; 3]; 3],
    lam: [f64; 3],
    dof_map: &NedelecDofMap,
) -> (Vec<usize>, Vec<[f64; 3]>) {
    let n_edges = dof_map.edges.len();
    let edges_loc = [(0usize, 1usize), (0, 2), (1, 2)];
    let mut dofs = Vec::new();
    let mut vecs = Vec::new();

    // 3 Whitney edge traces (tri_sorted[a] < tri_sorted[b] so sign is always +1!)
    for &(a, b) in &edges_loc {
        let key = (tri_sorted[a], tri_sorted[b]);
        let eid = dof_map.edge_lookup[&key];
        dofs.push(eid);
        vecs.push([
            lam[a] * gs[b][0] - lam[b] * gs[a][0],
            lam[a] * gs[b][1] - lam[b] * gs[a][1],
            lam[a] * gs[b][2] - lam[b] * gs[a][2],
        ]);
    }

    if dof_map.order == ElementOrder::SecondOrder {
        // 3 edge gradient traces
        for &(a, b) in &edges_loc {
            let key = (tri_sorted[a], tri_sorted[b]);
            let eid = dof_map.edge_lookup[&key];
            dofs.push(n_edges + eid);
            vecs.push([
                lam[a] * gs[b][0] + lam[b] * gs[a][0],
                lam[a] * gs[b][1] + lam[b] * gs[a][1],
                lam[a] * gs[b][2] + lam[b] * gs[a][2],
            ]);
        }
        // 2 face bubble traces (tri_sorted is already sorted i < j < k)
        let fid = dof_map.face_lookup[&tri_sorted];
        dofs.push(2 * n_edges + 2 * fid);
        vecs.push([
            lam[2] * (lam[0] * gs[1][0] - lam[1] * gs[0][0]),
            lam[2] * (lam[0] * gs[1][1] - lam[1] * gs[0][1]),
            lam[2] * (lam[0] * gs[1][2] - lam[1] * gs[0][2]),
        ]);
        dofs.push(2 * n_edges + 2 * fid + 1);
        vecs.push([
            lam[1] * (lam[0] * gs[2][0] - lam[2] * gs[0][0]),
            lam[1] * (lam[0] * gs[2][1] - lam[2] * gs[0][1]),
            lam[1] * (lam[0] * gs[2][2] - lam[2] * gs[0][2]),
        ]);
    }

    (dofs, vecs)
}

// ============================================================================
// Full-Wave Curl-Curl FEM Problem, Solver & Diagnostics
// ============================================================================

/// Configuration for a 3D frequency-domain curl-curl Maxwell FEM solve.
#[derive(Debug, Clone)]
pub struct MaxwellFemConfig {
    pub freq_hz: f64,
    pub order: ElementOrder,
    pub solver: FemLinearSolver,
    /// Complex damping shift for Shifted-Laplacian GMRES preconditioner (default 0.35).
    pub shifted_laplacian_beta: f64,
    pub gmres_tol: f64,
    pub gmres_max_iters: usize,
}

impl MaxwellFemConfig {
    pub fn new(freq_hz: f64) -> Self {
        Self {
            freq_hz,
            order: ElementOrder::FirstOrder,
            solver: FemLinearSolver::DirectLu,
            shifted_laplacian_beta: 0.35,
            gmres_tol: 1e-10,
            gmres_max_iters: 150,
        }
    }
}

/// Complete output of a 3D frequency-domain curl-curl Maxwell FEM solve.
#[derive(Debug, Clone)]
pub struct MaxwellFemSolution {
    pub dof_map: NedelecDofMap,
    pub e_dofs: Vec<C64>,
    pub solver_iterations: usize,
    pub linear_residual_rel: f64,
    /// Weak discrete divergence-free residual `max_v |(G^T M_eps E)_v| / ||M_eps E||` on interior nodes.
    pub discrete_div_residual: f64,
    /// Net incident power injected at excited ports (W).
    pub p_in_w: f64,
    /// Total power leaving through all ports (reflected + transmitted, W).
    pub p_out_w: f64,
    /// Total ohmic + Leontovich wall + PML dissipated power (W).
    pub p_loss_w: f64,
    /// Relative Poynting energy conservation mismatch `|P_in - (P_out + P_loss)| / P_in`.
    pub poynting_rel_error: f64,
}

impl MaxwellFemSolution {
    /// Evaluate the tangential electric field `E_t` on a boundary face at barycentric point `lam`.
    pub fn eval_face_field(&self, mesh: &TetMesh3D, tri: [usize; 3], lam: [f64; 3]) -> [C64; 3] {
        let ts = canon_face(tri[0], tri[1], tri[2]);
        let pts = [
            mesh.vertices[ts[0]],
            mesh.vertices[ts[1]],
            mesh.vertices[ts[2]],
        ];
        let (gs, _) = tri_surface_gradients(pts);
        let (dofs, vecs) = face_basis_at(ts, &gs, lam, &self.dof_map);
        let mut e = [C64::zero(); 3];
        for (&d, v) in dofs.iter().zip(vecs.iter()) {
            let coef = self.e_dofs[d];
            e[0] = e[0].add(coef.scale(v[0]));
            e[1] = e[1].add(coef.scale(v[1]));
            e[2] = e[2].add(coef.scale(v[2]));
        }
        e
    }
}

/// Solve the 3D frequency-domain curl-curl Maxwell vector FEM problem on `mesh`.
pub fn solve_maxwell_fem<M>(
    mesh: &TetMesh3D,
    cfg: &MaxwellFemConfig,
    material_for_tet: M,
    boundary_bcs: &[BoundaryFaceBc],
) -> Result<MaxwellFemSolution, String>
where
    M: Fn(usize, u32, [f64; 3]) -> EmMaterial,
{
    if !cfg.freq_hz.is_finite() || cfg.freq_hz <= 0.0 {
        return Err("frequency must be finite and positive".to_string());
    }
    let omega = 2.0 * PI * cfg.freq_hz;
    let k0 = omega / C0;
    let k0_sq = k0 * k0;

    let dof_map = NedelecDofMap::build(mesh, cfg.order);
    let n_dofs = dof_map.num_dofs;

    // Identify PEC Dirichlet DOFs and PEC boundary vertices
    let mut is_pec_dof = vec![false; n_dofs];
    let mut is_boundary_vertex = vec![false; mesh.vertices.len()];
    for bc in boundary_bcs {
        for &v in &bc.vertices {
            is_boundary_vertex[v] = true;
        }
        if matches!(bc.bc, FaceBoundaryCondition::Pec) {
            for d in dof_map.face_dofs(bc.vertices) {
                is_pec_dof[d] = true;
            }
        }
    }

    let mut a_bld = ComplexSparseBuilder::new(n_dofs);
    let mut m_sl_bld = if cfg.solver == FemLinearSolver::ShiftedLaplacianGmres {
        Some(ComplexSparseBuilder::new(n_dofs))
    } else {
        None
    };
    let mut m_eps_bld = ComplexSparseBuilder::new(n_dofs);
    let mut rhs = vec![C64::zero(); n_dofs];

    // Precompute per-tet material properties for assembly and post-processing loss calculation
    let mut tet_mats = Vec::with_capacity(mesh.tetrahedra.len());
    for (ti, &t) in mesh.tetrahedra.iter().enumerate() {
        let p = [
            mesh.vertices[t[0]],
            mesh.vertices[t[1]],
            mesh.vertices[t[2]],
            mesh.vertices[t[3]],
        ];
        let cent = [
            0.25 * (p[0][0] + p[1][0] + p[2][0] + p[3][0]),
            0.25 * (p[0][1] + p[1][1] + p[2][1] + p[3][1]),
            0.25 * (p[0][2] + p[1][2] + p[2][2] + p[3][2]),
        ];
        let mat = material_for_tet(ti, mesh.region_ids[ti], cent);
        tet_mats.push(mat);

        let inv_mu = mat.inv_mu_tensor_diag();
        let eps_eff = mat.eps_eff_tensor_diag(omega);
        let (dofs, signs) = dof_map.tet_dofs(t);
        let sl_shift = C64::new(1.0, -cfg.shifted_laplacian_beta);

        match cfg.order {
            ElementOrder::FirstOrder => {
                let (s_e, m_e) = tet_nedelec_order1_matrices(p, inv_mu, eps_eff);
                for a in 0..6 {
                    let da = dofs[a];
                    let sa = signs[a];
                    for b in 0..6 {
                        let db = dofs[b];
                        let sgn = sa * signs[b];
                        let m_ab = m_e[a][b].scale(sgn);
                        m_eps_bld.add(da, db, m_ab);
                        if is_pec_dof[da] || is_pec_dof[db] {
                            continue;
                        }
                        let s_ab = s_e[a][b].scale(sgn);
                        let val = s_ab.sub(m_ab.scale(k0_sq));
                        a_bld.add(da, db, val);
                        if let Some(ref mut sl) = m_sl_bld {
                            let sl_val = s_ab.sub(m_ab.mul(sl_shift).scale(k0_sq));
                            sl.add(da, db, sl_val);
                        }
                    }
                }
            }
            ElementOrder::SecondOrder => {
                let (s_e, m_e) = tet_nedelec_order2_matrices(t, p, inv_mu, eps_eff);
                for a in 0..20 {
                    let da = dofs[a];
                    let sa = signs[a];
                    for b in 0..20 {
                        let db = dofs[b];
                        let sgn = sa * signs[b];
                        let m_ab = m_e[a][b].scale(sgn);
                        m_eps_bld.add(da, db, m_ab);
                        if is_pec_dof[da] || is_pec_dof[db] {
                            continue;
                        }
                        let s_ab = s_e[a][b].scale(sgn);
                        let val = s_ab.sub(m_ab.scale(k0_sq));
                        a_bld.add(da, db, val);
                        if let Some(ref mut sl) = m_sl_bld {
                            let sl_val = s_ab.sub(m_ab.mul(sl_shift).scale(k0_sq));
                            sl.add(da, db, sl_val);
                        }
                    }
                }
            }
        }
    }

    // Assemble surface impedance & port boundary terms
    let tri_q = tri_quad_deg5();
    for bc in boundary_bcs {
        match &bc.bc {
            FaceBoundaryCondition::Pec | FaceBoundaryCondition::Pmc => {}
            FaceBoundaryCondition::SurfaceImpedance { z_s_ohm } => {
                let ts = canon_face(bc.vertices[0], bc.vertices[1], bc.vertices[2]);
                let pts = [
                    mesh.vertices[ts[0]],
                    mesh.vertices[ts[1]],
                    mesh.vertices[ts[2]],
                ];
                let (gs, area) = tri_surface_gradients(pts);
                let coeff = C64::new(0.0, omega * MU0).div(*z_s_ohm);
                for (lam, w) in tri_q {
                    let aw = area * w;
                    let (dofs, vecs) = face_basis_at(ts, &gs, lam, &dof_map);
                    for a in 0..dofs.len() {
                        if is_pec_dof[dofs[a]] {
                            continue;
                        }
                        for b in 0..dofs.len() {
                            if is_pec_dof[dofs[b]] {
                                continue;
                            }
                            let v = coeff.scale(dot3(vecs[a], vecs[b]) * aw);
                            a_bld.add(dofs[a], dofs[b], v);
                            if let Some(ref mut sl) = m_sl_bld {
                                sl.add(dofs[a], dofs[b], v);
                            }
                        }
                    }
                }
            }
            FaceBoundaryCondition::Port { y_port, e_inc, .. } => {
                let ts = canon_face(bc.vertices[0], bc.vertices[1], bc.vertices[2]);
                let pts = [
                    mesh.vertices[ts[0]],
                    mesh.vertices[ts[1]],
                    mesh.vertices[ts[2]],
                ];
                let (gs, area) = tri_surface_gradients(pts);
                let j_wmu_y = C64::new(0.0, omega * MU0).mul(*y_port);
                let two_j_wmu_y = j_wmu_y.scale(2.0);
                for (lam, w) in tri_q {
                    let aw = area * w;
                    let pos = [
                        lam[0] * pts[0][0] + lam[1] * pts[1][0] + lam[2] * pts[2][0],
                        lam[0] * pts[0][1] + lam[1] * pts[1][1] + lam[2] * pts[2][1],
                        lam[0] * pts[0][2] + lam[1] * pts[1][2] + lam[2] * pts[2][2],
                    ];
                    let e_inc_pt = e_inc.eval(pos);
                    let (dofs, vecs) = face_basis_at(ts, &gs, lam, &dof_map);
                    for a in 0..dofs.len() {
                        if is_pec_dof[dofs[a]] {
                            continue;
                        }
                        // RHS port excitation: +2*j*omega*mu_0*Y_p * int (N_a . E_inc) dS
                        let dot_inc = C64::new(
                            vecs[a][0] * e_inc_pt[0].re
                                + vecs[a][1] * e_inc_pt[1].re
                                + vecs[a][2] * e_inc_pt[2].re,
                            vecs[a][0] * e_inc_pt[0].im
                                + vecs[a][1] * e_inc_pt[1].im
                                + vecs[a][2] * e_inc_pt[2].im,
                        );
                        rhs[dofs[a]] = rhs[dofs[a]].add(two_j_wmu_y.mul(dot_inc).scale(aw));

                        for b in 0..dofs.len() {
                            if is_pec_dof[dofs[b]] {
                                continue;
                            }
                            let v = j_wmu_y.scale(dot3(vecs[a], vecs[b]) * aw);
                            a_bld.add(dofs[a], dofs[b], v);
                            if let Some(ref mut sl) = m_sl_bld {
                                sl.add(dofs[a], dofs[b], v);
                            }
                        }
                    }
                }
            }
        }
    }

    // Set PEC Dirichlet rows to exact identity
    for (d, &pec) in is_pec_dof.iter().enumerate() {
        if pec {
            a_bld.add(d, d, C64::one());
            if let Some(ref mut sl) = m_sl_bld {
                sl.add(d, d, C64::one());
            }
            rhs[d] = C64::zero();
        }
    }

    let a_csc = a_bld.to_csc();
    let (e_dofs, solver_iters, lin_res) = match cfg.solver {
        FemLinearSolver::DirectLu => {
            let lu = ComplexSparseLu::factorize(&a_csc)?;
            let sol = lu.solve(&rhs);
            let ax = a_csc.matvec(&sol);
            let mut num = 0.0_f64;
            let mut den = 0.0_f64;
            for (r, b) in ax.iter().zip(rhs.iter()) {
                num += r.sub(*b).norm_sq();
                den += b.norm_sq();
            }
            (sol, 1usize, (num / den.max(1e-30)).sqrt())
        }
        FemLinearSolver::ShiftedLaplacianGmres => {
            let sl_csc = m_sl_bld.expect("sl builder").to_csc();
            let precond = ComplexSparseLu::factorize(&sl_csc)?;
            let a_csr = a_csc.to_csr_soa();
            solve_shifted_laplacian_gmres(
                &a_csr,
                &precond,
                &rhs,
                cfg.gmres_max_iters,
                cfg.gmres_tol,
            )?
        }
    };

    // 1. Weak discrete divergence-free check on interior vertices: (G^T * M_eps * E)_v == 0
    let m_eps_csc = m_eps_bld.to_csc();
    let me = m_eps_csc.matvec(&e_dofs);
    let me_norm = me
        .iter()
        .map(|c| c.norm_sq())
        .sum::<f64>()
        .sqrt()
        .max(1e-30);
    let mut div_node = vec![C64::zero(); mesh.vertices.len()];
    // For edge e = (u < v), discrete gradient G has G[e, v] = +1, G[e, u] = -1
    for (eid, &(u, v)) in dof_map.edges.iter().enumerate() {
        div_node[v] = div_node[v].add(me[eid]);
        div_node[u] = div_node[u].sub(me[eid]);
    }
    let mut max_div = 0.0_f64;
    for (v, &val) in div_node.iter().enumerate() {
        if !is_boundary_vertex[v] {
            max_div = max_div.max(val.abs());
        }
    }
    let discrete_div_residual = max_div / me_norm;

    // 2. Poynting power balance: Re(P_in) = Re(P_out) + P_loss
    // Volume loss from imaginary parts of (S_e - k0^2 M_e):
    //   P_vol = (1 / (2*omega*mu_0)) * Im(E^H * (S - k0^2 M) * E)
    // Wait: check sign! In weak form, A_vol = S - k0^2 M_eps, where M_eps has -j*sigma/(omega*eps_0),
    // so -k0^2 * M_eps has +j * omega * mu_0 * sigma -> Im(E^H * A_vol * E) / (2 * omega * mu_0) = +1/2 int sigma |E|^2 dV >= 0!
    let mut p_loss_w = 0.0_f64;
    for (ti, &t) in mesh.tetrahedra.iter().enumerate() {
        let mat = tet_mats[ti];
        let has_vol_loss = mat.sigma_s_per_m > 0.0 || mat.pml_s.iter().any(|s| s.im.abs() > 0.0);
        if !has_vol_loss {
            continue;
        }
        let p = [
            mesh.vertices[t[0]],
            mesh.vertices[t[1]],
            mesh.vertices[t[2]],
            mesh.vertices[t[3]],
        ];
        let inv_mu = mat.inv_mu_tensor_diag();
        let eps_eff = mat.eps_eff_tensor_diag(omega);
        let (dofs, signs) = dof_map.tet_dofs(t);
        let mut quad_im = 0.0_f64;
        match cfg.order {
            ElementOrder::FirstOrder => {
                let (s_e, m_e) = tet_nedelec_order1_matrices(p, inv_mu, eps_eff);
                for a in 0..6 {
                    let ea_conj = e_dofs[dofs[a]].conj().scale(signs[a]);
                    for b in 0..6 {
                        let eb = e_dofs[dofs[b]].scale(signs[b]);
                        let ab = s_e[a][b].sub(m_e[a][b].scale(k0_sq));
                        quad_im += ea_conj.mul(ab).mul(eb).im;
                    }
                }
            }
            ElementOrder::SecondOrder => {
                let (s_e, m_e) = tet_nedelec_order2_matrices(t, p, inv_mu, eps_eff);
                for a in 0..20 {
                    let ea_conj = e_dofs[dofs[a]].conj().scale(signs[a]);
                    for b in 0..20 {
                        let eb = e_dofs[dofs[b]].scale(signs[b]);
                        let ab = s_e[a][b].sub(m_e[a][b].scale(k0_sq));
                        quad_im += ea_conj.mul(ab).mul(eb).im;
                    }
                }
            }
        }
        p_loss_w += quad_im / (2.0 * omega * MU0);
    }

    let mut p_in_w = 0.0_f64;
    let mut p_out_w = 0.0_f64;
    for bc in boundary_bcs {
        match &bc.bc {
            FaceBoundaryCondition::Pec | FaceBoundaryCondition::Pmc => {}
            FaceBoundaryCondition::SurfaceImpedance { z_s_ohm } => {
                let ts = canon_face(bc.vertices[0], bc.vertices[1], bc.vertices[2]);
                let pts = [
                    mesh.vertices[ts[0]],
                    mesh.vertices[ts[1]],
                    mesh.vertices[ts[2]],
                ];
                let (_, area) = tri_surface_gradients(pts);
                let g_wall = C64::one().div(*z_s_ohm).re;
                for (lam, w) in tri_q {
                    let e = eval_face_from_dofs(mesh, &dof_map, &e_dofs, ts, lam);
                    let e2 = e[0].norm_sq() + e[1].norm_sq() + e[2].norm_sq();
                    p_loss_w += 0.5 * g_wall * e2 * area * w;
                }
            }
            FaceBoundaryCondition::Port { y_port, e_inc, .. } => {
                let ts = canon_face(bc.vertices[0], bc.vertices[1], bc.vertices[2]);
                let pts = [
                    mesh.vertices[ts[0]],
                    mesh.vertices[ts[1]],
                    mesh.vertices[ts[2]],
                ];
                let (_, area) = tri_surface_gradients(pts);
                let g_p = y_port.re;
                let has_inc = e_inc.is_active();
                for (lam, w) in tri_q {
                    let aw = area * w;
                    let pos = [
                        lam[0] * pts[0][0] + lam[1] * pts[1][0] + lam[2] * pts[2][0],
                        lam[0] * pts[0][1] + lam[1] * pts[1][1] + lam[2] * pts[2][1],
                        lam[0] * pts[0][2] + lam[1] * pts[1][2] + lam[2] * pts[2][2],
                    ];
                    let e_inc_pt = e_inc.eval(pos);
                    let e = eval_face_from_dofs(mesh, &dof_map, &e_dofs, ts, lam);
                    if has_inc {
                        let e_inc2 =
                            e_inc_pt[0].norm_sq() + e_inc_pt[1].norm_sq() + e_inc_pt[2].norm_sq();
                        let e_ref = [
                            e[0].sub(e_inc_pt[0]),
                            e[1].sub(e_inc_pt[1]),
                            e[2].sub(e_inc_pt[2]),
                        ];
                        let e_ref2 = e_ref[0].norm_sq() + e_ref[1].norm_sq() + e_ref[2].norm_sq();
                        p_in_w += 0.5 * g_p * e_inc2 * aw;
                        p_out_w += 0.5 * g_p * e_ref2 * aw;
                    } else {
                        let e2 = e[0].norm_sq() + e[1].norm_sq() + e[2].norm_sq();
                        p_out_w += 0.5 * g_p * e2 * aw;
                    }
                }
            }
        }
    }
    let poynting_rel_error = if p_in_w.abs() > 1e-30 {
        (p_in_w - (p_out_w + p_loss_w)).abs() / p_in_w.abs()
    } else {
        0.0
    };

    Ok(MaxwellFemSolution {
        dof_map,
        e_dofs,
        solver_iterations: solver_iters,
        linear_residual_rel: lin_res,
        discrete_div_residual,
        p_in_w,
        p_out_w,
        p_loss_w,
        poynting_rel_error,
    })
}

fn eval_face_from_dofs(
    mesh: &TetMesh3D,
    dof_map: &NedelecDofMap,
    e_dofs: &[C64],
    ts: [usize; 3],
    lam: [f64; 3],
) -> [C64; 3] {
    let pts = [
        mesh.vertices[ts[0]],
        mesh.vertices[ts[1]],
        mesh.vertices[ts[2]],
    ];
    let (gs, _) = tri_surface_gradients(pts);
    let (dofs, vecs) = face_basis_at(ts, &gs, lam, dof_map);
    let mut e = [C64::zero(); 3];
    for (&d, v) in dofs.iter().zip(vecs.iter()) {
        let coef = e_dofs[d];
        e[0] = e[0].add(coef.scale(v[0]));
        e[1] = e[1].add(coef.scale(v[1]));
        e[2] = e[2].add(coef.scale(v[2]));
    }
    e
}

/// Extract the lowest physical curl-curl eigenfrequency `f_c` (Hz) of a lossless PEC/PMC structure
/// via shifted inverse iteration `(S - k_shift^2 M) x_{k+1} = M x_k` on Nedelec H(curl) elements.
pub fn solve_curl_curl_cutoff_hz(
    mesh: &TetMesh3D,
    order: ElementOrder,
    pec_faces: &[[usize; 3]],
    f_guess_hz: f64,
    eps_r: f64,
    mu_r: f64,
) -> Result<f64, String> {
    let dof_map = NedelecDofMap::build(mesh, order);
    let n_dofs = dof_map.num_dofs;
    let mut is_pec = vec![false; n_dofs];
    for &f in pec_faces {
        for d in dof_map.face_dofs(f) {
            is_pec[d] = true;
        }
    }

    let k_shift = 2.0 * PI * f_guess_hz / C0;
    let sigma = k_shift * k_shift;
    let inv_mu = [C64::new(1.0 / mu_r, 0.0); 3];
    let eps_t = [C64::new(eps_r, 0.0); 3];

    let mut s_bld = ComplexSparseBuilder::new(n_dofs);
    let mut m_bld = ComplexSparseBuilder::new(n_dofs);
    let mut a_bld = ComplexSparseBuilder::new(n_dofs);

    for &t in &mesh.tetrahedra {
        let p = [
            mesh.vertices[t[0]],
            mesh.vertices[t[1]],
            mesh.vertices[t[2]],
            mesh.vertices[t[3]],
        ];
        let (dofs, signs) = dof_map.tet_dofs(t);
        match order {
            ElementOrder::FirstOrder => {
                let (s_e, m_e) = tet_nedelec_order1_matrices(p, inv_mu, eps_t);
                for a in 0..6 {
                    let da = dofs[a];
                    if is_pec[da] {
                        continue;
                    }
                    for b in 0..6 {
                        let db = dofs[b];
                        if is_pec[db] {
                            continue;
                        }
                        let sgn = signs[a] * signs[b];
                        let sv = s_e[a][b].scale(sgn);
                        let mv = m_e[a][b].scale(sgn);
                        s_bld.add(da, db, sv);
                        m_bld.add(da, db, mv);
                        a_bld.add(da, db, sv.sub(mv.scale(sigma)));
                    }
                }
            }
            ElementOrder::SecondOrder => {
                let (s_e, m_e) = tet_nedelec_order2_matrices(t, p, inv_mu, eps_t);
                for a in 0..20 {
                    let da = dofs[a];
                    if is_pec[da] {
                        continue;
                    }
                    for b in 0..20 {
                        let db = dofs[b];
                        if is_pec[db] {
                            continue;
                        }
                        let sgn = signs[a] * signs[b];
                        let sv = s_e[a][b].scale(sgn);
                        let mv = m_e[a][b].scale(sgn);
                        s_bld.add(da, db, sv);
                        m_bld.add(da, db, mv);
                        a_bld.add(da, db, sv.sub(mv.scale(sigma)));
                    }
                }
            }
        }
    }
    for (d, &pec) in is_pec.iter().enumerate() {
        if pec {
            a_bld.add(d, d, C64::one());
        }
    }

    let s_csc = s_bld.to_csc();
    let m_csc = m_bld.to_csc();
    let lu = ComplexSparseLu::factorize(&a_bld.to_csc())?;

    // Deterministic non-zero initial vector on free DOFs
    let mut x: Vec<C64> = (0..n_dofs)
        .map(|i| {
            if is_pec[i] {
                C64::zero()
            } else {
                C64::new(1.0 + 0.1 * ((i as f64) * 0.7).sin(), 0.0)
            }
        })
        .collect();

    let mut k0_sq = sigma;
    for _ in 0..20 {
        let mx = m_csc.matvec(&x);
        let y = lu.solve(&mx);
        let norm = y.iter().map(|c| c.norm_sq()).sum::<f64>().sqrt();
        if norm <= 1e-30 {
            return Err("Eigenmode inverse iteration collapsed to zero".to_string());
        }
        for (xi, &yi) in x.iter_mut().zip(y.iter()) {
            *xi = yi.scale(1.0 / norm);
        }
        let sx = s_csc.matvec(&x);
        let mx2 = m_csc.matvec(&x);
        let num: f64 = x
            .iter()
            .zip(sx.iter())
            .map(|(a, b)| a.conj().mul(*b).re)
            .sum();
        let den: f64 = x
            .iter()
            .zip(mx2.iter())
            .map(|(a, b)| a.conj().mul(*b).re)
            .sum();
        if den <= 1e-30 {
            return Err("Eigenmode Rayleigh quotient denominator is zero".to_string());
        }
        k0_sq = num / den;
    }

    if k0_sq <= 0.0 || !k0_sq.is_finite() {
        return Err(format!("Non-physical cutoff eigenvalue k0^2 = {k0_sq}"));
    }
    Ok(C0 * k0_sq.sqrt() / (2.0 * PI))
}

/// Build a structured watertight 3D tetrahedral mesh on `[0, lx] x [0, ly] x [0, lz]`
/// using Kuhn's 6-tet-per-brick decomposition (`det J > 0` on 100% of tets, zero hanging nodes).
pub fn build_rectangular_box_tet_mesh(
    nx: usize,
    ny: usize,
    nz: usize,
    lx: f64,
    ly: f64,
    lz: f64,
) -> TetMesh3D {
    let vx = nx + 1;
    let vy = ny + 1;
    let vz = nz + 1;
    let mut vertices = Vec::with_capacity(vx * vy * vz);
    for k in 0..vz {
        let z = lz * (k as f64) / (nz as f64);
        for j in 0..vy {
            let y = ly * (j as f64) / (ny as f64);
            for i in 0..vx {
                let x = lx * (i as f64) / (nx as f64);
                vertices.push([x, y, z]);
            }
        }
    }
    let idx = |i: usize, j: usize, k: usize| (k * vy + j) * vx + i;

    let mut tetrahedra = Vec::with_capacity(nx * ny * nz * 6);
    for k in 0..nz {
        for j in 0..ny {
            for i in 0..nx {
                let v000 = idx(i, j, k);
                let v100 = idx(i + 1, j, k);
                let v010 = idx(i, j + 1, k);
                let v110 = idx(i + 1, j + 1, k);
                let v001 = idx(i, j, k + 1);
                let v101 = idx(i + 1, j, k + 1);
                let v011 = idx(i, j + 1, k + 1);
                let v111 = idx(i + 1, j + 1, k + 1);

                // 6 Kuhn tetrahedra with strictly positive orient3d and matching face diagonals
                tetrahedra.push([v000, v100, v110, v111]);
                tetrahedra.push([v000, v100, v111, v101]);
                tetrahedra.push([v000, v010, v111, v110]);
                tetrahedra.push([v000, v010, v011, v111]);
                tetrahedra.push([v000, v001, v101, v111]);
                tetrahedra.push([v000, v001, v111, v011]);
            }
        }
    }
    let region_ids = vec![1u32; tetrahedra.len()];
    TetMesh3D {
        vertices,
        tetrahedra,
        region_ids,
    }
}

/// Extract all exterior boundary faces of a `TetMesh3D` along with their face centroids.
pub fn extract_boundary_faces(mesh: &TetMesh3D) -> Vec<([usize; 3], [f64; 3])> {
    let mut counts: HashMap<[usize; 3], usize> = HashMap::new();
    for &t in &mesh.tetrahedra {
        for &[a, b, c] in &TET_LOCAL_FACES {
            *counts.entry(canon_face(t[a], t[b], t[c])).or_insert(0) += 1;
        }
    }
    let mut out = Vec::new();
    for (f, c) in counts {
        if c == 1 {
            let p0 = mesh.vertices[f[0]];
            let p1 = mesh.vertices[f[1]];
            let p2 = mesh.vertices[f[2]];
            let cent = [
                (p0[0] + p1[0] + p2[0]) / 3.0,
                (p0[1] + p1[1] + p2[1]) / 3.0,
                (p0[2] + p1[2] + p2[2]) / 3.0,
            ];
            out.push((f, cent));
        }
    }
    out
}

/// Project the tangential E-field onto the TE10 mode `sin(pi*x/a) * y_hat` over a port face list,
/// returning the complex modal amplitude `V_mode = int (E_t . e_10) dS / int |e_10|^2 dS`.
pub fn extract_te10_modal_amplitude(
    mesh: &TetMesh3D,
    sol: &MaxwellFemSolution,
    port_faces: &[[usize; 3]],
    width_a: f64,
) -> C64 {
    let tri_q = tri_quad_deg5();
    let mut num = C64::zero();
    let mut den = 0.0_f64;
    for &f in port_faces {
        let ts = canon_face(f[0], f[1], f[2]);
        let pts = [
            mesh.vertices[ts[0]],
            mesh.vertices[ts[1]],
            mesh.vertices[ts[2]],
        ];
        let (_, area) = tri_surface_gradients(pts);
        for (lam, w) in tri_q {
            let x = lam[0] * pts[0][0] + lam[1] * pts[1][0] + lam[2] * pts[2][0];
            let mode_y = (PI * x / width_a).sin();
            let e = sol.eval_face_field(mesh, ts, lam);
            let aw = area * w;
            num = num.add(e[1].scale(mode_y * aw));
            den += mode_y * mode_y * aw;
        }
    }
    num.scale(1.0 / den.max(1e-30))
}
