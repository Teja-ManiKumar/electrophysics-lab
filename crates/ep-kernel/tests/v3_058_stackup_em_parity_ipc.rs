//! TODO V3-058 — Track 3 `ep-em` 2D Field-Solver Impedance Parity (< 1.5%),
//! Live IPC `pcbStackupAnalyze`, and `ep-kernel-cli --stackup` Oracles.

use ep_em::{extract_transmission_line_2d, CrossSectionKind, TransmissionLineRequest};
use ep_kernel::dispatch_json;
use ep_pcb::{synthesize_diff_pair_width, synthesize_single_ended_width, MultiLayerStackup};

#[test]
fn v3_058_oracle4_impedance_synthesis_vs_ep_em_2d_parity() {
    let h_mm = 0.20;
    let t_mm = 0.0348;
    let er = 3.65;

    // 1. 50-ohm Microstrip synthesis vs Track 3 2D FVM Maxwell solver.
    let ms = synthesize_single_ended_width(false, 50.0, h_mm, t_mm, er).unwrap();
    let em_ms = extract_transmission_line_2d(&TransmissionLineRequest {
        kind: CrossSectionKind::Microstrip,
        trace_width_mm: ms.synthesized_width_mm,
        copper_thickness_mm: t_mm,
        substrate_height_mm: h_mm,
        upper_height_mm: h_mm,
        spacing_mm: 0.2,
        substrate_er: er,
        tan_delta: 0.005,
        length_mm: 20.0,
        freq_ghz: 5.0,
        grid_nx: 110,
        grid_ny: 72,
    })
    .unwrap();
    let ms_err_pct = ((em_ms.z0_ohm - 50.0).abs() / 50.0) * 100.0;

    // 2. 50-ohm Symmetric Stripline synthesis vs Track 3 2D FVM Maxwell solver.
    let sl = synthesize_single_ended_width(true, 50.0, h_mm, t_mm, er).unwrap();
    let em_sl = extract_transmission_line_2d(&TransmissionLineRequest {
        kind: CrossSectionKind::Stripline,
        trace_width_mm: sl.synthesized_width_mm,
        copper_thickness_mm: t_mm,
        substrate_height_mm: h_mm,
        upper_height_mm: h_mm,
        spacing_mm: 0.2,
        substrate_er: er,
        tan_delta: 0.005,
        length_mm: 20.0,
        freq_ghz: 5.0,
        grid_nx: 110,
        grid_ny: 72,
    })
    .unwrap();
    let sl_err_pct = ((em_sl.z0_ohm - 50.0).abs() / 50.0) * 100.0;

    // 3. 100-ohm Differential Microstrip synthesis vs Track 3 2D FVM Maxwell solver.
    let spacing_mm = 0.20;
    let dm = synthesize_diff_pair_width(100.0, spacing_mm, h_mm, t_mm, er).unwrap();
    let em_dm = extract_transmission_line_2d(&TransmissionLineRequest {
        kind: CrossSectionKind::DifferentialMicrostrip,
        trace_width_mm: dm.synthesized_width_mm,
        copper_thickness_mm: t_mm,
        substrate_height_mm: h_mm,
        upper_height_mm: h_mm,
        spacing_mm,
        substrate_er: er,
        tan_delta: 0.005,
        length_mm: 20.0,
        freq_ghz: 5.0,
        grid_nx: 120,
        grid_ny: 72,
    })
    .unwrap();
    let zdiff_em = em_dm.z_diff_ohm.unwrap();
    let dm_err_pct = ((zdiff_em - 100.0).abs() / 100.0) * 100.0;

    println!(
        "V3-058 O4: MS(w={:.4}mm, EM={:.2}ohm, err={:.2}%) SL(w={:.4}mm, EM={:.2}ohm, err={:.2}%) DM(w={:.4}mm, EM={:.2}ohm, err={:.2}%)",
        ms.synthesized_width_mm,
        em_ms.z0_ohm,
        ms_err_pct,
        sl.synthesized_width_mm,
        em_sl.z0_ohm,
        sl_err_pct,
        dm.synthesized_width_mm,
        zdiff_em,
        dm_err_pct
    );

    assert!(
        ms_err_pct < 1.5,
        "microstrip EM parity {ms_err_pct:.2}% >= 1.5% (EM={:.2})",
        em_ms.z0_ohm
    );
    assert!(
        sl_err_pct < 1.5,
        "stripline EM parity {sl_err_pct:.2}% >= 1.5% (EM={:.2})",
        em_sl.z0_ohm
    );
    assert!(
        dm_err_pct < 1.5,
        "diff microstrip EM parity {dm_err_pct:.2}% >= 1.5% (EM={:.2})",
        zdiff_em
    );
}

#[test]
fn v3_058_live_ipc_and_sexpr_roundtrip() {
    let stack8 = MultiLayerStackup::symmetric_preset(8, true).unwrap();
    let sexpr = stack8.to_sexpr();
    let req = serde_json::json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-058-8l",
        "workspaceId": "board",
        "payload": {
            "kind": "pcbStackupAnalyze",
            "stackupSexpr": sexpr,
            "targetZ0Ohm": 50.0,
            "targetZDiffOhm": 100.0,
            "backdrillStubMm": 0.2
        }
    });
    let resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert_eq!(resp["data"]["copperLayers"], 8);
    assert!(
        resp["data"]["roughness10Ghz"]["hurayFactor"]
            .as_f64()
            .unwrap()
            > 1.0
    );
    assert!(
        resp["data"]["singleEnded"]["synthesizedWidthMm"]
            .as_f64()
            .unwrap()
            > 0.05
    );

    // Negative control: invalid layer count refused fail-closed.
    let bad = serde_json::json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3-058-bad",
        "workspaceId": "board",
        "payload": {
            "kind": "pcbStackupAnalyze",
            "copperLayers": 5
        }
    });
    let bad_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
