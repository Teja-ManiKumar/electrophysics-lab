//! TODO V3-053 — Cycle-Accurate SIMT GPU & Warp-Group Tensor-Matrix Oracles:
//! 4-kernel bit-exact parity, bank-conflict & coalescing monotonicity,
//! double-buffered DMA overlap, Roofline classification, and Timeline export.

use ep_chip::{
    bf16_bits_to_f32, f16_bits_to_f32, f32_to_bf16_bits, f32_to_f16_bits,
    global_coalescing_metrics, run_simt_divergent_reduction_fp32, run_simt_vector_add_fp32,
    run_tensor_conv2d, run_tensor_tiled_gemm, shared_bank_access_cycles, Conv2dSpec,
    RooflineBottleneck, SimtCoreParams, TensorDtype, TiledGemmSpec, TpuDataflow,
};

#[test]
fn v3_053_oracle1_four_kernels_bit_exact_reference_parity() {
    let params = SimtCoreParams::default();

    // 1. vector_add (FP32, 0 ULP).
    let a: Vec<f32> = (0..64).map(|i| (i as f32) * 0.375 - 4.0).collect();
    let b: Vec<f32> = (0..64).map(|i| (i as f32) * -0.125 + 9.5).collect();
    let va = run_simt_vector_add_fp32(&a, &b, 1, &params).unwrap();
    for i in 0..64 {
        assert_eq!(va.output_fp32[i].to_bits(), (a[i] + b[i]).to_bits());
    }

    // 2. divergent_reduction (FP32, nested IPDOM + BAR.SYNC).
    let red_in: Vec<f32> = (1..=32).map(|i| i as f32).collect();
    let red = run_simt_divergent_reduction_fp32(&red_in, &params).unwrap();
    assert_eq!(red.output_fp32[0].to_bits(), 528.0f32.to_bits());
    assert!(red.roofline.stall_breakdown.divergence >= 2);
    assert!(red.roofline.stall_breakdown.barrier > 0);

    // 3. tiled_gemm across FP32, FP16, BF16, INT8 on both WS & OS dataflows.
    let (m, n, k) = (8, 8, 8);
    let ma: Vec<f32> = (0..m * k).map(|i| ((i % 7) as f32) - 3.0).collect();
    let mb: Vec<f32> = (0..k * n).map(|i| ((i % 5) as f32) * 0.5).collect();
    for df in [TpuDataflow::WeightStationary, TpuDataflow::OutputStationary] {
        for dt in [
            TensorDtype::Fp32,
            TensorDtype::Fp16,
            TensorDtype::Bf16,
            TensorDtype::Int8,
        ] {
            let g = run_tensor_tiled_gemm(&TiledGemmSpec {
                m,
                n,
                k,
                a_f32: &ma,
                b_f32: &mb,
                dtype: dt,
                dataflow: df,
                array_dim: 4,
                double_buffered: true,
            })
            .unwrap();
            for i in 0..m {
                for j in 0..n {
                    match dt {
                        TensorDtype::Fp32 => {
                            let mut ref_acc = 0.0f32;
                            for p in 0..k {
                                ref_acc += ma[i * k + p] * mb[p * n + j];
                            }
                            assert_eq!(g.output_fp32[i * n + j].to_bits(), ref_acc.to_bits());
                        }
                        TensorDtype::Fp16 => {
                            let mut ref_acc = 0.0f32;
                            for p in 0..k {
                                let x = f16_bits_to_f32(f32_to_f16_bits(ma[i * k + p]));
                                let y = f16_bits_to_f32(f32_to_f16_bits(mb[p * n + j]));
                                ref_acc = f16_bits_to_f32(f32_to_f16_bits(ref_acc + x * y));
                            }
                            assert_eq!(g.output_fp32[i * n + j].to_bits(), ref_acc.to_bits());
                        }
                        TensorDtype::Bf16 => {
                            let mut ref_acc = 0.0f32;
                            for p in 0..k {
                                let x = bf16_bits_to_f32(f32_to_bf16_bits(ma[i * k + p]));
                                let y = bf16_bits_to_f32(f32_to_bf16_bits(mb[p * n + j]));
                                ref_acc = bf16_bits_to_f32(f32_to_bf16_bits(ref_acc + x * y));
                            }
                            assert_eq!(g.output_fp32[i * n + j].to_bits(), ref_acc.to_bits());
                        }
                        TensorDtype::Int8 => {
                            let mut ref_acc = 0i32;
                            for p in 0..k {
                                let x = ma[i * k + p].round().clamp(-128.0, 127.0) as i8 as i32;
                                let y = mb[p * n + j].round().clamp(-128.0, 127.0) as i8 as i32;
                                ref_acc += x * y;
                            }
                            assert_eq!(g.output_i32[i * n + j], ref_acc);
                        }
                    }
                }
            }
        }
    }

    // 4. conv2d (4x4x2 input, 3x3x2 kernel, 2 output channels -> 2x2x2 output).
    let inp: Vec<f32> = (0..32).map(|i| (i as f32) * 0.25).collect();
    let wt: Vec<f32> = (0..36).map(|i| ((i % 4) as f32) - 1.5).collect();
    let cv = run_tensor_conv2d(&Conv2dSpec {
        in_h: 4,
        in_w: 4,
        c_in: 2,
        k_h: 3,
        k_w: 3,
        c_out: 2,
        input: &inp,
        weights: &wt,
        dtype: TensorDtype::Fp32,
    })
    .unwrap();
    for oy in 0..2 {
        for ox in 0..2 {
            for co in 0..2 {
                let mut ref_acc = 0.0f32;
                for ky in 0..3 {
                    for kx in 0..3 {
                        for ci in 0..2 {
                            ref_acc += inp[((oy + ky) * 4 + (ox + kx)) * 2 + ci]
                                * wt[co * 18 + (ky * 3 + kx) * 2 + ci];
                        }
                    }
                }
                assert_eq!(
                    cv.output_fp32[(oy * 2 + ox) * 2 + co].to_bits(),
                    ref_acc.to_bits()
                );
            }
        }
    }
    println!(
        "V3-053 Oracle1: vec_add+div_red+tiled_gemm(FP32/FP16/BF16/INT8,WS/OS)+conv2d=BIT_EXACT"
    );
}

#[test]
fn v3_053_oracle2_bank_conflict_coalescing_and_double_buffer_monotonicity() {
    // Shared-memory bank conflicts: stride 1 < stride 4 < stride 32.
    let s1: Vec<usize> = (0..32).collect();
    let s4: Vec<usize> = (0..32).map(|i| i * 4).collect();
    let s32: Vec<usize> = (0..32).map(|i| i * 32).collect();
    let (c1, _) = shared_bank_access_cycles(&s1, 32).unwrap();
    let (c4, _) = shared_bank_access_cycles(&s4, 32).unwrap();
    let (c32, _) = shared_bank_access_cycles(&s32, 32).unwrap();
    assert!(c1 < c4 && c4 < c32, "expected {c1} < {c4} < {c32}");

    // Broadcast to identical address is 1-cycle conflict-free!
    let bcast = vec![7usize; 32];
    assert_eq!(shared_bank_access_cycles(&bcast, 32).unwrap().0, 1);

    // Coalesced vs strided global load transactions & cycles.
    let coalesced: Vec<usize> = (0..32).map(|i| i * 4).collect();
    let strided: Vec<usize> = (0..32).map(|i| i * 128).collect();
    let (tx_coal, _, st_coal) = global_coalescing_metrics(&coalesced, 128, 8, 32).unwrap();
    let (tx_str, _, st_str) = global_coalescing_metrics(&strided, 128, 8, 32).unwrap();
    assert!(tx_coal < tx_str && st_coal < st_str);

    // Double-buffered DMA overlap strictly reduces GEMM cycles vs single-buffered.
    let n = 16;
    let a: Vec<f32> = vec![1.0; n * n];
    let b: Vec<f32> = vec![1.0; n * n];
    let single = run_tensor_tiled_gemm(&TiledGemmSpec {
        m: n,
        n,
        k: n,
        a_f32: &a,
        b_f32: &b,
        dtype: TensorDtype::Int8,
        dataflow: TpuDataflow::OutputStationary,
        array_dim: 4,
        double_buffered: false,
    })
    .unwrap();
    let dbl = run_tensor_tiled_gemm(&TiledGemmSpec {
        m: n,
        n,
        k: n,
        a_f32: &a,
        b_f32: &b,
        dtype: TensorDtype::Int8,
        dataflow: TpuDataflow::OutputStationary,
        array_dim: 4,
        double_buffered: true,
    })
    .unwrap();
    assert!(
        dbl.total_cycles < single.total_cycles,
        "double-buf {} must beat single-buf {}",
        dbl.total_cycles,
        single.total_cycles
    );
    println!(
        "V3-053 Oracle2: bank_cyc=[{c1},{c4},{c32}] coal_tx={tx_coal}<{tx_str} dma_cyc={}<{} (speedup={:.2}x)",
        dbl.total_cycles,
        single.total_cycles,
        single.total_cycles as f64 / dbl.total_cycles as f64
    );
}

#[test]
fn v3_053_oracle3_roofline_classification_timeline_and_fail_closed() {
    let params = SimtCoreParams::default();
    let a: Vec<f32> = vec![1.0; 128];
    let b: Vec<f32> = vec![2.0; 128];
    let va = run_simt_vector_add_fp32(&a, &b, 1, &params).unwrap();
    assert_eq!(va.roofline.bottleneck, RooflineBottleneck::MemoryBound);
    assert!(
        va.roofline.operational_intensity_flops_per_byte < va.roofline.ridge_point_flops_per_byte
    );

    // Monotonic timeline timestamps.
    for win in va.timeline.windows(2) {
        assert!(win[0].ts <= win[1].ts);
    }

    // Large tiled GEMM has high OI > ridge point (ComputeBound).
    let n = 64;
    let ga = vec![0.5f32; n * n];
    let gb = vec![0.5f32; n * n];
    let gemm = run_tensor_tiled_gemm(&TiledGemmSpec {
        m: n,
        n,
        k: n,
        a_f32: &ga,
        b_f32: &gb,
        dtype: TensorDtype::Int8,
        dataflow: TpuDataflow::OutputStationary,
        array_dim: 8,
        double_buffered: true,
    })
    .unwrap();
    assert_eq!(gemm.roofline.bottleneck, RooflineBottleneck::ComputeBound);
    assert!(
        gemm.roofline.operational_intensity_flops_per_byte
            > gemm.roofline.ridge_point_flops_per_byte
    );

    // Fail-closed negative controls.
    let bad = SimtCoreParams {
        warp_size: 0,
        ..Default::default()
    };
    assert!(run_simt_vector_add_fp32(&a, &b, 1, &bad).is_err());
    assert!(shared_bank_access_cycles(&[0, 1], 0).is_err());
    assert!(run_tensor_tiled_gemm(&TiledGemmSpec {
        m: 2,
        n: 2,
        k: 2,
        a_f32: &ga,
        b_f32: &gb,
        dtype: TensorDtype::Fp32,
        dataflow: TpuDataflow::OutputStationary,
        array_dim: 4,
        double_buffered: true,
    })
    .is_err());

    println!(
        "V3-053 Oracle3: vec_add={:?}(OI={:.3}) gemm64={:?}(OI={:.1}) fail_closed=PASS",
        va.roofline.bottleneck,
        va.roofline.operational_intensity_flops_per_byte,
        gemm.roofline.bottleneck,
        gemm.roofline.operational_intensity_flops_per_byte
    );
}
