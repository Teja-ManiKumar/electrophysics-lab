//! TODO V3-048 — Full 6/6 Hierarchical ALU Signoff Closure (Track 5 DRC/LVS/PDN +
//! Track 4 `parse_spef` + `ep-circuit` PEX SPICE Transient Critical-Path Switching + Live IPC).

use ep_kernel::{dispatch_json, run_six_alu_full_signoff, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};

#[test]
fn v3_048_oracle2_six_alu_full_signoff_with_spef_and_pex_transient() {
    let report = run_six_alu_full_signoff().expect("run 6-ALU signoff closure");
    assert_eq!(report.total_alus, 6);
    for item in &report.alus {
        println!(
            "V3-048 Full {}: pass={} drc={} lvs={} ss={:.1}ps tt={:.1}ps ff={:.1}ps ir={:.4}V spef_ok={} spef_nets={} pex_r2r={} pex_tpd={:.1}ps v=[{:.3},{:.3}]V",
            item.id,
            item.signoff_pass,
            item.drc_errors,
            item.lvs_clean,
            item.sta_ss_wns_ps,
            item.sta_tt_wns_ps,
            item.sta_ff_wns_ps,
            item.pdn_max_drop_v,
            item.spef_parsed_ok,
            item.spef_nets_parsed,
            item.pex_rail_to_rail_ok,
            item.pex_prop_delay_ps,
            item.pex_v_low_v,
            item.pex_v_high_v,
        );
    }
    assert_eq!(report.closed_alus, 6);
    assert!(report.all_six_closed);
    for item in &report.alus {
        assert!(item.signoff_pass, "{} signoff failed", item.id);
        assert_eq!(item.drc_errors, 0);
        assert!(item.lvs_clean);
        assert!(item.spef_parsed_ok);
        assert!(
            item.pex_rail_to_rail_ok,
            "{} PEX failed rail-to-rail",
            item.id
        );
        assert!(item.pex_prop_delay_ps > 0.0);
    }
}

#[test]
fn v3_048_oracle3_live_ipc_hierarchical_alu_signoff_and_fail_closed() {
    for bits in [8usize, 16, 32] {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("v3-048-alu{bits}"),
            "workspaceId": "silicon",
            "payload": {
                "kind": "hierarchicalAluSignoff",
                "bitWidth": bits,
                "arch": "prefix"
            }
        });
        let resp: Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "resp={resp}");
        assert_eq!(resp["data"]["signoffPass"], true);
        assert_eq!(resp["data"]["drcErrors"], 0);
        assert_eq!(resp["data"]["lvsClean"], true);
        assert_eq!(resp["data"]["lefRoundtripOk"], true);
        assert_eq!(resp["data"]["defRoundtripOk"], true);
        assert_eq!(resp["data"]["gdsRoundtripOk"], true);
    }

    // Invalid bitWidth fails closed.
    let bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-048-bad",
        "workspaceId": "silicon",
        "payload": {
            "kind": "hierarchicalAluSignoff",
            "bitWidth": 12,
            "arch": "ripple"
        }
    });
    let bad_resp: Value =
        serde_json::from_str(&dispatch_json(&bad.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
