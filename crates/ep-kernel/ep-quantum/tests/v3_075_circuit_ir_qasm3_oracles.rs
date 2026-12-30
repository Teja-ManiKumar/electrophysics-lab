//! TODO V3-075 Acceptance Oracles — Sovereign Quantum Circuit IR, Symbolic Parameters,
//! Dynamic Control Flow, and Lossless OpenQASM 2.0 / 3.0 / OpenPulse Round-Trip.

use ep_quantum::circuit_ir::{
    eval_expectation_ir, parse_qasm_ir, print_qasm_ir, validate_circuit_ir, IrDiagnostic,
    PauliAxis, PauliObservable, QasmVersion, QuantumCircuitIr, QuantumRegKind, SymExpr,
};
use ep_quantum::openpulse::{build_verified_transmon_calibration_schedule, export_openpulse_qasm3};
use ep_quantum::qasm::{parse_qasm, QhalProgram};
use std::collections::BTreeMap;
use std::time::Instant;

fn assert_lossless_roundtrip(src: &str, label: &str) -> QuantumCircuitIr {
    let ir1 = parse_qasm_ir(src).unwrap_or_else(|e| panic!("{label} initial parse failed: {e}"));
    let printed1 = print_qasm_ir(&ir1).unwrap_or_else(|e| panic!("{label} print failed: {e}"));
    let ir2 = parse_qasm_ir(&printed1)
        .unwrap_or_else(|e| panic!("{label} re-parse failed: {e}\n--- printed ---\n{printed1}"));
    assert_eq!(
        ir1, ir2,
        "{label} AST mismatch across Parse -> IR -> Print -> Re-parse\n--- printed ---\n{printed1}"
    );
    let printed2 =
        print_qasm_ir(&ir2).unwrap_or_else(|e| panic!("{label} second print failed: {e}"));
    assert_eq!(
        printed1, printed2,
        "{label} canonical printer must be idempotent"
    );
    ir1
}

#[test]
fn oracle1_teleportation_v3_and_v2_roundtrip() {
    let qasm3 = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit[3] q;
bit[3] c;
h q[1];
cx q[1], q[2];
cx q[0], q[1];
h q[0];
c[0] = measure q[0];
c[1] = measure q[1];
if (c[1] == 1) {
    x q[2];
} else {
    id q[2];
}
if (c[0] == 1) {
    z q[2];
}
c[2] = measure q[2];
"#;
    let ir3 = assert_lossless_roundtrip(qasm3, "teleportation_v3");
    assert_eq!(ir3.version, QasmVersion::V3);
    let dag = ir3.to_block_dag();
    assert!(
        dag.nodes.len() >= 3,
        "block DAG must separate basic blocks and if regions"
    );

    let qasm2 = r#"
OPENQASM 2.0;
include "qelib1.inc";
qreg q[3];
creg c[3];
h q[1];
cx q[1], q[2];
cx q[0], q[1];
h q[0];
measure q[0] -> c[0];
measure q[1] -> c[1];
if (c == 1) x q[2];
if (c == 2) z q[2];
measure q[2] -> c[2];
"#;
    let ir2 = assert_lossless_roundtrip(qasm2, "teleportation_v2");
    assert_eq!(ir2.version, QasmVersion::V2);
}

#[test]
fn oracle1_rus_while_reset_switch_and_for_roundtrip() {
    let rus = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
bit[2] c;
int[32] mode = 0;
while (c[0] == 0) {
    reset q[0];
    h q[0];
    cx q[0], q[1];
    t q[0];
    c[0] = measure q[0];
}
switch (mode) {
    case 0: {
        x q[1];
    }
    case 1, 2: {
        z q[1];
    }
    default: {
        h q[1];
    }
}
for int[32] i in [0:3] {
    rz(pi / 8) q[1];
}
"#;
    let ir = assert_lossless_roundtrip(rus, "rus_control_flow");
    assert_eq!(ir.version, QasmVersion::V3);
    assert!(ir.to_block_dag().nodes.len() >= 3);
}

#[test]
fn oracle1_qaoa_vqe_symbolic_custom_gate_openpulse_and_qudit_roundtrip() {
    let src = r#"
OPENQASM 3.0;
include "stdgates.inc";
defcalgrammar "openpulse";
input float[64] theta;
input float[64] phi;
qubit[3] q;
qudit[3, 2] qd;
bit[3] c;
gate my_ent(a, b) q0, q1 {
    rx(a + 2 * b) q0;
    cx q0, q1;
    rz(b / 2) q1;
}
cal {
    extern port d0;
    frame d0_frame = newframe(d0, 5.0e9, 0.0);
    waveform wf_x = drag(25.0ns, 0.42, 5.0ns, -0.28);
}
defcal my_x(theta) q0 {
    play(d0_frame, wf_x);
}
my_ent(theta, phi) q[0], q[1];
ry(theta + 2 * phi) q[2];
rz(pi / 8) q[0];
cx q[1], q[2];
c[0] = measure q[0];
"#;
    let ir = assert_lossless_roundtrip(src, "qaoa_vqe_openpulse");
    assert_eq!(ir.quantum_regs.len(), 2);
    assert_eq!(ir.quantum_regs[1].kind, QuantumRegKind::Qudit { dim: 3 });
    assert_eq!(ir.gate_defs.len(), 1);
    assert_eq!(ir.defcal_blocks.len(), 1);
    assert_eq!(ir.cal_blocks.len(), 1);

    // Also confirm OpenPulse exporter output parses and round-trips losslessly
    let (_, sched) = build_verified_transmon_calibration_schedule().unwrap();
    let exported = export_openpulse_qasm3(&sched);
    let _ = assert_lossless_roundtrip(&exported.qasm3, "openpulse_export");
    let sched_ir = sched.to_circuit_ir();
    validate_circuit_ir(&sched_ir).unwrap();
    let _ = assert_lossless_roundtrip(&print_qasm_ir(&sched_ir).unwrap(), "openpulse_sched_ir");
}

#[test]
fn oracle1_qft_50_qubits_lossless_under_50ms() {
    let n = 50usize;
    let mut src = String::with_capacity(48_000);
    src.push_str("OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit[50] q;\nbit[50] c;\n");
    for j in 0..n {
        src.push_str(&format!("h q[{j}];\n"));
        for k in (j + 1)..n {
            let denom = 1u64 << ((k - j + 1).min(53));
            src.push_str(&format!("cp(pi / {denom}) q[{k}], q[{j}];\n"));
        }
    }
    for j in 0..(n / 2) {
        let partner = n - 1 - j;
        src.push_str(&format!("swap q[{j}], q[{partner}];\n"));
    }

    let t0 = Instant::now();
    let ir1 = parse_qasm_ir(&src).expect("50Q QFT parse");
    let printed = print_qasm_ir(&ir1).expect("50Q QFT print");
    let ir2 = parse_qasm_ir(&printed).expect("50Q QFT re-parse");
    let elapsed = t0.elapsed();

    assert_eq!(ir1, ir2, "50Q QFT AST round-trip must be exact");
    println!(
        "V3-075 Oracle 1 — 50Q QFT ({} stmts): round-trip in {:.2} ms",
        ir1.body.len(),
        elapsed.as_secs_f64() * 1e3
    );
    assert!(
        elapsed.as_secs_f64() * 1e3 < 50.0,
        "50Q QFT round-trip took {:.2} ms (budget < 50 ms)",
        elapsed.as_secs_f64() * 1e3
    );
}

#[test]
fn oracle2_symbolic_binding_parameter_shift_and_adjoint_match_fd() {
    let vqe = r#"
OPENQASM 3.0;
include "stdgates.inc";
input float[64] theta;
input float[64] phi;
input float[64] gamma;
qubit[3] q;
ry(theta + 2 * phi) q[0];
rx(phi - 0.5 * theta) q[1];
rz(gamma + pi / 8) q[2];
cx q[0], q[1];
rzz(theta * 0.7 + gamma) q[1], q[2];
ry(2 * phi - gamma) q[0];
cx q[2], q[0];
rz(sin(theta) + cos(phi)) q[1];
rx(exp(-0.2 * gamma) + theta) q[2];
"#;
    let ir = parse_qasm_ir(vqe).expect("vqe parse");
    let mut bindings = BTreeMap::new();
    bindings.insert("theta".to_string(), 0.43);
    bindings.insert("phi".to_string(), -0.61);
    bindings.insert("gamma".to_string(), 0.87);

    // Late binding preserves structure while substituting parameters
    let bound = ir.bind_params(&bindings);
    let mut free = std::collections::BTreeSet::new();
    bound.collect_free_params(&mut free);
    assert!(free.is_empty(), "all params must be bound, left: {free:?}");

    // Symbolic expression sanity
    let expr = SymExpr::Add(
        Box::new(SymExpr::Param("theta".into())),
        Box::new(SymExpr::Mul(
            Box::new(SymExpr::Const(2.0)),
            Box::new(SymExpr::Param("phi".into())),
        )),
    );
    assert!((expr.eval(&bindings).unwrap() - (0.43 + 2.0 * -0.61)).abs() < 1e-15);
    assert!((expr.diff("phi").eval(&bindings).unwrap() - 2.0).abs() < 1e-15);

    // Observable H = 0.7 Z0 Z1 - 0.4 X2 + 0.5 Y0 + 0.3 Z1
    let obs = PauliObservable {
        terms: vec![
            (0.7, vec![(0, PauliAxis::Z), (1, PauliAxis::Z)]),
            (-0.4, vec![(2, PauliAxis::X)]),
            (0.5, vec![(0, PauliAxis::Y)]),
            (0.3, vec![(1, PauliAxis::Z)]),
        ],
    };

    let ps = ir
        .parameter_shift_gradient(&bindings, &obs)
        .expect("param-shift");
    let adj = ir.adjoint_gradient(&bindings, &obs).expect("adjoint");
    let h = 1e-6;
    let mut max_ps_fd = 0.0_f64;
    let mut max_adj_fd = 0.0_f64;
    let mut max_ps_adj = 0.0_f64;
    for key in ["theta", "phi", "gamma"] {
        let mut bp = bindings.clone();
        let mut bm = bindings.clone();
        bp.insert(key.into(), bindings[key] + h);
        bm.insert(key.into(), bindings[key] - h);
        let fd = (eval_expectation_ir(&ir, &bp, &obs).unwrap()
            - eval_expectation_ir(&ir, &bm, &obs).unwrap())
            / (2.0 * h);
        let e_ps_fd = (ps[key] - fd).abs();
        let e_adj_fd = (adj[key] - fd).abs();
        let e_ps_adj = (ps[key] - adj[key]).abs();
        max_ps_fd = max_ps_fd.max(e_ps_fd);
        max_adj_fd = max_adj_fd.max(e_adj_fd);
        max_ps_adj = max_ps_adj.max(e_ps_adj);
        assert!(
            e_ps_fd < 1e-8,
            "param-shift vs FD mismatch on {key}: {e_ps_fd}"
        );
        assert!(
            e_adj_fd < 1e-8,
            "adjoint vs FD mismatch on {key}: {e_adj_fd}"
        );
        assert!(
            e_ps_adj < 1e-10,
            "param-shift vs adjoint mismatch on {key}: {e_ps_adj}"
        );
    }
    println!(
        "V3-075 Oracle 2 — max|ps-fd|={max_ps_fd:.3e}, max|adj-fd|={max_adj_fd:.3e}, max|ps-adj|={max_ps_adj:.3e}"
    );
}

#[test]
fn oracle3_exact_line_col_fail_closed_diagnostics() {
    let assert_err = |src: &str, exp_line: usize, exp_col: usize, exp_code: &str| {
        let err: IrDiagnostic = parse_qasm_ir(src).expect_err("must fail closed");
        assert_eq!(
            (err.line, err.col, err.code.as_str()),
            (exp_line, exp_col, exp_code),
            "unexpected diagnostic for:\n{src}\ngot: {err:?}"
        );
    };

    // 1. Out-of-bounds qubit index
    assert_err(
        "OPENQASM 3.0;\nqubit[4] q;\nh q[10];\n",
        3,
        3,
        "E_OOB_QUBIT",
    );
    // 2. Out-of-bounds classical bit index
    assert_err(
        "OPENQASM 3.0;\nqubit[2] q;\nbit[2] c;\nc[5] = measure q[0];\n",
        4,
        1,
        "E_OOB_CLBIT",
    );
    // 3. Duplicate qubit operand in multi-qubit gate
    assert_err(
        "OPENQASM 3.0;\nqubit[2] q;\ncx q[0], q[0];\n",
        3,
        10,
        "E_DUP_QUBIT",
    );
    // 4. Undeclared gate
    assert_err(
        "OPENQASM 3.0;\nqubit[2] q;\nbogus_gate q[0];\n",
        3,
        1,
        "E_UNDECLARED_GATE",
    );
    // 5. Undeclared symbolic parameter
    assert_err(
        "OPENQASM 3.0;\nqubit[1] q;\nrx(unknown_ang) q[0];\n",
        3,
        4,
        "E_UNDECLARED_PARAM",
    );
    // 6. Parameter arity mismatch
    assert_err(
        "OPENQASM 3.0;\nqubit[1] q;\nrx(0.1, 0.2) q[0];\n",
        3,
        1,
        "E_PARAM_ARITY",
    );
    // 7. Qubit arity mismatch
    assert_err(
        "OPENQASM 3.0;\nqubit[3] q;\ncx q[0];\n",
        3,
        1,
        "E_QUBIT_ARITY",
    );
}

#[test]
fn qhal_bridge_preserves_semantics() {
    let src = "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\ncreg c[2];\nh q[0];\ncx q[0], q[1];\nmeasure q[0] -> c[0];\nmeasure q[1] -> c[1];\n";
    let qhal = parse_qasm(src).expect("qhal parse");
    let ir = qhal.to_circuit_ir();
    validate_circuit_ir(&ir).expect("bridged IR valid");
    let round = QhalProgram::from_circuit_ir(&ir).expect("back to qhal");
    assert_eq!(qhal.n_qubits, round.n_qubits);
    assert_eq!(qhal.n_classical, round.n_classical);
    assert_eq!(qhal.statements.len(), round.statements.len());
}
