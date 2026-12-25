//! TODO V3-003 — Native Parallel Compute & SIMD-Friendly Math Core (`ep-core::compute`).
//!
//! Provides deterministic, `#![forbid(unsafe_code)]`, dual-target (`native` + `wasm32`)
//! linear algebra primitives shared across `ep-circuit`, `ep-em`, `ep-thermal`, and
//! `ep-quantum`:
//! - Fixed-block binary-tree Neumaier-compensated reductions (bit-identical for any
//!   `num_threads >= 1` and identical between native and `wasm32`)
//! - BLAS-1 (`axpy`, `dot`, overflow-safe scaled `nrm2`, SoA complex `axpy`/`dot_conj`)
//! - Validated CSR `spmv_csr` & `spmv_csr_complex`
//! - Cache-tiled `gemm_f64` & `gemm_complex_soa`
//! - Strict finite-value guards (`is_all_finite`, `check_all_finite`)

#![forbid(unsafe_code)]

use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Fixed leaf block length for deterministic binary-tree reductions.
/// Keeping this independent of `num_threads` guarantees bit-exact parity across
/// `threads = 1, 2, 4, 8, ...` and `wasm32-unknown-unknown`.
pub const DET_REDUCE_BLOCK: usize = 1_024;

/// Default cache-blocking tile size for `gemm_f64` and `gemm_complex_soa`.
pub const DEFAULT_GEMM_TILE: usize = 32;

static DEFAULT_NUM_THREADS: AtomicUsize = AtomicUsize::new(0);

/// Configure the process-wide default thread count (used by `ep-kernel-cli --threads <N>`).
/// Refuses `0` fail-closed.
pub fn set_default_num_threads(n: usize) -> Result<(), ComputeError> {
    if n == 0 {
        return Err(ComputeError::InvalidConfig {
            reason: "num_threads must be >= 1".into(),
        });
    }
    DEFAULT_NUM_THREADS.store(n, Ordering::Relaxed);
    Ok(())
}

/// Active default thread count (1 on `wasm32`, configured override or host CPU count on native).
pub fn default_num_threads() -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        1
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let configured = DEFAULT_NUM_THREADS.load(Ordering::Relaxed);
        if configured > 0 {
            configured
        } else {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComputeError {
    DimensionMismatch {
        op: &'static str,
        expected: String,
        actual: String,
    },
    MalformedSparseMatrix {
        reason: String,
    },
    NonFiniteInput {
        op: &'static str,
        index: usize,
    },
    InvalidConfig {
        reason: String,
    },
}

impl fmt::Display for ComputeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DimensionMismatch {
                op,
                expected,
                actual,
            } => write!(
                f,
                "compute dimension mismatch in {op}: expected {expected}, got {actual}"
            ),
            Self::MalformedSparseMatrix { reason } => {
                write!(f, "malformed CSR sparse matrix: {reason}")
            }
            Self::NonFiniteInput { op, index } => {
                write!(
                    f,
                    "non-finite floating-point value in {op} at index {index}"
                )
            }
            Self::InvalidConfig { reason } => write!(f, "invalid compute config: {reason}"),
        }
    }
}

impl std::error::Error for ComputeError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComputeConfig {
    pub num_threads: usize,
    pub tile_size: usize,
}

impl Default for ComputeConfig {
    fn default() -> Self {
        Self {
            num_threads: default_num_threads(),
            tile_size: DEFAULT_GEMM_TILE,
        }
    }
}

impl ComputeConfig {
    pub fn with_threads(num_threads: usize) -> Result<Self, ComputeError> {
        if num_threads == 0 {
            return Err(ComputeError::InvalidConfig {
                reason: "num_threads must be >= 1".into(),
            });
        }
        Ok(Self {
            num_threads,
            tile_size: DEFAULT_GEMM_TILE,
        })
    }

    pub fn with_threads_and_tile(
        num_threads: usize,
        tile_size: usize,
    ) -> Result<Self, ComputeError> {
        if num_threads == 0 || tile_size == 0 {
            return Err(ComputeError::InvalidConfig {
                reason: "num_threads and tile_size must be >= 1".into(),
            });
        }
        Ok(Self {
            num_threads,
            tile_size,
        })
    }

    pub fn validate(&self) -> Result<(), ComputeError> {
        if self.num_threads == 0 || self.tile_size == 0 {
            return Err(ComputeError::InvalidConfig {
                reason: "num_threads and tile_size must be >= 1".into(),
            });
        }
        Ok(())
    }
}

#[inline]
fn effective_threads(cfg: &ComputeConfig, work_items: usize) -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (cfg, work_items);
        1
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        cfg.num_threads.max(1).min(work_items.max(1))
    }
}

// ---------------------------------------------------------------------------
// Finite-Value Guards & Neumaier Compensated Reduction
// ---------------------------------------------------------------------------

/// Returns `true` iff every element in `xs` is finite (neither `NaN` nor `±Inf`).
#[inline]
pub fn is_all_finite(xs: &[f64]) -> bool {
    xs.iter().all(|v| v.is_finite())
}

/// Fail-closed finite guard returning the exact offending element index.
pub fn check_all_finite(op: &'static str, xs: &[f64]) -> Result<(), ComputeError> {
    if let Some((index, _)) = xs.iter().enumerate().find(|(_, v)| !v.is_finite()) {
        return Err(ComputeError::NonFiniteInput { op, index });
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Default)]
struct NeumaierAcc {
    sum: f64,
    comp: f64,
}

impl NeumaierAcc {
    #[inline]
    fn add(&mut self, x: f64) {
        let t = self.sum + x;
        if self.sum.abs() >= x.abs() {
            self.comp += (self.sum - t) + x;
        } else {
            self.comp += (x - t) + self.sum;
        }
        self.sum = t;
    }

    #[inline]
    fn combine(mut self, other: Self) -> Self {
        self.add(other.sum);
        self.add(other.comp);
        self
    }

    #[inline]
    fn finalize(self) -> f64 {
        self.sum + self.comp
    }
}

/// Deterministic pairwise binary-tree merge over fixed leaf-block accumulators.
fn reduce_neumaier_tree(mut blocks: Vec<NeumaierAcc>) -> f64 {
    if blocks.is_empty() {
        return 0.0;
    }
    while blocks.len() > 1 {
        let next_len = blocks.len().div_ceil(2);
        let mut next = Vec::with_capacity(next_len);
        let mut i = 0;
        while i + 1 < blocks.len() {
            next.push(blocks[i].combine(blocks[i + 1]));
            i += 2;
        }
        if i < blocks.len() {
            next.push(blocks[i]);
        }
        blocks = next;
    }
    blocks[0].finalize()
}

/// Neumaier compensated sum over a slice.
pub fn neumaier_sum(xs: &[f64]) -> f64 {
    let mut acc = NeumaierAcc::default();
    for &x in xs {
        acc.add(x);
    }
    acc.finalize()
}

fn dot_block(x: &[f64], y: &[f64]) -> NeumaierAcc {
    let mut acc = NeumaierAcc::default();
    for (&a, &b) in x.iter().zip(y.iter()) {
        acc.add(a * b);
    }
    acc
}

// ---------------------------------------------------------------------------
// BLAS-1: Real & Complex SoA Vector Primitives
// ---------------------------------------------------------------------------

/// `y[i] += alpha * x[i]` with deterministic parallel chunk execution on native.
pub fn axpy(alpha: f64, x: &[f64], y: &mut [f64], cfg: &ComputeConfig) -> Result<(), ComputeError> {
    cfg.validate()?;
    if !alpha.is_finite() {
        return Err(ComputeError::NonFiniteInput {
            op: "axpy(alpha)",
            index: 0,
        });
    }
    if x.len() != y.len() {
        return Err(ComputeError::DimensionMismatch {
            op: "axpy",
            expected: format!("len == {}", y.len()),
            actual: format!("x.len() == {}", x.len()),
        });
    }
    if x.is_empty() || alpha == 0.0 {
        return Ok(());
    }
    let n_blocks = x.len().div_ceil(DET_REDUCE_BLOCK);
    let threads = effective_threads(cfg, n_blocks);

    #[cfg(not(target_arch = "wasm32"))]
    if threads > 1 {
        let chunk = x.len().div_ceil(threads);
        std::thread::scope(|s| {
            for (xc, yc) in x.chunks(chunk).zip(y.chunks_mut(chunk)) {
                s.spawn(move || {
                    for (yi, &xi) in yc.iter_mut().zip(xc.iter()) {
                        *yi += alpha * xi;
                    }
                });
            }
        });
        return Ok(());
    }

    let _ = threads;
    for (yi, &xi) in y.iter_mut().zip(x.iter()) {
        *yi += alpha * xi;
    }
    Ok(())
}

/// Deterministic Neumaier-compensated inner product `sum_i x[i] * y[i]`.
/// Bit-identical across any `num_threads >= 1` and across native / `wasm32`.
pub fn dot(x: &[f64], y: &[f64], cfg: &ComputeConfig) -> Result<f64, ComputeError> {
    cfg.validate()?;
    if x.len() != y.len() {
        return Err(ComputeError::DimensionMismatch {
            op: "dot",
            expected: format!("len == {}", x.len()),
            actual: format!("y.len() == {}", y.len()),
        });
    }
    if x.is_empty() {
        return Ok(0.0);
    }
    let n_blocks = x.len().div_ceil(DET_REDUCE_BLOCK);
    let mut partials = vec![NeumaierAcc::default(); n_blocks];
    let threads = effective_threads(cfg, n_blocks);

    #[cfg(not(target_arch = "wasm32"))]
    if threads > 1 {
        let blocks_per_thread = n_blocks.div_ceil(threads);
        std::thread::scope(|s| {
            for (t_idx, part_slice) in partials.chunks_mut(blocks_per_thread).enumerate() {
                let b_start = t_idx * blocks_per_thread;
                s.spawn(move || {
                    for (offset, slot) in part_slice.iter_mut().enumerate() {
                        let b = b_start + offset;
                        let lo = b * DET_REDUCE_BLOCK;
                        let hi = (lo + DET_REDUCE_BLOCK).min(x.len());
                        *slot = dot_block(&x[lo..hi], &y[lo..hi]);
                    }
                });
            }
        });
        return Ok(reduce_neumaier_tree(partials));
    }

    let _ = threads;
    for (b, slot) in partials.iter_mut().enumerate() {
        let lo = b * DET_REDUCE_BLOCK;
        let hi = (lo + DET_REDUCE_BLOCK).min(x.len());
        *slot = dot_block(&x[lo..hi], &y[lo..hi]);
    }
    Ok(reduce_neumaier_tree(partials))
}

/// Overflow- and underflow-safe Euclidean norm `||x||_2` using fixed-block
/// deterministic binary-tree Neumaier reduction.
pub fn nrm2(x: &[f64], cfg: &ComputeConfig) -> Result<f64, ComputeError> {
    cfg.validate()?;
    if x.is_empty() {
        return Ok(0.0);
    }
    let mut max_abs = 0.0_f64;
    for (i, &v) in x.iter().enumerate() {
        if !v.is_finite() {
            return Err(ComputeError::NonFiniteInput {
                op: "nrm2",
                index: i,
            });
        }
        let a = v.abs();
        if a > max_abs {
            max_abs = a;
        }
    }
    if max_abs == 0.0 {
        return Ok(0.0);
    }

    let inv_scale = 1.0 / max_abs;
    let n_blocks = x.len().div_ceil(DET_REDUCE_BLOCK);
    let mut partials = vec![NeumaierAcc::default(); n_blocks];
    let threads = effective_threads(cfg, n_blocks);

    let eval_block = |slice: &[f64]| -> NeumaierAcc {
        let mut acc = NeumaierAcc::default();
        for &v in slice {
            let s = v * inv_scale;
            acc.add(s * s);
        }
        acc
    };

    #[cfg(not(target_arch = "wasm32"))]
    if threads > 1 {
        let blocks_per_thread = n_blocks.div_ceil(threads);
        std::thread::scope(|s| {
            for (t_idx, part_slice) in partials.chunks_mut(blocks_per_thread).enumerate() {
                let b_start = t_idx * blocks_per_thread;
                s.spawn(move || {
                    for (offset, slot) in part_slice.iter_mut().enumerate() {
                        let b = b_start + offset;
                        let lo = b * DET_REDUCE_BLOCK;
                        let hi = (lo + DET_REDUCE_BLOCK).min(x.len());
                        *slot = eval_block(&x[lo..hi]);
                    }
                });
            }
        });
        return Ok(max_abs * reduce_neumaier_tree(partials).sqrt());
    }

    let _ = threads;
    for (b, slot) in partials.iter_mut().enumerate() {
        let lo = b * DET_REDUCE_BLOCK;
        let hi = (lo + DET_REDUCE_BLOCK).min(x.len());
        *slot = eval_block(&x[lo..hi]);
    }
    Ok(max_abs * reduce_neumaier_tree(partials).sqrt())
}

/// Structure-of-Arrays (SoA) complex vector view `(re[], im[])` for SIMD-friendly
/// quantum statevectors and frequency-domain RF/EM linear algebra.
#[derive(Debug, Clone, Copy)]
pub struct ComplexSoaSlice<'a> {
    pub re: &'a [f64],
    pub im: &'a [f64],
}

impl<'a> ComplexSoaSlice<'a> {
    pub fn new(re: &'a [f64], im: &'a [f64]) -> Result<Self, ComputeError> {
        if re.len() != im.len() {
            return Err(ComputeError::DimensionMismatch {
                op: "ComplexSoaSlice::new",
                expected: format!("im.len() == {}", re.len()),
                actual: format!("im.len() == {}", im.len()),
            });
        }
        Ok(Self { re, im })
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.re.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.re.is_empty()
    }
}

/// Mutable Structure-of-Arrays (SoA) complex vector view `(re[], im[])`.
#[derive(Debug)]
pub struct ComplexSoaMut<'a> {
    pub re: &'a mut [f64],
    pub im: &'a mut [f64],
}

impl<'a> ComplexSoaMut<'a> {
    pub fn new(re: &'a mut [f64], im: &'a mut [f64]) -> Result<Self, ComputeError> {
        if re.len() != im.len() {
            return Err(ComputeError::DimensionMismatch {
                op: "ComplexSoaMut::new",
                expected: format!("im.len() == {}", re.len()),
                actual: format!("im.len() == {}", im.len()),
            });
        }
        Ok(Self { re, im })
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.re.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.re.is_empty()
    }
}

/// Complex SoA `y += alpha * x`.
pub fn complex_axpy(
    alpha_re: f64,
    alpha_im: f64,
    x: ComplexSoaSlice<'_>,
    y: ComplexSoaMut<'_>,
    cfg: &ComputeConfig,
) -> Result<(), ComputeError> {
    cfg.validate()?;
    if !alpha_re.is_finite() || !alpha_im.is_finite() {
        return Err(ComputeError::NonFiniteInput {
            op: "complex_axpy(alpha)",
            index: 0,
        });
    }
    if x.len() != y.len() {
        return Err(ComputeError::DimensionMismatch {
            op: "complex_axpy",
            expected: format!("len == {}", y.len()),
            actual: format!("x.len() == {}", x.len()),
        });
    }
    if x.is_empty() || (alpha_re == 0.0 && alpha_im == 0.0) {
        return Ok(());
    }
    let n_blocks = x.len().div_ceil(DET_REDUCE_BLOCK);
    let threads = effective_threads(cfg, n_blocks);

    #[cfg(not(target_arch = "wasm32"))]
    if threads > 1 {
        let chunk = x.len().div_ceil(threads);
        std::thread::scope(|s| {
            for (((xr, xi), yr), yi) in
                x.re.chunks(chunk)
                    .zip(x.im.chunks(chunk))
                    .zip(y.re.chunks_mut(chunk))
                    .zip(y.im.chunks_mut(chunk))
            {
                s.spawn(move || {
                    for k in 0..xr.len() {
                        yr[k] += alpha_re * xr[k] - alpha_im * xi[k];
                        yi[k] += alpha_re * xi[k] + alpha_im * xr[k];
                    }
                });
            }
        });
        return Ok(());
    }

    let _ = threads;
    for k in 0..x.len() {
        y.re[k] += alpha_re * x.re[k] - alpha_im * x.im[k];
        y.im[k] += alpha_re * x.im[k] + alpha_im * x.re[k];
    }
    Ok(())
}

/// Deterministic Hermitian inner product `<x, y> = sum_i conj(x[i]) * y[i]`.
pub fn complex_dot_conj(
    x: ComplexSoaSlice<'_>,
    y: ComplexSoaSlice<'_>,
    cfg: &ComputeConfig,
) -> Result<(f64, f64), ComputeError> {
    cfg.validate()?;
    if x.len() != y.len() {
        return Err(ComputeError::DimensionMismatch {
            op: "complex_dot_conj",
            expected: format!("len == {}", x.len()),
            actual: format!("y.len() == {}", y.len()),
        });
    }
    if x.is_empty() {
        return Ok((0.0, 0.0));
    }
    let n_blocks = x.len().div_ceil(DET_REDUCE_BLOCK);
    let mut part_re = vec![NeumaierAcc::default(); n_blocks];
    let mut part_im = vec![NeumaierAcc::default(); n_blocks];
    let threads = effective_threads(cfg, n_blocks);

    let eval_range = |lo: usize, hi: usize| -> (NeumaierAcc, NeumaierAcc) {
        let mut ar = NeumaierAcc::default();
        let mut ai = NeumaierAcc::default();
        for k in lo..hi {
            ar.add(x.re[k] * y.re[k] + x.im[k] * y.im[k]);
            ai.add(x.re[k] * y.im[k] - x.im[k] * y.re[k]);
        }
        (ar, ai)
    };

    #[cfg(not(target_arch = "wasm32"))]
    if threads > 1 {
        let blocks_per_thread = n_blocks.div_ceil(threads);
        std::thread::scope(|s| {
            for (t_idx, (pr, pi)) in part_re
                .chunks_mut(blocks_per_thread)
                .zip(part_im.chunks_mut(blocks_per_thread))
                .enumerate()
            {
                let b_start = t_idx * blocks_per_thread;
                s.spawn(move || {
                    for offset in 0..pr.len() {
                        let b = b_start + offset;
                        let lo = b * DET_REDUCE_BLOCK;
                        let hi = (lo + DET_REDUCE_BLOCK).min(x.len());
                        let (ar, ai) = eval_range(lo, hi);
                        pr[offset] = ar;
                        pi[offset] = ai;
                    }
                });
            }
        });
        return Ok((reduce_neumaier_tree(part_re), reduce_neumaier_tree(part_im)));
    }

    let _ = threads;
    for b in 0..n_blocks {
        let lo = b * DET_REDUCE_BLOCK;
        let hi = (lo + DET_REDUCE_BLOCK).min(x.len());
        let (ar, ai) = eval_range(lo, hi);
        part_re[b] = ar;
        part_im[b] = ai;
    }
    Ok((reduce_neumaier_tree(part_re), reduce_neumaier_tree(part_im)))
}

// ---------------------------------------------------------------------------
// BLAS-2: Validated Sparse CSR Matrix-Vector Product (`spmv_csr`)
// ---------------------------------------------------------------------------

fn validate_csr_structure(
    nrows: usize,
    ncols: usize,
    row_ptr: &[usize],
    col_idx: &[usize],
) -> Result<(), ComputeError> {
    if row_ptr.len() != nrows + 1 {
        return Err(ComputeError::MalformedSparseMatrix {
            reason: format!("row_ptr.len()={} != nrows+1 ({})", row_ptr.len(), nrows + 1),
        });
    }
    if row_ptr[0] != 0 {
        return Err(ComputeError::MalformedSparseMatrix {
            reason: format!("row_ptr[0] must be 0, got {}", row_ptr[0]),
        });
    }
    for w in row_ptr.windows(2) {
        if w[1] < w[0] {
            return Err(ComputeError::MalformedSparseMatrix {
                reason: format!("row_ptr is non-monotone ({} -> {})", w[0], w[1]),
            });
        }
    }
    if row_ptr[nrows] != col_idx.len() {
        return Err(ComputeError::MalformedSparseMatrix {
            reason: format!(
                "row_ptr[nrows]={} != col_idx.len()={}",
                row_ptr[nrows],
                col_idx.len()
            ),
        });
    }
    if let Some(&bad_col) = col_idx.iter().find(|&&c| c >= ncols) {
        return Err(ComputeError::MalformedSparseMatrix {
            reason: format!("col_idx {bad_col} out of bounds for ncols={ncols}"),
        });
    }
    Ok(())
}

/// Validated zero-copy Compressed Sparse Row (CSR) view over real `f64` values.
#[derive(Debug, Clone, Copy)]
pub struct CsrMatrixRef<'a> {
    pub nrows: usize,
    pub ncols: usize,
    pub row_ptr: &'a [usize],
    pub col_idx: &'a [usize],
    pub values: &'a [f64],
}

impl<'a> CsrMatrixRef<'a> {
    pub fn new(
        nrows: usize,
        ncols: usize,
        row_ptr: &'a [usize],
        col_idx: &'a [usize],
        values: &'a [f64],
    ) -> Result<Self, ComputeError> {
        validate_csr_structure(nrows, ncols, row_ptr, col_idx)?;
        if values.len() != col_idx.len() {
            return Err(ComputeError::MalformedSparseMatrix {
                reason: format!(
                    "values.len()={} != col_idx.len()={}",
                    values.len(),
                    col_idx.len()
                ),
            });
        }
        Ok(Self {
            nrows,
            ncols,
            row_ptr,
            col_idx,
            values,
        })
    }
}

/// Validated zero-copy Complex SoA CSR view sharing one sparsity structure.
#[derive(Debug, Clone, Copy)]
pub struct ComplexCsrMatrixRef<'a> {
    pub nrows: usize,
    pub ncols: usize,
    pub row_ptr: &'a [usize],
    pub col_idx: &'a [usize],
    pub val_re: &'a [f64],
    pub val_im: &'a [f64],
}

impl<'a> ComplexCsrMatrixRef<'a> {
    pub fn new(
        nrows: usize,
        ncols: usize,
        row_ptr: &'a [usize],
        col_idx: &'a [usize],
        val_re: &'a [f64],
        val_im: &'a [f64],
    ) -> Result<Self, ComputeError> {
        validate_csr_structure(nrows, ncols, row_ptr, col_idx)?;
        if val_re.len() != col_idx.len() || val_im.len() != col_idx.len() {
            return Err(ComputeError::MalformedSparseMatrix {
                reason: format!(
                    "complex CSR value lengths ({}, {}) != col_idx.len() ({})",
                    val_re.len(),
                    val_im.len(),
                    col_idx.len()
                ),
            });
        }
        Ok(Self {
            nrows,
            ncols,
            row_ptr,
            col_idx,
            val_re,
            val_im,
        })
    }
}

/// Real sparse matrix-vector multiply `y = A * x` (per-row Neumaier sum, bit-identical across thread counts).
pub fn spmv_csr(
    a: &CsrMatrixRef<'_>,
    x: &[f64],
    y: &mut [f64],
    cfg: &ComputeConfig,
) -> Result<(), ComputeError> {
    cfg.validate()?;
    if x.len() != a.ncols {
        return Err(ComputeError::DimensionMismatch {
            op: "spmv_csr(x)",
            expected: format!("len == {}", a.ncols),
            actual: format!("len == {}", x.len()),
        });
    }
    if y.len() != a.nrows {
        return Err(ComputeError::DimensionMismatch {
            op: "spmv_csr(y)",
            expected: format!("len == {}", a.nrows),
            actual: format!("len == {}", y.len()),
        });
    }
    if a.nrows == 0 {
        return Ok(());
    }
    let threads = effective_threads(cfg, a.nrows);

    #[cfg(not(target_arch = "wasm32"))]
    if threads > 1 && a.nrows >= 256 {
        let rows_per_thread = a.nrows.div_ceil(threads);
        std::thread::scope(|s| {
            for (t_idx, y_chunk) in y.chunks_mut(rows_per_thread).enumerate() {
                let r_start = t_idx * rows_per_thread;
                s.spawn(move || {
                    for (offset, y_slot) in y_chunk.iter_mut().enumerate() {
                        let r = r_start + offset;
                        let mut acc = NeumaierAcc::default();
                        for idx in a.row_ptr[r]..a.row_ptr[r + 1] {
                            acc.add(a.values[idx] * x[a.col_idx[idx]]);
                        }
                        *y_slot = acc.finalize();
                    }
                });
            }
        });
        return Ok(());
    }

    let _ = threads;
    for (r, y_slot) in y.iter_mut().enumerate() {
        let mut acc = NeumaierAcc::default();
        for idx in a.row_ptr[r]..a.row_ptr[r + 1] {
            acc.add(a.values[idx] * x[a.col_idx[idx]]);
        }
        *y_slot = acc.finalize();
    }
    Ok(())
}

/// Complex SoA sparse matrix-vector multiply `y = A * x`.
pub fn spmv_csr_complex(
    a: &ComplexCsrMatrixRef<'_>,
    x: ComplexSoaSlice<'_>,
    y: ComplexSoaMut<'_>,
    cfg: &ComputeConfig,
) -> Result<(), ComputeError> {
    cfg.validate()?;
    if x.len() != a.ncols {
        return Err(ComputeError::DimensionMismatch {
            op: "spmv_csr_complex(x)",
            expected: format!("len == {}", a.ncols),
            actual: format!("len == {}", x.len()),
        });
    }
    if y.len() != a.nrows {
        return Err(ComputeError::DimensionMismatch {
            op: "spmv_csr_complex(y)",
            expected: format!("len == {}", a.nrows),
            actual: format!("len == {}", y.len()),
        });
    }
    if a.nrows == 0 {
        return Ok(());
    }
    let threads = effective_threads(cfg, a.nrows);

    #[cfg(not(target_arch = "wasm32"))]
    if threads > 1 && a.nrows >= 256 {
        let rows_per_thread = a.nrows.div_ceil(threads);
        std::thread::scope(|s| {
            for (t_idx, (yr_chunk, yi_chunk)) in
                y.re.chunks_mut(rows_per_thread)
                    .zip(y.im.chunks_mut(rows_per_thread))
                    .enumerate()
            {
                let r_start = t_idx * rows_per_thread;
                s.spawn(move || {
                    for offset in 0..yr_chunk.len() {
                        let r = r_start + offset;
                        let mut ar = NeumaierAcc::default();
                        let mut ai = NeumaierAcc::default();
                        for idx in a.row_ptr[r]..a.row_ptr[r + 1] {
                            let c = a.col_idx[idx];
                            let vr = a.val_re[idx];
                            let vi = a.val_im[idx];
                            let xr = x.re[c];
                            let xi = x.im[c];
                            ar.add(vr * xr - vi * xi);
                            ai.add(vr * xi + vi * xr);
                        }
                        yr_chunk[offset] = ar.finalize();
                        yi_chunk[offset] = ai.finalize();
                    }
                });
            }
        });
        return Ok(());
    }

    let _ = threads;
    for r in 0..a.nrows {
        let mut ar = NeumaierAcc::default();
        let mut ai = NeumaierAcc::default();
        for idx in a.row_ptr[r]..a.row_ptr[r + 1] {
            let c = a.col_idx[idx];
            let vr = a.val_re[idx];
            let vi = a.val_im[idx];
            let xr = x.re[c];
            let xi = x.im[c];
            ar.add(vr * xr - vi * xi);
            ai.add(vr * xi + vi * xr);
        }
        y.re[r] = ar.finalize();
        y.im[r] = ai.finalize();
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// BLAS-3: Cache-Tiled Dense Real & SoA Complex GEMM
// ---------------------------------------------------------------------------

/// Cache-tiled row-major matrix multiplication `C = alpha * A * B + beta * C`,
/// where `A` is `m x k`, `B` is `k x n`, and `C` is `m x n`.
/// Parallelized over disjoint row tiles on native; bit-identical across thread counts.
#[allow(clippy::too_many_arguments)]
pub fn gemm_f64(
    m: usize,
    n: usize,
    k: usize,
    alpha: f64,
    a: &[f64],
    b: &[f64],
    beta: f64,
    c: &mut [f64],
    cfg: &ComputeConfig,
) -> Result<(), ComputeError> {
    cfg.validate()?;
    if !alpha.is_finite() || !beta.is_finite() {
        return Err(ComputeError::NonFiniteInput {
            op: "gemm_f64(alpha/beta)",
            index: 0,
        });
    }
    let expected_a = m
        .checked_mul(k)
        .ok_or_else(|| ComputeError::InvalidConfig {
            reason: "m * k overflow".into(),
        })?;
    let expected_b = k
        .checked_mul(n)
        .ok_or_else(|| ComputeError::InvalidConfig {
            reason: "k * n overflow".into(),
        })?;
    let expected_c = m
        .checked_mul(n)
        .ok_or_else(|| ComputeError::InvalidConfig {
            reason: "m * n overflow".into(),
        })?;
    if a.len() != expected_a {
        return Err(ComputeError::DimensionMismatch {
            op: "gemm_f64(A)",
            expected: format!("{m}x{k} ({expected_a})"),
            actual: format!("{}", a.len()),
        });
    }
    if b.len() != expected_b {
        return Err(ComputeError::DimensionMismatch {
            op: "gemm_f64(B)",
            expected: format!("{k}x{n} ({expected_b})"),
            actual: format!("{}", b.len()),
        });
    }
    if c.len() != expected_c {
        return Err(ComputeError::DimensionMismatch {
            op: "gemm_f64(C)",
            expected: format!("{m}x{n} ({expected_c})"),
            actual: format!("{}", c.len()),
        });
    }
    if m == 0 || n == 0 {
        return Ok(());
    }

    let tile = cfg.tile_size;
    let eval_row_band = |r_start: usize, r_count: usize, c_band: &mut [f64]| {
        if beta == 0.0 {
            c_band.fill(0.0);
        } else if (beta - 1.0).abs() > 0.0 {
            for v in c_band.iter_mut() {
                *v *= beta;
            }
        }
        if alpha == 0.0 || k == 0 {
            return;
        }
        let mut p0 = 0;
        while p0 < k {
            let p_end = (p0 + tile).min(k);
            let mut j0 = 0;
            while j0 < n {
                let j_end = (j0 + tile).min(n);
                for local_i in 0..r_count {
                    let i = r_start + local_i;
                    let c_row = &mut c_band[(local_i * n + j0)..(local_i * n + j_end)];
                    let a_row = &a[(i * k)..];
                    for p in p0..p_end {
                        let a_ip = alpha * a_row[p];
                        let b_row = &b[(p * n + j0)..(p * n + j_end)];
                        for (c_slot, &b_pj) in c_row.iter_mut().zip(b_row.iter()) {
                            *c_slot += a_ip * b_pj;
                        }
                    }
                }
                j0 = j_end;
            }
            p0 = p_end;
        }
    };

    let row_tiles = m.div_ceil(tile);
    let threads = effective_threads(cfg, row_tiles);

    #[cfg(not(target_arch = "wasm32"))]
    if threads > 1 && m >= 16 {
        let rows_per_thread = m.div_ceil(threads);
        std::thread::scope(|s| {
            for (t_idx, c_band) in c.chunks_mut(rows_per_thread * n).enumerate() {
                let r_start = t_idx * rows_per_thread;
                let r_count = c_band.len() / n;
                s.spawn(move || {
                    eval_row_band(r_start, r_count, c_band);
                });
            }
        });
        return Ok(());
    }

    let _ = threads;
    eval_row_band(0, m, c);
    Ok(())
}

/// Cache-tiled row-major complex SoA matrix multiplication `C = alpha * A * B + beta * C`.
#[allow(clippy::too_many_arguments)]
pub fn gemm_complex_soa(
    m: usize,
    n: usize,
    k: usize,
    alpha_re: f64,
    alpha_im: f64,
    a: ComplexSoaSlice<'_>,
    b: ComplexSoaSlice<'_>,
    beta_re: f64,
    beta_im: f64,
    c: ComplexSoaMut<'_>,
    cfg: &ComputeConfig,
) -> Result<(), ComputeError> {
    cfg.validate()?;
    if !alpha_re.is_finite()
        || !alpha_im.is_finite()
        || !beta_re.is_finite()
        || !beta_im.is_finite()
    {
        return Err(ComputeError::NonFiniteInput {
            op: "gemm_complex_soa(alpha/beta)",
            index: 0,
        });
    }
    let expected_a = m
        .checked_mul(k)
        .ok_or_else(|| ComputeError::InvalidConfig {
            reason: "m * k overflow".into(),
        })?;
    let expected_b = k
        .checked_mul(n)
        .ok_or_else(|| ComputeError::InvalidConfig {
            reason: "k * n overflow".into(),
        })?;
    let expected_c = m
        .checked_mul(n)
        .ok_or_else(|| ComputeError::InvalidConfig {
            reason: "m * n overflow".into(),
        })?;
    if a.len() != expected_a {
        return Err(ComputeError::DimensionMismatch {
            op: "gemm_complex_soa(A)",
            expected: format!("{m}x{k} ({expected_a})"),
            actual: format!("{}", a.len()),
        });
    }
    if b.len() != expected_b {
        return Err(ComputeError::DimensionMismatch {
            op: "gemm_complex_soa(B)",
            expected: format!("{k}x{n} ({expected_b})"),
            actual: format!("{}", b.len()),
        });
    }
    if c.len() != expected_c {
        return Err(ComputeError::DimensionMismatch {
            op: "gemm_complex_soa(C)",
            expected: format!("{m}x{n} ({expected_c})"),
            actual: format!("{}", c.len()),
        });
    }
    if m == 0 || n == 0 {
        return Ok(());
    }

    let tile = cfg.tile_size;
    let eval_band = |r_start: usize, r_count: usize, cr: &mut [f64], ci: &mut [f64]| {
        if beta_re == 0.0 && beta_im == 0.0 {
            cr.fill(0.0);
            ci.fill(0.0);
        } else if (beta_re - 1.0).abs() > 0.0 || beta_im != 0.0 {
            for idx in 0..cr.len() {
                let re0 = cr[idx];
                let im0 = ci[idx];
                cr[idx] = beta_re * re0 - beta_im * im0;
                ci[idx] = beta_re * im0 + beta_im * re0;
            }
        }
        if (alpha_re == 0.0 && alpha_im == 0.0) || k == 0 {
            return;
        }
        let mut p0 = 0;
        while p0 < k {
            let p_end = (p0 + tile).min(k);
            let mut j0 = 0;
            while j0 < n {
                let j_end = (j0 + tile).min(n);
                for local_i in 0..r_count {
                    let i = r_start + local_i;
                    let c_off = local_i * n + j0;
                    let cr_row = &mut cr[c_off..(c_off + (j_end - j0))];
                    let ci_row = &mut ci[c_off..(c_off + (j_end - j0))];
                    for p in p0..p_end {
                        let ar = a.re[i * k + p];
                        let ai = a.im[i * k + p];
                        let sr = alpha_re * ar - alpha_im * ai;
                        let si = alpha_re * ai + alpha_im * ar;
                        let br_row = &b.re[(p * n + j0)..(p * n + j_end)];
                        let bi_row = &b.im[(p * n + j0)..(p * n + j_end)];
                        for jj in 0..(j_end - j0) {
                            let br = br_row[jj];
                            let bi = bi_row[jj];
                            cr_row[jj] += sr * br - si * bi;
                            ci_row[jj] += sr * bi + si * br;
                        }
                    }
                }
                j0 = j_end;
            }
            p0 = p_end;
        }
    };

    let row_tiles = m.div_ceil(tile);
    let threads = effective_threads(cfg, row_tiles);

    #[cfg(not(target_arch = "wasm32"))]
    if threads > 1 && m >= 16 {
        let rows_per_thread = m.div_ceil(threads);
        std::thread::scope(|s| {
            for (t_idx, (cr_band, ci_band)) in
                c.re.chunks_mut(rows_per_thread * n)
                    .zip(c.im.chunks_mut(rows_per_thread * n))
                    .enumerate()
            {
                let r_start = t_idx * rows_per_thread;
                let r_count = cr_band.len() / n;
                s.spawn(move || {
                    eval_band(r_start, r_count, cr_band, ci_band);
                });
            }
        });
        return Ok(());
    }

    let _ = threads;
    eval_band(0, m, c.re, c.im);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v3_003_neumaier_cancels_catastrophic_loss_and_nrm2_avoids_overflow_underflow() {
        let vals = [1.0e16_f64, 1.0, -1.0e16, 2.0];
        assert!((neumaier_sum(&vals) - 3.0).abs() < 1e-12);

        let cfg = ComputeConfig::with_threads(4).unwrap();
        let huge = vec![1.0e200_f64; 16];
        let nh = nrm2(&huge, &cfg).unwrap();
        assert!(nh.is_finite() && ((nh - 4.0e200).abs() / 4.0e200) < 1e-13);

        let tiny = vec![1.0e-200_f64; 16];
        let nt = nrm2(&tiny, &cfg).unwrap();
        assert!(nt.is_finite() && ((nt - 4.0e-200).abs() / 4.0e-200) < 1e-13);
    }

    #[test]
    fn v3_003_bit_identical_parallel_determinism_for_dot_nrm2_axpy_and_complex() {
        let n = 25_003usize;
        let x: Vec<f64> = (0..n)
            .map(|i| ((i as f64) * 0.00137).sin() + 1e-3 * ((i % 7) as f64))
            .collect();
        let y: Vec<f64> = (0..n).map(|i| ((i as f64) * 0.00291).cos() - 0.5).collect();

        let c1 = ComputeConfig::with_threads(1).unwrap();
        let c4 = ComputeConfig::with_threads(4).unwrap();
        let c8 = ComputeConfig::with_threads(8).unwrap();

        let d1 = dot(&x, &y, &c1).unwrap();
        let d4 = dot(&x, &y, &c4).unwrap();
        let d8 = dot(&x, &y, &c8).unwrap();
        assert_eq!(d1.to_bits(), d4.to_bits());
        assert_eq!(d1.to_bits(), d8.to_bits());

        let n1 = nrm2(&x, &c1).unwrap();
        let n8 = nrm2(&x, &c8).unwrap();
        assert_eq!(n1.to_bits(), n8.to_bits());

        let mut y1 = y.clone();
        let mut y8 = y.clone();
        axpy(2.25, &x, &mut y1, &c1).unwrap();
        axpy(2.25, &x, &mut y8, &c8).unwrap();
        assert_eq!(y1, y8);

        let cx = ComplexSoaSlice::new(&x, &y).unwrap();
        let cy = ComplexSoaSlice::new(&y, &x).unwrap();
        let (cr1, ci1) = complex_dot_conj(cx, cy, &c1).unwrap();
        let (cr8, ci8) = complex_dot_conj(cx, cy, &c8).unwrap();
        assert_eq!(cr1.to_bits(), cr8.to_bits());
        assert_eq!(ci1.to_bits(), ci8.to_bits());
    }

    #[test]
    fn v3_003_spmv_csr_50k_row_poisson_matches_naive_and_is_thread_bit_identical() {
        // 50,000-row 2D 5-point Poisson stencil (250 x 200 grid)
        let nx = 250usize;
        let ny = 200usize;
        let n = nx * ny;
        let mut row_ptr = Vec::with_capacity(n + 1);
        let mut col_idx = Vec::with_capacity(5 * n);
        let mut values = Vec::with_capacity(5 * n);
        row_ptr.push(0);
        for iy in 0..ny {
            for ix in 0..nx {
                let r = iy * nx + ix;
                if iy > 0 {
                    col_idx.push(r - nx);
                    values.push(-1.0);
                }
                if ix > 0 {
                    col_idx.push(r - 1);
                    values.push(-1.0);
                }
                col_idx.push(r);
                values.push(4.0);
                if ix + 1 < nx {
                    col_idx.push(r + 1);
                    values.push(-1.0);
                }
                if iy + 1 < ny {
                    col_idx.push(r + nx);
                    values.push(-1.0);
                }
                row_ptr.push(col_idx.len());
            }
        }
        let csr = CsrMatrixRef::new(n, n, &row_ptr, &col_idx, &values).unwrap();
        let x: Vec<f64> = (0..n).map(|i| ((i as f64) * 0.0017).sin()).collect();

        let mut y1 = vec![0.0_f64; n];
        let mut y4 = vec![0.0_f64; n];
        spmv_csr(&csr, &x, &mut y1, &ComputeConfig::with_threads(1).unwrap()).unwrap();
        spmv_csr(&csr, &x, &mut y4, &ComputeConfig::with_threads(4).unwrap()).unwrap();

        // Bit-identical across thread counts & exact match vs naive double-loop
        for r in 0..n {
            assert_eq!(y1[r].to_bits(), y4[r].to_bits());
            let mut naive = 0.0_f64;
            for idx in row_ptr[r]..row_ptr[r + 1] {
                naive += values[idx] * x[col_idx[idx]];
            }
            assert!((y1[r] - naive).abs() < 1e-13);
        }
    }

    #[test]
    fn v3_003_tiled_real_and_complex_gemm_match_naive_and_are_bit_identical() {
        let c1 = ComputeConfig::with_threads_and_tile(1, 16).unwrap();
        let c4 = ComputeConfig::with_threads_and_tile(4, 16).unwrap();

        // Non-tile-multiple dimensions (37 x 41) = (37 x 29) * (29 x 41)
        let (m, n, k) = (37, 41, 29);
        let a_re: Vec<f64> = (0..m * k).map(|i| ((i as f64) * 0.13).sin()).collect();
        let a_im: Vec<f64> = (0..m * k).map(|i| ((i as f64) * 0.07).cos()).collect();
        let b_re: Vec<f64> = (0..k * n).map(|i| ((i as f64) * 0.11).cos()).collect();
        let b_im: Vec<f64> = (0..k * n).map(|i| ((i as f64) * 0.19).sin()).collect();

        // Real GEMM
        let mut c_r1 = vec![0.25_f64; m * n];
        let mut c_r4 = c_r1.clone();
        gemm_f64(m, n, k, 1.5, &a_re, &b_re, 0.5, &mut c_r1, &c1).unwrap();
        gemm_f64(m, n, k, 1.5, &a_re, &b_re, 0.5, &mut c_r4, &c4).unwrap();
        assert_eq!(c_r1, c_r4);
        for i in 0..m {
            for j in 0..n {
                let mut ref_v = 0.5 * 0.25;
                for p in 0..k {
                    ref_v += 1.5 * a_re[i * k + p] * b_re[p * n + j];
                }
                assert!((c_r1[i * n + j] - ref_v).abs() < 1e-12);
            }
        }

        // Complex SoA GEMM
        let mut cr1 = vec![0.1_f64; m * n];
        let mut ci1 = vec![-0.2_f64; m * n];
        let mut cr4 = cr1.clone();
        let mut ci4 = ci1.clone();
        let sa = ComplexSoaSlice::new(&a_re, &a_im).unwrap();
        let sb = ComplexSoaSlice::new(&b_re, &b_im).unwrap();
        gemm_complex_soa(
            m,
            n,
            k,
            1.2,
            -0.3,
            sa,
            sb,
            0.8,
            0.1,
            ComplexSoaMut::new(&mut cr1, &mut ci1).unwrap(),
            &c1,
        )
        .unwrap();
        gemm_complex_soa(
            m,
            n,
            k,
            1.2,
            -0.3,
            sa,
            sb,
            0.8,
            0.1,
            ComplexSoaMut::new(&mut cr4, &mut ci4).unwrap(),
            &c4,
        )
        .unwrap();
        assert_eq!(cr1, cr4);
        assert_eq!(ci1, ci4);

        for i in 0..m {
            for j in 0..n {
                let mut pr = 0.0;
                let mut pi = 0.0;
                for p in 0..k {
                    let ar = a_re[i * k + p];
                    let ai = a_im[i * k + p];
                    let br = b_re[p * n + j];
                    let bi = b_im[p * n + j];
                    pr += ar * br - ai * bi;
                    pi += ar * bi + ai * br;
                }
                let ref_r = (1.2 * pr - (-0.3) * pi) + (0.8 * 0.1 - 0.1 * (-0.2));
                let ref_i = (1.2 * pi + (-0.3) * pr) + (0.8 * (-0.2) + 0.1 * 0.1);
                assert!((cr1[i * n + j] - ref_r).abs() < 1e-11);
                assert!((ci1[i * n + j] - ref_i).abs() < 1e-11);
            }
        }
    }

    #[test]
    fn v3_003_fail_closed_on_mismatches_malformed_csr_and_non_finite() {
        let cfg = ComputeConfig::default();
        assert!(ComputeConfig::with_threads(0).is_err());
        assert!(set_default_num_threads(0).is_err());
        assert!(dot(&[1.0, 2.0], &[1.0], &cfg).is_err());

        let mut y = [0.0];
        assert!(axpy(1.0, &[1.0, 2.0], &mut y, &cfg).is_err());
        assert!(axpy(f64::NAN, &[1.0], &mut y, &cfg).is_err());
        assert!(check_all_finite("test", &[1.0, f64::INFINITY, 2.0]).is_err());
        assert!(!is_all_finite(&[0.0, f64::NAN]));

        // Malformed CSR: non-monotone row_ptr and out-of-bounds col_idx
        assert!(CsrMatrixRef::new(2, 2, &[0, 2, 1], &[0, 1], &[1.0, 2.0]).is_err());
        assert!(CsrMatrixRef::new(1, 2, &[0, 1], &[2], &[1.0]).is_err());
        assert!(CsrMatrixRef::new(1, 2, &[1, 1], &[], &[]).is_err());
    }
}
