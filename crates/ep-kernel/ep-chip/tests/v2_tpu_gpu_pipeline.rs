//! TODO V2-3.2 — Decoupled Systolic TPU & Cycle-Accurate SIMT GPU Pipeline Tests.

use ep_chip::{
    run_accel_pipeline_preset, AccelPresetResult, DecoupledTpu, DecoupledTpuConfig, SimtAluOp,
    SimtInst, SimtPipeline, SimtPipelineConfig, SimtSchedulerPolicy, TpuDataflow,
};

fn ref_gemm_i8(a: &[i8], b: &[i8], m: usize, k: usize, n: usize) -> Vec<i32> {
    let mut c = vec![0i32; m * n];
    for r in 0..m {
        for col in 0..n {
            let mut acc = 0i32;
            for p in 0..k {
                acc += i32::from(a[r * k + p]) * i32::from(b[p * n + col]);
            }
            c[r * n + col] = acc;
        }
    }
    c
}

#[test]
fn v2_3_2_decoupled_tpu_os_and_ws_match_exact_gemm_and_show_double_buffer_overlap() {
    let (m, k, n) = (12, 12, 12);
    let a: Vec<i8> = (0..(m * k)).map(|i| ((i * 3 % 11) as i8) - 5).collect();
    let b: Vec<i8> = (0..(k * n)).map(|i| ((i * 5 % 9) as i8) - 4).collect();
    let expected = ref_gemm_i8(&a, &b, m, k, n);

    let tpu_os_db = DecoupledTpu::new(DecoupledTpuConfig {
        array_dim: 4,
        dataflow: TpuDataflow::OutputStationary,
        double_buffered: true,
        dma_bytes_per_cycle: 8,
        ..DecoupledTpuConfig::default()
    })
    .unwrap();
    let rep_os_db = tpu_os_db.run_gemm(&a, &b, m, k, n).unwrap();
    assert_eq!(rep_os_db.output_c, expected);
    assert!(
        rep_os_db.overlap_cycles > 0,
        "expected Load/Execute/Store overlap"
    );
    assert!(
        rep_os_db.dma_contention_cycles > 0,
        "expected DMA bus contention between Load and Store channels"
    );

    let tpu_os_sb = DecoupledTpu::new(DecoupledTpuConfig {
        array_dim: 4,
        dataflow: TpuDataflow::OutputStationary,
        double_buffered: false,
        dma_bytes_per_cycle: 8,
        ..DecoupledTpuConfig::default()
    })
    .unwrap();
    let rep_os_sb = tpu_os_sb.run_gemm(&a, &b, m, k, n).unwrap();
    assert_eq!(rep_os_sb.output_c, expected);
    assert!(
        rep_os_db.total_cycles < rep_os_sb.total_cycles,
        "double-buffered decoupled TPU ({}) must outperform single-buffered ({})",
        rep_os_db.total_cycles,
        rep_os_sb.total_cycles
    );

    let tpu_ws = DecoupledTpu::new(DecoupledTpuConfig {
        array_dim: 4,
        dataflow: TpuDataflow::WeightStationary,
        double_buffered: true,
        ..DecoupledTpuConfig::default()
    })
    .unwrap();
    let rep_ws = tpu_ws.run_gemm(&a, &b, m, k, n).unwrap();
    assert_eq!(rep_ws.output_c, expected);
    assert!(rep_ws.weight_preload_cycles > 0);
    assert_eq!(rep_ws.macs_executed, (m * k * n) as u64);
}

#[test]
fn v2_3_2_simt_gpu_ipdom_divergence_mshr_cache_atomics_barrier_and_tensor_core() {
    // 1. Built-in divergent + LSU + MSHR + atomic + barrier kernel
    let res = run_accel_pipeline_preset("gpu_div_lsu_atomic").unwrap();
    let AccelPresetResult::Gpu {
        warp_divergences,
        reconvergences,
        shared_bank_conflicts,
        l1_misses,
        mshr_merges,
        atomic_ops,
        warps_completed,
        reduction_sum,
        ..
    } = res
    else {
        panic!("expected GPU preset result");
    };
    assert_eq!(warps_completed, 2);
    assert_eq!(warp_divergences, 2);
    assert_eq!(reconvergences, 2);
    assert!(
        shared_bank_conflicts >= 2,
        "stride-2 store on 8 banks must conflict"
    );
    assert!(l1_misses >= 1, "cold L1 must record misses");
    assert!(
        mshr_merges >= 1,
        "second warp hitting in-flight line must merge into MSHR"
    );
    assert_eq!(atomic_ops, 16);

    // Exact expected reduction sum across 2 warps x 8 lanes:
    // lane l in 0..8 loads gmem[4*l] = 4*l + 1; lanes 0..4 add 20, lanes 4..8 add 10.
    let per_warp: i32 = (0..8)
        .map(|l| (4 * l + 1) + if l < 4 { 20 } else { 10 })
        .sum();
    assert_eq!(reduction_sum, per_warp * 2);

    // 2. Tensor-core MMA + CTA barrier preset
    let tres = run_accel_pipeline_preset("gpu_tensor_barrier").unwrap();
    let AccelPresetResult::Gpu {
        tensor_mma_ops,
        tensor_macs,
        reduction_sum: d_sum,
        ..
    } = tres
    else {
        panic!("expected GPU tensor result");
    };
    assert_eq!(tensor_mma_ops, 2);
    assert_eq!(tensor_macs, 128);
    // D = I*B + C where sum(B)=136, sum(C)=16 -> sum(D)=152
    assert_eq!(d_sum, 152);

    // 3. AtomicMax + MSHR-full stall verification with 1-entry MSHR across 2 warps on distinct lines
    let gpu = SimtPipeline::new(SimtPipelineConfig {
        num_warps: 2,
        warp_size: 4,
        l1_line_words: 4,
        l1_lines: 8,
        l1_miss_latency: 8,
        mshr_entries: 1,
        policy: SimtSchedulerPolicy::RoundRobin,
        ..SimtPipelineConfig::default()
    })
    .unwrap();
    let mut gmem = vec![0i32; 64];
    gmem[0] = 11;
    gmem[1] = 22;
    gmem[2] = 33;
    gmem[3] = 44;
    gmem[16] = 55;
    gmem[17] = 99;
    gmem[18] = 66;
    gmem[19] = 77;
    let prog = vec![
        SimtInst::LaneId { rd: 0 },
        SimtInst::WarpId { rd: 1 },
        SimtInst::MovImm { rd: 2, imm: 16 },
        SimtInst::Alu {
            alu_op: SimtAluOp::Mul,
            rd: 3,
            rs1: 1,
            rs2: 2,
        },
        SimtInst::Alu {
            alu_op: SimtAluOp::Add,
            rd: 3,
            rs1: 3,
            rs2: 0,
        },
        SimtInst::GlobalLoad { rd: 4, addr_reg: 3 },
        SimtInst::MovImm { rd: 5, imm: 50 },
        SimtInst::AtomicMax {
            rd: 6,
            addr_reg: 5,
            val_reg: 4,
        },
        SimtInst::Exit,
    ];
    let rep = gpu.run_program(&prog, &gmem, 1000).unwrap();
    assert_eq!(rep.warps_completed, 2);
    assert!(
        rep.mshr_full_stalls > 0,
        "1-entry MSHR across 2 distinct lines must stall"
    );
    assert_eq!(rep.final_global_mem[50], 99);
}
