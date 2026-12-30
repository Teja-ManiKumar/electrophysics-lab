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

// ============================================================================
// V3-061: Multi-Conductor Coupled Telegrapher Matrix Solver, Step-TDR
//         Localization, K-Aggressor NEXT/FEXT, PRBS-7/15/31 Eye Diagram
//         & Statistical Bathtub BER down to 1e-12.
// ============================================================================

impl C64 {
    const ZERO: Self = Self { re: 0.0, im: 0.0 };
    const ONE: Self = Self { re: 1.0, im: 0.0 };

    fn mul(self, o: Self) -> Self {
        Self::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }

    fn conj(self) -> Self {
        Self::new(self.re, -self.im)
    }
}

/// Small dense complex matrix (row-major) for exact `2N x 2N` Telegrapher ABCD/S math.
#[derive(Debug, Clone)]
struct MatC {
    n: usize,
    data: Vec<C64>,
}

impl MatC {
    fn zeros(n: usize) -> Self {
        Self {
            n,
            data: vec![C64::ZERO; n * n],
        }
    }

    fn identity(n: usize) -> Self {
        let mut m = Self::zeros(n);
        for i in 0..n {
            m.data[i * n + i] = C64::ONE;
        }
        m
    }

    fn get(&self, r: usize, c: usize) -> C64 {
        self.data[r * self.n + c]
    }

    fn set(&mut self, r: usize, c: usize, v: C64) {
        self.data[r * self.n + c] = v;
    }

    fn add(&self, o: &Self) -> Self {
        let data = self
            .data
            .iter()
            .zip(&o.data)
            .map(|(a, b)| a.add(*b))
            .collect();
        Self { n: self.n, data }
    }

    fn sub(&self, o: &Self) -> Self {
        let data = self
            .data
            .iter()
            .zip(&o.data)
            .map(|(a, b)| a.sub(*b))
            .collect();
        Self { n: self.n, data }
    }

    fn scale(&self, s: f64) -> Self {
        let data = self.data.iter().map(|a| a.scale(s)).collect();
        Self { n: self.n, data }
    }

    fn mul(&self, o: &Self) -> Self {
        let n = self.n;
        let mut out = Self::zeros(n);
        for i in 0..n {
            for k in 0..n {
                let aik = self.get(i, k);
                if aik.re == 0.0 && aik.im == 0.0 {
                    continue;
                }
                for j in 0..n {
                    let prev = out.get(i, j);
                    out.set(i, j, prev.add(aik.mul(o.get(k, j))));
                }
            }
        }
        out
    }

    fn norm_inf(&self) -> f64 {
        let mut best = 0.0_f64;
        for r in 0..self.n {
            let mut sum = 0.0_f64;
            for c in 0..self.n {
                sum += self.get(r, c).abs();
            }
            if sum > best {
                best = sum;
            }
        }
        best
    }

    /// Gauss-Jordan complex matrix inverse with partial pivoting (fail-closed if singular).
    fn inv(&self) -> Result<Self, String> {
        let n = self.n;
        let mut a = self.clone();
        let mut inv = Self::identity(n);
        for col in 0..n {
            let mut piv = col;
            let mut piv_mag = a.get(col, col).abs();
            for r in (col + 1)..n {
                let m = a.get(r, col).abs();
                if m > piv_mag {
                    piv_mag = m;
                    piv = r;
                }
            }
            if piv_mag < 1e-18 {
                return Err("singular complex matrix in multiport ABCD->S conversion".into());
            }
            if piv != col {
                for c in 0..n {
                    let t1 = a.get(col, c);
                    a.set(col, c, a.get(piv, c));
                    a.set(piv, c, t1);
                    let t2 = inv.get(col, c);
                    inv.set(col, c, inv.get(piv, c));
                    inv.set(piv, c, t2);
                }
            }
            let d_inv = a.get(col, col).inv();
            for c in 0..n {
                a.set(col, c, a.get(col, c).mul(d_inv));
                inv.set(col, c, inv.get(col, c).mul(d_inv));
            }
            for r in 0..n {
                if r == col {
                    continue;
                }
                let f = a.get(r, col);
                if f.re == 0.0 && f.im == 0.0 {
                    continue;
                }
                for c in 0..n {
                    let v1 = a.get(r, c).sub(f.mul(a.get(col, c)));
                    a.set(r, c, v1);
                    let v2 = inv.get(r, c).sub(f.mul(inv.get(col, c)));
                    inv.set(r, c, v2);
                }
            }
        }
        Ok(inv)
    }

    /// Matrix exponential via scaling-and-squaring order-14 Taylor series (`< 1e-14` error).
    fn expm(&self) -> Self {
        let norm = self.norm_inf();
        let mut s = 0u32;
        let mut scaled_norm = norm;
        while scaled_norm > 0.5 && s < 24 {
            scaled_norm *= 0.5;
            s += 1;
        }
        let inv_scale = 1.0 / (1u64 << s) as f64;
        let a = self.scale(inv_scale);
        let mut res = Self::identity(self.n);
        let mut term = Self::identity(self.n);
        for k in 1..=14 {
            term = term.mul(&a).scale(1.0 / (k as f64));
            res = res.add(&term);
        }
        for _ in 0..s {
            res = res.mul(&res);
        }
        res
    }

    /// Largest singular value `sigma_max(S)` via power iteration on `S^H * S`.
    fn spectral_norm(&self) -> f64 {
        let n = self.n;
        let mut sh_s = Self::zeros(n);
        for i in 0..n {
            for j in 0..n {
                let mut acc = C64::ZERO;
                for k in 0..n {
                    acc = acc.add(self.get(k, i).conj().mul(self.get(k, j)));
                }
                sh_s.set(i, j, acc);
            }
        }
        let mut v = vec![C64::new(1.0 / (n as f64).sqrt(), 0.0); n];
        let mut lam = 0.0_f64;
        for _ in 0..24 {
            let mut w = vec![C64::ZERO; n];
            for (i, wi) in w.iter_mut().enumerate() {
                let mut acc = C64::ZERO;
                for (j, vj) in v.iter().enumerate() {
                    acc = acc.add(sh_s.get(i, j).mul(*vj));
                }
                *wi = acc;
            }
            let norm = w
                .iter()
                .map(|c| c.re * c.re + c.im * c.im)
                .sum::<f64>()
                .sqrt();
            if norm <= 1e-18 {
                return 0.0;
            }
            lam = norm;
            for (vi, wi) in v.iter_mut().zip(&w) {
                *vi = wi.scale(1.0 / norm);
            }
        }
        lam.sqrt()
    }
}

/// Frequency-dependent coupled `N`-conductor RLGC transmission-line section.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoupledLineSegment {
    pub len_m: f64,
    pub r_ohm_per_m: Vec<Vec<f64>>,
    pub r_skin_ohm_per_m_sqrt_hz: Vec<Vec<f64>>,
    pub l_h_per_m: Vec<Vec<f64>>,
    pub g_s_per_m: Vec<Vec<f64>>,
    pub c_f_per_m: Vec<Vec<f64>>,
}

impl CoupledLineSegment {
    /// Validate symmetry/dimensions of the `N`-conductor RLGC segment fail-closed.
    pub fn conductor_count(&self) -> Result<usize, String> {
        let n = self.l_h_per_m.len();
        if n == 0 || !self.len_m.is_finite() || self.len_m <= 0.0 {
            return Err("coupled line segment requires n >= 1 and finite len_m > 0".into());
        }
        for mat in [
            &self.r_ohm_per_m,
            &self.r_skin_ohm_per_m_sqrt_hz,
            &self.l_h_per_m,
            &self.g_s_per_m,
            &self.c_f_per_m,
        ] {
            if mat.len() != n || mat.iter().any(|r| r.len() != n) {
                return Err("coupled RLGC matrices must all be square N x N".into());
            }
        }
        Ok(n)
    }

    /// Build a uniform 1-conductor lossless/lossy line segment with impedance `z0` & velocity `v_p`.
    pub fn single_ended(
        len_m: f64,
        z0_ohm: f64,
        er_eff: f64,
        r_dc_per_m: f64,
        r_skin: f64,
    ) -> Self {
        let vp = C0_M_PER_S / er_eff.max(1.0).sqrt();
        let l = z0_ohm / vp;
        let c = 1.0 / (z0_ohm * vp);
        Self {
            len_m,
            r_ohm_per_m: vec![vec![r_dc_per_m]],
            r_skin_ohm_per_m_sqrt_hz: vec![vec![r_skin]],
            l_h_per_m: vec![vec![l]],
            g_s_per_m: vec![vec![0.0]],
            c_f_per_m: vec![vec![c]],
        }
    }

    /// Build a symmetric lossless/lossy 2-conductor coupled microstrip (`[victim, aggressor]`).
    pub fn symmetric_pair(
        len_m: f64,
        l_self: f64,
        l_mut: f64,
        c_self: f64,
        c_mut: f64,
        r_dc_per_m: f64,
    ) -> Self {
        Self {
            len_m,
            r_ohm_per_m: vec![vec![r_dc_per_m, 0.0], vec![0.0, r_dc_per_m]],
            r_skin_ohm_per_m_sqrt_hz: vec![vec![0.0, 0.0], vec![0.0, 0.0]],
            l_h_per_m: vec![vec![l_self, l_mut], vec![l_mut, l_self]],
            g_s_per_m: vec![vec![0.0, 0.0], vec![0.0, 0.0]],
            c_f_per_m: vec![vec![c_self, -c_mut], vec![-c_mut, c_self]],
        }
    }

    /// Evaluate the exact `2N x 2N` chain (ABCD) transfer matrix at frequency `freq_hz`.
    fn abcd_matrix(&self, n: usize, freq_hz: f64) -> MatC {
        let w = 2.0 * PI * freq_hz.max(0.0);
        let sf = freq_hz.max(0.0).sqrt();
        // Exact closed-form ABCD for single-conductor segments (machine precision, zero squaring drift).
        if n == 1 {
            let r = self.r_ohm_per_m[0][0] + self.r_skin_ohm_per_m_sqrt_hz[0][0] * sf;
            let l = self.l_h_per_m[0][0];
            let g_c = self.g_s_per_m[0][0];
            let c = self.c_f_per_m[0][0];
            let mut m = MatC::zeros(2);
            if r == 0.0 && g_c == 0.0 {
                let z0 = (l / c).sqrt();
                let beta_l = (w * (l * c).sqrt() * self.len_m).rem_euclid(2.0 * PI);
                let cs = C64::new(beta_l.cos(), 0.0);
                let sn = beta_l.sin();
                m.set(0, 0, cs);
                m.set(1, 1, cs);
                m.set(0, 1, C64::new(0.0, z0 * sn));
                m.set(1, 0, C64::new(0.0, sn / z0));
                return m;
            }
            let z = C64::new(r, w * l);
            let y = C64::new(g_c, w * c);
            let z_mul_y = z.mul(y);
            let mag = z_mul_y.abs().sqrt();
            let ang = 0.5 * z_mul_y.im.atan2(z_mul_y.re);
            let gamma = C64::new(mag * ang.cos(), mag * ang.sin());
            let gl = gamma.scale(self.len_m);
            let gl_wrap = C64::new(gl.re.min(40.0), gl.im.rem_euclid(2.0 * PI));
            let zc_inv = y.div(gamma);
            let zc = gamma.div(y);
            let cs = gl_wrap.cosh();
            let sh = gl_wrap.sinh();
            m.set(0, 0, cs);
            m.set(1, 1, cs);
            m.set(0, 1, zc.mul(sh));
            m.set(1, 0, zc_inv.mul(sh));
            return m;
        }
        let mut g = MatC::zeros(2 * n);
        for i in 0..n {
            for j in 0..n {
                let r_ij = self.r_ohm_per_m[i][j] + self.r_skin_ohm_per_m_sqrt_hz[i][j] * sf;
                let l_ij = self.l_h_per_m[i][j];
                let g_ij = self.g_s_per_m[i][j];
                let c_ij = self.c_f_per_m[i][j];
                g.set(i, n + j, C64::new(r_ij * self.len_m, w * l_ij * self.len_m));
                g.set(n + i, j, C64::new(g_ij * self.len_m, w * c_ij * self.len_m));
            }
        }
        g.expm()
    }
}

/// Complex matrix `(re, im)` entries for multiport scattering results.
pub type ComplexSParamMatrix = Vec<Vec<(f64, f64)>>;

/// Evaluate exact `2N x 2N` scattering matrix `S(f)` for a cascaded chain of coupled segments.
/// Port ordering: `0..N` = left (near-end) ports, `N..2N` = right (far-end) ports.
/// Returns `(s_matrix_re_im, sigma_max)`.
pub fn evaluate_cascade_sparam(
    segments: &[CoupledLineSegment],
    freq_hz: f64,
    z_ref_ohm: f64,
) -> Result<(ComplexSParamMatrix, f64), String> {
    if segments.is_empty()
        || !z_ref_ohm.is_finite()
        || z_ref_ohm <= 0.0
        || !freq_hz.is_finite()
        || freq_hz < 0.0
    {
        return Err("invalid cascade S-parameter inputs".into());
    }
    let n = segments[0].conductor_count()?;
    for seg in &segments[1..] {
        if seg.conductor_count()? != n {
            return Err("all cascaded segments must have equal conductor count".into());
        }
    }
    let mut t = MatC::identity(2 * n);
    for seg in segments {
        let ts = seg.abcd_matrix(n, freq_hz);
        t = t.mul(&ts);
    }

    let mut a = MatC::zeros(n);
    let mut b_z = MatC::zeros(n);
    let mut cz = MatC::zeros(n);
    let mut d = MatC::zeros(n);
    for i in 0..n {
        for j in 0..n {
            a.set(i, j, t.get(i, j));
            b_z.set(i, j, t.get(i, n + j).scale(1.0 / z_ref_ohm));
            cz.set(i, j, t.get(n + i, j).scale(z_ref_ohm));
            d.set(i, j, t.get(n + i, n + j));
        }
    }
    let p = a.add(&b_z).add(&cz).add(&d);
    let q = a.sub(&b_z).add(&cz).sub(&d);
    let u = a.add(&b_z).sub(&cz).sub(&d);
    let w = a.sub(&b_z).sub(&cz).add(&d);
    let p_inv = p.inv()?;
    let s_rl = p_inv.scale(2.0);
    let s_rr = p_inv.mul(&q).scale(-1.0);
    let s_ll = u.mul(&p_inv);
    let s_lr = w.sub(&u.mul(&p_inv).mul(&q)).scale(0.5);

    let mut s = MatC::zeros(2 * n);
    for i in 0..n {
        for j in 0..n {
            s.set(i, j, s_ll.get(i, j));
            s.set(i, n + j, s_lr.get(i, j));
            s.set(n + i, j, s_rl.get(i, j));
            s.set(n + i, n + j, s_rr.get(i, j));
        }
    }
    let sigma_max = s.spectral_norm();
    let mut out = Vec::with_capacity(2 * n);
    for i in 0..(2 * n) {
        let mut row = Vec::with_capacity(2 * n);
        for j in 0..(2 * n) {
            let v = s.get(i, j);
            row.push((v.re, v.im));
        }
        out.push(row);
    }
    Ok((out, sigma_max))
}

/// In-place radix-2 Cooley-Tukey FFT/IFFT (`n` must be a power of 2).
fn fft_radix2(buf: &mut [C64], inverse: bool) {
    let n = buf.len();
    debug_assert!(n.is_power_of_two());
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            buf.swap(i, j);
        }
    }
    let sign = if inverse { 1.0 } else { -1.0 };
    let mut len = 2usize;
    while len <= n {
        let ang = sign * 2.0 * PI / (len as f64);
        let wlen = C64::new(ang.cos(), ang.sin());
        for i in (0..n).step_by(len) {
            let mut w = C64::ONE;
            for k in 0..(len / 2) {
                let u = buf[i + k];
                let v = buf[i + k + len / 2].mul(w);
                buf[i + k] = u.add(v);
                buf[i + k + len / 2] = u.sub(v);
                w = w.mul(wlen);
            }
        }
        len <<= 1;
    }
    if inverse {
        let inv_n = 1.0 / (n as f64);
        for x in buf {
            *x = x.scale(inv_n);
        }
    }
}

/// High-precision complementary error function `erfc(x)` accurate to `< 1e-13` relative error
/// even far out in the `1e-12` bathtub BER tail (`x ~ 5.0`).
pub fn high_precision_erfc(x: f64) -> f64 {
    if x < 0.0 {
        return 2.0 - high_precision_erfc(-x);
    }
    if x == 0.0 {
        return 1.0;
    }
    if x < 2.2 {
        // Convergent power series for erf(x)
        let x2 = x * x;
        let mut term = x;
        let mut sum = term;
        for n in 1..40 {
            term *= -x2 / (n as f64);
            let add = term / (2.0 * (n as f64) + 1.0);
            sum += add;
            if add.abs() < 1e-16 * sum.abs().max(1e-16) {
                break;
            }
        }
        return (1.0 - (2.0 / PI.sqrt()) * sum).clamp(0.0, 2.0);
    }
    // Laplace continued fraction for erfc(x) evaluated bottom-up (accurate for x >= 2.2).
    let mut cf = 0.0_f64;
    for k in (1..=40).rev() {
        let a = 0.5 * (k as f64);
        cf = a / (x + cf);
    }
    let exp_term = (-x * x).exp();
    (exp_term / (PI.sqrt() * (x + cf))).clamp(0.0, 2.0)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrosstalkWaveReport {
    pub next_peak_v: f64,
    pub fext_peak_v: f64,
    pub next_analytic_peak_v: f64,
    pub fext_analytic_peak_v: f64,
    pub next_rel_err_pct: f64,
    pub fext_rel_err_pct: f64,
    pub max_sigma_s: f64,
    pub max_s21_mag: f64,
}

/// Simulate exact coupled 2-conductor (or K-aggressor) NEXT & FEXT peaks via broadband
/// Telegrapher ABCD->S + Hermitian IFFT step-ramp convolution, compared against closed-form `K_b`/`K_f`.
pub fn simulate_coupled_next_fext(
    seg: &CoupledLineSegment,
    z_ref_ohm: f64,
    v_agg_v: f64,
    rise_time_s: f64,
    aggressor_count: usize,
) -> Result<CrosstalkWaveReport, String> {
    let n = seg.conductor_count()?;
    if n < 2 || v_agg_v <= 0.0 || rise_time_s <= 0.0 || aggressor_count == 0 {
        return Err(
            "NEXT/FEXT simulation requires >= 2 conductors, v_agg > 0, rise_time > 0".into(),
        );
    }
    let l_s = seg.l_h_per_m[0][0];
    let l_m = seg.l_h_per_m[0][1];
    let c_s = seg.c_f_per_m[0][0];
    let c_m = -seg.c_f_per_m[0][1];
    let vp = 1.0 / (l_s * c_s).sqrt();
    let t_pd = seg.len_m / vp;
    let k_b = 0.25 * (c_m / c_s + l_m / l_s);
    let k_f = 0.50 * (c_m / c_s - l_m / l_s);
    let next_analytic = k_b * v_agg_v * (2.0 * t_pd / rise_time_s).min(1.0);
    let fext_analytic = k_f * (t_pd / rise_time_s) * v_agg_v;

    // Choose FFT grid resolving both rise time and modal delay skew cleanly with zero aliasing.
    let n_fft = 2048usize;
    let dt = (rise_time_s / 64.0).max((6.0 * t_pd) / (n_fft as f64));
    let df = 1.0 / ((n_fft as f64) * dt);

    let mut next_spec = vec![C64::ZERO; n_fft];
    let mut fext_spec = vec![C64::ZERO; n_fft];
    let mut max_sigma_s = 0.0_f64;
    let mut max_s21 = 0.0_f64;
    // Causal shift keeps zero-phase Nyquist taper lobes strictly inside j >= 0 (zero t < 0 wrap loss).
    let t_shift = 24.0 * dt;

    for k in 0..=(n_fft / 2) {
        let f = (k as f64) * df;
        let (smat, sigma) = evaluate_cascade_sparam(std::slice::from_ref(seg), f, z_ref_ohm)?;
        max_sigma_s = max_sigma_s.max(sigma);
        let s21 = smat[n][0];
        max_s21 = max_s21.max(s21.0.hypot(s21.1));
        // Raised-cosine anti-Gibbs taper above 0.75 * f_nyquist (well above physical 1/t_r band).
        let win = if k > (n_fft / 2) * 3 / 4 {
            let x = (k - (n_fft / 2) * 3 / 4) as f64 / ((n_fft / 2) / 4).max(1) as f64;
            0.5 * (1.0 + (PI * x).cos())
        } else {
            1.0
        };
        let ph = -2.0 * PI * f * t_shift;
        let shift = C64::new(ph.cos() * win, ph.sin() * win);
        // Sum NEXT = S[victim_near, agg_near] and FEXT = S[victim_far, agg_near] over K aggressors.
        let mut s_next = C64::ZERO;
        let mut s_fext = C64::ZERO;
        for a in 1..n.min(1 + aggressor_count) {
            s_next = s_next.add(C64::new(smat[0][a].0, smat[0][a].1).mul(shift));
            s_fext = s_fext.add(C64::new(smat[n][a].0, smat[n][a].1).mul(shift));
        }
        next_spec[k] = s_next;
        fext_spec[k] = s_fext;
        if k > 0 && k < n_fft / 2 {
            next_spec[n_fft - k] = s_next.conj();
            fext_spec[n_fft - k] = s_fext.conj();
        }
    }
    fft_radix2(&mut next_spec, true);
    fft_radix2(&mut fext_spec, true);

    // Exact linear ramp input v(t) of amplitude v_agg_v with rise_time_s.
    let ramp_samples = (rise_time_s / dt).max(1.0);
    let mut v_in = vec![0.0_f64; n_fft];
    for (i, vi) in v_in.iter_mut().enumerate() {
        let t_samp = (i as f64) * dt;
        *vi = v_agg_v * (t_samp / (ramp_samples * dt)).clamp(0.0, 1.0);
    }

    let mut next_peak = 0.0_f64;
    let mut fext_peak = 0.0_f64;
    // Convolve causal shifted impulse responses with linear ramp input.
    let valid_end = n_fft.min((t_pd / dt * 4.0 + ramp_samples * 4.0) as usize + 96);
    for i in 0..valid_end {
        let mut yn = 0.0_f64;
        let mut yf = 0.0_f64;
        for j in 0..=i {
            let x = v_in[i - j];
            if x == 0.0 {
                continue;
            }
            yn += next_spec[j].re * x;
            yf += fext_spec[j].re * x;
        }
        if yn.abs() > next_peak.abs() {
            next_peak = yn;
        }
        if yf.abs() > fext_peak.abs() {
            fext_peak = yf;
        }
    }

    let next_ref = (next_analytic * (aggressor_count as f64)).abs().max(1e-9);
    let fext_ref = (fext_analytic * (aggressor_count as f64)).abs().max(1e-9);
    let next_rel_err_pct = ((next_peak.abs() - next_ref).abs() / next_ref) * 100.0;
    let fext_rel_err_pct = ((fext_peak.abs() - fext_ref).abs() / fext_ref) * 100.0;

    Ok(CrosstalkWaveReport {
        next_peak_v: next_peak,
        fext_peak_v: fext_peak,
        next_analytic_peak_v: next_analytic * (aggressor_count as f64),
        fext_analytic_peak_v: fext_analytic * (aggressor_count as f64),
        next_rel_err_pct,
        fext_rel_err_pct,
        max_sigma_s,
        max_s21_mag: max_s21,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepTdrProfileReport {
    pub distance_mm: Vec<f64>,
    pub z_ohm: Vec<f64>,
    pub rho: Vec<f64>,
    pub max_s21_mag: f64,
    pub max_sigma_s: f64,
}

/// Compute exact step-TDR impedance profile `Z(t) = Z0 * (1 + rho(t)) / (1 - rho(t))` and
/// physical distance `z(t) = v_p * t / 2` from broadband cascaded `S11(f)` via Hermitian IFFT.
pub fn simulate_cascade_step_tdr(
    segments: &[CoupledLineSegment],
    z_ref_ohm: f64,
    v_p_m_per_s: f64,
    f_max_ghz: f64,
    n_fft: usize,
) -> Result<StepTdrProfileReport, String> {
    if !n_fft.is_power_of_two() || n_fft < 128 || f_max_ghz <= 0.0 || v_p_m_per_s <= 0.0 {
        return Err("step TDR requires power-of-2 n_fft >= 128, f_max_ghz > 0, v_p > 0".into());
    }
    let f_max = f_max_ghz * 1.0e9;
    let dt = 1.0 / (2.0 * f_max);
    let df = 1.0 / ((n_fft as f64) * dt);
    let mut s11_spec = vec![C64::ZERO; n_fft];
    let mut max_s21 = 0.0_f64;
    let mut max_sigma = 0.0_f64;

    for k in 0..=(n_fft / 2) {
        let f = (k as f64) * df;
        let (smat, sigma) = evaluate_cascade_sparam(segments, f, z_ref_ohm)?;
        max_sigma = max_sigma.max(sigma);
        let s21 = smat[1][0];
        max_s21 = max_s21.max(s21.0.hypot(s21.1));
        // Gentle Hann window near Nyquist eliminates Gibbs ringing without blurring step location.
        let win = if k > (n_fft / 2) * 3 / 4 {
            let x = (k - (n_fft / 2) * 3 / 4) as f64 / ((n_fft / 2) / 4).max(1) as f64;
            0.5 * (1.0 + (PI * x).cos())
        } else {
            1.0
        };
        let s11 = C64::new(smat[0][0].0 * win, smat[0][0].1 * win);
        s11_spec[k] = s11;
        if k > 0 && k < n_fft / 2 {
            s11_spec[n_fft - k] = s11.conj();
        }
    }
    fft_radix2(&mut s11_spec, true);

    let mut rho = Vec::with_capacity(n_fft / 2);
    let mut z_ohm = Vec::with_capacity(n_fft / 2);
    let mut distance_mm = Vec::with_capacity(n_fft / 2);
    let mut acc = 0.0_f64;
    for (i, h) in s11_spec.iter().take(n_fft / 2).enumerate() {
        acc += h.re;
        let r = acc.clamp(-0.95, 0.95);
        let z = z_ref_ohm * (1.0 + r) / (1.0 - r);
        let t_s = (i as f64) * dt;
        distance_mm.push(0.5 * v_p_m_per_s * t_s * 1e3);
        rho.push(r);
        z_ohm.push(z);
    }

    Ok(StepTdrProfileReport {
        distance_mm,
        z_ohm,
        rho,
        max_s21_mag: max_s21,
        max_sigma_s: max_sigma,
    })
}

/// Maximal-length LFSR PRBS generator (`PRBS-7`, `PRBS-15`, `PRBS-31`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrbsKind {
    Prbs7,
    Prbs15,
    Prbs31,
}

pub fn generate_prbs_bits(kind: PrbsKind, count: usize, seed: u32) -> Vec<f64> {
    let mut lfsr = seed.max(1);
    let mut bits = Vec::with_capacity(count);
    for _ in 0..count {
        let fb = match kind {
            PrbsKind::Prbs7 => ((lfsr >> 6) ^ (lfsr >> 5)) & 1,
            PrbsKind::Prbs15 => ((lfsr >> 14) ^ (lfsr >> 13)) & 1,
            PrbsKind::Prbs31 => ((lfsr >> 30) ^ (lfsr >> 27)) & 1,
        };
        let out_bit = lfsr & 1;
        bits.push(if out_bit == 1 { 1.0 } else { -1.0 });
        lfsr = (lfsr << 1) | fb;
        match kind {
            PrbsKind::Prbs7 => lfsr &= (1 << 7) - 1,
            PrbsKind::Prbs15 => lfsr &= (1 << 15) - 1,
            PrbsKind::Prbs31 => lfsr &= 0x7FFF_FFFF,
        }
        if lfsr == 0 {
            lfsr = 1;
        }
    }
    bits
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EyeBathtubReport {
    pub prbs_kind: PrbsKind,
    pub bit_rate_gbps: f64,
    pub aggressor_count: usize,
    pub eye_height_v: f64,
    pub eye_width_ui: f64,
    pub eye_width_ps: f64,
    pub deterministic_jitter_ps: f64,
    pub eye_opening_at_1e12_ui: f64,
    pub min_ber: f64,
    pub bathtub_ui: Vec<f64>,
    pub bathtub_ber: Vec<f64>,
}

/// PRBS-7/15/31 transient eye diagram + Peak Distortion Analysis (PDA) + statistical bathtub BER
/// down to `1e-12` driven directly by exact cascaded channel `S21(f)` and `K`-aggressor FEXT/NEXT.
#[allow(clippy::too_many_arguments)]
pub fn simulate_prbs_eye_and_bathtub(
    segments: &[CoupledLineSegment],
    z_ref_ohm: f64,
    v_swing_v: f64,
    bit_rate_gbps: f64,
    aggressor_count: usize,
    xtalk_coupling_amp_v: f64,
    noise_rms_v: f64,
    prbs: PrbsKind,
) -> Result<EyeBathtubReport, String> {
    if bit_rate_gbps <= 0.0 || v_swing_v <= 0.0 || noise_rms_v <= 0.0 {
        return Err("bit_rate_gbps, v_swing_v, and noise_rms_v must be > 0".into());
    }
    let ui_s = 1.0 / (bit_rate_gbps * 1.0e9);
    let spb = 16usize; // samples per UI
    let dt = ui_s / (spb as f64);
    let n_fft = 512usize;
    let df = 1.0 / ((n_fft as f64) * dt);

    let n_cond = segments[0].conductor_count()?;
    let mut h_spec = vec![C64::ZERO; n_fft];
    for k in 0..=(n_fft / 2) {
        let f = (k as f64) * df;
        let (smat, _) = evaluate_cascade_sparam(segments, f, z_ref_ohm)?;
        let s21 = C64::new(smat[n_cond][0].0, smat[n_cond][0].1);
        // Apply 1st-order TX bandwidth filter to model physical edge rate (0.35 / (0.25 * UI)).
        let bw = 1.4 / ui_s;
        let filt = C64::new(1.0, f / bw).inv();
        let val = s21.mul(filt);
        h_spec[k] = val;
        if k > 0 && k < n_fft / 2 {
            h_spec[n_fft - k] = val.conj();
        }
    }
    fft_radix2(&mut h_spec, true);

    // Build single-bit pulse response p(t) = convolve(h, rect_UI).
    let mut pulse = vec![0.0_f64; n_fft];
    for (i, pv) in pulse.iter_mut().enumerate() {
        let mut s = 0.0;
        let j0 = i.saturating_sub(spb - 1);
        for h in h_spec.iter().take(i + 1).skip(j0) {
            s += h.re;
        }
        *pv = s * (0.5 * v_swing_v);
    }

    // Locate main cursor peak index.
    let (cursor_idx, &cursor_val) = pulse
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
        .ok_or("empty pulse response")?;
    let half_span_ui = 12isize;
    let cursor_phase = cursor_idx % spb;

    // Worst-case PDA eye height, ISI spread, and statistical Gaussian BER bathtub across [0, 1 UI].
    let mut bathtub_ui = Vec::with_capacity(spb);
    let mut bathtub_ber = Vec::with_capacity(spb);
    let xtalk_worst = (aggressor_count as f64) * xtalk_coupling_amp_v.abs();

    let mut min_ber = 1.0_f64;
    let mut eye_height_v = 0.0_f64;
    let mut eye_open_bins = 0usize;
    let mut open_1e12_bins = 0usize;

    for bin in 0..spb {
        let offset_ui = (bin as f64) / (spb as f64);
        let center_idx = cursor_idx as isize - cursor_phase as isize + bin as isize;
        let sample_at = |ui_shift: isize| -> f64 {
            let idx = center_idx + ui_shift * (spb as isize);
            if idx >= 0 && (idx as usize) < n_fft {
                pulse[idx as usize]
            } else {
                0.0
            }
        };
        let main_c = sample_at(0).abs();
        let mut isi_sum = 0.0_f64;
        for u in -half_span_ui..=half_span_ui {
            if u != 0 {
                isi_sum += sample_at(u).abs();
            }
        }
        let margin = (main_c - isi_sum - xtalk_worst).max(0.0);
        if margin > eye_height_v {
            eye_height_v = margin;
        }
        if margin > 0.0 {
            eye_open_bins += 1;
        }
        // Statistical Gaussian BER at worst-case PDA corner: BER = 0.5 * erfc(margin / (sqrt(2) * sigma_v))
        let ber = if margin <= 0.0 {
            0.5
        } else {
            (0.5 * high_precision_erfc(margin / (std::f64::consts::SQRT_2 * noise_rms_v)))
                .clamp(1e-18, 0.5)
        };
        min_ber = min_ber.min(ber);
        if ber <= 1.0e-12 {
            open_1e12_bins += 1;
        }
        bathtub_ui.push(offset_ui);
        bathtub_ber.push(ber);
    }

    // Also run PRBS transient folding to measure deterministic zero-crossing jitter cleanly.
    let bits = generate_prbs_bits(prbs, 128, 0x5A);
    let mut wave = vec![0.0_f64; bits.len() * spb];
    for (bi, &bit) in bits.iter().enumerate() {
        let base = bi * spb;
        for (pi, &pv) in pulse.iter().take(12 * spb).enumerate() {
            if base + pi < wave.len() {
                wave[base + pi] += bit * pv;
            }
        }
    }
    let mut cross_phases = Vec::new();
    for wi in (20 * spb)..(wave.len() - 1) {
        if (wave[wi] <= 0.0 && wave[wi + 1] > 0.0) || (wave[wi] >= 0.0 && wave[wi + 1] < 0.0) {
            let frac = wave[wi].abs() / (wave[wi].abs() + wave[wi + 1].abs()).max(1e-12);
            let ph = ((wi % spb) as f64 + frac) / (spb as f64);
            cross_phases.push(ph);
        }
    }
    let dj_ui = if cross_phases.len() >= 2 {
        let min_p = cross_phases.iter().copied().fold(f64::INFINITY, f64::min);
        let max_p = cross_phases.iter().copied().fold(0.0_f64, f64::max);
        (max_p - min_p).clamp(0.0, 0.5)
    } else {
        0.0
    };
    let _ = cursor_val;
    let eye_width_ui = (eye_open_bins as f64) / (spb as f64);
    let eye_opening_at_1e12_ui = (open_1e12_bins as f64) / (spb as f64);
    Ok(EyeBathtubReport {
        prbs_kind: prbs,
        bit_rate_gbps,
        aggressor_count,
        eye_height_v: 2.0 * eye_height_v,
        eye_width_ui,
        eye_width_ps: eye_width_ui * ui_s * 1e12,
        deterministic_jitter_ps: dj_ui * ui_s * 1e12,
        eye_opening_at_1e12_ui,
        min_ber,
        bathtub_ui,
        bathtub_ber,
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
