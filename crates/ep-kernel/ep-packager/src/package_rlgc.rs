//! TODO V3-063 — Parametric 3D IC Package & 2.5D Silicon Interposer RLGC Co-Design.
//!
//! Models QFN, BGA, WLCSP, Flip-Chip C4 bumps, JEDEC multi-segment wirebond loops,
//! and 2.5D silicon interposer TSVs + RDL micro-traces with:
//! - Exact 3D filament partial inductance matrix `L_ij` via Neumann's integral + Rosa/Greenhouse
//!   self-inductance and exact Grover shared-vertex mutual inductance, Cholesky-verified `L > 0`.
//! - Symmetric diagonally dominant Maxwell capacitance matrix `C_ij`, Cholesky-verified `C > 0`.
//! - TSV coaxial oxide/depletion capacitance and frequency-dependent silicon substrate coupling loss.
//! - Junction-to-case (`theta_JC`) and junction-to-board (`theta_JB`) thermal resistance networks.
//! - Strict 1-to-1 silicon die-pad to PCB ball/pad port mapping (`DieToBallPortMap`).
//! - Effective return-path inductance `L_gnd_eff` and coupled `ep-circuit` transient SSN simulation.

use ep_circuit::{admission, Netlist, RailNortonStamp, TransientCircuit, TransientOptions};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::f64::consts::PI;

pub const MU0_H_PER_M: f64 = 4.0e-7 * PI;
pub const EPS0_F_PER_M: f64 = 8.854_187_812_8e-12;

/// 6-point Gauss-Legendre nodes and weights mapped to `[0, 1]`.
const GL6_NODES: [f64; 6] = [
    0.033_765_242_898_423_99,
    0.169_395_306_766_867_74,
    0.380_690_406_958_401_55,
    0.619_309_593_041_598_5,
    0.830_604_693_233_132_3,
    0.966_234_757_101_576,
];
const GL6_WEIGHTS: [f64; 6] = [
    0.085_662_246_189_585_17,
    0.180_380_786_524_069_3,
    0.233_956_967_286_345_52,
    0.233_956_967_286_345_52,
    0.180_380_786_524_069_3,
    0.085_662_246_189_585_17,
];

/// 3D Cartesian coordinate in millimeters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Vec3Mm {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3Mm {
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    fn to_m(self) -> [f64; 3] {
        [self.x * 1e-3, self.y * 1e-3, self.z * 1e-3]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageStyle {
    Qfn,
    Bga,
    Wlcsp,
    FlipChipC4,
    Interposer2p5D,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinSignalRole {
    Signal,
    Vdd,
    Vss,
    ThermalGnd,
}

/// JEDEC multi-segment wirebond loop specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WirebondSpec {
    pub ball_bond_mm: Vec3Mm,
    pub stitch_bond_mm: Vec3Mm,
    pub loop_height_mm: f64,
    pub wire_dia_um: f64,
    pub conductivity_s_per_m: f64,
    pub vertical_rise_frac: f64,
    pub segments_per_span: usize,
}

impl WirebondSpec {
    /// Generate discretized 3D polyline vertices in meters forming a JEDEC loop profile.
    pub fn polyline_points_m(&self) -> Result<Vec<[f64; 3]>, String> {
        if !self.wire_dia_um.is_finite()
            || self.wire_dia_um <= 0.0
            || !self.loop_height_mm.is_finite()
            || self.loop_height_mm <= 0.0
            || !self.conductivity_s_per_m.is_finite()
            || self.conductivity_s_per_m <= 0.0
            || !self.vertical_rise_frac.is_finite()
            || self.vertical_rise_frac <= 0.02
            || self.vertical_rise_frac >= 0.48
            || self.segments_per_span == 0
        {
            return Err("invalid wirebond geometry or material parameters".into());
        }
        let p0 = self.ball_bond_mm.to_m();
        let p3 = self.stitch_bond_mm.to_m();
        let z_peak = p0[2].max(p3[2]) + self.loop_height_mm * 1e-3;
        let dx = p3[0] - p0[0];
        let dy = p3[1] - p0[1];
        let span = (dx * dx + dy * dy).sqrt();
        if span <= 1e-9 {
            return Err("wirebond ball and stitch bond positions coincide".into());
        }
        // JEDEC 4-control-point profile: ball -> vertical kink -> flat crest -> stitch heel.
        let p1 = [
            p0[0] + dx * self.vertical_rise_frac * 0.25,
            p0[1] + dy * self.vertical_rise_frac * 0.25,
            z_peak,
        ];
        let p2 = [
            p0[0] + dx * (0.45 + 0.1 * self.vertical_rise_frac),
            p0[1] + dy * (0.45 + 0.1 * self.vertical_rise_frac),
            z_peak * 0.995 + p3[2] * 0.005,
        ];
        let anchors = [p0, p1, p2, p3];
        let mut pts = Vec::with_capacity(3 * self.segments_per_span + 1);
        pts.push(anchors[0]);
        for seg in 0..3 {
            let a = anchors[seg];
            let b = anchors[seg + 1];
            let n = if seg == 0 {
                (self.segments_per_span / 3).max(1)
            } else {
                self.segments_per_span
            };
            for k in 1..=n {
                let t = (k as f64) / (n as f64);
                pts.push([
                    a[0] + t * (b[0] - a[0]),
                    a[1] + t * (b[1] - a[1]),
                    a[2] + t * (b[2] - a[2]),
                ]);
            }
        }
        Ok(pts)
    }

    pub fn total_length_m(&self) -> f64 {
        let Ok(pts) = self.polyline_points_m() else {
            return 0.0;
        };
        pts.windows(2).map(|w| vec_len(vec_sub(w[1], w[0]))).sum()
    }

    /// Extract loop self-inductance (H) by summing exact Rosa segment self-inductances
    /// and Neumann / Grover mutual inductances across all 3D filament pairs.
    pub fn neumann_self_inductance_h(&self) -> Result<f64, String> {
        let pts = self.polyline_points_m()?;
        let r_m = (self.wire_dia_um * 1e-6) * 0.5;
        let segs: Vec<Filament3D> = pts
            .windows(2)
            .filter_map(|w| {
                let l = vec_len(vec_sub(w[1], w[0]));
                (l > 1e-12).then_some(Filament3D {
                    a: w[0],
                    b: w[1],
                    radius_m: r_m,
                })
            })
            .collect();
        let mut l_tot = 0.0_f64;
        for i in 0..segs.len() {
            l_tot += filament_self_l_h(&segs[i]);
            for j in (i + 1)..segs.len() {
                l_tot += 2.0 * filament_mutual_l_h(&segs[i], &segs[j]);
            }
        }
        Ok(l_tot)
    }
}

/// Analytic Rosa/Greenhouse straight-wire self-inductance:
/// `L_self = (mu_0 * l / (2*pi)) * [ln(2*l / r) - 0.75]`.
pub fn rosa_greenhouse_self_l_h(length_m: f64, radius_m: f64) -> Result<f64, String> {
    if !length_m.is_finite() || length_m <= 0.0 || !radius_m.is_finite() || radius_m <= 0.0 {
        return Err("length_m and radius_m must be finite and > 0".into());
    }
    if 2.0 * length_m <= radius_m {
        return Err("wire length must exceed radius/2 for Rosa/Greenhouse formula".into());
    }
    Ok((MU0_H_PER_M * length_m / (2.0 * PI)) * ((2.0 * length_m / radius_m).ln() - 0.75))
}

#[derive(Debug, Clone, Copy)]
struct Filament3D {
    a: [f64; 3],
    b: [f64; 3],
    radius_m: f64,
}

#[inline]
fn vec_sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn vec_dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn vec_len(a: [f64; 3]) -> f64 {
    vec_dot(a, a).sqrt()
}

/// Exact Rosa finite-length round-wire self-inductance (converges to `ln(2l/r) - 0.75` for `l >> r`).
fn filament_self_l_h(f: &Filament3D) -> f64 {
    let l = vec_len(vec_sub(f.b, f.a));
    if l <= 1e-12 {
        return 0.0;
    }
    let u = l / f.radius_m.max(1e-12);
    let inv_u = 1.0 / u;
    let term = (u + (1.0 + u * u).sqrt()).ln() - (1.0 + inv_u * inv_u).sqrt() + inv_u + 0.25;
    (MU0_H_PER_M * l / (2.0 * PI)) * term.max(1e-9)
}

/// Exact Neumann mutual-inductance integral between two 3D filaments.
/// Uses exact Grover analytical expression when segments share a vertex, avoiding the `1/r`
/// endpoint singularity, and 6x6 Gauss-Legendre quadrature otherwise.
fn filament_mutual_l_h(f1: &Filament3D, f2: &Filament3D) -> f64 {
    let d1 = vec_sub(f1.b, f1.a);
    let d2 = vec_sub(f2.b, f2.a);
    let l1 = vec_len(d1);
    let l2 = vec_len(d2);
    if l1 <= 1e-12 || l2 <= 1e-12 {
        return 0.0;
    }
    let dot_dir = vec_dot(d1, d2);
    let cos_theta = (dot_dir / (l1 * l2)).clamp(-1.0, 1.0);
    if cos_theta.abs() < 1e-14 {
        return 0.0;
    }

    let eps = 1e-9 * l1.max(l2);
    // Check shared vertex cases with orientation sign so Grover's formula handles bends exactly.
    let shared = if vec_len(vec_sub(f1.b, f2.a)) < eps {
        Some((f1.a, f2.b, cos_theta))
    } else if vec_len(vec_sub(f1.a, f2.b)) < eps {
        Some((f1.b, f2.a, cos_theta))
    } else if vec_len(vec_sub(f1.a, f2.a)) < eps {
        Some((f1.b, f2.b, -cos_theta))
    } else if vec_len(vec_sub(f1.b, f2.b)) < eps {
        Some((f1.a, f2.a, -cos_theta))
    } else {
        None
    };

    if let Some((far1, far2, c_eff)) = shared {
        let r_far = vec_len(vec_sub(far1, far2));
        let num = l1 + l2 + r_far;
        let den1 = (l1 + r_far - l2).max(1e-12 * num);
        let den2 = (l2 + r_far - l1).max(1e-12 * num);
        let m_abs = (MU0_H_PER_M / (4.0 * PI))
            * c_eff.abs()
            * (l1 * (num / den1).ln() + l2 * (num / den2).ln());
        return if c_eff >= 0.0 { m_abs } else { -m_abs };
    }

    // Disjoint filaments: 6x6 Gauss-Legendre Neumann integral with GMD floor.
    let gmd_sq = (0.7788 * f1.radius_m.min(f2.radius_m)).powi(2);
    let mut sum = 0.0_f64;
    for (iu, &u) in GL6_NODES.iter().enumerate() {
        let wu = GL6_WEIGHTS[iu];
        let p1 = [
            f1.a[0] + u * d1[0],
            f1.a[1] + u * d1[1],
            f1.a[2] + u * d1[2],
        ];
        for (iv, &v) in GL6_NODES.iter().enumerate() {
            let p2 = [
                f2.a[0] + v * d2[0],
                f2.a[1] + v * d2[1],
                f2.a[2] + v * d2[2],
            ];
            let dx = p1[0] - p2[0];
            let dy = p1[1] - p2[1];
            let dz = p1[2] - p2[2];
            let dist = (dx * dx + dy * dy + dz * dz + gmd_sq).sqrt();
            sum += wu * GL6_WEIGHTS[iv] / dist;
        }
    }
    (MU0_H_PER_M / (4.0 * PI)) * dot_dir * sum
}

/// Exact 1-to-1 silicon die pad (Track 5) to PCB package ball/pad (Track 7) mapping.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortMappingEntry {
    pub die_pad: String,
    pub pkg_ball: String,
    pub role: PinSignalRole,
    pub pos_die_mm: Vec3Mm,
    pub pos_ball_mm: Vec3Mm,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DieToBallPortMap {
    pub entries: Vec<PortMappingEntry>,
}

impl DieToBallPortMap {
    /// Fail-closed validation enforcing unique non-empty 1-to-1 die pad <-> package ball mapping.
    pub fn validate(&self) -> Result<(), String> {
        if self.entries.is_empty() {
            return Err("die-to-ball port map cannot be empty".into());
        }
        let mut die_pads = BTreeSet::new();
        let mut pkg_balls = BTreeSet::new();
        for e in &self.entries {
            if e.die_pad.trim().is_empty() || e.pkg_ball.trim().is_empty() {
                return Err("port map contains empty die_pad or pkg_ball identifier".into());
            }
            if !die_pads.insert(e.die_pad.as_str()) {
                return Err(format!(
                    "duplicate silicon die pad '{}' in DieToBallPortMap",
                    e.die_pad
                ));
            }
            if !pkg_balls.insert(e.pkg_ball.as_str()) {
                return Err(format!(
                    "duplicate package ball/pad '{}' in DieToBallPortMap",
                    e.pkg_ball
                ));
            }
        }
        Ok(())
    }
}

/// 2.5D Silicon Interposer TSV & fine-pitch RDL specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterposerSpec {
    pub tsv_radius_um: f64,
    pub oxide_thickness_um: f64,
    pub depletion_width_um: f64,
    pub si_thickness_um: f64,
    pub tsv_pitch_um: f64,
    pub si_conductivity_s_per_m: f64,
    pub si_eps_r: f64,
    pub ox_eps_r: f64,
    pub cu_conductivity_s_per_m: f64,
    pub rdl_width_um: f64,
    pub rdl_spacing_um: f64,
    pub rdl_thickness_um: f64,
    pub rdl_length_um: f64,
    pub rdl_ox_height_um: f64,
}

impl InterposerSpec {
    pub fn standard_si(si_conductivity_s_per_m: f64) -> Self {
        Self {
            tsv_radius_um: 5.0,
            oxide_thickness_um: 0.25,
            depletion_width_um: 0.50,
            si_thickness_um: 100.0,
            tsv_pitch_um: 40.0,
            si_conductivity_s_per_m,
            si_eps_r: 11.7,
            ox_eps_r: 3.9,
            cu_conductivity_s_per_m: 5.8e7,
            rdl_width_um: 2.0,
            rdl_spacing_um: 2.0,
            rdl_thickness_um: 1.5,
            rdl_length_um: 2_000.0,
            rdl_ox_height_um: 2.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterposerTsvRdlReport {
    pub freq_hz: f64,
    pub c_ox_f: f64,
    pub c_dep_f: f64,
    pub c_si_sub_f: f64,
    pub g_si_sub_s: f64,
    pub g_sub_eff_s: f64,
    pub c_sub_eff_f: f64,
    pub tsv_r_ohm: f64,
    pub tsv_l_h: f64,
    pub rdl_c_self_f_per_m: f64,
    pub rdl_c_mutual_f_per_m: f64,
    pub s21_db: f64,
}

fn agm(x_in: f64) -> f64 {
    let mut a = 1.0_f64;
    let mut b = x_in.max(1e-12);
    for _ in 0..32 {
        let next_a = 0.5 * (a + b);
        let next_b = (a * b).sqrt();
        if (next_a - next_b).abs() <= 1e-15 * next_a {
            return next_a;
        }
        a = next_a;
        b = next_b;
    }
    0.5 * (a + b)
}

/// Exact ratio `K(k') / K(k)` computed via arithmetic-geometric mean (AGM),
/// where `K(k) = pi / (2 * AGM(1, sqrt(1 - k^2)))`.
fn agm_elliptic_k_ratio(k_prime: f64, k: f64) -> f64 {
    agm(k_prime) / agm(k)
}

/// Extract TSV oxide/depletion/substrate coupling parameters, RDL per-unit-length Maxwell
/// capacitance (Sakurai-Tamaru 1983), and 2-port 50-ohm TSV+RDL insertion loss at `freq_hz`.
pub fn extract_interposer_tsv_rdl(
    spec: &InterposerSpec,
    freq_hz: f64,
) -> Result<InterposerTsvRdlReport, String> {
    if !freq_hz.is_finite()
        || freq_hz <= 0.0
        || spec.tsv_radius_um <= 0.0
        || spec.oxide_thickness_um <= 0.0
        || spec.depletion_width_um < 0.0
        || spec.si_thickness_um <= 0.0
        || spec.tsv_pitch_um <= 2.0 * (spec.tsv_radius_um + spec.oxide_thickness_um)
        || spec.si_conductivity_s_per_m < 0.0
        || spec.si_eps_r <= 0.0
        || spec.ox_eps_r <= 0.0
        || spec.cu_conductivity_s_per_m <= 0.0
        || spec.rdl_width_um <= 0.0
        || spec.rdl_spacing_um <= 0.0
        || spec.rdl_thickness_um <= 0.0
        || spec.rdl_length_um <= 0.0
        || spec.rdl_ox_height_um <= 0.0
    {
        return Err("invalid 2.5D interposer TSV/RDL geometry or frequency".into());
    }

    let r_tsv = spec.tsv_radius_um * 1e-6;
    let t_ox = spec.oxide_thickness_um * 1e-6;
    let t_dep = spec.depletion_width_um * 1e-6;
    let h_si = spec.si_thickness_um * 1e-6;
    let pitch = spec.tsv_pitch_um * 1e-6;
    let r_ox = r_tsv + t_ox;
    let r_dep = r_ox + t_dep;

    let c_ox_f = 2.0 * PI * EPS0_F_PER_M * spec.ox_eps_r * h_si / (r_ox / r_tsv).ln();
    let c_dep_f = if t_dep > 0.0 {
        2.0 * PI * EPS0_F_PER_M * spec.si_eps_r * h_si / (r_dep / r_ox).ln()
    } else {
        f64::INFINITY
    };
    let c_ins_f = if c_dep_f.is_finite() {
        1.0 / (1.0 / c_ox_f + 1.0 / c_dep_f)
    } else {
        c_ox_f
    };

    // Two-wire substrate conformal factor between adjacent TSVs.
    let acosh_arg = (pitch / (2.0 * r_dep)).max(1.000_1);
    let geom_factor = PI * h_si / acosh_arg.acosh();
    let g_si_sub_s = spec.si_conductivity_s_per_m * geom_factor;
    let c_si_sub_f = EPS0_F_PER_M * spec.si_eps_r * geom_factor;

    // Series combination of insulating liner `j*w*C_ins` and lossy silicon substrate `G_si + j*w*C_si`.
    let omega = 2.0 * PI * freq_hz;
    let y_ins = (0.0_f64, omega * c_ins_f);
    let y_sub = (g_si_sub_s, omega * c_si_sub_f);
    let y_sum = (y_ins.0 + y_sub.0, y_ins.1 + y_sub.1);
    let y_prod = (
        y_ins.0 * y_sub.0 - y_ins.1 * y_sub.1,
        y_ins.0 * y_sub.1 + y_ins.1 * y_sub.0,
    );
    let denom = (y_sum.0 * y_sum.0 + y_sum.1 * y_sum.1).max(1e-36);
    let y_eff_re = (y_prod.0 * y_sum.0 + y_prod.1 * y_sum.1) / denom;
    let y_eff_im = (y_prod.1 * y_sum.0 - y_prod.0 * y_sum.1) / denom;

    // TSV Cu resistance (with skin-effect blending) and Rosa self-inductance.
    let r_dc = h_si / (spec.cu_conductivity_s_per_m * PI * r_tsv * r_tsv);
    let delta_skin = (2.0 / (omega * MU0_H_PER_M * spec.cu_conductivity_s_per_m)).sqrt();
    let r_ac = h_si / (spec.cu_conductivity_s_per_m * 2.0 * PI * r_tsv * delta_skin.min(r_tsv));
    let tsv_r_ohm = (r_dc * r_dc + r_ac * r_ac).sqrt();
    let tsv_l_h = rosa_greenhouse_self_l_h(h_si, r_tsv)?;

    // First-principles coupled RDL capacitance per meter in homogeneous SiO2:
    // - Self-to-ground: Sakurai-Tamaru single-line C_g minus neighbor-shielded inner sidewall.
    // - Mutual coupling: exact parallel-plate sidewall (eps*t/s) + exact upper-half-space
    //   conformal coplanar-strip mapping (0.5 * eps * K(k') / K(k), Hilberg/Wen).
    let w = spec.rdl_width_um * 1e-6;
    let s = spec.rdl_spacing_um * 1e-6;
    let t = spec.rdl_thickness_um * 1e-6;
    let h = spec.rdl_ox_height_um * 1e-6;
    let w_h = w / h;
    let t_h = t / h;
    let eps_ox = EPS0_F_PER_M * spec.ox_eps_r;
    let k_cps = (s / (s + 2.0 * w)).clamp(1e-6, 1.0 - 1e-6);
    let k_prime = (1.0 - k_cps * k_cps).sqrt();
    let c_cps_top_half = 0.5 * eps_ox * agm_elliptic_k_ratio(k_prime, k_cps);
    let c_sidewall = eps_ox * (t / s);
    let c_m = (c_sidewall + c_cps_top_half).max(0.0);
    let c_g = (eps_ox * (1.15 * w_h + 2.80 * t_h.powf(0.222) - 0.5 * t_h)).max(0.1 * eps_ox);
    let rdl_c_self_f_per_m = c_g + c_m;
    let rdl_c_mutual_f_per_m = c_m;

    // 2-port pi-network ABCD insertion loss with Z0 = 50 Ohm: TSV series Z + shunt Y_sub_eff + RDL series R.
    let l_rdl = spec.rdl_length_um * 1e-6;
    let r_rdl = l_rdl / (spec.cu_conductivity_s_per_m * w * t);
    let z_re = tsv_r_ohm + r_rdl;
    let z_im = omega * tsv_l_h;
    // Half shunt at each side for symmetric pi model of TSV substrate coupling.
    let y_re = 0.5 * y_eff_re;
    let y_im = 0.5 * y_eff_im;
    // S21 = 2 / (A + B/Z0 + C*Z0 + D) for symmetric pi: A = D = 1 + Z*Y, B = Z, C = 2Y + Z*Y^2
    let z0 = 50.0_f64;
    let zy = (z_re * y_re - z_im * y_im, z_re * y_im + z_im * y_re);
    let a = (1.0 + zy.0, zy.1);
    let zy2 = (zy.0 * y_re - zy.1 * y_im, zy.0 * y_im + zy.1 * y_re);
    let c = (2.0 * y_re + zy2.0, 2.0 * y_im + zy2.1);
    let d_re = 2.0 * a.0 + z_re / z0 + c.0 * z0;
    let d_im = 2.0 * a.1 + z_im / z0 + c.1 * z0;
    let s21_mag = 2.0 / (d_re * d_re + d_im * d_im).sqrt().max(1e-18);
    let s21_db = 20.0 * s21_mag.clamp(1e-12, 1.0).log10();

    Ok(InterposerTsvRdlReport {
        freq_hz,
        c_ox_f,
        c_dep_f,
        c_si_sub_f,
        g_si_sub_s,
        g_sub_eff_s: y_eff_re,
        c_sub_eff_f: y_eff_im / omega,
        tsv_r_ohm,
        tsv_l_h,
        rdl_c_self_f_per_m,
        rdl_c_mutual_f_per_m,
        s21_db,
    })
}

/// Parametric 3D IC package geometry descriptor across QFN, BGA, WLCSP, Flip-Chip C4, and 2.5D.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageGeometrySpec {
    pub style: PackageStyle,
    pub name: String,
    pub die_size_mm: [f64; 2],
    pub die_thickness_um: f64,
    pub body_size_mm: [f64; 2],
    pub substrate_thickness_um: f64,
    pub substrate_er: f64,
    pub array_rows: usize,
    pub array_cols: usize,
    pub pitch_um: f64,
    pub ball_dia_um: f64,
    pub standoff_um: f64,
    pub has_exposed_thermal_pad: bool,
    pub thermal_ball_count: usize,
    pub has_heat_spreader_lid: bool,
    pub tim_thickness_um: f64,
    pub tim_k_w_mk: f64,
    pub ports: Vec<PortMappingEntry>,
    pub interposer: Option<InterposerSpec>,
}

impl PackageGeometrySpec {
    pub fn qfn_sample(has_exposed_thermal_pad: bool) -> Self {
        let mut ports = Vec::new();
        let n_per_side = 4usize;
        let half_body = 2.5_f64;
        let half_die = 1.2_f64;
        for s in 0..4 {
            for k in 0..n_per_side {
                let idx = s * n_per_side + k;
                let t = -0.9 + (k as f64) * 0.6;
                let (bx, by, dx, dy) = match s {
                    0 => (t, -half_body, t * 0.6, -half_die),
                    1 => (half_body, t, half_die, t * 0.6),
                    2 => (-t, half_body, -t * 0.6, half_die),
                    _ => (-half_body, -t, -half_die, -t * 0.6),
                };
                let role = if idx % 4 == 3 {
                    PinSignalRole::Vss
                } else if idx % 4 == 2 {
                    PinSignalRole::Vdd
                } else {
                    PinSignalRole::Signal
                };
                ports.push(PortMappingEntry {
                    die_pad: format!("PAD_{idx}"),
                    pkg_ball: format!("P{}", idx + 1),
                    role,
                    pos_die_mm: Vec3Mm::new(dx, dy, 0.25),
                    pos_ball_mm: Vec3Mm::new(bx, by, 0.0),
                });
            }
        }
        Self {
            style: PackageStyle::Qfn,
            name: if has_exposed_thermal_pad {
                "QFN16-EP".into()
            } else {
                "QFN16-NOEP".into()
            },
            die_size_mm: [2.4, 2.4],
            die_thickness_um: 250.0,
            body_size_mm: [5.0, 5.0],
            substrate_thickness_um: 150.0,
            substrate_er: 3.8,
            array_rows: 4,
            array_cols: 4,
            pitch_um: 600.0,
            ball_dia_um: 250.0,
            standoff_um: 50.0,
            has_exposed_thermal_pad,
            thermal_ball_count: 0,
            has_heat_spreader_lid: false,
            tim_thickness_um: 50.0,
            tim_k_w_mk: 4.0,
            ports,
            interposer: None,
        }
    }

    pub fn bga_sample(
        rows: usize,
        cols: usize,
        sig_per_group: usize,
        gnd_per_group: usize,
        pitch_mm: f64,
    ) -> Self {
        let rows = rows.max(2);
        let cols = cols.max(2);
        let grp = (sig_per_group + gnd_per_group).max(1);
        let mut ports = Vec::new();
        let row_names = [
            "A", "B", "C", "D", "E", "F", "G", "H", "J", "K", "L", "M", "N", "P", "R", "T",
        ];
        let mut gnd_count = 0usize;
        for r in 0..rows {
            for c in 0..cols {
                let idx = r * cols + c;
                let x = (c as f64 - (cols - 1) as f64 * 0.5) * pitch_mm;
                let y = (r as f64 - (rows - 1) as f64 * 0.5) * pitch_mm;
                let is_gnd = if gnd_per_group > 0 && idx % grp == (grp - 1) {
                    true
                } else {
                    gnd_per_group > 1 && ((r + c) % 2 == 1) && (idx % grp >= sig_per_group)
                };
                // Deterministic balanced checkerboard when ratio is 1:1.
                let role = if sig_per_group == gnd_per_group && gnd_per_group > 0 {
                    if (r + c) % 2 == 1 {
                        gnd_count += 1;
                        PinSignalRole::Vss
                    } else {
                        PinSignalRole::Signal
                    }
                } else if is_gnd {
                    gnd_count += 1;
                    PinSignalRole::Vss
                } else {
                    PinSignalRole::Signal
                };
                let rname = row_names[r % row_names.len()];
                ports.push(PortMappingEntry {
                    die_pad: format!("D_{r}_{c}"),
                    pkg_ball: format!("{rname}{}", c + 1),
                    role,
                    pos_die_mm: Vec3Mm::new(x * 0.55, y * 0.55, 0.45),
                    pos_ball_mm: Vec3Mm::new(x, y, 0.0),
                });
            }
        }
        Self {
            style: PackageStyle::Bga,
            name: format!("BGA{}x{}-{sig_per_group}S{gnd_per_group}G", rows, cols),
            die_size_mm: [pitch_mm * cols as f64 * 0.7, pitch_mm * rows as f64 * 0.7],
            die_thickness_um: 300.0,
            body_size_mm: [pitch_mm * cols as f64 + 1.0, pitch_mm * rows as f64 + 1.0],
            substrate_thickness_um: 250.0,
            substrate_er: 4.0,
            array_rows: rows,
            array_cols: cols,
            pitch_um: pitch_mm * 1000.0,
            ball_dia_um: pitch_mm * 550.0,
            standoff_um: pitch_mm * 420.0,
            has_exposed_thermal_pad: false,
            thermal_ball_count: gnd_count,
            has_heat_spreader_lid: true,
            tim_thickness_um: 40.0,
            tim_k_w_mk: 6.0,
            ports,
            interposer: None,
        }
    }

    pub fn wlcsp_sample() -> Self {
        let mut s = Self::bga_sample(3, 3, 1, 1, 0.35);
        s.style = PackageStyle::Wlcsp;
        s.name = "WLCSP9".into();
        s.substrate_thickness_um = 25.0;
        s.die_thickness_um = 200.0;
        s.standoff_um = 140.0;
        s.ball_dia_um = 190.0;
        s.has_heat_spreader_lid = false;
        s.tim_thickness_um = 10.0; // Minimal backside passivation / surface contact layer
        s.body_size_mm = s.die_size_mm;
        for p in &mut s.ports {
            p.pos_die_mm = Vec3Mm::new(p.pos_ball_mm.x, p.pos_ball_mm.y, 0.16);
        }
        s
    }

    pub fn flip_chip_c4_sample() -> Self {
        let mut s = Self::bga_sample(4, 4, 2, 1, 0.18);
        s.style = PackageStyle::FlipChipC4;
        s.name = "FC-C4-16".into();
        s.substrate_thickness_um = 200.0;
        s.standoff_um = 80.0;
        s.ball_dia_um = 90.0;
        s.has_heat_spreader_lid = true;
        s.tim_thickness_um = 30.0;
        s.tim_k_w_mk = 8.0;
        for p in &mut s.ports {
            p.pos_die_mm = Vec3Mm::new(p.pos_ball_mm.x, p.pos_ball_mm.y, 0.28);
        }
        s
    }

    pub fn interposer_2p5d_sample(si_conductivity_s_per_m: f64) -> Self {
        let mut s = Self::flip_chip_c4_sample();
        s.style = PackageStyle::Interposer2p5D;
        s.name = "SiInterposer-2.5D".into();
        s.interposer = Some(InterposerSpec::standard_si(si_conductivity_s_per_m));
        s
    }
}

/// Complete extracted IC package + 2.5D interposer RLGC & thermal report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageRlgcReport {
    pub package_name: String,
    pub style: PackageStyle,
    pub port_map_count: usize,
    pub signal_indices: Vec<usize>,
    pub ground_indices: Vec<usize>,
    pub r_diag_ohm: Vec<f64>,
    pub l_matrix_h: Vec<Vec<f64>>,
    pub c_maxwell_f: Vec<Vec<f64>>,
    pub l_spd_verified: bool,
    pub c_spd_verified: bool,
    pub l_gnd_eff_h: f64,
    pub l_sig_avg_h: f64,
    pub theta_jc_k_per_w: f64,
    pub theta_jb_k_per_w: f64,
    pub interposer_report: Option<InterposerTsvRdlReport>,
}

/// Exact Cholesky factorization check (`A = L * L^T`) proving strict positive definiteness.
pub fn verify_cholesky_spd(mat: &[Vec<f64>]) -> Result<(), String> {
    let n = mat.len();
    if n == 0 || mat.iter().any(|r| r.len() != n) {
        return Err("matrix must be non-empty and square for Cholesky check".into());
    }
    let mut l = vec![vec![0.0_f64; n]; n];
    for i in 0..n {
        for j in 0..=i {
            let mut sum = mat[i][j];
            if !sum.is_finite() {
                return Err(format!("non-finite matrix entry at ({i},{j})"));
            }
            for k in 0..j {
                sum -= l[i][k] * l[j][k];
            }
            if i == j {
                if sum <= 0.0 {
                    return Err(format!(
                        "matrix is not positive definite: pivot ({i},{i}) = {sum:.6e} <= 0"
                    ));
                }
                l[i][j] = sum.sqrt();
            } else {
                l[i][j] = sum / l[j][j];
            }
        }
    }
    Ok(())
}

/// Invert a small symmetric positive-definite matrix using Cholesky factorization.
fn invert_spd(mat: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, String> {
    let n = mat.len();
    let mut l = vec![vec![0.0_f64; n]; n];
    for i in 0..n {
        for j in 0..=i {
            let mut sum = mat[i][j];
            for k in 0..j {
                sum -= l[i][k] * l[j][k];
            }
            if i == j {
                if sum <= 0.0 || !sum.is_finite() {
                    return Err("SPD inversion failed: non-positive pivot".into());
                }
                l[i][j] = sum.sqrt();
            } else {
                l[i][j] = sum / l[j][j];
            }
        }
    }
    let mut inv = vec![vec![0.0_f64; n]; n];
    for rhs_col in 0..n {
        let mut y = vec![0.0_f64; n];
        for i in 0..n {
            let mut s = if i == rhs_col { 1.0 } else { 0.0 };
            for k in 0..i {
                s -= l[i][k] * y[k];
            }
            y[i] = s / l[i][i];
        }
        let mut x = vec![0.0_f64; n];
        for i in (0..n).rev() {
            let mut s = y[i];
            for k in (i + 1)..n {
                s -= l[k][i] * x[k];
            }
            x[i] = s / l[i][i];
        }
        for (row_inv, &val) in inv.iter_mut().zip(x.iter()) {
            row_inv[rhs_col] = val;
        }
    }
    Ok(inv)
}

/// Extract coupled 3D Neumann `L_ij`, Maxwell `C_ij`, `theta_JC`/`theta_JB`, and `L_gnd_eff`.
pub fn extract_package_rlgc(spec: &PackageGeometrySpec) -> Result<PackageRlgcReport, String> {
    if spec.die_size_mm[0] <= 0.0
        || spec.die_size_mm[1] <= 0.0
        || spec.body_size_mm[0] <= 0.0
        || spec.body_size_mm[1] <= 0.0
        || spec.die_thickness_um <= 0.0
        || spec.substrate_thickness_um <= 0.0
        || spec.substrate_er <= 0.0
        || spec.pitch_um <= 0.0
        || spec.ball_dia_um <= 0.0
        || spec.standoff_um <= 0.0
        || spec.array_rows == 0
        || spec.array_cols == 0
        || spec.tim_thickness_um <= 0.0
        || spec.tim_k_w_mk <= 0.0
    {
        return Err("package geometry dimensions and material properties must be > 0".into());
    }

    let port_map = DieToBallPortMap {
        entries: spec.ports.clone(),
    };
    port_map.validate()?;

    let n = spec.ports.len();
    let wire_r_m = match spec.style {
        PackageStyle::Qfn => 12.5e-6, // 25 um bond wire
        PackageStyle::Bga => (spec.ball_dia_um * 1e-6 * 0.22).max(20e-6),
        PackageStyle::Wlcsp => (spec.ball_dia_um * 1e-6 * 0.35).max(25e-6),
        PackageStyle::FlipChipC4 | PackageStyle::Interposer2p5D => {
            (spec.ball_dia_um * 1e-6 * 0.35).max(12e-6)
        }
    };
    let cu_sigma = 5.8e7_f64;

    // Build 3D conductor filament chains from die pad to package ball.
    let mut chains: Vec<Vec<Filament3D>> = Vec::with_capacity(n);
    let mut r_diag_ohm = Vec::with_capacity(n);
    let mut lens_m = Vec::with_capacity(n);
    let mut signal_indices = Vec::new();
    let mut ground_indices = Vec::new();

    for (idx, port) in spec.ports.iter().enumerate() {
        match port.role {
            PinSignalRole::Signal => signal_indices.push(idx),
            PinSignalRole::Vss | PinSignalRole::ThermalGnd => ground_indices.push(idx),
            PinSignalRole::Vdd => {}
        }
        let pts = match spec.style {
            PackageStyle::Qfn => {
                let wb = WirebondSpec {
                    ball_bond_mm: port.pos_die_mm,
                    stitch_bond_mm: port.pos_ball_mm,
                    loop_height_mm: 0.22,
                    wire_dia_um: 25.0,
                    conductivity_s_per_m: 4.1e7,
                    vertical_rise_frac: 0.20,
                    segments_per_span: 2,
                };
                wb.polyline_points_m()?
            }
            PackageStyle::Bga => {
                // Die bump -> lateral substrate trace -> vertical solder ball to PCB pad.
                let pd = port.pos_die_mm.to_m();
                let pb = port.pos_ball_mm.to_m();
                let z_sub = (spec.standoff_um * 1e-6).min(pd[2]);
                vec![pd, [pb[0], pb[1], z_sub], pb]
            }
            PackageStyle::Wlcsp | PackageStyle::FlipChipC4 | PackageStyle::Interposer2p5D => {
                vec![port.pos_die_mm.to_m(), port.pos_ball_mm.to_m()]
            }
        };
        let mut chain = Vec::new();
        let mut total_l = 0.0_f64;
        for w in pts.windows(2) {
            let l = vec_len(vec_sub(w[1], w[0]));
            if l > 1e-12 {
                total_l += l;
                chain.push(Filament3D {
                    a: w[0],
                    b: w[1],
                    radius_m: wire_r_m,
                });
            }
        }
        let r_dc = total_l / (cu_sigma * PI * wire_r_m * wire_r_m);
        r_diag_ohm.push(r_dc.max(1e-4));
        lens_m.push(total_l);
        chains.push(chain);
    }

    // Extract symmetric partial inductance matrix L_ij.
    let mut l_mat = vec![vec![0.0_f64; n]; n];
    for i in 0..n {
        let mut l_ii = 0.0_f64;
        for a in 0..chains[i].len() {
            l_ii += filament_self_l_h(&chains[i][a]);
            for b in (a + 1)..chains[i].len() {
                l_ii += 2.0 * filament_mutual_l_h(&chains[i][a], &chains[i][b]);
            }
        }
        l_mat[i][i] = l_ii;
        for j in (i + 1)..n {
            let mut m_ij = 0.0_f64;
            for fa in &chains[i] {
                for fb in &chains[j] {
                    m_ij += filament_mutual_l_h(fa, fb);
                }
            }
            l_mat[i][j] = m_ij;
            l_mat[j][i] = m_ij;
        }
    }

    // Extract symmetric diagonally dominant Maxwell capacitance matrix C_ij.
    let eps_eff = EPS0_F_PER_M * (0.5 * (spec.substrate_er + 1.0));
    let mut c_mat = vec![vec![0.0_f64; n]; n];
    for i in 0..n {
        let mid_i = mid_point(&spec.ports[i]);
        let h_gnd = ((spec.standoff_um + spec.substrate_thickness_um * 0.5) * 1e-6).max(30e-6);
        let c_self_gnd =
            (2.0 * PI * eps_eff * lens_m[i]) / ((2.0 * h_gnd / wire_r_m).max(1.2)).ln();
        c_mat[i][i] += c_self_gnd;
        for j in (i + 1)..n {
            let mid_j = mid_point(&spec.ports[j]);
            let sep_m = vec_len(vec_sub(mid_i, mid_j)).max(2.2 * wire_r_m);
            let l_ov = 0.5 * (lens_m[i] + lens_m[j]);
            let c_m = (PI * eps_eff * l_ov) / ((sep_m / (2.0 * wire_r_m)).max(1.05)).acosh();
            // Maxwell matrix form: negative off-diagonals, added to both diagonals -> strict SPD.
            c_mat[i][j] = -c_m;
            c_mat[j][i] = -c_m;
            c_mat[i][i] += c_m;
            c_mat[j][j] += c_m;
        }
    }

    verify_cholesky_spd(&l_mat).map_err(|e| format!("inductance matrix L failed SPD: {e}"))?;
    verify_cholesky_spd(&c_mat)
        .map_err(|e| format!("Maxwell capacitance matrix C failed SPD: {e}"))?;

    // Compute exact effective return-path inductance L_gnd_eff from coupled L_GG and L_GS.
    let l_gnd_eff_h = if ground_indices.is_empty() {
        f64::INFINITY
    } else {
        let ng = ground_indices.len();
        let mut l_gg = vec![vec![0.0_f64; ng]; ng];
        for (a, &gi) in ground_indices.iter().enumerate() {
            for (b, &gj) in ground_indices.iter().enumerate() {
                l_gg[a][b] = l_mat[gi][gj];
            }
        }
        let l_gg_inv = invert_spd(&l_gg)?;
        let mut denom = 0.0_f64;
        for row in &l_gg_inv {
            for &val in row {
                denom += val;
            }
        }
        let mut coupling_term = 0.0_f64;
        if !signal_indices.is_empty() {
            let ns = signal_indices.len() as f64;
            for (a, &gi) in ground_indices.iter().enumerate() {
                let row_sum_inv: f64 = l_gg_inv[a].iter().sum();
                let mut l_gs_avg = 0.0_f64;
                for &si in &signal_indices {
                    l_gs_avg += l_mat[gi][si];
                }
                l_gs_avg /= ns;
                coupling_term += row_sum_inv * l_gs_avg;
            }
        }
        ((1.0 - coupling_term) / denom).max(1e-13)
    };

    let l_sig_avg_h = if signal_indices.is_empty() {
        0.0
    } else {
        signal_indices.iter().map(|&i| l_mat[i][i]).sum::<f64>() / signal_indices.len() as f64
    };

    // Thermal resistance network: theta_JC and theta_JB (K/W).
    let a_die = (spec.die_size_mm[0] * spec.die_size_mm[1]) * 1e-6;
    let a_body = (spec.body_size_mm[0] * spec.body_size_mm[1]) * 1e-6;
    let r_die_si = (spec.die_thickness_um * 1e-6) / (148.0 * a_die);
    let r_tim = (spec.tim_thickness_um * 1e-6) / (spec.tim_k_w_mk * a_die);
    let r_lid = if spec.has_heat_spreader_lid {
        0.001 / (390.0 * (a_die * a_body).sqrt())
    } else if spec.style == PackageStyle::Wlcsp {
        // WLCSP has an exposed bare-silicon backside with no mold-compound top cap.
        0.0
    } else {
        0.0008 / (0.85 * a_body) // Mold compound top cap
    };
    let theta_jc_k_per_w = r_die_si + r_tim + r_lid;

    let a_ball = PI * (spec.ball_dia_um * 1e-6 * 0.5).powi(2);
    let r_single_ball = (spec.standoff_um * 1e-6) / (50.0 * a_ball); // SnAgCu solder k ~ 50 W/mK
    let n_eff_balls = (ground_indices.len() + spec.thermal_ball_count).max(1) as f64
        + 0.2 * signal_indices.len() as f64;
    let r_balls = r_single_ball / n_eff_balls;
    let r_sub = (spec.substrate_thickness_um * 1e-6) / (2.5 * (a_die * a_body).sqrt());
    let r_interposer = spec
        .interposer
        .as_ref()
        .map(|ip| (ip.si_thickness_um * 1e-6) / (148.0 * a_die))
        .unwrap_or(0.0);
    let r_path_bga = 0.5 * r_die_si + r_interposer + r_sub + r_balls;
    let theta_jb_k_per_w = if spec.has_exposed_thermal_pad {
        let a_ep = 0.45 * a_die;
        let r_ep = (spec.standoff_um * 1e-6 + 0.025e-3) / (50.0 * a_ep) + 0.5 * r_die_si;
        1.0 / (1.0 / r_path_bga + 1.0 / r_ep)
    } else {
        r_path_bga
    };

    let interposer_report = match &spec.interposer {
        Some(ip) => Some(extract_interposer_tsv_rdl(ip, 5.0e9)?),
        None => None,
    };

    Ok(PackageRlgcReport {
        package_name: spec.name.clone(),
        style: spec.style,
        port_map_count: n,
        signal_indices,
        ground_indices,
        r_diag_ohm,
        l_matrix_h: l_mat,
        c_maxwell_f: c_mat,
        l_spd_verified: true,
        c_spd_verified: true,
        l_gnd_eff_h,
        l_sig_avg_h,
        theta_jc_k_per_w,
        theta_jb_k_per_w,
        interposer_report,
    })
}

fn mid_point(p: &PortMappingEntry) -> [f64; 3] {
    let a = p.pos_die_mm.to_m();
    let b = p.pos_ball_mm.to_m();
    [
        0.5 * (a[0] + b[0]),
        0.5 * (a[1] + b[1]),
        0.5 * (a[2] + b[2]),
    ]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SsnScenarioConfig {
    pub switching_drivers: usize,
    pub v_dd_v: f64,
    pub v_il_threshold_v: f64,
    pub edge_ps: f64,
    pub r_driver_ohm: f64,
    pub c_load_per_pin_f: f64,
    pub pcb_trace_l_h: f64,
    pub pcb_trace_r_ohm: f64,
    pub pcb_trace_c_f: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SsnTransientReport {
    pub l_gnd_eff_nh: f64,
    pub peak_di_dt_a_per_s: f64,
    pub analytic_v_bounce_v: f64,
    pub peak_v_bounce_v: f64,
    pub noise_margin_v: f64,
    pub v_il_threshold_v: f64,
    pub noise_margin_collapsed: bool,
    pub time_ps: Vec<f64>,
    pub v_bounce_waveform_v: Vec<f64>,
}

/// Coupled Die -> Package (`L_sig`, `L_gnd_eff`, `C_pkg`) -> 4L PCB breakout (`L_pcb`, `R_pcb`, `C_pcb`)
/// transient simultaneous switching noise (SSN) simulation using `ep-circuit::TransientCircuit`.
pub fn simulate_die_package_pcb_ssn(
    pkg: &PackageRlgcReport,
    cfg: &SsnScenarioConfig,
) -> Result<SsnTransientReport, String> {
    if !pkg.l_spd_verified || !pkg.c_spd_verified || !pkg.l_gnd_eff_h.is_finite() {
        return Err(
            "package RLGC report must be SPD-verified with finite return inductance".into(),
        );
    }
    if cfg.switching_drivers == 0
        || cfg.v_dd_v <= 0.0
        || cfg.v_il_threshold_v <= 0.0
        || cfg.edge_ps <= 0.0
        || cfg.r_driver_ohm <= 0.0
        || cfg.c_load_per_pin_f <= 0.0
    {
        return Err("invalid SSN scenario configuration".into());
    }
    let n_sw = cfg.switching_drivers as f64;
    let c_pkg_eff = pkg
        .signal_indices
        .iter()
        .map(|&i| pkg.c_maxwell_f[i][i])
        .sum::<f64>()
        .max(0.2e-12);
    let r_pkg_eff = (pkg
        .signal_indices
        .iter()
        .map(|&i| pkg.r_diag_ohm[i])
        .sum::<f64>()
        / pkg.signal_indices.len().max(1) as f64)
        / n_sw;
    let l_sig_eff = (pkg.l_sig_avg_h / n_sw).max(1e-12);
    let l_gnd_eff = pkg.l_gnd_eff_h.max(1e-13);
    let r_gnd_eff = if pkg.ground_indices.is_empty() {
        0.5
    } else {
        let inv_sum: f64 = pkg
            .ground_indices
            .iter()
            .map(|&i| 1.0 / pkg.r_diag_ohm[i])
            .sum();
        1.0 / inv_sum.max(1e-6)
    };

    let mut nl = Netlist::new(&["gnd", "vdd_board", "vss_die", "die_pad", "pcb_load"]);
    nl.add_v_source("vdd_board", "gnd", cfg.v_dd_v, "Vdd");
    let mut tc = TransientCircuit::new(nl);
    // Die VSS return via effective coupled parallel ground balls.
    tc.add_inductor(
        "vss_die",
        "gnd",
        l_gnd_eff,
        r_gnd_eff,
        Some(0.0),
        "L_gnd_eff",
    )
    .map_err(|e| e.to_string())?;
    // Package signal + 4L PCB breakout trace inductance in series to load.
    tc.add_inductor(
        "die_pad",
        "pcb_load",
        l_sig_eff + cfg.pcb_trace_l_h / n_sw,
        r_pkg_eff + cfg.pcb_trace_r_ohm / n_sw,
        Some(0.0),
        "L_pkg_pcb_sig",
    )
    .map_err(|e| e.to_string())?;
    tc.add_capacitor("die_pad", "gnd", c_pkg_eff, Some(cfg.v_dd_v), "C_pkg_die")
        .map_err(|e| e.to_string())?;
    tc.add_capacitor(
        "pcb_load",
        "gnd",
        n_sw * (cfg.c_load_per_pin_f + cfg.pcb_trace_c_f),
        Some(cfg.v_dd_v),
        "C_pcb_load",
    )
    .map_err(|e| e.to_string())?;

    let vdd_idx = tc.node_index("vdd_board").unwrap();
    let vss_die_idx = tc.node_index("vss_die").unwrap();
    let die_pad_idx = tc.node_index("die_pad").unwrap();

    let r_on_eff = (cfg.r_driver_ohm / n_sw).max(0.2);
    let opts = TransientOptions::default();
    let init_stamp = RailNortonStamp {
        label: "ssn_drivers".into(),
        pin_node: die_pad_idx,
        vdd_node: vdd_idx,
        vss_node: vss_die_idx,
        g_pu: 1.0 / r_on_eff,
        g_pd: 0.0,
        g_leak: 1e-12,
    };
    let mut st = tc
        .initialize(&[init_stamp], &opts, admission())
        .map_err(|e| e.to_string())?;

    let tau_s = (cfg.edge_ps * 1e-12).max(20e-12);
    let dt_s = (tau_s / 20.0).max(2e-12);
    let mut peak_v_bounce = 0.0_f64;
    let mut peak_di_dt = 0.0_f64;
    let mut prev_i = 0.0_f64;
    let mut time_ps = Vec::with_capacity(140);
    let mut v_bounce_waveform_v = Vec::with_capacity(140);

    for step_k in 1..=140 {
        let t_s = (step_k as f64) * dt_s;
        let alpha = (1.0 - t_s / tau_s).clamp(0.0, 1.0);
        let g_pd = (1.0 - alpha) / r_on_eff;
        let stamp = RailNortonStamp {
            label: "ssn_drivers".into(),
            pin_node: die_pad_idx,
            vdd_node: vdd_idx,
            vss_node: vss_die_idx,
            g_pu: alpha / r_on_eff,
            g_pd,
            g_leak: 1e-12,
        };
        tc.step(&mut st, dt_s, &[stamp], &opts)
            .map_err(|e| e.to_string())?;
        let v_pad = TransientCircuit::node_voltage(&st, die_pad_idx);
        let v_vss = TransientCircuit::node_voltage(&st, vss_die_idx);
        let i_pd = (v_pad - v_vss) * g_pd;
        let di_dt = ((i_pd - prev_i) / dt_s).abs();
        prev_i = i_pd;
        if di_dt > peak_di_dt {
            peak_di_dt = di_dt;
        }
        let vb = v_vss.abs();
        if vb > peak_v_bounce {
            peak_v_bounce = vb;
        }
        time_ps.push(t_s * 1e12);
        v_bounce_waveform_v.push(v_vss);
    }

    let analytic_v_bounce_v = l_gnd_eff * peak_di_dt;
    let noise_margin_v = cfg.v_il_threshold_v - peak_v_bounce;
    Ok(SsnTransientReport {
        l_gnd_eff_nh: l_gnd_eff * 1e9,
        peak_di_dt_a_per_s: peak_di_dt,
        analytic_v_bounce_v,
        peak_v_bounce_v: peak_v_bounce,
        noise_margin_v,
        v_il_threshold_v: cfg.v_il_threshold_v,
        noise_margin_collapsed: noise_margin_v <= 0.0,
        time_ps,
        v_bounce_waveform_v,
    })
}
