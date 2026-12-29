//! TODO V2-2.3 — ASIC Signoff Pipeline, Combinational Hazard Analysis &
//! AIGER / SMT-LIB2 Formal Equivalence Gate Verification on Real Benchmarks.

use ep_logic::{
    analyze_combinational_hazards, asic_signoff_preset_verilog, bitblast_rtl_module,
    compile_verilog_to_rtl_ir, run_asic_signoff_pipeline, simulate_mapped_netlist, simulate_rtl_ir,
    sky130a_hd_builtin_liberty, techmap_aig, verify_formal_equivalence, AsicSignoffConfig,
    FormalEquivStatus, MapObjective, MappedCell, MappedNetlist,
};
use std::collections::BTreeMap;

#[test]
fn v2_2_3_full_asic_signoff_on_multiplier_gcd_fsm_and_barrel_shifter() {
    let lib = sky130a_hd_builtin_liberty();
    let cfg = AsicSignoffConfig {
        clock_period_ns: 15.0,
        ..AsicSignoffConfig::default()
    };

    for preset in ["mul8x8", "gcd8", "fsm_controller", "barrel_shifter8"] {
        let src = asic_signoff_preset_verilog(preset).unwrap();
        let (mapped, rep) =
            run_asic_signoff_pipeline(src, Some(&lib), MapObjective::MinDelay, &cfg)
                .unwrap_or_else(|e| panic!("ASIC signoff failed on {preset}: {e}"));

        assert!(
            rep.signoff_passed,
            "expected signoff_passed=true on {preset}, got cts={:?}, ant={:?}, ir={:?}, feq={:?}",
            rep.cts, rep.antenna, rep.ir_drop, rep.formal_equiv.status
        );
        assert!(rep.formal_equiv.equivalent);
        assert!(rep.formal_equiv.aiger_aag.starts_with("aag "));
        assert!(rep.formal_equiv.aiger_aag.contains("o0 miter"));
        assert!(rep
            .formal_equiv
            .smt2_obligation
            .contains("(set-logic QF_UF)"));
        assert!(rep.formal_equiv.smt2_obligation.contains("(check-sat)"));
        assert!(rep.ir_drop.clean && rep.ir_drop.worst_drop_pct < 5.0);

        if preset == "mul8x8" {
            assert!(
                mapped.total_cells > 150,
                "mul8x8 must be multi-hundred-gate"
            );
        }
        if preset == "gcd8" {
            assert!(
                mapped.total_cells > 100 && mapped.sequential_cells >= 25,
                "gcd8 expected >100 cells & >=25 FFs, got {} cells / {} FFs",
                mapped.total_cells,
                mapped.sequential_cells
            );
            assert!(rep.cts.sink_count >= 25 && rep.cts.clock_buffers_inserted >= 2);
            assert!(rep.cts.skew_ns >= 0.0 && rep.cts.timing_clean);
        }
        if preset == "fsm_controller" || preset == "barrel_shifter8" {
            assert_eq!(
                rep.formal_equiv.status,
                FormalEquivStatus::ProvenUnsat,
                "expected exact DPLL UNSAT proof on {preset}"
            );
        }
    }
}

#[test]
fn v2_2_3_gcd8_executes_euclidean_algorithm_identically_on_rtl_and_sky130_netlist() {
    let lib = sky130a_hd_builtin_liberty();
    let src = asic_signoff_preset_verilog("gcd8").unwrap();
    let (rtl, _) = compile_verilog_to_rtl_ir(src).unwrap();
    let (mapped, _) = run_asic_signoff_pipeline(
        src,
        Some(&lib),
        MapObjective::MinDelay,
        &AsicSignoffConfig::default(),
    )
    .unwrap();

    let cyc = |rst: u64, start: u64, a: u64, b: u64| {
        let mut m = BTreeMap::new();
        m.insert("rst".into(), rst);
        m.insert("start".into(), start);
        m.insert("a_in".into(), a);
        m.insert("b_in".into(), b);
        m
    };
    let mut trace = vec![cyc(1, 0, 0, 0), cyc(0, 1, 48, 18)];
    for _ in 0..10 {
        trace.push(cyc(0, 0, 0, 0));
    }

    let rtl_out = simulate_rtl_ir(&rtl, &trace).unwrap();
    let gate_out = simulate_mapped_netlist(&mapped, &lib, &trace).unwrap();
    assert_eq!(
        rtl_out, gate_out,
        "gcd8 mapped netlist must match RTL every cycle"
    );
    let final_snap = gate_out.last().unwrap();
    assert_eq!(final_snap["done"], 1);
    assert_eq!(final_snap["result"], 6);
}

#[test]
fn v2_2_3_antenna_violation_and_automatic_diode_repair_and_formal_bug_detection() {
    let lib = sky130a_hd_builtin_liberty();
    let src = asic_signoff_preset_verilog("fsm_controller").unwrap();

    let cfg_no_fix = AsicSignoffConfig {
        antenna_extra_route_um: 500.0,
        auto_repair_antenna: false,
        ..AsicSignoffConfig::default()
    };
    let (_, rep_fail) =
        run_asic_signoff_pipeline(src, Some(&lib), MapObjective::MinDelay, &cfg_no_fix).unwrap();
    assert!(rep_fail.antenna.violations_before > 0);
    assert!(!rep_fail.antenna.clean);
    assert!(!rep_fail.signoff_passed);

    let cfg_fix = AsicSignoffConfig {
        antenna_extra_route_um: 500.0,
        auto_repair_antenna: true,
        ..AsicSignoffConfig::default()
    };
    let (_, rep_fixed) =
        run_asic_signoff_pipeline(src, Some(&lib), MapObjective::MinDelay, &cfg_fix).unwrap();
    assert!(rep_fixed.antenna.diodes_inserted > 0);
    assert_eq!(rep_fixed.antenna.violations_after, 0);
    assert!(rep_fixed.antenna.clean && rep_fixed.signoff_passed);

    let bs_src = asic_signoff_preset_verilog("barrel_shifter8").unwrap();
    let (bs_rtl, _) = compile_verilog_to_rtl_ir(bs_src).unwrap();
    let bs_aig = bitblast_rtl_module(&bs_rtl).unwrap();
    let mut buggy = techmap_aig(&bs_aig, &lib, MapObjective::MinDelay).unwrap();
    if let Some((_, drv)) = buggy.output_drivers.iter_mut().next() {
        *drv = "__CONST0__".into();
    }
    let feq = verify_formal_equivalence(&bs_aig, &buggy, &lib, 25_000).unwrap();
    assert_eq!(feq.status, FormalEquivStatus::CounterexampleFound);
    assert!(!feq.equivalent);
    assert!(feq.counterexample.is_some());
}

#[test]
fn v2_2_3_combinational_hazard_detector_catches_static1_glitch_and_clears_with_consensus_term() {
    let lib = sky130a_hd_builtin_liberty();

    let mut out_drv = BTreeMap::new();
    out_drv.insert("y[0]".into(), "y_net".into());
    let hazard_netlist = MappedNetlist {
        module_name: "static1_demo".into(),
        library_name: lib.name.clone(),
        objective: MapObjective::MinDelay,
        primary_inputs: vec![("a".into(), 1), ("b".into(), 1), ("c".into(), 1)],
        primary_outputs: vec![("y".into(), 1)],
        output_drivers: out_drv,
        cells: vec![
            MappedCell {
                instance_name: "U_INV".into(),
                cell_type: "sky130_fd_sc_hd__inv_1".into(),
                is_sequential: false,
                inputs: BTreeMap::from([("A".into(), "b[0]".into())]),
                output_pin: "Y".into(),
                output_net: "nb".into(),
                extra_outputs: std::collections::BTreeMap::new(),
            },
            MappedCell {
                instance_name: "U_AND1".into(),
                cell_type: "sky130_fd_sc_hd__and2_1".into(),
                is_sequential: false,
                inputs: BTreeMap::from([("A".into(), "a[0]".into()), ("B".into(), "b[0]".into())]),
                output_pin: "X".into(),
                output_net: "ab".into(),
                extra_outputs: std::collections::BTreeMap::new(),
            },
            MappedCell {
                instance_name: "U_AND2".into(),
                cell_type: "sky130_fd_sc_hd__and2_1".into(),
                is_sequential: false,
                inputs: BTreeMap::from([("A".into(), "nb".into()), ("B".into(), "c[0]".into())]),
                output_pin: "X".into(),
                output_net: "nbc".into(),
                extra_outputs: std::collections::BTreeMap::new(),
            },
            MappedCell {
                instance_name: "U_OR".into(),
                cell_type: "sky130_fd_sc_hd__or2_1".into(),
                is_sequential: false,
                inputs: BTreeMap::from([("A".into(), "ab".into()), ("B".into(), "nbc".into())]),
                output_pin: "X".into(),
                output_net: "y_net".into(),
                extra_outputs: std::collections::BTreeMap::new(),
            },
        ],
        aig_and_nodes: 4,
        total_cells: 4,
        sequential_cells: 0,
        combinational_cells: 4,
        cell_histogram: BTreeMap::new(),
        total_area_um2: 22.5,
        critical_path_ns: 0.3,
        leakage_power_nw: 0.1,
        dynamic_internal_power_pj: 0.1,
    };

    let rep_haz = analyze_combinational_hazards(&hazard_netlist, &lib, 16);
    assert!(
        rep_haz.static1_count >= 1,
        "expected Static-1 hazard on (a & b) | (!b & c), got {:?}",
        rep_haz
    );

    let fixed_netlist = MappedNetlist {
        cells: vec![
            MappedCell {
                instance_name: "U_INV".into(),
                cell_type: "sky130_fd_sc_hd__inv_1".into(),
                is_sequential: false,
                inputs: BTreeMap::from([("A".into(), "b[0]".into())]),
                output_pin: "Y".into(),
                output_net: "nb".into(),
                extra_outputs: std::collections::BTreeMap::new(),
            },
            MappedCell {
                instance_name: "U_AND1".into(),
                cell_type: "sky130_fd_sc_hd__and2_1".into(),
                is_sequential: false,
                inputs: BTreeMap::from([("A".into(), "a[0]".into()), ("B".into(), "b[0]".into())]),
                output_pin: "X".into(),
                output_net: "ab".into(),
                extra_outputs: std::collections::BTreeMap::new(),
            },
            MappedCell {
                instance_name: "U_AND2".into(),
                cell_type: "sky130_fd_sc_hd__and2_1".into(),
                is_sequential: false,
                inputs: BTreeMap::from([("A".into(), "nb".into()), ("B".into(), "c[0]".into())]),
                output_pin: "X".into(),
                output_net: "nbc".into(),
                extra_outputs: std::collections::BTreeMap::new(),
            },
            MappedCell {
                instance_name: "U_CONS".into(),
                cell_type: "sky130_fd_sc_hd__and2_1".into(),
                is_sequential: false,
                inputs: BTreeMap::from([("A".into(), "a[0]".into()), ("B".into(), "c[0]".into())]),
                output_pin: "X".into(),
                output_net: "ac".into(),
                extra_outputs: std::collections::BTreeMap::new(),
            },
            MappedCell {
                instance_name: "U_OR3".into(),
                cell_type: "sky130_fd_sc_hd__or3_1".into(),
                is_sequential: false,
                inputs: BTreeMap::from([
                    ("A".into(), "ab".into()),
                    ("B".into(), "nbc".into()),
                    ("C".into(), "ac".into()),
                ]),
                output_pin: "X".into(),
                output_net: "y_net".into(),
                extra_outputs: std::collections::BTreeMap::new(),
            },
        ],
        total_cells: 5,
        combinational_cells: 5,
        ..hazard_netlist
    };
    let rep_fixed = analyze_combinational_hazards(&fixed_netlist, &lib, 16);
    assert_eq!(
        rep_fixed.static1_count, 0,
        "consensus term (a & c) must eliminate all Static-1 hazards, got {:?}",
        rep_fixed
    );
}
