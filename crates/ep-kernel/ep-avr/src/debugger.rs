//! Wave 10E (#186) — Native AVR ELF32 + DWARF Source-Level Debugger & Watchpoints.
//!
//! Loads real `avr-gcc -g` ELF32 binaries directly into [`Atmega328p`] flash (using
//! physical LMA `paddr` so `.text` and `.data` initializers match `avr-objcopy -O ihex`),
//! supports C-source-line stepping, `file:line` & symbol breakpoints, and cycle-accurate
//! SRAM hardware data watchpoints.

#![forbid(unsafe_code)]

use crate::cpu::{Atmega328p, StepStatus};
use crate::hex_loader::FLASH_WORDS;
use crate::regs::{MCUSR_PORF, PORTB, PORTC, PORTD};
use ep_core::{parse_elf32, Elf32Image, ElfArch};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const AVR_SRAM_VMA_MASK: u32 = 0x0080_0000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AvrSourceLocation {
    pub pc_byte: u32,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub function: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AvrWatchpoint {
    pub id: String,
    pub addr: u16,
    pub len: u16,
    pub symbol: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AvrWatchpointHit {
    pub id: String,
    pub addr: u16,
    pub old_value: u8,
    pub new_value: u8,
    pub pc_byte: u32,
    pub cycle: u64,
    pub symbol: Option<String>,
    pub file: Option<String>,
    pub line: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AvrDebugStopReason {
    InstructionStepped,
    SourceLineChanged,
    BreakpointHit,
    WatchpointHit,
    HaltedOrSleep,
    CycleBudgetExhausted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AvrDebugStepReport {
    pub stop_reason: AvrDebugStopReason,
    pub location: AvrSourceLocation,
    pub cycles: u64,
    pub instructions_executed: u64,
    pub watchpoint_hit: Option<AvrWatchpointHit>,
    pub registers: Vec<u8>,
    pub sreg: u8,
    pub sp: u16,
    pub portb: u8,
    pub portc: u8,
    pub portd: u8,
    pub usart_tx_utf8: String,
    pub spi_tx: Vec<u8>,
    pub twi_tx: Vec<u8>,
    pub sram_mailbox: Vec<u8>,
}

/// Load a sandboxed little-endian `EM_AVR` ELF32 binary directly into ATmega328P flash.
/// Copies all flash `PT_LOAD` segments (`paddr < 0x0080_0000`) at their physical LMA so
/// both `.text` and `.data` initializers match `avr-objcopy -O ihex` byte-for-byte.
pub fn load_elf32_into_avr(mcu: &mut Atmega328p, elf_bytes: &[u8]) -> Result<Elf32Image, String> {
    let img = parse_elf32(elf_bytes)?;
    if img.arch != ElfArch::Avr {
        return Err(format!("expected EM_AVR ELF32 binary, got {:?}", img.arch));
    }

    let mut flash_bytes = vec![0xFFu8; FLASH_WORDS * 2];
    let mut loaded_any = false;
    for seg in &img.segments {
        if seg.data.is_empty() || seg.paddr >= AVR_SRAM_VMA_MASK {
            continue;
        }
        let start = seg.paddr as usize;
        let end = start
            .checked_add(seg.data.len())
            .filter(|&e| e <= flash_bytes.len())
            .ok_or_else(|| {
                format!(
                    "AVR ELF PT_LOAD at LMA 0x{:08X} ({} bytes) exceeds 32 KiB ATmega328P flash",
                    seg.paddr,
                    seg.data.len()
                )
            })?;
        flash_bytes[start..end].copy_from_slice(&seg.data);
        loaded_any = true;
    }
    if !loaded_any {
        return Err("AVR ELF contains no loadable flash PT_LOAD segments".into());
    }

    for (word_idx, chunk) in flash_bytes.chunks_exact(2).enumerate() {
        mcu.flash[word_idx] = u16::from_le_bytes([chunk[0], chunk[1]]);
    }
    mcu.reset(MCUSR_PORF);
    mcu.pc = ((img.entry_point / 2) as usize).min(FLASH_WORDS - 1) as u16;
    Ok(img)
}

impl Atmega328p {
    /// Load an `EM_AVR` ELF32 binary (with optional DWARF symbols/lines) into flash.
    pub fn load_elf32(&mut self, elf_bytes: &[u8]) -> Result<Elf32Image, String> {
        load_elf32_into_avr(self, elf_bytes)
    }
}

pub struct AvrDebugger {
    pub mcu: Atmega328p,
    pub image: Elf32Image,
    pub breakpoints_byte_addr: BTreeSet<u32>,
    pub watchpoints: Vec<AvrWatchpoint>,
    pub watchpoint_hits: Vec<AvrWatchpointHit>,
    pub mailbox_addr: u16,
    pub mailbox_len: usize,
}

impl AvrDebugger {
    pub fn from_elf(elf_bytes: &[u8], f_cpu_hz: u64) -> Result<Self, String> {
        let mut mcu = Atmega328p::new(f_cpu_hz);
        let image = mcu.load_elf32(elf_bytes)?;
        Ok(Self {
            mcu,
            image,
            breakpoints_byte_addr: BTreeSet::new(),
            watchpoints: Vec::new(),
            watchpoint_hits: Vec::new(),
            mailbox_addr: 0x0400,
            mailbox_len: 16,
        })
    }

    pub fn add_breakpoint_addr(&mut self, byte_addr: u32) {
        self.breakpoints_byte_addr.insert(byte_addr);
    }

    pub fn add_breakpoint_line(&mut self, file_suffix: &str, line: u32) -> Result<u32, String> {
        let addr = self
            .image
            .resolve_line_address(file_suffix, line)
            .ok_or_else(|| format!("no DWARF line mapping found for '{file_suffix}:{line}'"))?;
        self.breakpoints_byte_addr.insert(addr);
        Ok(addr)
    }

    pub fn add_breakpoint_symbol(&mut self, symbol: &str) -> Result<u32, String> {
        let sym = self
            .image
            .resolve_symbol(symbol)
            .ok_or_else(|| format!("ELF symbol '{symbol}' not found"))?;
        self.breakpoints_byte_addr.insert(sym.address);
        Ok(sym.address)
    }

    pub fn add_watchpoint_addr(&mut self, id: impl Into<String>, addr: u16, len: u16) {
        self.watchpoints.push(AvrWatchpoint {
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
    ) -> Result<u16, String> {
        let sym = self
            .image
            .resolve_symbol(symbol)
            .ok_or_else(|| format!("ELF symbol '{symbol}' not found"))?;
        let addr = (sym.address & 0xFFFF) as u16;
        let len = sym.size.clamp(1, 64) as u16;
        self.watchpoints.push(AvrWatchpoint {
            id: id.into(),
            addr,
            len,
            symbol: Some(symbol.to_string()),
        });
        Ok(addr)
    }

    pub fn current_location(&self) -> AvrSourceLocation {
        let pc_byte = (self.mcu.pc as u32) * 2;
        let loc = self.image.resolve_source(pc_byte);
        AvrSourceLocation {
            pc_byte,
            file: loc.map(|e| e.file.clone()),
            line: loc.map(|e| e.line),
            column: loc.map(|e| e.column),
            function: self
                .image
                .resolve_function_at(pc_byte)
                .map(ToString::to_string),
        }
    }

    pub fn read_sram(&self, addr: u16, len: usize) -> Vec<u8> {
        let start = addr as usize;
        let end = start.saturating_add(len).min(self.mcu.data.len());
        if start >= end {
            Vec::new()
        } else {
            self.mcu.data[start..end].to_vec()
        }
    }

    pub fn read_symbol_sram(
        &self,
        symbol: &str,
        len_override: Option<usize>,
    ) -> Result<Vec<u8>, String> {
        let sym = self
            .image
            .resolve_symbol(symbol)
            .ok_or_else(|| format!("ELF symbol '{symbol}' not found"))?;
        let addr = (sym.address & 0xFFFF) as u16;
        let len = len_override.unwrap_or_else(|| sym.size.max(1) as usize);
        Ok(self.read_sram(addr, len))
    }

    fn snapshot_report(
        &self,
        stop_reason: AvrDebugStopReason,
        watchpoint_hit: Option<AvrWatchpointHit>,
    ) -> AvrDebugStepReport {
        AvrDebugStepReport {
            stop_reason,
            location: self.current_location(),
            cycles: self.mcu.cycles,
            instructions_executed: self.mcu.instructions_executed,
            watchpoint_hit,
            registers: self.mcu.data[0..32].to_vec(),
            sreg: self.mcu.sreg(),
            sp: self.mcu.sp(),
            portb: self.mcu.data[PORTB],
            portc: self.mcu.data[PORTC],
            portd: self.mcu.data[PORTD],
            usart_tx_utf8: String::from_utf8_lossy(&self.mcu.usart0.tx_log).into_owned(),
            spi_tx: self.mcu.spi.last_tx.clone(),
            twi_tx: self.mcu.twi.tx_log.clone(),
            sram_mailbox: self.read_sram(self.mailbox_addr, self.mailbox_len),
        }
    }

    fn step_one_internal(&mut self) -> Result<(StepStatus, Option<AvrWatchpointHit>), String> {
        let pc_before_byte = (self.mcu.pc as u32) * 2;
        let prev_snapshots: Vec<Vec<u8>> = self
            .watchpoints
            .iter()
            .map(|wp| self.read_sram(wp.addr, wp.len as usize))
            .collect();

        let status = self.mcu.step().map_err(|e| e.to_string())?;

        let mut hit = None;
        for (wp, old_slice) in self.watchpoints.iter().zip(prev_snapshots.iter()) {
            let new_slice = self.read_sram(wp.addr, wp.len as usize);
            for (offset, (&old_v, &new_v)) in old_slice.iter().zip(new_slice.iter()).enumerate() {
                if old_v != new_v {
                    let src = self.image.resolve_source(pc_before_byte);
                    let h = AvrWatchpointHit {
                        id: wp.id.clone(),
                        addr: wp.addr.saturating_add(offset as u16),
                        old_value: old_v,
                        new_value: new_v,
                        pc_byte: pc_before_byte,
                        cycle: self.mcu.cycles,
                        symbol: wp.symbol.clone(),
                        file: src.map(|e| e.file.clone()),
                        line: src.map(|e| e.line),
                    };
                    self.watchpoint_hits.push(h.clone());
                    hit = Some(h);
                    break;
                }
            }
            if hit.is_some() {
                break;
            }
        }

        Ok((status, hit))
    }

    /// Execute a single AVR instruction with watchpoint checking.
    pub fn step_instruction(&mut self) -> Result<AvrDebugStepReport, String> {
        let (status, hit) = self.step_one_internal()?;
        let reason = if hit.is_some() {
            AvrDebugStopReason::WatchpointHit
        } else if matches!(status, StepStatus::BreakHit | StepStatus::Sleeping { .. })
            || self.mcu.halted
        {
            AvrDebugStopReason::HaltedOrSleep
        } else if self
            .breakpoints_byte_addr
            .contains(&((self.mcu.pc as u32) * 2))
        {
            AvrDebugStopReason::BreakpointHit
        } else {
            AvrDebugStopReason::InstructionStepped
        };
        Ok(self.snapshot_report(reason, hit))
    }

    /// Step AVR instructions until DWARF `(file, line)` advances to a different source line,
    /// or a breakpoint, watchpoint, or sleep/break instruction is reached.
    pub fn step_source_line(
        &mut self,
        max_instructions: u64,
    ) -> Result<AvrDebugStepReport, String> {
        let start_loc = self.current_location();
        for _ in 0..max_instructions.max(1) {
            let (status, hit) = self.step_one_internal()?;
            if hit.is_some() {
                return Ok(self.snapshot_report(AvrDebugStopReason::WatchpointHit, hit));
            }
            if matches!(status, StepStatus::BreakHit | StepStatus::Sleeping { .. })
                || self.mcu.halted
            {
                return Ok(self.snapshot_report(AvrDebugStopReason::HaltedOrSleep, None));
            }
            let pc_byte = (self.mcu.pc as u32) * 2;
            if self.breakpoints_byte_addr.contains(&pc_byte) {
                return Ok(self.snapshot_report(AvrDebugStopReason::BreakpointHit, None));
            }
            let cur_loc = self.current_location();
            if cur_loc.line.is_some()
                && (cur_loc.file != start_loc.file || cur_loc.line != start_loc.line)
            {
                return Ok(self.snapshot_report(AvrDebugStopReason::SourceLineChanged, None));
            }
        }
        Ok(self.snapshot_report(AvrDebugStopReason::CycleBudgetExhausted, None))
    }

    /// Continue execution until a breakpoint, watchpoint, sleep/break, or cycle budget triggers.
    pub fn continue_until_event(&mut self, max_cycles: u64) -> Result<AvrDebugStepReport, String> {
        let start_cycles = self.mcu.cycles;
        while self.mcu.cycles.saturating_sub(start_cycles) < max_cycles {
            let (status, hit) = self.step_one_internal()?;
            if hit.is_some() {
                return Ok(self.snapshot_report(AvrDebugStopReason::WatchpointHit, hit));
            }
            if matches!(status, StepStatus::BreakHit | StepStatus::Sleeping { .. })
                || self.mcu.halted
            {
                return Ok(self.snapshot_report(AvrDebugStopReason::HaltedOrSleep, None));
            }
            let pc_byte = (self.mcu.pc as u32) * 2;
            if self.breakpoints_byte_addr.contains(&pc_byte) {
                return Ok(self.snapshot_report(AvrDebugStopReason::BreakpointHit, None));
            }
        }
        Ok(self.snapshot_report(AvrDebugStopReason::CycleBudgetExhausted, None))
    }
}
