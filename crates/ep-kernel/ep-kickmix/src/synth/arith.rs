use crate::ir::CircuitBuilder;

/// Gidney (2018) in-place adder: `|a>|b> -> |a>|(b + a) mod 2^n>`.
/// Cost: exact `n - 1` Toffolis (0 for `n == 1`) using HMR measurement-based uncomputation.
pub fn add_inplace(b: &mut CircuitBuilder, a: &[u32], target: &[u32]) -> Result<(), String> {
    if a.len() != target.len() {
        return Err(format!(
            "add_inplace width mismatch: a={} vs target={}",
            a.len(),
            target.len()
        ));
    }
    let n = a.len();
    if n == 0 {
        return Ok(());
    }
    if n == 1 {
        b.cx(a[0], target[0]);
        return Ok(());
    }

    let mut carries = Vec::with_capacity(n - 1);
    let c0 = b.alloc_qubit()?;
    b.logical_and(a[0], target[0], c0);
    carries.push(c0);

    for i in 1..(n - 1) {
        let prev = carries[i - 1];
        let ci = b.alloc_qubit()?;
        b.cx(prev, a[i]);
        b.cx(prev, target[i]);
        b.logical_and(a[i], target[i], ci);
        b.cx(prev, ci);
        carries.push(ci);
    }

    // Top sum bit (no carry-out needed for mod 2^n)
    b.cx(carries[n - 2], target[n - 1]);
    b.cx(a[n - 1], target[n - 1]);

    // Uncompute carries using 0-Toffoli HMR and finalize lower sum bits
    for i in (1..(n - 1)).rev() {
        let prev = carries[i - 1];
        let ci = carries[i];
        b.cx(prev, ci);
        b.uncompute_logical_and(a[i], target[i], ci);
        b.cx(prev, a[i]);
        b.cx(a[i], target[i]);
        b.free_already_reset_qubit(ci);
    }

    b.uncompute_logical_and(a[0], target[0], c0);
    b.cx(a[0], target[0]);
    b.free_already_reset_qubit(c0);
    Ok(())
}

/// Gidney in-place adder with carry-out XORed into `carry_out`.
/// Cost: exact `n` Toffolis.
pub fn add_inplace_with_carry(
    b: &mut CircuitBuilder,
    a: &[u32],
    target: &[u32],
    carry_out: u32,
) -> Result<(), String> {
    if a.len() != target.len() {
        return Err(format!(
            "add_inplace_with_carry width mismatch: a={} vs target={}",
            a.len(),
            target.len()
        ));
    }
    let n = a.len();
    if n == 0 {
        return Ok(());
    }

    let mut carries = Vec::with_capacity(n);
    let c0 = b.alloc_qubit()?;
    b.logical_and(a[0], target[0], c0);
    carries.push(c0);

    for i in 1..n {
        let prev = carries[i - 1];
        let ci = b.alloc_qubit()?;
        b.cx(prev, a[i]);
        b.cx(prev, target[i]);
        b.logical_and(a[i], target[i], ci);
        b.cx(prev, ci);
        carries.push(ci);
    }

    b.cx(carries[n - 1], carry_out);

    for i in (1..n).rev() {
        let prev = carries[i - 1];
        let ci = carries[i];
        b.cx(prev, ci);
        b.uncompute_logical_and(a[i], target[i], ci);
        b.cx(prev, a[i]);
        b.cx(a[i], target[i]);
        b.free_already_reset_qubit(ci);
    }

    b.uncompute_logical_and(a[0], target[0], c0);
    b.cx(a[0], target[0]);
    b.free_already_reset_qubit(c0);
    Ok(())
}

/// Exact two's-complement in-place subtractor: `|a>|b> -> |a>|(b - a) mod 2^n>`.
/// Cost: exact `n - 1` Toffolis.
pub fn sub_inplace(b: &mut CircuitBuilder, a: &[u32], target: &[u32]) -> Result<(), String> {
    for &q in target {
        b.x(q);
    }
    add_inplace(b, a, target)?;
    for &q in target {
        b.x(q);
    }
    Ok(())
}

/// Classical-quantum in-place addition: `|target> -> |(target + constant) mod 2^n>`.
/// Uses compile-time bit specialization (`<= n - 2` Toffolis, 0 if constant is 0 or power-of-2 MSB).
pub fn add_const_inplace(
    b: &mut CircuitBuilder,
    target: &[u32],
    constant: u128,
) -> Result<(), String> {
    let n = target.len();
    if n == 0 {
        return Ok(());
    }
    let mask = if n >= 128 {
        u128::MAX
    } else {
        (1u128 << n) - 1
    };
    let k = constant & mask;
    if k == 0 {
        return Ok(());
    }
    let first = k.trailing_zeros() as usize;
    if first == n - 1 {
        b.x(target[n - 1]);
        return Ok(());
    }
    if first == n - 2 {
        b.cx(target[n - 2], target[n - 1]);
        if ((k >> (n - 1)) & 1) == 1 {
            b.x(target[n - 1]);
        }
        b.x(target[n - 2]);
        return Ok(());
    }

    let num_carries = (n - 2) - first;
    let mut carries = Vec::with_capacity(num_carries);
    let mut c_prev = target[first];

    for (i, &ti) in target.iter().enumerate().take(n - 1).skip(first + 1) {
        let ci = b.alloc_qubit()?;
        let ki = ((k >> i) & 1) == 1;
        if !ki {
            b.logical_and(ti, c_prev, ci);
        } else {
            b.x(ti);
            b.x(c_prev);
            b.logical_and(ti, c_prev, ci);
            b.x(ci);
            b.x(c_prev);
            b.x(ti);
        }
        carries.push(ci);
        c_prev = ci;
    }

    b.cx(c_prev, target[n - 1]);
    if ((k >> (n - 1)) & 1) == 1 {
        b.x(target[n - 1]);
    }

    for idx in (0..carries.len()).rev() {
        let i = first + 1 + idx;
        let ci = carries[idx];
        let prev = if idx == 0 {
            target[first]
        } else {
            carries[idx - 1]
        };
        let ki = ((k >> i) & 1) == 1;
        if !ki {
            b.uncompute_logical_and(target[i], prev, ci);
            b.cx(prev, target[i]);
        } else {
            b.x(target[i]);
            b.x(prev);
            b.x(ci);
            b.uncompute_logical_and(target[i], prev, ci);
            b.x(prev);
            b.x(target[i]);
            b.cx(prev, target[i]);
            b.x(target[i]);
        }
        b.free_already_reset_qubit(ci);
    }

    b.x(target[first]);
    Ok(())
}

/// Classical-quantum in-place subtraction: `|target> -> |(target - constant) mod 2^n>`.
pub fn sub_const_inplace(
    b: &mut CircuitBuilder,
    target: &[u32],
    constant: u128,
) -> Result<(), String> {
    let n = target.len();
    if n == 0 {
        return Ok(());
    }
    let neg = if n >= 128 {
        0u128.wrapping_sub(constant)
    } else {
        ((1u128 << n) - (constant & ((1u128 << n) - 1))) & ((1u128 << n) - 1)
    };
    add_const_inplace(b, target, neg)
}

/// Controlled in-place adder: if `ctrl == 1`, `target = (target + a) mod 2^n`.
/// Cost: exact `2n - 1` Toffolis (n mask ANDs + (n-1) Gidney add + 0-Toffoli HMR uncompute).
pub fn ctrl_add_inplace(
    b: &mut CircuitBuilder,
    ctrl: u32,
    a: &[u32],
    target: &[u32],
) -> Result<(), String> {
    if a.len() != target.len() {
        return Err("ctrl_add_inplace width mismatch".to_string());
    }
    let n = a.len();
    if n == 0 {
        return Ok(());
    }
    if n == 1 {
        if ctrl == a[0] {
            b.cx(ctrl, target[0]);
        } else {
            b.ccx(ctrl, a[0], target[0]);
        }
        return Ok(());
    }
    let masked = b.alloc_reg(n)?;
    for i in 0..n {
        if ctrl == a[i] {
            b.cx(ctrl, masked[i]);
        } else {
            b.logical_and(ctrl, a[i], masked[i]);
        }
    }
    add_inplace(b, &masked, target)?;
    for i in (0..n).rev() {
        if ctrl == a[i] {
            b.cx(ctrl, masked[i]);
            b.free_qubit(masked[i]);
        } else {
            b.uncompute_logical_and(ctrl, a[i], masked[i]);
            b.free_already_reset_qubit(masked[i]);
        }
    }
    Ok(())
}

/// Controlled classical-constant adder: if `ctrl == 1`, `target = (target + constant) mod 2^n`.
pub fn ctrl_add_const_inplace(
    b: &mut CircuitBuilder,
    ctrl: u32,
    target: &[u32],
    constant: u128,
) -> Result<(), String> {
    let n = target.len();
    if n == 0 {
        return Ok(());
    }
    let mask = if n >= 128 {
        u128::MAX
    } else {
        (1u128 << n) - 1
    };
    let k = constant & mask;
    if k == 0 {
        return Ok(());
    }
    let tmp = b.alloc_reg(n)?;
    for (i, &q) in tmp.iter().enumerate() {
        if ((k >> i) & 1) == 1 {
            b.cx(ctrl, q);
        }
    }
    add_inplace(b, &tmp, target)?;
    for (i, &q) in tmp.iter().enumerate().rev() {
        if ((k >> i) & 1) == 1 {
            b.cx(ctrl, q);
        }
        b.free_qubit(q);
    }
    Ok(())
}

/// Reversible unsigned comparator: `target ^= (a < rhs)` without modifying `a` or `rhs`.
/// Uses the exact identity `a < rhs` iff `(!a) + rhs >= 2^n` (cost: exact `n` Toffolis).
pub fn less_than_xor(
    b: &mut CircuitBuilder,
    a: &[u32],
    rhs: &[u32],
    target: u32,
) -> Result<(), String> {
    if a.len() != rhs.len() {
        return Err("less_than_xor width mismatch".to_string());
    }
    let n = a.len();
    if n == 0 {
        return Ok(());
    }

    for &q in a {
        b.x(q);
    }

    let mut carries = Vec::with_capacity(n);
    let c0 = b.alloc_qubit()?;
    b.logical_and(a[0], rhs[0], c0);
    carries.push(c0);

    for i in 1..n {
        let prev = carries[i - 1];
        let ci = b.alloc_qubit()?;
        b.cx(prev, a[i]);
        b.cx(prev, rhs[i]);
        b.logical_and(a[i], rhs[i], ci);
        b.cx(prev, ci);
        carries.push(ci);
    }

    b.cx(carries[n - 1], target);

    for i in (1..n).rev() {
        let prev = carries[i - 1];
        let ci = carries[i];
        b.cx(prev, ci);
        b.uncompute_logical_and(a[i], rhs[i], ci);
        b.cx(prev, rhs[i]);
        b.cx(prev, a[i]);
        b.free_already_reset_qubit(ci);
    }

    b.uncompute_logical_and(a[0], rhs[0], c0);
    b.free_already_reset_qubit(c0);

    for &q in a {
        b.x(q);
    }
    Ok(())
}

/// Controlled-SWAP (Fredkin gate) on two equal-width registers: `1` Toffoli per bit pair.
pub fn ctrl_swap_reg(
    b: &mut CircuitBuilder,
    ctrl: u32,
    a: &[u32],
    rhs: &[u32],
) -> Result<(), String> {
    if a.len() != rhs.len() {
        return Err("ctrl_swap_reg width mismatch".to_string());
    }
    for (&qa, &qb) in a.iter().zip(rhs.iter()) {
        b.cx(qb, qa);
        b.ccx(ctrl, qa, qb);
        b.cx(qb, qa);
    }
    Ok(())
}

/// Out-of-place modular multiply-accumulate: `acc = (acc + a * rhs) mod 2^(acc.len())`.
pub fn mul_accumulate(
    b: &mut CircuitBuilder,
    a: &[u32],
    rhs: &[u32],
    acc: &[u32],
) -> Result<(), String> {
    let m = acc.len();
    for (i, &ai) in a.iter().enumerate() {
        if i >= m {
            break;
        }
        let avail = m - i;
        let width = rhs.len().min(avail);
        if width == 0 {
            break;
        }
        if width == avail {
            ctrl_add_inplace(b, ai, &rhs[..width], &acc[i..])?;
        } else {
            // Zero-extend shifted slice up to top of acc so carries propagate accurately
            let mut ext = Vec::with_capacity(avail);
            ext.extend_from_slice(&rhs[..width]);
            let pad = b.alloc_reg(avail - width)?;
            ext.extend_from_slice(&pad);
            ctrl_add_inplace(b, ai, &ext, &acc[i..])?;
            for &p in pad.iter().rev() {
                b.free_qubit(p);
            }
        }
    }
    Ok(())
}

/// Applies phase `exp(2*pi*i * weight_turns * val(reg))` with 0 Toffolis via weighted `ZPow`.
pub fn phase_register(b: &mut CircuitBuilder, reg: &[u32], weight_turns: f64) {
    let mut scale = weight_turns;
    for &q in reg {
        b.z_pow_turns(q, scale);
        scale *= 2.0;
    }
}

/// Leading-zero-pair detector for even-width register `x` (`width = 2*k`):
/// Computes one-hot `shift_onehot[s] = 1` iff `s` is the count of leading zero pairs (0..k),
/// so `x * 2^(2s)` lies in `[2^(2k-2), 2^(2k))` (normalized to `[1, 4)` for `invsqrt`).
/// Returns the internal prefix ancillas needed for clean uncomputation via `uncompute_leading_zero_pairs`.
pub fn compute_leading_zero_pairs(
    b: &mut CircuitBuilder,
    x: &[u32],
    shift_onehot: &[u32],
) -> Result<(Vec<u32>, Vec<u32>), String> {
    if !x.len().is_multiple_of(2) || x.is_empty() {
        return Err(format!(
            "compute_leading_zero_pairs requires non-empty even register width, got {}",
            x.len()
        ));
    }
    let k = x.len() / 2;
    if shift_onehot.len() != k {
        return Err(format!(
            "shift_onehot length {} != pair count {k}",
            shift_onehot.len()
        ));
    }

    let mut pair_nz = Vec::with_capacity(k);
    for p in 0..k {
        let q_lo = x[2 * p];
        let q_hi = x[2 * p + 1];
        let nz = b.alloc_qubit()?;
        // nz = q_lo | q_hi = 1 ^ (!q_lo & !q_hi)
        b.x(q_lo);
        b.x(q_hi);
        b.logical_and(q_lo, q_hi, nz);
        b.x(nz);
        b.x(q_hi);
        b.x(q_lo);
        pair_nz.push(nz);
    }

    // seen[s] = OR of pair_nz[k-1 .. k-1-s]
    let mut seen = Vec::with_capacity(k);
    // s = 0 -> MSB pair k-1
    b.cx(pair_nz[k - 1], shift_onehot[0]);
    let s0 = b.alloc_qubit()?;
    b.cx(pair_nz[k - 1], s0);
    seen.push(s0);

    for s in 1..k {
        let p = k - 1 - s;
        let prev_seen = seen[s - 1];
        // shift_onehot[s] = (!prev_seen) & pair_nz[p]
        b.x(prev_seen);
        b.logical_and(prev_seen, pair_nz[p], shift_onehot[s]);
        b.x(prev_seen);

        let cur_seen = b.alloc_qubit()?;
        // prev_seen and shift_onehot[s] are mutually exclusive -> OR is XOR (0 Toffolis)
        b.cx(prev_seen, cur_seen);
        b.cx(shift_onehot[s], cur_seen);
        seen.push(cur_seen);
    }

    Ok((pair_nz, seen))
}

/// Cleanly uncomputes `shift_onehot`, `pair_nz`, and `seen` with 0 Toffolis via `HMR`.
pub fn uncompute_leading_zero_pairs(
    b: &mut CircuitBuilder,
    x: &[u32],
    shift_onehot: &[u32],
    pair_nz: Vec<u32>,
    seen: Vec<u32>,
) -> Result<(), String> {
    let k = x.len() / 2;
    if shift_onehot.len() != k || pair_nz.len() != k || seen.len() != k {
        return Err("uncompute_leading_zero_pairs dimension mismatch".to_string());
    }

    for s in (1..k).rev() {
        let p = k - 1 - s;
        let prev_seen = seen[s - 1];
        let cur_seen = seen[s];
        b.cx(shift_onehot[s], cur_seen);
        b.cx(prev_seen, cur_seen);
        b.free_qubit(cur_seen);

        b.x(prev_seen);
        b.uncompute_logical_and(prev_seen, pair_nz[p], shift_onehot[s]);
        b.x(prev_seen);
    }

    b.cx(pair_nz[k - 1], seen[0]);
    b.free_qubit(seen[0]);
    b.cx(pair_nz[k - 1], shift_onehot[0]);

    for p in (0..k).rev() {
        let q_lo = x[2 * p];
        let q_hi = x[2 * p + 1];
        let nz = pair_nz[p];
        b.x(q_lo);
        b.x(q_hi);
        b.x(nz);
        b.uncompute_logical_and(q_lo, q_hi, nz);
        b.x(q_hi);
        b.x(q_lo);
        b.free_already_reset_qubit(nz);
    }
    Ok(())
}
/// Controlled in-place subtractor: if `ctrl == 1`, `target = (target - a) mod 2^n`.
pub fn ctrl_sub_inplace(
    b: &mut CircuitBuilder,
    ctrl: u32,
    a: &[u32],
    target: &[u32],
) -> Result<(), String> {
    for &q in target {
        b.x(q);
    }
    ctrl_add_inplace(b, ctrl, a, target)?;
    for &q in target {
        b.x(q);
    }
    Ok(())
}

/// Out-of-place modular multiply-unaccumulate: `acc = (acc - a * rhs) mod 2^(acc.len())`.
pub fn mul_unaccumulate(
    b: &mut CircuitBuilder,
    a: &[u32],
    rhs: &[u32],
    acc: &[u32],
) -> Result<(), String> {
    let m = acc.len();
    for (i, &ai) in a.iter().enumerate().rev() {
        if i >= m {
            continue;
        }
        let avail = m - i;
        let width = rhs.len().min(avail);
        if width == 0 {
            continue;
        }
        if width == avail {
            ctrl_sub_inplace(b, ai, &rhs[..width], &acc[i..])?;
        } else {
            let mut ext = Vec::with_capacity(avail);
            ext.extend_from_slice(&rhs[..width]);
            let pad = b.alloc_reg(avail - width)?;
            ext.extend_from_slice(&pad);
            ctrl_sub_inplace(b, ai, &ext, &acc[i..])?;
            for &p in pad.iter().rev() {
                b.free_qubit(p);
            }
        }
    }
    Ok(())
}

/// Adds a narrower register `a` (`a.len() <= target.len()`) into `target` mod 2^(target.len()).
pub fn add_shorter_inplace(
    b: &mut CircuitBuilder,
    a: &[u32],
    target: &[u32],
) -> Result<(), String> {
    if a.len() > target.len() {
        return Err("add_shorter_inplace requires a.len() <= target.len()".to_string());
    }
    if a.len() == target.len() {
        return add_inplace(b, a, target);
    }
    let pad = b.alloc_reg(target.len() - a.len())?;
    let mut ext = Vec::with_capacity(target.len());
    ext.extend_from_slice(a);
    ext.extend_from_slice(&pad);
    add_inplace(b, &ext, target)?;
    for &p in pad.iter().rev() {
        b.free_qubit(p);
    }
    Ok(())
}

/// Subtracts a narrower register `a` (`a.len() <= target.len()`) from `target` mod 2^(target.len()).
pub fn sub_shorter_inplace(
    b: &mut CircuitBuilder,
    a: &[u32],
    target: &[u32],
) -> Result<(), String> {
    for &q in target {
        b.x(q);
    }
    add_shorter_inplace(b, a, target)?;
    for &q in target {
        b.x(q);
    }
    Ok(())
}

fn gcd_usize(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

/// Controlled in-place cyclic left rotation of `reg` by `shift` positions (`new[(i+shift)%L] = old[i]`).
/// Uses exact `L - gcd(L, shift)` Fredkin (CSWAP) gates and 0 ancillas.
pub fn ctrl_cyclic_rotate_left(
    b: &mut CircuitBuilder,
    ctrl: u32,
    reg: &[u32],
    shift: usize,
) -> Result<(), String> {
    let len = reg.len();
    if len <= 1 {
        return Ok(());
    }
    let rot = shift % len;
    if rot == 0 {
        return Ok(());
    }
    let g = gcd_usize(len, rot);
    let clen = len / g;
    for start in 0..g {
        for t in (1..clen).rev() {
            let idx_a = (start + t * rot) % len;
            let idx_b = (start + ((t + 1) % clen) * rot) % len;
            ctrl_swap_reg(b, ctrl, &[reg[idx_a]], &[reg[idx_b]])?;
        }
    }
    Ok(())
}

/// Exact inverse of `ctrl_cyclic_rotate_left` (cyclic right rotation by `shift` positions).
pub fn ctrl_cyclic_rotate_right(
    b: &mut CircuitBuilder,
    ctrl: u32,
    reg: &[u32],
    shift: usize,
) -> Result<(), String> {
    let len = reg.len();
    if len <= 1 {
        return Ok(());
    }
    let rot = shift % len;
    if rot == 0 {
        return Ok(());
    }
    let g = gcd_usize(len, rot);
    let clen = len / g;
    for start in (0..g).rev() {
        for t in 1..clen {
            let idx_a = (start + t * rot) % len;
            let idx_b = (start + ((t + 1) % clen) * rot) % len;
            ctrl_swap_reg(b, ctrl, &[reg[idx_a]], &[reg[idx_b]])?;
        }
    }
    Ok(())
}
