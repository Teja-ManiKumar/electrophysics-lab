#![forbid(unsafe_code)]

pub mod benchmarks;
pub mod codec_kmb;
pub mod codec_kmx;
pub mod codec_npz;
pub mod ir;
pub mod sim_bitsliced;
pub mod synth;
pub mod verify;

#[cfg(test)]
mod tests {
    use crate::codec_kmb::{from_kmb, to_kmb};
    use crate::codec_kmx::{from_kmx, to_kmx};
    use crate::codec_npz::{read_npz, write_npz, NpyArray};
    use crate::ir::{
        turns_to_q128, z_pow_t_cost, CircuitBuilder, EIGHTH_TURN_Q128, HALF_TURN_Q128,
    };
    use crate::sim_bitsliced::{simulate_batch_64, FiatShamirRng};
    use crate::synth::arith::{
        add_const_inplace, add_inplace, compute_leading_zero_pairs, ctrl_add_inplace,
        less_than_xor, mul_accumulate, sub_const_inplace, sub_inplace,
        uncompute_leading_zero_pairs,
    };
    use crate::synth::gf::{
        gf2m_mul_xor, gf2m_square_xor, mod_add_inplace, mod_mul_accumulate, mod_sub_inplace,
        Gf2mSpec,
    };
    use crate::synth::peephole::optimize_peephole;
    use crate::synth::qrom::{qroam_load, qroam_optimal_k, qrom_load};
    use crate::verify::{
        clopper_pearson_ucb, dfthcsos_lambda_eff, dqi_cost, dqi_repetition_factor, invsqrt_cost,
        verify_phase_oracle, DEFAULT_DELTA, DQI_MIN_SHOT_FLOOR,
    };
    use std::collections::BTreeMap;

    #[test]
    fn gidney_logical_and_with_hmr_uncomputation_is_exact_and_1_toffoli() {
        let mut b = CircuitBuilder::new(Some(4));
        let reg = b.alloc_reg(2).unwrap();
        b.with_scope("gidney_and_phase", |b| {
            let anc = b.alloc_qubit().unwrap();
            b.logical_and(reg[0], reg[1], anc);
            b.z_pow_turns(anc, 0.125);
            b.uncompute_logical_and(reg[0], reg[1], anc);
            b.free_already_reset_qubit(anc);
        });
        let circ = b.build().unwrap();
        let stats = circ.stats(1e-8);
        assert_eq!(stats.num_qubits, 3);
        assert_eq!(stats.toffoli_count, 1);
        assert_eq!(stats.t_gate_count, 1);
        assert!((stats.toffoli_equivalent - 1.25).abs() < 1e-12);
        assert_eq!(stats.reaction_depth, 1);

        let inputs = [0u64, 1, 2, 3];
        let rep = verify_phase_oracle(&circ, &reg, &inputs, 64, b"gidney-test", 1e-8, |x| {
            let exp = if x == 3 { 0.125 } else { 0.0 };
            (exp, 1e-12)
        })
        .unwrap();
        assert!(rep.passed, "Expected zero failures: {rep:?}");
        assert_eq!(rep.shots_checked, 256);
        assert_eq!(rep.ancilla_failures, 0);
        assert_eq!(rep.phase_failures, 0);

        let flame = circ.flame_chart(1e-8);
        assert_eq!(flame.children.len(), 1);
        assert_eq!(flame.children[0].name, "gidney_and_phase");
        assert!((flame.total_toffoli_eq - 1.25).abs() < 1e-12);
    }

    #[test]
    fn uncleaned_ancilla_reset_fails_closed() {
        let mut b = CircuitBuilder::new(Some(4));
        let reg = b.alloc_reg(2).unwrap();
        let anc = b.alloc_qubit().unwrap();
        b.logical_and(reg[0], reg[1], anc);
        b.free_qubit(anc);
        let circ = b.build().unwrap();

        let rep = verify_phase_oracle(&circ, &reg, &[3u64], 64, b"dirty-test", 1e-8, |_| {
            (0.0, 1e-9)
        })
        .unwrap();
        assert!(!rep.passed);
        assert_eq!(rep.ancilla_failures, 64);
        assert!(rep.phase_failures > 10);
    }

    #[test]
    fn qubit_budget_cap_is_enforced_fail_closed() {
        let mut b = CircuitBuilder::new(Some(128));
        assert!(b.alloc_reg(128).is_ok());
        assert!(b.alloc_qubit().is_err());
    }

    #[test]
    fn clopper_pearson_matches_exact_dqi_shot_floor_and_cost_models() {
        let ucb_below = clopper_pearson_ucb(DQI_MIN_SHOT_FLOOR - 1, 0, DEFAULT_DELTA).unwrap();
        assert!(ucb_below >= 0.0625);
        assert!(dqi_repetition_factor(ucb_below).is_err());

        let ucb_at = clopper_pearson_ucb(DQI_MIN_SHOT_FLOOR, 0, DEFAULT_DELTA).unwrap();
        assert!(ucb_at < 0.0625);
        assert!(dqi_repetition_factor(ucb_at).is_ok());

        let ucb_102k = clopper_pearson_ucb(102_400, 0, DEFAULT_DELTA).unwrap();
        assert!(ucb_102k < 0.001);

        let ucb_k5 = clopper_pearson_ucb(10_000, 5, DEFAULT_DELTA).unwrap();
        assert!(ucb_k5 > 0.0005 && ucb_k5 < 0.05);

        assert!((invsqrt_cost(36, 1669.78) - 60_112.08).abs() < 1e-6);
        assert!(dqi_cost(900, 316_093, ucb_102k).unwrap() > 0.0);
        assert!(dfthcsos_lambda_eff(48.0, 4.0).is_err());
        assert!(dfthcsos_lambda_eff(50.0, 3.5).is_err());
        assert!(dfthcsos_lambda_eff(52.0, 4.0).unwrap() > 19.0);

        assert_eq!(z_pow_t_cost(HALF_TURN_Q128, 1e-8), 0.0);
        assert_eq!(z_pow_t_cost(EIGHTH_TURN_Q128, 1e-8), 1.0);
        assert!(z_pow_t_cost(turns_to_q128(0.123456), 2f64.powi(-28)) > 20.0);
    }

    #[test]
    fn kmx_and_kmb_codecs_roundtrip_and_reject_tamper() {
        let mut b = CircuitBuilder::new(None);
        let q = b.alloc_reg(3).unwrap();
        b.with_scope("test_scope", |b| {
            b.ccx(q[0], q[1], q[2]);
            b.z_pow_turns(q[2], 0.3141592653589793);
            b.uncompute_logical_and(q[0], q[1], q[2]);
        });
        let circ = b.build().unwrap();

        let kmx = to_kmx(&circ).unwrap();
        let circ_kmx = from_kmx(&kmx).unwrap();
        assert_eq!(circ, circ_kmx);

        let mut kmb = to_kmb(&circ).unwrap();
        let circ_kmb = from_kmb(&kmb).unwrap();
        assert_eq!(circ, circ_kmb);

        kmb[12] ^= 0x01;
        assert!(from_kmb(&kmb).is_err());
    }

    #[test]
    fn pure_rust_npz_codec_roundtrips_femoco_tensors_and_rejects_crc_tamper() {
        let mut arrays = BTreeMap::new();
        arrays.insert(
            "U".to_string(),
            NpyArray::F64 {
                shape: vec![2, 3],
                data: vec![1.0, -0.5, 0.25, 0.125, 2.5, -3.75],
            },
        );
        arrays.insert(
            "tree_edges".to_string(),
            NpyArray::I64 {
                shape: vec![3, 2],
                data: vec![0, 1, 1, 2, 2, 3],
            },
        );
        let mut npz_bytes = write_npz(&arrays).unwrap();
        let decoded = read_npz(&npz_bytes).unwrap();
        assert_eq!(arrays, decoded);

        let mid = npz_bytes.len() / 2;
        npz_bytes[mid] ^= 0xFF;
        assert!(read_npz(&npz_bytes).is_err());
    }

    // === Milestone 2: Exhaustive Bit-Sliced Verification of All Synthesis Primitives ===

    #[test]
    fn gidney_adder_subtractor_and_const_add_exhaustive_4bit() {
        let n = 4usize;
        // 1. In-place add_inplace: exact n - 1 = 3 Toffolis
        let mut b = CircuitBuilder::new(None);
        let a = b.alloc_reg(n).unwrap();
        let tgt = b.alloc_reg(n).unwrap();
        add_inplace(&mut b, &a, &tgt).unwrap();
        let add_circ = b.build().unwrap();
        assert_eq!(add_circ.stats(1e-8).toffoli_count, (n - 1) as u64);

        let mut rng = FiatShamirRng::from_circuit_and_salt(&[1u8; 32], b"add4");
        for av in 0..16u64 {
            let mut init = vec![0u64; add_circ.num_qubits as usize];
            for bv in 0..16u64 {
                let lane = bv as usize;
                for bit in 0..n {
                    if ((av >> bit) & 1) == 1 {
                        init[a[bit] as usize] |= 1u64 << lane;
                    }
                    if ((bv >> bit) & 1) == 1 {
                        init[tgt[bit] as usize] |= 1u64 << lane;
                    }
                }
            }
            let res = simulate_batch_64(&add_circ, &init, 16, &mut rng).unwrap();
            assert_eq!(res.dirty_reset_mask, 0);
            for bv in 0..16u64 {
                let lane = bv as usize;
                assert_eq!(res.read_reg(&a, lane), av);
                assert_eq!(res.read_reg(&tgt, lane), (av + bv) & 15);
                assert_eq!(res.phases_q128[lane], 0);
                let mut keep = a.clone();
                keep.extend_from_slice(&tgt);
                assert!(res.is_clean_outside(&keep, lane));
            }
        }

        // 2. sub_inplace & add_const_inplace / sub_const_inplace round-trip
        let mut b2 = CircuitBuilder::new(None);
        let a2 = b2.alloc_reg(n).unwrap();
        let t2 = b2.alloc_reg(n).unwrap();
        sub_inplace(&mut b2, &a2, &t2).unwrap();
        add_const_inplace(&mut b2, &t2, 11).unwrap();
        sub_const_inplace(&mut b2, &t2, 6).unwrap();
        let c2 = b2.build().unwrap();
        for av in 0..16u64 {
            let mut init = vec![0u64; c2.num_qubits as usize];
            for bv in 0..16u64 {
                let lane = bv as usize;
                for bit in 0..n {
                    if ((av >> bit) & 1) == 1 {
                        init[a2[bit] as usize] |= 1u64 << lane;
                    }
                    if ((bv >> bit) & 1) == 1 {
                        init[t2[bit] as usize] |= 1u64 << lane;
                    }
                }
            }
            let res = simulate_batch_64(&c2, &init, 16, &mut rng).unwrap();
            assert_eq!(res.dirty_reset_mask, 0);
            for bv in 0..16u64 {
                let lane = bv as usize;
                let expected = (bv.wrapping_sub(av).wrapping_add(5)) & 15;
                assert_eq!(res.read_reg(&t2, lane), expected);
                assert_eq!(res.phases_q128[lane], 0);
            }
        }
    }

    #[test]
    fn ctrl_add_comparator_multiplier_and_normalizer_verified() {
        let mut rng = FiatShamirRng::from_circuit_and_salt(&[2u8; 32], b"arith-suite");

        // 1. Controlled 4-bit adder: exact 2n - 1 = 7 Toffolis
        let mut b = CircuitBuilder::new(None);
        let ctrl = b.alloc_qubit().unwrap();
        let a = b.alloc_reg(4).unwrap();
        let tgt = b.alloc_reg(4).unwrap();
        ctrl_add_inplace(&mut b, ctrl, &a, &tgt).unwrap();
        let circ = b.build().unwrap();
        assert_eq!(circ.stats(1e-8).toffoli_count, 7);

        let mut init = vec![0u64; circ.num_qubits as usize];
        // Pack 32 test pairs: first 16 with ctrl=0, next 16 with ctrl=1
        for i in 0..32usize {
            let cbit = (i >= 16) as u64;
            let av = (i as u64 * 5 + 3) & 15;
            let bv = (i as u64 * 7 + 1) & 15;
            if cbit == 1 {
                init[ctrl as usize] |= 1u64 << i;
            }
            for bit in 0..4 {
                if ((av >> bit) & 1) == 1 {
                    init[a[bit] as usize] |= 1u64 << i;
                }
                if ((bv >> bit) & 1) == 1 {
                    init[tgt[bit] as usize] |= 1u64 << i;
                }
            }
        }
        let res = simulate_batch_64(&circ, &init, 32, &mut rng).unwrap();
        for i in 0..32usize {
            let cbit = (i >= 16) as u64;
            let av = (i as u64 * 5 + 3) & 15;
            let bv = (i as u64 * 7 + 1) & 15;
            let exp = if cbit == 1 { (bv + av) & 15 } else { bv };
            assert_eq!(res.read_reg(&tgt, i), exp);
            assert_eq!(res.phases_q128[i], 0);
        }

        // 2. Comparator less_than_xor + 4x4->8 multiplier
        let mut bm = CircuitBuilder::new(None);
        let ma = bm.alloc_reg(4).unwrap();
        let mb = bm.alloc_reg(4).unwrap();
        let acc = bm.alloc_reg(8).unwrap();
        let lt = bm.alloc_qubit().unwrap();
        less_than_xor(&mut bm, &ma, &mb, lt).unwrap();
        mul_accumulate(&mut bm, &ma, &mb, &acc).unwrap();
        let mc = bm.build().unwrap();

        let mut minit = vec![0u64; mc.num_qubits as usize];
        let cases: Vec<(u64, u64)> = (0..64).map(|k| ((k * 3) & 15, (k * 5 + 2) & 15)).collect();
        for (lane, &(av, bv)) in cases.iter().enumerate() {
            for bit in 0..4 {
                if ((av >> bit) & 1) == 1 {
                    minit[ma[bit] as usize] |= 1u64 << lane;
                }
                if ((bv >> bit) & 1) == 1 {
                    minit[mb[bit] as usize] |= 1u64 << lane;
                }
            }
        }
        let mres = simulate_batch_64(&mc, &minit, 64, &mut rng).unwrap();
        assert_eq!(mres.dirty_reset_mask, 0);
        for (lane, &(av, bv)) in cases.iter().enumerate() {
            assert_eq!(mres.read_reg(&acc, lane), av * bv);
            assert_eq!(mres.read_reg(&[lt], lane), u64::from(av < bv));
            assert_eq!(mres.phases_q128[lane], 0);
        }

        // 3. Leading-zero-pair normalizer on 8-bit register (4 pairs) + clean uncomputation
        let mut bn = CircuitBuilder::new(None);
        let x = bn.alloc_reg(8).unwrap();
        let shift = bn.alloc_reg(4).unwrap();
        let out_copy = bn.alloc_reg(4).unwrap();
        let (pnz, seen) = compute_leading_zero_pairs(&mut bn, &x, &shift).unwrap();
        for i in 0..4 {
            bn.cx(shift[i], out_copy[i]);
        }
        uncompute_leading_zero_pairs(&mut bn, &x, &shift, pnz, seen).unwrap();
        let nc = bn.build().unwrap();

        let x_vals = [1u64, 3, 4, 15, 16, 63, 64, 255];
        let mut ninit = vec![0u64; nc.num_qubits as usize];
        for (lane, &xv) in x_vals.iter().enumerate() {
            for bit in 0..8 {
                if ((xv >> bit) & 1) == 1 {
                    ninit[x[bit] as usize] |= 1u64 << lane;
                }
            }
        }
        let nres = simulate_batch_64(&nc, &ninit, x_vals.len(), &mut rng).unwrap();
        assert_eq!(nres.dirty_reset_mask, 0);
        let expected_shifts = [3u64, 3, 2, 2, 1, 1, 0, 0];
        for (lane, &exp_s) in expected_shifts.iter().enumerate() {
            assert_eq!(nres.read_reg(&out_copy, lane), 1u64 << exp_s);
            assert_eq!(nres.read_reg(&shift, lane), 0);
            assert_eq!(nres.phases_q128[lane], 0);
        }
    }

    #[test]
    fn qrom_and_selectswap_qroam_verified_with_exact_toffoli_bounds() {
        let table: Vec<u64> = (0..16).map(|i| ((i * 37 + 13) & 0x3F) as u64).collect();
        let mut rng = FiatShamirRng::from_circuit_and_salt(&[3u8; 32], b"qrom");

        // 1. Plain QROM on 16 entries: exact N - 2 = 14 Toffolis
        let mut b = CircuitBuilder::new(None);
        let addr = b.alloc_reg(4).unwrap();
        let tgt = b.alloc_reg(6).unwrap();
        qrom_load(&mut b, &addr, &tgt, &table).unwrap();
        let c_qrom = b.build().unwrap();
        assert_eq!(c_qrom.stats(1e-8).toffoli_count, 14);

        let mut init = vec![0u64; c_qrom.num_qubits as usize];
        for lane in 0..16usize {
            for bit in 0..4 {
                if ((lane >> bit) & 1) == 1 {
                    init[addr[bit] as usize] |= 1u64 << lane;
                }
            }
        }
        let res = simulate_batch_64(&c_qrom, &init, 16, &mut rng).unwrap();
        assert_eq!(res.dirty_reset_mask, 0);
        for (lane, &expected) in table.iter().enumerate() {
            assert_eq!(res.read_reg(&tgt, lane), expected);
            assert_eq!(res.phases_q128[lane], 0);
            let mut keep = addr.clone();
            keep.extend_from_slice(&tgt);
            assert!(res.is_clean_outside(&keep, lane));
        }

        // 2. SelectSwap QROAM with copy_factor = 4 under <= 128-qubit cap
        let mut b2 = CircuitBuilder::new(Some(128));
        let addr2 = b2.alloc_reg(4).unwrap();
        let tgt2 = b2.alloc_reg(6).unwrap();
        qroam_load(&mut b2, &addr2, &tgt2, &table, 4).unwrap();
        let c_qroam = b2.build().unwrap();
        assert!(c_qroam.num_qubits <= 128);
        assert!(qroam_optimal_k(256, 8, 12, 128) >= 2);

        let mut init2 = vec![0u64; c_qroam.num_qubits as usize];
        for lane in 0..16usize {
            for bit in 0..4 {
                if ((lane >> bit) & 1) == 1 {
                    init2[addr2[bit] as usize] |= 1u64 << lane;
                }
            }
        }
        let res2 = simulate_batch_64(&c_qroam, &init2, 16, &mut rng).unwrap();
        assert_eq!(res2.dirty_reset_mask, 0);
        for (lane, &expected) in table.iter().enumerate() {
            assert_eq!(res2.read_reg(&tgt2, lane), expected);
            assert_eq!(res2.phases_q128[lane], 0);
            let mut keep = addr2.clone();
            keep.extend_from_slice(&tgt2);
            assert!(res2.is_clean_outside(&keep, lane));
        }
    }

    #[test]
    fn finite_field_gf2m_and_prime_field_arithmetic_verified() {
        let mut rng = FiatShamirRng::from_circuit_and_salt(&[4u8; 32], b"gf");

        // 1. GF(2^4) with x^4 + x + 1 (0x13)
        let spec = Gf2mSpec::new(4, 0x13).unwrap();
        let mut b = CircuitBuilder::new(None);
        let a = b.alloc_reg(4).unwrap();
        let rhs = b.alloc_reg(4).unwrap();
        let prod = b.alloc_reg(4).unwrap();
        let sq = b.alloc_reg(4).unwrap();
        gf2m_mul_xor(&mut b, spec, &a, &rhs, &prod).unwrap();
        let toff_after_mul = b.build().unwrap();

        let mut bsq = CircuitBuilder::new(None);
        let sa = bsq.alloc_reg(4).unwrap();
        let sout = bsq.alloc_reg(4).unwrap();
        gf2m_square_xor(&mut bsq, spec, &sa, &sout).unwrap();
        let sq_circ = bsq.build().unwrap();
        assert_eq!(
            sq_circ.stats(1e-8).toffoli_count,
            0,
            "GF(2^m) squaring must cost 0 Toffolis"
        );

        // Verify GF(2^4) multiplication on 64 pairs
        let mut init = vec![0u64; toff_after_mul.num_qubits as usize];
        let pairs: Vec<(u64, u64)> = (0..64)
            .map(|k| ((k * 7 + 1) & 15, (k * 11 + 3) & 15))
            .collect();
        for (lane, &(av, bv)) in pairs.iter().enumerate() {
            for bit in 0..4 {
                if ((av >> bit) & 1) == 1 {
                    init[a[bit] as usize] |= 1u64 << lane;
                }
                if ((bv >> bit) & 1) == 1 {
                    init[rhs[bit] as usize] |= 1u64 << lane;
                }
            }
        }
        let res = simulate_batch_64(&toff_after_mul, &init, 64, &mut rng).unwrap();
        assert_eq!(res.dirty_reset_mask, 0);
        for (lane, &(av, bv)) in pairs.iter().enumerate() {
            assert_eq!(res.read_reg(&prod, lane), spec.mul(av, bv));
            assert_eq!(res.read_reg(&sq, lane), 0);
            assert_eq!(res.phases_q128[lane], 0);
        }

        // Verify GF(2^4) squaring exhaustively on all 16 elements
        let mut sq_init = vec![0u64; sq_circ.num_qubits as usize];
        for lane in 0..16usize {
            for bit in 0..4 {
                if ((lane >> bit) & 1) == 1 {
                    sq_init[sa[bit] as usize] |= 1u64 << lane;
                }
            }
        }
        let sq_res = simulate_batch_64(&sq_circ, &sq_init, 16, &mut rng).unwrap();
        for lane in 0..16usize {
            assert_eq!(
                sq_res.read_reg(&sout, lane),
                spec.mul(lane as u64, lane as u64)
            );
        }

        // 2. Prime field F_13 modular add, sub, and multiply-accumulate
        let p = 13u64;
        let mut bp = CircuitBuilder::new(None);
        let pa = bp.alloc_reg(4).unwrap();
        let pb = bp.alloc_reg(4).unwrap();
        let pacc = bp.alloc_reg(4).unwrap();
        mod_add_inplace(&mut bp, &pa, &pacc, p).unwrap();
        mod_sub_inplace(&mut bp, &pa, &pacc, p).unwrap();
        mod_mul_accumulate(&mut bp, &pa, &pb, &pacc, p).unwrap();
        let pc = bp.build().unwrap();

        let mut pinit = vec![0u64; pc.num_qubits as usize];
        let mut p_cases = Vec::new();
        for k in 0..64u64 {
            let av = (k * 5 + 1) % p;
            let bv = (k * 7 + 2) % p;
            let cv = (k * 3) % p;
            p_cases.push((av, bv, cv));
            let lane = k as usize;
            for bit in 0..4 {
                if ((av >> bit) & 1) == 1 {
                    pinit[pa[bit] as usize] |= 1u64 << lane;
                }
                if ((bv >> bit) & 1) == 1 {
                    pinit[pb[bit] as usize] |= 1u64 << lane;
                }
                if ((cv >> bit) & 1) == 1 {
                    pinit[pacc[bit] as usize] |= 1u64 << lane;
                }
            }
        }
        let pres = simulate_batch_64(&pc, &pinit, 64, &mut rng).unwrap();
        assert_eq!(pres.dirty_reset_mask, 0);
        for (lane, &(av, bv, cv)) in p_cases.iter().enumerate() {
            assert_eq!(pres.read_reg(&pa, lane), av);
            assert_eq!(pres.read_reg(&pb, lane), bv);
            assert_eq!(pres.read_reg(&pacc, lane), (cv + av * bv) % p);
            assert_eq!(pres.phases_q128[lane], 0);
        }
    }

    #[test]
    fn peephole_optimizer_cancels_involutions_and_merges_zpow() {
        let mut b = CircuitBuilder::new(None);
        let q = b.alloc_reg(3).unwrap();
        b.x(q[0]);
        b.x(q[0]); // cancels
        b.ccx(q[0], q[1], q[2]);
        b.ccx(q[1], q[0], q[2]); // symmetric control cancel!
        b.z_pow_turns(q[0], 0.25);
        b.z_pow_turns(q[0], 0.25); // merges to Z(q[0])
        b.z(q[0]); // cancels with merged Z(q[0])!
        b.z_pow_turns(q[1], 0.125);
        b.z_pow_turns(q[1], 0.125); // merges to 0.25 (S gate, 0 T-cost)
        let raw = b.build().unwrap();
        assert_eq!(raw.stats(1e-8).toffoli_count, 2);

        let opt = optimize_peephole(&raw).unwrap();
        assert_eq!(opt.stats(1e-8).toffoli_count, 0);
        assert_eq!(opt.stats(1e-8).t_gate_count, 0);
        assert_eq!(opt.ops.len(), 1);
    }

    // === Milestone 4: End-to-End Competition Benchmark Compilers & Fail-Closed Submission Packager ===

    #[test]
    fn benchmark1_invsqrt_10bit_exhaustive_and_22bit_domain_verified() {
        // 1. Exhaustive verification over ALL 1,023 nonzero inputs of 10-bit invsqrt
        let cfg10 = crate::benchmarks::invsqrt::InvSqrtCompileConfig::compact_10bit();
        let (circ10, reg10, out10) = crate::benchmarks::invsqrt::compile_invsqrt(&cfg10).unwrap();
        let all_x: Vec<u64> = (1..1024).collect();
        let rep10 = crate::benchmarks::invsqrt::verify_invsqrt_circuit(
            &circ10,
            &reg10,
            &all_x,
            4,
            cfg10.phase_scale,
            2.0_f64.powi(-12),
            cfg10.z_pow_eps,
        )
        .unwrap();
        assert!(
            rep10.passed,
            "10-bit invsqrt must pass all 1,023 inputs with 0 errors: {rep10:?}"
        );
        assert_eq!(rep10.ancilla_failures, 0);
        assert_eq!(rep10.value_failures, 0);
        assert!(out10.cost_q_times_c > 0.0);

        // 2. Full 22-bit competition-scale circuit verified across edge + strided inputs in [1, 3_133_452]
        let cfg22 = crate::benchmarks::invsqrt::InvSqrtCompileConfig::competition_22bit();
        let (circ22, reg22, out22) = crate::benchmarks::invsqrt::compile_invsqrt(&cfg22).unwrap();
        assert!(out22.max_theoretical_approx_err < 2.0_f64.powi(-24));
        let sample_22: Vec<u64> = vec![
            1, 2, 3, 4, 7, 15, 16, 63, 64, 255, 256, 1023, 1024, 4095, 4096, 65_535, 65_536,
            262_144, 1_000_000, 2_097_151, 3_133_451, 3_133_452,
        ];
        let rep22 = crate::benchmarks::invsqrt::verify_invsqrt_circuit(
            &circ22,
            &reg22,
            &sample_22,
            8,
            cfg22.phase_scale,
            2.0_f64.powi(-24),
            cfg22.z_pow_eps,
        )
        .unwrap();
        assert!(
            rep22.passed,
            "22-bit competition invsqrt must pass < 2^-24/sqrt(x) on full domain samples: {rep22:?}"
        );
    }

    #[test]
    fn benchmark2_dqi_rs_decoder_verified_and_enforces_1375_shot_floor() {
        let cfg = crate::benchmarks::dqi::DqiDecoderConfig::gf16_demo();
        let (circ, s0, s1, out) = crate::benchmarks::dqi::compile_dqi_rs_decoder(&cfg).unwrap();
        assert_eq!(out.scope_badge, "SYNTHETIC_SMALL_FIELD_BENCHMARK");

        // Below 1375 shot floor MUST fail closed even with 0 errors
        let low_rep =
            crate::benchmarks::dqi::verify_dqi_rs_decoder(&circ, &cfg, &s0, &s1, 1024).unwrap();
        assert!(!low_rep.passed);
        assert_eq!(low_rep.total_failures, 0);
        assert!(low_rep.refusal_reason.is_some());

        // Above shot floor (2048 shots) passes with 0 errors and valid R*Q^2*T score
        let ok_rep =
            crate::benchmarks::dqi::verify_dqi_rs_decoder(&circ, &cfg, &s0, &s1, 2048).unwrap();
        assert!(ok_rep.passed, "Expected clean DQI verification: {ok_rep:?}");
        assert_eq!(ok_rep.total_failures, 0);
        assert_eq!(ok_rep.ancilla_failures, 0);
        assert!(ok_rep.dqi_cost_r_q2_t.unwrap() > 0.0);
    }

    #[test]
    fn benchmark3_dfthcsos_and_submission_zip_preflight_pass_and_reject_tamper() {
        let inv_cfg = crate::benchmarks::invsqrt::InvSqrtCompileConfig::compact_10bit();
        let (inv_c, _, _) = crate::benchmarks::invsqrt::compile_invsqrt(&inv_cfg).unwrap();
        let dqi_cfg = crate::benchmarks::dqi::DqiDecoderConfig::gf16_demo();
        let (dqi_c, _, _, _) = crate::benchmarks::dqi::compile_dqi_rs_decoder(&dqi_cfg).unwrap();
        let chem_cfg = crate::benchmarks::dfthcsos::DfthcCompileConfig::compact_demo();
        let chem = crate::benchmarks::dfthcsos::compile_dfthcsos_bundle(&chem_cfg).unwrap();

        assert_eq!(chem.angle_circuits.len(), 4);
        assert!(chem.max_angle_qubits <= crate::benchmarks::dfthcsos::MAX_ANGLE_CIRCUIT_QUBITS);
        assert!(chem.spectral_l1_norm > 0.0);

        let (mut zip_bytes, report) =
            crate::benchmarks::submission::build_submission_zip(&inv_c, &dqi_c, &chem).unwrap();
        assert!(report.valid);
        assert_eq!(
            report.wire_format_provenance,
            crate::benchmarks::submission::INTERNAL_WIRE_FORMAT_PROVENANCE
        );
        assert_eq!(report.dfthcsos_angle_count, 4);
        assert_eq!(report.npz_keys.len(), 6);

        // 1-byte tamper in ZIP payload must fail closed on CRC-32 check
        let mid = zip_bytes.len() / 2;
        zip_bytes[mid] ^= 0x55;
        assert!(crate::benchmarks::submission::verify_submission_zip(&zip_bytes).is_err());
    }

    #[test]
    fn gap2_compact_invsqrt_pareto_dqi_t2_and_npz_importer() {
        // 1. Compact sequential invsqrt beats standard invsqrt in BOTH qubits and Q*C_eq
        let cfg10 = crate::benchmarks::invsqrt::InvSqrtCompileConfig::compact_10bit();
        let (_, _, std_out) = crate::benchmarks::invsqrt::compile_invsqrt(&cfg10).unwrap();
        let (comp_c, comp_reg, comp_out, frontier) =
            crate::benchmarks::invsqrt::search_invsqrt_pareto(10, 2.0_f64.powi(-12)).unwrap();
        assert!(!frontier.is_empty());
        assert!(
            comp_out.stats.num_qubits < std_out.stats.num_qubits,
            "Compact invsqrt ({}) must use fewer qubits than standard ({})",
            comp_out.stats.num_qubits,
            std_out.stats.num_qubits
        );
        assert!(
            comp_out.cost_q_times_c < std_out.cost_q_times_c,
            "Compact invsqrt cost ({}) must beat standard ({})",
            comp_out.cost_q_times_c,
            std_out.cost_q_times_c
        );
        let all_x: Vec<u64> = (1..1024).collect();
        let rep = crate::benchmarks::invsqrt::verify_invsqrt_circuit(
            &comp_c,
            &comp_reg,
            &all_x,
            4,
            1.0,
            2.0_f64.powi(-12),
            comp_out.config.z_pow_eps,
        )
        .unwrap();
        assert!(
            rep.passed,
            "Compact 10-bit invsqrt must pass all 1,023 inputs: {rep:?}"
        );

        // 2. Reversible multi-error (t=2) RS decoder verified over 2,048 weight-0/1/2 shots
        let mut t2_cfg = crate::benchmarks::dqi::DqiDecoderConfig::gf16_demo();
        t2_cfg.max_qubits = Some(128);
        let (t2_c, t2_regs, t2_out) =
            crate::benchmarks::dqi::compile_dqi_rs_t2_decoder(&t2_cfg).unwrap();
        assert_eq!(t2_out.scope_badge, "MULTI_ERROR_T2_GF2M_RS_DECODER");
        let t2_rep =
            crate::benchmarks::dqi::verify_dqi_rs_t2_decoder(&t2_c, &t2_cfg, &t2_regs, 2048)
                .unwrap();
        assert!(
            t2_rep.passed,
            "t=2 RS decoder must pass with 0 errors: {t2_rep:?}"
        );
        assert_eq!(t2_rep.total_failures, 0);
        assert_eq!(t2_rep.ancilla_failures, 0);

        // 3. Pure-Rust NPZ importer compiles angle_k_* circuits under 128-qubit cap
        let chem_cfg = crate::benchmarks::dfthcsos::DfthcCompileConfig::compact_demo();
        let chem = crate::benchmarks::dfthcsos::compile_dfthcsos_bundle(&chem_cfg).unwrap();
        let reimported =
            crate::benchmarks::dfthcsos::compile_dfthcsos_from_npz(&chem.npz_bytes, 4, 10).unwrap();
        assert_eq!(reimported.angle_circuits.len(), 4);
        assert!(
            reimported.max_angle_qubits <= crate::benchmarks::dfthcsos::MAX_ANGLE_CIRCUIT_QUBITS
        );
        assert!((reimported.spectral_l1_norm - chem.spectral_l1_norm).abs() < 1e-10);
    }
}
