//! TODO 8.1.1 — Versioned headless JSON batch runner (`ep-kernel/batch/1`).
//!
//! Enables automated propose -> verify -> score design loops across all 5 hardware labs
//! (`silicon`, `logic`, `soc`, `board`, `quantum`) with zero external runtime coupling:
//! - Executes each candidate through the canonical fail-closed `live::dispatch_json` surface.
//! - Optionally runs a coupled `yieldReport` stress sweep to attach `PhysicsBuildSuccessReport`
//!   and extract structured counterexamples / failing PVT corners.
//! - Seals every candidate and batch summary with deterministic SHA-256 digests.

use crate::job_stream::{CancelToken, JobStatus};
use crate::live::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt::Write as _;

pub const BATCH_PROTOCOL_VERSION: &str = "ep-kernel/batch/1";
pub const MAX_BATCH_CANDIDATES: usize = 128;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchCandidate {
    pub candidate_id: String,
    pub lab: String,
    /// Full `ep-kernel/live/1` request OR a bare `LivePayload` object containing `"kind"`.
    pub request: Value,
    /// Optional `yieldReport` payload (or full `LiveRequest`) to compute `PhysicsBuildSuccessReport`
    /// and extract ranked counterexamples / failing corners.
    #[serde(default)]
    pub yield_check: Option<Value>,
    /// Optional minimum calibrated `buildSuccessPct` threshold (0..=100) for `passed == true`.
    #[serde(default)]
    pub min_build_success_pct: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchRequest {
    pub version: String,
    pub batch_id: String,
    #[serde(default)]
    pub stop_on_failure: bool,
    pub candidates: Vec<BatchCandidate>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Counterexample {
    pub source: String,
    pub domain: String,
    pub severity: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub component_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worst_corner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failing_trials: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_margin_shortfall: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub citation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateResult {
    pub candidate_id: String,
    pub lab: String,
    pub admitted: bool,
    pub passed: bool,
    pub primary_response: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub yield_response: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub physics_build_success: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build_success_pct: Option<f64>,
    pub counterexamples: Vec<Counterexample>,
    pub response_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchResponse {
    pub version: String,
    pub batch_id: String,
    pub backend: String,
    pub admitted: bool,
    pub reason: Option<String>,
    pub total_candidates: usize,
    pub evaluated_candidates: usize,
    pub passed_candidates: usize,
    pub failed_candidates: usize,
    pub best_candidate_id: Option<String>,
    pub results: Vec<CandidateResult>,
    pub batch_sha256: String,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn normalize_for_hash(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut next = serde_json::Map::with_capacity(map.len());
            for (k, val) in map {
                if k == "frameId" && val.is_number() {
                    next.insert(k.clone(), Value::from(0u64));
                } else {
                    next.insert(k.clone(), normalize_for_hash(val));
                }
            }
            Value::Object(next)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(normalize_for_hash).collect()),
        _ => v.clone(),
    }
}

fn canonical_sha256(value: &Value) -> String {
    let normalized = normalize_for_hash(value);
    let bytes = serde_json::to_vec(&normalized).unwrap_or_default();
    sha256_hex(&bytes)
}

fn refused_batch(batch_id: String, backend: &str, reason: String) -> BatchResponse {
    let mut resp = BatchResponse {
        version: BATCH_PROTOCOL_VERSION.into(),
        batch_id,
        backend: backend.into(),
        admitted: false,
        reason: Some(reason),
        total_candidates: 0,
        evaluated_candidates: 0,
        passed_candidates: 0,
        failed_candidates: 0,
        best_candidate_id: None,
        results: Vec::new(),
        batch_sha256: String::new(),
    };
    let seal_payload = serde_json::to_value(&resp).unwrap_or(Value::Null);
    resp.batch_sha256 = canonical_sha256(&seal_payload);
    resp
}

fn prepare_live_request(raw: &Value, request_id: &str, lab: &str) -> Result<String, String> {
    let Some(obj) = raw.as_object() else {
        return Err("request must be a JSON object".into());
    };
    if obj.contains_key("payload") || obj.contains_key("version") {
        // Full LiveRequest envelope: preserve caller version so mismatches fail closed.
        let mut cloned = obj.clone();
        cloned
            .entry("requestId".to_string())
            .or_insert_with(|| Value::String(request_id.to_string()));
        cloned
            .entry("workspaceId".to_string())
            .or_insert_with(|| Value::String(lab.to_string()));
        return serde_json::to_string(&Value::Object(cloned))
            .map_err(|e| format!("failed to serialize request: {e}"));
    }
    if obj.contains_key("kind") {
        let wrapped = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": request_id,
            "workspaceId": lab,
            "payload": raw,
        });
        return serde_json::to_string(&wrapped)
            .map_err(|e| format!("failed to serialize payload request: {e}"));
    }
    Err("request object must contain either 'payload' (LiveRequest) or 'kind' (LivePayload)".into())
}

fn dispatch_value(raw: &Value, request_id: &str, lab: &str, backend: &str) -> Value {
    match prepare_live_request(raw, request_id, lab) {
        Ok(req_str) => {
            let out = dispatch_json(&req_str, backend);
            serde_json::from_str(&out).unwrap_or_else(|e| {
                json!({
                    "version": KERNEL_PROTOCOL_VERSION,
                    "requestId": request_id,
                    "workspaceId": lab,
                    "backend": backend,
                    "admitted": false,
                    "reason": format!("kernel returned invalid JSON: {e}"),
                    "data": null,
                })
            })
        }
        Err(msg) => json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": request_id,
            "workspaceId": lab,
            "backend": backend,
            "admitted": false,
            "reason": msg,
            "data": null,
        }),
    }
}

fn extract_counterexamples(
    lab: &str,
    primary: &Value,
    yield_resp: Option<&Value>,
    min_build_success_pct: Option<f64>,
) -> (Vec<Counterexample>, Option<f64>, Option<Value>, bool) {
    let mut counterexamples = Vec::new();
    let primary_admitted = primary
        .get("admitted")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    if !primary_admitted {
        let msg = primary
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("primary physics evaluation refused")
            .to_string();
        counterexamples.push(Counterexample {
            source: "primary_physics".into(),
            domain: lab.into(),
            severity: "refused".into(),
            message: msg,
            component_id: None,
            node_id: None,
            worst_corner: None,
            failing_trials: None,
            max_margin_shortfall: None,
            unit: None,
            citation: None,
        });
    }

    if let Some(soa_arr) = primary
        .get("data")
        .and_then(|d| d.get("soaViolations"))
        .and_then(Value::as_array)
    {
        for item in soa_arr {
            let code = item
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("SOA_VIOLATION");
            let detail = item
                .get("detail")
                .or_else(|| item.get("message"))
                .and_then(Value::as_str)
                .unwrap_or(code);
            counterexamples.push(Counterexample {
                source: "soa_violation".into(),
                domain: lab.into(),
                severity: "critical".into(),
                message: format!("{code}: {detail}"),
                component_id: item
                    .get("component")
                    .or_else(|| item.get("componentId"))
                    .and_then(Value::as_str)
                    .map(String::from),
                node_id: item
                    .get("node")
                    .or_else(|| item.get("nodeId"))
                    .and_then(Value::as_str)
                    .map(String::from),
                worst_corner: None,
                failing_trials: None,
                max_margin_shortfall: None,
                unit: None,
                citation: None,
            });
        }
    }

    let mut build_success_pct: Option<f64> = None;
    let mut physics_build_success: Option<Value> = None;
    let mut yield_ok = true;

    if let Some(yr) = yield_resp {
        let yr_admitted = yr.get("admitted").and_then(Value::as_bool).unwrap_or(false);
        if !yr_admitted {
            yield_ok = false;
            let msg = yr
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("yieldReport refused by kernel admission")
                .to_string();
            counterexamples.push(Counterexample {
                source: "yield_report".into(),
                domain: lab.into(),
                severity: "refused".into(),
                message: msg,
                component_id: None,
                node_id: None,
                worst_corner: None,
                failing_trials: None,
                max_margin_shortfall: None,
                unit: None,
                citation: None,
            });
        } else if let Some(data) = yr.get("data") {
            if let Some(pbs) = data.get("physicsBuildSuccess") {
                if !pbs.is_null() {
                    physics_build_success = Some(pbs.clone());
                }
            }
            if let Some(sim) = data.get("conditionalSimulatedYield") {
                let status = sim
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("UNKNOWN");
                let pct = sim.get("buildSuccessPct").and_then(Value::as_f64);
                if status != "CALIBRATED" || pct.is_none() {
                    yield_ok = false;
                    let reason = sim
                        .get("unknownReason")
                        .and_then(Value::as_str)
                        .unwrap_or("uncalibrated component(s) yield UNKNOWN")
                        .to_string();
                    counterexamples.push(Counterexample {
                        source: "yield_uncalibrated".into(),
                        domain: lab.into(),
                        severity: "unknown".into(),
                        message: reason,
                        component_id: None,
                        node_id: None,
                        worst_corner: None,
                        failing_trials: None,
                        max_margin_shortfall: None,
                        unit: None,
                        citation: None,
                    });
                } else if let Some(p) = pct {
                    build_success_pct = Some(p);
                    if let Some(min_req) = min_build_success_pct {
                        if p < min_req {
                            yield_ok = false;
                            counterexamples.push(Counterexample {
                                source: "yield_threshold".into(),
                                domain: lab.into(),
                                severity: "critical".into(),
                                message: format!(
                                    "buildSuccessPct {p:.2}% is below required threshold {min_req:.2}%"
                                ),
                                component_id: None,
                                node_id: None,
                                worst_corner: None,
                                failing_trials: None,
                                max_margin_shortfall: Some(min_req - p),
                                unit: Some("%".into()),
                                citation: None,
                            });
                        }
                    }
                }
            }
            if let Some(ranked) = data.get("rankedFailures").and_then(Value::as_array) {
                for f in ranked {
                    let failing = f.get("failingTrials").and_then(Value::as_u64).unwrap_or(0);
                    if failing == 0 {
                        continue;
                    }
                    let severity = if failing >= 50 {
                        "critical"
                    } else if failing >= 10 {
                        "high"
                    } else {
                        "warning"
                    };
                    counterexamples.push(Counterexample {
                        source: "yield_ranked_failure".into(),
                        domain: f
                            .get("domain")
                            .and_then(Value::as_str)
                            .unwrap_or(lab)
                            .to_string(),
                        severity: severity.into(),
                        message: f
                            .get("label")
                            .and_then(Value::as_str)
                            .unwrap_or("stress corner failure")
                            .to_string(),
                        component_id: f
                            .get("componentId")
                            .and_then(Value::as_str)
                            .map(String::from),
                        node_id: f.get("nodeId").and_then(Value::as_str).map(String::from),
                        worst_corner: f
                            .get("worstCorner")
                            .and_then(Value::as_str)
                            .map(String::from),
                        failing_trials: Some(failing),
                        max_margin_shortfall: f.get("maxMarginShortfall").and_then(Value::as_f64),
                        unit: f.get("unit").and_then(Value::as_str).map(String::from),
                        citation: f.get("citation").and_then(Value::as_str).map(String::from),
                    });
                }
            }
        }
    }

    let has_hard_blocker = counterexamples
        .iter()
        .any(|c| matches!(c.severity.as_str(), "refused" | "unknown"))
        || counterexamples
            .iter()
            .any(|c| c.source == "soa_violation" || c.source == "yield_threshold");

    let passed = primary_admitted && yield_ok && !has_hard_blocker;
    (
        counterexamples,
        build_success_pct,
        physics_build_success,
        passed,
    )
}

/// Execute a typed `BatchRequest` deterministically and fail-closed.
pub fn run_batch(req: &BatchRequest, backend: &str) -> BatchResponse {
    if req.version != BATCH_PROTOCOL_VERSION {
        return refused_batch(
            req.batch_id.clone(),
            backend,
            format!(
                "unsupported batch protocol version '{}' (expected '{BATCH_PROTOCOL_VERSION}')",
                req.version
            ),
        );
    }
    if req.batch_id.trim().is_empty() {
        return refused_batch(
            String::new(),
            backend,
            "batchId must be a non-empty string".into(),
        );
    }
    if req.candidates.is_empty() {
        return refused_batch(
            req.batch_id.clone(),
            backend,
            "batch must contain at least one candidate".into(),
        );
    }
    if req.candidates.len() > MAX_BATCH_CANDIDATES {
        return refused_batch(
            req.batch_id.clone(),
            backend,
            format!(
                "candidate count {} exceeds hard batch budget ({MAX_BATCH_CANDIDATES})",
                req.candidates.len()
            ),
        );
    }

    let mut seen_ids = BTreeSet::new();
    for cand in &req.candidates {
        if cand.candidate_id.trim().is_empty() {
            return refused_batch(
                req.batch_id.clone(),
                backend,
                "every candidate must have a non-empty candidateId".into(),
            );
        }
        if !seen_ids.insert(cand.candidate_id.clone()) {
            return refused_batch(
                req.batch_id.clone(),
                backend,
                format!("duplicate candidateId '{}'", cand.candidate_id),
            );
        }
        if let Some(min_pct) = cand.min_build_success_pct {
            if !min_pct.is_finite() || !(0.0..=100.0).contains(&min_pct) {
                return refused_batch(
                    req.batch_id.clone(),
                    backend,
                    format!(
                        "candidate '{}' has invalid minBuildSuccessPct ({min_pct})",
                        cand.candidate_id
                    ),
                );
            }
        }
    }

    let mut results = Vec::with_capacity(req.candidates.len());
    let mut passed_count = 0usize;
    let mut failed_count = 0usize;

    for cand in &req.candidates {
        let primary = dispatch_value(&cand.request, &cand.candidate_id, &cand.lab, backend);
        let primary_admitted = primary
            .get("admitted")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let yield_resp = cand.yield_check.as_ref().map(|yc| {
            let yid = format!("{}-yield", cand.candidate_id);
            dispatch_value(yc, &yid, &cand.lab, backend)
        });

        let (counterexamples, build_success_pct, physics_build_success, passed) =
            extract_counterexamples(
                &cand.lab,
                &primary,
                yield_resp.as_ref(),
                cand.min_build_success_pct,
            );

        let candidate_admitted = primary_admitted
            && yield_resp
                .as_ref()
                .map(|y| y.get("admitted").and_then(Value::as_bool).unwrap_or(false))
                .unwrap_or(true);

        if passed {
            passed_count += 1;
        } else {
            failed_count += 1;
        }

        let seal_input = json!({
            "candidateId": cand.candidate_id,
            "lab": cand.lab,
            "admitted": candidate_admitted,
            "passed": passed,
            "primaryResponse": primary,
            "yieldResponse": yield_resp,
            "counterexamples": counterexamples,
        });
        let response_sha256 = canonical_sha256(&seal_input);

        results.push(CandidateResult {
            candidate_id: cand.candidate_id.clone(),
            lab: cand.lab.clone(),
            admitted: candidate_admitted,
            passed,
            primary_response: primary,
            yield_response: yield_resp,
            physics_build_success,
            build_success_pct,
            counterexamples,
            response_sha256,
        });

        if req.stop_on_failure && !passed {
            break;
        }
    }

    let best_candidate_id = results
        .iter()
        .filter(|r| r.admitted)
        .max_by(|a, b| {
            a.passed
                .cmp(&b.passed)
                .then_with(|| {
                    let ay = a.build_success_pct.unwrap_or(-1.0);
                    let by = b.build_success_pct.unwrap_or(-1.0);
                    ay.total_cmp(&by)
                })
                .then_with(|| b.counterexamples.len().cmp(&a.counterexamples.len()))
                .then_with(|| b.candidate_id.cmp(&a.candidate_id))
        })
        .map(|r| r.candidate_id.clone());

    let mut resp = BatchResponse {
        version: BATCH_PROTOCOL_VERSION.into(),
        batch_id: req.batch_id.clone(),
        backend: backend.into(),
        admitted: true,
        reason: None,
        total_candidates: req.candidates.len(),
        evaluated_candidates: results.len(),
        passed_candidates: passed_count,
        failed_candidates: failed_count,
        best_candidate_id,
        results,
        batch_sha256: String::new(),
    };
    let seal_payload = serde_json::to_value(&resp).unwrap_or(Value::Null);
    resp.batch_sha256 = canonical_sha256(&seal_payload);
    resp
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchProgressEvent {
    pub batch_id: String,
    pub candidate_id: String,
    pub completed: usize,
    pub total: usize,
    pub progress_0_1: f32,
    pub status: JobStatus,
}

/// Execute a batch request with cooperative cancellation and progressive completion callbacks.
/// When canceled mid-batch, returns a valid sealed `BatchResponse` containing all completed
/// candidates and an explicit `reason` indicating `"status: canceled"`.
pub fn run_batch_cancelable<F>(
    req: &BatchRequest,
    backend: &str,
    cancel: &CancelToken,
    mut on_progress: F,
) -> (BatchResponse, JobStatus)
where
    F: FnMut(BatchProgressEvent),
{
    if req.version != BATCH_PROTOCOL_VERSION
        || req.batch_id.trim().is_empty()
        || req.candidates.is_empty()
        || req.candidates.len() > MAX_BATCH_CANDIDATES
    {
        return (run_batch(req, backend), JobStatus::Failed);
    }

    let mut results = Vec::with_capacity(req.candidates.len());
    let mut passed_count = 0usize;
    let mut failed_count = 0usize;
    let mut was_canceled = false;
    let total = req.candidates.len();

    for cand in &req.candidates {
        if cancel.is_canceled() {
            was_canceled = true;
            on_progress(BatchProgressEvent {
                batch_id: req.batch_id.clone(),
                candidate_id: cand.candidate_id.clone(),
                completed: results.len(),
                total,
                progress_0_1: (results.len() as f32) / (total as f32),
                status: JobStatus::Canceled,
            });
            break;
        }
        let single_req = BatchRequest {
            version: req.version.clone(),
            batch_id: req.batch_id.clone(),
            stop_on_failure: false,
            candidates: vec![cand.clone()],
        };
        let sub = run_batch(&single_req, backend);
        if !sub.admitted {
            return (sub, JobStatus::Failed);
        }
        if let Some(cr) = sub.results.into_iter().next() {
            if cr.passed {
                passed_count += 1;
            } else {
                failed_count += 1;
            }
            let stop_now = req.stop_on_failure && !cr.passed;
            let cid = cr.candidate_id.clone();
            results.push(cr);
            on_progress(BatchProgressEvent {
                batch_id: req.batch_id.clone(),
                candidate_id: cid,
                completed: results.len(),
                total,
                progress_0_1: (results.len() as f32) / (total as f32),
                status: if results.len() == total {
                    JobStatus::Completed
                } else {
                    JobStatus::Running
                },
            });
            if stop_now {
                break;
            }
        }
    }

    let best_candidate_id = results
        .iter()
        .filter(|r| r.admitted)
        .max_by(|a, b| {
            a.passed
                .cmp(&b.passed)
                .then_with(|| {
                    let ay = a.build_success_pct.unwrap_or(-1.0);
                    let by = b.build_success_pct.unwrap_or(-1.0);
                    ay.total_cmp(&by)
                })
                .then_with(|| b.counterexamples.len().cmp(&a.counterexamples.len()))
                .then_with(|| b.candidate_id.cmp(&a.candidate_id))
        })
        .map(|r| r.candidate_id.clone());

    let status = if was_canceled {
        JobStatus::Canceled
    } else {
        JobStatus::Completed
    };
    let mut resp = BatchResponse {
        version: BATCH_PROTOCOL_VERSION.into(),
        batch_id: req.batch_id.clone(),
        backend: backend.into(),
        admitted: !was_canceled,
        reason: if was_canceled {
            Some(format!(
                "status: canceled after {}/{} candidates",
                results.len(),
                total
            ))
        } else {
            None
        },
        total_candidates: total,
        evaluated_candidates: results.len(),
        passed_candidates: passed_count,
        failed_candidates: failed_count,
        best_candidate_id,
        results,
        batch_sha256: String::new(),
    };
    let seal_payload = serde_json::to_value(&resp).unwrap_or(Value::Null);
    resp.batch_sha256 = canonical_sha256(&seal_payload);
    (resp, status)
}

/// Dispatch a JSON document that may be either an `ep-kernel/batch/1` batch request
/// or a single `ep-kernel/live/1` request using default `BrowserInteractive` profile.
pub fn run_json_document(input_json: &str, backend: &str) -> (String, bool) {
    run_json_document_with_profile(
        input_json,
        backend,
        ep_core::admission::ExecutionProfile::BrowserInteractive,
    )
}

/// Dispatch a JSON document with an explicit default `ExecutionProfile` (used by `ep-kernel-cli --profile`).
/// If a `LiveRequest` JSON already specifies `executionProfile`, the request's explicit profile wins.
pub fn run_json_document_with_profile(
    input_json: &str,
    backend: &str,
    default_profile: ep_core::admission::ExecutionProfile,
) -> (String, bool) {
    let trimmed = input_json.trim();
    if trimmed.is_empty() {
        let resp = refused_batch(String::new(), backend, "empty JSON input".into());
        return (serde_json::to_string(&resp).unwrap_or_default(), false);
    }

    let parsed: Result<Value, _> = serde_json::from_str(trimmed);
    let Ok(mut val) = parsed else {
        let err = parsed.unwrap_err();
        let resp = refused_batch(
            String::new(),
            backend,
            format!("malformed JSON document: {err}"),
        );
        return (serde_json::to_string(&resp).unwrap_or_default(), false);
    };

    let version = val.get("version").and_then(Value::as_str).unwrap_or("");
    if version == KERNEL_PROTOCOL_VERSION && val.get("candidates").is_none() {
        if let Some(obj) = val.as_object_mut() {
            if !obj.contains_key("executionProfile") {
                obj.insert(
                    "executionProfile".into(),
                    Value::String(default_profile.as_str().into()),
                );
            }
        }
        let dispatched_src = serde_json::to_string(&val).unwrap_or_else(|_| trimmed.to_string());
        let out = dispatch_json(&dispatched_src, backend);
        let ok = serde_json::from_str::<Value>(&out)
            .ok()
            .and_then(|v| v.get("admitted").and_then(Value::as_bool))
            .unwrap_or(false);
        return (out, ok);
    }

    match serde_json::from_value::<BatchRequest>(val) {
        Ok(batch_req) => {
            let resp = run_batch(&batch_req, backend);
            let ok = resp.admitted && resp.failed_candidates == 0;
            let out = serde_json::to_string(&resp).unwrap_or_else(|e| {
                format!(r#"{{"admitted":false,"reason":"batch serialize error: {e}"}}"#)
            });
            (out, ok)
        }
        Err(e) => {
            let resp = refused_batch(
                String::new(),
                backend,
                format!("malformed batch request JSON: {e}"),
            );
            (serde_json::to_string(&resp).unwrap_or_default(), false)
        }
    }
}

// ---------------------------------------------------------------------------
// TODO V3-088 — Cached Reproducible Parameter Sweep (via `flow_engine`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedSweepPoint {
    pub point_id: String,
    pub clock_period_ns: f64,
    pub wns_ps: f64,
    pub area_um2: f64,
    pub cache_hits: usize,
    pub executed_steps: usize,
    pub timing_met: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedSweepReport {
    pub points: Vec<CachedSweepPoint>,
    pub total_cache_hits: usize,
    pub total_executed_steps: usize,
    pub best_passing_period_ns: Option<f64>,
    pub sweep_sha256: String,
}

/// Sweep `clock_period_ns` values over the real 6-step Silicon RTL-to-GDS+PEX+STA flow,
/// reusing the content-addressed artifact cache so upstream steps 1–5 execute only once.
pub fn run_cached_silicon_sweep(
    verilog_source: &str,
    clock_periods_ns: &[f64],
    cache: &mut crate::flow_engine::ContentAddressedCache,
) -> Result<CachedSweepReport, String> {
    if clock_periods_ns.is_empty() {
        return Err("cached silicon sweep requires at least one clock_period_ns".into());
    }
    let mut points = Vec::with_capacity(clock_periods_ns.len());
    let mut total_cache_hits = 0usize;
    let mut total_executed_steps = 0usize;
    let mut best_passing_period_ns: Option<f64> = None;

    for (idx, &period_ns) in clock_periods_ns.iter().enumerate() {
        let rep =
            crate::flow_engine::run_silicon_rtl_to_gds_flow(verilog_source, period_ns, cache)?;
        let wns_ps = rep.final_metrics.get("wns_ps").copied().unwrap_or(f64::NAN);
        let area_um2 = rep.final_metrics.get("area_um2").copied().unwrap_or(0.0);
        let timing_met = rep.final_metrics.get("timing_met").copied().unwrap_or(0.0) >= 0.5;
        if timing_met {
            best_passing_period_ns = Some(
                best_passing_period_ns
                    .map(|cur| cur.min(period_ns))
                    .unwrap_or(period_ns),
            );
        }
        total_cache_hits += rep.cache_hits;
        total_executed_steps += rep.executed_count;
        points.push(CachedSweepPoint {
            point_id: format!("pt_{idx}_{period_ns:.3}ns"),
            clock_period_ns: period_ns,
            wns_ps,
            area_um2,
            cache_hits: rep.cache_hits,
            executed_steps: rep.executed_count,
            timing_met,
        });
    }

    let seal = serde_json::to_vec(&points).unwrap_or_default();
    let sweep_sha256 = sha256_hex(&seal);
    Ok(CachedSweepReport {
        points,
        total_cache_hits,
        total_executed_steps,
        best_passing_period_ns,
        sweep_sha256,
    })
}
