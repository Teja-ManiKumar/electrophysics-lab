//! Wave 7A (#179) — Live IPC / WASM Dispatch for Component Invention Studio (ODE/DAE/AD/Units)
//! and Progressive Aging & Fault-Propagation Analysis.

use super::{LiveRequest, LiveResponse, ProvenanceBadge};
use ep_circuit::invention_engine::{run_component_invention, ComponentInventionRequest};
use ep_thermal::aging::{simulate_progressive_aging, ProgressiveAgingRequest};

pub fn dispatch_component_invention(
    req: &LiveRequest,
    backend: &str,
    sim_req: &ComponentInventionRequest,
) -> LiveResponse {
    match run_component_invention(sim_req) {
        Ok(report) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "ep-circuit/invention-ode-dae-ad-v7",
            None,
            serde_json::to_value(&report).unwrap_or_default(),
        ),
        Err(reason) => {
            LiveResponse::refused(req, backend, reason, ProvenanceBadge::SimulatedPhysicsModel)
        }
    }
}

pub fn dispatch_progressive_aging(
    req: &LiveRequest,
    backend: &str,
    aging_req: &ProgressiveAgingRequest,
) -> LiveResponse {
    match simulate_progressive_aging(aging_req) {
        Ok(report) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "ep-thermal/jedec-progressive-aging-v7",
            None,
            serde_json::to_value(&report).unwrap_or_default(),
        ),
        Err(reason) => {
            LiveResponse::refused(req, backend, reason, ProvenanceBadge::SimulatedPhysicsModel)
        }
    }
}
