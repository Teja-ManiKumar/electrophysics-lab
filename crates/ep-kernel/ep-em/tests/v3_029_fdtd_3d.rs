//! TODO V3-029 — 3D Transient FDTD Maxwell Solver & Broadband EMI/Radiation Acceptance Oracles.
//!
//! 1. Strict CFL fail-closed check, 3D CPML reflection (< -60 dB), discrete Gauss's law conservation
//!    (`div_h(eps*E) = rho` to machine precision), and monotonic late-time passive energy decay.
//! 2. ADE dispersive Debye & Lorentz dielectrics matching exact Fresnel |S21(f)| across 1..10 GHz
//!    with machine-precision discrete Gauss's law conservation including polarization `P`.
//! 3. Half-wave PEC dipole resonance (`f0 ~ 0.48 c/L` within < 2%) and Huygens-box NTFF radiation
//!    pattern matching `cos((pi/2)*cos(theta)) / sin(theta)` within < 2%.
//! 4. Rectangular PEC shielding box with front-wall slot aperture: strong out-of-band shielding
//!    effectiveness and peak aperture leakage at the analytic TE101 cavity resonance.

use ep_em::fdtd_3d::{
    compute_shielding_effectiveness_db, Axis3, EFieldDftProbe, Fdtd3D, FdtdBoundary, FdtdConfig,
    FdtdMedium, FdtdWaveform, HuygensBoxNtff, LumpedFeedPort, SoftCurrentSource,
};
use ep_em::fem_maxwell::{C0, C64};
use std::f64::consts::PI;

#[test]
fn v3_029_cfl_guard_cpml_reflection_gauss_law_and_monotonic_decay() {
    // 1. Fail-closed CFL guard (S_c > 0.99 must be rejected)
    let mut bad_cfg = FdtdConfig::uniform_cpml(24, 24, 24, 1e-3, 8);
    bad_cfg.courant_number = 1.01;
    assert!(Fdtd3D::new(bad_cfg).is_err(), "S_c > 0.99 must fail closed");

    // 2. 3D CPML reflection < -60 dB measured against an oversized reflection-free reference grid
    let dx = 2.0e-3;
    let n_pml = 10usize;
    let cfg_pml = FdtdConfig::uniform_cpml(34, 34, 34, dx, n_pml);
    let mut sim_pml = Fdtd3D::new(cfg_pml).unwrap();

    let pad = 28usize;
    let mut cfg_ref = FdtdConfig::uniform_cpml(34 + 2 * pad, 34 + 2 * pad, 34 + 2 * pad, dx, 4);
    cfg_ref.bc_x = FdtdBoundary::Pec;
    cfg_ref.bc_y = FdtdBoundary::Pec;
    cfg_ref.bc_z = FdtdBoundary::Pec;
    let mut sim_ref = Fdtd3D::new(cfg_ref).unwrap();

    let dt = sim_pml.dt;
    let wf = FdtdWaveform::Gaussian {
        t0_s: 28.0 * dt,
        tau_s: 7.0 * dt,
        amplitude: 1.0e3,
    };
    let (sx, sy, sz) = (17usize, 17usize, 17usize);
    let (px, py, pz) = (22usize, 17usize, 17usize);

    sim_pml.soft_sources.push(SoftCurrentSource {
        axis: Axis3::Z,
        i: sx,
        j: sy,
        k: sz,
        waveform: wf,
    });
    sim_ref.soft_sources.push(SoftCurrentSource {
        axis: Axis3::Z,
        i: sx + pad,
        j: sy + pad,
        k: sz + pad,
        waveform: wf,
    });

    let mut max_ref = 0.0_f64;
    let mut max_diff = 0.0_f64;
    for _ in 0..95 {
        sim_pml.step();
        sim_ref.step();
        let e_p = sim_pml.ez[sim_pml.idx_ez(px, py, pz)];
        let e_r = sim_ref.ez[sim_ref.idx_ez(px + pad, py + pad, pz + pad)];
        max_ref = max_ref.max(e_r.abs());
        max_diff = max_diff.max((e_p - e_r).abs());
    }
    let r_db = 20.0 * (max_diff / max_ref.max(1e-30)).max(1e-16).log10();
    assert!(
        r_db < -60.0,
        "3D CPML reflection {r_db:.2} dB must be < -60 dB"
    );

    // 3. Machine-precision discrete Gauss's law div_h(eps*E) = rho across interior
    let mut sim_g = Fdtd3D::new(FdtdConfig::uniform_cpml(30, 30, 30, dx, 8)).unwrap();
    sim_g.set_box_medium(
        10,
        15,
        10,
        20,
        10,
        20,
        FdtdMedium::Isotropic {
            eps_r: 4.5,
            mu_r: 1.0,
            sigma_e: 0.0,
            sigma_m: 0.0,
        },
    );
    // Zero-DC-integral differentiated Gaussian leaves zero static charge so radiated energy decays completely
    let wf_zero_dc = FdtdWaveform::DifferentiatedGaussian {
        t0_s: 28.0 * dt,
        tau_s: 7.0 * dt,
        amplitude: 1.0e3,
    };
    sim_g.soft_sources.push(SoftCurrentSource {
        axis: Axis3::Z,
        i: 16,
        j: 15,
        k: 15,
        waveform: wf_zero_dc,
    });
    let mut peak_e = 0.0_f64;
    for _ in 0..70 {
        sim_g.step();
        peak_e = peak_e.max(sim_g.total_em_energy_j());
    }
    let gauss_rel = sim_g.max_gauss_law_rel_residual(9, 21, 9, 21, 9, 21);
    assert!(
        gauss_rel < 1e-12,
        "Discrete Gauss's law residual {gauss_rel:.3e} must be < 1e-12"
    );

    // 4. Late-time monotonic passive energy decay after excitation ceases
    assert!(peak_e > 0.0);
    for _ in 0..320 {
        sim_g.step();
    }
    let late_e1 = sim_g.total_em_energy_j();
    for _ in 0..240 {
        sim_g.step();
    }
    let late_e2 = sim_g.total_em_energy_j();
    assert!(
        late_e2.is_finite() && late_e2 <= late_e1 && late_e2 < 1e-4 * peak_e,
        "Late-time energy must decay monotonically: peak={peak_e:.3e}, e1={late_e1:.3e}, e2={late_e2:.3e}"
    );
    for _ in 0..40 {
        sim_g.step();
    }
    assert!(sim_g.total_em_energy_j() <= late_e2 + 1e-30);
}

#[test]
fn v3_029_ade_debye_and_lorentz_dispersive_slabs_match_fresnel_and_gauss() {
    let dz = 0.5e-3;
    let nz = 220usize;
    let slab_k0 = 100usize;
    let slab_k1 = 120usize;
    let slab_d = ((slab_k1 - slab_k0) as f64) * dz;

    let freqs: Vec<f64> = (0..19).map(|k| 1.0e9 + 0.5e9 * (k as f64)).collect();

    let run_tem_slab = |med_opt: Option<FdtdMedium>| -> Vec<C64> {
        let cfg = FdtdConfig {
            nx: 1,
            ny: 1,
            nz,
            dx: dz,
            dy: dz,
            dz,
            courant_number: 0.95,
            bc_x: FdtdBoundary::Pmc,
            bc_y: FdtdBoundary::Pec,
            bc_z: FdtdBoundary::default_cpml(10),
        };
        let mut sim = Fdtd3D::new(cfg).unwrap();
        if let Some(med) = med_opt {
            sim.set_box_medium(0, 1, 0, 1, slab_k0, slab_k1, med);
        }
        let dt = sim.dt;
        sim.soft_sources.push(SoftCurrentSource {
            axis: Axis3::X,
            i: 0,
            j: 0,
            k: 40,
            waveform: FdtdWaveform::Gaussian {
                t0_s: 120.0 * dt,
                tau_s: 25.0 * dt,
                amplitude: 1.0e3,
            },
        });
        sim.dft_probes
            .push(EFieldDftProbe::new(Axis3::X, 0, 0, 150, freqs.clone()));

        for _ in 0..2200 {
            sim.step();
        }
        sim.dft_probes[0].e_dft.clone()
    };

    let e_inc = run_tem_slab(None);

    let eps_inf = 2.0;
    let delta_eps = 2.5;
    let tau_s = 50.0e-12;
    let e_deb = run_tem_slab(Some(FdtdMedium::Debye {
        eps_inf,
        delta_eps,
        tau_s,
        sigma_e: 0.0,
    }));

    let w0 = 2.0 * PI * 6.0e9;
    let damping = 0.25 * w0;
    let e_lor = run_tem_slab(Some(FdtdMedium::Lorentz {
        eps_inf,
        delta_eps,
        omega0_rad_s: w0,
        damping_rad_s: damping,
        sigma_e: 0.0,
    }));

    let c64_sqrt = |z: C64| -> C64 {
        let r = z.abs().sqrt();
        let half_th = 0.5 * z.arg();
        C64::new(r * half_th.cos(), r * half_th.sin())
    };
    let exact_s21_mag = |f: f64, eps_c: C64| -> f64 {
        let nr = c64_sqrt(eps_c);
        let k0 = 2.0 * PI * f / C0;
        let arg = nr.scale(k0 * slab_d);
        let e_pos = C64::new(-arg.im, arg.re).exp();
        let e_neg = C64::new(arg.im, -arg.re).exp();
        let cos_a = e_pos.add(e_neg).scale(0.5);
        let sin_a = e_pos.sub(e_neg).div(C64::new(0.0, 2.0));
        let den = cos_a
            .scale(2.0)
            .add(C64::j().mul(nr.add(C64::one().div(nr))).mul(sin_a));
        C64::new(2.0, 0.0).div(den).abs()
    };

    let mut max_err_deb = 0.0_f64;
    let mut max_err_lor = 0.0_f64;
    for (k, &f) in freqs.iter().enumerate() {
        let w = 2.0 * PI * f;
        let eps_deb =
            C64::new(eps_inf, 0.0).add(C64::new(delta_eps, 0.0).div(C64::new(1.0, w * tau_s)));
        let s21_deb_ex = exact_s21_mag(f, eps_deb);
        let s21_deb_num = e_deb[k].div(e_inc[k]).abs();
        max_err_deb = max_err_deb.max((s21_deb_num - s21_deb_ex).abs());

        let eps_lor = C64::new(eps_inf, 0.0).add(
            C64::new(delta_eps * w0 * w0, 0.0).div(C64::new(w0 * w0 - w * w, 2.0 * w * damping)),
        );
        let s21_lor_ex = exact_s21_mag(f, eps_lor);
        let s21_lor_num = e_lor[k].div(e_inc[k]).abs();
        max_err_lor = max_err_lor.max((s21_lor_num - s21_lor_ex).abs());
    }
    assert!(
        max_err_deb < 0.01,
        "ADE Debye Fresnel |S21| error {max_err_deb:.4} must be < 0.01"
    );
    assert!(
        max_err_lor < 0.01,
        "ADE Lorentz Fresnel |S21| error {max_err_lor:.4} must be < 0.01"
    );

    // 3D ADE Debye discrete Gauss's law div_h(eps_0*eps_inf*E + P) = rho to machine precision
    let mut sim3 = Fdtd3D::new(FdtdConfig::uniform_cpml(26, 26, 26, 2.0e-3, 8)).unwrap();
    sim3.set_box_medium(
        10,
        16,
        10,
        16,
        10,
        16,
        FdtdMedium::Debye {
            eps_inf: 2.0,
            delta_eps: 3.0,
            tau_s: 40.0e-12,
            sigma_e: 0.0,
        },
    );
    let dt3 = sim3.dt;
    sim3.soft_sources.push(SoftCurrentSource {
        axis: Axis3::Z,
        i: 13,
        j: 13,
        k: 13,
        waveform: FdtdWaveform::Gaussian {
            t0_s: 20.0 * dt3,
            tau_s: 6.0 * dt3,
            amplitude: 1.0e3,
        },
    });
    for _ in 0..45 {
        sim3.step();
    }
    let g3 = sim3.max_gauss_law_rel_residual(9, 17, 9, 17, 9, 17);
    assert!(
        g3 < 1e-12,
        "3D ADE Debye discrete Gauss's law residual {g3:.3e} must be < 1e-12"
    );
}

#[test]
fn v3_029_half_wave_dipole_resonance_and_ntff_radiation_pattern() {
    let delta = 2.0e-3;
    let (nx, ny, nz) = (36usize, 36usize, 96usize);
    let mut sim = Fdtd3D::new(FdtdConfig::uniform_cpml(nx, ny, nz, delta, 8)).unwrap();

    let cx = nx / 2;
    let cy = ny / 2;
    let cz = nz / 2;
    let half_arm = 32usize; // Thin wire L = 65 * delta = 130 mm (L / 2a_eff ~ 141)
    let kz0 = cz - half_arm;
    let kz1 = cz + half_arm + 1;
    let dipole_len_m = ((kz1 - kz0) as f64) * delta;
    let f0_analytic = 0.48 * C0 / dipole_len_m;

    sim.set_thin_wire_z_subcell(cx, cy, kz0, kz1, Some(cz), 0.005 * delta);

    let dt = sim.dt;
    let freqs: Vec<f64> = (0..121)
        .map(|k| 0.80e9 + 0.60e9 * (k as f64) / 120.0)
        .collect();
    let feed = LumpedFeedPort::new(
        cx,
        cy,
        cz,
        73.0,
        FdtdWaveform::Gaussian {
            t0_s: 60.0 * dt,
            tau_s: 16.0 * dt,
            amplitude: 1.0,
        },
        freqs.clone(),
    );
    sim.add_lumped_feed_port(feed);

    sim.huygens_boxes.push(HuygensBoxNtff::new(
        cx - 6,
        cx + 6,
        cy - 6,
        cy + 6,
        kz0 - 4,
        kz1 + 4,
        f0_analytic,
    ));

    for _ in 0..1000 {
        sim.step();
    }

    let zin = sim.feed_ports[0].input_impedance();
    let mut f0_meas = None;
    let mut r_in_res = 0.0_f64;
    for k in 0..(freqs.len() - 1) {
        let x0 = zin[k].im;
        let x1 = zin[k + 1].im;
        if x0 <= 0.0 && x1 >= 0.0 && (x1 - x0) > 1e-6 {
            let frac = -x0 / (x1 - x0);
            f0_meas = Some(freqs[k] + frac * (freqs[k + 1] - freqs[k]));
            r_in_res = zin[k].re + frac * (zin[k + 1].re - zin[k].re);
            break;
        }
    }
    let f0_fdtd = f0_meas.expect("half-wave dipole must exhibit series resonance X_in(f0)=0");
    let f0_err = ((f0_fdtd - f0_analytic) / f0_analytic).abs();
    assert!(
        f0_err < 0.02,
        "Half-wave dipole f0_fdtd={:.4} GHz vs 0.48*c/L={:.4} GHz (err={:.2}% must be < 2%)",
        f0_fdtd / 1e9,
        f0_analytic / 1e9,
        f0_err * 100.0
    );
    assert!(
        (55.0..=105.0).contains(&r_in_res),
        "Half-wave dipole resonant resistance R_in={r_in_res:.1} ohm out of physical range"
    );

    let hb = &sim.huygens_boxes[0];
    let (e_th_90, e_ph_90) = hb.far_field_e_theta_phi(delta, delta, delta, 0.5 * PI, 0.0);
    let e_max = e_th_90.abs();
    assert!(e_max > 0.0);
    assert!(
        e_ph_90.abs() / e_max < 1e-4,
        "Cross-polarization |E_phi|/|E_theta| must be negligible"
    );

    for deg in [15.0_f64, 30.0, 45.0, 60.0, 75.0, 90.0] {
        let th = deg.to_radians();
        let (eth, _) = hb.far_field_e_theta_phi(delta, delta, delta, th, 0.0);
        let pat_fdtd = eth.abs() / e_max;
        let pat_exact = ((0.5 * PI * th.cos()).cos() / th.sin()).abs();
        let err = (pat_fdtd - pat_exact).abs();
        assert!(
            err < 0.02,
            "Dipole NTFF pattern at theta={deg} deg: fdtd={pat_fdtd:.4} vs analytic={pat_exact:.4} (err={:.2}% must be < 2%)",
            err * 100.0
        );
    }
}

#[test]
fn v3_029_shielding_box_aperture_leakage_matches_cavity_resonance() {
    let delta = 5.0e-3;
    let (nx, ny, nz) = (34usize, 28usize, 36usize);
    let (ix0, ix1) = (11usize, 23usize);
    let (iy0, iy1) = (11usize, 17usize);
    let (iz0, iz1) = (15usize, 25usize);
    let a = ((ix1 - ix0) as f64) * delta;
    let d = ((iz1 - iz0) as f64) * delta;
    let f101_analytic = 0.5 * C0 * ((1.0 / a).powi(2) + (1.0 / d).powi(2)).sqrt();

    let freqs: Vec<f64> = (0..161)
        .map(|k| 1.5e9 + 3.5e9 * (k as f64) / 160.0)
        .collect();

    let run_emi = |with_box: bool| -> Vec<C64> {
        let mut sim = Fdtd3D::new(FdtdConfig::uniform_cpml(nx, ny, nz, delta, 8)).unwrap();
        if with_box {
            // Horizontal EMI slot aperture (4 cells = 20 mm wide x 1 cell = 5 mm tall) in front wall z = iz0
            sim.set_pec_shielding_box(
                ix0,
                ix1,
                iy0,
                iy1,
                iz0,
                iz1,
                Some((ix0 + 4, ix0 + 8, iy0 + 2, iy0 + 3)),
            );
        }
        let dt = sim.dt;
        sim.soft_sources.push(SoftCurrentSource {
            axis: Axis3::Y,
            i: (ix0 + ix1) / 2,
            j: (iy0 + iy1) / 2,
            k: iz0 - 4,
            waveform: FdtdWaveform::Gaussian {
                t0_s: 45.0 * dt,
                tau_s: 11.0 * dt,
                amplitude: 1.0e3,
            },
        });
        sim.dft_probes.push(EFieldDftProbe::new(
            Axis3::Y,
            (ix0 + ix1) / 2,
            (iy0 + iy1) / 2,
            (iz0 + iz1) / 2,
            freqs.clone(),
        ));
        for _ in 0..900 {
            sim.step();
        }
        sim.dft_probes[0].e_dft.clone()
    };

    let e_free = run_emi(false);
    let e_box = run_emi(true);
    let se_db = compute_shielding_effectiveness_db(&e_free, &e_box);

    let idx_2ghz = freqs
        .iter()
        .enumerate()
        .min_by(|a, b| {
            (a.1 - 2.0e9)
                .abs()
                .partial_cmp(&(b.1 - 2.0e9).abs())
                .unwrap()
        })
        .unwrap()
        .0;
    assert!(
        se_db[idx_2ghz] > 15.0,
        "Sub-cutoff 2 GHz shielding effectiveness {:.1} dB must exceed 15 dB",
        se_db[idx_2ghz]
    );

    let (min_idx, &se_min) = se_db
        .iter()
        .enumerate()
        .filter(|&(i, _)| freqs[i] >= 3.0e9 && freqs[i] <= 4.5e9)
        .min_by(|a, b| a.1.partial_cmp(b.1).unwrap())
        .unwrap();
    let f_peak = freqs[min_idx];
    let f_err = ((f_peak - f101_analytic) / f101_analytic).abs();
    assert!(
        f_err < 0.04,
        "Aperture leakage peak f={:.4} GHz vs analytic TE101={:.4} GHz (err={:.2}%)",
        f_peak / 1e9,
        f101_analytic / 1e9,
        f_err * 100.0
    );
    assert!(
        se_db[idx_2ghz] - se_min > 15.0,
        "Resonant cavity leakage must cause > 15 dB SE drop (2 GHz: {:.1} dB, TE101 min: {:.1} dB)",
        se_db[idx_2ghz],
        se_min
    );
}
