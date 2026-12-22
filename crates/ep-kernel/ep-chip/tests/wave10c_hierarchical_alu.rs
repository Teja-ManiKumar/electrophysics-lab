//! Wave 10C (#184) — Frontier 2 Hierarchical Multi-Bit ALU Physical Silicon Tests.
//! Verifies 2-bit and 4-bit ALUs across multi-row placement, well taps, Met1-Met4
//! routing, hierarchical GDSII round-trip, SKY130A DRC=0, independent golden LVS,
//! RCX, IEEE 1481 SPEF emission, and fail-closed DRC negative control.

use ep_chip::{compile_hierarchical_alu, HierarchicalAluRequest};

#[test]
fn wave10c_2bit_alu_passes_drc_lvs_rcx_spef_and_truth_table() {
    let res = compile_hierarchical_alu(&HierarchicalAluRequest {
        bit_width: 2,
        design_name: Some("alu2".into()),
        inject_drc_defect: false,
    })
    .expect("compile 2-bit ALU");

    assert!(
        res.signoff_pass,
        "DRC={:?} LVS={:?}",
        res.drc.violations, res.lvs.mismatches
    );
    assert!(res.drc.clean);
    assert!(res.lvs.clean);
    assert!(res.gds_round_trip_verified);
    assert_eq!(res.functional_vectors_verified, 128);
    assert_eq!(res.pnr.row_count, 2);
    assert!(res.pnr.tap_cell_count >= 4);
    assert!(res.pnr.via2_count > 0 && res.pnr.via3_count >= 8);
    assert!(res.spef.contains("*SPEF \"IEEE 1481-1998\""));
    assert!(res.spef.contains("*D_NET cout "));
    assert!(res.mapped_verilog.contains("module alu2"));
}

#[test]
fn wave10c_4bit_alu_passes_drc_lvs_met1_to_met4_spef_and_2048_vectors() {
    let res = compile_hierarchical_alu(&HierarchicalAluRequest {
        bit_width: 4,
        design_name: Some("alu4".into()),
        inject_drc_defect: false,
    })
    .expect("compile 4-bit ALU");

    assert!(
        res.signoff_pass,
        "DRC={:?} LVS={:?}",
        res.drc.violations, res.lvs.mismatches
    );
    assert!(res.drc.clean);
    assert!(res.lvs.clean);
    assert_eq!(res.lvs.matched_devices, res.lvs.schematic_devices);
    assert!(
        res.lvs.schematic_devices >= 300,
        "expected >= 300 MOSFETs, got {}",
        res.lvs.schematic_devices
    );
    assert!(res.gds_round_trip_verified);
    assert_eq!(res.functional_vectors_verified, 2_048);
    assert_eq!(res.pnr.row_count, 4);
    assert_eq!(res.pnr.hierarchy_cell_masters, 5); // inv1, nand2, nor2, tap, alu4
    assert!(res.pnr.tap_cell_count >= 12);
    assert!(res.pnr.global_met3_nets >= 7); // op0, op1, op0_n, op1_n, c1, c2, c3
    assert_eq!(res.pnr.met4_power_stripes, 4);
    assert_eq!(res.pnr.via3_count, 16);
    assert!(res.rcx.total_capacitance_ff > 50.0);
    assert!(res.spef.contains("*D_NET c1 "));
    assert!(res.spef.contains("*D_NET c3 "));
    assert!(res.spef.contains("*D_NET y3 "));
}

#[test]
fn wave10c_alu_drc_defect_and_out_of_range_width_fail_closed() {
    let bad = compile_hierarchical_alu(&HierarchicalAluRequest {
        bit_width: 2,
        design_name: Some("alu2_defect".into()),
        inject_drc_defect: true,
    })
    .expect("defect compilation returns report");
    assert!(!bad.drc.clean);
    assert!(!bad.signoff_pass);
    assert!(bad
        .drc
        .violations
        .iter()
        .any(|v| v.rule == "Poly.min_width"));

    assert!(compile_hierarchical_alu(&HierarchicalAluRequest {
        bit_width: 0,
        design_name: None,
        inject_drc_defect: false,
    })
    .is_err());
    assert!(compile_hierarchical_alu(&HierarchicalAluRequest {
        bit_width: 32,
        design_name: None,
        inject_drc_defect: false,
    })
    .is_err());
}
