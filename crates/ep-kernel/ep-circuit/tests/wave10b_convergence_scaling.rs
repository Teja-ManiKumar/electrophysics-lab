//! Wave 10B (#183) — SPICE Convergence Stack, Adaptive TR-BDF2 LTE,
//! .SUBCKT PARAMS: / BSIM4 Fidelity, and 1,000+ Node Sparse LU Scaling Tests.

use ep_circuit::{
    fetlim, kcl_max_residual, parse_spice, pn_vcrit, pnjlim, run_spice_tran_adaptive, solve_dc,
    solve_dc_batch, solve_dc_homotopy, AdaptiveTranOptions, BsimModelId, DiodeParams, ElementKind,
    HomotopyStage, MosfetModel, Netlist, SolveOptions, VT_300K,
};
use ep_core::admission::AdmissionController;

#[test]
fn pnjlim_and_fetlim_bound_exponential_excursions() {
    let vcrit = pn_vcrit(VT_300K, 1e-14);
    assert!(vcrit > 0.55 && vcrit < 0.75, "vcrit={vcrit}");

    // Huge forward jump (0.5V -> 50V) is logarithmically clamped instead of blowing up exp().
    let limited = pnjlim(50.0, 0.5, VT_300K, vcrit);
    assert!(limited > 0.5 && limited < 0.85, "limited={limited}");

    // Small update below 2*Vt passes through unmodified.
    let small = pnjlim(0.62, 0.60, VT_300K, vcrit);
    assert!((small - 0.62).abs() < 1e-12);

    // MOSFET gate jump across threshold is clamped near Vto + 0.5V.
    let f_lim = fetlim(10.0, 0.0, 0.7);
    assert!((f_lim - 1.2).abs() < 1e-12, "f_lim={f_lim}");
}

#[test]
fn subckt_params_continuations_and_bsim4_model_binding() {
    let deck = "\
* Wave 10B: + continuations, .SUBCKT PARAMS:, and SKY130A BSIM4 binding
.subckt div2 in out gnd PARAMS: rtop=1k rbot=1k
R1 in out {rtop}
+ ; inline comment on continuation
R2 out gnd {rbot}
.ends
Vdd vdd 0 DC 1.8
X1 vdd mid 0 div2 PARAMS: rtop=1k rbot=2k
.model sky130_fd_pr__nfet_01v8 NMOS (LEVEL=54
+ VTO=0.45)
M1 drain mid 0 0 sky130_fd_pr__nfet_01v8 W=1u L=0.15u
Rload vdd drain 2k
.end
";
    let nl = parse_spice(deck).expect("parse Wave 10B SPICE deck");
    let m_el = nl
        .elements
        .iter()
        .find(|e| e.kind == ElementKind::Mosfet)
        .expect("MOSFET present");
    assert_eq!(
        m_el.mosfet.as_ref().unwrap().model,
        MosfetModel::Bsim(BsimModelId::Sky130aNfet01v8)
    );

    let (sol, info) = solve_dc_homotopy(&nl, &SolveOptions::default(), &AdmissionController::new())
        .expect("solve SKY130A BSIM4 + .SUBCKT PARAMS:");
    assert!(sol.converged, "residual={:.3e}", sol.residual_norm);
    assert!(kcl_max_residual(&nl, &sol) < 1e-9);
    assert_ne!(info.winning_stage, HomotopyStage::Failed);

    let mid_idx = nl.node_index("mid").unwrap();
    assert!(
        (sol.node_voltages[mid_idx] - 1.2).abs() < 1e-6,
        "mid voltage={}",
        sol.node_voltages[mid_idx]
    );
    let drain_idx = nl.node_index("drain").unwrap();
    assert!(
        sol.node_voltages[drain_idx] > 0.05 && sol.node_voltages[drain_idx] < 1.75,
        "BSIM4 drain={}",
        sol.node_voltages[drain_idx]
    );

    // Honest fail-closed guard for uncharacterized ASAP7 BSIM-CMG in SPICE deck.
    let asap_deck = "\
Vdd vdd 0 DC 0.7
M1 vdd vdd 0 0 asap7_nfet_rvt W=0.2u L=0.02u
.end
";
    let asap_nl = parse_spice(asap_deck).expect("parse ASAP7 deck");
    assert!(solve_dc(
        &asap_nl,
        &SolveOptions::default(),
        &AdmissionController::new()
    )
    .is_err());
}

#[test]
fn adaptive_trbdf2_lte_hits_breakpoints_and_matches_exact_rc_and_rectifier() {
    // 1. Stiff RC step with PULSE(0 5 100u 1u 1u 2m 5m): exact tau = 1 ms.
    let rc_deck = "\
Vin in 0 PULSE(0 5 100u 1u 1u 2m 5m)
R1 in out 1k
C1 out 0 1u
.end
";
    let cfg = AdaptiveTranOptions::standard(1.5e-3, 1e-4);
    let rep = run_spice_tran_adaptive(rc_deck, &["out"], &cfg).expect("adaptive RC TRAN");
    assert!(rep.breakpoints_hit >= 2, "must land on PULSE corners");
    assert!(rep.accepted_steps >= 15);
    assert!(rep.max_residual_norm < 1e-8);
    // At t = 1.101 ms (1.0 ms after rise completes), V_out ≈ 5 * (1 - e^-1) ≈ 3.1606 V.
    let mut best_v = 0.0;
    let mut best_dt = f64::INFINITY;
    for (&t, &v) in rep.times_s.iter().zip(rep.node_waveforms["out"].iter()) {
        let d = (t - 1.101e-3).abs();
        if d < best_dt {
            best_dt = d;
            best_v = v;
        }
    }
    let expected = 5.0 * (1.0 - (-1.0_f64).exp());
    assert!(
        (best_v - expected).abs() < 0.08,
        "adaptive RC v={best_v} vs expected={expected} (dt={best_dt:.3e})"
    );

    // 2. Nonlinear half-wave diode rectifier with smoothing capacitor.
    let rect_deck = "\
Vin in 0 SIN(0 5 1000)
D1 in out D1N4148
Rload out 0 1k
Cfilt out 0 4.7u
.model D1N4148 D(IS=2.52e-9 N=1.752 RS=0.568)
.end
";
    let rect_cfg = AdaptiveTranOptions::standard(3.0e-3, 2e-5);
    let rect_rep =
        run_spice_tran_adaptive(rect_deck, &["out"], &rect_cfg).expect("adaptive rectifier TRAN");
    assert!(rect_rep.max_residual_norm < 1e-8);
    let v_peak = rect_rep.node_waveforms["out"]
        .iter()
        .copied()
        .fold(0.0_f64, f64::max);
    assert!(
        v_peak > 4.0 && v_peak < 4.5,
        "rectifier peak={v_peak} outside [4.0, 4.5]V"
    );
}

#[test]
fn sparse_lu_scales_to_1050_node_nonlinear_diode_ladder_and_1024_node_2d_mesh() {
    // 1. Default interactive admission still strictly enforces 64-node Lean-4 cap.
    let n_stages = 1_050usize;
    let mut ladder = Netlist::new(&["0"]);
    ladder.ensure_node("n0");
    ladder.add_v_source("n0", "0", 5.0, "Vin");
    for k in 0..n_stages {
        let a = format!("n{k}");
        let b = format!("n{}", k + 1);
        ladder.ensure_node(&b);
        ladder.add_resistor(&a, &b, 10.0, &format!("R_s{k}"));
        if k % 5 == 0 {
            ladder.add_diode(&b, "0", DiodeParams::signal_1n4148(), &format!("D{k}"));
        }
        ladder.add_resistor(&b, "0", 2_000.0, &format!("R_g{k}"));
    }
    assert!(ladder.n_nodes() >= 1_050);
    assert!(
        solve_dc(
            &ladder,
            &SolveOptions::default(),
            &AdmissionController::new()
        )
        .is_err(),
        "interactive 64-node admission must remain fail-closed"
    );

    let (sol, info) = solve_dc_batch(&ladder, &SolveOptions::default()).expect("1,050-node ladder");
    assert!(sol.converged, "residual={:.3e}", sol.residual_norm);
    assert!(
        kcl_max_residual(&ladder, &sol) < 1e-8,
        "KCL={:.3e}",
        kcl_max_residual(&ladder, &sol)
    );
    let dense_entries = ladder.n_nodes() * ladder.n_nodes();
    let sparse_entries = info.sparse_nnz_l + info.sparse_nnz_u;
    assert!(
        (sparse_entries as f64) / (dense_entries as f64) < 0.02,
        "expected O(N) sparse fill on 1,050-node ladder, got {sparse_entries}/{dense_entries}"
    );

    // 2. 32x32 = 1,024-node 2D nonlinear diode-clamped power-grid mesh.
    let side = 32usize;
    let mut mesh = Netlist::new(&["0"]);
    for y in 0..side {
        for x in 0..side {
            mesh.ensure_node(&format!("g_{x}_{y}"));
        }
    }
    mesh.add_v_source("g_0_0", "0", 3.3, "Vdd");
    for y in 0..side {
        for x in 0..side {
            let cur = format!("g_{x}_{y}");
            if x + 1 < side {
                mesh.add_resistor(
                    &cur,
                    &format!("g_{}_{y}", x + 1),
                    2.0,
                    &format!("Rx_{x}_{y}"),
                );
            }
            if y + 1 < side {
                mesh.add_resistor(
                    &cur,
                    &format!("g_{x}_{}", y + 1),
                    2.0,
                    &format!("Ry_{x}_{y}"),
                );
            }
            if (x + y) % 8 == 0 && !(x == 0 && y == 0) {
                mesh.add_diode(
                    &cur,
                    "0",
                    DiodeParams::signal_1n4148(),
                    &format!("D_{x}_{y}"),
                );
            }
            if x == side - 1 && y == side - 1 {
                mesh.add_resistor(&cur, "0", 50.0, "R_sink");
            }
        }
    }
    assert_eq!(mesh.n_nodes(), side * side + 1);
    let (msol, minfo) =
        solve_dc_batch(&mesh, &SolveOptions::default()).expect("1,024-node 2D mesh");
    assert!(msol.converged, "mesh residual={:.3e}", msol.residual_norm);
    assert!(kcl_max_residual(&mesh, &msol) < 1e-8);
    assert!(
        (minfo.sparse_nnz_l + minfo.sparse_nnz_u) < 120_000,
        "2D mesh sparse fill unexpectedly large: L={} U={}",
        minfo.sparse_nnz_l,
        minfo.sparse_nnz_u
    );
}
