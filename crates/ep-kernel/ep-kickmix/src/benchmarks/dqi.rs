//! Benchmark II (Combinatorial Optimization — DQI) — Reversible Reed-Solomon Syndrome Decoder.
//!
//! Compiles a reversible single-error (and general bounded-weight) Reed-Solomon syndrome decoder
//! over GF(2^m) that recovers the error locator & magnitude from syndrome `(S0, S1)`, applies the
//! phase-kickback cancellation `(-1)^{c_loc * e_val}` left by early measurement-based uncomputation,
//! and cleanly uncomputes all workspace ancillas to |0>.
//!
//! Includes exact Clopper-Pearson UCB (`delta = 2^-128`) and DQI `R(eps+) * Q^2 * T` cost evaluation
//! with fail-closed enforcement of the `N >= 1375` shot floor.

use crate::codec_kmb::circuit_sha256;
use crate::ir::{Circuit, CircuitBuilder, CircuitStats, HALF_TURN_Q128};
use crate::sim_bitsliced::{simulate_batch_64, FiatShamirRng};
use crate::synth::gf::{gf2m_mul_xor, gf2m_square_xor, Gf2mSpec};
use crate::synth::peephole::optimize_peephole;
use crate::synth::qrom::qrom_load;
use crate::verify::{clopper_pearson_ucb, dqi_cost, DEFAULT_DELTA, DQI_MIN_SHOT_FLOOR};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DqiDecoderConfig {
    /// GF(2^m) extension degree `m` (e.g. 4 for GF(16) fast test, 8 for GF(256)).
    pub field_degree: usize,
    /// Irreducible polynomial with x^m term (e.g. `0x13` for GF(16), `0x11b` for GF(256)).
    pub irred_poly: u64,
    /// Primitive generator alpha in GF(2^m) (typically `2`, i.e., `x`).
    pub generator: u64,
    /// Codeword length `n <= 2^m - 1`.
    pub code_length: usize,
    /// Cost-vector mask `c[loc]` in GF(2^m) determining the phase parity `<c[loc], e>`.
    pub weight_vector: Vec<u64>,
    pub max_qubits: Option<u32>,
}

impl DqiDecoderConfig {
    /// Compact verified GF(2^4) Reed-Solomon t=1 decoder (n=15) for fast unit tests.
    pub fn gf16_demo() -> Self {
        Self {
            field_degree: 4,
            irred_poly: 0x13,
            generator: 2,
            code_length: 15,
            weight_vector: (1..=15).map(|i| ((i * 5 + 3) & 15) as u64).collect(),
            max_qubits: Some(64),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DqiCompileOutput {
    pub scope_badge: String,
    pub stats: CircuitStats,
    pub circuit_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DqiVerifyReport {
    pub passed: bool,
    pub shots_checked: u64,
    pub total_failures: u64,
    pub ancilla_failures: u64,
    pub phase_failures: u64,
    pub clopper_pearson_ucb: f64,
    pub dqi_cost_r_q2_t: Option<f64>,
    pub refusal_reason: Option<String>,
}

fn gf_pow(spec: Gf2mSpec, mut base: u64, mut exp: u64) -> u64 {
    let mut acc = 1u64;
    while exp > 0 {
        if (exp & 1) == 1 {
            acc = spec.mul(acc, base);
        }
        base = spec.mul(base, base);
        exp >>= 1;
    }
    acc
}

fn gf_inv(spec: Gf2mSpec, a: u64) -> u64 {
    if a == 0 {
        return 0;
    }
    let exp = (1u64 << spec.degree) - 2;
    gf_pow(spec, a, exp)
}

/// Compiles a reversible GF(2^m) Reed-Solomon t=1 syndrome decoder and phase-kickback canceller.
/// Input registers: `(s0_reg, s1_reg)` each of width `m` bits.
/// For any weight-1 error `e` at position `loc` with `S0 = e`, `S1 = e * alpha^loc`:
/// recovers `loc_elem = S1 * S0^{-1} = alpha^loc`, looks up `c[loc]`, and cancels phase
/// `(-1)^{popcount(c[loc] & S0)}` cleanly with zero garbage qubits.
pub fn compile_dqi_rs_decoder(
    cfg: &DqiDecoderConfig,
) -> Result<(Circuit, Vec<u32>, Vec<u32>, DqiCompileOutput), String> {
    let spec = Gf2mSpec::new(cfg.field_degree, cfg.irred_poly)?;
    let field_size = 1usize << cfg.field_degree;
    if cfg.code_length == 0 || cfg.code_length >= field_size {
        return Err(format!(
            "code_length {} must be in 1..{}",
            cfg.code_length, field_size
        ));
    }
    if cfg.weight_vector.len() != cfg.code_length {
        return Err("weight_vector length must equal code_length".to_string());
    }

    // Precompute exact GF(2^m) multiplicative inverse table and alpha^loc -> c[loc] lookup table
    let mut inv_table = vec![0u64; field_size];
    for (x, slot) in inv_table.iter_mut().enumerate().skip(1) {
        *slot = gf_inv(spec, x as u64);
    }
    let mut weight_by_locator = vec![0u64; field_size];
    let mut cur_alpha = 1u64;
    for &w in &cfg.weight_vector {
        weight_by_locator[cur_alpha as usize] = w & ((field_size as u64) - 1);
        cur_alpha = spec.mul(cur_alpha, cfg.generator);
    }

    let m = cfg.field_degree;
    let mut b = CircuitBuilder::new(cfg.max_qubits);
    let s0 = b.alloc_reg(m)?;
    let s1 = b.alloc_reg(m)?;

    b.with_scope(
        "rs_syndrome_decode_and_kickback",
        |b| -> Result<(), String> {
            let s0_inv = b.alloc_reg(m)?;
            let locator = b.alloc_reg(m)?;
            let c_loc = b.alloc_reg(m)?;

            // 1. s0_inv = S0^{-1} via QROM
            b.with_scope("gf_inv_qrom", |b| qrom_load(b, &s0, &s0_inv, &inv_table))?;
            // 2. locator = S1 * S0^{-1} = alpha^loc via reversible GF(2^m) multiplier
            b.with_scope("gf_locator_mul", |b| {
                gf2m_mul_xor(b, spec, &s1, &s0_inv, &locator)
            })?;
            // 3. c_loc = weight_vector[log_alpha(locator)] via QROM
            b.with_scope("weight_lookup_qrom", |b| {
                qrom_load(b, &locator, &c_loc, &weight_by_locator)
            })?;

            // 4. Phase kickback: (-1)^{popcount(c_loc & S0)} = prod_i CZ(c_loc[i], S0[i]) (0 Toffolis!)
            b.with_scope("phase_cancel", |b| {
                for (&cq, &eq) in c_loc.iter().zip(s0.iter()) {
                    b.cz(cq, eq);
                }
            });

            // 5. Exact clean uncomputation of c_loc, locator, and s0_inv
            b.with_scope("weight_lookup_uncompute", |b| {
                qrom_load(b, &locator, &c_loc, &weight_by_locator)
            })?;
            b.with_scope("gf_locator_uncompute", |b| {
                gf2m_mul_xor(b, spec, &s1, &s0_inv, &locator)
            })?;
            b.with_scope("gf_inv_uncompute", |b| {
                qrom_load(b, &s0, &s0_inv, &inv_table)
            })?;

            for q in c_loc.into_iter().rev() {
                b.free_qubit(q);
            }
            for q in locator.into_iter().rev() {
                b.free_qubit(q);
            }
            for q in s0_inv.into_iter().rev() {
                b.free_qubit(q);
            }
            Ok(())
        },
    )?;

    let raw = b.build()?;
    let opt = optimize_peephole(&raw)?;
    let stats = opt.stats(1e-8);
    let sha_hex = circuit_sha256(&opt)?
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();

    Ok((
        opt,
        s0,
        s1,
        DqiCompileOutput {
            scope_badge: "SYNTHETIC_SMALL_FIELD_BENCHMARK".to_string(),
            stats,
            circuit_sha256: sha_hex,
        },
    ))
}

/// Verifies the reversible DQI decoder across `shots` Fiat-Shamir-sampled weight-0 and weight-1
/// Reed-Solomon error patterns, enforcing the exact `N >= 1375` Clopper-Pearson UCB shot floor.
pub fn verify_dqi_rs_decoder(
    circuit: &Circuit,
    cfg: &DqiDecoderConfig,
    s0_reg: &[u32],
    s1_reg: &[u32],
    shots: u64,
) -> Result<DqiVerifyReport, String> {
    circuit.validate()?;
    let spec = Gf2mSpec::new(cfg.field_degree, cfg.irred_poly)?;
    let hash_bytes = circuit_sha256(circuit)?;
    let mut rng = FiatShamirRng::from_circuit_and_salt(&hash_bytes, b"benchmark-2-dqi");

    let field_size = 1u64 << cfg.field_degree;
    let mut alphas = Vec::with_capacity(cfg.code_length);
    let mut a = 1u64;
    for _ in 0..cfg.code_length {
        alphas.push(a);
        a = spec.mul(a, cfg.generator);
    }

    let mut total_failures = 0u64;
    let mut ancilla_failures = 0u64;
    let mut phase_failures = 0u64;
    let mut remaining = shots;
    let mut keep = s0_reg.to_vec();
    keep.extend_from_slice(s1_reg);

    while remaining > 0 {
        let lanes = (remaining.min(64)) as usize;
        let mut init = vec![0u64; circuit.num_qubits as usize];
        let mut expected_s0 = [0u64; 64];
        let mut expected_s1 = [0u64; 64];
        let mut expected_phase = [0u128; 64];

        for lane in 0..lanes {
            let r = rng.next_u64();
            // Sample weight-0 (1/16) or weight-1 error pattern
            let (sv0, sv1, exp_p) = if (r & 15) == 0 {
                (0u64, 0u64, 0u128)
            } else {
                let loc = ((r >> 4) as usize) % cfg.code_length;
                let err_val = 1 + ((r >> 20) % (field_size - 1));
                let s0_val = err_val;
                let s1_val = spec.mul(err_val, alphas[loc]);
                let w = cfg.weight_vector[loc] & (field_size - 1);
                let parity = (w & err_val).count_ones() & 1;
                let ph = if parity == 1 { HALF_TURN_Q128 } else { 0 };
                (s0_val, s1_val, ph)
            };
            expected_s0[lane] = sv0;
            expected_s1[lane] = sv1;
            expected_phase[lane] = exp_p;

            for (bit, &q) in s0_reg.iter().enumerate() {
                if ((sv0 >> bit) & 1) == 1 {
                    init[q as usize] |= 1u64 << lane;
                }
            }
            for (bit, &q) in s1_reg.iter().enumerate() {
                if ((sv1 >> bit) & 1) == 1 {
                    init[q as usize] |= 1u64 << lane;
                }
            }
        }

        let res = simulate_batch_64(circuit, &init, lanes, &mut rng)?;
        for lane in 0..lanes {
            let val_bad = res.read_reg(s0_reg, lane) != expected_s0[lane]
                || res.read_reg(s1_reg, lane) != expected_s1[lane];
            let anc_bad =
                ((res.dirty_reset_mask >> lane) & 1) != 0 || !res.is_clean_outside(&keep, lane);
            let ph_bad = res.phases_q128[lane] != expected_phase[lane];
            if anc_bad {
                ancilla_failures += 1;
            }
            if ph_bad {
                phase_failures += 1;
            }
            if val_bad || anc_bad || ph_bad {
                total_failures += 1;
            }
        }
        remaining -= lanes as u64;
    }

    let ucb = clopper_pearson_ucb(shots, total_failures, DEFAULT_DELTA)?;
    let stats = circuit.stats(1e-8);

    if shots < DQI_MIN_SHOT_FLOOR {
        return Ok(DqiVerifyReport {
            passed: false,
            shots_checked: shots,
            total_failures,
            ancilla_failures,
            phase_failures,
            clopper_pearson_ucb: ucb,
            dqi_cost_r_q2_t: None,
            refusal_reason: Some(format!(
                "Shot count {shots} below DQI fail-closed floor {DQI_MIN_SHOT_FLOOR} (UCB={ucb:.5} >= 0.0625)"
            )),
        });
    }

    match dqi_cost(stats.num_qubits, stats.toffoli_count, ucb) {
        Ok(cost) => Ok(DqiVerifyReport {
            passed: true,
            shots_checked: shots,
            total_failures,
            ancilla_failures,
            phase_failures,
            clopper_pearson_ucb: ucb,
            dqi_cost_r_q2_t: Some(cost),
            refusal_reason: None,
        }),
        Err(reason) => Ok(DqiVerifyReport {
            passed: false,
            shots_checked: shots,
            total_failures,
            ancilla_failures,
            phase_failures,
            clopper_pearson_ucb: ucb,
            dqi_cost_r_q2_t: None,
            refusal_reason: Some(reason),
        }),
    }
}
/// Computes `flag ^= (reg != 0)` cleanly using `reg.len() - 1` Toffolis and 0-Toffoli HMR uncomputation.
fn xor_reg_nonzero(b: &mut CircuitBuilder, reg: &[u32], flag: u32) -> Result<(), String> {
    let m = reg.len();
    if m == 0 {
        return Ok(());
    }
    if m == 1 {
        b.cx(reg[0], flag);
        return Ok(());
    }
    for &q in reg {
        b.x(q);
    }
    let mut prefix = Vec::with_capacity(m - 1);
    let p0 = b.alloc_qubit()?;
    b.logical_and(reg[0], reg[1], p0);
    prefix.push(p0);
    for (i, &ri) in reg.iter().enumerate().skip(2) {
        let prev = prefix[i - 2];
        let pi = b.alloc_qubit()?;
        b.logical_and(prev, ri, pi);
        prefix.push(pi);
    }
    // all_zero == prefix[m - 2] -> nonzero == !all_zero
    b.x(flag);
    b.cx(prefix[m - 2], flag);

    for (i, &ri) in reg.iter().enumerate().skip(2).rev() {
        let prev = prefix[i - 2];
        let pi = prefix[i - 1];
        b.uncompute_logical_and(prev, ri, pi);
        b.free_already_reset_qubit(pi);
    }
    b.uncompute_logical_and(reg[0], reg[1], p0);
    b.free_already_reset_qubit(p0);
    for &q in reg {
        b.x(q);
    }
    Ok(())
}

/// Reversible multi-error (t = 2) Reed-Solomon syndrome decoder over GF(2^m).
/// Input registers: `(s0, s1, s2, s3)` each of width `m` bits.
/// Solves the Peterson-Gorenstein-Zierler key equation (`Delta = S0*S2 + S1^2`) and Artin-Schreier
/// quadratic (`y^2 + y = sigma2 / sigma1^2`) to cancel phase `(-1)^{<c[X1], e1> ^ <c[X2], e2>}`
/// for all weight-0, weight-1, and weight-2 error patterns with 0 garbage ancillas.
#[allow(clippy::type_complexity)]
pub fn compile_dqi_rs_t2_decoder(
    cfg: &DqiDecoderConfig,
) -> Result<(Circuit, [Vec<u32>; 4], DqiCompileOutput), String> {
    let spec = Gf2mSpec::new(cfg.field_degree, cfg.irred_poly)?;
    let field_size = 1usize << cfg.field_degree;
    if cfg.code_length < 2 || cfg.code_length >= field_size {
        return Err(format!(
            "code_length {} must be in 2..{}",
            cfg.code_length, field_size
        ));
    }
    if cfg.weight_vector.len() != cfg.code_length {
        return Err("weight_vector length must equal code_length".to_string());
    }

    let mut inv_table = vec![0u64; field_size];
    for (x, slot) in inv_table.iter_mut().enumerate().skip(1) {
        *slot = gf_inv(spec, x as u64);
    }
    let mut weight_by_locator = vec![0u64; field_size];
    let mut cur_alpha = 1u64;
    for &w in &cfg.weight_vector {
        weight_by_locator[cur_alpha as usize] = w & ((field_size as u64) - 1);
        cur_alpha = spec.mul(cur_alpha, cfg.generator);
    }
    let mut artin_table = vec![0u64; field_size];
    for y in 0..field_size {
        let y_u64 = y as u64;
        let tau = spec.mul(y_u64, y_u64) ^ y_u64;
        if tau != 0 && artin_table[tau as usize] == 0 {
            artin_table[tau as usize] = y_u64;
        }
    }

    let m = cfg.field_degree;
    let mut b = CircuitBuilder::new(cfg.max_qubits);
    let s0 = b.alloc_reg(m)?;
    let s1 = b.alloc_reg(m)?;
    let s2 = b.alloc_reg(m)?;
    let s3 = b.alloc_reg(m)?;

    b.with_scope(
        "rs_t2_key_equation_and_kickback",
        |b| -> Result<(), String> {
            // 1. Delta = S0 * S2 + S1^2 and flag is_w2 = (Delta != 0)
            let delta = b.alloc_reg(m)?;
            gf2m_square_xor(b, spec, &s1, &delta)?;
            gf2m_mul_xor(b, spec, &s0, &s2, &delta)?;
            let is_w2 = b.alloc_qubit()?;
            xor_reg_nonzero(b, &delta, is_w2)?;

            // 2. Weight-0 / Weight-1 branch (active when is_w2 == 0)
            b.with_scope("rs_t2_weight1_branch", |b| -> Result<(), String> {
                let s0_inv = b.alloc_reg(m)?;
                let x0 = b.alloc_reg(m)?;
                let c0 = b.alloc_reg(m)?;
                qrom_load(b, &s0, &s0_inv, &inv_table)?;
                gf2m_mul_xor(b, spec, &s1, &s0_inv, &x0)?;
                qrom_load(b, &x0, &c0, &weight_by_locator)?;

                b.x(is_w2);
                for (&cq, &eq) in c0.iter().zip(s0.iter()) {
                    b.ccz(is_w2, cq, eq);
                }
                b.x(is_w2);

                qrom_load(b, &x0, &c0, &weight_by_locator)?;
                gf2m_mul_xor(b, spec, &s1, &s0_inv, &x0)?;
                qrom_load(b, &s0, &s0_inv, &inv_table)?;
                for q in c0.into_iter().rev() {
                    b.free_qubit(q);
                }
                for q in x0.into_iter().rev() {
                    b.free_qubit(q);
                }
                for q in s0_inv.into_iter().rev() {
                    b.free_qubit(q);
                }
                Ok(())
            })?;

            // 3. Weight-2 branch (active when is_w2 == 1)
            b.with_scope("rs_t2_weight2_branch", |b| -> Result<(), String> {
                let delta_inv = b.alloc_reg(m)?;
                let num1 = b.alloc_reg(m)?;
                let num2 = b.alloc_reg(m)?;
                let sigma1 = b.alloc_reg(m)?;
                let sigma2 = b.alloc_reg(m)?;
                let sigma1_inv = b.alloc_reg(m)?;
                let sigma1_inv_sq = b.alloc_reg(m)?;
                let tau = b.alloc_reg(m)?;
                let y1 = b.alloc_reg(m)?;
                let x1 = b.alloc_reg(m)?;
                let x2 = b.alloc_reg(m)?;
                let t_e1 = b.alloc_reg(m)?;
                let e1 = b.alloc_reg(m)?;
                let e2 = b.alloc_reg(m)?;
                let c1 = b.alloc_reg(m)?;
                let c2 = b.alloc_reg(m)?;

                // Forward computation
                qrom_load(b, &delta, &delta_inv, &inv_table)?;
                gf2m_mul_xor(b, spec, &s0, &s3, &num1)?;
                gf2m_mul_xor(b, spec, &s1, &s2, &num1)?;
                gf2m_square_xor(b, spec, &s2, &num2)?;
                gf2m_mul_xor(b, spec, &s1, &s3, &num2)?;

                gf2m_mul_xor(b, spec, &num1, &delta_inv, &sigma1)?;
                gf2m_mul_xor(b, spec, &num2, &delta_inv, &sigma2)?;

                qrom_load(b, &sigma1, &sigma1_inv, &inv_table)?;
                gf2m_square_xor(b, spec, &sigma1_inv, &sigma1_inv_sq)?;
                gf2m_mul_xor(b, spec, &sigma2, &sigma1_inv_sq, &tau)?;
                qrom_load(b, &tau, &y1, &artin_table)?;

                gf2m_mul_xor(b, spec, &sigma1, &y1, &x1)?;
                for i in 0..m {
                    b.cx(x1[i], x2[i]);
                    b.cx(sigma1[i], x2[i]);
                }

                for i in 0..m {
                    b.cx(s1[i], t_e1[i]);
                }
                gf2m_mul_xor(b, spec, &s0, &x2, &t_e1)?;
                gf2m_mul_xor(b, spec, &t_e1, &sigma1_inv, &e1)?;
                for i in 0..m {
                    b.cx(s0[i], e2[i]);
                    b.cx(e1[i], e2[i]);
                }

                qrom_load(b, &x1, &c1, &weight_by_locator)?;
                qrom_load(b, &x2, &c2, &weight_by_locator)?;

                // Controlled phase kickback for both errors
                for i in 0..m {
                    b.ccz(is_w2, c1[i], e1[i]);
                    b.ccz(is_w2, c2[i], e2[i]);
                }

                // Exact reverse uncomputation
                qrom_load(b, &x2, &c2, &weight_by_locator)?;
                qrom_load(b, &x1, &c1, &weight_by_locator)?;
                for i in (0..m).rev() {
                    b.cx(e1[i], e2[i]);
                    b.cx(s0[i], e2[i]);
                }
                gf2m_mul_xor(b, spec, &t_e1, &sigma1_inv, &e1)?;
                gf2m_mul_xor(b, spec, &s0, &x2, &t_e1)?;
                for i in (0..m).rev() {
                    b.cx(s1[i], t_e1[i]);
                }
                for i in (0..m).rev() {
                    b.cx(sigma1[i], x2[i]);
                    b.cx(x1[i], x2[i]);
                }
                gf2m_mul_xor(b, spec, &sigma1, &y1, &x1)?;
                qrom_load(b, &tau, &y1, &artin_table)?;
                gf2m_mul_xor(b, spec, &sigma2, &sigma1_inv_sq, &tau)?;
                gf2m_square_xor(b, spec, &sigma1_inv, &sigma1_inv_sq)?;
                qrom_load(b, &sigma1, &sigma1_inv, &inv_table)?;
                gf2m_mul_xor(b, spec, &num2, &delta_inv, &sigma2)?;
                gf2m_mul_xor(b, spec, &num1, &delta_inv, &sigma1)?;
                gf2m_mul_xor(b, spec, &s1, &s3, &num2)?;
                gf2m_square_xor(b, spec, &s2, &num2)?;
                gf2m_mul_xor(b, spec, &s1, &s2, &num1)?;
                gf2m_mul_xor(b, spec, &s0, &s3, &num1)?;
                qrom_load(b, &delta, &delta_inv, &inv_table)?;

                for reg in [
                    c2,
                    c1,
                    e2,
                    e1,
                    t_e1,
                    x2,
                    x1,
                    y1,
                    tau,
                    sigma1_inv_sq,
                    sigma1_inv,
                    sigma2,
                    sigma1,
                    num2,
                    num1,
                    delta_inv,
                ] {
                    for q in reg.into_iter().rev() {
                        b.free_qubit(q);
                    }
                }
                Ok(())
            })?;

            // 4. Uncompute is_w2 & delta
            xor_reg_nonzero(b, &delta, is_w2)?;
            b.free_qubit(is_w2);
            gf2m_mul_xor(b, spec, &s0, &s2, &delta)?;
            gf2m_square_xor(b, spec, &s1, &delta)?;
            for q in delta.into_iter().rev() {
                b.free_qubit(q);
            }
            Ok(())
        },
    )?;

    let raw = b.build()?;
    let opt = optimize_peephole(&raw)?;
    let stats = opt.stats(1e-8);
    let sha_hex = circuit_sha256(&opt)?
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();

    Ok((
        opt,
        [s0, s1, s2, s3],
        DqiCompileOutput {
            scope_badge: "MULTI_ERROR_T2_GF2M_RS_DECODER".to_string(),
            stats,
            circuit_sha256: sha_hex,
        },
    ))
}

/// Verifies the t=2 RS decoder across Fiat-Shamir-sampled weight-0, weight-1, and weight-2 errors.
pub fn verify_dqi_rs_t2_decoder(
    circuit: &Circuit,
    cfg: &DqiDecoderConfig,
    regs: &[Vec<u32>; 4],
    shots: u64,
) -> Result<DqiVerifyReport, String> {
    circuit.validate()?;
    let spec = Gf2mSpec::new(cfg.field_degree, cfg.irred_poly)?;
    let hash_bytes = circuit_sha256(circuit)?;
    let mut rng = FiatShamirRng::from_circuit_and_salt(&hash_bytes, b"benchmark-2-dqi-t2");

    let field_size = 1u64 << cfg.field_degree;
    let mut alphas = Vec::with_capacity(cfg.code_length);
    let mut a = 1u64;
    for _ in 0..cfg.code_length {
        alphas.push(a);
        a = spec.mul(a, cfg.generator);
    }

    let mut total_failures = 0u64;
    let mut ancilla_failures = 0u64;
    let mut phase_failures = 0u64;
    let mut remaining = shots;
    let mut keep = Vec::new();
    for r in regs {
        keep.extend_from_slice(r);
    }

    while remaining > 0 {
        let lanes = (remaining.min(64)) as usize;
        let mut init = vec![0u64; circuit.num_qubits as usize];
        let mut exp_s = [[0u64; 4]; 64];
        let mut exp_phase = [0u128; 64];

        for lane in 0..lanes {
            let r = rng.next_u64();
            let wt_sel = r & 7;
            let (s_vals, ph) = if wt_sel == 0 {
                ([0u64; 4], 0u128)
            } else if wt_sel <= 2 {
                let loc = ((r >> 3) as usize) % cfg.code_length;
                let e = 1 + ((r >> 16) % (field_size - 1));
                let x = alphas[loc];
                let x2 = spec.mul(x, x);
                let x3 = spec.mul(x2, x);
                let sv = [e, spec.mul(e, x), spec.mul(e, x2), spec.mul(e, x3)];
                let w = cfg.weight_vector[loc] & (field_size - 1);
                let p = if ((w & e).count_ones() & 1) == 1 {
                    HALF_TURN_Q128
                } else {
                    0
                };
                (sv, p)
            } else {
                let l1 = ((r >> 3) as usize) % cfg.code_length;
                let step = 1 + (((r >> 11) as usize) % (cfg.code_length - 1));
                let l2 = (l1 + step) % cfg.code_length;
                let e1 = 1 + ((r >> 20) % (field_size - 1));
                let e2 = 1 + ((r >> 32) % (field_size - 1));
                let x1 = alphas[l1];
                let x2 = alphas[l2];
                let x1_2 = spec.mul(x1, x1);
                let x2_2 = spec.mul(x2, x2);
                let x1_3 = spec.mul(x1_2, x1);
                let x2_3 = spec.mul(x2_2, x2);
                let sv = [
                    e1 ^ e2,
                    spec.mul(e1, x1) ^ spec.mul(e2, x2),
                    spec.mul(e1, x1_2) ^ spec.mul(e2, x2_2),
                    spec.mul(e1, x1_3) ^ spec.mul(e2, x2_3),
                ];
                let w1 = cfg.weight_vector[l1] & (field_size - 1);
                let w2 = cfg.weight_vector[l2] & (field_size - 1);
                let parity = ((w1 & e1).count_ones() + (w2 & e2).count_ones()) & 1;
                let p = if parity == 1 { HALF_TURN_Q128 } else { 0 };
                (sv, p)
            };

            exp_s[lane] = s_vals;
            exp_phase[lane] = ph;
            for (r_idx, reg) in regs.iter().enumerate() {
                for (bit, &q) in reg.iter().enumerate() {
                    if ((s_vals[r_idx] >> bit) & 1) == 1 {
                        init[q as usize] |= 1u64 << lane;
                    }
                }
            }
        }

        let res = simulate_batch_64(circuit, &init, lanes, &mut rng)?;
        for lane in 0..lanes {
            let val_bad = (0..4).any(|i| res.read_reg(&regs[i], lane) != exp_s[lane][i]);
            let anc_bad =
                ((res.dirty_reset_mask >> lane) & 1) != 0 || !res.is_clean_outside(&keep, lane);
            let ph_bad = res.phases_q128[lane] != exp_phase[lane];
            if anc_bad {
                ancilla_failures += 1;
            }
            if ph_bad {
                phase_failures += 1;
            }
            if val_bad || anc_bad || ph_bad {
                total_failures += 1;
            }
        }
        remaining -= lanes as u64;
    }

    let ucb = clopper_pearson_ucb(shots, total_failures, DEFAULT_DELTA)?;
    let stats = circuit.stats(1e-8);
    if shots < DQI_MIN_SHOT_FLOOR {
        return Ok(DqiVerifyReport {
            passed: false,
            shots_checked: shots,
            total_failures,
            ancilla_failures,
            phase_failures,
            clopper_pearson_ucb: ucb,
            dqi_cost_r_q2_t: None,
            refusal_reason: Some(format!(
                "Shot count {shots} below DQI fail-closed floor {DQI_MIN_SHOT_FLOOR}"
            )),
        });
    }
    match dqi_cost(stats.num_qubits, stats.toffoli_count, ucb) {
        Ok(cost) => Ok(DqiVerifyReport {
            passed: total_failures == 0,
            shots_checked: shots,
            total_failures,
            ancilla_failures,
            phase_failures,
            clopper_pearson_ucb: ucb,
            dqi_cost_r_q2_t: Some(cost),
            refusal_reason: None,
        }),
        Err(reason) => Ok(DqiVerifyReport {
            passed: false,
            shots_checked: shots,
            total_failures,
            ancilla_failures,
            phase_failures,
            clopper_pearson_ucb: ucb,
            dqi_cost_r_q2_t: None,
            refusal_reason: Some(reason),
        }),
    }
}
