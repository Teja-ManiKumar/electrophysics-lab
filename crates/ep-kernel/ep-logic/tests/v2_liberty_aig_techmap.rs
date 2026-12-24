//! TODO V2-2.2 — Fail-Closed Liberty `.lib` NLDM Parser & AIG Cut-Based SKY130A Techmapper Tests.

use ep_logic::{
    compile_verilog_to_rtl_ir, parse_liberty, simulate_mapped_netlist, simulate_rtl_ir,
    sky130a_hd_builtin_liberty, techmap_preset_verilog, techmap_verilog, MapObjective,
};
use std::collections::BTreeMap;

#[test]
fn v2_2_2_liberty_parser_evaluates_2d_nldm_luts_and_fails_closed_on_malformed_lib() {
    let lib = sky130a_hd_builtin_liberty();
    assert!(
        lib.cells.len() >= 22,
        "expected >= 22 SKY130A HD cells, got {}",
        lib.cells.len()
    );
    let nand2 = lib.cells.get("sky130_fd_sc_hd__nand2_1").unwrap();
    let (d_fast, tr_fast, p_fast) = nand2.eval_arc("A", 0.02, 0.002).unwrap();
    let (d_mid, tr_mid, p_mid) = nand2.eval_arc("A", 0.15, 0.020).unwrap();
    let (d_slow, tr_slow, p_slow) = nand2.eval_arc("A", 0.60, 0.100).unwrap();
    assert!(d_fast < d_mid && d_mid < d_slow);
    assert!(tr_fast < tr_mid && tr_mid < tr_slow);
    assert!(p_fast < p_mid && p_mid < p_slow);

    // Bilinear midpoint interpolation accuracy check
    let (d_half, _, _) = nand2.eval_arc("A", 0.085, 0.011).unwrap();
    assert!(d_half > d_fast && d_half < d_mid);

    // Fail-closed: non-monotonic LUT axis
    let bad_axis = r#"library (bad) {
        lu_table_template (t) { index_1 ("0.5, 0.1"); index_2 ("0.01, 0.02"); }
        cell (inv) {
            area : 2.0;
            pin (A) { direction : input; capacitance : 0.002; }
            pin (Y) {
                direction : output; function : "!A";
                timing () { related_pin : "A"; cell_rise (t) { values ("0.1, 0.2", "0.3, 0.4"); } }
            }
        }
    }"#;
    assert!(parse_liberty(bad_axis).is_err());

    // Fail-closed: LUT row/col dimension mismatch
    let bad_dim = r#"library (bad2) {
        lu_table_template (t) { index_1 ("0.1, 0.5"); index_2 ("0.01, 0.02"); }
        cell (inv) {
            area : 2.0;
            pin (A) { direction : input; capacitance : 0.002; }
            pin (Y) {
                direction : output; function : "!A";
                timing () { related_pin : "A"; cell_rise (t) { values ("0.1, 0.2, 0.3", "0.3, 0.4"); } }
            }
        }
    }"#;
    assert!(parse_liberty(bad_dim).is_err());

    // Fail-closed: negative area
    let bad_area = r#"library (bad3) {
        cell (inv) { area : -1.0; pin (A) { direction : input; } pin (Y) { direction : output; function : "!A"; } }
    }"#;
    assert!(parse_liberty(bad_area).is_err());
}

#[test]
fn v2_2_2_aig_techmapper_scales_past_96_cell_limit_on_8x8_multiplier_with_exact_equivalence() {
    let lib = sky130a_hd_builtin_liberty();
    let src = techmap_preset_verilog("mul8x8").unwrap();
    let (rtl, _) = compile_verilog_to_rtl_ir(src).unwrap();

    let mapped_delay = techmap_verilog(src, Some(&lib), MapObjective::MinDelay).unwrap();
    let mapped_area = techmap_verilog(src, Some(&lib), MapObjective::MinArea).unwrap();

    // Must exceed the old 96-cell limit cleanly (8x8 multiplier maps to 200-500 SKY130A cells)
    assert!(
        mapped_delay.total_cells > 150,
        "expected >150 SKY130A cells for 8x8 multiplier, got {}",
        mapped_delay.total_cells
    );
    assert!(mapped_delay.total_area_um2 > 500.0);
    assert!(mapped_delay.critical_path_ns > 0.2 && mapped_delay.critical_path_ns < 50.0);
    assert!(mapped_delay.leakage_power_nw > 0.0 && mapped_delay.dynamic_internal_power_pj > 0.0);

    // Must utilize complex SKY130A multi-input cells (XOR2 / AOI / OAI / NAND / NOR)
    let complex_used = mapped_delay.cell_histogram.keys().any(|k| {
        k.contains("xor2") || k.contains("xnor2") || k.contains("a21") || k.contains("o21")
    });
    assert!(
        complex_used,
        "expected complex SKY130A standard cells in histogram: {:?}",
        mapped_delay.cell_histogram
    );

    // Verify bit-exact equivalence between RTL IR and both mapped netlists across 36 pairs
    let mut vecs = Vec::new();
    for a in [0u64, 1, 7, 15, 85, 255] {
        for b in [0u64, 1, 9, 42, 170, 255] {
            let mut m = BTreeMap::new();
            m.insert("a".into(), a);
            m.insert("b".into(), b);
            vecs.push(m);
        }
    }
    let rtl_out = simulate_rtl_ir(&rtl, &vecs).unwrap();
    let delay_out = simulate_mapped_netlist(&mapped_delay, &lib, &vecs).unwrap();
    let area_out = simulate_mapped_netlist(&mapped_area, &lib, &vecs).unwrap();
    assert_eq!(
        rtl_out, delay_out,
        "MinDelay mapped 8x8 multiplier mismatch"
    );
    assert_eq!(rtl_out, area_out, "MinArea mapped 8x8 multiplier mismatch");
    for (v, snap) in vecs.iter().zip(delay_out.iter()) {
        assert_eq!(snap["p"], (v["a"] * v["b"]) & 0xFFFF);
    }
}

#[test]
fn v2_2_2_sequential_fsm_and_barrel_shifter_map_to_sky130_dffs_and_match_cycle_for_cycle() {
    let lib = sky130a_hd_builtin_liberty();

    // 1. Sequential FSM with async reset -> maps to sky130_fd_sc_hd__dfrtp_1
    let fsm_src = techmap_preset_verilog("fsm_controller").unwrap();
    let (fsm_rtl, _) = compile_verilog_to_rtl_ir(fsm_src).unwrap();
    let fsm_mapped = techmap_verilog(fsm_src, Some(&lib), MapObjective::MinDelay).unwrap();
    assert_eq!(fsm_mapped.sequential_cells, 2);
    assert!(fsm_mapped
        .cell_histogram
        .contains_key("sky130_fd_sc_hd__dfrtp_1"));

    let cyc = |rst: u64, start: u64, done: u64| {
        let mut m = BTreeMap::new();
        m.insert("rst".into(), rst);
        m.insert("start".into(), start);
        m.insert("done".into(), done);
        m
    };
    let trace = vec![
        cyc(1, 0, 0),
        cyc(0, 1, 0),
        cyc(0, 0, 0),
        cyc(0, 0, 1),
        cyc(0, 0, 0),
        cyc(0, 0, 0),
    ];
    let rtl_hist = simulate_rtl_ir(&fsm_rtl, &trace).unwrap();
    let gate_hist = simulate_mapped_netlist(&fsm_mapped, &lib, &trace).unwrap();
    assert_eq!(
        rtl_hist, gate_hist,
        "mapped SKY130A FSM must match RTL cycle-for-cycle"
    );

    // 2. 8-bit bidirectional barrel shifter
    let bs_src = techmap_preset_verilog("barrel_shifter8").unwrap();
    let (bs_rtl, _) = compile_verilog_to_rtl_ir(bs_src).unwrap();
    let bs_mapped = techmap_verilog(bs_src, Some(&lib), MapObjective::MinDelay).unwrap();
    let mut bs_vecs = Vec::new();
    for data in [0x01u64, 0xA5, 0xF0, 0x3C] {
        for shamt in 0u64..8 {
            for dir in [0u64, 1] {
                let mut m = BTreeMap::new();
                m.insert("data_in".into(), data);
                m.insert("shamt".into(), shamt);
                m.insert("dir_left".into(), dir);
                bs_vecs.push(m);
            }
        }
    }
    let bs_rtl_out = simulate_rtl_ir(&bs_rtl, &bs_vecs).unwrap();
    let bs_gate_out = simulate_mapped_netlist(&bs_mapped, &lib, &bs_vecs).unwrap();
    assert_eq!(bs_rtl_out, bs_gate_out);
}
