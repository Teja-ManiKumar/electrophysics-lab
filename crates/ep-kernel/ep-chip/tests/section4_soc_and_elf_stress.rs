//! Section 4 (`TODO 4.1.1` & `TODO 4.1.2`):
//! 1. Heterogeneous custom SoC composer (CPU + GPU + NPU/TPU + L1/L2 cache + NoC + Memory)
//!    with unified area/power/thermal floorplan and `PhysicsBuildSuccessReport` scoring.
//! 2. `Rv32ElfDebugger` privilege isolation, exception/trap logging, periodic timer IRQs,
//!    and concurrent multi-peripheral MMIO + chained DMA stress suite.

use ep_chip::{
    compose_custom_soc, CustomSocSpec, HeterogeneousTileKind, Rv32DebugStopReason, Rv32ElfDebugger,
    Rv32PrivilegeMode, SocFabricLink, SocTileSpec, IRQ_BIT_DMA, IRQ_BIT_I2C, IRQ_BIT_SPI,
    IRQ_BIT_TIMER, IRQ_BIT_UART, MCAUSE_ECALL_M_MODE, MCAUSE_ECALL_U_MODE, MCAUSE_ILLEGAL_INSTR,
    MCAUSE_INTERRUPT_BIT, MCAUSE_MISALIGNED_ACCESS, MCAUSE_PRIV_MMIO_FAULT, RV32_MMIO_DMA_CTRL,
    RV32_MMIO_DMA_DST, RV32_MMIO_DMA_LEN, RV32_MMIO_DMA_SRC, RV32_MMIO_I2C_ADDR, RV32_MMIO_I2C_TX,
    RV32_MMIO_IRQ_ENABLE, RV32_MMIO_IRQ_PENDING, RV32_MMIO_PRIV_MODE, RV32_MMIO_SPI_TX,
    RV32_MMIO_TIM_CMP, RV32_MMIO_TIM_CTRL, RV32_MMIO_UART_TX,
};
use ep_core::{build_minimal_elf32_with_dwarf, ElfArch, FailureDomain, LabScope, ValidationTier};

fn build_nominal_heterogeneous_soc() -> CustomSocSpec {
    CustomSocSpec {
        name: "ep_hetero_soc_v1".into(),
        die_w_mm: 12.0,
        die_h_mm: 10.0,
        ambient_temp_c: 25.0,
        r_th_package_c_per_w: 0.45,
        r_th_spread_c_mm2_per_w: 4.5,
        lateral_coupling_mm: 2.5,
        tdp_budget_w: 32.0,
        dvfs_throttle_c: 125.0,
        thermal_runaway_c: 200.0,
        tiles: vec![
            SocTileSpec {
                id: "cpu_cluster0".into(),
                kind: HeterogeneousTileKind::CpuCore,
                x_mm: 0.5,
                y_mm: 0.5,
                w_mm: 3.5,
                h_mm: 3.0,
                vdd_v: 0.85,
                clock_ghz: 3.2,
                dynamic_power_w: 4.5,
                leakage_power_w: 0.16,
                sram_kb: 0,
                peak_gops: 256.0,
                noc_port_bw_gbps: 64.0,
            },
            SocTileSpec {
                id: "l1_cache_bank".into(),
                kind: HeterogeneousTileKind::L1Cache,
                x_mm: 4.2,
                y_mm: 0.5,
                w_mm: 1.8,
                h_mm: 3.0,
                vdd_v: 0.85,
                clock_ghz: 3.2,
                dynamic_power_w: 0.6,
                leakage_power_w: 0.06,
                sram_kb: 512,
                peak_gops: 0.0,
                noc_port_bw_gbps: 128.0,
            },
            SocTileSpec {
                id: "gpu_shader_array".into(),
                kind: HeterogeneousTileKind::GpuCompute,
                x_mm: 6.2,
                y_mm: 0.5,
                w_mm: 5.2,
                h_mm: 4.0,
                vdd_v: 0.85,
                clock_ghz: 2.0,
                dynamic_power_w: 6.8,
                leakage_power_w: 0.22,
                sram_kb: 0,
                peak_gops: 4_096.0,
                noc_port_bw_gbps: 192.0,
            },
            SocTileSpec {
                id: "npu_systolic_tile".into(),
                kind: HeterogeneousTileKind::NpuTpu,
                x_mm: 0.5,
                y_mm: 4.0,
                w_mm: 4.5,
                h_mm: 3.8,
                vdd_v: 0.80,
                clock_ghz: 1.6,
                dynamic_power_w: 4.2,
                leakage_power_w: 0.15,
                sram_kb: 0,
                peak_gops: 16_384.0,
                noc_port_bw_gbps: 256.0,
            },
            SocTileSpec {
                id: "l2_shared_sram".into(),
                kind: HeterogeneousTileKind::L2Cache,
                x_mm: 5.2,
                y_mm: 4.8,
                w_mm: 4.0,
                h_mm: 2.5,
                vdd_v: 0.85,
                clock_ghz: 2.4,
                dynamic_power_w: 1.2,
                leakage_power_w: 0.14,
                sram_kb: 8_192,
                peak_gops: 0.0,
                noc_port_bw_gbps: 256.0,
            },
            SocTileSpec {
                id: "noc_mesh_hub".into(),
                kind: HeterogeneousTileKind::NocRouter,
                x_mm: 9.4,
                y_mm: 4.8,
                w_mm: 2.0,
                h_mm: 2.5,
                vdd_v: 0.85,
                clock_ghz: 2.4,
                dynamic_power_w: 0.9,
                leakage_power_w: 0.04,
                sram_kb: 0,
                peak_gops: 0.0,
                noc_port_bw_gbps: 512.0,
            },
            SocTileSpec {
                id: "lpddr5_mc0".into(),
                kind: HeterogeneousTileKind::MemoryController,
                x_mm: 0.5,
                y_mm: 8.1,
                w_mm: 10.9,
                h_mm: 1.4,
                vdd_v: 0.85,
                clock_ghz: 1.6,
                dynamic_power_w: 1.6,
                leakage_power_w: 0.06,
                sram_kb: 0,
                peak_gops: 0.0,
                noc_port_bw_gbps: 102.4,
            },
        ],
        noc_links: vec![
            SocFabricLink {
                from_tile: "cpu_cluster0".into(),
                to_tile: "l1_cache_bank".into(),
                hops: 1,
                bandwidth_gbps: 128.0,
            },
            SocFabricLink {
                from_tile: "l1_cache_bank".into(),
                to_tile: "l2_shared_sram".into(),
                hops: 0,
                bandwidth_gbps: 128.0,
            },
            SocFabricLink {
                from_tile: "gpu_shader_array".into(),
                to_tile: "noc_mesh_hub".into(),
                hops: 0,
                bandwidth_gbps: 192.0,
            },
            SocFabricLink {
                from_tile: "npu_systolic_tile".into(),
                to_tile: "l2_shared_sram".into(),
                hops: 0,
                bandwidth_gbps: 256.0,
            },
            SocFabricLink {
                from_tile: "noc_mesh_hub".into(),
                to_tile: "lpddr5_mc0".into(),
                hops: 0,
                bandwidth_gbps: 102.4,
            },
        ],
        corners: Vec::new(),
    }
}

#[test]
fn todo_4_1_1_heterogeneous_soc_composer_floorplan_thermal_and_build_success() {
    // 1. Nominal well-balanced heterogeneous SoC passes all 3 PVT corners at 100% Build Success
    let spec = build_nominal_heterogeneous_soc();
    let rep = compose_custom_soc(&spec, 0x411).expect("compose nominal SoC");

    assert!(
        rep.floorplan_clean,
        "violations={:?}",
        rep.floorplan_violations
    );
    assert!((rep.die_area_mm2 - 120.0).abs() < 1e-9);
    assert!(rep.utilization_pct > 55.0 && rep.utilization_pct < 95.0);
    assert_eq!(rep.total_l1_cache_kb, 512);
    assert_eq!(rep.total_l2_cache_kb, 8_192);
    assert!((rep.total_peak_gops - (256.0 + 4_096.0 + 16_384.0)).abs() < 1e-6);
    assert_eq!(rep.noc_link_count, 5);
    assert!(rep.avg_noc_hops >= 1.0);
    assert_eq!(rep.corner_reports.len(), 3);
    assert!(
        rep.corner_reports[0].peak_tile_temp_c < rep.corner_reports[1].peak_tile_temp_c
            && rep.corner_reports[1].peak_tile_temp_c < rep.corner_reports[2].peak_tile_temp_c,
        "expected monotonic corner peak temp TT < Hot < FF_85C"
    );
    assert_eq!(rep.physics_build_success.lab_scope, LabScope::ChipsSoc);
    assert_eq!(
        rep.physics_build_success.validation_tier,
        ValidationTier::ModelPredictedPreHardware
    );
    assert!((rep.physics_build_success.predicted_build_success_pct - 100.0).abs() < 1e-9);

    // 2. Thermally overstressed SoC (4x GPU + NPU power density) triggers DVFS & runaway failures
    let mut hot_spec = build_nominal_heterogeneous_soc();
    hot_spec.name = "ep_hot_runaway_soc".into();
    hot_spec.r_th_package_c_per_w = 0.75;
    hot_spec.tiles[2].dynamic_power_w = 45.0; // GPU hotspot
    hot_spec.tiles[2].leakage_power_w = 4.0;
    hot_spec.tiles[3].dynamic_power_w = 35.0; // NPU hotspot
    let hot_rep = compose_custom_soc(&hot_spec, 0x412).expect("compose hot SoC");
    assert!(
        hot_rep.worst_peak_temp_c >= 200.0,
        "peak={:.1} C",
        hot_rep.worst_peak_temp_c
    );
    assert!(hot_rep.physics_build_success.predicted_build_success_pct < 100.0);
    assert!(hot_rep
        .physics_build_success
        .dominant_failure_modes
        .iter()
        .any(|m| m.domain == FailureDomain::ChipSocDvfsThermalViolation));
    assert!(hot_rep
        .physics_build_success
        .dominant_failure_modes
        .iter()
        .any(|m| m.domain == FailureDomain::SiliconThermalRunaway));

    // 3. Overlapping tile floorplan fails DRC/LVS domain and scores 0% Build Success
    let mut overlap_spec = build_nominal_heterogeneous_soc();
    overlap_spec.tiles[1].x_mm = 2.0; // overlaps cpu_cluster0 [0.5..4.0]
    let ov_rep = compose_custom_soc(&overlap_spec, 0x413).expect("compose overlapping SoC");
    assert!(!ov_rep.floorplan_clean);
    assert!((ov_rep.physics_build_success.predicted_build_success_pct - 0.0).abs() < 1e-9);
    assert!(ov_rep
        .physics_build_success
        .dominant_failure_modes
        .iter()
        .any(|m| m.domain == FailureDomain::SiliconDrcLvsViolation));

    // 4. Hostile inputs (unknown NoC link tile, NaN power) fail closed
    let mut bad_link = build_nominal_heterogeneous_soc();
    bad_link.noc_links[0].to_tile = "ghost_tile".into();
    assert!(compose_custom_soc(&bad_link, 1).is_err());

    let mut bad_nan = build_nominal_heterogeneous_soc();
    bad_nan.tiles[0].dynamic_power_w = f64::NAN;
    assert!(compose_custom_soc(&bad_nan, 1).is_err());
}

// ============================================================================
// TODO 4.1.2: RV32 ELF Debugger Privilege, Exception, Timer & MMIO Stress Tests
// ============================================================================

fn lui(rd: u32, imm20: u32) -> u32 {
    ((imm20 & 0xF_FFFF) << 12) | ((rd & 0x1F) << 7) | 0x37
}
fn addi(rd: u32, rs1: u32, imm12: i32) -> u32 {
    (((imm12 as u32) & 0xFFF) << 20) | ((rs1 & 0x1F) << 15) | ((rd & 0x1F) << 7) | 0x13
}
fn sw(rs1: u32, rs2: u32, imm12: i32) -> u32 {
    let imm = (imm12 as u32) & 0xFFF;
    ((imm >> 5) << 25)
        | ((rs2 & 0x1F) << 20)
        | ((rs1 & 0x1F) << 15)
        | (0x2 << 12)
        | ((imm & 0x1F) << 7)
        | 0x23
}
fn bne(rs1: u32, rs2: u32, offset_bytes: i32) -> u32 {
    let imm = offset_bytes as u32;
    let b12 = (imm >> 12) & 1;
    let b11 = (imm >> 11) & 1;
    let b10_5 = (imm >> 5) & 0x3F;
    let b4_1 = (imm >> 1) & 0xF;
    (b12 << 31)
        | (b10_5 << 25)
        | ((rs2 & 0x1F) << 20)
        | ((rs1 & 0x1F) << 15)
        | (0x1 << 12)
        | (b4_1 << 8)
        | (b11 << 7)
        | 0x63
}
fn ecall() -> u32 {
    0x0000_0073
}
fn ebreak() -> u32 {
    0x0010_0073
}
fn csrrw_mstatus() -> u32 {
    // csrrw x0, mstatus (0x300), x0 -> rejected as illegal CSR by bounded RV32IM
    (0x300 << 20) | (0x1 << 12) | 0x73
}

fn make_rv32_elf(words: &[u32], syms: &[(&str, u32, u32, u8)]) -> Vec<u8> {
    let mut code = Vec::with_capacity(words.len() * 4);
    for &w in words {
        code.extend_from_slice(&w.to_le_bytes());
    }
    build_minimal_elf32_with_dwarf(
        ElfArch::Riscv32,
        0x0000,
        0x0000,
        &code,
        syms,
        "firmware/section4_stress.c",
        &[(0x00, 10), (0x10, 11)],
    )
}

#[test]
fn todo_4_1_2_rv32_privilege_isolation_exceptions_and_periodic_timer_irqs() {
    // 1. Machine drops to User mode, then attempts privileged IRQ_ENABLE write -> trapped fail-closed!
    let priv_words = vec![
        lui(1, 0xF),      // x1 = 0xF000 (MMIO base)
        addi(2, 0, 0x05), // IRQ_ENABLE = 0x05 in Machine mode (allowed)
        sw(1, 2, RV32_MMIO_IRQ_ENABLE as i32),
        addi(3, 0, 0), // drop privilege to User (0)
        sw(1, 3, RV32_MMIO_PRIV_MODE as i32),
        addi(4, 0, 0x1F), // unauthorized User write to IRQ_ENABLE -> FAULT!
        sw(1, 4, RV32_MMIO_IRQ_ENABLE as i32),
        ebreak(),
    ];
    let elf = make_rv32_elf(
        &priv_words,
        &[("main", 0, (priv_words.len() * 4) as u32, 0x12)],
    );
    let mut dbg = Rv32ElfDebugger::from_elf(&elf, 64 * 1024).expect("load priv ELF");
    let rep = dbg.continue_until_event(200).expect("run priv test");
    assert_eq!(rep.stop_reason, Rv32DebugStopReason::HaltedOrTrap);
    assert_eq!(rep.privilege_mode, Rv32PrivilegeMode::User);
    assert_eq!(rep.mmio_fault_count, 1);
    assert_eq!(
        dbg.irq_enable, 0x05,
        "privileged IRQ_ENABLE must remain unmodified"
    );
    assert!(rep
        .exception_log
        .iter()
        .any(|e| !e.is_interrupt && e.mcause == MCAUSE_PRIV_MMIO_FAULT));

    // 2. ECALL in User mode (mcause=8) vs Machine mode (mcause=11), illegal CSR (mcause=2), misaligned SW (mcause=6)
    let ecall_elf = make_rv32_elf(&[ecall()], &[("main", 0, 4, 0x12)]);
    let mut dbg_u = Rv32ElfDebugger::from_elf(&ecall_elf, 64 * 1024).expect("ecall U");
    dbg_u.set_privilege_mode(Rv32PrivilegeMode::User);
    let ru = dbg_u.continue_until_event(20).expect("run ecall U");
    assert_eq!(ru.stop_reason, Rv32DebugStopReason::HaltedOrTrap);
    assert_eq!(ru.exception_log.last().unwrap().mcause, MCAUSE_ECALL_U_MODE);

    let mut dbg_m = Rv32ElfDebugger::from_elf(&ecall_elf, 64 * 1024).expect("ecall M");
    let rm = dbg_m.continue_until_event(20).expect("run ecall M");
    assert_eq!(rm.exception_log.last().unwrap().mcause, MCAUSE_ECALL_M_MODE);

    let csr_elf = make_rv32_elf(&[csrrw_mstatus()], &[("main", 0, 4, 0x12)]);
    let mut dbg_csr = Rv32ElfDebugger::from_elf(&csr_elf, 64 * 1024).expect("csr");
    let rcsr = dbg_csr.continue_until_event(20).expect("run illegal csr");
    assert_eq!(rcsr.stop_reason, Rv32DebugStopReason::HaltedOrTrap);
    assert_eq!(
        rcsr.exception_log.last().unwrap().mcause,
        MCAUSE_ILLEGAL_INSTR
    );

    let mis_elf = make_rv32_elf(&[addi(1, 0, 0x101), sw(1, 1, 0)], &[("main", 0, 8, 0x12)]);
    let mut dbg_mis = Rv32ElfDebugger::from_elf(&mis_elf, 64 * 1024).expect("misaligned");
    let rmis = dbg_mis.continue_until_event(20).expect("run misaligned");
    assert_eq!(rmis.stop_reason, Rv32DebugStopReason::HaltedOrTrap);
    assert_eq!(
        rmis.exception_log.last().unwrap().mcause,
        MCAUSE_MISALIGNED_ACCESS
    );

    // 3. Periodic auto-reload timer fires >= 4 timer IRQs and clears pending via W1C
    let timer_words = vec![
        lui(1, 0xF),                           // 0x00: MMIO base
        addi(2, 0, IRQ_BIT_TIMER as i32),      // 0x04: enable timer IRQ
        sw(1, 2, RV32_MMIO_IRQ_ENABLE as i32), // 0x08
        addi(3, 0, 8),                         // 0x0C: period = 8 cycles
        sw(1, 3, RV32_MMIO_TIM_CMP as i32),    // 0x10
        addi(4, 0, 3),                         // 0x14: auto-reload (bit0) + reset cnt (bit1)
        sw(1, 4, RV32_MMIO_TIM_CTRL as i32),   // 0x18
        addi(5, 0, 20),                        // 0x1C: loop counter = 20 iterations (~40+ cycles)
        // loop @ 0x20:
        addi(5, 5, -1),                         // 0x20
        bne(5, 0, -4),                          // 0x24 -> 0x20
        sw(1, 0, RV32_MMIO_TIM_CMP as i32),     // 0x28: disable timer before W1C
        sw(1, 2, RV32_MMIO_IRQ_PENDING as i32), // 0x2C: write-1-to-clear timer IRQ
        ebreak(),                               // 0x2C
    ];
    let t_elf = make_rv32_elf(
        &timer_words,
        &[("main", 0, (timer_words.len() * 4) as u32, 0x12)],
    );
    let mut dbg_t = Rv32ElfDebugger::from_elf(&t_elf, 64 * 1024).expect("timer elf");
    let rt = dbg_t.continue_until_event(500).expect("run periodic timer");
    assert_eq!(rt.stop_reason, Rv32DebugStopReason::HaltedOrTrap);
    let timer_irqs = rt
        .irq_events
        .iter()
        .filter(|e| e.irq_bit == IRQ_BIT_TIMER)
        .count();
    assert!(
        timer_irqs >= 4,
        "expected >= 4 periodic timer IRQs, got {timer_irqs}"
    );
    assert_eq!(
        rt.irq_pending & IRQ_BIT_TIMER,
        0,
        "W1C must clear timer IRQ pending bit"
    );
    assert!(rt
        .exception_log
        .iter()
        .any(|e| e.is_interrupt && e.mcause == (MCAUSE_INTERRUPT_BIT | IRQ_BIT_TIMER)));
}

#[test]
fn todo_4_1_2_rv32_multi_peripheral_mmio_and_chained_dma_stress() {
    // Concurrent stress: 16 UART bytes + 8 SPI full-duplex transfers + 2 I2C slaves (4 bytes each)
    // + 2 chained 32-byte DMA bursts (64 bytes total) + periodic timer IRQs + watchpoint on DMA dst2.
    let mut w: Vec<u32> = vec![
        lui(1, 0xF),      // x1 = 0xF000 MMIO
        lui(2, 0x1),      // x2 = 0x1000 DMA src
        lui(3, 0x2),      // x3 = 0x2000 DMA dst1
        lui(4, 0x3),      // x4 = 0x3000 DMA dst2 (watched)
        addi(5, 0, 0x1F), // enable all 5 IRQs
        sw(1, 5, RV32_MMIO_IRQ_ENABLE as i32),
        addi(6, 0, 25), // periodic timer every 25 cycles
        sw(1, 6, RV32_MMIO_TIM_CMP as i32),
        addi(7, 0, 3), // auto-reload + reset
        sw(1, 7, RV32_MMIO_TIM_CTRL as i32),
    ];

    // Fill 32 bytes (8 words) in DMA src [0x1000..0x1020] with deterministic pattern 0x10..0x80
    for idx in 0..8i32 {
        w.push(addi(8, 0, (idx + 1) * 0x11));
        w.push(sw(2, 8, idx * 4));
    }

    // Launch DMA burst #1 (32 bytes: 0x1000 -> 0x2000) while CPU concurrently pounds UART/SPI/I2C!
    w.push(sw(1, 2, RV32_MMIO_DMA_SRC as i32));
    w.push(sw(1, 3, RV32_MMIO_DMA_DST as i32));
    w.push(addi(9, 0, 32));
    w.push(sw(1, 9, RV32_MMIO_DMA_LEN as i32));
    w.push(addi(10, 0, 1));
    w.push(sw(1, 10, RV32_MMIO_DMA_CTRL as i32));

    // Stream 16 UART bytes ("STRESS_MMIO_OK!!")
    for &b in b"STRESS_MMIO_OK!!" {
        w.push(addi(11, 0, b as i32));
        w.push(sw(1, 11, RV32_MMIO_UART_TX as i32));
    }

    // Stream 8 SPI transfers (wait 8 NOP cycles between transfers so each completes cleanly)
    for idx in 0..8u8 {
        w.push(addi(12, 0, (0xA0 + idx) as i32));
        w.push(sw(1, 12, RV32_MMIO_SPI_TX as i32));
        for _ in 0..8 {
            w.push(addi(0, 0, 0));
        }
    }

    // Multi-slave I2C transactions: 4 bytes to 0x48 and 4 bytes to 0x50
    w.push(addi(13, 0, 0x48));
    w.push(sw(1, 13, RV32_MMIO_I2C_ADDR as i32));
    for idx in 0..4i32 {
        w.push(addi(14, 0, 0x10 + idx));
        w.push(sw(1, 14, RV32_MMIO_I2C_TX as i32));
    }
    w.push(addi(13, 0, 0x50));
    w.push(sw(1, 13, RV32_MMIO_I2C_ADDR as i32));
    for idx in 0..4i32 {
        w.push(addi(14, 0, 0x20 + idx));
        w.push(sw(1, 14, RV32_MMIO_I2C_TX as i32));
    }

    // Launch chained DMA burst #2 (32 bytes: 0x2000 -> 0x3000, triggers watchpoint on 0x3000!)
    w.push(sw(1, 3, RV32_MMIO_DMA_SRC as i32));
    w.push(sw(1, 4, RV32_MMIO_DMA_DST as i32));
    w.push(addi(9, 0, 32));
    w.push(sw(1, 9, RV32_MMIO_DMA_LEN as i32));
    w.push(addi(10, 0, 1));
    w.push(sw(1, 10, RV32_MMIO_DMA_CTRL as i32));
    for _ in 0..16 {
        w.push(addi(0, 0, 0));
    }
    w.push(ebreak());

    let elf = make_rv32_elf(
        &w,
        &[
            ("main", 0, (w.len() * 4) as u32, 0x12),
            ("dma_dst2", 0x3000, 32, 0x11),
        ],
    );
    let mut dbg = Rv32ElfDebugger::from_elf(&elf, 64 * 1024).expect("load stress ELF");
    dbg.queue_spi_slave_rx(&[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]);
    dbg.register_i2c_slave(0x48, &[0xC1, 0xC2, 0xC3, 0xC4]);
    dbg.register_i2c_slave(0x50, &[0xD1, 0xD2, 0xD3, 0xD4]);
    dbg.add_watchpoint_symbol("wp_dst2", "dma_dst2")
        .expect("watch dst2");

    let r_wp = dbg
        .continue_until_event(2_000)
        .expect("run to DMA2 watchpoint");
    assert_eq!(r_wp.stop_reason, Rv32DebugStopReason::WatchpointHit);
    let hit = r_wp.watchpoint_hit.expect("watchpoint hit");
    assert_eq!(hit.addr, 0x3000);
    assert_eq!(hit.source_agent, "dma");
    assert_eq!(hit.new_value, 0x11);

    let mut dma_wp_hits = 1usize;
    let r_end = loop {
        let rep = dbg.continue_until_event(2_000).expect("continue to EBREAK");
        if rep.stop_reason == Rv32DebugStopReason::WatchpointHit {
            let h = rep.watchpoint_hit.expect("subsequent DMA watchpoint hit");
            assert_eq!(h.source_agent, "dma");
            assert!(
                (0x3000..0x3020).contains(&h.addr),
                "unexpected wp addr 0x{:X}",
                h.addr
            );
            dma_wp_hits += 1;
            assert!(dma_wp_hits <= 16, "too many DMA watchpoint hits");
            continue;
        }
        break rep;
    };
    assert!(
        dma_wp_hits >= 2,
        "expected multi-beat DMA watchpoint hits, got {dma_wp_hits}"
    );
    assert_eq!(r_end.stop_reason, Rv32DebugStopReason::HaltedOrTrap);
    assert_eq!(r_end.uart_tx_utf8, "STRESS_MMIO_OK!!");
    assert_eq!(
        r_end.spi_tx,
        vec![0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7]
    );
    assert_eq!(
        r_end.spi_rx,
        vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]
    );
    assert_eq!(r_end.i2c_tx.len(), 8);
    assert_eq!(
        r_end.i2c_rx,
        vec![
            (0x48, 0xC1),
            (0x48, 0xC2),
            (0x48, 0xC3),
            (0x48, 0xC4),
            (0x50, 0xD1),
            (0x50, 0xD2),
            (0x50, 0xD3),
            (0x50, 0xD4),
        ]
    );
    assert_eq!(r_end.dma_bytes_transferred, 64);
    assert_eq!(
        r_end.irq_pending,
        IRQ_BIT_TIMER | IRQ_BIT_DMA | IRQ_BIT_UART | IRQ_BIT_SPI | IRQ_BIT_I2C
    );
    assert_eq!(r_end.mmio_fault_count, 0);

    // Verify full 32-byte chained DMA payload reached 0x3000 bit-for-bit
    let dst2_bytes = dbg.read_ram(0x3000, 32);
    let src_bytes = dbg.read_ram(0x1000, 32);
    assert_eq!(dst2_bytes, src_bytes);
}
