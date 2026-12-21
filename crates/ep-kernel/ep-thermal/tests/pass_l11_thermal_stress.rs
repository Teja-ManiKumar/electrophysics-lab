//! Pass L11 (TODO 5.1.1): `ep-thermal` (`pde`, `cryo`, `aging`) boundary-condition
//! stability, exact energy conservation, convergence invariance, and hostile-input stress tests.

use ep_core::admission::AdmissionController;
use ep_thermal::cryo::{collapsed_coherence_times, verified_cryostat, DilutionCryostat};
use ep_thermal::{
    black_em_mttf_hours, simulate_progressive_aging, tddb_mttf_hours, verified_materials,
    AgingComponentSpec, AgingMechanism, BoundaryMode, ProgressiveAgingRequest, Scheme,
    ThermalGrid2D, ThermalGrid3D,
};

#[test]
fn pass_l11_thermal_pde_energy_conservation_and_hostile_dt_guards() {
    let m = verified_materials().expect("verified materials");
    let adm = AdmissionController::new();
    let dx = 1e-3;
    let dt = 0.25; // ~28x 2D Cu FTCS limit

    // 1. 2D Backward Euler & Crank-Nicolson insulated exact energy conservation under 2500 K impulse.
    for scheme in [Scheme::BackwardEuler, Scheme::CrankNicolson] {
        let mut g = ThermalGrid2D::new(
            16,
            16,
            dx,
            1e-3,
            m.copper.rho_c(),
            m.copper.k_w_mk,
            300.0,
            0.0,
            BoundaryMode::Insulated,
            scheme,
            &adm,
        )
        .expect("admit 2D grid");
        g.temp[0] = 2500.0;
        g.temp[8 * 16 + 8] = 1800.0;
        let e0 = g.total_energy_j();

        // Hostile dt calls must be no-ops leaving field finite & conserved.
        for bad_dt in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let peak = g.step(bad_dt);
            assert!(peak.is_finite());
        }
        assert!((g.total_energy_j() - e0).abs() / e0 < 1e-14);

        for _ in 0..120 {
            let peak = g.step(dt);
            assert!(peak.is_finite());
        }
        let e1 = g.total_energy_j();
        assert!(
            (e1 - e0).abs() / e0 < 1e-10,
            "2D {scheme:?} insulated energy drift: e0={e0:.6e}, e1={e1:.6e}"
        );
    }

    // 2. 2D volumetric power energy balance: E_end - E_start == P_total * t_total.
    let mut gp = ThermalGrid2D::new(
        12,
        12,
        dx,
        1e-3,
        m.copper.rho_c(),
        m.copper.k_w_mk,
        300.0,
        0.0,
        BoundaryMode::Insulated,
        Scheme::BackwardEuler,
        &adm,
    )
    .expect("admit 2D powered grid");
    let mut p_vec = vec![0.0; 144];
    p_vec[6 * 12 + 6] = 2.5;
    p_vec[3 * 12 + 4] = 1.5;
    gp.power_w = Some(p_vec);
    let e_start = gp.total_energy_j();
    for _ in 0..40 {
        gp.step(0.05);
    }
    let expected_de = (2.5 + 1.5) * (40.0 * 0.05);
    let actual_de = gp.total_energy_j() - e_start;
    assert!(
        ((actual_de - expected_de) / expected_de).abs() < 1e-9,
        "2D power energy balance mismatch: actual={actual_de:.6e} expected={expected_de:.6e}"
    );

    // 3. 3D Backward Euler insulated conservation + Dirichlet maximum principle + hostile dt.
    let mut g3 = ThermalGrid3D::new(
        6,
        6,
        6,
        dx,
        m.copper.rho_c(),
        m.copper.k_w_mk,
        300.0,
        0.0,
        BoundaryMode::Insulated,
        Scheme::BackwardEuler,
        &adm,
    )
    .expect("admit 3D grid");
    g3.temp[3 * 36 + 3 * 6 + 3] = 1600.0;
    let sum0: f64 = g3.temp.iter().sum();
    for bad_dt in [0.0, -0.5, f64::NAN, f64::INFINITY] {
        assert!(g3.step(bad_dt).is_finite());
    }
    for _ in 0..60 {
        assert!(g3.step(dt).is_finite());
    }
    let sum1: f64 = g3.temp.iter().sum();
    assert!((sum1 - sum0).abs() / sum0 < 1e-10, "3D insulated sum drift");

    let mut g3d = ThermalGrid3D::new(
        6,
        6,
        6,
        dx,
        m.copper.rho_c(),
        m.copper.k_w_mk,
        300.0,
        0.0,
        BoundaryMode::DirichletAmbient,
        Scheme::BackwardEuler,
        &adm,
    )
    .expect("admit 3D dirichlet grid");
    g3d.temp[3 * 36 + 3 * 6 + 3] = 900.0;
    let mut prev_max = 900.0;
    for _ in 0..40 {
        let cur_max = g3d.step(0.02);
        assert!(cur_max <= prev_max + 1e-9 && cur_max >= 300.0 - 1e-9);
        assert!(g3d
            .temp
            .iter()
            .all(|&t| (300.0 - 1e-9..=900.0 + 1e-9).contains(&t)));
        prev_max = cur_max;
    }
}

#[test]
fn pass_l11_thermal_cn_temporal_convergence_invariance() {
    let m = verified_materials().expect("verified materials");
    let adm = AdmissionController::new();
    let run_cn = |n_steps: usize| -> f64 {
        let mut g = ThermalGrid2D::new(
            15,
            15,
            1e-3,
            1e-3,
            m.copper.rho_c(),
            m.copper.k_w_mk,
            300.0,
            0.0,
            BoundaryMode::DirichletAmbient,
            Scheme::CrankNicolson,
            &adm,
        )
        .expect("admit CN grid");
        for y in 1..14 {
            for x in 1..14 {
                let sx = (std::f64::consts::PI * x as f64 / 14.0).sin();
                let sy = (std::f64::consts::PI * y as f64 / 14.0).sin();
                g.temp[y * 15 + x] = 300.0 + 200.0 * sx * sy;
            }
        }
        let dt = 0.04 / n_steps as f64;
        for _ in 0..n_steps {
            g.step(dt);
        }
        g.temp[7 * 15 + 7]
    };

    let t_coarse = run_cn(4);
    let t_med = run_cn(8);
    let t_fine = run_cn(32);
    let err_coarse = (t_coarse - t_fine).abs();
    let err_med = (t_med - t_fine).abs();
    assert!(
        err_med < err_coarse * 0.35,
        "Crank-Nicolson temporal refinement did not converge cleanly: coarse_err={err_coarse:.4e}, med_err={err_med:.4e}"
    );
}

#[test]
fn pass_l11_cryo_and_aging_hostile_inputs_and_physical_monotonicity() {
    let spec = verified_cryostat().expect("verified cryostat");
    let mut cryo = DilutionCryostat::new(spec.clone(), 5e-3, 0.015, 0.015).expect("init cryo");

    // Hostile step inputs must never NaN-poison or hang the ODE substep loop.
    for (dt, load) in [
        (f64::NAN, 1e-6),
        (-2.0, 1e-6),
        (f64::INFINITY, 1e-6),
        (1.0, f64::NAN),
        (1.0, f64::INFINITY),
    ] {
        let s = cryo.step(dt, load);
        assert!(s.temp_k.is_finite() && s.temp_k >= 0.015);
    }

    // Quench excursion above Al Tc cooling capacity collapses superconducting coherence, then recovers.
    let quench_load_w = cryo.cooling_power_w(spec.al_transition_k) + 0.05;
    assert!(cryo.is_quench(50e-3));
    assert!(cryo.is_quench(quench_load_w));
    for _ in 0..10 {
        cryo.step(0.1, quench_load_w);
    }
    assert!(cryo.superconducting_collapsed());
    let (t1_cold, t2_cold) = collapsed_coherence_times(100.0, 80.0, 0.015, spec.al_transition_k);
    assert_eq!((t1_cold, t2_cold), (100.0, 80.0));
    let (t1_q, t2_q) = collapsed_coherence_times(100.0, 80.0, cryo.temp_k(), spec.al_transition_k);
    assert!(
        t1_q < 100.0 && t2_q < 80.0 && t1_q >= 1e-3 && t2_q >= 1e-3,
        "expected BCS-collapsed coherence times (us) at T={:.3} K, got ({t1_q}, {t2_q})",
        cryo.temp_k()
    );
    let (t1_floor, t2_floor) = collapsed_coherence_times(100.0, 80.0, 1000.0, spec.al_transition_k);
    assert_eq!((t1_floor, t2_floor), (1e-3, 1e-3));

    for _ in 0..60 {
        cryo.step(5.0, 1e-6);
    }
    assert!(
        cryo.temp_k() < 0.25,
        "cryostat must cool back down once heat load drops"
    );

    // Aging hostile guards: below absolute zero, NaN/zero temp_k in analytic MTTFs.
    assert!(black_em_mttf_hours(1e6, 500.0, 3000.0, 1e5, 1.5, 0.8, 0.0).is_none());
    assert!(black_em_mttf_hours(f64::NAN, 500.0, 3000.0, 1e5, 1.5, 0.8, 350.0).is_none());
    assert!(black_em_mttf_hours(1e4, 100.0, 3000.0, 1e5, 1.5, 0.8, 350.0).is_none()); // Blech immortal
    assert!(tddb_mttf_hours(5.0, 1e6, 1.0, 0.7, 0.0).is_infinite());

    let mk_req = |t_amb_c: f64| ProgressiveAgingRequest {
        t_amb_c,
        dt_hours: 100.0,
        steps: 200,
        components: vec![AgingComponentSpec {
            id: "M1_VIA".into(),
            mechanism: AgingMechanism::InterconnectEm,
            r0_ohm: 0.5,
            current_a: 0.05,
            cross_section_um2: 1.0,
            length_um: 1000.0,
            blech_crit_a_per_cm: 3000.0,
            em_a_hours: 1.0e5,
            em_n: 1.5,
            em_ea_ev: 0.80,
            oxide_field_mv_per_cm: 5.0,
            tddb_a_hours: 1.0e6,
            tddb_gamma_cm_per_mv: 1.0,
            tddb_ea_ev: 0.70,
            bti_a_v: 0.01,
            bti_time_exp: 0.2,
            bti_ea_ev: 0.15,
            vth_shift_limit_v: 0.1,
            r_th_c_per_w: 80.0,
            t_max_c: 200.0,
            em_resistance_gain: 1.5,
        }],
        edges: Vec::new(),
    };
    assert!(simulate_progressive_aging(&mk_req(-300.0)).is_err());

    let cool = simulate_progressive_aging(&mk_req(40.0)).expect("40C aging");
    let hot = simulate_progressive_aging(&mk_req(125.0)).expect("125C aging");
    assert!(
        hot.components[0].final_damage >= cool.components[0].final_damage,
        "higher ambient temperature must accelerate Arrhenius aging"
    );
}
