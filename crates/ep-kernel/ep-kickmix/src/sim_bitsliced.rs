use crate::ir::{Circuit, Op, HALF_TURN_Q128};
use sha2::{Digest, Sha256};

/// Cryptographic SHA-256 counter-mode PRNG for Fiat-Shamir non-interactive fuzzing.
#[derive(Debug, Clone)]
pub struct FiatShamirRng {
    seed: [u8; 32],
    counter: u64,
    buf: [u8; 32],
    offset: usize,
}

impl FiatShamirRng {
    pub fn from_circuit_and_salt(circuit_hash: &[u8; 32], salt: &[u8]) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"EP-KICKMIX-FIAT-SHAMIR-V1");
        hasher.update(salt);
        hasher.update(circuit_hash);
        let seed: [u8; 32] = hasher.finalize().into();
        Self {
            seed,
            counter: 0,
            buf: [0u8; 32],
            offset: 32,
        }
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        if self.offset >= 32 {
            let mut hasher = Sha256::new();
            hasher.update(self.seed);
            hasher.update(self.counter.to_le_bytes());
            self.buf = hasher.finalize().into();
            self.counter = self.counter.wrapping_add(1);
            self.offset = 0;
        }
        let chunk = &self.buf[self.offset..self.offset + 8];
        self.offset += 8;
        u64::from_le_bytes([
            chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
        ])
    }
}

/// Output of a single 64-shot bit-sliced simulation batch.
#[derive(Debug, Clone)]
pub struct BatchResult {
    pub active_lanes: usize,
    pub qubits: Vec<u64>,
    pub cbits: Vec<u64>,
    pub phases_q128: [u128; 64],
    /// Bitmask of lanes that attempted `Reset` on a non-zero (uncleaned) ancilla qubit.
    pub dirty_reset_mask: u64,
}

impl BatchResult {
    #[inline]
    pub fn read_reg(&self, reg: &[u32], lane: usize) -> u64 {
        let mut val = 0u64;
        for (bit_idx, &q) in reg.iter().enumerate() {
            if ((self.qubits[q as usize] >> lane) & 1) != 0 {
                val |= 1u64 << bit_idx;
            }
        }
        val
    }

    #[inline]
    pub fn is_clean_outside(&self, keep_qubits: &[u32], lane: usize) -> bool {
        for (q, &word) in self.qubits.iter().enumerate() {
            let q32 = q as u32;
            if !keep_qubits.contains(&q32) && ((word >> lane) & 1) != 0 {
                return false;
            }
        }
        true
    }
}

#[inline]
fn add_phase(phases: &mut [u128; 64], mut mask: u64, delta: u128) {
    while mask != 0 {
        let lane = mask.trailing_zeros() as usize;
        phases[lane] = phases[lane].wrapping_add(delta);
        mask &= mask - 1;
    }
}

/// Executes 1..=64 computational-basis shots in parallel across 64-bit CPU words.
pub fn simulate_batch_64(
    circuit: &Circuit,
    init_qubits: &[u64],
    active_lanes: usize,
    rng: &mut FiatShamirRng,
) -> Result<BatchResult, String> {
    if active_lanes == 0 || active_lanes > 64 {
        return Err(format!(
            "active_lanes must be in 1..=64, got {active_lanes}"
        ));
    }
    if init_qubits.len() != circuit.num_qubits as usize {
        return Err(format!(
            "init_qubits length {} != circuit.num_qubits {}",
            init_qubits.len(),
            circuit.num_qubits
        ));
    }

    let lane_mask: u64 = if active_lanes == 64 {
        u64::MAX
    } else {
        (1u64 << active_lanes) - 1
    };

    let mut qubits = init_qubits.to_vec();
    for w in &mut qubits {
        *w &= lane_mask;
    }
    let mut cbits = vec![0u64; circuit.num_cbits as usize];
    let mut phases = [0u128; 64];
    let mut cond_stack: Vec<u64> = Vec::with_capacity(16);
    let mut active_mask = lane_mask;
    let mut dirty_reset_mask = 0u64;

    for &op in &circuit.ops {
        match op {
            Op::X(t) => {
                qubits[t as usize] ^= active_mask;
            }
            Op::Cx(c, t) => {
                let m = active_mask & qubits[c as usize];
                qubits[t as usize] ^= m;
            }
            Op::Ccx(c0, c1, t) => {
                let m = active_mask & qubits[c0 as usize] & qubits[c1 as usize];
                qubits[t as usize] ^= m;
            }
            Op::Swap(a, b) => {
                let diff = (qubits[a as usize] ^ qubits[b as usize]) & active_mask;
                qubits[a as usize] ^= diff;
                qubits[b as usize] ^= diff;
            }
            Op::Z(t) => {
                add_phase(
                    &mut phases,
                    active_mask & qubits[t as usize],
                    HALF_TURN_Q128,
                );
            }
            Op::Cz(c, t) => {
                add_phase(
                    &mut phases,
                    active_mask & qubits[c as usize] & qubits[t as usize],
                    HALF_TURN_Q128,
                );
            }
            Op::Ccz(c0, c1, t) => {
                add_phase(
                    &mut phases,
                    active_mask & qubits[c0 as usize] & qubits[c1 as usize] & qubits[t as usize],
                    HALF_TURN_Q128,
                );
            }
            Op::ZPow { target, phase_q128 } => {
                add_phase(
                    &mut phases,
                    active_mask & qubits[target as usize],
                    phase_q128,
                );
            }
            Op::Neg => {
                add_phase(&mut phases, active_mask, HALF_TURN_Q128);
            }
            Op::Hmr { target, bit } => {
                let r = rng.next_u64();
                let t = target as usize;
                let b = bit as usize;
                let flip = active_mask & qubits[t] & r;
                add_phase(&mut phases, flip, HALF_TURN_Q128);
                cbits[b] = (cbits[b] & !active_mask) | (r & active_mask);
                qubits[t] &= !active_mask;
            }
            Op::Reset(target) => {
                let t = target as usize;
                let dirty = active_mask & qubits[t];
                if dirty != 0 {
                    let r = rng.next_u64();
                    add_phase(&mut phases, dirty & r, HALF_TURN_Q128);
                    dirty_reset_mask |= dirty;
                }
                qubits[t] &= !active_mask;
            }
            Op::BitStore0(b) => {
                cbits[b as usize] &= !active_mask;
            }
            Op::BitStore1(b) => {
                cbits[b as usize] |= active_mask;
            }
            Op::BitInvert(b) => {
                cbits[b as usize] ^= active_mask;
            }
            Op::IfPush { bit, expected } => {
                let bval = cbits[bit as usize];
                let cond = if expected { bval } else { !bval };
                cond_stack.push(active_mask);
                active_mask &= cond;
            }
            Op::IfPop => {
                active_mask = cond_stack
                    .pop()
                    .ok_or_else(|| "Unmatched IfPop during simulation".to_string())?;
            }
            Op::ScopeBegin(_) | Op::ScopeEnd => {}
        }
    }

    if !cond_stack.is_empty() {
        return Err("Unclosed IfPush during simulation".to_string());
    }

    Ok(BatchResult {
        active_lanes,
        qubits,
        cbits,
        phases_q128: phases,
        dirty_reset_mask,
    })
}

/// Helper to pack up to 64 integer input values into bit-sliced qubit words for a register.
pub fn pack_register_inputs(num_qubits: u32, reg: &[u32], values: &[u64]) -> Vec<u64> {
    let mut words = vec![0u64; num_qubits as usize];
    for (lane, &val) in values.iter().take(64).enumerate() {
        for (bit_idx, &q) in reg.iter().enumerate() {
            if ((val >> bit_idx) & 1) != 0 {
                words[q as usize] |= 1u64 << lane;
            }
        }
    }
    words
}
