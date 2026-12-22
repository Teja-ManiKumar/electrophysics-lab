//! Section 2 (`TODO 2.1.2`):
//! Arbitrary N-radix (`R in 2..=16`) custom gate truth-table synthesizer +
//! automated counterexample finder across exhaustive and boundary input vectors.

use ep_logic::{
    compile_custom_operator, eval_custom_dag, find_nradix_counterexamples,
    synthesize_nradix_truth_table, CounterexampleSearchConfig, CustomAlphabet, CustomOperatorSpec,
    NRadixFunction, NRadixSynthRequest, OperatorDef, VerificationCoverageMode,
};
use std::collections::BTreeMap;

#[test]
fn todo_2_1_2_nradix_truth_table_synthesizer_minimizes_and_matches_exact_across_radices() {
    // 1. Radix-3 (Balanced Ternary) 2-input modular sum (a + b) mod 3
    let r3_outputs: Vec<Option<u8>> = (0..9)
        .map(|i| Some((((i / 3) + (i % 3)) % 3) as u8))
        .collect();
    let gate_r3 = synthesize_nradix_truth_table(&NRadixSynthRequest {
        name: "t3_mod_add".into(),
        radix: 3,
        input_names: vec!["a".into(), "b".into()],
        symbols: Some(vec!["-1".into(), "0".into(), "+1".into()]),
        outputs: r3_outputs.clone(),
    })
    .expect("radix-3 synthesis");
    assert!(gate_r3.verified_exact);
    assert!(gate_r3.dag_output_id.is_some());

    // Execute synthesized custom_algebra DAG directly and verify all 9 entries
    let alpha3 = CustomAlphabet {
        name: "T3".into(),
        symbols: gate_r3.symbols.clone(),
        voltages_v: None,
        order: None,
    };
    let out_id = gate_r3.dag_output_id.as_ref().unwrap();
    for a in 0u8..3 {
        for b in 0u8..3 {
            let mut ins = BTreeMap::new();
            ins.insert("a".to_string(), a);
            ins.insert("b".to_string(), b);
            let res = eval_custom_dag(&alpha3, &gate_r3.dag_operators, &gate_r3.dag_gates, &ins)
                .expect("eval synthesized DAG");
            assert_eq!(res[out_id], (a + b) % 3);
        }
    }

    // 2. Radix-4 (Quaternary) 3-input threshold-clamped median / weighted saturating gate with don't-cares
    let mut r4_outputs = Vec::with_capacity(64);
    for a in 0u8..4 {
        for b in 0u8..4 {
            for c in 0u8..4 {
                if a == 3 && b == 3 && c == 0 {
                    r4_outputs.push(None); // don't-care
                } else {
                    // MAX(MIN(a, b), c)
                    r4_outputs.push(Some(a.min(b).max(c)));
                }
            }
        }
    }
    let gate_r4 = synthesize_nradix_truth_table(&NRadixSynthRequest {
        name: "q4_max_min".into(),
        radix: 4,
        input_names: vec!["a".into(), "b".into(), "c".into()],
        symbols: None,
        outputs: r4_outputs.clone(),
    })
    .expect("radix-4 synthesis");
    assert!(gate_r4.verified_exact);
    assert!(
        gate_r4.minimized_cube_count < gate_r4.raw_nonzero_minterms,
        "cube minimization must compress Q4 truth table ({} cubes vs {} minterms)",
        gate_r4.minimized_cube_count,
        gate_r4.raw_nonzero_minterms
    );
    assert!(gate_r4.compression_ratio > 3.0);

    // 3. Radix-5 (Quinary) and Radix-7 (Septenary) custom gates
    for radix in [5usize, 7usize] {
        let mut outs = Vec::with_capacity(radix * radix);
        for a in 0..radix {
            for b in 0..radix {
                // Saturating average floor((a + b) / 2)
                outs.push(Some(((a + b) / 2) as u8));
            }
        }
        let g = synthesize_nradix_truth_table(&NRadixSynthRequest {
            name: format!("r{radix}_avg"),
            radix,
            input_names: vec!["x".into(), "y".into()],
            symbols: None,
            outputs: outs.clone(),
        })
        .expect("arbitrary radix synthesis");
        assert!(g.verified_exact);

        let report = find_nradix_counterexamples(
            &NRadixFunction::TruthTable {
                radix,
                n_inputs: 2,
                outputs: outs,
            },
            &NRadixFunction::Synthesized(g),
            &CounterexampleSearchConfig::default(),
        )
        .expect("exhaustive check");
        assert!(report.equivalent);
        assert_eq!(report.coverage_mode, VerificationCoverageMode::Exhaustive);
        assert_eq!(report.mismatch_count, 0);
        assert_eq!(report.vectors_tested, radix * radix);
    }
}

#[test]
fn todo_2_1_2_counterexample_finder_catches_exhaustive_interior_and_large_space_boundary_bugs() {
    // 1. Exhaustive search catches a single injected interior bug in a 4^3 = 64 table
    let mut spec_tbl: Vec<Option<u8>> = (0..64)
        .map(|i| {
            let a = (i / 16) as u8;
            let b = ((i / 4) % 4) as u8;
            let c = (i % 4) as u8;
            Some((a + 2 * b + c) % 4)
        })
        .collect();
    let mut buggy_tbl = spec_tbl.clone();
    // Inject single interior mismatch at [1, 2, 1] -> idx = 16 + 8 + 1 = 25
    buggy_tbl[25] = Some((buggy_tbl[25].unwrap() + 1) % 4);
    // Mark a separate don't-care in spec to ensure don't-cares are never false mismatches
    spec_tbl[0] = None;
    buggy_tbl[0] = Some(3);

    let rep = find_nradix_counterexamples(
        &NRadixFunction::TruthTable {
            radix: 4,
            n_inputs: 3,
            outputs: spec_tbl,
        },
        &NRadixFunction::TruthTable {
            radix: 4,
            n_inputs: 3,
            outputs: buggy_tbl,
        },
        &CounterexampleSearchConfig::default(),
    )
    .expect("exhaustive counterexample search");

    assert!(!rep.equivalent);
    assert_eq!(rep.coverage_mode, VerificationCoverageMode::Exhaustive);
    assert_eq!(rep.mismatch_count, 1);
    let ce = rep.first_counterexample.expect("counterexample present");
    assert_eq!(ce.inputs, vec![1, 2, 1]);
    assert_ne!(ce.expected, ce.actual);

    // 2. Boundary probe prioritizes boundary bugs even when forced into BoundaryAndStratified mode
    // Radix-10, 3 inputs (1000 space), cap exhaustive budget at 500 to exercise BoundaryAndStratified
    let alpha10 = CustomAlphabet {
        name: "Decimal10".into(),
        symbols: (0..10).map(|d| d.to_string()).collect(),
        voltages_v: None,
        order: None,
    };
    let spec_op = compile_custom_operator(
        &alpha10,
        &CustomOperatorSpec {
            name: "dec_max3".into(),
            arity: 3,
            definition: OperatorDef::Expr {
                source: "max(max(a, b), c)".into(),
            },
        },
    )
    .expect("spec op");
    let mut buggy_op = spec_op.clone();
    // Corrupt the all-max corner [9, 9, 9] (index 999)
    buggy_op.table[999] = 0;

    let boundary_rep = find_nradix_counterexamples(
        &NRadixFunction::CompiledOp(spec_op),
        &NRadixFunction::CompiledOp(buggy_op),
        &CounterexampleSearchConfig {
            max_exhaustive_vectors: 500, // force BoundaryAndStratified on 10^3 = 1000 space
            stratified_samples: 64,
            max_counterexamples: 8,
            seed: 99,
        },
    )
    .expect("boundary counterexample search");

    assert!(!boundary_rep.equivalent);
    assert_eq!(
        boundary_rep.coverage_mode,
        VerificationCoverageMode::BoundaryAndStratified
    );
    let bce = boundary_rep
        .first_counterexample
        .expect("boundary counterexample found");
    assert!(bce.is_boundary);
    assert_eq!(bce.inputs, vec![9, 9, 9]);
    assert_eq!(bce.expected, 9);
    assert_eq!(bce.actual, 0);
}
