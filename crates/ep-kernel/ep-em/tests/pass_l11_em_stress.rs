//! Pass L11 (TODO 5.1.1): `ep-em` boundary-condition stability, mesh/grid convergence
//! invariance, Maxwell energy passivity, and hostile-input fail-closed stress tests.

use ep_em::{
    extract_maxwell_capacitance_2d, extract_maxwell_capacitance_3d, extract_transmission_line_2d,
    extract_transmon_3d_capacitance, BoundaryKind, CrossSectionKind, Grid2D, Grid3D,
    TransmissionLineRequest, Transmon3DEmRequest, EPS0_F_PER_M,
};

#[test]
fn pass_l11_em_hostile_inputs_fail_closed_2d_3d_and_tline() {
    // 2D: all-Neumann without ground reference must fail closed.
    let g2_ungrounded = Grid2D {
        xs: vec![0.0, 0.5, 1.0],
        ys: vec![0.0, 0.5, 1.0],
        cell_er: vec![1.0; 4],
        node_cond: vec![-1, -1, -1, -1, 1, -1, -1, -1, -1],
        left_bc: BoundaryKind::NeumannOpen,
        right_bc: BoundaryKind::NeumannOpen,
        bottom_bc: BoundaryKind::NeumannOpen,
        top_bc: BoundaryKind::NeumannOpen,
    };
    assert!(extract_maxwell_capacitance_2d(&g2_ungrounded).is_err());

    // 2D: NaN / negative permittivity and non-monotonic axes must fail closed.
    let mut g2_bad_er = g2_ungrounded.clone();
    g2_bad_er.bottom_bc = BoundaryKind::DirichletGround;
    g2_bad_er.cell_er[0] = -2.0;
    assert!(extract_maxwell_capacitance_2d(&g2_bad_er).is_err());
    g2_bad_er.cell_er[0] = f64::NAN;
    assert!(extract_maxwell_capacitance_2d(&g2_bad_er).is_err());

    // 3D: non-monotonic axis, NaN cell_er, and ungrounded Neumann outer_bc must fail closed.
    let mut g3 = Grid3D {
        xs: vec![0.0, 1.0, 0.5], // non-monotonic
        ys: vec![0.0, 0.5, 1.0],
        zs: vec![0.0, 0.5, 1.0],
        cell_er: vec![1.0; 8],
        node_cond: {
            let mut v = vec![-1; 27];
            v[13] = 1;
            v
        },
        outer_bc: BoundaryKind::DirichletGround,
    };
    assert!(extract_maxwell_capacitance_3d(&g3).is_err());

    g3.xs = vec![0.0, 0.5, 1.0];
    g3.cell_er[2] = 0.0;
    assert!(extract_maxwell_capacitance_3d(&g3).is_err());
    g3.cell_er[2] = f64::NAN;
    assert!(extract_maxwell_capacitance_3d(&g3).is_err());

    g3.cell_er[2] = 1.0;
    g3.outer_bc = BoundaryKind::NeumannOpen;
    assert!(extract_maxwell_capacitance_3d(&g3).is_err());

    // TransmissionLineRequest hostile inputs: Inf, negative tan_delta, zero spacing on diff-pair.
    let base_tline = TransmissionLineRequest {
        kind: CrossSectionKind::DifferentialMicrostrip,
        trace_width_mm: 0.25,
        copper_thickness_mm: 0.035,
        substrate_height_mm: 0.20,
        upper_height_mm: 0.20,
        spacing_mm: 0.15,
        substrate_er: 4.2,
        tan_delta: 0.015,
        length_mm: 20.0,
        freq_ghz: 5.0,
        grid_nx: 41,
        grid_ny: 31,
    };
    let mut bad_inf = base_tline.clone();
    bad_inf.trace_width_mm = f64::INFINITY;
    assert!(extract_transmission_line_2d(&bad_inf).is_err());

    let mut bad_td = base_tline.clone();
    bad_td.tan_delta = -0.01;
    assert!(extract_transmission_line_2d(&bad_td).is_err());

    let mut bad_sp = base_tline.clone();
    bad_sp.spacing_mm = 0.0;
    assert!(extract_transmission_line_2d(&bad_sp).is_err());

    let bad_transmon = Transmon3DEmRequest {
        pad_w_um: f64::INFINITY,
        pad_h_um: 190.0,
        pad_gap_um: 40.0,
        substrate_er: 11.7,
        pocket_margin_um: 120.0,
        substrate_thickness_um: 350.0,
        air_height_um: 350.0,
        grid_nxy: 17,
        grid_nz: 11,
    };
    assert!(extract_transmon_3d_capacitance(&bad_transmon).is_err());
}

#[test]
fn pass_l11_em_high_contrast_dielectric_and_3conductor_spd_energy_conservation() {
    // 1:100 permittivity contrast stratified parallel-plate capacitor: exact harmonic series.
    let xs = vec![0.0, 0.005, 0.01];
    let ys = vec![0.0, 0.001, 0.002];
    let (nx, ny) = (xs.len(), ys.len());
    let mut cell_er = vec![1.0; (nx - 1) * (ny - 1)];
    for i in 0..(nx - 1) {
        cell_er[i] = 1.0; // bottom layer: air
        cell_er[(nx - 1) + i] = 100.0; // top layer: high-k ceramic
    }
    let mut node_cond = vec![-1; nx * ny];
    for i in 0..nx {
        node_cond[i] = 0;
        node_cond[(ny - 1) * nx + i] = 1;
    }
    let rep = extract_maxwell_capacitance_2d(&Grid2D {
        xs,
        ys,
        cell_er,
        node_cond,
        left_bc: BoundaryKind::NeumannOpen,
        right_bc: BoundaryKind::NeumannOpen,
        bottom_bc: BoundaryKind::DirichletGround,
        top_bc: BoundaryKind::NeumannOpen,
    })
    .expect("1:100 dielectric contrast solve");
    let c_exact = EPS0_F_PER_M * 0.01 / (0.001 / 1.0 + 0.001 / 100.0);
    let rel_err = ((rep.cap_matrix_f_per_m[0][0] - c_exact) / c_exact).abs();
    assert!(
        rel_err < 1e-7,
        "1:100 dielectric contrast rel_err={rel_err:.3e}"
    );

    // 3-conductor asymmetric coupled cross-section: verify symmetry, diagonal dominance & SPD energy.
    let xs3: Vec<f64> = (0..=24).map(|i| i as f64 * 0.1e-3).collect();
    let ys3: Vec<f64> = (0..=12).map(|j| j as f64 * 0.1e-3).collect();
    let (nx3, ny3) = (xs3.len(), ys3.len());
    let mut er3 = vec![1.0; (nx3 - 1) * (ny3 - 1)];
    for j in 0..4 {
        for i in 0..(nx3 - 1) {
            er3[j * (nx3 - 1) + i] = 4.4;
        }
    }
    let mut cond3 = vec![-1; nx3 * ny3];
    for i in 4..=6 {
        cond3[4 * nx3 + i] = 1;
    }
    for i in 10..=13 {
        cond3[4 * nx3 + i] = 2;
    }
    for i in 17..=19 {
        cond3[4 * nx3 + i] = 3;
    }
    let m3 = extract_maxwell_capacitance_2d(&Grid2D {
        xs: xs3,
        ys: ys3,
        cell_er: er3,
        node_cond: cond3,
        left_bc: BoundaryKind::DirichletGround,
        right_bc: BoundaryKind::DirichletGround,
        bottom_bc: BoundaryKind::DirichletGround,
        top_bc: BoundaryKind::DirichletGround,
    })
    .expect("3-conductor Maxwell solve");

    assert!(m3.max_reciprocity_err < 1e-7);
    let c = &m3.cap_matrix_f_per_m;
    for (i, row) in c.iter().enumerate().take(3) {
        assert!(row[i] > 0.0);
        let mut off_sum = 0.0;
        for (j, &cij) in row.iter().enumerate().take(3) {
            if i != j {
                assert!(cij <= 1e-18, "off-diagonal C[{i}][{j}] must be <= 0");
                off_sum += cij.abs();
            }
        }
        assert!(
            row[i] > off_sum,
            "row {i} must be strictly diagonally dominant"
        );
    }
    // Positive electrostatic stored energy E = 0.5 * v^T C v > 0 for all test excitations.
    for v in [[1.0, 0.0, 0.0], [1.0, -1.0, 1.0], [2.5, -0.7, -1.3]] {
        let mut energy = 0.0;
        for (row, &vi) in c.iter().zip(v.iter()) {
            for (&cij, &vj) in row.iter().zip(v.iter()) {
                energy += 0.5 * vi * cij * vj;
            }
        }
        assert!(
            energy > 0.0 && energy.is_finite(),
            "stored energy must be > 0"
        );
    }
}

#[test]
fn pass_l11_em_mesh_convergence_invariance_2d_and_3d() {
    // 2D microstrip grid refinement: (35x25) -> (65x43) -> (105x67)
    let mut z0s = Vec::new();
    for (nx, ny) in [(35, 25), (65, 43), (105, 67)] {
        let rep = extract_transmission_line_2d(&TransmissionLineRequest {
            kind: CrossSectionKind::Microstrip,
            trace_width_mm: 0.38,
            copper_thickness_mm: 0.035,
            substrate_height_mm: 0.20,
            upper_height_mm: 0.20,
            spacing_mm: 0.20,
            substrate_er: 4.4,
            tan_delta: 0.018,
            length_mm: 25.0,
            freq_ghz: 5.0,
            grid_nx: nx,
            grid_ny: ny,
        })
        .expect("microstrip convergence solve");
        assert!(rep.eps_eff > 1.0 && rep.eps_eff < 4.4);
        assert!(
            rep.s21_db <= 0.0,
            "passive transmission line must satisfy S21 <= 0 dB"
        );
        z0s.push(rep.z0_ohm);
    }
    let drift_med_fine = ((z0s[2] - z0s[1]) / z0s[2]).abs();
    assert!(
        drift_med_fine < 0.02,
        "2D microstrip Z0 grid convergence drift too large: {z0s:?} (drift={drift_med_fine:.4})"
    );

    // Stripline & CPW passivity and Z0 sanity
    for kind in [
        CrossSectionKind::Stripline,
        CrossSectionKind::CoplanarWaveguide,
    ] {
        let rep = extract_transmission_line_2d(&TransmissionLineRequest {
            kind,
            trace_width_mm: 0.20,
            copper_thickness_mm: 0.035,
            substrate_height_mm: 0.20,
            upper_height_mm: 0.20,
            spacing_mm: 0.18,
            substrate_er: 4.2,
            tan_delta: 0.015,
            length_mm: 20.0,
            freq_ghz: 5.0,
            grid_nx: 65,
            grid_ny: 45,
        })
        .expect("stripline/CPW solve");
        assert!(rep.z0_ohm > 25.0 && rep.z0_ohm < 120.0);
        assert!(rep.s21_db <= 0.0);
    }

    // 3D transmon mesh refinement convergence: (17x11) -> (23x15) -> (29x17)
    let mut c_diffs = Vec::new();
    for (nxy, nz) in [(17, 11), (23, 15), (29, 17)] {
        let rep = extract_transmon_3d_capacitance(&Transmon3DEmRequest {
            pad_w_um: 460.0,
            pad_h_um: 190.0,
            pad_gap_um: 40.0,
            substrate_er: 11.7,
            pocket_margin_um: 120.0,
            substrate_thickness_um: 350.0,
            air_height_um: 350.0,
            grid_nxy: nxy,
            grid_nz: nz,
        })
        .expect("3D transmon convergence solve");
        assert!(rep.max_reciprocity_err < 1e-5);
        c_diffs.push(rep.c_diff_ff);
    }
    let rel_3d = ((c_diffs[2] - c_diffs[1]) / c_diffs[2]).abs();
    assert!(
        rel_3d < 0.10,
        "3D transmon C_diff mesh convergence drift too large: {c_diffs:?} (rel={rel_3d:.4})"
    );
}
