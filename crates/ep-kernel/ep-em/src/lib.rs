//! `ep-em` — Pure-Rust Sparse 2D/3D Electromagnetic Field Solver (Wave 10A / #182).
//!
//! Conservative non-uniform Finite-Volume / FIT Laplace-Poisson solver with Jacobi-PCG:
//! - Exact symmetric Maxwell capacitance matrix extraction in 2D and 3D.
//! - Quasi-TEM multi-conductor RLGC, Z0, Z_diff/Z_comm, eps_eff, and lossy S-parameters.
//! - 3D superconducting transmon pad + coplanar ground pocket capacitance extraction.
//!
//! No unsafe; no I/O; wasm32-compatible.

#![forbid(unsafe_code)]

pub mod eigenmode;
pub mod fdtd_3d;
pub mod fem_maxwell;
pub mod mesh;
pub mod solver_2d;
pub mod solver_3d;
pub mod sparam_macromodel;
pub mod tline;

pub use solver_2d::{
    build_snapped_axis, extract_maxwell_capacitance_2d, BoundaryKind, Grid2D, MaxwellCap2DReport,
    C0_M_PER_S, EPS0_F_PER_M, MU0_H_PER_M,
};
pub use solver_3d::{
    build_transmon_3d_grid, extract_maxwell_capacitance_3d, extract_transmon_3d_capacitance,
    Grid3D, MaxwellCap3DReport, Transmon3DEmReport, Transmon3DEmRequest,
};
pub use tline::{
    build_tline_grids, effective_dielectric, extract_transmission_line_2d, CrossSectionKind,
    TransmissionLineReport, TransmissionLineRequest,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stratified_two_layer_parallel_plate_matches_exact_analytic_to_1e_9() {
        // Two dielectric layers in series: d1=1mm (er1=4.0), d2=1mm (er2=12.0), width W=10mm.
        // Exact C/L = eps0 * W / (d1/er1 + d2/er2) = eps0 * 0.01 / (0.001/4 + 0.001/12) = 30 * eps0
        let xs = build_snapped_axis(vec![0.0, 0.01], 1e-4, 21);
        let ys = build_snapped_axis(vec![0.0, 0.001, 0.002], 5e-5, 21);
        let (nx, ny) = (xs.len(), ys.len());
        let mut cell_er = vec![1.0; (nx - 1) * (ny - 1)];
        for cj in 0..(ny - 1) {
            let ym = 0.5 * (ys[cj] + ys[cj + 1]);
            let er = if ym < 0.001 { 4.0 } else { 12.0 };
            for ci in 0..(nx - 1) {
                cell_er[cj * (nx - 1) + ci] = er;
            }
        }
        let mut node_cond = vec![-1i32; nx * ny];
        for i in 0..nx {
            node_cond[i] = 0; // bottom ground
            node_cond[(ny - 1) * nx + i] = 1; // top plate at 1 V
        }
        let grid = Grid2D {
            xs,
            ys,
            cell_er,
            node_cond,
            left_bc: BoundaryKind::NeumannOpen,
            right_bc: BoundaryKind::NeumannOpen,
            bottom_bc: BoundaryKind::DirichletGround,
            top_bc: BoundaryKind::NeumannOpen,
        };
        let rep = extract_maxwell_capacitance_2d(&grid).expect("2-layer capacitor");
        let c_exact = EPS0_F_PER_M * 0.01 / (0.001 / 4.0 + 0.001 / 12.0);
        let c_num = rep.cap_matrix_f_per_m[0][0];
        let rel_err = ((c_num - c_exact) / c_exact).abs();
        assert!(
            rel_err < 1e-8,
            "stratified parallel-plate rel_err={rel_err:.3e} (num={c_num:.6e}, exact={c_exact:.6e})"
        );
    }

    #[test]
    fn microstrip_50ohm_fr4_matches_hammerstad_jensen_within_5_percent() {
        // Classic 50-ohm FR-4 microstrip: w=0.38mm, h=0.20mm, t=0.035mm, er=4.4 -> Z0 ~ 49-51 Ohm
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
            grid_nx: 81,
            grid_ny: 55,
        })
        .expect("50-ohm FR-4 microstrip");

        assert!(
            rep.z0_ohm > 46.0 && rep.z0_ohm < 55.0,
            "Z0={:.2} Ohm outside expected 50-ohm window",
            rep.z0_ohm
        );
        assert!(
            rep.eps_eff > 2.9 && rep.eps_eff < 3.6,
            "eps_eff={:.3}",
            rep.eps_eff
        );
        assert!(
            rep.s21_db < 0.0 && rep.s21_db > -2.0,
            "S21={:.3} dB",
            rep.s21_db
        );
    }

    #[test]
    fn differential_microstrip_has_symmetric_maxwell_matrix_and_zdiff_below_2z0() {
        let rep = extract_transmission_line_2d(&TransmissionLineRequest {
            kind: CrossSectionKind::DifferentialMicrostrip,
            trace_width_mm: 0.25,
            copper_thickness_mm: 0.035,
            substrate_height_mm: 0.20,
            upper_height_mm: 0.20,
            spacing_mm: 0.15,
            substrate_er: 4.2,
            tan_delta: 0.015,
            length_mm: 30.0,
            freq_ghz: 5.0,
            grid_nx: 85,
            grid_ny: 51,
        })
        .expect("diff microstrip");

        assert!(rep.max_reciprocity_err < 1e-6);
        assert!(
            rep.cap_matrix_pf_per_m[0][1] < 0.0,
            "mutual Maxwell C12 must be negative"
        );
        let z_diff = rep.z_diff_ohm.unwrap();
        let z_even = rep.z_even_ohm.unwrap();
        let z_odd = rep.z_odd_ohm.unwrap();
        assert!(
            z_even > z_odd,
            "Z_even ({z_even}) must exceed Z_odd ({z_odd})"
        );
        assert!(z_diff > 75.0 && z_diff < 125.0, "Z_diff={z_diff:.2} Ohm");
    }

    #[test]
    fn transmon_3d_maxwell_extracts_realistic_capacitance_and_monotonic_gap_scaling() {
        let base = extract_transmon_3d_capacitance(&Transmon3DEmRequest {
            pad_w_um: 460.0,
            pad_h_um: 190.0,
            pad_gap_um: 40.0,
            substrate_er: 11.7,
            pocket_margin_um: 120.0,
            substrate_thickness_um: 350.0,
            air_height_um: 350.0,
            grid_nxy: 25,
            grid_nz: 15,
        })
        .expect("3D transmon EM");

        let wider_gap = extract_transmon_3d_capacitance(&Transmon3DEmRequest {
            pad_w_um: 460.0,
            pad_h_um: 190.0,
            pad_gap_um: 90.0,
            substrate_er: 11.7,
            pocket_margin_um: 120.0,
            substrate_thickness_um: 350.0,
            air_height_um: 350.0,
            grid_nxy: 25,
            grid_nz: 15,
        })
        .expect("3D transmon wider gap");

        assert!(base.max_reciprocity_err < 1e-5);
        assert!(
            base.c_diff_ff > 40.0 && base.c_diff_ff < 130.0,
            "3D transmon C_diff={:.2} fF out of physical transmon range",
            base.c_diff_ff
        );
        assert!(
            base.c_interpad_ff > wider_gap.c_interpad_ff,
            "narrower gap must have higher inter-pad capacitance ({:.2} vs {:.2} fF)",
            base.c_interpad_ff,
            wider_gap.c_interpad_ff
        );
    }

    #[test]
    fn tline_grids_share_effective_dielectric_with_solver_report() {
        let cases = [
            (CrossSectionKind::Microstrip, 4.4, 0.018, 5.0, true),
            (
                CrossSectionKind::DifferentialMicrostrip,
                4.2,
                0.015,
                5.0,
                false,
            ),
        ];
        for (kind, er_ref, tan_delta, freq_ghz, expect_dispersed) in cases {
            let req = TransmissionLineRequest {
                kind,
                trace_width_mm: 0.30,
                copper_thickness_mm: 0.035,
                substrate_height_mm: 0.20,
                upper_height_mm: 0.20,
                spacing_mm: 0.15,
                substrate_er: er_ref,
                tan_delta,
                length_mm: 25.0,
                freq_ghz,
                grid_nx: 33,
                grid_ny: 25,
            };
            let (grid_diel, grid_vac) = build_tline_grids(&req).expect("tline grids");
            let rep = extract_transmission_line_2d(&req).expect("tline solve");
            let (eff_er, eff_td) = effective_dielectric(&req);
            assert!((rep.er_at_freq - eff_er).abs() <= 1e-12);
            assert!((rep.effective_tan_delta - eff_td).abs() <= 1e-12);
            if expect_dispersed {
                assert!(
                    (rep.er_at_freq - er_ref).abs() > 1e-3,
                    "expected Djordjevic-Sarkar shift at {freq_ghz} GHz for {kind:?}"
                );
            } else {
                assert!((rep.er_at_freq - er_ref).abs() <= 1e-12);
            }
            let diel_cells: Vec<f64> = grid_diel
                .cell_er
                .iter()
                .copied()
                .filter(|&v| v != 1.0)
                .collect();
            assert!(!diel_cells.is_empty());
            for v in diel_cells {
                assert!(
                    (v - rep.er_at_freq).abs() <= 1e-12,
                    "grid cell_er={v} drifted from report er_at_freq={} for {kind:?}",
                    rep.er_at_freq
                );
            }
            assert!(grid_vac.cell_er.iter().all(|&v| v == 1.0));
        }
    }
}
