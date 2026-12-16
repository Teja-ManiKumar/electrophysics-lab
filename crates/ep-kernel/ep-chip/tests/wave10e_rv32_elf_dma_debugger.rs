//! Wave 10E (#186) — RV32IM ELF32 + DWARF C-Source Debugger & Cycle-Accurate
//! DMA / Timer / Interrupt / UART / SPI / I2C Co-Simulation Tests.

use ep_chip::{
    Rv32DebugStopReason, Rv32ElfDebugger, IRQ_BIT_DMA, IRQ_BIT_I2C, IRQ_BIT_SPI, IRQ_BIT_TIMER,
    IRQ_BIT_UART, RV32_MMIO_DMA_CTRL, RV32_MMIO_DMA_DST, RV32_MMIO_DMA_LEN, RV32_MMIO_DMA_SRC,
    RV32_MMIO_I2C_ADDR, RV32_MMIO_I2C_TX, RV32_MMIO_IRQ_ENABLE, RV32_MMIO_SPI_TX,
    RV32_MMIO_TIM_CMP, RV32_MMIO_UART_TX,
};
use ep_core::{build_minimal_elf32_with_dwarf, ElfArch};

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
fn ebreak() -> u32 {
    0x0010_0073
}

#[test]
fn wave10e_rv32_elf_dwarf_dma_watchpoint_and_peripherals_cosim() {
    // 64 KiB RAM at base 0x0000_0000 -> MMIO window at 0x0000_F000.
    // x1 = 0x0000_F000 (MMIO base)
    // x2 = 0x0000_1000 (DMA src buffer)
    // x3 = 0x0000_2000 (DMA dst buffer — watched by hardware watchpoint!)
    let words: Vec<u32> = vec![
        lui(1, 0xF),                           // 0x00: x1 = 0xF000 (line 20)
        lui(2, 0x1),                           // 0x04: x2 = 0x1000
        lui(3, 0x2),                           // 0x08: x3 = 0x2000
        addi(4, 0, 0x1F),                      // 0x0C: enable all 5 IRQ bits (line 21)
        sw(1, 4, RV32_MMIO_IRQ_ENABLE as i32), // 0x10
        addi(5, 0, 12),                        // 0x14: TIM_CMP = 12 cycles (line 22)
        sw(1, 5, RV32_MMIO_TIM_CMP as i32),    // 0x18
        addi(6, 0, b'O' as i32),               // 0x1C: UART 'O' (line 23)
        sw(1, 6, RV32_MMIO_UART_TX as i32),    // 0x20
        addi(6, 0, b'K' as i32),               // 0x24: UART 'K'
        sw(1, 6, RV32_MMIO_UART_TX as i32),    // 0x28
        addi(7, 0, 0xA5),                      // 0x2C: SPI TX 0xA5 (line 24)
        sw(1, 7, RV32_MMIO_SPI_TX as i32),     // 0x30
        addi(8, 0, 0x48),                      // 0x34: I2C slave 0x48 (line 25)
        sw(1, 8, RV32_MMIO_I2C_ADDR as i32),   // 0x38
        addi(9, 0, 0x01),                      // 0x3C: I2C TX 0x01
        sw(1, 9, RV32_MMIO_I2C_TX as i32),     // 0x40
        addi(10, 0, 0x5A),                     // 0x44: write 0x5A to DMA src[0] (line 26)
        sw(2, 10, 0),                          // 0x48
        sw(1, 2, RV32_MMIO_DMA_SRC as i32),    // 0x4C: configure DMA src/dst/len (line 27)
        sw(1, 3, RV32_MMIO_DMA_DST as i32),    // 0x50
        addi(11, 0, 4),                        // 0x54: 4-byte DMA burst
        sw(1, 11, RV32_MMIO_DMA_LEN as i32),   // 0x58
        addi(12, 0, 1),                        // 0x5C: trigger DMA_CTRL=1 (line 28)
        sw(1, 12, RV32_MMIO_DMA_CTRL as i32),  // 0x60
        addi(0, 0, 0),                         // 0x64: NOP (let SPI + Timer finish) (line 29)
        addi(0, 0, 0),                         // 0x68
        addi(0, 0, 0),                         // 0x6C
        addi(0, 0, 0),                         // 0x70
        addi(0, 0, 0),                         // 0x74
        ebreak(),                              // 0x78: halt (line 30)
    ];

    let mut code = Vec::with_capacity(words.len() * 4);
    for w in words {
        code.extend_from_slice(&w.to_le_bytes());
    }

    let elf = build_minimal_elf32_with_dwarf(
        ElfArch::Riscv32,
        0x0000,
        0x0000,
        &code,
        &[
            ("main", 0x0000, code.len() as u32, (1 << 4) | 2),
            ("dma_dst_buf", 0x2000, 4, (1 << 4) | 1),
        ],
        "firmware/rv32_dma.c",
        &[
            (0x00, 20),
            (0x0C, 21),
            (0x14, 22),
            (0x1C, 23),
            (0x2C, 24),
            (0x34, 25),
            (0x44, 26),
            (0x4C, 27),
            (0x5C, 28),
            (0x64, 29),
            (0x78, 30),
        ],
    );

    let mut dbg = Rv32ElfDebugger::from_elf(&elf, 64 * 1024).expect("load RV32 ELF32");
    dbg.register_i2c_slave(0x48, &[0x3C]);
    dbg.add_watchpoint_symbol("wp_dma_dst", "dma_dst_buf")
        .expect("attach DMA watchpoint");

    // Step source line 20 -> 21
    let r1 = dbg.step_source_line(16).expect("step line 20->21");
    assert_eq!(r1.stop_reason, Rv32DebugStopReason::SourceLineChanged);
    assert_eq!(r1.location.line, Some(21));

    // Continue -> hardware watchpoint must trigger when DMA writes 0x5A into 0x2000!
    let r2 = dbg
        .continue_until_event(500)
        .expect("continue to DMA watchpoint");
    assert_eq!(r2.stop_reason, Rv32DebugStopReason::WatchpointHit);
    let hit = r2.watchpoint_hit.expect("DMA watchpoint hit");
    assert_eq!(hit.addr, 0x2000);
    assert_eq!(hit.new_value, 0x5A);
    assert_eq!(hit.source_agent, "dma");

    // Continue to EBREAK halt
    let r3 = dbg.continue_until_event(500).expect("continue to halt");
    assert_eq!(r3.stop_reason, Rv32DebugStopReason::HaltedOrTrap);
    assert_eq!(r3.uart_tx_utf8, "OK");
    assert_eq!(r3.spi_tx, vec![0xA5]);
    assert_eq!(r3.spi_rx, vec![0xA5]);
    assert_eq!(r3.i2c_tx, vec![(0x48, 0x01)]);
    assert_eq!(r3.i2c_rx, vec![(0x48, 0x3C)]);
    assert_eq!(r3.dma_bytes_transferred, 4);
    assert_eq!(
        r3.irq_pending,
        IRQ_BIT_TIMER | IRQ_BIT_DMA | IRQ_BIT_UART | IRQ_BIT_SPI | IRQ_BIT_I2C
    );
    assert!(
        r3.irq_events.len() >= 5,
        "expected all 5 peripheral IRQs logged"
    );
}
