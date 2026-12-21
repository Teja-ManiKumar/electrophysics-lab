//! Track 12 — Shared Native Tauri IPC & WASM Live Dispatcher:
//! - quantumFullStack: Bottom-up 3-level open-system calibration (all 6 hardware modalities),
//!   PTM noise extraction, circuit-level multi-round DEM QEC, magic-state cultivation,
//!   and logical-to-cryostat footprint bridge.

use super::{LiveRequest, LiveResponse, ProvenanceBadge};
use ep_quantum::{
    estimate_full_stack_footprint, run_calibration_suite, simulate_dem_circuit_level,
    DemCircuitConfig, DemDecoderKind, HardwareModalityKind, HardwareModalityProfile,
    LogicalCircuitWorkload, QecCodeFamily,
};
use serde::{Deserialize, Serialize};

fn default_modality_str() -> String {
    "superconducting_transmon".to_string()
}
fn default_code_family_str() -> String {
    "rotated_surface".to_string()
}
fn default_dem_decoder_str() -> String {
    "erasure_aware_matching".to_string()
}
fn default_dem_distance() -> usize {
    5
}
fn default_dem_rounds() -> usize {
    5
}
fn default_dem_shots() -> usize {
    2000
}
fn default_dem_seed() -> u32 {
    42
}
fn default_ft_qubits() -> u32 {
    36
}
fn default_ft_toffolis() -> f64 {
    1700.0
}
fn default_ft_reaction_depth() -> u64 {
    120
}
fn default_ft_target_err() -> f64 {
    1.0e-3
}
fn default_ft_factories() -> usize {
    2
}
fn default_workload_name() -> String {
    "ft_qpu_workload".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuantumFullStackRequest {
    #[serde(default = "default_modality_str")]
    pub modality: String,
    #[serde(default = "default_code_family_str")]
    pub code_family: String,
    #[serde(default = "default_dem_decoder_str")]
    pub decoder: String,
    #[serde(default = "default_dem_distance")]
    pub distance: usize,
    #[serde(default = "default_dem_rounds")]
    pub rounds: usize,
    #[serde(default = "default_dem_shots")]
    pub shots: usize,
    #[serde(default = "default_dem_seed")]
    pub seed: u32,
    #[serde(default = "default_workload_name")]
    pub workload_name: String,
    #[serde(default = "default_ft_qubits")]
    pub logical_qubits: u32,
    #[serde(default = "default_ft_toffolis")]
    pub toffoli_equivalent: f64,
    #[serde(default = "default_ft_reaction_depth")]
    pub reaction_depth: u64,
    #[serde(default = "default_ft_target_err")]
    pub target_algorithm_error: f64,
    #[serde(default = "default_ft_factories")]
    pub num_magic_factories: usize,
    #[serde(default)]
    pub override_p2q: Option<f64>,
}

fn parse_modality(s: &str) -> Result<HardwareModalityKind, String> {
    match s {
        "superconducting_transmon" => Ok(HardwareModalityKind::SuperconductingTransmon),
        "fluxonium" => Ok(HardwareModalityKind::Fluxonium),
        "neutral_atom_rb87" => Ok(HardwareModalityKind::NeutralAtomRb87),
        "trapped_ion_yb171" => Ok(HardwareModalityKind::TrappedIonYb171),
        "silicon_spin_28si" => Ok(HardwareModalityKind::SiliconSpin28Si),
        "photonic_soi" => Ok(HardwareModalityKind::PhotonicSoi),
        other => Err(format!("unsupported hardware modality '{other}'")),
    }
}

fn parse_code_family(s: &str) -> Result<QecCodeFamily, String> {
    match s {
        "rotated_surface" => Ok(QecCodeFamily::RotatedSurface),
        "color_code_2d" => Ok(QecCodeFamily::ColorCode2D),
        "bivariate_bicycle_qldpc" => Ok(QecCodeFamily::BivariateBicycleQldpc),
        other => Err(format!("unsupported QEC code family '{other}'")),
    }
}

fn parse_decoder(s: &str) -> Result<DemDecoderKind, String> {
    match s {
        "erasure_aware_matching" => Ok(DemDecoderKind::ErasureAwareMatching),
        "union_find" => Ok(DemDecoderKind::UnionFind),
        other => Err(format!("unsupported DEM decoder '{other}'")),
    }
}

pub fn dispatch_quantum_full_stack(
    req: &LiveRequest,
    backend: &str,
    fs_req: &QuantumFullStackRequest,
) -> LiveResponse {
    let run = (|| -> Result<serde_json::Value, String> {
        let kind = parse_modality(&fs_req.modality)?;
        let code_family = parse_code_family(&fs_req.code_family)?;
        let decoder = parse_decoder(&fs_req.decoder)?;

        let profile = HardwareModalityProfile::from_kind(kind)?;
        let mut cal = run_calibration_suite(&profile)?;
        if let Some(p2q) = fs_req.override_p2q {
            if !p2q.is_finite() || !(0.0..=0.5).contains(&p2q) {
                return Err(format!("overrideP2q {p2q} must be finite in [0, 0.5]"));
            }
            cal.extracted_noise.p_2q_total = p2q;
            cal.extracted_noise.p_erasure = p2q * profile.erasure_fraction;
        }

        let dem_cfg = DemCircuitConfig::from_extracted_noise(
            &cal.extracted_noise,
            code_family,
            fs_req.distance,
            fs_req.rounds,
            fs_req.shots.clamp(100, 20_000),
            decoder,
            fs_req.seed,
        );
        let dem = simulate_dem_circuit_level(&dem_cfg)?;

        let workload = LogicalCircuitWorkload {
            name: fs_req.workload_name.clone(),
            logical_qubits: fs_req.logical_qubits.max(1),
            toffoli_equivalent: fs_req.toffoli_equivalent.max(0.0),
            reaction_depth: fs_req.reaction_depth,
            target_algorithm_error: fs_req.target_algorithm_error,
            num_magic_factories: fs_req.num_magic_factories.max(1),
        };
        let footprint = estimate_full_stack_footprint(&workload, &profile, &cal.extracted_noise)?;

        Ok(serde_json::json!({
            "profile": profile,
            "calibration": cal,
            "dem": dem,
            "footprint": footprint,
        }))
    })();

    match run {
        Ok(payload) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "ep-quantum/full-stack-physics-to-cryo-v12",
            None,
            payload,
        ),
        Err(reason) => {
            LiveResponse::refused(req, backend, reason, ProvenanceBadge::SimulatedPhysicsModel)
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::dispatch_json;

    #[test]
    fn track12_live_dispatch_covers_full_stack_qpu() {
        let req_fs = r#"{"version":"ep-kernel/live/1","requestId":"t12-5","workspaceId":"quantum","payload":{"kind":"quantumFullStack","modality":"superconducting_transmon","distance":5,"rounds":3,"shots":500,"logicalQubits":36,"toffoliEquivalent":1700.0}}"#;
        let resp_fs: serde_json::Value =
            serde_json::from_str(&dispatch_json(req_fs, "test")).unwrap();
        assert_eq!(resp_fs["admitted"], true);
        assert_eq!(resp_fs["data"]["footprint"]["feasible"], true);

        let req_fs_bad = r#"{"version":"ep-kernel/live/1","requestId":"t12-6","workspaceId":"quantum","payload":{"kind":"quantumFullStack","modality":"superconducting_transmon","overrideP2q":0.05,"shots":200}}"#;
        let resp_fs_bad: serde_json::Value =
            serde_json::from_str(&dispatch_json(req_fs_bad, "test")).unwrap();
        assert_eq!(resp_fs_bad["admitted"], true);
        assert_eq!(resp_fs_bad["data"]["footprint"]["feasible"], false);
    }
}
