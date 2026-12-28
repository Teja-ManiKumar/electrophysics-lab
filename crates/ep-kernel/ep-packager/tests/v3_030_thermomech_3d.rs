//! TODO V3-030 — 3D Thermo-Elastic Navier-Cauchy FEM, Timoshenko Strip & Solder Fatigue Oracles.

use ep_packager::thermomech::{
    coffin_manson_fatigue_cycles, engelmaier_solder_fatigue_cycles,
    timoshenko_bimaterial_curvature, DispAxis, EngelmaierInputs, ThermoElasticMaterial,
    ThermoMechFem3D,
};

#[test]
fn v3_030_timoshenko_bimaterial_strip_curvature_under_1pct_and_rigid_body_equilibrium() {
    // Silicon die (bottom h1 = 0.5 mm) bonded to Copper heat spreader (top h2 = 0.5 mm), L = 20 mm
    let length = 20.0e-3;
    let width = 1.0e-3;
    let h1 = 0.5e-3;
    let h2 = 0.5e-3;
    let si = ThermoElasticMaterial::silicon_die();
    let cu = ThermoElasticMaterial::copper();
    let dt_k = 100.0;
    let t_ref = 300.0;

    let (nx, ny, nz) = (12usize, 1usize, 4usize);
    let mut fem = ThermoMechFem3D::uniform_box(nx, ny, nz, length, width, h1 + h2, si).unwrap();
    fem.set_region_material(0, nx, 0, ny, nz / 2, nz, cu)
        .unwrap();

    // Symmetry plane at x = 0 (ux = 0) + minimal vertical/transverse pin at neutral interface z = nz/2
    for j in 0..=ny {
        for k in 0..=nz {
            fem.fix_node_dof(0, j, k, DispAxis::X, 0.0);
        }
    }
    fem.fix_node_dof(0, 0, nz / 2, DispAxis::Y, 0.0);
    fem.fix_node_dof(0, 0, nz / 2, DispAxis::Z, 0.0);
    fem.fix_node_dof(0, ny, nz / 2, DispAxis::Z, 0.0);

    let temps = vec![t_ref + dt_k; fem.n_nodes()];
    let res = fem.solve_thermal_stress(&temps, t_ref).unwrap();

    // Compare tip deflection curvature kappa = -2 * uz(L) / L^2 against exact Timoshenko (1925) formula
    let n_tip0 = fem.node_id(nx, 0, nz / 2);
    let n_tip1 = fem.node_id(nx, ny, nz / 2);
    let uz_tip = 0.5 * (res.displacements_m[3 * n_tip0 + 2] + res.displacements_m[3 * n_tip1 + 2]);
    let kappa_fem = -2.0 * uz_tip / (length * length);
    let kappa_exact = timoshenko_bimaterial_curvature(
        si.youngs_modulus_pa,
        h1,
        si.cte_per_k,
        cu.youngs_modulus_pa,
        h2,
        cu.cte_per_k,
        dt_k,
    )
    .unwrap();

    let rel_err = (kappa_fem - kappa_exact).abs() / kappa_exact.abs();
    assert!(
        rel_err < 0.01,
        "Timoshenko curvature FEM={kappa_fem:.6} vs exact={kappa_exact:.6} (err={:.3}% must be < 1%)",
        rel_err * 100.0
    );
    assert!(
        res.max_von_mises_pa > 50.0e6 && res.max_von_mises_pa < 400.0e6,
        "Si/Cu interface von Mises stress {:.1} MPa out of physical range",
        res.max_von_mises_pa / 1e6
    );

    // Hard invariant: rigid-body equilibrium sum(R) = 0 and sum(r x R) = 0
    let f_scale = res.thermal_load_norm_n.max(1.0);
    let r_norm = (res.reaction_force_sum_n[0].powi(2)
        + res.reaction_force_sum_n[1].powi(2)
        + res.reaction_force_sum_n[2].powi(2))
    .sqrt();
    let m_norm = (res.reaction_moment_sum_nm[0].powi(2)
        + res.reaction_moment_sum_nm[1].powi(2)
        + res.reaction_moment_sum_nm[2].powi(2))
    .sqrt();
    assert!(
        r_norm / f_scale < 1e-10,
        "Rigid-body force equilibrium violated: ||sum R||={r_norm:.3e} N"
    );
    assert!(
        m_norm / (f_scale * length) < 1e-10,
        "Rigid-body moment equilibrium violated: ||sum M||={m_norm:.3e} N*m"
    );
}

#[test]
fn v3_030_free_expansion_zero_stress_and_clamped_bar_exact_axial_stress() {
    let cu = ThermoElasticMaterial::copper();
    let dt_k = 80.0;
    let t_ref = 300.0;

    // 1. Free isostatic cube: u = alpha * dT * x, zero stress everywhere
    let mut free_cube = ThermoMechFem3D::uniform_box(3, 3, 3, 0.01, 0.01, 0.01, cu).unwrap();
    free_cube.apply_isostatic_321_support();
    let temps = vec![t_ref + dt_k; free_cube.n_nodes()];
    let res_free = free_cube.solve_thermal_stress(&temps, t_ref).unwrap();

    let corner = free_cube.node_id(3, 3, 3);
    let expected_disp = cu.cte_per_k * dt_k * 0.01;
    assert!((res_free.displacements_m[3 * corner] - expected_disp).abs() < 1e-12);
    assert!((res_free.displacements_m[3 * corner + 1] - expected_disp).abs() < 1e-12);
    assert!((res_free.displacements_m[3 * corner + 2] - expected_disp).abs() < 1e-12);
    assert!(
        res_free.max_von_mises_pa < 1e-3,
        "Free thermal expansion must produce zero stress, got {:.3e} Pa",
        res_free.max_von_mises_pa
    );

    // 2. Axially clamped bar (ux = 0 at x=0 and x=L, free lateral Poisson expansion):
    //    exact sigma_xx = -E * alpha * dT, sigma_yy = sigma_zz = 0, sigma_vM = E * alpha * dT
    let mut bar = ThermoMechFem3D::uniform_box(6, 2, 2, 0.02, 0.004, 0.004, cu).unwrap();
    for j in 0..=2 {
        for k in 0..=2 {
            bar.fix_node_dof(0, j, k, DispAxis::X, 0.0);
            bar.fix_node_dof(6, j, k, DispAxis::X, 0.0);
        }
    }
    bar.fix_node_dof(0, 0, 0, DispAxis::Y, 0.0);
    bar.fix_node_dof(0, 0, 0, DispAxis::Z, 0.0);
    bar.fix_node_dof(0, 2, 0, DispAxis::Z, 0.0);

    let res_bar = bar
        .solve_thermal_stress(&vec![t_ref + dt_k; bar.n_nodes()], t_ref)
        .unwrap();
    let exact_sigma_xx = -cu.youngs_modulus_pa * cu.cte_per_k * dt_k;
    for st in &res_bar.element_stresses {
        assert!(
            (st.s_xx_pa - exact_sigma_xx).abs() / exact_sigma_xx.abs() < 1e-10,
            "Clamped bar sigma_xx={:.3e} vs exact {:.3e}",
            st.s_xx_pa,
            exact_sigma_xx
        );
        assert!(
            (st.von_mises_pa - exact_sigma_xx.abs()).abs() / exact_sigma_xx.abs() < 1e-10,
            "Clamped bar von Mises={:.3e} vs exact {:.3e}",
            st.von_mises_pa,
            exact_sigma_xx.abs()
        );
    }
}

#[test]
fn v3_030_coffin_manson_and_engelmaier_solder_fatigue_oracles() {
    let base = EngelmaierInputs {
        dnp_m: 7.5e-3,
        solder_height_m: 0.4e-3,
        delta_cte_per_k: 11.0e-6,
        delta_t_k: 100.0,
        mean_temp_c: 55.0,
        cycles_per_day: 24.0,
        empirical_factor_f: 1.0,
        eps_f_prime: 0.325,
    };
    let rep = engelmaier_solder_fatigue_cycles(&base).unwrap();
    assert!((rep.cyclic_shear_strain - 0.020_625).abs() < 1e-9);
    assert!((rep.fatigue_exponent_c - (-0.4190)).abs() < 1e-3);
    assert!((rep.cycles_to_failure_nf - 1885.6).abs() < 5.0);

    // Larger Delta T or larger DNP must strictly reduce fatigue life
    let mut hotter = base;
    hotter.delta_t_k = 125.0;
    let rep_hot = engelmaier_solder_fatigue_cycles(&hotter).unwrap();
    assert!(rep_hot.cycles_to_failure_nf < rep.cycles_to_failure_nf);

    let mut taller = base;
    taller.solder_height_m = 0.6e-3;
    let rep_tall = engelmaier_solder_fatigue_cycles(&taller).unwrap();
    assert!(rep_tall.cycles_to_failure_nf > rep.cycles_to_failure_nf);

    // Direct Coffin-Manson & fail-closed negative checks
    let nf_cm = coffin_manson_fatigue_cycles(0.02, 0.325, -0.45).unwrap();
    assert!(nf_cm > 1000.0 && nf_cm.is_finite());
    assert!(coffin_manson_fatigue_cycles(0.0, 0.325, -0.45).is_err());
    assert!(coffin_manson_fatigue_cycles(0.02, 0.325, 0.45).is_err());
    assert!(ThermoElasticMaterial {
        youngs_modulus_pa: 1e11,
        poissons_ratio: 0.5,
        cte_per_k: 1e-5,
    }
    .validate()
    .is_err());
}
