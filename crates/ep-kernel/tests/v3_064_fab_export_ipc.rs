//! TODO V3-064 Live IPC — `pcbFabPackageExport` clean, fail-closed DRC block, and UNVERIFIED_DRAFT.

use ep_kernel::dispatch_json;
use serde_json::json;

#[test]
fn v3_064_live_ipc_fab_export_clean_blocked_and_draft() {
    // 1. Clean 8-layer production export.
    let clean_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_064_clean",
        "workspaceId": "pcb",
        "payload": {
            "kind": "pcbFabPackageExport",
            "layerCount": 8,
            "injectShort": false,
            "allowUnverifiedDraft": false,
            "stepAp242": true
        }
    });
    let clean_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&clean_req.to_string(), "native-rust")).unwrap();
    assert_eq!(clean_resp["admitted"], true, "clean_resp={clean_resp}");
    assert_eq!(clean_resp["data"]["draftStatus"], "DRC_CLEAN_VERIFIED");
    assert_eq!(clean_resp["data"]["zipCrcOk"], true);
    assert_eq!(clean_resp["data"]["layerCount"], 8);

    // 2. Copper short with allowUnverifiedDraft=false -> refused fail-closed.
    let blocked_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_064_blocked",
        "workspaceId": "pcb",
        "payload": {
            "kind": "pcbFabPackageExport",
            "layerCount": 4,
            "injectShort": true,
            "allowUnverifiedDraft": false
        }
    });
    let blocked_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&blocked_req.to_string(), "native-rust")).unwrap();
    assert_eq!(
        blocked_resp["admitted"], false,
        "blocked_resp={blocked_resp}"
    );

    // 3. Copper short with allowUnverifiedDraft=true -> succeeds with UNVERIFIED_DRAFT stamp.
    let draft_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_064_draft",
        "workspaceId": "pcb",
        "payload": {
            "kind": "pcbFabPackageExport",
            "layerCount": 4,
            "injectShort": true,
            "allowUnverifiedDraft": true
        }
    });
    let draft_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&draft_req.to_string(), "native-rust")).unwrap();
    assert_eq!(draft_resp["admitted"], true, "draft_resp={draft_resp}");
    assert_eq!(draft_resp["data"]["draftStatus"], "UNVERIFIED_DRAFT");
    assert!(draft_resp["data"]["manifestSha256"]
        .as_str()
        .unwrap_or("")
        .contains("STATUS: UNVERIFIED_DRAFT"));
}
