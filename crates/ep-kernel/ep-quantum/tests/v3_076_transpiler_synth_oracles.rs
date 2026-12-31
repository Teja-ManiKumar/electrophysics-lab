//! TODO V3-076 Acceptance Oracles — Hardware-Aware Layout, Noise-Aware Multi-Trial SABRE,
//! 4-Basis KAK/Euler Synthesis, Peephole Optimization, Clifford Tableau, Ross–Selinger,
//! and Solovay–Kitaev Synthesis.

use ep_quantum::dag_transpiler::{
    mat2_mul, mat4_cx_01, mat4_cz, mat4_iswap, mat4_kron, mat4_mul, mat4_swap, naive_trivial_route,
    sabre_multitrial_noise_aware, vf2_plus_plus_layout, Cpx, DagCircuit, DagGateOp, HardwareTarget,
};
use ep_quantum::trajectory_sim::SplitMix64;
use ep_quantum::unitary_synth::{
    eval_2q_synth_gates, eval_euler_1q_gates, eval_su2_word, frobenius_distance_up_to_phase_2x2,
    frobenius_distance_up_to_phase_4x4, kak_decompose_basis, pass_commute_and_cancel,
    pass_consolidate_2q_blocks, ross_selinger_rz, solovay_kitaev_su2, synthesize_clifford_tableau,
    CliffordTableau, DiscreteGate, EulerBasis, NativeTwoQubitBasis,
};
use std::f64::consts::PI;

fn cx_equiv_count(dag: &DagCircuit) -> usize {
    dag.nodes
        .iter()
        .map(|n| match n.op {
            DagGateOp::Swap => 3,
            DagGateOp::Cx | DagGateOp::Cz | DagGateOp::Unitary2Q { .. } => 1,
            _ => 0,
        })
        .sum()
}

fn assert_all_2q_legal(dag: &DagCircuit, target: &HardwareTarget, label: &str) {
    for nd in &dag.nodes {
        if nd.op.is_2q() && nd.qubits.len() == 2 {
            assert!(
                target.is_adjacent(nd.qubits[0], nd.qubits[1]),
                "{label}: illegal non-adjacent 2Q gate {:?} on ({}, {})",
                nd.op,
                nd.qubits[0],
                nd.qubits[1]
            );
        }
    }
}

fn build_random_circuit(n: usize, layers: usize, seed: u64) -> DagCircuit {
    let mut rng = SplitMix64::new(seed);
    let mut dag = DagCircuit::new(n);
    for _ in 0..layers {
        for q in 0..n {
            let a = (rng.next_f64() - 0.5) * 2.0 * PI;
            let b = (rng.next_f64() - 0.5) * 2.0 * PI;
            dag.add_op(DagGateOp::Rz { theta: a }, vec![q]).unwrap();
            dag.add_op(DagGateOp::Ry { theta: b }, vec![q]).unwrap();
        }
        for _ in 0..(n / 2) {
            let a = (rng.next_u64() as usize) % n;
            let mut b = (rng.next_u64() as usize) % n;
            if b == a {
                b = (a + 1) % n;
            }
            if (rng.next_u64() & 1) == 0 {
                dag.add_op(DagGateOp::Cx, vec![a, b]).unwrap();
            } else {
                dag.add_op(DagGateOp::Cz, vec![a, b]).unwrap();
            }
        }
    }
    dag
}

fn build_qft_dag(n: usize) -> DagCircuit {
    let mut dag = DagCircuit::new(n);
    for j in 0..n {
        dag.add_op(DagGateOp::H, vec![j]).unwrap();
        for k in (j + 1)..n {
            let angle = PI / ((1u64 << ((k - j).min(30))) as f64);
            // Controlled phase cp(angle) = Rz(a/2) CX Rz(-a/2) CX Rz(a/2)
            dag.add_op(DagGateOp::Rz { theta: 0.5 * angle }, vec![j])
                .unwrap();
            dag.add_op(DagGateOp::Cx, vec![k, j]).unwrap();
            dag.add_op(
                DagGateOp::Rz {
                    theta: -0.5 * angle,
                },
                vec![j],
            )
            .unwrap();
            dag.add_op(DagGateOp::Cx, vec![k, j]).unwrap();
            dag.add_op(DagGateOp::Rz { theta: 0.5 * angle }, vec![k])
                .unwrap();
        }
    }
    dag
}

fn verify_dag_equiv_with_perm(
    dag_in: &DagCircuit,
    dag_out: &DagCircuit,
    initial_layout: &[usize],
    final_layout: &[usize],
    label: &str,
) -> f64 {
    let n = dag_in.num_qubits;
    let dim = 1usize << n;
    let apply_dag = |dag: &DagCircuit, init: &[Cpx]| -> Vec<Cpx> {
        let mut st = init.to_vec();
        for id in dag.topological_order() {
            let nd = &dag.nodes[id];
            if let Some(m2) = nd.op.to_mat2() {
                let q = nd.qubits[0];
                let bit = 1usize << q;
                for base in (0..dim).step_by(bit << 1) {
                    for off in 0..bit {
                        let i0 = base + off;
                        let i1 = i0 | bit;
                        let a0 = st[i0];
                        let a1 = st[i1];
                        st[i0] = m2[0][0] * a0 + m2[0][1] * a1;
                        st[i1] = m2[1][0] * a0 + m2[1][1] * a1;
                    }
                }
            } else if let Some(m4) = nd.op.to_mat4() {
                let b0 = 1usize << nd.qubits[0];
                let b1 = 1usize << nd.qubits[1];
                for idx in 0..dim {
                    if (idx & b0) != 0 || (idx & b1) != 0 {
                        continue;
                    }
                    let idxs = [idx, idx | b1, idx | b0, idx | b0 | b1];
                    let v = [st[idxs[0]], st[idxs[1]], st[idxs[2]], st[idxs[3]]];
                    for r in 0..4 {
                        let mut acc = Cpx::ZERO;
                        for c in 0..4 {
                            acc = acc + m4[r][c] * v[c];
                        }
                        st[idxs[r]] = acc;
                    }
                }
            }
        }
        st
    };

    let perm_vec = |layout: &[usize], v: &[Cpx]| -> Vec<Cpx> {
        let mut out = vec![Cpx::ZERO; dim];
        for (l_idx, &amp) in v.iter().enumerate() {
            let mut p_idx = 0usize;
            for (lq, &pq) in layout.iter().enumerate().take(n) {
                if ((l_idx >> lq) & 1) != 0 {
                    p_idx |= 1usize << pq;
                }
            }
            out[p_idx] = amp;
        }
        out
    };

    let mut max_err = 0.0_f64;
    if n <= 4 {
        // Full 2^n x 2^n unitary matrix equivalence check ||U_out P_init - e^{i phi} P_final U_in||_F
        let mut tr = Cpx::ZERO;
        let mut cols_in = Vec::with_capacity(dim);
        let mut cols_out = Vec::with_capacity(dim);
        for basis in 0..dim {
            let mut e = vec![Cpx::ZERO; dim];
            e[basis] = Cpx::ONE;
            let u_in = perm_vec(final_layout, &apply_dag(dag_in, &e));
            let u_out = apply_dag(dag_out, &perm_vec(initial_layout, &e));
            for i in 0..dim {
                tr = tr + u_in[i].conj() * u_out[i];
            }
            cols_in.push(u_in);
            cols_out.push(u_out);
        }
        let ph = if tr.norm() > 1e-12 {
            tr.scale(1.0 / tr.norm())
        } else {
            Cpx::ONE
        };
        let mut sq = 0.0_f64;
        for c in 0..dim {
            for r in 0..dim {
                let d = cols_out[c][r] - ph * cols_in[c][r];
                sq += d.norm_sq();
            }
        }
        max_err = sq.sqrt();
    } else {
        // Deterministic multi-state norm-preserving equivalence check across 6 probe states
        let mut rng = SplitMix64::new(0xC0FFEE_u64 + n as u64);
        let mut ref_phase: Option<Cpx> = None;
        for probe in 0..6 {
            let mut psi0 = vec![Cpx::ZERO; dim];
            if probe == 0 {
                psi0[0] = Cpx::ONE;
            } else {
                let mut n2 = 0.0;
                for v in &mut psi0 {
                    let c = Cpx::new(rng.next_f64() - 0.5, rng.next_f64() - 0.5);
                    n2 += c.norm_sq();
                    *v = c;
                }
                let inv = 1.0 / n2.sqrt();
                for v in &mut psi0 {
                    *v = v.scale(inv);
                }
            }
            let out_in = perm_vec(final_layout, &apply_dag(dag_in, &psi0));
            let out_out = apply_dag(dag_out, &perm_vec(initial_layout, &psi0));
            let ph = *ref_phase.get_or_insert_with(|| {
                let mut ip = Cpx::ZERO;
                for i in 0..dim {
                    ip = ip + out_in[i].conj() * out_out[i];
                }
                if ip.norm() > 1e-12 {
                    ip.scale(1.0 / ip.norm())
                } else {
                    Cpx::ONE
                }
            });
            let mut sq = 0.0;
            for i in 0..dim {
                let d = out_out[i] - ph * out_in[i];
                sq += d.norm_sq();
            }
            max_err = max_err.max(sq.sqrt());
        }
    }
    assert!(
        max_err < 1e-11,
        "{label}: unitary/state equivalence error {max_err:.3e} >= 1e-11"
    );
    max_err
}

#[test]
fn oracle1_20q_random_and_qft_on_heavy_hex_and_grid_25pct_reduction() {
    let hh20 = HardwareTarget::heavy_hex(20);
    assert_eq!(hh20.num_qubits, 20);
    assert!(hh20.is_connected(), "heavy_hex(20) must be connected");
    let max_deg = hh20.adjacency().iter().map(|a| a.len()).max().unwrap_or(0);
    assert!(
        max_deg <= 3,
        "heavy-hex max degree must be <= 3, got {max_deg}"
    );

    let g20 = HardwareTarget::grid_2d(4, 5);
    assert_eq!(g20.num_qubits, 20);
    assert!(g20.is_connected());

    let a2a = HardwareTarget::all_to_all(20);
    assert_eq!(a2a.edges.len(), 190);
    let na = HardwareTarget::neutral_atom_zoned(20, 5);
    assert!(na.is_connected());

    // VF2++ picks maximum log-fidelity embedding
    let mut star = DagCircuit::new(4);
    star.add_op(DagGateOp::Cx, vec![0, 1]).unwrap();
    star.add_op(DagGateOp::Cx, vec![0, 2]).unwrap();
    star.add_op(DagGateOp::Cx, vec![0, 3]).unwrap();
    let (vf2_map, vf2_log_f) =
        vf2_plus_plus_layout(&star, &hh20).expect("VF2++ star embeds on heavy-hex");
    assert!(vf2_log_f < 0.0 && vf2_log_f.is_finite());
    assert_eq!(vf2_map.len(), 4);

    let cases = [
        (
            "20Q random on Heavy-Hex",
            build_random_circuit(20, 6, 7601),
            &hh20,
        ),
        (
            "20Q random on 2D Grid",
            build_random_circuit(20, 6, 7602),
            &g20,
        ),
        ("20Q QFT on Heavy-Hex", build_qft_dag(20), &hh20),
        ("20Q QFT on 2D Grid", build_qft_dag(20), &g20),
    ];

    for (label, dag, target) in cases {
        let naive = naive_trivial_route(&dag, target).expect("naive route");
        assert_all_2q_legal(&naive.routed_dag, target, &format!("{label} (naive)"));
        let naive_2q = cx_equiv_count(&naive.routed_dag);

        let opt = sabre_multitrial_noise_aware(&dag, target, 12, 2026).expect("SABRE route");
        let after_comm = pass_commute_and_cancel(&opt.routed_dag).expect("commute/cancel");
        let final_dag = pass_consolidate_2q_blocks(&after_comm).expect("2Q peephole");
        assert_all_2q_legal(&final_dag, target, label);
        let opt_2q = cx_equiv_count(&final_dag);

        let reduction = 100.0 * ((naive_2q as f64) - (opt_2q as f64)) / (naive_2q as f64);
        println!(
            "V3-076 Oracle 1 — {label}: naive_2q={naive_2q}, opt_2q={opt_2q}, reduction={reduction:.1}%"
        );
        assert!(
            reduction >= 25.0,
            "{label}: expected >= 25% 2Q gate reduction vs naive, got {reduction:.1}% (naive={naive_2q}, opt={opt_2q})"
        );
    }
}

#[test]
fn oracle2_exact_unitary_equiv_n4_6_8_10_and_all_kak_euler_bases() {
    // 1. Full layout + SABRE + peephole + KAK equivalence for n = 4, 6, 8, 10
    for (n, target) in [
        (4usize, HardwareTarget::grid_2d(2, 2)),
        (6, HardwareTarget::grid_2d(2, 3)),
        (8, HardwareTarget::grid_2d(2, 4)),
        (10, HardwareTarget::heavy_hex(10)),
    ] {
        let dag = build_random_circuit(n, 3, 7610 + n as u64);
        let routed = sabre_multitrial_noise_aware(&dag, &target, 6, 99).unwrap();
        let opt = pass_consolidate_2q_blocks(&pass_commute_and_cancel(&routed.routed_dag).unwrap())
            .unwrap();
        assert_all_2q_legal(&opt, &target, &format!("n={n}"));
        let err = verify_dag_equiv_with_perm(
            &dag,
            &opt,
            &routed.initial_layout,
            &routed.final_layout,
            &format!("n={n}"),
        );
        println!("V3-076 Oracle 2 — n={n} routed+opt error: {err:.3e}");
    }

    // 2. All 4 1Q Euler bases < 1e-12
    let mut rng = SplitMix64::new(7622);
    let mut max_euler = 0.0_f64;
    for _ in 0..20 {
        let r1 = DagGateOp::Rz {
            theta: (rng.next_f64() - 0.5) * 4.0 * PI,
        }
        .to_mat2()
        .unwrap();
        let r2 = DagGateOp::Ry {
            theta: (rng.next_f64() - 0.5) * 2.0 * PI,
        }
        .to_mat2()
        .unwrap();
        let r3 = DagGateOp::Rx {
            theta: (rng.next_f64() - 0.5) * 4.0 * PI,
        }
        .to_mat2()
        .unwrap();
        let u = mat2_mul(&r1, &mat2_mul(&r2, &r3));
        for basis in [
            EulerBasis::Zyz,
            EulerBasis::Zxz,
            EulerBasis::Xyx,
            EulerBasis::RzSxRz,
        ] {
            let dec = ep_quantum::unitary_synth::decompose_1q_basis(&u, basis);
            let rec = eval_euler_1q_gates(&dec.gates, dec.global_phase);
            let err = frobenius_distance_up_to_phase_2x2(&u, &rec);
            max_euler = max_euler.max(err);
            assert!(err < 1e-12, "1Q Euler {basis:?} err={err:.3e}");
        }
    }
    println!("V3-076 Oracle 2 — max 1Q Euler Frobenius error (4 bases): {max_euler:.3e}");

    // 3. All 4 native 2Q KAK bases: exact 0/1/2/3 optimality & < 1e-11
    let prod = mat4_kron(
        &DagGateOp::Rx { theta: 0.7 }.to_mat2().unwrap(),
        &DagGateOp::Ry { theta: -1.1 }.to_mat2().unwrap(),
    );
    let gen_u = mat4_mul(
        &mat4_kron(
            &DagGateOp::Rx { theta: 0.43 }.to_mat2().unwrap(),
            &DagGateOp::Rz { theta: -0.92 }.to_mat2().unwrap(),
        ),
        &mat4_mul(
            &mat4_iswap(),
            &mat4_mul(
                &mat4_kron(
                    &DagGateOp::Ry { theta: 0.61 }.to_mat2().unwrap(),
                    &DagGateOp::H.to_mat2().unwrap(),
                ),
                &mat4_mul(&mat4_cx_01(), &mat4_mul(&mat4_cz(), &mat4_swap())),
            ),
        ),
    );
    let sqrt_iswap = [
        [Cpx::ONE, Cpx::ZERO, Cpx::ZERO, Cpx::ZERO],
        [
            Cpx::ZERO,
            Cpx::new(std::f64::consts::FRAC_1_SQRT_2, 0.0),
            Cpx::new(0.0, std::f64::consts::FRAC_1_SQRT_2),
            Cpx::ZERO,
        ],
        [
            Cpx::ZERO,
            Cpx::new(0.0, std::f64::consts::FRAC_1_SQRT_2),
            Cpx::new(std::f64::consts::FRAC_1_SQRT_2, 0.0),
            Cpx::ZERO,
        ],
        [Cpx::ZERO, Cpx::ZERO, Cpx::ZERO, Cpx::ONE],
    ];

    for basis in [
        NativeTwoQubitBasis::Cnot,
        NativeTwoQubitBasis::Cz,
        NativeTwoQubitBasis::Iswap,
        NativeTwoQubitBasis::SqrtIswap,
    ] {
        // 0-gate optimality
        let k0 = kak_decompose_basis(&prod, 0, 1, basis).unwrap();
        assert_eq!(k0.entangling_count, 0, "{basis:?} product must be 0 gates");
        assert!(k0.frobenius_error < 1e-11);

        // 1-gate optimality on native gate
        let native1 = match basis {
            NativeTwoQubitBasis::Cnot => mat4_cx_01(),
            NativeTwoQubitBasis::Cz => mat4_cz(),
            NativeTwoQubitBasis::Iswap => mat4_iswap(),
            NativeTwoQubitBasis::SqrtIswap => sqrt_iswap,
        };
        let k1 = kak_decompose_basis(&native1, 0, 1, basis).unwrap();
        assert_eq!(
            k1.entangling_count, 1,
            "{basis:?} native gate must be 1 gate"
        );
        assert!(k1.frobenius_error < 1e-11);

        // 2-gate optimality on known 2-gate target
        let target2 = match basis {
            NativeTwoQubitBasis::Cnot | NativeTwoQubitBasis::Cz => mat4_iswap(),
            NativeTwoQubitBasis::Iswap | NativeTwoQubitBasis::SqrtIswap => mat4_cx_01(),
        };
        let k2 = kak_decompose_basis(&target2, 0, 1, basis).unwrap();
        assert_eq!(
            k2.entangling_count, 2,
            "{basis:?} 2-gate target got {}",
            k2.entangling_count
        );
        let rec2 = eval_2q_synth_gates(&k2.gates);
        let e2 = frobenius_distance_up_to_phase_4x4(&target2, &rec2);
        assert!(e2 < 1e-11, "{basis:?} 2-gate err={e2:.3e}");

        // 3-gate SWAP & arbitrary SU(4) <= 3 gates
        let k_sw = kak_decompose_basis(&mat4_swap(), 0, 1, basis).unwrap();
        assert!(
            k_sw.entangling_count <= 3,
            "{basis:?} SWAP used {} gates",
            k_sw.entangling_count
        );
        let e_sw =
            frobenius_distance_up_to_phase_4x4(&mat4_swap(), &eval_2q_synth_gates(&k_sw.gates));
        assert!(e_sw < 1e-11, "{basis:?} SWAP err={e_sw:.3e}");

        let kg = kak_decompose_basis(&gen_u, 0, 1, basis).unwrap();
        assert!(
            kg.entangling_count <= 3,
            "{basis:?} generic SU(4) used {} gates",
            kg.entangling_count
        );
        let eg = frobenius_distance_up_to_phase_4x4(&gen_u, &eval_2q_synth_gates(&kg.gates));
        assert!(eg < 1e-11, "{basis:?} generic SU(4) err={eg:.3e}");
        println!(
            "V3-076 Oracle 2 — KAK {basis:?}: 0/1/2/SWAP={}/gen={}, max_err={:.3e}",
            k_sw.entangling_count,
            kg.entangling_count,
            e2.max(e_sw).max(eg)
        );
    }
}

#[test]
fn oracle3_clifford_tableau_ross_selinger_and_solovay_kitaev() {
    // 1. n=4 random Clifford tableau exact synthesis < 1e-11
    let mut rng = SplitMix64::new(7630);
    let mut tab = CliffordTableau::identity(4);
    for _ in 0..24 {
        let pick = (rng.next_u64() % 5) as usize;
        let q0 = (rng.next_u64() % 4) as usize;
        let mut q1 = (rng.next_u64() % 4) as usize;
        if q1 == q0 {
            q1 = (q0 + 1) % 4;
        }
        match pick {
            0 => tab.apply_h(q0),
            1 => tab.apply_s(q0),
            2 => tab.apply_x(q0),
            3 => tab.apply_z(q0),
            _ => tab.apply_cx(q0, q1),
        }
    }
    let synth_ops = synthesize_clifford_tableau(&tab).expect("clifford synth");
    let mut check = CliffordTableau::identity(4);
    for op in &synth_ops {
        check.apply_discrete_op(*op);
    }
    assert_eq!(
        tab, check,
        "synthesized Clifford must reproduce exact tableau"
    );
    let err_cliff = tab.unitary_distance_from_ops(&synth_ops);
    println!(
        "V3-076 Oracle 3 — 4Q Clifford tableau synth ({} gates), err={err_cliff:.3e}",
        synth_ops.len()
    );
    assert!(err_cliff < 1e-11);

    // 2. Ross-Selinger exact Z[1/sqrt(2), i] gridsynth
    for &eps in &[1e-3_f64, 1e-4_f64] {
        for &theta in &[0.123_f64, 0.73, 1.234, PI / 7.0] {
            let res = ross_selinger_rz(theta, eps).expect("ross-selinger");
            assert!(
                res.frobenius_error <= eps,
                "RS theta={theta} eps={eps}: err={:.3e} > eps",
                res.frobenius_error
            );
            assert!(
                res.t_count < 120,
                "RS theta={theta} eps={eps}: T-count {} >= 120",
                res.t_count
            );
            for g in &res.gates {
                assert!(
                    matches!(
                        g,
                        DiscreteGate::H
                            | DiscreteGate::S
                            | DiscreteGate::T
                            | DiscreteGate::X
                            | DiscreteGate::Z
                    ),
                    "RS must emit only {{H, S, T, X, Z}}, got {g:?}"
                );
            }
            let mat = eval_su2_word(&res.gates);
            let target = DagGateOp::Rz { theta }.to_mat2().unwrap();
            let err_verify = frobenius_distance_up_to_phase_2x2(&target, &mat);
            assert!(
                err_verify <= eps,
                "RS independent verify err={err_verify:.3e} > {eps}"
            );
            println!(
                "V3-076 Oracle 3 — Ross-Selinger theta={theta:.4} eps={eps:.0e}: T={}, err={err_verify:.3e}",
                res.t_count
            );
        }
    }

    // 3. Solovay-Kitaev recursive group-commutator synthesis
    let u_target = DagGateOp::Ry { theta: 0.77 }.to_mat2().unwrap();
    let sk_eps = 1e-2_f64;
    let sk = solovay_kitaev_su2(&u_target, sk_eps, 3).expect("solovay-kitaev");
    for g in &sk.gates {
        assert!(
            matches!(
                g,
                DiscreteGate::H | DiscreteGate::T | DiscreteGate::Tdg | DiscreteGate::S
            ),
            "SK must emit only {{H, T, Tdg, S}}, got {g:?}"
        );
    }
    let sk_err = frobenius_distance_up_to_phase_2x2(&u_target, &eval_su2_word(&sk.gates));
    println!(
        "V3-076 Oracle 3 — Solovay-Kitaev Ry(0.77) eps={sk_eps:.0e}: len={}, err={sk_err:.3e}",
        sk.gates.len()
    );
    assert!(sk_err <= sk_eps, "SK err={sk_err:.3e} > {sk_eps}");
}

#[test]
fn oracle4_fail_closed_controls() {
    // Disconnected coupling map for connected circuit must fail closed
    let mut disc = HardwareTarget::linear_chain(4);
    disc.edges
        .retain(|&(u, v)| !((u == 1 && v == 2) || (u == 2 && v == 1)));
    let mut dag = DagCircuit::new(4);
    dag.add_op(DagGateOp::Cx, vec![0, 3]).unwrap();
    assert!(sabre_multitrial_noise_aware(&dag, &disc, 4, 1).is_err());
    assert!(naive_trivial_route(&dag, &disc).is_err());

    // Invalid epsilon <= 0
    assert!(ross_selinger_rz(0.5, 0.0).is_err());
    assert!(ross_selinger_rz(0.5, -1e-3).is_err());
    assert!(solovay_kitaev_su2(&DagGateOp::H.to_mat2().unwrap(), 0.0, 2).is_err());

    // Non-unitary input matrix
    let bad2 = [[Cpx::new(2.0, 0.0), Cpx::ZERO], [Cpx::ZERO, Cpx::ONE]];
    assert!(solovay_kitaev_su2(&bad2, 1e-2, 2).is_err());
    let mut bad4 = mat4_cz();
    bad4[0][0] = Cpx::new(3.0, 0.0);
    assert!(kak_decompose_basis(&bad4, 0, 1, NativeTwoQubitBasis::Iswap).is_err());
}
