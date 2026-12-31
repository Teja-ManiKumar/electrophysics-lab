//! TODO V3-081 — Circuit-Level Distance Verifier, Hook-Error Detection &
//! Litinski PPR/PPM Lattice-Surgery Compiler Oracles.

use ep_quantum::{
    build_surface_hook_check_dem, compile_lattice_surgery_schedule, compile_to_ppr_ppm,
    export_spacetime_qec_scene, verify_graphlike_distance, verify_hypergraph_distance,
    HypergraphDistanceProblem, LogicalCircuitGate,
};

#[test]
fn v3_081_oracle1_valid_vs_broken_hook_error_surface_distance_d3_and_d5() {
    for d in [3usize, 5usize] {
        let (_c_ok, dem_ok) = build_surface_hook_check_dem(d, d, false).unwrap();
        let rep_ok = verify_graphlike_distance(&dem_ok, 0, d).unwrap();
        println!(
            "V3-081 d={d} valid N/Z: d_eff={}, hook={}, admitted={}",
            rep_ok.effective_distance, rep_ok.hook_error_detected, rep_ok.admitted
        );
        assert_eq!(rep_ok.effective_distance, d);
        assert!(!rep_ok.hook_error_detected);
        assert!(rep_ok.admitted);

        let (_c_bad, dem_bad) = build_surface_hook_check_dem(d, d, true).unwrap();
        let rep_bad = verify_graphlike_distance(&dem_bad, 0, d).unwrap();
        println!(
            "V3-081 d={d} broken hook: d_eff={}, hook={}, admitted={}, chain_xyz={:?}",
            rep_bad.effective_distance,
            rep_bad.hook_error_detected,
            rep_bad.admitted,
            rep_bad.shortest_coords_xyz
        );
        assert_eq!(rep_bad.effective_distance, d - 1);
        assert!(rep_bad.hook_error_detected);
        assert!(!rep_bad.admitted);
        assert!(rep_bad.refusal_reason.is_some());
        assert_eq!(rep_bad.shortest_coords_xyz.len(), d - 1);
    }
}

#[test]
fn v3_081_oracle2_cnot_plus_t_injection_lattice_surgery_and_spacetime_scene() {
    let gates = vec![
        LogicalCircuitGate::H { qubit: 0 },
        LogicalCircuitGate::Cnot {
            control: 0,
            target: 1,
        },
        LogicalCircuitGate::T { qubit: 1 },
        LogicalCircuitGate::T { qubit: 1 }, // fuses with previous T into S!
        LogicalCircuitGate::T { qubit: 0 },
        LogicalCircuitGate::Cnot {
            control: 1,
            target: 0,
        },
        LogicalCircuitGate::MeasureZ { qubit: 0 },
        LogicalCircuitGate::MeasureZ { qubit: 1 },
    ];
    let ppr = compile_to_ppr_ppm(2, &gates).unwrap();
    assert!(ppr.zx_fusions_applied >= 1);
    assert_eq!(ppr.t_count, 1);

    let sched = compile_lattice_surgery_schedule(2, 5, &gates).unwrap();
    println!(
        "V3-081 lattice surgery: Q_patches={}, T_cycles={}, V={}, V/d^3={:.2}, flow_ok={}",
        sched.q_patches,
        sched.t_cycles,
        sched.spacetime_volume_patch_cycles,
        sched.spacetime_volume_d3_blocks,
        sched.stabilizer_flow_valid
    );
    assert!(sched.stabilizer_flow_valid);
    assert_eq!(sched.routing_collisions, 0);
    assert_eq!(
        sched.spacetime_volume_patch_cycles,
        sched.q_patches * sched.t_cycles
    );
    assert!(sched.spacetime_volume_patch_cycles > 0);
    assert!(sched.steps.iter().all(|s| s.stabilizer_flow_ok));

    // Export 3D SpacetimeQecScene for broken d=3 hook error
    let (_circ, dem) = build_surface_hook_check_dem(3, 3, true).unwrap();
    let dist_rep = verify_graphlike_distance(&dem, 0, 3).unwrap();
    let lit: Vec<usize> = dist_rep
        .shortest_mechanism_indices
        .iter()
        .flat_map(|&mi| dem.mechanisms[mi].detectors.iter().copied())
        .collect();
    let scene = export_spacetime_qec_scene(
        "surface_d3_hook",
        3,
        3,
        &dem,
        &lit,
        &dist_rep.shortest_mechanism_indices,
    )
    .unwrap();
    assert!(scene.hook_error_detected);
    assert_eq!(scene.effective_distance, 2);
    assert!(!scene.detectors.is_empty());
    assert!(!scene.error_edges.is_empty());
    assert!(scene.error_edges.iter().any(|e| e.is_hook_error));
    assert!(!scene.slices.is_empty());
}

#[test]
fn v3_081_oracle3_hypergraph_distance_and_fail_closed_validation() {
    let prob = HypergraphDistanceProblem {
        num_detectors: 4,
        mech_detectors: vec![
            vec![0, 1, 2],
            vec![1, 2, 3],
            vec![0, 3],
            vec![0, 1],
            vec![2, 3],
        ],
        mech_flips_obs: vec![true, false, false, false, true],
    };
    let rep = verify_hypergraph_distance(&prob, 3, 5).unwrap();
    // {0=[0,1,2], 1=[1,2,3], 2=[0,3]} has syn=0 and flips obs -> exact weight 3!
    assert_eq!(rep.effective_distance, 3);
    assert!(rep.admitted);

    // Fail-closed invalid distance / even distance
    let (_, dem) = build_surface_hook_check_dem(3, 2, false).unwrap();
    assert!(verify_graphlike_distance(&dem, 0, 0).is_err());
    assert!(verify_hypergraph_distance(&prob, 0, 5).is_err());
    assert!(compile_lattice_surgery_schedule(2, 4, &[]).is_err());
    assert!(build_surface_hook_check_dem(4, 2, false).is_err());
}
