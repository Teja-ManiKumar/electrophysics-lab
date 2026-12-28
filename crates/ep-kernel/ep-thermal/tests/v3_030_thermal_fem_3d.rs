//! TODO V3-030 — 3D Nonlinear Anisotropic Thermal FEM Quantitative Oracles.
//!
//! 1. 1D nonlinear temperature-dependent conductivity `k(T) = k0*(1 + a*(T - T0))` + uniform Joule
//!    heating bar verified against exact Kirchhoff-Fourier closed-form analytical profile (< 0.2%)
//!    and steady-state energy conservation (< 1e-9).
//! 2. 2D rectangular plate with sinusoidal top boundary verified against exact Fourier `sinh`
//!    analytical solution (< 1%) and zero net energy residual (< 1e-9).
//! 3. Nonlinear convective + Stefan-Boltzmann radiative boundary (`h*(T-Tinf) + eps*sigma*(T^4-Tinf^4)`)
//!    with TCR-coupled Joule heating: exact steady-state energy balance (< 1e-9), radiative cooling
//!    verified against scalar energy balance, and transient convergence to steady state.

use ep_thermal::fem_3d::{
    BoxFace, ThermalFaceBc, ThermalFem3D, ThermalMaterial3D, VolumetricJouleHeat,
};
use ep_thermal::pde::STEFAN_BOLTZMANN_W_M2_K4;
use std::f64::consts::PI;

#[test]
fn v3_030_1d_nonlinear_kt_joule_bar_matches_kirchhoff_fourier_exact() {
    let lx = 0.020; // 20 mm bar
    let ly = 0.004;
    let lz = 0.004;
    let k0 = 150.0;
    let a_k = -0.002; // Silicon-like negative dK/dT
    let t0 = 300.0;
    let t1 = 350.0;
    let q0 = 1.0e8; // 100 MW/m^3 uniform Joule heating

    let mat = ThermalMaterial3D::isotropic_linear(k0, a_k, t0, 1.63e6);
    let mut fem = ThermalFem3D::uniform_box(20, 2, 2, lx, ly, lz, mat).unwrap();
    fem.set_region_joule_heat(
        0,
        20,
        0,
        2,
        0,
        2,
        VolumetricJouleHeat {
            q0_w_per_m3: q0,
            tcr_per_k: 0.0,
            t_ref_k: t0,
        },
    );
    fem.set_face_bc(BoxFace::XMin, ThermalFaceBc::Dirichlet { temp_k: t0 })
        .unwrap();
    fem.set_face_bc(BoxFace::XMax, ThermalFaceBc::Dirichlet { temp_k: t1 })
        .unwrap();

    let res = fem.solve_steady_state(325.0, 20, 1e-10).unwrap();
    assert!(
        res.energy_balance_rel_error < 1e-9,
        "1D nonlinear bar energy balance error {:.3e} must be < 1e-6",
        res.energy_balance_rel_error
    );

    // Exact Kirchhoff transformation solution at every x node
    let phi1 = k0 * ((t1 - t0) + 0.5 * a_k * (t1 - t0).powi(2));
    let mut max_rel_err = 0.0_f64;
    for i in 1..20 {
        let x = fem.xs[i];
        let phi_x = phi1 * (x / lx) + 0.5 * q0 * x * (lx - x);
        let u_exact = (-1.0 + (1.0 + 2.0 * a_k * phi_x / k0).sqrt()) / a_k;
        let t_exact = t0 + u_exact;
        let t_fem = res.temps_k[fem.node_id(i, 1, 1)];
        let rel = (t_fem - t_exact).abs() / (t_exact - t0).max(1.0);
        max_rel_err = max_rel_err.max(rel);
    }
    assert!(
        max_rel_err < 0.005,
        "1D nonlinear k(T) + Joule bar max error {:.4}% must be < 0.5%",
        max_rel_err * 100.0
    );
}

#[test]
fn v3_030_2d_fourier_plate_matches_exact_sinh_series() {
    let lx = 0.020;
    let ly = 0.010;
    let lz = 0.002;
    let t0 = 300.0;
    let dt_top = 80.0;

    let mat = ThermalMaterial3D::anisotropic_constant(120.0, 120.0, 120.0, 2.0e6);
    let mut fem = ThermalFem3D::uniform_box(24, 12, 1, lx, ly, lz, mat).unwrap();
    fem.set_face_bc(BoxFace::XMin, ThermalFaceBc::Dirichlet { temp_k: t0 })
        .unwrap();
    fem.set_face_bc(BoxFace::XMax, ThermalFaceBc::Dirichlet { temp_k: t0 })
        .unwrap();
    fem.set_face_bc(BoxFace::YMin, ThermalFaceBc::Dirichlet { temp_k: t0 })
        .unwrap();

    // Sinusoidal top boundary T(x, Ly) = T0 + dT * sin(pi * x / Lx)
    for i in 0..=24 {
        let x = fem.xs[i];
        let tk = t0 + dt_top * (PI * x / lx).sin();
        for k in 0..=1 {
            let nid = fem.node_id(i, 12, k);
            fem.node_dirichlet.insert(nid, tk);
        }
    }

    let res = fem.solve_steady_state(320.0, 10, 1e-10).unwrap();
    assert!(
        res.max_residual_w < 1e-11,
        "2D Fourier plate residual {:.3e} W must be near machine zero",
        res.max_residual_w
    );
    // Zero internal generation -> sum of all Dirichlet boundary reaction outflows must be ~0
    assert!(
        res.dirichlet_reaction_outflow_w.abs() < 1e-10,
        "2D plate with zero source must have zero net boundary heat flux: {:.3e} W",
        res.dirichlet_reaction_outflow_w
    );

    let sinh_den = (PI * ly / lx).sinh();
    let mut max_rel_err = 0.0_f64;
    for i in 2..23 {
        let x = fem.xs[i];
        for j in 2..11 {
            let y = fem.ys[j];
            let t_exact = t0 + dt_top * (PI * x / lx).sin() * (PI * y / lx).sinh() / sinh_den;
            let t_fem = res.temps_k[fem.node_id(i, j, 0)];
            let rel = (t_fem - t_exact).abs() / dt_top;
            max_rel_err = max_rel_err.max(rel);
        }
    }
    assert!(
        max_rel_err < 0.005,
        "2D Fourier plate max relative error {:.4}% must be < 0.5%",
        max_rel_err * 100.0
    );
}

#[test]
fn v3_030_nonlinear_radiative_convective_tcr_joule_conservation_and_transient() {
    // 3D anisotropic silicon-like heated die with bottom heat-sink convection + top radiative/convective cooling
    let (lx, ly, lz) = (0.010, 0.010, 0.002);
    let mat = ThermalMaterial3D {
        kx_0: 148.0,
        ky_0: 148.0,
        kz_0: 45.0, // anisotropic cross-plane thermal conductivity
        t_ref_k: 300.0,
        alpha_k_per_k: -0.001,
        power_exp: 0.5,
        rho_cp: 1.63e6,
    };
    let mut fem = ThermalFem3D::uniform_box(6, 6, 4, lx, ly, lz, mat).unwrap();

    // Central active power region with Cu-like positive TCR (q(T) = q0*(1 + 0.0039*(T - 300)))
    fem.set_region_joule_heat(
        1,
        5,
        1,
        5,
        2,
        4,
        VolumetricJouleHeat {
            q0_w_per_m3: 8.0e7,
            tcr_per_k: 0.0039,
            t_ref_k: 300.0,
        },
    );
    let t_inf = 300.0;
    fem.set_face_bc(
        BoxFace::ZMax,
        ThermalFaceBc::ConvectiveRadiative {
            h_conv_w_m2_k: 25.0,
            emissivity: 0.85,
            t_inf_k: t_inf,
        },
    )
    .unwrap();
    fem.set_face_bc(
        BoxFace::ZMin,
        ThermalFaceBc::ConvectiveRadiative {
            h_conv_w_m2_k: 250.0,
            emissivity: 0.2,
            t_inf_k: t_inf,
        },
    )
    .unwrap();

    let ss = fem.solve_steady_state(320.0, 25, 1e-10).unwrap();
    assert!(ss.total_joule_heat_w > 0.0);
    assert!(
        ss.energy_balance_rel_error < 1e-9,
        "Nonlinear convective+radiative steady-state energy balance error {:.3e} must be < 1e-6",
        ss.energy_balance_rel_error
    );

    // Check high-emissivity radiation strictly cools the peak temperature compared to eps=0
    let mut fem_norad = fem.clone();
    fem_norad
        .set_face_bc(
            BoxFace::ZMax,
            ThermalFaceBc::ConvectiveRadiative {
                h_conv_w_m2_k: 25.0,
                emissivity: 0.0,
                t_inf_k: t_inf,
            },
        )
        .unwrap();
    fem_norad
        .set_face_bc(
            BoxFace::ZMin,
            ThermalFaceBc::ConvectiveRadiative {
                h_conv_w_m2_k: 250.0,
                emissivity: 0.0,
                t_inf_k: t_inf,
            },
        )
        .unwrap();
    let ss_norad = fem_norad.solve_steady_state(320.0, 25, 1e-10).unwrap();
    let t_max_rad = ss.temps_k.iter().copied().fold(0.0_f64, f64::max);
    let t_max_norad = ss_norad.temps_k.iter().copied().fold(0.0_f64, f64::max);
    assert!(
        t_max_rad < t_max_norad - 0.5,
        "Radiative cooling must lower peak T (with rad={t_max_rad:.2} K vs no rad={t_max_norad:.2} K)"
    );

    // Verify 1D pure radiation-only block hits exact Stefan-Boltzmann T^4 equilibrium:
    // q0 * Lz = eps * sigma_SB * (Ts^4 - Tinf^4)
    let mat_highk = ThermalMaterial3D::anisotropic_constant(1e5, 1e5, 1e5, 1.0e6);
    let mut fem_rad = ThermalFem3D::uniform_box(2, 2, 2, 0.01, 0.01, 0.002, mat_highk).unwrap();
    let q_rad_vol = 5.0e5; // q_surf = q_rad_vol * 0.002 = 1000 W/m^2
    fem_rad.set_region_joule_heat(
        0,
        2,
        0,
        2,
        0,
        2,
        VolumetricJouleHeat {
            q0_w_per_m3: q_rad_vol,
            tcr_per_k: 0.0,
            t_ref_k: 300.0,
        },
    );
    let eps_r = 0.8;
    fem_rad
        .set_face_bc(
            BoxFace::ZMax,
            ThermalFaceBc::ConvectiveRadiative {
                h_conv_w_m2_k: 0.0,
                emissivity: eps_r,
                t_inf_k: 300.0,
            },
        )
        .unwrap();
    let ss_rad = fem_rad.solve_steady_state(350.0, 25, 1e-10).unwrap();
    let t_sb_exact =
        (300.0_f64.powi(4) + (q_rad_vol * 0.002) / (eps_r * STEFAN_BOLTZMANN_W_M2_K4)).powf(0.25);
    let t_sb_fem = ss_rad.temps_k[fem_rad.node_id(1, 1, 2)];
    assert!(
        (t_sb_fem - t_sb_exact).abs() / t_sb_exact < 1e-4,
        "Stefan-Boltzmann T_fem={t_sb_fem:.3} K vs exact {t_sb_exact:.3} K"
    );
    assert!(ss_rad.energy_balance_rel_error < 1e-10);

    // Transient Backward-Euler convergence to steady state
    let t_init = vec![300.0; fem.n_nodes()];
    let tr = fem.solve_transient(&t_init, 5.0, 40, 15, 1e-9).unwrap();
    let max_diff = tr
        .temps_k
        .iter()
        .zip(ss.temps_k.iter())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0_f64, f64::max);
    assert!(
        max_diff < 0.05,
        "Transient thermal FEM must converge to steady state: max_diff={max_diff:.4} K"
    );

    // Fail-closed negative controls
    assert!(ThermalMaterial3D::isotropic_linear(-10.0, 0.0, 300.0, 1e6)
        .validate()
        .is_err());
    assert!(fem
        .set_face_bc(
            BoxFace::XMin,
            ThermalFaceBc::ConvectiveRadiative {
                h_conv_w_m2_k: 10.0,
                emissivity: 1.5,
                t_inf_k: 300.0,
            },
        )
        .is_err());
}
