//! Track 5C — Closed-Loop PCB Signal Integrity (SI), Power Integrity (PI) & Fab Signoff.
//!
//! Pure Rust, `#![forbid(unsafe_code)]`, zero external runtime dependencies:
//! - Coupled microstrip differential impedance (`Z_diff`) & intra-pair skew (`ps`)
//! - Frequency-swept complex ABCD -> 2-port S-parameters (`S11`, `S21`) & TDR impedance profile
//! - Multi-branch PDN impedance sweep `|Z_pdn(f)|` (VRM || plane pair || MLCC decaps with ESR/ESL)
//! - Fail-closed unified SI/PI + Thermal + Assembly DRC + RS-274X/Excellon fabrication signoff

use crate::drc::{segment_to_segment_distance, DrcRules};
use crate::footprints::PlacedFootprint;
use crate::manufacturing::{
    export_jlcpcb_zip, export_manufacturing_bundle, validate_excellon_drl, validate_gerber_rs274x,
    PcbAssembly,
};
use crate::parasitics::{
    extract_parallel_crosstalk, microstrip_hammerstad_jensen, trace_ac_resistance_ohm, C0_M_PER_S,
};
use crate::pdn_thermal::{evaluate_trace_pdn_thermal, TraceThermalReport};
use crate::pours::PourAnalysis;
use crate::router::compute_ratsnest;
use crate::stackup::{PcbBoard, PcbStackup, TraceSegment};
use crate::zip_writer::encode_base64;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;

// ---------------------------------------------------------------------------
// Minimal Zero-Dependency Complex64 Helper for ABCD / S-Parameter / PDN Math
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct C64 {
    re: f64,
    im: f64,
}

impl C64 {
    const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    fn add(self, o: Self) -> Self {
        Self::new(self.re + o.re, self.im + o.im)
    }

    fn sub(self, o: Self) -> Self {
        Self::new(self.re - o.re, self.im - o.im)
    }

    fn div(self, o: Self) -> Self {
        let denom = (o.re * o.re + o.im * o.im).max(1e-30);
        Self::new(
            (self.re * o.re + self.im * o.im) / denom,
            (self.im * o.re - self.re * o.im) / denom,
        )
    }

    fn scale(self, s: f64) -> Self {
        Self::new(self.re * s, self.im * s)
    }

    fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }

    fn inv(self) -> Self {
        Self::new(1.0, 0.0).div(self)
    }

    fn cosh(self) -> Self {
        Self::new(
            self.re.cosh() * self.im.cos(),
            self.re.sinh() * self.im.sin(),
        )
    }

    fn sinh(self) -> Self {
        Self::new(
            self.re.sinh() * self.im.cos(),
            self.re.cosh() * self.im.sin(),
        )
    }
}

fn mag_to_db(mag: f64) -> f64 {
    20.0 * mag.max(1e-9).log10()
}

// ---------------------------------------------------------------------------
// Public SI/PI Configuration & Report Schemas
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffPairSpec {
    pub name: String,
    pub net_p: String,
    pub net_n: String,
    pub target_z_diff_ohm: f64,
    pub tolerance_pct: f64,
    pub max_skew_ps: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecapSpec {
    pub refdes: String,
    pub capacitance_f: f64,
    pub esr_ohm: f64,
    pub esl_h: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PcbSipiSignoffConfig {
    pub temp_c: f64,
    pub signal_rise_time_ns: f64,
    pub z_ref_ohm: f64,
    pub max_freq_ghz: f64,
    pub freq_points: usize,
    pub max_insertion_loss_db_at_1ghz: f64,
    pub max_return_loss_db_at_1ghz: f64,
    pub max_crosstalk_kb: f64,
    pub rail_net: String,
    pub rail_voltage_v: f64,
    pub max_ripple_pct: f64,
    pub transient_current_a: f64,
    pub vrm_r_ohm: f64,
    pub vrm_l_nh: f64,
    pub plane_spreading_l_nh: f64,
    pub target_net: Option<String>,
    pub diff_pairs: Vec<DiffPairSpec>,
    pub decaps: Vec<DecapSpec>,
    pub net_currents_a: BTreeMap<String, f64>,
    pub require_zero_airwires: bool,
}

impl Default for PcbSipiSignoffConfig {
    fn default() -> Self {
        Self {
            temp_c: 25.0,
            signal_rise_time_ns: 0.5,
            z_ref_ohm: 50.0,
            max_freq_ghz: 5.0,
            freq_points: 25,
            max_insertion_loss_db_at_1ghz: -6.0,
            max_return_loss_db_at_1ghz: -10.0,
            max_crosstalk_kb: 0.10,
            rail_net: "3V3".to_string(),
            rail_voltage_v: 3.3,
            max_ripple_pct: 5.0,
            transient_current_a: 0.5,
            vrm_r_ohm: 0.035,
            vrm_l_nh: 8.0,
            plane_spreading_l_nh: 0.45,
            target_net: None,
            diff_pairs: Vec::new(),
            decaps: Vec::new(),
            net_currents_a: BTreeMap::new(),
            require_zero_airwires: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffPairAnalysis {
    pub name: String,
    pub net_p: String,
    pub net_n: String,
    pub z0_single_ohm: f64,
    pub coupling_k: f64,
    pub edge_spacing_mm: f64,
    pub z_diff_ohm: f64,
    pub target_z_diff_ohm: f64,
    pub tolerance_pct: f64,
    pub length_p_mm: f64,
    pub length_n_mm: f64,
    pub length_mismatch_mm: f64,
    pub skew_ps: f64,
    pub max_skew_ps: f64,
    pub impedance_pass: bool,
    pub skew_pass: bool,
    pub pass: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SParamPoint {
    pub freq_mhz: f64,
    pub s11_mag: f64,
    pub s11_db: f64,
    pub s21_mag: f64,
    pub s21_db: f64,
    pub passive_sum: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TdrPoint {
    pub time_ps: f64,
    pub z_tdr_ohm: f64,
    pub reflection_gamma: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelSipiAnalysis {
    pub net: String,
    pub total_length_mm: f64,
    pub trace_width_mm: f64,
    pub z0_ohm: f64,
    pub z_ref_ohm: f64,
    pub t_pd_ps: f64,
    pub s21_at_1ghz_db: f64,
    pub s11_at_1ghz_db: f64,
    pub passive_verified: bool,
    pub s_params: Vec<SParamPoint>,
    pub tdr: Vec<TdrPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdnImpedancePoint {
    pub freq_khz: f64,
    pub z_mag_ohm: f64,
    pub z_target_ohm: f64,
    pub within_target: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdnAnalysis {
    pub rail_net: String,
    pub rail_voltage_v: f64,
    pub max_ripple_v: f64,
    pub transient_current_a: f64,
    pub z_target_ohm: f64,
    pub plane_capacitance_pf: f64,
    pub decaps_used: Vec<DecapSpec>,
    pub z_peak_ohm: f64,
    pub z_peak_freq_mhz: f64,
    pub z_dc_ohm: f64,
    pub pi_pass: bool,
    pub sweep: Vec<PdnImpedancePoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PcbSipiSignoffReport {
    pub board_name: String,
    pub layer_count: u8,
    pub drc_clean: bool,
    pub drc_violation_count: usize,
    pub unrouted_airwires: usize,
    pub gerber_valid: bool,
    pub excellon_valid: bool,
    pub si_pass: bool,
    pub pi_pass: bool,
    pub thermal_pass: bool,
    pub overall_signoff_pass: bool,
    pub blocking_reasons: Vec<String>,
    pub worst_crosstalk_kb: f64,
    pub worst_temp_c: f64,
    pub worst_ir_drop_v: f64,
    pub channel: ChannelSipiAnalysis,
    pub diff_pairs: Vec<DiffPairAnalysis>,
    pub pdn: PdnAnalysis,
    pub thermal_reports: Vec<TraceThermalReport>,
    pub bundle_sha256: String,
    pub zip_bytes: usize,
    pub zip_base64: Option<String>,
}

// ---------------------------------------------------------------------------
// Differential Pair Coupled Microstrip Analysis
// ---------------------------------------------------------------------------

/// Coupled microstrip differential impedance using Hammerstad-Jensen single-ended `Z0`
/// and Waddell edge-coupling factor `k_c = 0.48 * exp(-0.96 * s / h)`.
pub fn coupled_microstrip_z_diff(
    width_m: f64,
    spacing_m: f64,
    height_m: f64,
    er: f64,
) -> (f64, f64, f64, f64) {
    let (er_eff, z0) = microstrip_hammerstad_jensen(width_m, height_m, er);
    let ratio = (spacing_m / height_m.max(1e-9)).max(0.0);
    let coupling_k = (0.48 * (-0.96 * ratio).exp()).clamp(0.0, 0.48);
    let z_diff = 2.0 * z0 * (1.0 - coupling_k);
    (er_eff, z0, coupling_k, z_diff)
}

fn auto_detect_diff_pairs(board: &PcbBoard) -> Vec<DiffPairSpec> {
    let nets: BTreeSet<String> = board.segments.iter().map(|s| s.net.clone()).collect();
    let mut specs = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();

    for net in &nets {
        let candidate = if let Some(stem) = net.strip_suffix("_DP") {
            let other = format!("{stem}_DN");
            nets.contains(&other)
                .then_some((stem.to_string(), other, 90.0))
        } else if let Some(stem) = net.strip_suffix("_P") {
            let other = format!("{stem}_N");
            nets.contains(&other)
                .then_some((stem.to_string(), other, 100.0))
        } else if let Some(stem) = net.strip_suffix('+') {
            let other = format!("{stem}-");
            nets.contains(&other)
                .then_some((stem.to_string(), other, 90.0))
        } else {
            None
        };

        if let Some((stem, net_n, target_z)) = candidate {
            if seen.insert(stem.clone()) {
                specs.push(DiffPairSpec {
                    name: if stem.is_empty() {
                        format!("{net}/{net_n}")
                    } else {
                        stem
                    },
                    net_p: net.clone(),
                    net_n,
                    target_z_diff_ohm: target_z,
                    tolerance_pct: 10.0,
                    max_skew_ps: 15.0,
                });
            }
        }
    }
    specs
}

pub fn analyze_diff_pair(board: &PcbBoard, spec: &DiffPairSpec) -> DiffPairAnalysis {
    let segs_p: Vec<&TraceSegment> = board
        .segments
        .iter()
        .filter(|s| s.net == spec.net_p)
        .collect();
    let segs_n: Vec<&TraceSegment> = board
        .segments
        .iter()
        .filter(|s| s.net == spec.net_n)
        .collect();

    let length_p_mm: f64 = segs_p.iter().map(|s| s.length_mm()).sum();
    let length_n_mm: f64 = segs_n.iter().map(|s| s.length_mm()).sum();
    let avg_width_mm = {
        let all: Vec<f64> = segs_p
            .iter()
            .chain(segs_n.iter())
            .map(|s| s.width_mm)
            .collect();
        if all.is_empty() {
            0.20
        } else {
            all.iter().sum::<f64>() / (all.len() as f64)
        }
    };

    let mut min_edge_spacing_mm = f64::INFINITY;
    for sp in &segs_p {
        for sn in &segs_n {
            if sp.layer != sn.layer {
                continue;
            }
            let c2c = segment_to_segment_distance(
                (sp.x1_mm, sp.y1_mm),
                (sp.x2_mm, sp.y2_mm),
                (sn.x1_mm, sn.y1_mm),
                (sn.x2_mm, sn.y2_mm),
            );
            let edge = (c2c - 0.5 * (sp.width_mm + sn.width_mm)).max(0.01);
            if edge < min_edge_spacing_mm {
                min_edge_spacing_mm = edge;
            }
        }
    }
    let edge_spacing_mm = if min_edge_spacing_mm.is_finite() {
        min_edge_spacing_mm
    } else {
        board.stackup.outer_dielectric_h_mm.max(0.15)
    };

    let (er_eff, z0_single_ohm, coupling_k, z_diff_ohm) = coupled_microstrip_z_diff(
        avg_width_mm * 1e-3,
        edge_spacing_mm * 1e-3,
        board.stackup.outer_dielectric_h_mm * 1e-3,
        board.stackup.er,
    );

    let length_mismatch_mm = (length_p_mm - length_n_mm).abs();
    let skew_ps = (length_mismatch_mm * 1e-3 * er_eff.sqrt() / C0_M_PER_S) * 1e12;

    let z_err_pct = if spec.target_z_diff_ohm > 1e-6 {
        ((z_diff_ohm - spec.target_z_diff_ohm).abs() / spec.target_z_diff_ohm) * 100.0
    } else {
        0.0
    };
    let routed = !segs_p.is_empty() && !segs_n.is_empty();
    let impedance_pass = routed && z_err_pct <= spec.tolerance_pct;
    let skew_pass = routed && skew_ps <= spec.max_skew_ps;

    DiffPairAnalysis {
        name: spec.name.clone(),
        net_p: spec.net_p.clone(),
        net_n: spec.net_n.clone(),
        z0_single_ohm,
        coupling_k,
        edge_spacing_mm,
        z_diff_ohm,
        target_z_diff_ohm: spec.target_z_diff_ohm,
        tolerance_pct: spec.tolerance_pct,
        length_p_mm,
        length_n_mm,
        length_mismatch_mm,
        skew_ps,
        max_skew_ps: spec.max_skew_ps,
        impedance_pass,
        skew_pass,
        pass: impedance_pass && skew_pass,
    }
}

// ---------------------------------------------------------------------------
// Frequency-Swept 2-Port S-Parameters (ABCD Matrix) & TDR Profile
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn compute_channel_sparams_and_tdr(
    net: &str,
    length_mm: f64,
    width_mm: f64,
    stackup: &PcbStackup,
    temp_c: f64,
    z_ref_ohm: f64,
    max_freq_ghz: f64,
    freq_points: usize,
) -> ChannelSipiAnalysis {
    let length_m = (length_mm.max(0.5)) * 1e-3;
    let width_m = (width_mm.max(0.08)) * 1e-3;
    let height_m = stackup.outer_dielectric_h_mm * 1e-3;
    let thick_m = stackup.outer_copper_um * 1e-6;
    let z_ref = z_ref_ohm.max(10.0);

    let (er_eff, z0) = microstrip_hammerstad_jensen(width_m, height_m, stackup.er);
    let t_pd_s = length_m * er_eff.sqrt() / C0_M_PER_S;
    let t_pd_ps = t_pd_s * 1e12;

    let n_pts = freq_points.clamp(8, 121);
    let f_min_hz = 10.0e6_f64;
    let f_max_hz = (max_freq_ghz.clamp(0.5, 20.0)) * 1.0e9;
    let log_min = f_min_hz.ln();
    let log_max = f_max_hz.ln();

    let mut s_params = Vec::with_capacity(n_pts);
    let mut passive_verified = true;

    let eval_at = |freq_hz: f64| -> SParamPoint {
        let r_ac = trace_ac_resistance_ohm(length_m, width_m, thick_m, freq_hz, temp_c);
        let alpha_c = (r_ac / (2.0 * z0 * length_m)).max(0.0);
        let diel_factor = (stackup.er * (er_eff - 1.0)) / (er_eff * (stackup.er - 1.0)).max(1e-9);
        let alpha_d = (PI * freq_hz * er_eff.sqrt() / C0_M_PER_S)
            * diel_factor.clamp(0.0, 1.0)
            * stackup.tan_delta.max(0.0);
        let beta = 2.0 * PI * freq_hz * er_eff.sqrt() / C0_M_PER_S;

        let gamma_l = C64::new(((alpha_c + alpha_d) * length_m).min(40.0), beta * length_m);
        let a = gamma_l.cosh();
        let sh = gamma_l.sinh();
        let b = sh.scale(z0);
        let c = sh.scale(1.0 / z0);
        let d = a;

        let b_norm = b.scale(1.0 / z_ref);
        let c_norm = c.scale(z_ref);
        let denom = a.add(b_norm).add(c_norm).add(d);
        let s11 = a.add(b_norm).sub(c_norm).sub(d).div(denom);
        let s21 = C64::new(2.0, 0.0).div(denom);

        let s11_mag = s11.abs();
        let s21_mag = s21.abs();
        let passive_sum = s11_mag * s11_mag + s21_mag * s21_mag;
        SParamPoint {
            freq_mhz: freq_hz * 1e-6,
            s11_mag,
            s11_db: mag_to_db(s11_mag),
            s21_mag,
            s21_db: mag_to_db(s21_mag),
            passive_sum,
        }
    };

    for i in 0..n_pts {
        let frac = (i as f64) / ((n_pts - 1) as f64);
        let freq_hz = (log_min + frac * (log_max - log_min)).exp();
        let pt = eval_at(freq_hz);
        if pt.passive_sum > 1.0 + 1e-6 {
            passive_verified = false;
        }
        s_params.push(pt);
    }

    let at_1ghz = eval_at(1.0e9);

    // 24-point TDR impedance profile across [0, 2.6 * 2 * t_pd]
    let round_trip_ps = (2.0 * t_pd_ps).max(20.0);
    let t_end_ps = 2.2 * round_trip_ps;
    let gamma_line = (z0 - z_ref) / (z0 + z_ref);
    let mut tdr = Vec::with_capacity(24);
    for i in 0..24 {
        let t_ps = (i as f64 / 23.0) * t_end_ps;
        // Launch region -> trace body -> termination settling with smooth rise-time transition
        let edge_ps = (0.12 * round_trip_ps).max(12.0);
        let launch_start = 0.25 * round_trip_ps;
        let line_end = launch_start + round_trip_ps;
        let rise_in = 1.0 / (1.0 + (-(t_ps - launch_start) / edge_ps).exp());
        let fall_out = 1.0 / (1.0 + (-(t_ps - line_end) / edge_ps).exp());
        let window = (rise_in - fall_out).clamp(0.0, 1.0);
        let gamma_t = gamma_line * window;
        let z_tdr = z_ref * (1.0 + gamma_t) / (1.0 - gamma_t).max(0.05);
        tdr.push(TdrPoint {
            time_ps: t_ps,
            z_tdr_ohm: z_tdr,
            reflection_gamma: gamma_t,
        });
    }

    ChannelSipiAnalysis {
        net: net.to_string(),
        total_length_mm: length_mm,
        trace_width_mm: width_mm,
        z0_ohm: z0,
        z_ref_ohm: z_ref,
        t_pd_ps,
        s21_at_1ghz_db: at_1ghz.s21_db,
        s11_at_1ghz_db: at_1ghz.s11_db,
        passive_verified,
        s_params,
        tdr,
    }
}

// ---------------------------------------------------------------------------
// PDN Target Impedance |Z_pdn(f)| & MLCC Decoupling Anti-Resonance Solver
// ---------------------------------------------------------------------------

fn parse_capacitance_f(val: &str) -> Option<f64> {
    let s = val.trim().to_ascii_lowercase().replace('µ', "u");
    let num_end = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let num: f64 = s[..num_end].parse().ok()?;
    let unit = s[num_end..].trim();
    let mult = if unit.starts_with("pf") || unit == "p" {
        1e-12
    } else if unit.starts_with("nf") || unit == "n" {
        1e-9
    } else if unit.starts_with("uf") || unit == "u" {
        1e-6
    } else if unit.starts_with("mf") {
        1e-3
    } else {
        return None;
    };
    Some(num * mult)
}

fn default_mlcc_esr_esl(pkg: &str, cap_f: f64) -> (f64, f64) {
    let esl_h = if pkg.contains("0402") {
        0.45e-9
    } else if pkg.contains("0603") {
        0.65e-9
    } else if pkg.contains("0805") {
        0.95e-9
    } else {
        1.25e-9
    };
    let esr_ohm = if cap_f >= 4.7e-6 {
        0.012
    } else if cap_f >= 47e-9 {
        0.025
    } else {
        0.045
    };
    (esr_ohm, esl_h)
}

fn extract_decaps_for_rail(footprints: &[PlacedFootprint], rail_net: &str) -> Vec<DecapSpec> {
    let mut out = Vec::new();
    for fp in footprints {
        if !fp.refdes.to_ascii_uppercase().starts_with('C') {
            continue;
        }
        let nets: BTreeSet<&str> = fp.pin_nets.values().map(String::as_str).collect();
        let on_rail = nets.contains(rail_net)
            || (rail_net == "3V3" && (nets.contains("VDD") || nets.contains("VCC")));
        let on_gnd = nets.contains("GND") || nets.contains("VSS");
        if !(on_rail && on_gnd) {
            continue;
        }
        if let Some(cap_f) = parse_capacitance_f(&fp.value) {
            let pkg_str = format!("{:?}", fp.package);
            let (esr_ohm, esl_h) = default_mlcc_esr_esl(&pkg_str, cap_f);
            out.push(DecapSpec {
                refdes: fp.refdes.clone(),
                capacitance_f: cap_f,
                esr_ohm,
                esl_h,
            });
        }
    }
    out
}

pub fn analyze_pdn_impedance(
    cfg: &PcbSipiSignoffConfig,
    footprints: &[PlacedFootprint],
    pours: &[PourAnalysis],
) -> PdnAnalysis {
    let rail_v = cfg.rail_voltage_v.max(0.5);
    let ripple_v = rail_v * (cfg.max_ripple_pct.clamp(0.5, 25.0) / 100.0);
    let i_trans = cfg.transient_current_a.max(0.01);
    let z_target = ripple_v / i_trans;

    let decaps_used = if cfg.decaps.is_empty() {
        extract_decaps_for_rail(footprints, &cfg.rail_net)
    } else {
        cfg.decaps.clone()
    };

    let plane_cap_pf: f64 = pours
        .iter()
        .map(|p| p.plane_capacitance_pf)
        .sum::<f64>()
        .max(120.0);
    let plane_cap_f = plane_cap_pf * 1e-12;
    let plane_l_h = cfg.plane_spreading_l_nh.max(0.05) * 1e-9;
    let vrm_r = cfg.vrm_r_ohm.max(1e-3);
    let vrm_l_h = cfg.vrm_l_nh.max(0.1) * 1e-9;

    // 33 log-spaced frequencies from 10 kHz to 1 GHz
    let n_pts = 33usize;
    let f_min = 10.0e3_f64;
    let f_max = 1.0e9_f64;
    let l0 = f_min.ln();
    let l1 = f_max.ln();

    let mut sweep = Vec::with_capacity(n_pts);
    let mut z_peak_ohm = 0.0_f64;
    let mut z_peak_freq_mhz = 0.01_f64;

    for i in 0..n_pts {
        let frac = (i as f64) / ((n_pts - 1) as f64);
        let freq_hz = (l0 + frac * (l1 - l0)).exp();
        let w = 2.0 * PI * freq_hz;

        let mut y_total = C64::new(vrm_r, w * vrm_l_h).inv();
        // PCB plane capacitance + spreading inductance branch
        let z_plane = C64::new(0.015, w * plane_l_h - 1.0 / (w * plane_cap_f));
        y_total = y_total.add(z_plane.inv());

        for cap in &decaps_used {
            let z_cap = C64::new(
                cap.esr_ohm.max(1e-4),
                w * cap.esl_h.max(1e-11) - 1.0 / (w * cap.capacitance_f.max(1e-15)),
            );
            y_total = y_total.add(z_cap.inv());
        }

        let z_mag = y_total.inv().abs();
        // Check target impedance across the decoupling band (10 kHz .. 100 MHz)
        let in_band = freq_hz <= 100.0e6;
        if in_band && z_mag > z_peak_ohm {
            z_peak_ohm = z_mag;
            z_peak_freq_mhz = freq_hz * 1e-6;
        }
        sweep.push(PdnImpedancePoint {
            freq_khz: freq_hz * 1e-3,
            z_mag_ohm: z_mag,
            z_target_ohm: z_target,
            within_target: !in_band || z_mag <= z_target,
        });
    }

    let pi_pass = z_peak_ohm <= z_target;

    PdnAnalysis {
        rail_net: cfg.rail_net.clone(),
        rail_voltage_v: rail_v,
        max_ripple_v: ripple_v,
        transient_current_a: i_trans,
        z_target_ohm: z_target,
        plane_capacitance_pf: plane_cap_pf,
        decaps_used,
        z_peak_ohm,
        z_peak_freq_mhz,
        z_dc_ohm: vrm_r,
        pi_pass,
        sweep,
    }
}

// ---------------------------------------------------------------------------
// Unified Closed-Loop PCB SI/PI + Thermal + Fab Signoff
// ---------------------------------------------------------------------------

pub fn run_pcb_sipi_signoff(
    assembly: &PcbAssembly,
    cfg: &PcbSipiSignoffConfig,
    rules: &DrcRules,
    include_zip_base64: bool,
) -> Result<PcbSipiSignoffReport, String> {
    assembly.board.stackup.validate()?;

    let bundle = export_manufacturing_bundle(assembly, rules);
    let ratsnest = compute_ratsnest(assembly);
    let zip_bytes = export_jlcpcb_zip(&bundle);

    let gerber_valid = validate_gerber_rs274x(&bundle.gerber_f_cu).is_ok()
        && validate_gerber_rs274x(&bundle.gerber_b_cu).is_ok()
        && validate_gerber_rs274x(&bundle.gerber_edge_cuts).is_ok();
    let excellon_valid = validate_excellon_drl(&bundle.excellon_drl).is_ok();

    let drc_violation_count = bundle.drc.core_violations.len() + bundle.drc.violations.len();
    let drc_clean = bundle.drc.clean;

    // Differential pair checks
    let diff_specs = if cfg.diff_pairs.is_empty() {
        auto_detect_diff_pairs(&assembly.board)
    } else {
        cfg.diff_pairs.clone()
    };
    let diff_pairs: Vec<DiffPairAnalysis> = diff_specs
        .iter()
        .map(|sp| analyze_diff_pair(&assembly.board, sp))
        .collect();

    // Crosstalk check across non-paired signal segments
    let seg_net_by_id: BTreeMap<&str, &str> = assembly
        .board
        .segments
        .iter()
        .map(|s| (s.id.as_str(), s.net.as_str()))
        .collect();
    let xtalk = extract_parallel_crosstalk(&assembly.board.segments, &assembly.board.stackup);
    let worst_crosstalk_kb = xtalk
        .iter()
        .filter(|c| {
            let na = seg_net_by_id.get(c.seg_a.as_str()).copied().unwrap_or("");
            let nb = seg_net_by_id.get(c.seg_b.as_str()).copied().unwrap_or("");
            !diff_specs
                .iter()
                .any(|dp| (dp.net_p == na && dp.net_n == nb) || (dp.net_p == nb && dp.net_n == na))
        })
        .map(|c| c.kb_near_end)
        .fold(0.0_f64, f64::max);

    // Choose target signal channel for S-parameter & TDR sweep
    let target_net = cfg
        .target_net
        .clone()
        .or_else(|| diff_pairs.first().map(|dp| dp.net_p.clone()))
        .or_else(|| {
            assembly
                .board
                .segments
                .iter()
                .find(|s| !s.is_power_net)
                .map(|s| s.net.clone())
        })
        .or_else(|| assembly.board.segments.first().map(|s| s.net.clone()))
        .unwrap_or_else(|| "SIG0".to_string());

    let net_segs: Vec<&TraceSegment> = assembly
        .board
        .segments
        .iter()
        .filter(|s| s.net == target_net)
        .collect();
    let total_len_mm: f64 = net_segs.iter().map(|s| s.length_mm()).sum::<f64>().max(5.0);
    let avg_w_mm = if net_segs.is_empty() {
        0.20
    } else {
        net_segs.iter().map(|s| s.width_mm).sum::<f64>() / (net_segs.len() as f64)
    };

    let channel = compute_channel_sparams_and_tdr(
        &target_net,
        total_len_mm,
        avg_w_mm,
        &assembly.board.stackup,
        cfg.temp_c,
        cfg.z_ref_ohm,
        cfg.max_freq_ghz,
        cfg.freq_points,
    );

    // PDN target impedance sweep
    let pdn = analyze_pdn_impedance(cfg, &assembly.footprints, &bundle.pours);

    // Coupled thermal & IR drop on power traces
    let mut thermal_reports = Vec::new();
    let mut worst_temp_c = cfg.temp_c;
    let mut worst_ir_drop_v = 0.0_f64;
    let mut thermal_pass = true;
    for seg in &assembly.board.segments {
        let i_a = cfg
            .net_currents_a
            .get(&seg.net)
            .copied()
            .unwrap_or(if seg.is_power_net {
                cfg.transient_current_a
            } else {
                0.02
            });
        let rep = evaluate_trace_pdn_thermal(seg, &assembly.board.stackup, i_a, cfg.temp_c)?;
        worst_temp_c = worst_temp_c.max(rep.steady_temp_c);
        worst_ir_drop_v = worst_ir_drop_v.max(rep.ir_drop_v);
        if rep.thermal_delamination_fail || !rep.failure_codes.is_empty() {
            thermal_pass = false;
        }
        thermal_reports.push(rep);
    }

    // Aggregate SI gate
    let diff_all_pass = diff_pairs.iter().all(|d| d.pass);
    let il_ok = channel.s21_at_1ghz_db >= cfg.max_insertion_loss_db_at_1ghz;
    let rl_ok = channel.s11_at_1ghz_db <= cfg.max_return_loss_db_at_1ghz;
    let xtalk_ok = worst_crosstalk_kb <= cfg.max_crosstalk_kb;
    let si_pass = channel.passive_verified && diff_all_pass && il_ok && rl_ok && xtalk_ok;
    let pi_pass = pdn.pi_pass;

    let mut blocking_reasons = Vec::new();
    if !drc_clean {
        blocking_reasons.push(format!(
            "Assembly DRC failed ({drc_violation_count} violations)"
        ));
    }
    if cfg.require_zero_airwires && !ratsnest.is_empty() {
        blocking_reasons.push(format!(
            "{} unrouted ratsnest airwires remain",
            ratsnest.len()
        ));
    }
    if !gerber_valid {
        blocking_reasons.push("RS-274X Gerber validation failed".to_string());
    }
    if !excellon_valid {
        blocking_reasons.push("Excellon drill file validation failed".to_string());
    }
    if !channel.passive_verified {
        blocking_reasons.push("S-parameter passivity check failed".to_string());
    }
    if !il_ok {
        blocking_reasons.push(format!(
            "Channel {} insertion loss S21(1GHz) = {:.2} dB < {:.2} dB limit",
            channel.net, channel.s21_at_1ghz_db, cfg.max_insertion_loss_db_at_1ghz
        ));
    }
    if !rl_ok {
        blocking_reasons.push(format!(
            "Channel {} return loss S11(1GHz) = {:.2} dB > {:.2} dB limit",
            channel.net, channel.s11_at_1ghz_db, cfg.max_return_loss_db_at_1ghz
        ));
    }
    if !xtalk_ok {
        blocking_reasons.push(format!(
            "Near-end crosstalk Kb = {:.3} exceeds {:.3} limit",
            worst_crosstalk_kb, cfg.max_crosstalk_kb
        ));
    }
    for dp in &diff_pairs {
        if !dp.impedance_pass {
            blocking_reasons.push(format!(
                "Diff pair {} Z_diff = {:.1} Ohm outside {:.1} Ohm +/- {:.0}%",
                dp.name, dp.z_diff_ohm, dp.target_z_diff_ohm, dp.tolerance_pct
            ));
        }
        if !dp.skew_pass {
            blocking_reasons.push(format!(
                "Diff pair {} skew = {:.2} ps exceeds {:.1} ps limit",
                dp.name, dp.skew_ps, dp.max_skew_ps
            ));
        }
    }
    if !pi_pass {
        blocking_reasons.push(format!(
            "PDN {} Z_peak = {:.3} Ohm at {:.2} MHz exceeds Z_target = {:.3} Ohm",
            pdn.rail_net, pdn.z_peak_ohm, pdn.z_peak_freq_mhz, pdn.z_target_ohm
        ));
    }
    if !thermal_pass {
        blocking_reasons.push(format!(
            "Trace thermal limit exceeded (T_max = {:.1} C > Tg {:.1} C)",
            worst_temp_c, assembly.board.stackup.tg_c
        ));
    }

    let overall_signoff_pass = blocking_reasons.is_empty();

    Ok(PcbSipiSignoffReport {
        board_name: assembly.board.name.clone(),
        layer_count: assembly.board.stackup.layer_count,
        drc_clean,
        drc_violation_count,
        unrouted_airwires: ratsnest.len(),
        gerber_valid,
        excellon_valid,
        si_pass,
        pi_pass,
        thermal_pass,
        overall_signoff_pass,
        blocking_reasons,
        worst_crosstalk_kb,
        worst_temp_c,
        worst_ir_drop_v,
        channel,
        diff_pairs,
        pdn,
        thermal_reports,
        bundle_sha256: bundle.bundle_sha256,
        zip_bytes: zip_bytes.len(),
        zip_base64: include_zip_base64.then(|| encode_base64(&zip_bytes)),
    })
}

#[cfg(test)]
mod track5c_sipi_tests {
    use super::*;
    use crate::footprints::{place_footprint, FootprintPackage};
    use crate::pours::CopperPour;
    use crate::stackup::CopperLayer;

    fn sample_clean_4l_assembly() -> PcbAssembly {
        let stackup = PcbStackup::fr4_4layer_1oz();
        let pins_3v3: [(&str, &str); 2] = [("1", "3V3"), ("2", "GND")];
        let footprints = vec![
            place_footprint(
                "C1",
                "10uF",
                "CL21A106",
                FootprintPackage::Smd0805,
                10.0,
                10.0,
                0.0,
                false,
                &pins_3v3,
            ),
            place_footprint(
                "C2",
                "100nF",
                "CL10B104",
                FootprintPackage::Smd0603,
                18.0,
                10.0,
                0.0,
                false,
                &pins_3v3,
            ),
            place_footprint(
                "C3",
                "10nF",
                "CL05B103",
                FootprintPackage::Smd0603,
                26.0,
                10.0,
                0.0,
                false,
                &pins_3v3,
            ),
        ];

        // 0.35 mm microstrip over 0.20 mm FR-4 dielectric -> ~50 Ohm single-ended
        // 0.28 mm diff pair with 0.20 mm edge spacing -> ~90 Ohm Z_diff
        let segments = vec![
            TraceSegment {
                id: "T_USB_DP".into(),
                net: "USB_DP".into(),
                layer: CopperLayer::FCu,
                x1_mm: 5.0,
                y1_mm: 24.0,
                x2_mm: 45.0,
                y2_mm: 24.0,
                width_mm: 0.28,
                is_power_net: false,
                max_voltage_v: 3.3,
            },
            TraceSegment {
                id: "T_USB_DN".into(),
                net: "USB_DN".into(),
                layer: CopperLayer::FCu,
                x1_mm: 5.0,
                y1_mm: 24.48,
                x2_mm: 45.0,
                y2_mm: 24.48,
                width_mm: 0.28,
                is_power_net: false,
                max_voltage_v: 3.3,
            },
            TraceSegment {
                id: "T_3V3".into(),
                net: "3V3".into(),
                layer: CopperLayer::FCu,
                x1_mm: 5.0,
                y1_mm: 32.0,
                x2_mm: 45.0,
                y2_mm: 32.0,
                width_mm: 0.80,
                is_power_net: true,
                max_voltage_v: 3.3,
            },
        ];

        let pours = vec![CopperPour {
            id: "POUR_GND".into(),
            net: "GND".into(),
            layer: CopperLayer::In1Cu,
            x0_mm: 1.0,
            y0_mm: 1.0,
            x1_mm: 54.0,
            y1_mm: 39.0,
            clearance_mm: 0.25,
            thermal_spoke_width_mm: 0.30,
            thermal_gap_mm: 0.25,
            solid_connect: false,
        }];

        PcbAssembly {
            board: PcbBoard {
                name: "Track5C_4L_SIPI_Ref".into(),
                width_mm: 55.0,
                height_mm: 40.0,
                stackup,
                segments,
                vias: Vec::new(),
            },
            footprints,
            pours,
        }
    }

    #[test]
    fn coupled_microstrip_z_diff_decreases_monotonically_as_spacing_tightens() {
        let (_, z0_wide, k_wide, zdiff_wide) =
            coupled_microstrip_z_diff(0.28e-3, 1.00e-3, 0.20e-3, 4.4);
        let (_, z0_tight, k_tight, zdiff_tight) =
            coupled_microstrip_z_diff(0.28e-3, 0.15e-3, 0.20e-3, 4.4);

        assert!((z0_wide - z0_tight).abs() < 1e-9);
        assert!(k_tight > k_wide);
        assert!(zdiff_tight < zdiff_wide);
        assert!(zdiff_wide < 2.0 * z0_wide);
    }

    #[test]
    fn channel_sparams_are_passive_and_roll_off_with_frequency() {
        let stackup = PcbStackup::fr4_4layer_1oz();
        let ch = compute_channel_sparams_and_tdr("CLK", 50.0, 0.35, &stackup, 25.0, 50.0, 5.0, 25);
        assert!(ch.passive_verified);
        assert_eq!(ch.s_params.len(), 25);
        assert_eq!(ch.tdr.len(), 24);
        let first = ch.s_params.first().unwrap();
        let last = ch.s_params.last().unwrap();
        assert!(
            last.s21_db < first.s21_db,
            "S21 must attenuate at higher frequency"
        );
        assert!(
            ch.s11_at_1ghz_db < -12.0,
            "near-50 Ohm microstrip must have good return loss"
        );
    }

    #[test]
    fn pdn_decaps_reduce_impedance_and_closed_loop_signoff_blocks_violations() {
        let asm = sample_clean_4l_assembly();
        let rules = DrcRules::default();
        let cfg = PcbSipiSignoffConfig::default();

        let pass_rep = run_pcb_sipi_signoff(&asm, &cfg, &rules, false).unwrap();
        assert!(
            pass_rep.overall_signoff_pass,
            "clean 4L reference should pass signoff, blocked by: {:?}",
            pass_rep.blocking_reasons
        );
        assert!(pass_rep.drc_clean);
        assert!(pass_rep.si_pass);
        assert!(pass_rep.pi_pass);
        assert!(pass_rep.thermal_pass);
        assert!(pass_rep.gerber_valid && pass_rep.excellon_valid);
        assert_eq!(pass_rep.diff_pairs.len(), 1);
        assert!(pass_rep.diff_pairs[0].pass);

        // Fail-closed: huge transient load current drives Z_target below PDN peak impedance
        let mut bad_cfg = cfg.clone();
        bad_cfg.transient_current_a = 12.0;
        let fail_rep = run_pcb_sipi_signoff(&asm, &bad_cfg, &rules, false).unwrap();
        assert!(!fail_rep.pi_pass);
        assert!(!fail_rep.overall_signoff_pass);
        assert!(!fail_rep.blocking_reasons.is_empty());
    }
}
