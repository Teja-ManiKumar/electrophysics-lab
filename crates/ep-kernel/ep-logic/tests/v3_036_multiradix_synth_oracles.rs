//! TODO V3-036 Quantitative Acceptance Oracles — Multi-Radix & Custom-Algebra Logic Synthesis Engine.
//!
//! Verifies:
//! 1. Unbalanced & balanced ternary full-adder MVL QM synthesis, 100% canonical ROMDD equivalence,
//!    all three physical cell styles (MultiThresholdCmos, PassTransistor, CurrentMode), and
//!    new custom_algebra presets (`balanced_ternary`, `unbalanced_ternary`, `quaternary_q4`).
//! 2. 4-trit ternary ALU and 4-quat Q4 ALU synthesis with 100% canonical ROMDD equivalence across
//!    ADD, SUB, MIN, and MAX plus 5-corner SKY130 PVT noise-margin signoff.
//! 3. Live SKY130A BSIM transistor-level MNA VTC threshold & noise-margin verification (R=2, 3, 4)
//!    paired with `algebra7` strength-resolved multi-radix bus & margin-window voltage decoding.
//! 4. Arbitrary radix R=5, R=8, R=16 synthesis + ROMDD bug-catching counterexample + fail-closed
//!    `MULTI_RADIX_MARGIN_COLLAPSE` hard physical invariant.

use ep_logic::{
    builtin_algebra_preset, compile_custom_operator, map_mvl_gate_to_cells,
    resolve_multiradix_strength_bus, synthesize_multidigit_radix_alu, synthesize_mvl_qm_cover,
    synthesize_ternary_full_adder, verify_gate_romdd_equivalence,
    verify_multiradix_pvt_noise_margins, verify_mvl_mna_voltage_margins,
    voltage_to_multiradix_state_with_margins, DriveStrength, MultiRadixCellStyle, MultiRadixDriver,
    MultiRadixPvtCorner, MultiRadixState, MvlMinimizeStrategy, NRadixSynthRequest, Radix,
    TernaryEncoding,
};

#[test]
fn v3_036_ternary_full_adder_unbalanced_and_balanced_qm_romdd_and_cell_styles() {
    let corners = MultiRadixPvtCorner::sky130_standard_corners();

    for style in [
        MultiRadixCellStyle::MultiThresholdCmos,
        MultiRadixCellStyle::PassTransistor,
        MultiRadixCellStyle::CurrentMode,
    ] {
        // Unbalanced ternary full adder {0, 1, 2}
        let ufa = synthesize_ternary_full_adder(TernaryEncoding::Unbalanced, style, &corners)
            .expect("unbalanced ternary FA must synthesize and pass 5-corner PVT signoff");
        assert!(ufa.romdd_equivalent);
        assert_eq!(
            ufa.sum_map.romdd_equiv.spec_root,
            ufa.sum_map.romdd_equiv.impl_root
        );
        assert_eq!(
            ufa.carry_map.romdd_equiv.spec_root,
            ufa.carry_map.romdd_equiv.impl_root
        );
        assert!(ufa.sum_map.total_cells > 0 && ufa.sum_map.total_transistors > 0);
        assert!(ufa.sum_map.margin_signoff.passed && ufa.sum_map.margin_signoff.worst_nm_v > 0.15);

        for a in 0..3u8 {
            for b in 0..3u8 {
                for cin in 0..3u8 {
                    let s = ufa.sum_gate.eval(&[a, b, cin]).unwrap();
                    let c = ufa.carry_gate.eval(&[a, b, cin]).unwrap();
                    assert_eq!(u16::from(s) + 3 * u16::from(c), u16::from(a + b + cin));
                }
            }
        }

        // Balanced ternary full adder {-1, 0, +1} encoded as {0, 1, 2}
        let bfa = synthesize_ternary_full_adder(TernaryEncoding::Balanced, style, &corners)
            .expect("balanced ternary FA must synthesize and pass 5-corner PVT signoff");
        assert!(bfa.romdd_equivalent);
        for a in 0..3u8 {
            for b in 0..3u8 {
                for cin in 0..3u8 {
                    let s = (bfa.sum_gate.eval(&[a, b, cin]).unwrap() as i16) - 1;
                    let c = (bfa.carry_gate.eval(&[a, b, cin]).unwrap() as i16) - 1;
                    let expected = ((a as i16) - 1) + ((b as i16) - 1) + ((cin as i16) - 1);
                    assert_eq!(s + 3 * c, expected);
                }
            }
        }
    }

    // Verify new custom_algebra presets compile and evaluate cleanly
    for (preset, expected_radix) in [
        ("balanced_ternary", 3usize),
        ("unbalanced_ternary", 3usize),
        ("quaternary_q4", 4usize),
    ] {
        let (alpha, specs) = builtin_algebra_preset(preset).expect("preset must load");
        assert_eq!(alpha.radix(), expected_radix);
        for spec in &specs {
            let compiled = compile_custom_operator(&alpha, spec).expect("operator must compile");
            if compiled.arity == 2 {
                let v = compiled.eval(&[1, 2]).expect("binary op eval");
                assert!(usize::from(v) < expected_radix);
            }
        }
    }
}

#[test]
fn v3_036_4trit_ternary_and_4quat_q4_alu_100pct_romdd_equivalence() {
    let corners = MultiRadixPvtCorner::sky130_standard_corners();

    // 4-trit ternary ALU (3^8 = 6,561 operand combinations verified symbolically via ROMDD)
    let alu_t4 = synthesize_multidigit_radix_alu(
        "ternary_4trit",
        3,
        4,
        MultiRadixCellStyle::MultiThresholdCmos,
        &corners,
    )
    .expect("4-trit ternary ALU must synthesize and verify");
    assert!(alu_t4.all_ops_romdd_equivalent);
    assert_eq!(alu_t4.romdd_verified_ops, 4);
    assert!(alu_t4.romdd_total_nodes > 0);
    assert!(alu_t4.margin_signoff.passed && alu_t4.margin_signoff.worst_nm_v > 0.15);

    // 4-quat Q4 ALU (4^8 = 65,536 operand combinations verified symbolically via ROMDD)
    let alu_q4 = synthesize_multidigit_radix_alu(
        "q4_4quat",
        4,
        4,
        MultiRadixCellStyle::CurrentMode,
        &corners,
    )
    .expect("4-quat Q4 ALU must synthesize and verify");
    assert!(alu_q4.all_ops_romdd_equivalent);
    assert_eq!(alu_q4.romdd_verified_ops, 4);
    assert!(alu_q4.romdd_total_nodes > 0);
    assert!(alu_q4.total_cells > 0 && alu_q4.total_transistors > 0);
    assert!(alu_q4.margin_signoff.passed && alu_q4.margin_signoff.worst_nm_v > 0.05);

    // Independent multi-digit ripple arithmetic check on the synthesized 4-quat slice gates:
    // 255 + 1 = 256 (Q4: [3,3,3,3] + [1,0,0,0] = [0,0,0,0], cout=1)
    let a_digits = [3u8, 3, 3, 3];
    let b_digits = [1u8, 0, 0, 0];
    let mut carry = 0u8;
    let mut sum_out = [0u8; 4];
    for i in 0..4 {
        sum_out[i] = alu_q4
            .sum_slice
            .eval(&[a_digits[i], b_digits[i], carry])
            .unwrap();
        carry = alu_q4
            .carry_slice
            .eval(&[a_digits[i], b_digits[i], carry])
            .unwrap();
    }
    assert_eq!(sum_out, [0, 0, 0, 0]);
    assert_eq!(carry, 1);

    // 4-quat SUB check: 173 (2231_4) - 58 (0322_4) = 115 (1303_4) -> LSB-first [1,3,2,2] - [2,2,3,0] = [3,0,3,1]
    let a_sub = [1u8, 3, 2, 2];
    let b_sub = [2u8, 2, 3, 0];
    let mut c = 1u8;
    let mut diff = [0u8; 4];
    for i in 0..4 {
        let nb = alu_q4.inv_slice.eval(&[b_sub[i]]).unwrap();
        diff[i] = alu_q4.sum_slice.eval(&[a_sub[i], nb, c]).unwrap();
        c = alu_q4.carry_slice.eval(&[a_sub[i], nb, c]).unwrap();
    }
    assert_eq!(diff, [3, 0, 3, 1]);
    assert_eq!(c, 1);
}

#[test]
fn v3_036_bsim_mna_transistor_voltage_margins_match_logic_thresholds() {
    for (radix, expected_boundaries) in
        [(Radix::BINARY, 1usize), (Radix::TERNARY, 2), (Radix::Q4, 3)]
    {
        let rep = verify_mvl_mna_voltage_margins(radix, 1.8, 0.08, 44)
            .expect("SKY130A BSIM MNA threshold verification must succeed for R=2,3,4");
        assert_eq!(rep.boundaries.len(), expected_boundaries);
        assert!(
            rep.all_thresholds_matched,
            "R={} threshold mismatch: max_err={:.4}V boundaries={:?}",
            radix.get(),
            rep.max_threshold_error_v,
            rep.boundaries
        );
        assert!(
            rep.worst_mna_nm_v > 0.05,
            "R={} MNA noise margin too small: {:.4}V",
            radix.get(),
            rep.worst_mna_nm_v
        );
    }

    // Cross-check algebra7 strength bus & physical margin-window decoder on Q4 nominal corner
    let q4_signoff = verify_multiradix_pvt_noise_margins(
        Radix::Q4,
        MultiRadixCellStyle::MultiThresholdCmos,
        &MultiRadixPvtCorner::sky130_standard_corners(),
        None,
    )
    .expect("Q4 5-corner PVT signoff passes");
    let tt_bounds = &q4_signoff.corners[0].boundaries;

    // Nominal levels decode cleanly to exact digits
    assert_eq!(
        voltage_to_multiradix_state_with_margins(0.05, tt_bounds, DriveStrength::Strong),
        MultiRadixState::Strong { digit: 0 }
    );
    assert_eq!(
        voltage_to_multiradix_state_with_margins(0.60, tt_bounds, DriveStrength::Strong),
        MultiRadixState::Strong { digit: 1 }
    );
    assert_eq!(
        voltage_to_multiradix_state_with_margins(1.20, tt_bounds, DriveStrength::Strong),
        MultiRadixState::Strong { digit: 2 }
    );
    assert_eq!(
        voltage_to_multiradix_state_with_margins(1.75, tt_bounds, DriveStrength::Strong),
        MultiRadixState::Strong { digit: 3 }
    );
    // Midpoint voltage (0.90 V) sits inside [V_IL,2, V_IH,2] indeterminate window -> Unknown
    assert_eq!(
        voltage_to_multiradix_state_with_margins(0.90, tt_bounds, DriveStrength::Strong),
        MultiRadixState::StrongUnknown
    );

    // Strength dominance: Strong overrides Weak cleanly; conflicting Strong drivers trigger contention
    let bus_ok = resolve_multiradix_strength_bus(
        4,
        &[
            MultiRadixDriver {
                digit: Some(2),
                strength: DriveStrength::Strong,
            },
            MultiRadixDriver {
                digit: Some(0),
                strength: DriveStrength::Weak,
            },
            MultiRadixDriver {
                digit: None,
                strength: DriveStrength::HighZ,
            },
        ],
    )
    .unwrap();
    assert_eq!(bus_ok.resolved, MultiRadixState::Strong { digit: 2 });
    assert!(!bus_ok.contention);
    assert_eq!(bus_ok.active_drivers, 2);

    let bus_conflict = resolve_multiradix_strength_bus(
        4,
        &[
            MultiRadixDriver {
                digit: Some(1),
                strength: DriveStrength::Strong,
            },
            MultiRadixDriver {
                digit: Some(3),
                strength: DriveStrength::Strong,
            },
        ],
    )
    .unwrap();
    assert_eq!(bus_conflict.resolved, MultiRadixState::StrongUnknown);
    assert!(bus_conflict.contention);
}

#[test]
fn v3_036_arbitrary_radix_r5_r8_r16_and_fail_closed_margin_collapse() {
    // 1. Arbitrary radices R=5, R=8, R=16: exact synthesis + 100% canonical ROMDD equivalence
    for radix in [5usize, 8, 16] {
        let mut outputs = Vec::with_capacity(radix * radix);
        for a in 0..radix {
            for b in 0..radix {
                outputs.push(Some(((a + b) % radix) as u8));
            }
        }
        let req = NRadixSynthRequest {
            name: format!("mod{radix}_add"),
            radix,
            input_names: vec!["a".into(), "b".into()],
            symbols: None,
            outputs,
        };
        let gate = synthesize_mvl_qm_cover(&req, MvlMinimizeStrategy::Auto)
            .expect("radix-R mod adder must synthesize");
        let romdd =
            verify_gate_romdd_equivalence(&req, &gate).expect("ROMDD equivalence must succeed");
        assert!(romdd.equivalent, "ROMDD failed for radix {radix}");
        assert_eq!(romdd.spec_root, romdd.impl_root);
        assert!(romdd.counterexample.is_none());

        // Inject a deliberate cube corruption and confirm ROMDD catches it with a witness
        let mut buggy = gate.clone();
        if let Some(first) = buggy.cubes.first_mut() {
            first.output_level = 0;
        }
        let buggy_rep = verify_gate_romdd_equivalence(&req, &buggy).unwrap();
        assert!(!buggy_rep.equivalent, "ROMDD must detect corrupted cube");
        assert!(buggy_rep.counterexample.is_some());
    }

    // 2. Hard Physical Invariant: MULTI_RADIX_MARGIN_COLLAPSE fail-closed checks
    let std_corners = MultiRadixPvtCorner::sky130_standard_corners();

    // R=16 at 1.8 V has step = 120 mV -> ideal NM = 60 mV, completely wiped out by PVT shifts/noise
    let err_r16 = verify_multiradix_pvt_noise_margins(
        Radix::new(16).unwrap(),
        MultiRadixCellStyle::MultiThresholdCmos,
        &std_corners,
        None,
    )
    .expect_err("R=16 at 1.8 V standard PVT must fail closed with MULTI_RADIX_MARGIN_COLLAPSE");
    assert!(
        err_r16.contains("MULTI_RADIX_MARGIN_COLLAPSE"),
        "unexpected error: {err_r16}"
    );

    // Hostile low-VDD / high-noise corner must collapse Q4 physical cell mapping too
    let hostile_corners = vec![MultiRadixPvtCorner {
        name: "hostile_0p90v_noisy".into(),
        vdd_v: 0.90,
        temp_c: 125.0,
        vth_shift_v: 0.08,
        transition_half_width_v: 0.09,
        output_rail_drop_v: 0.06,
        noise_v: 0.08,
    }];
    let q4_inv_req = NRadixSynthRequest {
        name: "q4_inv".into(),
        radix: 4,
        input_names: vec!["a".into()],
        symbols: None,
        outputs: vec![Some(3), Some(2), Some(1), Some(0)],
    };
    let q4_inv_gate =
        synthesize_mvl_qm_cover(&q4_inv_req, MvlMinimizeStrategy::ExactQuineMcCluskey).unwrap();
    let err_q4 = map_mvl_gate_to_cells(
        &q4_inv_req,
        &q4_inv_gate,
        MultiRadixCellStyle::PassTransistor,
        &hostile_corners,
        None,
    )
    .expect_err("hostile Q4 corner must fail closed with MULTI_RADIX_MARGIN_COLLAPSE");
    assert!(
        err_q4.contains("MULTI_RADIX_MARGIN_COLLAPSE"),
        "unexpected error: {err_q4}"
    );
}
