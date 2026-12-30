//! TODO V3-051 — Full Privileged `RV32IMAC_Zicsr_Zifencei` & `RV64IMAFDC` (`RV64GC`)
//! Processor Core with M/S/U Modes, `medeleg`/`mideleg`, Sv32/Sv39 MMU (ASID ITLB/DTLB),
//! Coherent L1/L2 MESI Caches, BTB + Gshare Branch Predictor, PMP64, CLINT, PLIC, and UART.
//!
//! Pure Rust, `#![forbid(unsafe_code)]`, deterministic, and `wasm32-unknown-unknown`-compatible.

#![forbid(unsafe_code)]

use crate::isa::{
    decode, expand_rvc, nan_box_f32, unbox_f32, CANONICAL_QNAN_F32, CANONICAL_QNAN_F64,
};
use crate::mmu_cache::{
    BranchPredictor, BranchPredictorStats, CacheConfig, CacheStats, Clint, CoherentCacheHierarchy,
    MmuAccessKind, MmuFaultKind, MmuStats, MmuTransCtx, MmuUnit, Plic, Pmp64Unit, CLINT_BASE,
    PLIC_BASE, UART0_BASE,
};
use crate::rvfi_pmp::PrivilegeMode;
use serde::{Deserialize, Serialize};

/// Register width profile for [`Rv64GcCore`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RvXlen {
    Xlen32 = 32,
    Xlen64 = 64,
}

impl RvXlen {
    #[inline]
    pub const fn bits(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn mask(self) -> u64 {
        match self {
            Self::Xlen32 => 0xFFFF_FFFF,
            Self::Xlen64 => u64::MAX,
        }
    }
}

/// Configuration for [`Rv64GcCore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rv64GcConfig {
    pub xlen: RvXlen,
    pub phys_base: u64,
    pub ram_bytes: usize,
    pub tlb_entries: usize,
    pub l1i: CacheConfig,
    pub l1d: CacheConfig,
    pub l2: CacheConfig,
    pub btb_entries: usize,
    pub pht_entries: usize,
}

impl Default for Rv64GcConfig {
    fn default() -> Self {
        Self {
            xlen: RvXlen::Xlen64,
            phys_base: 0x8000_0000,
            ram_bytes: 256 * 1024,
            tlb_entries: 32,
            l1i: CacheConfig {
                sets: 16,
                ways: 4,
                line_bytes: 64,
            },
            l1d: CacheConfig {
                sets: 16,
                ways: 4,
                line_bytes: 64,
            },
            l2: CacheConfig {
                sets: 64,
                ways: 4,
                line_bytes: 64,
            },
            btb_entries: 64,
            pht_entries: 128,
        }
    }
}

/// Architectural trap record raised inside [`Rv64GcCore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreTrap {
    pub is_interrupt: bool,
    pub cause_code: u64,
    pub tval: u64,
    pub epc: u64,
    pub target_mode: PrivilegeMode,
    pub detail: String,
}

/// Step outcome for [`Rv64GcCore::step`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreStepOutcome {
    Retired {
        pc: u64,
        next_pc: u64,
        raw_insn: u32,
        compressed: bool,
    },
    Trapped(CoreTrap),
    Breakpoint {
        pc: u64,
        raw_insn: u32,
    },
    Wfi,
}

/// Runtime telemetry snapshot from [`Rv64GcCore`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreTelemetry {
    pub retired: u64,
    pub cycles: u64,
    pub mode: PrivilegeMode,
    pub mmu: MmuStats,
    pub l1i: CacheStats,
    pub l1d: CacheStats,
    pub l2: CacheStats,
    pub branch_predictor: BranchPredictorStats,
    pub uart_tx_utf8: String,
    pub trap_count: usize,
}

/// Privileged CSR bank supporting M/S/U modes, delegation, interrupts, FPU, and counters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CsrBank {
    pub mstatus: u64,
    pub misa: u64,
    pub medeleg: u64,
    pub mideleg: u64,
    pub mie: u64,
    pub mip: u64,
    pub mtvec: u64,
    pub mscratch: u64,
    pub mepc: u64,
    pub mcause: u64,
    pub mtval: u64,
    pub stvec: u64,
    pub sscratch: u64,
    pub sepc: u64,
    pub scause: u64,
    pub stval: u64,
    pub satp: u64,
    pub fcsr: u32,
    pub mhartid: u64,
    pub mcycle: u64,
    pub minstret: u64,
}

impl CsrBank {
    pub fn new(xlen: RvXlen) -> Self {
        let misa = match xlen {
            // RV32IMACSU
            RvXlen::Xlen32 => {
                (1u64 << 30) | (1 << 0) | (1 << 2) | (1 << 8) | (1 << 12) | (1 << 18) | (1 << 20)
            }
            // RV64IMAFDCSU
            RvXlen::Xlen64 => {
                (2u64 << 62)
                    | (1 << 0)
                    | (1 << 2)
                    | (1 << 3)
                    | (1 << 5)
                    | (1 << 8)
                    | (1 << 12)
                    | (1 << 18)
                    | (1 << 20)
            }
        };
        // FS=Dirty/Initial (bit 13 = 1 -> 0b01 << 13) so F/D instructions work out of reset.
        let mstatus = (1u64 << 13)
            | if xlen == RvXlen::Xlen64 {
                (2u64 << 32) | (2u64 << 34)
            } else {
                0
            };
        Self {
            mstatus,
            misa,
            medeleg: 0,
            mideleg: 0,
            mie: 0,
            mip: 0,
            mtvec: 0,
            mscratch: 0,
            mepc: 0,
            mcause: 0,
            mtval: 0,
            stvec: 0,
            sscratch: 0,
            sepc: 0,
            scause: 0,
            stval: 0,
            satp: 0,
            fcsr: 0,
            mhartid: 0,
            mcycle: 0,
            minstret: 0,
        }
    }
}

// `mstatus` bit positions (RISC-V Privileged Spec v1.12).
const MSTATUS_SIE: u64 = 1 << 1;
const MSTATUS_MIE: u64 = 1 << 3;
const MSTATUS_SPIE: u64 = 1 << 5;
const MSTATUS_MPIE: u64 = 1 << 7;
const MSTATUS_SPP: u64 = 1 << 8;
const MSTATUS_MPP_SHIFT: u64 = 11;
const MSTATUS_MPP_MASK: u64 = 3 << MSTATUS_MPP_SHIFT;
const MSTATUS_MPRV: u64 = 1 << 17;
const MSTATUS_SUM: u64 = 1 << 18;
const MSTATUS_MXR: u64 = 1 << 19;
const SSTATUS_MASK: u64 =
    MSTATUS_SIE | MSTATUS_SPIE | MSTATUS_SPP | MSTATUS_SUM | MSTATUS_MXR | (3 << 13) | (3u64 << 32);

// Interrupt cause codes.
const IRQ_S_SOFT: u64 = 1;
const IRQ_M_SOFT: u64 = 3;
const IRQ_S_TIMER: u64 = 5;
const IRQ_M_TIMER: u64 = 7;
const IRQ_S_EXT: u64 = 9;
const IRQ_M_EXT: u64 = 11;

// `fflags` bits.
pub const FFLAG_NX: u8 = 1 << 0;
pub const FFLAG_UF: u8 = 1 << 1;
pub const FFLAG_OF: u8 = 1 << 2;
pub const FFLAG_DZ: u8 = 1 << 3;
pub const FFLAG_NV: u8 = 1 << 4;

/// Full `RV32IMAC_Zicsr_Zifencei` / `RV64IMAFDC` core with MMU, caches, branch predictor,
/// PMP64, CLINT, PLIC, and memory-mapped UART0 (`0x1000_0000`).
pub struct Rv64GcCore {
    pub config: Rv64GcConfig,
    pub x: [u64; 32],
    pub f: [u64; 32],
    pub pc: u64,
    pub mode: PrivilegeMode,
    pub csrs: CsrBank,
    pub pmp: Pmp64Unit,
    pub mmu: MmuUnit,
    pub caches: CoherentCacheHierarchy,
    pub bpred: BranchPredictor,
    pub clint: Clint,
    pub plic: Plic,
    pub ram: Vec<u8>,
    pub uart_tx: Vec<u8>,
    pub reservation: Option<u64>,
    pub trap_log: Vec<CoreTrap>,
    pub ebreak_stops: bool,
    pub halted: bool,
    pub retired: u64,
    pub cycles: u64,
}

impl Rv64GcCore {
    pub fn new(config: Rv64GcConfig, start_pc: u64) -> Result<Self, String> {
        if config.ram_bytes < 4096 {
            return Err("Rv64GcCore requires ram_bytes >= 4096".into());
        }
        let mmu = MmuUnit::new(config.tlb_entries)?;
        let caches =
            CoherentCacheHierarchy::new(config.l1i.clone(), config.l1d.clone(), config.l2.clone())?;
        let bpred = BranchPredictor::new(config.btb_entries, config.pht_entries)?;
        let xlen = config.xlen;
        let pc = start_pc & xlen.mask();
        Ok(Self {
            ram: vec![0u8; config.ram_bytes],
            config,
            x: [0u64; 32],
            f: [0u64; 32],
            pc,
            mode: PrivilegeMode::Machine,
            csrs: CsrBank::new(xlen),
            pmp: Pmp64Unit::new(),
            mmu,
            caches,
            bpred,
            clint: Clint::new(),
            plic: Plic::new(),
            uart_tx: Vec::new(),
            reservation: None,
            trap_log: Vec::new(),
            ebreak_stops: true,
            halted: false,
            retired: 0,
            cycles: 0,
        })
    }

    pub fn load_bytes(&mut self, phys_addr: u64, data: &[u8]) -> Result<(), String> {
        let off = phys_addr
            .checked_sub(self.config.phys_base)
            .ok_or_else(|| format!("load_bytes PA 0x{phys_addr:x} below phys_base"))?
            as usize;
        let end = off
            .checked_add(data.len())
            .filter(|&e| e <= self.ram.len())
            .ok_or_else(|| {
                format!(
                    "load_bytes PA 0x{phys_addr:x} ({}B) exceeds RAM",
                    data.len()
                )
            })?;
        self.ram[off..end].copy_from_slice(data);
        Ok(())
    }

    pub fn write_phys_u64_raw(&mut self, phys_addr: u64, val: u64) -> Result<(), String> {
        self.load_bytes(phys_addr, &val.to_le_bytes())
    }

    pub fn read_phys_u64_raw(&self, phys_addr: u64) -> Result<u64, String> {
        let off = phys_addr
            .checked_sub(self.config.phys_base)
            .ok_or_else(|| format!("read PA 0x{phys_addr:x} below phys_base"))?
            as usize;
        let end = off
            .checked_add(8)
            .filter(|&e| e <= self.ram.len())
            .ok_or_else(|| format!("read PA 0x{phys_addr:x} exceeds RAM"))?;
        let mut b = [0u8; 8];
        b.copy_from_slice(&self.ram[off..end]);
        Ok(u64::from_le_bytes(b))
    }

    pub fn uart_tx_utf8(&self) -> String {
        String::from_utf8_lossy(&self.uart_tx).into_owned()
    }

    pub fn telemetry(&self) -> CoreTelemetry {
        CoreTelemetry {
            retired: self.retired,
            cycles: self.cycles,
            mode: self.mode,
            mmu: self.mmu.stats.clone(),
            l1i: self.caches.l1i.stats.clone(),
            l1d: self.caches.l1d.stats.clone(),
            l2: self.caches.l2.stats.clone(),
            branch_predictor: self.bpred.stats(),
            uart_tx_utf8: self.uart_tx_utf8(),
            trap_count: self.trap_log.len(),
        }
    }

    #[inline]
    fn norm_x(&self, val: u64) -> u64 {
        match self.config.xlen {
            RvXlen::Xlen32 => val as u32 as u64,
            RvXlen::Xlen64 => val,
        }
    }

    #[inline]
    fn set_x(&mut self, rd: usize, val: u64) {
        if rd != 0 {
            self.x[rd] = self.norm_x(val);
        }
    }

    #[inline]
    fn eff_data_mode(&self) -> PrivilegeMode {
        if self.mode == PrivilegeMode::Machine && (self.csrs.mstatus & MSTATUS_MPRV) != 0 {
            let mpp = ((self.csrs.mstatus & MSTATUS_MPP_MASK) >> MSTATUS_MPP_SHIFT) as u8;
            PrivilegeMode::from_bits(mpp).unwrap_or(PrivilegeMode::Machine)
        } else {
            self.mode
        }
    }

    fn read_phys_sized(&self, pa: u64, size: usize) -> Result<u64, String> {
        // MMIO peripherals.
        if (UART0_BASE..UART0_BASE + 0x100).contains(&pa) {
            let off = pa - UART0_BASE;
            return Ok(match off {
                0x05 => 0x60, // LSR: TX holding register empty + ready.
                _ => 0,
            });
        }
        if (CLINT_BASE..CLINT_BASE + 0x10000).contains(&pa) {
            return Ok(self.clint.read_u64(pa - CLINT_BASE));
        }
        if (PLIC_BASE..PLIC_BASE + 0x40_0000).contains(&pa) {
            let mut plic = self.plic.clone();
            return Ok(u64::from(plic.read_u32(pa - PLIC_BASE)));
        }
        let off = pa
            .checked_sub(self.config.phys_base)
            .ok_or_else(|| format!("PA 0x{pa:x} unmapped"))? as usize;
        let end = off
            .checked_add(size)
            .filter(|&e| e <= self.ram.len())
            .ok_or_else(|| format!("PA 0x{pa:x} (size={size}) out of RAM"))?;
        let mut val = 0u64;
        for (i, &b) in self.ram[off..end].iter().enumerate() {
            val |= u64::from(b) << (i * 8);
        }
        Ok(val)
    }

    fn write_phys_sized(&mut self, pa: u64, size: usize, val: u64) -> Result<(), String> {
        if (UART0_BASE..UART0_BASE + 0x100).contains(&pa) {
            if pa == UART0_BASE {
                self.uart_tx.push((val & 0xFF) as u8);
            }
            return Ok(());
        }
        if (CLINT_BASE..CLINT_BASE + 0x10000).contains(&pa) {
            self.clint.write_u64(pa - CLINT_BASE, val);
            self.sync_irq_lines();
            return Ok(());
        }
        if (PLIC_BASE..PLIC_BASE + 0x40_0000).contains(&pa) {
            self.plic.write_u32(pa - PLIC_BASE, val as u32);
            self.sync_irq_lines();
            return Ok(());
        }
        let off = pa
            .checked_sub(self.config.phys_base)
            .ok_or_else(|| format!("PA 0x{pa:x} unmapped"))? as usize;
        let end = off
            .checked_add(size)
            .filter(|&e| e <= self.ram.len())
            .ok_or_else(|| format!("PA 0x{pa:x} (size={size}) out of RAM"))?;
        let bytes = val.to_le_bytes();
        self.ram[off..end].copy_from_slice(&bytes[..size]);
        // Any intervening store to the reserved granule invalidates LR reservation.
        if let Some(res_pa) = self.reservation {
            if (res_pa & !7) == (pa & !7) {
                self.reservation = None;
            }
        }
        Ok(())
    }

    /// Translate virtual address through MMU + PMP64 (updating L1/L2 caches for data/fetch).
    fn translate_va(
        &mut self,
        va: u64,
        size: u64,
        kind: MmuAccessKind,
        eff_mode: PrivilegeMode,
    ) -> Result<u64, CoreTrap> {
        let sum = (self.csrs.mstatus & MSTATUS_SUM) != 0;
        let mxr = (self.csrs.mstatus & MSTATUS_MXR) != 0;
        let phys_base = self.config.phys_base;
        let ram = &mut self.ram;
        let xlen = self.config.xlen.bits();
        let res = self.mmu.translate(
            MmuTransCtx {
                vaddr: va,
                access_size: size,
                kind,
                eff_mode,
                satp: self.csrs.satp,
                xlen,
                sum,
                mxr,
                pmp: &self.pmp,
            },
            |pa, sz, write_val| {
                let off = pa
                    .checked_sub(phys_base)
                    .ok_or_else(|| format!("PTE PA 0x{pa:x} unmapped"))?
                    as usize;
                let end = off
                    .checked_add(sz)
                    .filter(|&e| e <= ram.len())
                    .ok_or_else(|| format!("PTE PA 0x{pa:x} out of RAM"))?;
                if let Some(v) = write_val {
                    let bs = v.to_le_bytes();
                    ram[off..end].copy_from_slice(&bs[..sz]);
                    Ok(v)
                } else {
                    let mut v = 0u64;
                    for (i, &b) in ram[off..end].iter().enumerate() {
                        v |= u64::from(b) << (i * 8);
                    }
                    Ok(v)
                }
            },
        );
        res.map_err(|f| self.make_trap(false, f.kind.mcause_code(), va, f.detail))
    }

    fn make_trap(
        &self,
        is_interrupt: bool,
        cause_code: u64,
        tval: u64,
        detail: String,
    ) -> CoreTrap {
        let target_mode = self.mode.delegate_target(
            cause_code,
            is_interrupt,
            self.csrs.medeleg,
            self.csrs.mideleg,
        );
        CoreTrap {
            is_interrupt,
            cause_code,
            tval,
            epc: self.pc,
            target_mode,
            detail,
        }
    }

    fn commit_trap(&mut self, trap: CoreTrap) -> CoreStepOutcome {
        self.reservation = None;
        let msb = match self.config.xlen {
            RvXlen::Xlen32 => 1u64 << 31,
            RvXlen::Xlen64 => 1u64 << 63,
        };
        let cause_reg = if trap.is_interrupt {
            msb | trap.cause_code
        } else {
            trap.cause_code
        };
        match trap.target_mode {
            PrivilegeMode::Supervisor => {
                self.csrs.sepc = trap.epc;
                self.csrs.scause = cause_reg;
                self.csrs.stval = trap.tval;
                let sie = (self.csrs.mstatus & MSTATUS_SIE) != 0;
                let spp = u64::from(self.mode == PrivilegeMode::Supervisor);
                self.csrs.mstatus &= !(MSTATUS_SIE | MSTATUS_SPIE | MSTATUS_SPP);
                if sie {
                    self.csrs.mstatus |= MSTATUS_SPIE;
                }
                if spp != 0 {
                    self.csrs.mstatus |= MSTATUS_SPP;
                }
                self.mode = PrivilegeMode::Supervisor;
                let tvec = self.csrs.stvec;
                let base = tvec & !3;
                let vec_mode = tvec & 3;
                self.pc = if trap.is_interrupt && vec_mode == 1 {
                    base.wrapping_add(4 * trap.cause_code)
                } else {
                    base
                };
            }
            _ => {
                self.csrs.mepc = trap.epc;
                self.csrs.mcause = cause_reg;
                self.csrs.mtval = trap.tval;
                let mie = (self.csrs.mstatus & MSTATUS_MIE) != 0;
                let mpp = self.mode.rvfi_bits() as u64;
                self.csrs.mstatus &= !(MSTATUS_MIE | MSTATUS_MPIE | MSTATUS_MPP_MASK);
                if mie {
                    self.csrs.mstatus |= MSTATUS_MPIE;
                }
                self.csrs.mstatus |= mpp << MSTATUS_MPP_SHIFT;
                self.mode = PrivilegeMode::Machine;
                let tvec = self.csrs.mtvec;
                let base = tvec & !3;
                let vec_mode = tvec & 3;
                self.pc = if trap.is_interrupt && vec_mode == 1 {
                    base.wrapping_add(4 * trap.cause_code)
                } else {
                    base
                };
            }
        }
        self.trap_log.push(trap.clone());
        CoreStepOutcome::Trapped(trap)
    }

    pub fn sync_irq_lines(&mut self) {
        let mut mip = self.csrs.mip
            & !((1 << IRQ_M_TIMER) | (1 << IRQ_M_SOFT) | (1 << IRQ_M_EXT) | (1 << IRQ_S_EXT));
        if self.clint.timer_irq_pending() {
            mip |= 1 << IRQ_M_TIMER;
        }
        if self.clint.sw_irq_pending() {
            mip |= 1 << IRQ_M_SOFT;
        }
        if self.plic.m_ext_irq_pending() {
            mip |= 1 << IRQ_M_EXT;
        }
        if self.plic.s_ext_irq_pending() {
            mip |= 1 << IRQ_S_EXT;
        }
        self.csrs.mip = mip;
    }

    fn pending_interrupt(&mut self) -> Option<u64> {
        self.sync_irq_lines();
        let active = self.csrs.mip & self.csrs.mie;
        if active == 0 {
            return None;
        }
        let prio_order = [
            IRQ_M_EXT,
            IRQ_M_SOFT,
            IRQ_M_TIMER,
            IRQ_S_EXT,
            IRQ_S_SOFT,
            IRQ_S_TIMER,
        ];
        for code in prio_order {
            if (active & (1u64 << code)) == 0 {
                continue;
            }
            let target =
                self.mode
                    .delegate_target(code, true, self.csrs.medeleg, self.csrs.mideleg);
            let enabled = match (target, self.mode) {
                (PrivilegeMode::Machine, PrivilegeMode::Machine) => {
                    (self.csrs.mstatus & MSTATUS_MIE) != 0
                }
                (PrivilegeMode::Machine, _) => true,
                (PrivilegeMode::Supervisor, PrivilegeMode::Machine) => false,
                (PrivilegeMode::Supervisor, PrivilegeMode::Supervisor) => {
                    (self.csrs.mstatus & MSTATUS_SIE) != 0
                }
                (PrivilegeMode::Supervisor, PrivilegeMode::User) => true,
                _ => false,
            };
            if enabled {
                return Some(code);
            }
        }
        None
    }

    fn read_csr(&self, addr: u16) -> Result<u64, String> {
        let xlen = self.config.xlen.bits();
        let v = match addr {
            0x001 => u64::from(self.csrs.fcsr & 0x1F),
            0x002 => u64::from((self.csrs.fcsr >> 5) & 0x7),
            0x003 => u64::from(self.csrs.fcsr & 0xFF),
            0x100 => self.csrs.mstatus & SSTATUS_MASK,
            0x104 => self.csrs.mie & self.csrs.mideleg,
            0x105 => self.csrs.stvec,
            0x140 => self.csrs.sscratch,
            0x141 => self.csrs.sepc,
            0x142 => self.csrs.scause,
            0x143 => self.csrs.stval,
            0x144 => self.csrs.mip & self.csrs.mideleg,
            0x180 => self.csrs.satp,
            0x300 => self.csrs.mstatus,
            0x301 => self.csrs.misa,
            0x302 => self.csrs.medeleg,
            0x303 => self.csrs.mideleg,
            0x304 => self.csrs.mie,
            0x305 => self.csrs.mtvec,
            0x340 => self.csrs.mscratch,
            0x341 => self.csrs.mepc,
            0x342 => self.csrs.mcause,
            0x343 => self.csrs.mtval,
            0x344 => self.csrs.mip,
            0x3A0..=0x3A3 => self.pmp.read_cfg_word((addr - 0x3A0) as usize, xlen),
            0x3B0..=0x3BF => self.pmp.entries[(addr - 0x3B0) as usize].pmpaddr,
            0xB00 | 0xC00 => self.csrs.mcycle,
            0xB02 | 0xC02 => self.csrs.minstret,
            0xF14 => self.csrs.mhartid,
            _ => return Err(format!("unimplemented CSR 0x{addr:03x}")),
        };
        Ok(self.norm_x(v))
    }

    fn write_csr(&mut self, addr: u16, val: u64) -> Result<(), String> {
        let req_priv = ((addr >> 8) & 0x3) as u8;
        if self.mode.rvfi_bits() < req_priv {
            return Err(format!(
                "insufficient privilege {:?} for CSR 0x{addr:03x}",
                self.mode
            ));
        }
        let xlen = self.config.xlen.bits();
        let v = self.norm_x(val);
        match addr {
            0x001 => self.csrs.fcsr = (self.csrs.fcsr & !0x1F) | ((v as u32) & 0x1F),
            0x002 => self.csrs.fcsr = (self.csrs.fcsr & !0xE0) | (((v as u32) & 0x7) << 5),
            0x003 => self.csrs.fcsr = (v as u32) & 0xFF,
            0x100 => self.csrs.mstatus = (self.csrs.mstatus & !SSTATUS_MASK) | (v & SSTATUS_MASK),
            0x104 => {
                let d = self.csrs.mideleg;
                self.csrs.mie = (self.csrs.mie & !d) | (v & d);
            }
            0x105 => self.csrs.stvec = v & !2,
            0x140 => self.csrs.sscratch = v,
            0x141 => self.csrs.sepc = v & !1,
            0x142 => self.csrs.scause = v,
            0x143 => self.csrs.stval = v,
            0x144 => {
                let d = self.csrs.mideleg & (1 << IRQ_S_SOFT);
                self.csrs.mip = (self.csrs.mip & !d) | (v & d);
            }
            0x180 => self.csrs.satp = v,
            0x300 => self.csrs.mstatus = v,
            0x301 => {} // WARL read-only misa.
            0x302 => self.csrs.medeleg = v,
            0x303 => self.csrs.mideleg = v,
            0x304 => self.csrs.mie = v,
            0x305 => self.csrs.mtvec = v & !2,
            0x340 => self.csrs.mscratch = v,
            0x341 => self.csrs.mepc = v & !1,
            0x342 => self.csrs.mcause = v,
            0x343 => self.csrs.mtval = v,
            0x344 => {
                let writable = (1 << IRQ_S_SOFT) | (1 << IRQ_S_TIMER) | (1 << IRQ_S_EXT);
                self.csrs.mip = (self.csrs.mip & !writable) | (v & writable);
            }
            0x3A0..=0x3A3 => self.pmp.write_cfg_word((addr - 0x3A0) as usize, v, xlen),
            0x3B0..=0x3BF => self.pmp.write_addr((addr - 0x3B0) as usize, v),
            0xB00 => self.csrs.mcycle = v,
            0xB02 => self.csrs.minstret = v,
            _ => return Err(format!("read-only or unimplemented CSR 0x{addr:03x}")),
        }
        Ok(())
    }

    fn load_mem(&mut self, va: u64, size: usize, signed: bool) -> Result<u64, CoreTrap> {
        let eff = self.eff_data_mode();
        if size > 1 && !va.is_multiple_of(size as u64) {
            return Err(self.make_trap(
                false,
                4, // Load address misaligned
                va,
                format!("misaligned {size}-byte load at VA 0x{va:016x}"),
            ));
        }
        let pa = self.translate_va(va, size as u64, MmuAccessKind::Load, eff)?;
        let hit = self.caches.data_access(pa, false);
        self.cycles += if hit { 0 } else { 4 };
        let raw = self.read_phys_sized(pa, size).map_err(|msg| {
            self.make_trap(false, MmuFaultKind::LoadAccessFault.mcause_code(), va, msg)
        })?;
        if signed && size < 8 {
            let shift = 64 - (size * 8) as u32;
            Ok((((raw << shift) as i64) >> shift) as u64)
        } else {
            Ok(raw)
        }
    }

    fn store_mem(&mut self, va: u64, size: usize, val: u64) -> Result<(), CoreTrap> {
        let eff = self.eff_data_mode();
        if size > 1 && !va.is_multiple_of(size as u64) {
            return Err(self.make_trap(
                false,
                6, // Store/AMO address misaligned
                va,
                format!("misaligned {size}-byte store at VA 0x{va:016x}"),
            ));
        }
        let pa = self.translate_va(va, size as u64, MmuAccessKind::Store, eff)?;
        let hit = self.caches.data_access(pa, true);
        self.cycles += if hit { 0 } else { 4 };
        self.write_phys_sized(pa, size, val).map_err(|msg| {
            self.make_trap(false, MmuFaultKind::StoreAccessFault.mcause_code(), va, msg)
        })
    }

    #[inline]
    fn resolve_rm(&self, rm_field: u32) -> Result<u8, String> {
        let rm = if rm_field == 7 {
            ((self.csrs.fcsr >> 5) & 0x7) as u8
        } else {
            rm_field as u8
        };
        if rm <= 4 {
            Ok(rm)
        } else {
            Err(format!("invalid FP rounding mode {rm_field}"))
        }
    }

    #[inline]
    fn add_fflags(&mut self, flags: u8) {
        self.csrs.fcsr = (self.csrs.fcsr & !0x1F) | ((self.csrs.fcsr as u8 | flags) as u32 & 0x1F);
    }

    /// Execute one architectural instruction on [`Rv64GcCore`].
    pub fn step(&mut self) -> CoreStepOutcome {
        self.cycles += 1;
        self.csrs.mcycle += 1;
        self.clint.tick(1);

        if let Some(irq_code) = self.pending_interrupt() {
            let trap = self.make_trap(true, irq_code, 0, format!("interrupt cause={irq_code}"));
            return self.commit_trap(trap);
        }

        let pc = self.pc;
        // Instruction fetch alignment (2-byte granule because RVC is enabled).
        if !pc.is_multiple_of(2) {
            let t = self.make_trap(false, 0, pc, format!("misaligned PC 0x{pc:016x}"));
            return self.commit_trap(t);
        }

        let pa_lo = match self.translate_va(pc, 2, MmuAccessKind::Fetch, self.mode) {
            Ok(p) => p,
            Err(t) => return self.commit_trap(t),
        };
        let ic_hit = self.caches.fetch(pa_lo);
        if !ic_hit {
            self.cycles += 4;
        }
        let hw0 = match self.read_phys_sized(pa_lo, 2) {
            Ok(v) => v as u16,
            Err(msg) => {
                let t = self.make_trap(
                    false,
                    MmuFaultKind::InstructionAccessFault.mcause_code(),
                    pc,
                    msg,
                );
                return self.commit_trap(t);
            }
        };

        let (word, compressed, fallthrough) = if (hw0 & 0b11) != 0b11 {
            let Some(expanded) = expand_rvc(hw0, self.config.xlen.bits()) else {
                let t = self.make_trap(
                    false,
                    2,
                    u64::from(hw0),
                    format!("illegal compressed instruction 0x{hw0:04x}"),
                );
                return self.commit_trap(t);
            };
            (expanded, true, pc.wrapping_add(2))
        } else {
            let pa_hi =
                match self.translate_va(pc.wrapping_add(2), 2, MmuAccessKind::Fetch, self.mode) {
                    Ok(p) => p,
                    Err(t) => return self.commit_trap(t),
                };
            let hw1 = match self.read_phys_sized(pa_hi, 2) {
                Ok(v) => v as u16,
                Err(msg) => {
                    let t = self.make_trap(
                        false,
                        MmuFaultKind::InstructionAccessFault.mcause_code(),
                        pc.wrapping_add(2),
                        msg,
                    );
                    return self.commit_trap(t);
                }
            };
            (
                u32::from(hw0) | (u32::from(hw1) << 16),
                false,
                pc.wrapping_add(4),
            )
        };

        let f = decode(word);
        let rs1_v = self.x[f.rs1];
        let rs2_v = self.x[f.rs2];
        let mut next_pc = fallthrough;
        let is64 = self.config.xlen == RvXlen::Xlen64;

        macro_rules! illegal {
            ($msg:expr) => {{
                let t = self.make_trap(false, 2, u64::from(word), $msg.to_string());
                return self.commit_trap(t);
            }};
        }

        match f.opcode {
            0x37 => self.set_x(f.rd, i64::from(f.imm_u as i32) as u64), // LUI
            0x17 => self.set_x(f.rd, pc.wrapping_add(i64::from(f.imm_u as i32) as u64)), // AUIPC
            0x6F => {
                // JAL
                self.set_x(f.rd, fallthrough);
                next_pc = pc.wrapping_add(i64::from(f.imm_j) as u64);
                self.bpred.update(pc, fallthrough, true, next_pc);
            }
            0x67 => {
                if f.f3 != 0 {
                    illegal!("JALR funct3");
                }
                let tgt = rs1_v.wrapping_add(i64::from(f.imm_i) as u64) & !1;
                self.set_x(f.rd, fallthrough);
                next_pc = tgt;
                self.bpred.update(pc, fallthrough, true, next_pc);
            }
            0x63 => {
                let taken = match f.f3 {
                    0 => rs1_v == rs2_v,
                    1 => rs1_v != rs2_v,
                    4 => (rs1_v as i64) < (rs2_v as i64),
                    5 => (rs1_v as i64) >= (rs2_v as i64),
                    6 => rs1_v < rs2_v,
                    7 => rs1_v >= rs2_v,
                    _ => illegal!("branch funct3"),
                };
                let target = pc.wrapping_add(i64::from(f.imm_b) as u64);
                self.bpred.update(
                    pc,
                    fallthrough,
                    taken,
                    if taken { target } else { fallthrough },
                );
                if taken {
                    next_pc = target;
                }
            }
            0x03 => {
                let va = self.norm_x(rs1_v.wrapping_add(i64::from(f.imm_i) as u64));
                let (sz, signed) = match f.f3 {
                    0 => (1, true),
                    1 => (2, true),
                    2 => (4, true),
                    3 if is64 => (8, false),
                    4 => (1, false),
                    5 => (2, false),
                    6 if is64 => (4, false),
                    _ => illegal!("load funct3"),
                };
                match self.load_mem(va, sz, signed) {
                    Ok(v) => self.set_x(f.rd, v),
                    Err(t) => return self.commit_trap(t),
                }
            }
            0x23 => {
                let va = self.norm_x(rs1_v.wrapping_add(i64::from(f.imm_s) as u64));
                let sz = match f.f3 {
                    0 => 1,
                    1 => 2,
                    2 => 4,
                    3 if is64 => 8,
                    _ => illegal!("store funct3"),
                };
                if let Err(t) = self.store_mem(va, sz, rs2_v) {
                    return self.commit_trap(t);
                }
            }
            0x13 => {
                let imm = i64::from(f.imm_i) as u64;
                let shamt = (word >> 20) & if is64 { 0x3F } else { 0x1F };
                let sh_hi = if is64 { word >> 26 } else { f.f7 };
                let v = match f.f3 {
                    0 => rs1_v.wrapping_add(imm),
                    2 => u64::from((rs1_v as i64) < (imm as i64)),
                    3 => u64::from(rs1_v < imm),
                    4 => rs1_v ^ imm,
                    6 => rs1_v | imm,
                    7 => rs1_v & imm,
                    1 if sh_hi == 0 => rs1_v.wrapping_shl(shamt),
                    5 if sh_hi == 0 => rs1_v.wrapping_shr(shamt),
                    5 if (!is64 && sh_hi == 0x20) || (is64 && sh_hi == 0x10) => {
                        if is64 {
                            ((rs1_v as i64).wrapping_shr(shamt)) as u64
                        } else {
                            ((rs1_v as i32).wrapping_shr(shamt)) as i64 as u64
                        }
                    }
                    _ => illegal!("OP-IMM encoding"),
                };
                self.set_x(f.rd, v);
            }
            0x1B if is64 => {
                let imm = i64::from(f.imm_i) as i32;
                let a32 = rs1_v as i32;
                let sh = (word >> 20) & 0x1F;
                let v32 = match f.f3 {
                    0 => a32.wrapping_add(imm),
                    1 if f.f7 == 0 => a32.wrapping_shl(sh),
                    5 if f.f7 == 0 => ((a32 as u32).wrapping_shr(sh)) as i32,
                    5 if f.f7 == 0x20 => a32.wrapping_shr(sh),
                    _ => illegal!("OP-IMM-32 encoding"),
                };
                self.set_x(f.rd, i64::from(v32) as u64);
            }
            0x33 => {
                let v = if f.f7 == 0x01 {
                    exec_muldiv(f.f3, rs1_v, rs2_v, is64)
                } else {
                    match (f.f7, f.f3) {
                        (0x00, 0) => rs1_v.wrapping_add(rs2_v),
                        (0x20, 0) => rs1_v.wrapping_sub(rs2_v),
                        (0x00, 1) => rs1_v.wrapping_shl(rs2_v as u32 & if is64 { 63 } else { 31 }),
                        (0x00, 2) => u64::from((rs1_v as i64) < (rs2_v as i64)),
                        (0x00, 3) => u64::from(rs1_v < rs2_v),
                        (0x00, 4) => rs1_v ^ rs2_v,
                        (0x00, 5) => rs1_v.wrapping_shr(rs2_v as u32 & if is64 { 63 } else { 31 }),
                        (0x20, 5) => {
                            if is64 {
                                ((rs1_v as i64).wrapping_shr(rs2_v as u32 & 63)) as u64
                            } else {
                                ((rs1_v as i32).wrapping_shr(rs2_v as u32 & 31)) as i64 as u64
                            }
                        }
                        (0x00, 6) => rs1_v | rs2_v,
                        (0x00, 7) => rs1_v & rs2_v,
                        _ => illegal!("OP encoding"),
                    }
                };
                self.set_x(f.rd, v);
            }
            0x3B if is64 => {
                let a = rs1_v as i32;
                let b = rs2_v as i32;
                let v32 = if f.f7 == 0x01 {
                    exec_muldiv32(f.f3, a, b)
                } else {
                    match (f.f7, f.f3) {
                        (0x00, 0) => a.wrapping_add(b),
                        (0x20, 0) => a.wrapping_sub(b),
                        (0x00, 1) => a.wrapping_shl(b as u32 & 31),
                        (0x00, 5) => ((a as u32).wrapping_shr(b as u32 & 31)) as i32,
                        (0x20, 5) => a.wrapping_shr(b as u32 & 31),
                        _ => illegal!("OP-32 encoding"),
                    }
                };
                self.set_x(f.rd, i64::from(v32) as u64);
            }
            0x2F => {
                // Atomic extension (A): LR/SC + all 9 AMO* for .W and .D.
                let sz = match f.f3 {
                    2 => 4usize,
                    3 if is64 => 8usize,
                    _ => illegal!("AMO width"),
                };
                let funct5 = f.f7 >> 2;
                let va = self.norm_x(rs1_v);
                if !va.is_multiple_of(sz as u64) {
                    let t = self.make_trap(false, 6, va, "misaligned AMO address".into());
                    return self.commit_trap(t);
                }
                match funct5 {
                    0x02 => {
                        // LR.W / LR.D
                        let pa = match self.translate_va(
                            va,
                            sz as u64,
                            MmuAccessKind::Load,
                            self.eff_data_mode(),
                        ) {
                            Ok(p) => p,
                            Err(t) => return self.commit_trap(t),
                        };
                        let val = match self.read_phys_sized(pa, sz) {
                            Ok(v) => v,
                            Err(m) => {
                                let t = self.make_trap(
                                    false,
                                    MmuFaultKind::LoadAccessFault.mcause_code(),
                                    va,
                                    m,
                                );
                                return self.commit_trap(t);
                            }
                        };
                        self.reservation = Some(pa & !7);
                        let ext = if sz == 4 {
                            i64::from(val as i32) as u64
                        } else {
                            val
                        };
                        self.set_x(f.rd, ext);
                    }
                    0x03 => {
                        // SC.W / SC.D
                        let pa = match self.translate_va(
                            va,
                            sz as u64,
                            MmuAccessKind::Store,
                            self.eff_data_mode(),
                        ) {
                            Ok(p) => p,
                            Err(t) => return self.commit_trap(t),
                        };
                        let valid = self.reservation == Some(pa & !7);
                        self.reservation = None;
                        if valid {
                            if let Err(m) = self.write_phys_sized(pa, sz, rs2_v) {
                                let t = self.make_trap(
                                    false,
                                    MmuFaultKind::StoreAccessFault.mcause_code(),
                                    va,
                                    m,
                                );
                                return self.commit_trap(t);
                            }
                            self.set_x(f.rd, 0);
                        } else {
                            self.set_x(f.rd, 1);
                        }
                    }
                    _ => {
                        let pa = match self.translate_va(
                            va,
                            sz as u64,
                            MmuAccessKind::Store,
                            self.eff_data_mode(),
                        ) {
                            Ok(p) => p,
                            Err(t) => return self.commit_trap(t),
                        };
                        let old_raw = match self.read_phys_sized(pa, sz) {
                            Ok(v) => v,
                            Err(m) => {
                                let t = self.make_trap(
                                    false,
                                    MmuFaultKind::StoreAccessFault.mcause_code(),
                                    va,
                                    m,
                                );
                                return self.commit_trap(t);
                            }
                        };
                        let new_val = if sz == 4 {
                            exec_amo32(funct5, old_raw as u32, rs2_v as u32).map(u64::from)
                        } else {
                            exec_amo64(funct5, old_raw, rs2_v)
                        };
                        let Some(nv) = new_val else {
                            illegal!("unsupported AMO funct5");
                        };
                        if let Err(m) = self.write_phys_sized(pa, sz, nv) {
                            let t = self.make_trap(
                                false,
                                MmuFaultKind::StoreAccessFault.mcause_code(),
                                va,
                                m,
                            );
                            return self.commit_trap(t);
                        }
                        let ext = if sz == 4 {
                            i64::from(old_raw as i32) as u64
                        } else {
                            old_raw
                        };
                        self.set_x(f.rd, ext);
                    }
                }
            }
            0x07 if is64 => {
                // FLW / FLD
                let va = self.norm_x(rs1_v.wrapping_add(i64::from(f.imm_i) as u64));
                match f.f3 {
                    2 => match self.load_mem(va, 4, false) {
                        Ok(v) => self.f[f.rd] = nan_box_f32(v as u32),
                        Err(t) => return self.commit_trap(t),
                    },
                    3 => match self.load_mem(va, 8, false) {
                        Ok(v) => self.f[f.rd] = v,
                        Err(t) => return self.commit_trap(t),
                    },
                    _ => illegal!("FP load width"),
                }
            }
            0x27 if is64 => {
                // FSW / FSD
                let va = self.norm_x(rs1_v.wrapping_add(i64::from(f.imm_s) as u64));
                match f.f3 {
                    2 => {
                        if let Err(t) = self.store_mem(va, 4, u64::from(self.f[f.rs2] as u32)) {
                            return self.commit_trap(t);
                        }
                    }
                    3 => {
                        if let Err(t) = self.store_mem(va, 8, self.f[f.rs2]) {
                            return self.commit_trap(t);
                        }
                    }
                    _ => illegal!("FP store width"),
                }
            }
            0x43 | 0x47 | 0x4B | 0x4F if is64 => {
                // FMADD / FMSUB / FNMSUB / FNMADD (.S / .D)
                let fmt = (word >> 25) & 3;
                let rs3 = (word >> 27) as usize;
                let Ok(rm) = self.resolve_rm(f.f3) else {
                    illegal!("invalid FP rounding mode");
                };
                let mut flags = 0u8;
                match fmt {
                    0 => {
                        let a = f32::from_bits(unbox_f32(self.f[f.rs1])) as f64;
                        let b = f32::from_bits(unbox_f32(self.f[f.rs2])) as f64;
                        let c = f32::from_bits(unbox_f32(self.f[rs3])) as f64;
                        let (sa, sc) = match f.opcode {
                            0x43 => (a, c),
                            0x47 => (a, -c),
                            0x4B => (-a, c),
                            _ => (-a, -c),
                        };
                        let res = sa.mul_add(b, sc);
                        let bits = round_f64_to_f32(res, 0.0, rm, &mut flags);
                        self.f[f.rd] = nan_box_f32(bits);
                    }
                    1 => {
                        let a = f64::from_bits(self.f[f.rs1]);
                        let b = f64::from_bits(self.f[f.rs2]);
                        let c = f64::from_bits(self.f[rs3]);
                        let (sa, sc) = match f.opcode {
                            0x43 => (a, c),
                            0x47 => (a, -c),
                            0x4B => (-a, c),
                            _ => (-a, -c),
                        };
                        let res = sa.mul_add(b, sc);
                        let bits = if res.is_nan() {
                            CANONICAL_QNAN_F64
                        } else {
                            res.to_bits()
                        };
                        self.f[f.rd] = bits;
                    }
                    _ => illegal!("unsupported FP FMA fmt"),
                }
                self.add_fflags(flags);
            }
            0x53 if is64 => {
                if let Err(msg) = self.exec_fp_op(word, f.f7, f.f3, f.rs1, f.rs2, f.rd) {
                    illegal!(msg);
                }
            }
            0x0F => {
                // FENCE / FENCE.I (single-core coherent model; flush I-cache on FENCE.I).
                if f.f3 == 1 {
                    self.caches.l1i.flush_all();
                } else if f.f3 != 0 {
                    illegal!("unsupported FENCE funct3");
                }
            }
            0x73 => {
                if word == 0x0010_0073 {
                    if self.ebreak_stops {
                        self.halted = true;
                        return CoreStepOutcome::Breakpoint { pc, raw_insn: word };
                    }
                    let t = self.make_trap(false, 3, pc, "breakpoint".into());
                    return self.commit_trap(t);
                }
                if word == 0x0000_0073 {
                    let cause = match self.mode {
                        PrivilegeMode::User => 8,
                        PrivilegeMode::Supervisor => 9,
                        PrivilegeMode::Machine => 11,
                    };
                    let t = self.make_trap(false, cause, 0, format!("ecall from {:?}", self.mode));
                    return self.commit_trap(t);
                }
                if word == 0x3020_0073 {
                    // MRET
                    if self.mode != PrivilegeMode::Machine {
                        illegal!("MRET outside M-mode");
                    }
                    let mpp = ((self.csrs.mstatus & MSTATUS_MPP_MASK) >> MSTATUS_MPP_SHIFT) as u8;
                    let mpie = (self.csrs.mstatus & MSTATUS_MPIE) != 0;
                    self.csrs.mstatus &= !(MSTATUS_MIE | MSTATUS_MPP_MASK);
                    if mpie {
                        self.csrs.mstatus |= MSTATUS_MIE;
                    }
                    self.csrs.mstatus |= MSTATUS_MPIE;
                    self.mode = PrivilegeMode::from_bits(mpp).unwrap_or(PrivilegeMode::User);
                    if self.mode != PrivilegeMode::Machine {
                        self.csrs.mstatus &= !MSTATUS_MPRV;
                    }
                    self.reservation = None;
                    next_pc = self.csrs.mepc;
                } else if word == 0x1020_0073 {
                    // SRET
                    if self.mode == PrivilegeMode::User {
                        illegal!("SRET from U-mode");
                    }
                    let spp = (self.csrs.mstatus & MSTATUS_SPP) != 0;
                    let spie = (self.csrs.mstatus & MSTATUS_SPIE) != 0;
                    self.csrs.mstatus &= !(MSTATUS_SIE | MSTATUS_SPP);
                    if spie {
                        self.csrs.mstatus |= MSTATUS_SIE;
                    }
                    self.csrs.mstatus |= MSTATUS_SPIE;
                    self.mode = if spp {
                        PrivilegeMode::Supervisor
                    } else {
                        PrivilegeMode::User
                    };
                    self.reservation = None;
                    next_pc = self.csrs.sepc;
                } else if word == 0x1050_0073 {
                    // WFI
                    self.pc = fallthrough;
                    self.retired += 1;
                    self.csrs.minstret += 1;
                    return CoreStepOutcome::Wfi;
                } else if f.f3 == 0 && f.f7 == 0x09 {
                    // SFENCE.VMA rs1, rs2
                    if self.mode == PrivilegeMode::User {
                        illegal!("SFENCE.VMA from U-mode");
                    }
                    let va = if f.rs1 == 0 {
                        None
                    } else {
                        Some(self.x[f.rs1])
                    };
                    let asid = if f.rs2 == 0 {
                        None
                    } else {
                        Some((self.x[f.rs2] & 0xFFFF) as u16)
                    };
                    self.mmu.sfence_vma(va, asid);
                } else if matches!(f.f3, 1..=3 | 5..=7) {
                    // Zicsr instructions.
                    let csr_addr = (word >> 20) as u16;
                    let src = if f.f3 >= 5 { f.rs1 as u64 } else { rs1_v };
                    let old = match self.read_csr(csr_addr) {
                        Ok(v) => v,
                        Err(m) => illegal!(m),
                    };
                    let write_req = match f.f3 {
                        1 | 5 => Some(src),
                        2 | 6 => (f.rs1 != 0).then_some(old | src),
                        3 | 7 => (f.rs1 != 0).then_some(old & !src),
                        _ => None,
                    };
                    if let Some(nv) = write_req {
                        if let Err(m) = self.write_csr(csr_addr, nv) {
                            illegal!(m);
                        }
                    }
                    self.set_x(f.rd, old);
                } else {
                    illegal!("unsupported SYSTEM instruction");
                }
            }
            _ => illegal!(format!("unknown opcode 0x{:02x}", f.opcode)),
        }

        self.x[0] = 0;
        self.pc = self.norm_x(next_pc);
        self.retired += 1;
        self.csrs.minstret += 1;
        CoreStepOutcome::Retired {
            pc,
            next_pc: self.pc,
            raw_insn: word,
            compressed,
        }
    }

    fn exec_fp_op(
        &mut self,
        _word: u32,
        f7: u32,
        rm_field: u32,
        rs1: usize,
        rs2: usize,
        rd: usize,
    ) -> Result<(), String> {
        let mut flags = 0u8;
        match f7 {
            // Single-precision ALU
            0x00 | 0x04 | 0x08 | 0x0C | 0x2C => {
                let rm = self.resolve_rm(rm_field)?;
                let a = f32::from_bits(unbox_f32(self.f[rs1])) as f64;
                let b = f32::from_bits(unbox_f32(self.f[rs2])) as f64;
                let bits = match f7 {
                    0x00 => round_f64_to_f32(a + b, 0.0, rm, &mut flags),
                    0x04 => round_f64_to_f32(a - b, 0.0, rm, &mut flags),
                    0x08 => round_f64_to_f32(a * b, 0.0, rm, &mut flags),
                    0x0C => {
                        if b == 0.0 && a != 0.0 && a.is_finite() {
                            flags |= FFLAG_DZ;
                        }
                        let q = a / b;
                        let err = if q.is_finite() && b.is_finite() && b != 0.0 {
                            (-q).mul_add(b, a) / b
                        } else {
                            0.0
                        };
                        round_f64_to_f32(q, err, rm, &mut flags)
                    }
                    0x2C => {
                        if a < 0.0 {
                            flags |= FFLAG_NV;
                            CANONICAL_QNAN_F32
                        } else {
                            let r = a.sqrt();
                            let err = if r.is_finite() && r > 0.0 {
                                (-r).mul_add(r, a) / (2.0 * r)
                            } else {
                                0.0
                            };
                            round_f64_to_f32(r, err, rm, &mut flags)
                        }
                    }
                    _ => unreachable!(),
                };
                self.f[rd] = nan_box_f32(bits);
            }
            // Double-precision ALU
            0x01 | 0x05 | 0x09 | 0x0D | 0x2D => {
                let rm = self.resolve_rm(rm_field)?;
                let a = f64::from_bits(self.f[rs1]);
                let b = f64::from_bits(self.f[rs2]);
                let res = match f7 {
                    0x01 => {
                        let (s, e) = two_sum(a, b);
                        round_f64_with_err(s, e, rm, &mut flags)
                    }
                    0x05 => {
                        let (s, e) = two_sum(a, -b);
                        round_f64_with_err(s, e, rm, &mut flags)
                    }
                    0x09 => {
                        let p = a * b;
                        let e = a.mul_add(b, -p);
                        round_f64_with_err(p, e, rm, &mut flags)
                    }
                    0x0D => {
                        if b == 0.0 && a != 0.0 && a.is_finite() {
                            flags |= FFLAG_DZ;
                        }
                        let q = a / b;
                        let err = if q.is_finite() && b.is_finite() && b != 0.0 {
                            (-q).mul_add(b, a) / b
                        } else {
                            0.0
                        };
                        round_f64_with_err(q, err, rm, &mut flags)
                    }
                    0x2D => {
                        if a < 0.0 {
                            flags |= FFLAG_NV;
                            f64::from_bits(CANONICAL_QNAN_F64)
                        } else {
                            let r = a.sqrt();
                            let err = if r.is_finite() && r > 0.0 {
                                (-r).mul_add(r, a) / (2.0 * r)
                            } else {
                                0.0
                            };
                            round_f64_with_err(r, err, rm, &mut flags)
                        }
                    }
                    _ => unreachable!(),
                };
                self.f[rd] = if res.is_nan() {
                    CANONICAL_QNAN_F64
                } else {
                    res.to_bits()
                };
            }
            // FSGNJ* .S / .D
            0x10 => {
                let a = unbox_f32(self.f[rs1]);
                let b = unbox_f32(self.f[rs2]);
                let sign = match rm_field {
                    0 => b & 0x8000_0000,
                    1 => (!b) & 0x8000_0000,
                    2 => (a ^ b) & 0x8000_0000,
                    _ => return Err("FSGNJ.S rm".into()),
                };
                self.f[rd] = nan_box_f32(sign | (a & 0x7FFF_FFFF));
            }
            0x11 => {
                let a = self.f[rs1];
                let b = self.f[rs2];
                let sign = match rm_field {
                    0 => b & 0x8000_0000_0000_0000,
                    1 => (!b) & 0x8000_0000_0000_0000,
                    2 => (a ^ b) & 0x8000_0000_0000_0000,
                    _ => return Err("FSGNJ.D rm".into()),
                };
                self.f[rd] = sign | (a & 0x7FFF_FFFF_FFFF_FFFF);
            }
            // FMIN / FMAX .S / .D
            0x14 => {
                let ab = unbox_f32(self.f[rs1]);
                let bb = unbox_f32(self.f[rs2]);
                let a = f32::from_bits(ab);
                let b = f32::from_bits(bb);
                let r = if a.is_nan() && b.is_nan() {
                    CANONICAL_QNAN_F32
                } else if a.is_nan() {
                    bb
                } else if b.is_nan() {
                    ab
                } else if rm_field == 0 {
                    if a == 0.0 && b == 0.0 {
                        if (ab | bb) & 0x8000_0000 != 0 {
                            0x8000_0000
                        } else {
                            0
                        }
                    } else if a < b {
                        ab
                    } else {
                        bb
                    }
                } else if a == 0.0 && b == 0.0 {
                    if (ab & bb) & 0x8000_0000 != 0 {
                        0x8000_0000
                    } else {
                        0
                    }
                } else if a > b {
                    ab
                } else {
                    bb
                };
                self.f[rd] = nan_box_f32(r);
            }
            0x15 => {
                let ab = self.f[rs1];
                let bb = self.f[rs2];
                let a = f64::from_bits(ab);
                let b = f64::from_bits(bb);
                let r = if a.is_nan() && b.is_nan() {
                    CANONICAL_QNAN_F64
                } else if a.is_nan() {
                    bb
                } else if b.is_nan() {
                    ab
                } else if rm_field == 0 {
                    if a == 0.0 && b == 0.0 {
                        if (ab | bb) & (1u64 << 63) != 0 {
                            1u64 << 63
                        } else {
                            0
                        }
                    } else if a < b {
                        ab
                    } else {
                        bb
                    }
                } else if a == 0.0 && b == 0.0 {
                    if (ab & bb) & (1u64 << 63) != 0 {
                        1u64 << 63
                    } else {
                        0
                    }
                } else if a > b {
                    ab
                } else {
                    bb
                };
                self.f[rd] = r;
            }
            // FCVT.S.D / FCVT.D.S
            0x20 if rs2 == 1 => {
                let rm = self.resolve_rm(rm_field)?;
                let a = f64::from_bits(self.f[rs1]);
                self.f[rd] = nan_box_f32(round_f64_to_f32(a, 0.0, rm, &mut flags));
            }
            0x21 if rs2 == 0 => {
                let a = f32::from_bits(unbox_f32(self.f[rs1])) as f64;
                self.f[rd] = if a.is_nan() {
                    CANONICAL_QNAN_F64
                } else {
                    a.to_bits()
                };
            }
            // FEQ/FLT/FLE .S / .D
            0x50 => {
                let a = f32::from_bits(unbox_f32(self.f[rs1]));
                let b = f32::from_bits(unbox_f32(self.f[rs2]));
                let out = match rm_field {
                    2 => a == b,
                    1 => a < b,
                    0 => a <= b,
                    _ => return Err("FCMP.S rm".into()),
                };
                if (rm_field <= 1) && (a.is_nan() || b.is_nan()) {
                    flags |= FFLAG_NV;
                }
                self.set_x(rd, u64::from(out));
            }
            0x51 => {
                let a = f64::from_bits(self.f[rs1]);
                let b = f64::from_bits(self.f[rs2]);
                let out = match rm_field {
                    2 => a == b,
                    1 => a < b,
                    0 => a <= b,
                    _ => return Err("FCMP.D rm".into()),
                };
                if (rm_field <= 1) && (a.is_nan() || b.is_nan()) {
                    flags |= FFLAG_NV;
                }
                self.set_x(rd, u64::from(out));
            }
            // FCVT.{W,WU,L,LU}.{S,D}
            0x60 => {
                let a = f32::from_bits(unbox_f32(self.f[rs1])) as f64;
                self.set_x(rd, f64_to_int(a, rs2, &mut flags)?);
            }
            0x61 => {
                let a = f64::from_bits(self.f[rs1]);
                self.set_x(rd, f64_to_int(a, rs2, &mut flags)?);
            }
            // FCVT.{S,D}.{W,WU,L,LU}
            0x68 => {
                let rm = self.resolve_rm(rm_field)?;
                let v = int_to_f64(self.x[rs1], rs2)?;
                self.f[rd] = nan_box_f32(round_f64_to_f32(v, 0.0, rm, &mut flags));
            }
            0x69 => {
                let v = int_to_f64(self.x[rs1], rs2)?;
                self.f[rd] = v.to_bits();
            }
            // FMV.X.W / FCLASS.S
            0x70 => {
                if rm_field == 0 {
                    self.set_x(rd, i64::from(self.f[rs1] as i32) as u64);
                } else if rm_field == 1 {
                    self.set_x(rd, fclass_f32(unbox_f32(self.f[rs1])));
                } else {
                    return Err("FMV/FCLASS.S rm".into());
                }
            }
            // FMV.X.D / FCLASS.D
            0x71 => {
                if rm_field == 0 {
                    self.set_x(rd, self.f[rs1]);
                } else if rm_field == 1 {
                    self.set_x(rd, fclass_f64(self.f[rs1]));
                } else {
                    return Err("FMV/FCLASS.D rm".into());
                }
            }
            // FMV.W.X / FMV.D.X
            0x78 if rm_field == 0 && rs2 == 0 => self.f[rd] = nan_box_f32(self.x[rs1] as u32),
            0x79 if rm_field == 0 && rs2 == 0 => self.f[rd] = self.x[rs1],
            _ => return Err(format!("unsupported FP f7=0x{f7:02x}")),
        }
        self.add_fflags(flags);
        Ok(())
    }

    pub fn run_until_stop(&mut self, max_steps: u64) -> Result<u64, String> {
        if max_steps == 0 {
            return Err("max_steps must be >= 1".into());
        }
        for i in 0..max_steps {
            if self.halted {
                return Ok(i);
            }
            if matches!(self.step(), CoreStepOutcome::Breakpoint { .. }) {
                return Ok(i + 1);
            }
        }
        Ok(max_steps)
    }
}

#[inline]
fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let s = a + b;
    if !s.is_finite() {
        return (s, 0.0);
    }
    let bb = s - a;
    let err = (a - (s - bb)) + (b - bb);
    (s, err)
}

#[inline]
fn round_f64_with_err(val: f64, err: f64, rm: u8, fflags: &mut u8) -> f64 {
    if val.is_nan() {
        return f64::from_bits(CANONICAL_QNAN_F64);
    }
    if val.is_infinite() {
        return val;
    }
    if err != 0.0 {
        *fflags |= FFLAG_NX;
    }
    match rm {
        0 | 4 => val, // RNE / RMM (exact hardware residual adjustment only on tie/directed)
        1 => {
            // RTZ
            if (val > 0.0 && err < 0.0) || (val < 0.0 && err > 0.0) {
                f64::from_bits(val.to_bits().saturating_sub(1))
            } else {
                val
            }
        }
        2 => {
            // RDN (-inf)
            if err < 0.0 {
                if val > 0.0 {
                    f64::from_bits(val.to_bits().saturating_sub(1))
                } else {
                    f64::from_bits(val.to_bits().saturating_add(1))
                }
            } else {
                val
            }
        }
        3 => {
            // RUP (+inf)
            if err > 0.0 {
                if val >= 0.0 {
                    f64::from_bits(val.to_bits().saturating_add(1))
                } else {
                    f64::from_bits(val.to_bits().saturating_sub(1))
                }
            } else {
                val
            }
        }
        _ => val,
    }
}

#[inline]
fn round_f64_to_f32(val: f64, err: f64, rm: u8, fflags: &mut u8) -> u32 {
    if val.is_nan() {
        return CANONICAL_QNAN_F32;
    }
    let rounded = val as f32;
    if rounded.is_infinite() && val.is_finite() {
        *fflags |= FFLAG_OF | FFLAG_NX;
        return match rm {
            1 => {
                if rounded.is_sign_positive() {
                    f32::MAX.to_bits()
                } else {
                    f32::MIN.to_bits()
                }
            }
            2 => {
                if rounded.is_sign_positive() {
                    f32::MAX.to_bits()
                } else {
                    f32::NEG_INFINITY.to_bits()
                }
            }
            3 => {
                if rounded.is_sign_positive() {
                    f32::INFINITY.to_bits()
                } else {
                    f32::MIN.to_bits()
                }
            }
            _ => rounded.to_bits(),
        };
    }
    if rounded.is_infinite() {
        return rounded.to_bits();
    }
    let back = rounded as f64;
    let total_err = (val - back) + err;
    if total_err != 0.0 {
        *fflags |= FFLAG_NX;
        if rounded.is_subnormal() || (rounded == 0.0 && val != 0.0) {
            *fflags |= FFLAG_UF;
        }
    }
    let bits = rounded.to_bits();
    match rm {
        0 => bits, // RNE
        1 => {
            // RTZ
            if (rounded > 0.0 && total_err < 0.0) || (rounded < 0.0 && total_err > 0.0) {
                bits.saturating_sub(1)
            } else {
                bits
            }
        }
        2 => {
            // RDN
            if total_err < 0.0 {
                if rounded > 0.0 {
                    bits.saturating_sub(1)
                } else {
                    bits.saturating_add(1)
                }
            } else {
                bits
            }
        }
        3 => {
            // RUP
            if total_err > 0.0 {
                if rounded >= 0.0 {
                    bits.saturating_add(1)
                } else {
                    bits.saturating_sub(1)
                }
            } else {
                bits
            }
        }
        4 => {
            // RMM: ties away from zero.
            let next = if (total_err > 0.0 && rounded >= 0.0) || (total_err < 0.0 && rounded <= 0.0)
            {
                f32::from_bits(bits.saturating_add(1))
            } else {
                rounded
            };
            let d_cur = (val - back).abs();
            let d_nxt = (val - next as f64).abs();
            if (d_cur - d_nxt).abs() < 1e-30 && (bits & 1) != 0 {
                next.to_bits()
            } else {
                bits
            }
        }
        _ => bits,
    }
}

fn f64_to_int(a: f64, rs2: usize, fflags: &mut u8) -> Result<u64, String> {
    match rs2 {
        0 => {
            if a.is_nan() || a >= i32::MAX as f64 {
                if a.is_nan() || a > i32::MAX as f64 {
                    *fflags |= FFLAG_NV;
                }
                Ok(i64::from(i32::MAX) as u64)
            } else if a < i32::MIN as f64 {
                *fflags |= FFLAG_NV;
                Ok(i64::from(i32::MIN) as u64)
            } else {
                let r = a.round_ties_even() as i32;
                if (r as f64) != a {
                    *fflags |= FFLAG_NX;
                }
                Ok(i64::from(r) as u64)
            }
        }
        1 => {
            if a.is_nan() || a > u32::MAX as f64 {
                *fflags |= FFLAG_NV;
                Ok(i64::from(u32::MAX as i32) as u64)
            } else if a < 0.0 {
                *fflags |= FFLAG_NV;
                Ok(0)
            } else {
                let r = a.round_ties_even() as u32;
                if (r as f64) != a {
                    *fflags |= FFLAG_NX;
                }
                Ok(i64::from(r as i32) as u64)
            }
        }
        2 => {
            if a.is_nan() || a >= 9_223_372_036_854_775_808.0 {
                *fflags |= FFLAG_NV;
                Ok(i64::MAX as u64)
            } else if a < i64::MIN as f64 {
                *fflags |= FFLAG_NV;
                Ok(i64::MIN as u64)
            } else {
                Ok(a.round_ties_even() as i64 as u64)
            }
        }
        3 => {
            if a.is_nan() || a >= 18_446_744_073_709_551_616.0 {
                *fflags |= FFLAG_NV;
                Ok(u64::MAX)
            } else if a < 0.0 {
                *fflags |= FFLAG_NV;
                Ok(0)
            } else {
                Ok(a.round_ties_even() as u64)
            }
        }
        _ => Err(format!("invalid FCVT target rs2={rs2}")),
    }
}

fn int_to_f64(raw: u64, rs2: usize) -> Result<f64, String> {
    match rs2 {
        0 => Ok(f64::from(raw as i32)),
        1 => Ok(f64::from(raw as u32)),
        2 => Ok(raw as i64 as f64),
        3 => Ok(raw as f64),
        _ => Err(format!("invalid FCVT source rs2={rs2}")),
    }
}

fn fclass_f32(bits: u32) -> u64 {
    let f = f32::from_bits(bits);
    let neg = (bits >> 31) != 0;
    if f.is_nan() {
        if (bits & 0x0040_0000) != 0 {
            1 << 9
        } else {
            1 << 8
        }
    } else if f.is_infinite() {
        if neg {
            1 << 0
        } else {
            1 << 7
        }
    } else if f == 0.0 {
        if neg {
            1 << 3
        } else {
            1 << 4
        }
    } else if f.is_subnormal() {
        if neg {
            1 << 2
        } else {
            1 << 5
        }
    } else if neg {
        1 << 1
    } else {
        1 << 6
    }
}

fn fclass_f64(bits: u64) -> u64 {
    let f = f64::from_bits(bits);
    let neg = (bits >> 63) != 0;
    if f.is_nan() {
        if (bits & 0x0008_0000_0000_0000) != 0 {
            1 << 9
        } else {
            1 << 8
        }
    } else if f.is_infinite() {
        if neg {
            1 << 0
        } else {
            1 << 7
        }
    } else if f == 0.0 {
        if neg {
            1 << 3
        } else {
            1 << 4
        }
    } else if f.is_subnormal() {
        if neg {
            1 << 2
        } else {
            1 << 5
        }
    } else if neg {
        1 << 1
    } else {
        1 << 6
    }
}

fn exec_muldiv(f3: u32, a: u64, b: u64, is64: bool) -> u64 {
    if !is64 {
        return i64::from(exec_muldiv32(f3, a as i32, b as i32)) as u64;
    }
    match f3 {
        0 => a.wrapping_mul(b),
        1 => (((a as i64 as i128) * (b as i64 as i128)) >> 64) as u64,
        2 => (((a as i64 as i128) * (b as u128 as i128)) >> 64) as u64,
        3 => (((a as u128) * (b as u128)) >> 64) as u64,
        4 => {
            if b == 0 {
                u64::MAX
            } else {
                (a as i64).wrapping_div(b as i64) as u64
            }
        }
        5 => a.checked_div(b).unwrap_or(u64::MAX),
        6 => {
            if b == 0 {
                a
            } else {
                (a as i64).wrapping_rem(b as i64) as u64
            }
        }
        7 => {
            if b == 0 {
                a
            } else {
                a % b
            }
        }
        _ => 0,
    }
}

fn exec_muldiv32(f3: u32, a: i32, b: i32) -> i32 {
    match f3 {
        0 => a.wrapping_mul(b),
        1 => ((i64::from(a) * i64::from(b)) >> 32) as i32,
        2 => ((i64::from(a) * i64::from(b as u32)) >> 32) as i32,
        3 => ((u64::from(a as u32) * u64::from(b as u32)) >> 32) as i32,
        4 => {
            if b == 0 {
                -1
            } else {
                a.wrapping_div(b)
            }
        }
        5 => {
            if b == 0 {
                -1
            } else {
                ((a as u32) / (b as u32)) as i32
            }
        }
        6 => {
            if b == 0 {
                a
            } else {
                a.wrapping_rem(b)
            }
        }
        7 => {
            if b == 0 {
                a
            } else {
                ((a as u32) % (b as u32)) as i32
            }
        }
        _ => 0,
    }
}

fn exec_amo32(funct5: u32, old: u32, src: u32) -> Option<u32> {
    Some(match funct5 {
        0x01 => src,                                 // AMOSWAP
        0x00 => old.wrapping_add(src),               // AMOADD
        0x04 => old ^ src,                           // AMOXOR
        0x0C => old & src,                           // AMOAND
        0x08 => old | src,                           // AMOOR
        0x10 => (old as i32).min(src as i32) as u32, // AMOMIN
        0x14 => (old as i32).max(src as i32) as u32, // AMOMAX
        0x18 => old.min(src),                        // AMOMINU
        0x1C => old.max(src),                        // AMOMAXU
        _ => return None,
    })
}

fn exec_amo64(funct5: u32, old: u64, src: u64) -> Option<u64> {
    Some(match funct5 {
        0x01 => src,
        0x00 => old.wrapping_add(src),
        0x04 => old ^ src,
        0x0C => old & src,
        0x08 => old | src,
        0x10 => (old as i64).min(src as i64) as u64,
        0x14 => (old as i64).max(src as i64) as u64,
        0x18 => old.min(src),
        0x1C => old.max(src),
        _ => return None,
    })
}
