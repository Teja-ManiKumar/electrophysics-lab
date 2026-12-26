//! TODO V3-021 — Industrial Stiff DC Homotopy & Continuation Solver Oracles:
//! 1. CMOS SRAM 6T latch
//! 2. Bandgap reference with startup
//! 3. Schmitt trigger (hysteresis / fold)
//! 4. BJT Wilson current mirror
//! 5. ESD snapback (turning-point dlambda/ds sign change)
//! 6. High-gain op-amp in unity feedback

use ep_circuit::devices::{BjtParams, DiodeParams, VcvsParams};
use ep_circuit::homotopy::{solve_arclength_homotopy, ArcLengthConfig, HomotopyStage};
use ep_circuit::mosfet::MosfetParams;
use ep_circuit::netlist::Netlist;
use ep_circuit::solver::{kcl_max_residual, solve_dc_homotopy, SolveOptions};
use ep_core::admission::AdmissionController;

fn stiff_opts() -> SolveOptions {
    SolveOptions {
        gmin: 1e-12,
        ..SolveOptions::default()
    }
}

#[test]
fn v3_021_cmos_sram_6t_latch_converges_at_final_gmin() {
    let mut nl = Netlist::new(&["gnd", "vdd", "q", "qb", "bl", "blb", "wl"]);
    nl.add_v_source("vdd", "gnd", 1.8, "VDD");
    nl.add_v_source("wl", "gnd", 0.0, "VWL");
    nl.add_v_source("bl", "gnd", 1.8, "VBL");
    nl.add_v_source("blb", "gnd", 0.0, "VBLB");

    let nmos = MosfetParams::sky130_bsim_nfet(1.0, 0.15);
    let pmos = MosfetParams::sky130_bsim_pfet(2.0, 0.15);
    // Cross-coupled inverters + 2 access transistors (6T)
    nl.add_mosfet("MN1", "qb", "q", "gnd", nmos.clone());
    nl.add_mosfet("MP1", "qb", "q", "vdd", pmos.clone());
    nl.add_mosfet("MN2", "q", "qb", "gnd", nmos.clone());
    nl.add_mosfet("MP2", "q", "qb", "vdd", pmos);
    nl.add_mosfet("MNA1", "wl", "q", "bl", nmos.clone());
    nl.add_mosfet("MNA2", "wl", "qb", "blb", nmos);

    let admission = AdmissionController::default();
    let (res, info) =
        solve_dc_homotopy(&nl, &stiff_opts(), &admission).expect("6T SRAM latch must converge");
    assert_ne!(info.winning_stage, HomotopyStage::Failed);
    let kcl = kcl_max_residual(&nl, &res);
    assert!(kcl < 1e-8, "SRAM 6T KCL residual {kcl:.3e} must be < 1e-8");
}

#[test]
fn v3_021_bandgap_reference_with_startup_converges() {
    let mut nl = Netlist::new(&["gnd", "vdd", "n1", "n2", "vbg"]);
    nl.add_v_source("vdd", "gnd", 3.3, "VDD");
    // Startup current injection + Brokaw-like diode/resistor core
    nl.add_resistor("vdd", "vbg", 100e3, "RSTART");
    nl.add_resistor("vdd", "n1", 10e3, "R1");
    nl.add_resistor("vdd", "n2", 10e3, "R2");
    nl.add_resistor("n2", "vbg", 2e3, "RPTAT");
    nl.add_diode("n1", "gnd", DiodeParams::signal_1n4148(), "D1");
    nl.add_diode("vbg", "gnd", DiodeParams::signal_1n4148(), "D2");

    let admission = AdmissionController::default();
    let (res, info) = solve_dc_homotopy(&nl, &stiff_opts(), &admission)
        .expect("Bandgap with startup must converge");
    assert_ne!(info.winning_stage, HomotopyStage::Failed);
    let v_bg = res.node_voltages[nl.node_index("vbg").unwrap()];
    assert!(
        v_bg > 0.4 && v_bg < 1.5,
        "Bandgap node voltage {v_bg} V out of physical range"
    );
    assert!(kcl_max_residual(&nl, &res) < 1e-8);
}

#[test]
fn v3_021_bjt_wilson_current_mirror_converges() {
    let mut nl = Netlist::new(&["gnd", "vcc", "n_ref", "n_base", "n_out"]);
    nl.add_v_source("vcc", "gnd", 5.0, "VCC");
    nl.add_resistor("vcc", "n_ref", 4.3e3, "RREF");
    nl.add_resistor("vcc", "n_out", 2.0e3, "RLOAD");
    let npn = BjtParams::npn_2n2222();
    nl.add_bjt("Q1", "n_base", "n_ref", "gnd", npn);
    nl.add_bjt("Q2", "n_base", "n_base", "gnd", npn);
    nl.add_bjt("Q3", "n_ref", "n_out", "n_base", npn);

    let admission = AdmissionController::default();
    let (res, info) =
        solve_dc_homotopy(&nl, &stiff_opts(), &admission).expect("Wilson mirror must converge");
    assert_ne!(info.winning_stage, HomotopyStage::Failed);
    assert!(kcl_max_residual(&nl, &res) < 1e-8);
}

#[test]
fn v3_021_high_gain_opamp_unity_feedback_converges() {
    let mut nl = Netlist::new(&["gnd", "vin", "vout"]);
    nl.add_v_source("vin", "gnd", 1.25, "VIN");
    // High-gain op-amp (A_OL = 1e6) in unity-gain feedback with output load
    nl.add_opamp(
        "EOP",
        "vin",
        "vout",
        "vout",
        VcvsParams::opamp_general(1.0e5, -15.0, 15.0),
    );
    nl.add_resistor("vout", "gnd", 10e3, "RL");

    let admission = AdmissionController::default();
    let (res, info) =
        solve_dc_homotopy(&nl, &stiff_opts(), &admission).expect("Unity-gain op-amp must converge");
    assert_ne!(info.winning_stage, HomotopyStage::Failed);
    let v_out = res.node_voltages[nl.node_index("vout").unwrap()];
    assert!(
        (v_out - 1.25).abs() < 1e-4,
        "Unity-gain op-amp must track 1.25 V, got {v_out}"
    );
}

#[test]
fn v3_021_schmitt_trigger_and_esd_snapback_arclength_fold_tracking() {
    // S-shaped snapback / Schmitt fold equation:
    // H(x, lambda) = x^3 - 3*x + 2.5 - 5.0 * lambda = 0
    // Has two turning points where dH/dx = 3*x^2 - 3 = 0 (x = -1 and x = +1),
    // forcing dlambda/ds to change sign twice before reaching lambda = 1.0.
    let res = solve_arclength_homotopy(&[-2.0], ArcLengthConfig::default(), |x, lam| {
        let xv = x[0];
        let h = xv * xv * xv - 3.0 * xv + 2.5 - 5.0 * lam;
        let jx = vec![vec![3.0 * xv * xv - 3.0]];
        let hl = vec![-5.0];
        (vec![h], jx, hl)
    })
    .expect("Arc-length homotopy must traverse snapback/Schmitt folds to lambda = 1.0");

    assert!(
        (res.lambda - 1.0).abs() < 1e-12,
        "Must land strictly at lambda = 1.0"
    );
    assert!(
        res.residual_inf < 1e-10,
        "Final residual {:.3e} must be < 1e-10",
        res.residual_inf
    );
    assert!(
        res.turning_points >= 2,
        "Expected >= 2 turning points (dlambda/ds sign changes) on snapback curve, got {}",
        res.turning_points
    );
}
