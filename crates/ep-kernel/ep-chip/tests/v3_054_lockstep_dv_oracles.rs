//! TODO V3-054 — Lockstep RVFI 100,000+ Instruction Campaign, Functional Coverage
//! (>= 95%), 6/6 Mutant Kill Suite & Deterministic Replay Oracles.

use ep_chip::{run_lockstep_dv_campaign, run_mutant_kill_suite, LockstepDvConfig};

#[test]
fn v3_054_oracle1_100k_lockstep_campaign_and_coverage() {
    let cfg = LockstepDvConfig {
        seed: 0x0540_2026_1230,
        target_instructions: 100_000,
        mutant: None,
        trace_window_len: 16,
    };
    let r1 = run_lockstep_dv_campaign(&cfg).expect("100k lockstep");
    let r2 = run_lockstep_dv_campaign(&cfg).expect("deterministic replay");
    assert_eq!(r1.retired_instructions, 100_000);
    assert_eq!(r1.mismatches, 0);
    assert!(r1.divergence.is_none());
    assert_eq!(r1.deterministic_digest, r2.deterministic_digest);
    assert!(
        r1.coverage.overall_coverage_pct >= 95.0,
        "coverage {:.2}% < 95%",
        r1.coverage.overall_coverage_pct
    );
    assert_eq!(r1.coverage.opcode_bins_hit, r1.coverage.opcode_bins_total);
    assert_eq!(r1.coverage.csr_bins_hit, r1.coverage.csr_bins_total);
    assert_eq!(r1.coverage.pmp_bins_hit, r1.coverage.pmp_bins_total);
    assert_eq!(
        r1.coverage.trap_cross_bins_hit,
        r1.coverage.trap_cross_bins_total
    );
    assert!(r1.cache_evictions > 0);
    assert!(r1.ptw_walks > 0);
    assert!(r1.tlb_flushes > 0);
    assert!(r1.timer_irqs > 0);
    println!(
        "V3-054 Oracle1: retired={} mismatches={} cov={:.2}%({}/{}) op={}/{} csr={}/{} pmp={}/{} trap={}/{} evict={} ptw={} flushes={} irqs={}",
        r1.retired_instructions,
        r1.mismatches,
        r1.coverage.overall_coverage_pct,
        r1.coverage.covered_bins,
        r1.coverage.total_bins,
        r1.coverage.opcode_bins_hit,
        r1.coverage.opcode_bins_total,
        r1.coverage.csr_bins_hit,
        r1.coverage.csr_bins_total,
        r1.coverage.pmp_bins_hit,
        r1.coverage.pmp_bins_total,
        r1.coverage.trap_cross_bins_hit,
        r1.coverage.trap_cross_bins_total,
        r1.cache_evictions,
        r1.ptw_walks,
        r1.tlb_flushes,
        r1.timer_irqs
    );
}

#[test]
fn v3_054_oracle2_six_mutant_kill_rate_100_pct() {
    let suite = run_mutant_kill_suite(0x0540_2026_1230).unwrap();
    assert_eq!(suite.total_mutants, 6);
    assert_eq!(suite.killed_mutants, 6, "details={:?}", suite.details);
    for &(kind, killed, ref field, order, trace_len) in &suite.details {
        assert!(
            killed && !field.is_empty() && trace_len > 0,
            "{kind:?} order={order}"
        );
    }
    println!(
        "V3-054 Oracle2: mutants_killed={}/{} ({:.1}%) details={:?}",
        suite.killed_mutants, suite.total_mutants, suite.kill_rate_pct, suite.details
    );
}

#[test]
fn v3_054_oracle3_fail_closed_zero_target() {
    assert!(run_lockstep_dv_campaign(&LockstepDvConfig {
        target_instructions: 0,
        ..Default::default()
    })
    .is_err());
    assert!(run_lockstep_dv_campaign(&LockstepDvConfig {
        trace_window_len: 0,
        ..Default::default()
    })
    .is_err());
}
