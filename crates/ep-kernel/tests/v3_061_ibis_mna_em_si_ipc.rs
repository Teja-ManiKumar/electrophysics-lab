//! TODO V3-061 — Full IBIS Nonlinear Buffer + Track 3 `ep-em` RLGC + Coupled MNA
//! Transient + Live IPC `siEyeIbisAnalyze` Integration Verification.

use ep_circuit::{build_coupled_tline2_companion, CoupledTline2, CoupledTline2State};
use ep_em::{extract_transmission_line_2d, CrossSectionKind, TransmissionLineRequest};
use ep_kernel::dispatch_json;
use ep_packager::{IbisBufferModel, PackageFootprint};
use serde_json::json;

#[test]
fn v3_061_oracle4_ibis_em_rlgc_coupled_mna_and_live_ipc() {
    // 1. Export & re-parse full IBIS buffer ([Pullup], [Pulldown], [POWER Clamp], [GND Clamp],
    //    [Ramp], [Rising/Falling Waveform], C_comp, [Package] R/L/C).
    let buf_orig = IbisBufferModel::cmos_reference(
        "IO_LVCMOS18_FAST",
        1.8,
        28.0,
        1.8e-12,
        150e-12,
        PackageFootprint::Qfn32.typical_parasitics(),
    )
    .expect("build IBIS reference");
    let ibs_text = buf_orig.export_ibs_text();
    let buf = IbisBufferModel::parse_ibs_text(&ibs_text).expect("parse exported .ibs");
    assert_eq!(buf.model_name, "IO_LVCMOS18_FAST");
    assert!(!buf.power_clamp_iv.is_empty() && !buf.gnd_clamp_iv.is_empty());
    assert_eq!(buf.rising_waveforms.len(), 2);
    assert_eq!(buf.falling_waveforms.len(), 2);
    assert!(IbisBufferModel::parse_ibs_text("[Model] Broken").is_err());

    let kf_rise = buf.solve_ku_kd_from_vt(true).expect("solve K-factors");
    assert!(kf_rise.len() >= 20);
    assert!(kf_rise.last().unwrap().k_u > 0.85);
    assert!(kf_rise.last().unwrap().k_d < 0.15);

    // 2. Extract real coupled RLGC matrix from Track 3 `ep-em` 2D FVM Maxwell solver.
    let em = extract_transmission_line_2d(&TransmissionLineRequest {
        kind: CrossSectionKind::DifferentialMicrostrip,
        trace_width_mm: 0.25,
        copper_thickness_mm: 0.035,
        substrate_height_mm: 0.20,
        upper_height_mm: 0.20,
        spacing_mm: 0.20,
        substrate_er: 3.8,
        tan_delta: 0.01,
        length_mm: 50.0,
        freq_ghz: 2.5,
        grid_nx: 80,
        grid_ny: 56,
    })
    .expect("ep-em coupled microstrip extraction");
    let c_s = em.cap_matrix_pf_per_m[0][0] * 1e-12;
    let c_m = -em.cap_matrix_pf_per_m[0][1] * 1e-12;
    let l_s = em.ind_matrix_nh_per_m[0][0] * 1e-9;
    let l_m = em.ind_matrix_nh_per_m[0][1] * 1e-9;
    assert!(c_m > 0.0 && l_m > 0.0);

    // 3. Drive the Track 3 coupled channel with the parsed nonlinear IBIS buffer + C_comp + pkg RLC
    //    via exact 2x2 coupled LTRA Norton companion stamping.
    let line = CoupledTline2 {
        label: "EM_COUPLED_PAIR".into(),
        r_self_per_m: 8.0,
        l_self_per_m: l_s,
        l_mutual_per_m: l_m,
        c_self_per_m: c_s,
        c_mutual_per_m: c_m,
        len_m: 0.05,
    };
    line.validate().unwrap();
    let mut state = CoupledTline2State::new_zero_dc();
    let dt = 10e-12;
    let r_term = 50.0;
    let mut i_pkg_agg = 0.0_f64;
    let mut v_die_agg = 0.0_f64;
    let mut peak_victim_far = 0.0_f64;
    let mut peak_agg_far = 0.0_f64;

    for step in 1..=140 {
        let t = (step as f64) * dt;
        let idx = ((t / 300e-12) * (kf_rise.len() - 1) as f64).round() as usize;
        let kf = &kf_rise[idx.min(kf_rise.len() - 1)];
        let (i_drv, g_drv) = buf.eval_driver_iv_and_g(v_die_agg, kf.k_u, kf.k_d);
        let (g_mat, ih1, ih2) = build_coupled_tline2_companion(&line, &state, t, dt);

        // Exact implicit Backward-Euler 3x3 near-end solve for (v_die, v1_agg, v1_vic).
        let g_ccomp = buf.c_comp_f / dt;
        let l_over_dt = buf.pkg.l_pkg_h / dt;
        let r_pkg_eff = buf.pkg.r_pkg_ohm + l_over_dt;
        let g_pkg = 1.0 / r_pkg_eff;
        let v_lhist = l_over_dt * i_pkg_agg;

        let mut aug = [
            [
                g_drv + g_ccomp + g_pkg,
                -g_pkg,
                0.0,
                i_drv + g_drv * v_die_agg + g_ccomp * v_die_agg - g_pkg * v_lhist,
            ],
            [
                -g_pkg,
                g_pkg + g_mat[0][0],
                g_mat[0][1],
                -ih1[0] + g_pkg * v_lhist,
            ],
            [0.0, g_mat[1][0], g_mat[1][1] + 1.0 / r_term, -ih1[1]],
        ];
        for col in 0..3 {
            let piv = aug[col][col];
            for item in aug[col].iter_mut().skip(col) {
                *item /= piv;
            }
            for r in 0..3 {
                if r == col {
                    continue;
                }
                let f = aug[r][col];
                for c in col..4 {
                    aug[r][c] -= f * aug[col][c];
                }
            }
        }
        let v_die_next = aug[0][3];
        let v1_next = [aug[1][3], aug[2][3]];
        let i_pkg_next = (v_die_next - v1_next[0] + v_lhist) / r_pkg_eff;

        // Solve 2x2 far-end port with 50 Ohm terminations.
        let f00 = g_mat[0][0] + 1.0 / r_term;
        let f01 = g_mat[0][1];
        let f10 = g_mat[1][0];
        let f11 = g_mat[1][1] + 1.0 / r_term;
        let det2 = f00 * f11 - f01 * f10;
        let fb0 = -ih2[0];
        let fb1 = -ih2[1];
        let v2_next = [
            (fb0 * f11 - fb1 * f01) / det2,
            (f00 * fb1 - f10 * fb0) / det2,
        ];

        let i1_0 = g_mat[0][0] * v1_next[0] + g_mat[0][1] * v1_next[1] + ih1[0];
        let i1_1 = g_mat[1][0] * v1_next[0] + g_mat[1][1] * v1_next[1] + ih1[1];
        let i2_0 = g_mat[0][0] * v2_next[0] + g_mat[0][1] * v2_next[1] + ih2[0];
        let i2_1 = g_mat[1][0] * v2_next[0] + g_mat[1][1] * v2_next[1] + ih2[1];

        state.even_hist.push_sample(
            t,
            v1_next[0] + v1_next[1],
            v2_next[0] + v2_next[1],
            i1_0 + i1_1,
            i2_0 + i2_1,
        );
        state.odd_hist.push_sample(
            t,
            v1_next[0] - v1_next[1],
            v2_next[0] - v2_next[1],
            i1_0 - i1_1,
            i2_0 - i2_1,
        );

        v_die_agg = v_die_next;
        i_pkg_agg = i_pkg_next;
        peak_agg_far = peak_agg_far.max(v2_next[0].abs());
        if v2_next[1].abs() > peak_victim_far.abs() {
            peak_victim_far = v2_next[1];
        }
    }
    assert!(
        peak_agg_far > 0.4 && peak_agg_far < 2.2,
        "IBIS driver far-end swing out of physical [0.4, 2.2] V bounds: {peak_agg_far:.3} V"
    );
    assert!(
        peak_victim_far.abs() > 0.005 && peak_victim_far.abs() < 0.5,
        "coupled EM line victim crosstalk out of physical bounds: {peak_victim_far:.5} V"
    );

    // 4. Live IPC verification + fail-closed invalid preset refusal.
    let ok_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_061_nom",
        "workspaceId": "board",
        "payload": {
            "kind": "siEyeIbisAnalyze",
            "preset": "coupled_channel_eye",
            "bitRateGbps": 4.0,
            "aggressorCount": 2,
            "mismatchOhm": 65.0
        }
    });
    let resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&ok_req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert!(resp["data"]["eye"]["eyeHeightV"].as_f64().unwrap() > 0.0);
    assert!(resp["data"]["ibisKFactorSamples"].as_u64().unwrap() >= 20);

    let bad_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_061_bad",
        "workspaceId": "board",
        "payload": {
            "kind": "siEyeIbisAnalyze",
            "bitRateGbps": -1.0
        }
    });
    let bad_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_req.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);

    println!(
        "V3-061 O4: IBIS+ep-em+CoupledLTRA agg_far={peak_agg_far:.3}V victim_fext={peak_victim_far:.4}V c_m={:.2}pF/m l_m={:.2}nH/m",
        c_m * 1e12,
        l_m * 1e9
    );
}
