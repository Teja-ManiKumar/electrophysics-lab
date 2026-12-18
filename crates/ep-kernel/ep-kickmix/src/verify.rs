use crate::codec_kmb::circuit_sha256;
use crate::ir::{phase_distance_turns, turns_to_q128, Circuit};
use crate::sim_bitsliced::{pack_register_inputs, simulate_batch_64, FiatShamirRng};
use serde::{Deserialize, Serialize};

/// Competition false-pass probability ceiling: delta = 2^-128.
pub const DEFAULT_DELTA: f64 = 2.938_735_877_055_719e-39;
/// Minimum shot floor for DQI to pass epsilon^+ < 1/16 even with 0 errors.
pub const DQI_MIN_SHOT_FLOOR: u64 = 1375;

/// Lanczos approximation for ln(Gamma(x)), accurate to ~15 digits for x > 0.5.
fn lgamma(x: f64) -> f64 {
    const COEFFS: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    let z = x - 1.0;
    let mut sum = COEFFS[0];
    for (i, &c) in COEFFS.iter().enumerate().skip(1) {
        sum += c / (z + (i as f64));
    }
    let t = z + 7.5;
    0.5 * (2.0 * std::f64::consts::PI).ln() + (z + 0.5) * t.ln() - t + sum.ln()
}

fn log_binom_pmf(n: u64, k: u64, p: f64) -> f64 {
    if p <= 0.0 {
        return if k == 0 { 0.0 } else { f64::NEG_INFINITY };
    }
    if p >= 1.0 {
        return if k == n { 0.0 } else { f64::NEG_INFINITY };
    }
    let nf = n as f64;
    let kf = k as f64;
    let log_comb = lgamma(nf + 1.0) - lgamma(kf + 1.0) - lgamma((n - k) as f64 + 1.0);
    log_comb + kf * p.ln() + ((n - k) as f64) * (1.0 - p).ln()
}

fn log_binom_cdf(n: u64, k: u64, p: f64) -> f64 {
    let mut terms = Vec::with_capacity((k as usize) + 1);
    let mut max_v = f64::NEG_INFINITY;
    for i in 0..=k {
        let v = log_binom_pmf(n, i, p);
        if v > max_v {
            max_v = v;
        }
        terms.push(v);
    }
    if !max_v.is_finite() {
        return f64::NEG_INFINITY;
    }
    let mut sum = 0.0;
    for v in terms {
        sum += (v - max_v).exp();
    }
    max_v + sum.ln()
}

/// Exact one-sided Clopper-Pearson upper confidence bound epsilon^+ at false-pass probability delta.
pub fn clopper_pearson_ucb(shots: u64, failures: u64, delta: f64) -> Result<f64, String> {
    if shots == 0 {
        return Err("shots must be >= 1".to_string());
    }
    if failures > shots {
        return Err(format!(
            "failures ({failures}) cannot exceed shots ({shots})"
        ));
    }
    if !(delta > 0.0 && delta < 1.0 && delta.is_finite()) {
        return Err(format!("delta must be in (0, 1), got {delta}"));
    }
    if failures == shots {
        return Ok(1.0);
    }
    if failures == 0 {
        return Ok(-(delta.ln() / (shots as f64)).exp_m1());
    }

    let target_log = delta.ln();
    let mut lo = (failures as f64) / (shots as f64);
    let mut hi = 1.0;
    for _ in 0..64 {
        let mid = 0.5 * (lo + hi);
        let log_cdf = log_binom_cdf(shots, failures, mid);
        if log_cdf > target_log {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Ok(hi)
}

/// DQI repetition overhead R(epsilon) = ln(2) / -ln(0.5 + 2*sqrt(epsilon)).
/// Fails closed if epsilon >= 1/16 (6.25%).
pub fn dqi_repetition_factor(eps_ucb: f64) -> Result<f64, String> {
    if !(0.0..0.0625).contains(&eps_ucb) {
        return Err(format!(
            "DQI verifier fail-closed: failure UCB {eps_ucb:.6} >= 1/16 (0.0625)"
        ));
    }
    let arg = 0.5 + 2.0 * eps_ucb.sqrt();
    Ok(std::f64::consts::LN_2 / (-arg.ln()))
}

/// Benchmark I (Fusion Energy invsqrt) cost = Q * C_eq.
pub fn invsqrt_cost(qubits: u32, toffoli_equivalent: f64) -> f64 {
    (qubits as f64) * toffoli_equivalent
}

/// Benchmark II (DQI) cost = R(eps_ucb) * Q^2 * T.
pub fn dqi_cost(qubits: u32, toffoli_count: u64, eps_ucb: f64) -> Result<f64, String> {
    let rep = dqi_repetition_factor(eps_ucb)?;
    let q = qubits as f64;
    Ok(rep * q * q * (toffoli_count as f64))
}

/// Benchmark III (FeMoCo dfthcsos) effective lambda = sqrt(E_gap * (2*Lambda - E_gap)).
pub fn dfthcsos_lambda_eff(lambda: f64, e_gap: f64) -> Result<f64, String> {
    if lambda <= 49.0 {
        return Err(format!(
            "dfthcsos fail-closed: Lambda {lambda} must exceed 49.0"
        ));
    }
    if e_gap <= 3.914_898 {
        return Err(format!(
            "dfthcsos fail-closed: E_gap {e_gap} must exceed 3.914898 Ha"
        ));
    }
    let radicand = e_gap * (2.0 * lambda - e_gap);
    if radicand <= 0.0 || !radicand.is_finite() {
        return Err("dfthcsos fail-closed: non-positive lambda_eff radicand".to_string());
    }
    Ok(radicand.sqrt())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerificationReport {
    pub passed: bool,
    pub shots_checked: u64,
    pub value_failures: u64,
    pub ancilla_failures: u64,
    pub phase_failures: u64,
    pub total_failures: u64,
    pub max_phase_error_turns: f64,
    pub clopper_pearson_ucb: f64,
    pub circuit_sha256: String,
    pub num_qubits: u32,
    pub toffoli_equivalent: f64,
    pub reaction_depth: u64,
}

/// Verifies a phase-oracle circuit on a list of input values using Fiat-Shamir bit-sliced execution.
pub fn verify_phase_oracle<F>(
    circuit: &Circuit,
    input_reg: &[u32],
    inputs: &[u64],
    shots_per_input: usize,
    salt: &[u8],
    z_pow_eps: f64,
    expected_fn: F,
) -> Result<VerificationReport, String>
where
    F: Fn(u64) -> (f64, f64), // returns (expected_phase_turns, max_allowed_error_turns)
{
    circuit.validate()?;
    if inputs.is_empty() || shots_per_input == 0 {
        return Err("inputs and shots_per_input must be non-empty".to_string());
    }
    let hash_bytes = circuit_sha256(circuit)?;
    let mut rng = FiatShamirRng::from_circuit_and_salt(&hash_bytes, salt);

    let mut shots_checked = 0u64;
    let mut value_failures = 0u64;
    let mut ancilla_failures = 0u64;
    let mut phase_failures = 0u64;
    let mut total_failures = 0u64;
    let mut max_phase_error_turns = 0.0f64;

    let mut batch_vals: Vec<u64> = Vec::with_capacity(64);
    for &x in inputs {
        for _ in 0..shots_per_input {
            batch_vals.push(x);
            if batch_vals.len() == 64 {
                run_verify_batch(
                    circuit,
                    input_reg,
                    &batch_vals,
                    &mut rng,
                    &expected_fn,
                    &mut shots_checked,
                    &mut value_failures,
                    &mut ancilla_failures,
                    &mut phase_failures,
                    &mut total_failures,
                    &mut max_phase_error_turns,
                )?;
                batch_vals.clear();
            }
        }
    }
    if !batch_vals.is_empty() {
        run_verify_batch(
            circuit,
            input_reg,
            &batch_vals,
            &mut rng,
            &expected_fn,
            &mut shots_checked,
            &mut value_failures,
            &mut ancilla_failures,
            &mut phase_failures,
            &mut total_failures,
            &mut max_phase_error_turns,
        )?;
    }

    let ucb = clopper_pearson_ucb(shots_checked, total_failures, DEFAULT_DELTA)?;
    let stats = circuit.stats(z_pow_eps);
    let sha_hex = hash_bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();

    Ok(VerificationReport {
        passed: total_failures == 0,
        shots_checked,
        value_failures,
        ancilla_failures,
        phase_failures,
        total_failures,
        max_phase_error_turns,
        clopper_pearson_ucb: ucb,
        circuit_sha256: sha_hex,
        num_qubits: stats.num_qubits,
        toffoli_equivalent: stats.toffoli_equivalent,
        reaction_depth: stats.reaction_depth,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_verify_batch<F>(
    circuit: &Circuit,
    input_reg: &[u32],
    batch_vals: &[u64],
    rng: &mut FiatShamirRng,
    expected_fn: &F,
    shots_checked: &mut u64,
    value_failures: &mut u64,
    ancilla_failures: &mut u64,
    phase_failures: &mut u64,
    total_failures: &mut u64,
    max_phase_error_turns: &mut f64,
) -> Result<(), String>
where
    F: Fn(u64) -> (f64, f64),
{
    let init = pack_register_inputs(circuit.num_qubits, input_reg, batch_vals);
    let res = simulate_batch_64(circuit, &init, batch_vals.len(), rng)?;
    for (lane, &x) in batch_vals.iter().enumerate() {
        *shots_checked += 1;
        let out_x = res.read_reg(input_reg, lane);
        let val_bad = out_x != x;
        let dirty_reset = ((res.dirty_reset_mask >> lane) & 1) != 0;
        let anc_bad = dirty_reset || !res.is_clean_outside(input_reg, lane);

        let (exp_turns, tol_turns) = expected_fn(x);
        let exp_q128 = turns_to_q128(exp_turns);
        let err = phase_distance_turns(res.phases_q128[lane], exp_q128);
        if err > *max_phase_error_turns {
            *max_phase_error_turns = err;
        }
        let phase_bad = err > tol_turns;

        if val_bad {
            *value_failures += 1;
        }
        if anc_bad {
            *ancilla_failures += 1;
        }
        if phase_bad {
            *phase_failures += 1;
        }
        if val_bad || anc_bad || phase_bad {
            *total_failures += 1;
        }
    }
    Ok(())
}
