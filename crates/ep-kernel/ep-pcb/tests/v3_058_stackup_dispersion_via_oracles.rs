//! TODO V3-058 — High-Layer 2L–16L+ Stackup, Causal Djordjevic-Sarkar Dispersion,
//! Hammerstad-Jensen & Huray Copper Roughness, Via-Stub Resonance & Back-Drill,
//! and Lossless JSON / S-Expression Round-Trip Oracles.

use ep_pcb::{
    analyze_via_stub, compute_copper_roughness, djordjevic_sarkar_eps, MultiLayerStackup,
    ViaSpanDef, ViaSpanKind, UM_PER_CU_OZ,
};
use std::f64::consts::PI;

#[test]
fn v3_058_oracle1_presets_2l_to_16l_warpage_and_lossless_roundtrip() {
    for n in [2usize, 4, 6, 8, 12, 16] {
        let s = MultiLayerStackup::symmetric_preset(n, n >= 8).expect("valid preset");
        assert_eq!(s.copper_layer_count(), n);
        let wp = s.audit_warpage();
        assert!(!wp.warpage_warning, "{n}L symmetric preset must not warn");
        assert!(wp.asymmetry_pct < 1e-6);

        // 1 oz outer copper thickness = 34.8 um.
        let l1 = &s.layers[1];
        assert!((l1.thickness_um - UM_PER_CU_OZ).abs() < 1e-9);
        assert!(l1.effective_etched_width_mm(0.20) > 0.20);

        // Lossless JSON + S-expression round-trip equality.
        let json = serde_json::to_string(&s).unwrap();
        let from_json: MultiLayerStackup = serde_json::from_str(&json).unwrap();
        assert_eq!(s, from_json);

        let sexpr = s.to_sexpr();
        let from_sexpr = MultiLayerStackup::from_sexpr(&sexpr).expect("valid S-expr parse");
        assert_eq!(s.name, from_sexpr.name);
        assert_eq!(s.layers.len(), from_sexpr.layers.len());
        assert_eq!(s.via_spans.len(), from_sexpr.via_spans.len());
        for (a, b) in s.layers.iter().zip(from_sexpr.layers.iter()) {
            assert_eq!(a.name, b.name);
            assert_eq!(a.kind, b.kind);
            assert!((a.thickness_um - b.thickness_um).abs() < 1e-5);
            assert!((a.er_ref - b.er_ref).abs() < 1e-5);
        }
    }

    // Intentional asymmetric stackup must trigger warpage warning > 15%.
    let mut asym = MultiLayerStackup::symmetric_preset(4, false).unwrap();
    asym.layers[1].thickness_um = 2.0 * UM_PER_CU_OZ;
    asym.layers[1].copper_weight_oz = Some(2.0);
    let wp = asym.audit_warpage();
    assert!(
        wp.warpage_warning,
        "asymmetry {}% must warn",
        wp.asymmetry_pct
    );
    assert!(wp.asymmetry_pct > 15.0);

    println!(
        "V3-058 O1: 2L..16L presets + JSON/S-expr lossless + asym_warpage={:.1}% WARN PASS",
        wp.asymmetry_pct
    );
}

#[test]
fn v3_058_oracle2_djordjevic_sarkar_causality_and_copper_roughness() {
    let f_ref = 1e9;
    let freqs = [1e6, 100e6, 1e9, 10e9, 40e9];
    let samples: Vec<_> = freqs
        .iter()
        .map(|&f| djordjevic_sarkar_eps(3.8, 0.012, f_ref, f).unwrap())
        .collect();

    // Exact anchor check at f_ref and monotonic decreasing Re(eps) with positive Im(eps).
    assert!((samples[2].eps_real - 3.8).abs() < 1e-9);
    for w in samples.windows(2) {
        assert!(
            w[0].eps_real > w[1].eps_real,
            "Re(eps) must decrease monotonically with log(f)"
        );
        assert!(w[0].eps_imag > 0.0 && w[1].eps_imag > 0.0);
    }

    // Numerical causality test via inverse DFT on H(w) = exp(-j*w*L*sqrt(eps(w))/c0):
    // for a causal medium, energy in t < 0 (second half of wrap-around DFT) must stay tiny.
    let n = 512usize;
    let df = 200e6_f64;
    let c0 = 299_792_458.0_f64;
    let len_m = 0.05_f64;
    let mut h_re = vec![0.0_f64; n];
    let mut h_im = vec![0.0_f64; n];
    h_re[0] = 1.0;
    for k in 1..(n / 2) {
        let f = k as f64 * df;
        let eps = djordjevic_sarkar_eps(3.8, 0.012, f_ref, f).unwrap();
        // sqrt(eps' - j*eps'') -> n_re - j*n_im
        let mag = eps.eps_real.hypot(eps.eps_imag);
        let n_re = (0.5 * (mag + eps.eps_real)).sqrt();
        let n_im = (0.5 * (mag - eps.eps_real)).sqrt();
        let omega = 2.0 * PI * f;
        let alpha = omega * n_im * len_m / c0;
        let beta = omega * n_re * len_m / c0;
        let att = (-alpha).exp();
        h_re[k] = att * beta.cos();
        h_im[k] = -att * beta.sin();
        h_re[n - k] = h_re[k];
        h_im[n - k] = -h_im[k];
    }
    let mut pre_energy = 0.0_f64;
    let mut post_energy = 0.0_f64;
    for t_idx in 0..n {
        let mut s = 0.0_f64;
        for k in 0..n {
            let ang = 2.0 * PI * (k * t_idx) as f64 / (n as f64);
            s += h_re[k] * ang.cos() - h_im[k] * ang.sin();
        }
        let val = s / (n as f64);
        if t_idx > n / 2 {
            pre_energy += val * val;
        } else {
            post_energy += val * val;
        }
    }
    let pre_ratio = pre_energy / (pre_energy + post_energy);
    assert!(
        pre_ratio < 0.01,
        "non-causal pre-cursor energy ratio {pre_ratio:.4} >= 0.01"
    );

    // Hammerstad-Jensen & Huray Snowball roughness increase monotonically with frequency.
    let r_low = compute_copper_roughness(1e8, 25.0, 1.4, 0.5, 0.8).unwrap();
    let r_mid = compute_copper_roughness(5e9, 25.0, 1.4, 0.5, 0.8).unwrap();
    let r_hi = compute_copper_roughness(30e9, 25.0, 1.4, 0.5, 0.8).unwrap();
    assert!(r_low.hammerstad_factor < r_mid.hammerstad_factor);
    assert!(r_mid.hammerstad_factor < r_hi.hammerstad_factor);
    assert!(r_hi.hammerstad_factor <= 2.0);
    assert!(r_low.huray_factor < r_mid.huray_factor);
    assert!(r_mid.huray_factor < r_hi.huray_factor);
    assert!(r_hi.huray_factor > 1.5);

    println!(
        "V3-058 O2: DS(1M={:.3}->40G={:.3}) causal_pre_ratio={:.2e} HJ_30G={:.2}x Huray_30G={:.2}x PASS",
        samples[0].eps_real,
        samples[4].eps_real,
        pre_ratio,
        r_hi.hammerstad_factor,
        r_hi.huray_factor
    );
}

#[test]
fn v3_058_oracle3_via_stub_resonance_backdrill_and_negative_controls() {
    let stack = MultiLayerStackup::symmetric_preset(12, true).unwrap();
    let thru = stack.via_spans[0].clone();
    let raw = analyze_via_stub(&stack, &thru, 2, 50.0, 3.65, 60.0, 1200).unwrap();
    let notch_err_pct =
        ((raw.f_notch_s21_ghz - raw.f_stub_analytic_ghz).abs() / raw.f_stub_analytic_ghz) * 100.0;
    assert!(
        notch_err_pct < 2.0,
        "via stub analytic {:.2} GHz vs S21 notch {:.2} GHz (err={notch_err_pct:.2}%)",
        raw.f_stub_analytic_ghz,
        raw.f_notch_s21_ghz
    );
    assert!(raw.notch_s21_db < -10.0);

    // Back-drill stub down to 0.25 mm -> notch shifts dramatically upward!
    let mut bd_via = thru;
    bd_via.backdrill_remaining_stub_mm = Some(0.25);
    let bd = analyze_via_stub(&stack, &bd_via, 2, 50.0, 3.65, 200.0, 1200).unwrap();
    assert!(
        bd.f_stub_analytic_ghz > raw.f_stub_analytic_ghz * 5.0,
        "back-drill must push stub resonance upward > 5x"
    );

    // Fail-closed negative controls: invalid blind/buried/microvia spans & antipad <= pad.
    let mut bad_blind = stack.clone();
    bad_blind.via_spans.push(ViaSpanDef {
        name: "BAD_BLIND".into(),
        kind: ViaSpanKind::Blind,
        start_copper_layer: 2,
        end_copper_layer: 5,
        drill_mm: 0.15,
        pad_mm: 0.3,
        antipad_mm: 0.6,
        plating_um: 20.0,
        backdrill_remaining_stub_mm: None,
        lamination_cycle: 1,
    });
    assert!(bad_blind.validate().is_err());

    let mut bad_buried = stack.clone();
    bad_buried.via_spans.push(ViaSpanDef {
        name: "BAD_BURIED".into(),
        kind: ViaSpanKind::Buried,
        start_copper_layer: 1,
        end_copper_layer: 4,
        drill_mm: 0.15,
        pad_mm: 0.3,
        antipad_mm: 0.6,
        plating_um: 20.0,
        backdrill_remaining_stub_mm: None,
        lamination_cycle: 1,
    });
    assert!(bad_buried.validate().is_err());

    let mut bad_antipad = stack.clone();
    bad_antipad.via_spans[0].antipad_mm = bad_antipad.via_spans[0].pad_mm;
    assert!(bad_antipad.validate().is_err());

    assert!(MultiLayerStackup::from_sexpr("(bad_root 123)").is_err());

    println!(
        "V3-058 O3: raw_stub={:.2}mm f_analytic={:.2}GHz f_S21={:.2}GHz (err={:.2}%, notch={:.1}dB) -> backdrill(0.25mm)={:.1}GHz PASS",
        raw.stub_len_mm,
        raw.f_stub_analytic_ghz,
        raw.f_notch_s21_ghz,
        notch_err_pct,
        raw.notch_s21_db,
        bd.f_stub_analytic_ghz
    );
}
