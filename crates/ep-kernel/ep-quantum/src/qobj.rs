//! TODO V3-066 — Unified Composite-Hilbert-Space `QObj` Operator Algebra Engine.
//!
//! Supports `Dense`, `CSR`, and `Diagonal` storage over arbitrary composite Hilbert spaces
//! `H = tensor_k C^{d_k}` with:
//! - Exact Kronecker tensor product (`kron`), partial trace (`ptrace`), partial transpose
//!   (`ptranspose`), negativity / logarithmic negativity entanglement measures.
//! - Scaling-and-squaring Padé `[13/13]` matrix exponential (`expm`, Higham 2005).
//! - Complex Householder tridiagonalization + implicit Wilkinson QR dense Hermitian eigensolver (`eigh`).
//! - Full-reorthogonalization sparse Hermitian Lanczos and non-Hermitian Arnoldi eigensolvers.
//! - Independent Sturm-sequence Mathieu characteristic value solver for transmon validation.
//!
//! Zero external runtime dependencies, wasm32-compatible, `#![forbid(unsafe_code)]`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Complex double-precision scalar for `QObj` operators and states.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QComplex {
    pub re: f64,
    pub im: f64,
}

impl QComplex {
    pub const ZERO: Self = Self { re: 0.0, im: 0.0 };
    pub const ONE: Self = Self { re: 1.0, im: 0.0 };
    pub const I: Self = Self { re: 0.0, im: 1.0 };

    #[inline]
    pub const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }
    #[inline]
    pub fn from_re(re: f64) -> Self {
        Self { re, im: 0.0 }
    }
    #[inline]
    pub fn c_add(self, o: Self) -> Self {
        Self::new(self.re + o.re, self.im + o.im)
    }
    #[inline]
    pub fn c_sub(self, o: Self) -> Self {
        Self::new(self.re - o.re, self.im - o.im)
    }
    #[inline]
    pub fn c_neg(self) -> Self {
        Self::new(-self.re, -self.im)
    }
    #[inline]
    pub fn c_mul(self, o: Self) -> Self {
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
    pub fn conj(self) -> Self {
        Self::new(self.re, -self.im)
    }
    #[inline]
    pub fn norm_sq(self) -> f64 {
        self.re * self.re + self.im * self.im
    }
    #[inline]
    pub fn abs(self) -> f64 {
        self.norm_sq().sqrt()
    }
    #[inline]
    pub fn c_div(self, o: Self) -> Self {
        let d = o.norm_sq();
        Self::new(
            (self.re * o.re + self.im * o.im) / d,
            (self.im * o.re - self.re * o.im) / d,
        )
    }
    #[inline]
    pub fn is_finite(self) -> bool {
        self.re.is_finite() && self.im.is_finite()
    }
    #[inline]
    pub fn sqrt(self) -> Self {
        let r = self.abs();
        if r == 0.0 {
            return Self::ZERO;
        }
        let re = ((r + self.re) * 0.5).max(0.0).sqrt();
        let im_abs = ((r - self.re) * 0.5).max(0.0).sqrt();
        let im = if self.im < 0.0 { -im_abs } else { im_abs };
        Self::new(re, im)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum OperatorStorage {
    Dense(Vec<QComplex>),
    Csr {
        row_ptr: Vec<usize>,
        col_idx: Vec<usize>,
        values: Vec<QComplex>,
    },
    Diagonal(Vec<QComplex>),
}

/// Composite-Hilbert-space quantum operator (`dims = [d_0, d_1, ...]`, `dim = prod(dims)`).
#[derive(Debug, Clone, PartialEq)]
pub struct QObj {
    pub dims: Vec<usize>,
    pub dim: usize,
    pub storage: OperatorStorage,
}

fn checked_dim_product(dims: &[usize]) -> Result<usize, String> {
    if dims.is_empty() {
        return Err("QObj dims cannot be empty".into());
    }
    let mut prod = 1usize;
    for &d in dims {
        if d == 0 {
            return Err("QObj subsystem dimension must be >= 1".into());
        }
        prod = prod
            .checked_mul(d)
            .ok_or_else(|| "QObj composite Hilbert dimension overflow".to_string())?;
    }
    Ok(prod)
}

impl QObj {
    pub fn dense(dims: Vec<usize>, data: Vec<QComplex>) -> Result<Self, String> {
        let dim = checked_dim_product(&dims)?;
        if data.len() != dim * dim {
            return Err(format!(
                "Dense QObj data length {} != dim^2 ({})",
                data.len(),
                dim * dim
            ));
        }
        if data.iter().any(|c| !c.is_finite()) {
            return Err("Dense QObj contains non-finite entry".into());
        }
        Ok(Self {
            dims,
            dim,
            storage: OperatorStorage::Dense(data),
        })
    }

    pub fn diagonal(dims: Vec<usize>, diag: Vec<QComplex>) -> Result<Self, String> {
        let dim = checked_dim_product(&dims)?;
        if diag.len() != dim {
            return Err(format!(
                "Diagonal QObj length {} != dim ({dim})",
                diag.len()
            ));
        }
        if diag.iter().any(|c| !c.is_finite()) {
            return Err("Diagonal QObj contains non-finite entry".into());
        }
        Ok(Self {
            dims,
            dim,
            storage: OperatorStorage::Diagonal(diag),
        })
    }

    pub fn csr(
        dims: Vec<usize>,
        row_ptr: Vec<usize>,
        col_idx: Vec<usize>,
        values: Vec<QComplex>,
    ) -> Result<Self, String> {
        let dim = checked_dim_product(&dims)?;
        if row_ptr.len() != dim + 1 || row_ptr[0] != 0 || *row_ptr.last().unwrap() != values.len() {
            return Err("CSR QObj row_ptr mismatch".into());
        }
        if col_idx.len() != values.len() {
            return Err("CSR QObj col_idx/values length mismatch".into());
        }
        for r in 0..dim {
            if row_ptr[r] > row_ptr[r + 1] {
                return Err("CSR QObj row_ptr not monotonic".into());
            }
            for &c in &col_idx[row_ptr[r]..row_ptr[r + 1]] {
                if c >= dim {
                    return Err(format!("CSR QObj column index {c} >= dim ({dim})"));
                }
            }
        }
        if values.iter().any(|c| !c.is_finite()) {
            return Err("CSR QObj contains non-finite entry".into());
        }
        Ok(Self {
            dims,
            dim,
            storage: OperatorStorage::Csr {
                row_ptr,
                col_idx,
                values,
            },
        })
    }

    pub fn identity(dims: Vec<usize>) -> Result<Self, String> {
        let dim = checked_dim_product(&dims)?;
        Ok(Self {
            dims,
            dim,
            storage: OperatorStorage::Diagonal(vec![QComplex::ONE; dim]),
        })
    }

    pub fn zeros(dims: Vec<usize>) -> Result<Self, String> {
        let dim = checked_dim_product(&dims)?;
        Ok(Self {
            dims,
            dim,
            storage: OperatorStorage::Diagonal(vec![QComplex::ZERO; dim]),
        })
    }

    /// Construct pure state density matrix `|psi><psi|`.
    pub fn from_ket_dm(dims: Vec<usize>, ket: &[QComplex]) -> Result<Self, String> {
        let dim = checked_dim_product(&dims)?;
        if ket.len() != dim {
            return Err("ket length mismatch with dims".into());
        }
        let mut data = vec![QComplex::ZERO; dim * dim];
        for r in 0..dim {
            for c in 0..dim {
                data[r * dim + c] = ket[r].c_mul(ket[c].conj());
            }
        }
        Ok(Self {
            dims,
            dim,
            storage: OperatorStorage::Dense(data),
        })
    }

    pub fn to_dense_vec(&self) -> Vec<QComplex> {
        let n = self.dim;
        let mut out = vec![QComplex::ZERO; n * n];
        match &self.storage {
            OperatorStorage::Dense(d) => out.copy_from_slice(d),
            OperatorStorage::Diagonal(diag) => {
                for (i, &v) in diag.iter().enumerate() {
                    out[i * n + i] = v;
                }
            }
            OperatorStorage::Csr {
                row_ptr,
                col_idx,
                values,
            } => {
                for r in 0..n {
                    for idx in row_ptr[r]..row_ptr[r + 1] {
                        out[r * n + col_idx[idx]] = out[r * n + col_idx[idx]].c_add(values[idx]);
                    }
                }
            }
        }
        out
    }

    pub fn to_dense(&self) -> Self {
        Self {
            dims: self.dims.clone(),
            dim: self.dim,
            storage: OperatorStorage::Dense(self.to_dense_vec()),
        }
    }

    pub fn to_csr(&self, tol: f64) -> Self {
        let n = self.dim;
        let mut row_ptr = Vec::with_capacity(n + 1);
        let mut col_idx = Vec::new();
        let mut values = Vec::new();
        row_ptr.push(0);
        match &self.storage {
            OperatorStorage::Diagonal(diag) => {
                for (i, &v) in diag.iter().enumerate() {
                    if v.abs() > tol {
                        col_idx.push(i);
                        values.push(v);
                    }
                    row_ptr.push(values.len());
                }
            }
            OperatorStorage::Csr {
                row_ptr: rp,
                col_idx: ci,
                values: vs,
            } => {
                for r in 0..n {
                    for k in rp[r]..rp[r + 1] {
                        if vs[k].abs() > tol {
                            col_idx.push(ci[k]);
                            values.push(vs[k]);
                        }
                    }
                    row_ptr.push(values.len());
                }
            }
            OperatorStorage::Dense(d) => {
                for r in 0..n {
                    for c in 0..n {
                        let v = d[r * n + c];
                        if v.abs() > tol {
                            col_idx.push(c);
                            values.push(v);
                        }
                    }
                    row_ptr.push(values.len());
                }
            }
        }
        Self {
            dims: self.dims.clone(),
            dim: n,
            storage: OperatorStorage::Csr {
                row_ptr,
                col_idx,
                values,
            },
        }
    }

    pub fn to_diagonal(&self, tol: f64) -> Result<Self, String> {
        let n = self.dim;
        let mut diag = vec![QComplex::ZERO; n];
        match &self.storage {
            OperatorStorage::Diagonal(d) => diag.copy_from_slice(d),
            OperatorStorage::Dense(d) => {
                for r in 0..n {
                    for c in 0..n {
                        let v = d[r * n + c];
                        if r == c {
                            diag[r] = v;
                        } else if v.abs() > tol {
                            return Err("operator has non-zero off-diagonal entry".into());
                        }
                    }
                }
            }
            OperatorStorage::Csr {
                row_ptr,
                col_idx,
                values,
            } => {
                for r in 0..n {
                    for k in row_ptr[r]..row_ptr[r + 1] {
                        let c = col_idx[k];
                        let v = values[k];
                        if r == c {
                            diag[r] = diag[r].c_add(v);
                        } else if v.abs() > tol {
                            return Err("CSR operator has non-zero off-diagonal entry".into());
                        }
                    }
                }
            }
        }
        Ok(Self {
            dims: self.dims.clone(),
            dim: n,
            storage: OperatorStorage::Diagonal(diag),
        })
    }

    pub fn scale(&self, s: QComplex) -> Self {
        let storage = match &self.storage {
            OperatorStorage::Dense(d) => {
                OperatorStorage::Dense(d.iter().map(|&v| v.c_mul(s)).collect())
            }
            OperatorStorage::Diagonal(d) => {
                OperatorStorage::Diagonal(d.iter().map(|&v| v.c_mul(s)).collect())
            }
            OperatorStorage::Csr {
                row_ptr,
                col_idx,
                values,
            } => OperatorStorage::Csr {
                row_ptr: row_ptr.clone(),
                col_idx: col_idx.clone(),
                values: values.iter().map(|&v| v.c_mul(s)).collect(),
            },
        };
        Self {
            dims: self.dims.clone(),
            dim: self.dim,
            storage,
        }
    }

    pub fn add(&self, rhs: &Self) -> Result<Self, String> {
        if self.dims != rhs.dims {
            return Err("QObj::add dims mismatch".into());
        }
        if let (OperatorStorage::Diagonal(a), OperatorStorage::Diagonal(b)) =
            (&self.storage, &rhs.storage)
        {
            return Ok(Self {
                dims: self.dims.clone(),
                dim: self.dim,
                storage: OperatorStorage::Diagonal(
                    a.iter().zip(b).map(|(&x, &y)| x.c_add(y)).collect(),
                ),
            });
        }
        if matches!(
            self.storage,
            OperatorStorage::Csr { .. } | OperatorStorage::Diagonal(_)
        ) && matches!(
            rhs.storage,
            OperatorStorage::Csr { .. } | OperatorStorage::Diagonal(_)
        ) && self.dim > 16
        {
            let ac = self.to_csr(0.0);
            let bc = rhs.to_csr(0.0);
            let (
                OperatorStorage::Csr {
                    row_ptr: rpa,
                    col_idx: cia,
                    values: va,
                },
                OperatorStorage::Csr {
                    row_ptr: rpb,
                    col_idx: cib,
                    values: vb,
                },
            ) = (&ac.storage, &bc.storage)
            else {
                unreachable!();
            };
            let n = self.dim;
            let mut row_ptr = Vec::with_capacity(n + 1);
            let mut col_idx = Vec::new();
            let mut values = Vec::new();
            row_ptr.push(0);
            for r in 0..n {
                let mut acc = std::collections::BTreeMap::new();
                for k in rpa[r]..rpa[r + 1] {
                    let e = acc.entry(cia[k]).or_insert(QComplex::ZERO);
                    *e = e.c_add(va[k]);
                }
                for k in rpb[r]..rpb[r + 1] {
                    let e = acc.entry(cib[k]).or_insert(QComplex::ZERO);
                    *e = e.c_add(vb[k]);
                }
                for (c, v) in acc {
                    if v.abs() > 0.0 {
                        col_idx.push(c);
                        values.push(v);
                    }
                }
                row_ptr.push(values.len());
            }
            return Ok(Self {
                dims: self.dims.clone(),
                dim: n,
                storage: OperatorStorage::Csr {
                    row_ptr,
                    col_idx,
                    values,
                },
            });
        }
        let a = self.to_dense_vec();
        let b = rhs.to_dense_vec();
        Ok(Self {
            dims: self.dims.clone(),
            dim: self.dim,
            storage: OperatorStorage::Dense(a.iter().zip(b).map(|(&x, y)| x.c_add(y)).collect()),
        })
    }

    pub fn sub(&self, rhs: &Self) -> Result<Self, String> {
        self.add(&rhs.scale(QComplex::new(-1.0, 0.0)))
    }

    pub fn mul(&self, rhs: &Self) -> Result<Self, String> {
        if self.dims != rhs.dims {
            return Err("QObj::mul dims mismatch".into());
        }
        let n = self.dim;
        match (&self.storage, &rhs.storage) {
            (OperatorStorage::Diagonal(a), OperatorStorage::Diagonal(b)) => Ok(Self {
                dims: self.dims.clone(),
                dim: n,
                storage: OperatorStorage::Diagonal(
                    a.iter().zip(b).map(|(&x, &y)| x.c_mul(y)).collect(),
                ),
            }),
            (
                OperatorStorage::Csr {
                    row_ptr: rpa,
                    col_idx: cia,
                    values: va,
                },
                OperatorStorage::Csr {
                    row_ptr: rpb,
                    col_idx: cib,
                    values: vb,
                },
            ) => {
                let mut row_ptr = Vec::with_capacity(n + 1);
                let mut col_idx = Vec::new();
                let mut values = Vec::new();
                row_ptr.push(0);
                for r in 0..n {
                    let mut acc = std::collections::BTreeMap::new();
                    for ka in rpa[r]..rpa[r + 1] {
                        let m = cia[ka];
                        let av = va[ka];
                        for kb in rpb[m]..rpb[m + 1] {
                            let c = cib[kb];
                            let e = acc.entry(c).or_insert(QComplex::ZERO);
                            *e = e.c_add(av.c_mul(vb[kb]));
                        }
                    }
                    for (c, v) in acc {
                        if v.abs() > 0.0 {
                            col_idx.push(c);
                            values.push(v);
                        }
                    }
                    row_ptr.push(values.len());
                }
                Ok(Self {
                    dims: self.dims.clone(),
                    dim: n,
                    storage: OperatorStorage::Csr {
                        row_ptr,
                        col_idx,
                        values,
                    },
                })
            }
            (
                OperatorStorage::Csr {
                    row_ptr,
                    col_idx,
                    values,
                },
                OperatorStorage::Dense(b),
            ) => {
                let mut out = vec![QComplex::ZERO; n * n];
                for r in 0..n {
                    for k in row_ptr[r]..row_ptr[r + 1] {
                        let m = col_idx[k];
                        let av = values[k];
                        for c in 0..n {
                            out[r * n + c] = out[r * n + c].c_add(av.c_mul(b[m * n + c]));
                        }
                    }
                }
                Ok(Self {
                    dims: self.dims.clone(),
                    dim: n,
                    storage: OperatorStorage::Dense(out),
                })
            }
            (OperatorStorage::Diagonal(a), OperatorStorage::Dense(b)) => {
                let mut out = vec![QComplex::ZERO; n * n];
                for r in 0..n {
                    for c in 0..n {
                        out[r * n + c] = a[r].c_mul(b[r * n + c]);
                    }
                }
                Ok(Self {
                    dims: self.dims.clone(),
                    dim: n,
                    storage: OperatorStorage::Dense(out),
                })
            }
            (OperatorStorage::Dense(a), OperatorStorage::Diagonal(b)) => {
                let mut out = vec![QComplex::ZERO; n * n];
                for r in 0..n {
                    for c in 0..n {
                        out[r * n + c] = a[r * n + c].c_mul(b[c]);
                    }
                }
                Ok(Self {
                    dims: self.dims.clone(),
                    dim: n,
                    storage: OperatorStorage::Dense(out),
                })
            }
            _ => {
                let a = self.to_dense_vec();
                let b = rhs.to_dense_vec();
                Ok(Self {
                    dims: self.dims.clone(),
                    dim: n,
                    storage: OperatorStorage::Dense(dense_mul(&a, &b, n)),
                })
            }
        }
    }

    pub fn mat_vec(&self, v: &[QComplex]) -> Result<Vec<QComplex>, String> {
        let n = self.dim;
        if v.len() != n {
            return Err("mat_vec vector length mismatch".into());
        }
        let mut out = vec![QComplex::ZERO; n];
        match &self.storage {
            OperatorStorage::Diagonal(d) => {
                for i in 0..n {
                    out[i] = d[i].c_mul(v[i]);
                }
            }
            OperatorStorage::Csr {
                row_ptr,
                col_idx,
                values,
            } => {
                for r in 0..n {
                    let mut sum = QComplex::ZERO;
                    for k in row_ptr[r]..row_ptr[r + 1] {
                        sum = sum.c_add(values[k].c_mul(v[col_idx[k]]));
                    }
                    out[r] = sum;
                }
            }
            OperatorStorage::Dense(d) => {
                for r in 0..n {
                    let mut sum = QComplex::ZERO;
                    for c in 0..n {
                        sum = sum.c_add(d[r * n + c].c_mul(v[c]));
                    }
                    out[r] = sum;
                }
            }
        }
        Ok(out)
    }

    pub fn dag(&self) -> Self {
        let n = self.dim;
        match &self.storage {
            OperatorStorage::Diagonal(d) => Self {
                dims: self.dims.clone(),
                dim: n,
                storage: OperatorStorage::Diagonal(d.iter().map(|v| v.conj()).collect()),
            },
            _ => {
                let a = self.to_dense_vec();
                let mut out = vec![QComplex::ZERO; n * n];
                for r in 0..n {
                    for c in 0..n {
                        out[c * n + r] = a[r * n + c].conj();
                    }
                }
                Self {
                    dims: self.dims.clone(),
                    dim: n,
                    storage: OperatorStorage::Dense(out),
                }
            }
        }
    }

    pub fn tr(&self) -> QComplex {
        let n = self.dim;
        match &self.storage {
            OperatorStorage::Diagonal(d) => d.iter().fold(QComplex::ZERO, |a, &b| a.c_add(b)),
            OperatorStorage::Dense(d) => (0..n).fold(QComplex::ZERO, |a, i| a.c_add(d[i * n + i])),
            OperatorStorage::Csr {
                row_ptr,
                col_idx,
                values,
            } => {
                let mut s = QComplex::ZERO;
                for r in 0..n {
                    for k in row_ptr[r]..row_ptr[r + 1] {
                        if col_idx[k] == r {
                            s = s.c_add(values[k]);
                        }
                    }
                }
                s
            }
        }
    }

    pub fn frobenius_norm(&self) -> f64 {
        let sq: f64 = match &self.storage {
            OperatorStorage::Diagonal(d) => d.iter().map(|v| v.norm_sq()).sum(),
            OperatorStorage::Dense(d) => d.iter().map(|v| v.norm_sq()).sum(),
            OperatorStorage::Csr { values, .. } => values.iter().map(|v| v.norm_sq()).sum(),
        };
        sq.sqrt()
    }

    pub fn commutator(&self, rhs: &Self) -> Result<Self, String> {
        self.mul(rhs)?.sub(&rhs.mul(self)?)
    }

    pub fn anticommutator(&self, rhs: &Self) -> Result<Self, String> {
        self.mul(rhs)?.add(&rhs.mul(self)?)
    }

    pub fn hermiticity_error(&self) -> f64 {
        let n = self.dim;
        if let OperatorStorage::Diagonal(d) = &self.storage {
            return d.iter().map(|v| v.im * v.im).sum::<f64>().sqrt();
        }
        let a = self.to_dense_vec();
        let mut sq = 0.0_f64;
        for r in 0..n {
            for c in 0..n {
                sq += a[r * n + c].c_sub(a[c * n + r].conj()).norm_sq();
            }
        }
        sq.sqrt()
    }

    pub fn is_hermitian(&self, tol: f64) -> bool {
        self.hermiticity_error() <= tol
    }

    pub fn unitarity_error(&self) -> f64 {
        let Ok(prod) = self.dag().mul(self) else {
            return f64::INFINITY;
        };
        let Ok(eye) = Self::identity(self.dims.clone()) else {
            return f64::INFINITY;
        };
        prod.sub(&eye)
            .map(|d| d.frobenius_norm())
            .unwrap_or(f64::INFINITY)
    }

    pub fn is_unitary(&self, tol: f64) -> bool {
        self.unitarity_error() <= tol
    }

    pub fn is_psd(&self, tol: f64) -> Result<bool, String> {
        let (evals, _) = self.eigh()?;
        Ok(evals.first().copied().unwrap_or(0.0) >= -tol)
    }

    /// Kronecker tensor product `self ⊗ other`, concatenating composite `dims`.
    pub fn kron(&self, other: &Self) -> Self {
        let mut dims = self.dims.clone();
        dims.extend_from_slice(&other.dims);
        let dim = self.dim * other.dim;

        if let (OperatorStorage::Diagonal(a), OperatorStorage::Diagonal(b)) =
            (&self.storage, &other.storage)
        {
            let mut diag = Vec::with_capacity(dim);
            for &x in a {
                for &y in b {
                    diag.push(x.c_mul(y));
                }
            }
            return Self {
                dims,
                dim,
                storage: OperatorStorage::Diagonal(diag),
            };
        }

        if matches!(
            self.storage,
            OperatorStorage::Csr { .. } | OperatorStorage::Diagonal(_)
        ) && matches!(
            other.storage,
            OperatorStorage::Csr { .. } | OperatorStorage::Diagonal(_)
        ) {
            let ac = self.to_csr(0.0);
            let bc = other.to_csr(0.0);
            let (
                OperatorStorage::Csr {
                    row_ptr: rpa,
                    col_idx: cia,
                    values: va,
                },
                OperatorStorage::Csr {
                    row_ptr: rpb,
                    col_idx: cib,
                    values: vb,
                },
            ) = (&ac.storage, &bc.storage)
            else {
                unreachable!();
            };
            let mut row_ptr = Vec::with_capacity(dim + 1);
            let mut col_idx = Vec::new();
            let mut values = Vec::new();
            row_ptr.push(0);
            for ra in 0..self.dim {
                for rb in 0..other.dim {
                    for ka in rpa[ra]..rpa[ra + 1] {
                        for kb in rpb[rb]..rpb[rb + 1] {
                            col_idx.push(cia[ka] * other.dim + cib[kb]);
                            values.push(va[ka].c_mul(vb[kb]));
                        }
                    }
                    row_ptr.push(values.len());
                }
            }
            return Self {
                dims,
                dim,
                storage: OperatorStorage::Csr {
                    row_ptr,
                    col_idx,
                    values,
                },
            };
        }

        let a = self.to_dense_vec();
        let b = other.to_dense_vec();
        let mut out = vec![QComplex::ZERO; dim * dim];
        let (na, nb) = (self.dim, other.dim);
        for ra in 0..na {
            for ca in 0..na {
                let av = a[ra * na + ca];
                if av.norm_sq() == 0.0 {
                    continue;
                }
                for rb in 0..nb {
                    let row = ra * nb + rb;
                    for cb in 0..nb {
                        let col = ca * nb + cb;
                        out[row * dim + col] = av.c_mul(b[rb * nb + cb]);
                    }
                }
            }
        }
        Self {
            dims,
            dim,
            storage: OperatorStorage::Dense(out),
        }
    }

    /// Exact index-stride partial trace retaining subsystems listed in `keep_subsystems`.
    pub fn ptrace(&self, keep_subsystems: &[usize]) -> Result<Self, String> {
        let m = self.dims.len();
        if keep_subsystems.is_empty() {
            return Err("ptrace keep_subsystems cannot be empty".into());
        }
        let mut keep_set = BTreeSet::new();
        for &s in keep_subsystems {
            if s >= m {
                return Err(format!("ptrace subsystem index {s} >= {m}"));
            }
            if !keep_set.insert(s) {
                return Err(format!("duplicate subsystem index {s} in ptrace"));
            }
        }
        let keep_dims: Vec<usize> = keep_subsystems.iter().map(|&s| self.dims[s]).collect();
        let keep_dim: usize = keep_dims.iter().product();
        let a = self.to_dense_vec();
        let mut out = vec![QComplex::ZERO; keep_dim * keep_dim];

        // Precompute mixed-radix strides of the full Hilbert space.
        let mut strides = vec![1usize; m];
        for s in (0..m.saturating_sub(1)).rev() {
            strides[s] = strides[s + 1] * self.dims[s + 1];
        }
        let mut keep_strides = vec![1usize; keep_subsystems.len()];
        for s in (0..keep_subsystems.len().saturating_sub(1)).rev() {
            keep_strides[s] = keep_strides[s + 1] * keep_dims[s + 1];
        }
        let trace_subsystems: Vec<usize> = (0..m).filter(|s| !keep_set.contains(s)).collect();
        let trace_dims: Vec<usize> = trace_subsystems.iter().map(|&s| self.dims[s]).collect();
        let trace_dim: usize = trace_dims.iter().product::<usize>().max(1);

        let decode = |mut idx: usize, dims_s: &[usize]| -> Vec<usize> {
            let mut digits = vec![0usize; dims_s.len()];
            for i in (0..dims_s.len()).rev() {
                digits[i] = idx % dims_s[i];
                idx /= dims_s[i];
            }
            digits
        };

        for kr in 0..keep_dim {
            let kr_d = decode(kr, &keep_dims);
            for kc in 0..keep_dim {
                let kc_d = decode(kc, &keep_dims);
                let mut sum = QComplex::ZERO;
                for tr_idx in 0..trace_dim {
                    let tr_d = decode(tr_idx, &trace_dims);
                    let mut full_r = 0usize;
                    let mut full_c = 0usize;
                    for (pos, &sub) in keep_subsystems.iter().enumerate() {
                        full_r += kr_d[pos] * strides[sub];
                        full_c += kc_d[pos] * strides[sub];
                    }
                    for (pos, &sub) in trace_subsystems.iter().enumerate() {
                        full_r += tr_d[pos] * strides[sub];
                        full_c += tr_d[pos] * strides[sub];
                    }
                    sum = sum.c_add(a[full_r * self.dim + full_c]);
                }
                out[kr * keep_dim + kc] = sum;
            }
        }
        Ok(Self {
            dims: keep_dims,
            dim: keep_dim,
            storage: OperatorStorage::Dense(out),
        })
    }

    /// Partial transpose swapping bra and ket indices on every subsystem in `transpose_subsystems`.
    pub fn ptranspose(&self, transpose_subsystems: &[usize]) -> Result<Self, String> {
        let m = self.dims.len();
        let mut tset = BTreeSet::new();
        for &s in transpose_subsystems {
            if s >= m {
                return Err(format!("ptranspose subsystem {s} >= {m}"));
            }
            tset.insert(s);
        }
        let mut strides = vec![1usize; m];
        for s in (0..m.saturating_sub(1)).rev() {
            strides[s] = strides[s + 1] * self.dims[s + 1];
        }
        let a = self.to_dense_vec();
        let mut out = vec![QComplex::ZERO; self.dim * self.dim];
        for r in 0..self.dim {
            for c in 0..self.dim {
                let mut tr_r = 0usize;
                let mut tr_c = 0usize;
                for s in 0..m {
                    let dr = (r / strides[s]) % self.dims[s];
                    let dc = (c / strides[s]) % self.dims[s];
                    if tset.contains(&s) {
                        tr_r += dc * strides[s];
                        tr_c += dr * strides[s];
                    } else {
                        tr_r += dr * strides[s];
                        tr_c += dc * strides[s];
                    }
                }
                out[tr_r * self.dim + tr_c] = a[r * self.dim + c];
            }
        }
        Ok(Self {
            dims: self.dims.clone(),
            dim: self.dim,
            storage: OperatorStorage::Dense(out),
        })
    }

    /// Compute exact entanglement negativity `(N(rho), E_N(rho))` via partial transpose spectrum:
    /// `N(rho) = (||rho^{T_B}||_1 - 1) / 2`, `E_N(rho) = log2(||rho^{T_B}||_1)`.
    pub fn negativity(&self, transpose_subsystems: &[usize]) -> Result<(f64, f64), String> {
        let pt = self.ptranspose(transpose_subsystems)?;
        let (evals, _) = pt.eigh()?;
        let trace_norm: f64 = evals.iter().map(|e| e.abs()).sum();
        let neg = ((trace_norm - 1.0) * 0.5).max(0.0);
        let log_neg = trace_norm.max(1e-15).log2().max(0.0);
        Ok((neg, log_neg))
    }

    /// Scaling-and-squaring Padé `[13/13]` matrix exponential (Higham 2005).
    pub fn expm(&self) -> Result<Self, String> {
        let n = self.dim;
        if let OperatorStorage::Diagonal(d) = &self.storage {
            let exp_d = d
                .iter()
                .map(|v| {
                    let er = v.re.exp();
                    QComplex::new(er * v.im.cos(), er * v.im.sin())
                })
                .collect();
            return Ok(Self {
                dims: self.dims.clone(),
                dim: n,
                storage: OperatorStorage::Diagonal(exp_d),
            });
        }
        const THETA_13: f64 = 5.371_920_351_148_152;
        const B: [f64; 14] = [
            64_764_752_532_480_000.0,
            32_382_376_266_240_000.0,
            7_771_770_303_897_600.0,
            1_187_353_796_428_800.0,
            129_060_195_264_000.0,
            10_559_470_521_600.0,
            670_442_572_800.0,
            33_522_128_640.0,
            1_323_241_920.0,
            40_840_800.0,
            960_960.0,
            16_380.0,
            182.0,
            1.0,
        ];
        let a0 = self.to_dense_vec();
        // Exact 1-norm.
        let mut norm1 = 0.0_f64;
        for c in 0..n {
            let col_sum: f64 = (0..n).map(|r| a0[r * n + c].abs()).sum();
            norm1 = norm1.max(col_sum);
        }
        let s = if norm1 > THETA_13 {
            (norm1 / THETA_13).log2().ceil() as u32
        } else {
            0
        };
        let scale = 1.0 / (2.0_f64.powi(s as i32));
        let a: Vec<QComplex> = a0.iter().map(|v| v.scale(scale)).collect();
        let a2 = dense_mul(&a, &a, n);
        let a4 = dense_mul(&a2, &a2, n);
        let a6 = dense_mul(&a2, &a4, n);

        let eye = dense_eye(n);
        let lin = |c6: f64, c4: f64, c2: f64, c0: f64| -> Vec<QComplex> {
            (0..n * n)
                .map(|i| {
                    a6[i]
                        .scale(c6)
                        .c_add(a4[i].scale(c4))
                        .c_add(a2[i].scale(c2))
                        .c_add(eye[i].scale(c0))
                })
                .collect()
        };
        let u_hi = lin(B[13], B[11], B[9], 0.0);
        let u_lo = lin(B[7], B[5], B[3], B[1]);
        let a6_uhi = dense_mul(&a6, &u_hi, n);
        let u_inner: Vec<QComplex> = a6_uhi.iter().zip(&u_lo).map(|(x, y)| x.c_add(*y)).collect();
        let u = dense_mul(&a, &u_inner, n);

        let v_hi = lin(B[12], B[10], B[8], 0.0);
        let v_lo = lin(B[6], B[4], B[2], B[0]);
        let a6_vhi = dense_mul(&a6, &v_hi, n);
        let v: Vec<QComplex> = a6_vhi.iter().zip(&v_lo).map(|(x, y)| x.c_add(*y)).collect();

        let p_mat: Vec<QComplex> = v.iter().zip(&u).map(|(x, y)| x.c_add(*y)).collect();
        let q_mat: Vec<QComplex> = v.iter().zip(&u).map(|(x, y)| x.c_sub(*y)).collect();
        let mut r = solve_complex_linear_multi(&q_mat, &p_mat, n)?;
        for _ in 0..s {
            r = dense_mul(&r, &r, n);
        }
        Ok(Self {
            dims: self.dims.clone(),
            dim: n,
            storage: OperatorStorage::Dense(r),
        })
    }

    /// Dense complex Hermitian eigensolver via Householder tridiagonalization +
    /// implicit symmetric tridiagonal QR with Wilkinson shift.
    /// Returns `(eigenvalues_ascending, eigenvectors_as_columns)`.
    pub fn eigh(&self) -> Result<(Vec<f64>, Vec<Vec<QComplex>>), String> {
        let h_err = self.hermiticity_error();
        let scale = 1.0 + self.frobenius_norm();
        if h_err > 1e-9 * scale {
            return Err(format!(
                "eigh requires Hermitian operator (||H - H^dag||_F = {h_err:.3e})"
            ));
        }
        let n = self.dim;
        if n == 1 {
            let v = self.to_dense_vec()[0];
            return Ok((vec![v.re], vec![vec![QComplex::ONE]]));
        }
        let mut a = self.to_dense_vec();
        // Symmetrize exactly to purge 1e-16 noise.
        for r in 0..n {
            a[r * n + r] = QComplex::from_re(a[r * n + r].re);
            for c in (r + 1)..n {
                let avg = a[r * n + c].c_add(a[c * n + r].conj()).scale(0.5);
                a[r * n + c] = avg;
                a[c * n + r] = avg.conj();
            }
        }

        // Accumulate unitary Householder transform Q (columns = basis vectors).
        let mut q = dense_eye(n);
        let mut diag = vec![0.0_f64; n];
        let mut off = vec![0.0_f64; n.saturating_sub(1)];

        for k in 0..n.saturating_sub(2) {
            let mut norm_sq = 0.0_f64;
            for r in (k + 1)..n {
                norm_sq += a[r * n + k].norm_sq();
            }
            let norm = norm_sq.sqrt();
            if norm < 1e-15 {
                off[k] = 0.0;
                continue;
            }
            let x0 = a[(k + 1) * n + k];
            let x0_abs = x0.abs();
            let phase = if x0_abs > 1e-30 {
                x0.scale(1.0 / x0_abs)
            } else {
                QComplex::ONE
            };
            // Reflector v: v_0 = x_0 + phase * norm -> makes subdiagonal entry real `-phase * norm`.
            let m = n - k - 1;
            let mut v = vec![QComplex::ZERO; m];
            v[0] = x0.c_add(phase.scale(norm));
            for i in 1..m {
                v[i] = a[(k + 1 + i) * n + k];
            }
            let v_norm_sq: f64 = v.iter().map(|z| z.norm_sq()).sum();
            if v_norm_sq < 1e-30 {
                off[k] = 0.0;
                continue;
            }
            let beta = 2.0 / v_norm_sq;
            // Realify phase onto off-diagonal by keeping phase factor in reflector (H = I - beta v v^dag).
            // Compute p = beta * A_sub * v
            let mut p = vec![QComplex::ZERO; m];
            for i in 0..m {
                let mut s = QComplex::ZERO;
                for j in 0..m {
                    s = s.c_add(a[(k + 1 + i) * n + (k + 1 + j)].c_mul(v[j]));
                }
                p[i] = s.scale(beta);
            }
            let dot_vp: QComplex = v.iter().zip(&p).fold(QComplex::ZERO, |acc, (vi, pi)| {
                acc.c_add(vi.conj().c_mul(*pi))
            });
            let w: Vec<QComplex> = p
                .iter()
                .zip(&v)
                .map(|(pi, vi)| pi.c_sub(vi.scale(0.5 * beta * dot_vp.re)))
                .collect();
            // Update A_sub <- A_sub - v w^dag - w v^dag
            for i in 0..m {
                for j in 0..m {
                    let upd = v[i].c_mul(w[j].conj()).c_add(w[i].c_mul(v[j].conj()));
                    let idx = (k + 1 + i) * n + (k + 1 + j);
                    a[idx] = a[idx].c_sub(upd);
                }
            }
            // Update column/row k with exact complex entry `sub = -phase * norm`.
            let sub_val = phase.scale(-norm);
            a[(k + 1) * n + k] = sub_val;
            a[k * n + (k + 1)] = sub_val.conj();
            for r in (k + 2)..n {
                a[r * n + k] = QComplex::ZERO;
                a[k * n + r] = QComplex::ZERO;
            }
            // Accumulate Q <- Q * H_k
            for row in 0..n {
                let mut dot = QComplex::ZERO;
                for i in 0..m {
                    dot = dot.c_add(q[row * n + (k + 1 + i)].c_mul(v[i]));
                }
                let coeff = dot.scale(beta);
                for (i, &vi) in v.iter().enumerate().take(m) {
                    let idx = row * n + (k + 1 + i);
                    q[idx] = q[idx].c_sub(coeff.c_mul(vi.conj()));
                }
            }
        }

        // Convert complex Hermitian tridiagonal off-diagonals into real symmetric tridiagonal via diagonal phase matrix D.
        diag[0] = a[0].re;
        let mut cum_phase = QComplex::ONE;
        for k in 0..n.saturating_sub(1) {
            diag[k + 1] = a[(k + 1) * n + (k + 1)].re;
            let e_k = a[(k + 1) * n + k].c_mul(cum_phase);
            let r_k = e_k.abs();
            off[k] = r_k;
            cum_phase = if r_k > 1e-30 {
                e_k.scale(1.0 / r_k)
            } else {
                QComplex::ONE
            };
            // Apply D_{k+1} phase to column k+1 of Q.
            for row in 0..n {
                let idx = row * n + (k + 1);
                q[idx] = q[idx].c_mul(cum_phase);
            }
        }

        let (mut evals, z_real) = symmetric_tridiagonal_qr(&mut diag, &mut off)?;
        // Multiply Q (complex) * Z (real orthogonal) -> eigenvectors.
        let mut vecs = vec![vec![QComplex::ZERO; n]; n];
        for col in 0..n {
            for row in 0..n {
                let mut s = QComplex::ZERO;
                for mid in 0..n {
                    s = s.c_add(q[row * n + mid].scale(z_real[mid * n + col]));
                }
                vecs[col][row] = s;
            }
        }

        // Sort ascending by eigenvalue.
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|&i, &j| evals[i].total_cmp(&evals[j]));
        let sorted_evals: Vec<f64> = order.iter().map(|&i| evals[i]).collect();
        evals.clear();
        let sorted_vecs: Vec<Vec<QComplex>> = order.into_iter().map(|i| vecs[i].clone()).collect();
        Ok((sorted_evals, sorted_vecs))
    }

    /// Sparse/general Hermitian Lanczos eigensolver with full two-pass Gram-Schmidt reorthogonalization.
    /// Returns lowest `k` eigenpairs `(evals, evecs)`. Fails closed on non-Hermitian input.
    pub fn lanczos_lowest_k(
        &self,
        k: usize,
        max_iter: usize,
        tol: f64,
    ) -> Result<(Vec<f64>, Vec<Vec<QComplex>>), String> {
        let h_err = self.hermiticity_error();
        let scale = 1.0 + self.frobenius_norm();
        if h_err > 1e-9 * scale {
            return Err(format!(
                "Lanczos requires Hermitian operator (||H - H^dag||_F = {h_err:.3e})"
            ));
        }
        let n = self.dim;
        if k == 0 || k > n {
            return Err(format!("Lanczos k={k} must be in 1..={n}"));
        }
        let m_max = max_iter.max(k + 4).min(n);

        // Deterministic starting vector avoiding exact nodal symmetries.
        let mut v0 = Vec::with_capacity(n);
        for i in 0..n {
            let phase = (i as f64 + 1.0) * 0.713_19;
            v0.push(QComplex::new(phase.cos(), 0.37 * phase.sin()));
        }
        normalize_vec(&mut v0);

        let mut basis: Vec<Vec<QComplex>> = Vec::with_capacity(m_max);
        let mut alphas: Vec<f64> = Vec::with_capacity(m_max);
        let mut betas: Vec<f64> = Vec::with_capacity(m_max);
        basis.push(v0);

        for j in 0..m_max {
            let mut w = self.mat_vec(&basis[j])?;
            let alpha = inner_prod(&basis[j], &w).re;
            alphas.push(alpha);
            if j > 0 {
                let b_prev = betas[j - 1];
                for (wi, &vi) in w.iter_mut().zip(&basis[j - 1]) {
                    *wi = wi.c_sub(vi.scale(b_prev));
                }
            }
            for (wi, &vi) in w.iter_mut().zip(&basis[j]) {
                *wi = wi.c_sub(vi.scale(alpha));
            }
            // Full two-pass classical Gram-Schmidt reorthogonalization.
            for _ in 0..2 {
                for bv in &basis {
                    let h = inner_prod(bv, &w);
                    for (wi, &bi) in w.iter_mut().zip(bv) {
                        *wi = wi.c_sub(bi.c_mul(h));
                    }
                }
            }
            let beta = vec_norm(&w);
            let at_end = beta < 1e-13 || j + 1 == m_max;
            if at_end || (j + 1 >= k + 8 && (j + 1) % 4 == 0) {
                let mut d_f = alphas.clone();
                let mut e_f = betas.clone();
                let (ev_f, z_f) = symmetric_tridiagonal_qr(&mut d_f, &mut e_f)?;
                let m = alphas.len();
                let mut order: Vec<usize> = (0..m).collect();
                order.sort_by(|&a, &b| ev_f[a].total_cmp(&ev_f[b]));
                // Exact Lanczos Ritz residual bound: ||H u_i - theta_i u_i|| = beta * |z[m-1, i]|.
                let max_ritz_res = order
                    .iter()
                    .take(k)
                    .map(|&col| beta * z_f[(m - 1) * m + col].abs())
                    .fold(0.0_f64, f64::max);
                if at_end || max_ritz_res <= tol * scale {
                    let mut out_vals = Vec::with_capacity(k);
                    let mut out_vecs = Vec::with_capacity(k);
                    for &col in order.iter().take(k) {
                        out_vals.push(ev_f[col]);
                        let mut ritz = vec![QComplex::ZERO; n];
                        for (bi_idx, bv) in basis.iter().enumerate() {
                            let coeff = z_f[bi_idx * m + col];
                            for (ri, &bval) in ritz.iter_mut().zip(bv) {
                                *ri = ri.c_add(bval.scale(coeff));
                            }
                        }
                        normalize_vec(&mut ritz);
                        out_vecs.push(ritz);
                    }
                    return Ok((out_vals, out_vecs));
                }
            }
            if beta < 1e-14 || j + 1 == m_max {
                break;
            }
            betas.push(beta);
            for wi in &mut w {
                *wi = wi.scale(1.0 / beta);
            }
            basis.push(w);
        }
        Err("Lanczos failed to converge".into())
    }

    /// General non-Hermitian Arnoldi iteration returning approximate eigenvalues from
    /// upper Hessenberg Schur QR (sorted by real part ascending).
    pub fn arnoldi_eigenvalues(&self, krylov_dim: usize) -> Result<Vec<QComplex>, String> {
        let n = self.dim;
        let m = krylov_dim.clamp(1, n);
        let mut q0 = Vec::with_capacity(n);
        for i in 0..n {
            let phase = (i as f64 + 1.0) * 0.917_31;
            q0.push(QComplex::new(phase.cos(), 0.51 * phase.sin()));
        }
        normalize_vec(&mut q0);
        let mut qs = vec![q0];
        let mut h = vec![QComplex::ZERO; m * m];
        let mut actual_m = m;
        for j in 0..m {
            let mut w = self.mat_vec(&qs[j])?;
            for _ in 0..2 {
                for (i, qi) in qs.iter().enumerate() {
                    let hij = inner_prod(qi, &w);
                    h[i * m + j] = h[i * m + j].c_add(hij);
                    for (wi, &qval) in w.iter_mut().zip(qi) {
                        *wi = wi.c_sub(qval.c_mul(hij));
                    }
                }
            }
            let h_next = vec_norm(&w);
            if j + 1 == m || h_next < 1e-13 {
                actual_m = j + 1;
                break;
            }
            h[(j + 1) * m + j] = QComplex::from_re(h_next);
            for wi in &mut w {
                *wi = wi.scale(1.0 / h_next);
            }
            qs.push(w);
        }
        let mut h_sub = vec![QComplex::ZERO; actual_m * actual_m];
        for r in 0..actual_m {
            for c in 0..actual_m {
                h_sub[r * actual_m + c] = h[r * m + c];
            }
        }
        let mut eigs = complex_hessenberg_qr(&mut h_sub, actual_m)?;
        eigs.sort_by(|a, b| a.re.total_cmp(&b.re).then_with(|| a.im.total_cmp(&b.im)));
        Ok(eigs)
    }
}

// ---------------------------------------------------------------------------
// Standard Quantum Operators & Independent Mathieu Characteristic Solver
// ---------------------------------------------------------------------------

pub fn pauli_i() -> QObj {
    QObj::identity(vec![2]).unwrap()
}
pub fn pauli_x() -> QObj {
    QObj::dense(
        vec![2],
        vec![QComplex::ZERO, QComplex::ONE, QComplex::ONE, QComplex::ZERO],
    )
    .unwrap()
}
pub fn pauli_y() -> QObj {
    QObj::dense(
        vec![2],
        vec![
            QComplex::ZERO,
            QComplex::new(0.0, -1.0),
            QComplex::new(0.0, 1.0),
            QComplex::ZERO,
        ],
    )
    .unwrap()
}
pub fn pauli_z() -> QObj {
    QObj::diagonal(vec![2], vec![QComplex::ONE, QComplex::new(-1.0, 0.0)]).unwrap()
}
pub fn number_op(n_fock: usize) -> Result<QObj, String> {
    let diag = (0..n_fock).map(|k| QComplex::from_re(k as f64)).collect();
    QObj::diagonal(vec![n_fock], diag)
}
pub fn destroy(n_fock: usize) -> Result<QObj, String> {
    if n_fock == 0 {
        return Err("Fock dimension must be >= 1".into());
    }
    let mut row_ptr = Vec::with_capacity(n_fock + 1);
    let mut col_idx = Vec::with_capacity(n_fock.saturating_sub(1));
    let mut values = Vec::with_capacity(n_fock.saturating_sub(1));
    row_ptr.push(0);
    for r in 0..n_fock {
        if r + 1 < n_fock {
            col_idx.push(r + 1);
            values.push(QComplex::from_re(((r + 1) as f64).sqrt()));
        }
        row_ptr.push(values.len());
    }
    QObj::csr(vec![n_fock], row_ptr, col_idx, values)
}
pub fn create(n_fock: usize) -> Result<QObj, String> {
    Ok(destroy(n_fock)?.dag())
}

/// Independent Sturm-sequence bisection solver for Mathieu characteristic values
/// matching transmon `H = 4 E_C (n - n_g)^2 - E_J cos(phi)` at `n_g in {0.0, 0.5}`,
/// returning energies in units of `E_C` (`E_m(n_g) / E_C`) using the standard DLMF §28.6
/// even/odd Mathieu tridiagonal recurrences (completely independent of `QObj::eigh`).
pub fn mathieu_transmon_energies_ec(
    ej_over_ec: f64,
    n_g_half_integer: bool,
    n_levels: usize,
) -> Result<Vec<f64>, String> {
    if !ej_over_ec.is_finite() || ej_over_ec <= 0.0 || n_levels == 0 {
        return Err("ej_over_ec must be > 0 and n_levels >= 1".into());
    }
    let q = ej_over_ec * 0.5;
    let m_trunc = (n_levels + 30).max(40);
    let sturm_count = |diag: &[f64], off_sq: &[f64], lambda: f64| -> usize {
        let mut count = 0usize;
        let mut d_prev = 1.0_f64;
        for i in 0..diag.len() {
            let d_curr = if i == 0 {
                diag[0] - lambda
            } else {
                let denom = if d_prev.abs() < 1e-30 {
                    if d_prev < 0.0 {
                        -1e-30
                    } else {
                        1e-30
                    }
                } else {
                    d_prev
                };
                (diag[i] - lambda) - off_sq[i - 1] / denom
            };
            if d_curr < 0.0 {
                count += 1;
            }
            d_prev = d_curr;
        }
        count
    };
    let solve_k = |diag: &[f64], off_sq: &[f64], k: usize| -> f64 {
        let mut lo = -2.0 * q - 2.0;
        let mut hi = ((2 * m_trunc + 2) as f64).powi(2) + 2.0 * q + 4.0;
        for _ in 0..100 {
            let mid = 0.5 * (lo + hi);
            if sturm_count(diag, off_sq, mid) <= k {
                lo = mid;
            } else {
                hi = mid;
            }
            if hi - lo <= 1e-14 * (1.0 + hi.abs()) {
                break;
            }
        }
        0.5 * (lo + hi)
    };

    let mut all_vals = Vec::with_capacity(2 * n_levels);
    if !n_g_half_integer {
        // Even series a_{2k}(q): diag = [0, 4, 16, 36, ...], off_0^2 = 2*q^2, off_j^2 = q^2.
        let diag_e: Vec<f64> = (0..m_trunc).map(|j| ((2 * j) as f64).powi(2)).collect();
        let mut off_sq_e = vec![q * q; m_trunc - 1];
        off_sq_e[0] = 2.0 * q * q;
        // Odd series b_{2k}(q): diag = [4, 16, 36, ...], off_j^2 = q^2.
        let diag_o: Vec<f64> = (1..=m_trunc).map(|j| ((2 * j) as f64).powi(2)).collect();
        let off_sq_o = vec![q * q; m_trunc - 1];
        for k in 0..n_levels {
            all_vals.push(solve_k(&diag_e, &off_sq_e, k));
            all_vals.push(solve_k(&diag_o, &off_sq_o, k));
        }
    } else {
        // Odd-order Mathieu for n_g = 0.5, potential -2q cos(2x):
        // cos((2j+1)x) -> diag_0 = 1 - q; sin((2j+1)x) -> diag_0 = 1 + q.
        let mut diag_c: Vec<f64> = (0..m_trunc).map(|j| ((2 * j + 1) as f64).powi(2)).collect();
        let mut diag_s = diag_c.clone();
        diag_c[0] = 1.0 - q;
        diag_s[0] = 1.0 + q;
        let off_sq = vec![q * q; m_trunc - 1];
        for k in 0..n_levels {
            all_vals.push(solve_k(&diag_c, &off_sq, k));
            all_vals.push(solve_k(&diag_s, &off_sq, k));
        }
    }
    all_vals.sort_by(f64::total_cmp);
    all_vals.truncate(n_levels);
    Ok(all_vals)
}

// ---------------------------------------------------------------------------
// Internal Linear Algebra Kernels
// ---------------------------------------------------------------------------

fn dense_eye(n: usize) -> Vec<QComplex> {
    let mut e = vec![QComplex::ZERO; n * n];
    for i in 0..n {
        e[i * n + i] = QComplex::ONE;
    }
    e
}

fn dense_mul(a: &[QComplex], b: &[QComplex], n: usize) -> Vec<QComplex> {
    let mut out = vec![QComplex::ZERO; n * n];
    for r in 0..n {
        for m in 0..n {
            let av = a[r * n + m];
            if av.norm_sq() == 0.0 {
                continue;
            }
            for c in 0..n {
                out[r * n + c] = out[r * n + c].c_add(av.c_mul(b[m * n + c]));
            }
        }
    }
    out
}

fn inner_prod(a: &[QComplex], b: &[QComplex]) -> QComplex {
    a.iter().zip(b).fold(QComplex::ZERO, |acc, (ai, bi)| {
        acc.c_add(ai.conj().c_mul(*bi))
    })
}

fn vec_norm(v: &[QComplex]) -> f64 {
    v.iter().map(|z| z.norm_sq()).sum::<f64>().sqrt()
}

fn normalize_vec(v: &mut [QComplex]) {
    let n = vec_norm(v);
    if n > 0.0 {
        for z in v.iter_mut() {
            *z = z.scale(1.0 / n);
        }
    }
}

/// Complex Gaussian elimination with partial pivoting solving `A * X = B` (`n x n`).
fn solve_complex_linear_multi(
    a_in: &[QComplex],
    b_in: &[QComplex],
    n: usize,
) -> Result<Vec<QComplex>, String> {
    let mut a = a_in.to_vec();
    let mut b = b_in.to_vec();
    for k in 0..n {
        let mut piv = k;
        let mut best = a[k * n + k].abs();
        for r in (k + 1)..n {
            let v = a[r * n + k].abs();
            if v > best {
                best = v;
                piv = r;
            }
        }
        if best < 1e-18 || !best.is_finite() {
            return Err("singular matrix in Padé expm linear solve".into());
        }
        if piv != k {
            for c in 0..n {
                a.swap(k * n + c, piv * n + c);
                b.swap(k * n + c, piv * n + c);
            }
        }
        let diag = a[k * n + k];
        for r in (k + 1)..n {
            let f = a[r * n + k].c_div(diag);
            if f.norm_sq() == 0.0 {
                continue;
            }
            for c in k..n {
                a[r * n + c] = a[r * n + c].c_sub(f.c_mul(a[k * n + c]));
            }
            for c in 0..n {
                b[r * n + c] = b[r * n + c].c_sub(f.c_mul(b[k * n + c]));
            }
        }
    }
    let mut x = vec![QComplex::ZERO; n * n];
    for r in (0..n).rev() {
        let diag = a[r * n + r];
        for col in 0..n {
            let mut sum = b[r * n + col];
            for c in (r + 1)..n {
                sum = sum.c_sub(a[r * n + c].c_mul(x[c * n + col]));
            }
            x[r * n + col] = sum.c_div(diag);
        }
    }
    Ok(x)
}

/// Implicit symmetric tridiagonal QR with Wilkinson shift (Golub & Van Loan §8.3.5).
pub(crate) fn symmetric_tridiagonal_qr(
    d: &mut [f64],
    e: &mut [f64],
) -> Result<(Vec<f64>, Vec<f64>), String> {
    let n = d.len();
    let mut z = vec![0.0_f64; n * n];
    for i in 0..n {
        z[i * n + i] = 1.0;
    }
    if n == 1 {
        return Ok((d.to_vec(), z));
    }
    let mut e_work = vec![0.0_f64; n];
    e_work[..e.len()].copy_from_slice(e);

    for l in 0..n {
        let mut iter = 0usize;
        loop {
            let mut m = l;
            while m < n - 1 {
                let dd = d[m].abs() + d[m + 1].abs();
                if e_work[m].abs() <= 1e-15 * dd.max(1.0) {
                    break;
                }
                m += 1;
            }
            if m == l {
                break;
            }
            iter += 1;
            if iter > 200 {
                return Err("symmetric tridiagonal QR did not converge".into());
            }
            let mut g = (d[l + 1] - d[l]) / (2.0 * e_work[l]);
            let mut r = g.hypot(1.0);
            g = d[m] - d[l] + e_work[l] / (g + r.copysign(g));
            let mut s = 1.0_f64;
            let mut c = 1.0_f64;
            let mut p = 0.0_f64;
            let mut broke = false;
            for i in (l..m).rev() {
                let f = s * e_work[i];
                let b = c * e_work[i];
                r = f.hypot(g);
                e_work[i + 1] = r;
                if r == 0.0 {
                    d[i + 1] -= p;
                    e_work[m] = 0.0;
                    broke = true;
                    break;
                }
                s = f / r;
                c = g / r;
                g = d[i + 1] - p;
                r = (d[i] - g) * s + 2.0 * c * b;
                p = s * r;
                d[i + 1] = g + p;
                g = c * r - b;
                for row in 0..n {
                    let t = z[row * n + (i + 1)];
                    z[row * n + (i + 1)] = s * z[row * n + i] + c * t;
                    z[row * n + i] = c * z[row * n + i] - s * t;
                }
            }
            if !broke {
                d[l] -= p;
                e_work[l] = g;
                e_work[m] = 0.0;
            }
        }
    }
    Ok((d.to_vec(), z))
}

/// Complex shifted upper-Hessenberg QR eigenvalue solver for non-Hermitian Arnoldi.
fn complex_hessenberg_qr(h: &mut [QComplex], n: usize) -> Result<Vec<QComplex>, String> {
    let mut eigs = Vec::with_capacity(n);
    let mut m = n;
    let mut iter = 0usize;
    while m > 0 {
        if m == 1 {
            eigs.push(h[0]);
            break;
        }
        let scale = h[(m - 2) * n + (m - 2)].abs() + h[(m - 1) * n + (m - 1)].abs();
        if h[(m - 1) * n + (m - 2)].abs() <= 1e-13 * scale.max(1.0) {
            eigs.push(h[(m - 1) * n + (m - 1)]);
            m -= 1;
            iter = 0;
            continue;
        }
        iter += 1;
        if iter > 300 {
            return Err("complex Hessenberg QR did not converge".into());
        }
        // Wilkinson shift from trailing 2x2 block.
        let a = h[(m - 2) * n + (m - 2)];
        let b = h[(m - 2) * n + (m - 1)];
        let c = h[(m - 1) * n + (m - 2)];
        let d = h[(m - 1) * n + (m - 1)];
        let tr = a.c_add(d);
        let det = a.c_mul(d).c_sub(b.c_mul(c));
        let disc = tr.c_mul(tr).c_sub(det.scale(4.0)).sqrt();
        let l1 = tr.c_add(disc).scale(0.5);
        let l2 = tr.c_sub(disc).scale(0.5);
        let mu = if l1.c_sub(d).abs() < l2.c_sub(d).abs() {
            l1
        } else {
            l2
        };

        for i in 0..m {
            h[i * n + i] = h[i * n + i].c_sub(mu);
        }
        let mut cs = vec![(0.0_f64, QComplex::ZERO); m - 1];
        for i in 0..(m - 1) {
            let x = h[i * n + i];
            let y = h[(i + 1) * n + i];
            let r = (x.norm_sq() + y.norm_sq()).sqrt();
            if r < 1e-30 {
                cs[i] = (1.0, QComplex::ZERO);
                continue;
            }
            let c_r = x.abs() / r;
            let phase = if x.abs() > 1e-30 {
                x.scale(1.0 / x.abs())
            } else {
                QComplex::ONE
            };
            let s_c = phase.c_mul(y.conj()).scale(1.0 / r);
            cs[i] = (c_r, s_c);
            for col in i..m {
                let u = h[i * n + col];
                let v = h[(i + 1) * n + col];
                h[i * n + col] = u.scale(c_r).c_add(s_c.c_mul(v));
                h[(i + 1) * n + col] = s_c.conj().c_neg().c_mul(u).c_add(v.scale(c_r));
            }
        }
        for i in 0..(m - 1) {
            let (c_r, s_c) = cs[i];
            for row in 0..=(i + 1).min(m - 1) {
                let u = h[row * n + i];
                let v = h[row * n + (i + 1)];
                h[row * n + i] = u.scale(c_r).c_add(v.c_mul(s_c.conj()));
                h[row * n + (i + 1)] = u.c_mul(s_c.c_neg()).c_add(v.scale(c_r));
            }
        }
        for i in 0..m {
            h[i * n + i] = h[i * n + i].c_add(mu);
        }
    }
    Ok(eigs)
}
