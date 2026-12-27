//! TODO V3-024 — 2D Semiconductor Drift-Diffusion TCAD PDE Solver & Adjoint Sensitivity Oracles:
//! 1. 2D PN junction diode: built-in potential V_bi, analytic depletion width W_d, zero net current
//!    at thermal equilibrium (|I| < 1e-18 A), strict positivity (n > 0, p > 0), discrete flux
//!    conservation, C-V extraction, and ideal exponential slope q/(k_B T) over 8 decades of current.
//! 2. 2D planar NMOS transistor: threshold turn-on, channel pinch-off near drain, and current saturation.
//! 3. O(1)-solve sparse adjoint sensitivity J^T * lambda = grad_x(phi) verified vs. central FD across 20 parameters.

use ep_circuit::sensitivity::compute_adjoint_sensitivity;
use ep_circuit::sparse::{SparseLuFactor, SparseTripletBuilder};
use ep_circuit::tcad_2d::{
    bernoulli, estimate_avalanche_breakdown_v, extract_pn_capacitance_cv, solve_planar_mosfet_2d,
    solve_pn_diode_2d, step_transient_electron_2d, Mesh2D, PlanarMosfet2DSpec, PnDiode2DSpec,
    SiliconParams,
};

#[test]
fn v3_024_pn_junction_2d_equilibrium_depletion_8_decade_slope_and_cv() {
    // Verify Bernoulli identity B(x) - B(-x) = -x across Taylor & asymptotic regimes
    for &x in &[-50.0, -5.0, -1e-5, 0.0, 1e-5, 5.0, 50.0] {
        let diff = (bernoulli(x) - bernoulli(-x)) + x;
        assert!(
            diff.abs() < 1e-11,
            "Bernoulli identity failed at x={x}: diff={diff:.3e}"
        );
    }

    let mat = SiliconParams {
        tau_n_s: 1.0e-3,
        tau_p_s: 1.0e-3,
        ..SiliconParams::default()
    };
    let xs = Mesh2D::graded_axis(0.0, 4.0e-4, 2.0e-4, 65, 3.0);
    let ys = vec![0.0, 1.0e-4, 2.0e-4];
    let mesh = Mesh2D::new(xs, ys).unwrap();

    let diode = PnDiode2DSpec {
        mesh,
        x_junction_cm: 2.0e-4,
        na_cm3: 1.0e16,
        nd_cm3: 1.0e16,
        width_z_cm: 1.0e-2, // 100 um depth
        mat,
    };

    // 1. Thermal equilibrium (V_bias = 0): V_bi, W_d, zero net current < 1e-18 A, positivity
    let eq = solve_pn_diode_2d(&diode, 0.0, None).expect("Equilibrium 2D PN diode must converge");
    assert!(eq.converged);
    assert!(
        eq.terminal_current_a.abs() < 1e-18,
        "Thermal equilibrium current {:.3e} A must be < 1e-18 A",
        eq.terminal_current_a
    );
    assert!(eq.n_cm3.iter().all(|&v| v > 0.0) && eq.p_cm3.iter().all(|&v| v > 0.0));

    let nx = diode.mesh.nx();
    let j_mid = diode.mesh.ny() / 2;
    let v_bi_sim = eq.psi_v[diode.mesh.idx(nx - 1, j_mid)] - eq.psi_v[diode.mesh.idx(0, j_mid)];
    let v_bi_analytic = diode.built_in_potential_v();
    assert!(
        (v_bi_sim - v_bi_analytic).abs() < 1e-4,
        "Simulated V_bi={v_bi_sim:.5} V vs analytic {v_bi_analytic:.5} V"
    );

    // Measure depletion width where majority carrier density drops below 50% of doping
    let mut x_dep_l = diode.x_junction_cm;
    let mut x_dep_r = diode.x_junction_cm;
    for i in 0..nx {
        let x = diode.mesh.xs_cm[i];
        let k = diode.mesh.idx(i, j_mid);
        if x < diode.x_junction_cm && eq.p_cm3[k] < 0.5 * diode.na_cm3 {
            x_dep_l = x_dep_l.min(x);
        }
        if x > diode.x_junction_cm && eq.n_cm3[k] < 0.5 * diode.nd_cm3 {
            x_dep_r = x_dep_r.max(x);
        }
    }
    let wd_sim = x_dep_r - x_dep_l;
    let wd_analytic = diode.analytic_depletion_width_cm(0.0);
    let wd_rel_err = ((wd_sim - wd_analytic) / wd_analytic).abs();
    assert!(
        wd_rel_err < 0.15,
        "Depletion width W_d={wd_sim:.3e} cm vs analytic {wd_analytic:.3e} cm (err={:.1}%)",
        wd_rel_err * 100.0
    );

    // 2. Ideal exponential slope q/(k_B T) over > 8 decades of current (V_a = 0.10 V -> 0.60 V)
    let vt = mat.vt();
    let v_low = 0.10;
    let v_mid = 0.35;
    let v_high = 0.60; // exp(0.50 / 0.02585) ~ 2.5e8 (> 8.3 decades)
    let s_low = solve_pn_diode_2d(&diode, v_low, Some(&eq.psi_v)).expect("V=0.10 V");
    let s_mid = solve_pn_diode_2d(&diode, v_mid, Some(&s_low.psi_v)).expect("V=0.35 V");
    let s_high = solve_pn_diode_2d(&diode, v_high, Some(&s_mid.psi_v)).expect("V=0.60 V");

    assert!(s_low.terminal_current_a > 0.0 && s_high.terminal_current_a > 0.0);
    let decades = (s_high.terminal_current_a / s_low.terminal_current_a).log10();
    assert!(
        decades >= 8.0,
        "Forward I-V must span >= 8 decades of current (measured {decades:.2} decades)"
    );
    let ideality =
        ((v_high - v_low) / vt) / (s_high.terminal_current_a / s_low.terminal_current_a).ln();
    assert!(
        (ideality - 1.0).abs() < 0.05,
        "Ideality factor n={ideality:.4} must match ideal q/(k_B T) slope (1.00 +/- 0.05)"
    );
    assert!(
        s_high.max_flux_conservation_err < 1e-6,
        "Discrete flux conservation error {:.3e} must be < 1e-6",
        s_high.max_flux_conservation_err
    );

    // 3. Quasi-static C-V extraction (capacitance decreases under reverse bias) & transient step positivity
    let c_zero = extract_pn_capacitance_cv(&diode, 0.0, 1e-3).expect("C(0)");
    let c_rev = extract_pn_capacitance_cv(&diode, -2.0, 1e-3).expect("C(-2V)");
    assert!(
        c_zero > c_rev && c_rev > 0.0,
        "C(0V)={c_zero:.3e} F must exceed C(-2V)={c_rev:.3e} F"
    );

    let n_tran = step_transient_electron_2d(
        &diode.mesh,
        &mat,
        &eq.psi_v,
        &eq.n_cm3,
        &[(0, eq.n_cm3[0]), (nx - 1, eq.n_cm3[nx - 1])],
        1e-11,
    );
    assert!(n_tran.iter().all(|&v| v > 0.0 && v.is_finite()));

    let v_br = estimate_avalanche_breakdown_v(&diode).expect("Breakdown voltage");
    assert!(
        v_br > 15.0 && v_br < 110.0,
        "Silicon 1e16 PN breakdown {v_br:.1} V out of physical range"
    );
}

#[test]
fn v3_024_planar_mosfet_2d_threshold_pinchoff_and_saturation() {
    let mat = SiliconParams {
        tau_n_s: 1.0e-3,
        tau_p_s: 1.0e-3,
        ..SiliconParams::default()
    };
    let xs = vec![
        0.0, 0.1e-4, 0.2e-4, 0.25e-4, 0.30e-4, 0.35e-4, 0.40e-4, 0.45e-4, 0.50e-4, 0.55e-4,
        0.60e-4, 0.65e-4, 0.70e-4, 0.75e-4, 0.80e-4, 0.90e-4, 1.00e-4,
    ];
    let ys = vec![0.0, 0.01e-4, 0.025e-4, 0.05e-4, 0.10e-4, 0.20e-4, 0.40e-4];
    let mesh = Mesh2D::new(xs, ys).unwrap();

    let mos = PlanarMosfet2DSpec {
        mesh,
        x_src_end_cm: 0.20e-4,
        x_drn_start_cm: 0.80e-4,
        y_junction_cm: 0.05e-4,
        na_sub_cm3: 5.0e16,
        nd_sd_cm3: 5.0e18,
        t_ox_cm: 10.0e-7, // 10 nm oxide
        v_fb_v: -0.8,
        width_z_cm: 1.0e-4, // 1 um width
        mat,
    };

    // 1. Subthreshold (V_gs = -0.2 V) vs Strong Inversion (V_gs = 1.2 V) at V_ds = 0.1 V
    let off = solve_planar_mosfet_2d(&mos, -0.2, 0.1, None).expect("MOSFET off state");
    let lin1 = solve_planar_mosfet_2d(&mos, 1.2, 0.1, Some(&off.psi_v)).expect("MOSFET Vds=0.1V");
    let lin2 = solve_planar_mosfet_2d(&mos, 1.2, 0.2, Some(&lin1.psi_v)).expect("MOSFET Vds=0.2V");
    let sat1 = solve_planar_mosfet_2d(&mos, 1.2, 1.2, Some(&lin2.psi_v)).expect("MOSFET Vds=1.2V");
    let sat2 = solve_planar_mosfet_2d(&mos, 1.2, 1.8, Some(&sat1.psi_v)).expect("MOSFET Vds=1.8V");

    assert!(off.n_cm3.iter().all(|&v| v > 0.0) && sat2.n_cm3.iter().all(|&v| v > 0.0));
    assert!(
        lin1.terminal_current_a > off.terminal_current_a * 1e3,
        "On/off ratio must exceed 1e3 (I_on={:.3e}, I_off={:.3e})",
        lin1.terminal_current_a,
        off.terminal_current_a
    );

    // 2. Pinch-off: drain-end surface electron density drops sharply below source-end in saturation
    let n_src_ch = sat2.n_cm3[mos.mesh.idx(4, 0)];
    let n_drn_ch = sat2.n_cm3[mos.mesh.idx(12, 0)];
    assert!(
        n_drn_ch < n_src_ch * 0.2,
        "Channel must pinch off near drain in saturation (n_src={n_src_ch:.3e}, n_drn={n_drn_ch:.3e})"
    );

    // 3. Saturation: output conductance in saturation is much smaller than linear conductance
    let g_lin = (lin2.terminal_current_a - lin1.terminal_current_a) / 0.1;
    let g_sat = (sat2.terminal_current_a - sat1.terminal_current_a) / 0.6;
    assert!(
        g_lin > 0.0 && g_sat.abs() < 0.35 * g_lin,
        "MOSFET must saturate (g_lin={g_lin:.3e} S, g_sat={g_sat:.3e} S)"
    );
}

#[test]
fn v3_024_adjoint_sensitivity_o1_solve_matches_central_fd_across_20_params() {
    // 20-section resistor ladder driven by 1.0 V at node 0, with M = 20 conductances p_0..p_19.
    // Objective: phi(x, p) = x[19] (output voltage at far end of ladder).
    let n = 20usize;
    let params: Vec<f64> = (0..n).map(|k| 1.0 + 0.1 * (k as f64)).collect();

    let assemble = |p: &[f64]| -> (ep_circuit::sparse::SparseCscMatrix, Vec<f64>) {
        let mut bld = SparseTripletBuilder::with_capacity(n, 3 * n);
        let mut rhs = vec![0.0_f64; n];
        for (i, &pi) in p.iter().enumerate().take(n) {
            let mut diag = pi;
            if i == 0 {
                diag += 1.0;
                rhs[0] = 1.0;
            } else {
                diag += 1.0;
                bld.add(i, i - 1, -1.0);
            }
            if i + 1 < n {
                diag += 1.0;
                bld.add(i, i + 1, -1.0);
            }
            bld.add(i, i, diag);
        }
        (bld.to_csc(), rhs)
    };

    let (j_csc, rhs) = assemble(&params);
    let x = SparseLuFactor::factorize(&j_csc).solve(&rhs);

    let mut grad_x = vec![0.0_f64; n];
    grad_x[n - 1] = 1.0;

    let mut dr_dp_cols = Vec::with_capacity(n);
    for (m, &xm) in x.iter().enumerate() {
        let mut col = vec![0.0_f64; n];
        col[m] = xm;
        dr_dp_cols.push(col);
    }
    let dphi_dp_direct = vec![0.0_f64; n];

    let adj = compute_adjoint_sensitivity(&j_csc, &grad_x, &dr_dp_cols, &dphi_dp_direct)
        .expect("Adjoint sensitivity must converge");
    assert_eq!(
        adj.linear_solves, 1,
        "Adjoint method must require exactly 1 linear solve"
    );
    assert!(adj.adjoint_residual_inf < 1e-12);

    let eps = 1e-6;
    for m in 0..n {
        let mut pp = params.clone();
        let mut pm = params.clone();
        pp[m] += eps;
        pm[m] -= eps;
        let (jp, rp) = assemble(&pp);
        let (jm, rm) = assemble(&pm);
        let xp = SparseLuFactor::factorize(&jp).solve(&rp);
        let xm = SparseLuFactor::factorize(&jm).solve(&rm);
        let fd_grad = (xp[n - 1] - xm[n - 1]) / (2.0 * eps);
        let rel_err = (adj.sensitivities[m] - fd_grad).abs() / fd_grad.abs().max(1e-12);
        assert!(
            rel_err < 1e-7,
            "Parameter {m}: adjoint {:.9e} vs central FD {:.9e} (rel_err={rel_err:.3e})",
            adj.sensitivities[m],
            fd_grad
        );
    }
}
