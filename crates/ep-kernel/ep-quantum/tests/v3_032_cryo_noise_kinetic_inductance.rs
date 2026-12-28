//! TODO V3-032 — 60 dB Cryogenic Thermal Photon Floor & Mattis-Bardeen / London Kinetic Inductance Oracles.

use ep_quantum::cryo_stack::{
    analyze_full_cryo_stack, bose_einstein_photons, kinetic_inductance_per_square_h,
    resonator_kinetic_inductance_shift, CryoFullStackConfig, SuperconductorFilm, BCS_GAP_RATIO,
    BOLTZMANN_KB_JK, HBAR_JS, MU0_H_PER_M,
};
use std::f64::consts::PI;

#[test]
fn v3_032_60db_cryo_drive_line_thermal_photon_floor_bounds_and_quench() {
    // 1. Standard 60 dB XLD400 drive line at 5 GHz, 15 mK
    let cfg = CryoFullStackConfig::standard_60db_xld400(8, 2);
    let rep = analyze_full_cryo_stack(&cfg).unwrap();

    assert!(!rep.mxc_quenched);
    assert!((rep.total_discrete_attenuation_db - 60.0).abs() < 1e-12);

    // Quantitative acceptance oracle: n_th < 1e-3 at 5 GHz, 15 mK
    assert!(
        rep.n_photons_mxc > 0.0 && rep.n_photons_mxc < 1.0e-3,
        "60 dB drive line thermal photon floor n_th={:.4e} must satisfy 0 < n_th < 1e-3",
        rep.n_photons_mxc
    );

    // Hard invariant: every stage's photon number is strictly positive and bounded by Bose-Einstein limits
    let n_be_min = bose_einstein_photons(cfg.freq_hz, rep.stages[5].equilibrium_temp_k);
    let n_be_max = bose_einstein_photons(cfg.freq_hz, rep.stages[0].equilibrium_temp_k);
    let mut prev_n = rep.n_photons_300k;
    for st in &rep.stages {
        assert!(
            st.n_photons_out > 0.0 && st.n_photons_out >= n_be_min && st.n_photons_out <= n_be_max,
            "Stage {} photon occupancy {:.4e} violated Bose-Einstein bounds [{:.4e}, {:.4e}]",
            st.label,
            st.n_photons_out,
            n_be_min,
            n_be_max
        );
        // Passive attenuator chain from 300 K -> 15 mK must be monotonically non-increasing
        assert!(st.n_photons_out <= prev_n + 1e-15);
        prev_n = st.n_photons_out;
    }

    // 2. Overdriving MXC heat load above 12 mW cooling curve triggers fail-closed quench and raises n_th
    let mut cfg_quench = cfg;
    cfg_quench.thermal_config.plates[5].active_load_w = 0.025; // 25 mW > 12 mW MXC limit
    let rep_q = analyze_full_cryo_stack(&cfg_quench).unwrap();
    assert!(rep_q.mxc_quenched);
    assert!(rep_q.any_stage_quenched);
    assert!(rep_q.stages[5].equilibrium_temp_k > 0.045);
    assert!(rep_q.n_photons_mxc > rep.n_photons_mxc);
}

#[test]
fn v3_032_nb_al_tin_mattis_bardeen_london_kinetic_inductance_vs_thickness() {
    let t_mxc = 0.015; // 15 mK

    // Verify Nb, Al, and TiN across film thicknesses (10 nm .. 100 nm) against exact closed-form theory (< 2%)
    for (name, builder) in [
        (
            "Nb",
            SuperconductorFilm::niobium as fn(f64) -> SuperconductorFilm,
        ),
        (
            "Al",
            SuperconductorFilm::aluminum as fn(f64) -> SuperconductorFilm,
        ),
        (
            "TiN",
            SuperconductorFilm::titanium_nitride as fn(f64) -> SuperconductorFilm,
        ),
    ] {
        let mut prev_lk_mb = f64::INFINITY;
        let mut prev_lk_lon = f64::INFINITY;

        for &d_nm in &[10.0_f64, 20.0, 50.0, 100.0] {
            let film = builder(d_nm);
            let res = kinetic_inductance_per_square_h(&film, t_mxc).unwrap();

            // Exact T -> 0 dirty-limit analytic reference: L_k = hbar * (rho_n / d) / (pi * Delta_0)
            let delta_0 = BCS_GAP_RATIO * BOLTZMANN_KB_JK * film.tc_k;
            let lk_exact_mb = (HBAR_JS * (film.rho_n_ohm_m / (d_nm * 1e-9)))
                / (PI
                    * delta_0
                    * (delta_0 / (2.0 * BOLTZMANN_KB_JK * t_mxc))
                        .min(350.0)
                        .tanh());
            let rel_err_mb = (res.lk_mattis_bardeen_h_per_sq - lk_exact_mb).abs() / lk_exact_mb;
            assert!(
                rel_err_mb < 0.02,
                "{name} ({d_nm} nm) Mattis-Bardeen error {:.3}% must be < 2%",
                rel_err_mb * 100.0
            );

            // Exact London finite-thickness analytic reference
            let lam_exact = ((HBAR_JS * film.rho_n_ohm_m) / (PI * MU0_H_PER_M * delta_0)).sqrt();
            let lk_exact_lon = MU0_H_PER_M * lam_exact / ((d_nm * 1e-9) / lam_exact).tanh();
            let rel_err_lon = (res.lk_london_finite_h_per_sq - lk_exact_lon).abs() / lk_exact_lon;
            assert!(
                rel_err_lon < 0.02,
                "{name} ({d_nm} nm) London finite-thickness error {:.3}% must be < 2%",
                rel_err_lon * 100.0
            );

            // Strictly decreasing kinetic inductance with increasing film thickness
            assert!(res.lk_mattis_bardeen_h_per_sq < prev_lk_mb);
            assert!(res.lk_london_finite_h_per_sq < prev_lk_lon);
            prev_lk_mb = res.lk_mattis_bardeen_h_per_sq;
            prev_lk_lon = res.lk_london_finite_h_per_sq;
        }
    }

    // Verify exact 1/d thickness scaling ratio for thin Al films (10 nm vs 20 nm -> exact 2.0x within < 2%)
    let al_10 =
        kinetic_inductance_per_square_h(&SuperconductorFilm::aluminum(10.0), t_mxc).unwrap();
    let al_20 =
        kinetic_inductance_per_square_h(&SuperconductorFilm::aluminum(20.0), t_mxc).unwrap();
    let ratio = al_10.lk_london_finite_h_per_sq / al_20.lk_london_finite_h_per_sq;
    assert!(
        (ratio - 2.0).abs() / 2.0 < 0.02,
        "Thin-film Al 10nm/20nm Lk ratio {ratio:.4} must match 2.0 within < 2%"
    );

    // Verify temperature divergence as T approaches Tc (gap suppression increases Lk)
    let al_film = SuperconductorFilm::aluminum(20.0);
    let al_cold = kinetic_inductance_per_square_h(&al_film, 0.015).unwrap();
    let al_warm = kinetic_inductance_per_square_h(&al_film, 0.90).unwrap();
    assert!(al_warm.lk_mattis_bardeen_h_per_sq > 1.5 * al_cold.lk_mattis_bardeen_h_per_sq);

    // Verify fail-closed normal-state refusal at T >= Tc
    assert!(kinetic_inductance_per_square_h(&al_film, 1.20).is_err());
    assert!(kinetic_inductance_per_square_h(&al_film, 1.50).is_err());

    // Verify TiN high-kinetic-inductance resonator frequency shift
    let tin_20 =
        kinetic_inductance_per_square_h(&SuperconductorFilm::titanium_nitride(20.0), t_mxc)
            .unwrap();
    let (alpha_k, f_shifted) = resonator_kinetic_inductance_shift(
        7.0e9,
        4.2e-7,
        10.0e-6,
        tin_20.lk_mattis_bardeen_h_per_sq,
    )
    .unwrap();
    assert!(
        alpha_k > 0.70 && alpha_k < 0.90,
        "TiN 20nm CPW kinetic fraction {alpha_k:.3}"
    );
    assert!(
        f_shifted < 4.0e9 && f_shifted > 2.0e9,
        "TiN shifted f_r = {:.3} GHz",
        f_shifted / 1e9
    );
}
