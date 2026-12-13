use ep_logic::algebra7::{
    eval_gate7, resolve_bus, resolve_multiradix_bus, simulate_7state_network, DriveStrength,
    Gate7Spec, Logic7, MultiRadixState,
};
use ep_logic::custom_algebra::{
    analyze_operator_laws, builtin_algebra_preset, compile_custom_operator, eval_custom_dag,
    CustomAlphabet, CustomDagGate, CustomOperatorSpec, OperatorDef,
};
use ep_logic::equivalence::{check_symbolic_equivalence, SymbolicCircuit, SymbolicGate};
use std::collections::BTreeMap;

#[test]
fn logic7_strength_resolution_and_controlling_values() {
    use Logic7 as V;

    // Strong overrides weak cleanly without contention
    let r1 = resolve_bus(&[V::One, V::L, V::Z]);
    assert_eq!(r1.value, V::One);
    assert_eq!(r1.strength, DriveStrength::Strong);
    assert!(!r1.contention);

    // Opposing strong drivers produce forcing X with strong_short contention
    let r2 = resolve_bus(&[V::Zero, V::One]);
    assert_eq!(r2.value, V::X);
    assert!(r2.contention);
    assert_eq!(r2.severity, "strong_short");

    // Opposing weak pullup/pulldown produce W with weak_conflict
    let r3 = resolve_bus(&[V::L, V::H]);
    assert_eq!(r3.value, V::W);
    assert_eq!(r3.strength, DriveStrength::Weak);
    assert!(r3.contention);
    assert_eq!(r3.severity, "weak_conflict");

    // Controlling values: 0 AND X = 0, L AND Z = 0, 1 OR X = 1, H OR W = 1
    assert_eq!(eval_gate7("AND", &[V::Zero, V::X]).unwrap(), V::Zero);
    assert_eq!(eval_gate7("AND", &[V::L, V::Z]).unwrap(), V::Zero);
    assert_eq!(eval_gate7("AND", &[V::One, V::Z]).unwrap(), V::X);
    assert_eq!(eval_gate7("OR", &[V::One, V::X]).unwrap(), V::One);
    assert_eq!(eval_gate7("OR", &[V::H, V::W]).unwrap(), V::One);
    assert_eq!(eval_gate7("TRISTATE", &[V::One, V::Zero]).unwrap(), V::Z);
    assert_eq!(eval_gate7("TRISTATE", &[V::One, V::One]).unwrap(), V::One);

    // Multi-driver tristate bus with weak pullup: disabled driver yields H, enabled 0 pulls bus to 0
    let mut inputs = BTreeMap::new();
    inputs.insert("data".into(), V::Zero);
    inputs.insert("en".into(), V::Zero);
    let gates = vec![
        Gate7Spec {
            id: "tri0".into(),
            op: "TRISTATE".into(),
            inputs: vec!["data".into(), "en".into()],
            output_net: "bus".into(),
        },
        Gate7Spec {
            id: "pu0".into(),
            op: "PULLUP".into(),
            inputs: vec![],
            output_net: "bus".into(),
        },
    ];
    let disabled = simulate_7state_network(&inputs, &gates).unwrap();
    assert_eq!(disabled.nets["bus"].value, V::H);
    assert!(disabled.contentions.is_empty());

    inputs.insert("en".into(), V::One);
    let driven = simulate_7state_network(&inputs, &gates).unwrap();
    assert_eq!(driven.nets["bus"].value, V::Zero);
    assert!(driven.contentions.is_empty());

    // Multi-radix strength resolution (Q4 strong digit beats weak digit; opposing strong digits -> StrongUnknown)
    let (mr_ok, mr_cont) = resolve_multiradix_bus(
        4,
        &[
            MultiRadixState::Weak { digit: 1 },
            MultiRadixState::Strong { digit: 3 },
            MultiRadixState::HighZ,
        ],
    )
    .unwrap();
    assert_eq!(mr_ok, MultiRadixState::Strong { digit: 3 });
    assert!(!mr_cont);

    let (mr_short, mr_short_cont) = resolve_multiradix_bus(
        4,
        &[
            MultiRadixState::Strong { digit: 0 },
            MultiRadixState::Strong { digit: 2 },
        ],
    )
    .unwrap();
    assert_eq!(mr_short, MultiRadixState::StrongUnknown);
    assert!(mr_short_cont);
}

#[test]
fn unrestricted_custom_alphabets_laws_and_dag_evaluation() {
    // 1. Belnap 4-valued paraconsistent logic (FDE)
    let (fde_alpha, fde_specs) = builtin_algebra_preset("belnap_fde").unwrap();
    let fde_ops: Vec<_> = fde_specs
        .iter()
        .map(|s| compile_custom_operator(&fde_alpha, s).unwrap())
        .collect();
    let fde_not_laws = analyze_operator_laws(&fde_alpha, &fde_ops[0]).unwrap();
    assert_eq!(fde_not_laws.involution, Some(true));
    assert_eq!(
        fde_not_laws.fixed_points,
        vec!["N".to_string(), "B".to_string()]
    );

    let fde_and_laws = analyze_operator_laws(&fde_alpha, &fde_ops[1]).unwrap();
    assert_eq!(fde_and_laws.commutative, Some(true));
    assert_eq!(fde_and_laws.associative, Some(true));
    assert_eq!(fde_and_laws.idempotent, Some(true));
    assert_eq!(fde_and_laws.identity_element.as_deref(), Some("T"));
    assert_eq!(fde_and_laws.annihilator_element.as_deref(), Some("F"));

    // 2. Galois Field GF(4): addition is Latin square with identity 0; mul has identity 1 & annihilator 0
    let (gf4_alpha, gf4_specs) = builtin_algebra_preset("gf4").unwrap();
    let gf4_add = compile_custom_operator(&gf4_alpha, &gf4_specs[0]).unwrap();
    let gf4_mul = compile_custom_operator(&gf4_alpha, &gf4_specs[1]).unwrap();
    let add_laws = analyze_operator_laws(&gf4_alpha, &gf4_add).unwrap();
    assert_eq!(add_laws.commutative, Some(true));
    assert_eq!(add_laws.associative, Some(true));
    assert_eq!(add_laws.latin_square, Some(true));
    assert_eq!(add_laws.identity_element.as_deref(), Some("0"));

    let mul_laws = analyze_operator_laws(&gf4_alpha, &gf4_mul).unwrap();
    assert_eq!(mul_laws.commutative, Some(true));
    assert_eq!(mul_laws.associative, Some(true));
    assert_eq!(mul_laws.identity_element.as_deref(), Some("1"));
    assert_eq!(mul_laws.annihilator_element.as_deref(), Some("0"));

    // 3. Completely custom user-invented 5-symbol cyclic majority/shift algebra via Expr
    let alpha5 = CustomAlphabet {
        name: "Pentavalent Cyclic".into(),
        symbols: vec![
            "S0".into(),
            "S1".into(),
            "S2".into(),
            "S3".into(),
            "S4".into(),
        ],
        voltages_v: None,
        order: None,
    };
    let op5 = compile_custom_operator(
        &alpha5,
        &CustomOperatorSpec {
            name: "ROT_SUM".into(),
            arity: 2,
            definition: OperatorDef::Expr {
                source: "(a + 2 * b + 1) % r".into(),
            },
        },
    )
    .unwrap();
    let laws5 = analyze_operator_laws(&alpha5, &op5).unwrap();
    assert_eq!(laws5.commutative, Some(false));
    assert!(laws5.commutative_counterexample.is_some());

    let mut dag_in = BTreeMap::new();
    dag_in.insert("x".into(), 2);
    dag_in.insert("y".into(), 4);
    let dag_out = eval_custom_dag(
        &alpha5,
        &[op5],
        &[CustomDagGate {
            id: "g0".into(),
            op: "ROT_SUM".into(),
            inputs: vec!["x".into(), "y".into()],
        }],
        &dag_in,
    )
    .unwrap();
    // (2 + 2*4 + 1) % 5 = 11 % 5 = 1
    assert_eq!(dag_out["g0"], 1);
}

#[test]
fn symbolic_robdd_and_romdd_equivalence_and_counterexample() {
    // 1. Binary 16-variable ROBDD equivalence: NOT(AND(x0..x15)) == OR(NOT(x0)..NOT(x15)) (De Morgan)
    let vars: Vec<String> = (0..16).map(|i| format!("x{i}")).collect();
    let mut lhs_gates = Vec::new();
    let mut prev = vars[0].clone();
    for (i, v) in vars.iter().enumerate().skip(1) {
        let gid = format!("a{i}");
        lhs_gates.push(SymbolicGate {
            id: gid.clone(),
            op: "AND".into(),
            inputs: vec![prev, v.clone()],
            const_value: None,
        });
        prev = gid;
    }
    lhs_gates.push(SymbolicGate {
        id: "y".into(),
        op: "NOT".into(),
        inputs: vec![prev],
        const_value: None,
    });

    let mut rhs_gates = Vec::new();
    for (i, v) in vars.iter().enumerate() {
        rhs_gates.push(SymbolicGate {
            id: format!("n{i}"),
            op: "NOT".into(),
            inputs: vec![v.clone()],
            const_value: None,
        });
    }
    let mut prev_r = "n0".to_string();
    for i in 1..16 {
        let gid = format!("o{i}");
        rhs_gates.push(SymbolicGate {
            id: gid.clone(),
            op: "OR".into(),
            inputs: vec![prev_r, format!("n{i}")],
            const_value: None,
        });
        prev_r = gid;
    }

    let lhs = SymbolicCircuit {
        inputs: vars.clone(),
        gates: lhs_gates,
        outputs: BTreeMap::from([("out".into(), "y".into())]),
    };
    let rhs = SymbolicCircuit {
        inputs: vars.clone(),
        gates: rhs_gates,
        outputs: BTreeMap::from([("out".into(), prev_r)]),
    };

    let rep = check_symbolic_equivalence(2, &lhs, &rhs, None, &[]).unwrap();
    assert!(rep.equivalent);
    assert_eq!(rep.method, "canonical_robdd");
    assert!(rep.counterexample.is_none());

    // 2. Non-equivalent binary circuit returns minimal counterexample witness
    let bad_rhs = SymbolicCircuit {
        inputs: vec!["a".into(), "b".into()],
        gates: vec![SymbolicGate {
            id: "y".into(),
            op: "OR".into(),
            inputs: vec!["a".into(), "b".into()],
            const_value: None,
        }],
        outputs: BTreeMap::from([("out".into(), "y".into())]),
    };
    let xor_lhs = SymbolicCircuit {
        inputs: vec!["a".into(), "b".into()],
        gates: vec![SymbolicGate {
            id: "y".into(),
            op: "XOR".into(),
            inputs: vec!["a".into(), "b".into()],
            const_value: None,
        }],
        outputs: BTreeMap::from([("out".into(), "y".into())]),
    };
    let diff = check_symbolic_equivalence(2, &xor_lhs, &bad_rhs, None, &[]).unwrap();
    assert!(!diff.equivalent);
    let ce = diff
        .counterexample
        .expect("expected counterexample witness");
    assert_eq!(ce.assignments["a"], 1);
    assert_eq!(ce.assignments["b"], 1);
    assert_eq!(ce.lhs_digit, 0);
    assert_eq!(ce.rhs_digit, 1);

    // 3. ROMDD proof of GF(4) distributivity: a * (b + c) == (a * b) + (a * c)
    let (gf4_alpha, gf4_ops) = builtin_algebra_preset("gf4").unwrap();
    let dist_lhs = SymbolicCircuit {
        inputs: vec!["a".into(), "b".into(), "c".into()],
        gates: vec![
            SymbolicGate {
                id: "sum_bc".into(),
                op: "GF4_ADD".into(),
                inputs: vec!["b".into(), "c".into()],
                const_value: None,
            },
            SymbolicGate {
                id: "y".into(),
                op: "GF4_MUL".into(),
                inputs: vec!["a".into(), "sum_bc".into()],
                const_value: None,
            },
        ],
        outputs: BTreeMap::from([("out".into(), "y".into())]),
    };
    let dist_rhs = SymbolicCircuit {
        inputs: vec!["a".into(), "b".into(), "c".into()],
        gates: vec![
            SymbolicGate {
                id: "ab".into(),
                op: "GF4_MUL".into(),
                inputs: vec!["a".into(), "b".into()],
                const_value: None,
            },
            SymbolicGate {
                id: "ac".into(),
                op: "GF4_MUL".into(),
                inputs: vec!["a".into(), "c".into()],
                const_value: None,
            },
            SymbolicGate {
                id: "y".into(),
                op: "GF4_ADD".into(),
                inputs: vec!["ab".into(), "ac".into()],
                const_value: None,
            },
        ],
        outputs: BTreeMap::from([("out".into(), "y".into())]),
    };
    let gf4_rep =
        check_symbolic_equivalence(4, &dist_lhs, &dist_rhs, Some(&gf4_alpha), &gf4_ops).unwrap();
    assert!(gf4_rep.equivalent);
    assert_eq!(gf4_rep.method, "canonical_romdd");
}
