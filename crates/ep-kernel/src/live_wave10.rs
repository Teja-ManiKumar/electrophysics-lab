//! Wave 10A (#182) — Live IPC / WASM Dispatch for Sparse 2D/3D Electromagnetic Field Solver
//! (`emFieldSolve`: quasi-TEM transmission line RLGC/S-params & 3D planar transmon Maxwell capacitance).

use super::{LiveRequest, LiveResponse, ProvenanceBadge};
use ep_em::{
    extract_transmission_line_2d, extract_transmon_3d_capacitance, TransmissionLineRequest,
    Transmon3DEmRequest,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmFieldSolveRequest {
    /// "tline_2d" | "transmon_3d"
    pub mode: String,
    #[serde(default)]
    pub tline: Option<TransmissionLineRequest>,
    #[serde(default)]
    pub transmon: Option<Transmon3DEmRequest>,
}

pub fn dispatch_em_field_solve(
    req: &LiveRequest,
    backend: &str,
    em_req: &EmFieldSolveRequest,
) -> LiveResponse {
    match em_req.mode.as_str() {
        "tline_2d" => match &em_req.tline {
            Some(t_req) => match extract_transmission_line_2d(t_req) {
                Ok(report) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-em/fvm-laplace-2d-tline-v10",
                    None,
                    serde_json::to_value(&report).unwrap_or_default(),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            },
            None => LiveResponse::refused(
                req,
                backend,
                "emFieldSolve mode 'tline_2d' requires 'tline' payload".into(),
                ProvenanceBadge::SimulatedPhysicsModel,
            ),
        },
        "transmon_3d" => match &em_req.transmon {
            Some(tm_req) => match extract_transmon_3d_capacitance(tm_req) {
                Ok(report) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-em/fvm-laplace-3d-transmon-v10",
                    None,
                    serde_json::to_value(&report).unwrap_or_default(),
                ),
                Err(reason) => LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            },
            None => LiveResponse::refused(
                req,
                backend,
                "emFieldSolve mode 'transmon_3d' requires 'transmon' payload".into(),
                ProvenanceBadge::SimulatedPhysicsModel,
            ),
        },
        other => LiveResponse::refused(
            req,
            backend,
            format!(
                "unsupported emFieldSolve mode '{other}' (expected 'tline_2d' or 'transmon_3d')"
            ),
            ProvenanceBadge::SimulatedPhysicsModel,
        ),
    }
}
