//! Section 3 (`TODO 3.1.2` & `TODO 3.1.3`):
//! 1. Full 8-bit & 16-bit hierarchical SKY130A ALU top-level physical DRC/LVS/RCX/SPEF
//!    and multi-corner STA (`TT / SS / FF`).
//! 2. Adversarial `lvs.rs` & `rcx.rs` topology audit: floating N-wells, shorted power rails,
//!    complete vs orphaned multi-layer via stacks, and lateral + broadside parasitic coupling caps.

use ep_chip::{
    audit_layout_topology, build_sky130_inv1, compile_hierarchical_alu, extract_layout_netlist,
    extract_rcx, run_lvs, schematic_inv1, HierarchicalAluRequest, LayoutCell, LvsOptions,
    Sky130Layer,
};

#[test]
fn todo_3_1_2_8bit_and_16bit_hierarchical_alu_pass_drc_lvs_rcx_and_multicorner_sta() {
    let alu8 = compile_hierarchical_alu(&HierarchicalAluRequest {
        bit_width: 8,
        design_name: Some("alu8".into()),
        inject_drc_defect: false,
    })
    .expect("compile 8-bit ALU");

    assert!(
        alu8.signoff_pass,
        "alu8 failed signoff: DRC={:?} LVS={:?}",
        alu8.drc.violations, alu8.lvs.mismatches
    );
    assert!(alu8.drc.clean && alu8.lvs.clean && alu8.gds_round_trip_verified);
    assert_eq!(alu8.pnr.row_count, 8);
    assert_eq!(alu8.lvs.matched_devices, alu8.lvs.schematic_devices);
    assert!(alu8.lvs.schematic_devices >= 600);
    assert!(alu8.rcx.total_coupling_cap_ff > 0.0);
    assert!(alu8.sta.monotonic_ff_lt_tt_lt_ss);
    assert!(alu8.sta.ff.worst_arrival_ps < alu8.sta.tt.worst_arrival_ps);
    assert!(alu8.sta.tt.worst_arrival_ps < alu8.sta.ss.worst_arrival_ps);
    assert!(alu8.sta.worst_corner_fmax_mhz > 0.0);
    assert!(alu8.spef.contains("*D_NET y7 "));

    let alu16 = compile_hierarchical_alu(&HierarchicalAluRequest {
        bit_width: 16,
        design_name: Some("alu16".into()),
        inject_drc_defect: false,
    })
    .expect("compile 16-bit ALU");

    assert!(
        alu16.signoff_pass,
        "alu16 failed signoff: DRC={:?} LVS={:?}",
        alu16.drc.violations, alu16.lvs.mismatches
    );
    assert!(alu16.drc.clean && alu16.lvs.clean && alu16.gds_round_trip_verified);
    assert_eq!(alu16.pnr.row_count, 16);
    assert_eq!(alu16.lvs.matched_devices, alu16.lvs.schematic_devices);
    assert!(alu16.lvs.schematic_devices >= 1_200);
    assert!(alu16.sta.monotonic_ff_lt_tt_lt_ss);
    assert!(
        alu16.sta.ss.worst_arrival_ps > alu8.sta.ss.worst_arrival_ps,
        "16-bit ripple carry delay ({:.1} ps) must exceed 8-bit ({:.1} ps)",
        alu16.sta.ss.worst_arrival_ps,
        alu8.sta.ss.worst_arrival_ps
    );
    assert!(alu16.spef.contains("*D_NET y15 "));
}

#[test]
fn todo_3_1_3_lvs_and_topology_audit_catch_floating_wells_shorted_rails_and_orphaned_vias() {
    // 1. Floating N-well without a contacted Tap
    let mut float_well_cell = build_sky130_inv1(420, 840, 150);
    float_well_cell.add_rect(Sky130Layer::Nwell, 50_000, 50_000, 52_000, 52_000);
    let ext_fw = extract_layout_netlist(&float_well_cell);
    let audit_fw = audit_layout_topology(&float_well_cell, &ext_fw);
    assert!(!audit_fw.clean);
    assert!(
        audit_fw.floating_nwells >= 1,
        "expected floating N-well detection, got {:?}",
        audit_fw
    );

    // 2. Shorted VDD-to-VSS power rails (bridging Li1 + Met1 between VDD and VSS labels)
    let mut shorted_cell = build_sky130_inv1(420, 840, 150);
    let vss_lbl = shorted_cell
        .labels
        .iter()
        .find(|l| l.text == "VSS")
        .expect("VSS label")
        .clone();
    let vdd_lbl = shorted_cell
        .labels
        .iter()
        .find(|l| l.text == "VDD")
        .expect("VDD label")
        .clone();
    let sx = vss_lbl.x_nm.min(vdd_lbl.x_nm);
    let ex = vss_lbl.x_nm.max(vdd_lbl.x_nm);
    let sy0 = vss_lbl.y_nm.min(vdd_lbl.y_nm);
    let sy1 = vss_lbl.y_nm.max(vdd_lbl.y_nm);
    for layer in [Sky130Layer::Li1, Sky130Layer::Met1] {
        shorted_cell.add_rect(layer, sx - 100, sy0 - 100, sx + 100, sy1 + 100);
        if sx != ex {
            shorted_cell.add_rect(
                layer,
                sx - 100,
                vdd_lbl.y_nm - 100,
                ex + 100,
                vdd_lbl.y_nm + 100,
            );
            shorted_cell.add_rect(
                layer,
                sx - 100,
                vss_lbl.y_nm - 100,
                ex + 100,
                vss_lbl.y_nm + 100,
            );
        }
    }
    let ext_short = extract_layout_netlist(&shorted_cell);
    let audit_short = audit_layout_topology(&shorted_cell, &ext_short);
    assert!(
        audit_short.shorted_power_rails,
        "must flag shorted VDD/VSS rails"
    );
    assert!(!audit_short.clean);

    let lvs_short = run_lvs(
        &schematic_inv1(420, 840, 150),
        &ext_short,
        LvsOptions::default(),
    );
    assert!(!lvs_short.clean, "LVS must fail on shorted VDD/VSS rails");
    assert!(
        lvs_short
            .mismatches
            .iter()
            .any(|m| m.contains("shorted net labels")),
        "expected explicit shorted net labels mismatch, got {:?}",
        lvs_short.mismatches
    );

    // 3. Multi-layer via stack: complete Met1->Via1->Met2->Via2->Met3->Via3->Met4 vs orphaned Via2
    let mut stack_cell = LayoutCell::new("via_stack_audit");
    stack_cell.add_rect(Sky130Layer::Met1, 0, 0, 1_000, 400);
    stack_cell.add_rect(Sky130Layer::Via1, 400, 125, 550, 275);
    stack_cell.add_rect(Sky130Layer::Met2, 300, 0, 700, 400);
    stack_cell.add_rect(Sky130Layer::Via2, 400, 100, 600, 300);
    stack_cell.add_rect(Sky130Layer::Met3, 300, 0, 700, 400);
    stack_cell.add_rect(Sky130Layer::Via3, 400, 100, 600, 300);
    stack_cell.add_rect(Sky130Layer::Met4, 0, 0, 2_000, 400);
    stack_cell.add_label(Sky130Layer::Met1Label, 100, 200, "STACK_NET");

    let ext_stack = extract_layout_netlist(&stack_cell);
    let audit_stack = audit_layout_topology(&stack_cell, &ext_stack);
    assert!(
        audit_stack.clean,
        "clean via stack flagged: {:?}",
        audit_stack.findings
    );
    let rcx_stack = extract_rcx(&ext_stack);
    let p = &rcx_stack.nets["STACK_NET"];
    assert_eq!((p.via1_cuts, p.via2_cuts, p.via3_cuts), (1, 1, 1));
    assert!(
        p.resistance_ohm > 4.5 + 3.41 + 3.41,
        "via stack resistance must include Via1+Via2+Via3, got {:.2} Ohm",
        p.resistance_ohm
    );

    // Inject an orphaned Via2 with no Met3 landing pad above it
    stack_cell.add_rect(Sky130Layer::Via2, 800, 100, 950, 250);
    let ext_orph = extract_layout_netlist(&stack_cell);
    let audit_orph = audit_layout_topology(&stack_cell, &ext_orph);
    assert!(!audit_orph.clean);
    assert_eq!(audit_orph.orphaned_vias, 1);
}

#[test]
fn todo_3_1_3_rcx_extracts_lateral_and_broadside_parasitic_coupling_caps() {
    let mut cell = LayoutCell::new("coupling_cap_test");
    // Two parallel 20 um Met1 wires separated by 200 nm gap (strong lateral coupling)
    cell.add_rect(Sky130Layer::Met1, 0, 0, 20_000, 300);
    cell.add_rect(Sky130Layer::Met1, 0, 500, 20_000, 800);
    // Broadside overlapping Met2 wire directly over NET_A (20 um x 300 nm overlap)
    cell.add_rect(Sky130Layer::Met2, 0, 0, 20_000, 300);
    cell.add_label(Sky130Layer::Met1Label, 1_000, 150, "NET_A");
    cell.add_label(Sky130Layer::Met1Label, 1_000, 650, "NET_B");
    cell.add_label(Sky130Layer::Met2, 1_000, 150, "NET_C");

    let ext = extract_layout_netlist(&cell);
    let rcx = extract_rcx(&ext);

    assert!(
        rcx.total_coupling_cap_ff > 1.0,
        "expected >1 fF coupling, got {}",
        rcx.total_coupling_cap_ff
    );
    let lat = rcx
        .coupling_caps
        .iter()
        .find(|c| c.layer_pair == "MET1-MET1" && c.net_a == "NET_A" && c.net_b == "NET_B")
        .expect("lateral MET1-MET1 coupling cap missing");
    assert!(
        lat.cap_ff > 1.0 && lat.cap_ff < 5.0,
        "lateral C_c={:.3} fF",
        lat.cap_ff
    );

    let broad = rcx
        .coupling_caps
        .iter()
        .find(|c| c.layer_pair == "MET1-MET2" && c.net_a == "NET_A" && c.net_b == "NET_C")
        .expect("broadside MET1-MET2 coupling cap missing");
    assert!(
        broad.cap_ff > 0.5 && broad.cap_ff < 2.0,
        "broadside C_c={:.3} fF",
        broad.cap_ff
    );

    assert!(rcx.nets["NET_A"].coupling_cap_ff >= lat.cap_ff + broad.cap_ff - 1e-9);
    assert!(rcx.nets["NET_A"].total_cap_ff > rcx.nets["NET_A"].wire_cap_ff);
}
