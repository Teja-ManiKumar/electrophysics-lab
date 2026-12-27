//! TODO V3-027 — 3D Electromagnetic Eigenmode Solver Acceptance Oracles:
//! 1. Rectangular PEC cavity (a x b x d): first 6 eigenmodes including degenerate TE111/TM111 pair
//!    within < 0.5%, zero spurious modes, T-orthogonality < 1e-10, electric/magnetic energy
//!    participation fractions summing to 1.0, and conductor + dielectric unloaded Q_u vs. exact Pozar formula.
//! 2. Cubic PEC cavity (a x a x a): 3-fold degenerate fundamental + 2-fold degenerate (1,1,1) modes within < 0.5%.
//! 3. Dielectric-loaded rectangular cavity: lowest TE101 eigenfrequency matches exact transcendental
//!    characteristic equation within < 1%, with electric participation concentrated in the high-eps_r slab.

use ep_em::eigenmode::{solve_em_eigenmodes, EigenmodeConfig, EigenmodeMaterial};
use ep_em::fem_maxwell::{
    build_rectangular_box_tet_mesh, extract_boundary_faces, ElementOrder, C0, EPS0, MU0,
};
use std::f64::consts::PI;

fn analytic_rect_cavity_modes(a: f64, b: f64, d: f64) -> Vec<f64> {
    let mut freqs = Vec::new();
    for m in 0..=4usize {
        for n in 0..=4usize {
            for p in 0..=4usize {
                let zeros = usize::from(m == 0) + usize::from(n == 0) + usize::from(p == 0);
                if zeros >= 2 {
                    continue;
                }
                let f = 0.5
                    * C0
                    * (((m as f64) / a).powi(2)
                        + ((n as f64) / b).powi(2)
                        + ((p as f64) / d).powi(2))
                    .sqrt();
                freqs.push(f);
                if zeros == 0 {
                    // Both TE_mnp and TM_mnp share the exact same eigenfrequency
                    freqs.push(f);
                }
            }
        }
    }
    freqs.sort_by(|x, y| x.partial_cmp(y).unwrap());
    freqs
}

#[test]
fn v3_027_rectangular_pec_cavity_first_6_modes_degeneracy_qu_and_participation() {
    // Rectangular copper cavity: a = 30 mm, b = 24 mm, d = 20 mm
    // First 6 modes: (1,1,0), (1,0,1), (0,1,1), TE111 & TM111 (degenerate pair!), (2,1,0)
    let a = 0.030;
    let b = 0.024;
    let d = 0.020;
    let mesh = build_rectangular_box_tet_mesh(4, 3, 3, a, b, d);
    let pec_faces: Vec<[usize; 3]> = extract_boundary_faces(&mesh)
        .into_iter()
        .map(|(f, _)| f)
        .collect();

    let sigma_cu = 5.8e7;
    let tan_delta = 1.0e-3;
    let mut cfg = EigenmodeConfig::new(6, 9.8e9);
    cfg.order = ElementOrder::SecondOrder;
    cfg.block_size = 3;
    cfg.wall_sigma_s_per_m = Some(sigma_cu);

    let spec = solve_em_eigenmodes(&mesh, &cfg, &pec_faces, |_, _, _| {
        EigenmodeMaterial::lossy_dielectric(1.0, 1.0, tan_delta, 0.0)
    })
    .expect("Rectangular PEC cavity eigenmode solve must converge");

    // 1. Hard physical invariants: zero spurious modes, T-orthogonality < 1e-10, nullspace leak < 1e-10
    assert_eq!(spec.modes.len(), 6);
    assert!(spec.num_projected_gradient_dofs > 0);
    assert!(
        spec.max_t_orthogonality_error < 1e-10,
        "T-orthogonality error {:.3e} must be < 1e-10",
        spec.max_t_orthogonality_error
    );
    assert!(
        spec.max_nullspace_residual < 1e-10,
        "Gradient nullspace residual {:.3e} must be < 1e-10",
        spec.max_nullspace_residual
    );

    // 2. First 6 eigenmodes match exact analytic values to < 0.5% (including degenerate pair modes 4 & 5)
    let exact = analytic_rect_cavity_modes(a, b, d);
    for (idx, mode) in spec.modes.iter().enumerate() {
        let rel_err = ((mode.freq_hz - exact[idx]) / exact[idx]).abs();
        assert!(
            rel_err < 0.005,
            "Mode {}: f_fem={:.6} GHz vs exact {:.6} GHz err={:.3}% must be < 0.5%",
            idx + 1,
            mode.freq_hz / 1e9,
            exact[idx] / 1e9,
            rel_err * 100.0
        );
        assert!(mode.residual_rel < 1e-9);

        // Energy equipartition at resonance (U_e == U_m) & participation fractions sum to 1.0
        let eq_err = (mode.u_electric_j - mode.u_magnetic_j).abs() / mode.u_stored_j;
        assert!(
            eq_err < 1e-8,
            "Mode {} U_e/U_m equipartition error {:.3e}",
            idx + 1,
            eq_err
        );
        let sum_pe: f64 = mode.electric_participation.iter().sum();
        let sum_pm: f64 = mode.magnetic_participation.iter().sum();
        assert!((sum_pe - 1.0).abs() < 1e-12 && (sum_pm - 1.0).abs() < 1e-12);

        // Uniform dielectric Q_d must equal 1 / tan_delta identically
        let qd_err = ((mode.q_dielectric - (1.0 / tan_delta)) / (1.0 / tan_delta)).abs();
        assert!(
            qd_err < 1e-10,
            "Mode {} Q_d={:.3} vs exact 1/tan_delta={:.3}",
            idx + 1,
            mode.q_dielectric,
            1.0 / tan_delta
        );
    }

    // Verify modes 4 and 5 capture the exact degenerate TE111/TM111 doublet
    let deg_split = (spec.modes[4].freq_hz - spec.modes[3].freq_hz).abs() / spec.modes[3].freq_hz;
    assert!(
        deg_split < 0.005,
        "Degenerate TE111/TM111 split {:.3}% must be < 0.5%",
        deg_split * 100.0
    );

    // 3. Verify conductor quality factor Q_c and total Q_u for Mode 2 (TE101) vs exact Pozar formula
    let f101 = exact[1];
    let w101 = 2.0 * PI * f101;
    let rs = (w101 * MU0 / (2.0 * sigma_cu)).sqrt();
    let u_101 = 0.5 * EPS0 * (a * b * d / 4.0);
    let int_ht2 = (2.0 * (a * d / 4.0) * ((PI / d).powi(2) + (PI / a).powi(2))
        + 2.0 * (b * d / 2.0) * (PI / a).powi(2)
        + 2.0 * (b * a / 2.0) * (PI / d).powi(2))
        / (w101 * MU0).powi(2);
    let q_c_exact = w101 * u_101 / (0.5 * rs * int_ht2);
    let q_u_exact = 1.0 / (1.0 / q_c_exact + tan_delta);

    let qc_err_coarse = ((spec.modes[1].q_conductor - q_c_exact) / q_c_exact).abs();
    let qu_err = ((spec.modes[1].q_unloaded - q_u_exact) / q_u_exact).abs();
    assert!(
        qc_err_coarse < 0.10,
        "TE101 coarse (4x3x3) Q_c={:.1} vs exact Pozar {:.1} (err={:.2}%)",
        spec.modes[1].q_conductor,
        q_c_exact,
        qc_err_coarse * 100.0
    );
    assert!(
        qu_err < 0.01,
        "TE101 Q_u={:.1} vs exact {:.1} (err={:.2}%)",
        spec.modes[1].q_unloaded,
        q_u_exact,
        qu_err * 100.0
    );

    // Verify O(h^2) boundary surface-current Q_c convergence on refined (6x1x6) TE101 mesh
    let fine_mesh = build_rectangular_box_tet_mesh(6, 1, 6, a, b, d);
    let fine_pec: Vec<[usize; 3]> = extract_boundary_faces(&fine_mesh)
        .into_iter()
        .map(|(f, _)| f)
        .collect();
    let mut cfg_fine = EigenmodeConfig::new(2, f101);
    cfg_fine.order = ElementOrder::SecondOrder;
    cfg_fine.block_size = 2;
    cfg_fine.wall_sigma_s_per_m = Some(sigma_cu);
    let fine_spec = solve_em_eigenmodes(&fine_mesh, &cfg_fine, &fine_pec, |_, _, _| {
        EigenmodeMaterial::vacuum()
    })
    .expect("Refined TE101 Q_c eigenmode solve must converge");
    let te101_fine = fine_spec
        .modes
        .iter()
        .min_by(|m1, m2| {
            (m1.freq_hz - f101)
                .abs()
                .partial_cmp(&(m2.freq_hz - f101).abs())
                .unwrap()
        })
        .unwrap();
    let qc_err_fine = ((te101_fine.q_conductor - q_c_exact) / q_c_exact).abs();
    assert!(
        qc_err_fine < 0.05 && qc_err_fine < qc_err_coarse,
        "Refined (6x1x6) Q_c={:.1} (err={:.2}%) must converge below 5% and beat coarse err={:.2}%",
        te101_fine.q_conductor,
        qc_err_fine * 100.0,
        qc_err_coarse * 100.0
    );
}

#[test]
fn v3_027_cubic_cavity_threefold_and_twofold_degenerate_multiplicities() {
    let a = 0.024;
    let mesh = build_rectangular_box_tet_mesh(3, 3, 3, a, a, a);
    let pec_faces: Vec<[usize; 3]> = extract_boundary_faces(&mesh)
        .into_iter()
        .map(|(f, _)| f)
        .collect();

    let mut cfg = EigenmodeConfig::new(5, 9.5e9);
    cfg.order = ElementOrder::SecondOrder;
    cfg.block_size = 4;

    let spec = solve_em_eigenmodes(&mesh, &cfg, &pec_faces, |_, _, _| {
        EigenmodeMaterial::vacuum()
    })
    .expect("Cubic PEC cavity eigenmode solve must converge");

    assert_eq!(spec.modes.len(), 5);
    assert!(spec.max_t_orthogonality_error < 1e-10);
    assert!(spec.max_nullspace_residual < 1e-10);

    let f_deg3 = (C0 / (2.0 * a)) * 2.0_f64.sqrt();
    let f_deg2 = (C0 / (2.0 * a)) * 3.0_f64.sqrt();
    let expected = [f_deg3, f_deg3, f_deg3, f_deg2, f_deg2];

    for (idx, (mode, &ex)) in spec.modes.iter().zip(expected.iter()).enumerate() {
        let err = ((mode.freq_hz - ex) / ex).abs();
        assert!(
            err < 0.005,
            "Cubic mode {}: f={:.6} GHz vs exact {:.6} GHz err={:.3}% must be < 0.5%",
            idx + 1,
            mode.freq_hz / 1e9,
            ex / 1e9,
            err * 100.0
        );
    }
}

#[test]
fn v3_027_dielectric_loaded_cavity_matches_transcendental_characteristic_equation() {
    // Partially filled rectangular cavity: a = 22.86 mm, b = 10.16 mm, d = 20 mm
    // z in [0, 8 mm]: dielectric slab (eps_r = 4.0); z in [8 mm, 20 mm]: air (eps_r = 1.0)
    // Exact TE101 transcendental equation: tan(kz1*d1)/kz1 + tanh(alpha2*d2)/alpha2 = 0
    let a = 0.02286;
    let b = 0.01016;
    let d1 = 0.008;
    let d2 = 0.012;
    let d_tot = d1 + d2;
    let eps_r_slab = 4.0;

    // Solve exact transcendental characteristic equation via bisection
    let char_eq = |f: f64| -> f64 {
        let k0 = 2.0 * PI * f / C0;
        let kx = PI / a;
        let kz1 = (eps_r_slab * k0 * k0 - kx * kx).sqrt();
        let kz2_sq = k0 * k0 - kx * kx;
        let t1 = (kz1 * d1).tan() / kz1;
        let t2 = if kz2_sq >= 0.0 {
            let kz2 = kz2_sq.sqrt();
            if kz2 > 1e-12 {
                (kz2 * d2).tan() / kz2
            } else {
                d2
            }
        } else {
            let a2 = (-kz2_sq).sqrt();
            (a2 * d2).tanh() / a2
        };
        t1 + t2
    };

    let mut lo = 6.0e9_f64;
    let mut hi = 7.2e9_f64;
    let vlo = char_eq(lo);
    for _ in 0..80 {
        let mid = 0.5 * (lo + hi);
        if vlo * char_eq(mid) <= 0.0 {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    let f_exact = 0.5 * (lo + hi);

    // nz = 5 places an exact conforming mesh plane at z = 2/5 * 20mm = 8.0 mm
    let mesh = build_rectangular_box_tet_mesh(3, 1, 5, a, b, d_tot);
    let pec_faces: Vec<[usize; 3]> = extract_boundary_faces(&mesh)
        .into_iter()
        .map(|(f, _)| f)
        .collect();

    let mut cfg = EigenmodeConfig::new(2, 6.5e9);
    cfg.order = ElementOrder::SecondOrder;
    cfg.block_size = 2;

    let spec = solve_em_eigenmodes(&mesh, &cfg, &pec_faces, |_, _, cent| {
        if cent[2] < d1 {
            EigenmodeMaterial::lossless(eps_r_slab, 1.0)
        } else {
            EigenmodeMaterial::vacuum()
        }
    })
    .expect("Dielectric-loaded cavity eigenmode solve must converge");

    let mode0 = &spec.modes[0];
    let rel_err = ((mode0.freq_hz - f_exact) / f_exact).abs();
    assert!(
        rel_err < 0.01,
        "Dielectric-loaded TE101 f_fem={:.6} GHz vs transcendental {:.6} GHz err={:.3}% must be < 1%",
        mode0.freq_hz / 1e9,
        f_exact / 1e9,
        rel_err * 100.0
    );
    assert!(spec.max_t_orthogonality_error < 1e-10);
    assert!(spec.max_nullspace_residual < 1e-10);

    // Electric energy participation must strongly concentrate in the eps_r=4 dielectric slab (> 75%)
    let mut p_e_slab = 0.0_f64;
    for (ti, &t) in mesh.tetrahedra.iter().enumerate() {
        let z_cent = 0.25
            * (mesh.vertices[t[0]][2]
                + mesh.vertices[t[1]][2]
                + mesh.vertices[t[2]][2]
                + mesh.vertices[t[3]][2]);
        if z_cent < d1 {
            p_e_slab += mode0.electric_participation[ti];
        }
    }
    assert!(
        p_e_slab > 0.75,
        "Electric energy participation in eps_r=4 slab ({:.1}%) must exceed 75%",
        p_e_slab * 100.0
    );
}
