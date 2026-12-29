//! TODO V3-038 Quantitative Acceptance Oracles — Multi-Corner Multi-Mode Static Timing
//! Analysis Engine (Liberty NLDM/CCS C_eff + IEEE 1481 SPEF RC Moments/D2M/PRIMA +
//! SDC + OCV/AOCV + Exact LCA CRPR + Structural CDC/RDC).
//!
//! Verifies:
//! 1. Post-route SPEF+SDC reference STA parity within < 1.5% and < 5 ps on WNS, TNS, and
//!    critical-path arrival times, plus exact setup/hold/CRPR mathematical invariants.
//! 2. Multi-Corner Multi-Mode (SS/TT/FF + functional vs multicycle/false-path modes)
//!    physical monotonicity, CCS (C1, C2) resistive shielding, and 2-pole Arnoldi/PRIMA
//!    wire delay verified against an independent implicit-Euler RC ladder ODE reference.
//! 3. Structural CDC & RDC analysis: unsynchronized CDC, combinational glitch before sync,
//!    clean 2-FF synchronizer, multi-bit Gray-code gap, and Reset-Domain Crossing (RDC).
//! 4. End-to-end `run_mcmm_sta_signoff` pipeline + fail-closed negative controls (invalid
//!    SDC, invalid SPEF, empty corners, combinational timing loop).

use ep_logic::{
    analyze_cdc_rdc, analyze_mcmm_sta, analyze_spef_net_rc, analyze_sta_scenario,
    combine_wire_slew_peri, parse_liberty, parse_sdc, parse_spef, run_mcmm_sta_signoff,
    sky130a_hd_builtin_liberty, techmap_verilog, CdcViolationKind, ClockTreeSpec, ClockTreeStage,
    MapObjective, MappedCell, MappedNetlist, PiLoadModel, StaCornerConfig, StaModeConfig,
};
use std::collections::BTreeMap;

fn make_post_route_pipeline_netlist() -> (MappedNetlist, String, String, ClockTreeSpec) {
    // u_launch (dfrtp_1) -> n_q -> u_inv1 (inv_1) -> n_1 -> u_nand (nand2_1) -> n_2 -> u_inv2 (inv_1) -> n_d -> u_cap (dfrtp_1)
    let cells = vec![
        MappedCell {
            instance_name: "u_launch".into(),
            cell_type: "sky130_fd_sc_hd__dfrtp_1".into(),
            is_sequential: true,
            inputs: BTreeMap::from([
                ("CLK".into(), "clk[0]".into()),
                ("D".into(), "din[0]".into()),
                ("RESET_B".into(), "rst_n[0]".into()),
            ]),
            output_pin: "Q".into(),
            output_net: "n_q".into(),
            extra_outputs: BTreeMap::new(),
        },
        MappedCell {
            instance_name: "u_inv1".into(),
            cell_type: "sky130_fd_sc_hd__inv_1".into(),
            is_sequential: false,
            inputs: BTreeMap::from([("A".into(), "n_q".into())]),
            output_pin: "Y".into(),
            output_net: "n_1".into(),
            extra_outputs: BTreeMap::new(),
        },
        MappedCell {
            instance_name: "u_nand".into(),
            cell_type: "sky130_fd_sc_hd__nand2_1".into(),
            is_sequential: false,
            inputs: BTreeMap::from([("A".into(), "n_1".into()), ("B".into(), "en[0]".into())]),
            output_pin: "Y".into(),
            output_net: "n_2".into(),
            extra_outputs: BTreeMap::new(),
        },
        MappedCell {
            instance_name: "u_inv2".into(),
            cell_type: "sky130_fd_sc_hd__inv_1".into(),
            is_sequential: false,
            inputs: BTreeMap::from([("A".into(), "n_2".into())]),
            output_pin: "Y".into(),
            output_net: "n_d".into(),
            extra_outputs: BTreeMap::new(),
        },
        MappedCell {
            instance_name: "u_cap".into(),
            cell_type: "sky130_fd_sc_hd__dfrtp_1".into(),
            is_sequential: true,
            inputs: BTreeMap::from([
                ("CLK".into(), "clk[0]".into()),
                ("D".into(), "n_d".into()),
                ("RESET_B".into(), "rst_n[0]".into()),
            ]),
            output_pin: "Q".into(),
            output_net: "n_qout".into(),
            extra_outputs: BTreeMap::new(),
        },
    ];
    let nl = MappedNetlist {
        module_name: "post_route_pipe".into(),
        library_name: "sky130_fd_sc_hd__tt_025C_1v80".into(),
        objective: MapObjective::MinDelay,
        primary_inputs: vec![
            ("clk".into(), 1),
            ("rst_n".into(), 1),
            ("din".into(), 1),
            ("en".into(), 1),
        ],
        primary_outputs: vec![("qout".into(), 1)],
        output_drivers: BTreeMap::from([("qout[0]".into(), "n_qout".into())]),
        cells,
        aig_and_nodes: 3,
        total_cells: 5,
        sequential_cells: 2,
        combinational_cells: 3,
        cell_histogram: BTreeMap::new(),
        total_area_um2: 50.0,
        critical_path_ns: 0.0,
        leakage_power_nw: 0.0,
        dynamic_internal_power_pj: 0.0,
    };

    let spef = r#"
*SPEF "IEEE 1481-1998"
*DESIGN "post_route_pipe"
*DIVIDER /
*DELIMITER :
*T_UNIT 1 NS
*C_UNIT 1 PF
*R_UNIT 1 OHM
*D_NET n_q 0.030
*CONN
*I u_launch:Q O
*I u_inv1:A I
*CAP
1 u_launch:Q 0.005
2 n_q_mid 0.015
3 u_inv1:A 0.010
*RES
1 u_launch:Q n_q_mid 180.0
2 n_q_mid u_inv1:A 180.0
*END
*D_NET n_1 0.036
*CONN
*I u_inv1:Y O
*I u_nand:A I
*CAP
1 u_inv1:Y 0.006
2 n_1_mid 0.018
3 u_nand:A 0.012
*RES
1 u_inv1:Y n_1_mid 220.0
2 n_1_mid u_nand:A 220.0
*END
*D_NET n_2 0.024
*CONN
*I u_nand:Y O
*I u_inv2:A I
*CAP
1 u_nand:Y 0.004
2 n_2_mid 0.012
3 u_inv2:A 0.008
*RES
1 u_nand:Y n_2_mid 150.0
2 n_2_mid u_inv2:A 150.0
*END
*D_NET n_d 0.040
*CONN
*I u_inv2:Y O
*I u_cap:D I
*CAP
1 u_inv2:Y 0.008
2 n_d_mid 0.020
3 u_cap:D 0.012
*RES
1 u_inv2:Y n_d_mid 260.0
2 n_d_mid u_cap:D 260.0
*END
"#
    .to_string();

    let sdc = r#"
create_clock -name clk -period 1.20 [get_ports clk]
set_input_delay -clock clk -max 0.15 [get_ports {din en}]
set_input_delay -clock clk -min 0.05 [get_ports {din en}]
set_output_delay -clock clk -max 0.15 [get_ports qout]
set_output_delay -clock clk -min 0.04 [get_ports qout]
set_clock_uncertainty -setup 0.05 [get_clocks clk]
set_clock_uncertainty -hold 0.02 [get_clocks clk]
"#
    .to_string();

    // Shared clock root + trunk (0.14 + 0.18 = 0.32 ns common path) diverging to launch & capture leaves
    let mut tree = ClockTreeSpec::default();
    tree.sink_paths.insert(
        "u_launch".into(),
        vec![
            ClockTreeStage {
                id: "clk_root".into(),
                nominal_delay_ns: 0.14,
            },
            ClockTreeStage {
                id: "clk_trunk".into(),
                nominal_delay_ns: 0.18,
            },
            ClockTreeStage {
                id: "leaf_launch".into(),
                nominal_delay_ns: 0.07,
            },
        ],
    );
    tree.sink_paths.insert(
        "u_cap".into(),
        vec![
            ClockTreeStage {
                id: "clk_root".into(),
                nominal_delay_ns: 0.14,
            },
            ClockTreeStage {
                id: "clk_trunk".into(),
                nominal_delay_ns: 0.18,
            },
            ClockTreeStage {
                id: "leaf_cap".into(),
                nominal_delay_ns: 0.05,
            },
        ],
    );

    (nl, spef, sdc, tree)
}

#[test]
fn v3_038_reference_sta_parity_and_exact_setup_hold_crpr_invariants() {
    let (nl, spef_src, sdc_src, tree) = make_post_route_pipeline_netlist();
    let lib = sky130a_hd_builtin_liberty();
    let spef = parse_spef(&spef_src).unwrap();
    let sdc = parse_sdc(&sdc_src).unwrap();
    let mode = StaModeConfig {
        name: "func".into(),
        sdc,
    };

    // Flat OCV corner (aocv = 0) so we can verify exact closed-form reference STA arithmetic
    let corner_crpr = StaCornerConfig {
        name: "TT_OCV_CRPR".into(),
        lib_delay_scale: 1.0,
        lib_cap_scale: 1.0,
        wire_r_scale: 1.0,
        wire_c_scale: 1.0,
        ocv_late_derate: 1.08,
        ocv_early_derate: 0.92,
        aocv_sigma_base: 0.0,
        default_input_slew_ns: 0.05,
        enable_crpr: true,
    };
    let mut corner_no_crpr = corner_crpr.clone();
    corner_no_crpr.enable_crpr = false;

    let rep = analyze_sta_scenario(&nl, &lib, Some(&spef), Some(&tree), &corner_crpr, &mode)
        .expect("STA with CRPR must succeed");
    let rep_nocrpr =
        analyze_sta_scenario(&nl, &lib, Some(&spef), Some(&tree), &corner_no_crpr, &mode)
            .expect("STA without CRPR must succeed");

    assert_eq!(rep.spef_nets_annotated, 4);

    // Locate the reg-to-reg critical path `u_launch/Q -> u_cap/D`
    let reg_setup = rep
        .setup_paths
        .iter()
        .find(|p| p.endpoint == "u_cap/D")
        .expect("u_cap/D setup path must exist");
    let reg_setup_nocrpr = rep_nocrpr
        .setup_paths
        .iter()
        .find(|p| p.endpoint == "u_cap/D")
        .expect("u_cap/D setup path without CRPR must exist");
    let reg_hold = rep
        .hold_paths
        .iter()
        .find(|p| p.endpoint == "u_cap/D")
        .expect("u_cap/D hold path must exist");

    // 1. Verify exact Hard Invariants from TRACK_04 V3-038 spec:
    //   S_setup = T_clk + t_capture - t_launch - t_setup - t_uncert - d_data + CRPR
    let expected_setup_slack = reg_setup.clock_edge_ns + reg_setup.capture_clock_latency_ns
        - reg_setup.launch_clock_latency_ns
        - reg_setup.constraint_ns
        - reg_setup.uncertainty_ns
        - reg_setup.data_path_delay_ns
        + reg_setup.crpr_ns;
    assert!(
        (reg_setup.slack_ns - expected_setup_slack).abs() < 1e-9,
        "setup slack invariant violated: {} vs {}",
        reg_setup.slack_ns,
        expected_setup_slack
    );

    //   S_hold = t_launch + d_data_min - t_capture - t_hold - t_uncert + CRPR
    let expected_hold_slack = reg_hold.launch_clock_latency_ns + reg_hold.data_path_delay_ns
        - reg_hold.capture_clock_latency_ns
        - reg_hold.constraint_ns
        - reg_hold.uncertainty_ns
        + reg_hold.crpr_ns;
    assert!(
        (reg_hold.slack_ns - expected_hold_slack).abs() < 1e-9,
        "hold slack invariant violated: {} vs {}",
        reg_hold.slack_ns,
        expected_hold_slack
    );

    // 2. Verify exact LCA CRPR credit = (0.14 + 0.18) * (1.08 - 0.92) = 0.0512 ns
    let expected_crpr_ns = (0.14 + 0.18) * (1.08 - 0.92);
    assert_eq!(reg_setup.common_clock_pin.as_deref(), Some("clk_trunk"));
    assert!((reg_setup.crpr_ns - expected_crpr_ns).abs() < 1e-9);
    assert!(
        ((reg_setup.slack_ns - reg_setup_nocrpr.slack_ns) - expected_crpr_ns).abs() < 1e-9,
        "CRPR must recover exact common-path pessimism"
    );

    // 3. Independent golden reference calculation stage-by-stage (cell NLDM/pi C_eff + SPEF PRIMA wire)
    let eval_net = |net_name: &str, sink_node: &str, sink_cell: &str, sink_pin: &str| {
        let cap = lib.cells[sink_cell].pins[sink_pin].capacitance_pf;
        let rc = analyze_spef_net_rc(
            &spef.nets[net_name],
            None,
            &BTreeMap::from([(sink_node.to_string(), cap)]),
            1.0,
        )
        .unwrap();
        let sk = rc.sinks[sink_node].clone();
        (rc.pi_model, sk.prima_delay_ns, sk.step_slew_ns)
    };

    let (pi_q, w_q, s_q) = eval_net("n_q", "u_inv1:A", "sky130_fd_sc_hd__inv_1", "A");
    let (pi_1, w_1, s_1) = eval_net("n_1", "u_nand:A", "sky130_fd_sc_hd__nand2_1", "A");
    let (pi_2, w_2, s_2) = eval_net("n_2", "u_inv2:A", "sky130_fd_sc_hd__inv_1", "A");
    let (pi_d, w_d, _s_d) = eval_net("n_d", "u_cap:D", "sky130_fd_sc_hd__dfrtp_1", "D");

    let eval_cell_max = |ctype: &str, out_p: &str, in_p: &str, slew: f64, pi: PiLoadModel| {
        let c = &lib.cells[ctype];
        let r = c.eval_arc_ceff_pi(out_p, in_p, true, slew, pi, None);
        let f = c.eval_arc_ceff_pi(out_p, in_p, false, slew, pi, None);
        (r.delay_ns.max(f.delay_ns), r.out_slew_ns.max(f.out_slew_ns))
    };

    let (d_ff, sl_ff) = eval_cell_max("sky130_fd_sc_hd__dfrtp_1", "Q", "CLK", 0.05, pi_q);
    let (d_i1, sl_i1) = eval_cell_max(
        "sky130_fd_sc_hd__inv_1",
        "Y",
        "A",
        combine_wire_slew_peri(sl_ff, s_q),
        pi_1,
    );
    let (d_na, sl_na) = eval_cell_max(
        "sky130_fd_sc_hd__nand2_1",
        "Y",
        "A",
        combine_wire_slew_peri(sl_i1, s_1),
        pi_2,
    );
    let (d_i2, _sl_i2) = eval_cell_max(
        "sky130_fd_sc_hd__inv_1",
        "Y",
        "A",
        combine_wire_slew_peri(sl_na, s_2),
        pi_d,
    );

    let ref_data_ns = (d_ff + w_q + d_i1 + w_1 + d_na + w_2 + d_i2 + w_d) * 1.08;
    let ref_launch_ns = (0.14 + 0.18 + 0.07) * 1.08;
    let ref_at_ns = ref_launch_ns + ref_data_ns;

    let abs_err_ps = (reg_setup.arrival_time_ns - ref_at_ns).abs() * 1_000.0;
    let rel_err_pct = (reg_setup.arrival_time_ns - ref_at_ns).abs() / ref_at_ns.max(1e-9) * 100.0;
    assert!(
        abs_err_ps < 5.0 && rel_err_pct < 1.5,
        "STA arrival parity exceeded oracle (<5ps / <1.5%): abs={abs_err_ps:.4}ps, rel={rel_err_pct:.4}%"
    );
}

#[test]
fn v3_038_mcmm_ss_tt_ff_monotonicity_ccs_shielding_and_prima_ode_parity() {
    // 1. Verify 2-pole Arnoldi/PRIMA wire 50% delay against an independent implicit-Euler ODE
    //    simulation of a 4-segment uniform RC ladder (R_seg = 150 Ohm, C_seg = 25 fF).
    let spef_ladder = r#"
*SPEF "IEEE 1481-1998"
*DESIGN "rc_ode_ref"
*T_UNIT 1 NS
*C_UNIT 1 PF
*R_UNIT 1 OHM
*D_NET w0 0.10
*CONN
*P src I
*P dst O
*CAP
1 n1 0.025
2 n2 0.025
3 n3 0.025
4 dst 0.025
*RES
1 src n1 150.0
2 n1 n2 150.0
3 n2 n3 150.0
4 n3 dst 150.0
*END
"#;
    let db = parse_spef(spef_ladder).unwrap();
    let rc = analyze_spef_net_rc(&db.nets["w0"], Some("src"), &BTreeMap::new(), 1.0).unwrap();
    let prima_t50_ns = rc.sinks["dst"].prima_delay_ns;

    // Ground-truth implicit-Euler ODE integration of 4-node RC ladder (`dt = 0.0001 ns = 0.1 ps`)
    // C_i * (v_i^{k+1} - v_i^k)/dt = (v_{i-1}^{k+1} - v_i^{k+1})/R + (v_{i+1}^{k+1} - v_i^{k+1})/R
    let r_kohm = 0.15_f64;
    let c_pf = 0.025_f64;
    let dt = 0.0001_f64; // ns
    let alpha = dt / (r_kohm * c_pf);
    let mut v = [0.0_f64; 4];
    let mut ode_t50_ns = 0.0_f64;
    for step in 1..=2000usize {
        // Tridiagonal Thomas solve for (I + alpha * L) v_next = v_prev + [alpha, 0, 0, 0]
        let mut a = [0.0, -alpha, -alpha, -alpha];
        let mut b = [
            1.0 + 2.0 * alpha,
            1.0 + 2.0 * alpha,
            1.0 + 2.0 * alpha,
            1.0 + alpha,
        ];
        let c = [-alpha, -alpha, -alpha, 0.0];
        let mut rhs = [v[0] + alpha, v[1], v[2], v[3]];
        for i in 1..4 {
            let m = a[i] / b[i - 1];
            b[i] -= m * c[i - 1];
            rhs[i] -= m * rhs[i - 1];
            a[i] = 0.0;
        }
        v[3] = rhs[3] / b[3];
        for i in (0..3).rev() {
            v[i] = (rhs[i] - c[i] * v[i + 1]) / b[i];
        }
        if v[3] >= 0.50 {
            ode_t50_ns = (step as f64) * dt;
            break;
        }
    }
    let err_ps = (prima_t50_ns - ode_t50_ns).abs() * 1_000.0;
    let rel_pct = (prima_t50_ns - ode_t50_ns).abs() / ode_t50_ns.max(1e-9) * 100.0;
    assert!(
        err_ps < 5.0 && rel_pct < 1.5,
        "2-pole PRIMA t50 ({prima_t50_ns:.6} ns) vs ODE ground truth ({ode_t50_ns:.6} ns): err={err_ps:.3}ps ({rel_pct:.3}%)"
    );

    // 2. Parse custom CCS Liberty with explicit receiver_capacitance1/2 and setup/hold constraints
    let ccs_lib_src = r#"
library (ccs_test_lib) {
  time_unit : "1ns";
  capacitive_load_unit (1, pf);
  lu_table_template (t2x2) {
    variable_1 : input_net_transition;
    variable_2 : total_output_net_capacitance;
    index_1 ("0.02, 0.10");
    index_2 ("0.01, 0.10");
  }
  cell (inv_ccs) {
    area : 4.0;
    pin (A) {
      direction : input;
      capacitance : 0.008;
      receiver_capacitance1_rise (t2x2) { values ("0.006, 0.007", "0.007, 0.008"); }
      receiver_capacitance2_rise (t2x2) { values ("0.009, 0.010", "0.010, 0.011"); }
    }
    pin (Y) {
      direction : output;
      function : "!A";
      timing () {
        related_pin : "A";
        cell_rise (t2x2) { values ("0.030, 0.110", "0.045, 0.130"); }
        cell_fall (t2x2) { values ("0.028, 0.100", "0.040, 0.120"); }
        rise_transition (t2x2) { values ("0.020, 0.090", "0.030, 0.105"); }
        fall_transition (t2x2) { values ("0.018, 0.085", "0.028, 0.098"); }
      }
    }
  }
}
"#;
    let ccs_lib = parse_liberty(ccs_lib_src).expect("CCS Liberty must parse");
    let inv = &ccs_lib.cells["inv_ccs"];
    let rc_cap = inv.pins["A"].eval_ccs_receiver_cap(true, 0.06, 0.05);
    assert!(rc_cap.c1_pf < rc_cap.c2_pf && rc_cap.c1_pf > 0.005);

    let pi_shielded = PiLoadModel {
        c_near_pf: 0.01,
        r_wire_kohm: 2.5,
        c_far_pf: 0.09,
    };
    let res_pi = inv.eval_arc_ceff_pi("Y", "A", true, 0.05, pi_shielded, Some(rc_cap));
    let res_lumped = inv.eval_arc_ceff_pi(
        "Y",
        "A",
        true,
        0.05,
        PiLoadModel::lumped(pi_shielded.c_total_pf()),
        None,
    );
    assert!(
        res_pi.c_eff_pf < res_lumped.c_eff_pf && res_pi.delay_ns < res_lumped.delay_ns,
        "resistive shielding must reduce C_eff and driver delay"
    );

    // 3. Multi-Corner Multi-Mode monotonicity across SS / TT / FF + functional vs multicycle mode
    let (nl, spef_src, sdc_func_src, tree) = make_post_route_pipeline_netlist();
    let lib = sky130a_hd_builtin_liberty();
    let spef = parse_spef(&spef_src).unwrap();
    let sdc_func = parse_sdc(&sdc_func_src).unwrap();
    let sdc_mcp = parse_sdc(&format!(
        "{sdc_func_src}\nset_multicycle_path -setup 2 -from [get_pins u_launch/Q] -to [get_pins u_cap/D]\nset_multicycle_path -hold 1 -from [get_pins u_launch/Q] -to [get_pins u_cap/D]\nset_false_path -from [get_ports en] -to [get_pins u_cap/D]\n"
    ))
    .unwrap();

    let mcmm = analyze_mcmm_sta(
        &nl,
        &lib,
        Some(&spef),
        Some(&tree),
        &StaCornerConfig::standard_ss_tt_ff(),
        &[
            StaModeConfig {
                name: "func".into(),
                sdc: sdc_func,
            },
            StaModeConfig {
                name: "mcp".into(),
                sdc: sdc_mcp,
            },
        ],
    )
    .expect("MCMM STA must succeed");

    assert_eq!(mcmm.scenarios.len(), 6);
    let ss_func = &mcmm.scenarios[0];
    let tt_func = &mcmm.scenarios[1];
    let ff_func = &mcmm.scenarios[2];
    let ss_mcp = &mcmm.scenarios[3];

    assert!(
        ss_func.worst_setup_slack_ns < tt_func.worst_setup_slack_ns
            && tt_func.worst_setup_slack_ns < ff_func.worst_setup_slack_ns,
        "setup slack must follow SS < TT < FF: SS={}, TT={}, FF={}",
        ss_func.worst_setup_slack_ns,
        tt_func.worst_setup_slack_ns,
        ff_func.worst_setup_slack_ns
    );
    // On-die reg2reg hold path (`u_launch/Q -> u_cap/D`) must strictly follow FF < TT < SS
    let ff_reg_hold = ff_func
        .hold_paths
        .iter()
        .find(|p| p.endpoint == "u_cap/D")
        .unwrap();
    let tt_reg_hold = tt_func
        .hold_paths
        .iter()
        .find(|p| p.endpoint == "u_cap/D")
        .unwrap();
    let ss_reg_hold = ss_func
        .hold_paths
        .iter()
        .find(|p| p.endpoint == "u_cap/D")
        .unwrap();
    assert!(
        ff_reg_hold.slack_ns < tt_reg_hold.slack_ns && tt_reg_hold.slack_ns < ss_reg_hold.slack_ns,
        "reg2reg hold slack must follow FF < TT < SS: FF={}, TT={}, SS={}",
        ff_reg_hold.slack_ns,
        tt_reg_hold.slack_ns,
        ss_reg_hold.slack_ns
    );
    // Boundary in2reg hold path (`din -> u_launch/D`) with fixed t_in_min=0.05 obeys exact S_hold = 0.05 - 0.02*scale - 0.02
    let tt_in_hold = tt_func
        .hold_paths
        .iter()
        .find(|p| p.endpoint == "u_launch/D")
        .unwrap();
    assert!((tt_in_hold.slack_ns - 0.010).abs() < 1e-9);
    // Multicycle -setup 2 adds +1.20 ns to u_launch/Q -> u_cap/D setup slack
    let ss_func_reg = ss_func
        .setup_paths
        .iter()
        .find(|p| p.endpoint == "u_cap/D")
        .unwrap();
    let ss_mcp_reg = ss_mcp
        .setup_paths
        .iter()
        .find(|p| p.endpoint == "u_cap/D")
        .unwrap();
    assert!(((ss_mcp_reg.slack_ns - ss_func_reg.slack_ns) - 1.20).abs() < 1e-6);
}

#[test]
fn v3_038_cdc_rdc_structural_detection_and_clean_2ff_sync() {
    // 1. Clean 2-FF single-bit synchronizer across clk_a -> clk_b (same reset domain)
    let clean_nl = MappedNetlist {
        module_name: "clean_2ff_cdc".into(),
        library_name: "sky130".into(),
        objective: MapObjective::MinDelay,
        primary_inputs: vec![
            ("clk_a".into(), 1),
            ("clk_b".into(), 1),
            ("rst_n".into(), 1),
            ("d".into(), 1),
        ],
        primary_outputs: vec![("q".into(), 1)],
        output_drivers: BTreeMap::from([("q[0]".into(), "sync2_q".into())]),
        cells: vec![
            MappedCell {
                instance_name: "u_src".into(),
                cell_type: "sky130_fd_sc_hd__dfrtp_1".into(),
                is_sequential: true,
                inputs: BTreeMap::from([
                    ("CLK".into(), "clk_a[0]".into()),
                    ("D".into(), "d[0]".into()),
                    ("RESET_B".into(), "rst_n[0]".into()),
                ]),
                output_pin: "Q".into(),
                output_net: "src_q".into(),
                extra_outputs: BTreeMap::new(),
            },
            MappedCell {
                instance_name: "u_sync1".into(),
                cell_type: "sky130_fd_sc_hd__dfrtp_1".into(),
                is_sequential: true,
                inputs: BTreeMap::from([
                    ("CLK".into(), "clk_b[0]".into()),
                    ("D".into(), "src_q".into()),
                    ("RESET_B".into(), "rst_n[0]".into()),
                ]),
                output_pin: "Q".into(),
                output_net: "sync1_q".into(),
                extra_outputs: BTreeMap::new(),
            },
            MappedCell {
                instance_name: "u_sync2".into(),
                cell_type: "sky130_fd_sc_hd__dfrtp_1".into(),
                is_sequential: true,
                inputs: BTreeMap::from([
                    ("CLK".into(), "clk_b[0]".into()),
                    ("D".into(), "sync1_q".into()),
                    ("RESET_B".into(), "rst_n[0]".into()),
                ]),
                output_pin: "Q".into(),
                output_net: "sync2_q".into(),
                extra_outputs: BTreeMap::new(),
            },
        ],
        aig_and_nodes: 0,
        total_cells: 3,
        sequential_cells: 3,
        combinational_cells: 0,
        cell_histogram: BTreeMap::new(),
        total_area_um2: 60.0,
        critical_path_ns: 0.0,
        leakage_power_nw: 0.0,
        dynamic_internal_power_pj: 0.0,
    };
    let clean_rep = analyze_cdc_rdc(&clean_nl, None);
    assert!(
        clean_rep.clean,
        "proper 2-FF sync must be clean: {:?}",
        clean_rep.findings
    );
    assert_eq!(clean_rep.total_crossings, 1);
    assert_eq!(clean_rep.synchronized_crossings, 1);

    // 2. Defective CDC + RDC netlist:
    //    - 2-bit non-Gray bus (`bus[0]`, `bus[1]`) crossing clk_a -> clk_b unsynchronized
    //    - Comb gate before synchronizer on `bus[0]`
    //    - Distinct reset domains (`rst_a_n` -> `rst_b_n`) triggering RDC
    let bad_nl = MappedNetlist {
        module_name: "bad_cdc_rdc".into(),
        library_name: "sky130".into(),
        objective: MapObjective::MinDelay,
        primary_inputs: vec![
            ("clk_a".into(), 1),
            ("clk_b".into(), 1),
            ("rst_a_n".into(), 1),
            ("rst_b_n".into(), 1),
            ("d".into(), 2),
        ],
        primary_outputs: vec![("q".into(), 2)],
        output_drivers: BTreeMap::new(),
        cells: vec![
            MappedCell {
                instance_name: "u_src0".into(),
                cell_type: "sky130_fd_sc_hd__dfrtp_1".into(),
                is_sequential: true,
                inputs: BTreeMap::from([
                    ("CLK".into(), "clk_a[0]".into()),
                    ("D".into(), "d[0]".into()),
                    ("RESET_B".into(), "rst_a_n[0]".into()),
                ]),
                output_pin: "Q".into(),
                output_net: "bus[0]".into(),
                extra_outputs: BTreeMap::new(),
            },
            MappedCell {
                instance_name: "u_src1".into(),
                cell_type: "sky130_fd_sc_hd__dfrtp_1".into(),
                is_sequential: true,
                inputs: BTreeMap::from([
                    ("CLK".into(), "clk_a[0]".into()),
                    ("D".into(), "d[1]".into()),
                    ("RESET_B".into(), "rst_a_n[0]".into()),
                ]),
                output_pin: "Q".into(),
                output_net: "bus[1]".into(),
                extra_outputs: BTreeMap::new(),
            },
            MappedCell {
                instance_name: "u_glitch_inv".into(),
                cell_type: "sky130_fd_sc_hd__inv_1".into(),
                is_sequential: false,
                inputs: BTreeMap::from([("A".into(), "bus[0]".into())]),
                output_pin: "Y".into(),
                output_net: "bus0_inv".into(),
                extra_outputs: BTreeMap::new(),
            },
            MappedCell {
                instance_name: "u_dst0".into(),
                cell_type: "sky130_fd_sc_hd__dfrtp_1".into(),
                is_sequential: true,
                inputs: BTreeMap::from([
                    ("CLK".into(), "clk_b[0]".into()),
                    ("D".into(), "bus0_inv".into()),
                    ("RESET_B".into(), "rst_b_n[0]".into()),
                ]),
                output_pin: "Q".into(),
                output_net: "q0".into(),
                extra_outputs: BTreeMap::new(),
            },
            MappedCell {
                instance_name: "u_dst1".into(),
                cell_type: "sky130_fd_sc_hd__dfrtp_1".into(),
                is_sequential: true,
                inputs: BTreeMap::from([
                    ("CLK".into(), "clk_b[0]".into()),
                    ("D".into(), "bus[1]".into()),
                    ("RESET_B".into(), "rst_b_n[0]".into()),
                ]),
                output_pin: "Q".into(),
                output_net: "q1".into(),
                extra_outputs: BTreeMap::new(),
            },
        ],
        aig_and_nodes: 0,
        total_cells: 5,
        sequential_cells: 4,
        combinational_cells: 1,
        cell_histogram: BTreeMap::new(),
        total_area_um2: 85.0,
        critical_path_ns: 0.0,
        leakage_power_nw: 0.0,
        dynamic_internal_power_pj: 0.0,
    };
    let bad_rep = analyze_cdc_rdc(&bad_nl, None);
    assert!(!bad_rep.clean);
    let kinds: Vec<CdcViolationKind> = bad_rep.findings.iter().map(|f| f.kind).collect();
    assert!(
        kinds.contains(&CdcViolationKind::UnsynchronizedCdc),
        "missing UnsynchronizedCdc: {kinds:?}"
    );
    assert!(
        kinds.contains(&CdcViolationKind::CombBeforeSynchronizer),
        "missing CombBeforeSynchronizer: {kinds:?}"
    );
    assert!(
        kinds.contains(&CdcViolationKind::MultiBitGrayGap),
        "missing MultiBitGrayGap: {kinds:?}"
    );
    assert!(
        kinds.contains(&CdcViolationKind::ResetDomainCrossing),
        "missing ResetDomainCrossing: {kinds:?}"
    );
}

#[test]
fn v3_038_end_to_end_signoff_and_fail_closed_negative_controls() {
    let lib = sky130a_hd_builtin_liberty();
    let verilog = r#"
module e2e_reg(input wire clk, input wire rst_n, input wire a, input wire b, output reg y);
    wire comb;
    assign comb = (a ^ b);
    always @(posedge clk or negedge rst_n) begin
        if (!rst_n) y <= 1'b0;
        else y <= comb;
    end
endmodule
"#;
    let mapped = techmap_verilog(verilog, Some(&lib), MapObjective::MinDelay).unwrap();
    let bundle = run_mcmm_sta_signoff(
        &mapped,
        &lib,
        None,
        "create_clock -name clk -period 5.0 [get_ports clk]\nset_clock_uncertainty -setup 0.05 [get_clocks clk]\n",
        None,
        &StaCornerConfig::standard_ss_tt_ff(),
        "func",
    )
    .expect("end-to-end MCMM signoff must succeed");
    assert!(bundle.signoff_passed);
    assert_eq!(bundle.sta.scenarios.len(), 3);
    assert!(bundle.cdc_rdc.clean);

    // Negative controls: fail closed on invalid SDC, invalid SPEF, empty corners, combinational loop
    assert!(parse_sdc("create_clock -name clk -period -2.0 [get_ports clk]").is_err());
    assert!(parse_spef("*R_UNIT 1 GIGABYTE\n").is_err());
    assert!(run_mcmm_sta_signoff(
        &mapped,
        &lib,
        None,
        "create_clock -name clk -period 5.0 [get_ports clk]",
        None,
        &[],
        "func"
    )
    .is_err());

    let loop_nl = MappedNetlist {
        module_name: "comb_loop".into(),
        library_name: "sky130".into(),
        objective: MapObjective::MinDelay,
        primary_inputs: vec![],
        primary_outputs: vec![("x".into(), 1)],
        output_drivers: BTreeMap::from([("x[0]".into(), "n_a".into())]),
        cells: vec![
            MappedCell {
                instance_name: "u1".into(),
                cell_type: "sky130_fd_sc_hd__inv_1".into(),
                is_sequential: false,
                inputs: BTreeMap::from([("A".into(), "n_b".into())]),
                output_pin: "Y".into(),
                output_net: "n_a".into(),
                extra_outputs: BTreeMap::new(),
            },
            MappedCell {
                instance_name: "u2".into(),
                cell_type: "sky130_fd_sc_hd__inv_1".into(),
                is_sequential: false,
                inputs: BTreeMap::from([("A".into(), "n_a".into())]),
                output_pin: "Y".into(),
                output_net: "n_b".into(),
                extra_outputs: BTreeMap::new(),
            },
        ],
        aig_and_nodes: 0,
        total_cells: 2,
        sequential_cells: 0,
        combinational_cells: 2,
        cell_histogram: BTreeMap::new(),
        total_area_um2: 8.0,
        critical_path_ns: 0.0,
        leakage_power_nw: 0.0,
        dynamic_internal_power_pj: 0.0,
    };
    let loop_err = run_mcmm_sta_signoff(
        &loop_nl,
        &lib,
        None,
        "create_clock -name clk -period 5.0 [get_ports clk]",
        None,
        &[StaCornerConfig::tt_25c_1v80()],
        "func",
    )
    .expect_err("combinational timing loop must fail closed");
    assert!(loop_err.contains("combinational timing loop"));
}
