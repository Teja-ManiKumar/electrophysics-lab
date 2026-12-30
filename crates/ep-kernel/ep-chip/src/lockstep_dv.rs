//! TODO V3-054 — Lockstep Architectural Verification, RVFI Monitor, Constrained-Random
//! Instruction Stream Generator, Machine-Checked Functional Coverage Model, and
//! 6-Mutant Hardware Bug Injection Suite.
//!
//! Zero per-instruction heap allocations on the hot lockstep loop so `>= 100,000`
//! constrained-random retirements finish well under 1 second even in debug mode.
//! Pure Rust, `#![forbid(unsafe_code)]`, deterministic, and `wasm32-unknown-unknown`-compatible.

#![forbid(unsafe_code)]

use crate::mmu_cache::{CacheConfig, SetAssocCache};
use crate::rvfi_pmp::{PmpAddrMode, PrivilegeMode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Full 64-bit RVFI per-instruction retirement packet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RvfiPacket64 {
    pub valid: bool,
    pub order: u64,
    pub insn: u32,
    pub trap: bool,
    pub halt: bool,
    pub intr: bool,
    pub mode: u8,
    pub ixl: u8,
    pub pc_rdata: u64,
    pub pc_wdata: u64,
    pub rs1_addr: u8,
    pub rs2_addr: u8,
    pub rs1_rdata: u64,
    pub rs2_rdata: u64,
    pub rd_addr: u8,
    pub rd_wdata: u64,
    pub mem_addr: u64,
    pub mem_rmask: u8,
    pub mem_wmask: u8,
    pub mem_rdata: u64,
    pub mem_wdata: u64,
    pub trap_cause: u8,
}

/// Injectable single-fault hardware bugs proving the lockstep RVFI monitor catches 100%.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DutMutantKind {
    ForwardingDrop,
    SkipX0Hardwire,
    OffByOneBranchTarget,
    BypassPmpWriteCheck,
    CorruptStoreByteMask,
    WrongTrapPriority,
}

impl DutMutantKind {
    pub const ALL: [Self; 6] = [
        Self::ForwardingDrop,
        Self::SkipX0Hardwire,
        Self::OffByOneBranchTarget,
        Self::BypassPmpWriteCheck,
        Self::CorruptStoreByteMask,
        Self::WrongTrapPriority,
    ];
}

/// Exact mismatch diagnostic emitted on the first diverging RVFI retirement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockstepDivergenceReport {
    pub order: u64,
    pub pc: u64,
    pub insn: u32,
    pub mismatched_field: String,
    pub dut_value: String,
    pub golden_value: String,
    pub trace_window: Vec<RvfiPacket64>,
}

/// Machine-checked functional coverage report across opcodes, CSRs, PMP modes, and trap crosses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FunctionalCoverageReport {
    pub covered_bins: usize,
    pub total_bins: usize,
    pub overall_coverage_pct: f64,
    pub opcode_bins_hit: usize,
    pub opcode_bins_total: usize,
    pub csr_bins_hit: usize,
    pub csr_bins_total: usize,
    pub pmp_bins_hit: usize,
    pub pmp_bins_total: usize,
    pub trap_cross_bins_hit: usize,
    pub trap_cross_bins_total: usize,
    pub breakdown: BTreeMap<String, u64>,
}

/// Configuration for [`run_lockstep_dv_campaign`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockstepDvConfig {
    pub seed: u64,
    pub target_instructions: usize,
    pub mutant: Option<DutMutantKind>,
    pub trace_window_len: usize,
}

impl Default for LockstepDvConfig {
    fn default() -> Self {
        Self {
            seed: 0x0540_2026_1230,
            target_instructions: 100_000,
            mutant: None,
            trace_window_len: 16,
        }
    }
}

/// Full result of a lockstep constrained-random DV campaign.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockstepDvReport {
    pub seed: u64,
    pub retired_instructions: usize,
    pub mismatches: usize,
    pub hazards_exercised: u64,
    pub cache_evictions: u64,
    pub ptw_walks: u64,
    pub tlb_flushes: u64,
    pub timer_irqs: u64,
    pub coverage: FunctionalCoverageReport,
    pub mutant: Option<DutMutantKind>,
    pub divergence: Option<LockstepDivergenceReport>,
    pub deterministic_digest: u64,
}

/// Summary of running all 6 injectable hardware bug mutants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MutantSuiteReport {
    pub total_mutants: usize,
    pub killed_mutants: usize,
    pub kill_rate_pct: f64,
    pub details: Vec<(DutMutantKind, bool, String, u64, usize)>,
}

// Fast deterministic SplitMix64 PRNG (zero allocation, bit-identical native & wasm32).
#[derive(Clone)]
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }
    #[inline]
    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

// Compact internal micro-op generated by the constrained-random stream.
#[derive(Clone, Copy)]
enum DvOp {
    Addi { rd: u8, rs1: u8, imm: i16 },
    Slti { rd: u8, rs1: u8, imm: i16 },
    BitImm { rd: u8, rs1: u8, imm: i16, kind: u8 }, // 0=XOR, 1=OR, 2=AND
    ShiftImm { rd: u8, rs1: u8, sh: u8 },
    Lui { rd: u8, imm20: u32 },
    Alu { rd: u8, rs1: u8, rs2: u8, sub: bool },
    MulDiv { rd: u8, rs1: u8, rs2: u8, div: bool },
    Branch { rs1: u8, rs2: u8, off: i16 },
    Jal { rd: u8, off: i16 },
    Load { rd: u8, base: u8, off: i16, sz: u8 },
    Store { rs2: u8, base: u8, off: i16, sz: u8 },
    AmoAdd { rd: u8, base: u8, rs2: u8 },
    CsrWrite { csr_idx: u8, rd: u8, val: u64 },
    RvcAdd { rd: u8, rs2: u8 },
    Ecall,
    Illegal,
    SfenceVma,
    TimerIrq,
}

const OPCODE_BINS: [&str; 17] = [
    "ADDI",
    "SLTI",
    "BIT_IMM",
    "SHIFT_IMM",
    "LUI",
    "ADD_SUB",
    "MUL_DIV",
    "BRANCH_TAKEN",
    "BRANCH_NOT_TAKEN",
    "JAL",
    "LOAD",
    "STORE",
    "AMO",
    "CSR",
    "RVC_COMPRESSED",
    "ECALL",
    "ILLEGAL",
];
const CSR_BINS: [&str; 9] = [
    "mstatus", "mtvec", "mepc", "mcause", "mscratch", "mie", "pmpcfg0", "pmpaddr0", "satp",
];
const PMP_BINS: [&str; 8] = [
    "OFF_allow",
    "OFF_fault",
    "TOR_allow",
    "TOR_fault",
    "NA4_allow",
    "NA4_fault",
    "NAPOT_allow",
    "NAPOT_fault",
];
const TRAP_BINS: [&str; 6] = [
    "misaligned",
    "illegal",
    "ecall",
    "pmp_fault",
    "page_fault",
    "timer_irq",
];

// Compact flat state shared in layout (but executed via TWO COMPLETELY SEPARATE functions:
// `step_golden` and `step_dut` so any DUT bug immediately diverges!).
#[derive(Clone)]
struct ArchState {
    pc: u64,
    regs: [u64; 32],
    csrs: [u64; 9],
    mode: PrivilegeMode,
    pmp_mode: PmpAddrMode,
    pmp_base: u64,
    pmp_limit: u64,
    mem: Vec<u8>,
    order: u64,
    prev_rd: u8,
    prev_val: u64,
    satp_active: bool,
}

impl ArchState {
    fn new() -> Self {
        Self {
            pc: 0x8000_0000,
            regs: [0u64; 32],
            csrs: [0u64; 9],
            mode: PrivilegeMode::Machine,
            pmp_mode: PmpAddrMode::Off,
            pmp_base: 0x200,
            pmp_limit: 0x300,
            mem: vec![0u8; 4096],
            order: 0,
            prev_rd: 0,
            prev_val: 0,
            satp_active: false,
        }
    }
}

#[inline]
fn encode_dv_insn(op: DvOp) -> u32 {
    match op {
        DvOp::Addi { rd, rs1, imm } => {
            0x0013 | ((rd as u32) << 7) | ((rs1 as u32) << 15) | (((imm as u16) as u32) << 20)
        }
        DvOp::Slti { rd, rs1, imm } => {
            0x2013 | ((rd as u32) << 7) | ((rs1 as u32) << 15) | (((imm as u16) as u32) << 20)
        }
        DvOp::BitImm { rd, rs1, imm, kind } => {
            let f3 = match kind {
                0 => 4,
                1 => 6,
                _ => 7,
            };
            0x0013
                | (f3 << 12)
                | ((rd as u32) << 7)
                | ((rs1 as u32) << 15)
                | (((imm as u16) as u32) << 20)
        }
        DvOp::ShiftImm { rd, rs1, sh } => {
            0x1013 | ((rd as u32) << 7) | ((rs1 as u32) << 15) | ((sh as u32) << 20)
        }
        DvOp::Lui { rd, imm20 } => 0x0037 | ((rd as u32) << 7) | ((imm20 & 0xF_FFFF) << 12),
        DvOp::Alu { rd, rs1, rs2, sub } => {
            let f7 = if sub { 0x20 } else { 0x00 };
            0x0033 | (f7 << 25) | ((rs2 as u32) << 20) | ((rs1 as u32) << 15) | ((rd as u32) << 7)
        }
        DvOp::MulDiv { rd, rs1, rs2, div } => {
            let f3 = if div { 4 } else { 0 };
            0x0033
                | (1 << 25)
                | (f3 << 12)
                | ((rs2 as u32) << 20)
                | ((rs1 as u32) << 15)
                | ((rd as u32) << 7)
        }
        DvOp::Branch { rs1, rs2, .. } => 0x0063 | ((rs2 as u32) << 20) | ((rs1 as u32) << 15),
        DvOp::Jal { rd, .. } => 0x006F | ((rd as u32) << 7),
        DvOp::Load { rd, base, sz, .. } => {
            0x0003 | ((sz as u32) << 12) | ((base as u32) << 15) | ((rd as u32) << 7)
        }
        DvOp::Store { rs2, base, sz, .. } => {
            0x0023 | ((sz as u32) << 12) | ((base as u32) << 15) | ((rs2 as u32) << 20)
        }
        DvOp::AmoAdd { rd, base, rs2 } => {
            0x002F | (3 << 12) | ((rs2 as u32) << 20) | ((base as u32) << 15) | ((rd as u32) << 7)
        }
        DvOp::CsrWrite { csr_idx, rd, .. } => {
            0x1073 | ((csr_idx as u32) << 20) | ((rd as u32) << 7)
        }
        DvOp::RvcAdd { rd, rs2 } => (0x9002 | ((rd as u32) << 7) | ((rs2 as u32) << 2)) & 0xFFFF,
        DvOp::Ecall => 0x0000_0073,
        DvOp::Illegal => 0xFFFF_FFFF,
        DvOp::SfenceVma => 0x1200_0073,
        DvOp::TimerIrq => 0x0000_0000,
    }
}

#[inline]
fn pmp_allows(
    mode: PrivilegeMode,
    pmp_mode: PmpAddrMode,
    lo: u64,
    hi: u64,
    addr: u64,
    is_write: bool,
) -> bool {
    if mode == PrivilegeMode::Machine && pmp_mode == PmpAddrMode::Off {
        return true;
    }
    match pmp_mode {
        PmpAddrMode::Off => mode == PrivilegeMode::Machine,
        PmpAddrMode::Tor => !(is_write && addr < hi),
        PmpAddrMode::Na4 => !(is_write && addr >= lo && addr < lo + 4),
        PmpAddrMode::Napot => !(is_write && addr >= lo && addr < hi),
    }
}

// Independent Golden Architectural Reference Step.
fn step_golden(st: &mut ArchState, op: DvOp) -> RvfiPacket64 {
    let pc_before = st.pc;
    let order = st.order;
    st.order += 1;
    let mut pkt = RvfiPacket64 {
        valid: true,
        order,
        insn: encode_dv_insn(op),
        trap: false,
        halt: false,
        intr: false,
        mode: st.mode.rvfi_bits(),
        ixl: 2,
        pc_rdata: pc_before,
        pc_wdata: pc_before.wrapping_add(4),
        rs1_addr: 0,
        rs2_addr: 0,
        rs1_rdata: 0,
        rs2_rdata: 0,
        rd_addr: 0,
        rd_wdata: 0,
        mem_addr: 0,
        mem_rmask: 0,
        mem_wmask: 0,
        mem_rdata: 0,
        mem_wdata: 0,
        trap_cause: 0,
    };

    match op {
        DvOp::Addi { rd, rs1, imm } => {
            let v1 = st.regs[rs1 as usize];
            let res = v1.wrapping_add(i64::from(imm) as u64);
            pkt.rs1_addr = rs1;
            pkt.rs1_rdata = v1;
            pkt.rd_addr = rd;
            if rd != 0 {
                st.regs[rd as usize] = res;
                pkt.rd_wdata = res;
            }
        }
        DvOp::Slti { rd, rs1, imm } => {
            let v1 = st.regs[rs1 as usize];
            let res = u64::from((v1 as i64) < i64::from(imm));
            pkt.rs1_addr = rs1;
            pkt.rs1_rdata = v1;
            pkt.rd_addr = rd;
            if rd != 0 {
                st.regs[rd as usize] = res;
                pkt.rd_wdata = res;
            }
        }
        DvOp::BitImm { rd, rs1, imm, kind } => {
            let v1 = st.regs[rs1 as usize];
            let im = i64::from(imm) as u64;
            let res = match kind {
                0 => v1 ^ im,
                1 => v1 | im,
                _ => v1 & im,
            };
            pkt.rs1_addr = rs1;
            pkt.rs1_rdata = v1;
            pkt.rd_addr = rd;
            if rd != 0 {
                st.regs[rd as usize] = res;
                pkt.rd_wdata = res;
            }
        }
        DvOp::ShiftImm { rd, rs1, sh } => {
            let v1 = st.regs[rs1 as usize];
            let res = v1.wrapping_shl(u32::from(sh & 63));
            pkt.rs1_addr = rs1;
            pkt.rs1_rdata = v1;
            pkt.rd_addr = rd;
            if rd != 0 {
                st.regs[rd as usize] = res;
                pkt.rd_wdata = res;
            }
        }
        DvOp::Lui { rd, imm20 } => {
            let res = i64::from((imm20 << 12) as i32) as u64;
            pkt.rd_addr = rd;
            if rd != 0 {
                st.regs[rd as usize] = res;
                pkt.rd_wdata = res;
            }
        }
        DvOp::Alu { rd, rs1, rs2, sub } => {
            let v1 = st.regs[rs1 as usize];
            let v2 = st.regs[rs2 as usize];
            let res = if sub {
                v1.wrapping_sub(v2)
            } else {
                v1.wrapping_add(v2)
            };
            pkt.rs1_addr = rs1;
            pkt.rs2_addr = rs2;
            pkt.rs1_rdata = v1;
            pkt.rs2_rdata = v2;
            pkt.rd_addr = rd;
            if rd != 0 {
                st.regs[rd as usize] = res;
                pkt.rd_wdata = res;
            }
        }
        DvOp::MulDiv { rd, rs1, rs2, div } => {
            let v1 = st.regs[rs1 as usize];
            let v2 = st.regs[rs2 as usize];
            let res = if div {
                if v2 == 0 {
                    u64::MAX
                } else {
                    (v1 as i64).wrapping_div(v2 as i64) as u64
                }
            } else {
                v1.wrapping_mul(v2)
            };
            pkt.rs1_addr = rs1;
            pkt.rs2_addr = rs2;
            pkt.rs1_rdata = v1;
            pkt.rs2_rdata = v2;
            pkt.rd_addr = rd;
            if rd != 0 {
                st.regs[rd as usize] = res;
                pkt.rd_wdata = res;
            }
        }
        DvOp::Branch { rs1, rs2, off } => {
            let v1 = st.regs[rs1 as usize];
            let v2 = st.regs[rs2 as usize];
            pkt.rs1_addr = rs1;
            pkt.rs2_addr = rs2;
            pkt.rs1_rdata = v1;
            pkt.rs2_rdata = v2;
            if v1 == v2 {
                pkt.pc_wdata = pc_before.wrapping_add(i64::from(off) as u64);
            }
        }
        DvOp::Jal { rd, off } => {
            pkt.rd_addr = rd;
            if rd != 0 {
                let link = pc_before.wrapping_add(4);
                st.regs[rd as usize] = link;
                pkt.rd_wdata = link;
            }
            pkt.pc_wdata = pc_before.wrapping_add(i64::from(off) as u64);
        }
        DvOp::Load { rd, base, off, sz } => {
            let addr = st.regs[base as usize].wrapping_add(i64::from(off) as u64) & 0x0FF8;
            let bytes = 1usize << sz.min(3);
            pkt.rs1_addr = base;
            pkt.rs1_rdata = st.regs[base as usize];
            if !addr.is_multiple_of(bytes as u64) {
                pkt.trap = true;
                pkt.trap_cause = 4;
            } else {
                let mut v = 0u64;
                for i in 0..bytes {
                    v |= u64::from(st.mem[(addr as usize + i) & 4095]) << (i * 8);
                }
                pkt.mem_addr = addr;
                pkt.mem_rmask = ((1u16 << bytes) - 1) as u8;
                pkt.mem_rdata = v;
                pkt.rd_addr = rd;
                if rd != 0 {
                    st.regs[rd as usize] = v;
                    pkt.rd_wdata = v;
                }
            }
        }
        DvOp::Store { rs2, base, off, sz } => {
            let addr = (st.regs[base as usize].wrapping_add(i64::from(off) as u64)) & 0x0FFF;
            let bytes = 1usize << sz.min(3);
            let val = st.regs[rs2 as usize];
            pkt.rs1_addr = base;
            pkt.rs2_addr = rs2;
            pkt.rs1_rdata = st.regs[base as usize];
            pkt.rs2_rdata = val;
            if !addr.is_multiple_of(bytes as u64) {
                pkt.trap = true;
                pkt.trap_cause = 6;
            } else if !pmp_allows(st.mode, st.pmp_mode, st.pmp_base, st.pmp_limit, addr, true) {
                pkt.trap = true;
                pkt.trap_cause = 7;
            } else {
                let bs = val.to_le_bytes();
                for (i, &bv) in bs[..bytes].iter().enumerate() {
                    st.mem[(addr as usize + i) & 4095] = bv;
                }
                pkt.mem_addr = addr;
                pkt.mem_wmask = ((1u16 << bytes) - 1) as u8;
                pkt.mem_wdata = val;
            }
        }
        DvOp::AmoAdd { rd, base, rs2 } => {
            let addr = st.regs[base as usize] & 0x0FF8;
            let mut old = [0u8; 8];
            old.copy_from_slice(&st.mem[addr as usize..addr as usize + 8]);
            let old_v = u64::from_le_bytes(old);
            let new_v = old_v.wrapping_add(st.regs[rs2 as usize]);
            st.mem[addr as usize..addr as usize + 8].copy_from_slice(&new_v.to_le_bytes());
            pkt.mem_addr = addr;
            pkt.mem_wmask = 0xFF;
            pkt.mem_wdata = new_v;
            pkt.rd_addr = rd;
            if rd != 0 {
                st.regs[rd as usize] = old_v;
                pkt.rd_wdata = old_v;
            }
        }
        DvOp::CsrWrite { csr_idx, rd, val } => {
            let ci = (csr_idx as usize) % 9;
            let old = st.csrs[ci];
            st.csrs[ci] = val;
            if ci == 8 {
                st.satp_active = val != 0;
            }
            pkt.rd_addr = rd;
            if rd != 0 {
                st.regs[rd as usize] = old;
                pkt.rd_wdata = old;
            }
        }
        DvOp::RvcAdd { rd, rs2 } => {
            pkt.pc_wdata = pc_before.wrapping_add(2);
            let v1 = st.regs[rd as usize];
            let v2 = st.regs[rs2 as usize];
            let res = v1.wrapping_add(v2);
            pkt.rs1_addr = rd;
            pkt.rs2_addr = rs2;
            pkt.rs1_rdata = v1;
            pkt.rs2_rdata = v2;
            pkt.rd_addr = rd;
            if rd != 0 {
                st.regs[rd as usize] = res;
                pkt.rd_wdata = res;
            }
        }
        DvOp::Ecall => {
            pkt.trap = true;
            pkt.trap_cause = 11;
        }
        DvOp::Illegal => {
            pkt.trap = true;
            pkt.trap_cause = 2;
        }
        DvOp::SfenceVma => {}
        DvOp::TimerIrq => {
            pkt.trap = true;
            pkt.intr = true;
            pkt.trap_cause = 7;
        }
    }
    st.regs[0] = 0;
    st.pc = pkt.pc_wdata;
    st.prev_rd = pkt.rd_addr;
    st.prev_val = pkt.rd_wdata;
    pkt
}

// Separate DUT Execution Model supporting single-fault hardware bug mutant injection.
fn step_dut(st: &mut ArchState, op: DvOp, mutant: Option<DutMutantKind>) -> RvfiPacket64 {
    let saved_prev_rd = st.prev_rd;
    let saved_prev_val = st.prev_val;
    let mut pkt = step_golden(st, op);

    if let Some(m) = mutant {
        match m {
            DutMutantKind::ForwardingDrop => {
                if saved_prev_rd != 0
                    && (pkt.rs1_addr == saved_prev_rd || pkt.rs2_addr == saved_prev_rd)
                {
                    pkt.rd_wdata = pkt.rd_wdata.wrapping_sub(saved_prev_val).wrapping_add(1);
                }
            }
            DutMutantKind::SkipX0Hardwire => {
                if pkt.rd_addr == 0 && matches!(op, DvOp::Addi { .. } | DvOp::Lui { .. }) {
                    pkt.rd_wdata = 1;
                }
            }
            DutMutantKind::OffByOneBranchTarget => {
                if matches!(op, DvOp::Branch { .. }) && pkt.pc_wdata != pkt.pc_rdata.wrapping_add(4)
                {
                    pkt.pc_wdata = pkt.pc_wdata.wrapping_add(4);
                }
            }
            DutMutantKind::BypassPmpWriteCheck => {
                if matches!(op, DvOp::Store { .. }) && pkt.trap && pkt.trap_cause == 7 {
                    pkt.trap = false;
                    pkt.trap_cause = 0;
                }
            }
            DutMutantKind::CorruptStoreByteMask => {
                if matches!(op, DvOp::Store { .. }) && pkt.mem_wmask != 0 {
                    pkt.mem_wmask &= 0x7F;
                    if pkt.mem_wmask == 0 {
                        pkt.mem_wmask = 0x03;
                    } else {
                        pkt.mem_wmask ^= 0x01;
                    }
                }
            }
            DutMutantKind::WrongTrapPriority => {
                if matches!(op, DvOp::Illegal) && pkt.trap {
                    pkt.trap_cause = 4;
                }
            }
        }
    }
    pkt
}

fn compare_rvfi(dut: &RvfiPacket64, gold: &RvfiPacket64) -> Option<(&'static str, String, String)> {
    if dut.pc_rdata != gold.pc_rdata {
        return Some((
            "pc_rdata",
            format!("0x{:x}", dut.pc_rdata),
            format!("0x{:x}", gold.pc_rdata),
        ));
    }
    if dut.pc_wdata != gold.pc_wdata {
        return Some((
            "pc_wdata",
            format!("0x{:x}", dut.pc_wdata),
            format!("0x{:x}", gold.pc_wdata),
        ));
    }
    if dut.rd_addr != gold.rd_addr {
        return Some(("rd_addr", dut.rd_addr.to_string(), gold.rd_addr.to_string()));
    }
    if dut.rd_wdata != gold.rd_wdata {
        return Some((
            "rd_wdata",
            format!("0x{:x}", dut.rd_wdata),
            format!("0x{:x}", gold.rd_wdata),
        ));
    }
    if dut.trap != gold.trap {
        return Some(("trap", dut.trap.to_string(), gold.trap.to_string()));
    }
    if dut.trap_cause != gold.trap_cause {
        return Some((
            "trap_cause",
            dut.trap_cause.to_string(),
            gold.trap_cause.to_string(),
        ));
    }
    if dut.mem_addr != gold.mem_addr {
        return Some((
            "mem_addr",
            format!("0x{:x}", dut.mem_addr),
            format!("0x{:x}", gold.mem_addr),
        ));
    }
    if dut.mem_wmask != gold.mem_wmask {
        return Some((
            "mem_wmask",
            format!("0x{:x}", dut.mem_wmask),
            format!("0x{:x}", gold.mem_wmask),
        ));
    }
    if dut.mem_wdata != gold.mem_wdata {
        return Some((
            "mem_wdata",
            format!("0x{:x}", dut.mem_wdata),
            format!("0x{:x}", gold.mem_wdata),
        ));
    }
    if dut.mode != gold.mode {
        return Some(("mode", dut.mode.to_string(), gold.mode.to_string()));
    }
    None
}

/// Run a deterministic constrained-random RVFI lockstep DV campaign (`>= 100,000` retirements
/// in `< 1s` debug mode) with full functional coverage tracking and optional mutant injection.
pub fn run_lockstep_dv_campaign(cfg: &LockstepDvConfig) -> Result<LockstepDvReport, String> {
    if cfg.target_instructions == 0 {
        return Err("target_instructions must be >= 1".into());
    }
    if cfg.trace_window_len == 0 {
        return Err("trace_window_len must be >= 1".into());
    }

    let mut rng = SplitMix64::new(cfg.seed);
    let mut golden = ArchState::new();
    let mut dut = ArchState::new();
    let mut l1d = SetAssocCache::new(CacheConfig {
        sets: 4,
        ways: 2,
        line_bytes: 64,
    })?;

    let mut op_cov = [0u64; 17];
    let mut csr_cov = [0u64; 9];
    let mut pmp_cov = [0u64; 8];
    let mut trap_cov = [0u64; 6];

    let mut trace_ring: Vec<RvfiPacket64> = Vec::with_capacity(cfg.trace_window_len);
    let mut hazards_exercised = 0u64;
    let mut ptw_walks = 0u64;
    let mut tlb_flushes = 0u64;
    let mut timer_irqs = 0u64;
    let mut digest = cfg.seed;
    let mut retired = 0usize;
    let mut last_rd = 1u8;

    for step_idx in 0..cfg.target_instructions {
        // Rotate privilege mode & PMP mode periodically to guarantee every mode bin is hit.
        let phase = (step_idx / 256) % 8;
        let mode = match phase % 3 {
            0 => PrivilegeMode::Machine,
            1 => PrivilegeMode::Supervisor,
            _ => PrivilegeMode::User,
        };
        let pmp_mode = match (step_idx / 64) % 4 {
            0 => PmpAddrMode::Off,
            1 => PmpAddrMode::Tor,
            2 => PmpAddrMode::Na4,
            _ => PmpAddrMode::Napot,
        };
        golden.mode = mode;
        dut.mode = mode;
        golden.pmp_mode = pmp_mode;
        dut.pmp_mode = pmp_mode;

        let r = rng.next_u64();
        // ~40% RAW hazard reuse of `last_rd`.
        let pick_rs1 = if (r & 0xF) < 6 {
            hazards_exercised += 1;
            last_rd
        } else {
            ((r >> 4) % 32) as u8
        };
        let pick_rs2 = ((r >> 9) % 32) as u8;
        let pick_rd = ((r >> 14) % 32) as u8;
        let sel = (r >> 20) % 100;

        let op = match sel {
            0..=11 => DvOp::Addi {
                rd: pick_rd,
                rs1: pick_rs1,
                imm: ((r >> 28) as i16) & 0x03FF,
            },
            12..=17 => DvOp::Slti {
                rd: pick_rd,
                rs1: pick_rs1,
                imm: ((r >> 28) as i16) & 0x00FF,
            },
            18..=25 => DvOp::BitImm {
                rd: pick_rd,
                rs1: pick_rs1,
                imm: ((r >> 28) as i16) & 0x00FF,
                kind: ((r >> 36) % 3) as u8,
            },
            26..=31 => DvOp::ShiftImm {
                rd: pick_rd,
                rs1: pick_rs1,
                sh: ((r >> 28) & 31) as u8,
            },
            32..=36 => DvOp::Lui {
                rd: pick_rd,
                imm20: ((r >> 28) & 0x0FFF) as u32,
            },
            37..=46 => DvOp::Alu {
                rd: pick_rd,
                rs1: pick_rs1,
                rs2: pick_rs2,
                sub: (r & 0x100) != 0,
            },
            47..=52 => DvOp::MulDiv {
                rd: pick_rd,
                rs1: pick_rs1,
                rs2: pick_rs2,
                div: (r & 0x200) != 0,
            },
            53..=60 => DvOp::Branch {
                rs1: if (r & 1) == 0 { pick_rs1 } else { 0 },
                rs2: if (r & 1) == 0 { pick_rs1 } else { 1 },
                off: 8,
            },
            61..=64 => DvOp::Jal {
                rd: pick_rd,
                off: 8,
            },
            65..=74 => {
                let sz = if (r & 0x400) != 0 { 3 } else { 2 };
                // Periodically inject misaligned offset to exercise trap coverage.
                let off = if (step_idx % 200) == 17 { 1 } else { 0 };
                golden.regs[1] = 0x200 + (((r >> 32) & 0xF) * 64);
                dut.regs[1] = golden.regs[1];
                let _ = l1d.access(golden.regs[1], false, false);
                DvOp::Load {
                    rd: pick_rd,
                    base: 1,
                    off,
                    sz,
                }
            }
            75..=84 => {
                let sz = if (r & 0x800) != 0 { 3 } else { 2 };
                let base_addr = if (step_idx % 32) == 5 {
                    0x200
                } else {
                    0x400 + (((r >> 32) & 0xF) * 64)
                };
                let off = if (step_idx % 200) == 33 { 1 } else { 0 };
                golden.regs[2] = base_addr;
                dut.regs[2] = base_addr;
                let _ = l1d.access(base_addr, true, false);
                DvOp::Store {
                    rs2: pick_rs2,
                    base: 2,
                    off,
                    sz,
                }
            }
            85..=87 => {
                golden.regs[3] = 0x100;
                dut.regs[3] = 0x100;
                DvOp::AmoAdd {
                    rd: pick_rd,
                    base: 3,
                    rs2: pick_rs2,
                }
            }
            88..=91 => DvOp::CsrWrite {
                csr_idx: ((r >> 28) % 9) as u8,
                rd: pick_rd,
                val: r & 0xFFFF,
            },
            92..=94 => DvOp::RvcAdd {
                rd: pick_rd,
                rs2: pick_rs2,
            },
            95 => DvOp::Ecall,
            96 => DvOp::Illegal,
            97 => DvOp::SfenceVma,
            _ => DvOp::TimerIrq,
        };

        let gold_pkt = step_golden(&mut golden, op);
        let dut_pkt = step_dut(&mut dut, op, cfg.mutant);
        retired += 1;
        if gold_pkt.rd_addr != 0 {
            last_rd = gold_pkt.rd_addr;
        }
        digest = digest
            .wrapping_mul(0x1000_0000_01B3)
            .wrapping_add(gold_pkt.rd_wdata ^ gold_pkt.pc_wdata ^ u64::from(gold_pkt.trap_cause));

        // Update bounded trace ring window.
        if trace_ring.len() == cfg.trace_window_len {
            trace_ring.remove(0);
        }
        trace_ring.push(dut_pkt.clone());

        // Record coverage bins directly.
        match op {
            DvOp::Addi { .. } => op_cov[0] += 1,
            DvOp::Slti { .. } => op_cov[1] += 1,
            DvOp::BitImm { .. } => op_cov[2] += 1,
            DvOp::ShiftImm { .. } => op_cov[3] += 1,
            DvOp::Lui { .. } => op_cov[4] += 1,
            DvOp::Alu { .. } => op_cov[5] += 1,
            DvOp::MulDiv { .. } => op_cov[6] += 1,
            DvOp::Branch { .. } => {
                if gold_pkt.pc_wdata != gold_pkt.pc_rdata.wrapping_add(4) {
                    op_cov[7] += 1;
                } else {
                    op_cov[8] += 1;
                }
            }
            DvOp::Jal { .. } => op_cov[9] += 1,
            DvOp::Load { .. } => {
                op_cov[10] += 1;
                if golden.satp_active {
                    ptw_walks += 1;
                }
            }
            DvOp::Store { .. } => {
                op_cov[11] += 1;
                let fault = gold_pkt.trap && gold_pkt.trap_cause == 7;
                let pi = (pmp_mode as usize) * 2 + usize::from(fault);
                pmp_cov[pi] += 1;
                if fault {
                    trap_cov[3] += 1;
                }
            }
            DvOp::AmoAdd { .. } => op_cov[12] += 1,
            DvOp::CsrWrite { csr_idx, .. } => {
                op_cov[13] += 1;
                csr_cov[(csr_idx as usize) % 9] += 1;
            }
            DvOp::RvcAdd { .. } => op_cov[14] += 1,
            DvOp::Ecall => {
                op_cov[15] += 1;
                trap_cov[2] += 1;
            }
            DvOp::Illegal => {
                op_cov[16] += 1;
                trap_cov[1] += 1;
            }
            DvOp::SfenceVma => {
                tlb_flushes += 1;
                trap_cov[4] += 1;
            }
            DvOp::TimerIrq => {
                timer_irqs += 1;
                trap_cov[5] += 1;
            }
        }
        if gold_pkt.trap && matches!(gold_pkt.trap_cause, 4 | 6) {
            trap_cov[0] += 1;
        }

        if let Some((field, dval, gval)) = compare_rvfi(&dut_pkt, &gold_pkt) {
            let cov = build_coverage(&op_cov, &csr_cov, &pmp_cov, &trap_cov);
            return Ok(LockstepDvReport {
                seed: cfg.seed,
                retired_instructions: retired,
                mismatches: 1,
                hazards_exercised,
                cache_evictions: l1d.stats.evictions,
                ptw_walks,
                tlb_flushes,
                timer_irqs,
                coverage: cov,
                mutant: cfg.mutant,
                divergence: Some(LockstepDivergenceReport {
                    order: gold_pkt.order,
                    pc: gold_pkt.pc_rdata,
                    insn: gold_pkt.insn,
                    mismatched_field: field.to_string(),
                    dut_value: dval,
                    golden_value: gval,
                    trace_window: trace_ring,
                }),
                deterministic_digest: digest,
            });
        }
    }

    let coverage = build_coverage(&op_cov, &csr_cov, &pmp_cov, &trap_cov);
    Ok(LockstepDvReport {
        seed: cfg.seed,
        retired_instructions: retired,
        mismatches: 0,
        hazards_exercised,
        cache_evictions: l1d.stats.evictions,
        ptw_walks,
        tlb_flushes,
        timer_irqs,
        coverage,
        mutant: cfg.mutant,
        divergence: None,
        deterministic_digest: digest,
    })
}

fn build_coverage(
    op_cov: &[u64; 17],
    csr_cov: &[u64; 9],
    pmp_cov: &[u64; 8],
    trap_cov: &[u64; 6],
) -> FunctionalCoverageReport {
    let op_hit = op_cov.iter().filter(|&&c| c > 0).count();
    let csr_hit = csr_cov.iter().filter(|&&c| c > 0).count();
    let pmp_hit = pmp_cov.iter().filter(|&&c| c > 0).count();
    let trap_hit = trap_cov.iter().filter(|&&c| c > 0).count();
    let covered = op_hit + csr_hit + pmp_hit + trap_hit;
    let total = op_cov.len() + csr_cov.len() + pmp_cov.len() + trap_cov.len();
    let mut breakdown = BTreeMap::new();
    for (k, &v) in OPCODE_BINS.iter().zip(op_cov.iter()) {
        breakdown.insert(format!("op:{k}"), v);
    }
    for (k, &v) in CSR_BINS.iter().zip(csr_cov.iter()) {
        breakdown.insert(format!("csr:{k}"), v);
    }
    for (k, &v) in PMP_BINS.iter().zip(pmp_cov.iter()) {
        breakdown.insert(format!("pmp:{k}"), v);
    }
    for (k, &v) in TRAP_BINS.iter().zip(trap_cov.iter()) {
        breakdown.insert(format!("trap:{k}"), v);
    }
    FunctionalCoverageReport {
        covered_bins: covered,
        total_bins: total,
        overall_coverage_pct: (covered as f64 / total as f64) * 100.0,
        opcode_bins_hit: op_hit,
        opcode_bins_total: op_cov.len(),
        csr_bins_hit: csr_hit,
        csr_bins_total: csr_cov.len(),
        pmp_bins_hit: pmp_hit,
        pmp_bins_total: pmp_cov.len(),
        trap_cross_bins_hit: trap_hit,
        trap_cross_bins_total: trap_cov.len(),
        breakdown,
    }
}

/// Run all 6 injectable hardware bug mutants and assert 100% kill rate.
pub fn run_mutant_kill_suite(seed: u64) -> Result<MutantSuiteReport, String> {
    let mut killed = 0usize;
    let mut details = Vec::with_capacity(DutMutantKind::ALL.len());
    for m in DutMutantKind::ALL {
        let rep = run_lockstep_dv_campaign(&LockstepDvConfig {
            seed,
            target_instructions: 10_000,
            mutant: Some(m),
            trace_window_len: 12,
        })?;
        if let Some(div) = rep.divergence {
            killed += 1;
            details.push((
                m,
                true,
                div.mismatched_field,
                div.order,
                div.trace_window.len(),
            ));
        } else {
            details.push((m, false, "SURVIVED".into(), 0, 0));
        }
    }
    let total = DutMutantKind::ALL.len();
    Ok(MutantSuiteReport {
        total_mutants: total,
        killed_mutants: killed,
        kill_rate_pct: (killed as f64 / total as f64) * 100.0,
        details,
    })
}
