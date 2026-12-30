//! TODO V3-047 — Cross-domain verification (`ep_logic::timing::parse_spef`,
//! `ep_em` 3D electrostatic crossing calibration, and Live IPC `rcxExtract`).

use ep_chip::foundry_rules::Sky130FoundryRulePack;
use ep_chip::layout::{LayoutCell, Sky130Layer};
use ep_chip::lvs::extract_layout_netlist;
use ep_chip::rcx::{
    export_spef_25d, extract_rcx_25d, ElectrostaticCrossingCalibration, RcxCorner, SpefPinConn,
};
use ep_em::{build_snapped_axis, extract_maxwell_capacitance_3d, BoundaryKind, Grid3D};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use ep_logic::timing::parse_spef;
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[test]
fn v3_047_oracle4_spef_parses_in_ep_logic_and_em3d_crossing_calibration() {
    let rules = Sky130FoundryRulePack::load_verified_default().expect("load SKY130A rules");
    let mut cell = LayoutCell::new("crossing_coupon");
    // Orthogonal Met2 / Met3 crossing: 1 um x 1 um overlap, SiO2 er = 3.9, ILD = 0.42 um.
    cell.add_rect(Sky130Layer::Met2, 0, 1_500, 4_000, 2_500);
    cell.add_label(Sky130Layer::Met2, 500, 2_000, "BOT_M2");
    cell.add_rect(Sky130Layer::Met3, 1_500, 0, 2_500, 4_000);
    cell.add_label(Sky130Layer::Met3, 2_000, 500, "TOP_M3");

    // 1. Solve real 3D electrostatic Laplace problem in `ep-em` for the crossing geometry.
    let xs = build_snapped_axis(vec![0.0, 1.5e-6, 2.5e-6, 4.0e-6], 0.5e-6, 9);
    let ys = build_snapped_axis(vec![0.0, 1.5e-6, 2.5e-6, 4.0e-6], 0.5e-6, 9);
    let zs = build_snapped_axis(vec![0.0, 0.5e-6, 0.92e-6, 2.0e-6], 0.25e-6, 9);
    let (nx, ny, nz) = (xs.len(), ys.len(), zs.len());
    let cell_er = vec![3.9; (nx - 1) * (ny - 1) * (nz - 1)];
    let mut node_cond = vec![-1i32; nx * ny * nz];
    for (k, &z) in zs.iter().enumerate() {
        for (j, &y) in ys.iter().enumerate() {
            for (i, &x) in xs.iter().enumerate() {
                let idx = (k * ny + j) * nx + i;
                if k == 0 || k == nz - 1 {
                    node_cond[idx] = 0; // ground boundary
                } else if (z - 0.5e-6).abs() < 1e-8 && (1.5e-6..=2.5e-6).contains(&y) {
                    node_cond[idx] = 1; // BOT_M2
                } else if (z - 0.92e-6).abs() < 1e-8 && (1.5e-6..=2.5e-6).contains(&x) {
                    node_cond[idx] = 2; // TOP_M3
                }
            }
        }
    }
    let grid = Grid3D {
        xs,
        ys,
        zs,
        cell_er,
        node_cond,
        outer_bc: BoundaryKind::DirichletGround,
    };
    let em_rep = extract_maxwell_capacitance_3d(&grid).expect("3D EM solve");
    let c_mutual_em_ff = (-em_rep.cap_matrix_ff[0][1]).max(1e-6);

    let ext = extract_layout_netlist(&cell);
    let uncal = extract_rcx_25d(&ext, RcxCorner::Nom, &rules, None).expect("uncal RCX");
    let c_mutual_raw = uncal
        .coupling_caps
        .iter()
        .map(|c| c.cap_ff)
        .sum::<f64>()
        .max(1e-6);
    let scale = (c_mutual_em_ff / c_mutual_raw).clamp(0.2, 5.0);
    let cal = ElectrostaticCrossingCalibration {
        overlap_scale: scale,
        fringe_scale: 1.0,
        lateral_scale: 1.0,
        reference_cap_ff: c_mutual_em_ff,
        note: "ep-em 3D FVM crossing calibration".into(),
    };
    let cal_rcx = extract_rcx_25d(&ext, RcxCorner::Nom, &rules, Some(&cal)).expect("cal RCX");
    assert!(cal_rcx.total_coupling_cap_ff > 0.0);

    // 2. Verify emitted IEEE 1481-2009 SPEF parses cleanly through `ep_logic::timing::parse_spef`.
    let ports = vec![("BOT_M2".into(), 'I'), ("TOP_M3".into(), 'O')];
    let mut conns = BTreeMap::new();
    conns.insert(
        "BOT_M2".into(),
        vec![
            SpefPinConn {
                is_port: true,
                name: "BOT_M2".into(),
                dir: 'I',
            },
            SpefPinConn {
                is_port: false,
                name: "U1:A".into(),
                dir: 'I',
            },
        ],
    );
    conns.insert(
        "TOP_M3".into(),
        vec![
            SpefPinConn {
                is_port: true,
                name: "TOP_M3".into(),
                dir: 'O',
            },
            SpefPinConn {
                is_port: false,
                name: "U1:Y".into(),
                dir: 'O',
            },
        ],
    );
    let spef = export_spef_25d("crossing_coupon", &ports, &conns, &cal_rcx, true);
    let db = parse_spef(&spef).expect("ep_logic parse_spef must succeed with zero errors");
    assert_eq!(db.design.as_deref(), Some("crossing_coupon"));
    assert_eq!(db.nets.len(), 2);
    assert!(db.nets["BOT_M2"]
        .caps
        .iter()
        .any(|c| c.node_b.is_some() && c.cap_pf > 0.0));
    println!(
        "V3-047 Oracle4: em3d_c_mutual={c_mutual_em_ff:.4} fF raw_c={c_mutual_raw:.4} fF scale={scale:.3} spef_nets={}",
        db.nets.len()
    );
}

#[test]
fn v3_047_live_ipc_rcx_extract_and_fail_closed() {
    let req = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-047-rcx",
        "workspaceId": "silicon",
        "payload": {
            "kind": "rcxExtract",
            "preset": "sky130a_5metal_coupon",
            "corner": "max"
        }
    });
    let resp: Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert!(resp["data"]["totalCapacitanceFf"].as_f64().unwrap() > 0.0);
    assert!(resp["data"]["spef"]
        .as_str()
        .unwrap()
        .contains("*SPEF \"IEEE 1481-2009\""));
    assert!(resp["data"]["pexSpice"]
        .as_str()
        .unwrap()
        .contains("C_gnd_"));

    // Invalid corner fails closed.
    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-047-bad",
        "workspaceId": "silicon",
        "payload": {
            "kind": "rcxExtract",
            "preset": "sky130a_5metal_coupon",
            "corner": "bogus_corner"
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
