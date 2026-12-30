//! Section 4.1.1 — Heterogeneous Custom SoC Composer (CPU + GPU + NPU/TPU + L1/L2 Cache + NoC)
//! with unified area, power, coupled thermal floorplan analysis, and `PhysicsBuildSuccessReport`
//! Build Success % scoring (`LabScope::ChipsSoc`).
//!
//! No unsafe; no I/O; deterministic and wasm32-compatible.

#![forbid(unsafe_code)]

use crate::bus_fabric::{
    compile_csr_and_memory_map, verify_noc_cdg_deadlock_free, BusProtocol, CompiledCsrBundle,
    CsrRegisterSpec, MemoryRegionSpec, NocCdgAuditReport, NocTopology,
};
use ep_core::{
    aggregate_yield_report_for_lab, FailureDomain, LabScope, PhysicsBuildSuccessReport,
    TestedEnvelope, TrialDomainRecord, TrialFailureFlag, YieldReport,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const SOC_COMPOSER_PROVENANCE: &str = "SIMULATED_ARCHITECTURAL_THERMAL_MODEL";

/// Heterogeneous tile functional class within a custom SoC floorplan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum HeterogeneousTileKind {
    CpuCore,
    GpuCompute,
    NpuTpu,
    L1Cache,
    L2Cache,
    NocRouter,
    MemoryController,
    IoPhy,
}

/// Physical and architectural specification for one tile placed on the SoC die.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocTileSpec {
    pub id: String,
    pub kind: HeterogeneousTileKind,
    pub x_mm: f64,
    pub y_mm: f64,
    pub w_mm: f64,
    pub h_mm: f64,
    #[serde(default = "default_tile_vdd_v")]
    pub vdd_v: f64,
    #[serde(default = "default_tile_clock_ghz")]
    pub clock_ghz: f64,
    pub dynamic_power_w: f64,
    pub leakage_power_w: f64,
    #[serde(default)]
    pub sram_kb: u32,
    #[serde(default)]
    pub peak_gops: f64,
    #[serde(default)]
    pub noc_port_bw_gbps: f64,
}

fn default_tile_vdd_v() -> f64 {
    0.85
}
fn default_tile_clock_ghz() -> f64 {
    2.0
}

/// Directed/undirected NoC interconnect leg linking two tiles on the die.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocFabricLink {
    pub from_tile: String,
    pub to_tile: String,
    /// Optional explicit hop count; if 0, inferred from Manhattan distance (1 hop per 2.5 mm).
    #[serde(default)]
    pub hops: u32,
    pub bandwidth_gbps: f64,
}

/// Thermal & PVT operating corner for multi-corner SoC yield scoring.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocThermalCorner {
    pub name: String,
    pub ambient_temp_c: f64,
    /// Supply voltage multiplier relative to nominal tile `vdd_v` (scales P_dyn as `vdd_scale^2`).
    #[serde(default = "default_one_f64")]
    pub vdd_scale: f64,
    /// Process leakage multiplier at 25 C (`1.0` TT, `1.6` FF-hot leakage, `0.7` SS).
    #[serde(default = "default_one_f64")]
    pub leakage_mult: f64,
    /// Workload switching activity factor (`0.0..=1.5`).
    #[serde(default = "default_one_f64")]
    pub activity_factor: f64,
}

fn default_one_f64() -> f64 {
    1.0
}

/// Full custom heterogeneous SoC specification.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomSocSpec {
    pub name: String,
    pub die_w_mm: f64,
    pub die_h_mm: f64,
    #[serde(default = "default_ambient_c")]
    pub ambient_temp_c: f64,
    /// Global package-to-ambient thermal resistance (C/W).
    #[serde(default = "default_rth_pkg")]
    pub r_th_package_c_per_w: f64,
    /// Local die-spreading thermal coefficient (C*mm^2/W) for hotspot calculation.
    #[serde(default = "default_rth_spread")]
    pub r_th_spread_c_mm2_per_w: f64,
    /// Lateral inter-tile thermal coupling decay length (mm).
    #[serde(default = "default_coupling_len_mm")]
    pub lateral_coupling_mm: f64,
    /// Package Thermal Design Power (TDP) ceiling (W).
    pub tdp_budget_w: f64,
    /// DVFS thermal throttle threshold (C; default 125.0 C matching `soc.rs`).
    #[serde(default = "default_dvfs_c")]
    pub dvfs_throttle_c: f64,
    /// Silicon thermal runaway ceiling (C; default 200.0 C matching `soc.rs`).
    #[serde(default = "default_runaway_c")]
    pub thermal_runaway_c: f64,
    pub tiles: Vec<SocTileSpec>,
    #[serde(default)]
    pub noc_links: Vec<SocFabricLink>,
    /// Multi-corner sweep; defaults to `[TT_25C, Hot_55C, FF_Worst_85C]` when empty.
    #[serde(default)]
    pub corners: Vec<SocThermalCorner>,
}

fn default_ambient_c() -> f64 {
    25.0
}
fn default_rth_pkg() -> f64 {
    0.85
}
fn default_rth_spread() -> f64 {
    6.5
}
fn default_coupling_len_mm() -> f64 {
    2.5
}
fn default_dvfs_c() -> f64 {
    125.0
}
fn default_runaway_c() -> f64 {
    200.0
}

impl CustomSocSpec {
    /// Default 3-corner PVT/ambient envelope for heterogeneous SoC signoff.
    pub fn default_corners(ambient_c: f64) -> Vec<SocThermalCorner> {
        vec![
            SocThermalCorner {
                name: "TT_nom_25C".into(),
                ambient_temp_c: ambient_c,
                vdd_scale: 1.00,
                leakage_mult: 1.00,
                activity_factor: 1.00,
            },
            SocThermalCorner {
                name: "Hot_55C_peak".into(),
                ambient_temp_c: ambient_c.max(55.0),
                vdd_scale: 1.03,
                leakage_mult: 1.25,
                activity_factor: 1.05,
            },
            SocThermalCorner {
                name: "FF_85C_overvolt".into(),
                ambient_temp_c: ambient_c.max(85.0),
                vdd_scale: 1.05,
                leakage_mult: 1.50,
                activity_factor: 1.00,
            },
        ]
    }
}

/// Per-tile converged electro-thermal telemetry at a given corner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TileThermalTelemetry {
    pub id: String,
    pub kind: HeterogeneousTileKind,
    pub area_mm2: f64,
    pub dynamic_power_w: f64,
    pub leakage_power_w: f64,
    pub total_power_w: f64,
    pub power_density_w_per_mm2: f64,
    pub temp_c: f64,
    pub dvfs_throttled: bool,
    pub thermal_runaway: bool,
}

/// Per-corner electro-thermal signoff summary for the composed SoC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocCornerThermalReport {
    pub corner_name: String,
    pub ambient_temp_c: f64,
    pub total_dynamic_power_w: f64,
    pub total_leakage_power_w: f64,
    pub total_power_w: f64,
    pub tdp_headroom_w: f64,
    pub peak_tile_temp_c: f64,
    pub hottest_tile_id: String,
    pub avg_tile_temp_c: f64,
    pub dvfs_throttle_triggered: bool,
    pub thermal_runaway_triggered: bool,
    pub tdp_exceeded: bool,
    pub tiles: Vec<TileThermalTelemetry>,
}

/// Complete heterogeneous custom SoC floorplan, fabric, thermal, and Build Success % report.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomSocReport {
    pub provenance: String,
    pub name: String,
    pub die_area_mm2: f64,
    pub used_area_mm2: f64,
    pub utilization_pct: f64,
    pub floorplan_clean: bool,
    pub floorplan_violations: Vec<String>,
    pub tile_counts: BTreeMap<String, usize>,
    pub total_l1_cache_kb: u32,
    pub total_l2_cache_kb: u32,
    pub total_peak_gops: f64,
    pub aggregate_noc_bw_gbps: f64,
    pub avg_noc_hops: f64,
    pub noc_link_count: usize,
    pub nominal_total_power_w: f64,
    pub worst_corner_name: String,
    pub worst_peak_temp_c: f64,
    pub corner_reports: Vec<SocCornerThermalReport>,
    pub yield_report: YieldReport,
    pub physics_build_success: PhysicsBuildSuccessReport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fabric_protocol: Option<BusProtocol>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noc_cdg_audit: Option<NocCdgAuditReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub csr_bundle: Option<CompiledCsrBundle>,
}

/// Optional declarative interconnect fabric, NoC topology, and CSR bank attachment
/// composed alongside [`CustomSocSpec`] via [`compose_custom_soc_with_fabric`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocFabricComposeSpec {
    pub protocol: BusProtocol,
    pub noc_topology: NocTopology,
    pub csr_base_addr: u32,
    #[serde(default)]
    pub memory_regions: Vec<MemoryRegionSpec>,
    #[serde(default)]
    pub csr_registers: Vec<CsrRegisterSpec>,
}

fn validate_soc_spec(spec: &CustomSocSpec) -> Result<(), String> {
    if spec.name.trim().is_empty() {
        return Err("SoC name cannot be empty".into());
    }
    if ![
        spec.die_w_mm,
        spec.die_h_mm,
        spec.ambient_temp_c,
        spec.r_th_package_c_per_w,
        spec.r_th_spread_c_mm2_per_w,
        spec.lateral_coupling_mm,
        spec.tdp_budget_w,
        spec.dvfs_throttle_c,
        spec.thermal_runaway_c,
    ]
    .iter()
    .all(|v| v.is_finite())
    {
        return Err("all SoC physical parameters must be finite".into());
    }
    if spec.die_w_mm <= 0.0 || spec.die_h_mm <= 0.0 || spec.tdp_budget_w <= 0.0 {
        return Err("die dimensions and tdpBudgetW must be positive".into());
    }
    if spec.r_th_package_c_per_w <= 0.0
        || spec.r_th_spread_c_mm2_per_w < 0.0
        || spec.lateral_coupling_mm <= 0.0
    {
        return Err("thermal resistances and lateralCouplingMm must be positive".into());
    }
    if spec.thermal_runaway_c <= spec.dvfs_throttle_c {
        return Err("thermalRunawayC must exceed dvfsThrottleC".into());
    }
    if spec.tiles.is_empty() {
        return Err("custom SoC requires at least 1 tile".into());
    }
    let mut ids = HashSet::new();
    for t in &spec.tiles {
        if t.id.trim().is_empty() || !ids.insert(t.id.clone()) {
            return Err(format!("invalid or duplicate tile id '{}'", t.id));
        }
        if ![
            t.x_mm,
            t.y_mm,
            t.w_mm,
            t.h_mm,
            t.vdd_v,
            t.clock_ghz,
            t.dynamic_power_w,
            t.leakage_power_w,
            t.peak_gops,
            t.noc_port_bw_gbps,
        ]
        .iter()
        .all(|v| v.is_finite())
        {
            return Err(format!(
                "tile '{}' contains non-finite numeric fields",
                t.id
            ));
        }
        if t.w_mm <= 0.0 || t.h_mm <= 0.0 || t.vdd_v <= 0.0 {
            return Err(format!("tile '{}' must have positive w, h, and vddV", t.id));
        }
        if t.dynamic_power_w < 0.0
            || t.leakage_power_w < 0.0
            || t.clock_ghz < 0.0
            || t.peak_gops < 0.0
            || t.noc_port_bw_gbps < 0.0
        {
            return Err(format!(
                "tile '{}' cannot have negative power, clock, gops, or bandwidth",
                t.id
            ));
        }
    }
    for link in &spec.noc_links {
        if !ids.contains(&link.from_tile) || !ids.contains(&link.to_tile) {
            return Err(format!(
                "NoC link '{} -> {}' references unknown tile",
                link.from_tile, link.to_tile
            ));
        }
        if !link.bandwidth_gbps.is_finite() || link.bandwidth_gbps <= 0.0 {
            return Err(format!(
                "NoC link '{} -> {}' must have positive finite bandwidth",
                link.from_tile, link.to_tile
            ));
        }
    }
    Ok(())
}

fn solve_corner_thermal(spec: &CustomSocSpec, corner: &SocThermalCorner) -> SocCornerThermalReport {
    let n = spec.tiles.len();
    let centers: Vec<(f64, f64)> = spec
        .tiles
        .iter()
        .map(|t| (t.x_mm + 0.5 * t.w_mm, t.y_mm + 0.5 * t.h_mm))
        .collect();
    let areas: Vec<f64> = spec
        .tiles
        .iter()
        .map(|t| (t.w_mm * t.h_mm).max(1e-4))
        .collect();

    let v2 = corner.vdd_scale * corner.vdd_scale;
    let p_dyn: Vec<f64> = spec
        .tiles
        .iter()
        .map(|t| t.dynamic_power_w * v2 * corner.activity_factor.max(0.0))
        .collect();

    // Fixed-point coupled electro-thermal iteration:
    // T_i = T_amb + P_tot * R_th_pkg + (P_i / A_i) * R_spread + sum_{j != i} P_j * R_lat(d_ij)
    // P_leak_i(T_i) = P_leak_nom_i * leakage_mult * 2^((T_i - 25) / 35)
    let mut temps = vec![corner.ambient_temp_c; n];
    let mut p_leak = vec![0.0_f64; n];

    let lambda = spec.lateral_coupling_mm.max(0.25);
    for _iter in 0..10 {
        for i in 0..n {
            // Clamp exponent so thermal runaway remains finite and clearly above 200 C
            let dt_25 = (temps[i] - 25.0).clamp(-65.0, 220.0);
            p_leak[i] = spec.tiles[i].leakage_power_w
                * corner.leakage_mult.max(0.1)
                * (2.0_f64).powf(dt_25 / 35.0);
        }
        let p_tot_all: f64 = p_dyn.iter().zip(p_leak.iter()).map(|(d, l)| d + l).sum();
        let pkg_rise = p_tot_all * spec.r_th_package_c_per_w;

        let mut next_temps = vec![corner.ambient_temp_c; n];
        for i in 0..n {
            let pi = p_dyn[i] + p_leak[i];
            let self_rise = (pi / areas[i]) * spec.r_th_spread_c_mm2_per_w;
            let mut neighbor_rise = 0.0_f64;
            for j in 0..n {
                if i == j {
                    continue;
                }
                let dx = centers[i].0 - centers[j].0;
                let dy = centers[i].1 - centers[j].1;
                let dist = (dx * dx + dy * dy).sqrt();
                let pj = p_dyn[j] + p_leak[j];
                // Lateral silicon spreading kernel (C/W) decaying exponentially with tile separation
                let r_lat = 0.28 * (-dist / lambda).exp();
                neighbor_rise += pj * r_lat;
            }
            next_temps[i] = corner.ambient_temp_c + pkg_rise + self_rise + neighbor_rise;
        }
        temps = next_temps;
    }

    let mut tile_reports = Vec::with_capacity(n);
    let mut tot_dyn = 0.0;
    let mut tot_leak = 0.0;
    let mut peak_t = f64::NEG_INFINITY;
    let mut hottest_id = String::new();
    let mut sum_t = 0.0;

    for i in 0..n {
        let t = &spec.tiles[i];
        let ptot = p_dyn[i] + p_leak[i];
        tot_dyn += p_dyn[i];
        tot_leak += p_leak[i];
        sum_t += temps[i];
        if temps[i] > peak_t {
            peak_t = temps[i];
            hottest_id = t.id.clone();
        }
        tile_reports.push(TileThermalTelemetry {
            id: t.id.clone(),
            kind: t.kind,
            area_mm2: areas[i],
            dynamic_power_w: p_dyn[i],
            leakage_power_w: p_leak[i],
            total_power_w: ptot,
            power_density_w_per_mm2: ptot / areas[i],
            temp_c: temps[i],
            dvfs_throttled: temps[i] >= spec.dvfs_throttle_c,
            thermal_runaway: temps[i] >= spec.thermal_runaway_c,
        });
    }

    let total_power_w = tot_dyn + tot_leak;
    SocCornerThermalReport {
        corner_name: corner.name.clone(),
        ambient_temp_c: corner.ambient_temp_c,
        total_dynamic_power_w: tot_dyn,
        total_leakage_power_w: tot_leak,
        total_power_w,
        tdp_headroom_w: spec.tdp_budget_w - total_power_w,
        peak_tile_temp_c: peak_t,
        hottest_tile_id: hottest_id,
        avg_tile_temp_c: sum_t / (n as f64),
        dvfs_throttle_triggered: peak_t >= spec.dvfs_throttle_c,
        thermal_runaway_triggered: peak_t >= spec.thermal_runaway_c,
        tdp_exceeded: total_power_w > spec.tdp_budget_w,
        tiles: tile_reports,
    }
}

/// Compose a heterogeneous custom SoC (CPU + GPU + NPU/TPU + L1/L2 cache + NoC),
/// validate floorplan geometry, solve coupled multi-corner electro-thermal steady state,
/// and emit a unified `ep_core::PhysicsBuildSuccessReport` (`LabScope::ChipsSoc`).
pub fn compose_custom_soc(spec: &CustomSocSpec, seed: u64) -> Result<CustomSocReport, String> {
    validate_soc_spec(spec)?;

    let die_area_mm2 = spec.die_w_mm * spec.die_h_mm;
    let mut used_area_mm2 = 0.0_f64;
    let mut floorplan_violations = Vec::new();
    let mut tile_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut total_l1_cache_kb = 0u32;
    let mut total_l2_cache_kb = 0u32;
    let mut total_peak_gops = 0.0_f64;
    let mut aggregate_noc_bw_gbps = 0.0_f64;
    let mut tile_centers: HashMap<&str, (f64, f64)> = HashMap::new();

    for t in &spec.tiles {
        used_area_mm2 += t.w_mm * t.h_mm;
        tile_centers.insert(
            t.id.as_str(),
            (t.x_mm + 0.5 * t.w_mm, t.y_mm + 0.5 * t.h_mm),
        );
        let kind_key = format!("{:?}", t.kind);
        *tile_counts.entry(kind_key).or_insert(0) += 1;

        match t.kind {
            HeterogeneousTileKind::L1Cache => {
                total_l1_cache_kb = total_l1_cache_kb.saturating_add(t.sram_kb);
            }
            HeterogeneousTileKind::L2Cache => {
                total_l2_cache_kb = total_l2_cache_kb.saturating_add(t.sram_kb);
            }
            _ => {}
        }
        total_peak_gops += t.peak_gops;
        aggregate_noc_bw_gbps += t.noc_port_bw_gbps;

        if t.x_mm < -1e-9
            || t.y_mm < -1e-9
            || (t.x_mm + t.w_mm) > spec.die_w_mm + 1e-9
            || (t.y_mm + t.h_mm) > spec.die_h_mm + 1e-9
        {
            floorplan_violations.push(format!(
                "tile '{}' [{:.2}..{:.2}, {:.2}..{:.2}] mm exceeds die bounds {:.2}x{:.2} mm",
                t.id,
                t.x_mm,
                t.x_mm + t.w_mm,
                t.y_mm,
                t.y_mm + t.h_mm,
                spec.die_w_mm,
                spec.die_h_mm
            ));
        }
    }

    for (i, a) in spec.tiles.iter().enumerate() {
        for b in spec.tiles.iter().skip(i + 1) {
            let ox = (a.x_mm + a.w_mm).min(b.x_mm + b.w_mm) - a.x_mm.max(b.x_mm);
            let oy = (a.y_mm + a.h_mm).min(b.y_mm + b.h_mm) - a.y_mm.max(b.y_mm);
            if ox > 1e-6 && oy > 1e-6 {
                floorplan_violations.push(format!(
                    "tile overlap between '{}' and '{}' ({:.3} mm^2)",
                    a.id,
                    b.id,
                    ox * oy
                ));
            }
        }
    }
    let floorplan_clean = floorplan_violations.is_empty();

    // NoC Manhattan hop & aggregate link bandwidth summary
    let mut hop_sum = 0.0_f64;
    let mut link_bw_sum = 0.0_f64;
    for link in &spec.noc_links {
        let hops = if link.hops > 0 {
            f64::from(link.hops)
        } else {
            let ca = tile_centers[link.from_tile.as_str()];
            let cb = tile_centers[link.to_tile.as_str()];
            let manhattan = (ca.0 - cb.0).abs() + (ca.1 - cb.1).abs();
            (manhattan / 2.5).ceil().max(1.0)
        };
        hop_sum += hops;
        link_bw_sum += link.bandwidth_gbps;
    }
    let avg_noc_hops = if spec.noc_links.is_empty() {
        0.0
    } else {
        hop_sum / (spec.noc_links.len() as f64)
    };
    let effective_noc_bw = aggregate_noc_bw_gbps.max(link_bw_sum);

    let corners = if spec.corners.is_empty() {
        CustomSocSpec::default_corners(spec.ambient_temp_c)
    } else {
        spec.corners.clone()
    };

    let required_domains = [
        FailureDomain::ChipSocDvfsThermalViolation,
        FailureDomain::SiliconThermalRunaway,
        FailureDomain::SiliconDrcLvsViolation,
    ];

    let mut corner_reports = Vec::with_capacity(corners.len());
    let mut records = Vec::with_capacity(corners.len());
    let mut worst_corner_name = String::new();
    let mut worst_peak_temp_c = f64::NEG_INFINITY;
    let mut temp_min = f64::INFINITY;
    let mut temp_max = f64::NEG_INFINITY;
    let mut max_vdd_ripple_pct = 0.0_f64;

    for (idx, corner) in corners.iter().enumerate() {
        let rep = solve_corner_thermal(spec, corner);
        temp_min = temp_min.min(corner.ambient_temp_c);
        temp_max = temp_max.max(corner.ambient_temp_c);
        max_vdd_ripple_pct = max_vdd_ripple_pct.max((corner.vdd_scale - 1.0).abs() * 100.0);

        if rep.peak_tile_temp_c > worst_peak_temp_c {
            worst_peak_temp_c = rep.peak_tile_temp_c;
            worst_corner_name = rep.corner_name.clone();
        }

        let mut flags = Vec::new();
        if !floorplan_clean {
            flags.push(TrialFailureFlag {
                domain: FailureDomain::SiliconDrcLvsViolation,
                component_id: spec.name.clone(),
                node_id: "floorplan_die".to_string(),
                corner: corner.name.clone(),
                margin_shortfall: floorplan_violations.len() as f64,
                unit: "violations".to_string(),
            });
        }
        if rep.dvfs_throttle_triggered || rep.tdp_exceeded {
            let shortfall = (rep.peak_tile_temp_c - spec.dvfs_throttle_c)
                .max(rep.total_power_w - spec.tdp_budget_w)
                .max(0.1);
            flags.push(TrialFailureFlag {
                domain: FailureDomain::ChipSocDvfsThermalViolation,
                component_id: rep.hottest_tile_id.clone(),
                node_id: "soc_dvfs_loop".to_string(),
                corner: corner.name.clone(),
                margin_shortfall: shortfall,
                unit: if rep.dvfs_throttle_triggered {
                    "C".to_string()
                } else {
                    "W".to_string()
                },
            });
        }
        if rep.thermal_runaway_triggered {
            flags.push(TrialFailureFlag {
                domain: FailureDomain::SiliconThermalRunaway,
                component_id: rep.hottest_tile_id.clone(),
                node_id: "die_hotspot".to_string(),
                corner: corner.name.clone(),
                margin_shortfall: (rep.peak_tile_temp_c - spec.thermal_runaway_c).max(0.1),
                unit: "C".to_string(),
            });
        }

        records.push(TrialDomainRecord {
            trial_index: idx,
            flags,
            evaluated_domains: required_domains.to_vec(),
        });
        corner_reports.push(rep);
    }

    let nominal_total_power_w = corner_reports
        .first()
        .map(|r| r.total_power_w)
        .unwrap_or(0.0);
    let vdd_nom = spec.tiles.first().map(|t| t.vdd_v).unwrap_or(0.85);

    let envelope = TestedEnvelope {
        pdk: "Custom-Heterogeneous-SoC".to_string(),
        corners: corners.iter().map(|c| c.name.clone()).collect(),
        temp_min_c: temp_min,
        temp_max_c: temp_max,
        vdd_nominal_v: vdd_nom,
        supply_ripple_pct: max_vdd_ripple_pct,
        seed,
    };

    let yield_report = aggregate_yield_report_for_lab(
        corners.len(),
        &records,
        &required_domains,
        &[],
        envelope,
        LabScope::ChipsSoc,
    )?;
    let physics_build_success = yield_report.physics_build_success.clone();

    Ok(CustomSocReport {
        provenance: SOC_COMPOSER_PROVENANCE.to_string(),
        name: spec.name.clone(),
        die_area_mm2,
        used_area_mm2,
        utilization_pct: (used_area_mm2 / die_area_mm2) * 100.0,
        floorplan_clean,
        floorplan_violations,
        tile_counts,
        total_l1_cache_kb,
        total_l2_cache_kb,
        total_peak_gops,
        aggregate_noc_bw_gbps: effective_noc_bw,
        avg_noc_hops,
        noc_link_count: spec.noc_links.len(),
        nominal_total_power_w,
        worst_corner_name,
        worst_peak_temp_c,
        corner_reports,
        yield_report,
        physics_build_success,
        fabric_protocol: None,
        noc_cdg_audit: None,
        csr_bundle: None,
    })
}

/// Compose a heterogeneous SoC together with a declarative interconnect fabric,
/// formal NoC CDG deadlock audit, and auto-compiled CSR/memory-map bundle.
/// Fails closed on any cyclic NoC topology or overlapping address/bitfield map.
pub fn compose_custom_soc_with_fabric(
    spec: &CustomSocSpec,
    fabric: &SocFabricComposeSpec,
    seed: u64,
) -> Result<CustomSocReport, String> {
    let cdg = verify_noc_cdg_deadlock_free(fabric.noc_topology);
    if !cdg.deadlock_free {
        return Err(format!(
            "SoC fabric NoC topology '{}' rejected fail-closed: CDG cycle ({})",
            cdg.topology,
            cdg.cycle_witness.join(" -> ")
        ));
    }
    let csr_bundle = if !fabric.memory_regions.is_empty() || !fabric.csr_registers.is_empty() {
        Some(compile_csr_and_memory_map(
            &spec.name,
            &fabric.memory_regions,
            fabric.csr_base_addr,
            &fabric.csr_registers,
        )?)
    } else {
        None
    };
    let mut report = compose_custom_soc(spec, seed)?;
    report.fabric_protocol = Some(fabric.protocol);
    report.noc_cdg_audit = Some(cdg);
    report.csr_bundle = csr_bundle;
    Ok(report)
}
