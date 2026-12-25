//! TODO V3-012 — Quantitative Acceptance Oracles:
//! 1. Textbook static-1 hazard (Y = A!B + BC), inertial vs. transport pulse filtering, static-0 & dynamic hazards
//! 2. Ring-oscillator deterministic termination with OSCILLATION_DETECTED
//! 3. Exact Quine-McCluskey + Petrick minimization of 4-variable Karnaugh functions (100% truth-table match)
//! 4. Moore traffic-controller FSM synthesis to Verilog-2005 + trace simulation + fail-closed conflict refusal

use ep_logic::engine::{
    minimize_boolean_qm, simulate_hazards_and_oscillation, synthesize_fsm, DelayModel,
    FsmMachineKind, FsmStateDef, FsmSynthRequest, FsmTransitionDef, GlitchKind, HazardSimRequest,
    QmMinimizeRequest, SignalTransition, TimingGateSpec,
};
use std::collections::BTreeMap;

#[test]
fn v3_012_detects_textbook_static1_hazard_and_inertial_rejection() {
    // Y = A & ~B | B & C with A=1, C=1, B: 1 -> 0
    let mut init = BTreeMap::new();
    init.insert("A".into(), 1);
    init.insert("B".into(), 1);
    init.insert("C".into(), 1);

    let req = HazardSimRequest {
        gates: vec![
            TimingGateSpec {
                id: "u_inv".into(),
                kind: "not".into(),
                inputs: vec!["B".into()],
                output: "nb".into(),
                t_plh_ps: 20,
                t_phl_ps: 20,
                delay_model: DelayModel::Inertial,
            },
            TimingGateSpec {
                id: "u_and1".into(),
                kind: "and".into(),
                inputs: vec!["A".into(), "nb".into()],
                output: "p1".into(),
                t_plh_ps: 10,
                t_phl_ps: 10,
                delay_model: DelayModel::Inertial,
            },
            TimingGateSpec {
                id: "u_and2".into(),
                kind: "and".into(),
                inputs: vec!["B".into(), "C".into()],
                output: "p2".into(),
                t_plh_ps: 10,
                t_phl_ps: 10,
                delay_model: DelayModel::Inertial,
            },
            TimingGateSpec {
                id: "u_or".into(),
                kind: "or".into(),
                inputs: vec!["p1".into(), "p2".into()],
                output: "Y".into(),
                t_plh_ps: 10,
                t_phl_ps: 10,
                delay_model: DelayModel::Inertial,
            },
        ],
        initial_inputs: init.clone(),
        transitions: vec![SignalTransition {
            time_ps: 100,
            node: "B".into(),
            value: 0,
        }],
        observe_nodes: vec!["Y".into()],
        clock_period_ps: 1000,
        max_events: 2000,
        max_time_ps: 50_000,
    };

    let rep = simulate_hazards_and_oscillation(&req).unwrap();
    assert!(!rep.oscillation_detected);
    assert_eq!(rep.hazards.len(), 1);
    assert_eq!(rep.hazards[0].node, "Y");
    assert_eq!(rep.hazards[0].kind, GlitchKind::Static1);
    assert_eq!(rep.hazards[0].width_ps, 20);
    assert!(rep.hazards[0].narrower_than_clock);

    // Inertial delay > 20ps on OR gate rejects the 20ps pulse, whereas Transport passes it through
    let mut inertial_filtered = req.clone();
    inertial_filtered.gates[3].t_plh_ps = 25;
    inertial_filtered.gates[3].t_phl_ps = 25;
    let rep_in = simulate_hazards_and_oscillation(&inertial_filtered).unwrap();
    assert_eq!(
        rep_in.hazards.len(),
        0,
        "inertial delay 25ps must absorb 20ps glitch"
    );

    let mut transport_passed = inertial_filtered;
    transport_passed.gates[3].delay_model = DelayModel::Transport;
    let rep_tr = simulate_hazards_and_oscillation(&transport_passed).unwrap();
    assert_eq!(
        rep_tr.hazards.len(),
        1,
        "transport delay 25ps must propagate 20ps glitch"
    );
    assert_eq!(rep_tr.hazards[0].kind, GlitchKind::Static1);
}

#[test]
fn v3_012_detects_ring_oscillator_deterministically_with_oscillation_detected() {
    let req = HazardSimRequest {
        gates: vec![
            TimingGateSpec {
                id: "inv0".into(),
                kind: "not".into(),
                inputs: vec!["n2".into()],
                output: "n0".into(),
                t_plh_ps: 15,
                t_phl_ps: 15,
                delay_model: DelayModel::Inertial,
            },
            TimingGateSpec {
                id: "inv1".into(),
                kind: "not".into(),
                inputs: vec!["n0".into()],
                output: "n1".into(),
                t_plh_ps: 15,
                t_phl_ps: 15,
                delay_model: DelayModel::Inertial,
            },
            TimingGateSpec {
                id: "inv2".into(),
                kind: "not".into(),
                inputs: vec!["n1".into()],
                output: "n2".into(),
                t_plh_ps: 15,
                t_phl_ps: 15,
                delay_model: DelayModel::Inertial,
            },
        ],
        initial_inputs: BTreeMap::new(),
        transitions: Vec::new(),
        observe_nodes: vec!["n0".into(), "n1".into(), "n2".into()],
        clock_period_ps: 1000,
        max_events: 500,
        max_time_ps: 50_000,
    };
    let rep = simulate_hazards_and_oscillation(&req).unwrap();
    assert!(rep.oscillation_detected);
    assert_eq!(rep.diagnostic_code.as_deref(), Some("OSCILLATION_DETECTED"));
    assert!(!rep.combinational_cycles.is_empty());
    assert!(!rep.oscillating_nodes.is_empty());
}

#[test]
fn v3_012_exact_quine_mccluskey_petrick_4var_karnaugh_minimization() {
    // Classic 4-var cyclic K-map / QM benchmark: f(A,B,C,D) = sum(0,1,2,5,6,7,8,9,10,14)
    let res = minimize_boolean_qm(&QmMinimizeRequest {
        variables: vec!["A".into(), "B".into(), "C".into(), "D".into()],
        minterms: vec![0, 1, 2, 5, 6, 7, 8, 9, 10, 14],
        dont_cares: vec![],
        radix: 2,
        module_name: "kmap4_exact".into(),
        output_name: "y".into(),
    })
    .unwrap();
    assert_eq!(res.method, "quine_mccluskey_petrick");
    assert!(res.verified_truth_table);
    assert_eq!(
        res.selected_implicants.len(),
        3,
        "exact minimal cover has 3 prime implicants (~B&~C | C&~D | ~A&B&D)"
    );
    assert_eq!(res.literal_count, 7);
    assert!(res.verilog_rtl.contains("module kmap4_exact("));
    assert!(!res.minimal_pos.is_empty());

    // Verify with don't-cares: f(A,B,C,D) = sum(4,5,6,7) + d(12,13,14,15) simplifies to single literal "B"
    let dc_res = minimize_boolean_qm(&QmMinimizeRequest {
        variables: vec!["A".into(), "B".into(), "C".into(), "D".into()],
        minterms: vec![4, 5, 6, 7],
        dont_cares: vec![12, 13, 14, 15],
        radix: 2,
        module_name: "kmap4_dc".into(),
        output_name: "y".into(),
    })
    .unwrap();
    assert!(dc_res.verified_truth_table);
    assert_eq!(dc_res.minimal_sop, "B");
    assert_eq!(dc_res.literal_count, 1);
}

#[test]
fn v3_012_moore_traffic_fsm_synthesis_and_fail_closed_conflict_refusal() {
    let mut g_out = BTreeMap::new();
    g_out.insert("green".into(), 1);
    g_out.insert("yellow".into(), 0);
    g_out.insert("red".into(), 0);

    let mut y_out = BTreeMap::new();
    y_out.insert("green".into(), 0);
    y_out.insert("yellow".into(), 1);
    y_out.insert("red".into(), 0);

    let mut r_out = BTreeMap::new();
    r_out.insert("green".into(), 0);
    r_out.insert("yellow".into(), 0);
    r_out.insert("red".into(), 1);

    let req = FsmSynthRequest {
        module_name: "traffic_controller".into(),
        machine_kind: FsmMachineKind::Moore,
        inputs: vec!["timer".into()],
        outputs: vec!["green".into(), "yellow".into(), "red".into()],
        states: vec![
            FsmStateDef {
                name: "GREEN".into(),
                outputs: g_out,
            },
            FsmStateDef {
                name: "YELLOW".into(),
                outputs: y_out,
            },
            FsmStateDef {
                name: "RED".into(),
                outputs: r_out,
            },
        ],
        initial_state: "GREEN".into(),
        transitions: vec![
            FsmTransitionDef {
                from: "GREEN".into(),
                to: "GREEN".into(),
                input_pattern: "0".into(),
                outputs: BTreeMap::new(),
            },
            FsmTransitionDef {
                from: "GREEN".into(),
                to: "YELLOW".into(),
                input_pattern: "1".into(),
                outputs: BTreeMap::new(),
            },
            FsmTransitionDef {
                from: "YELLOW".into(),
                to: "YELLOW".into(),
                input_pattern: "0".into(),
                outputs: BTreeMap::new(),
            },
            FsmTransitionDef {
                from: "YELLOW".into(),
                to: "RED".into(),
                input_pattern: "1".into(),
                outputs: BTreeMap::new(),
            },
            FsmTransitionDef {
                from: "RED".into(),
                to: "RED".into(),
                input_pattern: "0".into(),
                outputs: BTreeMap::new(),
            },
            FsmTransitionDef {
                from: "RED".into(),
                to: "GREEN".into(),
                input_pattern: "1".into(),
                outputs: BTreeMap::new(),
            },
        ],
        test_input_sequence: vec![0, 1, 0, 1, 1],
    };

    let res = synthesize_fsm(&req).unwrap();
    assert_eq!(res.state_bits, 2);
    assert!(res.verilog_rtl.contains("module traffic_controller("));
    assert_eq!(res.trace.len(), 5);
    assert_eq!(res.trace[0].state, "GREEN");
    assert_eq!(res.trace[0].next_state, "GREEN");
    assert_eq!(res.trace[1].next_state, "YELLOW");
    assert_eq!(res.trace[2].state, "YELLOW");
    assert_eq!(res.trace[3].next_state, "RED");
    assert_eq!(res.trace[4].next_state, "GREEN");
    assert_eq!(res.trace[0].outputs["green"], 1);
    assert_eq!(res.trace[2].outputs["yellow"], 1);
    assert_eq!(res.trace[4].outputs["red"], 1);

    // Fail-closed negative control: conflicting transitions on identical input predicate
    let mut bad = req;
    bad.transitions.push(FsmTransitionDef {
        from: "GREEN".into(),
        to: "RED".into(),
        input_pattern: "1".into(),
        outputs: BTreeMap::new(),
    });
    let err = synthesize_fsm(&bad).unwrap_err();
    assert!(
        err.contains("CONFLICTING_FSM_TRANSITION"),
        "unexpected err: {err}"
    );
}
