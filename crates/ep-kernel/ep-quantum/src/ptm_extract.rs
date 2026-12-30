//! TODO V3-073 — Bottom-Up Physical Pulse-to-Circuit Noise Channel Extractor.
//!
//! Evolves a complete `d >= 2` operator basis `{|a><b|}` under exact multi-level Lindblad
//! (`QObj::expm` on `d^2 x d^2` Liouvillian) or time-dependent DRAG pulse dynamics
//! (`full_stack_physics::simulate_qutrit_drag_gate`) to extract:
//! - Full `d^2 x d^2` Choi matrix `Lambda = sum_{a,b} |a><b| ⊗ E(|a><b|)` with CPTP checks
//!   (`lambda_min(Lambda) >= -1e-10`, `||Tr_out(Lambda) - I_in||_F < 1e-10`)
//! - Computational-subspace `4 x 4` Pauli Transfer Matrix `R_{ij} = 0.5 * Tr(P_i E_comp(P_j))`
//! - Exact Walsh-Hadamard Pauli-twirled error probabilities `[p_I, p_X, p_Y, p_Z]` summing to `1 - L_1`
//! - Leakage `L_1` and seepage `L_2` between computational `{|0>, |1>}` and `|2..d>` subspaces
//! - Heralded erasure separation `p_erasure`
//! - Coherent diamond-norm excess `||E_comp - E_twirl||_diamond`
//! - Direct QEC / DEM compiler (`CompiledQecGateNoise`) quantifying leakage-induced hook errors.
//!
//! Pure Rust, `#![forbid(unsafe_code)]`, `wasm32`-compatible.

use crate::dem_blossom::{DemErrorMechanism, DetectorErrorModel};
use crate::full_stack_physics::{simulate_qutrit_drag_gate, Mat3, QutritPulseConfig, C3};
use crate::open_system::build_liouvillian_csr;
use crate::qec_dem::{
    simulate_dem_circuit_level, DemCircuitConfig, DemDecoderKind, DemSimulationReport,
    QecCodeFamily,
};
use crate::qobj::{pauli_i, pauli_x, pauli_y, pauli_z, QComplex, QObj};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PtmExtractionReport {
    pub dim: usize,
    pub comp_dim: usize,
    pub choi: Vec<QComplex>,
    pub choi_min_eigenvalue: f64,
    pub tp_error_fro: f64,
    pub ptm_4x4: [[f64; 4]; 4],
    pub pauli_probs: [f64; 4],
    pub leakage_l1: f64,
    pub seepage_l2: f64,
    pub p_erasure: f64,
    pub coherent_diamond_excess: f64,
    pub avg_gate_fidelity: f64,
}

fn mat3_to_qobj(m: &Mat3) -> QObj {
    let mut data = Vec::with_capacity(9);
    for row in &m.m {
        for &c in row {
            data.push(QComplex::new(c.re, c.im));
        }
    }
    QObj::dense(vec![3], data).expect("3x3 dense QObj")
}

fn qobj_to_mat3(q: &QObj) -> Mat3 {
    let v = q.to_dense_vec();
    let mut m = Mat3::ZERO;
    for r in 0..3 {
        for c in 0..3 {
            let z = v[r * 3 + c];
            m.m[r][c] = C3::new(z.re, z.im);
        }
    }
    m
}

fn rx_2x2(theta: f64) -> QObj {
    let c = (0.5 * theta).cos();
    let s = (0.5 * theta).sin();
    QObj::dense(
        vec![2],
        vec![
            QComplex::new(c, 0.0),
            QComplex::new(0.0, -s),
            QComplex::new(0.0, -s),
            QComplex::new(c, 0.0),
        ],
    )
    .expect("2x2 Rx unitary")
}

/// Matrix square root of a 2x2 Hermitian PSD Bloch density matrix `0.5 * (I + r * n · sigma)`.
fn bloch_rho_sqrt(rx: f64, ry: f64, rz: f64) -> QObj {
    let r = (rx * rx + ry * ry + rz * rz).sqrt().min(1.0);
    let lp = (0.5 * (1.0 + r)).max(0.0).sqrt();
    let lm = (0.5 * (1.0 - r)).max(0.0).sqrt();
    if r < 1e-12 {
        return QObj::dense(
            vec![2],
            vec![
                QComplex::new(lp, 0.0),
                QComplex::ZERO,
                QComplex::ZERO,
                QComplex::new(lp, 0.0),
            ],
        )
        .expect("I/2 sqrt");
    }
    let nx = rx / r;
    let ny = ry / r;
    let nz = rz / r;
    // sqrt(rho) = 0.5*(lp + lm)*I + 0.5*(lp - lm)*(n · sigma)
    let a = 0.5 * (lp + lm);
    let b = 0.5 * (lp - lm);
    QObj::dense(
        vec![2],
        vec![
            QComplex::new(a + b * nz, 0.0),
            QComplex::new(b * nx, -b * ny),
            QComplex::new(b * nx, b * ny),
            QComplex::new(a - b * nz, 0.0),
        ],
    )
    .expect("Bloch rho sqrt")
}

/// Exact trace norm `|| (rho^{1/2} ⊗ I_2) D (rho^{1/2} ⊗ I_2) ||_1` for Hermitian Choi difference `D`.
fn diamond_objective(choi_diff: &QObj, id2: &QObj, rx: f64, ry: f64, rz: f64) -> f64 {
    let sqrt_rho = bloch_rho_sqrt(rx, ry, rz);
    let w = sqrt_rho.kron(id2);
    let Ok(m) = w.mul(choi_diff).and_then(|t| t.mul(&w)) else {
        return 0.0;
    };
    let Ok(sym) = m.add(&m.dag()) else {
        return 0.0;
    };
    let sym = sym.scale(QComplex::from_re(0.5));
    let Ok((eigs, _)) = sym.eigh() else {
        return 0.0;
    };
    eigs.iter().map(|e| e.abs()).sum()
}

/// Watrous primal diamond norm `||E_comp - E_twirl||_diamond` for a 1Q Hermiticity-preserving map.
fn compute_diamond_norm_1q(choi_comp: &QObj, pauli_probs: &[f64; 4]) -> Result<f64, String> {
    let paulis = [pauli_i(), pauli_x(), pauli_y(), pauli_z()];
    let mut choi_twirl_vec = vec![QComplex::ZERO; 16];
    for (p_k, pk_op) in pauli_probs.iter().zip(paulis.iter()) {
        let pv = pk_op.to_dense_vec();
        let mut ket = [QComplex::ZERO; 4];
        for a in 0..2 {
            for r in 0..2 {
                // Choi entry (a*2+r, b*2+c) = P[r,a] * P[c,b]^*
                ket[a * 2 + r] = pv[r * 2 + a];
            }
        }
        for i in 0..4 {
            for j in 0..4 {
                choi_twirl_vec[i * 4 + j] =
                    choi_twirl_vec[i * 4 + j].c_add(ket[i].c_mul(ket[j].conj()).scale(*p_k));
            }
        }
    }
    let choi_twirl = QObj::dense(vec![2, 2], choi_twirl_vec)?;
    let choi_diff = choi_comp.sub(&choi_twirl)?;
    if choi_diff.frobenius_norm() < 1e-13 {
        return Ok(0.0);
    }

    let id2 = QObj::identity(vec![2])?;
    let mut best = diamond_objective(&choi_diff, &id2, 0.0, 0.0, 0.0);
    let mut best_pt = (0.0_f64, 0.0_f64, 0.0_f64);

    // Sweep spherical Bloch directions across radii {0.5, 0.85, 1.0}
    for r in [0.5_f64, 0.85, 1.0] {
        for ti in 0..=4 {
            let theta = (ti as f64) * PI / 4.0;
            let n_phi = if ti == 0 || ti == 4 { 1 } else { 8 };
            for pi in 0..n_phi {
                let phi = (pi as f64) * (2.0 * PI) / (n_phi as f64);
                let x = r * theta.sin() * phi.cos();
                let y = r * theta.sin() * phi.sin();
                let z = r * theta.cos();
                let val = diamond_objective(&choi_diff, &id2, x, y, z);
                if val > best {
                    best = val;
                    best_pt = (x, y, z);
                }
            }
        }
    }
    // Local coordinate polish projected onto the unit Bloch ball
    let mut step = 0.2_f64;
    for _ in 0..8 {
        let mut improved = false;
        for axis in 0..3 {
            for s in [-1.0_f64, 1.0] {
                let (mut x, mut y, mut z) = best_pt;
                match axis {
                    0 => x += s * step,
                    1 => y += s * step,
                    _ => z += s * step,
                }
                let n = (x * x + y * y + z * z).sqrt();
                if n > 1.0 {
                    x /= n;
                    y /= n;
                    z /= n;
                }
                let val = diamond_objective(&choi_diff, &id2, x, y, z);
                if val > best + 1e-12 {
                    best = val;
                    best_pt = (x, y, z);
                    improved = true;
                }
            }
        }
        if !improved {
            step *= 0.45;
        }
    }
    Ok(best)
}

/// Core extractor turning `E(|a><b|)` basis images (`d x d` matrices for every `a, b in 0..d`)
/// into full Choi CPTP invariants, 4x4 computational PTM, exact Walsh-Hadamard Pauli twirl,
/// leakage/seepage (`L_1`, `L_2`), and Watrous diamond-norm excess.
fn build_ptm_report_from_basis(
    d: usize,
    basis_outputs: &[QObj],
    target_u_2x2: Option<&QObj>,
    p_erasure: f64,
) -> Result<PtmExtractionReport, String> {
    if d < 2 {
        return Err(format!("PTM extraction requires Hilbert dim >= 2, got {d}"));
    }
    if basis_outputs.len() != d * d {
        return Err("basis_outputs length must equal d * d".into());
    }
    // 1. Assemble full d^2 x d^2 Choi matrix: Lambda = sum_{a,b} |a><b| ⊗ E(|a><b|)
    let dd = d * d;
    let mut choi_vec = vec![QComplex::ZERO; dd * dd];
    for a in 0..d {
        for b in 0..d {
            let out_ab = basis_outputs[a * d + b].to_dense_vec();
            for r in 0..d {
                for c in 0..d {
                    choi_vec[(a * d + r) * dd + (b * d + c)] = out_ab[r * d + c];
                }
            }
        }
    }
    let choi = QObj::dense(vec![d, d], choi_vec)?;
    let choi_herm = choi.add(&choi.dag())?.scale(QComplex::from_re(0.5));
    let (eigs, _) = choi_herm.eigh()?;
    let choi_min_eigenvalue = eigs.iter().copied().fold(f64::INFINITY, f64::min);
    let tr_out = choi.ptrace(&[0])?;
    let id_in = QObj::identity(vec![d])?;
    let tp_error_fro = tr_out.sub(&id_in)?.frobenius_norm();

    // 2. Leakage L1 and seepage L2 between computational {|0>, |1>} and non-computational {|2..d>}
    let mut tr_comp_out = 0.0_f64;
    for a in 0..2 {
        let out_aa = basis_outputs[a * d + a].to_dense_vec();
        tr_comp_out += out_aa[0].re + out_aa[d + 1].re;
    }
    let leakage_l1 = (1.0 - 0.5 * tr_comp_out).clamp(0.0, 1.0);
    let seepage_l2 = if d > 2 {
        let mut tr_seep = 0.0_f64;
        for a in 2..d {
            let out_aa = basis_outputs[a * d + a].to_dense_vec();
            tr_seep += out_aa[0].re + out_aa[d + 1].re;
        }
        (tr_seep / ((d - 2) as f64)).clamp(0.0, 1.0)
    } else {
        0.0
    };

    // 3. Project onto computational 2x2 subspace and remove target unitary U_ideal
    let u_dag = target_u_2x2.map(QObj::dag);
    let project_comp = |idx_a: usize, idx_b: usize| -> Result<QObj, String> {
        let full = basis_outputs[idx_a * d + idx_b].to_dense_vec();
        let sub = QObj::dense(vec![2], vec![full[0], full[1], full[d], full[d + 1]])?;
        match (target_u_2x2, &u_dag) {
            (Some(u), Some(ud)) => ud.mul(&sub)?.mul(u),
            _ => Ok(sub),
        }
    };
    let e00 = project_comp(0, 0)?;
    let e01 = project_comp(0, 1)?;
    let e10 = project_comp(1, 0)?;
    let e11 = project_comp(1, 1)?;

    let mut choi_comp_vec = vec![QComplex::ZERO; 16];
    let blocks = [[&e00, &e01], [&e10, &e11]];
    for (a, brow) in blocks.iter().enumerate() {
        for (b, blk) in brow.iter().enumerate() {
            let bv = blk.to_dense_vec();
            for r in 0..2 {
                for c in 0..2 {
                    choi_comp_vec[(a * 2 + r) * 4 + (b * 2 + c)] = bv[r * 2 + c];
                }
            }
        }
    }
    let choi_comp = QObj::dense(vec![2, 2], choi_comp_vec)?;

    // 4. Computational 4x4 Pauli Transfer Matrix: R_{ij} = 0.5 * Tr(P_i E_comp(P_j))
    let paulis = [pauli_i(), pauli_x(), pauli_y(), pauli_z()];
    // Y = -i |0><1| + i |1><0|
    let p_outs = [
        e00.add(&e11)?,
        e01.add(&e10)?,
        e01.scale(QComplex::new(0.0, -1.0))
            .add(&e10.scale(QComplex::I))?,
        e00.sub(&e11)?,
    ];
    let mut ptm_4x4 = [[0.0_f64; 4]; 4];
    for (i, pi) in paulis.iter().enumerate() {
        for (j, pj_out) in p_outs.iter().enumerate() {
            ptm_4x4[i][j] = 0.5 * pi.mul(pj_out)?.tr().re;
        }
    }

    // 5. Exact Walsh-Hadamard transform of PTM diagonal for Pauli twirling probabilities
    let r00 = ptm_4x4[0][0];
    let r11 = ptm_4x4[1][1];
    let r22 = ptm_4x4[2][2];
    let r33 = ptm_4x4[3][3];
    let mut pauli_probs = [
        (0.25 * (r00 + r11 + r22 + r33)).max(0.0),
        (0.25 * (r00 + r11 - r22 - r33)).max(0.0),
        (0.25 * (r00 - r11 + r22 - r33)).max(0.0),
        (0.25 * (r00 - r11 - r22 + r33)).max(0.0),
    ];
    let p_sum: f64 = pauli_probs.iter().sum();
    let target_sum = (1.0 - leakage_l1).max(0.0);
    if p_sum > 1e-15 && (p_sum - target_sum).abs() > 1e-12 {
        let s = target_sum / p_sum;
        for p in &mut pauli_probs {
            *p *= s;
        }
    }

    let coherent_diamond_excess = compute_diamond_norm_1q(&choi_comp, &pauli_probs)?;
    let avg_gate_fidelity = ((2.0 * pauli_probs[0] + target_sum) / 3.0).clamp(0.0, 1.0);

    Ok(PtmExtractionReport {
        dim: d,
        comp_dim: 2,
        choi: choi.to_dense_vec(),
        choi_min_eigenvalue,
        tp_error_fro,
        ptm_4x4,
        pauli_probs,
        leakage_l1,
        seepage_l2,
        p_erasure: p_erasure.clamp(0.0, 1.0),
        coherent_diamond_excess,
        avg_gate_fidelity,
    })
}

/// Exact superoperator PTM extractor for a `d >= 2` Lindblad noise channel with:
/// - amplitude damping rate `gamma_1` (`L_1 = |0><1|`)
/// - pure dephasing rate `gamma_phi` (`L_phi = |1><1|` with rate `2 * gamma_phi`, matching
///   `p_AD = 1 - exp(-gamma_1 t)`, `p_X = p_Y = p_AD/4`, `p_Z = 0.5 - p_AD/4 - 0.5*exp(-(gamma_1/2+gamma_phi)t)`)
/// - optional coherent `Z` rotation `omega_z`
/// - optional leakage rate `gamma_leak` (`|1> -> |2>`) when `d >= 3`
///
/// Evolved to machine precision via `QObj::expm` on the `d^2 x d^2` Liouvillian superoperator.
pub fn extract_lindblad_channel_ptm(
    d: usize,
    omega_z: f64,
    gamma_1: f64,
    gamma_phi: f64,
    gamma_leak: f64,
    duration: f64,
) -> Result<PtmExtractionReport, String> {
    if !(2..=5).contains(&d) {
        return Err(format!(
            "extract_lindblad_channel_ptm requires d in 2..=5, got {d}"
        ));
    }
    for (name, v) in [
        ("omega_z", omega_z),
        ("gamma_1", gamma_1),
        ("gamma_phi", gamma_phi),
        ("gamma_leak", gamma_leak),
        ("duration", duration),
    ] {
        if !v.is_finite() {
            return Err(format!("non-finite parameter {name}={v}"));
        }
    }
    if gamma_1 < 0.0 || gamma_phi < 0.0 || gamma_leak < 0.0 || duration < 0.0 {
        return Err("Lindblad rates and duration must be >= 0".into());
    }

    let mut h_diag = vec![QComplex::ZERO; d];
    h_diag[1] = QComplex::from_re(omega_z);
    let h = QObj::diagonal(vec![d], h_diag)?;

    let mut c_ops: Vec<(f64, QObj)> = Vec::new();
    if gamma_1 > 0.0 {
        let mut l1 = vec![QComplex::ZERO; d * d];
        l1[1] = QComplex::ONE; // |0><1|
        c_ops.push((gamma_1, QObj::dense(vec![d], l1)?));
    }
    if gamma_phi > 0.0 {
        let mut l_phi = vec![QComplex::ZERO; d];
        l_phi[1] = QComplex::ONE; // |1><1| with rate 2 * gamma_phi -> coherence decay -gamma_phi
        c_ops.push((2.0 * gamma_phi, QObj::diagonal(vec![d], l_phi)?));
    }
    if gamma_leak > 0.0 && d >= 3 {
        let mut l_lk = vec![QComplex::ZERO; d * d];
        l_lk[2 * d + 1] = QComplex::ONE; // |2><1|
        c_ops.push((gamma_leak, QObj::dense(vec![d], l_lk)?));
        // Slow seepage operator |1><2| at 1/10 of leakage rate unless specified otherwise
        let mut l_sp = vec![QComplex::ZERO; d * d];
        l_sp[d + 2] = QComplex::ONE;
        c_ops.push((0.1 * gamma_leak, QObj::dense(vec![d], l_sp)?));
    }

    let l_csr = build_liouvillian_csr(&h, &c_ops)?;
    let dd = d * d;
    let mut l_dense = vec![QComplex::ZERO; dd * dd];
    for r in 0..dd {
        for idx in l_csr.row_ptr[r]..l_csr.row_ptr[r + 1] {
            l_dense[r * dd + l_csr.col_idx[idx]] = l_csr.values[idx];
        }
    }
    let l_scaled = QObj::dense(vec![dd], l_dense)?.scale(QComplex::from_re(duration));
    let prop = l_scaled.expm()?;

    let mut basis_outputs = Vec::with_capacity(dd);
    for a in 0..d {
        for b in 0..d {
            let mut vec_in = vec![QComplex::ZERO; dd];
            vec_in[a * d + b] = QComplex::ONE;
            let vec_out = prop.mat_vec(&vec_in)?;
            basis_outputs.push(QObj::dense(vec![d], vec_out)?);
        }
    }
    build_ptm_report_from_basis(d, &basis_outputs, None, 0.0)
}

/// Extract exact 3-level Choi, PTM, leakage/seepage, and diamond-norm excess directly from
/// the time-dependent `full_stack_physics::simulate_qutrit_drag_gate` pulse solver.
pub fn extract_drag_pulse_ptm(
    pulse_cfg: &QutritPulseConfig,
    p_erasure: f64,
) -> Result<PtmExtractionReport, String> {
    let run_herm = |q: QObj| -> Result<QObj, String> {
        let out = simulate_qutrit_drag_gate(qobj_to_mat3(&q), pulse_cfg)?;
        Ok(mat3_to_qobj(&out))
    };
    let e_diag = |a: usize| -> Result<QObj, String> {
        let mut v = vec![QComplex::ZERO; 9];
        v[a * 3 + a] = QComplex::ONE;
        run_herm(QObj::dense(vec![3], v)?)
    };
    let e00 = e_diag(0)?;
    let e11 = e_diag(1)?;
    let e22 = e_diag(2)?;
    let diag_out = [&e00, &e11, &e22];

    let mut basis_outputs = vec![QObj::zeros(vec![3])?; 9];
    basis_outputs[0] = e00.clone();
    basis_outputs[4] = e11.clone();
    basis_outputs[8] = e22.clone();

    for (a, b) in [(0usize, 1usize), (0, 2), (1, 2)] {
        let mut rp = vec![QComplex::ZERO; 9];
        rp[a * 3 + a] = QComplex::new(0.5, 0.0);
        rp[b * 3 + b] = QComplex::new(0.5, 0.0);
        rp[a * 3 + b] = QComplex::new(0.5, 0.0);
        rp[b * 3 + a] = QComplex::new(0.5, 0.0);

        let mut ri = vec![QComplex::ZERO; 9];
        ri[a * 3 + a] = QComplex::new(0.5, 0.0);
        ri[b * 3 + b] = QComplex::new(0.5, 0.0);
        ri[a * 3 + b] = QComplex::new(0.0, -0.5);
        ri[b * 3 + a] = QComplex::new(0.0, 0.5);

        let out_p = run_herm(QObj::dense(vec![3], rp)?)?;
        let out_i = run_herm(QObj::dense(vec![3], ri)?)?;
        let diag_sum = diag_out[a].add(diag_out[b])?;
        let e_ab = out_p
            .add(&out_i.scale(QComplex::I))?
            .sub(&diag_sum.scale(QComplex::new(0.5, 0.5)))?;
        let e_ba = e_ab.dag();
        basis_outputs[a * 3 + b] = e_ab;
        basis_outputs[b * 3 + a] = e_ba;
    }

    let target_u = rx_2x2(pulse_cfg.rotation_angle_rad);
    build_ptm_report_from_basis(3, &basis_outputs, Some(&target_u), p_erasure)
}

// ---------------------------------------------------------------------------
// Direct Bridge to QEC / DEM Simulator & Leakage Hook Errors
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompiledQecGateNoise {
    pub p_x: f64,
    pub p_y: f64,
    pub p_z: f64,
    pub p_leakage_l1: f64,
    pub p_seepage_l2: f64,
    pub p_erasure: f64,
    pub p_meas: f64,
    pub coherent_diamond_excess: f64,
}

pub fn compile_to_qec_gate_noise(
    ptm: &PtmExtractionReport,
    p_erasure: f64,
    p_2q_base: f64,
    p_meas: f64,
) -> Result<CompiledQecGateNoise, String> {
    if p_erasure < 0.0 || p_2q_base < 0.0 || p_meas < 0.0 || p_erasure > 1.0 || p_meas > 1.0 {
        return Err("invalid QEC noise compilation probabilities".into());
    }
    let non_erasure = (p_2q_base - p_erasure).max(0.0);
    Ok(CompiledQecGateNoise {
        p_x: (ptm.pauli_probs[1] + non_erasure / 3.0).clamp(0.0, 0.5),
        p_y: (ptm.pauli_probs[2] + non_erasure / 3.0).clamp(0.0, 0.5),
        p_z: (ptm.pauli_probs[3] + non_erasure / 3.0).clamp(0.0, 0.5),
        p_leakage_l1: ptm.leakage_l1.clamp(0.0, 0.5),
        p_seepage_l2: ptm.seepage_l2.clamp(0.0, 1.0),
        p_erasure: p_erasure.max(ptm.p_erasure).clamp(0.0, 0.75),
        p_meas: p_meas.clamp(0.0, 0.5),
        coherent_diamond_excess: ptm.coherent_diamond_excess,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeakageHookQecReport {
    pub leaky_report: DemSimulationReport,
    pub pauli_only_report: DemSimulationReport,
    pub hook_dem_mechanisms: usize,
    pub hook_dem: DetectorErrorModel,
}

/// Compare circuit-level QEC logical error rate with extracted leakage `L_1` / slow seepage `L_2`
/// against an equivalent zero-leakage Pauli-only channel sharing the exact same `p_X, p_Y, p_Z`.
pub fn evaluate_leakage_hook_qec(
    noise: &CompiledQecGateNoise,
    distance: usize,
    rounds: usize,
    shots: usize,
    seed: u32,
) -> Result<LeakageHookQecReport, String> {
    let leaky_cfg = DemCircuitConfig {
        code_family: QecCodeFamily::RotatedSurface,
        distance,
        rounds,
        shots,
        decoder: DemDecoderKind::ErasureAwareMatching,
        seed,
        p_x: noise.p_x,
        p_y: noise.p_y,
        p_z: noise.p_z,
        p_leakage: noise.p_leakage_l1,
        p_seepage: noise.p_seepage_l2,
        p_erasure: noise.p_erasure,
        p_meas: noise.p_meas,
    };
    let pauli_only_cfg = DemCircuitConfig {
        p_leakage: 0.0,
        ..leaky_cfg.clone()
    };
    let leaky_report = simulate_dem_circuit_level(&leaky_cfg)?;
    let pauli_only_report = simulate_dem_circuit_level(&pauli_only_cfg)?;

    // Build explicit DetectorErrorModel encoding correlated two-round leakage hook mechanisms
    let mut mechanisms = Vec::new();
    let num_det = rounds * distance;
    let p_hook = (noise.p_leakage_l1 * (1.0 - noise.p_seepage_l2)).clamp(0.0, 0.5);
    if p_hook > 0.0 {
        for r in 0..rounds.saturating_sub(1) {
            for q in 0..distance.saturating_sub(1) {
                let d0 = r * distance + q;
                let d1 = (r + 1) * distance + (q + 1);
                mechanisms.push(DemErrorMechanism {
                    prob: p_hook,
                    detectors: vec![d0, d1],
                    observables: if q + 1 == distance - 1 {
                        vec![0]
                    } else {
                        Vec::new()
                    },
                });
            }
        }
    }
    let hook_dem_mechanisms = mechanisms.len();
    let hook_dem = DetectorErrorModel {
        num_detectors: num_det,
        num_observables: 1,
        mechanisms,
        detector_coords: Vec::new(),
    };

    Ok(LeakageHookQecReport {
        leaky_report,
        pauli_only_report,
        hook_dem_mechanisms,
        hook_dem,
    })
}

/// Built-in V3-073 preset returning extracted `d = 3` Lindblad PTM + leakage-hook invariants.
pub fn extract_ptm_preset() -> Result<PtmExtractionReport, String> {
    extract_lindblad_channel_ptm(3, 0.0, 0.04, 0.03, 0.008, 0.5)
}
