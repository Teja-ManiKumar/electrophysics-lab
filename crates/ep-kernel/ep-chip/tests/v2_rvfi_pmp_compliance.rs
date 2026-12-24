//! TODO V2-3.1 — RVFI Formal Retirement Trace, PMP Enforcement, and Automated
//! RV32IM ISA Compliance + Lockstep Differential Harness Tests.

use ep_chip::isa::encode;
use ep_chip::{
    run_lockstep_differential, run_rv32im_compliance_suite, verify_rvfi_invariants, CpuIsa,
    PmpAccessKind, PmpEntry, PmpUnit, PrivilegeMode,
};

#[test]
fn v2_3_1_full_rv32im_isa_compliance_and_lockstep_differential_passes() {
    let report = run_rv32im_compliance_suite(Some("all")).expect("compliance suite must run");
    assert_eq!(report.suites_run, 7);
    assert_eq!(
        report.suites_passed, 7,
        "all 7 RV32IM compliance suites must pass: {:?}",
        report.results
    );
    assert!(report.all_passed);
    assert!(
        report.total_instructions_verified >= 70,
        "expected >= 70 retired instructions verified in lockstep"
    );
    for res in &report.results {
        assert!(
            res.rvfi_invariants_ok,
            "RVFI invariants failed on {}",
            res.suite_name
        );
    }
}

#[test]
fn v2_3_1_pmp_enforces_tor_na4_napot_csr_roundtrip_and_locked_m_mode_faults() {
    // 1. Verify reserved W=1, R=0 fails closed
    assert!(PmpEntry::tor(0x100, false, true, false, false).is_err());
    assert!(PmpEntry::napot(0x100, 64, false, true, false, false).is_err());

    // 2. CSR byte round-trip
    let e = PmpEntry::napot(0x200, 64, true, false, true, true).unwrap();
    let decoded = PmpEntry::from_csr(e.to_cfg_byte(), e.pmpaddr).unwrap();
    assert_eq!(e, decoded);

    // 3. Configure TOR [0..0x100) RX, NA4 [0x100..0x104) RW, NAPOT [0x200..0x240) R-only LOCKED
    let mut pmp = PmpUnit::new();
    pmp.set_entry(0, PmpEntry::tor(0x100, true, false, true, false).unwrap())
        .unwrap();
    pmp.set_entry(1, PmpEntry::na4(0x100, true, true, false, false).unwrap())
        .unwrap();
    pmp.set_entry(
        2,
        PmpEntry::napot(0x200, 64, true, false, false, true).unwrap(),
    )
    .unwrap();

    // Locked entry cannot be modified after locking
    assert!(pmp.set_entry(2, PmpEntry::off()).is_err());

    // U-mode checks:
    assert!(pmp
        .check_access(0x00, 4, PmpAccessKind::Execute, PrivilegeMode::User)
        .is_ok());
    assert!(pmp
        .check_access(0x00, 4, PmpAccessKind::Store, PrivilegeMode::User)
        .is_err());
    assert!(pmp
        .check_access(0x100, 4, PmpAccessKind::Store, PrivilegeMode::User)
        .is_ok());
    // Boundary crossing NA4 [0x100..0x104) -> byte 0x104 is unmatched -> U-mode denies!
    assert!(pmp
        .check_access(0x102, 4, PmpAccessKind::Load, PrivilegeMode::User)
        .is_err());
    // Unmatched region 0x300 -> U-mode fails closed, M-mode allows
    assert!(pmp
        .check_access(0x300, 4, PmpAccessKind::Load, PrivilegeMode::User)
        .is_err());
    assert!(pmp
        .check_access(0x300, 4, PmpAccessKind::Load, PrivilegeMode::Machine)
        .is_ok());

    // M-mode STILL enforces locked (L=1) region 2!
    assert!(pmp
        .check_access(0x200, 4, PmpAccessKind::Load, PrivilegeMode::Machine)
        .is_ok());
    assert!(pmp
        .check_access(0x200, 4, PmpAccessKind::Store, PrivilegeMode::Machine)
        .is_err());
    assert!(pmp
        .check_access(0x200, 4, PmpAccessKind::Execute, PrivilegeMode::Machine)
        .is_err());

    // Execute a program in M-mode that tries to store into locked region 2 -> MUST trap!
    let prog = vec![
        encode::op_imm(0, 1, 0, 0x200),
        encode::op_imm(0, 2, 0, 0x77),
        encode::s_type(0, 2, 1, 2, 0x23), // store to locked R-only region -> M-mode trap
        encode::ebreak(),
    ];
    let (rep, recs) = run_lockstep_differential(
        "m_mode_locked_pmp",
        &prog,
        1024,
        0,
        0,
        CpuIsa::Rv32im,
        PrivilegeMode::Machine,
        pmp,
        32,
    )
    .unwrap();
    assert!(rep.passed);
    assert!(rep.trapped);
    assert_eq!(recs.len(), 3);
    assert!(recs[2].trap && recs[2].halt);
    assert!(verify_rvfi_invariants(&recs).is_ok());
}

#[test]
fn v2_3_1_rvfi_trace_records_exact_byte_lane_masks_and_pc_chaining() {
    let prog = vec![
        encode::op_imm(0, 1, 0, 0x100),
        encode::op_imm(0, 2, 0, 0xAB),
        encode::s_type(1, 2, 1, 0, 0x23), // sb x2, 1(x1) -> mem_addr=0x100, wmask=0b0010, wdata=0x0000AB00
        encode::i_type(1, 1, 4, 3, 0x03), // lbu x3, 1(x1) -> mem_addr=0x100, rmask=0b0010, rdata=0x0000AB00
        encode::ebreak(),
    ];
    let (rep, recs) = run_lockstep_differential(
        "rvfi_byte_lanes",
        &prog,
        1024,
        0,
        0,
        CpuIsa::Rv32im,
        PrivilegeMode::Machine,
        PmpUnit::new(),
        32,
    )
    .unwrap();
    assert!(rep.passed && !rep.trapped);
    assert_eq!(recs[2].mem_addr, 0x100);
    assert_eq!(recs[2].mem_wmask, 0b0010);
    assert_eq!(recs[2].mem_wdata, 0x0000_AB00);
    assert_eq!(recs[3].mem_addr, 0x100);
    assert_eq!(recs[3].mem_rmask, 0b0010);
    assert_eq!(recs[3].mem_rdata, 0x0000_AB00);
    assert_eq!(recs[3].rd_addr, 3);
    assert_eq!(recs[3].rd_wdata, 0xAB);
    assert!(verify_rvfi_invariants(&recs).is_ok());
}
