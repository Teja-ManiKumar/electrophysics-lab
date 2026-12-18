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
        Ok(report) => {
            let mut val = serde_json::to_value(&report).unwrap_or_default();
            if let (Some(obj), Ok(gds_bytes)) = (
                val.as_object_mut(),
                ep_quantum::qpu_design::export_qpu_gdsii(qpu_req),
            ) {
                let gds_hex: String = gds_bytes.iter().map(|b| format!("{b:02x}")).collect();
                let sanitized: String = qpu_req
                    .transmon
                    .id
                    .chars()
                    .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
                    .collect();
                let cell_name = if sanitized.is_empty() {
                    "QPU_Q0".to_string()
                } else {
                    format!("QPU_{sanitized}")
                };
                obj.insert("gdsiiHex".to_string(), serde_json::Value::String(gds_hex));
                obj.insert("gdsiiBytes".to_string(), serde_json::json!(gds_bytes.len()));
                obj.insert(
                    "gdsiiCellName".to_string(),
                    serde_json::Value::String(cell_name),
                );
            }
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-quantum/physical-qpu-em-cryo-v9",
                None,
                val,
            )
        }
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
