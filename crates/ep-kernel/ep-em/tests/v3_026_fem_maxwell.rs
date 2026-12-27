//! TODO V3-026 — 3D Frequency-Domain Curl-Curl Full-Wave Maxwell Vector FEM Oracles:
//! 1. Rectangular WR-90 waveguide TE10 cutoff frequency f_c = c/(2a) and propagation constant
//!    beta(omega) = sqrt(k0^2 - (pi/a)^2) within < 0.5% across 1.2*f_c .. 1.9*f_c.
//! 2. Loaded cavity (lossy dielectric + Leontovich copper wall) input impedance within < 1% of exact
//!    analytic transmission-line cavity formula Z_in = Z_TE * (Z_s + Z_TE*tanh(gamma*d)) / (Z_TE + Z_s*tanh(gamma*d)).
//! 3. Hard invariants & solver parity: discrete divergence-free residual, Poynting energy conservation
//!    (< 1e-4), uniaxial PML absorption, and Direct LU vs. Shifted-Laplacian GMRES (`ep_core::compute`) parity.

use ep_em::fem_maxwell::{
    build_rectangular_box_tet_mesh, extract_boundary_faces, extract_te10_modal_amplitude,
    leontovich_surface_impedance, solve_curl_curl_cutoff_hz, solve_maxwell_fem, BoundaryFaceBc,
    ElementOrder, EmMaterial, FaceBoundaryCondition, FemLinearSolver, MaxwellFemConfig,
    PortIncidentField, C0, C64, EPS0, MU0,
};
use std::f64::consts::PI;

#[test]
fn v3_026_waveguide_te10_cutoff_dispersion_poynting_and_gmres_parity() {
    let a = 0.02286;
    let b = 0.01016;
    let fc_analytic = C0 / (2.0 * a);

    // 1. Cutoff frequency f_c from 3D Nedelec curl-curl eigenproblem (PEC side walls, PMC z-planes)
    let slice_mesh = build_rectangular_box_tet_mesh(12, 1, 1, a, b, 0.004);
    let q_slice = slice_mesh.verify_quality();
    assert_eq!(q_slice.inverted_elements, 0);
    let slice_bdy = extract_boundary_faces(&slice_mesh);
    let pec_walls: Vec<[usize; 3]> = slice_bdy
        .iter()
        .filter_map(|&(f, c)| {
            let on_wall =
                c[0] < 1e-6 || (a - c[0]).abs() < 1e-6 || c[1] < 1e-6 || (b - c[1]).abs() < 1e-6;
            if on_wall {
                Some(f)
            } else {
                None
            }
        })
        .collect();

    let fc_fem = solve_curl_curl_cutoff_hz(
        &slice_mesh,
        ElementOrder::SecondOrder,
        &pec_walls,
        fc_analytic * 0.92,
        1.0,
        1.0,
    )
    .expect("TE10 cutoff eigenmode must converge");
    let fc_err = ((fc_fem - fc_analytic) / fc_analytic).abs();
    assert!(
        fc_err < 0.005,
        "TE10 cutoff f_c={fc_fem:.4e} Hz vs analytic {fc_analytic:.4e} Hz err={:.3}% must be < 0.5%",
        fc_err * 100.0
    );

    // 2. Dispersion beta(omega) across 1.2*f_c .. 1.9*f_c using 2nd-order Nedelec H(curl) elements
    let length = 0.012;
    let wg_mesh = build_rectangular_box_tet_mesh(6, 1, 5, a, b, length);
    let wg_bdy = extract_boundary_faces(&wg_mesh);

    let mut port1_faces = Vec::new();
    let mut port2_faces = Vec::new();
    for &(f, c) in &wg_bdy {
        if c[2] < 1e-6 {
            port1_faces.push(f);
        } else if (length - c[2]).abs() < 1e-6 {
            port2_faces.push(f);
        }
    }

    for &ratio in &[1.2, 1.4, 1.6, 1.8, 1.9] {
        let freq = ratio * fc_analytic;
        let omega = 2.0 * PI * freq;
        let k0 = omega / C0;
        let beta_exact = (k0 * k0 - (PI / a).powi(2)).sqrt();
        let y_te10 = C64::new(beta_exact / (omega * MU0), 0.0);

        let mut bcs = Vec::with_capacity(wg_bdy.len());
        for &(f, c) in &wg_bdy {
            if c[2] < 1e-6 {
                bcs.push(BoundaryFaceBc {
                    vertices: f,
                    bc: FaceBoundaryCondition::Port {
                        port_id: 1,
                        y_port: y_te10,
                        e_inc: PortIncidentField::Te10 {
                            width_a: a,
                            amplitude: C64::one(),
                        },
                    },
                });
            } else if (length - c[2]).abs() < 1e-6 {
                bcs.push(BoundaryFaceBc {
                    vertices: f,
                    bc: FaceBoundaryCondition::Port {
                        port_id: 2,
                        y_port: y_te10,
                        e_inc: PortIncidentField::None,
                    },
                });
            } else {
                bcs.push(BoundaryFaceBc {
                    vertices: f,
                    bc: FaceBoundaryCondition::Pec,
                });
            }
        }

        let mut cfg = MaxwellFemConfig::new(freq);
        cfg.order = ElementOrder::SecondOrder;
        cfg.solver = if (ratio - 1.6).abs() < 1e-6 {
            FemLinearSolver::ShiftedLaplacianGmres
        } else {
            FemLinearSolver::DirectLu
        };

        let sol = solve_maxwell_fem(&wg_mesh, &cfg, |_, _, _| EmMaterial::vacuum(), &bcs)
            .expect("3D Maxwell FEM waveguide solve must succeed");

        assert!(
            sol.poynting_rel_error < 1e-4,
            "Poynting energy conservation error {:.3e} at {ratio}fc must be < 1e-4",
            sol.poynting_rel_error
        );
        assert!(
            sol.discrete_div_residual < 1e-7,
            "Discrete divergence-free residual {:.3e} at {ratio}fc must be < 1e-7",
            sol.discrete_div_residual
        );

        let a1 = extract_te10_modal_amplitude(&wg_mesh, &sol, &port1_faces, a);
        let a2 = extract_te10_modal_amplitude(&wg_mesh, &sol, &port2_faces, a);
        let s21 = a2.div(a1);
        let mut phase = -s21.arg();
        if phase < 0.0 {
            phase += 2.0 * PI;
        }
        let beta_fem = phase / length;
        let beta_err = ((beta_fem - beta_exact) / beta_exact).abs();
        assert!(
            beta_err < 0.005,
            "At {ratio}fc: beta_fem={beta_fem:.3} vs exact {beta_exact:.3} rad/m err={:.3}% must be < 0.5%",
            beta_err * 100.0
        );

        if (ratio - 1.6).abs() < 1e-6 {
            let mut cfg_lu = cfg.clone();
            cfg_lu.solver = FemLinearSolver::DirectLu;
            let sol_lu = solve_maxwell_fem(&wg_mesh, &cfg_lu, |_, _, _| EmMaterial::vacuum(), &bcs)
                .expect("Direct LU reference solve");
            let max_diff = sol
                .e_dofs
                .iter()
                .zip(sol_lu.e_dofs.iter())
                .fold(0.0_f64, |acc, (g, l)| acc.max(g.sub(*l).abs()));
            assert!(
                max_diff < 1e-8,
                "Shifted-Laplacian GMRES vs Direct LU mismatch {max_diff:.3e} must be < 1e-8"
            );
        }
    }
}

#[test]
fn v3_026_loaded_cavity_input_impedance_leontovich_and_uniaxial_pml() {
    let a = 0.02286;
    let b = 0.01016;
    let d = 0.018;
    let freq = 9.0e9;
    let omega = 2.0 * PI * freq;
    let k0 = omega / C0;

    let eps_r_cav = 2.2;
    let sigma_cav = 0.08;
    let z_s_cu = leontovich_surface_impedance(omega, 1.0, 5.8e7);

    let beta_0 = (k0 * k0 - (PI / a).powi(2)).sqrt();
    let y_0 = C64::new(beta_0 / (omega * MU0), 0.0);
    let z_0 = C64::one().div(y_0);

    let eps_c = C64::new(eps_r_cav, -sigma_cav / (omega * EPS0));
    let gamma_sq = C64::new((PI / a).powi(2), 0.0).sub(eps_c.scale(k0 * k0));
    let mut gamma = gamma_sq.sqrt();
    if gamma.re < 0.0 {
        gamma = C64::new(-gamma.re, -gamma.im);
    }
    let z_te_cav = C64::new(0.0, omega * MU0).div(gamma);
    let th = gamma.scale(d).tanh();
    let z_in_analytic = z_te_cav
        .mul(z_s_cu.add(z_te_cav.mul(th)))
        .div(z_te_cav.add(z_s_cu.mul(th)));

    let cav_mesh = build_rectangular_box_tet_mesh(8, 1, 12, a, b, d);
    let cav_bdy = extract_boundary_faces(&cav_mesh);
    let mut port1_faces = Vec::new();
    let mut bcs = Vec::with_capacity(cav_bdy.len());

    for &(f, c) in &cav_bdy {
        if c[2] < 1e-6 {
            port1_faces.push(f);
            bcs.push(BoundaryFaceBc {
                vertices: f,
                bc: FaceBoundaryCondition::Port {
                    port_id: 1,
                    y_port: y_0,
                    e_inc: PortIncidentField::Te10 {
                        width_a: a,
                        amplitude: C64::one(),
                    },
                },
            });
        } else if (d - c[2]).abs() < 1e-6 {
            bcs.push(BoundaryFaceBc {
                vertices: f,
                bc: FaceBoundaryCondition::SurfaceImpedance { z_s_ohm: z_s_cu },
            });
        } else {
            bcs.push(BoundaryFaceBc {
                vertices: f,
                bc: FaceBoundaryCondition::Pec,
            });
        }
    }

    let mut cfg = MaxwellFemConfig::new(freq);
    cfg.order = ElementOrder::SecondOrder;
    let sol = solve_maxwell_fem(
        &cav_mesh,
        &cfg,
        |_, _, _| EmMaterial::dielectric(eps_r_cav, 1.0, sigma_cav),
        &bcs,
    )
    .expect("Loaded cavity FEM solve must succeed");

    assert!(
        sol.poynting_rel_error < 1e-4,
        "Lossy loaded cavity Poynting conservation error {:.3e} must be < 1e-4",
        sol.poynting_rel_error
    );
    assert!(
        sol.p_loss_w > 0.0,
        "Lossy cavity must dissipate positive power"
    );

    let e_tot_port = extract_te10_modal_amplitude(&cav_mesh, &sol, &port1_faces, a);
    let s11 = e_tot_port.sub(C64::one());
    let z_in_fem = z_0.mul(C64::one().add(s11)).div(C64::one().sub(s11));

    let z_rel_err = z_in_fem.sub(z_in_analytic).abs() / z_in_analytic.abs();
    assert!(
        z_rel_err < 0.01,
        "Loaded cavity Z_in_FEM=({:.2}, {:.2}j) vs analytic ({:.2}, {:.2}j) err={:.3}% must be < 1%",
        z_in_fem.re,
        z_in_fem.im,
        z_in_analytic.re,
        z_in_analytic.im,
        z_rel_err * 100.0
    );

    // 2. Uniaxial PML absorbing termination on WR-90 waveguide at 10 GHz (PEC-backed PML)
    let f_pml = 10.0e9;
    let w_pml = 2.0 * PI * f_pml;
    let k0_pml = w_pml / C0;
    let beta_pml = (k0_pml * k0_pml - (PI / a).powi(2)).sqrt();
    let y_pml = C64::new(beta_pml / (w_pml * MU0), 0.0);

    let l_air = 0.012;
    let l_pml = 0.020;
    let l_tot = l_air + l_pml;
    let pml_mesh = build_rectangular_box_tet_mesh(6, 1, 16, a, b, l_tot);
    let pml_bdy = extract_boundary_faces(&pml_mesh);
    let mut pml_port1 = Vec::new();
    let mut pml_bcs = Vec::with_capacity(pml_bdy.len());
    for &(f, c) in &pml_bdy {
        if c[2] < 1e-6 {
            pml_port1.push(f);
            pml_bcs.push(BoundaryFaceBc {
                vertices: f,
                bc: FaceBoundaryCondition::Port {
                    port_id: 1,
                    y_port: y_pml,
                    e_inc: PortIncidentField::Te10 {
                        width_a: a,
                        amplitude: C64::one(),
                    },
                },
            });
        } else {
            pml_bcs.push(BoundaryFaceBc {
                vertices: f,
                bc: FaceBoundaryCondition::Pec,
            });
        }
    }

    let sigma_max = 1.8;
    let mut cfg_pml = MaxwellFemConfig::new(f_pml);
    cfg_pml.order = ElementOrder::FirstOrder;
    let sol_pml = solve_maxwell_fem(
        &pml_mesh,
        &cfg_pml,
        |_, _, cent| {
            if cent[2] > l_air {
                let u = ((cent[2] - l_air) / l_pml).clamp(0.0, 1.0);
                EmMaterial::uniaxial_pml(1.0, 1.0, [0.0, 0.0, sigma_max * u * u], w_pml)
            } else {
                EmMaterial::vacuum()
            }
        },
        &pml_bcs,
    )
    .expect("Uniaxial PML solve must succeed");

    let a1_pml = extract_te10_modal_amplitude(&pml_mesh, &sol_pml, &pml_port1, a);
    let s11_pml_mag = a1_pml.sub(C64::one()).abs();
    let s11_db = 20.0 * s11_pml_mag.max(1e-12).log10();
    assert!(
        s11_db < -20.0,
        "Uniaxial PML return loss {s11_db:.2} dB must absorb strongly (< -20 dB)"
    );
    assert!(
        sol_pml.poynting_rel_error < 1e-4,
        "Uniaxial PML Poynting balance error {:.3e} must be < 1e-4",
        sol_pml.poynting_rel_error
    );
}
