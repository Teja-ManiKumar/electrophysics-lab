//! TODO V3-027 — 3D Electromagnetic Eigenmode Solver.
//!
//! Solves the generalized sparse Hermitian curl-curl eigenproblem on 1st- or 2nd-order
//! Nedelec H(curl) tetrahedral elements:
//!   `S * e = k0^2 * T * e`
//! where:
//!   `S_mn = int_Omega mu_r^{-1} (curl N_m) . (curl N_n) dV`
//!   `T_mn = int_Omega eps_r N_m . N_n dV`
//!
//! Features:
//! - Explicit static gradient nullspace (`grad phi`, `k0 = 0`) projection via the exact
//!   discrete gradient operator `G` and sparse scalar weighted-Laplacian `L_T = G^T T G`,
//!   eliminating all spurious zero modes.
//! - Block Shift-Invert Thick-Restart Lanczos (Krylov-Schur equivalent) near target shift
//!   `sigma = (2*pi*f_target / c)^2`, capturing exact 2-fold and 3-fold degenerate multiplicities
//!   and guaranteeing T-orthonormality `e_i^H T e_j = delta_ij` to `< 1e-10`.
//! - Perturbative conductor wall loss + volumetric dielectric loss unloaded quality factor
//!   `Q_u = omega * U_stored / P_loss` and per-tetrahedron electric/magnetic energy participation fractions.

use crate::fem_maxwell::{
    canon_edge, canon_face, cross3, dot3, eval_nedelec_order2_at, leontovich_surface_impedance,
    sub3, tet_barycentric_gradients, tet_nedelec_order1_matrices, tet_nedelec_order2_matrices,
    tri_quad_deg5, tri_surface_gradients, ComplexSparseBuilder, ComplexSparseCsc, ComplexSparseLu,
    ElementOrder, NedelecDofMap, C0, C64, EPS0, MU0, TET_LOCAL_EDGES, TET_LOCAL_FACES,
};
use crate::mesh::TetMesh3D;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::f64::consts::PI;

/// Material parameters for each tetrahedron in a 3D EM eigenmode solve.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EigenmodeMaterial {
    pub eps_r: f64,
    pub mu_r: f64,
    /// Optional bulk Ohmic conductivity `sigma` (S/m) for dielectric loss perturbation.
    pub sigma_s_per_m: f64,
    /// Optional dielectric loss tangent `tan(delta)` for dielectric loss perturbation.
    pub tan_delta: f64,
}

impl EigenmodeMaterial {
    pub fn vacuum() -> Self {
        Self {
            eps_r: 1.0,
            mu_r: 1.0,
            sigma_s_per_m: 0.0,
            tan_delta: 0.0,
        }
    }

    pub fn lossless(eps_r: f64, mu_r: f64) -> Self {
        Self {
            eps_r,
            mu_r,
            sigma_s_per_m: 0.0,
            tan_delta: 0.0,
        }
    }

    pub fn lossy_dielectric(eps_r: f64, mu_r: f64, tan_delta: f64, sigma_s_per_m: f64) -> Self {
        Self {
            eps_r,
            mu_r,
            sigma_s_per_m,
            tan_delta,
        }
    }
}

/// Configuration for the 3D Shift-Invert Nedelec EM eigenmode solver.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EigenmodeConfig {
    /// Number of lowest physical eigenmodes to compute around `f_target_hz`.
    pub num_modes: usize,
    /// Target shift frequency `f_target` (Hz); shift `sigma = (2*pi*f_target / c)^2`.
    pub f_target_hz: f64,
    pub order: ElementOrder,
    /// Krylov block width (>= max expected degeneracy multiplicity; default 4).
    pub block_size: usize,
    /// Maximum Krylov subspace dimension before thick restart.
    pub max_subspace_dim: usize,
    /// Maximum number of thick restarts.
    pub max_restarts: usize,
    /// Relative generalized eigenproblem residual tolerance.
    pub tol: f64,
    /// Optional finite wall conductivity `sigma_wall` (S/m) on PEC faces for perturbative `Q_c`.
    /// `None` treats PEC walls as ideal lossless superconductors (`P_cond = 0`).
    pub wall_sigma_s_per_m: Option<f64>,
    /// Relative permeability of the conductor walls (default 1.0).
    pub wall_mu_r: f64,
}

impl EigenmodeConfig {
    pub fn new(num_modes: usize, f_target_hz: f64) -> Self {
        Self {
            num_modes,
            f_target_hz,
            order: ElementOrder::SecondOrder,
            block_size: 4,
            max_subspace_dim: (num_modes + 20).max(28),
            max_restarts: 25,
            tol: 1e-10,
            wall_sigma_s_per_m: None,
            wall_mu_r: 1.0,
        }
    }
}

/// Complete physical characterization of a single converged 3D resonant eigenmode.
#[derive(Debug, Clone)]
pub struct EigenmodeResult {
    pub freq_hz: f64,
    pub k0_rad_per_m: f64,
    pub residual_rel: f64,
    pub grad_nullspace_residual: f64,
    /// Full global Nedelec H(curl) DOF vector (zeros on PEC DOFs), T-normalized (`e^H T e = 1`).
    pub e_dofs: Vec<C64>,
    /// Time-averaged stored electric energy `U_e` (J).
    pub u_electric_j: f64,
    /// Time-averaged stored magnetic energy `U_m` (J).
    pub u_magnetic_j: f64,
    /// Total stored energy `U_stored = U_e + U_m` (J).
    pub u_stored_j: f64,
    /// Volumetric dielectric dissipated power `P_diel` (W).
    pub p_loss_dielectric_w: f64,
    /// Perturbative PEC conductor wall dissipated power `P_cond` (W).
    pub p_loss_conductor_w: f64,
    /// Total dissipated power `P_loss = P_diel + P_cond` (W).
    pub p_loss_total_w: f64,
    /// Dielectric quality factor `Q_d = omega * U_stored / P_diel` (`f64::INFINITY` if lossless).
    pub q_dielectric: f64,
    /// Conductor quality factor `Q_c = omega * U_stored / P_cond` (`f64::INFINITY` if ideal PEC).
    pub q_conductor: f64,
    /// Unloaded quality factor `Q_u = omega * U_stored / P_loss` (`f64::INFINITY` if lossless).
    pub q_unloaded: f64,
    /// Per-tetrahedron electric energy participation fraction `U_{e,K} / U_e` (sums to 1.0).
    pub electric_participation: Vec<f64>,
    /// Per-tetrahedron magnetic energy participation fraction `U_{m,K} / U_m` (sums to 1.0).
    pub magnetic_participation: Vec<f64>,
}

/// Full spectrum and physical invariant diagnostics returned by `solve_em_eigenmodes`.
#[derive(Debug, Clone)]
pub struct EigenmodeSpectrum {
    pub dof_map: NedelecDofMap,
    pub modes: Vec<EigenmodeResult>,
    pub restarts: usize,
    /// Maximum deviation `max_{i,j} |e_i^H T e_j - delta_ij|`.
    pub max_t_orthogonality_error: f64,
    /// Maximum discrete gradient nullspace projection leak `max_i ||G^T T e_i|| / ||T e_i||`.
    pub max_nullspace_residual: f64,
    /// Dimension of the projected static gradient nullspace `dim(range(G))`.
    pub num_projected_gradient_dofs: usize,
}

/// Compact sparse real-valued discrete gradient matrix `G` (rows = free curl-curl DOFs, cols = scalar DOFs).
struct DiscreteGradient {
    n_free: usize,
    n_grad: usize,
    /// Columns of `G`: `cols[col]` lists `(free_row, +1.0 or -1.0)`.
    cols: Vec<Vec<(usize, f64)>>,
}

impl DiscreteGradient {
    /// Compute `y = G * phi` (`y.len() == n_free`).
    fn apply(&self, phi: &[C64]) -> Vec<C64> {
        let mut y = vec![C64::zero(); self.n_free];
        for (col, entries) in self.cols.iter().enumerate() {
            let pc = phi[col];
            if pc.norm_sq() == 0.0 {
                continue;
            }
            for &(r, sgn) in entries {
                y[r] = y[r].add(pc.scale(sgn));
            }
        }
        y
    }

    /// Compute `z = G^T * v` (`z.len() == n_grad`).
    fn apply_transpose(&self, v: &[C64]) -> Vec<C64> {
        let mut z = vec![C64::zero(); self.n_grad];
        for (col, entries) in self.cols.iter().enumerate() {
            let mut acc = C64::zero();
            for &(r, sgn) in entries {
                acc = acc.add(v[r].scale(sgn));
            }
            z[col] = acc;
        }
        z
    }

    /// Assemble sparse scalar weighted-Laplacian `L_T = G^T * T * G`.
    fn assemble_weighted_laplacian(&self, t_csc: &ComplexSparseCsc) -> ComplexSparseCsc {
        let mut bld = ComplexSparseBuilder::new(self.n_grad);
        // Build reverse map from free_row -> list of (grad_col, sgn) for O(nnz) sparse product
        let mut row_to_grad: Vec<Vec<(usize, f64)>> = vec![Vec::new(); self.n_free];
        for (g_col, entries) in self.cols.iter().enumerate() {
            for &(r, sgn) in entries {
                row_to_grad[r].push((g_col, sgn));
            }
        }
        for (col_j, entries_j) in self.cols.iter().enumerate() {
            for &(r_b, sgn_b) in entries_j {
                for idx in t_csc.col_ptr[r_b]..t_csc.col_ptr[r_b + 1] {
                    let r_a = t_csc.row_idx[idx];
                    let t_ab = t_csc.values[idx];
                    for &(col_i, sgn_a) in &row_to_grad[r_a] {
                        bld.add(col_i, col_j, t_ab.scale(sgn_a * sgn_b));
                    }
                }
            }
        }
        bld.to_csc()
    }
}

#[inline]
fn inner_conj(u: &[C64], v: &[C64]) -> C64 {
    let mut acc = C64::zero();
    for (ui, vi) in u.iter().zip(v.iter()) {
        acc = acc.add(ui.conj().mul(*vi));
    }
    acc
}

#[inline]
fn vec_norm2(u: &[C64]) -> f64 {
    u.iter().map(|c| c.norm_sq()).sum::<f64>().sqrt()
}

/// Two-pass T-inner-product Modified Gram-Schmidt orthonormalization of `v` against `basis`.
fn t_orthonormalize(
    basis: &[Vec<C64>],
    t_basis: &[Vec<C64>],
    t_csc: &ComplexSparseCsc,
    mut v: Vec<C64>,
) -> Option<(Vec<C64>, Vec<C64>)> {
    for _ in 0..2 {
        for (q, tq) in basis.iter().zip(t_basis.iter()) {
            // <q, v>_T = q^H T v = (T q)^H v (since T is Hermitian)
            let coeff = inner_conj(tq, &v);
            for (vi, &qi) in v.iter_mut().zip(q.iter()) {
                *vi = vi.sub(qi.mul(coeff));
            }
        }
    }
    let tv = t_csc.matvec(&v);
    let nrm_sq = inner_conj(&v, &tv).re;
    if nrm_sq <= 1e-24 || !nrm_sq.is_finite() {
        return None;
    }
    let inv = 1.0 / nrm_sq.sqrt();
    for vi in &mut v {
        *vi = vi.scale(inv);
    }
    let tv_norm: Vec<C64> = tv.into_iter().map(|c| c.scale(inv)).collect();
    Some((v, tv_norm))
}

/// Cyclic Jacobi eigensolver for a small dense `m x m` Hermitian matrix `H`.
/// Returns `(eigenvalues_real, eigenvectors_cols)` where `H * V[:, j] = eval[j] * V[:, j]`.
fn jacobi_hermitian_eigh(h_in: &[Vec<C64>]) -> (Vec<f64>, Vec<Vec<C64>>) {
    let m = h_in.len();
    let mut a = h_in.to_vec();
    let mut v = vec![vec![C64::zero(); m]; m];
    for (i, row) in v.iter_mut().enumerate() {
        row[i] = C64::one();
    }

    for _sweep in 0..40 {
        let mut max_off = 0.0_f64;
        for (p, row_p) in a.iter().enumerate() {
            for val in row_p.iter().skip(p + 1) {
                max_off = max_off.max(val.abs());
            }
        }
        if max_off < 1e-14 {
            break;
        }

        for p in 0..m {
            for q in (p + 1)..m {
                let apq = a[p][q];
                let r = apq.abs();
                if r < 1e-16 {
                    continue;
                }
                // Phase factor e^{j*phi} = apq / |apq| so e^{-j*phi} * apq = |apq| (real)
                let phase = apq.scale(1.0 / r);
                let phase_conj = phase.conj();

                let app = a[p][p].re;
                let aqq = a[q][q].re;
                let tau = (aqq - app) / (2.0 * r);
                let t = if tau >= 0.0 {
                    1.0 / (tau + (1.0 + tau * tau).sqrt())
                } else {
                    -1.0 / (-tau + (1.0 + tau * tau).sqrt())
                };
                let c = 1.0 / (1.0 + t * t).sqrt();
                let s = t * c;

                // Unitary rotation on (p, q):
                //   u_p' = c * u_p - s * phase_conj * u_q
                //   u_q' = s * phase * u_p + c * u_q
                let sp = phase.scale(s);
                let spc = phase_conj.scale(s);

                // Update off-diagonal rows/cols k != p, q
                for k in 0..m {
                    if k == p || k == q {
                        continue;
                    }
                    let akp = a[k][p];
                    let akq = a[k][q];
                    let new_kp = akp.scale(c).sub(akq.mul(spc));
                    let new_kq = akp.mul(sp).add(akq.scale(c));
                    a[k][p] = new_kp;
                    a[p][k] = new_kp.conj();
                    a[k][q] = new_kq;
                    a[q][k] = new_kq.conj();
                }

                a[p][p] = C64::new(app - t * r, 0.0);
                a[q][q] = C64::new(aqq + t * r, 0.0);
                a[p][q] = C64::zero();
                a[q][p] = C64::zero();

                // Accumulate eigenvectors (stored column-wise in v[row][col])
                for row_v in &mut v {
                    let vp = row_v[p];
                    let vq = row_v[q];
                    row_v[p] = vp.scale(c).sub(vq.mul(spc));
                    row_v[q] = vp.mul(sp).add(vq.scale(c));
                }
            }
        }
    }

    let evals: Vec<f64> = (0..m).map(|i| a[i][i].re).collect();
    let mut cols = vec![vec![C64::zero(); m]; m];
    for (r, row_v) in v.iter().enumerate() {
        for (c, &val) in row_v.iter().enumerate() {
            cols[c][r] = val;
        }
    }
    (evals, cols)
}

/// Deterministic xorshift64* PRNG for reproducible Krylov starting blocks across all platforms/WASM.
struct DetRng(u64);

impl DetRng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }
    fn next_f64(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        let bits = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        ((bits >> 11) as f64) * (1.0 / ((1u64 << 53) as f64)) * 2.0 - 1.0
    }
}

/// Solve for the `cfg.num_modes` lowest physical 3D electromagnetic eigenmodes near `cfg.f_target_hz`.
///
/// - `pec_faces` lists all Perfect Electric Conductor boundary triangles (`n x E = 0`).
///   Unlisted boundary faces default to Perfect Magnetic Conductor (`n x H = 0`, natural Neumann).
/// - `material_for_tet(tet_idx, region_id, centroid)` specifies per-tetrahedron `eps_r`, `mu_r`, and loss.
pub fn solve_em_eigenmodes<M>(
    mesh: &TetMesh3D,
    cfg: &EigenmodeConfig,
    pec_faces: &[[usize; 3]],
    material_for_tet: M,
) -> Result<EigenmodeSpectrum, String>
where
    M: Fn(usize, u32, [f64; 3]) -> EigenmodeMaterial,
{
    if cfg.num_modes == 0 {
        return Err("num_modes must be >= 1".to_string());
    }
    if !cfg.f_target_hz.is_finite() || cfg.f_target_hz <= 0.0 {
        return Err("f_target_hz must be finite and positive".to_string());
    }

    let dof_map = NedelecDofMap::build(mesh, cfg.order);
    let n_dofs = dof_map.num_dofs;
    let n_edges = dof_map.edges.len();

    // Mark PEC DOFs and PEC vertices
    let mut is_pec_dof = vec![false; n_dofs];
    let mut is_pec_vert = vec![false; mesh.vertices.len()];
    let mut pec_face_set: HashMap<[usize; 3], usize> = HashMap::new();
    for &f in pec_faces {
        let fc = canon_face(f[0], f[1], f[2]);
        pec_face_set.insert(fc, usize::MAX);
        for &v in &fc {
            is_pec_vert[v] = true;
        }
        for d in dof_map.face_dofs(fc) {
            is_pec_dof[d] = true;
        }
    }

    // Map each PEC boundary face to its owning tetrahedron (needed for conductor wall H_t quadrature)
    for (ti, &t) in mesh.tetrahedra.iter().enumerate() {
        for &[a, b, c] in &TET_LOCAL_FACES {
            let fc = canon_face(t[a], t[b], t[c]);
            if let Some(owner) = pec_face_set.get_mut(&fc) {
                *owner = ti;
            }
        }
    }

    let mut free_dofs = Vec::new();
    let mut dof_to_free = vec![usize::MAX; n_dofs];
    for (d, &pec) in is_pec_dof.iter().enumerate() {
        if !pec {
            dof_to_free[d] = free_dofs.len();
            free_dofs.push(d);
        }
    }
    let n_free = free_dofs.len();
    if n_free < cfg.num_modes {
        return Err(format!(
            "insufficient free DOFs ({n_free}) for {} requested eigenmodes",
            cfg.num_modes
        ));
    }

    let k_shift = 2.0 * PI * cfg.f_target_hz / C0;
    let sigma = k_shift * k_shift;

    let mut s_bld = ComplexSparseBuilder::new(n_free);
    let mut t_bld = ComplexSparseBuilder::new(n_free);
    let mut a_bld = ComplexSparseBuilder::new(n_free);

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
        if !mat.eps_r.is_finite() || mat.eps_r <= 0.0 || !mat.mu_r.is_finite() || mat.mu_r <= 0.0 {
            return Err(format!("non-physical material at tet {ti}"));
        }
        tet_mats.push(mat);

        let inv_mu = [C64::new(1.0 / mat.mu_r, 0.0); 3];
        let eps_t = [C64::new(mat.eps_r, 0.0); 3];
        let (dofs, signs) = dof_map.tet_dofs(t);

        match cfg.order {
            ElementOrder::FirstOrder => {
                let (s_e, m_e) = tet_nedelec_order1_matrices(p, inv_mu, eps_t);
                for a in 0..6 {
                    let fa = dof_to_free[dofs[a]];
                    if fa == usize::MAX {
                        continue;
                    }
                    for b in 0..6 {
                        let fb = dof_to_free[dofs[b]];
                        if fb == usize::MAX {
                            continue;
                        }
                        let sgn = signs[a] * signs[b];
                        let sv = s_e[a][b].scale(sgn);
                        let mv = m_e[a][b].scale(sgn);
                        s_bld.add(fa, fb, sv);
                        t_bld.add(fa, fb, mv);
                        a_bld.add(fa, fb, sv.sub(mv.scale(sigma)));
                    }
                }
            }
            ElementOrder::SecondOrder => {
                let (s_e, m_e) = tet_nedelec_order2_matrices(t, p, inv_mu, eps_t);
                for a in 0..20 {
                    let fa = dof_to_free[dofs[a]];
                    if fa == usize::MAX {
                        continue;
                    }
                    for b in 0..20 {
                        let fb = dof_to_free[dofs[b]];
                        if fb == usize::MAX {
                            continue;
                        }
                        let sgn = signs[a] * signs[b];
                        let sv = s_e[a][b].scale(sgn);
                        let mv = m_e[a][b].scale(sgn);
                        s_bld.add(fa, fb, sv);
                        t_bld.add(fa, fb, mv);
                        a_bld.add(fa, fb, sv.sub(mv.scale(sigma)));
                    }
                }
            }
        }
    }

    let s_csc = s_bld.to_csc();
    let t_csc = t_bld.to_csc();
    let a_lu = ComplexSparseLu::factorize(&a_bld.to_csc())?;

    // Build exact discrete gradient nullspace G on free DOFs:
    // - P1 nodal gradients for every non-PEC vertex (pin 1 vertex if no PEC faces exist)
    // - P2 edge-bubble gradients for every free 2nd-order edge-gradient DOF
    let mut free_verts: Vec<usize> = (0..mesh.vertices.len())
        .filter(|&v| !is_pec_vert[v])
        .collect();
    if pec_faces.is_empty() && !free_verts.is_empty() {
        free_verts.pop();
    }
    let mut vert_to_gcol = vec![usize::MAX; mesh.vertices.len()];
    for (col, &v) in free_verts.iter().enumerate() {
        vert_to_gcol[v] = col;
    }

    let mut grad_cols: Vec<Vec<(usize, f64)>> = vec![Vec::new(); free_verts.len()];
    for (eid, &(u, v)) in dof_map.edges.iter().enumerate() {
        let fe = dof_to_free[eid];
        if fe == usize::MAX {
            continue;
        }
        if vert_to_gcol[v] != usize::MAX {
            grad_cols[vert_to_gcol[v]].push((fe, 1.0));
        }
        if vert_to_gcol[u] != usize::MAX {
            grad_cols[vert_to_gcol[u]].push((fe, -1.0));
        }
    }
    if cfg.order == ElementOrder::SecondOrder {
        for eid in 0..n_edges {
            let fg = dof_to_free[n_edges + eid];
            if fg != usize::MAX {
                grad_cols.push(vec![(fg, 1.0)]);
            }
        }
    }

    let n_grad = grad_cols.len();
    let grad_op = DiscreteGradient {
        n_free,
        n_grad,
        cols: grad_cols,
    };
    let l_t_lu = if n_grad > 0 {
        let l_t = grad_op.assemble_weighted_laplacian(&t_csc);
        Some(ComplexSparseLu::factorize(&l_t)?)
    } else {
        None
    };

    // Helmholtz T-orthogonal projector onto divergence-free physical subspace
    let project_div_free = |v: &[C64]| -> Vec<C64> {
        let Some(ref lu) = l_t_lu else {
            return v.to_vec();
        };
        let tv = t_csc.matvec(v);
        let rhs_g = grad_op.apply_transpose(&tv);
        let phi = lu.solve(&rhs_g);
        let gphi = grad_op.apply(&phi);
        v.iter().zip(gphi.iter()).map(|(a, b)| a.sub(*b)).collect()
    };

    // Shift-invert operator M = P_perp * (S - sigma T)^{-1} * T * P_perp
    let apply_shift_invert = |v: &[C64]| -> Vec<C64> {
        let vp = project_div_free(v);
        let tv = t_csc.matvec(&vp);
        let y = a_lu.solve(&tv);
        project_div_free(&y)
    };

    let n_phys_dim = n_free.saturating_sub(n_grad);
    if n_phys_dim < cfg.num_modes {
        return Err(format!(
            "physical divergence-free subspace dimension ({n_phys_dim}) < num_modes ({})",
            cfg.num_modes
        ));
    }

    let block_size = cfg.block_size.max(1).min(n_phys_dim);
    let m_max = cfg
        .max_subspace_dim
        .max(cfg.num_modes + 2 * block_size + 4)
        .min(n_phys_dim);

    let mut rng = DetRng::new(0x5EED_0270_1337_CAFE);
    let mut q_basis: Vec<Vec<C64>> = Vec::with_capacity(m_max);
    let mut tq_basis: Vec<Vec<C64>> = Vec::with_capacity(m_max);

    for _ in 0..block_size {
        let raw: Vec<C64> = (0..n_free).map(|_| C64::new(rng.next_f64(), 0.0)).collect();
        let vp = project_div_free(&raw);
        if let Some((q, tq)) = t_orthonormalize(&q_basis, &tq_basis, &t_csc, vp) {
            q_basis.push(q);
            tq_basis.push(tq);
        }
    }

    let mut converged_modes: Option<Vec<(f64, f64, Vec<C64>)>> = None;
    let mut restarts_used = 0usize;
    let mut num_locked = 0usize;

    for restart in 0..cfg.max_restarts {
        restarts_used = restart + 1;

        // Expand Krylov subspace up to m_max starting from the first unconverged (unlocked) Ritz vector
        let mut mq_cache: Vec<Option<Vec<C64>>> = vec![None; q_basis.len()];
        let mut cursor = num_locked;
        while q_basis.len() < m_max {
            let w = if cursor < q_basis.len() {
                let mq = apply_shift_invert(&q_basis[cursor]);
                mq_cache[cursor] = Some(mq.clone());
                cursor += 1;
                mq
            } else {
                let raw: Vec<C64> = (0..n_free).map(|_| C64::new(rng.next_f64(), 0.0)).collect();
                project_div_free(&raw)
            };

            let tw_raw = t_csc.matvec(&w);
            let w_norm = inner_conj(&w, &tw_raw).re.max(0.0).sqrt();

            // Two-pass T-MGS with relative breakdown guard to prevent noise amplification from converged modes
            let mut v = w;
            for _ in 0..2 {
                for (q, tq) in q_basis.iter().zip(tq_basis.iter()) {
                    let coeff = inner_conj(tq, &v);
                    for (vi, &qi) in v.iter_mut().zip(q.iter()) {
                        *vi = vi.sub(qi.mul(coeff));
                    }
                }
            }
            let tv = t_csc.matvec(&v);
            let v_norm_sq = inner_conj(&v, &tv).re;
            let v_norm = v_norm_sq.max(0.0).sqrt();

            if v_norm > 1e-11 * w_norm.max(1.0) && v_norm.is_finite() {
                let inv = 1.0 / v_norm;
                for vi in &mut v {
                    *vi = vi.scale(inv);
                }
                let tv_norm: Vec<C64> = tv.into_iter().map(|c| c.scale(inv)).collect();
                q_basis.push(v);
                tq_basis.push(tv_norm);
                mq_cache.push(None);
            } else if cursor >= q_basis.len() {
                let raw: Vec<C64> = (0..n_free).map(|_| C64::new(rng.next_f64(), 0.0)).collect();
                let vp = project_div_free(&raw);
                if let Some((q, tq)) = t_orthonormalize(&q_basis, &tq_basis, &t_csc, vp) {
                    q_basis.push(q);
                    tq_basis.push(tq);
                    mq_cache.push(None);
                } else {
                    break;
                }
            }
        }

        // Complete M*q_j cache for locked and remaining basis vectors
        let m = q_basis.len();
        let mut mq_full: Vec<Vec<C64>> = Vec::with_capacity(m);
        for (i, slot) in mq_cache.into_iter().enumerate() {
            match slot {
                Some(v) => mq_full.push(v),
                None => mq_full.push(apply_shift_invert(&q_basis[i])),
            }
        }

        // Assemble small m x m Hermitian Rayleigh-Ritz matrix H_ij = (T q_i)^H (M q_j)
        let mut h_mat = vec![vec![C64::zero(); m]; m];
        for i in 0..m {
            for j in i..m {
                let val = inner_conj(&tq_basis[i], &mq_full[j]);
                if i == j {
                    h_mat[i][i] = C64::new(val.re, 0.0);
                } else {
                    h_mat[i][j] = val;
                    h_mat[j][i] = val.conj();
                }
            }
        }

        let (thetas, ritz_cols) = jacobi_hermitian_eigh(&h_mat);

        // Order Ritz pairs by largest |theta| (closest to shift sigma) and evaluate exact Rayleigh residuals
        let mut idx_order: Vec<usize> = (0..m).collect();
        idx_order.sort_by(|&a, &b| {
            thetas[b]
                .abs()
                .partial_cmp(&thetas[a].abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let mut ritz_candidates: Vec<(f64, f64, Vec<C64>)> = Vec::new();
        for idx_r in idx_order {
            if thetas[idx_r].abs() < 1e-13 {
                continue;
            }
            let y_col = &ritz_cols[idx_r];
            let mut u = vec![C64::zero(); n_free];
            for (j, &yj) in y_col.iter().enumerate() {
                for (ui, &qji) in u.iter_mut().zip(q_basis[j].iter()) {
                    *ui = ui.add(qji.mul(yj));
                }
            }
            u = project_div_free(&u);
            let tu = t_csc.matvec(&u);
            let t_norm_sq = inner_conj(&u, &tu).re;
            if t_norm_sq <= 1e-24 {
                continue;
            }
            let inv_n = 1.0 / t_norm_sq.sqrt();
            for ui in &mut u {
                *ui = ui.scale(inv_n);
            }
            let tu_n: Vec<C64> = tu.into_iter().map(|c| c.scale(inv_n)).collect();
            let su_n = s_csc.matvec(&u);
            let k0_sq = inner_conj(&u, &su_n).re;
            // Reject any static nullspace residue (k0^2 ~ 0)
            if k0_sq <= 1e-2 || !k0_sq.is_finite() {
                continue;
            }
            let mut r_norm_sq = 0.0_f64;
            for (si, ti) in su_n.iter().zip(tu_n.iter()) {
                r_norm_sq += si.sub(ti.scale(k0_sq)).norm_sq();
            }
            let res_rel = r_norm_sq.sqrt() / (k0_sq * vec_norm2(&tu_n).max(1e-30));
            ritz_candidates.push((k0_sq, res_rel, u));
        }

        if ritz_candidates.len() >= cfg.num_modes {
            let max_res = ritz_candidates[..cfg.num_modes]
                .iter()
                .fold(0.0_f64, |acc, r| acc.max(r.1));
            if max_res <= cfg.tol {
                let mut selected = ritz_candidates[..cfg.num_modes].to_vec();
                selected.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                converged_modes = Some(selected);
                break;
            }
        }

        // Locked Thick Restart: place converged target modes first (locked), then unconverged modes
        let mut locked: Vec<Vec<C64>> = Vec::new();
        let mut unconv: Vec<Vec<C64>> = Vec::new();
        for (idx_c, (_, res, u)) in ritz_candidates.into_iter().enumerate() {
            if idx_c < cfg.num_modes && res <= cfg.tol {
                locked.push(u);
            } else {
                unconv.push(u);
            }
        }
        let keep_unconv =
            (cfg.num_modes.saturating_sub(locked.len()) + block_size).max(block_size + 2);
        num_locked = locked.len();
        q_basis.clear();
        tq_basis.clear();
        for u in locked
            .into_iter()
            .chain(unconv.into_iter().take(keep_unconv))
        {
            if let Some((q, tq)) = t_orthonormalize(&q_basis, &tq_basis, &t_csc, u) {
                q_basis.push(q);
                tq_basis.push(tq);
            }
        }
    }
    let selected = converged_modes.ok_or_else(|| {
        format!(
            "Shift-Invert Lanczos did not converge all {} modes within {} restarts",
            cfg.num_modes, cfg.max_restarts
        )
    })?;

    // Final T-orthonormalization across all selected modes (guarantees exact orthogonality inside degenerate multiplets)
    let mut final_free_vecs: Vec<Vec<C64>> = Vec::with_capacity(cfg.num_modes);
    let mut final_t_vecs: Vec<Vec<C64>> = Vec::with_capacity(cfg.num_modes);
    let mut final_k0_sq: Vec<f64> = Vec::with_capacity(cfg.num_modes);
    let mut final_res: Vec<f64> = Vec::with_capacity(cfg.num_modes);

    for (_k2, _res, u) in selected {
        let up = project_div_free(&u);
        let (q, tq) = t_orthonormalize(&final_free_vecs, &final_t_vecs, &t_csc, up)
            .ok_or_else(|| "final T-orthonormalization collapsed".to_string())?;
        let sq = s_csc.matvec(&q);
        let k0_sq = inner_conj(&q, &sq).re;
        let mut r_sq = 0.0_f64;
        for (si, ti) in sq.iter().zip(tq.iter()) {
            r_sq += si.sub(ti.scale(k0_sq)).norm_sq();
        }
        let res_rel = r_sq.sqrt() / (k0_sq * vec_norm2(&tq).max(1e-30));
        final_free_vecs.push(q);
        final_t_vecs.push(tq);
        final_k0_sq.push(k0_sq);
        final_res.push(res_rel);
    }

    // Verify T-orthogonality invariant max |e_i^H T e_j - delta_ij|
    let mut max_ortho_err = 0.0_f64;
    for (i, ei) in final_free_vecs.iter().enumerate() {
        for (j, tj) in final_t_vecs.iter().enumerate() {
            let dot = inner_conj(ei, tj);
            let target = if i == j { C64::one() } else { C64::zero() };
            max_ortho_err = max_ortho_err.max(dot.sub(target).abs());
        }
    }

    // Compute per-mode participation fractions, dielectric & conductor wall losses, and Q_u
    let tri_q = tri_quad_deg5();
    let pec_owners: Vec<([usize; 3], usize)> = pec_face_set
        .into_iter()
        .filter(|&(_, owner)| owner != usize::MAX)
        .collect();

    let mut max_null_res = 0.0_f64;
    let mut modes = Vec::with_capacity(cfg.num_modes);

    for mode_idx in 0..final_free_vecs.len() {
        let e_free = &final_free_vecs[mode_idx];
        let te_free = &final_t_vecs[mode_idx];
        let k0_sq = final_k0_sq[mode_idx];
        let k0 = k0_sq.sqrt();
        let freq_hz = C0 * k0 / (2.0 * PI);
        let omega = 2.0 * PI * freq_hz;

        let g_res = if n_grad > 0 {
            let gt_te = grad_op.apply_transpose(te_free);
            vec_norm2(&gt_te) / vec_norm2(te_free).max(1e-30)
        } else {
            0.0
        };
        max_null_res = max_null_res.max(g_res);

        // Expand back to global DOF array
        let mut e_global = vec![C64::zero(); n_dofs];
        for (fi, &d) in free_dofs.iter().enumerate() {
            e_global[d] = e_free[fi];
        }

        // Per-tetrahedron electric/magnetic stored energies and dielectric volume loss
        let mut u_e_tet = vec![0.0_f64; mesh.tetrahedra.len()];
        let mut u_m_tet = vec![0.0_f64; mesh.tetrahedra.len()];
        let mut p_diel_w = 0.0_f64;

        for (ti, &t) in mesh.tetrahedra.iter().enumerate() {
            let mat = tet_mats[ti];
            let p = [
                mesh.vertices[t[0]],
                mesh.vertices[t[1]],
                mesh.vertices[t[2]],
                mesh.vertices[t[3]],
            ];
            let inv_mu = [C64::new(1.0 / mat.mu_r, 0.0); 3];
            let eps_t = [C64::new(mat.eps_r, 0.0); 3];
            let (dofs, signs) = dof_map.tet_dofs(t);

            let (mut q_s, mut q_t) = (0.0_f64, 0.0_f64);
            match cfg.order {
                ElementOrder::FirstOrder => {
                    let (s_e, m_e) = tet_nedelec_order1_matrices(p, inv_mu, eps_t);
                    for a in 0..6 {
                        let ea_c = e_global[dofs[a]].conj().scale(signs[a]);
                        for b in 0..6 {
                            let eb = e_global[dofs[b]].scale(signs[b]);
                            q_s += ea_c.mul(s_e[a][b]).mul(eb).re;
                            q_t += ea_c.mul(m_e[a][b]).mul(eb).re;
                        }
                    }
                }
                ElementOrder::SecondOrder => {
                    let (s_e, m_e) = tet_nedelec_order2_matrices(t, p, inv_mu, eps_t);
                    for a in 0..20 {
                        let ea_c = e_global[dofs[a]].conj().scale(signs[a]);
                        for b in 0..20 {
                            let eb = e_global[dofs[b]].scale(signs[b]);
                            q_s += ea_c.mul(s_e[a][b]).mul(eb).re;
                            q_t += ea_c.mul(m_e[a][b]).mul(eb).re;
                        }
                    }
                }
            }

            let ue_k = 0.25 * EPS0 * q_t.max(0.0);
            let um_k = q_s.max(0.0) / (4.0 * omega * omega * MU0);
            u_e_tet[ti] = ue_k;
            u_m_tet[ti] = um_k;

            let sigma_eff = mat.sigma_s_per_m + omega * EPS0 * mat.eps_r * mat.tan_delta;
            if sigma_eff > 0.0 {
                // P_diel,K = (1/2) * sigma_eff * int_K |E|^2 dV = (sigma_eff / (2 * eps_r)) * q_t
                p_diel_w += 0.5 * (sigma_eff / mat.eps_r) * q_t.max(0.0);
            }
        }

        let u_electric_j: f64 = u_e_tet.iter().sum();
        let u_magnetic_j: f64 = u_m_tet.iter().sum();
        let u_stored_j = u_electric_j + u_magnetic_j;

        let electric_participation: Vec<f64> = u_e_tet
            .iter()
            .map(|&u| u / u_electric_j.max(1e-30))
            .collect();
        let magnetic_participation: Vec<f64> = u_m_tet
            .iter()
            .map(|&u| u / u_magnetic_j.max(1e-30))
            .collect();

        // Perturbative PEC wall conductor loss via 7-point degree-5 quadrature of |n x (curl E)|^2
        let mut p_cond_w = 0.0_f64;
        if let Some(sigma_wall) = cfg.wall_sigma_s_per_m {
            if sigma_wall > 0.0 {
                let r_s = leontovich_surface_impedance(omega, cfg.wall_mu_r, sigma_wall).re;
                for &(fc, owner_ti) in &pec_owners {
                    let t = mesh.tetrahedra[owner_ti];
                    let mu_r_tet = tet_mats[owner_ti].mu_r;
                    let p_tet = [
                        mesh.vertices[t[0]],
                        mesh.vertices[t[1]],
                        mesh.vertices[t[2]],
                        mesh.vertices[t[3]],
                    ];
                    let (g_tet, _) = tet_barycentric_gradients(p_tet);
                    let (dofs, signs) = dof_map.tet_dofs(t);

                    let p_tri = [
                        mesh.vertices[fc[0]],
                        mesh.vertices[fc[1]],
                        mesh.vertices[fc[2]],
                    ];
                    let (_, area) = tri_surface_gradients(p_tri);
                    let n_raw = cross3(sub3(p_tri[1], p_tri[0]), sub3(p_tri[2], p_tri[0]));
                    let n_len = dot3(n_raw, n_raw).sqrt().max(1e-30);
                    let n_hat = [n_raw[0] / n_len, n_raw[1] / n_len, n_raw[2] / n_len];

                    // Local tet vertex slot for each triangle vertex
                    let mut loc_idx = [0usize; 3];
                    for (k_f, &v_f) in fc.iter().enumerate() {
                        loc_idx[k_f] = t.iter().position(|&vt| vt == v_f).unwrap_or(0);
                    }

                    let prefactor = r_s / (2.0 * omega * omega * MU0 * MU0 * mu_r_tet * mu_r_tet);

                    match cfg.order {
                        ElementOrder::FirstOrder => {
                            let mut curl_e = [C64::zero(); 3];
                            for (a, &(i, j)) in TET_LOCAL_EDGES.iter().enumerate() {
                                let c_vec = cross3(g_tet[i], g_tet[j]);
                                let coef = e_global[dofs[a]].scale(2.0 * signs[a]);
                                curl_e[0] = curl_e[0].add(coef.scale(c_vec[0]));
                                curl_e[1] = curl_e[1].add(coef.scale(c_vec[1]));
                                curl_e[2] = curl_e[2].add(coef.scale(c_vec[2]));
                            }
                            let c_re = [curl_e[0].re, curl_e[1].re, curl_e[2].re];
                            let c_im = [curl_e[0].im, curl_e[1].im, curl_e[2].im];
                            let nr = dot3(n_hat, c_re);
                            let ni = dot3(n_hat, c_im);
                            let ct2 = (dot3(c_re, c_re) - nr * nr).max(0.0)
                                + (dot3(c_im, c_im) - ni * ni).max(0.0);
                            p_cond_w += prefactor * ct2 * area;
                        }
                        ElementOrder::SecondOrder => {
                            for (lam_tri, w) in tri_q {
                                let mut lam_tet = [0.0_f64; 4];
                                lam_tet[loc_idx[0]] = lam_tri[0];
                                lam_tet[loc_idx[1]] = lam_tri[1];
                                lam_tet[loc_idx[2]] = lam_tri[2];
                                let (_, curls) = eval_nedelec_order2_at(t, &g_tet, lam_tet);
                                let mut curl_e = [C64::zero(); 3];
                                for a in 0..20 {
                                    let coef = e_global[dofs[a]].scale(signs[a]);
                                    curl_e[0] = curl_e[0].add(coef.scale(curls[a][0]));
                                    curl_e[1] = curl_e[1].add(coef.scale(curls[a][1]));
                                    curl_e[2] = curl_e[2].add(coef.scale(curls[a][2]));
                                }
                                let c_re = [curl_e[0].re, curl_e[1].re, curl_e[2].re];
                                let c_im = [curl_e[0].im, curl_e[1].im, curl_e[2].im];
                                let nr = dot3(n_hat, c_re);
                                let ni = dot3(n_hat, c_im);
                                let ct2 = (dot3(c_re, c_re) - nr * nr).max(0.0)
                                    + (dot3(c_im, c_im) - ni * ni).max(0.0);
                                p_cond_w += prefactor * ct2 * area * w;
                            }
                        }
                    }
                }
            }
        }

        let p_loss_total_w = p_diel_w + p_cond_w;
        let q_dielectric = if p_diel_w > 0.0 {
            omega * u_stored_j / p_diel_w
        } else {
            f64::INFINITY
        };
        let q_conductor = if p_cond_w > 0.0 {
            omega * u_stored_j / p_cond_w
        } else {
            f64::INFINITY
        };
        let q_unloaded = if p_loss_total_w > 0.0 {
            omega * u_stored_j / p_loss_total_w
        } else {
            f64::INFINITY
        };

        modes.push(EigenmodeResult {
            freq_hz,
            k0_rad_per_m: k0,
            residual_rel: final_res[mode_idx],
            grad_nullspace_residual: g_res,
            e_dofs: e_global,
            u_electric_j,
            u_magnetic_j,
            u_stored_j,
            p_loss_dielectric_w: p_diel_w,
            p_loss_conductor_w: p_cond_w,
            p_loss_total_w,
            q_dielectric,
            q_conductor,
            q_unloaded,
            electric_participation,
            magnetic_participation,
        });
    }

    // Keep unused canon_edge import clean if FirstOrder/SecondOrder refactored
    let _ = canon_edge(0, 1);

    Ok(EigenmodeSpectrum {
        dof_map,
        modes,
        restarts: restarts_used,
        max_t_orthogonality_error: max_ortho_err,
        max_nullspace_residual: max_null_res,
        num_projected_gradient_dofs: n_grad,
    })
}

/// Summary report comparing 3D Nedelec FEM cavity box modes against exact rectangular PEC analytics.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CavityBoxModeReport {
    pub dimensions_m: [f64; 3],
    pub eps_r: f64,
    pub fem_freqs_ghz: Vec<f64>,
    pub analytic_freqs_ghz: Vec<f64>,
    pub max_rel_err: f64,
}

/// Solve the lowest `num_modes` resonant cavity modes of a metallic rectangular chip package
/// `(lx_m, ly_m, lz_m)` filled with uniform permittivity `eps_r` using the Track 3 3D Nedelec
/// curl-curl FEM eigenmode solver (`solve_em_eigenmodes`).
pub fn analyze_cavity_box_modes(
    lx_m: f64,
    ly_m: f64,
    lz_m: f64,
    eps_r: f64,
    num_modes: usize,
) -> Result<CavityBoxModeReport, String> {
    if ![lx_m, ly_m, lz_m, eps_r]
        .iter()
        .all(|v| v.is_finite() && *v > 0.0)
        || eps_r < 1.0
        || num_modes == 0
    {
        return Err(
            "analyze_cavity_box_modes requires positive box dimensions, eps_r >= 1.0, num_modes >= 1"
                .into(),
        );
    }
    let mut analytic_hz = Vec::new();
    for m in 0..=3usize {
        for n in 0..=3usize {
            for p in 0..=3usize {
                let nonzero = (m > 0) as u8 + (n > 0) as u8 + (p > 0) as u8;
                if nonzero < 2 {
                    continue;
                }
                let f = C0 / (2.0 * eps_r.sqrt())
                    * ((m as f64 / lx_m).powi(2)
                        + (n as f64 / ly_m).powi(2)
                        + (p as f64 / lz_m).powi(2))
                    .sqrt();
                analytic_hz.push(f);
                if nonzero == 3 {
                    // TE and TM share the same analytic eigenvalue when m,n,p >= 1.
                    analytic_hz.push(f);
                }
            }
        }
    }
    analytic_hz.sort_by(f64::total_cmp);
    analytic_hz.truncate(num_modes);

    let mesh = crate::fem_maxwell::build_rectangular_box_tet_mesh(3, 2, 2, lx_m, ly_m, lz_m);
    let pec_faces: Vec<[usize; 3]> = crate::fem_maxwell::extract_boundary_faces(&mesh)
        .into_iter()
        .map(|(f, _)| f)
        .collect();
    let f_target = analytic_hz[0] * 0.92;
    let mut cfg = EigenmodeConfig::new(num_modes, f_target);
    cfg.order = ElementOrder::FirstOrder;
    cfg.block_size = num_modes.clamp(3, 4);
    cfg.max_subspace_dim = (num_modes + 18).max(24);
    cfg.tol = 1e-8;
    let spec = solve_em_eigenmodes(&mesh, &cfg, &pec_faces, |_, _, _| {
        EigenmodeMaterial::lossless(eps_r, 1.0)
    })?;
    let mut fem_freqs_ghz: Vec<f64> = spec.modes.iter().map(|m| m.freq_hz * 1e-9).collect();
    fem_freqs_ghz.sort_by(f64::total_cmp);
    let analytic_freqs_ghz: Vec<f64> = analytic_hz.iter().map(|f| f * 1e-9).collect();
    let max_rel_err = fem_freqs_ghz
        .iter()
        .zip(&analytic_freqs_ghz)
        .map(|(f, a)| (f - a).abs() / a.max(1e-12))
        .fold(0.0_f64, f64::max);
    Ok(CavityBoxModeReport {
        dimensions_m: [lx_m, ly_m, lz_m],
        eps_r,
        fem_freqs_ghz,
        analytic_freqs_ghz,
        max_rel_err,
    })
}

/// Inductive energy participation fraction `p_mj = U_mj / U_m` of a lumped Josephson junction
/// (`L_J` in Henries) driven by integrated peak modal voltage `v_j_peak` (V) in an eigenmode.
pub fn compute_junction_inductive_participation(
    mode: &EigenmodeResult,
    l_j_h: f64,
    v_j_peak: f64,
) -> Result<f64, String> {
    if !l_j_h.is_finite() || l_j_h <= 0.0 || !v_j_peak.is_finite() {
        return Err("invalid Josephson junction inductance or modal voltage".into());
    }
    let omega = 2.0 * PI * mode.freq_hz;
    if omega <= 0.0 || mode.u_stored_j <= 0.0 {
        return Err("mode frequency and stored energy must be > 0".into());
    }
    let u_mj = 0.5 * v_j_peak * v_j_peak / (omega * omega * l_j_h);
    Ok(u_mj / mode.u_stored_j)
}
