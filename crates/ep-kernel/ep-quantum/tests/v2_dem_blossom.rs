//! TODO V2-5.3 — General Circuit-to-DEM Compiler & Clean-Room Sparse Blossom MWPM Tests.

use ep_quantum::{
    benchmark_dem_with_sparse_blossom, build_surface_memory_circuit, compile_circuit_to_dem,
    export_dem_text, parse_clifford_circuit, parse_dem_text, run_qec_dem_preset, MatchingGraph,
    QecDemPresetReport, RadixHeap, SparseBlossomDecoder, SplitMix64,
};

/// Exhaustive brute-force MWPM oracle over small defect sets (n_defects <= 8) using
/// Dijkstra all-pairs distances on `g`, to prove exact optimality of Sparse Blossom.
fn brute_force_mwpm_weight(g: &MatchingGraph, defects: &[usize]) -> i64 {
    let m = defects.len();
    let n = g.num_nodes;
    let mut dist = vec![vec![i64::MAX / 4; n]; m];
    let mut bnd = vec![i64::MAX / 4; m];

    for (i, &src) in defects.iter().enumerate() {
        let mut h = RadixHeap::new();
        dist[i][src] = 0;
        h.push(0, src);
        while let Some((d_u64, u)) = h.pop() {
            let d = d_u64 as i64;
            if d > dist[i][u] {
                continue;
            }
            if let Some((bw, _)) = g.boundary[u] {
                bnd[i] = bnd[i].min(d + bw / 2);
            }
            for e in &g.adj[u] {
                let nd = d + e.weight / 2;
                if nd < dist[i][e.to] {
                    dist[i][e.to] = nd;
                    h.push(nd as u64, e.to);
                }
            }
        }
    }

    fn dfs(
        mask: usize,
        m: usize,
        defects: &[usize],
        dist: &[Vec<i64>],
        bnd: &[i64],
        memo: &mut [i64],
    ) -> i64 {
        if mask == 0 {
            return 0;
        }
        if memo[mask] >= 0 {
            return memo[mask];
        }
        let i = mask.trailing_zeros() as usize;
        let rest = mask ^ (1 << i);
        let mut best = i64::MAX / 4;
        if bnd[i] < i64::MAX / 8 {
            best = best.min(bnd[i] + dfs(rest, m, defects, dist, bnd, memo));
        }
        for j in (i + 1)..m {
            if (rest & (1 << j)) != 0 {
                let w = dist[i][defects[j]];
                if w < i64::MAX / 8 {
                    best = best.min(w + dfs(rest ^ (1 << j), m, defects, dist, bnd, memo));
                }
            }
        }
        memo[mask] = best;
        best
    }

    let mut memo = vec![-1i64; 1 << m];
    dfs((1 << m) - 1, m, defects, &dist, &bnd, &mut memo)
}

#[test]
fn v2_5_3_clifford_circuit_parser_reverse_pauli_frame_compiler_and_dem_roundtrip() {
    // General Clifford circuit exercising H, S, CX, CZ, MR, X/Z/DEPOLARIZE2, REPEAT, DETECTOR, OBSERVABLE
    let src = r#"
        # 3-qubit repetition + Hadamard/CZ phase check
        R 0 1 2 3 4
        REPEAT 2 {
            X_ERROR(0.01) 0 1 2
            CX 0 3 1 3 1 4 2 4
            X_ERROR(0.02) 3 4
            MR 3 4
            DETECTOR(0, 0) rec[-2]
            DETECTOR(1, 0) rec[-1]
        }
        # Test H conjugation: Z_ERROR before H becomes X_ERROR before M
        H 0
        Z_ERROR(0.03) 0
        H 0
        M 0 1 2
        DETECTOR(0, 2) rec[-3] rec[-2] rec[-5]
        DETECTOR(1, 2) rec[-2] rec[-1] rec[-4]
        OBSERVABLE_INCLUDE(0) rec[-3]
    "#;
    let circ = parse_clifford_circuit(src).expect("parse clifford circuit");
    let dem = compile_circuit_to_dem(&circ).expect("compile to dem");
    assert_eq!(dem.num_detectors, 6);
    assert_eq!(dem.num_observables, 1);
    assert!(dem.mechanisms.len() >= 6);

    // Z_ERROR(0.03) conjugated by H..H acts as X_ERROR(0.03) on qubit 0 before final M -> fires D4 and L0
    let has_d4_l0 = dem
        .mechanisms
        .iter()
        .any(|m| m.detectors == vec![4] && m.observables == vec![0] && m.prob >= 0.029);
    assert!(
        has_d4_l0,
        "H-conjugated Z_ERROR must produce D4 + L0 mechanism: {:?}",
        dem.mechanisms
    );

    // Lossless .dem export and parse round-trip
    let text = export_dem_text(&dem);
    let parsed = parse_dem_text(&text).expect("parse exported .dem");
    assert_eq!(parsed.num_detectors, dem.num_detectors);
    assert_eq!(parsed.num_observables, dem.num_observables);
    assert_eq!(parsed.mechanisms.len(), dem.mechanisms.len());
    for (a, b) in parsed.mechanisms.iter().zip(dem.mechanisms.iter()) {
        assert_eq!(a.detectors, b.detectors);
        assert_eq!(a.observables, b.observables);
        assert!((a.prob - b.prob).abs() < 1e-10);
    }
}

#[test]
fn v2_5_3_sparse_blossom_matches_exact_mwpm_oracle_on_odd_cycles_expansions_and_random_graphs() {
    // 1. Explicit odd-cycle blossom contraction + boundary detachment graph
    let mut g = MatchingGraph::new(6);
    // Triangle (0, 1, 2) with small internal edges + tail to 3 + tail from 4..5
    g.add_edge(0, 1, 4, 1);
    g.add_edge(1, 2, 4, 0);
    g.add_edge(2, 0, 4, 0);
    g.add_edge(2, 3, 10, 1);
    g.add_edge(0, 4, 12, 0);
    g.add_edge(4, 5, 3, 1);
    g.add_boundary_edge(5, 2, 1);
    g.add_boundary_edge(3, 25, 0);

    let dec = SparseBlossomDecoder::new(g.clone());
    let defects = vec![0, 1, 2, 3, 4, 5];
    let res = dec.decode(&defects).expect("blossom decode");
    let oracle = brute_force_mwpm_weight(&g, &defects);
    assert_eq!(
        res.total_weight, oracle,
        "odd-cycle blossom weight {} != exact oracle {}",
        res.total_weight, oracle
    );
    assert!(
        res.blossoms_formed >= 1,
        "expected >= 1 odd-cycle blossom contraction"
    );

    // 2. 40 seeded random sparse weighted graphs (both even & odd defect counts, with boundaries)
    let mut rng = SplitMix64::new(0x5EED_B105_5011);
    for trial in 0..40 {
        let n = 14usize;
        let mut rg = MatchingGraph::new(n);
        for u in 0..n {
            // Connect ring + random chords so graph is rich in odd cycles
            let w_ring = (rng.next_u64() % 12 + 2) as i64;
            rg.add_edge(u, (u + 1) % n, w_ring, (u as u64) & 1);
            let v = (rng.next_u64() as usize) % n;
            if v != u {
                let w_ch = (rng.next_u64() % 18 + 2) as i64;
                rg.add_edge(u, v, w_ch, 1);
            }
            if rng.next_u64().is_multiple_of(3) {
                let wb = (rng.next_u64() % 20 + 3) as i64;
                rg.add_boundary_edge(u, wb, 1);
            }
        }
        // Always ensure boundary reachability on node 0
        rg.add_boundary_edge(0, 15, 0);

        let mut defs = Vec::new();
        for u in 0..n {
            if rng.next_u64().is_multiple_of(2) && defs.len() < 8 {
                defs.push(u);
            }
        }
        let dec_r = SparseBlossomDecoder::new(rg.clone());
        let got = dec_r.decode(&defs).expect("random graph decode");
        let exp = brute_force_mwpm_weight(&rg, &defs);
        assert_eq!(
            got.total_weight, exp,
            "trial {trial} Sparse Blossom weight {} != brute-force oracle {} for defects {:?}",
            got.total_weight, exp, defs
        );
    }
}

#[test]
fn v2_5_3_surface_code_distance_suppression_and_d17_sparse_blossom_scaling() {
    // Below-threshold rotated surface code distance scaling: d=3 vs d=5
    let c3 = build_surface_memory_circuit(3, 3, 0.008, 0.008).unwrap();
    let d3 = compile_circuit_to_dem(&c3).unwrap();
    let r3 = benchmark_dem_with_sparse_blossom("surf_d3", 3, 3, &d3, 600, 77).unwrap();

    let c5 = build_surface_memory_circuit(5, 5, 0.008, 0.008).unwrap();
    let d5 = compile_circuit_to_dem(&c5).unwrap();
    let r5 = benchmark_dem_with_sparse_blossom("surf_d5", 5, 5, &d5, 600, 77).unwrap();

    assert!(
        r5.logical_error_rate <= r3.logical_error_rate + 0.01,
        "d=5 LER ({}) should suppress errors vs d=3 LER ({})",
        r5.logical_error_rate,
        r3.logical_error_rate
    );

    // Distance d = 17 rotated surface code (144 stabilizers x 18 layers = 2,592 spacetime detectors)
    let res17 = run_qec_dem_preset("surface_dem_d17_blossom").unwrap();
    let QecDemPresetReport::Benchmark { report, .. } = res17;
    assert_eq!(report.distance, 17);
    assert_eq!(report.num_detectors, 144 * 18);
    assert!(report.num_mechanisms > 4000);
    assert_eq!(
        report.logical_errors, 0,
        "d=17 below-threshold Sparse Blossom should achieve 0 logical errors in 12 shots"
    );
    // Verify sparse flooder stays strictly local (floods only a tiny fraction of the 2,592 detectors)
    assert!(
        report.mean_flooded_vertices_per_shot < (report.num_detectors as f64) * 0.25,
        "sparse flooder visited {} / {} detectors",
        report.mean_flooded_vertices_per_shot,
        report.num_detectors
    );
}
