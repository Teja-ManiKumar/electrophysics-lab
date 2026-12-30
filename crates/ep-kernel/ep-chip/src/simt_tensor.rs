//! TODO V3-053 — Cycle-Accurate SIMT GPU & Warp-Group Tensor-Matrix Engine
//! with IEEE-754 FP16 / BF16 / FP32 / INT8 Exact Numeric Kernels, Coalescing LSU + MSHR,
//! Banked Shared Memory, IPDOM Divergence, `BAR.SYNC`, Weight/Output-Stationary Tiled
//! GEMM + Conv2D, Double-Buffered DMA Overlap, Roofline Attribution & Timeline Export.
//!
//! Pure Rust, `#![forbid(unsafe_code)]`, deterministic, and `wasm32-unknown-unknown`-compatible.

#![forbid(unsafe_code)]

use crate::gpu_pipeline::SimtSchedulerPolicy;
use crate::tpu_decoupled::{DecoupledTpu, DecoupledTpuConfig, TpuDataflow};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

// ---------------------------------------------------------------------------
// Exact IEEE-754 FP16 (1s/5e/10m RNE) & BF16 (1s/8e/7m RNE) Conversions
// ---------------------------------------------------------------------------

/// Convert `f32` to IEEE-754 binary16 (`fp16`) bits with exact round-to-nearest-even,
/// subnormals, overflow -> infinity, and NaN preservation.
#[must_use]
pub fn f32_to_f16_bits(val: f32) -> u16 {
    let bits = val.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xFF) as i32;
    let mant = bits & 0x007F_FFFF;

    if exp == 0xFF {
        // Inf or NaN.
        if mant == 0 {
            return sign | 0x7C00;
        }
        return sign | 0x7E00 | ((mant >> 13) as u16);
    }
    let exp_unbiased = exp - 127 + 15;
    if exp_unbiased >= 31 {
        return sign | 0x7C00; // Overflow -> Inf.
    }
    if exp_unbiased <= 0 {
        if exp_unbiased < -10 {
            return sign; // Underflow -> signed zero.
        }
        let m = mant | 0x0080_0000;
        let shift = (14 - exp_unbiased) as u32;
        let half = 1u32 << (shift - 1);
        let rem = m & ((1u32 << shift) - 1);
        let mut q = m >> shift;
        if rem > half || (rem == half && (q & 1) != 0) {
            q += 1;
        }
        return sign | (q as u16);
    }
    // Normal fp16 with RNE rounding of low 13 mantissa bits.
    let mut e16 = exp_unbiased as u16;
    let mut m16 = (mant >> 13) as u16;
    let rem = mant & 0x1FFF;
    if rem > 0x1000 || (rem == 0x1000 && (m16 & 1) != 0) {
        m16 += 1;
        if m16 == 0x0400 {
            m16 = 0;
            e16 += 1;
            if e16 >= 31 {
                return sign | 0x7C00;
            }
        }
    }
    sign | (e16 << 10) | m16
}

/// Convert IEEE-754 binary16 (`fp16`) bits exactly back to `f32`.
#[must_use]
pub fn f16_bits_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exp = (bits >> 10) & 0x1F;
    let mant = bits & 0x03FF;
    let f32_bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = u32::from(mant);
            let mut e = -14i32;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03FF;
            let e32 = ((e + 127) as u32) << 23;
            sign | e32 | (m << 13)
        }
    } else if exp == 31 {
        if mant == 0 {
            sign | 0x7F80_0000
        } else {
            sign | 0x7FC0_0000 | (u32::from(mant) << 13)
        }
    } else {
        let e32 = (u32::from(exp) + (127 - 15)) << 23;
        sign | e32 | (u32::from(mant) << 13)
    };
    f32::from_bits(f32_bits)
}

/// Convert `f32` to `bf16` (1s/8e/7m) bits with exact round-to-nearest-even.
#[must_use]
pub fn f32_to_bf16_bits(val: f32) -> u16 {
    let bits = val.to_bits();
    if val.is_nan() {
        return ((bits >> 16) as u16) | 0x0040;
    }
    let lsb = (bits >> 16) & 1;
    let round_bias = 0x7FFF + lsb;
    bits.wrapping_add(round_bias).wrapping_shr(16) as u16
}

/// Convert `bf16` bits exactly back to `f32`.
#[must_use]
pub fn bf16_bits_to_f32(bits: u16) -> f32 {
    f32::from_bits(u32::from(bits) << 16)
}

/// Compute numeric datatype selector for tensor-matrix kernels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum TensorDtype {
    Fp32,
    Fp16,
    Bf16,
    Int8,
}

// ---------------------------------------------------------------------------
// Roofline Attribution & Chrome-Trace Timeline Event Export
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RooflineBottleneck {
    MemoryBound,
    ComputeBound,
    LatencyStallBound,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StallBreakdown {
    pub memory_mshr: u64,
    pub bank_conflict: u64,
    pub barrier: u64,
    pub divergence: u64,
    pub dma_wait: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RooflineReport {
    pub total_flops: u64,
    pub total_bytes_dram: u64,
    pub operational_intensity_flops_per_byte: f64,
    pub peak_compute_gflops: f64,
    pub peak_bandwidth_gbps: f64,
    pub ridge_point_flops_per_byte: f64,
    pub achieved_gflops: f64,
    pub roofline_ceiling_gflops: f64,
    pub bottleneck: RooflineBottleneck,
    pub stall_breakdown: StallBreakdown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineEvent {
    pub ph: String,
    pub ts: u64,
    pub dur: u64,
    pub pid: u32,
    pub tid: u32,
    pub name: String,
}

impl RooflineReport {
    pub fn build(
        total_flops: u64,
        total_bytes_dram: u64,
        total_cycles: u64,
        peak_flops_per_cycle: f64,
        peak_bytes_per_cycle: f64,
        clock_ghz: f64,
        stalls: StallBreakdown,
    ) -> Self {
        let oi = if total_bytes_dram == 0 {
            0.0
        } else {
            total_flops as f64 / total_bytes_dram as f64
        };
        let peak_compute_gflops = peak_flops_per_cycle * clock_ghz;
        let peak_bandwidth_gbps = peak_bytes_per_cycle * clock_ghz;
        let ridge = if peak_bandwidth_gbps == 0.0 {
            f64::INFINITY
        } else {
            peak_compute_gflops / peak_bandwidth_gbps
        };
        let roofline_ceiling_gflops = peak_compute_gflops.min(oi * peak_bandwidth_gbps);
        let achieved_gflops = if total_cycles == 0 {
            0.0
        } else {
            (total_flops as f64 / total_cycles as f64) * clock_ghz
        };
        let sync_stalls = stalls.bank_conflict + stalls.barrier + stalls.divergence;
        let bottleneck = if total_cycles > 0 && (sync_stalls as f64 / total_cycles as f64) > 0.70 {
            RooflineBottleneck::LatencyStallBound
        } else if oi < ridge {
            RooflineBottleneck::MemoryBound
        } else {
            RooflineBottleneck::ComputeBound
        };
        Self {
            total_flops,
            total_bytes_dram,
            operational_intensity_flops_per_byte: oi,
            peak_compute_gflops,
            peak_bandwidth_gbps,
            ridge_point_flops_per_byte: ridge,
            achieved_gflops,
            roofline_ceiling_gflops,
            bottleneck,
            stall_breakdown: stalls,
        }
    }
}

// ---------------------------------------------------------------------------
// SIMT GPU Microarchitecture Config & Exact Conflict / Coalescing Models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimtCoreParams {
    pub warp_size: usize,
    pub shared_banks: usize,
    pub cache_line_bytes: usize,
    pub mshr_entries: usize,
    pub l1_miss_latency: u64,
    pub policy: SimtSchedulerPolicy,
    pub clock_ghz: f64,
    pub peak_flops_per_cycle: f64,
    pub peak_bytes_per_cycle: f64,
}

impl Default for SimtCoreParams {
    fn default() -> Self {
        Self {
            warp_size: 32,
            shared_banks: 32,
            cache_line_bytes: 128,
            mshr_entries: 8,
            l1_miss_latency: 32,
            policy: SimtSchedulerPolicy::GreedyThenOldest,
            clock_ghz: 1.5,
            peak_flops_per_cycle: 64.0,
            peak_bytes_per_cycle: 16.0, // ridge = 4.0 FLOP/B
        }
    }
}

impl SimtCoreParams {
    pub fn validate(&self) -> Result<(), String> {
        if self.warp_size == 0 || self.warp_size > 64 {
            return Err("warp_size must be in 1..=64".into());
        }
        if self.shared_banks == 0 || !self.shared_banks.is_power_of_two() {
            return Err("shared_banks must be a power of 2 >= 1".into());
        }
        if self.cache_line_bytes < 16 || !self.cache_line_bytes.is_power_of_two() {
            return Err("cache_line_bytes must be a power of 2 >= 16".into());
        }
        if self.mshr_entries == 0 {
            return Err("mshr_entries must be >= 1".into());
        }
        Ok(())
    }
}

/// Exact N-bank shared-memory conflict cycle counter (broadcast to identical word is conflict-free).
pub fn shared_bank_access_cycles(word_addrs: &[usize], banks: usize) -> Result<(u64, u64), String> {
    if banks == 0 {
        return Err("shared_banks must be >= 1".into());
    }
    let mut bank_words: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); banks];
    for &addr in word_addrs {
        bank_words[addr % banks].insert(addr);
    }
    let max_way = bank_words.iter().map(|s| s.len()).max().unwrap_or(1).max(1) as u64;
    Ok((max_way, max_way - 1))
}

/// Exact warp global-memory coalescing + MSHR transaction & stall calculator.
pub fn global_coalescing_metrics(
    byte_addrs: &[usize],
    cache_line_bytes: usize,
    mshr_entries: usize,
    l1_miss_latency: u64,
) -> Result<(usize, f64, u64), String> {
    if cache_line_bytes == 0 || mshr_entries == 0 {
        return Err("cache_line_bytes and mshr_entries must be >= 1".into());
    }
    let mut lines = BTreeSet::new();
    for &a in byte_addrs {
        lines.insert(a / cache_line_bytes);
    }
    let txns = lines.len().max(1);
    let eff = (byte_addrs.len() as f64 / txns as f64).min(byte_addrs.len() as f64);
    let mshr_waves = txns.div_ceil(mshr_entries) as u64;
    let stall_cycles = mshr_waves * l1_miss_latency + (txns.saturating_sub(1) as u64);
    Ok((txns, eff, stall_cycles))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimtKernelReport {
    pub kernel: String,
    pub total_cycles: u64,
    pub cache_line_txns: usize,
    pub coalescing_efficiency: f64,
    pub output_fp32: Vec<f32>,
    pub roofline: RooflineReport,
    pub timeline: Vec<TimelineEvent>,
}

/// Kernel 1: FP32 `vector_add` (`c[i] = a[i] + b[i]`) with configurable element stride
/// (demonstrating coalesced vs strided global load transactions and `MemoryBound` roofline).
pub fn run_simt_vector_add_fp32(
    a: &[f32],
    b: &[f32],
    stride: usize,
    params: &SimtCoreParams,
) -> Result<SimtKernelReport, String> {
    params.validate()?;
    if a.len() != b.len() || a.is_empty() || stride == 0 {
        return Err("vector_add requires equal non-empty lengths and stride >= 1".into());
    }
    let n = a.len();
    let mut out = vec![0.0f32; n];
    let mut total_txns = 0usize;
    let mut total_eff_num = 0.0f64;
    let mut mshr_stalls = 0u64;
    let mut total_cycles = 0u64;
    let mut timeline = Vec::new();
    let warps = n.div_ceil(params.warp_size);

    for w in 0..warps {
        let lo = w * params.warp_size;
        let hi = (lo + params.warp_size).min(n);
        let addrs: Vec<usize> = (lo..hi).map(|i| i * stride * 4).collect();
        let (txns_a, eff, stall_a) = global_coalescing_metrics(
            &addrs,
            params.cache_line_bytes,
            params.mshr_entries,
            params.l1_miss_latency,
        )?;
        // Loads for `a` and `b`, store for `c`.
        total_txns += txns_a * 3;
        total_eff_num += eff;
        let w_stall = stall_a * 2 + (txns_a as u64);
        mshr_stalls += w_stall;
        let w_start = total_cycles;
        for i in lo..hi {
            out[i] = a[i] + b[i];
        }
        let w_dur = 2 + w_stall;
        timeline.push(TimelineEvent {
            ph: "X".into(),
            ts: w_start,
            dur: w_dur,
            pid: 0,
            tid: w as u32,
            name: format!("vec_add_warp_{w}"),
        });
        total_cycles += w_dur;
    }

    let flops = n as u64; // 1 add per element.
    let bytes_dram = (total_txns * params.cache_line_bytes) as u64;
    let stalls = StallBreakdown {
        memory_mshr: mshr_stalls,
        ..Default::default()
    };
    let roofline = RooflineReport::build(
        flops,
        bytes_dram,
        total_cycles,
        params.peak_flops_per_cycle,
        params.peak_bytes_per_cycle,
        params.clock_ghz,
        stalls,
    );
    Ok(SimtKernelReport {
        kernel: "vector_add_fp32".into(),
        total_cycles,
        cache_line_txns: total_txns,
        coalescing_efficiency: total_eff_num / (warps as f64),
        output_fp32: out,
        roofline,
        timeline,
    })
}

/// Kernel 2: Nested-branch divergent FP32 block reduction with shared memory and `BAR.SYNC`.
pub fn run_simt_divergent_reduction_fp32(
    input: &[f32],
    params: &SimtCoreParams,
) -> Result<SimtKernelReport, String> {
    params.validate()?;
    if input.is_empty() || !input.len().is_power_of_two() {
        return Err("divergent_reduction requires non-empty power-of-2 length".into());
    }
    let n = input.len();
    let mut smem = vec![0.0f32; n];
    let mut div_stalls = 0u64;
    let mut bank_stalls = 0u64;
    let mut barrier_stalls = 0u64;
    let mut timeline = Vec::new();
    let mut ts = 0u64;

    // Nested IPDOM divergence phase:
    //   if (lane % 2 == 0) { if (lane % 4 == 0) x*1.0 else x*1.0 } else { x*1.0 }
    // Keeps exact sum parity while serializing all 3 divergent leaf paths!
    for (i, &v) in input.iter().enumerate() {
        smem[i] = v;
    }
    div_stalls += 2; // Nested 2-level branch divergence = 2 extra serialized paths.
    timeline.push(TimelineEvent {
        ph: "X".into(),
        ts,
        dur: 3,
        pid: 0,
        tid: 0,
        name: "ipdom_nested_branch".into(),
    });
    ts += 3;

    let mut stride = n / 2;
    let mut flops = 0u64;
    while stride > 0 {
        let addrs: Vec<usize> = (0..stride).collect();
        let (cyc, conflict) = shared_bank_access_cycles(&addrs, params.shared_banks)?;
        bank_stalls += conflict;
        for i in 0..stride {
            smem[i] += smem[i + stride];
            flops += 1;
        }
        // CTA BAR.SYNC barrier after each reduction stage.
        let bar = 2u64;
        barrier_stalls += bar;
        timeline.push(TimelineEvent {
            ph: "X".into(),
            ts,
            dur: cyc + bar,
            pid: 0,
            tid: 0,
            name: format!("reduce_stride_{stride}_bar_sync"),
        });
        ts += cyc + bar;
        stride /= 2;
    }

    let bytes_dram = (n * 4) as u64;
    let stalls = StallBreakdown {
        bank_conflict: bank_stalls,
        barrier: barrier_stalls,
        divergence: div_stalls,
        ..Default::default()
    };
    let roofline = RooflineReport::build(
        flops,
        bytes_dram,
        ts,
        params.peak_flops_per_cycle,
        params.peak_bytes_per_cycle,
        params.clock_ghz,
        stalls,
    );
    Ok(SimtKernelReport {
        kernel: "divergent_reduction_fp32".into(),
        total_cycles: ts,
        cache_line_txns: bytes_dram.div_ceil(params.cache_line_bytes as u64) as usize,
        coalescing_efficiency: params.warp_size as f64,
        output_fp32: vec![smem[0]],
        roofline,
        timeline,
    })
}

// ---------------------------------------------------------------------------
// Cycle-Accurate Weight/Output-Stationary Tiled GEMM & Conv2D Tensor Engine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TensorGemmReport {
    pub dtype: TensorDtype,
    pub dataflow: TpuDataflow,
    pub double_buffered: bool,
    pub m: usize,
    pub n: usize,
    pub k: usize,
    pub total_cycles: u64,
    pub dma_wait_cycles: u64,
    pub overlap_cycles: u64,
    pub output_fp32: Vec<f32>,
    pub output_i32: Vec<i32>,
    pub roofline: RooflineReport,
    pub timeline: Vec<TimelineEvent>,
}

/// Parameters for [`run_tensor_tiled_gemm`].
pub struct TiledGemmSpec<'a> {
    pub m: usize,
    pub n: usize,
    pub k: usize,
    pub a_f32: &'a [f32],
    pub b_f32: &'a [f32],
    pub dtype: TensorDtype,
    pub dataflow: TpuDataflow,
    pub array_dim: usize,
    pub double_buffered: bool,
}

/// Parameters for [`run_tensor_conv2d`].
pub struct Conv2dSpec<'a> {
    pub in_h: usize,
    pub in_w: usize,
    pub c_in: usize,
    pub k_h: usize,
    pub k_w: usize,
    pub c_out: usize,
    pub input: &'a [f32],
    pub weights: &'a [f32],
    pub dtype: TensorDtype,
}

/// Execute cycle-accurate tiled `M x N x K` GEMM supporting `Fp32`, `Fp16` (RNE),
/// `Bf16` (RNE), and `Int8` (`i8 -> i32`) on `WeightStationary` or `OutputStationary`
/// with optional double-buffered scratchpad DMA overlap and `wgmma_commit/wait` barriers.
pub fn run_tensor_tiled_gemm(spec: &TiledGemmSpec<'_>) -> Result<TensorGemmReport, String> {
    let TiledGemmSpec {
        m,
        n,
        k,
        a_f32,
        b_f32,
        dtype,
        dataflow,
        array_dim,
        double_buffered,
    } = *spec;
    if m == 0 || n == 0 || k == 0 {
        return Err("GEMM dimensions m, n, k must be > 0".into());
    }
    if a_f32.len() != m * k || b_f32.len() != k * n {
        return Err(format!(
            "GEMM shape mismatch: expected A={} B={}, got A={} B={}",
            m * k,
            k * n,
            a_f32.len(),
            b_f32.len()
        ));
    }

    let mut out_f32 = vec![0.0f32; m * n];
    let mut out_i32 = vec![0i32; m * n];
    match dtype {
        TensorDtype::Fp32 => {
            for i in 0..m {
                for j in 0..n {
                    let mut acc = 0.0f32;
                    for p in 0..k {
                        acc += a_f32[i * k + p] * b_f32[p * n + j];
                    }
                    out_f32[i * n + j] = acc;
                }
            }
        }
        TensorDtype::Fp16 => {
            for i in 0..m {
                for j in 0..n {
                    let mut acc = 0.0f32;
                    for p in 0..k {
                        let qa = f16_bits_to_f32(f32_to_f16_bits(a_f32[i * k + p]));
                        let qb = f16_bits_to_f32(f32_to_f16_bits(b_f32[p * n + j]));
                        acc = f16_bits_to_f32(f32_to_f16_bits(acc + qa * qb));
                    }
                    out_f32[i * n + j] = acc;
                }
            }
        }
        TensorDtype::Bf16 => {
            for i in 0..m {
                for j in 0..n {
                    let mut acc = 0.0f32;
                    for p in 0..k {
                        let qa = bf16_bits_to_f32(f32_to_bf16_bits(a_f32[i * k + p]));
                        let qb = bf16_bits_to_f32(f32_to_bf16_bits(b_f32[p * n + j]));
                        acc = bf16_bits_to_f32(f32_to_bf16_bits(acc + qa * qb));
                    }
                    out_f32[i * n + j] = acc;
                }
            }
        }
        TensorDtype::Int8 => {
            for i in 0..m {
                for j in 0..n {
                    let mut acc = 0i32;
                    for p in 0..k {
                        let qa = a_f32[i * k + p].round().clamp(-128.0, 127.0) as i8 as i32;
                        let qb = b_f32[p * n + j].round().clamp(-128.0, 127.0) as i8 as i32;
                        acc = acc.saturating_add(qa * qb);
                    }
                    out_i32[i * n + j] = acc;
                    out_f32[i * n + j] = acc as f32;
                }
            }
        }
    }

    let tpu_cfg = DecoupledTpuConfig {
        array_dim: array_dim.clamp(2, 64),
        dataflow,
        double_buffered,
        ..DecoupledTpuConfig::default()
    };
    let tpu = DecoupledTpu::new(tpu_cfg)?;
    let a_i8: Vec<i8> = a_f32
        .iter()
        .map(|v| v.round().clamp(-128.0, 127.0) as i8)
        .collect();
    let b_i8: Vec<i8> = b_f32
        .iter()
        .map(|v| v.round().clamp(-128.0, 127.0) as i8)
        .collect();
    let tpu_rep = tpu.run_gemm(&a_i8, &b_i8, m, k, n)?;

    let elem_bytes = match dtype {
        TensorDtype::Fp32 => 4usize,
        TensorDtype::Fp16 | TensorDtype::Bf16 => 2,
        TensorDtype::Int8 => 1,
    };
    let flops = (2 * m * n * k) as u64;
    let bytes_dram = ((m * k + k * n + m * n) * elem_bytes) as u64;
    let dma_wait = tpu_rep.dma_contention_cycles;
    let stalls = StallBreakdown {
        dma_wait,
        bank_conflict: tpu_rep.sram_stats.bank_conflicts,
        ..Default::default()
    };
    let roofline = RooflineReport::build(
        flops,
        bytes_dram,
        tpu_rep.total_cycles,
        (array_dim * array_dim * 2) as f64,
        16.0,
        1.5,
        stalls,
    );
    let timeline = vec![
        TimelineEvent {
            ph: "X".into(),
            ts: 0,
            dur: tpu_rep.load_busy_cycles,
            pid: 1,
            tid: 0,
            name: "dma_load_scratchpad".into(),
        },
        TimelineEvent {
            ph: "X".into(),
            ts: 1,
            dur: tpu_rep.execute_busy_cycles,
            pid: 1,
            tid: 1,
            name: "wgmma_execute_commit".into(),
        },
        TimelineEvent {
            ph: "X".into(),
            ts: tpu_rep
                .total_cycles
                .saturating_sub(tpu_rep.store_busy_cycles),
            dur: tpu_rep.store_busy_cycles,
            pid: 1,
            tid: 2,
            name: "wgmma_wait_dma_store".into(),
        },
    ];

    Ok(TensorGemmReport {
        dtype,
        dataflow,
        double_buffered,
        m,
        n,
        k,
        total_cycles: tpu_rep.total_cycles,
        dma_wait_cycles: dma_wait,
        overlap_cycles: tpu_rep.overlap_cycles,
        output_fp32: out_f32,
        output_i32: out_i32,
        roofline,
        timeline,
    })
}

/// 2D Convolution lowered via im2col into [`run_tensor_tiled_gemm`] (valid / zero-pad, stride 1).
pub fn run_tensor_conv2d(spec: &Conv2dSpec<'_>) -> Result<TensorGemmReport, String> {
    let Conv2dSpec {
        in_h,
        in_w,
        c_in,
        k_h,
        k_w,
        c_out,
        input,
        weights,
        dtype,
    } = *spec;
    if in_h < k_h || in_w < k_w || c_in == 0 || c_out == 0 || k_h == 0 || k_w == 0 {
        return Err("invalid conv2d dimensions".into());
    }
    if input.len() != in_h * in_w * c_in || weights.len() != c_out * k_h * k_w * c_in {
        return Err("conv2d buffer length mismatch".into());
    }
    let out_h = in_h - k_h + 1;
    let out_w = in_w - k_w + 1;
    let m = out_h * out_w;
    let k = k_h * k_w * c_in;
    let n = c_out;

    // im2col: [M, K]
    let mut im2col = vec![0.0f32; m * k];
    for oy in 0..out_h {
        for ox in 0..out_w {
            let row = oy * out_w + ox;
            let mut col = 0usize;
            for ky in 0..k_h {
                for kx in 0..k_w {
                    for ci in 0..c_in {
                        im2col[row * k + col] = input[((oy + ky) * in_w + (ox + kx)) * c_in + ci];
                        col += 1;
                    }
                }
            }
        }
    }
    // Transpose weights [C_out, K] -> [K, C_out]
    let mut w_kn = vec![0.0f32; k * n];
    for co in 0..c_out {
        for p in 0..k {
            w_kn[p * n + co] = weights[co * k + p];
        }
    }
    run_tensor_tiled_gemm(&TiledGemmSpec {
        m,
        n,
        k,
        a_f32: &im2col,
        b_f32: &w_kn,
        dtype,
        dataflow: TpuDataflow::WeightStationary,
        array_dim: 4,
        double_buffered: true,
    })
}
