//! 2.5D copper trace R(T), Hammerstad-Jensen microstrip Z0/L/C, via parasitics,
//! parallel-segment crosstalk, and adaptive TransientCircuit stamping.

use crate::stackup::{PcbStackup, TraceSegment, Via};
use ep_circuit::{TransientCircuit, TransientError};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

pub const RHO_CU_20C: f64 = 1.68e-8; // Ohm*m
pub const ALPHA_CU_PER_K: f64 = 0.00393; // 1/K
pub const C0_M_PER_S: f64 = 299_792_458.0;
pub const MU0_H_PER_M: f64 = 4.0 * PI * 1e-7;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StampModel {
    LumpedCap,
    PiTransmissionLine,
    PowerRlGrid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceParasitics {
    pub segment_id: String,
    pub net: String,
    pub length_m: f64,
    pub r_dc_ohm: f64,
    pub r_ac_100mhz_ohm: f64,
    pub er_eff: f64,
    pub z0_ohm: f64,
    pub t_pd_s: f64,
    pub c_total_f: f64,
    pub l_total_h: f64,
    pub stamp_model: StampModel,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ViaParasitics {
    pub via_id: String,
    pub r_via_ohm: f64,
    pub l_via_h: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrosstalkPair {
    pub seg_a: String,
    pub seg_b: String,
    pub overlap_mm: f64,
    pub edge_spacing_mm: f64,
    pub c_mutual_f: f64,
    pub l_mutual_h: f64,
    pub kb_near_end: f64,
}

pub fn copper_resistivity(temp_c: f64) -> f64 {
    RHO_CU_20C * (1.0 + ALPHA_CU_PER_K * (temp_c - 20.0)).max(0.1)
}

pub fn trace_dc_resistance_ohm(length_m: f64, width_m: f64, thickness_m: f64, temp_c: f64) -> f64 {
    let rho = copper_resistivity(temp_c);
    rho * length_m / (width_m * thickness_m).max(1e-18)
}

pub fn skin_depth_m(freq_hz: f64, temp_c: f64) -> f64 {
    let rho = copper_resistivity(temp_c);
    (rho / (PI * freq_hz.max(1.0) * MU0_H_PER_M)).sqrt()
}

pub fn trace_ac_resistance_ohm(
    length_m: f64,
    width_m: f64,
    thickness_m: f64,
    freq_hz: f64,
    temp_c: f64,
) -> f64 {
    let r_dc = trace_dc_resistance_ohm(length_m, width_m, thickness_m, temp_c);
    let delta = skin_depth_m(freq_hz, temp_c);
    if delta >= 0.5 * thickness_m {
        r_dc
    } else {
        let ratio = thickness_m / (2.0 * delta);
        r_dc * (1.0 + 0.5 * (ratio - 1.0))
    }
}

/// Hammerstad-Jensen microstrip characteristic impedance & effective permittivity.
pub fn microstrip_hammerstad_jensen(width_m: f64, height_m: f64, er: f64) -> (f64, f64) {
    let u: f64 = (width_m / height_m.max(1e-9)).max(1e-4);
    let er_eff: f64 = 0.5 * (er + 1.0) + 0.5 * (er - 1.0) / (1.0 + 12.0 / u).sqrt();
    let sqrt_er: f64 = er_eff.sqrt();
    let z0: f64 = if u < 1.0 {
        (60.0 / sqrt_er) * ep_core::det_ln(8.0 / u + 0.25 * u)
    } else {
        (120.0 * PI) / (sqrt_er * (u + 1.393 + 0.667 * ep_core::det_ln(u + 1.444)))
    };
    (er_eff, z0)
}

/// Extract full distributed R, L, C parasitics and select the adaptive stamping rule.
pub fn extract_trace_parasitics(
    seg: &TraceSegment,
    stackup: &PcbStackup,
    temp_c: f64,
    signal_rise_time_s: f64,
) -> TraceParasitics {
    let length_m = seg.length_m();
    let width_m = (seg.width_mm * 1e-3).max(1e-6);
    let thick_m = stackup.copper_thickness_m(seg.layer);
    let h_m = stackup.outer_dielectric_h_mm * 1e-3;

    let r_dc_ohm = trace_dc_resistance_ohm(length_m, width_m, thick_m, temp_c);
    let r_ac_100mhz_ohm = trace_ac_resistance_ohm(length_m, width_m, thick_m, 100e6, temp_c);
    let (er_eff, z0_ohm) = microstrip_hammerstad_jensen(width_m, h_m, stackup.er);

    let t_pd_s: f64 = length_m * er_eff.sqrt() / C0_M_PER_S;
    let c_total_f = t_pd_s / z0_ohm.max(1e-3);
    let l_total_h = z0_ohm * t_pd_s;

    let stamp_model = if seg.is_power_net {
        StampModel::PowerRlGrid
    } else if r_dc_ohm > 0.05 || signal_rise_time_s < 5.0 * t_pd_s {
        StampModel::PiTransmissionLine
    } else {
        StampModel::LumpedCap
    };

    TraceParasitics {
        segment_id: seg.id.clone(),
        net: seg.net.clone(),
        length_m,
        r_dc_ohm,
        r_ac_100mhz_ohm,
        er_eff,
        z0_ohm,
        t_pd_s,
        c_total_f,
        l_total_h,
        stamp_model,
    }
}

/// Compute via barrel DC resistance and closed-form cylindrical inductance.
pub fn extract_via_parasitics(via: &Via, stackup: &PcbStackup, temp_c: f64) -> ViaParasitics {
    let h_m: f64 = (stackup.board_thickness_mm * 1e-3).max(1e-6);
    let d_m: f64 = (via.drill_mm * 1e-3).max(1e-6);
    let t_pl: f64 = (stackup.via_plating_um * 1e-6).min(0.45 * d_m);
    let area_m2 = PI * (d_m * t_pl - t_pl * t_pl).max(1e-18);
    let r_via_ohm = copper_resistivity(temp_c) * h_m / area_m2;
    let ratio: f64 = (4.0 * h_m / d_m).max(1.1);
    let l_via_h = (MU0_H_PER_M * h_m / (2.0 * PI)) * (ep_core::det_ln(ratio) + 1.0);
    ViaParasitics {
        via_id: via.id.clone(),
        r_via_ohm,
        l_via_h,
    }
}

/// Detect parallel same-layer coupling pairs with edge spacing s < 3*w and estimate C_m, L_m.
pub fn extract_parallel_crosstalk(
    segments: &[TraceSegment],
    stackup: &PcbStackup,
) -> Vec<CrosstalkPair> {
    let mut pairs = Vec::new();
    let h_mm = stackup.outer_dielectric_h_mm.max(0.05);

    for i in 0..segments.len() {
        for j in (i + 1)..segments.len() {
            let a = &segments[i];
            let b = &segments[j];
            if a.layer != b.layer || a.net == b.net {
                continue;
            }
            let (ax, ay) = (a.x2_mm - a.x1_mm, a.y2_mm - a.y1_mm);
            let (bx, by) = (b.x2_mm - b.x1_mm, b.y2_mm - b.y1_mm);
            let la: f64 = (ax * ax + ay * ay).sqrt();
            let lb: f64 = (bx * bx + by * by).sqrt();
            if la < 1e-6 || lb < 1e-6 {
                continue;
            }
            let cos_theta = ((ax * bx + ay * by) / (la * lb)).abs();
            if cos_theta < 0.99 {
                continue; // only nearly parallel runs
            }

            // Unit direction along A
            let (ux, uy) = (ax / la, ay / la);
            let b1_proj = (b.x1_mm - a.x1_mm) * ux + (b.y1_mm - a.y1_mm) * uy;
            let b2_proj = (b.x2_mm - a.x1_mm) * ux + (b.y2_mm - a.y1_mm) * uy;
            let (b_lo, b_hi) = if b1_proj <= b2_proj {
                (b1_proj, b2_proj)
            } else {
                (b2_proj, b1_proj)
            };
            let overlap_mm = (la.min(b_hi) - 0.0_f64.max(b_lo)).max(0.0);
            if overlap_mm < 0.1 {
                continue;
            }

            // Perpendicular center-to-center distance
            let perp = ((b.x1_mm - a.x1_mm) * (-uy) + (b.y1_mm - a.y1_mm) * ux).abs();
            let edge_spacing_mm = (perp - 0.5 * (a.width_mm + b.width_mm)).max(1e-4);
            let w_avg = 0.5 * (a.width_mm + b.width_mm);
            if edge_spacing_mm >= 3.0 * w_avg {
                continue;
            }

            // Standard microstrip coupling factor k ~ 1 / (1 + (s/h)^2)
            let sh = edge_spacing_mm / h_mm;
            let coupling = 1.0 / (1.0 + sh * sh);
            let p_a = extract_trace_parasitics(a, stackup, 25.0, 1e-9);
            let frac = (overlap_mm / a.length_mm().max(1e-6)).clamp(0.0, 1.0);
            let c_mutual_f = p_a.c_total_f * frac * 0.5 * coupling;
            let l_mutual_h = p_a.l_total_h * frac * 0.5 * coupling;
            let kb_near_end = 0.25 * coupling;

            pairs.push(CrosstalkPair {
                seg_a: a.id.clone(),
                seg_b: b.id.clone(),
                overlap_mm,
                edge_spacing_mm,
                c_mutual_f,
                l_mutual_h,
                kb_near_end,
            });
        }
    }
    pairs
}

/// Stamp an extracted trace segment into an `ep_circuit::TransientCircuit` using its adaptive model.
/// For `PiTransmissionLine`, stamps C/2 at `near_node`, series (R, L) to `far_node`, and C/2 at `far_node`.
pub fn stamp_trace_into_transient(
    tc: &mut TransientCircuit,
    near_node: &str,
    far_node: &str,
    gnd_node: &str,
    p: &TraceParasitics,
) -> Result<(), TransientError> {
    match p.stamp_model {
        StampModel::LumpedCap => {
            tc.netlist.add_resistor(
                near_node,
                far_node,
                p.r_dc_ohm.max(1e-4),
                &format!("R_{}", p.segment_id),
            );
            if p.c_total_f > 0.0 {
                tc.add_capacitor(
                    far_node,
                    gnd_node,
                    p.c_total_f,
                    Some(0.0),
                    &format!("C_{}", p.segment_id),
                )?;
            }
        }
        StampModel::PiTransmissionLine | StampModel::PowerRlGrid => {
            let c_half = (0.5 * p.c_total_f).max(1e-15);
            tc.add_capacitor(
                near_node,
                gnd_node,
                c_half,
                Some(0.0),
                &format!("C1_{}", p.segment_id),
            )?;
            tc.add_capacitor(
                far_node,
                gnd_node,
                c_half,
                Some(0.0),
                &format!("C2_{}", p.segment_id),
            )?;
            tc.add_inductor(
                near_node,
                far_node,
                p.l_total_h.max(1e-12),
                p.r_dc_ohm.max(1e-4),
                Some(0.0),
                &format!("L_{}", p.segment_id),
            )?;
        }
    }
    Ok(())
}
