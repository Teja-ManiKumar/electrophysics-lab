//! Track 12 — Shared Native Tauri IPC & WASM Live Dispatcher:
//! - `kickmixCompile`: Fault-tolerant kickmix compiler, bit-sliced Fiat-Shamir verifier,
//!   flame-chart profiler, custom `.kmx` verifier, and submission.zip pre-flight.
//! - `quantumFullStack`: Bottom-up 3-level open-system calibration (all 6 hardware modalities),
//!   PTM noise extraction, circuit-level multi-round DEM QEC, magic-state cultivation,
//!   and logical-to-cryostat footprint bridge.

use super::{LiveRequest, LiveResponse, ProvenanceBadge};
use ep_kickmix::benchmarks::dfthcsos::{compile_dfthcsos_bundle, DfthcCompileConfig};
use ep_kickmix::benchmarks::dqi::{
    compile_dqi_rs_decoder, compile_dqi_rs_t2_decoder, verify_dqi_rs_decoder,
    verify_dqi_rs_t2_decoder, DqiDecoderConfig,
};
use ep_kickmix::benchmarks::invsqrt::{
    compile_invsqrt, compile_invsqrt_compact, search_invsqrt_pareto, verify_invsqrt_circuit,
    InvSqrtCompileConfig,
};
use ep_kickmix::benchmarks::submission::{build_submission_zip, INTERNAL_WIRE_FORMAT_PROVENANCE};
use ep_kickmix::codec_kmb::circuit_sha256;
use ep_kickmix::codec_kmx::{from_kmx, to_kmx};
use ep_kickmix::synth::peephole::optimize_peephole;
use ep_quantum::{
    estimate_full_stack_footprint, run_calibration_suite, simulate_dem_circuit_level,
    DemCircuitConfig, DemDecoderKind, HardwareModalityKind, HardwareModalityProfile,
    LogicalCircuitWorkload, QecCodeFamily,
};
use serde::{Deserialize, Serialize};

fn default_kickmix_mode() -> String {
    "invsqrt".to_string()
}
fn default_invsqrt_bits() -> usize {
    10
}
fn default_dqi_shots() -> u64 {
    2048
}
fn default_dfthc_orbitals() -> usize {
    8
}
fn default_dfthc_rank() -> usize {
    16
}
fn default_dfthc_loaders() -> usize {
    4
}
fn default_dfthc_angle_bits() -> usize {
    10
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KickmixCompileRequest {
    /// "invsqrt" | "dqi" | "dfthcsos" | "submission_bundle" | "verify_kmx"
    #[serde(default = "default_kickmix_mode")]
    pub mode: String,
    #[serde(default = "default_invsqrt_bits")]
    pub input_bits: usize,
    #[serde(default)]
    pub qroam_copy_factor: usize,
    #[serde(default = "default_dqi_shots")]
    pub dqi_shots: u64,
    #[serde(default = "default_dfthc_orbitals")]
    pub num_orbitals: usize,
    #[serde(default = "default_dfthc_rank")]
    pub thc_rank: usize,
    #[serde(default = "default_dfthc_loaders")]
    pub num_angle_loaders: usize,
    #[serde(default = "default_dfthc_angle_bits")]
    pub angle_bits: usize,
    #[serde(default)]
    pub kmx_source: Option<String>,
    #[serde(default)]
    pub run_peephole: bool,
    /// When true in invsqrt mode, runs compact sequential phase-kickback + Pareto search.
    #[serde(default)]
    pub compact_pareto: bool,
    /// DQI error-correction weight: 1 (default fast) or 2 (multi-error PGZ/Artin-Schreier).
    #[serde(default)]
    pub dqi_error_weight: usize,
}

fn kmx_preview(kmx_text: &str, max_lines: usize) -> String {
    let mut lines: Vec<&str> = kmx_text.lines().take(max_lines).collect();
    let total = kmx_text.lines().count();
    if total > max_lines {
        lines.push("# ... truncated for interactive preview ...");
    }
    lines.join("\n")
}

pub fn dispatch_kickmix_compile(
    req: &LiveRequest,
    backend: &str,
    km_req: &KickmixCompileRequest,
) -> LiveResponse {
    match km_req.mode.as_str() {
        "invsqrt" => {
            let bits = if km_req.input_bits >= 22 { 22 } else { 10 };
            let tol = if bits >= 22 {
                2.0_f64.powi(-24)
            } else {
                2.0_f64.powi(-12)
            };
            let (circ, input_reg, compiled, pareto_frontier) = if km_req.compact_pareto {
                match search_invsqrt_pareto(bits, tol) {
                    Ok((c, r, o, f)) => (c, r, o, Some(f)),
                    Err(e) => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            e,
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                }
            } else {
                let mut cfg = if bits >= 22 {
                    InvSqrtCompileConfig::competition_22bit()
                } else {
                    InvSqrtCompileConfig::compact_10bit()
                };
                if km_req.qroam_copy_factor > 0 {
                    cfg.qroam_copy_factor = km_req.qroam_copy_factor;
                }
                match compile_invsqrt_compact(&cfg) {
                    Ok((c, r, o)) => (c, r, o, None),
                    Err(e) => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            e,
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                }
            };
            let samples: Vec<u64> = if bits >= 22 {
                vec![
                    1u64, 2, 3, 4, 7, 15, 16, 63, 64, 255, 256, 1023, 1024, 4095, 4096,
                    65_535, 65_536, 262_144, 1_000_000, 2_097_151, 3_133_451, 3_133_452,
                ]
            } else {
                (1u64..1024).step_by(4).collect()
            };
            let verify = match verify_invsqrt_circuit(
                &circ,
                &input_reg,
                &samples,
                4,
                compiled.config.phase_scale,
                tol,
                compiled.config.z_pow_eps,
            ) {
                Ok(v) => v,
                Err(e) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        e,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let kmx_text = to_kmx(&circ).unwrap_or_default();
            let flame = circ.flame_chart(compiled.config.z_pow_eps);
            let payload = serde_json::json!({
                "mode": "invsqrt",
                "wireFormatProvenance": INTERNAL_WIRE_FORMAT_PROVENANCE,
                "config": compiled.config,
                "stats": compiled.stats,
                "costQTimesC": compiled.cost_q_times_c,
                "maxTheoreticalApproxErr": compiled.max_theoretical_approx_err,
                "paretoFrontier": pareto_frontier,
                "verification": verify,
                "flameChart": flame,
                "kmxBytes": kmx_text.len(),
                "kmxPreview": kmx_preview(&kmx_text, 36),
            });
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-kickmix/invsqrt-chebyshev-v12",
                None,
                payload,
            )
        }
        "dqi" => {
            let mut cfg = DqiDecoderConfig::gf16_demo();
            let shots = km_req.dqi_shots.clamp(64, 32_768);
            let (circ, compiled, verify) = if km_req.dqi_error_weight >= 2 {
                cfg.max_qubits = Some(128);
                let (c, regs, out) = match compile_dqi_rs_t2_decoder(&cfg) {
                    Ok(v) => v,
                    Err(e) => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            e,
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                };
                let v = match verify_dqi_rs_t2_decoder(&c, &cfg, &regs, shots) {
                    Ok(v) => v,
                    Err(e) => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            e,
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                };
                (c, out, v)
            } else {
                let (c, s0, s1, out) = match compile_dqi_rs_decoder(&cfg) {
                    Ok(v) => v,
                    Err(e) => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            e,
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                };
                let v = match verify_dqi_rs_decoder(&c, &cfg, &s0, &s1, shots) {
                    Ok(v) => v,
                    Err(e) => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            e,
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                };
                (c, out, v)
            };
            let kmx_text = to_kmx(&circ).unwrap_or_default();
            let flame = circ.flame_chart(1e-8);
            let payload = serde_json::json!({
                "mode": "dqi",
                "dqiErrorWeight": if km_req.dqi_error_weight >= 2 { 2 } else { 1 },
                "wireFormatProvenance": INTERNAL_WIRE_FORMAT_PROVENANCE,
                "scopeBadge": compiled.scope_badge,
                "circuitSha256": compiled.circuit_sha256,
                "stats": compiled.stats,
                "verification": verify,
                "flameChart": flame,
                "kmxBytes": kmx_text.len(),
                "kmxPreview": kmx_preview(&kmx_text, 36),
            });
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-kickmix/dqi-rs-decoder-v12",
                None,
                payload,
            )
        }
        "dfthcsos" => {
            let cfg = DfthcCompileConfig {
                num_orbitals: km_req.num_orbitals.clamp(4, 24),
                thc_rank: km_req.thc_rank.clamp(4, 64),
                num_angle_loaders: km_req.num_angle_loaders.clamp(1, 16),
                angle_bits: km_req.angle_bits.clamp(6, 16),
                seed: 2026_1217,
            };
            let art = match compile_dfthcsos_bundle(&cfg) {
                Ok(v) => v,
                Err(e) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        e,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let first_flame = art
                .angle_circuits
                .first()
                .map(|c| c.flame_chart(1e-8));
            let first_preview = art
                .angle_circuits
                .first()
                .and_then(|c| to_kmx(c).ok())
                .map(|t| kmx_preview(&t, 36))
                .unwrap_or_default();
            let payload = serde_json::json!({
                "mode": "dfthcsos",
                "wireFormatProvenance": INTERNAL_WIRE_FORMAT_PROVENANCE,
                "config": cfg,
                "numAngleLoaders": art.angle_circuits.len(),
                "totalAngleToffolis": art.total_angle_toffolis,
                "maxAngleQubits": art.max_angle_qubits,
                "spectralL1Norm": art.spectral_l1_norm,
                "npzBytes": art.npz_bytes.len(),
                "treeEdges": art.tree_edges,
                "angleStats": art.angle_stats,
                "flameChart": first_flame,
                "kmxPreview": first_preview,
            });
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-kickmix/dfthcsos-qroam-v12",
                None,
                payload,
            )
        }
        "submission_bundle" => {
            let inv_cfg = InvSqrtCompileConfig::compact_10bit();
            let dqi_cfg = DqiDecoderConfig::gf16_demo();
            let chem_cfg = DfthcCompileConfig::compact_demo();
            let built = (|| -> Result<serde_json::Value, String> {
                let (inv_c, _, inv_out) = compile_invsqrt(&inv_cfg)?;
                let (dqi_c, _, _, dqi_out) = compile_dqi_rs_decoder(&dqi_cfg)?;
                let chem = compile_dfthcsos_bundle(&chem_cfg)?;
                let (_zip_bytes, preflight) = build_submission_zip(&inv_c, &dqi_c, &chem)?;
                Ok(serde_json::json!({
                    "mode": "submission_bundle",
                    "preflight": preflight,
                    "invsqrtStats": inv_out.stats,
                    "dqiStats": dqi_out.stats,
                    "dfthcsosTotalToffolis": chem.total_angle_toffolis,
                    "dfthcsosMaxAngleQubits": chem.max_angle_qubits,
                }))
            })();
            match built {
                Ok(payload) => LiveResponse::ok(
                    req,
                    backend,
                    ProvenanceBadge::SimulatedPhysicsModel,
                    "ep-kickmix/submission-preflight-v12",
                    None,
                    payload,
                ),
                Err(e) => LiveResponse::refused(
                    req,
                    backend,
                    e,
                    ProvenanceBadge::SimulatedPhysicsModel,
                ),
            }
        }
        "verify_kmx" => {
            let src = match &km_req.kmx_source {
                Some(s) if !s.trim().is_empty() => s.as_str(),
                _ => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        "verify_kmx requires non-empty 'kmxSource'".to_string(),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let parsed = match from_kmx(src) {
                Ok(c) => c,
                Err(e) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("KMX parse/validation error: {e}"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
            };
            let raw_stats = parsed.stats(1e-8);
            let final_circ = if km_req.run_peephole {
                match optimize_peephole(&parsed) {
                    Ok(o) => o,
                    Err(e) => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            e,
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                }
            } else {
                parsed
            };
            let stats = final_circ.stats(1e-8);
            let flame = final_circ.flame_chart(1e-8);
            let sha_hex = circuit_sha256(&final_circ)
                .map(|h| h.iter().map(|b| format!("{b:02x}")).collect::<String>())
                .unwrap_or_default();
            let kmx_out = to_kmx(&final_circ).unwrap_or_default();
            let payload = serde_json::json!({
                "mode": "verify_kmx",
                "wireFormatProvenance": INTERNAL_WIRE_FORMAT_PROVENANCE,
                "circuitSha256": sha_hex,
                "rawOps": raw_stats.total_ops,
                "rawToffolis": raw_stats.toffoli_count,
                "stats": stats,
                "flameChart": flame,
                "kmxBytes": kmx_out.len(),
                "kmxPreview": kmx_preview(&kmx_out, 40),
            });
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-kickmix/custom-kmx-verifier-v12",
                None,
                payload,
            )
        }
        other => LiveResponse::refused(
            req,
            backend,
            format!("unsupported kickmixCompile mode '{other}'"),
            ProvenanceBadge::SimulatedPhysicsModel,
        ),
    }
}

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
    "kickmix_workload".to_string()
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
        Err(reason) => LiveResponse::refused(
            req,
            backend,
            reason,
            ProvenanceBadge::SimulatedPhysicsModel,
        ),
    }
}

#[cfg(test)]
mod tests {
    use crate::dispatch_json;

    #[test]
    fn track12_live_dispatch_covers_kickmix_and_full_stack_qpu() {
        let req_inv = r#"{"version":"ep-kernel/live/1","requestId":"t12-1","workspaceId":"quantum","payload":{"kind":"kickmixCompile","mode":"invsqrt","inputBits":10}}"#;
        let resp_inv: serde_json::Value = serde_json::from_str(&dispatch_json(req_inv, "test")).unwrap();
        assert_eq!(resp_inv["admitted"], true);
        assert_eq!(resp_inv["data"]["verification"]["passed"], true);

        let req_dqi_low = r#"{"version":"ep-kernel/live/1","requestId":"t12-2","workspaceId":"quantum","payload":{"kind":"kickmixCompile","mode":"dqi","dqiShots":512}}"#;
        let resp_dqi_low: serde_json::Value = serde_json::from_str(&dispatch_json(req_dqi_low, "test")).unwrap();
        assert_eq!(resp_dqi_low["admitted"], true);
        assert_eq!(resp_dqi_low["data"]["verification"]["passed"], false);

        let req_sub = r#"{"version":"ep-kernel/live/1","requestId":"t12-3","workspaceId":"quantum","payload":{"kind":"kickmixCompile","mode":"submission_bundle"}}"#;
        let resp_sub: serde_json::Value = serde_json::from_str(&dispatch_json(req_sub, "test")).unwrap();
        assert_eq!(resp_sub["admitted"], true);
        assert_eq!(resp_sub["data"]["preflight"]["valid"], true);

        let req_kmx = r#"{"version":"ep-kernel/live/1","requestId":"t12-4","workspaceId":"quantum","payload":{"kind":"kickmixCompile","mode":"verify_kmx","runPeephole":true,"kmxSource":"QUBITS 3\nCBITS 1\nCCX q0 q1 q2\nHMR q2 b0\nIF b0 1\nCZ q0 q1\nENDIF\n"}}"#;
        let resp_kmx: serde_json::Value = serde_json::from_str(&dispatch_json(req_kmx, "test")).unwrap();
        assert_eq!(resp_kmx["admitted"], true);
        assert_eq!(resp_kmx["data"]["stats"]["toffoli_count"], 1);

        let req_fs = r#"{"version":"ep-kernel/live/1","requestId":"t12-5","workspaceId":"quantum","payload":{"kind":"quantumFullStack","modality":"superconducting_transmon","distance":5,"rounds":3,"shots":500,"logicalQubits":36,"toffoliEquivalent":1700.0}}"#;
        let resp_fs: serde_json::Value = serde_json::from_str(&dispatch_json(req_fs, "test")).unwrap();
        assert_eq!(resp_fs["admitted"], true);
        assert_eq!(resp_fs["data"]["footprint"]["feasible"], true);

        let req_fs_bad = r#"{"version":"ep-kernel/live/1","requestId":"t12-6","workspaceId":"quantum","payload":{"kind":"quantumFullStack","modality":"superconducting_transmon","overrideP2q":0.05,"shots":200}}"#;
        let resp_fs_bad: serde_json::Value = serde_json::from_str(&dispatch_json(req_fs_bad, "test")).unwrap();
        assert_eq!(resp_fs_bad["admitted"], true);
        assert_eq!(resp_fs_bad["data"]["footprint"]["feasible"], false);
    }
}