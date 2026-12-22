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
