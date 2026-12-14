//! Wave 8A (#180) — Live IPC / WASM Dispatch for Custom ISA/Datapath/Floorplan (`customArchSim`),
//! Freeform Transistor-to-Layout SKY130A Compiler (`freeformLayoutSim`), and
//! Full Hierarchical PCB / N-Layer / Diff-Pair / System Assembly (`hierarchicalPcbSystemSim`).

use super::{LiveRequest, LiveResponse, ProvenanceBadge};
use ep_chip::custom_arch::{run_custom_arch, CustomArchRequest};
use ep_chip::freeform_layout::{run_freeform_layout, FreeformLayoutRequest};
use ep_pcb::hierarchical_system::{run_hierarchical_pcb_system, HierarchicalPcbSystemRequest};

pub fn dispatch_custom_arch(
    req: &LiveRequest,
    backend: &str,
    arch_req: &CustomArchRequest,
) -> LiveResponse {
    match run_custom_arch(arch_req) {
        Ok(report) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedArchitecturalModel,
            "ep-chip/custom-isa-datapath-v8",
            None,
            serde_json::to_value(&report).unwrap_or_default(),
        ),
        Err(reason) => LiveResponse::refused(
            req,
            backend,
            reason,
            ProvenanceBadge::SimulatedArchitecturalModel,
        ),
    }
}

pub fn dispatch_freeform_layout(
    req: &LiveRequest,
    backend: &str,
    layout_req: &FreeformLayoutRequest,
) -> LiveResponse {
    match run_freeform_layout(layout_req) {
        Ok(report) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "ep-chip/sky130-freeform-layout-lvs-v8",
            None,
            serde_json::to_value(&report).unwrap_or_default(),
        ),
        Err(reason) => {
            LiveResponse::refused(req, backend, reason, ProvenanceBadge::SimulatedPhysicsModel)
        }
    }
}

pub fn dispatch_hierarchical_pcb_system(
    req: &LiveRequest,
    backend: &str,
    pcb_req: &HierarchicalPcbSystemRequest,
) -> LiveResponse {
    match run_hierarchical_pcb_system(pcb_req) {
        Ok(report) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "ep-pcb/hierarchical-nlayer-system-v8",
            None,
            serde_json::to_value(&report).unwrap_or_default(),
        ),
        Err(reason) => {
            LiveResponse::refused(req, backend, reason, ProvenanceBadge::SimulatedPhysicsModel)
        }
    }
}
