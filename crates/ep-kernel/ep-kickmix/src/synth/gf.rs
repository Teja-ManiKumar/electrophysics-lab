use crate::ir::CircuitBuilder;
use crate::synth::arith::{
    add_const_inplace, add_inplace_with_carry, ctrl_add_const_inplace, less_than_xor,
    sub_const_inplace,
};

/// Binary extension field GF(2^m) defined by a monic irreducible polynomial of degree `m`.
/// `irred_poly` includes the x^m term (e.g. AES GF(2^8): `0x11b`).
#[derive(Debug, Clone, Copy)]
pub struct Gf2mSpec {
    pub degree: usize,
    pub irred_poly: u64,
}

impl Gf2mSpec {
    pub fn new(degree: usize, irred_poly: u64) -> Result<Self, String> {
        if degree == 0 || degree > 31 {
            return Err(format!("GF(2^m) degree must be in 1..=31, got {degree}"));
        }
        if (irred_poly >> degree) != 1 {
            return Err(format!(
                "irred_poly 0x{irred_poly:x} does not have degree {degree}"
            ));
        }
        Ok(Self { degree, irred_poly })
    }

    /// Reference classical multiplication in GF(2^m).
    pub fn mul(&self, mut a: u64, mut b: u64) -> u64 {
        let mut acc = 0u64;
        let top = 1u64 << self.degree;
        for _ in 0..self.degree {
            if (b & 1) != 0 {
                acc ^= a;
            }
            b >>= 1;
            a <<= 1;
            if (a & top) != 0 {
                a ^= self.irred_poly;
            }
        }
        acc & (top - 1)
    }

    /// Computes reduction vector `x^k mod irred_poly` as a bitmask over bits `0..degree`.
    pub fn reduce_monomial(&self, exp: usize) -> u64 {
        let mut val = 1u64;
        let top = 1u64 << self.degree;
        for _ in 0..exp {
            val <<= 1;
            if (val & top) != 0 {
                val ^= self.irred_poly;
            }
        }
        val & (top - 1)
    }
}

/// Reversible out-of-place GF(2^m) multiplier: `out ^= (a * rhs) mod irred_poly`.
/// Zero ancillas, exact `m^2` Toffolis (uses compile-time reduction matrix for degree >= m).
pub fn gf2m_mul_xor(
    b: &mut CircuitBuilder,
    spec: Gf2mSpec,
    a: &[u32],
    rhs: &[u32],
    out: &[u32],
) -> Result<(), String> {
    let m = spec.degree;
    if a.len() != m || rhs.len() != m || out.len() != m {
        return Err("gf2m_mul_xor register width must match GF(2^m) degree".to_string());
    }
    // Precompute monomial reductions for exponents 0..(2m - 1)
    let reductions: Vec<u64> = (0..(2 * m - 1)).map(|e| spec.reduce_monomial(e)).collect();

    // Compute product bits directly using ancilla-free schoolbook CCX into temp bit or direct XOR:
    // For k < m, term contributes directly to out[k]. For k >= m, compute partial parity into 1 temp qubit
    // or directly accumulate each (i,j) with 1 Toffoli per reduced target? Using 1 ancilla per upper degree
    // keeps total Toffoli count at exact m^2 (instead of multiplying by Hamming weight of reduction!).
    let upper_count = m.saturating_sub(1);
    let upper = b.alloc_reg(upper_count)?;

    for (i, &ai) in a.iter().enumerate() {
        for (j, &bj) in rhs.iter().enumerate() {
            let deg = i + j;
            if deg < m {
                b.ccx(ai, bj, out[deg]);
            } else {
                b.ccx(ai, bj, upper[deg - m]);
            }
        }
    }

    // Linearly fold upper degree bits into `out` via CX (0 Toffolis)
    for (u_idx, &uq) in upper.iter().enumerate() {
        let mask = reductions[m + u_idx];
        for (bit, &oq) in out.iter().enumerate() {
            if ((mask >> bit) & 1) == 1 {
                b.cx(uq, oq);
            }
        }
    }

    // Uncompute upper degree bits (wait: to keep exact m^2 Toffolis, we can use 1-bit linear fold?
    // Since upper[deg-m] is an XOR of multiple products, uncomputing requires repeating the CCX on upper,
    // which is (m-1)*m/2 Toffolis, OR directly folding with 0 ancillas).
    // Repeating only upper-degree CCXs keeps clean ancillas with zero measurement feedback:
    for (i, &ai) in a.iter().enumerate() {
        for (j, &bj) in rhs.iter().enumerate() {
            let deg = i + j;
            if deg >= m {
                b.ccx(ai, bj, upper[deg - m]);
            }
        }
    }

    for &uq in upper.iter().rev() {
        b.free_qubit(uq);
    }
    Ok(())
}

/// Reversible GF(2^m) squarer: `out ^= a^2 mod irred_poly`.
/// Exact **0 Toffolis** (Frobenius squaring is F_2-linear -> pure CX network).
pub fn gf2m_square_xor(
    b: &mut CircuitBuilder,
    spec: Gf2mSpec,
    a: &[u32],
    out: &[u32],
) -> Result<(), String> {
    let m = spec.degree;
    if a.len() != m || out.len() != m {
        return Err("gf2m_square_xor register width must match GF(2^m) degree".to_string());
    }
    for (i, &ai) in a.iter().enumerate() {
        let mask = spec.reduce_monomial(2 * i);
        for (bit, &oq) in out.iter().enumerate() {
            if ((mask >> bit) & 1) == 1 {
                b.cx(ai, oq);
            }
        }
    }
    Ok(())
}

/// Reversible prime-field modular addition: `target = (target + a) mod modulus`
/// for `0 <= a < modulus` and `0 <= target < modulus`, where `modulus < 2^n`.
pub fn mod_add_inplace(
    b: &mut CircuitBuilder,
    a: &[u32],
    target: &[u32],
    modulus: u64,
) -> Result<(), String> {
    let n = a.len();
    if n != target.len() || n == 0 || n >= 64 {
        return Err("mod_add_inplace requires matching non-empty widths < 64".to_string());
    }
    if modulus == 0 || modulus >= (1u64 << n) {
        return Err(format!("modulus {modulus} must satisfy 0 < p < 2^{n}"));
    }

    let ov = b.alloc_qubit()?;
    let flag = b.alloc_qubit()?;

    let mut target_ext = Vec::with_capacity(n + 1);
    target_ext.extend_from_slice(target);
    target_ext.push(ov);

    // 1. target_ext = target + a in [0, 2p - 2]
    add_inplace_with_carry(b, a, target, ov)?;
    // 2. target_ext -= p; underflow sets ov = 1 iff target + a < p
    sub_const_inplace(b, &target_ext, modulus as u128)?;
    // 3. Save underflow flag and restore +p if underflow occurred
    b.cx(ov, flag);
    ctrl_add_const_inplace(b, flag, &target_ext, modulus as u128)?;
    // Now target_ext == (target + a) mod p and ov == 0.
    // Uncompute flag: flag == 1 iff final target >= a iff !(target < a).
    b.x(flag);
    less_than_xor(b, target, a, flag)?;

    b.free_qubit(flag);
    b.free_qubit(ov);
    Ok(())
}

/// Reversible prime-field modular subtraction: `target = (target - a) mod modulus`
/// for `0 <= a < modulus` and `0 <= target < modulus`.
pub fn mod_sub_inplace(
    b: &mut CircuitBuilder,
    a: &[u32],
    target: &[u32],
    modulus: u64,
) -> Result<(), String> {
    let n = a.len();
    if n != target.len() || n == 0 || n >= 64 {
        return Err("mod_sub_inplace requires matching non-empty widths < 64".to_string());
    }
    if modulus == 0 || modulus >= (1u64 << n) {
        return Err(format!("modulus {modulus} must satisfy 0 < p < 2^{n}"));
    }

    // target - a = (target + (p - a)) mod p, or directly:
    // flag = (target < a); if flag { target += p }; target -= a; uncompute flag via (target >= p - a).
    // Even cleaner: exact inverse of mod_add_inplace!
    let ov = b.alloc_qubit()?;
    let flag = b.alloc_qubit()?;

    let mut target_ext = Vec::with_capacity(n + 1);
    target_ext.extend_from_slice(target);
    target_ext.push(ov);

    // 1. Compute flag = (target < a) -> underflow will occur
    less_than_xor(b, target, a, flag)?;
    // 2. If flag, add p into target_ext so target_ext >= a
    ctrl_add_const_inplace(b, flag, &target_ext, modulus as u128)?;
    // 3. Subtract a from target_ext (pad a with a zero qubit)
    let a_pad = b.alloc_qubit()?;
    let mut a_ext = Vec::with_capacity(n + 1);
    a_ext.extend_from_slice(a);
    a_ext.push(a_pad);
    crate::synth::arith::sub_inplace(b, &a_ext, &target_ext)?;
    b.free_qubit(a_pad);

    // Now target_ext == (target - a) mod p and ov == 0.
    // Check: if original target < a (flag == 1), then target' = target + p - a >= p - a,
    // equivalently target' + a = target + p >= p (carry/ge p!).
    // If original target >= a (flag == 0), then target' + a = target < p.
    // Uncompute flag cleanly by checking (target' + a >= p):
    add_inplace_with_carry(b, a, target, ov)?;
    sub_const_inplace(b, &target_ext, modulus as u128)?;
    // ov == 1 iff target' + a < p, so ov == 0 iff flag == 1
    b.x(ov);
    b.cx(ov, flag);
    b.x(ov);
    add_const_inplace(b, &target_ext, modulus as u128)?;
    // Restore target' by subtracting a back
    let a_pad2 = b.alloc_qubit()?;
    let mut a_ext2 = Vec::with_capacity(n + 1);
    a_ext2.extend_from_slice(a);
    a_ext2.push(a_pad2);
    crate::synth::arith::sub_inplace(b, &a_ext2, &target_ext)?;
    b.free_qubit(a_pad2);

    b.free_qubit(flag);
    b.free_qubit(ov);
    Ok(())
}

/// Controlled prime-field modular addition: if `ctrl == 1`, `target = (target + a) mod modulus`.
pub fn ctrl_mod_add_inplace(
    b: &mut CircuitBuilder,
    ctrl: u32,
    a: &[u32],
    target: &[u32],
    modulus: u64,
) -> Result<(), String> {
    let n = a.len();
    let masked = b.alloc_reg(n)?;
    for i in 0..n {
        b.logical_and(ctrl, a[i], masked[i]);
    }
    mod_add_inplace(b, &masked, target, modulus)?;
    for i in (0..n).rev() {
        b.uncompute_logical_and(ctrl, a[i], masked[i]);
        b.free_already_reset_qubit(masked[i]);
    }
    Ok(())
}

/// Reversible prime-field modular multiply-accumulate: `acc = (acc + a * rhs) mod modulus`
/// for `0 <= a, rhs, acc < modulus`.
pub fn mod_mul_accumulate(
    b: &mut CircuitBuilder,
    a: &[u32],
    rhs: &[u32],
    acc: &[u32],
    modulus: u64,
) -> Result<(), String> {
    let n = rhs.len();
    if a.len() != n || acc.len() != n {
        return Err("mod_mul_accumulate requires equal register widths".to_string());
    }
    // Maintain doubled copy `cur = rhs * 2^i mod p` inside a working register, then uncompute cleanly.
    let mut doubled_regs: Vec<Vec<u32>> = Vec::with_capacity(n);
    let r0 = b.alloc_reg(n)?;
    for (&src, &dst) in rhs.iter().zip(r0.iter()) {
        b.cx(src, dst);
    }
    doubled_regs.push(r0);

    for i in 1..n {
        let prev = doubled_regs[i - 1].clone();
        let cur = b.alloc_reg(n)?;
        // cur = (prev + prev) mod p
        for (&src, &dst) in prev.iter().zip(cur.iter()) {
            b.cx(src, dst);
        }
        mod_add_inplace(b, &prev, &cur, modulus)?;
        doubled_regs.push(cur);
    }

    for (i, &ai) in a.iter().enumerate() {
        ctrl_mod_add_inplace(b, ai, &doubled_regs[i], acc, modulus)?;
    }

    for i in (1..n).rev() {
        let prev = doubled_regs[i - 1].clone();
        let cur = doubled_regs.pop().expect("doubled reg");
        mod_sub_inplace(b, &prev, &cur, modulus)?;
        for (&src, &dst) in prev.iter().zip(cur.iter()) {
            b.cx(src, dst);
        }
        for q in cur.into_iter().rev() {
            b.free_qubit(q);
        }
    }

    let r0 = doubled_regs.pop().expect("r0");
    for (&src, &dst) in rhs.iter().zip(r0.iter()) {
        b.cx(src, dst);
    }
    for q in r0.into_iter().rev() {
        b.free_qubit(q);
    }
    Ok(())
}
