//! TODO V2-3.2 — Cycle-Accurate SIMT GPU Streaming Multiprocessor (SM) Pipeline.
//!
//! Models:
//! - Multi-warp scheduler (`RoundRobin`, `GreedyThenOldest`)
//! - Hardware IPDOM reconvergence stack for divergent branches
//! - Banked shared-memory LSU with exact bank-conflict serialization
//! - L1 cache + MSHR miss-status handling register table (secondary miss merging + full stalls)
//! - CTA barrier synchronization unit
//! - Global memory atomic operations (`AtomicAdd`, `AtomicMax`)
//! - Dedicated 4x4 Tensor-Core MMA pipeline

use crate::tpu_decoupled::{DecoupledTpu, DecoupledTpuConfig, TpuDataflow};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SimtSchedulerPolicy {
    RoundRobin,
    GreedyThenOldest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimtPipelineConfig {
    pub num_warps: usize,
    pub warp_size: usize,
    pub num_regs: usize,
    pub shared_banks: usize,
    pub shared_words: usize,
    pub global_words: usize,
    pub l1_line_words: usize,
    pub l1_lines: usize,
    pub l1_miss_latency: u64,
    pub mshr_entries: usize,
    pub tensor_mma_latency: u64,
    pub policy: SimtSchedulerPolicy,
}

impl Default for SimtPipelineConfig {
    fn default() -> Self {
        Self {
            num_warps: 2,
            warp_size: 8,
            num_regs: 16,
            shared_banks: 8,
            shared_words: 256,
            global_words: 512,
            l1_line_words: 4,
            l1_lines: 16,
            l1_miss_latency: 12,
            mshr_entries: 4,
            tensor_mma_latency: 4,
            policy: SimtSchedulerPolicy::RoundRobin,
        }
    }
}

impl SimtPipelineConfig {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=16).contains(&self.num_warps) {
            return Err("num_warps must be in 1..=16".into());
        }
        if !(1..=32).contains(&self.warp_size) {
            return Err("warp_size must be in 1..=32".into());
        }
        if !(4..=64).contains(&self.num_regs) {
            return Err("num_regs must be in 4..=64".into());
        }
        if self.shared_banks == 0 || !self.shared_banks.is_power_of_two() {
            return Err("shared_banks must be a power of two > 0".into());
        }
        if self.l1_line_words == 0 || !self.l1_line_words.is_power_of_two() {
            return Err("l1_line_words must be a power of two > 0".into());
        }
        if self.l1_lines == 0 || self.mshr_entries == 0 {
            return Err("l1_lines and mshr_entries must be > 0".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SimtAluOp {
    Add,
    Sub,
    Mul,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    SetLt,
    SetEq,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SimtInst {
    MovImm {
        rd: usize,
        imm: i32,
    },
    LaneId {
        rd: usize,
    },
    WarpId {
        rd: usize,
    },
    Alu {
        alu_op: SimtAluOp,
        rd: usize,
        rs1: usize,
        rs2: usize,
    },
    /// Divergent branch: lanes where `reg[pred_reg] != 0` branch to `target_pc`;
    /// others fall through to `pc + 1`; IPDOM reconverges at `reconv_pc`.
    BranchDiv {
        pred_reg: usize,
        target_pc: usize,
        reconv_pc: usize,
    },
    Jump {
        target_pc: usize,
    },
    SharedLoad {
        rd: usize,
        addr_reg: usize,
    },
    SharedStore {
        addr_reg: usize,
        val_reg: usize,
    },
    GlobalLoad {
        rd: usize,
        addr_reg: usize,
    },
    GlobalStore {
        addr_reg: usize,
        val_reg: usize,
    },
    AtomicAdd {
        rd: usize,
        addr_reg: usize,
        val_reg: usize,
    },
    AtomicMax {
        rd: usize,
        addr_reg: usize,
        val_reg: usize,
    },
    Barrier,
    /// Execute a `dim x dim` INT32 matrix multiply-accumulate `D = A*B + C` in global memory.
    TensorMma {
        a_base_word: usize,
        b_base_word: usize,
        c_base_word: usize,
        d_base_word: usize,
        dim: usize,
    },
    Exit,
}

#[derive(Debug, Clone)]
struct IpdomFrame {
    reconv_pc: usize,
    pending_pc: usize,
    pending_mask: u32,
}

#[derive(Debug, Clone)]
struct WarpState {
    warp_id: usize,
    pc: usize,
    active_mask: u32,
    ipdom_stack: Vec<IpdomFrame>,
    regs: Vec<Vec<i32>>, // [lane][reg]
    stall_until: u64,
    waiting_mshr_line: Option<usize>,
    at_barrier: bool,
    exited: bool,
}

#[derive(Debug, Clone)]
struct MshrEntry {
    line_addr: usize,
    ready_cycle: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimtPipelineReport {
    pub total_cycles: u64,
    pub instructions_issued: u64,
    pub warp_divergences: u64,
    pub reconvergences: u64,
    pub shared_bank_conflicts: u64,
    pub l1_hits: u64,
    pub l1_misses: u64,
    pub mshr_merges: u64,
    pub mshr_full_stalls: u64,
    pub barrier_stalls: u64,
    pub atomic_ops: u64,
    pub atomic_collisions: u64,
    pub tensor_mma_ops: u64,
    pub tensor_macs: u64,
    pub warps_completed: usize,
    pub final_shared_mem: Vec<i32>,
    pub final_global_mem: Vec<i32>,
}

pub struct SimtPipeline {
    cfg: SimtPipelineConfig,
}

impl SimtPipeline {
    pub fn new(cfg: SimtPipelineConfig) -> Result<Self, String> {
        cfg.validate()?;
        Ok(Self { cfg })
    }

    pub fn run_program(
        &self,
        program: &[SimtInst],
        initial_global_mem: &[i32],
        max_cycles: u64,
    ) -> Result<SimtPipelineReport, String> {
        if program.is_empty() {
            return Err("SIMT program must not be empty".into());
        }
        let mut global_mem = vec![0i32; self.cfg.global_words.max(initial_global_mem.len())];
        global_mem[..initial_global_mem.len()].copy_from_slice(initial_global_mem);
        let mut shared_mem = vec![0i32; self.cfg.shared_words];

        let full_mask: u32 = if self.cfg.warp_size == 32 {
            u32::MAX
        } else {
            (1u32 << self.cfg.warp_size) - 1
        };

        let mut warps: Vec<WarpState> = (0..self.cfg.num_warps)
            .map(|wid| WarpState {
                warp_id: wid,
                pc: 0,
                active_mask: full_mask,
                ipdom_stack: Vec::new(),
                regs: vec![vec![0i32; self.cfg.num_regs]; self.cfg.warp_size],
                stall_until: 0,
                waiting_mshr_line: None,
                at_barrier: false,
                exited: false,
            })
            .collect();

        // Direct-mapped L1 tags + MSHR table
        let mut l1_tags: Vec<Option<usize>> = vec![None; self.cfg.l1_lines];
        let mut mshrs: Vec<MshrEntry> = Vec::new();

        let mut cycle = 0u64;
        let mut rr_cursor = 0usize;
        let mut last_warp_issued = 0usize;

        let mut instructions_issued = 0u64;
        let mut warp_divergences = 0u64;
        let mut reconvergences = 0u64;
        let mut shared_bank_conflicts = 0u64;
        let mut l1_hits = 0u64;
        let mut l1_misses = 0u64;
        let mut mshr_merges = 0u64;
        let mut mshr_full_stalls = 0u64;
        let mut barrier_stalls = 0u64;
        let mut atomic_ops = 0u64;
        let mut atomic_collisions = 0u64;
        let mut tensor_mma_ops = 0u64;
        let mut tensor_macs = 0u64;

        while cycle < max_cycles {
            if warps.iter().all(|w| w.exited) {
                break;
            }
            cycle += 1;

            // 1. Retire completed MSHR fills into L1 and wake waiting warps
            let mut completed_lines: Vec<usize> = Vec::new();
            mshrs.retain(|entry| {
                if entry.ready_cycle <= cycle {
                    completed_lines.push(entry.line_addr);
                    false
                } else {
                    true
                }
            });
            for line in completed_lines {
                let slot = line % self.cfg.l1_lines;
                l1_tags[slot] = Some(line);
                for w in &mut warps {
                    if w.waiting_mshr_line == Some(line) {
                        w.waiting_mshr_line = None;
                    }
                }
            }

            // 2. CTA Barrier release when all non-exited warps have arrived
            let active_warps = warps.iter().filter(|w| !w.exited).count();
            let barrier_warps = warps.iter().filter(|w| !w.exited && w.at_barrier).count();
            if active_warps > 0 && barrier_warps == active_warps {
                for w in &mut warps {
                    if w.at_barrier {
                        w.at_barrier = false;
                        w.pc += 1;
                    }
                }
            } else if barrier_warps > 0 {
                barrier_stalls += barrier_warps as u64;
            }

            // 3. Pick one ready warp according to scheduling policy
            let is_ready = |w: &WarpState| -> bool {
                !w.exited
                    && !w.at_barrier
                    && w.waiting_mshr_line.is_none()
                    && w.stall_until <= cycle
            };

            let picked_idx: Option<usize> = match self.cfg.policy {
                SimtSchedulerPolicy::RoundRobin => {
                    let mut chosen = None;
                    for off in 0..warps.len() {
                        let idx = (rr_cursor + off) % warps.len();
                        if is_ready(&warps[idx]) {
                            chosen = Some(idx);
                            rr_cursor = (idx + 1) % warps.len();
                            break;
                        }
                    }
                    chosen
                }
                SimtSchedulerPolicy::GreedyThenOldest => {
                    if is_ready(&warps[last_warp_issued]) {
                        Some(last_warp_issued)
                    } else {
                        warps.iter().position(is_ready)
                    }
                }
            };

            let Some(widx) = picked_idx else {
                continue;
            };
            last_warp_issued = widx;

            let w = &mut warps[widx];
            // Check IPDOM reconvergence before fetching at `w.pc`
            while let Some(top) = w.ipdom_stack.last() {
                if w.pc != top.reconv_pc {
                    break;
                }
                let frame = w.ipdom_stack.pop().unwrap();
                if frame.pending_pc == usize::MAX {
                    w.active_mask = frame.pending_mask;
                    reconvergences += 1;
                } else {
                    let combined = w.active_mask | frame.pending_mask;
                    w.ipdom_stack.push(IpdomFrame {
                        reconv_pc: frame.reconv_pc,
                        pending_pc: usize::MAX,
                        pending_mask: combined,
                    });
                    w.active_mask = frame.pending_mask;
                    w.pc = frame.pending_pc;
                    break;
                }
            }

            if w.pc >= program.len() {
                w.exited = true;
                continue;
            }
            let inst = program[w.pc].clone();
            instructions_issued += 1;

            match inst {
                SimtInst::MovImm { rd, imm } => {
                    for lane in 0..self.cfg.warp_size {
                        if ((w.active_mask >> lane) & 1) != 0 {
                            w.regs[lane][rd] = imm;
                        }
                    }
                    w.pc += 1;
                }
                SimtInst::LaneId { rd } => {
                    for lane in 0..self.cfg.warp_size {
                        if ((w.active_mask >> lane) & 1) != 0 {
                            w.regs[lane][rd] = lane as i32;
                        }
                    }
                    w.pc += 1;
                }
                SimtInst::WarpId { rd } => {
                    for lane in 0..self.cfg.warp_size {
                        if ((w.active_mask >> lane) & 1) != 0 {
                            w.regs[lane][rd] = w.warp_id as i32;
                        }
                    }
                    w.pc += 1;
                }
                SimtInst::Alu {
                    alu_op,
                    rd,
                    rs1,
                    rs2,
                } => {
                    for lane in 0..self.cfg.warp_size {
                        if ((w.active_mask >> lane) & 1) != 0 {
                            let a = w.regs[lane][rs1];
                            let b = w.regs[lane][rs2];
                            w.regs[lane][rd] = match alu_op {
                                SimtAluOp::Add => a.wrapping_add(b),
                                SimtAluOp::Sub => a.wrapping_sub(b),
                                SimtAluOp::Mul => a.wrapping_mul(b),
                                SimtAluOp::And => a & b,
                                SimtAluOp::Or => a | b,
                                SimtAluOp::Xor => a ^ b,
                                SimtAluOp::Shl => a.wrapping_shl((b & 31) as u32),
                                SimtAluOp::Shr => ((a as u32).wrapping_shr((b & 31) as u32)) as i32,
                                SimtAluOp::SetLt => i32::from(a < b),
                                SimtAluOp::SetEq => i32::from(a == b),
                            };
                        }
                    }
                    w.pc += 1;
                }
                SimtInst::BranchDiv {
                    pred_reg,
                    target_pc,
                    reconv_pc,
                } => {
                    let mut taken_mask = 0u32;
                    let mut not_taken_mask = 0u32;
                    for lane in 0..self.cfg.warp_size {
                        if ((w.active_mask >> lane) & 1) != 0 {
                            if w.regs[lane][pred_reg] != 0 {
                                taken_mask |= 1u32 << lane;
                            } else {
                                not_taken_mask |= 1u32 << lane;
                            }
                        }
                    }
                    if taken_mask != 0 && not_taken_mask != 0 {
                        warp_divergences += 1;
                        w.ipdom_stack.push(IpdomFrame {
                            reconv_pc,
                            pending_pc: target_pc,
                            pending_mask: taken_mask,
                        });
                        w.active_mask = not_taken_mask;
                        w.pc += 1;
                    } else if taken_mask != 0 {
                        w.pc = target_pc;
                    } else {
                        w.pc += 1;
                    }
                }
                SimtInst::Jump { target_pc } => {
                    w.pc = target_pc;
                }
                SimtInst::SharedLoad { rd, addr_reg } => {
                    let mut bank_addrs: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
                    for lane in 0..self.cfg.warp_size {
                        if ((w.active_mask >> lane) & 1) != 0 {
                            let addr = (w.regs[lane][addr_reg].max(0) as usize) % shared_mem.len();
                            bank_addrs
                                .entry(addr % self.cfg.shared_banks)
                                .or_default()
                                .insert(addr);
                            w.regs[lane][rd] = shared_mem[addr];
                        }
                    }
                    let max_way = bank_addrs.values().map(|s| s.len()).max().unwrap_or(1);
                    if max_way > 1 {
                        let extra = (max_way - 1) as u64;
                        shared_bank_conflicts += extra;
                        w.stall_until = cycle + extra;
                    }
                    w.pc += 1;
                }
                SimtInst::SharedStore { addr_reg, val_reg } => {
                    let mut bank_addrs: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
                    for lane in 0..self.cfg.warp_size {
                        if ((w.active_mask >> lane) & 1) != 0 {
                            let addr = (w.regs[lane][addr_reg].max(0) as usize) % shared_mem.len();
                            bank_addrs
                                .entry(addr % self.cfg.shared_banks)
                                .or_default()
                                .insert(addr);
                            shared_mem[addr] = w.regs[lane][val_reg];
                        }
                    }
                    let max_way = bank_addrs.values().map(|s| s.len()).max().unwrap_or(1);
                    if max_way > 1 {
                        let extra = (max_way - 1) as u64;
                        shared_bank_conflicts += extra;
                        w.stall_until = cycle + extra;
                    }
                    w.pc += 1;
                }
                SimtInst::GlobalLoad { rd, addr_reg } => {
                    // Check distinct cache lines touched by active lanes
                    let mut miss_lines: Vec<usize> = Vec::new();
                    for lane in 0..self.cfg.warp_size {
                        if ((w.active_mask >> lane) & 1) != 0 {
                            let addr = (w.regs[lane][addr_reg].max(0) as usize) % global_mem.len();
                            let line = addr / self.cfg.l1_line_words;
                            let slot = line % self.cfg.l1_lines;
                            if l1_tags[slot] != Some(line) && !miss_lines.contains(&line) {
                                miss_lines.push(line);
                            }
                        }
                    }
                    if miss_lines.is_empty() {
                        l1_hits += 1;
                        for lane in 0..self.cfg.warp_size {
                            if ((w.active_mask >> lane) & 1) != 0 {
                                let addr =
                                    (w.regs[lane][addr_reg].max(0) as usize) % global_mem.len();
                                w.regs[lane][rd] = global_mem[addr];
                            }
                        }
                        w.pc += 1;
                    } else {
                        // Service first missing line through MSHR table (retry load on fill)
                        let line = miss_lines[0];
                        if mshrs.iter().any(|m| m.line_addr == line) {
                            mshr_merges += 1;
                            w.waiting_mshr_line = Some(line);
                        } else if mshrs.len() < self.cfg.mshr_entries {
                            l1_misses += 1;
                            mshrs.push(MshrEntry {
                                line_addr: line,
                                ready_cycle: cycle + self.cfg.l1_miss_latency,
                            });
                            w.waiting_mshr_line = Some(line);
                        } else {
                            mshr_full_stalls += 1;
                        }
                        // Do NOT advance PC; instruction replays once L1 line fills
                    }
                }
                SimtInst::GlobalStore { addr_reg, val_reg } => {
                    for lane in 0..self.cfg.warp_size {
                        if ((w.active_mask >> lane) & 1) != 0 {
                            let addr = (w.regs[lane][addr_reg].max(0) as usize) % global_mem.len();
                            global_mem[addr] = w.regs[lane][val_reg];
                            let line = addr / self.cfg.l1_line_words;
                            l1_tags[line % self.cfg.l1_lines] = Some(line);
                        }
                    }
                    w.pc += 1;
                }
                SimtInst::AtomicAdd {
                    rd,
                    addr_reg,
                    val_reg,
                } => {
                    let mut addr_counts: BTreeMap<usize, usize> = BTreeMap::new();
                    for lane in 0..self.cfg.warp_size {
                        if ((w.active_mask >> lane) & 1) != 0 {
                            let addr = (w.regs[lane][addr_reg].max(0) as usize) % global_mem.len();
                            *addr_counts.entry(addr).or_insert(0) += 1;
                            let old = global_mem[addr];
                            global_mem[addr] = old.wrapping_add(w.regs[lane][val_reg]);
                            w.regs[lane][rd] = old;
                            atomic_ops += 1;
                        }
                    }
                    let collisions: u64 = addr_counts
                        .values()
                        .map(|&c| c.saturating_sub(1) as u64)
                        .sum();
                    if collisions > 0 {
                        atomic_collisions += collisions;
                        w.stall_until = cycle + collisions;
                    }
                    w.pc += 1;
                }
                SimtInst::AtomicMax {
                    rd,
                    addr_reg,
                    val_reg,
                } => {
                    let mut addr_counts: BTreeMap<usize, usize> = BTreeMap::new();
                    for lane in 0..self.cfg.warp_size {
                        if ((w.active_mask >> lane) & 1) != 0 {
                            let addr = (w.regs[lane][addr_reg].max(0) as usize) % global_mem.len();
                            *addr_counts.entry(addr).or_insert(0) += 1;
                            let old = global_mem[addr];
                            global_mem[addr] = old.max(w.regs[lane][val_reg]);
                            w.regs[lane][rd] = old;
                            atomic_ops += 1;
                        }
                    }
                    let collisions: u64 = addr_counts
                        .values()
                        .map(|&c| c.saturating_sub(1) as u64)
                        .sum();
                    if collisions > 0 {
                        atomic_collisions += collisions;
                        w.stall_until = cycle + collisions;
                    }
                    w.pc += 1;
                }
                SimtInst::Barrier => {
                    w.at_barrier = true;
                }
                SimtInst::TensorMma {
                    a_base_word,
                    b_base_word,
                    c_base_word,
                    d_base_word,
                    dim,
                } => {
                    let d = dim.clamp(1, 8);
                    let need = d * d;
                    if a_base_word + need > global_mem.len()
                        || b_base_word + need > global_mem.len()
                        || c_base_word + need > global_mem.len()
                        || d_base_word + need > global_mem.len()
                    {
                        return Err("TensorMma matrix base exceeds global_mem bounds".into());
                    }
                    let mut out = vec![0i32; need];
                    for r in 0..d {
                        for c in 0..d {
                            let mut acc = global_mem[c_base_word + r * d + c];
                            for p in 0..d {
                                acc = acc.wrapping_add(
                                    global_mem[a_base_word + r * d + p]
                                        .wrapping_mul(global_mem[b_base_word + p * d + c]),
                                );
                            }
                            out[r * d + c] = acc;
                        }
                    }
                    global_mem[d_base_word..d_base_word + need].copy_from_slice(&out);
                    tensor_mma_ops += 1;
                    tensor_macs += (d * d * d) as u64;
                    w.stall_until = cycle + self.cfg.tensor_mma_latency;
                    w.pc += 1;
                }
                SimtInst::Exit => {
                    w.exited = true;
                }
            }
        }

        let warps_completed = warps.iter().filter(|w| w.exited).count();
        Ok(SimtPipelineReport {
            total_cycles: cycle,
            instructions_issued,
            warp_divergences,
            reconvergences,
            shared_bank_conflicts,
            l1_hits,
            l1_misses,
            mshr_merges,
            mshr_full_stalls,
            barrier_stalls,
            atomic_ops,
            atomic_collisions,
            tensor_mma_ops,
            tensor_macs,
            warps_completed,
            final_shared_mem: shared_mem,
            final_global_mem: global_mem,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "engine", rename_all = "snake_case")]
pub enum AccelPresetResult {
    Tpu {
        preset: String,
        dataflow: TpuDataflow,
        total_cycles: u64,
        overlap_cycles: u64,
        dma_contention_cycles: u64,
        sram_bank_conflicts: u64,
        acc_bank_conflicts: u64,
        macs_executed: u64,
        array_utilization: f64,
        checksum_i64: i64,
    },
    Gpu {
        preset: String,
        total_cycles: u64,
        instructions_issued: u64,
        warp_divergences: u64,
        reconvergences: u64,
        shared_bank_conflicts: u64,
        l1_hits: u64,
        l1_misses: u64,
        mshr_merges: u64,
        mshr_full_stalls: u64,
        atomic_ops: u64,
        tensor_mma_ops: u64,
        tensor_macs: u64,
        warps_completed: usize,
        reduction_sum: i32,
    },
}

/// Run built-in V2-3.2 decoupled TPU or cycle-accurate SIMT GPU benchmark presets.
pub fn run_accel_pipeline_preset(preset: &str) -> Result<AccelPresetResult, String> {
    match preset {
        "tpu_os_16x16" | "tpu_ws_16x16" => {
            let dataflow = if preset == "tpu_ws_16x16" {
                TpuDataflow::WeightStationary
            } else {
                TpuDataflow::OutputStationary
            };
            let cfg = DecoupledTpuConfig {
                array_dim: 4,
                dataflow,
                sram_banks: 8,
                acc_banks: 4,
                dma_bytes_per_cycle: 16,
                dma_startup_latency: 4,
                double_buffered: true,
            };
            let tpu = DecoupledTpu::new(cfg)?;
            let (m, k, n) = (16, 16, 16);
            let a: Vec<i8> = (0..(m * k)).map(|i| ((i % 7) as i8) - 3).collect();
            let b: Vec<i8> = (0..(k * n)).map(|i| ((i % 5) as i8) - 2).collect();
            let rep = tpu.run_gemm(&a, &b, m, k, n)?;
            let checksum: i64 = rep.output_c.iter().map(|&v| i64::from(v)).sum();
            Ok(AccelPresetResult::Tpu {
                preset: preset.into(),
                dataflow: rep.dataflow,
                total_cycles: rep.total_cycles,
                overlap_cycles: rep.overlap_cycles,
                dma_contention_cycles: rep.dma_contention_cycles,
                sram_bank_conflicts: rep.sram_stats.bank_conflicts,
                acc_bank_conflicts: rep.acc_stats.bank_conflicts,
                macs_executed: rep.macs_executed,
                array_utilization: rep.array_utilization,
                checksum_i64: checksum,
            })
        }
        "gpu_div_lsu_atomic" => {
            let cfg = SimtPipelineConfig {
                num_warps: 2,
                warp_size: 8,
                shared_banks: 8,
                l1_line_words: 4,
                l1_lines: 8,
                l1_miss_latency: 10,
                mshr_entries: 2,
                ..SimtPipelineConfig::default()
            };
            let gpu = SimtPipeline::new(cfg)?;
            let mut gmem = vec![0i32; 128];
            for (i, slot) in gmem.iter_mut().enumerate().take(64) {
                *slot = (i as i32) + 1;
            }
            // Program:
            // r0 = lane_id, r1 = warp_id, r2 = 4, r3 = (lane < 4)
            // GlobalLoad r4 = gmem[lane*4] (triggers L1 misses & MSHR merges across 2 warps!)
            // Divergent branch on r3: lanes >= 4 add 10, lanes < 4 add 20, reconverge at pc 10
            // SharedStore smem[lane*2] = r4 (2-way bank conflicts on 8 banks!)
            // Barrier
            // AtomicAdd gmem[100] += r4 (16 lanes colliding -> exact sum!)
            let prog = vec![
                SimtInst::LaneId { rd: 0 },
                SimtInst::WarpId { rd: 1 },
                SimtInst::MovImm { rd: 2, imm: 4 },
                SimtInst::Alu {
                    alu_op: SimtAluOp::Mul,
                    rd: 5,
                    rs1: 0,
                    rs2: 2,
                },
                SimtInst::GlobalLoad { rd: 4, addr_reg: 5 },
                SimtInst::Alu {
                    alu_op: SimtAluOp::SetLt,
                    rd: 3,
                    rs1: 0,
                    rs2: 2,
                },
                SimtInst::BranchDiv {
                    pred_reg: 3,
                    target_pc: 9,
                    reconv_pc: 11,
                },
                // Fall-through (lane >= 4): r4 += 10
                SimtInst::MovImm { rd: 6, imm: 10 },
                SimtInst::Jump { target_pc: 10 },
                // Taken (lane < 4): r4 += 20
                SimtInst::MovImm { rd: 6, imm: 20 },
                // Reconverge helper before 11 -> put ALU inside each or at 11
                SimtInst::Alu {
                    alu_op: SimtAluOp::Add,
                    rd: 4,
                    rs1: 4,
                    rs2: 6,
                },
                // Shared memory stride-2 store (2-way bank conflict)
                SimtInst::MovImm { rd: 7, imm: 2 },
                SimtInst::Alu {
                    alu_op: SimtAluOp::Mul,
                    rd: 8,
                    rs1: 0,
                    rs2: 7,
                },
                SimtInst::SharedStore {
                    addr_reg: 8,
                    val_reg: 4,
                },
                SimtInst::Barrier,
                SimtInst::MovImm { rd: 9, imm: 100 },
                SimtInst::AtomicAdd {
                    rd: 10,
                    addr_reg: 9,
                    val_reg: 4,
                },
                SimtInst::Exit,
            ];
            let rep = gpu.run_program(&prog, &gmem, 5000)?;
            Ok(AccelPresetResult::Gpu {
                preset: preset.into(),
                total_cycles: rep.total_cycles,
                instructions_issued: rep.instructions_issued,
                warp_divergences: rep.warp_divergences,
                reconvergences: rep.reconvergences,
                shared_bank_conflicts: rep.shared_bank_conflicts,
                l1_hits: rep.l1_hits,
                l1_misses: rep.l1_misses,
                mshr_merges: rep.mshr_merges,
                mshr_full_stalls: rep.mshr_full_stalls,
                atomic_ops: rep.atomic_ops,
                tensor_mma_ops: rep.tensor_mma_ops,
                tensor_macs: rep.tensor_macs,
                warps_completed: rep.warps_completed,
                reduction_sum: rep.final_global_mem[100],
            })
        }
        "gpu_tensor_barrier" => {
            let cfg = SimtPipelineConfig {
                num_warps: 2,
                warp_size: 8,
                policy: SimtSchedulerPolicy::GreedyThenOldest,
                ..SimtPipelineConfig::default()
            };
            let gpu = SimtPipeline::new(cfg)?;
            let mut gmem = vec![0i32; 128];
            // A = identity(4x4) at 0..16, B = [1..16] at 16..32, C = all 1s at 32..48, D -> 48..64
            for r in 0..4 {
                gmem[r * 4 + r] = 1;
            }
            for i in 0..16 {
                gmem[16 + i] = (i as i32) + 1;
                gmem[32 + i] = 1;
            }
            let prog = vec![
                SimtInst::TensorMma {
                    a_base_word: 0,
                    b_base_word: 16,
                    c_base_word: 32,
                    d_base_word: 48,
                    dim: 4,
                },
                SimtInst::Barrier,
                SimtInst::Exit,
            ];
            let rep = gpu.run_program(&prog, &gmem, 5000)?;
            let d_sum: i32 = rep.final_global_mem[48..64].iter().sum();
            Ok(AccelPresetResult::Gpu {
                preset: preset.into(),
                total_cycles: rep.total_cycles,
                instructions_issued: rep.instructions_issued,
                warp_divergences: rep.warp_divergences,
                reconvergences: rep.reconvergences,
                shared_bank_conflicts: rep.shared_bank_conflicts,
                l1_hits: rep.l1_hits,
                l1_misses: rep.l1_misses,
                mshr_merges: rep.mshr_merges,
                mshr_full_stalls: rep.mshr_full_stalls,
                atomic_ops: rep.atomic_ops,
                tensor_mma_ops: rep.tensor_mma_ops,
                tensor_macs: rep.tensor_macs,
                warps_completed: rep.warps_completed,
                reduction_sum: d_sum,
            })
        }
        other => Err(format!("unsupported accelPipeline preset '{other}'")),
    }
}
