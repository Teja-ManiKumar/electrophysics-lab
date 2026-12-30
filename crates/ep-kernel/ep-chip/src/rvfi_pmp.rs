//! TODO V2-3.1 — RISC-V Formal Interface (RVFI) Retirement Trace, Physical Memory
//! Protection (PMP) Region Enforcement, and Automated RV32IM ISA Compliance +
//! Lockstep Differential Verification Harness.

use crate::cpu::{Cpu, CpuError, CpuIsa, StepOutcome, Trap};
use crate::isa::{decode, encode};
use serde::{Deserialize, Serialize};

/// RISC-V privilege levels matching RVFI `rvfi_mode` encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivilegeMode {
    User = 0,
    Supervisor = 1,
    Machine = 3,
}

impl PrivilegeMode {
    pub fn rvfi_bits(self) -> u8 {
        self as u8
    }

    pub fn from_bits(bits: u8) -> Option<Self> {
        match bits {
            0 => Some(Self::User),
            1 => Some(Self::Supervisor),
            3 => Some(Self::Machine),
            _ => None,
        }
    }

    /// Resolve trap target privilege mode under RISC-V `medeleg`/`mideleg`.
    /// Traps never delegate to a strictly lower privilege mode than `self`.
    pub fn delegate_target(
        self,
        cause_code: u64,
        is_interrupt: bool,
        medeleg: u64,
        mideleg: u64,
    ) -> Self {
        if self == Self::Machine || cause_code >= 64 {
            return Self::Machine;
        }
        let deleg = if is_interrupt { mideleg } else { medeleg };
        if (deleg & (1u64 << cause_code)) != 0 {
            Self::Supervisor
        } else {
            Self::Machine
        }
    }
}

/// RISC-V Formal Interface (RVFI) per-instruction retirement record (RV32).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RvfiRecord {
    pub valid: bool,
    pub order: u64,
    pub insn: u32,
    pub trap: bool,
    pub halt: bool,
    pub intr: bool,
    pub mode: u8,
    pub ixl: u8,
    pub rs1_addr: u8,
    pub rs2_addr: u8,
    pub rs1_rdata: u32,
    pub rs2_rdata: u32,
    pub rd_addr: u8,
    pub rd_wdata: u32,
    pub pc_rdata: u32,
    pub pc_wdata: u32,
    pub mem_addr: u32,
    pub mem_rmask: u8,
    pub mem_wmask: u8,
    pub mem_rdata: u32,
    pub mem_wdata: u32,
    pub trap_cause: Option<String>,
}

/// Verify architectural RVFI stream invariants across a sequence of retirement records.
pub fn verify_rvfi_invariants(records: &[RvfiRecord]) -> Result<(), String> {
    for (idx, r) in records.iter().enumerate() {
        if !r.valid {
            return Err(format!("RVFI record {idx} has valid=false"));
        }
        if r.order != idx as u64 {
            return Err(format!(
                "RVFI order mismatch at index {idx}: got {}",
                r.order
            ));
        }
        if r.ixl != 1 {
            return Err(format!(
                "RVFI record {idx} expected ixl=1 (RV32), got {}",
                r.ixl
            ));
        }
        if r.rs1_addr == 0 && r.rs1_rdata != 0 {
            return Err(format!("RVFI record {idx}: x0 rs1_rdata must be 0"));
        }
        if r.rs2_addr == 0 && r.rs2_rdata != 0 {
            return Err(format!("RVFI record {idx}: x0 rs2_rdata must be 0"));
        }
        if r.rd_addr == 0 && r.rd_wdata != 0 {
            return Err(format!("RVFI record {idx}: x0 rd_wdata must be 0"));
        }
        if r.mem_rmask != 0 && r.mem_wmask != 0 {
            return Err(format!(
                "RVFI record {idx}: simultaneous mem_rmask and mem_wmask"
            ));
        }
        if (r.mem_rmask != 0 || r.mem_wmask != 0) && !r.mem_addr.is_multiple_of(4) {
            return Err(format!(
                "RVFI record {idx}: mem_addr 0x{:08x} must be 4-byte aligned",
                r.mem_addr
            ));
        }
        if idx > 0 {
            let prev = &records[idx - 1];
            if !prev.halt && !prev.trap && r.pc_rdata != prev.pc_wdata {
                return Err(format!(
                    "RVFI PC discontinuity between order {} (next=0x{:08x}) and {} (pc=0x{:08x})",
                    prev.order, prev.pc_wdata, r.order, r.pc_rdata
                ));
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Physical Memory Protection (PMP) — RISC-V Privileged Spec v1.12
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PmpAddrMode {
    Off = 0,
    Tor = 1,
    Na4 = 2,
    Napot = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PmpAccessKind {
    Execute,
    Load,
    Store,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PmpEntry {
    pub mode: PmpAddrMode,
    pub r: bool,
    pub w: bool,
    pub x: bool,
    pub locked: bool,
    /// Standard RISC-V `pmpaddr` CSR value (4-byte granule: physical address >> 2).
    pub pmpaddr: u32,
}

impl PmpEntry {
    pub const fn off() -> Self {
        Self {
            mode: PmpAddrMode::Off,
            r: false,
            w: false,
            x: false,
            locked: false,
            pmpaddr: 0,
        }
    }

    /// Construct a TOR (Top-of-Range) entry whose upper bound is `top_addr` (4-byte aligned).
    pub fn tor(top_addr: u32, r: bool, w: bool, x: bool, locked: bool) -> Result<Self, String> {
        if w && !r {
            return Err("PMP reserved permission combination: W=1 with R=0".into());
        }
        if !top_addr.is_multiple_of(4) {
            return Err(format!(
                "TOR address 0x{top_addr:08x} must be 4-byte aligned"
            ));
        }
        Ok(Self {
            mode: PmpAddrMode::Tor,
            r,
            w,
            x,
            locked,
            pmpaddr: top_addr >> 2,
        })
    }

    /// Construct an NA4 (Naturally Aligned 4-byte) entry at `addr`.
    pub fn na4(addr: u32, r: bool, w: bool, x: bool, locked: bool) -> Result<Self, String> {
        if w && !r {
            return Err("PMP reserved permission combination: W=1 with R=0".into());
        }
        if !addr.is_multiple_of(4) {
            return Err(format!("NA4 address 0x{addr:08x} must be 4-byte aligned"));
        }
        Ok(Self {
            mode: PmpAddrMode::Na4,
            r,
            w,
            x,
            locked,
            pmpaddr: addr >> 2,
        })
    }

    /// Construct a NAPOT (Naturally Aligned Power-of-Two, size >= 8 bytes) entry.
    pub fn napot(
        base: u32,
        size_bytes: u32,
        r: bool,
        w: bool,
        x: bool,
        locked: bool,
    ) -> Result<Self, String> {
        if w && !r {
            return Err("PMP reserved permission combination: W=1 with R=0".into());
        }
        if size_bytes < 8 || !size_bytes.is_power_of_two() {
            return Err(format!(
                "NAPOT size {size_bytes} must be a power of two >= 8 bytes"
            ));
        }
        if base & (size_bytes - 1) != 0 {
            return Err(format!(
                "NAPOT base 0x{base:08x} is not aligned to size 0x{size_bytes:x}"
            ));
        }
        let encoded = (base >> 2) | ((size_bytes >> 3) - 1);
        Ok(Self {
            mode: PmpAddrMode::Napot,
            r,
            w,
            x,
            locked,
            pmpaddr: encoded,
        })
    }

    /// Encode the 8-bit `pmpcfg` CSR byte: `[L | 00 | A(2) | X | W | R]`.
    pub fn to_cfg_byte(&self) -> u8 {
        u8::from(self.r)
            | (u8::from(self.w) << 1)
            | (u8::from(self.x) << 2)
            | ((self.mode as u8) << 3)
            | (u8::from(self.locked) << 7)
    }

    /// Decode an 8-bit `pmpcfg` byte and `pmpaddr` word into a validated `PmpEntry`.
    pub fn from_csr(cfg_byte: u8, pmpaddr: u32) -> Result<Self, String> {
        let r = (cfg_byte & 0x01) != 0;
        let w = (cfg_byte & 0x02) != 0;
        let x = (cfg_byte & 0x04) != 0;
        let locked = (cfg_byte & 0x80) != 0;
        let mode = match (cfg_byte >> 3) & 0x03 {
            0 => PmpAddrMode::Off,
            1 => PmpAddrMode::Tor,
            2 => PmpAddrMode::Na4,
            _ => PmpAddrMode::Napot,
        };
        if w && !r {
            return Err("PMP reserved permission combination: W=1 with R=0".into());
        }
        Ok(Self {
            mode,
            r,
            w,
            x,
            locked,
            pmpaddr,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PmpFault {
    pub access: PmpAccessKind,
    pub addr: u32,
    pub size: u32,
    pub mode: PrivilegeMode,
    pub matched_region: Option<usize>,
    pub detail: String,
}

/// 16-region RISC-V Physical Memory Protection unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PmpUnit {
    pub entries: Vec<PmpEntry>,
}

impl Default for PmpUnit {
    fn default() -> Self {
        Self::new()
    }
}

impl PmpUnit {
    pub const MAX_REGIONS: usize = 16;

    pub fn new() -> Self {
        Self {
            entries: vec![PmpEntry::off(); Self::MAX_REGIONS],
        }
    }

    pub fn set_entry(&mut self, index: usize, entry: PmpEntry) -> Result<(), String> {
        if index >= Self::MAX_REGIONS {
            return Err(format!("PMP region index {index} out of range 0..16"));
        }
        if self.entries[index].locked {
            return Err(format!("PMP region {index} is locked (L=1) and immutable"));
        }
        // Locked TOR entry also locks the preceding pmpaddr register
        if index + 1 < Self::MAX_REGIONS
            && self.entries[index + 1].locked
            && self.entries[index + 1].mode == PmpAddrMode::Tor
        {
            return Err(format!(
                "PMP region {index} is locked as lower bound of locked TOR region {}",
                index + 1
            ));
        }
        if entry.w && !entry.r {
            return Err("PMP reserved permission combination: W=1 with R=0".into());
        }
        self.entries[index] = entry;
        Ok(())
    }

    fn region_range(&self, idx: usize) -> Option<(u64, u64)> {
        let e = &self.entries[idx];
        match e.mode {
            PmpAddrMode::Off => None,
            PmpAddrMode::Tor => {
                let lo = if idx == 0 {
                    0u64
                } else {
                    (self.entries[idx - 1].pmpaddr as u64) << 2
                };
                let hi = (e.pmpaddr as u64) << 2;
                if lo < hi {
                    Some((lo, hi))
                } else {
                    None
                }
            }
            PmpAddrMode::Na4 => {
                let base = (e.pmpaddr as u64) << 2;
                Some((base, base + 4))
            }
            PmpAddrMode::Napot => {
                let tz = (!e.pmpaddr).trailing_zeros();
                let size = 1u64 << (tz + 3);
                let mask = !((1u64 << tz) - 1);
                let base = ((e.pmpaddr as u64) & mask) << 2;
                Some((base, base.saturating_add(size)))
            }
        }
    }

    fn check_byte(
        &self,
        byte_addr: u64,
        access: PmpAccessKind,
        mode: PrivilegeMode,
    ) -> Result<(), Option<usize>> {
        for (idx, entry) in self.entries.iter().enumerate() {
            if let Some((lo, hi)) = self.region_range(idx) {
                if byte_addr >= lo && byte_addr < hi {
                    // In M-mode, unlocked entries do not restrict access
                    if mode == PrivilegeMode::Machine && !entry.locked {
                        return Ok(());
                    }
                    let permitted = match access {
                        PmpAccessKind::Load => entry.r,
                        PmpAccessKind::Store => entry.w,
                        PmpAccessKind::Execute => entry.x,
                    };
                    return if permitted { Ok(()) } else { Err(Some(idx)) };
                }
            }
        }
        // No region matched: M-mode allows by default; U/S modes fail closed
        if mode == PrivilegeMode::Machine {
            Ok(())
        } else {
            Err(None)
        }
    }

    /// Validate PMP permissions across all bytes `[addr, addr + size)`.
    pub fn check_access(
        &self,
        addr: u32,
        size: u32,
        access: PmpAccessKind,
        mode: PrivilegeMode,
    ) -> Result<(), PmpFault> {
        let len = size.max(1) as u64;
        for off in 0..len {
            let baddr = (addr as u64) + off;
            if let Err(matched_region) = self.check_byte(baddr, access, mode) {
                let cause = match access {
                    PmpAccessKind::Execute => "Instruction access fault (PMP)",
                    PmpAccessKind::Load => "Load access fault (PMP)",
                    PmpAccessKind::Store => "Store/AMO access fault (PMP)",
                };
                return Err(PmpFault {
                    access,
                    addr,
                    size,
                    mode,
                    matched_region,
                    detail: format!(
                        "{cause} at 0x{addr:08x} (size={size}, mode={mode:?}, region={matched_region:?})"
                    ),
                });
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// RVFI + PMP Instrumented CPU Wrapper around Production `ep_chip::Cpu`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RvfiStepOutcome {
    Retired(RvfiRecord),
    Stopped(RvfiRecord, Trap),
    PmpTrap(RvfiRecord, PmpFault),
}

pub struct RvfiCpu {
    cpu: Cpu,
    pc: u32,
    mode: PrivilegeMode,
    pmp: PmpUnit,
    order: u64,
    records: Vec<RvfiRecord>,
    halted: bool,
}

impl RvfiCpu {
    pub fn new(
        program: &[u32],
        memory_bytes: usize,
        base: u32,
        start_pc: u32,
        isa: CpuIsa,
        mode: PrivilegeMode,
        pmp: PmpUnit,
    ) -> Result<Self, CpuError> {
        let cpu = Cpu::new(program, memory_bytes, base, start_pc, 4096, isa)?;
        Ok(Self {
            cpu,
            pc: start_pc,
            mode,
            pmp,
            order: 0,
            records: Vec::new(),
            halted: false,
        })
    }

    pub fn records(&self) -> &[RvfiRecord] {
        &self.records
    }

    pub fn regs_u32(&self) -> Vec<u32> {
        self.cpu.regs_u32()
    }

    pub fn pc(&self) -> u32 {
        self.pc
    }

    pub fn base(&self) -> u32 {
        self.cpu.base()
    }

    pub fn regs_set(&mut self, index: usize, value: i32) {
        self.cpu.regs_set(index, value);
    }

    pub fn mem(&self) -> &[u8] {
        self.cpu.mem()
    }

    pub fn mem_mut(&mut self) -> &mut [u8] {
        self.cpu.mem_mut()
    }

    pub fn pmp_mut(&mut self) -> &mut PmpUnit {
        &mut self.pmp
    }

    pub fn set_mode(&mut self, mode: PrivilegeMode) {
        self.mode = mode;
    }

    fn read_word_le(&self, addr: u32) -> Option<u32> {
        let off = addr.checked_sub(self.cpu.base())? as usize;
        let mem = self.cpu.mem();
        if off + 4 > mem.len() {
            return None;
        }
        Some(u32::from_le_bytes([
            mem[off],
            mem[off + 1],
            mem[off + 2],
            mem[off + 3],
        ]))
    }

    fn read_bytes_le(&self, addr: u32, size: u32) -> Option<u32> {
        let off = addr.checked_sub(self.cpu.base())? as usize;
        let mem = self.cpu.mem();
        let sz = size as usize;
        if off + sz > mem.len() {
            return None;
        }
        let mut val = 0u32;
        for i in 0..sz {
            val |= (mem[off + i] as u32) << (8 * i);
        }
        Some(val)
    }

    pub fn step(&mut self) -> Result<RvfiStepOutcome, CpuError> {
        if self.halted {
            let last = self.records.last().cloned().ok_or_else(|| {
                CpuError::Config("RvfiCpu halted before retiring any instruction".into())
            })?;
            return Ok(RvfiStepOutcome::Retired(last));
        }

        let pc_before = self.pc;
        let regs_before = self.cpu.regs_u32();

        // 1. PMP instruction fetch check
        if let Err(fault) = self
            .pmp
            .check_access(pc_before, 4, PmpAccessKind::Execute, self.mode)
        {
            let rec = RvfiRecord {
                valid: true,
                order: self.order,
                insn: 0,
                trap: true,
                halt: true,
                intr: false,
                mode: self.mode.rvfi_bits(),
                ixl: 1,
                rs1_addr: 0,
                rs2_addr: 0,
                rs1_rdata: 0,
                rs2_rdata: 0,
                rd_addr: 0,
                rd_wdata: 0,
                pc_rdata: pc_before,
                pc_wdata: pc_before,
                mem_addr: pc_before & !3,
                mem_rmask: 0,
                mem_wmask: 0,
                mem_rdata: 0,
                mem_wdata: 0,
                trap_cause: Some(fault.detail.clone()),
            };
            self.order += 1;
            self.halted = true;
            self.records.push(rec.clone());
            return Ok(RvfiStepOutcome::PmpTrap(rec, fault));
        }

        let insn = self.read_word_le(pc_before).unwrap_or(0);
        let f = decode(insn);
        let (uses_rs1, uses_rs2, writes_rd) = insn_reg_usage(f.opcode);
        let rs1_addr = if uses_rs1 { f.rs1 as u8 } else { 0 };
        let rs2_addr = if uses_rs2 { f.rs2 as u8 } else { 0 };
        let rs1_rdata = if rs1_addr == 0 {
            0
        } else {
            regs_before[rs1_addr as usize]
        };
        let rs2_rdata = if rs2_addr == 0 {
            0
        } else {
            regs_before[rs2_addr as usize]
        };

        // 2. PMP load/store check BEFORE executing Cpu::step()
        let mem_op: Option<(PmpAccessKind, u32, u32)> = match f.opcode {
            0x03 => {
                let sz = load_store_size(f.f3);
                let ea = (rs1_rdata as i32).wrapping_add(f.imm_i) as u32;
                sz.map(|s| (PmpAccessKind::Load, ea, s))
            }
            0x23 => {
                let sz = load_store_size(f.f3);
                let ea = (rs1_rdata as i32).wrapping_add(f.imm_s) as u32;
                sz.map(|s| (PmpAccessKind::Store, ea, s))
            }
            _ => None,
        };

        if let Some((kind, ea, sz)) = mem_op {
            if let Err(fault) = self.pmp.check_access(ea, sz, kind, self.mode) {
                let rec = RvfiRecord {
                    valid: true,
                    order: self.order,
                    insn,
                    trap: true,
                    halt: true,
                    intr: false,
                    mode: self.mode.rvfi_bits(),
                    ixl: 1,
                    rs1_addr,
                    rs2_addr,
                    rs1_rdata,
                    rs2_rdata,
                    rd_addr: 0,
                    rd_wdata: 0,
                    pc_rdata: pc_before,
                    pc_wdata: pc_before,
                    mem_addr: ea & !3,
                    mem_rmask: 0,
                    mem_wmask: 0,
                    mem_rdata: 0,
                    mem_wdata: 0,
                    trap_cause: Some(fault.detail.clone()),
                };
                self.order += 1;
                self.halted = true;
                self.records.push(rec.clone());
                return Ok(RvfiStepOutcome::PmpTrap(rec, fault));
            }
        }

        // Capture pre-step read data for loads
        let pre_load_raw = match mem_op {
            Some((PmpAccessKind::Load, ea, sz)) => self.read_bytes_le(ea, sz),
            _ => None,
        };

        // 3. Execute on production `ep_chip::Cpu`
        match self.cpu.step()? {
            StepOutcome::Retired(trace) => {
                let regs_after = self.cpu.regs_u32();
                let rd_addr = if writes_rd { f.rd as u8 } else { 0 };
                let rd_wdata = if rd_addr == 0 {
                    0
                } else {
                    regs_after[rd_addr as usize]
                };
                let (mem_addr, mem_rmask, mem_wmask, mem_rdata, mem_wdata) = match mem_op {
                    Some((PmpAccessKind::Load, ea, sz)) => {
                        let lane = ea & 3;
                        let base_mask = ((1u8 << sz) - 1) << lane;
                        let raw = pre_load_raw.unwrap_or(0);
                        (ea & !3, base_mask, 0, raw.wrapping_shl(8 * lane), 0)
                    }
                    Some((PmpAccessKind::Store, ea, sz)) => {
                        let lane = ea & 3;
                        let base_mask = ((1u8 << sz) - 1) << lane;
                        let raw = self.read_bytes_le(ea, sz).unwrap_or(0);
                        (ea & !3, 0, base_mask, 0, raw.wrapping_shl(8 * lane))
                    }
                    _ => (0, 0, 0, 0, 0),
                };

                let rec = RvfiRecord {
                    valid: true,
                    order: self.order,
                    insn,
                    trap: false,
                    halt: false,
                    intr: false,
                    mode: self.mode.rvfi_bits(),
                    ixl: 1,
                    rs1_addr,
                    rs2_addr,
                    rs1_rdata,
                    rs2_rdata,
                    rd_addr,
                    rd_wdata,
                    pc_rdata: pc_before,
                    pc_wdata: trace.next_pc,
                    mem_addr,
                    mem_rmask,
                    mem_wmask,
                    mem_rdata,
                    mem_wdata,
                    trap_cause: None,
                };
                self.pc = trace.next_pc;
                self.order += 1;
                self.records.push(rec.clone());
                Ok(RvfiStepOutcome::Retired(rec))
            }
            StepOutcome::Stopped(trap) => {
                let is_ebreak = trap.cause == "ebreak";
                let rec = RvfiRecord {
                    valid: true,
                    order: self.order,
                    insn,
                    trap: !is_ebreak,
                    halt: true,
                    intr: false,
                    mode: self.mode.rvfi_bits(),
                    ixl: 1,
                    rs1_addr,
                    rs2_addr,
                    rs1_rdata,
                    rs2_rdata,
                    rd_addr: 0,
                    rd_wdata: 0,
                    pc_rdata: pc_before,
                    pc_wdata: pc_before,
                    mem_addr: 0,
                    mem_rmask: 0,
                    mem_wmask: 0,
                    mem_rdata: 0,
                    mem_wdata: 0,
                    trap_cause: Some(trap.cause.clone()),
                };
                self.order += 1;
                self.halted = true;
                self.records.push(rec.clone());
                Ok(RvfiStepOutcome::Stopped(rec, trap))
            }
        }
    }
}

fn insn_reg_usage(opcode: u32) -> (bool, bool, bool) {
    match opcode {
        0x37 | 0x17 | 0x6f => (false, false, true), // LUI, AUIPC, JAL
        0x67 | 0x03 | 0x13 => (true, false, true),  // JALR, LOAD, OP-IMM
        0x63 | 0x23 => (true, true, false),         // BRANCH, STORE
        0x33 => (true, true, true),                 // OP / M-ext
        _ => (false, false, false),                 // SYSTEM / FENCE / unknown
    }
}

fn load_store_size(f3: u32) -> Option<u32> {
    match f3 & 0x3 {
        0 => Some(1),
        1 => Some(2),
        2 => Some(4),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Independent Clean-Room Golden RV32IM Reference Model & Lockstep Harness
// ---------------------------------------------------------------------------

struct GoldenRv32imRef {
    isa: CpuIsa,
    base: u32,
    pc: u32,
    regs: [u32; 32],
    mem: Vec<u8>,
    mode: PrivilegeMode,
    pmp: PmpUnit,
    order: u64,
}

impl GoldenRv32imRef {
    fn new(
        program: &[u32],
        memory_bytes: usize,
        base: u32,
        start_pc: u32,
        isa: CpuIsa,
        mode: PrivilegeMode,
        pmp: PmpUnit,
    ) -> Self {
        let mut mem = vec![0u8; memory_bytes];
        for (i, &w) in program.iter().enumerate() {
            mem[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        Self {
            isa,
            base,
            pc: start_pc,
            regs: [0u32; 32],
            mem,
            mode,
            pmp,
            order: 0,
        }
    }

    fn read_u32(&self, addr: u32) -> Result<u32, String> {
        let off =
            addr.checked_sub(self.base)
                .ok_or_else(|| format!("out-of-bounds read at 0x{addr:08x}"))? as usize;
        if off + 4 > self.mem.len() {
            return Err(format!("out-of-bounds read at 0x{addr:08x}"));
        }
        Ok(u32::from_le_bytes([
            self.mem[off],
            self.mem[off + 1],
            self.mem[off + 2],
            self.mem[off + 3],
        ]))
    }

    fn step_rvfi(&mut self) -> RvfiRecord {
        let pc_before = self.pc;
        let order = self.order;
        self.order += 1;

        if let Err(f) = self
            .pmp
            .check_access(pc_before, 4, PmpAccessKind::Execute, self.mode)
        {
            return self.trap_rec(
                order,
                0,
                pc_before,
                pc_before & !3,
                0,
                0,
                0,
                0,
                true,
                f.detail,
            );
        }

        let Ok(insn) = self.read_u32(pc_before) else {
            return self.trap_rec(order, 0, pc_before, 0, 0, 0, 0, 0, true, "fetch_oob".into());
        };
        let f = decode(insn);
        let (uses_rs1, uses_rs2, _) = insn_reg_usage(f.opcode);
        let rs1_addr = if uses_rs1 { f.rs1 as u8 } else { 0 };
        let rs2_addr = if uses_rs2 { f.rs2 as u8 } else { 0 };
        let r1 = if rs1_addr == 0 {
            0
        } else {
            self.regs[rs1_addr as usize]
        };
        let r2 = if rs2_addr == 0 {
            0
        } else {
            self.regs[rs2_addr as usize]
        };

        let mut next_pc = pc_before.wrapping_add(4);
        let mut rd_addr = 0u8;
        let mut rd_wdata = 0u32;
        let mut mem_addr = 0u32;
        let mut mem_rmask = 0u8;
        let mut mem_wmask = 0u8;
        let mut mem_rdata = 0u32;
        let mut mem_wdata = 0u32;

        match f.opcode {
            0x37 => {
                // LUI
                rd_addr = f.rd as u8;
                rd_wdata = insn & 0xFFFF_F000;
            }
            0x17 => {
                // AUIPC
                rd_addr = f.rd as u8;
                rd_wdata = pc_before.wrapping_add(insn & 0xFFFF_F000);
            }
            0x6f => {
                // JAL
                rd_addr = f.rd as u8;
                rd_wdata = pc_before.wrapping_add(4);
                next_pc = pc_before.wrapping_add(f.imm_j as u32);
            }
            0x67 if f.f3 == 0 => {
                // JALR
                rd_addr = f.rd as u8;
                rd_wdata = pc_before.wrapping_add(4);
                next_pc = r1.wrapping_add(f.imm_i as u32) & !1;
            }
            0x63 => {
                let taken = match f.f3 {
                    0 => r1 == r2,
                    1 => r1 != r2,
                    4 => (r1 as i32) < (r2 as i32),
                    5 => (r1 as i32) >= (r2 as i32),
                    6 => r1 < r2,
                    7 => r1 >= r2,
                    _ => {
                        return self.trap_rec(
                            order,
                            insn,
                            pc_before,
                            0,
                            rs1_addr,
                            rs2_addr,
                            r1,
                            r2,
                            true,
                            "illegal_branch".into(),
                        );
                    }
                };
                if taken {
                    next_pc = pc_before.wrapping_add(f.imm_b as u32);
                }
            }
            0x03 => {
                let Some(sz) = load_store_size(f.f3) else {
                    return self.trap_rec(
                        order,
                        insn,
                        pc_before,
                        0,
                        rs1_addr,
                        rs2_addr,
                        r1,
                        r2,
                        true,
                        "illegal_load".into(),
                    );
                };
                let ea = r1.wrapping_add(f.imm_i as u32);
                if let Err(fl) = self
                    .pmp
                    .check_access(ea, sz, PmpAccessKind::Load, self.mode)
                {
                    return self.trap_rec(
                        order,
                        insn,
                        pc_before,
                        ea & !3,
                        rs1_addr,
                        rs2_addr,
                        r1,
                        r2,
                        true,
                        fl.detail,
                    );
                }
                let Some(off) = ea.checked_sub(self.base).map(|o| o as usize) else {
                    return self.trap_rec(
                        order,
                        insn,
                        pc_before,
                        0,
                        rs1_addr,
                        rs2_addr,
                        r1,
                        r2,
                        true,
                        "load_oob".into(),
                    );
                };
                if off + (sz as usize) > self.mem.len() {
                    return self.trap_rec(
                        order,
                        insn,
                        pc_before,
                        0,
                        rs1_addr,
                        rs2_addr,
                        r1,
                        r2,
                        true,
                        "load_oob".into(),
                    );
                }
                let mut raw = 0u32;
                for i in 0..(sz as usize) {
                    raw |= (self.mem[off + i] as u32) << (8 * i);
                }
                let lane = ea & 3;
                mem_addr = ea & !3;
                mem_rmask = ((1u8 << sz) - 1) << lane;
                mem_rdata = raw.wrapping_shl(8 * lane);
                rd_addr = f.rd as u8;
                rd_wdata = match f.f3 {
                    0 => (raw as i8 as i32) as u32,
                    1 => (raw as i16 as i32) as u32,
                    2 => raw,
                    4 => raw & 0xFF,
                    5 => raw & 0xFFFF,
                    _ => {
                        return self.trap_rec(
                            order,
                            insn,
                            pc_before,
                            0,
                            rs1_addr,
                            rs2_addr,
                            r1,
                            r2,
                            true,
                            "illegal_load".into(),
                        );
                    }
                };
            }
            0x23 => {
                let Some(sz) = load_store_size(f.f3) else {
                    return self.trap_rec(
                        order,
                        insn,
                        pc_before,
                        0,
                        rs1_addr,
                        rs2_addr,
                        r1,
                        r2,
                        true,
                        "illegal_store".into(),
                    );
                };
                let ea = r1.wrapping_add(f.imm_s as u32);
                if let Err(fl) = self
                    .pmp
                    .check_access(ea, sz, PmpAccessKind::Store, self.mode)
                {
                    return self.trap_rec(
                        order,
                        insn,
                        pc_before,
                        ea & !3,
                        rs1_addr,
                        rs2_addr,
                        r1,
                        r2,
                        true,
                        fl.detail,
                    );
                }
                let Some(off) = ea.checked_sub(self.base).map(|o| o as usize) else {
                    return self.trap_rec(
                        order,
                        insn,
                        pc_before,
                        0,
                        rs1_addr,
                        rs2_addr,
                        r1,
                        r2,
                        true,
                        "store_oob".into(),
                    );
                };
                if off + (sz as usize) > self.mem.len() {
                    return self.trap_rec(
                        order,
                        insn,
                        pc_before,
                        0,
                        rs1_addr,
                        rs2_addr,
                        r1,
                        r2,
                        true,
                        "store_oob".into(),
                    );
                }
                let bytes = r2.to_le_bytes();
                let mut raw = 0u32;
                for i in 0..(sz as usize) {
                    self.mem[off + i] = bytes[i];
                    raw |= (bytes[i] as u32) << (8 * i);
                }
                let lane = ea & 3;
                mem_addr = ea & !3;
                mem_wmask = ((1u8 << sz) - 1) << lane;
                mem_wdata = raw.wrapping_shl(8 * lane);
            }
            0x13 => {
                rd_addr = f.rd as u8;
                let imm = f.imm_i as u32;
                let shamt = (insn >> 20) & 0x1F;
                rd_wdata = match (f.f3, f.f7) {
                    (0, _) => r1.wrapping_add(imm),
                    (2, _) => u32::from((r1 as i32) < f.imm_i),
                    (3, _) => u32::from(r1 < imm),
                    (4, _) => r1 ^ imm,
                    (6, _) => r1 | imm,
                    (7, _) => r1 & imm,
                    (1, 0x00) => r1.wrapping_shl(shamt),
                    (5, 0x00) => r1.wrapping_shr(shamt),
                    (5, 0x20) => ((r1 as i32).wrapping_shr(shamt)) as u32,
                    _ => {
                        return self.trap_rec(
                            order,
                            insn,
                            pc_before,
                            0,
                            rs1_addr,
                            rs2_addr,
                            r1,
                            r2,
                            true,
                            "illegal_op_imm".into(),
                        );
                    }
                };
            }
            0x33 => {
                rd_addr = f.rd as u8;
                if f.f7 == 0x01 {
                    if self.isa != CpuIsa::Rv32im {
                        return self.trap_rec(
                            order,
                            insn,
                            pc_before,
                            0,
                            rs1_addr,
                            rs2_addr,
                            r1,
                            r2,
                            true,
                            "illegal_m_ext".into(),
                        );
                    }
                    let a = r1 as i32;
                    let b = r2 as i32;
                    rd_wdata = match f.f3 {
                        0 => r1.wrapping_mul(r2),
                        1 => (((a as i64) * (b as i64)) >> 32) as u32,
                        2 => (((a as i64) * (r2 as u64 as i64)) >> 32) as u32,
                        3 => (((r1 as u64) * (r2 as u64)) >> 32) as u32,
                        4 => {
                            if b == 0 {
                                u32::MAX
                            } else if a == i32::MIN && b == -1 {
                                i32::MIN as u32
                            } else {
                                (a / b) as u32
                            }
                        }
                        5 => r1.checked_div(r2).unwrap_or(u32::MAX),
                        6 => {
                            if b == 0 {
                                r1
                            } else if a == i32::MIN && b == -1 {
                                0
                            } else {
                                (a % b) as u32
                            }
                        }
                        7 => r1.checked_rem(r2).unwrap_or(r1),
                        _ => unreachable!(),
                    };
                } else {
                    let shamt = r2 & 0x1F;
                    rd_wdata = match (f.f3, f.f7) {
                        (0, 0x00) => r1.wrapping_add(r2),
                        (0, 0x20) => r1.wrapping_sub(r2),
                        (1, 0x00) => r1.wrapping_shl(shamt),
                        (2, 0x00) => u32::from((r1 as i32) < (r2 as i32)),
                        (3, 0x00) => u32::from(r1 < r2),
                        (4, 0x00) => r1 ^ r2,
                        (5, 0x00) => r1.wrapping_shr(shamt),
                        (5, 0x20) => ((r1 as i32).wrapping_shr(shamt)) as u32,
                        (6, 0x00) => r1 | r2,
                        (7, 0x00) => r1 & r2,
                        _ => {
                            return self.trap_rec(
                                order,
                                insn,
                                pc_before,
                                0,
                                rs1_addr,
                                rs2_addr,
                                r1,
                                r2,
                                true,
                                "illegal_op".into(),
                            );
                        }
                    };
                }
            }
            0x73 => {
                let is_ebreak = insn == encode::ebreak();
                return self.trap_rec(
                    order,
                    insn,
                    pc_before,
                    0,
                    rs1_addr,
                    rs2_addr,
                    r1,
                    r2,
                    !is_ebreak,
                    if is_ebreak {
                        "ebreak".into()
                    } else {
                        "system_trap".into()
                    },
                );
            }
            _ => {
                return self.trap_rec(
                    order,
                    insn,
                    pc_before,
                    0,
                    rs1_addr,
                    rs2_addr,
                    r1,
                    r2,
                    true,
                    "illegal_insn".into(),
                );
            }
        }

        if rd_addr == 0 {
            rd_wdata = 0;
        } else {
            self.regs[rd_addr as usize] = rd_wdata;
        }
        self.pc = next_pc;

        RvfiRecord {
            valid: true,
            order,
            insn,
            trap: false,
            halt: false,
            intr: false,
            mode: self.mode.rvfi_bits(),
            ixl: 1,
            rs1_addr,
            rs2_addr,
            rs1_rdata: r1,
            rs2_rdata: r2,
            rd_addr,
            rd_wdata,
            pc_rdata: pc_before,
            pc_wdata: next_pc,
            mem_addr,
            mem_rmask,
            mem_wmask,
            mem_rdata,
            mem_wdata,
            trap_cause: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn trap_rec(
        &self,
        order: u64,
        insn: u32,
        pc: u32,
        mem_addr: u32,
        rs1_addr: u8,
        rs2_addr: u8,
        rs1_rdata: u32,
        rs2_rdata: u32,
        trap: bool,
        cause: String,
    ) -> RvfiRecord {
        RvfiRecord {
            valid: true,
            order,
            insn,
            trap,
            halt: true,
            intr: false,
            mode: self.mode.rvfi_bits(),
            ixl: 1,
            rs1_addr,
            rs2_addr,
            rs1_rdata,
            rs2_rdata,
            rd_addr: 0,
            rd_wdata: 0,
            pc_rdata: pc,
            pc_wdata: pc,
            mem_addr,
            mem_rmask: 0,
            mem_wmask: 0,
            mem_rdata: 0,
            mem_wdata: 0,
            trap_cause: Some(cause),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockstepReport {
    pub suite_name: String,
    pub passed: bool,
    pub instructions_retired: u64,
    pub trapped: bool,
    pub trap_cause: Option<String>,
    pub mismatch_detail: Option<String>,
    pub final_regs: Vec<u32>,
    pub rvfi_invariants_ok: bool,
}

/// Run `program` simultaneously on `RvfiCpu` (production `ep_chip::Cpu`) and `GoldenRv32imRef`
/// in strict instruction-by-instruction lockstep, verifying every RVFI field & GPR.
#[allow(clippy::too_many_arguments)]
pub fn run_lockstep_differential(
    suite_name: impl Into<String>,
    program: &[u32],
    memory_bytes: usize,
    base: u32,
    start_pc: u32,
    isa: CpuIsa,
    mode: PrivilegeMode,
    pmp: PmpUnit,
    max_steps: u64,
) -> Result<(LockstepReport, Vec<RvfiRecord>), String> {
    let suite_name = suite_name.into();
    let mut dut = RvfiCpu::new(
        program,
        memory_bytes,
        base,
        start_pc,
        isa,
        mode,
        pmp.clone(),
    )
    .map_err(|e| e.to_string())?;
    let mut golden = GoldenRv32imRef::new(program, memory_bytes, base, start_pc, isa, mode, pmp);

    let mut mismatch_detail = None;
    let mut trapped = false;
    let mut trap_cause = None;

    for _ in 0..max_steps {
        let dut_step = dut.step().map_err(|e| e.to_string())?;
        let dut_rec = match &dut_step {
            RvfiStepOutcome::Retired(r)
            | RvfiStepOutcome::Stopped(r, _)
            | RvfiStepOutcome::PmpTrap(r, _) => r.clone(),
        };
        let gold_rec = golden.step_rvfi();

        // Compare every architectural RVFI signal (ignoring free-form trap text wording)
        let rvfi_eq = dut_rec.valid == gold_rec.valid
            && dut_rec.order == gold_rec.order
            && dut_rec.insn == gold_rec.insn
            && dut_rec.trap == gold_rec.trap
            && dut_rec.halt == gold_rec.halt
            && dut_rec.mode == gold_rec.mode
            && dut_rec.rs1_addr == gold_rec.rs1_addr
            && dut_rec.rs2_addr == gold_rec.rs2_addr
            && dut_rec.rs1_rdata == gold_rec.rs1_rdata
            && dut_rec.rs2_rdata == gold_rec.rs2_rdata
            && dut_rec.rd_addr == gold_rec.rd_addr
            && dut_rec.rd_wdata == gold_rec.rd_wdata
            && dut_rec.pc_rdata == gold_rec.pc_rdata
            && dut_rec.pc_wdata == gold_rec.pc_wdata
            && dut_rec.mem_addr == gold_rec.mem_addr
            && dut_rec.mem_rmask == gold_rec.mem_rmask
            && dut_rec.mem_wmask == gold_rec.mem_wmask
            && dut_rec.mem_rdata == gold_rec.mem_rdata
            && dut_rec.mem_wdata == gold_rec.mem_wdata;

        if !rvfi_eq {
            mismatch_detail = Some(format!(
                "RVFI mismatch at order {}: dut={dut_rec:?}, golden={gold_rec:?}",
                dut_rec.order
            ));
            break;
        }
        if dut.regs_u32() != golden.regs {
            mismatch_detail = Some(format!(
                "GPR file mismatch after order {}: dut={:?}, golden={:?}",
                dut_rec.order,
                dut.regs_u32(),
                golden.regs
            ));
            break;
        }
        if dut_rec.halt {
            trapped = dut_rec.trap;
            trap_cause = dut_rec.trap_cause.clone();
            break;
        }
    }

    let records = dut.records().to_vec();
    let inv_res = verify_rvfi_invariants(&records);
    let rvfi_invariants_ok = inv_res.is_ok();
    if mismatch_detail.is_none() {
        if let Err(e) = inv_res {
            mismatch_detail = Some(e);
        }
    }

    let report = LockstepReport {
        suite_name,
        passed: mismatch_detail.is_none(),
        instructions_retired: records.len() as u64,
        trapped,
        trap_cause,
        mismatch_detail,
        final_regs: dut.regs_u32(),
        rvfi_invariants_ok,
    };
    Ok((report, records))
}

// ---------------------------------------------------------------------------
// Automated RV32IM ISA Compliance + PMP Suite
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceSuiteReport {
    pub suites_run: usize,
    pub suites_passed: usize,
    pub total_instructions_verified: u64,
    pub all_passed: bool,
    pub results: Vec<LockstepReport>,
}

fn prog_alu_imm() -> Vec<u32> {
    vec![
        encode::op_imm(0, 0, 0, 123),       // addi x0, x0, 123 (x0 stays 0)
        encode::op_imm(0, 1, 0, -10),       // x1 = -10
        encode::op_imm(2, 2, 1, -5),        // slti x2, x1, -5 -> 1
        encode::op_imm(3, 3, 1, 5),         // sltiu x3, x1, 5 -> 0 (unsigned -10 > 5)
        encode::op_imm(4, 4, 1, 0xFF),      // xori x4, x1, 0xFF
        encode::op_imm(6, 5, 0, 0x55),      // ori x5, x0, 0x55
        encode::op_imm(7, 6, 5, 0x0F),      // andi x6, x5, 0x0F -> 0x05
        encode::op_imm(1, 7, 6, 4),         // slli x7, x6, 4 -> 0x50
        encode::op_imm(5, 8, 7, 2),         // srli x8, x7, 2 -> 0x14
        encode::op_imm(5, 9, 1, 0x400 | 1), // srai x9, x1, 1 -> -5
        encode::u_lui(10, 0x12345),         // lui x10, 0x12345 -> 0x12345000
        encode::u_auipc(11, 0x00001),       // auipc x11, 1 -> pc + 0x1000
        encode::ebreak(),
    ]
}

fn prog_alu_reg() -> Vec<u32> {
    vec![
        encode::op_imm(0, 1, 0, 25),               // x1 = 25
        encode::op_imm(0, 2, 0, -7),               // x2 = -7
        encode::r_type(0x00, 2, 1, 0, 3, 0x33),    // add x3 = 18
        encode::r_type(0x20, 2, 1, 0, 4, 0x33),    // sub x4 = 32
        encode::r_type(0x00, 2, 1, 2, 5, 0x33),    // slt x5 = (25 < -7) = 0
        encode::r_type(0x00, 2, 1, 3, 6, 0x33),    // sltu x6 = (25 < 0xfffffff9) = 1
        encode::r_type(0x00, 2, 1, 4, 7, 0x33),    // xor
        encode::r_type(0x00, 2, 1, 6, 8, 0x33),    // or
        encode::r_type(0x00, 2, 1, 7, 9, 0x33),    // and
        encode::op_imm(0, 10, 0, 3),               // shamt = 3
        encode::r_type(0x00, 10, 1, 1, 11, 0x33),  // sll x11 = 25 << 3 = 200
        encode::r_type(0x00, 10, 11, 5, 12, 0x33), // srl x12 = 25
        encode::r_type(0x20, 10, 2, 5, 13, 0x33),  // sra x13 = -7 >> 3 = -1
        encode::ebreak(),
    ]
}

fn prog_branches_jumps() -> Vec<u32> {
    vec![
        encode::op_imm(0, 1, 0, 5), // 0x00: x1 = 5 (loop counter)
        encode::op_imm(0, 2, 0, 0), // 0x04: x2 = 0 (sum)
        // loop at 0x08:
        encode::r_type(0x00, 1, 2, 0, 2, 0x33), // 0x08: x2 += x1
        encode::op_imm(0, 1, 1, -1),            // 0x0C: x1 -= 1
        encode::b_type(-8, 0, 1, 1, 0x63),      // 0x10: bne x1, x0, -8 (to 0x08)
        encode::b_type(8, 0, 1, 0, 0x63),       // 0x14: beq x1, x0, +8 (skip 0x18)
        encode::op_imm(0, 2, 0, 999),           // 0x18: skipped
        encode::j_type(8, 3, 0x6f),             // 0x1C: jal x3, +8 (to 0x24, x3=0x20)
        encode::op_imm(0, 2, 0, 888),           // 0x20: skipped
        encode::op_imm(0, 4, 0, 0x31),          // 0x24: target 0x30 | 1 (test JALR LSB clear)
        encode::i_type(0, 4, 0, 5, 0x67),       // 0x28: jalr x5, 0(x4) -> 0x30
        encode::op_imm(0, 2, 0, 777),           // 0x2C: skipped
        encode::ebreak(),                       // 0x30: halt (x2 == 15)
    ]
}

fn prog_load_store() -> Vec<u32> {
    vec![
        encode::op_imm(0, 1, 0, 0x100),   // x1 = 0x100 (data buffer)
        encode::u_lui(2, 0x89ABC),        // x2 = 0x89ABC000
        encode::op_imm(0, 2, 2, 0x7EF),   // x2 = 0x89ABC7EF
        encode::s_type(0, 2, 1, 2, 0x23), // sw x2, 0(x1)
        encode::i_type(0, 1, 2, 3, 0x03), // lw x3, 0(x1) == 0x89ABC7EF
        encode::i_type(0, 1, 0, 4, 0x03), // lb x4, 0(x1) == sign-ext(0xEF) = -17
        encode::i_type(0, 1, 4, 5, 0x03), // lbu x5, 0(x1) == 0xEF
        encode::i_type(2, 1, 1, 6, 0x03), // lh x6, 2(x1) == sign-ext(0x89AB)
        encode::i_type(2, 1, 5, 7, 0x03), // lhu x7, 2(x1) == 0x89AB
        encode::op_imm(0, 8, 0, 0x5A),
        encode::s_type(5, 8, 1, 0, 0x23), // sb x8, 5(x1) (byte lane 1!)
        encode::i_type(5, 1, 4, 9, 0x03), // lbu x9, 5(x1) == 0x5A
        encode::op_imm(0, 10, 0, 0x123),
        encode::s_type(6, 10, 1, 1, 0x23), // sh x10, 6(x1) (halfword lane 2!)
        encode::i_type(6, 1, 5, 11, 0x03), // lhu x11, 6(x1) == 0x0123
        encode::ebreak(),
    ]
}

fn prog_m_ext_edge_cases() -> Vec<u32> {
    vec![
        encode::u_lui(1, 0x80000),     // x1 = 0x80000000 (i32::MIN)
        encode::op_imm(0, 2, 0, -1),   // x2 = -1
        encode::op_imm(0, 3, 0, 0),    // x3 = 0
        encode::op_imm(0, 4, 0, 1234), // x4 = 1234
        encode::op_imm(0, 5, 0, -567), // x5 = -567
        encode::m_ext(0, 6, 4, 5),     // mul
        encode::m_ext(1, 7, 4, 5),     // mulh
        encode::m_ext(2, 8, 5, 4),     // mulhsu
        encode::m_ext(3, 9, 1, 2),     // mulhu
        encode::m_ext(4, 10, 1, 2),    // div INT_MIN / -1 == INT_MIN
        encode::m_ext(6, 11, 1, 2),    // rem INT_MIN % -1 == 0
        encode::m_ext(4, 12, 4, 3),    // div by 0 == -1
        encode::m_ext(5, 13, 4, 3),    // divu by 0 == 0xFFFF_FFFF
        encode::m_ext(6, 14, 4, 3),    // rem by 0 == 1234
        encode::m_ext(7, 15, 4, 3),    // remu by 0 == 1234
        encode::ebreak(),
    ]
}

fn prog_pmp_store_violation() -> Vec<u32> {
    vec![
        encode::op_imm(0, 1, 0, 0x100), // allowed RW data region [0x100..0x180)
        encode::op_imm(0, 2, 0, 42),
        encode::s_type(0, 2, 1, 2, 0x23), // sw x2, 0(x1) -> succeeds
        encode::i_type(0, 1, 2, 3, 0x03), // lw x3, 0(x1) -> succeeds (42)
        encode::op_imm(0, 4, 0, 0x200),   // read-only region [0x200..0x280)
        encode::s_type(0, 2, 4, 2, 0x23), // sw x2, 0(x4) -> MUST PMP TRAP!
        encode::ebreak(),
    ]
}

/// Run the full automated RV32IM compliance + lockstep differential + PMP suite.
pub fn run_rv32im_compliance_suite(filter: Option<&str>) -> Result<ComplianceSuiteReport, String> {
    let mut results = Vec::new();
    let want =
        |name: &str| -> bool { matches!(filter, None | Some("all")) || filter == Some(name) };

    let run_one = |name: &str,
                   prog: &[u32],
                   isa: CpuIsa,
                   mode: PrivilegeMode,
                   pmp: PmpUnit,
                   expect_trap: bool,
                   check_regs: &dyn Fn(&[u32]) -> bool|
     -> Result<LockstepReport, String> {
        let (mut rep, _) = run_lockstep_differential(name, prog, 4096, 0, 0, isa, mode, pmp, 512)?;
        if rep.trapped != expect_trap {
            rep.passed = false;
            rep.mismatch_detail = Some(format!(
                "suite '{name}' expected trapped={expect_trap}, got {}",
                rep.trapped
            ));
        } else if rep.passed && !check_regs(&rep.final_regs) {
            rep.passed = false;
            rep.mismatch_detail = Some(format!("suite '{name}' architectural assertion failed"));
        }
        Ok(rep)
    };

    if want("alu_imm") {
        let prog = prog_alu_imm();
        results.push(run_one(
            "alu_imm",
            &prog,
            CpuIsa::Rv32i,
            PrivilegeMode::Machine,
            PmpUnit::new(),
            false,
            &|r| {
                r[0] == 0
                    && r[2] == 1
                    && r[3] == 0
                    && r[6] == 0x05
                    && r[7] == 0x50
                    && r[8] == 0x14
                    && r[9] == (-5i32) as u32
                    && r[10] == 0x1234_5000
            },
        )?);
    }

    if want("alu_reg") {
        let prog = prog_alu_reg();
        results.push(run_one(
            "alu_reg",
            &prog,
            CpuIsa::Rv32i,
            PrivilegeMode::Machine,
            PmpUnit::new(),
            false,
            &|r| {
                r[3] == 18
                    && r[4] == 32
                    && r[5] == 0
                    && r[6] == 1
                    && r[11] == 200
                    && r[12] == 25
                    && r[13] == u32::MAX
            },
        )?);
    }

    if want("branches_jumps") {
        let prog = prog_branches_jumps();
        results.push(run_one(
            "branches_jumps",
            &prog,
            CpuIsa::Rv32i,
            PrivilegeMode::Machine,
            PmpUnit::new(),
            false,
            &|r| r[2] == 15 && r[3] == 0x20 && r[5] == 0x2C,
        )?);
    }

    if want("load_store") {
        let prog = prog_load_store();
        results.push(run_one(
            "load_store",
            &prog,
            CpuIsa::Rv32i,
            PrivilegeMode::Machine,
            PmpUnit::new(),
            false,
            &|r| {
                r[3] == 0x89AB_C7EF
                    && r[4] == (-17i32) as u32
                    && r[5] == 0xEF
                    && r[7] == 0x89AB
                    && r[9] == 0x5A
                    && r[11] == 0x0123
            },
        )?);
    }

    if want("m_ext_edge_cases") {
        let prog = prog_m_ext_edge_cases();
        results.push(run_one(
            "m_ext_edge_cases",
            &prog,
            CpuIsa::Rv32im,
            PrivilegeMode::Machine,
            PmpUnit::new(),
            false,
            &|r| {
                r[6] == (1234i32 * -567i32) as u32
                    && r[10] == i32::MIN as u32
                    && r[11] == 0
                    && r[12] == u32::MAX
                    && r[13] == u32::MAX
                    && r[14] == 1234
                    && r[15] == 1234
            },
        )?);
    }

    if want("pmp_isolation") {
        let mut pmp = PmpUnit::new();
        // Region 0 (TOR [0x000, 0x100)): RX code
        pmp.set_entry(0, PmpEntry::tor(0x100, true, false, true, false)?)?;
        // Region 1 (NAPOT [0x100, 0x180)): RW data
        pmp.set_entry(1, PmpEntry::napot(0x100, 128, true, true, false, false)?)?;
        // Region 2 (NAPOT [0x200, 0x280)): R-only protected region (locked!)
        pmp.set_entry(2, PmpEntry::napot(0x200, 128, true, false, false, true)?)?;

        let prog = prog_pmp_store_violation();
        results.push(run_one(
            "pmp_isolation",
            &prog,
            CpuIsa::Rv32im,
            PrivilegeMode::User,
            pmp,
            true,
            &|r| r[3] == 42,
        )?);
    }

    if want("rv32i_rejects_m_ext") {
        let prog = vec![
            encode::op_imm(0, 1, 0, 6),
            encode::op_imm(0, 2, 0, 7),
            encode::m_ext(0, 3, 1, 2), // illegal on strict RV32I
            encode::ebreak(),
        ];
        results.push(run_one(
            "rv32i_rejects_m_ext",
            &prog,
            CpuIsa::Rv32i,
            PrivilegeMode::Machine,
            PmpUnit::new(),
            true,
            &|r| r[1] == 6 && r[2] == 7 && r[3] == 0,
        )?);
    }

    if results.is_empty() {
        return Err(format!(
            "unknown rvfiCompliance suite filter '{}'",
            filter.unwrap_or("")
        ));
    }

    let suites_run = results.len();
    let suites_passed = results.iter().filter(|r| r.passed).count();
    let total_instructions_verified = results.iter().map(|r| r.instructions_retired).sum();
    Ok(ComplianceSuiteReport {
        suites_run,
        suites_passed,
        total_instructions_verified,
        all_passed: suites_run == suites_passed,
        results,
    })
}
