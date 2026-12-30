//! Wave 10E (#186) — Native RV32IM ELF32 + DWARF Source-Level Debugger &
//! Cycle-Accurate DMA / Timer / Interrupt / UART / SPI / I2C Co-Simulator.
//!
//! Loads real `EM_RISCV` ELF32 binaries into [`Cpu`], maps a cycle-accurate peripheral
//! and DMA control page at the top of RAM (`mmio_base = base + mem_size - 0x1000`),
//! supports C-source-line stepping, `file:line` & symbol breakpoints, and hardware
//! watchpoints triggered by both CPU stores and active DMA bursts.

#![forbid(unsafe_code)]

use crate::cpu::{Cpu, CpuIsa, StepOutcome, Trap};
use ep_core::{parse_elf32, Elf32Image, ElfArch};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const RV32_MMIO_UART_TX: u32 = 0x00;
pub const RV32_MMIO_SPI_TX: u32 = 0x10;
pub const RV32_MMIO_SPI_RX: u32 = 0x14;
pub const RV32_MMIO_SPI_STATUS: u32 = 0x18;
pub const RV32_MMIO_I2C_ADDR: u32 = 0x20;
pub const RV32_MMIO_I2C_TX: u32 = 0x24;
pub const RV32_MMIO_I2C_RX: u32 = 0x28;
pub const RV32_MMIO_TIM_CMP: u32 = 0x30;
pub const RV32_MMIO_TIM_CNT: u32 = 0x34;
pub const RV32_MMIO_TIM_CTRL: u32 = 0x38;
pub const RV32_MMIO_DMA_SRC: u32 = 0x40;
pub const RV32_MMIO_DMA_DST: u32 = 0x44;
pub const RV32_MMIO_DMA_LEN: u32 = 0x48;
pub const RV32_MMIO_DMA_CTRL: u32 = 0x4C;
pub const RV32_MMIO_DMA_STATUS: u32 = 0x50;
pub const RV32_MMIO_IRQ_ENABLE: u32 = 0x60;
pub const RV32_MMIO_IRQ_PENDING: u32 = 0x64;
pub const RV32_MMIO_PRIV_MODE: u32 = 0x70;
pub const RV32_MMIO_MCAUSE: u32 = 0x78;
pub const RV32_MMIO_MEPC: u32 = 0x7C;

pub const MCAUSE_ILLEGAL_INSTR: u32 = 2;
pub const MCAUSE_BREAKPOINT: u32 = 3;
pub const MCAUSE_MISALIGNED_ACCESS: u32 = 6;
pub const MCAUSE_ECALL_U_MODE: u32 = 8;
pub const MCAUSE_ECALL_M_MODE: u32 = 11;
pub const MCAUSE_PRIV_MMIO_FAULT: u32 = 13;
pub const MCAUSE_INTERRUPT_BIT: u32 = 1 << 31;

pub const IRQ_BIT_TIMER: u32 = 1 << 0;
pub const IRQ_BIT_DMA: u32 = 1 << 1;
pub const IRQ_BIT_UART: u32 = 1 << 2;
pub const IRQ_BIT_SPI: u32 = 1 << 3;
pub const IRQ_BIT_I2C: u32 = 1 << 4;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rv32SourceLocation {
    pub pc: u32,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub function: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rv32Watchpoint {
    pub id: String,
    pub addr: u32,
    pub len: u32,
    pub symbol: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rv32WatchpointHit {
    pub id: String,
    pub addr: u32,
    pub old_value: u8,
    pub new_value: u8,
    pub pc: u32,
    pub cycle: u64,
    pub source_agent: String,
    pub symbol: Option<String>,
    pub file: Option<String>,
    pub line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rv32IrqEvent {
    pub kind: String,
    pub irq_bit: u32,
    pub cycle: u64,
    pub pc: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rv32PrivilegeMode {
    User = 0,
    Machine = 3,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rv32ExceptionRecord {
    pub is_interrupt: bool,
    pub mcause: u32,
    pub mepc: u32,
    pub cycle: u64,
    pub privilege_at_entry: Rv32PrivilegeMode,
    pub detail: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rv32DebugStopReason {
    InstructionStepped,
    SourceLineChanged,
    BreakpointHit,
    WatchpointHit,
    HaltedOrTrap,
    CycleBudgetExhausted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rv32DebugStepReport {
    pub stop_reason: Rv32DebugStopReason,
    pub location: Rv32SourceLocation,
    pub cycles: u64,
    pub retired: u64,
    pub mmio_base: u32,
    pub regs: Vec<u32>,
    pub watchpoint_hit: Option<Rv32WatchpointHit>,
    pub uart_tx_utf8: String,
    pub spi_tx: Vec<u8>,
    pub spi_rx: Vec<u8>,
    pub i2c_tx: Vec<(u8, u8)>,
    pub i2c_rx: Vec<(u8, u8)>,
    pub dma_bytes_transferred: u64,
    pub irq_pending: u32,
    pub irq_events: Vec<Rv32IrqEvent>,
    pub privilege_mode: Rv32PrivilegeMode,
    pub last_trap: Option<Trap>,
    pub exception_log: Vec<Rv32ExceptionRecord>,
    pub mmio_fault_count: u64,
}

#[derive(Debug, Clone, Default)]
struct DmaChannelState {
    active: bool,
    src: u32,
    dst: u32,
    remaining: u32,
    bytes_transferred: u64,
}

pub struct Rv32ElfDebugger {
    pub cpu: Cpu,
    pub image: Elf32Image,
    pub mmio_base: u32,
    pub cycles: u64,
    pub retired: u64,
    pub breakpoints: BTreeSet<u32>,
    pub watchpoints: Vec<Rv32Watchpoint>,
    pub watchpoint_hits: Vec<Rv32WatchpointHit>,
    pub uart_tx: Vec<u8>,
    pub spi_tx: Vec<u8>,
    pub spi_rx: Vec<u8>,
    pub spi_loopback: bool,
    pub spi_slave_rx: VecDeque<u8>,
    pub spi_cycles_remaining: u64,
    pub spi_pending_rx: Option<u8>,
    pub i2c_tx: Vec<(u8, u8)>,
    pub i2c_rx: Vec<(u8, u8)>,
    pub i2c_slave_rx: BTreeMap<u8, VecDeque<u8>>,
    pub timer_cmp: u32,
    pub timer_cnt: u32,
    pub timer_auto_reload: bool,
    pub irq_enable: u32,
    pub irq_pending: u32,
    pub irq_events: Vec<Rv32IrqEvent>,
    pub privilege_mode: Rv32PrivilegeMode,
    pub last_trap: Option<Trap>,
    pub exception_log: Vec<Rv32ExceptionRecord>,
    pub mmio_fault_count: u64,
    dma: DmaChannelState,
}

impl Rv32ElfDebugger {
    pub fn from_elf(elf_bytes: &[u8], ram_bytes: usize) -> Result<Self, String> {
        let image = parse_elf32(elf_bytes)?;
        if image.arch != ElfArch::Riscv32 {
            return Err(format!(
                "expected EM_RISCV ELF32 binary, got {:?}",
                image.arch
            ));
        }
        let ram_len = ram_bytes.max(64 * 1024);
        let base = image
            .segments
            .iter()
            .filter(|s| s.memsz > 0)
            .map(|s| s.vaddr)
            .min()
            .unwrap_or(0)
            & !3;

        let mut flat = vec![0u8; ram_len];
        for seg in &image.segments {
            let span = (seg.memsz as usize).max(seg.data.len());
            if span == 0 {
                continue;
            }
            let rel = seg
                .vaddr
                .checked_sub(base)
                .ok_or("RV32 ELF segment vaddr below base")? as usize;
            let end = rel
                .checked_add(span)
                .filter(|&e| e <= ram_len.saturating_sub(0x1000))
                .ok_or_else(|| {
                    format!(
                        "RV32 ELF segment at 0x{:08X} ({span} bytes) overlaps MMIO window or exceeds RAM",
                        seg.vaddr
                    )
                })?;
            if !seg.data.is_empty() {
                flat[rel..rel + seg.data.len()].copy_from_slice(&seg.data);
            }
            debug_assert!(end <= ram_len);
        }

        let words: Vec<u32> = flat
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect();
        let entry = if image.entry_point >= base
            && ((image.entry_point - base) as usize) < ram_len.saturating_sub(0x1000)
        {
            image.entry_point
        } else {
            base
        };

        let cpu = Cpu::new(&words, ram_len, base, entry, 256, CpuIsa::Rv32im)
            .map_err(|e| e.to_string())?;
        let mmio_base = base.wrapping_add((ram_len - 0x1000) as u32);

        Ok(Self {
            cpu,
            image,
            mmio_base,
            cycles: 0,
            retired: 0,
            breakpoints: BTreeSet::new(),
            watchpoints: Vec::new(),
            watchpoint_hits: Vec::new(),
            uart_tx: Vec::new(),
            spi_tx: Vec::new(),
            spi_rx: Vec::new(),
            spi_loopback: true,
            spi_slave_rx: VecDeque::new(),
            spi_cycles_remaining: 0,
            spi_pending_rx: None,
            i2c_tx: Vec::new(),
            i2c_rx: Vec::new(),
            i2c_slave_rx: BTreeMap::new(),
            timer_cmp: 0,
            timer_cnt: 0,
            timer_auto_reload: false,
            irq_enable: 0,
            irq_pending: 0,
            irq_events: Vec::new(),
            privilege_mode: Rv32PrivilegeMode::Machine,
            last_trap: None,
            exception_log: Vec::new(),
            mmio_fault_count: 0,
            dma: DmaChannelState::default(),
        })
    }

    pub fn register_i2c_slave(&mut self, addr_7bit: u8, rx_bytes: &[u8]) {
        self.i2c_slave_rx
            .insert(addr_7bit & 0x7F, rx_bytes.iter().copied().collect());
    }

    pub fn set_privilege_mode(&mut self, mode: Rv32PrivilegeMode) {
        self.privilege_mode = mode;
        self.write_mmio_word(RV32_MMIO_PRIV_MODE, mode as u32);
    }

    pub fn queue_spi_slave_rx(&mut self, rx_bytes: &[u8]) {
        self.spi_loopback = false;
        self.spi_slave_rx.extend(rx_bytes.iter().copied());
    }

    pub fn add_breakpoint_addr(&mut self, pc: u32) {
        self.breakpoints.insert(pc);
    }

    pub fn add_breakpoint_line(&mut self, file_suffix: &str, line: u32) -> Result<u32, String> {
        let addr = self
            .image
            .resolve_line_address(file_suffix, line)
            .ok_or_else(|| format!("no DWARF line mapping for '{file_suffix}:{line}'"))?;
        self.breakpoints.insert(addr);
        Ok(addr)
    }

    pub fn add_breakpoint_symbol(&mut self, symbol: &str) -> Result<u32, String> {
        let sym = self
            .image
            .resolve_symbol(symbol)
            .ok_or_else(|| format!("ELF symbol '{symbol}' not found"))?;
        self.breakpoints.insert(sym.address);
        Ok(sym.address)
    }

    pub fn add_watchpoint_addr(&mut self, id: impl Into<String>, addr: u32, len: u32) {
        self.watchpoints.push(Rv32Watchpoint {
            id: id.into(),
            addr,
            len: len.max(1),
            symbol: None,
        });
    }

    pub fn add_watchpoint_symbol(
        &mut self,
        id: impl Into<String>,
        symbol: &str,
    ) -> Result<u32, String> {
        let sym = self
            .image
            .resolve_symbol(symbol)
            .ok_or_else(|| format!("ELF symbol '{symbol}' not found"))?;
        self.watchpoints.push(Rv32Watchpoint {
            id: id.into(),
            addr: sym.address,
            len: sym.size.clamp(1, 64),
            symbol: Some(symbol.to_string()),
        });
        Ok(sym.address)
    }

    pub fn current_location(&self) -> Rv32SourceLocation {
        let pc = self.cpu.pc();
        let loc = self.image.resolve_source(pc);
        Rv32SourceLocation {
            pc,
            file: loc.map(|e| e.file.clone()),
            line: loc.map(|e| e.line),
            column: loc.map(|e| e.column),
            function: self.image.resolve_function_at(pc).map(ToString::to_string),
        }
    }

    pub fn read_ram(&self, addr: u32, len: usize) -> Vec<u8> {
        let base = self.cpu.base();
        let mem = self.cpu.mem();
        let Some(rel) = addr.checked_sub(base) else {
            return Vec::new();
        };
        let start = rel as usize;
        let end = start.saturating_add(len).min(mem.len());
        if start >= end {
            Vec::new()
        } else {
            mem[start..end].to_vec()
        }
    }

    fn write_mmio_word(&mut self, offset: u32, val: u32) {
        let addr = self.mmio_base.wrapping_add(offset);
        let base = self.cpu.base();
        let mem = self.cpu.mem_mut();
        if let Some(rel) = addr.checked_sub(base) {
            let idx = rel as usize;
            if idx + 4 <= mem.len() {
                mem[idx..idx + 4].copy_from_slice(&val.to_le_bytes());
            }
        }
    }

    fn read_mmio_word(&self, offset: u32) -> u32 {
        let bytes = self.read_ram(self.mmio_base.wrapping_add(offset), 4);
        if bytes.len() == 4 {
            u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        } else {
            0
        }
    }

    fn raise_irq(&mut self, bit: u32, kind: &str, pc: u32) {
        self.irq_pending |= bit;
        self.write_mmio_word(RV32_MMIO_IRQ_PENDING, self.irq_pending);
        if (self.irq_enable & bit) != 0 {
            self.irq_events.push(Rv32IrqEvent {
                kind: kind.to_string(),
                irq_bit: bit,
                cycle: self.cycles,
                pc,
            });
            let mcause = MCAUSE_INTERRUPT_BIT | bit;
            self.write_mmio_word(RV32_MMIO_MCAUSE, mcause);
            self.write_mmio_word(RV32_MMIO_MEPC, pc);
            self.exception_log.push(Rv32ExceptionRecord {
                is_interrupt: true,
                mcause,
                mepc: pc,
                cycle: self.cycles,
                privilege_at_entry: self.privilege_mode,
                detail: format!("IRQ:{kind}"),
            });
        }
    }

    fn handle_mmio_store(&mut self, addr: u32, val: u32, pc: u32) -> bool {
        if addr < self.mmio_base {
            return false;
        }
        let off = addr - self.mmio_base;
        let is_privileged_reg = matches!(
            off,
            RV32_MMIO_TIM_CMP
                | RV32_MMIO_TIM_CTRL
                | RV32_MMIO_DMA_SRC
                | RV32_MMIO_DMA_DST
                | RV32_MMIO_DMA_LEN
                | RV32_MMIO_DMA_CTRL
                | RV32_MMIO_IRQ_ENABLE
                | RV32_MMIO_IRQ_PENDING
                | RV32_MMIO_PRIV_MODE
        );
        if self.privilege_mode == Rv32PrivilegeMode::User && is_privileged_reg {
            // Fail-closed privilege enforcement: restore MMIO backing word to prevent silent write
            match off {
                RV32_MMIO_IRQ_ENABLE => self.write_mmio_word(RV32_MMIO_IRQ_ENABLE, self.irq_enable),
                RV32_MMIO_IRQ_PENDING => {
                    self.write_mmio_word(RV32_MMIO_IRQ_PENDING, self.irq_pending)
                }
                RV32_MMIO_TIM_CMP => self.write_mmio_word(RV32_MMIO_TIM_CMP, self.timer_cmp),
                RV32_MMIO_PRIV_MODE => {
                    self.write_mmio_word(RV32_MMIO_PRIV_MODE, self.privilege_mode as u32)
                }
                _ => {}
            }
            self.mmio_fault_count += 1;
            self.write_mmio_word(RV32_MMIO_MCAUSE, MCAUSE_PRIV_MMIO_FAULT);
            self.write_mmio_word(RV32_MMIO_MEPC, pc);
            let detail = format!("user-mode write denied to privileged MMIO offset 0x{off:02X}");
            self.last_trap = Some(Trap {
                pc,
                instruction: None,
                cause: "privilege-mmio-fault".to_string(),
                detail: detail.clone(),
            });
            self.exception_log.push(Rv32ExceptionRecord {
                is_interrupt: false,
                mcause: MCAUSE_PRIV_MMIO_FAULT,
                mepc: pc,
                cycle: self.cycles,
                privilege_at_entry: Rv32PrivilegeMode::User,
                detail,
            });
            return true;
        }
        match off {
            RV32_MMIO_UART_TX => {
                self.uart_tx.push((val & 0xFF) as u8);
                self.raise_irq(IRQ_BIT_UART, "UART_TX", pc);
            }
            RV32_MMIO_SPI_TX => {
                let tx = (val & 0xFF) as u8;
                self.spi_tx.push(tx);
                let rx = if let Some(b) = self.spi_slave_rx.pop_front() {
                    b
                } else if self.spi_loopback {
                    tx
                } else {
                    0xFF
                };
                self.spi_cycles_remaining = 8;
                self.spi_pending_rx = Some(rx);
                self.write_mmio_word(RV32_MMIO_SPI_STATUS, 1); // BUSY
            }
            RV32_MMIO_I2C_TX => {
                let slave_addr = (self.read_mmio_word(RV32_MMIO_I2C_ADDR) & 0x7F) as u8;
                let tx = (val & 0xFF) as u8;
                self.i2c_tx.push((slave_addr, tx));
                let rx = self
                    .i2c_slave_rx
                    .get_mut(&slave_addr)
                    .and_then(|q| q.pop_front())
                    .unwrap_or(0xFF);
                self.i2c_rx.push((slave_addr, rx));
                self.write_mmio_word(RV32_MMIO_I2C_RX, rx as u32);
                self.raise_irq(IRQ_BIT_I2C, "I2C_DONE", pc);
            }
            RV32_MMIO_TIM_CMP => {
                self.timer_cmp = val;
            }
            RV32_MMIO_TIM_CTRL => {
                self.timer_auto_reload = (val & 1) != 0;
                if (val & 2) != 0 {
                    self.timer_cnt = 0;
                    self.write_mmio_word(RV32_MMIO_TIM_CNT, 0);
                }
            }
            RV32_MMIO_PRIV_MODE => {
                self.privilege_mode = if (val & 3) == 0 {
                    Rv32PrivilegeMode::User
                } else {
                    Rv32PrivilegeMode::Machine
                };
            }
            RV32_MMIO_DMA_CTRL => {
                if (val & 1) != 0 {
                    let src = self.read_mmio_word(RV32_MMIO_DMA_SRC);
                    let dst = self.read_mmio_word(RV32_MMIO_DMA_DST);
                    let len = self.read_mmio_word(RV32_MMIO_DMA_LEN);
                    if len > 0 {
                        self.dma.active = true;
                        self.dma.src = src;
                        self.dma.dst = dst;
                        self.dma.remaining = len;
                        self.write_mmio_word(RV32_MMIO_DMA_STATUS, 1); // BUSY
                    }
                }
            }
            RV32_MMIO_IRQ_ENABLE => {
                self.irq_enable = val;
            }
            RV32_MMIO_IRQ_PENDING => {
                // Write-1-to-clear pending IRQ bits.
                self.irq_pending &= !val;
                self.write_mmio_word(RV32_MMIO_IRQ_PENDING, self.irq_pending);
            }
            _ => {}
        }
        false
    }

    fn tick_peripherals(&mut self, delta_cycles: u64, pc: u32) {
        for _ in 0..delta_cycles {
            self.cycles += 1;

            // Timer counter & compare interrupt.
            self.timer_cnt = self.timer_cnt.wrapping_add(1);
            self.write_mmio_word(RV32_MMIO_TIM_CNT, self.timer_cnt);
            if self.timer_cmp > 0 && self.timer_cnt == self.timer_cmp {
                self.raise_irq(IRQ_BIT_TIMER, "TIMER_CMP", pc);
                if self.timer_auto_reload {
                    self.timer_cnt = 0;
                    self.write_mmio_word(RV32_MMIO_TIM_CNT, 0);
                }
            }

            // SPI shift register countdown.
            if self.spi_cycles_remaining > 0 {
                self.spi_cycles_remaining -= 1;
                if self.spi_cycles_remaining == 0 {
                    if let Some(rx) = self.spi_pending_rx.take() {
                        self.spi_rx.push(rx);
                        self.write_mmio_word(RV32_MMIO_SPI_RX, rx as u32);
                        self.write_mmio_word(RV32_MMIO_SPI_STATUS, 2); // READY
                        self.raise_irq(IRQ_BIT_SPI, "SPI_DONE", pc);
                    }
                }
            }

            // Cycle-accurate DMA burst: 4 bytes (1 word) per cycle.
            if self.dma.active && self.dma.remaining > 0 {
                let burst = self.dma.remaining.min(4) as usize;
                let base = self.cpu.base();
                let mem = self.cpu.mem_mut();
                let src_rel = self.dma.src.checked_sub(base).map(|v| v as usize);
                let dst_rel = self.dma.dst.checked_sub(base).map(|v| v as usize);
                if let (Some(sr), Some(dr)) = (src_rel, dst_rel) {
                    if sr + burst <= mem.len() && dr + burst <= mem.len() {
                        let tmp = mem[sr..sr + burst].to_vec();
                        mem[dr..dr + burst].copy_from_slice(&tmp);
                    }
                }
                self.dma.src = self.dma.src.wrapping_add(burst as u32);
                self.dma.dst = self.dma.dst.wrapping_add(burst as u32);
                self.dma.remaining -= burst as u32;
                self.dma.bytes_transferred += burst as u64;
                if self.dma.remaining == 0 {
                    self.dma.active = false;
                    self.write_mmio_word(RV32_MMIO_DMA_STATUS, 2); // DONE
                    self.raise_irq(IRQ_BIT_DMA, "DMA_DONE", pc);
                }
            }
        }
    }

    fn check_watchpoints(
        &mut self,
        prev_snapshots: &[Vec<u8>],
        pc_before: u32,
        source_agent: &str,
    ) -> Option<Rv32WatchpointHit> {
        for (wp, old_slice) in self.watchpoints.iter().zip(prev_snapshots.iter()) {
            let new_slice = self.read_ram(wp.addr, wp.len as usize);
            for (offset, (&old_v, &new_v)) in old_slice.iter().zip(new_slice.iter()).enumerate() {
                if old_v != new_v {
                    let src = self.image.resolve_source(pc_before);
                    let h = Rv32WatchpointHit {
                        id: wp.id.clone(),
                        addr: wp.addr.wrapping_add(offset as u32),
                        old_value: old_v,
                        new_value: new_v,
                        pc: pc_before,
                        cycle: self.cycles,
                        source_agent: source_agent.to_string(),
                        symbol: wp.symbol.clone(),
                        file: src.map(|e| e.file.clone()),
                        line: src.map(|e| e.line),
                    };
                    self.watchpoint_hits.push(h.clone());
                    return Some(h);
                }
            }
        }
        None
    }

    fn snapshot_report(
        &self,
        stop_reason: Rv32DebugStopReason,
        watchpoint_hit: Option<Rv32WatchpointHit>,
    ) -> Rv32DebugStepReport {
        Rv32DebugStepReport {
            stop_reason,
            location: self.current_location(),
            cycles: self.cycles,
            retired: self.retired,
            mmio_base: self.mmio_base,
            regs: self.cpu.regs_u32(),
            watchpoint_hit,
            uart_tx_utf8: String::from_utf8_lossy(&self.uart_tx).into_owned(),
            spi_tx: self.spi_tx.clone(),
            spi_rx: self.spi_rx.clone(),
            i2c_tx: self.i2c_tx.clone(),
            i2c_rx: self.i2c_rx.clone(),
            dma_bytes_transferred: self.dma.bytes_transferred,
            irq_pending: self.irq_pending,
            irq_events: self.irq_events.clone(),
            privilege_mode: self.privilege_mode,
            last_trap: self.last_trap.clone(),
            exception_log: self.exception_log.clone(),
            mmio_fault_count: self.mmio_fault_count,
        }
    }

    fn step_one_internal(&mut self) -> Result<(bool, Option<Rv32WatchpointHit>), String> {
        let pc_before = self.cpu.pc();
        let regs_before = self.cpu.regs_u32();
        let prev_before_cpu: Vec<Vec<u8>> = self
            .watchpoints
            .iter()
            .map(|wp| self.read_ram(wp.addr, wp.len as usize))
            .collect();

        match self.cpu.step().map_err(|e| e.to_string())? {
            StepOutcome::Stopped(trap) => {
                let mcause = match trap.cause.as_str() {
                    "ebreak" => MCAUSE_BREAKPOINT,
                    "ecall" => match self.privilege_mode {
                        Rv32PrivilegeMode::User => MCAUSE_ECALL_U_MODE,
                        Rv32PrivilegeMode::Machine => MCAUSE_ECALL_M_MODE,
                    },
                    c if c.contains("misaligned") => MCAUSE_MISALIGNED_ACCESS,
                    _ => MCAUSE_ILLEGAL_INSTR,
                };
                self.write_mmio_word(RV32_MMIO_MCAUSE, mcause);
                self.write_mmio_word(RV32_MMIO_MEPC, trap.pc);
                self.exception_log.push(Rv32ExceptionRecord {
                    is_interrupt: false,
                    mcause,
                    mepc: trap.pc,
                    cycle: self.cycles,
                    privilege_at_entry: self.privilege_mode,
                    detail: format!("{}: {}", trap.cause, trap.detail),
                });
                self.last_trap = Some(trap);
                Ok((true, None))
            }
            StepOutcome::Retired(trace) => {
                self.retired += 1;
                let opcode = trace.word & 0x7F;
                let instr_cycles: u64 = match opcode {
                    0x03 | 0x23 => 2,                                        // LOAD / STORE
                    0x63 if trace.next_pc != pc_before.wrapping_add(4) => 2, // taken branch
                    _ => 1,
                };

                // Detect CPU store into MMIO control page.
                if opcode == 0x23 {
                    let rs1 = ((trace.word >> 15) & 0x1F) as usize;
                    let rs2 = ((trace.word >> 20) & 0x1F) as usize;
                    let imm_lo = (trace.word >> 7) & 0x1F;
                    let imm_hi = (trace.word >> 25) & 0x7F;
                    let raw = (imm_hi << 5) | imm_lo;
                    let imm = if (raw & 0x800) != 0 {
                        (raw | 0xFFFF_F000) as i32
                    } else {
                        raw as i32
                    };
                    let eff_addr = regs_before[rs1].wrapping_add(imm as u32);
                    let store_val = regs_before[rs2];
                    if self.handle_mmio_store(eff_addr, store_val, pc_before) {
                        return Ok((true, None));
                    }
                }

                // Check watchpoints after CPU store before DMA ticks.
                if let Some(hit) = self.check_watchpoints(&prev_before_cpu, pc_before, "cpu") {
                    self.tick_peripherals(instr_cycles, pc_before);
                    return Ok((false, Some(hit)));
                }

                let prev_before_dma: Vec<Vec<u8>> = self
                    .watchpoints
                    .iter()
                    .map(|wp| self.read_ram(wp.addr, wp.len as usize))
                    .collect();
                self.tick_peripherals(instr_cycles, pc_before);
                let dma_hit = self.check_watchpoints(&prev_before_dma, pc_before, "dma");
                Ok((false, dma_hit))
            }
        }
    }

    pub fn step_instruction(&mut self) -> Result<Rv32DebugStepReport, String> {
        let (stopped, hit) = self.step_one_internal()?;
        let reason = if hit.is_some() {
            Rv32DebugStopReason::WatchpointHit
        } else if stopped {
            Rv32DebugStopReason::HaltedOrTrap
        } else if self.breakpoints.contains(&self.cpu.pc()) {
            Rv32DebugStopReason::BreakpointHit
        } else {
            Rv32DebugStopReason::InstructionStepped
        };
        Ok(self.snapshot_report(reason, hit))
    }

    pub fn step_source_line(
        &mut self,
        max_instructions: u64,
    ) -> Result<Rv32DebugStepReport, String> {
        let start_loc = self.current_location();
        for _ in 0..max_instructions.max(1) {
            let (stopped, hit) = self.step_one_internal()?;
            if hit.is_some() {
                return Ok(self.snapshot_report(Rv32DebugStopReason::WatchpointHit, hit));
            }
            if stopped {
                return Ok(self.snapshot_report(Rv32DebugStopReason::HaltedOrTrap, None));
            }
            if self.breakpoints.contains(&self.cpu.pc()) {
                return Ok(self.snapshot_report(Rv32DebugStopReason::BreakpointHit, None));
            }
            let cur_loc = self.current_location();
            if cur_loc.line.is_some()
                && (cur_loc.file != start_loc.file || cur_loc.line != start_loc.line)
            {
                return Ok(self.snapshot_report(Rv32DebugStopReason::SourceLineChanged, None));
            }
        }
        Ok(self.snapshot_report(Rv32DebugStopReason::CycleBudgetExhausted, None))
    }

    pub fn continue_until_event(&mut self, max_cycles: u64) -> Result<Rv32DebugStepReport, String> {
        let start_cycles = self.cycles;
        while self.cycles.saturating_sub(start_cycles) < max_cycles {
            let (stopped, hit) = self.step_one_internal()?;
            if hit.is_some() {
                return Ok(self.snapshot_report(Rv32DebugStopReason::WatchpointHit, hit));
            }
            if stopped {
                return Ok(self.snapshot_report(Rv32DebugStopReason::HaltedOrTrap, None));
            }
            if self.breakpoints.contains(&self.cpu.pc()) {
                return Ok(self.snapshot_report(Rv32DebugStopReason::BreakpointHit, None));
            }
        }
        Ok(self.snapshot_report(Rv32DebugStopReason::CycleBudgetExhausted, None))
    }
}

// ============================================================================
// TODO V3-051 — ELF64 (EM_RISCV) + DWARF v4/v5 Loader, Minimal Builder, and
// Real Sv39 Virtual-Memory UART Boot ELF64 Generator
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Elf64LoadSegment {
    pub vaddr: u64,
    pub paddr: u64,
    pub memsz: u64,
    pub flags: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Elf64Symbol {
    pub name: String,
    pub address: u64,
    pub size: u64,
    pub sym_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dwarf64LineEntry {
    pub address: u64,
    pub file: String,
    pub line: u32,
    pub end_sequence: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Elf64Image {
    pub entry_point: u64,
    pub segments: Vec<Elf64LoadSegment>,
    pub symbols: Vec<Elf64Symbol>,
    pub line_table: Vec<Dwarf64LineEntry>,
    pub dwarf_version: Option<u16>,
    pub sha256: String,
}

fn rd_u16(b: &[u8], off: usize) -> Result<u16, String> {
    let s = b
        .get(off..off + 2)
        .ok_or_else(|| format!("ELF64 truncated u16 at 0x{off:x}"))?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn rd_u32(b: &[u8], off: usize) -> Result<u32, String> {
    let s = b
        .get(off..off + 4)
        .ok_or_else(|| format!("ELF64 truncated u32 at 0x{off:x}"))?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn rd_u64(b: &[u8], off: usize) -> Result<u64, String> {
    let s = b
        .get(off..off + 8)
        .ok_or_else(|| format!("ELF64 truncated u64 at 0x{off:x}"))?;
    Ok(u64::from_le_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

fn rd_cstr(b: &[u8], off: usize) -> String {
    if off >= b.len() {
        return String::new();
    }
    let tail = &b[off..];
    let end = tail.iter().position(|&c| c == 0).unwrap_or(tail.len());
    String::from_utf8_lossy(&tail[..end]).into_owned()
}

fn parse_debug_line_64(sec: &[u8]) -> Result<(Vec<Dwarf64LineEntry>, Option<u16>), String> {
    if sec.is_empty() {
        return Ok((Vec::new(), None));
    }
    let mut cur = 0usize;
    let unit_len = rd_u32(sec, cur)? as usize;
    cur += 4;
    if unit_len == 0 {
        return Ok((Vec::new(), None));
    }
    let unit_end = cur
        .checked_add(unit_len)
        .filter(|&e| e <= sec.len())
        .ok_or_else(|| "DWARF64 .debug_line length overflow".to_string())?;
    let ver = rd_u16(sec, cur)?;
    cur += 2;
    if !(4..=5).contains(&ver) {
        return Err(format!("unsupported DWARF line version {ver} in ELF64"));
    }
    if ver >= 5 {
        let addr_sz = *sec.get(cur).ok_or("DWARF5 missing addr_size")?;
        if addr_sz != 8 {
            return Err(format!(
                "expected DWARF5 addr_size=8 for ELF64, got {addr_sz}"
            ));
        }
        cur += 2; // addr_size + segment_selector_size
    }
    let hdr_len = rd_u32(sec, cur)? as usize;
    cur += 4;
    let prog_start = cur
        .checked_add(hdr_len)
        .filter(|&e| e <= unit_end)
        .ok_or_else(|| "DWARF .debug_line header exceeds unit".to_string())?;
    let _min_inst = *sec.get(cur).ok_or("DWARF missing min_inst_len")?;
    cur += 1;
    let _max_ops = *sec.get(cur).ok_or("DWARF missing max_ops_per_inst")?;
    cur += 1;
    let _default_stmt = *sec.get(cur).ok_or("DWARF missing default_is_stmt")?;
    cur += 1;
    let _line_base = *sec.get(cur).ok_or("DWARF missing line_base")?;
    cur += 1;
    let _line_range = *sec.get(cur).ok_or("DWARF missing line_range")?;
    cur += 1;
    let opcode_base = *sec.get(cur).ok_or("DWARF missing opcode_base")?;
    cur += 1 + opcode_base.saturating_sub(1) as usize;
    let mut files = Vec::new();
    if ver == 4 {
        while cur < prog_start {
            let s = rd_cstr(sec, cur);
            cur += s.len() + 1;
            if s.is_empty() {
                break;
            }
        }
        while cur < prog_start {
            let name = rd_cstr(sec, cur);
            cur += name.len() + 1;
            if name.is_empty() {
                break;
            }
            // skip dir_idx, mtime, size (1 byte each in minimal builder, ULEB128 generally)
            for _ in 0..3 {
                while cur < prog_start && (sec[cur] & 0x80) != 0 {
                    cur += 1;
                }
                cur += 1;
            }
            files.push(name);
        }
    } else if cur < prog_start {
        // Minimal DWARF5 single-format string filename table parser.
        let dir_fmts = *sec.get(cur).ok_or("DWARF5 dir fmt")? as usize;
        cur += 1 + dir_fmts * 2;
        let dir_cnt = *sec.get(cur).ok_or("DWARF5 dir cnt")? as usize;
        cur += 1;
        for _ in 0..dir_cnt {
            let s = rd_cstr(sec, cur);
            cur += s.len() + 1;
        }
        if cur < prog_start {
            let fn_fmts = *sec.get(cur).ok_or("DWARF5 fn fmt")? as usize;
            cur += 1 + fn_fmts * 2;
            let fn_cnt = *sec.get(cur).ok_or("DWARF5 fn cnt")? as usize;
            cur += 1;
            for _ in 0..fn_cnt {
                let s = rd_cstr(sec, cur);
                cur += s.len() + 1;
                files.push(s);
            }
        }
    }
    cur = prog_start;
    let mut entries = Vec::new();
    let mut addr = 0u64;
    let mut line = 1u32;
    let mut file_idx = 1usize;
    while cur < unit_end {
        let op = sec[cur];
        cur += 1;
        if op == 0 {
            if cur >= unit_end {
                break;
            }
            let ext_len = sec[cur] as usize;
            cur += 1;
            let ext_end = cur.saturating_add(ext_len).min(unit_end);
            if cur < ext_end {
                let sub = sec[cur];
                cur += 1;
                match sub {
                    1 => {
                        let fname = files
                            .get(file_idx.saturating_sub(1))
                            .cloned()
                            .unwrap_or_default();
                        entries.push(Dwarf64LineEntry {
                            address: addr,
                            file: fname,
                            line,
                            end_sequence: true,
                        });
                        addr = 0;
                        line = 1;
                    }
                    2 if cur + 8 <= ext_end => {
                        addr = rd_u64(sec, cur)?;
                    }
                    _ => {}
                }
            }
            cur = ext_end;
        } else if op == 1 {
            let fname = files
                .get(file_idx.saturating_sub(1))
                .cloned()
                .unwrap_or_default();
            entries.push(Dwarf64LineEntry {
                address: addr,
                file: fname,
                line,
                end_sequence: false,
            });
        } else if op == 3 {
            // DW_LNS_advance_line (signed byte/SLEB128)
            let mut shift = 0u32;
            let mut delta = 0i64;
            let mut byte;
            loop {
                if cur >= unit_end {
                    break;
                }
                byte = sec[cur];
                cur += 1;
                if shift < 64 {
                    delta |= i64::from(byte & 0x7F) << shift;
                }
                shift += 7;
                if (byte & 0x80) == 0 {
                    if shift < 64 && (byte & 0x40) != 0 {
                        delta |= !0i64 << shift;
                    }
                    break;
                }
            }
            line = (i64::from(line) + delta).max(1) as u32;
        } else if op == 4 && cur < unit_end {
            file_idx = (sec[cur] as usize).max(1);
            cur += 1;
        }
    }
    Ok((entries, Some(ver)))
}

/// Parse a little-endian `EM_RISCV` ELF64 binary with `PT_LOAD`, `.symtab`, and DWARF v4/v5 `.debug_line`.
pub fn parse_elf64(bytes: &[u8]) -> Result<Elf64Image, String> {
    if bytes.len() < 64 {
        return Err("ELF64 image shorter than 64-byte header".into());
    }
    if &bytes[0..4] != b"\x7fELF" {
        return Err("invalid ELF64 magic".into());
    }
    if bytes[4] != 2 || bytes[5] != 1 {
        return Err("expected 64-bit little-endian ELF64 (EI_CLASS=2, EI_DATA=1)".into());
    }
    let e_machine = rd_u16(bytes, 18)?;
    if e_machine != ep_core::EM_RISCV {
        return Err(format!("expected EM_RISCV (243) in ELF64, got {e_machine}"));
    }
    let entry_point = rd_u64(bytes, 24)?;
    let phoff = rd_u64(bytes, 32)? as usize;
    let shoff = rd_u64(bytes, 40)? as usize;
    let phentsize = rd_u16(bytes, 54)? as usize;
    let phnum = rd_u16(bytes, 56)? as usize;
    let shentsize = rd_u16(bytes, 58)? as usize;
    let shnum = rd_u16(bytes, 60)? as usize;
    let shstrndx = rd_u16(bytes, 62)? as usize;

    let mut segments = Vec::new();
    for i in 0..phnum {
        let off = phoff + i * phentsize;
        if off + 56 > bytes.len() {
            return Err("ELF64 program header truncated".into());
        }
        let p_type = rd_u32(bytes, off)?;
        if p_type != 1 {
            continue;
        }
        let flags = rd_u32(bytes, off + 4)?;
        let p_offset = rd_u64(bytes, off + 8)? as usize;
        let vaddr = rd_u64(bytes, off + 16)?;
        let paddr = rd_u64(bytes, off + 24)?;
        let filesz = rd_u64(bytes, off + 32)? as usize;
        let memsz = rd_u64(bytes, off + 40)?;
        let end = p_offset
            .checked_add(filesz)
            .filter(|&e| e <= bytes.len())
            .ok_or_else(|| "ELF64 PT_LOAD payload truncated".to_string())?;
        segments.push(Elf64LoadSegment {
            vaddr,
            paddr,
            memsz,
            flags,
            data: bytes[p_offset..end].to_vec(),
        });
    }

    let mut symbols = Vec::new();
    let mut line_table = Vec::new();
    let mut dwarf_version = None;
    if shnum > 0 && shentsize >= 64 && shoff + shnum * shentsize <= bytes.len() {
        let shstr_bytes = if shstrndx < shnum {
            let so = shoff + shstrndx * shentsize;
            let o = rd_u64(bytes, so + 24)? as usize;
            let s = rd_u64(bytes, so + 32)? as usize;
            bytes.get(o..o.saturating_add(s)).unwrap_or(&[])
        } else {
            &[]
        };
        let mut symtab_info: Option<(usize, usize, usize, usize)> = None;
        for i in 0..shnum {
            let so = shoff + i * shentsize;
            let name_off = rd_u32(bytes, so)? as usize;
            let sh_type = rd_u32(bytes, so + 4)?;
            let off = rd_u64(bytes, so + 24)? as usize;
            let size = rd_u64(bytes, so + 32)? as usize;
            let link = rd_u32(bytes, so + 40)? as usize;
            let entsize = rd_u64(bytes, so + 56)? as usize;
            let name = rd_cstr(shstr_bytes, name_off);
            if sh_type == 2 && entsize >= 24 {
                symtab_info = Some((off, size, link, entsize));
            } else if name == ".debug_line" && off + size <= bytes.len() {
                let (lt, ver) = parse_debug_line_64(&bytes[off..off + size])?;
                line_table = lt;
                dwarf_version = ver;
            }
        }
        if let Some((sym_off, sym_sz, str_idx, entsz)) = symtab_info {
            let str_bytes = if str_idx < shnum {
                let so = shoff + str_idx * shentsize;
                let o = rd_u64(bytes, so + 24)? as usize;
                let s = rd_u64(bytes, so + 32)? as usize;
                bytes.get(o..o.saturating_add(s)).unwrap_or(&[])
            } else {
                &[]
            };
            let count = sym_sz / entsz;
            for i in 0..count {
                let e = sym_off + i * entsz;
                if e + 24 > bytes.len() {
                    break;
                }
                let st_name = rd_u32(bytes, e)? as usize;
                let st_info = bytes[e + 4];
                let st_value = rd_u64(bytes, e + 8)?;
                let st_size = rd_u64(bytes, e + 16)?;
                let name = rd_cstr(str_bytes, st_name);
                if !name.is_empty() {
                    let sym_type = match st_info & 0xF {
                        2 => "FUNC",
                        1 => "OBJECT",
                        _ => "NOTYPE",
                    }
                    .to_string();
                    symbols.push(Elf64Symbol {
                        name,
                        address: st_value,
                        size: st_size,
                        sym_type,
                    });
                }
            }
        }
    }

    Ok(Elf64Image {
        entry_point,
        segments,
        symbols,
        line_table,
        dwarf_version,
        sha256: ep_core::reference::sha256_hex(bytes),
    })
}

/// Build a valid little-endian `EM_RISCV` ELF64 binary with `.symtab` and DWARF-4 `.debug_line`.
pub fn build_minimal_elf64_with_dwarf(
    entry_point: u64,
    load_addr: u64,
    code_bytes: &[u8],
    symbols: &[(&str, u64, u64)],
    source_file: &str,
    line_rows: &[(u64, u32)],
) -> Vec<u8> {
    let mut shstrtab = vec![0u8];
    let add_str = |tbl: &mut Vec<u8>, s: &str| -> u32 {
        let off = tbl.len() as u32;
        tbl.extend_from_slice(s.as_bytes());
        tbl.push(0);
        off
    };
    let n_text = add_str(&mut shstrtab, ".text");
    let n_symtab = add_str(&mut shstrtab, ".symtab");
    let n_strtab = add_str(&mut shstrtab, ".strtab");
    let n_debug = add_str(&mut shstrtab, ".debug_line");
    let n_shstr = add_str(&mut shstrtab, ".shstrtab");

    let mut strtab = vec![0u8];
    let mut symtab = vec![0u8; 24]; // STN_UNDEF
    for &(name, addr, sz) in symbols {
        let noff = add_str(&mut strtab, name);
        symtab.extend_from_slice(&noff.to_le_bytes());
        symtab.push(0x12); // STB_GLOBAL | STT_FUNC
        symtab.push(0);
        symtab.extend_from_slice(&1u16.to_le_bytes());
        symtab.extend_from_slice(&addr.to_le_bytes());
        symtab.extend_from_slice(&sz.to_le_bytes());
    }

    // Minimal DWARF-4 .debug_line section.
    let mut hdr = Vec::new();
    hdr.extend_from_slice(&[1, 1, 1, 0xFB, 14, 13]); // min_inst, max_ops, default_is_stmt, line_base(-5), line_range, opcode_base
    hdr.extend_from_slice(&[0u8; 12]); // std_opcode_lengths
    hdr.push(0); // end dirs
    hdr.extend_from_slice(source_file.as_bytes());
    hdr.extend_from_slice(&[0, 0, 0, 0, 0]); // NUL, dir=0, mtime=0, size=0, end files

    let mut prog = Vec::new();
    let mut cur_line = 1i64;
    for &(addr, line) in line_rows {
        prog.extend_from_slice(&[0, 9, 2]); // DW_LNE_set_address (8-byte)
        prog.extend_from_slice(&addr.to_le_bytes());
        let diff = i64::from(line) - cur_line;
        cur_line = i64::from(line);
        prog.push(3); // DW_LNS_advance_line
        let mut v = diff;
        loop {
            let mut byte = (v & 0x7F) as u8;
            v >>= 7;
            let done = (v == 0 && (byte & 0x40) == 0) || (v == -1 && (byte & 0x40) != 0);
            if !done {
                byte |= 0x80;
            }
            prog.push(byte);
            if done {
                break;
            }
        }
        prog.push(1); // DW_LNS_copy
    }
    prog.extend_from_slice(&[0, 1, 1]); // DW_LNE_end_sequence

    let unit_len = (2 + 4 + hdr.len() + prog.len()) as u32;
    let mut dbg_line = Vec::new();
    dbg_line.extend_from_slice(&unit_len.to_le_bytes());
    dbg_line.extend_from_slice(&4u16.to_le_bytes());
    dbg_line.extend_from_slice(&(hdr.len() as u32).to_le_bytes());
    dbg_line.extend_from_slice(&hdr);
    dbg_line.extend_from_slice(&prog);

    let ph_off = 64u64;
    let text_off = 128u64;
    let sym_off = text_off + code_bytes.len() as u64;
    let str_off = sym_off + symtab.len() as u64;
    let dbg_off = str_off + strtab.len() as u64;
    let shstr_off = dbg_off + dbg_line.len() as u64;
    let sh_off = shstr_off + shstrtab.len() as u64;

    let mut out = vec![0u8; 64];
    out[0..4].copy_from_slice(b"\x7fELF");
    out[4] = 2; // ELFCLASS64
    out[5] = 1; // ELFDATA2LSB
    out[6] = 1; // EV_CURRENT
    out[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
    out[18..20].copy_from_slice(&ep_core::EM_RISCV.to_le_bytes());
    out[20..24].copy_from_slice(&1u32.to_le_bytes());
    out[24..32].copy_from_slice(&entry_point.to_le_bytes());
    out[32..40].copy_from_slice(&ph_off.to_le_bytes());
    out[40..48].copy_from_slice(&sh_off.to_le_bytes());
    out[52..54].copy_from_slice(&64u16.to_le_bytes()); // ehsize
    out[54..56].copy_from_slice(&56u16.to_le_bytes()); // phentsize
    out[56..58].copy_from_slice(&1u16.to_le_bytes()); // phnum
    out[58..60].copy_from_slice(&64u16.to_le_bytes()); // shentsize
    out[60..62].copy_from_slice(&6u16.to_le_bytes()); // shnum
    out[62..64].copy_from_slice(&5u16.to_le_bytes()); // shstrndx

    // Elf64_Phdr (PT_LOAD RWX)
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&7u32.to_le_bytes());
    out.extend_from_slice(&text_off.to_le_bytes());
    out.extend_from_slice(&load_addr.to_le_bytes());
    out.extend_from_slice(&load_addr.to_le_bytes());
    out.extend_from_slice(&(code_bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(&(code_bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(&4096u64.to_le_bytes());

    while out.len() < text_off as usize {
        out.push(0);
    }
    out.extend_from_slice(code_bytes);
    out.extend_from_slice(&symtab);
    out.extend_from_slice(&strtab);
    out.extend_from_slice(&dbg_line);
    out.extend_from_slice(&shstrtab);

    let push_shdr = |buf: &mut Vec<u8>,
                     name: u32,
                     sh_type: u32,
                     addr: u64,
                     off: u64,
                     sz: u64,
                     link: u32,
                     entsz: u64| {
        buf.extend_from_slice(&name.to_le_bytes());
        buf.extend_from_slice(&sh_type.to_le_bytes());
        buf.extend_from_slice(&0u64.to_le_bytes()); // flags
        buf.extend_from_slice(&addr.to_le_bytes());
        buf.extend_from_slice(&off.to_le_bytes());
        buf.extend_from_slice(&sz.to_le_bytes());
        buf.extend_from_slice(&link.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes()); // info
        buf.extend_from_slice(&8u64.to_le_bytes()); // addralign
        buf.extend_from_slice(&entsz.to_le_bytes());
    };
    push_shdr(&mut out, 0, 0, 0, 0, 0, 0, 0); // NULL
    push_shdr(
        &mut out,
        n_text,
        1,
        load_addr,
        text_off,
        code_bytes.len() as u64,
        0,
        0,
    );
    push_shdr(
        &mut out,
        n_symtab,
        2,
        0,
        sym_off,
        symtab.len() as u64,
        3,
        24,
    );
    push_shdr(&mut out, n_strtab, 3, 0, str_off, strtab.len() as u64, 0, 0);
    push_shdr(
        &mut out,
        n_debug,
        1,
        0,
        dbg_off,
        dbg_line.len() as u64,
        0,
        0,
    );
    push_shdr(
        &mut out,
        n_shstr,
        3,
        0,
        shstr_off,
        shstrtab.len() as u64,
        0,
        0,
    );
    out
}

/// Generate a genuine ELF64 (`EM_RISCV`) Sv39 virtual-memory boot kernel that:
/// 1. Configures `medeleg` (U-mode `ECALL` -> S-mode), `mtvec` (M-mode CLINT timer IRQ handler),
///    `stvec` (high kernel VA `0xFFFF_FFFF_8000_0200`), and `satp` (Sv39 mode=8).
/// 2. Executes `SFENCE.VMA`, handles a real CLINT timer IRQ in M-mode, drops M -> S -> U mode.
/// 3. Executes U-mode `ECALL` from 3-level mapped VA `0x0040_0300`, traps to S-mode at
///    `0xFFFF_FFFF_8000_0200`, streams `banner` to MMIO UART0 (`0x1000_0000`), and hits `ebreak`.
pub fn build_sv39_uart_boot_elf64(banner: &str) -> Result<Vec<u8>, String> {
    use crate::isa::{encode, encode64};
    if banner.is_empty() || banner.len() > 250 {
        return Err("UART boot banner length must be 1..=250 bytes".into());
    }
    let phys_base: u64 = 0x8000_0000;
    let image_size: usize = 0x1_4000; // 80 KiB (code + strings + 4 page tables)
    let mut mem = vec![0u8; image_size];

    let put_u32 = |buf: &mut [u8], off: usize, w: u32| {
        buf[off..off + 4].copy_from_slice(&w.to_le_bytes());
    };
    let put_u64 = |buf: &mut [u8], off: usize, w: u64| {
        buf[off..off + 8].copy_from_slice(&w.to_le_bytes());
    };

    // Page tables (Sv39: 512 x 8-byte PTEs per 4 KiB page):
    let l2_off = 0x1_0000usize;
    let l1_low_off = 0x1_1000usize;
    let l1_high_off = 0x1_2000usize;
    let l0_user_off = 0x1_3000usize;
    let l1_low_pa = phys_base + l1_low_off as u64;
    let l1_high_pa = phys_base + l1_high_off as u64;
    let l0_user_pa = phys_base + l0_user_off as u64;

    let ptr_pte = |pa: u64| ((pa >> 12) << 10) | 1; // V=1
    let leaf_pte = |pa: u64, r: bool, w: bool, x: bool, u: bool, g: bool| {
        ((pa >> 12) << 10)
            | 1
            | (u64::from(r) << 1)
            | (u64::from(w) << 2)
            | (u64::from(x) << 3)
            | (u64::from(u) << 4)
            | (u64::from(g) << 5)
            | (1 << 6) // A
            | (1 << 7) // D
    };

    // L2 entries:
    put_u64(&mut mem, l2_off, ptr_pte(l1_low_pa)); // VA 0x0000_0000..0x3FFF_FFFF
    put_u64(
        &mut mem,
        l2_off + 2 * 8,
        leaf_pte(0x8000_0000, true, true, true, false, true),
    ); // Identity 1 GiB trampoline
    put_u64(&mut mem, l2_off + 510 * 8, ptr_pte(l1_high_pa)); // High kernel 0xFFFF_FFFF_8000_0000

    // L1_LOW entries (2 MiB megapages + pointer to L0_USER):
    put_u64(&mut mem, l1_low_off + 2 * 8, ptr_pte(l0_user_pa)); // VA 0x0040_0000 -> L0_USER
    put_u64(
        &mut mem,
        l1_low_off + 16 * 8,
        leaf_pte(0x0200_0000, true, true, false, false, true),
    ); // CLINT
    put_u64(
        &mut mem,
        l1_low_off + 128 * 8,
        leaf_pte(0x1000_0000, true, true, false, false, true),
    ); // UART0

    // L1_HIGH[0] -> 2 MiB megapage mapping 0xFFFF_FFFF_8000_0000 -> 0x8000_0000 (S-mode RWX).
    put_u64(
        &mut mem,
        l1_high_off,
        leaf_pte(0x8000_0000, true, true, true, false, true),
    );

    // L0_USER[0] -> 4 KiB page mapping 0x0040_0000 -> 0x8000_0000 (U-mode RX, full 3-level walk!).
    put_u64(
        &mut mem,
        l0_user_off,
        leaf_pte(0x8000_0000, true, false, true, true, false),
    );

    // Banner bytes at 0x8000_0400 (high VA 0xFFFF_FFFF_8000_0400).
    let bbytes = banner.as_bytes();
    mem[0x400..0x400 + bbytes.len()].copy_from_slice(bbytes);
    mem[0x400 + bbytes.len()] = 0;

    // Code at 0x8000_0000 (_start, M-mode):
    let mut pc = 0usize;
    let mut emit = |w: u32| {
        put_u32(&mut mem, pc, w);
        pc += 4;
    };
    // 1. Configure OpenSBI-style PMP region 0 (full NAPOT RWX) so S/U modes & PTW are permitted.
    emit(encode::op_imm(0, 4, 0, -1)); // x4 = 0xFFFF_FFFF_FFFF_FFFF (full 56-bit NAPOT)
    emit(encode64::csr(0x3B0, 4, 1, 0)); // csrw pmpaddr0, x4
    emit(encode::op_imm(0, 4, 0, 0x1F)); // A=NAPOT(3<<3) | X | W | R = 0x1F
    emit(encode64::csr(0x3A0, 4, 1, 0)); // csrw pmpcfg0, x4
                                         // Build high-VA base (x5 = 0xFFFF_FFFF_8000_0000) and physical base (x19 = 0x0000_0000_8000_0000).
    emit(encode::u_lui(5, 0x80000)); // x5 = 0xFFFF_FFFF_8000_0000 (sign-extended in RV64)
    emit((32u32 << 20) | (5 << 15) | (1 << 12) | (19 << 7) | 0x13); // slli x19, x5, 32
    emit((32u32 << 20) | (19 << 15) | (5 << 12) | (19 << 7) | 0x13); // srli x19, x19, 32 (PA!)
    emit(encode::op_imm(0, 6, 19, 0x280)); // x6 = PA 0x8000_0280 (M-mode mtvec)
    emit(encode64::csr(0x305, 6, 1, 0)); // csrw mtvec, x6
    emit(encode::op_imm(0, 7, 0, 1 << 8)); // x7 = 1<<8 (U-mode ECALL bit in medeleg)
    emit(encode64::csr(0x302, 7, 1, 0)); // csrw medeleg, x7
                                         // Set stvec = high kernel VA 0xFFFF_FFFF_8000_0200.
    emit(encode::op_imm(0, 8, 5, 0x200)); // x8 = 0xFFFF_FFFF_8000_0200
    emit(encode64::csr(0x105, 8, 1, 0)); // csrw stvec, x8
                                         // Set satp = (8 << 60) | (l2_pa >> 12).
    emit(encode::op_imm(0, 9, 0, 8)); // x9 = 8
    emit((60u32 << 20) | (9 << 15) | (1 << 12) | (9 << 7) | 0x13); // slli x9, x9, 60
    emit(encode::u_lui(10, 0x80010)); // x10 = 0xFFFF_FFFF_8001_0000 -> mask off upper bits
    emit((32u32 << 20) | (10 << 15) | (1 << 12) | (10 << 7) | 0x13); // slli x10, x10, 32
    emit((44u32 << 20) | (10 << 15) | (5 << 12) | (10 << 7) | 0x13); // srli x10, x10, 44 -> ppn
    emit(encode::r_type(0, 10, 9, 6, 9, 0x33)); // or x9, x9, x10
    emit(encode64::csr(0x180, 9, 1, 0)); // csrw satp, x9
    emit(encode64::sfence_vma(0, 0)); // sfence.vma x0, x0
                                      // Arm CLINT timer IRQ immediately (mtimecmp = 0) and enable MIE.MTIE + MSTATUS.MIE.
    emit(encode::u_lui(11, 0x02004)); // x11 = 0x0200_4000 (mtimecmp)
    emit(encode::s_type(0, 0, 11, 3, 0x23)); // sd x0, 0(x11)
    emit(encode::op_imm(0, 12, 0, 1 << 7)); // MTIE = bit 7
    emit(encode64::csr(0x304, 12, 1, 0)); // csrw mie, x12
    emit(encode64::csr(0x300, 1 << 3, 6, 0)); // csrrsi x0, mstatus, 8 (MSTATUS.MIE=1 -> IRQ fires!)
                                              // After mtvec handles timer IRQ and returns here: drop to S-mode at high VA 0xFFFF_FFFF_8000_0100.
    emit(encode::op_imm(0, 13, 5, 0x100)); // x13 = 0xFFFF_FFFF_8000_0100
    emit(encode64::csr(0x341, 13, 1, 0)); // csrw mepc, x13
    emit(encode::op_imm(0, 14, 0, 1)); // x14 = 1
    emit((11u32 << 20) | (14 << 15) | (1 << 12) | (14 << 7) | 0x13); // slli x14, x14, 11 (MPP = Supervisor)
    emit(encode64::csr(0x300, 14, 1, 0)); // csrw mstatus, x14 (MPP=S)
    emit(encode64::mret());

    // S-mode high-VA entry at 0x8000_0100 (VA 0xFFFF_FFFF_8000_0100):
    pc = 0x100;
    let mut emit_s = |w: u32| {
        put_u32(&mut mem, pc, w);
        pc += 4;
    };
    // Drop S-mode -> U-mode at 0x0040_0300 (full 3-level Sv39 page table walk!).
    emit_s(encode::u_lui(15, 0x00400)); // x15 = 0x0040_0000
    emit_s(encode::op_imm(0, 15, 15, 0x300)); // x15 = 0x0040_0300
    emit_s(encode64::csr(0x141, 15, 1, 0)); // csrw sepc, x15
    emit_s(encode64::csr(0x100, 7, 3, 0)); // csrc sstatus, x7 (x7 = 1<<8 = SPP -> U-mode)
    emit_s(encode64::sret());

    // S-mode stvec handler at 0x8000_0200 (VA 0xFFFF_FFFF_8000_0200):
    pc = 0x200;
    let mut emit_st = |w: u32| {
        put_u32(&mut mem, pc, w);
        pc += 4;
    };
    emit_st(encode::u_lui(16, 0x80000)); // x16 = 0xFFFF_FFFF_8000_0000
    emit_st(encode::op_imm(0, 16, 16, 0x400)); // x16 = banner VA
    emit_st(encode::u_lui(17, 0x10000)); // x17 = UART0 VA 0x1000_0000
                                         // Loop: lb x18, 0(x16); beq x18, x0, +16; sb x18, 0(x17); addi x16, x16, 1; j -16
    emit_st(encode::i_type(0, 16, 4, 18, 0x03)); // lbu x18, 0(x16)
    emit_st(encode::b_type(16, 0, 18, 0, 0x63)); // beq x18, x0, done
    emit_st(encode::s_type(0, 18, 17, 0, 0x23)); // sb x18, 0(x17)
    emit_st(encode::op_imm(0, 16, 16, 1)); // addi x16, x16, 1
    emit_st(encode::j_type(-16, 0, 0x6F)); // jal x0, loop
    emit_st(encode::ebreak()); // done -> clean halt!

    // M-mode timer IRQ handler at 0x8000_0280:
    pc = 0x280;
    let mut emit_mt = |w: u32| {
        put_u32(&mut mem, pc, w);
        pc += 4;
    };
    emit_mt(encode::op_imm(0, 28, 0, 1)); // x28 = 1 (proves CLINT timer IRQ fired!)
    emit_mt(encode::op_imm(0, 29, 0, -1)); // x29 = u64::MAX
    emit_mt(encode::u_lui(30, 0x02004)); // mtimecmp
    emit_mt(encode::s_type(0, 29, 30, 3, 0x23)); // sd x29, 0(mtimecmp) -> clear MTIP
    emit_mt(encode64::mret());

    // U-mode entry at 0x8000_0300 (VA 0x0040_0300 via 3-level Sv39 walk):
    pc = 0x300;
    put_u32(&mut mem, pc, encode::ecall()); // traps to S-mode stvec via medeleg!

    Ok(build_minimal_elf64_with_dwarf(
        phys_base,
        phys_base,
        &mem,
        &[
            ("_start", phys_base, 0x80),
            ("s_entry", 0xFFFF_FFFF_8000_0100, 0x20),
            ("s_trap", 0xFFFF_FFFF_8000_0200, 0x30),
            ("u_entry", 0x0040_0300, 0x04),
        ],
        "boot.c",
        &[
            (phys_base, 10),
            (0xFFFF_FFFF_8000_0100, 25),
            (0x0040_0300, 40),
        ],
    ))
}
