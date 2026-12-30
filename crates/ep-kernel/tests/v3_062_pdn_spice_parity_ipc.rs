//! TODO V3-062 — `< 1%` Full SPICE Mesh DC IR-Drop Parity (`ep_circuit::solve_dc_batch`)
//! and Live IPC `pcbPdnOptimize` Verification.

use ep_circuit::{solve_dc_batch, SolveOptions};
use ep_kernel::dispatch_json;
use ep_pcb::{
    export_plane_ir_spice_netlist, extract_perforated_plane_mesh, solve_plane_ir_drop, CopperLayer,
    CopperPour, PlaneCurrentSink, PlaneIrProblem, PlaneViaTap,
};
use serde_json::json;

#[test]
fn v3_062_oracle3_spice_mesh_parity_and_live_ipc() {
    let pour = CopperPour::ground_plane("PWR_VDD", CopperLayer::In1Cu, 24.0, 16.0, 0.0);
    let mesh = extract_perforated_plane_mesh(
        &pour,
        10,
        8,
        35.0,
        35.0,
        &[(12.0, 5.0, 2.0), (12.0, 11.0, 2.0)],
    )
    .expect("extract perforated mesh");

    let prob = PlaneIrProblem {
        v_vrm_v: 1.8,
        planes: vec![mesh],
        vrm_taps: vec![
            PlaneViaTap {
                plane_idx: 0,
                gx: 0,
                gy: 2,
                r_via_ohm: 0.002,
            },
            PlaneViaTap {
                plane_idx: 0,
                gx: 0,
                gy: 5,
                r_via_ohm: 0.002,
            },
        ],
        sinks: vec![
            PlaneCurrentSink {
                name: "CPU".into(),
                plane_idx: 0,
                gx: 8,
                gy: 2,
                current_a: 2.5,
            },
            PlaneCurrentSink {
                name: "GPU".into(),
                plane_idx: 0,
                gx: 8,
                gy: 6,
                current_a: 1.8,
            },
        ],
        inter_plane_vias: Vec::new(),
    };

    let fvm_rep = solve_plane_ir_drop(&prob).expect("sparse LU plane solve");
    let (nl, sink_nodes) = export_plane_ir_spice_netlist(&prob).expect("export SPICE mesh");
    let (spice_res, _) = solve_dc_batch(&nl, &SolveOptions::default()).expect("solve_dc_batch");
    assert!(spice_res.converged);

    let mut max_rel_err_pct = 0.0_f64;
    for (idx, (_name, v_fvm)) in fvm_rep.sink_voltages_v.iter().enumerate() {
        let ni = nl.node_index(&sink_nodes[idx]).unwrap();
        let v_sp = spice_res.node_voltages[ni];
        let rel_pct = ((v_fvm - v_sp).abs() / v_sp.max(1e-9)) * 100.0;
        max_rel_err_pct = max_rel_err_pct.max(rel_pct);
    }
    let spice_min = sink_nodes
        .iter()
        .map(|sn| spice_res.node_voltages[nl.node_index(sn).unwrap()])
        .fold(f64::INFINITY, f64::min);
    let spice_drop = prob.v_vrm_v - spice_min;
    let drop_err_pct = ((fvm_rep.max_ir_drop_v - spice_drop).abs() / spice_drop.max(1e-9)) * 100.0;

    println!(
        "V3-062 O3: FVM_drop={:.6}V SPICE_drop={:.6}V drop_err={drop_err_pct:.6}% node_err={max_rel_err_pct:.6}% kcl={:.2e}",
        fvm_rep.max_ir_drop_v, spice_drop, fvm_rep.kcl_rel_err
    );
    assert!(
        max_rel_err_pct < 1.0,
        "nodal voltage parity {max_rel_err_pct:.4}% >= 1%"
    );
    assert!(
        drop_err_pct < 1.0,
        "IR-drop parity {drop_err_pct:.4}% >= 1%"
    );

    // Live IPC nominal + fail-closed invalid Vdd <= 0.
    let ok_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_062_nom",
        "workspaceId": "board",
        "payload": {
            "kind": "pcbPdnOptimize"
        }
    });
    let resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&ok_req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert_eq!(resp["data"]["convergedBelowTarget"], true, "resp={resp}");

    let bad_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_062_bad",
        "workspaceId": "board",
        "payload": {
            "kind": "pcbPdnOptimize",
            "config": {
                "vddV": -1.0,
                "rippleFrac": 0.05,
                "iTransientA": 1.0,
                "vrmROhm": 0.02,
                "vrmLH": 5e-9,
                "planeCapF": 1e-9,
                "planeSpreadLH": 0.1e-9,
                "planeTanDelta": 0.02,
                "fMinHz": 1000.0,
                "fMaxHz": 100000000.0,
                "nPoints": 50
            }
        }
    });
    let bad_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_req.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
