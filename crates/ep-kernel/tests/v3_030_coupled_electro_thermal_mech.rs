//! TODO V3-030 — End-to-End 3D Coupled Electro-Thermal-Mechanical Package Stack Oracle.
//!
//! Couples `ep_thermal::ThermalFem3D` (nonlinear anisotropic k(T), TCR Joule heating, convection +
//! Stefan-Boltzmann radiation) directly to `ep_packager::ThermoMechFem3D` (3D H8-IM9 Navier-Cauchy
//! thermo-elasticity + Engelmaier BGA solder-joint thermal-cycling fatigue) on a shared graded mesh.

use ep_packager::thermomech::{
    engelmaier_solder_fatigue_cycles, EngelmaierInputs, ThermoElasticMaterial, ThermoMechFem3D,
};
use ep_thermal::fem_3d::{
    BoxFace, ThermalFaceBc, ThermalFem3D, ThermalMaterial3D, VolumetricJouleHeat,
};

#[test]
fn v3_030_coupled_silicon_die_on_fr4_pcb_electro_thermal_mechanical_stack() {
    // Shared 3D graded mesh: 12 mm x 12 mm stack, bottom 1.0 mm FR-4 PCB (2 z-layers) + top 0.5 mm Si die (2 z-layers)
    let xs = vec![0.0, 2.0e-3, 4.0e-3, 6.0e-3, 8.0e-3, 10.0e-3, 12.0e-3];
    let ys = vec![0.0, 2.0e-3, 4.0e-3, 6.0e-3, 8.0e-3, 10.0e-3, 12.0e-3];
    let zs = vec![0.0, 0.5e-3, 1.0e-3, 1.25e-3, 1.5e-3];
    let t_amb = 300.0;

    // 1. 3D Nonlinear Anisotropic Thermal FEM
    let fr4_th = ThermalMaterial3D::anisotropic_constant(0.8, 0.8, 0.35, 1.9e6);
    let si_th = ThermalMaterial3D {
        kx_0: 148.0,
        ky_0: 148.0,
        kz_0: 148.0,
        t_ref_k: 300.0,
        alpha_k_per_k: -0.0015,
        power_exp: 0.5,
        rho_cp: 1.63e6,
    };

    let mut th_fem = ThermalFem3D::from_axes(xs.clone(), ys.clone(), zs.clone(), fr4_th).unwrap();
    th_fem.set_region_material(0, 6, 0, 6, 2, 4, si_th).unwrap();
    // Active silicon power dissipation (TCR-coupled Joule heating in central 8mm x 8mm x 0.25mm active layer)
    th_fem.set_region_joule_heat(
        1,
        5,
        1,
        5,
        3,
        4,
        VolumetricJouleHeat {
            q0_w_per_m3: 6.25e7, // ~1.0 W active die power (R_th ~ 42 K/W -> T_peak ~ 350 K)
            tcr_per_k: 0.0039,
            t_ref_k: t_amb,
        },
    );
    th_fem
        .set_face_bc(
            BoxFace::ZMax,
            ThermalFaceBc::ConvectiveRadiative {
                h_conv_w_m2_k: 45.0,
                emissivity: 0.85,
                t_inf_k: t_amb,
            },
        )
        .unwrap();
    th_fem
        .set_face_bc(
            BoxFace::ZMin,
            ThermalFaceBc::ConvectiveRadiative {
                h_conv_w_m2_k: 180.0,
                emissivity: 0.2,
                t_inf_k: t_amb,
            },
        )
        .unwrap();

    let th_res = th_fem.solve_steady_state(325.0, 25, 1e-10).unwrap();
    assert!(
        th_res.energy_balance_rel_error < 1e-9,
        "Coupled stack thermal energy balance error {:.3e} must be < 1e-6",
        th_res.energy_balance_rel_error
    );
    let t_peak = th_res.temps_k.iter().copied().fold(0.0_f64, f64::max);
    let t_min = th_res.temps_k.iter().copied().fold(f64::INFINITY, f64::min);
    assert!(
        t_peak > t_amb + 25.0 && t_peak < 480.0,
        "Coupled die peak temperature {t_peak:.2} K out of expected operating envelope"
    );

    // 2. Feed exact 3D nodal temperatures into 3D Thermo-Elastic Navier-Cauchy FEM
    let fr4_mech = ThermoElasticMaterial::fr4_pcb();
    let si_mech = ThermoElasticMaterial::silicon_die();
    let mut mech_fem = ThermoMechFem3D::from_axes(xs, ys, zs, fr4_mech).unwrap();
    mech_fem
        .set_region_material(0, 6, 0, 6, 2, 4, si_mech)
        .unwrap();
    mech_fem.apply_isostatic_321_support();

    let mech_res = mech_fem
        .solve_thermal_stress(&th_res.temps_k, t_amb)
        .unwrap();

    // Verify CTE-mismatch warpage, von Mises stress, and rigid-body force/moment equilibrium
    assert!(
        mech_res.warpage_delta_z_m > 1.0e-6 && mech_res.warpage_delta_z_m < 5.0e-4,
        "Package warpage Delta z = {:.2} um out of physical range",
        mech_res.warpage_delta_z_m * 1e6
    );
    assert!(
        mech_res.max_von_mises_pa > 5.0e6,
        "Si/FR-4 interface von Mises stress {:.2} MPa must be substantial",
        mech_res.max_von_mises_pa / 1e6
    );

    let f_scale = mech_res.thermal_load_norm_n.max(1.0);
    let r_norm = (mech_res.reaction_force_sum_n[0].powi(2)
        + mech_res.reaction_force_sum_n[1].powi(2)
        + mech_res.reaction_force_sum_n[2].powi(2))
    .sqrt();
    let m_norm = (mech_res.reaction_moment_sum_nm[0].powi(2)
        + mech_res.reaction_moment_sum_nm[1].powi(2)
        + mech_res.reaction_moment_sum_nm[2].powi(2))
    .sqrt();
    assert!(
        r_norm / f_scale < 1e-10 && m_norm / (f_scale * 0.012) < 1e-10,
        "Coupled 3D stack violated rigid-body equilibrium: ||R||={r_norm:.3e}, ||M||={m_norm:.3e}"
    );

    // 3. Coupled Engelmaier BGA corner solder-joint thermal-cycling life from FEM temperature swing
    let delta_t_pkg = t_peak - t_amb;
    let t_mean_c = 0.5 * (t_amb + t_peak) - 273.15;
    let dnp_corner = (6.0e-3_f64).hypot(6.0e-3);
    let fatigue = engelmaier_solder_fatigue_cycles(&EngelmaierInputs {
        dnp_m: dnp_corner,
        solder_height_m: 0.4e-3,
        delta_cte_per_k: (fr4_mech.cte_per_k - si_mech.cte_per_k).abs(),
        delta_t_k: delta_t_pkg,
        mean_temp_c: t_mean_c,
        cycles_per_day: 24.0,
        empirical_factor_f: 1.0,
        eps_f_prime: 0.325,
    })
    .unwrap();
    assert!(
        fatigue.cycles_to_failure_nf.is_finite()
            && fatigue.cycles_to_failure_nf > 10.0
            && t_min >= t_amb,
        "Coupled Engelmaier fatigue life {:.1} cycles invalid",
        fatigue.cycles_to_failure_nf
    );
}
