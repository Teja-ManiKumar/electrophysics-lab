//! TODO V3-039 Quantitative Acceptance Oracles — Native CDCL SAT & SMT-LIB2/BTOR2
//! Formal Verification Engine.
//!
//! Verifies:
//! 1. 16-bit ripple-carry vs. 16-bit Kogge-Stone parallel-prefix adder equivalence proven
//!    via clean-room CDCL miter CEC (`ProvenEquivalent`).
//! 2. Single-gate injected bugs in an 8-bit ALU and an AES S-box caught with exact,
//!    independently re-simulated distinguishing counterexample vectors.
//! 3. Synchronous FIFO no-overflow & no-underflow assertions proven unbounded via
//!    k-induction (with DRAT verification), buggy FIFO caught by BMC with BTOR2 witness,
//!    and lossless BTOR2 + SMT-LIB2 QF_BV round-trip parity.
//! 4. DRAT proof verification (valid UNSAT passes, tampered DRAT fails closed) and
//!    strict `UnknownBudgetExhausted` on conflict-budget exhaustion.

use ep_logic::{
    bitblast_rtl_module, cdcl_cec_aigs, compile_verilog_to_rtl_ir, export_btor2, export_smt2_bmc,
    parse_btor2, run_bmc, run_k_induction, solve_cnf, solve_smt2_qfbv, verify_drat_proof, AigGraph,
    AigLit, CdclCecVerdict, CdclConfig, CdclSatResult, DratProof, DratStep, FormalVerdict, Lit,
    Smt2SolveResult, TransitionSystem,
};

fn build_ripple_adder_16_aig() -> AigGraph {
    let mut g = AigGraph::new("ripple_add16");
    let mut a = Vec::with_capacity(16);
    let mut b = Vec::with_capacity(16);
    for i in 0..16u16 {
        a.push(g.add_pi("a", i));
        b.push(g.add_pi("b", i));
    }
    let mut carry = g.add_pi("cin", 0);
    for i in 0..16u16 {
        let p = g.xor(a[i as usize], b[i as usize]);
        let sum = g.xor(p, carry);
        let g_i = g.and(a[i as usize], b[i as usize]);
        let pc = g.and(p, carry);
        carry = g.or(g_i, pc);
        g.primary_outputs.push(("sum".into(), i, sum));
    }
    g.primary_outputs.push(("cout".into(), 0, carry));
    g
}

fn build_kogge_stone_adder_16_aig() -> AigGraph {
    let mut g = AigGraph::new("kogge_stone_add16");
    let mut a = Vec::with_capacity(16);
    let mut b = Vec::with_capacity(16);
    for i in 0..16u16 {
        a.push(g.add_pi("a", i));
        b.push(g.add_pi("b", i));
    }
    let cin = g.add_pi("cin", 0);

    let mut p0 = Vec::with_capacity(16);
    let mut g0 = Vec::with_capacity(16);
    for i in 0..16usize {
        p0.push(g.xor(a[i], b[i]));
        g0.push(g.and(a[i], b[i]));
    }

    let mut p_cur = p0.clone();
    let mut g_cur = g0.clone();
    for &dist in &[1usize, 2, 4, 8] {
        let mut p_nxt = p_cur.clone();
        let mut g_nxt = g_cur.clone();
        for i in dist..16usize {
            let p_and_g = g.and(p_cur[i], g_cur[i - dist]);
            g_nxt[i] = g.or(g_cur[i], p_and_g);
            p_nxt[i] = g.and(p_cur[i], p_cur[i - dist]);
        }
        p_cur = p_nxt;
        g_cur = g_nxt;
    }

    let mut carries: Vec<AigLit> = Vec::with_capacity(17);
    carries.push(cin);
    for i in 0..16usize {
        let p_cin = g.and(p_cur[i], cin);
        let c_out = g.or(g_cur[i], p_cin);
        carries.push(c_out);
    }

    for i in 0..16u16 {
        let sum = g.xor(p0[i as usize], carries[i as usize]);
        g.primary_outputs.push(("sum".into(), i, sum));
    }
    g.primary_outputs.push(("cout".into(), 0, carries[16]));
    g
}

#[test]
fn v3_039_oracle1_ripple_vs_kogge_stone_16bit_adder_cec_proven() {
    let ripple = build_ripple_adder_16_aig();
    let ks = build_kogge_stone_adder_16_aig();
    let rep = cdcl_cec_aigs(&ripple, &ks, CdclConfig::default())
        .expect("16-bit ripple vs Kogge-Stone CEC must succeed");
    assert_eq!(rep.outputs_checked, 17);
    assert!(
        matches!(rep.verdict, CdclCecVerdict::ProvenEquivalent { .. }),
        "16-bit ripple and Kogge-Stone adders must be proven equivalent, got {:?}",
        rep.verdict
    );
}

#[test]
fn v3_039_oracle2_single_gate_bug_in_8bit_alu_and_aes_sbox_caught_with_resim() {
    // 1. 8-bit ALU (add/sub/and/xor) with a subtle single-condition bug on op==2'b00 & a==8'hA5 & b==8'h5A
    let alu_spec_v = r#"
module alu8(input wire [7:0] a, input wire [7:0] b, input wire [1:0] op, output wire [7:0] y);
    assign y = (op == 2'd0) ? (a + b) :
               (op == 2'd1) ? (a - b) :
               (op == 2'd2) ? (a & b) : (a ^ b);
endmodule
"#;
    let alu_bug_v = r#"
module alu8(input wire [7:0] a, input wire [7:0] b, input wire [1:0] op, output wire [7:0] y);
    wire rare_bug;
    assign rare_bug = (op == 2'd0) & (a == 8'hA5) & (b == 8'h5A);
    wire [7:0] nominal;
    assign nominal = (op == 2'd0) ? (a + b) :
                     (op == 2'd1) ? (a - b) :
                     (op == 2'd2) ? (a & b) : (a ^ b);
    assign y = rare_bug ? (nominal ^ 8'h01) : nominal;
endmodule
"#;
    let alu_spec = bitblast_rtl_module(&compile_verilog_to_rtl_ir(alu_spec_v).unwrap().0).unwrap();
    let alu_bug = bitblast_rtl_module(&compile_verilog_to_rtl_ir(alu_bug_v).unwrap().0).unwrap();
    let alu_rep = cdcl_cec_aigs(&alu_spec, &alu_bug, CdclConfig::default()).unwrap();
    match alu_rep.verdict {
        CdclCecVerdict::NonEquivalent(cex) => {
            assert!(cex.verified_by_resimulation);
            assert_ne!(cex.spec_bit, cex.impl_bit);
            assert_eq!(cex.failing_output, "y");
            assert_eq!(cex.failing_bit, 0);
        }
        other => panic!(
            "expected rare 8-bit ALU bug counterexample, got {:?}",
            other
        ),
    }

    // 2. AES S-box affine/GF(2^4) nibble block with single-bit fault on x==8'h53
    let sbox_spec_v = r#"
module aes_sbox_block(input wire [7:0] x, output wire [7:0] y);
    wire [7:0] s1;
    assign s1 = {x[6:0], x[7]};
    wire [7:0] s2;
    assign s2 = {x[5:0], x[7:6]};
    wire [7:0] s3;
    assign s3 = {x[4:0], x[7:5]};
    wire [7:0] s4;
    assign s4 = {x[3:0], x[7:4]};
    assign y = x ^ s1 ^ s2 ^ s3 ^ s4 ^ 8'h63;
endmodule
"#;
    let sbox_bug_v = r#"
module aes_sbox_block(input wire [7:0] x, output wire [7:0] y);
    wire [7:0] s1;
    assign s1 = {x[6:0], x[7]};
    wire [7:0] s2;
    assign s2 = {x[5:0], x[7:6]};
    wire [7:0] s3;
    assign s3 = {x[4:0], x[7:5]};
    wire [7:0] s4;
    assign s4 = {x[3:0], x[7:4]};
    wire [7:0] base;
    assign base = x ^ s1 ^ s2 ^ s3 ^ s4 ^ 8'h63;
    assign y = (x == 8'h53) ? (base ^ 8'h08) : base;
endmodule
"#;
    let sb_spec = bitblast_rtl_module(&compile_verilog_to_rtl_ir(sbox_spec_v).unwrap().0).unwrap();
    let sb_bug = bitblast_rtl_module(&compile_verilog_to_rtl_ir(sbox_bug_v).unwrap().0).unwrap();
    let sb_rep = cdcl_cec_aigs(&sb_spec, &sb_bug, CdclConfig::default()).unwrap();
    match sb_rep.verdict {
        CdclCecVerdict::NonEquivalent(cex) => {
            assert!(cex.verified_by_resimulation);
            assert_ne!(cex.spec_bit, cex.impl_bit);
            assert_eq!(cex.failing_bit, 3);
        }
        other => panic!(
            "expected AES S-box single-gate bug counterexample, got {:?}",
            other
        ),
    }
}

fn build_fifo_ts(inject_overflow_bug: bool) -> TransitionSystem {
    // 4-entry FIFO tracked by 3-bit occupancy counter `count` (valid range 0..=4).
    // Inputs: `push` (1b), `pop` (1b).
    // Guards: do_push = push & (count < 4) [unless bug injected], do_pop = pop & (count > 0).
    let mut ts = TransitionSystem::new(if inject_overflow_bug {
        "fifo4_buggy"
    } else {
        "fifo4_safe"
    });
    let push = ts.add_input("push", 1);
    let pop = ts.add_input("pop", 1);
    let count = ts.add_state("count", 3);

    let c0 = ts.bv_const(3, 0);
    let c1 = ts.bv_const(3, 1);
    let c4 = ts.bv_const(3, 4);

    let not_full = ts.ult(count, c4);
    let not_empty = ts.ugt(count, c0);
    let do_push = if inject_overflow_bug {
        push // BUG: missing full guard!
    } else {
        ts.and(push, not_full)
    };
    let do_pop = ts.and(pop, not_empty);

    let not_pop = ts.not(do_pop);
    let not_push = ts.not(do_push);
    let inc_only = ts.and(do_push, not_pop);
    let dec_only = ts.and(do_pop, not_push);

    let count_plus_1 = ts.add(count, c1);
    let count_minus_1 = ts.sub(count, c1);
    let after_dec = ts.ite(dec_only, count_minus_1, count);
    let next_count = ts.ite(inc_only, count_plus_1, after_dec);

    ts.set_init(count, c0).unwrap();
    ts.set_next(count, next_count).unwrap();

    // Safety properties:
    // 1. No overflow: count <= 4
    let no_overflow = ts.ule(count, c4);
    // 2. No underflow: !(do_pop && count == 0)
    let is_zero = ts.bv_eq(count, c0);
    let underflow = ts.and(do_pop, is_zero);
    let no_underflow = ts.not(underflow);

    ts.add_property("fifo_no_overflow", no_overflow).unwrap();
    ts.add_property("fifo_no_underflow", no_underflow).unwrap();
    ts
}

#[test]
fn v3_039_oracle3_fifo_no_overflow_underflow_kinduction_and_btor2_smt2_parity() {
    // 1. Safe FIFO: proven unbounded via k-induction with DRAT verification
    let safe_fifo = build_fifo_ts(false);
    let kind_rep = run_k_induction(
        &safe_fifo,
        4,
        true,
        CdclConfig {
            record_drat: true,
            ..CdclConfig::default()
        },
    )
    .expect("k-induction on safe FIFO must succeed");
    assert!(
        matches!(
            kind_rep.verdict,
            FormalVerdict::Proven {
                induction_k: 1,
                drat_verified: true
            }
        ),
        "safe FIFO must be proven by k-induction with DRAT, got {:?}",
        kind_rep.verdict
    );

    // 2. Buggy FIFO (missing full guard): BMC finds minimal 5-cycle overflow counterexample
    let buggy_fifo = build_fifo_ts(true);
    let bmc_rep = run_bmc(&buggy_fifo, 8, CdclConfig::default()).expect("BMC on buggy FIFO");
    match bmc_rep.verdict {
        FormalVerdict::Counterexample(cex) => {
            assert_eq!(cex.property_name, "fifo_no_overflow");
            assert_eq!(cex.failing_cycle, 5);
            assert!(cex.verified_by_resimulation);
            assert_eq!(cex.cycles[5].states["count"], 5);
        }
        other => panic!("expected 5-cycle overflow counterexample, got {:?}", other),
    }

    // 3. BTOR2 & SMT-LIB2 QF_BV round-trip parity
    let btor2_txt = export_btor2(&safe_fifo);
    let parsed_safe = parse_btor2(&btor2_txt).expect("BTOR2 parse must succeed");
    let kind_rt = run_k_induction(&parsed_safe, 3, true, CdclConfig::default()).unwrap();
    assert!(matches!(kind_rt.verdict, FormalVerdict::Proven { .. }));

    let smt_buggy = export_smt2_bmc(&buggy_fifo, 5);
    assert!(matches!(
        solve_smt2_qfbv(&smt_buggy, CdclConfig::default()).unwrap(),
        Smt2SolveResult::Sat { .. }
    ));
    let smt_safe = export_smt2_bmc(&safe_fifo, 5);
    assert!(matches!(
        solve_smt2_qfbv(&smt_safe, CdclConfig::default()).unwrap(),
        Smt2SolveResult::Unsat { .. }
    ));
}

#[test]
fn v3_039_oracle4_drat_tamper_refusal_and_fail_closed_budget_exhaustion() {
    // 1. Valid UNSAT PHP(4,3) DRAT proof passes; tampered DRAT proof fails closed
    let mut php43 = Vec::new();
    for p in 0..4usize {
        php43.push((0..3usize).map(|h| Lit::pos((p * 3 + h) as u32)).collect());
    }
    for h in 0..3usize {
        for p1 in 0..4usize {
            for p2 in (p1 + 1)..4usize {
                php43.push(vec![
                    Lit::neg((p1 * 3 + h) as u32),
                    Lit::neg((p2 * 3 + h) as u32),
                ]);
            }
        }
    }
    let res = solve_cnf(
        12,
        &php43,
        CdclConfig {
            record_drat: true,
            ..CdclConfig::default()
        },
    )
    .unwrap();
    let proof = match res {
        CdclSatResult::Unsat {
            drat_proof: Some(p),
            ..
        } => p,
        other => panic!("expected UNSAT with DRAT proof, got {:?}", other),
    };
    assert!(verify_drat_proof(&php43, &proof).is_ok());

    // Tampered proof claiming empty clause directly without valid RUP/RAT steps must fail closed
    let bogus = DratProof {
        steps: vec![DratStep::Add(vec![])],
    };
    assert!(verify_drat_proof(&php43, &bogus).is_err());

    // 2. Tight conflict budget on PHP(6,5) returns UnknownBudgetExhausted (never falsely UNSAT/PROVEN)
    let mut php65 = Vec::new();
    for p in 0..6usize {
        php65.push((0..5usize).map(|h| Lit::pos((p * 5 + h) as u32)).collect());
    }
    for h in 0..5usize {
        for p1 in 0..6usize {
            for p2 in (p1 + 1)..6usize {
                php65.push(vec![
                    Lit::neg((p1 * 5 + h) as u32),
                    Lit::neg((p2 * 5 + h) as u32),
                ]);
            }
        }
    }
    let tight = solve_cnf(
        30,
        &php65,
        CdclConfig {
            max_conflicts: 3,
            ..CdclConfig::default()
        },
    )
    .unwrap();
    assert!(matches!(
        tight,
        CdclSatResult::UnknownBudgetExhausted { .. }
    ));
}
