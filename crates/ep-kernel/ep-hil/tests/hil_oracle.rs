//! Phase 2C Hardware-in-the-Loop Quarantine & Bayesian Calibration Passport Verification Suite.

use ep_hil::{evaluate_hil_calibration, parse_trace_csv, EvidenceTier, InstrumentProvenance};

fn sample_csv(offsets: &[f64]) -> (String, Vec<f64>) {
    let mut csv = String::from("# Oscilloscope capture\ntime_s,voltage_v\n");
    let mut sim = Vec::with_capacity(offsets.len());
    for (i, &delta) in offsets.iter().enumerate() {
        let t = (i as f64) * 1e-4;
        let v_sim = 2.5 + 0.5 * (t * 1_000.0).sin();
        let v_meas = v_sim + delta;
        csv.push_str(&format!("{t:.6},{v_meas:.6}\n"));
        sim.push(v_sim);
    }
    (csv, sim)
}

fn valid_provenance() -> InstrumentProvenance {
    InstrumentProvenance {
        instrument_model: "Rigol-DS1054Z".to_string(),
        serial_number: "DS1ZA260401234".to_string(),
        calibration_cert_id: "NIST-CAL-2026-0881".to_string(),
        sample_rate_hz: 10_000.0,
        sensor_sigma: 0.005,
        device_id: "board_unit_03".to_string(),
        train_device_ids: vec!["board_unit_01".to_string(), "board_unit_02".to_string()],
        reviewer_id: Some("eng-reviewer-01".to_string()),
        is_synthetic: false,
    }
}

#[test]
fn phase2c_test1_csv_parser_enforces_monotonic_time_and_sample_floor() {
    let bad_short = "time_s,v\n0.0,1.0\n0.1,1.1\n";
    assert!(parse_trace_csv(bad_short).is_err());

    let bad_time = "time_s,v\n0.0,1.0\n0.2,1.1\n0.1,1.2\n0.3,1.3\n0.4,1.4\n0.5,1.5\n0.6,1.6\n0.7,1.7\n0.8,1.8\n0.9,1.9\n";
    assert!(parse_trace_csv(bad_time).is_err());
}

#[test]
fn phase2c_test2_synthetic_and_unreviewed_captures_stay_quarantined() {
    let offsets = [0.002; 20];
    let (csv, sim) = sample_csv(&offsets);

    let mut synth = valid_provenance();
    synth.is_synthetic = true;
    let p1 = evaluate_hil_calibration(&csv, &sim, &synth, 0.2, 0.05);
    assert_eq!(p1.tier, EvidenceTier::QuarantinedNoGo);
    assert!(!p1.upgraded_to_tier4);

    let mut no_rev = valid_provenance();
    no_rev.reviewer_id = None;
    let p2 = evaluate_hil_calibration(&csv, &sim, &no_rev, 0.2, 0.05);
    assert_eq!(p2.tier, EvidenceTier::QuarantinedNoGo);
    assert!(!p2.upgraded_to_tier4);
}

#[test]
fn phase2c_test3_holdout_device_overlap_fails_closed() {
    let offsets = [0.001; 20];
    let (csv, sim) = sample_csv(&offsets);
    let mut overlap = valid_provenance();
    overlap.device_id = "board_unit_02".to_string(); // also in train_device_ids

    let p = evaluate_hil_calibration(&csv, &sim, &overlap, 0.2, 0.05);
    assert_eq!(p.tier, EvidenceTier::QuarantinedNoGo);
    assert!(p
        .quarantine_reasons
        .iter()
        .any(|r| r.contains("HOLDOUT_DEVICE_OVERLAP")));
}

#[test]
fn phase2c_test4_unauthenticated_disjoint_holdout_caps_below_tier4() {
    let offsets = [
        0.008, 0.011, 0.009, 0.012, 0.010, 0.007, 0.013, 0.009, 0.010, 0.011, 0.008, 0.012, 0.009,
        0.010, 0.011, 0.008, 0.010, 0.012, 0.009, 0.011,
    ];
    let (csv, sim) = sample_csv(&offsets);
    let prov = valid_provenance();

    let p = evaluate_hil_calibration(&csv, &sim, &prov, 0.20, 0.05);
    assert_eq!(
        p.tier,
        EvidenceTier::MeasurementComparisonPassedProvenanceUnverified
    );
    assert!(!p.upgraded_to_tier4);
    assert!(p
        .quarantine_reasons
        .iter()
        .any(|r| r.contains("PROVENANCE_UNVERIFIED")));
    assert_eq!(p.raw_csv_sha256.len(), 64);
    assert_eq!(p.passport_sha256.len(), 64);
    let disc = p.discrepancy.unwrap();
    assert!(
        disc.predictive_95_bound < 0.03,
        "got {:.4}",
        disc.predictive_95_bound
    );
}

#[test]
fn phase2c_test5_large_discrepancy_blocks_tier4_even_with_valid_provenance() {
    let offsets = [0.40; 20];
    let (csv, sim) = sample_csv(&offsets);
    let prov = valid_provenance();

    let p = evaluate_hil_calibration(&csv, &sim, &prov, 0.50, 0.05);
    assert_eq!(p.tier, EvidenceTier::Tier3DatasheetBound);
    assert!(!p.upgraded_to_tier4);
    let disc = p.discrepancy.unwrap();
    assert!(disc.predictive_95_bound > 0.35);
}

#[test]
fn phase2c_test6_sample_rate_mismatch_quarantines_capture() {
    let offsets = [0.005; 20];
    let (csv, sim) = sample_csv(&offsets); // 10 kHz timestamps
    let mut prov = valid_provenance();
    prov.sample_rate_hz = 1_000.0; // declared 1 kHz != 10 kHz CSV

    let p = evaluate_hil_calibration(&csv, &sim, &prov, 0.20, 0.05);
    assert_eq!(p.tier, EvidenceTier::QuarantinedNoGo);
    assert!(!p.upgraded_to_tier4);
    assert!(p
        .quarantine_reasons
        .iter()
        .any(|r| r.contains("SAMPLE_RATE_MISMATCH")));
}

#[test]
fn phase2c_test7_single_max_error_spike_blocks_pass() {
    let mut offsets = [0.001; 20];
    offsets[10] = 0.08; // exceeds 0.05 target_tolerance
    let (csv, sim) = sample_csv(&offsets);
    let prov = valid_provenance();

    let p = evaluate_hil_calibration(&csv, &sim, &prov, 0.20, 0.05);
    assert_eq!(p.tier, EvidenceTier::Tier3DatasheetBound);
    assert!(!p.upgraded_to_tier4);
}
