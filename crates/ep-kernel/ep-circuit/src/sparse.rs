//! Pure-Rust sparse MNA linear algebra (CSC/CSR assembly, fill-reducing
//! Minimum-Degree ordering, and Gilbert-Peierls left-looking sparse LU with
//! threshold partial row pivoting).
//!
//! Designed for unsymmetric, indefinite MNA saddle-point matrices (zero
//! diagonals on voltage-source branch rows) with zero external dependencies
//! so both native and `wasm32-unknown-unknown` targets build identically.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Triplet accumulator for O(nnz) sparse Jacobian assembly.
#[derive(Debug, Clone)]
pub struct SparseTripletBuilder {
    n: usize,
    rows: Vec<usize>,
    cols: Vec<usize>,
    vals: Vec<f64>,
}

impl SparseTripletBuilder {
    pub fn with_capacity(n: usize, est_nnz: usize) -> Self {
        Self {
            n,
            rows: Vec::with_capacity(est_nnz),
            cols: Vec::with_capacity(est_nnz),
            vals: Vec::with_capacity(est_nnz),
        }
    }

    #[inline]
    pub fn add(&mut self, row: usize, col: usize, val: f64) {
        if val != 0.0 {
            debug_assert!(row < self.n && col < self.n);
            self.rows.push(row);
            self.cols.push(col);
            self.vals.push(val);
        }
    }

    /// Compress accumulated triplets into Compressed Sparse Column (CSC) format,
    /// summing duplicate `(row, col)` entries and sorting row indices within each column.
    pub fn to_csc(&self) -> SparseCscMatrix {
        let n = self.n;
        if n == 0 {
            return SparseCscMatrix {
                n: 0,
                col_ptr: vec![0],
                row_idx: Vec::new(),
                values: Vec::new(),
            };
        }

        // Count entries per column
        let mut counts = vec![0usize; n];
        for &c in &self.cols {
            counts[c] += 1;
        }
        let mut raw_ptr = vec![0usize; n + 1];
        for c in 0..n {
            raw_ptr[c + 1] = raw_ptr[c] + counts[c];
        }
        let total = raw_ptr[n];
        let mut raw_rows = vec![0usize; total];
        let mut raw_vals = vec![0.0_f64; total];
        let mut cursor = raw_ptr[..n].to_vec();
        for idx in 0..self.vals.len() {
            let c = self.cols[idx];
            let pos = cursor[c];
            raw_rows[pos] = self.rows[idx];
            raw_vals[pos] = self.vals[idx];
            cursor[c] += 1;
        }

        // Sort each column by row index and sum duplicates
        let mut col_ptr = Vec::with_capacity(n + 1);
        let mut row_idx = Vec::with_capacity(total);
        let mut values = Vec::with_capacity(total);
        let mut col_entries: Vec<(usize, f64)> = Vec::new();
        col_ptr.push(0);

        for c in 0..n {
            let start = raw_ptr[c];
            let end = raw_ptr[c + 1];
            col_entries.clear();
            for k in start..end {
                col_entries.push((raw_rows[k], raw_vals[k]));
            }
            col_entries.sort_unstable_by_key(|&(r, _)| r);

            let mut i = 0;
            while i < col_entries.len() {
                let r = col_entries[i].0;
                let mut sum = col_entries[i].1;
                i += 1;
                while i < col_entries.len() && col_entries[i].0 == r {
                    sum += col_entries[i].1;
                    i += 1;
                }
                if sum != 0.0 {
                    row_idx.push(r);
                    values.push(sum);
                }
            }
            col_ptr.push(row_idx.len());
        }

        SparseCscMatrix {
            n,
            col_ptr,
            row_idx,
            values,
        }
    }
}

/// Square sparse matrix stored in Compressed Sparse Column (CSC) format.
#[derive(Debug, Clone)]
pub struct SparseCscMatrix {
    pub n: usize,
    pub col_ptr: Vec<usize>,
    pub row_idx: Vec<usize>,
    pub values: Vec<f64>,
}

impl SparseCscMatrix {
    #[inline]
    pub fn nnz(&self) -> usize {
        self.values.len()
    }

    /// Convert CSC to Compressed Sparse Row (CSR) format in O(n + nnz).
    pub fn to_csr(&self) -> SparseCsrMatrix {
        let n = self.n;
        let mut row_counts = vec![0usize; n];
        for &r in &self.row_idx {
            row_counts[r] += 1;
        }
        let mut row_ptr = vec![0usize; n + 1];
        for r in 0..n {
            row_ptr[r + 1] = row_ptr[r] + row_counts[r];
        }
        let nnz = row_ptr[n];
        let mut col_idx = vec![0usize; nnz];
        let mut values = vec![0.0_f64; nnz];
        let mut cursor = row_ptr[..n].to_vec();

        // Iterating columns in ascending order preserves sorted col_idx per row.
        for c in 0..n {
            for k in self.col_ptr[c]..self.col_ptr[c + 1] {
                let r = self.row_idx[k];
                let pos = cursor[r];
                col_idx[pos] = c;
                values[pos] = self.values[k];
                cursor[r] += 1;
            }
        }

        SparseCsrMatrix {
            n,
            row_ptr,
            col_idx,
            values,
        }
    }

    /// Compute `y = A * x` in O(nnz).
    pub fn matvec(&self, x: &[f64]) -> Vec<f64> {
        let mut y = vec![0.0_f64; self.n];
        for (c, &xc) in x.iter().enumerate().take(self.n) {
            if xc == 0.0 {
                continue;
            }
            for k in self.col_ptr[c]..self.col_ptr[c + 1] {
                y[self.row_idx[k]] += self.values[k] * xc;
            }
        }
        y
    }

    /// Build symmetrically permuted matrix `B = P^T * A * P` where
    /// `B[i, j] = A[perm[i], perm[j]]`.
    pub fn permute_symmetric(&self, perm: &[usize]) -> SparseCscMatrix {
        let n = self.n;
        debug_assert_eq!(perm.len(), n);
        let mut inv_perm = vec![0usize; n];
        for (new_idx, &old_idx) in perm.iter().enumerate() {
            inv_perm[old_idx] = new_idx;
        }

        let mut col_ptr = Vec::with_capacity(n + 1);
        let mut row_idx = Vec::with_capacity(self.values.len());
        let mut values = Vec::with_capacity(self.values.len());
        let mut buf: Vec<(usize, f64)> = Vec::new();
        col_ptr.push(0);

        for &old_col in perm {
            buf.clear();
            for k in self.col_ptr[old_col]..self.col_ptr[old_col + 1] {
                buf.push((inv_perm[self.row_idx[k]], self.values[k]));
            }
            buf.sort_unstable_by_key(|&(r, _)| r);
            for &(r, v) in &buf {
                row_idx.push(r);
                values.push(v);
            }
            col_ptr.push(row_idx.len());
        }

        SparseCscMatrix {
            n,
            col_ptr,
            row_idx,
            values,
        }
    }
}

/// Square sparse matrix stored in Compressed Sparse Row (CSR) format.
#[derive(Debug, Clone)]
pub struct SparseCsrMatrix {
    pub n: usize,
    pub row_ptr: Vec<usize>,
    pub col_idx: Vec<usize>,
    pub values: Vec<f64>,
}

impl SparseCsrMatrix {
    #[inline]
    pub fn nnz(&self) -> usize {
        self.values.len()
    }

    /// Compute `y = A * x` in O(nnz).
    pub fn matvec(&self, x: &[f64]) -> Vec<f64> {
        let mut y = vec![0.0_f64; self.n];
        for (r, yr) in y.iter_mut().enumerate() {
            let mut sum = 0.0;
            for k in self.row_ptr[r]..self.row_ptr[r + 1] {
                sum += self.values[k] * x[self.col_idx[k]];
            }
            *yr = sum;
        }
        y
    }
}

/// Compute a fill-reducing symmetric permutation `perm` via Minimum-Degree
/// elimination on the symmetrized graph `G(A + A^T)`.
///
/// High-degree hub nodes (e.g., global `VDD`/clock rails) are deferred to the
/// end of the elimination order so they form a fill-free arrowhead border.
pub fn fill_reducing_ordering(a: &SparseCscMatrix) -> Vec<usize> {
    let n = a.n;
    if n <= 2 {
        return (0..n).collect();
    }

    // Build symmetric undirected adjacency lists of A + A^T (without self-loops).
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for c in 0..n {
        for k in a.col_ptr[c]..a.col_ptr[c + 1] {
            let r = a.row_idx[k];
            if r != c {
                adj[c].push(r);
                adj[r].push(c);
            }
        }
    }
    for nbrs in &mut adj {
        nbrs.sort_unstable();
        nbrs.dedup();
    }

    // Defer dense global hubs (rails/buses) to the tail (arrowhead ordering).
    let hub_threshold = 48usize.max(n / 8);
    let mut eliminated = vec![false; n];
    let mut hubs: Vec<(usize, usize)> = Vec::new();
    let mut heap: BinaryHeap<Reverse<(usize, usize)>> = BinaryHeap::with_capacity(n);

    for (u, nbrs) in adj.iter().enumerate() {
        if nbrs.len() > hub_threshold {
            eliminated[u] = true;
            hubs.push((nbrs.len(), u));
        } else {
            heap.push(Reverse((nbrs.len(), u)));
        }
    }

    let mut deg: Vec<usize> = adj
        .iter()
        .map(|nbrs| nbrs.iter().filter(|&&v| !eliminated[v]).count())
        .collect();
    // Re-seed heap with active non-hub degrees.
    heap.clear();
    for u in 0..n {
        if !eliminated[u] {
            heap.push(Reverse((deg[u], u)));
        }
    }

    let mut perm = Vec::with_capacity(n);
    let mut active_nbrs: Vec<usize> = Vec::new();

    while let Some(Reverse((d_popped, u))) = heap.pop() {
        if eliminated[u] || d_popped != deg[u] {
            continue;
        }
        eliminated[u] = true;
        perm.push(u);

        active_nbrs.clear();
        for &v in &adj[u] {
            if !eliminated[v] {
                active_nbrs.push(v);
            }
        }

        // Exact clique fill-in for sparse neighborhoods; bounded approximate
        // degree update for denser neighborhoods to keep ordering O(nnz).
        if active_nbrs.len() <= 24 {
            for i in 0..active_nbrs.len() {
                let vi = active_nbrs[i];
                for &vj in &active_nbrs[i + 1..] {
                    if adj[vi].binary_search(&vj).is_err() {
                        let pos_i = adj[vi].partition_point(|&x| x < vj);
                        adj[vi].insert(pos_i, vj);
                        let pos_j = adj[vj].partition_point(|&x| x < vi);
                        adj[vj].insert(pos_j, vi);
                        deg[vi] += 1;
                        deg[vj] += 1;
                    }
                }
            }
        }

        for &v in &active_nbrs {
            deg[v] = deg[v].saturating_sub(1);
            heap.push(Reverse((deg[v], v)));
        }
    }

    // Any remaining unvisited nodes (defensive) + deferred hubs sorted by ascending degree.
    for (u, &elim) in eliminated.iter().enumerate() {
        if !elim {
            perm.push(u);
        }
    }
    hubs.sort_unstable();
    for &(_, h) in &hubs {
        perm.push(h);
    }

    debug_assert_eq!(perm.len(), n);
    perm
}

/// Gilbert-Peierls left-looking sparse LU factorization with threshold partial
/// row pivoting over a fill-reduced symmetric permutation `perm`:
/// `P * (Q^T * A * Q) = L * U`.
#[derive(Debug, Clone)]
pub struct SparseLuFactor {
    n: usize,
    perm: Vec<usize>,
    /// Row pivot order: `row_perm[k]` is the row (in `Q^T A Q` coords) chosen at step `k`.
    row_perm: Vec<usize>,
    /// Inverse row pivot map: `pinv[r] = k` iff `row_perm[k] == r`.
    pinv: Vec<usize>,
    l_col_ptr: Vec<usize>,
    l_row_idx: Vec<usize>,
    l_val: Vec<f64>,
    u_col_ptr: Vec<usize>,
    u_row_idx: Vec<usize>,
    u_val: Vec<f64>,
}

impl SparseLuFactor {
    /// Factorize `a` computing a fresh Minimum-Degree fill-reducing ordering.
    pub fn factorize(a: &SparseCscMatrix) -> Self {
        let perm = fill_reducing_ordering(a);
        Self::factorize_with_ordering(a, &perm, 0.1)
    }

    /// Factorize `a` reusing a precomputed fill-reducing ordering `perm` and
    /// threshold partial pivoting tolerance `pivot_tol` in `(0.0, 1.0]`.
    pub fn factorize_with_ordering(a: &SparseCscMatrix, perm: &[usize], pivot_tol: f64) -> Self {
        let n = a.n;
        if n == 0 {
            return Self {
                n: 0,
                perm: Vec::new(),
                row_perm: Vec::new(),
                pinv: Vec::new(),
                l_col_ptr: vec![0],
                l_row_idx: Vec::new(),
                l_val: Vec::new(),
                u_col_ptr: vec![0],
                u_row_idx: Vec::new(),
                u_val: Vec::new(),
            };
        }

        let ap = a.permute_symmetric(perm);
        let est_nnz = (ap.nnz() * 3).max(n * 4);

        let mut l_col_ptr = Vec::with_capacity(n + 1);
        let mut l_row_idx = Vec::with_capacity(est_nnz);
        let mut l_val: Vec<f64> = Vec::with_capacity(est_nnz);
        l_col_ptr.push(0);

        let mut u_col_ptr = Vec::with_capacity(n + 1);
        let mut u_row_idx = Vec::with_capacity(est_nnz);
        let mut u_val: Vec<f64> = Vec::with_capacity(est_nnz);
        u_col_ptr.push(0);

        let mut row_perm = vec![usize::MAX; n];
        let mut pinv = vec![usize::MAX; n];

        // O(n) reusable workspaces (never O(n)-cleared per column).
        let mut x_work = vec![0.0_f64; n];
        let mut row_mark = vec![0usize; n];
        let mut col_mark = vec![0usize; n];
        let mut touched_rows: Vec<usize> = Vec::with_capacity(64);
        let mut post_order: Vec<usize> = Vec::with_capacity(64);
        let mut dfs_stack: Vec<(usize, usize)> = Vec::with_capacity(64);
        let mut mark = 0usize;
        let mut next_free_row = 0usize;

        for k in 0..n {
            mark += 1;
            touched_rows.clear();
            post_order.clear();

            // 1. Scatter column k of A into x_work and run iterative DFS reach
            //    over already-pivoted columns in L[:, 0..k].
            for idx in ap.col_ptr[k]..ap.col_ptr[k + 1] {
                let r = ap.row_idx[idx];
                let val = ap.values[idx];
                if row_mark[r] != mark {
                    row_mark[r] = mark;
                    x_work[r] = val;
                    touched_rows.push(r);
                } else {
                    x_work[r] += val;
                }

                let j0 = pinv[r];
                if j0 != usize::MAX && col_mark[j0] != mark {
                    col_mark[j0] = mark;
                    dfs_stack.push((j0, l_col_ptr[j0]));
                    while let Some((u, ptr)) = dfs_stack.last_mut() {
                        let u_col = *u;
                        let end = l_col_ptr[u_col + 1];
                        let mut descended = false;
                        while *ptr < end {
                            let child_row = l_row_idx[*ptr];
                            *ptr += 1;
                            let v = pinv[child_row];
                            if v != usize::MAX && col_mark[v] != mark {
                                col_mark[v] = mark;
                                dfs_stack.push((v, l_col_ptr[v]));
                                descended = true;
                                break;
                            }
                        }
                        if !descended {
                            let finished = dfs_stack.pop().unwrap().0;
                            post_order.push(finished);
                        }
                    }
                }
            }

            // 2. Sparse triangular solve in topological order (reverse post-order).
            for &j in post_order.iter().rev() {
                let piv_r = row_perm[j];
                let xj = x_work[piv_r];
                if xj == 0.0 {
                    continue;
                }
                for idx in l_col_ptr[j]..l_col_ptr[j + 1] {
                    let r = l_row_idx[idx];
                    if row_mark[r] != mark {
                        row_mark[r] = mark;
                        x_work[r] = -l_val[idx] * xj;
                        touched_rows.push(r);
                    } else {
                        x_work[r] -= l_val[idx] * xj;
                    }
                }
            }

            // 3. Separate U[:, k] entries (pivoted rows) and find best pivot among
            //    unpivoted rows (threshold partial pivoting prefers diagonal k).
            let mut max_abs = 0.0_f64;
            let mut best_row = usize::MAX;
            let mut diag_abs = 0.0_f64;
            let mut diag_available = false;

            for &r in &touched_rows {
                let p_idx = pinv[r];
                let val = x_work[r];
                if p_idx != usize::MAX {
                    if val != 0.0 {
                        u_row_idx.push(p_idx);
                        u_val.push(val);
                    }
                } else {
                    let av = val.abs();
                    if av > max_abs {
                        max_abs = av;
                        best_row = r;
                    }
                    if r == k {
                        diag_abs = av;
                        diag_available = true;
                    }
                }
            }

            let ipiv = if best_row == usize::MAX || max_abs < 1e-300 {
                if pinv[k] == usize::MAX {
                    k
                } else {
                    while next_free_row < n && pinv[next_free_row] != usize::MAX {
                        next_free_row += 1;
                    }
                    next_free_row
                }
            } else if diag_available && diag_abs >= pivot_tol * max_abs && diag_abs >= 1e-300 {
                k
            } else {
                best_row
            };

            pinv[ipiv] = k;
            row_perm[k] = ipiv;
            let pivot_val = if row_mark[ipiv] == mark {
                x_work[ipiv]
            } else {
                0.0
            };

            // Push diagonal U[k, k] as the final entry of column k of U.
            u_row_idx.push(k);
            u_val.push(pivot_val);
            u_col_ptr.push(u_row_idx.len());

            // Store strictly lower entries of L[:, k] (normalized by pivot_val).
            if pivot_val.abs() >= 1e-300 {
                let inv_piv = 1.0 / pivot_val;
                for &r in &touched_rows {
                    if pinv[r] == usize::MAX {
                        let lv = x_work[r] * inv_piv;
                        if lv != 0.0 {
                            l_row_idx.push(r);
                            l_val.push(lv);
                        }
                    }
                }
            }
            l_col_ptr.push(l_row_idx.len());

            // Clear touched entries in O(touched).
            for &r in &touched_rows {
                x_work[r] = 0.0;
            }
        }

        Self {
            n,
            perm: perm.to_vec(),
            row_perm,
            pinv,
            l_col_ptr,
            l_row_idx,
            l_val,
            u_col_ptr,
            u_row_idx,
            u_val,
        }
    }

    #[inline]
    pub fn nnz_l(&self) -> usize {
        self.l_val.len() + self.n
    }

    #[inline]
    pub fn nnz_u(&self) -> usize {
        self.u_val.len()
    }

    /// Solve `A * x = rhs` in `O(nnz(L) + nnz(U))`.
    pub fn solve(&self, rhs: &[f64]) -> Vec<f64> {
        let n = self.n;
        if n == 0 {
            return Vec::new();
        }
        debug_assert_eq!(rhs.len(), n);

        // Apply symmetric ordering Q^T and row pivot P: z[k] = rhs[perm[row_perm[k]]].
        let mut z = vec![0.0_f64; n];
        for (k, zk) in z.iter_mut().enumerate() {
            *zk = rhs[self.perm[self.row_perm[k]]];
        }

        // Forward substitution: L * y = P * Q^T * rhs (unit lower triangular CSC).
        for j in 0..n {
            let zj = z[j];
            if zj != 0.0 {
                for idx in self.l_col_ptr[j]..self.l_col_ptr[j + 1] {
                    let pivoted_row = self.pinv[self.l_row_idx[idx]];
                    z[pivoted_row] -= self.l_val[idx] * zj;
                }
            }
        }

        // Backward substitution: U * x_perm = y (upper triangular CSC, diagonal last).
        for k in (0..n).rev() {
            let start = self.u_col_ptr[k];
            let end = self.u_col_ptr[k + 1];
            let diag = if end > start && self.u_row_idx[end - 1] == k {
                self.u_val[end - 1]
            } else {
                0.0
            };
            let xk = if diag.abs() < 1e-300 {
                0.0
            } else {
                z[k] / diag
            };
            z[k] = xk;
            if xk != 0.0 && end > start + 1 {
                for idx in start..(end - 1) {
                    z[self.u_row_idx[idx]] -= self.u_val[idx] * xk;
                }
            }
        }

        // Undo symmetric ordering Q: sol[perm[k]] = z[k].
        let mut sol = vec![0.0_f64; n];
        for (k, &orig_idx) in self.perm.iter().enumerate() {
            sol[orig_idx] = z[k];
        }
        sol
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csc_csr_matvec_and_duplicate_sum_match() {
        let mut b = SparseTripletBuilder::with_capacity(3, 8);
        b.add(0, 0, 1.5);
        b.add(0, 0, 0.5); // duplicate sums to 2.0
        b.add(0, 2, -1.0);
        b.add(1, 1, 3.0);
        b.add(2, 0, 4.0);
        b.add(2, 2, 5.0);
        let csc = b.to_csc();
        let csr = csc.to_csr();
        assert_eq!(csc.nnz(), 5);
        assert_eq!(csr.nnz(), 5);

        let x = [1.0, -2.0, 3.0];
        let y_csc = csc.matvec(&x);
        let y_csr = csr.matvec(&x);
        let expected = [-1.0, -6.0, 19.0];
        for i in 0..3 {
            assert!((y_csc[i] - expected[i]).abs() < 1e-14);
            assert!((y_csr[i] - expected[i]).abs() < 1e-14);
        }
    }

    #[test]
    fn sparse_lu_solves_zero_diagonal_mna_saddle_point() {
        // 3-node resistive divider + 1 voltage source (4x4 indefinite MNA):
        // [ g1     -g1      0     1 ] [ v1 ]   [ 0 ]
        // [-g1   g1+g2    -g2     0 ] [ v2 ] = [ 0 ]
        // [  0     -g2   g2+g3    0 ] [ v3 ]   [ 0 ]
        // [  1       0      0     0 ] [ iV ]   [ 5 ]
        let g = 1e-3;
        let mut b = SparseTripletBuilder::with_capacity(4, 12);
        b.add(0, 0, g);
        b.add(0, 1, -g);
        b.add(1, 0, -g);
        b.add(1, 1, 2.0 * g);
        b.add(1, 2, -g);
        b.add(2, 1, -g);
        b.add(2, 2, 2.0 * g);
        b.add(0, 3, 1.0);
        b.add(3, 0, 1.0);
        let csc = b.to_csc();
        let lu = SparseLuFactor::factorize(&csc);
        let rhs = [0.0, 0.0, 0.0, 5.0];
        let x = lu.solve(&rhs);

        let res = csc.matvec(&x);
        let err = res
            .iter()
            .zip(rhs.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f64, f64::max);
        assert!(err < 1e-13, "saddle-point residual too high: {err}");
        assert!((x[0] - 5.0).abs() < 1e-12);
        assert!((x[1] - (10.0 / 3.0)).abs() < 1e-12);
        assert!((x[2] - (5.0 / 3.0)).abs() < 1e-12);
    }

    #[test]
    fn fill_reducing_ordering_keeps_2d_mesh_sparse() {
        // 25x25 = 625-node 2D grid Laplacian + hub node at index 0
        let side = 25usize;
        let n = side * side;
        let mut b = SparseTripletBuilder::with_capacity(n, n * 6);
        for r in 0..side {
            for c in 0..side {
                let u = r * side + c;
                let mut diag = 1.0;
                if r > 0 {
                    let v = (r - 1) * side + c;
                    b.add(u, v, -1.0);
                    diag += 1.0;
                }
                if r + 1 < side {
                    let v = (r + 1) * side + c;
                    b.add(u, v, -1.0);
                    diag += 1.0;
                }
                if c > 0 {
                    let v = r * side + (c - 1);
                    b.add(u, v, -1.0);
                    diag += 1.0;
                }
                if c + 1 < side {
                    let v = r * side + (c + 1);
                    b.add(u, v, -1.0);
                    diag += 1.0;
                }
                b.add(u, u, diag);
            }
        }
        let csc = b.to_csc();
        let lu = SparseLuFactor::factorize(&csc);
        let rhs: Vec<f64> = (0..n).map(|i| ((i % 7) as f64) * 0.5 - 1.0).collect();
        let x = lu.solve(&rhs);
        let ax = csc.matvec(&x);
        let max_err = ax
            .iter()
            .zip(rhs.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f64, f64::max);
        assert!(max_err < 1e-11, "2D mesh max residual too high: {max_err}");
        let dense_entries = n * n;
        let factor_nnz = lu.nnz_l() + lu.nnz_u();
        assert!(
            factor_nnz < dense_entries / 8,
            "expected sparse LU fill << dense ({factor_nnz} vs {dense_entries})"
        );
    }
}
