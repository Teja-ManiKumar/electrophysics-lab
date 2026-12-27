//! TODO V3-024 — Exact O(1)-Solve Adjoint Sensitivity Engine for Sparse Nonlinear Systems.
//!
//! Given a converged steady-state or DAE residual `R(x, p) = 0` with sparse Jacobian
//! `J = dR/dx` and scalar objective `phi(x, p)`, the adjoint vector solves:
//!   `J^T * lambda = grad_x(phi)`
//! once per objective, yielding exact total derivatives for all `M` design parameters:
//!   `d(phi)/d(p_m) = d(phi)/d(p_m)|_x - lambda^T * (dR/dp_m)`.

use crate::sparse::{SparseCscMatrix, SparseLuFactor, SparseTripletBuilder};
use serde::{Deserialize, Serialize};

/// Result of an exact sparse adjoint sensitivity solve.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdjointSensitivityResult {
    /// Adjoint Lagrange multipliers `lambda` satisfying `J^T * lambda = grad_x(phi)`.
    pub adjoint_lambda: Vec<f64>,
    /// Total derivatives `d(phi)/d(p_m)` for each design parameter `m = 0..M`.
    pub sensitivities: Vec<f64>,
    /// Infinity-norm residual `||J^T * lambda - grad_x(phi)||_inf`.
    pub adjoint_residual_inf: f64,
    /// Number of sparse linear solves executed (always 1 per objective).
    pub linear_solves: usize,
}

/// Form the exact sparse transpose `A^T` in CSC format from a CSC matrix `A`.
pub fn transpose_csc(a: &SparseCscMatrix) -> SparseCscMatrix {
    let mut builder = SparseTripletBuilder::with_capacity(a.n, a.nnz());
    for col in 0..a.n {
        for idx in a.col_ptr[col]..a.col_ptr[col + 1] {
            let row = a.row_idx[idx];
            let val = a.values[idx];
            builder.add(col, row, val);
        }
    }
    builder.to_csc()
}

/// Solve `J^T * lambda = grad_x_phi` once via sparse LU and compute exact sensitivities
/// `d(phi)/d(p_m) = dphi_dp[m] - lambda^T * dR_dp[m]` for all `M` parameters in `O(1)` solves.
pub fn compute_adjoint_sensitivity(
    jacobian: &SparseCscMatrix,
    grad_x_phi: &[f64],
    dr_dp_columns: &[Vec<f64>],
    dphi_dp_direct: &[f64],
) -> Result<AdjointSensitivityResult, String> {
    let n = jacobian.n;
    if grad_x_phi.len() != n {
        return Err(format!(
            "grad_x_phi length {} does not match Jacobian dimension {}",
            grad_x_phi.len(),
            n
        ));
    }
    if dr_dp_columns.len() != dphi_dp_direct.len() {
        return Err(format!(
            "parameter column count {} mismatches direct derivative count {}",
            dr_dp_columns.len(),
            dphi_dp_direct.len()
        ));
    }
    for (m, col) in dr_dp_columns.iter().enumerate() {
        if col.len() != n {
            return Err(format!(
                "dR/dp column {} has length {} (expected {})",
                m,
                col.len(),
                n
            ));
        }
    }

    let jt = transpose_csc(jacobian);
    let factor = SparseLuFactor::factorize(&jt);
    let lambda = factor.solve(grad_x_phi);
    if lambda.iter().any(|v| !v.is_finite()) {
        return Err(
            "Adjoint solve J^T * lambda = grad_x(phi) produced non-finite values".to_string(),
        );
    }

    // Residual check ||J^T * lambda - grad_x_phi||_inf
    let jt_lambda = jt.matvec(&lambda);
    let mut res_inf = 0.0_f64;
    for (&lhs, &rhs) in jt_lambda.iter().zip(grad_x_phi.iter()) {
        res_inf = res_inf.max((lhs - rhs).abs());
    }

    let mut sensitivities = Vec::with_capacity(dr_dp_columns.len());
    for (col, &direct) in dr_dp_columns.iter().zip(dphi_dp_direct.iter()) {
        let dot: f64 = lambda.iter().zip(col.iter()).map(|(l, r)| l * r).sum();
        sensitivities.push(direct - dot);
    }

    Ok(AdjointSensitivityResult {
        adjoint_lambda: lambda,
        sensitivities,
        adjoint_residual_inf: res_inf,
        linear_solves: 1,
    })
}
