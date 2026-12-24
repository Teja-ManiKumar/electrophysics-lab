//! TODO V2-3.2 — Decoupled Load/Execute/Store Systolic TPU Engine.
//!
//! Models independent Load, Execute, and Store controllers communicating through
//! ping-pong double-buffered banked SRAM scratchpads and banked accumulators,
//! supporting both Output-Stationary (OS) and Weight-Stationary (WS) dataflows
//! over a shared DMA bus with explicit cycle-level contention arbitration.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TpuDataflow {
    OutputStationary,
    WeightStationary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecoupledTpuConfig {
    /// Systolic array dimension N (N x N MAC array, 2..=64).
    pub array_dim: usize,
    pub dataflow: TpuDataflow,
    /// Number of SRAM scratchpad banks (power of two, 2..=32).
    pub sram_banks: usize,
    /// Number of accumulator SRAM banks (power of two, 2..=32).
    pub acc_banks: usize,
    /// Shared off-chip DMA bus bandwidth in bytes per cycle.
    pub dma_bytes_per_cycle: usize,
    /// Off-chip DRAM/HBM request latency (cycles) per burst.
    pub dma_startup_latency: u64,
    /// Enable double-buffering (2 ping-pong slots) between Load/Execute/Store.
    pub double_buffered: bool,
}

impl Default for DecoupledTpuConfig {
    fn default() -> Self {
        Self {
            array_dim: 4,
            dataflow: TpuDataflow::OutputStationary,
            sram_banks: 8,
            acc_banks: 4,
            dma_bytes_per_cycle: 16,
            dma_startup_latency: 4,
            double_buffered: true,
        }
    }
}

impl DecoupledTpuConfig {
    pub fn validate(&self) -> Result<(), String> {
        if !(2..=64).contains(&self.array_dim) {
            return Err(format!(
                "array_dim {} out of supported range 2..=64",
                self.array_dim
            ));
        }
        if !(2..=32).contains(&self.sram_banks) || !self.sram_banks.is_power_of_two() {
            return Err(format!(
                "sram_banks {} must be a power of two in 2..=32",
                self.sram_banks
            ));
        }
        if !(2..=32).contains(&self.acc_banks) || !self.acc_banks.is_power_of_two() {
            return Err(format!(
                "acc_banks {} must be a power of two in 2..=32",
                self.acc_banks
            ));
        }
        if self.dma_bytes_per_cycle == 0 {
            return Err("dma_bytes_per_cycle must be > 0".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BankedMemoryStats {
    pub banks: usize,
    pub reads: u64,
    pub writes: u64,
    pub bank_conflicts: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecoupledTpuReport {
    pub dataflow: TpuDataflow,
    pub array_dim: usize,
    pub m: usize,
    pub k: usize,
    pub n: usize,
    pub total_cycles: u64,
    pub load_busy_cycles: u64,
    pub execute_busy_cycles: u64,
    pub store_busy_cycles: u64,
    pub overlap_cycles: u64,
    pub dma_contention_cycles: u64,
    pub sram_stats: BankedMemoryStats,
    pub acc_stats: BankedMemoryStats,
    pub weight_preload_cycles: u64,
    pub macs_executed: u64,
    pub array_utilization: f64,
    pub double_buffered: bool,
    pub output_c: Vec<i32>,
}

#[derive(Debug, Clone)]
struct LoadJob {
    tile_id: usize,
    slot: usize,
    bytes_remaining: usize,
    startup_left: u64,
    started: bool,
    tile_rows: usize,
    tile_cols: usize,
}

#[derive(Debug, Clone)]
struct ExecJob {
    tile_id: usize,
    slot: usize,
    acc_slot: usize,
    cycles_remaining: u64,
    preload_cycles: u64,
    out_tile_idx: usize,
    is_last_k: bool,
    tile_m: usize,
    tile_k: usize,
    tile_n: usize,
}

#[derive(Debug, Clone)]
struct StoreJob {
    out_tile_idx: usize,
    acc_slot: usize,
    bytes_remaining: usize,
    startup_left: u64,
    started: bool,
    tile_elems: usize,
}

/// Cycle-accurate decoupled Load / Execute / Store systolic TPU simulator.
pub struct DecoupledTpu {
    cfg: DecoupledTpuConfig,
}

impl DecoupledTpu {
    pub fn new(cfg: DecoupledTpuConfig) -> Result<Self, String> {
        cfg.validate()?;
        Ok(Self { cfg })
    }

    /// Execute tiled INT8 x INT8 -> INT32 GEMM `C[M, N] = A[M, K] * B[K, N]` through
    /// decoupled Load, Execute, and Store controllers with banked SRAM/accumulator
    /// conflict tracking and DMA bus arbitration.
    pub fn run_gemm(
        &self,
        a: &[i8],
        b: &[i8],
        m: usize,
        k: usize,
        n: usize,
    ) -> Result<DecoupledTpuReport, String> {
        if m == 0 || k == 0 || n == 0 {
            return Err("GEMM dimensions m, k, n must all be > 0".into());
        }
        if a.len() != m * k {
            return Err(format!("matrix A len {} != m*k ({})", a.len(), m * k));
        }
        if b.len() != k * n {
            return Err(format!("matrix B len {} != k*n ({})", b.len(), k * n));
        }

        let d = self.cfg.array_dim;
        let mt = m.div_ceil(d);
        let kt = k.div_ceil(d);
        let nt = n.div_ceil(d);
        let slots = if self.cfg.double_buffered {
            2usize
        } else {
            1usize
        };

        // Compute exact INT32 matrix product (tiled identically to the hardware schedule)
        let mut output_c = vec![0i32; m * n];
        for ti in 0..mt {
            for tj in 0..nt {
                let r0 = ti * d;
                let r1 = (r0 + d).min(m);
                let c0 = tj * d;
                let c1 = (c0 + d).min(n);
                for tk in 0..kt {
                    let p0 = tk * d;
                    let p1 = (p0 + d).min(k);
                    for r in r0..r1 {
                        for c in c0..c1 {
                            let mut acc = output_c[r * n + c];
                            for p in p0..p1 {
                                acc = acc.wrapping_add(
                                    i32::from(a[r * k + p]) * i32::from(b[p * n + c]),
                                );
                            }
                            output_c[r * n + c] = acc;
                        }
                    }
                }
            }
        }

        // Build deterministic tile schedules for Load, Execute, and Store queues
        let mut load_q: VecDeque<LoadJob> = VecDeque::new();
        let mut exec_q: VecDeque<ExecJob> = VecDeque::new();
        let mut store_q: VecDeque<StoreJob> = VecDeque::new();

        let mut tile_id = 0usize;
        for ti in 0..mt {
            for tj in 0..nt {
                let out_tile_idx = ti * nt + tj;
                let acc_slot = out_tile_idx % slots;
                let tile_m = ((ti + 1) * d).min(m) - ti * d;
                let tile_n = ((tj + 1) * d).min(n) - tj * d;

                for tk in 0..kt {
                    let tile_k = ((tk + 1) * d).min(k) - tk * d;
                    let slot = tile_id % slots;
                    let bytes_a = tile_m * tile_k;
                    let bytes_b = tile_k * tile_n;

                    load_q.push_back(LoadJob {
                        tile_id,
                        slot,
                        bytes_remaining: bytes_a + bytes_b,
                        startup_left: self.cfg.dma_startup_latency,
                        started: false,
                        tile_rows: tile_m,
                        tile_cols: tile_k + tile_n,
                    });

                    // Cycle count for systolic tile execution under OS vs WS dataflow:
                    // - OS: K streaming cycles + (tile_m + tile_n - 1) wave skew; drain on last K
                    // - WS: tile_k weight-preload cycles + tile_m streaming + (tile_k + tile_n - 1) skew
                    let (exec_cycles, preload_cycles) = match self.cfg.dataflow {
                        TpuDataflow::OutputStationary => {
                            let drain = if tk + 1 == kt { tile_m as u64 } else { 0 };
                            let cyc = (tile_k + tile_m + tile_n).saturating_sub(1) as u64 + drain;
                            (cyc.max(1), 0)
                        }
                        TpuDataflow::WeightStationary => {
                            let preload = tile_k as u64;
                            let compute = (tile_m + tile_k + tile_n).saturating_sub(1) as u64;
                            (preload + compute.max(1), preload)
                        }
                    };

                    exec_q.push_back(ExecJob {
                        tile_id,
                        slot,
                        acc_slot,
                        cycles_remaining: exec_cycles,
                        preload_cycles,
                        out_tile_idx,
                        is_last_k: tk + 1 == kt,
                        tile_m,
                        tile_k,
                        tile_n,
                    });
                    tile_id += 1;
                }

                store_q.push_back(StoreJob {
                    out_tile_idx,
                    acc_slot,
                    bytes_remaining: tile_m * tile_n * 4, // INT32 = 4 bytes/elem
                    startup_left: self.cfg.dma_startup_latency,
                    started: false,
                    tile_elems: tile_m * tile_n,
                });
            }
        }

        // Cycle-by-cycle decoupled controller simulation
        let total_tiles = tile_id;
        let total_out_tiles = mt * nt;
        let mut tile_loaded = vec![false; total_tiles];
        let mut out_tile_ready = vec![false; total_out_tiles];
        let mut scratch_slot_busy = vec![false; slots];
        let mut acc_slot_owner: Vec<Option<usize>> = vec![None; slots];

        let mut active_load: Option<LoadJob> = None;
        let mut active_exec: Option<ExecJob> = None;
        let mut active_store: Option<StoreJob> = None;

        let mut cycle = 0u64;
        let mut load_busy = 0u64;
        let mut exec_busy = 0u64;
        let mut store_busy = 0u64;
        let mut overlap_cycles = 0u64;
        let mut dma_contention = 0u64;
        let mut dma_rr_prefer_store = false;
        let mut weight_preload_total = 0u64;

        let mut sram_reads = 0u64;
        let mut sram_writes = 0u64;
        let mut sram_conflicts = 0u64;
        let mut acc_reads = 0u64;
        let mut acc_writes = 0u64;
        let mut acc_conflicts = 0u64;

        let max_cycles = 2_000_000u64;
        while cycle < max_cycles {
            // Try launching next queued jobs if resources & dependencies permit
            if active_load.is_none() {
                if let Some(job) = load_q.pop_front_if(|front| !scratch_slot_busy[front.slot]) {
                    scratch_slot_busy[job.slot] = true;
                    active_load = Some(job);
                }
            }
            if active_exec.is_none() {
                if let Some(front) = exec_q.front() {
                    let can_use_acc = acc_slot_owner[front.acc_slot].is_none()
                        || acc_slot_owner[front.acc_slot] == Some(front.out_tile_idx);
                    if tile_loaded[front.tile_id] && can_use_acc {
                        let job = exec_q.pop_front().unwrap();
                        acc_slot_owner[job.acc_slot] = Some(job.out_tile_idx);
                        weight_preload_total += job.preload_cycles;
                        active_exec = Some(job);
                    }
                }
            }
            if active_store.is_none() {
                if let Some(job) = store_q.pop_front_if(|front| out_tile_ready[front.out_tile_idx])
                {
                    active_store = Some(job);
                }
            }

            if active_load.is_none()
                && active_exec.is_none()
                && active_store.is_none()
                && load_q.is_empty()
                && exec_q.is_empty()
                && store_q.is_empty()
            {
                break;
            }

            cycle += 1;

            let l_active = active_load.is_some();
            let e_active = active_exec.is_some();
            let s_active = active_store.is_some();
            if l_active {
                load_busy += 1;
            }
            if e_active {
                exec_busy += 1;
            }
            if s_active {
                store_busy += 1;
            }
            if usize::from(l_active) + usize::from(e_active) + usize::from(s_active) >= 2 {
                overlap_cycles += 1;
            }

            // Shared DMA bus arbitration between Load and Store channels
            let load_wants_bus = active_load
                .as_ref()
                .is_some_and(|j| j.startup_left == 0 && j.bytes_remaining > 0);
            let store_wants_bus = active_store
                .as_ref()
                .is_some_and(|j| j.startup_left == 0 && j.bytes_remaining > 0);

            let (load_grant, store_grant) = match (load_wants_bus, store_wants_bus) {
                (true, true) => {
                    dma_contention += 1;
                    let grant_store = dma_rr_prefer_store;
                    dma_rr_prefer_store = !dma_rr_prefer_store;
                    (!grant_store, grant_store)
                }
                (true, false) => (true, false),
                (false, true) => (false, true),
                (false, false) => (false, false),
            };

            // Bank conflict check: Load writing SRAM vs Execute reading SRAM on the same bank
            let load_sram_bank = active_load
                .as_ref()
                .filter(|_| load_grant)
                .map(|j| (j.tile_id * 3 + cycle as usize) & (self.cfg.sram_banks - 1));
            let exec_sram_bank = active_exec
                .as_ref()
                .map(|j| (j.tile_id * 3 + cycle as usize) & (self.cfg.sram_banks - 1));
            let mut exec_stalled_bank = false;
            if let (Some(lb), Some(eb)) = (load_sram_bank, exec_sram_bank) {
                if lb == eb {
                    sram_conflicts += 1;
                    exec_stalled_bank = true;
                }
            }

            // Bank conflict check: Execute writing Accumulator vs Store reading Accumulator
            let exec_acc_bank = active_exec
                .as_ref()
                .map(|j| (j.out_tile_idx + cycle as usize) & (self.cfg.acc_banks - 1));
            let store_acc_bank = active_store
                .as_ref()
                .filter(|_| store_grant)
                .map(|j| (j.out_tile_idx + cycle as usize) & (self.cfg.acc_banks - 1));
            let mut store_stalled_bank = false;
            if let (Some(eb), Some(sb)) = (exec_acc_bank, store_acc_bank) {
                if eb == sb {
                    acc_conflicts += 1;
                    store_stalled_bank = true;
                }
            }

            // Advance Load controller
            let mut load_done = None;
            if let Some(ref mut lj) = active_load {
                lj.started = true;
                if lj.startup_left > 0 {
                    lj.startup_left -= 1;
                } else if load_grant {
                    let xfer = lj.bytes_remaining.min(self.cfg.dma_bytes_per_cycle);
                    lj.bytes_remaining -= xfer;
                    sram_writes += 1;
                    if lj.bytes_remaining == 0 {
                        let _ = (lj.tile_rows, lj.tile_cols);
                        load_done = Some(lj.tile_id);
                    }
                }
            }
            if let Some(tid) = load_done {
                tile_loaded[tid] = true;
                active_load = None;
            }

            // Advance Execute controller
            let mut exec_done = None;
            if let Some(ref mut ej) = active_exec {
                if !exec_stalled_bank {
                    sram_reads += 1;
                    acc_writes += 1;
                    ej.cycles_remaining = ej.cycles_remaining.saturating_sub(1);
                    if ej.cycles_remaining == 0 {
                        let _ = (ej.tile_m, ej.tile_k, ej.tile_n);
                        exec_done = Some((ej.slot, ej.out_tile_idx, ej.is_last_k));
                    }
                }
            }
            if let Some((slot, out_idx, is_last_k)) = exec_done {
                scratch_slot_busy[slot] = false;
                if is_last_k {
                    out_tile_ready[out_idx] = true;
                }
                active_exec = None;
            }

            // Advance Store controller
            let mut store_done = None;
            if let Some(ref mut sj) = active_store {
                sj.started = true;
                if sj.startup_left > 0 {
                    sj.startup_left -= 1;
                } else if store_grant && !store_stalled_bank {
                    let xfer = sj.bytes_remaining.min(self.cfg.dma_bytes_per_cycle);
                    sj.bytes_remaining -= xfer;
                    acc_reads += 1;
                    if sj.bytes_remaining == 0 {
                        let _ = sj.tile_elems;
                        store_done = Some(sj.acc_slot);
                    }
                }
            }
            if let Some(acc_slot) = store_done {
                acc_slot_owner[acc_slot] = None;
                active_store = None;
            }
        }

        let macs = (m as u64) * (k as u64) * (n as u64);
        let peak_macs = (cycle.max(1) as f64) * ((d * d) as f64);
        let utilization = ((macs as f64) / peak_macs).clamp(0.0, 1.0);

        Ok(DecoupledTpuReport {
            dataflow: self.cfg.dataflow,
            array_dim: d,
            m,
            k,
            n,
            total_cycles: cycle,
            load_busy_cycles: load_busy,
            execute_busy_cycles: exec_busy,
            store_busy_cycles: store_busy,
            overlap_cycles,
            dma_contention_cycles: dma_contention,
            sram_stats: BankedMemoryStats {
                banks: self.cfg.sram_banks,
                reads: sram_reads,
                writes: sram_writes,
                bank_conflicts: sram_conflicts,
            },
            acc_stats: BankedMemoryStats {
                banks: self.cfg.acc_banks,
                reads: acc_reads,
                writes: acc_writes,
                bank_conflicts: acc_conflicts,
            },
            weight_preload_cycles: weight_preload_total,
            macs_executed: macs,
            array_utilization: utilization,
            double_buffered: self.cfg.double_buffered,
            output_c,
        })
    }
}
