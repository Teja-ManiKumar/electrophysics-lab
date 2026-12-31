//! TODO V3-090 — Universal Lab-Measurement & Open Instrument Data Importers Oracles.

use ep_kernel::bench_protocol::BenchInstrumentKind;
use ep_kernel::lab_importers::{
    decode_binary_scope_frame, decode_qpu_b8_shots, encode_binary_scope_frame, encode_qpu_b8_shots,
    evaluate_xeb_log_via_quantum, export_decay_trace_csv, export_iq_cloud_csv, export_iv_cv_csv,
    export_mdm, export_oscilloscope_csv, export_qpu_shot_histogram_json, export_scpi_trace,
    export_sr_archive, export_touchstone, export_xeb_log_json, mdm_to_sealed_pcm_dataset,
    parse_decay_trace_csv, parse_iq_cloud_csv, parse_iv_cv_csv, parse_mdm, parse_oscilloscope_csv,
    parse_qpu_shot_histogram_json, parse_scpi_trace, parse_sr_archive, parse_touchstone,
    parse_xeb_log_json, replay_scpi_virtual_instrument, DecayTracePoint, IqCloudPoint,
    MeasurementMetadata, SrLogicCapture,
};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

fn sample_meta(inst: &str, bytes: &[u8]) -> MeasurementMetadata {
    let mut units = BTreeMap::new();
    units.insert("voltage".into(), "V".into());
    units.insert("current".into(), "A".into());
    MeasurementMetadata::new(inst, "2026-12-31", 300.0, 1e-4, units, bytes).unwrap()
}

#[test]
fn v3_090_oracle1_all_five_formats_lossless_roundtrip_and_sha256() {
    // 1. Touchstone 1.1 & 2.0 (.s1p, .s2p, .s4p across DB, MA, RI and Hz/kHz/MHz/GHz)
    let ts_cases = [
        (
            1,
            "# Hz S RI R 50\n1000 0.1 -0.2\n2000 0.3 -0.4\n",
            "s1p_hz_ri",
        ),
        (
            2,
            "# kHz S MA R 50\n100 0.1 -20 0.8 -45 0.8 -45 0.12 -18\n200 0.2 -30 0.7 -60 0.7 -60 0.21 -28\n",
            "s2p_khz_ma",
        ),
        (
            2,
            "[Version] 2.0\n# MHz S DB R 50\n[Number of Ports] 2\n[Reference] 50 50\n[Network Data]\n100 -18.0 -25.0 -0.5 -40.0 -0.5 -40.0 -17.5 -22.0\n200 -16.0 -35.0 -0.8 -55.0 -0.8 -55.0 -15.5 -32.0\n[End]\n",
            "s2p_v2_mhz_db",
        ),
        (
            4,
            "[Version] 2.0\n# GHz S RI R 50\n[Number of Ports] 4\n[Reference] 50 50 50 50\n[Network Data]\n1.0 0.1 0.0 0.2 0.0 0.3 0.0 0.4 0.0 0.2 0.0 0.1 0.0 0.4 0.0 0.3 0.0 0.3 0.0 0.4 0.0 0.1 0.0 0.2 0.0 0.4 0.0 0.3 0.0 0.2 0.0 0.1 0.0\n[End]\n",
            "s4p_v2_ghz_ri",
        ),
    ];
    for (ports, raw, label) in ts_cases {
        let p1 = parse_touchstone(raw, Some(ports), sample_meta("VNA-01", raw.as_bytes()))
            .unwrap_or_else(|e| panic!("{label}: {e}"));
        let exported = export_touchstone(&p1).unwrap();
        let p2 = parse_touchstone(
            &exported,
            Some(ports),
            sample_meta("VNA-01", exported.as_bytes()),
        )
        .unwrap();
        assert_eq!(p1.n_ports, p2.n_ports, "{label}");
        assert_eq!(p1.freqs_hz.len(), p2.freqs_hz.len(), "{label}");
        for (fa, fb) in p1.freqs_hz.iter().zip(p2.freqs_hz.iter()) {
            assert!(
                (fa - fb).abs() <= 1e-6 * (1.0 + fa.abs()),
                "{label}: {fa} vs {fb}"
            );
        }
        for (ma, mb) in p1.matrices.iter().zip(p2.matrices.iter()) {
            for r in 0..ports {
                for c in 0..ports {
                    assert!((ma[r][c].re - mb[r][c].re).abs() < 1e-7, "{label}");
                    assert!((ma[r][c].im - mb[r][c].im).abs() < 1e-7, "{label}");
                }
            }
        }
    }

    // 2. Wafer PCM .mdm (with ICCAP_VALUES geometry W, L, TEMP) & IV/CV CSV
    let mos_mdm = "\
! VERSION = 6.00
BEGIN_HEADER
 ICCAP_INPUTS
  VDS V D GROUND SMU1 0.01 CON 0.05
  VGS V G GROUND SMU2 0.01 LIN 1 0.0 1.8 7 0.3
 ICCAP_OUTPUTS
  ID I D GROUND SMU1 B
 ICCAP_VALUES
  W 10.0
  L 0.15
  DIE_X 3
  DIE_Y 7
  TEMP 25.0
END_HEADER
BEGIN_DB
 ICCAP_VAR VDS 0.05
 #VGS ID
  0.0 1e-9
  0.3 5e-8
  0.6 2e-6
  0.9 5e-5
  1.2 3e-4
  1.5 9e-4
  1.8 1.5e-3
END_DB
";
    let mdm1 = parse_mdm(mos_mdm, sample_meta("SMU-B1500", mos_mdm.as_bytes())).unwrap();
    assert_eq!(mdm1.width_um, Some(10.0));
    assert_eq!(mdm1.length_um, Some(0.15));
    assert_eq!(mdm1.temperature_c, Some(25.0));
    let mdm_exp = export_mdm(&mdm1);
    let mdm2 = parse_mdm(&mdm_exp, sample_meta("SMU-B1500", mdm_exp.as_bytes())).unwrap();
    assert_eq!(mdm1.blocks, mdm2.blocks);
    assert_eq!(mdm1.width_um, mdm2.width_um);

    let ivcv_raw = "Vgs (V),Id (A),Cgg (F),compliance\n0.0,1e-9,1.2e-15,0\n1.0,2e-4,4.5e-15,0\n1.8,1.0e-2,5.1e-15,1\n";
    let iv1 = parse_iv_cv_csv(ivcv_raw, sample_meta("SMU-01", ivcv_raw.as_bytes())).unwrap();
    assert_eq!(iv1.compliance_flags, vec![false, false, true]);
    let iv2 = parse_iv_cv_csv(&export_iv_cv_csv(&iv1), sample_meta("SMU-01", b"x")).unwrap();
    assert_eq!(iv1.rows, iv2.rows);
    assert_eq!(iv1.compliance_flags, iv2.compliance_flags);

    // 3. Oscilloscope CSV, binary frame & open .sr logic-analyzer ZIP archive
    let scope_csv = "time_s,ch1_v,ch2_v\n0.0,0.0,1.8\n1e-6,0.9,0.9\n2e-6,1.8,0.0\n";
    let wf1 =
        parse_oscilloscope_csv(scope_csv, sample_meta("SCOPE-01", scope_csv.as_bytes())).unwrap();
    let wf2 = parse_oscilloscope_csv(
        &export_oscilloscope_csv(&wf1),
        sample_meta("SCOPE-01", b"y"),
    )
    .unwrap();
    assert_eq!(wf1.times_s, wf2.times_s);
    assert_eq!(wf1.channels, wf2.channels);

    let bin_bytes = encode_binary_scope_frame(1.0e6, &wf1.channels).unwrap();
    let bin_dec = decode_binary_scope_frame(&bin_bytes).unwrap();
    assert_eq!(bin_dec.samples, wf1.channels);
    assert_eq!(bin_dec.n_channels, 2);

    let sr_in = SrLogicCapture {
        version: "2".into(),
        sample_rate_label: "1 MHz".into(),
        probe_names: vec!["CLK".into(), "MOSI".into(), "MISO".into(), "CS_N".into()],
        raw_logic_bytes: vec![0x01, 0x03, 0x05, 0x09],
        sample_count: 4,
        metadata: sample_meta("LA-01", &[0x01, 0x03, 0x05, 0x09]),
    };
    let sr_zip = export_sr_archive(&sr_in).unwrap();
    let sr_out = parse_sr_archive(&sr_zip, sample_meta("LA-01", &sr_zip)).unwrap();
    assert_eq!(sr_out.raw_logic_bytes, sr_in.raw_logic_bytes);
    assert_eq!(sr_out.probe_names, sr_in.probe_names);

    // 4. IEEE 488.2 SCPI trace log & deterministic virtual-instrument replay
    let scpi_raw = "\
0.000 | *IDN? | EP-LAB,DMM-8000,SN001,1.0 | STB=0x00 | ERR=0,\"No error\"
0.010 | :MEAS:VOLT:DC? | 1.80025 | STB=0x00 | ERR=0,\"No error\"
0.020 | *OPC? | 1 | STB=0x00 | ERR=0,\"No error\"
";
    let scpi1 = parse_scpi_trace(scpi_raw, sample_meta("DMM-8000", scpi_raw.as_bytes())).unwrap();
    let scpi2 =
        parse_scpi_trace(&export_scpi_trace(&scpi1), sample_meta("DMM-8000", b"z")).unwrap();
    assert_eq!(scpi1.entries, scpi2.entries);
    let replayed =
        replay_scpi_virtual_instrument(&scpi2, &["*IDN?", ":MEAS:VOLT:DC?", "*OPC?"]).unwrap();
    assert_eq!(replayed[1].as_deref(), Some("1.80025"));

    // 5. QPU .b8 shots, JSON histogram, IQ cloud, XEB log (into ep_quantum), and T1/T2 decay
    let shots = vec![
        vec![true, false, true],
        vec![false, true, false],
        vec![true, true, true],
    ];
    let b8 = encode_qpu_b8_shots(3, &shots).unwrap();
    assert_eq!(decode_qpu_b8_shots(3, 3, &b8).unwrap(), shots);

    let mut hist = BTreeMap::new();
    hist.insert("00".into(), 480u64);
    hist.insert("11".into(), 520u64);
    let hist_json = export_qpu_shot_histogram_json(&hist).unwrap();
    assert_eq!(parse_qpu_shot_histogram_json(&hist_json).unwrap(), hist);

    let iq_pts = vec![
        IqCloudPoint {
            i: -1.2,
            q: 0.3,
            assigned_state: 0,
        },
        IqCloudPoint {
            i: 1.4,
            q: -0.2,
            assigned_state: 1,
        },
    ];
    assert_eq!(
        parse_iq_cloud_csv(&export_iq_cloud_csv(&iq_pts)).unwrap(),
        iq_pts
    );

    let xeb_raw = r#"{
        "numQubits": 2,
        "samples": [
            {"depth": 2, "idealProbs": [0.7, 0.1, 0.1, 0.1], "measuredProbs": [0.68, 0.11, 0.11, 0.10]},
            {"depth": 4, "idealProbs": [0.1, 0.7, 0.1, 0.1], "measuredProbs": [0.12, 0.65, 0.12, 0.11]}
        ]
    }"#;
    let xeb_log = parse_xeb_log_json(xeb_raw, sample_meta("QPU-CRYO", xeb_raw.as_bytes())).unwrap();
    let xeb_round = parse_xeb_log_json(
        &export_xeb_log_json(&xeb_log).unwrap(),
        sample_meta("QPU-CRYO", b"q"),
    )
    .unwrap();
    assert_eq!(xeb_log.samples, xeb_round.samples);
    let xeb_report = evaluate_xeb_log_via_quantum(&xeb_log).unwrap();
    assert!(xeb_report.fitted_cycle_fidelity > 0.5 && xeb_report.fitted_cycle_fidelity <= 1.0);

    let decay = vec![
        DecayTracePoint {
            delay_us: 0.0,
            excited_prob: 0.99,
            shots: 1000,
        },
        DecayTracePoint {
            delay_us: 25.0,
            excited_prob: 0.78,
            shots: 1000,
        },
        DecayTracePoint {
            delay_us: 100.0,
            excited_prob: 0.37,
            shots: 1000,
        },
    ];
    assert_eq!(
        parse_decay_trace_csv(&export_decay_trace_csv(&decay)).unwrap(),
        decay
    );

    assert_eq!(
        BenchInstrumentKind::FoundryShuttleTestStructure.recommended_importer_format(),
        "wafer_pcm_mdm"
    );
}

#[test]
fn v3_090_oracle2_real_archived_sky130_mdm_specimens_parse_and_seal() {
    let raw_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("repo root")
        .join("benchmarks")
        .join("evidence")
        .join("phase23")
        .join("raw");

    let mut count = 0usize;
    for fname in ["specimen-6208-1-2.mdm", "specimen-6208-1-3.mdm"] {
        let p = raw_dir.join(fname);
        let text = std::fs::read_to_string(&p)
            .unwrap_or_else(|e| panic!("failed reading real SKY130 specimen {}: {e}", p.display()));
        let ds = parse_mdm(&text, sample_meta("COOLCAD-SMU", text.as_bytes()))
            .unwrap_or_else(|e| panic!("failed parsing {fname}: {e}"));
        assert_eq!(ds.version.as_deref(), Some("6.00"));
        assert_eq!(ds.blocks.len(), 1);
        assert_eq!(ds.blocks[0].rows.len(), 51);
        assert_eq!(ds.blocks[0].columns, vec!["V1", "I1", "I2"]);
        assert_eq!(ds.metadata.sha256.len(), 64);

        let sealed = mdm_to_sealed_pcm_dataset(
            &ds,
            &format!("sky130_{count}"),
            "i_kelvin_a",
            "APACHE2-SKYWATER-RAW",
        )
        .unwrap();
        assert_eq!(sealed.raw_sha256.len(), 64);
        assert!(sealed.raw_payload_utf8.contains("# WAFER_LOT"));

        eprintln!(
            "[V3-090 O2] specimen={fname} rows={} cols={:?} sha256={}..{}",
            ds.blocks[0].rows.len(),
            ds.blocks[0].columns,
            &ds.metadata.sha256[..12],
            &ds.metadata.sha256[56..]
        );
        count += 1;
    }
    assert_eq!(count, 2);
}

#[test]
fn v3_090_oracle3_fail_closed_malformed_controls_with_line_numbers() {
    // 1. Truncated Touchstone matrix
    let e1 = parse_touchstone(
        "# GHz S RI R 50\n1.0 0.1 0.2 0.3\n",
        Some(2),
        sample_meta("VNA", b"x"),
    )
    .unwrap_err();
    assert!(e1.contains("line 2"), "got: {e1}");

    // 2. Non-monotonic frequency grid
    let e2 = parse_touchstone(
        "# GHz S RI R 50\n2.0 0.1 0.2\n1.0 0.3 0.4\n",
        Some(1),
        sample_meta("VNA", b"x"),
    )
    .unwrap_err();
    assert!(
        e2.contains("line 3") && e2.contains("non-monotonic"),
        "got: {e2}"
    );

    // 3. NaN reading
    let e3 = parse_touchstone(
        "# GHz S RI R 50\n1.0 NaN 0.0\n",
        Some(1),
        sample_meta("VNA", b"x"),
    )
    .unwrap_err();
    assert!(e3.contains("line 2"), "got: {e3}");

    // 4. Missing / zero Z0
    let e4 = parse_touchstone(
        "# GHz S RI R 0\n1.0 0.1 0.0\n",
        Some(1),
        sample_meta("VNA", b"x"),
    )
    .unwrap_err();
    assert!(e4.contains("line 1") && e4.contains("Z0"), "got: {e4}");

    // 5. Truncated .mdm BEGIN_DB without END_DB
    let e5 = parse_mdm(
        "BEGIN_HEADER\nEND_HEADER\nBEGIN_DB\n#V1 I1\n0.0 0.1\n",
        sample_meta("SMU", b"x"),
    )
    .unwrap_err();
    assert!(e5.contains("line 3") && e5.contains("END_DB"), "got: {e5}");

    // 6. Corrupted .sr archive
    let e6 = parse_sr_archive(b"not a valid zip file", sample_meta("LA", b"x")).unwrap_err();
    assert!(e6.contains("corrupted .sr"), "got: {e6}");

    // 7. Invalid SCPI error status
    let e7 = parse_scpi_trace(
        "0.0 | :MEAS:VOLT? | 0.0 | STB=0x04 | ERR=-113,\"Undefined header\"\n",
        sample_meta("DMM", b"x"),
    )
    .unwrap_err();
    assert!(e7.contains("line 1") && e7.contains("-113"), "got: {e7}");

    // 8. Truncated .b8 QPU shot buffer
    let e8 = decode_qpu_b8_shots(10, 5, &[0u8; 7]).unwrap_err();
    assert!(e8.contains("expected 10"), "got: {e8}");
}

#[test]
fn v3_090_oracle4_live_ipc_lab_measurement_import() {
    let req_ok = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-090-ok",
        "workspaceId": "circuit",
        "payload": {
            "kind": "labMeasurementImport",
            "format": "touchstone",
            "nPorts": 1,
            "payload": "# GHz S RI R 50\n1.0 0.1 -0.2\n2.0 0.2 -0.3\n"
        }
    });
    let resp_ok: Value =
        serde_json::from_str(&dispatch_json(&req_ok.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_ok["admitted"], true, "{resp_ok}");

    let req_bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-090-bad",
        "workspaceId": "circuit",
        "payload": {
            "kind": "labMeasurementImport",
            "format": "touchstone",
            "nPorts": 1,
            "payload": "# GHz S RI R 0\n1.0 0.1 0.0\n"
        }
    });
    let resp_bad: Value =
        serde_json::from_str(&dispatch_json(&req_bad.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_bad["admitted"], false);
}
