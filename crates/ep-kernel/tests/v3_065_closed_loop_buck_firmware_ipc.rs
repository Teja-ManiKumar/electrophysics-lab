//! TODO V3-065 Oracles 3 & 4 — Real Compiled ATmega328P PID Synchronous Buck Regulation
//! under 2x Load Step + Short-Circuit OCP/OTP INT0 Protection ISR + Live IPC.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_065_oracle3_and_4_compiled_mcu_buck_load_step_short_isr_and_ipc() {
    // 1. Nominal regulation + 2x load step (3.30 V +- 2% -> [3.234 V, 3.366 V]).
    let nom_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_065_nom",
        "workspaceId": "power",
        "payload": {
            "kind": "closedLoopPowerCosim",
            "config": {
                "vInV": 12.0,
                "vTargetV": 3.30,
                "rLoadInitialOhm": 3.30,
                "preStepCycles": 300,
                "postStepCycles": 300,
                "injectShort": false
            }
        }
    });
    let resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&nom_req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    let d = &resp["data"];
    let v_pre = d["vOutPreStepV"].as_f64().unwrap();
    let v_post = d["vOutPostStepV"].as_f64().unwrap();
    let e_err = d["energyBalanceRelErr"].as_f64().unwrap();
    println!(
        "V3-065 O3 nominal: V_pre={v_pre:.4}V (d={:.4}) V_post={v_post:.4}V (d={:.4}) E_err={e_err:.3e} T_j={:.2}C cyc={}",
        d["dutyPreStep"].as_f64().unwrap(),
        d["dutyPostStep"].as_f64().unwrap(),
        d["finalJunctionTempC"].as_f64().unwrap(),
        d["mcuCyclesExecuted"].as_u64().unwrap()
    );
    assert!(
        (3.234..=3.366).contains(&v_pre),
        "pre-step V_out={v_pre:.4} V outside 3.30 V +- 2%"
    );
    assert!(
        (3.234..=3.366).contains(&v_post),
        "post-2x-load-step V_out={v_post:.4} V outside 3.30 V +- 2%"
    );
    assert!(e_err < 0.01, "energy balance err {e_err:.3e} >= 1%");
    assert_eq!(d["faultTripped"], false);

    // 2. Short-circuit fault -> exact < 1 ps OCP trip -> real AVR INT0 ISR forces duty=0!
    let fault_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_065_short",
        "workspaceId": "power",
        "payload": {
            "kind": "closedLoopPowerCosim",
            "config": {
                "vInV": 12.0,
                "vTargetV": 3.30,
                "rLoadInitialOhm": 3.30,
                "preStepCycles": 180,
                "postStepCycles": 180,
                "injectShort": true
            }
        }
    });
    let f_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&fault_req.to_string(), "native-rust")).unwrap();
    assert_eq!(f_resp["admitted"], true, "f_resp={f_resp}");
    let fd = &f_resp["data"];
    println!(
        "V3-065 O3 short: fault={} kind={} t_fault={:.6}ms latched={} duty_final={:.4} I_max={:.2}A",
        fd["faultTripped"],
        fd["faultKind"],
        fd["faultTimeS"].as_f64().unwrap_or(0.0) * 1e3,
        fd["mcuFaultLatched"],
        fd["dutyFinal"].as_f64().unwrap(),
        fd["maxInductorCurrentA"].as_f64().unwrap()
    );
    assert_eq!(fd["faultTripped"], true);
    assert_eq!(fd["mcuFaultLatched"], true);
    assert_eq!(fd["dutyFinal"].as_f64().unwrap(), 0.0);

    // 3. Fail-closed non-physical input over Live IPC.
    let bad_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_065_bad",
        "workspaceId": "power",
        "payload": {
            "kind": "closedLoopPowerCosim",
            "config": {
                "vInV": 3.0,
                "vTargetV": 5.0
            }
        }
    });
    let b_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_req.to_string(), "native-rust")).unwrap();
    assert_eq!(b_resp["admitted"], false);
}
