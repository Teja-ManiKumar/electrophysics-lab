use crate::ir::CircuitBuilder;
use crate::synth::arith::ctrl_swap_reg;

/// Babbush/Gidney sawtooth Unary Iteration over `[0, count)` addressed by `addr` (LSB first).
/// Invokes `body(builder, idx, active_ctrl)` once per `idx in 0..count`.
/// Cost: exact `count - 2` Toffolis for power-of-two `count >= 2` (0 Toffoli uncomputation via HMR).
pub fn unary_iterate<F>(
    b: &mut CircuitBuilder,
    addr: &[u32],
    count: usize,
    body: &mut F,
) -> Result<(), String>
where
    F: FnMut(&mut CircuitBuilder, usize, Option<u32>) -> Result<(), String>,
{
    if count == 0 {
        return Ok(());
    }
    let max_cap = 1usize.checked_shl(addr.len() as u32).unwrap_or(usize::MAX);
    if count > max_cap {
        return Err(format!(
            "unary_iterate count {count} exceeds 2^{} address capacity",
            addr.len()
        ));
    }
    if addr.is_empty() {
        return body(b, 0, None);
    }
    unary_rec(b, addr, addr.len() - 1, 0, count, None, body)
}

fn unary_rec<F>(
    b: &mut CircuitBuilder,
    addr: &[u32],
    bit: usize,
    lo: usize,
    hi: usize,
    parent: Option<u32>,
    body: &mut F,
) -> Result<(), String>
where
    F: FnMut(&mut CircuitBuilder, usize, Option<u32>) -> Result<(), String>,
{
    if hi - lo == 1 && bit == 0 {
        // Leaf reached on final bit: check whether `lo` matches addr[0]
        let bit_val = (lo & 1) == 1;
        let q = addr[0];
        if !bit_val {
            b.x(q);
        }
        match parent {
            None => {
                body(b, lo, Some(q))?;
            }
            Some(p) => {
                let leaf = b.alloc_qubit()?;
                b.logical_and(p, q, leaf);
                body(b, lo, Some(leaf))?;
                b.uncompute_logical_and(p, q, leaf);
                b.free_already_reset_qubit(leaf);
            }
        }
        if !bit_val {
            b.x(q);
        }
        return Ok(());
    }

    let half = 1usize << bit;
    let mid = lo + half;
    let q = addr[bit];

    if hi <= mid {
        // Only left child (addr[bit] == 0) is active
        b.x(q);
        match parent {
            None => {
                if bit == 0 {
                    body(b, lo, Some(q))?;
                } else {
                    unary_rec(b, addr, bit - 1, lo, hi, Some(q), body)?;
                }
            }
            Some(p) => {
                let child = b.alloc_qubit()?;
                b.logical_and(p, q, child);
                if bit == 0 {
                    body(b, lo, Some(child))?;
                } else {
                    unary_rec(b, addr, bit - 1, lo, hi, Some(child), body)?;
                }
                b.uncompute_logical_and(p, q, child);
                b.free_already_reset_qubit(child);
            }
        }
        b.x(q);
        return Ok(());
    }

    // Both left [lo, mid) (addr[bit] == 0) and right [mid, hi) (addr[bit] == 1) are non-empty
    match parent {
        None => {
            // Left branch: addr[bit] == 0
            b.x(q);
            if bit == 0 {
                body(b, lo, Some(q))?;
            } else {
                unary_rec(b, addr, bit - 1, lo, mid, Some(q), body)?;
            }
            b.x(q);
            // Right branch: addr[bit] == 1
            if bit == 0 {
                body(b, mid, Some(q))?;
            } else {
                unary_rec(b, addr, bit - 1, mid, hi, Some(q), body)?;
            }
        }
        Some(p) => {
            let child = b.alloc_qubit()?;
            // Left branch: child = p & !q (1 Toffoli)
            b.x(q);
            b.logical_and(p, q, child);
            b.x(q);
            if bit == 0 {
                body(b, lo, Some(child))?;
            } else {
                unary_rec(b, addr, bit - 1, lo, mid, Some(child), body)?;
            }
            // Flip child from (p & !q) to (p & q) using 0 Toffolis!
            b.cx(p, child);
            if bit == 0 {
                body(b, mid, Some(child))?;
            } else {
                unary_rec(b, addr, bit - 1, mid, hi, Some(child), body)?;
            }
            // Uncompute child = p & q using 0-Toffoli HMR!
            b.uncompute_logical_and(p, q, child);
            b.free_already_reset_qubit(child);
        }
    }
    Ok(())
}

/// Quantum Read-Only Memory (QROM): XORs `table[addr]` into `target`.
/// Cost: `<= table.len() - 2` Toffolis (for `table.len() >= 2`).
pub fn qrom_load(
    b: &mut CircuitBuilder,
    addr: &[u32],
    target: &[u32],
    table: &[u64],
) -> Result<(), String> {
    if table.is_empty() {
        return Ok(());
    }
    unary_iterate(b, addr, table.len(), &mut |builder, idx, ctrl| {
        let word = table[idx];
        for (bit_idx, &tq) in target.iter().enumerate() {
            if bit_idx < 64 && ((word >> bit_idx) & 1) == 1 {
                match ctrl {
                    Some(c) => builder.cx(c, tq),
                    None => builder.x(tq),
                }
            }
        }
        Ok(())
    })
}

/// Selects the optimal power-of-2 SelectSwap copy factor `k = 2^s` within a hard qubit ceiling.
pub fn qroam_optimal_k(
    table_len: usize,
    addr_bits: usize,
    word_bits: usize,
    max_qubits: usize,
) -> usize {
    if table_len <= 4 || word_bits == 0 {
        return 1;
    }
    let mut best_k = 1usize;
    let mut best_cost = table_len as f64;
    let mut s = 1usize;
    while (1usize << s) < table_len && s < addr_bits {
        let k = 1usize << s;
        // Workspace: addr + target + k*word_bits banks + (addr_bits - s) unary ancillas
        let needed_q = addr_bits + word_bits + k * word_bits + (addr_bits - s);
        if needed_q > max_qubits {
            break;
        }
        let blocks = table_len.div_ceil(k);
        // Compute + uncompute QROM blocks (2 * blocks) + 2 * (k - 1) * word_bits CSWAPs
        let cost = (2 * blocks.saturating_sub(2) + 2 * (k - 1) * word_bits) as f64;
        if cost < best_cost {
            best_cost = cost;
            best_k = k;
        }
        s += 1;
    }
    best_k
}

/// Clean SelectSwap (QROAM) lookup: XORs `table[addr]` into `target` with tunable `copy_factor` (power of 2).
/// Achieves O(sqrt(N * b)) Toffoli complexity while leaving every bank ancilla cleanly at |0>.
pub fn qroam_load(
    b: &mut CircuitBuilder,
    addr: &[u32],
    target: &[u32],
    table: &[u64],
    copy_factor: usize,
) -> Result<(), String> {
    if copy_factor == 0 || !copy_factor.is_power_of_two() {
        return Err(format!(
            "copy_factor must be a power of 2, got {copy_factor}"
        ));
    }
    if copy_factor == 1 || table.len() <= copy_factor {
        return qrom_load(b, addr, target, table);
    }

    let lo_bits = copy_factor.trailing_zeros() as usize;
    if lo_bits >= addr.len() {
        return qrom_load(b, addr, target, table);
    }
    let lo_addr = &addr[..lo_bits];
    let hi_addr = &addr[lo_bits..];
    let num_blocks = table.len().div_ceil(copy_factor);
    let w = target.len();

    let mut banks = Vec::with_capacity(copy_factor);
    for _ in 0..copy_factor {
        banks.push(b.alloc_reg(w)?);
    }

    // 1. Load `copy_factor` words in parallel per high-address block
    let load_banks = |builder: &mut CircuitBuilder, banks_ref: &[Vec<u32>]| -> Result<(), String> {
        unary_iterate(builder, hi_addr, num_blocks, &mut |bld, blk, ctrl| {
            for (slot, bank) in banks_ref.iter().enumerate() {
                let idx = blk * copy_factor + slot;
                if idx >= table.len() {
                    continue;
                }
                let word = table[idx];
                for (bit_idx, &bq) in bank.iter().enumerate() {
                    if bit_idx < 64 && ((word >> bit_idx) & 1) == 1 {
                        match ctrl {
                            Some(c) => bld.cx(c, bq),
                            None => bld.x(bq),
                        }
                    }
                }
            }
            Ok(())
        })
    };

    load_banks(b, &banks)?;

    // 2. Swap network driven by lo_addr moves the chosen slot into banks[0]
    let apply_swap_network = |builder: &mut CircuitBuilder,
                              banks_ref: &[Vec<u32>],
                              reverse: bool|
     -> Result<(), String> {
        if !reverse {
            for (stage, &ctrl) in lo_addr.iter().enumerate() {
                let stride = 1usize << stage;
                let step = stride << 1;
                let mut base = 0usize;
                while base < copy_factor {
                    ctrl_swap_reg(builder, ctrl, &banks_ref[base], &banks_ref[base + stride])?;
                    base += step;
                }
            }
        } else {
            for (stage, &ctrl) in lo_addr.iter().enumerate().rev() {
                let stride = 1usize << stage;
                let step = stride << 1;
                let mut base = 0usize;
                while base < copy_factor {
                    ctrl_swap_reg(builder, ctrl, &banks_ref[base], &banks_ref[base + stride])?;
                    base += step;
                }
            }
        }
        Ok(())
    };

    apply_swap_network(b, &banks, false)?;

    // 3. Copy selected word from banks[0] into target
    for (&src, &dst) in banks[0].iter().zip(target.iter()) {
        b.cx(src, dst);
    }

    // 4. Reverse swap network and cleanly uncompute all bank registers
    apply_swap_network(b, &banks, true)?;
    load_banks(b, &banks)?;

    for bank in banks.into_iter().rev() {
        for q in bank.into_iter().rev() {
            b.free_qubit(q);
        }
    }
    Ok(())
}
