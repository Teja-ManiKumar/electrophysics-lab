//! TODO V3-071 — RF Control Electronics, 8-Tone PFB Multiplexed Readout DSP,
//! Caves Quantum Limit & Real-Time FPGA Feedback Latency Oracles.

use ep_quantum::{
    analyze_cryo_coax_channel, apply_nyquist_reconstruction_filter, build_rf_readout_dsp_preset,
    evaluate_amp_cascade, evaluate_fpga_feedback_latency, evaluate_rf_iq_mixer_imd3,
    optimize_readout_duration, quantize_dac_signal, run_pfb_channelizer,
    simulate_3state_readout_discriminator, AdcConfig, AmpCascadeConfig, CryoCoaxConfig,
    CryoDriveLineConfig, DacConfig, DiscriminatorKind, Dispersive3StateParams, FpgaFeedbackConfig,
    IqMixerImbalance, NyquistFilterConfig, PfbConfig, QComplex, ReadoutDurationSweepConfig,
    RfIqMixerConfig,
};
use std::f64::consts::TAU;

#[test]
fn oracle1_eight_tone_pfb_channel_isolation_and_simultaneous_decode() {
    let fs_hz = 1.6e9; // 200 MHz spacing per bin across M=8 channels
    let n_channels = 8usize;
    let n_blocks = 128usize; // 1024 input samples total -> fast in debug mode
    let n_samples = n_channels * n_blocks;
    let pfb_cfg = PfbConfig {
        num_channels: n_channels,
        taps_per_branch: 16,
        kaiser_beta: 9.5,
        cutoff_fraction_of_channel: 0.42,
        sample_rate_hz: fs_hz,
    };

    // 1a. Single-tone-per-channel sweep: inject 1 target tone with 7 adjacent blockers at 0 dBc
    // Wait: test both isolated tone leakage into all 7 neighbors AND target vs 7 blockers!
    let mut min_isolation_db = f64::INFINITY;
    for target_ch in 0..n_channels {
        let f_target = (target_ch as f64) * fs_hz / (n_channels as f64);
        let mut x = Vec::with_capacity(n_samples);
        for n in 0..n_samples {
            let t = (n as f64) / fs_hz;
            let ph = TAU * f_target * t;
            x.push(QComplex::new(ph.cos(), ph.sin()));
        }
        let rep = run_pfb_channelizer(&pfb_cfg, &x, &[0.0; 8]).expect("PFB channelizer");
        let steady_start = pfb_cfg.taps_per_branch + 4;
        let power = |ch: usize| -> f64 {
            let s = &rep.channels[ch][steady_start..];
            s.iter().map(|z| z.norm_sq()).sum::<f64>() / (s.len() as f64)
        };
        let p_sig = power(target_ch);
        assert!(p_sig > 0.5, "target ch {target_ch} power too low: {p_sig}");
        for adj_ch in 0..n_channels {
            if adj_ch == target_ch {
                continue;
            }
            let p_leak = power(adj_ch).max(1e-18);
            let iso_db = 10.0 * (p_sig / p_leak).log10();
            min_isolation_db = min_isolation_db.min(iso_db);
            assert!(
                iso_db > 50.0,
                "PFB isolation ch {target_ch} -> {adj_ch} = {iso_db:.2} dB (must be > 50 dB)"
            );
        }
    }
    println!(
        "[V3-071 Oracle 1a] 8-tone PFB min adjacent-channel isolation = {min_isolation_db:.2} dB"
    );

    // 1b. All 8 simultaneous modulated tones (distinct IQ phases representing 8 qubit states)
    let expected_phases: [f64; 8] = [0.1, 0.9, 1.7, 2.5, -2.4, -1.6, -0.8, -0.2];
    let fine_offsets_hz: [f64; 8] = [-1.5e6, 2.0e6, -0.8e6, 1.2e6, 0.5e6, -2.2e6, 1.8e6, -1.0e6];
    let mut composite = vec![QComplex::ZERO; n_samples];
    for (n, slot) in composite.iter_mut().enumerate().take(n_samples) {
        let t = (n as f64) / fs_hz;
        let mut acc = QComplex::ZERO;
        for (ch, &fine) in fine_offsets_hz.iter().enumerate() {
            let f_ch = (ch as f64) * fs_hz / (n_channels as f64) + fine;
            let ph = TAU * f_ch * t + expected_phases[ch];
            acc = acc.c_add(QComplex::new(ph.cos(), ph.sin()));
        }
        *slot = acc;
    }
    let rep = run_pfb_channelizer(&pfb_cfg, &composite, &fine_offsets_hz)
        .expect("all-8 PFB + DDC decode");
    let steady_start = pfb_cfg.taps_per_branch + 4;
    let mut max_phase_err = 0.0_f64;
    let mut max_amp_err = 0.0_f64;
    for ch in 0..n_channels {
        let s = &rep.channels[ch][steady_start..];
        let mut sum = QComplex::ZERO;
        for &z in s {
            sum = sum.c_add(z);
        }
        let avg = sum.scale(1.0 / (s.len() as f64));
        let est_ph = avg.im.atan2(avg.re);
        let mut dph = (est_ph - expected_phases[ch]).abs();
        if dph > std::f64::consts::PI {
            dph = TAU - dph;
        }
        max_phase_err = max_phase_err.max(dph);
        max_amp_err = max_amp_err.max((avg.abs() - 1.0).abs());
    }
    println!(
        "[V3-071 Oracle 1b] 8-tone simultaneous decode max_phase_err={max_phase_err:.4} rad max_amp_err={max_amp_err:.4}"
    );
    assert!(
        max_phase_err < 0.02,
        "simultaneous 8-tone phase error too large: {max_phase_err}"
    );
    assert!(
        max_amp_err < 0.02,
        "simultaneous 8-tone amplitude error too large: {max_amp_err}"
    );
}

#[test]
fn oracle2_optimal_readout_duration_and_caves_quantum_limit() {
    let freq_hz = 6.5e9;
    let caves_cfg = AmpCascadeConfig {
        freq_hz,
        phase_sensitive: false,
        pa_gain_db: 20.0,
        pa_n_add_photons: 0.5, // exact Caves quantum limit
        hemt_gain_db: 35.0,
        hemt_noise_temp_k: 2.2,
        rt_lna_noise_temp_k: 120.0,
        ambient_mxc_temp_k: 0.015,
    };
    let amp = evaluate_amp_cascade(&caves_cfg).expect("valid Caves-limited amp cascade");
    let hf_over_2kb = ep_quantum::cryo_stack::PLANCK_H_JS * freq_hz
        / (2.0 * ep_quantum::cryo_stack::BOLTZMANN_KB_JK);
    println!(
        "[V3-071 Oracle 2a] f=6.5GHz Caves limit={hf_over_2kb:.4} K, T_pa={:.4} K, T_sys={:.4} K, eta_tot={:.4}",
        amp.pa_noise_temp_k, amp.system_noise_temp_k, amp.total_quantum_efficiency
    );
    assert!(amp.pa_noise_temp_k + 1e-12 >= hf_over_2kb);
    assert!(amp.system_noise_temp_k >= amp.pa_noise_temp_k);
    assert!(amp.total_quantum_efficiency > 0.35 && amp.total_quantum_efficiency <= 0.500001);

    // Phase-insensitive amplifier violating Caves limit (n_add < 0.5) MUST fail closed!
    let mut violates_caves = caves_cfg;
    violates_caves.pa_n_add_photons = 0.25;
    let err = evaluate_amp_cascade(&violates_caves)
        .expect_err("n_add < 0.5 in phase-insensitive mode must fail closed");
    assert!(
        err.to_lowercase().contains("caves"),
        "error should cite Caves limit, got: {err}"
    );

    // Readout duration sweep: 50 ns -> 4000 ns
    let sweep_cfg = ReadoutDurationSweepConfig {
        t_min_ns: 50.0,
        t_max_ns: 4000.0,
        num_points: 80,
        kappa_hz: 2.0e6,
        chi_hz: 1.0e6,
        drive_photons_ss: 4.0,
        t1_us: 35.0,
        system_noise_temp_k: amp.system_noise_temp_k,
        freq_hz,
    };
    let sweep = optimize_readout_duration(&sweep_cfg).expect("readout duration sweep");
    assert_eq!(sweep.points.len(), 80);

    // Assert monotonic SNR growth with integration time t_ro
    for pair in sweep.points.windows(2) {
        assert!(
            pair[1].snr > pair[0].snr,
            "SNR must increase monotonically: {} ns ({}) -> {} ns ({})",
            pair[0].t_ro_ns,
            pair[0].snr,
            pair[1].t_ro_ns,
            pair[1].snr
        );
    }

    // Assert genuine U-shaped total error curve & exact match with brute-force minimum
    let first_err = sweep.points.first().unwrap().total_error;
    let last_err = sweep.points.last().unwrap().total_error;
    let min_pt = sweep
        .points
        .iter()
        .min_by(|a, b| a.total_error.total_cmp(&b.total_error))
        .unwrap();
    println!(
        "[V3-071 Oracle 2b] t_ro*={:.1} ns min_err={:.5} (first={first_err:.5}, last={last_err:.5})",
        sweep.optimal_t_ro_ns, sweep.min_total_error
    );
    assert!(
        min_pt.total_error < first_err && min_pt.total_error < last_err,
        "total error must form a genuine U-shaped curve: first={first_err}, min={}, last={last_err}",
        min_pt.total_error
    );
    assert!((sweep.optimal_t_ro_ns - min_pt.t_ro_ns).abs() < 1e-9);
    assert!((sweep.min_total_error - min_pt.total_error).abs() < 1e-12);
    assert!(sweep.optimal_t_ro_ns > 100.0 && sweep.optimal_t_ro_ns < 3500.0);
}

#[test]
fn oracle3_tx_spurs_imd3_3state_discriminator_and_fpga_feedback() {
    // 3a. DAC ENOB / INL / DNL degradation
    let fs = 2.0e9;
    let n = 1024usize;
    let f_tone = 17.0 * fs / (n as f64); // coherent bin 17
    let sine: Vec<f64> = (0..n)
        .map(|i| 0.9 * (TAU * f_tone * (i as f64) / fs).sin())
        .collect();
    let ideal_dac = quantize_dac_signal(
        &DacConfig {
            bits: 14,
            enob: 14.0,
            inl_lsb: 0.0,
            dnl_lsb: 0.0,
            full_scale_v: 1.0,
            sample_rate_hz: fs,
        },
        &sine,
        42,
    )
    .unwrap();
    let noisy_dac = quantize_dac_signal(
        &DacConfig {
            bits: 14,
            enob: 11.2,
            inl_lsb: 3.5,
            dnl_lsb: 0.8,
            full_scale_v: 1.0,
            sample_rate_hz: fs,
        },
        &sine,
        42,
    )
    .unwrap();
    assert!(ideal_dac.realized_sqnr_db > 78.0);
    assert!(noisy_dac.realized_enob < ideal_dac.realized_enob - 1.5);
    assert!(noisy_dac.peak_inl_lsb >= 3.0);

    // 3b. Nyquist reconstruction filter attenuates image above fs/2 (test with oversampled signal)
    let fs_os = 4.0e9;
    let mut two_tone = Vec::with_capacity(n);
    for i in 0..n {
        let t = (i as f64) / fs_os;
        two_tone.push((TAU * 150e6 * t).cos() + (TAU * 1.6e9 * t).cos());
    }
    let filtered = apply_nyquist_reconstruction_filter(
        &NyquistFilterConfig {
            sample_rate_hz: fs_os,
            cutoff_hz: 600e6,
            order: 4,
            num_taps: 65,
        },
        &two_tone,
    )
    .unwrap();
    assert_eq!(filtered.filtered.len(), n);
    assert!(filtered.stopband_rejection_db > 40.0);

    // 3c. IQ mixer imbalance IRR + exact IMD3 3:1 slope vs IIP3
    let mixer_cfg = RfIqMixerConfig {
        imbalance: IqMixerImbalance {
            gain_mismatch: 0.04,
            phase_skew_rad: 0.05,
            dc_offset_i: 0.005,
            dc_offset_q: -0.003,
        },
        lo_leakage_dbc: -42.0,
        iip3_dbm: 18.0,
        small_signal_gain_db: 0.0,
        r_load_ohm: 50.0,
    };
    let imd_low = evaluate_rf_iq_mixer_imd3(&mixer_cfg, -20.0, 10e6, 12e6, 400e6, 2048).unwrap();
    let imd_high = evaluate_rf_iq_mixer_imd3(&mixer_cfg, -10.0, 10e6, 12e6, 400e6, 2048).unwrap();
    let slope = (imd_high.imd3_power_dbm - imd_low.imd3_power_dbm) / 10.0;
    let expected_low = 3.0 * (-20.0) - 2.0 * 18.0; // -96 dBm
    println!(
        "[V3-071 Oracle 3c] IMD3@-20dBm={:.2} dBm (exact={expected_low:.2}), slope={slope:.3}, IRR={:.2} dB",
        imd_low.imd3_power_dbm, imd_low.image_rejection_db
    );
    assert!((imd_low.imd3_power_dbm - expected_low).abs() < 0.25);
    assert!((slope - 3.0).abs() < 0.05);
    assert!(imd_low.image_rejection_db < 45.0 && imd_low.image_rejection_db > 15.0);

    // 3d. Cryogenic coax dispersion linked with cryo_stack::analyze_cryo_drive_line
    let coax = analyze_cryo_coax_channel(
        &CryoCoaxConfig {
            length_m: 1.8,
            skin_coeff_db_per_m_sqrt_ghz: 0.8,
            diel_coeff_db_per_m_ghz: 0.15,
            eff_permittivity: 2.1,
            dispersion_ps_per_ghz_m: 12.0,
            ref_freq_hz: 5.0e9,
        },
        &[4.0e9, 5.0e9, 7.0e9],
        Some(&CryoDriveLineConfig::standard_60db_transmon()),
    )
    .unwrap();
    assert!(coax.attenuation_db_per_freq[2] > coax.attenuation_db_per_freq[0]);
    assert!(coax.cryo_drive_report.is_some());

    // 3e. 3-state |0>/|1>/|2> Bayesian / LDA / QDA discriminator
    let ro3 = Dispersive3StateParams {
        kappa_hz: 3.0e6,
        chi_hz_per_state: [0.0, -3.5e6, -6.5e6],
        drive_detuning_hz: 2.5e6,
        drive_amplitude: 2.2e6,
        readout_duration_ns: 600.0,
        noise_sigma: 0.18,
        t1_us: 60.0,
        t1_21_us: 30.0,
    };
    let bayes =
        simulate_3state_readout_discriminator(&ro3, DiscriminatorKind::Bayesian, 300, 77).unwrap();
    let lda = simulate_3state_readout_discriminator(&ro3, DiscriminatorKind::Lda, 300, 77).unwrap();
    let qda = simulate_3state_readout_discriminator(&ro3, DiscriminatorKind::Qda, 300, 77).unwrap();
    for (name, rep) in [("Bayesian", &bayes), ("LDA", &lda), ("QDA", &qda)] {
        assert!(
            rep.mean_assignment_fidelity > 0.90,
            "{name} 3-state fidelity too low: {}",
            rep.mean_assignment_fidelity
        );
        for true_s in 0..3 {
            let col_sum: f64 = rep.confusion_3x3.iter().map(|row| row[true_s]).sum();
            assert!((col_sum - 1.0).abs() < 1e-12);
        }
    }

    // 3f. Real-time FPGA feedback pipeline latency -> exact 1 - exp(-t_fb / T1)
    let fb = evaluate_fpga_feedback_latency(&FpgaFeedbackConfig {
        ringdown_ns: 180.0,
        coax_flight_ns: 24.0,
        fpga_clk_hz: 500e6, // 2 ns cycle
        adc_cycles: 16,
        pfb_cycles: 24,
        classifier_cycles: 6,
        decoder_cycles: 32,
        dac_cycles: 14,
        jitter_rms_ns: 1.5,
        t1_us: 40.0,
        t2_us: 30.0,
    })
    .unwrap();
    let expected_t_fb = 180.0 + 24.0 + (16 + 24 + 6 + 32 + 14) as f64 * 2.0; // 388 ns
    let expected_p_idle = 1.0 - (-expected_t_fb * 1e-3 / 40.0).exp();
    println!(
        "[V3-071 Oracle 3f] t_fb={:.2} ns, p_idle_t1={:.6}",
        fb.total_latency_ns, fb.idle_decoherence_t1_prob
    );
    assert!((fb.total_latency_ns - expected_t_fb).abs() < 1e-12);
    assert!((fb.idle_decoherence_t1_prob - expected_p_idle).abs() < 1e-12);
    assert!(fb.worst_case_latency_3sigma_ns > fb.total_latency_ns);
}

#[test]
fn oracle4_fail_closed_negative_controls_and_preset() {
    // Zero sample rate
    assert!(quantize_dac_signal(
        &DacConfig {
            bits: 12,
            enob: 11.0,
            inl_lsb: 0.0,
            dnl_lsb: 0.0,
            full_scale_v: 1.0,
            sample_rate_hz: 0.0,
        },
        &[0.1, 0.2],
        1
    )
    .is_err());
    // bits == 0
    assert!(quantize_dac_signal(
        &DacConfig {
            bits: 0,
            enob: 1.0,
            inl_lsb: 0.0,
            dnl_lsb: 0.0,
            full_scale_v: 1.0,
            sample_rate_hz: 1e9,
        },
        &[0.1, 0.2],
        1
    )
    .is_err());
    // ADC bits == 0
    assert!(ep_quantum::quantize_adc_signal(
        &AdcConfig {
            bits: 0,
            enob: 1.0,
            inl_lsb: 0.0,
            dnl_lsb: 0.0,
            full_scale_v: 1.0,
            sample_rate_hz: 1e9,
        },
        &[0.1, 0.2],
        1
    )
    .is_err());
    // T1 <= 0
    assert!(optimize_readout_duration(&ReadoutDurationSweepConfig {
        t_min_ns: 50.0,
        t_max_ns: 1000.0,
        num_points: 10,
        kappa_hz: 2e6,
        chi_hz: 1e6,
        drive_photons_ss: 4.0,
        t1_us: 0.0,
        system_noise_temp_k: 0.3,
        freq_hz: 6e9,
    })
    .is_err());
    assert!(evaluate_fpga_feedback_latency(&FpgaFeedbackConfig {
        ringdown_ns: 100.0,
        coax_flight_ns: 10.0,
        fpga_clk_hz: 500e6,
        adc_cycles: 4,
        pfb_cycles: 4,
        classifier_cycles: 2,
        decoder_cycles: 2,
        dac_cycles: 2,
        jitter_rms_ns: 1.0,
        t1_us: -5.0,
        t2_us: 10.0,
    })
    .is_err());
    // Preset helper succeeds
    let preset = build_rf_readout_dsp_preset().expect("rf readout dsp preset");
    assert!(preset.pfb_min_isolation_db > 50.0);
}
