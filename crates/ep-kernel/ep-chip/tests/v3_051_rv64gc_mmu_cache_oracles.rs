//! TODO V3-051 — RV32IMAC & RV64IMAFDC (`RV64GC`), Sv32/Sv39 MMU, Coherent MESI
//! L1/L2 Caches, BTB+Gshare Branch Predictor, CLINT/PLIC, ELF64+DWARF & GDB RSP64 Oracles.

use ep_chip::isa::{encode, encode64};
use ep_chip::{
    build_sv39_uart_boot_elf64, decode_u64_le_hex, encode_u64_le_hex, expand_rvc, frame_rsp_packet,
    nan_box_f32, parse_elf64, parse_rsp_packet, unbox_f32, CacheConfig, CoherentMesiCluster,
    CoreStepOutcome, GdbRspStub64, MesiState, MmuAccessKind, MmuTransCtx, MmuUnit, Plic,
    Pmp64Entry, Pmp64Unit, PmpAddrMode, PrivilegeMode, Rv64GcConfig, Rv64GcCore, RvXlen,
    CANONICAL_QNAN_F32, FFLAG_NV, FFLAG_NX,
};

fn load_words(core: &mut Rv64GcCore, addr: u64, words: &[u32]) {
    let mut bytes = Vec::with_capacity(words.len() * 4);
    for w in words {
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    core.load_bytes(addr, &bytes).unwrap();
}

#[test]
fn v3_051_oracle1_rv32imac_and_rv64imafdc_isa_atomics_rvc_fp_nanbox() {
    let base = 0x8000_0000u64;
    let cfg = Rv64GcConfig {
        xlen: RvXlen::Xlen64,
        ..Default::default()
    };
    let mut core = Rv64GcCore::new(cfg, base).unwrap();

    // 1. RV64I + M edge cases + ADDIW + LR/SC + AMO* + RVC + IEEE-754 F/D + NaN-boxing.
    let prog = vec![
        // x1 = physical 0x0000_0000_8000_1000 (zero-extend RV64 LUI sign-extension!)
        encode::u_lui(1, 0x80001),
        (32u32 << 20) | (1 << 15) | (1 << 12) | (1 << 7) | 0x13, // slli x1, x1, 32
        (32u32 << 20) | (1 << 15) | (5 << 12) | (1 << 7) | 0x13, // srli x1, x1, 32
        // x2 = 42; sd x2, 0(x1); lr.d x3, (x1); sc.d x4, x2+1, (x1) -> x4 == 0 (success)
        encode::op_imm(0, 2, 0, 42),
        encode::s_type(0, 2, 1, 3, 0x23), // sd x2, 0(x1)
        encode64::amo(0x02, false, false, 0, 1, 3, 3), // lr.d x3, (x1)
        encode::op_imm(0, 5, 2, 1),       // x5 = 43
        encode64::amo(0x03, false, false, 5, 1, 3, 4), // sc.d x4, x5, (x1) -> 0
        // Second LR.D invalidated by intervening store -> SC.D returns 1!
        encode64::amo(0x02, false, false, 0, 1, 3, 6), // lr.d x6, (x1)
        encode::s_type(0, 2, 1, 3, 0x23), // sd x2, 0(x1) invalidates reservation (mem = 42)
        encode64::amo(0x03, false, false, 5, 1, 3, 7), // sc.d x7, x5, (x1) -> 1
        // AMOADD.D / AMOMAX.D / AMOMIN.D / AMOSWAP.D / AMOXOR.D / AMOAND.D / AMOOR.D
        encode::op_imm(0, 8, 0, 10),
        encode64::amo(0x00, false, false, 8, 1, 3, 9), // amoadd.d x9 <- 42, mem <- 52
        encode64::amo(0x14, false, false, 2, 1, 3, 10), // amomax.d x10 <- 52, mem <- 52
        encode64::amo(0x10, false, false, 8, 1, 3, 11), // amomin.d x11 <- 52, mem <- 10
        // M-ext DIV by zero & signed MIN / -1
        encode::op_imm(0, 12, 0, -1),
        encode::op_imm(0, 13, 0, 0),
        encode::m_ext(4, 14, 12, 13), // DIV -1 / 0 == -1 (u64::MAX)
        encode::m_ext(6, 15, 12, 13), // REM -1 % 0 == -1
        // ADDIW sign-extension check: 0x7FFF_FFFF + 1 -> 0xFFFF_FFFF_8000_0000
        encode::u_lui(16, 0x80000),
        encode::op_imm(0, 16, 16, -1), // x16 = 0xFFFF_FFFF_7FFF_FFFF
        encode::i_type(1, 16, 0, 17, 0x1B), // addiw x17, x16, 1 -> 0xFFFF_FFFF_8000_0000
        // x0 permanently hardwired to 0
        encode::op_imm(0, 0, 0, 123),
        // F/D: FLW nan-boxes; unboxed f32 -> canonical qNaN; FADD.S 1.5 + 1.5 = 3.0
        encode::u_lui(18, 0x3FC00),        // 1.5f32
        encode64::fp_r(0x78, 0, 18, 0, 1), // fmv.w.x f1, x18 (NaN-boxed!)
        encode64::fp_r(0x78, 0, 18, 0, 2), // fmv.w.x f2, x18
        encode64::fp_r(0x00, 2, 1, 0, 3),  // fadd.s f3, f1, f2 = 3.0f32
        encode64::fp_r(0x70, 0, 3, 0, 19), // fmv.x.w x19, f3
        // Unbox check via fmv.d.x with non-NaN-boxed upper bits -> fadd.s yields qNaN!
        encode64::fp_r(0x79, 0, 18, 0, 4), // fmv.d.x f4, x18 (upper 32 != 0xFFFF_FFFF)
        encode64::fp_r(0x00, 2, 4, 0, 5),  // fadd.s f5, f4, f2 -> canonical qNaN!
        // Exact FDIV.S 1.0 / 3.0 sets NX flag
        encode::u_lui(20, 0x3F800), // 1.0f32
        encode::u_lui(21, 0x40400), // 3.0f32
        encode64::fp_r(0x78, 0, 20, 0, 6),
        encode64::fp_r(0x78, 0, 21, 0, 7),
        encode64::fp_r(0x0C, 7, 6, 1, 8), // fdiv.s f8, 1.0, 3.0 (RTZ)
        encode::ebreak(),
    ];
    load_words(&mut core, base, &prog);
    core.run_until_stop(200).unwrap();

    assert_eq!(core.x[0], 0);
    assert_eq!(core.x[3], 42);
    assert_eq!(core.x[4], 0, "uncontested SC.D must succeed (0)");
    assert_eq!(core.x[7], 1, "invalidated SC.D must fail (1)");
    assert_eq!((core.x[9], core.x[10], core.x[11]), (42, 52, 52));
    assert_eq!(core.x[14], u64::MAX);
    assert_eq!(core.x[15], u64::MAX);
    assert_eq!(core.x[17], 0xFFFF_FFFF_8000_0000u64);
    assert_eq!(core.x[19] as u32, 3.0f32.to_bits());
    assert_eq!(unbox_f32(core.f[5]), CANONICAL_QNAN_F32);
    assert_eq!(core.f[3] >> 32, 0xFFFF_FFFF, "FLW/FADD.S must NaN-box");
    assert_ne!((core.csrs.fcsr as u8) & FFLAG_NX, 0, "1/3 must raise NX");
    assert_eq!(nan_box_f32(0x1234_5678), 0xFFFF_FFFF_1234_5678);

    // 2. FCVT invalid NaN -> NV flag check.
    let mut cfg_f = Rv64GcConfig::default();
    let mut cf = Rv64GcCore::new(cfg_f.clone(), base).unwrap();
    cf.f[1] = nan_box_f32(CANONICAL_QNAN_F32);
    load_words(
        &mut cf,
        base,
        &[
            encode64::fp_r(0x60, 0, 1, 0, 10), // fcvt.w.s x10, f1
            encode::ebreak(),
        ],
    );
    cf.run_until_stop(10).unwrap();
    assert_eq!(cf.x[10] as i32, i32::MAX);
    assert_ne!((cf.csrs.fcsr as u8) & FFLAG_NV, 0);

    // 3. RV32IMAC 16-bit RVC compressed instruction execution (pc += 2).
    cfg_f.xlen = RvXlen::Xlen32;
    let mut c32 = Rv64GcCore::new(cfg_f, base).unwrap();
    let mut cbytes = Vec::new();
    for hw in [
        encode64::c_li(10, 7),   // x10 = 7
        encode64::c_addi(10, 5), // x10 = 12
        encode64::c_mv(11, 10),  // x11 = 12
        encode64::c_add(11, 10), // x11 = 24
        encode64::c_nop(),
        encode64::c_ebreak(),
    ] {
        cbytes.extend_from_slice(&hw.to_le_bytes());
    }
    assert!(expand_rvc(encode64::c_ebreak(), 32).is_some());
    assert!(
        expand_rvc(0x0000, 32).is_none(),
        "reserved C.ADDI4SPN=0 illegal"
    );
    c32.load_bytes(base, &cbytes).unwrap();
    c32.run_until_stop(20).unwrap();
    assert_eq!((c32.x[10], c32.x[11]), (12, 24));
    assert_eq!(
        c32.pc,
        base + 10,
        "each RVC instruction advances PC by 2 bytes"
    );
    println!("V3-051 Oracle1: RV64IMAFDC(LR/SC/AMO/M/ADDIW/F/D/NaN-box)+RV32IMAC(RVC)=PASS");
}

#[test]
fn v3_051_oracle2_sv32_sv39_mmu_pmp_mesi_bpred_clint_plic() {
    // 1. Sv32 2-level page walk + 4 MiB superpage + SFENCE.VMA + read-only write page fault.
    let mut ram32 = vec![0u8; 0x10_0000];
    let pt1 = 0x1000usize;
    let pt0 = 0x2000usize;
    let write_u32 =
        |buf: &mut [u8], off: usize, v: u32| buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
    // PT1[0] -> PT0 (V=1).
    write_u32(&mut ram32, pt1, ((0x2000u32 >> 12) << 10) | 1);
    // PT0[1] (VA 0x1000) -> PA 0x5000 (V|R|A|D, read-only!).
    write_u32(
        &mut ram32,
        pt0 + 4,
        ((0x5000u32 >> 12) << 10) | 1 | 2 | 64 | 128,
    );
    // PT1[1] (VA 0x0040_0000) -> 4 MiB superpage PA 0x0040_0000 (V|R|W|A|D).
    write_u32(
        &mut ram32,
        pt1 + 4,
        ((0x0040_0000u32 >> 12) << 10) | 1 | 2 | 4 | 64 | 128,
    );
    let mut mmu = MmuUnit::new(8).unwrap();
    let mut pmp = Pmp64Unit::new();
    // Configure region 0 NAPOT RWX (OpenSBI-equivalent) so S-mode PTW/loads are permitted.
    pmp.set_entry(
        0,
        Pmp64Entry {
            mode: PmpAddrMode::Napot,
            r: true,
            w: true,
            x: true,
            locked: false,
            pmpaddr: (1u64 << 54) - 1,
        },
    )
    .unwrap();
    let satp32 = (1u64 << 31) | ((pt1 as u64) >> 12);
    let pa = mmu
        .translate(
            MmuTransCtx {
                vaddr: 0x1020,
                access_size: 4,
                kind: MmuAccessKind::Load,
                eff_mode: PrivilegeMode::Supervisor,
                satp: satp32,
                xlen: 32,
                sum: false,
                mxr: false,
                pmp: &pmp,
            },
            |p, _, _| {
                Ok(
                    u32::from_le_bytes(ram32[p as usize..p as usize + 4].try_into().unwrap())
                        as u64,
                )
            },
        )
        .unwrap();
    assert_eq!(pa, 0x5020);
    // Store to read-only page MUST raise StorePageFault.
    let ro_err = mmu.translate(
        MmuTransCtx {
            vaddr: 0x1020,
            access_size: 4,
            kind: MmuAccessKind::Store,
            eff_mode: PrivilegeMode::Supervisor,
            satp: satp32,
            xlen: 32,
            sum: false,
            mxr: false,
            pmp: &pmp,
        },
        |p, _, _| {
            Ok(u32::from_le_bytes(ram32[p as usize..p as usize + 4].try_into().unwrap()) as u64)
        },
    );
    assert!(ro_err.is_err());
    // 4 MiB superpage hit.
    let sp = mmu
        .translate(
            MmuTransCtx {
                vaddr: 0x0041_2340,
                access_size: 4,
                kind: MmuAccessKind::Load,
                eff_mode: PrivilegeMode::Supervisor,
                satp: satp32,
                xlen: 32,
                sum: false,
                mxr: false,
                pmp: &pmp,
            },
            |p, _, _| {
                Ok(
                    u32::from_le_bytes(ram32[p as usize..p as usize + 4].try_into().unwrap())
                        as u64,
                )
            },
        )
        .unwrap();
    assert_eq!(sp, 0x0041_2340);
    assert!(mmu.stats.superpage_hits >= 1);
    // Non-canonical Sv39 VA must fail closed.
    let bad_va = mmu.translate(
        MmuTransCtx {
            vaddr: 0x0001_0000_0000_0000,
            access_size: 8,
            kind: MmuAccessKind::Load,
            eff_mode: PrivilegeMode::Supervisor,
            satp: 8u64 << 60,
            xlen: 64,
            sum: false,
            mxr: false,
            pmp: &pmp,
        },
        |_, _, _| Ok(0),
    );
    assert!(bad_va.is_err());
    mmu.sfence_vma(None, None);
    assert_eq!(mmu.stats.tlb_flushes, 1);

    // 2. Two-core MESI coherence invalidation & downgrade.
    let l1 = CacheConfig {
        sets: 4,
        ways: 2,
        line_bytes: 64,
    };
    let l2 = CacheConfig {
        sets: 16,
        ways: 4,
        line_bytes: 64,
    };
    let mut cluster = CoherentMesiCluster::new(l1, l2).unwrap();
    cluster.access(0, 0x1000, false).unwrap();
    assert_eq!(cluster.core0_l1d.line_state(0x1000), MesiState::Exclusive);
    cluster.access(1, 0x1000, false).unwrap();
    assert_eq!(cluster.core0_l1d.line_state(0x1000), MesiState::Shared);
    assert_eq!(cluster.core1_l1d.line_state(0x1000), MesiState::Shared);
    cluster.access(0, 0x1000, true).unwrap();
    assert_eq!(cluster.core0_l1d.line_state(0x1000), MesiState::Modified);
    assert_eq!(cluster.core1_l1d.line_state(0x1000), MesiState::Invalid);
    assert_eq!(cluster.core1_l1d.stats.coherence_invalidations, 1);

    // 3. Branch predictor accuracy > 85% on a tight loop.
    let base = 0x8000_0000u64;
    let mut core = Rv64GcCore::new(Rv64GcConfig::default(), base).unwrap();
    load_words(
        &mut core,
        base,
        &[
            encode::op_imm(0, 1, 0, 100),      // x1 = 100
            encode::op_imm(0, 1, 1, -1),       // loop: x1 -= 1
            encode::b_type(-4, 0, 1, 1, 0x63), // bne x1, x0, loop
            encode::ebreak(),
        ],
    );
    core.run_until_stop(500).unwrap();
    let bp = core.bpred.stats();
    assert!(
        bp.accuracy_pct > 85.0,
        "BTB+Gshare accuracy {}% must exceed 85%",
        bp.accuracy_pct
    );

    // 4. PLIC priority claim/complete & PMP64 locked enforcement.
    let mut plic = Plic::new();
    plic.priority[3] = 2;
    plic.priority[7] = 5;
    plic.enable_s = (1 << 3) | (1 << 7);
    plic.raise_irq(3);
    plic.raise_irq(7);
    assert!(plic.s_ext_irq_pending());
    assert_eq!(plic.claim(true), 7, "higher priority IRQ 7 claimed first");
    assert_eq!(plic.claim(true), 3);
    plic.complete(true, 7);
    plic.complete(true, 3);
    assert!(!plic.s_ext_irq_pending());

    let mut pmp64 = Pmp64Unit::new();
    pmp64
        .set_entry(
            0,
            Pmp64Entry {
                mode: PmpAddrMode::Napot,
                r: true,
                w: false,
                x: false,
                locked: true,
                pmpaddr: (0x8000_0000 >> 2) | ((4096 >> 3) - 1),
            },
        )
        .unwrap();
    assert!(pmp64
        .check_access(
            0x8000_0010,
            4,
            ep_chip::PmpAccessKind::Store,
            PrivilegeMode::Machine
        )
        .is_err());

    println!(
        "V3-051 Oracle2: Sv32/Sv39+MESI(inv=1)+BPred({:.1}%)+PLIC+PMP64=PASS",
        bp.accuracy_pct
    );
}

#[test]
fn v3_051_oracle3_elf64_sv39_virtual_memory_uart_boot() {
    let banner = "EP_RV64GC_SV39_BOOT_OK!\n";
    let elf = build_sv39_uart_boot_elf64(banner).unwrap();
    let img = parse_elf64(&elf).unwrap();
    assert_eq!(img.dwarf_version, Some(4));
    assert_eq!(img.symbols.len(), 4);

    let mut core = Rv64GcCore::new(Rv64GcConfig::default(), img.entry_point).unwrap();
    for seg in &img.segments {
        core.load_bytes(seg.paddr, &seg.data).unwrap();
    }
    let steps = core.run_until_stop(5000).unwrap();
    assert!(
        core.halted,
        "ELF64 kernel must cleanly reach ebreak (pc=0x{:016x}, mode={:?}, x28={}, traps={:?})",
        core.pc, core.mode, core.x[28], core.trap_log
    );
    assert_eq!(core.x[28], 1, "CLINT timer IRQ handler must have fired");
    assert_eq!(core.uart_tx_utf8(), banner);
    let tel = core.telemetry();
    assert!(tel.mmu.ptw_walks >= 3, "must perform real Sv39 PTW walks");
    assert!(tel.mmu.superpage_hits >= 1);
    println!(
        "V3-051 Oracle3: ELF64_Sv39_boot steps={} ptw={} tlb_hits={} irq_timer={} uart={:?}",
        steps,
        tel.mmu.ptw_walks,
        tel.mmu.itlb_hits + tel.mmu.dtlb_hits,
        core.x[28],
        tel.uart_tx_utf8
    );
}

#[test]
fn v3_051_oracle4_gdb_rsp64_and_fail_closed_controls() {
    assert!(parse_elf64(b"BAD!").is_err());
    let mut bad_cfg = Rv64GcConfig::default();
    bad_cfg.l1d.ways = 0;
    assert!(Rv64GcCore::new(bad_cfg, 0x8000_0000).is_err());

    let mut core = Rv64GcCore::new(Rv64GcConfig::default(), 0x8000_0000).unwrap();
    load_words(
        &mut core,
        0x8000_0000,
        &[encode::op_imm(0, 10, 0, 99), encode::ebreak()],
    );
    let mut stub = GdbRspStub64::new(core);
    assert_eq!(
        parse_rsp_packet(&stub.handle_framed_packet(&frame_rsp_packet("s"))).unwrap(),
        "S05"
    );
    let pa_frame = stub.handle_framed_packet(&frame_rsp_packet("pa"));
    let pa = parse_rsp_packet(&pa_frame).unwrap();
    assert_eq!(decode_u64_le_hex(pa).unwrap(), 99);
    assert_eq!(encode_u64_le_hex(99), pa);
    assert!(matches!(
        stub.core.step(),
        CoreStepOutcome::Breakpoint { .. }
    ));
    println!("V3-051 Oracle4: ELF64_bad=REJECTED cache_ways0=REJECTED GDB_RSP64=PASS");
}
