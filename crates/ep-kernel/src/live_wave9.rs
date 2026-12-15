//! Wave 9A (#181) — Live IPC / WASM Dispatch for Arbitrary Pauli-String Hamiltonians
//! (`arbitraryHamiltonianSim`), Physical Superconducting QPU Layout/EM/Cryo (`qpuDesignSim`),
//! and Topology-Exploring Co-Inventor (`topologyCoInventorSim`).

use super::{LiveRequest, LiveResponse, ProvenanceBadge};
use crate::topology_coinventor::{run_topology_coinventor, TopologyCoInventorRequest};
use ep_quantum::{
    run_arbitrary_hamiltonian, run_qpu_physical_design, ArbitraryHamiltonianRequest,
    QpuPhysicalDesignRequest,
};

pub fn dispatch_arbitrary_hamiltonian(
    req: &LiveRequest,
    backend: &str,
    h_req: &ArbitraryHamiltonianRequest,
) -> LiveResponse {
    match run_arbitrary_hamiltonian(h_req) {
        Ok(report) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "ep-quantum/arbitrary-pauli-hamiltonian-v9",
            None,
            serde_json::to_value(&report).unwrap_or_default(),
        ),
        Err(reason) => {
            LiveResponse::refused(req, backend, reason, ProvenanceBadge::SimulatedPhysicsModel)
        }
    }
}

pub fn dispatch_qpu_design(
    req: &LiveRequest,
    backend: &str,
    qpu_req: &QpuPhysicalDesignRequest,
) -> LiveResponse {
    match run_qpu_physical_design(qpu_req) {
        Ok(report) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "ep-quantum/physical-qpu-em-cryo-v9",
            None,
            serde_json::to_value(&report).unwrap_or_default(),
        ),
        Err(reason) => {
            LiveResponse::refused(req, backend, reason, ProvenanceBadge::SimulatedPhysicsModel)
        }
    }
}

pub fn dispatch_topology_coinventor(
    req: &LiveRequest,
    backend: &str,
    topo_req: &TopologyCoInventorRequest,
) -> LiveResponse {
    match run_topology_coinventor(topo_req) {
        Ok(report) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "ep-kernel/topology-coinventor-v9",
            None,
            serde_json::to_value(&report).unwrap_or_default(),
        ),
        Err(reason) => {
            LiveResponse::refused(req, backend, reason, ProvenanceBadge::SimulatedPhysicsModel)
        }
    }
}
