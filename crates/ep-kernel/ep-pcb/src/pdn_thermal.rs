//! Coupled PDN IR-drop & IPC-2152/2221 copper trace temperature rise with `ep-thermal` flags.

use crate::parasitics::trace_dc_resistance_ohm;
use crate::stackup::{PcbStackup, TraceSegment};
use ep_core::TrialFailureFlag;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceThermalReport {
    pub segment_id: String,
    pub net: String,
    pub current_rms_a: f64,
    pub r_hot_ohm: f64,
    pub ir_drop_v: f64,
    pub power_w: f64,
    pub delta_t_c: f64,
    pub steady_temp_c: f64,
    pub exceeds_tg_warning: bool,
    pub thermal_delamination_fail: bool,
    pub failure_codes: Vec<String>,
    pub vault_flags: Vec<TrialFailureFlag>,
}

/// Evaluate self-consistent trace temperature rise, hot copper resistance, and IR drop.
/// Uses IPC-2221/2152 cross-section law coupled with `ep-thermal` SHA-256-sealed limits.
pub fn evaluate_trace_pdn_thermal(
    seg: &TraceSegment,
    stackup: &PcbStackup,
    current_rms_a: f64,
    t_amb_c: f64,
) -> Result<TraceThermalReport, String> {
    let i_abs = current_rms_a.abs();
    let width_mils: f64 = seg.width_mm / 0.0254;
    let thick_m = stackup.copper_thickness_m(seg.layer);
    let thick_mils: f64 = (thick_m * 1e3) / 0.0254;
    let area_mils2: f64 = (width_mils * thick_mils).max(1e-6);

    // IPC-2221 / IPC-2152 thermal constant (external = 0.048, internal = 0.024)
    let k: f64 = if seg.layer.is_external() {
        0.048
    } else {
        0.024
    };
    let delta_t_c: f64 = if i_abs > 0.0 {
        ep_core::det_powf(
            i_abs / (k * ep_core::det_powf(area_mils2, 0.725)),
            1.0 / 0.44,
        )
    } else {
        0.0
    };
    let steady_temp_c = t_amb_c + delta_t_c;

    // Self-consistent hot resistance at steady_temp_c
    let r_hot_ohm =
        trace_dc_resistance_ohm(seg.length_m(), seg.width_mm * 1e-3, thick_m, steady_temp_c);
    let ir_drop_v = i_abs * r_hot_ohm;
    let power_w = i_abs * i_abs * r_hot_ohm;

    let thresholds = ep_thermal::verified_thresholds()
        .map_err(|e| format!("thermal threshold vault error: {e}"))?;
    let vault_flags = ep_thermal::evaluate_multidomain_thermal_flags(
        Some(steady_temp_c),
        &seg.id,
        Some(steady_temp_c),
        &seg.id,
        None,
        "none",
        None,
        "none",
        "TT",
    )?;

    let exceeds_tg_warning = steady_temp_c > stackup.tg_c;
    let thermal_delamination_fail =
        steady_temp_c >= thresholds.fr4_delamination_c || exceeds_tg_warning;

    let mut failure_codes = Vec::new();
    if exceeds_tg_warning {
        failure_codes.push("PCB_TRACE_THERMAL_DELAMINATION".to_string());
    }
    if steady_temp_c >= thresholds.fr4_delamination_c {
        failure_codes.push("FR4_VAULT_DELAMINATION_LIMIT".to_string());
    }
    if steady_temp_c >= thresholds.cu_melting_c {
        failure_codes.push("PCB_COPPER_FUSING".to_string());
    }

    Ok(TraceThermalReport {
        segment_id: seg.id.clone(),
        net: seg.net.clone(),
        current_rms_a: i_abs,
        r_hot_ohm,
        ir_drop_v,
        power_w,
        delta_t_c,
        steady_temp_c,
        exceeds_tg_warning,
        thermal_delamination_fail,
        failure_codes,
        vault_flags,
    })
}

// ============================================================================
// V3-062: 2D Finite-Volume Perforated Power Plane IR-Drop Solver (Sparse LU +
//         SPICE Netlist Export), Broadband AC Z_PDN(f) (1 kHz .. 2 GHz), and
//         Automated Minimum-BOM Decap Anti-Resonance Optimizer.
// ============================================================================

use crate::pours::PerforatedPlaneMesh;
use ep_circuit::sparse::{SparseLuFactor, SparseTripletBuilder};
use ep_circuit::Netlist;
use std::collections::VecDeque;
use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaneViaTap {
    pub plane_idx: usize,
    pub gx: usize,
    pub gy: usize,
    pub r_via_ohm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaneCurrentSink {
    pub name: String,
    pub plane_idx: usize,
    pub gx: usize,
    pub gy: usize,
    pub current_a: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaneVerticalViaLink {
    pub plane_a: usize,
    pub gx_a: usize,
    pub gy_a: usize,
    pub plane_b: usize,
    pub gx_b: usize,
    pub gy_b: usize,
    pub r_via_ohm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaneIrProblem {
    pub v_vrm_v: f64,
    pub planes: Vec<PerforatedPlaneMesh>,
    pub vrm_taps: Vec<PlaneViaTap>,
    pub sinks: Vec<PlaneCurrentSink>,
    pub inter_plane_vias: Vec<PlaneVerticalViaLink>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaneIrReport {
    pub v_vrm_v: f64,
    pub min_sink_voltage_v: f64,
    pub max_ir_drop_v: f64,
    pub total_source_current_a: f64,
    pub total_sink_current_a: f64,
    pub kcl_rel_err: f64,
    pub peak_current_density_a_per_mm2: f64,
    pub total_joule_loss_w: f64,
    pub energy_balance_rel_err: f64,
    pub max_via_power_w: f64,
    pub sink_voltages_v: Vec<(String, f64)>,
    pub active_cell_voltages_v: Vec<Vec<f64>>,
    pub cell_joule_w: Vec<Vec<f64>>,
}

struct PlaneEdge {
    u: usize,
    v: usize,
    g_s: f64,
    area_mm2: f64,
    is_via: bool,
    plane_u: Option<(usize, usize)>,
}

struct PlaneGraphData {
    n_nodes: usize,
    edges: Vec<PlaneEdge>,
    node_map: Vec<Vec<Option<usize>>>,
    sink_nodes: Vec<(usize, f64, String)>,
}

fn build_plane_graph(prob: &PlaneIrProblem) -> Result<PlaneGraphData, String> {
    if !prob.v_vrm_v.is_finite() || prob.v_vrm_v <= 0.0 {
        return Err("VRM supply voltage must be finite and > 0".into());
    }
    if prob.planes.is_empty() || prob.vrm_taps.is_empty() || prob.sinks.is_empty() {
        return Err("PDN plane problem requires >= 1 plane, >= 1 VRM tap, and >= 1 sink".into());
    }

    let mut node_map: Vec<Vec<Option<usize>>> = Vec::with_capacity(prob.planes.len());
    let mut n_nodes = 0usize;
    let mut edges = Vec::new();

    for (pi, plane) in prob.planes.iter().enumerate() {
        if plane.nx < 2
            || plane.ny < 2
            || !plane.dx_mm.is_finite()
            || plane.dx_mm <= 0.0
            || !plane.dy_mm.is_finite()
            || plane.dy_mm <= 0.0
            || !plane.copper_thickness_um.is_finite()
            || plane.copper_thickness_um <= 0.0
            || !plane.r_sheet_ohm_per_sq.is_finite()
            || plane.r_sheet_ohm_per_sq <= 0.0
            || plane.active_mask.len() != plane.nx * plane.ny
        {
            return Err(format!(
                "invalid perforated plane mesh dimensions on plane {pi}"
            ));
        }
        let mut pmap = vec![None; plane.nx * plane.ny];
        for idx in 0..(plane.nx * plane.ny) {
            if plane.active_mask[idx] {
                pmap[idx] = Some(n_nodes);
                n_nodes += 1;
            }
        }
        let t_mm = plane.copper_thickness_um * 1e-3;
        let g_x = (1.0 / plane.r_sheet_ohm_per_sq) * (plane.dy_mm / plane.dx_mm);
        let g_y = (1.0 / plane.r_sheet_ohm_per_sq) * (plane.dx_mm / plane.dy_mm);
        let ax = plane.dy_mm * t_mm;
        let ay = plane.dx_mm * t_mm;

        for gy in 0..plane.ny {
            for gx in 0..plane.nx {
                let idx = gy * plane.nx + gx;
                let Some(u) = pmap[idx] else { continue };
                if gx + 1 < plane.nx {
                    if let Some(v) = pmap[idx + 1] {
                        edges.push(PlaneEdge {
                            u,
                            v,
                            g_s: g_x,
                            area_mm2: ax,
                            is_via: false,
                            plane_u: Some((pi, idx)),
                        });
                    }
                }
                if gy + 1 < plane.ny {
                    if let Some(v) = pmap[idx + plane.nx] {
                        edges.push(PlaneEdge {
                            u,
                            v,
                            g_s: g_y,
                            area_mm2: ay,
                            is_via: false,
                            plane_u: Some((pi, idx)),
                        });
                    }
                }
            }
        }
        node_map.push(pmap);
    }

    for link in &prob.inter_plane_vias {
        if !link.r_via_ohm.is_finite() || link.r_via_ohm <= 0.0 {
            return Err("inter-plane via resistance must be finite and > 0".into());
        }
        let u = node_map
            .get(link.plane_a)
            .and_then(|m| {
                let p = &prob.planes[link.plane_a];
                if link.gx_a < p.nx && link.gy_a < p.ny {
                    m[link.gy_a * p.nx + link.gx_a]
                } else {
                    None
                }
            })
            .ok_or("inter-plane via terminal A lands on void or out-of-bounds cell")?;
        let v = node_map
            .get(link.plane_b)
            .and_then(|m| {
                let p = &prob.planes[link.plane_b];
                if link.gx_b < p.nx && link.gy_b < p.ny {
                    m[link.gy_b * p.nx + link.gx_b]
                } else {
                    None
                }
            })
            .ok_or("inter-plane via terminal B lands on void or out-of-bounds cell")?;
        edges.push(PlaneEdge {
            u,
            v,
            g_s: 1.0 / link.r_via_ohm,
            area_mm2: 0.05,
            is_via: true,
            plane_u: None,
        });
    }

    let mut sink_nodes = Vec::with_capacity(prob.sinks.len());
    for sk in &prob.sinks {
        if !sk.current_a.is_finite() || sk.current_a < 0.0 {
            return Err(format!(
                "sink '{}' has invalid current {}",
                sk.name, sk.current_a
            ));
        }
        let nid = node_map
            .get(sk.plane_idx)
            .and_then(|m| {
                let p = &prob.planes[sk.plane_idx];
                if sk.gx < p.nx && sk.gy < p.ny {
                    m[sk.gy * p.nx + sk.gx]
                } else {
                    None
                }
            })
            .ok_or_else(|| {
                format!(
                    "sink '{}' lands on perforated void or out-of-bounds cell",
                    sk.name
                )
            })?;
        sink_nodes.push((nid, sk.current_a, sk.name.clone()));
    }

    // Validate connectivity from VRM taps to every sink (fail closed on floating islands).
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n_nodes];
    for e in &edges {
        adj[e.u].push(e.v);
        adj[e.v].push(e.u);
    }
    let mut reachable = vec![false; n_nodes];
    let mut q = VecDeque::new();
    for tap in &prob.vrm_taps {
        if !tap.r_via_ohm.is_finite() || tap.r_via_ohm <= 0.0 {
            return Err("VRM tap via resistance must be finite and > 0".into());
        }
        let nid = node_map
            .get(tap.plane_idx)
            .and_then(|m| {
                let p = &prob.planes[tap.plane_idx];
                if tap.gx < p.nx && tap.gy < p.ny {
                    m[tap.gy * p.nx + tap.gx]
                } else {
                    None
                }
            })
            .ok_or("VRM tap lands on perforated void or out-of-bounds cell")?;
        if !reachable[nid] {
            reachable[nid] = true;
            q.push_back(nid);
        }
    }
    while let Some(u) = q.pop_front() {
        for &v in &adj[u] {
            if !reachable[v] {
                reachable[v] = true;
                q.push_back(v);
            }
        }
    }
    for (nid, _, name) in &sink_nodes {
        if !reachable[*nid] {
            return Err(format!(
                "sink '{name}' lies on a disconnected copper plane island"
            ));
        }
    }

    Ok(PlaneGraphData {
        n_nodes,
        edges,
        node_map,
        sink_nodes,
    })
}

/// Solve a multi-plane perforated finite-volume DC IR-drop problem using exact sparse LU
/// (`ep_circuit::sparse::SparseLuFactor`), guaranteeing KCL conservation `< 1e-9` and exact
/// Joule heating balance.
pub fn solve_plane_ir_drop(prob: &PlaneIrProblem) -> Result<PlaneIrReport, String> {
    let PlaneGraphData {
        n_nodes,
        edges,
        node_map,
        sink_nodes,
    } = build_plane_graph(prob)?;
    let mut tb = SparseTripletBuilder::with_capacity(n_nodes, edges.len() * 4 + n_nodes);
    let mut rhs = vec![0.0_f64; n_nodes];

    for e in &edges {
        tb.add(e.u, e.u, e.g_s);
        tb.add(e.v, e.v, e.g_s);
        tb.add(e.u, e.v, -e.g_s);
        tb.add(e.v, e.u, -e.g_s);
    }

    let mut tap_nodes = Vec::with_capacity(prob.vrm_taps.len());
    for tap in &prob.vrm_taps {
        let p = &prob.planes[tap.plane_idx];
        let nid = node_map[tap.plane_idx][tap.gy * p.nx + tap.gx].unwrap();
        let g = 1.0 / tap.r_via_ohm;
        tb.add(nid, nid, g);
        tap_nodes.push((nid, g));
    }

    // Solve directly in IR-drop coordinates `dv = v_vrm - v` (`G * dv = +i_sink`) to eliminate
    // catastrophic floating-point cancellation between `v_vrm` and small millivolt drops.
    let mut total_sink_i = 0.0_f64;
    for &(nid, cur, _) in &sink_nodes {
        rhs[nid] += cur;
        total_sink_i += cur;
    }

    // Small anchor conductance on any isolated copper shard without VRM/sink prevents singular matrix.
    let mut connected_to_vrm = vec![false; n_nodes];
    let mut q = VecDeque::new();
    for &(nid, _) in &tap_nodes {
        if !connected_to_vrm[nid] {
            connected_to_vrm[nid] = true;
            q.push_back(nid);
        }
    }
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n_nodes];
    for e in &edges {
        adj[e.u].push(e.v);
        adj[e.v].push(e.u);
    }
    while let Some(u) = q.pop_front() {
        for &v in &adj[u] {
            if !connected_to_vrm[v] {
                connected_to_vrm[v] = true;
                q.push_back(v);
            }
        }
    }
    for (nid, &conn) in connected_to_vrm.iter().enumerate() {
        if !conn {
            tb.add(nid, nid, 1.0);
        }
    }

    let mat = tb.to_csc();
    let lu = SparseLuFactor::factorize(&mat);
    let dv_vec = lu
        .solve_refined(&mat, &rhs, 4)
        .unwrap_or_else(|_| lu.solve(&rhs));
    if dv_vec.iter().any(|x| !x.is_finite()) {
        return Err("sparse LU solve produced non-finite PDN plane voltages".into());
    }
    let v: Vec<f64> = dv_vec.iter().map(|&d| prob.v_vrm_v - d).collect();

    let mut total_src_i = 0.0_f64;
    let mut total_joule_w = 0.0_f64;
    let mut max_via_power_w = 0.0_f64;
    for &(nid, g) in &tap_nodes {
        let i_tap = g * dv_vec[nid];
        total_src_i += i_tap;
        let pv = dv_vec[nid] * i_tap;
        total_joule_w += pv;
        max_via_power_w = max_via_power_w.max(pv);
    }

    let mut peak_j = 0.0_f64;
    let mut cell_joule_w: Vec<Vec<f64>> = prob
        .planes
        .iter()
        .map(|p| vec![0.0_f64; p.nx * p.ny])
        .collect();
    for e in &edges {
        let dv_e = dv_vec[e.v] - dv_vec[e.u];
        let i_edge = dv_e * e.g_s;
        let p_edge = dv_e * i_edge;
        total_joule_w += p_edge;
        if e.is_via {
            max_via_power_w = max_via_power_w.max(p_edge);
        } else {
            let j_mag = i_edge.abs() / e.area_mm2.max(1e-12);
            peak_j = peak_j.max(j_mag);
            if let Some((pi, cell_idx)) = e.plane_u {
                cell_joule_w[pi][cell_idx] += p_edge;
            }
        }
    }

    let mut sink_voltages_v = Vec::with_capacity(sink_nodes.len());
    let mut min_v = prob.v_vrm_v;
    let mut p_expected = 0.0_f64;
    for (nid, cur, name) in &sink_nodes {
        let vn = v[*nid];
        min_v = min_v.min(vn);
        p_expected += dv_vec[*nid] * cur;
        sink_voltages_v.push((name.clone(), vn));
    }

    let denom_i = total_sink_i.max(1e-12);
    let kcl_rel_err = (total_src_i - total_sink_i).abs() / denom_i;
    let energy_balance_rel_err = (total_joule_w - p_expected).abs() / p_expected.max(1e-12);

    let active_cell_voltages_v: Vec<Vec<f64>> = prob
        .planes
        .iter()
        .enumerate()
        .map(|(pi, p)| {
            node_map[pi]
                .iter()
                .map(|opt| opt.map_or(f64::NAN, |nid| v[nid]))
                .collect::<Vec<_>>()
                .into_iter()
                .take(p.nx * p.ny)
                .collect()
        })
        .collect();

    Ok(PlaneIrReport {
        v_vrm_v: prob.v_vrm_v,
        min_sink_voltage_v: min_v,
        max_ir_drop_v: (prob.v_vrm_v - min_v).max(0.0),
        total_source_current_a: total_src_i,
        total_sink_current_a: total_sink_i,
        kcl_rel_err,
        peak_current_density_a_per_mm2: peak_j,
        total_joule_loss_w: total_joule_w,
        energy_balance_rel_err,
        max_via_power_w,
        sink_voltages_v,
        active_cell_voltages_v,
        cell_joule_w,
    })
}

/// Export the exact identical perforated resistive plane network as an `ep_circuit::Netlist`
/// for independent full-SPICE DC mesh verification (`solve_dc_batch`).
pub fn export_plane_ir_spice_netlist(
    prob: &PlaneIrProblem,
) -> Result<(Netlist, Vec<String>), String> {
    let PlaneGraphData {
        n_nodes,
        edges,
        node_map,
        sink_nodes,
    } = build_plane_graph(prob)?;
    let mut names = Vec::with_capacity(n_nodes + 2);
    names.push("gnd".to_string());
    names.push("vrm".to_string());
    for i in 0..n_nodes {
        names.push(format!("n{i}"));
    }
    let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut nl = Netlist::new(&name_refs);
    nl.add_v_source("vrm", "gnd", prob.v_vrm_v, "V_VRM");
    for (ei, e) in edges.iter().enumerate() {
        let a = format!("n{}", e.u);
        let b = format!("n{}", e.v);
        nl.add_resistor(&a, &b, 1.0 / e.g_s, &format!("R_E{ei}"));
    }
    for (ti, tap) in prob.vrm_taps.iter().enumerate() {
        let p = &prob.planes[tap.plane_idx];
        let nid = node_map[tap.plane_idx][tap.gy * p.nx + tap.gx].unwrap();
        nl.add_resistor(
            "vrm",
            &format!("n{nid}"),
            tap.r_via_ohm,
            &format!("R_T{ti}"),
        );
    }
    let mut sink_node_names = Vec::with_capacity(sink_nodes.len());
    for (si, (nid, cur, name)) in sink_nodes.iter().enumerate() {
        let nn = format!("n{nid}");
        // In `ep-circuit` MNA residual (`F = I_leaving`), `add_i_source("gnd", nn, cur)` sinks `cur` out of `nn`.
        nl.add_i_source("gnd", &nn, *cur, &format!("I_{si}_{name}"));
        sink_node_names.push(nn);
    }
    Ok((nl, sink_node_names))
}

/// Discrete decoupling capacitor model with exact `(C, ESR, ESL, L_mount)` and BOM cost.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdnDecapCandidate {
    pub part_id: String,
    pub capacitance_f: f64,
    pub esr_ohm: f64,
    pub esl_h: f64,
    pub l_mount_h: f64,
    pub unit_cost: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdnAcConfig {
    pub vdd_v: f64,
    pub ripple_frac: f64,
    pub i_transient_a: f64,
    pub vrm_r_ohm: f64,
    pub vrm_l_h: f64,
    pub plane_cap_f: f64,
    pub plane_spread_l_h: f64,
    pub plane_tan_delta: f64,
    pub f_min_hz: f64,
    pub f_max_hz: f64,
    pub n_points: usize,
}

impl PdnAcConfig {
    pub fn z_target_ohm(&self) -> f64 {
        (self.vdd_v * self.ripple_frac) / self.i_transient_a.max(1e-12)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdnAcSweepReport {
    pub z_target_ohm: f64,
    pub freqs_hz: Vec<f64>,
    pub z_mag_ohm: Vec<f64>,
    pub max_z_ohm: f64,
    pub max_z_freq_hz: f64,
    pub anti_resonance_peaks: Vec<(f64, f64)>,
    pub meets_target: bool,
}

/// Closed-form parallel anti-resonance frequency between two capacitor branches `(C1, L1)` and `(C2, L2)`.
pub fn decap_anti_resonance_hz(c1_f: f64, l1_h: f64, c2_f: f64, l2_h: f64) -> Result<f64, String> {
    if c1_f <= 0.0 || c2_f <= 0.0 || l1_h < 0.0 || l2_h < 0.0 || (l1_h + l2_h) <= 0.0 {
        return Err("invalid capacitance or inductance for anti-resonance formula".into());
    }
    let l_loop = l1_h + l2_h;
    let c_eff = (c1_f * c2_f) / (c1_f + c2_f);
    Ok(1.0 / (2.0 * PI * (l_loop * c_eff).sqrt()))
}

fn eval_z_pdn_mag(cfg: &PdnAcConfig, decaps: &[PdnDecapCandidate], freq_hz: f64) -> f64 {
    let w = 2.0 * PI * freq_hz;
    let inv_c = |re: f64, im: f64| -> (f64, f64) {
        let d = (re * re + im * im).max(1e-30);
        (re / d, -im / d)
    };
    let (mut yr, mut yi) = inv_c(cfg.vrm_r_ohm.max(1e-6), w * cfg.vrm_l_h.max(0.0));
    if cfg.plane_cap_f > 0.0 {
        let r_loss = cfg.plane_tan_delta.max(0.0) / (w * cfg.plane_cap_f).max(1e-30);
        let (pr, pi) = inv_c(
            r_loss.max(1e-4),
            w * cfg.plane_spread_l_h.max(0.0) - 1.0 / (w * cfg.plane_cap_f),
        );
        yr += pr;
        yi += pi;
    }
    for d in decaps {
        let l_tot = d.esl_h.max(0.0) + d.l_mount_h.max(0.0);
        let (cr, ci) = inv_c(
            d.esr_ohm.max(1e-6),
            w * l_tot - 1.0 / (w * d.capacitance_f.max(1e-18)),
        );
        yr += cr;
        yi += ci;
    }
    1.0 / yr.hypot(yi).max(1e-18)
}

/// Evaluate broadband AC PDN impedance `|Z_PDN(f)|` across `[f_min_hz, f_max_hz]` (e.g. `1 kHz .. 2 GHz`).
pub fn analyze_pdn_ac_sweep(
    cfg: &PdnAcConfig,
    decaps: &[PdnDecapCandidate],
) -> Result<PdnAcSweepReport, String> {
    if !cfg.vdd_v.is_finite()
        || cfg.vdd_v <= 0.0
        || !cfg.ripple_frac.is_finite()
        || cfg.ripple_frac <= 0.0
        || !cfg.i_transient_a.is_finite()
        || cfg.i_transient_a <= 0.0
        || !cfg.f_min_hz.is_finite()
        || !cfg.f_max_hz.is_finite()
        || cfg.f_min_hz <= 0.0
        || cfg.f_max_hz <= cfg.f_min_hz
        || cfg.n_points < 8
    {
        return Err(
            "invalid AC PDN sweep config (vdd, ripple, current, and freq range must be > 0)".into(),
        );
    }
    let z_target = cfg.z_target_ohm();
    let l0 = cfg.f_min_hz.ln();
    let l1 = cfg.f_max_hz.ln();
    let mut freqs_hz = Vec::with_capacity(cfg.n_points);
    let mut z_mag_ohm = Vec::with_capacity(cfg.n_points);
    let mut max_z = 0.0_f64;
    let mut max_f = cfg.f_min_hz;

    for i in 0..cfg.n_points {
        let frac = (i as f64) / ((cfg.n_points - 1) as f64);
        let f = (l0 + frac * (l1 - l0)).exp();
        let zm = eval_z_pdn_mag(cfg, decaps, f);
        if zm > max_z {
            max_z = zm;
            max_f = f;
        }
        freqs_hz.push(f);
        z_mag_ohm.push(zm);
    }

    let mut peaks = Vec::new();
    for i in 1..(z_mag_ohm.len() - 1) {
        if z_mag_ohm[i] > z_mag_ohm[i - 1] && z_mag_ohm[i] > z_mag_ohm[i + 1] {
            peaks.push((freqs_hz[i], z_mag_ohm[i]));
        }
    }

    Ok(PdnAcSweepReport {
        z_target_ohm: z_target,
        freqs_hz,
        z_mag_ohm,
        max_z_ohm: max_z,
        max_z_freq_hz: max_f,
        anti_resonance_peaks: peaks,
        meets_target: max_z <= z_target,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdnOptimizationReport {
    pub baseline: PdnAcSweepReport,
    pub optimized: PdnAcSweepReport,
    pub selected_decaps: Vec<PdnDecapCandidate>,
    pub total_bom_count: usize,
    pub total_bom_cost: f64,
    pub converged_below_target: bool,
}

/// Automated minimum-BOM decoupling capacitor optimizer eliminating high-Q anti-resonance
/// spikes below `Z_target` across `[f_min_hz, f_max_hz]`, with greedy cost-effectiveness addition
/// followed by redundant-capacitor pruning.
pub fn optimize_pdn_decaps(
    cfg: &PdnAcConfig,
    initial_decaps: &[PdnDecapCandidate],
    catalog: &[PdnDecapCandidate],
    max_total_caps: usize,
) -> Result<PdnOptimizationReport, String> {
    if catalog.is_empty() || max_total_caps == 0 {
        return Err("decap optimizer requires non-empty catalog and max_total_caps >= 1".into());
    }
    let baseline = analyze_pdn_ac_sweep(cfg, initial_decaps)?;
    let z_target = cfg.z_target_ohm();
    let mut chosen = initial_decaps.to_vec();

    while chosen.len() < max_total_caps {
        let cur = analyze_pdn_ac_sweep(cfg, &chosen)?;
        if cur.meets_target {
            break;
        }
        // Score every catalog candidate by excess-area reduction per unit cost.
        let cur_excess: f64 = cur.z_mag_ohm.iter().map(|&z| (z - z_target).max(0.0)).sum();
        let cur_max = cur.max_z_ohm;
        let mut best_cand: Option<(f64, PdnDecapCandidate)> = None;

        for cand in catalog {
            chosen.push(cand.clone());
            let trial = analyze_pdn_ac_sweep(cfg, &chosen)?;
            chosen.pop();
            let tri_excess: f64 = trial
                .z_mag_ohm
                .iter()
                .map(|&z| (z - z_target).max(0.0))
                .sum();
            let drop_max = (cur_max - trial.max_z_ohm).max(0.0);
            let drop_exc = (cur_excess - tri_excess).max(0.0);
            let score = (drop_max * 10.0 + drop_exc) / cand.unit_cost.max(0.01);
            if score > 0.0 && best_cand.as_ref().is_none_or(|(bs, _)| score > *bs) {
                best_cand = Some((score, cand.clone()));
            }
        }
        let Some((_, pick)) = best_cand else {
            break;
        };
        chosen.push(pick);
    }

    // Redundant-decap pruning pass for minimum BOM count.
    let mut idx = 0usize;
    while idx < chosen.len() {
        let removed = chosen.remove(idx);
        let check = analyze_pdn_ac_sweep(cfg, &chosen)?;
        if check.meets_target {
            continue;
        }
        chosen.insert(idx, removed);
        idx += 1;
    }

    let optimized = analyze_pdn_ac_sweep(cfg, &chosen)?;
    let total_bom_cost: f64 = chosen.iter().map(|c| c.unit_cost).sum();
    Ok(PdnOptimizationReport {
        baseline,
        optimized: optimized.clone(),
        total_bom_count: chosen.len(),
        selected_decaps: chosen,
        total_bom_cost,
        converged_below_target: optimized.meets_target,
    })
}
