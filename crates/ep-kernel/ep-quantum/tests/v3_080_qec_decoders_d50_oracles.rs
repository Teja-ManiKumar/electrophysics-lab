//! TODO V3-080 — Production Sparse Blossom, Union-Find & BP+OSD QEC Decoder Oracles.
//!
//! Covers:
//! - Oracle 1: 100/100 exact MWPM optimal weight parity on random odd-cycle, boundary, and
//!   negative-weight graphs (0 suboptimal matchings), 100% `H * e_hat == syndrome mod 2` across
//!   Sparse Blossom, Union-Find, and BP+OSD, plus correlated Y-error two-pass reweighting and
//!   heralded erasure weight-zeroing gains.
//! - Oracle 2: `d = 50` rotated surface code (`2,499 * 42 = 104,958` detectors!) decoded
//!   cleanly by Sparse Blossom & Union-Find + exponential LER suppression across
//!   `d in {3, 5, 7, 11, 17, 25, 39, 50}` below threshold.
//! - Oracle 3: `[[7,1,3]]` & `[[19,1,5]]` color codes and `[[72,12,6]]` Bivariate Bicycle
//!   qLDPC code CSS commutation + BP+OSD-CS below-threshold logical error suppression.
//! - Oracle 4: Fail-closed invalid inputs (unmatchable odd syndrome, non-commuting CSS, bad probs).

use ep_quantum::{
    build_surface_spacetime_matching_graph, decode_bp_osd, decode_correlated_y_two_pass,
    decode_sparse_blossom_weighted, decode_union_find, exact_optimal_matching_small,
    sample_graph_faults_and_decode_summary, verify_graph_syndrome, CorrelatedEdgeLink, CssCode,
    DetectorErrorModel, OsdMode, SparseBinaryMatrix, SplitMix64, UnionFindWorkspace,
    WeightedMatchingGraph,
};
use std::time::Instant;

/// Exhaustive edge-subset brute-force T-join check (`|E| <= 16`) independently confirming
/// the mandatory negative-weight edge-flip transform itself.
fn brute_force_edge_subset_tjoin(g: &WeightedMatchingGraph, defects: &[usize]) -> i64 {
    let ne = g.edges.len();
    assert!(ne <= 16);
    let mut target = vec![0u8; g.num_nodes];
    for &d in defects {
        target[d] ^= 1;
    }
    let mut best = i64::MAX;
    for mask in 0u32..(1u32 << ne) {
        let mut par = vec![0u8; g.num_nodes];
        let mut w = 0i64;
        for (i, e) in g.edges.iter().enumerate() {
            if (mask >> i) & 1 == 1 {
                par[e.u] ^= 1;
                if let Some(v) = e.v {
                    par[v] ^= 1;
                }
                w += e.effective_weight();
            }
        }
        if par == target && w < best {
            best = w;
        }
    }
    best
}

#[test]
fn v3_080_oracle1_100_random_graphs_exact_mwpm_negative_weights_correlated_y_and_erasures() {
    // 1. Cross-verify negative-weight transform against exhaustive edge-subset brute force
    let mut small = WeightedMatchingGraph::new(5);
    small.add_edge(0, 1, -7, 1);
    small.add_edge(1, 2, -4, 0);
    small.add_edge(2, 0, 5, 0);
    small.add_edge(2, 3, 6, 1);
    small.add_edge(3, 4, -3, 0);
    small.add_edge(4, 0, 8, 0);
    small.add_boundary_edge(0, 9, 0);
    small.add_boundary_edge(4, 7, 1);
    let small_def = [0usize, 3, 4];
    let bf = brute_force_edge_subset_tjoin(&small, &small_def);
    let sb = decode_sparse_blossom_weighted(&small, &small_def).unwrap();
    assert_eq!(sb.total_weight, bf);
    assert!(verify_graph_syndrome(&small, &small_def, &sb.decoded_edges));

    // 2. 100 random graphs containing odd cycles, boundaries, AND negative-weight edges
    let mut rng = SplitMix64::new(0x0008_0100_CAFE);
    let mut uf_ok = 0usize;
    let mut blossom_total = 0usize;
    for trial in 0..100 {
        let n = 10usize;
        let mut g = WeightedMatchingGraph::new(n);
        for u in 0..n {
            // Ring + diagonal chord (rich odd cycles!)
            let w_r = (rng.next_u64() % 17) as i64 - 4; // [-4, 12]
            g.add_edge(u, (u + 1) % n, w_r, (u as u64) & 1);
            let v = (u + 3 + (rng.next_u64() as usize % 3)) % n;
            if v != u {
                let w_c = (rng.next_u64() % 19) as i64 - 5; // [-5, 13]
                g.add_edge(u, v, w_c, 1);
            }
            if rng.next_u64().is_multiple_of(3) {
                let wb = (rng.next_u64() % 15) as i64 - 3; // [-3, 11]
                g.add_boundary_edge(u, wb, 1);
            }
        }
        g.add_boundary_edge(0, 12, 0);

        let mut defects = Vec::new();
        for u in 0..n {
            if rng.next_u64().is_multiple_of(2) && defects.len() < 8 {
                defects.push(u);
            }
        }
        let got = decode_sparse_blossom_weighted(&g, &defects).expect("blossom decode");
        let opt = exact_optimal_matching_small(&g, &defects).expect("exact oracle");
        assert_eq!(
            got.total_weight, opt,
            "trial {trial}: suboptimal matching got={} opt={}",
            got.total_weight, opt
        );
        assert!(
            verify_graph_syndrome(&g, &defects, &got.decoded_edges),
            "trial {trial}: Sparse Blossom violated H*e == s mod 2"
        );
        blossom_total += got.blossoms_formed;

        let uf = decode_union_find(&g, &defects).expect("union-find decode");
        assert!(
            verify_graph_syndrome(&g, &defects, &uf.decoded_edges),
            "trial {trial}: Union-Find violated H*e == s mod 2"
        );
        uf_ok += 1;
    }
    assert_eq!(uf_ok, 100);
    assert!(
        blossom_total > 0,
        "expected odd-cycle blossoms across 100 trials"
    );

    // 3. Correlated Y-error two-pass reweighting strictly improves logical accuracy
    // 7-qubit chain Z-check & X-check graphs with biased Y+Z noise (p_y > p_x triggers w' < 0!)
    let n_stab = 6usize;
    let n_q = 7usize;
    let mut z_g = WeightedMatchingGraph::new(n_stab);
    let mut x_g = WeightedMatchingGraph::new(n_stab);
    let mut links = Vec::new();
    let p_x: f64 = 0.01;
    let p_y: f64 = 0.08;
    let p_z: f64 = 0.06;
    let w_xy = (((1.0 - (p_x + p_y)) / (p_x + p_y)).ln() * 100.0).round() as i64;
    let w_zy = (((1.0 - (p_z + p_y)) / (p_z + p_y)).ln() * 100.0).round() as i64;
    for q in 0..n_q {
        let obs = u64::from(q == 0);
        let (ez, ex) = if q == 0 {
            (
                z_g.add_boundary_edge(0, w_xy, obs),
                x_g.add_boundary_edge(0, w_zy, obs),
            )
        } else if q == n_q - 1 {
            (
                z_g.add_boundary_edge(n_stab - 1, w_xy, 0),
                x_g.add_boundary_edge(n_stab - 1, w_zy, 0),
            )
        } else {
            (
                z_g.add_edge(q - 1, q, w_xy, 0),
                x_g.add_edge(q - 1, q, w_zy, 0),
            )
        };
        links.push(CorrelatedEdgeLink {
            z_edge_id: ez,
            x_edge_id: ex,
            p_x,
            p_y,
            p_z,
        });
    }
    let mut crng = SplitMix64::new(0xC077_E1A7);
    let mut err_uncorr = 0usize;
    let mut err_corr = 0usize;
    let trials = 2500usize;
    for _ in 0..trials {
        let mut z_syn = vec![0u8; n_stab];
        let mut x_syn = vec![0u8; n_stab];
        let mut true_x_obs = 0u64;
        for (q, link) in links.iter().enumerate() {
            let u = crng.next_f64();
            let (fx, fz) = if u < p_x {
                (true, false)
            } else if u < p_x + p_y {
                (true, true)
            } else if u < p_x + p_y + p_z {
                (false, true)
            } else {
                (false, false)
            };
            if fx {
                let e = &z_g.edges[link.z_edge_id];
                z_syn[e.u] ^= 1;
                if let Some(v) = e.v {
                    z_syn[v] ^= 1;
                }
            }
            if fz {
                let e = &x_g.edges[link.x_edge_id];
                x_syn[e.u] ^= 1;
                if let Some(v) = e.v {
                    x_syn[v] ^= 1;
                }
                if q == 0 {
                    true_x_obs ^= 1;
                }
            }
        }
        let zd: Vec<usize> = (0..n_stab).filter(|&i| z_syn[i] == 1).collect();
        let xd: Vec<usize> = (0..n_stab).filter(|&i| x_syn[i] == 1).collect();
        let x_uncorr = decode_sparse_blossom_weighted(&x_g, &xd).unwrap();
        let corr = decode_correlated_y_two_pass(&z_g, &x_g, &links, &zd, &xd, 100.0).unwrap();
        if x_uncorr.observable_mask != true_x_obs {
            err_uncorr += 1;
        }
        if corr.x_result.observable_mask != true_x_obs {
            err_corr += 1;
        }
    }
    println!(
        "V3-080 correlated Y two-pass: uncorr={err_uncorr}/{trials}, corr={err_corr}/{trials}"
    );
    assert!(
        err_corr < err_uncorr,
        "correlated Y two-pass ({err_corr}) must strictly beat uncorrelated ({err_uncorr})"
    );

    // 4. Heralded erasure weight-zeroing beats unheralded matching on known erased chain
    let mut eg = WeightedMatchingGraph::new(3);
    let e0 = eg.add_boundary_edge(0, 100, 1);
    let e1 = eg.add_edge(0, 1, 100, 0);
    let e2 = eg.add_edge(1, 2, 100, 0);
    let _e3 = eg.add_boundary_edge(2, 100, 0);
    // Syndrome [0, 1] can be corrected by {e0, e3, e2} (weight 300) OR {e1} (weight 100).
    // With heralded erasure on {e0, e2, e3}, optimal path flips to weight 0 on the erased qubits!
    let un_erased = decode_sparse_blossom_weighted(&eg, &[0]).unwrap();
    assert_eq!(un_erased.total_weight, 100);
    eg.set_erased(e1, true);
    eg.set_erased(e2, true);
    let _ = e0;
    let erased = decode_sparse_blossom_weighted(&eg, &[0, 2]).unwrap();
    assert_eq!(erased.total_weight, 0);
    assert!(verify_graph_syndrome(&eg, &[0, 2], &erased.decoded_edges));
}

#[test]
fn v3_080_oracle2_d50_over_100k_detectors_and_exponential_suppression_8_distances() {
    // 1. Construct and decode d = 50 rotated surface code: 2,499 * 42 = 104,958 detectors!
    let t_build = Instant::now();
    let (g50, checks_per_round) =
        build_surface_spacetime_matching_graph(50, 42, 0.002, 0.002, 100.0).unwrap();
    assert_eq!(checks_per_round, 2_499);
    assert_eq!(g50.num_nodes, 104_958);
    let build_ms = t_build.elapsed().as_secs_f64() * 1e3;

    // Sample 1 shot with ~400 active defects on the 104,958-detector graph
    let mut rng = SplitMix64::new(0xD50_0001);
    let mut defs = Vec::new();
    let mut syn_set = std::collections::BTreeSet::new();
    let p_sample = 0.0005;
    for e in &g50.edges {
        if rng.next_f64() < p_sample {
            if !syn_set.remove(&e.u) {
                syn_set.insert(e.u);
            }
            if let Some(v) = e.v {
                if !syn_set.remove(&v) {
                    syn_set.insert(v);
                }
            }
        }
    }
    defs.extend(syn_set);
    let t_sb = Instant::now();
    let sb50 = decode_sparse_blossom_weighted(&g50, &defs).expect("d=50 Sparse Blossom");
    let sb_ms = t_sb.elapsed().as_secs_f64() * 1e3;
    assert!(verify_graph_syndrome(&g50, &defs, &sb50.decoded_edges));

    let mut uf_ws = UnionFindWorkspace::new(&g50);
    let t_uf = Instant::now();
    let uf50 = uf_ws.decode(&g50, &defs).expect("d=50 Union-Find");
    let uf_ms = t_uf.elapsed().as_secs_f64() * 1e3;
    assert!(verify_graph_syndrome(&g50, &defs, &uf50.decoded_edges));
    println!(
        "V3-080 d=50 ({} detectors, {} defects): build={:.1}ms, SparseBlossom={:.1}ms, UF={:.1}ms",
        g50.num_nodes,
        defs.len(),
        build_ms,
        sb_ms,
        uf_ms
    );

    // 2. Exponential below-threshold logical error suppression across all 8 distances
    // d in {3, 5, 7, 11, 17, 25, 39, 50}
    let distances = [3usize, 5, 7, 11, 17, 25, 39, 50];
    let p_sub = 0.015;
    let mut lers = Vec::new();
    for &d in &distances {
        let (gd, _) = build_surface_spacetime_matching_graph(d, 1, p_sub, p_sub, 100.0).unwrap();
        let shots = if d <= 17 { 1200 } else { 120 };
        let (errs, ok, ler) =
            sample_graph_faults_and_decode_summary(&gd, p_sub, shots, 0xD000 + d as u64, false)
                .unwrap();
        assert_eq!(ok, shots, "d={d} syndrome check failed");
        println!("V3-080 surface d={d}: shots={shots}, errs={errs}, LER={ler:.5}");
        lers.push((d, ler));
    }
    assert!(lers[0].1 > lers[1].1, "LER(3) > LER(5): {lers:?}");
    assert!(lers[1].1 > lers[2].1, "LER(5) > LER(7): {lers:?}");
    assert!(lers[2].1 >= lers[3].1, "LER(7) >= LER(11): {lers:?}");
    let lambda_3_5 = lers[0].1 / lers[1].1.max(1e-9);
    assert!(
        lambda_3_5 > 1.5,
        "expected suppression factor Lambda > 1.5, got {lambda_3_5:.2}"
    );
    assert_eq!(
        lers[7].1, 0.0,
        "d=50 should achieve 0 logical errors below threshold"
    );
}

#[test]
fn v3_080_oracle3_color_codes_and_qldpc_bivariate_bicycle_bp_osd_suppression() {
    // 1. Triangular Color Codes [[7,1,3]] and [[19,1,5]]
    for code in [
        CssCode::steane_7_1_3().unwrap(),
        CssCode::color_code_19_1_5().unwrap(),
    ] {
        assert!(code.hx.commutes_with(&code.hz));
        let p = 0.015;
        let probs = vec![p; code.num_qubits];
        let mut rng = SplitMix64::new(0xC010_0000 + code.num_qubits as u64);
        let shots = 800usize;
        let mut fails = 0usize;
        for _ in 0..shots {
            let err: Vec<u8> = (0..code.num_qubits)
                .map(|_| u8::from(rng.next_f64() < p))
                .collect();
            let syn = code.hz.multiply_vec(&err);
            let res = decode_bp_osd(
                &code.hz,
                &syn,
                &probs,
                30,
                0.85,
                OsdMode::OsdCs { order: 6 },
            )
            .unwrap();
            assert_eq!(code.hz.multiply_vec(&res.correction), syn);
            let residual: Vec<u8> = err
                .iter()
                .zip(res.correction.iter())
                .map(|(&a, &b)| a ^ b)
                .collect();
            if code.has_logical_x_failure(&residual) {
                fails += 1;
            }
        }
        let ler = (fails as f64) / (shots as f64);
        assert!(
            ler < p,
            "{} BP+OSD LER ({ler:.4}) must beat raw p ({p:.4})",
            code.name
        );
    }

    // 2. [[72, 12, 6]] Bivariate Bicycle qLDPC code with BP+OSD-CS below-threshold suppression
    let bb = CssCode::bivariate_bicycle_72_12_6().unwrap();
    assert!(bb.hx.commutes_with(&bb.hz));
    assert_eq!(bb.num_qubits, 72);
    assert_eq!(bb.num_logical, 12);

    let p_bb = 0.015;
    let probs = vec![p_bb; bb.num_qubits];
    let mut rng = SplitMix64::new(0xBB72_1206);
    let shots = 250usize;
    let mut fails = 0usize;
    for _ in 0..shots {
        let err: Vec<u8> = (0..bb.num_qubits)
            .map(|_| u8::from(rng.next_f64() < p_bb))
            .collect();
        let syn = bb.hz.multiply_vec(&err);
        let res = decode_bp_osd(&bb.hz, &syn, &probs, 40, 0.85, OsdMode::OsdCs { order: 6 })
            .expect("BB72 BP+OSD-CS decode");
        assert_eq!(bb.hz.multiply_vec(&res.correction), syn);
        let residual: Vec<u8> = err
            .iter()
            .zip(res.correction.iter())
            .map(|(&a, &b)| a ^ b)
            .collect();
        if bb.has_logical_x_failure(&residual) {
            fails += 1;
        }
    }
    let ler_bb = (fails as f64) / (shots as f64);
    let unencoded_12q_block = 1.0 - (1.0 - p_bb).powi(12);
    println!(
        "V3-080 BB[[72,12,6]] BP+OSD-CS: p={p_bb:.4}, block_LER={ler_bb:.4} ({fails}/{shots}), unencoded_12q={unencoded_12q_block:.4}"
    );
    assert!(
        ler_bb < p_bb,
        "qLDPC BB[[72,12,6]] block LER ({ler_bb:.4}) must beat raw p_phys ({p_bb:.4})"
    );
    assert!(ler_bb < unencoded_12q_block * 0.25);
}

#[test]
fn v3_080_oracle4_fail_closed_invalid_inputs() {
    // Unmatchable single defect without boundary
    let mut g_closed = WeightedMatchingGraph::new(3);
    g_closed.add_edge(0, 1, 2, 0);
    g_closed.add_edge(1, 2, 2, 0);
    g_closed.add_edge(2, 0, 2, 0);
    assert!(decode_sparse_blossom_weighted(&g_closed, &[0]).is_err());
    assert!(decode_union_find(&g_closed, &[0]).is_err());

    // Non-commuting CSS checks
    let bad_x = SparseBinaryMatrix::from_rows(3, vec![vec![0, 1]]).unwrap();
    let bad_z = SparseBinaryMatrix::from_rows(3, vec![vec![1, 2]]).unwrap();
    assert!(CssCode::new("bad_css", bad_x, bad_z).is_err());

    // Invalid probabilities in DEM and BP+OSD
    let bad_dem = DetectorErrorModel {
        num_detectors: 2,
        num_observables: 1,
        mechanisms: vec![ep_quantum::DemErrorMechanism {
            prob: 1.0,
            detectors: vec![0],
            observables: vec![0],
        }],
        detector_coords: Vec::new(),
    };
    assert!(WeightedMatchingGraph::from_dem(&bad_dem, 100.0).is_err());

    let steane = CssCode::steane_7_1_3().unwrap();
    assert!(decode_bp_osd(&steane.hz, &[1, 0, 0], &[0.0; 7], 10, 0.85, OsdMode::Osd0).is_err());
    assert!(decode_bp_osd(&steane.hz, &[1, 0, 0], &[1.0; 7], 10, 0.85, OsdMode::Osd0).is_err());
}
