//! Quasi-TEM Transmission Line Extractor backed by the 2D FIT/FVM Laplace solver.
//! Computes true inhomogeneous C and vacuum C0 matrices -> L = mu0 * eps0 * C0^-1,
//! Z0, eps_eff, differential/common-mode impedances, and 2-port S-parameters.

use crate::solver_2d::{
    build_snapped_axis, extract_maxwell_capacitance_2d, BoundaryKind, Grid2D, C0_M_PER_S,
    EPS0_F_PER_M, MU0_H_PER_M,
};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrossSectionKind {
    Microstrip,
    Stripline,
    DifferentialMicrostrip,
    CoplanarWaveguide,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransmissionLineRequest {
    pub kind: CrossSectionKind,
    /// Trace width in millimeters.
    pub trace_width_mm: f64,
    /// Copper thickness in millimeters.
    #[serde(default = "default_copper_mm")]
    pub copper_thickness_mm: f64,
    /// Dielectric thickness from trace bottom to reference ground plane in millimeters.
    pub substrate_height_mm: f64,
    /// Upper dielectric height for stripline (ignored for microstrip/CPW).
    #[serde(default = "default_upper_height_mm")]
    pub upper_height_mm: f64,
    /// Edge-to-edge trace spacing (diff pair) or ground gap (CPW) in millimeters.
    #[serde(default = "default_spacing_mm")]
    pub spacing_mm: f64,
    /// Substrate relative permittivity.
    pub substrate_er: f64,
    /// Dielectric loss tangent.
    #[serde(default = "default_tan_delta")]
    pub tan_delta: f64,
    /// Line length for S-parameter evaluation in millimeters.
    #[serde(default = "default_length_mm")]
    pub length_mm: f64,
    /// Evaluation frequency in GHz for R(f), G(f), and S-parameters.
    #[serde(default = "default_freq_ghz")]
    pub freq_ghz: f64,
    /// Target mesh resolution along x (default 65, max 160).
    #[serde(default = "default_grid_nx")]
    pub grid_nx: usize,
    /// Target mesh resolution along y (default 45, max 120).
    #[serde(default = "default_grid_ny")]
    pub grid_ny: usize,
}

fn default_copper_mm() -> f64 {
    0.035
}
fn default_upper_height_mm() -> f64 {
    0.2
}
fn default_spacing_mm() -> f64 {
    0.2
}
fn default_tan_delta() -> f64 {
    0.018
}
fn default_length_mm() -> f64 {
    25.0
}
fn default_freq_ghz() -> f64 {
    5.0
}
fn default_grid_nx() -> usize {
    65
}
fn default_grid_ny() -> usize {
    45
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransmissionLineReport {
    pub kind: CrossSectionKind,
    pub grid_dims: [usize; 2],
    pub cap_matrix_pf_per_m: Vec<Vec<f64>>,
    pub cap0_matrix_pf_per_m: Vec<Vec<f64>>,
    pub ind_matrix_nh_per_m: Vec<Vec<f64>>,
    pub z0_ohm: f64,
    pub eps_eff: f64,
    pub er_at_freq: f64,
    pub effective_tan_delta: f64,
    pub velocity_m_per_s: f64,
    pub delay_ps_per_mm: f64,
    pub z_even_ohm: Option<f64>,
    pub z_odd_ohm: Option<f64>,
    pub z_diff_ohm: Option<f64>,
    pub z_comm_ohm: Option<f64>,
    pub capacitive_coupling_kc: Option<f64>,
    pub s11_db: f64,
    pub s21_db: f64,
    pub max_reciprocity_err: f64,
    pub total_pcg_iterations: usize,
    pub max_rel_residual: f64,
}

fn invert_small_matrix(a: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, String> {
    let n = a.len();
    match n {
        1 => {
            if a[0][0].abs() < 1e-30 {
                return Err("singular 1x1 capacitance matrix".into());
            }
            Ok(vec![vec![1.0 / a[0][0]]])
        }
        2 => {
            let det = a[0][0] * a[1][1] - a[0][1] * a[1][0];
            if det.abs() < 1e-45 {
                return Err("singular 2x2 capacitance matrix".into());
            }
            Ok(vec![
                vec![a[1][1] / det, -a[0][1] / det],
                vec![-a[1][0] / det, a[0][0] / det],
            ])
        }
        _ => Err(format!(
            "matrix inversion supports up to 2 conductors (got {n})"
        )),
    }
}

/// Causal Djordjevic-Sarkar wideband dielectric dispersion model for PCB laminates.
/// Anchored at `f_ref = 1 GHz` so `er'(1 GHz) == er_ref` and `tan_delta(1 GHz) == tan_delta_ref`,
/// with `f_low = 1 kHz` and `f_high = 1 THz`.
pub fn djordjevic_sarkar_dielectric(er_ref: f64, tan_delta_ref: f64, freq_hz: f64) -> (f64, f64) {
    if er_ref <= 1.0 || tan_delta_ref <= 0.0 || freq_hz <= 0.0 {
        return (er_ref, tan_delta_ref);
    }
    let f_ref = 1.0e9_f64;
    let f_low = 1.0e3_f64;
    let f_high = 1.0e12_f64;
    let ln_band = (f_high / f_low).ln();
    let e_double_prime_ref = er_ref * tan_delta_ref;
    // Match imaginary part at f_ref: delta_er = e''(f_ref) * ln(f_high / f_low) / (atan(f_high/f_ref) - atan(f_low/f_ref))
    let atan_span_ref = (f_high / f_ref).atan() - (f_low / f_ref).atan();
    let delta_er = (e_double_prime_ref * ln_band / atan_span_ref.max(1e-6)).max(0.0);
    let er_inf = (er_ref
        - (delta_er / (2.0 * ln_band))
            * ((f_high * f_high + f_ref * f_ref) / (f_low * f_low + f_ref * f_ref)).ln())
    .max(1.0);
    let er_f = (er_inf
        + (delta_er / (2.0 * ln_band))
            * ((f_high * f_high + freq_hz * freq_hz) / (f_low * f_low + freq_hz * freq_hz)).ln())
    .max(1.0);
    let atan_span_f = (f_high / freq_hz).atan() - (f_low / freq_hz).atan();
    let e_double_prime_f = (delta_er / ln_band) * atan_span_f;
    let tan_d_f = (e_double_prime_f / er_f).max(0.0);
    (er_f, tan_d_f)
}

/// Resolve the frequency-evaluated `(er, tan_delta)` used by both grid construction
/// and transmission-line extraction so the solved mesh and reported loss parameters
/// share a single source of truth.
///
/// Applies causal Djordjevic-Sarkar dispersion to `CrossSectionKind::Microstrip` when
/// `freq_ghz > 0`, `substrate_er > 1`, and `tan_delta > 0`; other cross-sections remain
/// quasi-static at `(substrate_er, tan_delta)`.
pub fn effective_dielectric(req: &TransmissionLineRequest) -> (f64, f64) {
    if req.kind == CrossSectionKind::Microstrip
        && req.freq_ghz > 0.0
        && req.substrate_er > 1.0
        && req.tan_delta > 0.0
    {
        djordjevic_sarkar_dielectric(req.substrate_er, req.tan_delta, req.freq_ghz * 1e9)
    } else {
        (req.substrate_er, req.tan_delta)
    }
}

/// Construct the exact (dielectric, vacuum) 2D FVM grids for a transmission line cross-section.
pub fn build_tline_grids(req: &TransmissionLineRequest) -> Result<(Grid2D, Grid2D), String> {
    if ![
        req.trace_width_mm,
        req.copper_thickness_mm,
        req.substrate_height_mm,
    ]
    .iter()
    .all(|&v| v.is_finite() && v > 0.0)
    {
        return Err(
            "traceWidthMm, copperThicknessMm, and substrateHeightMm must be finite and > 0".into(),
        );
    }
    if !req.substrate_er.is_finite() || req.substrate_er < 1.0 {
        return Err("substrateEr must be finite and >= 1.0".into());
    }
    if !req.tan_delta.is_finite() || req.tan_delta < 0.0 {
        return Err("tanDelta must be finite and >= 0".into());
    }
    if !req.length_mm.is_finite()
        || req.length_mm <= 0.0
        || !req.freq_ghz.is_finite()
        || req.freq_ghz < 0.0
    {
        return Err("lengthMm must be finite > 0 and freqGhz must be finite >= 0".into());
    }
    if matches!(
        req.kind,
        CrossSectionKind::DifferentialMicrostrip | CrossSectionKind::CoplanarWaveguide
    ) && (!req.spacing_mm.is_finite() || req.spacing_mm <= 0.0)
    {
        return Err("spacingMm must be finite and > 0 for coupled/CPW cross-sections".into());
    }
    if req.kind == CrossSectionKind::Stripline
        && (!req.upper_height_mm.is_finite() || req.upper_height_mm <= 0.0)
    {
        return Err("upperHeightMm must be finite and > 0 for stripline".into());
    }
    if req.grid_nx < 16 || req.grid_nx > 160 || req.grid_ny < 12 || req.grid_ny > 120 {
        return Err("gridNx must be in 16..=160 and gridNy in 12..=120".into());
    }

    let w = req.trace_width_mm * 1e-3;
    let t = req.copper_thickness_mm * 1e-3;
    let h = req.substrate_height_mm * 1e-3;
    let s = req.spacing_mm.max(0.02) * 1e-3;
    let h_top = match req.kind {
        CrossSectionKind::Stripline => req.upper_height_mm.max(0.05) * 1e-3,
        _ => (6.0 * h).max(4.0 * w),
    };

    let (x_keys, y_keys, top_bc, cond_boxes, gnd_boxes) = match req.kind {
        CrossSectionKind::Microstrip => {
            let half_box = (5.0 * h).max(4.0 * w);
            (
                vec![-half_box, -0.5 * w, 0.5 * w, half_box],
                vec![0.0, h, h + t, h + t + h_top],
                BoundaryKind::DirichletGround,
                vec![(-0.5 * w, 0.5 * w, h, h + t, 1)],
                vec![],
            )
        }
        CrossSectionKind::Stripline => {
            let half_box = (5.0 * (h + h_top)).max(4.0 * w);
            (
                vec![-half_box, -0.5 * w, 0.5 * w, half_box],
                vec![0.0, h, h + t, h + t + h_top],
                BoundaryKind::DirichletGround,
                vec![(-0.5 * w, 0.5 * w, h, h + t, 1)],
                vec![],
            )
        }
        CrossSectionKind::DifferentialMicrostrip => {
            let half_box = (5.0 * h).max(4.0 * (w + s));
            let x_l0 = -(0.5 * s + w);
            let x_l1 = -0.5 * s;
            let x_r0 = 0.5 * s;
            let x_r1 = 0.5 * s + w;
            (
                vec![-half_box, x_l0, x_l1, x_r0, x_r1, half_box],
                vec![0.0, h, h + t, h + t + h_top],
                BoundaryKind::DirichletGround,
                vec![(x_l0, x_l1, h, h + t, 1), (x_r0, x_r1, h, h + t, 2)],
                vec![],
            )
        }
        CrossSectionKind::CoplanarWaveguide => {
            // Grade the CPW mesh around the slot scale (w + 2s) so thin-film micro-scale
            // superconducting resonators on thick wafers (h >> s) resolve gap fields accurately.
            let slot = w + 2.0 * s;
            let gnd_w = (4.0 * slot).max((3.0 * h).min(6.0 * slot));
            let half_box = 0.5 * w + s + gnd_w;
            let cpw_h_top = h_top.min((6.0 * slot).max(1.5 * h));
            let mut xk = vec![
                -half_box,
                -(0.5 * w + s),
                -(0.5 * w + 0.5 * s),
                -0.5 * w,
                0.0,
                0.5 * w,
                0.5 * w + 0.5 * s,
                0.5 * w + s,
                half_box,
            ];
            let x_far = 0.5 * w + 3.0 * s;
            if x_far < half_box * 0.9 {
                xk.push(-x_far);
                xk.push(x_far);
            }
            let mut yk = vec![0.0, h, h + t, h + t + cpw_h_top];
            for mult in [0.25, 0.75, 2.0, 5.0] {
                let d = mult * s;
                if h - d > 0.02 * h {
                    yk.push(h - d);
                }
                if h + t + d < h + t + 0.95 * cpw_h_top {
                    yk.push(h + t + d);
                }
            }
            (
                xk,
                yk,
                BoundaryKind::DirichletGround,
                vec![(-0.5 * w, 0.5 * w, h, h + t, 1)],
                vec![
                    (-half_box, -(0.5 * w + s), h, h + t),
                    (0.5 * w + s, half_box, h, h + t),
                ],
            )
        }
    };

    let xs = build_snapped_axis(x_keys, (w * 0.15).min(t * 0.5).max(1e-6), req.grid_nx);
    let ys = build_snapped_axis(y_keys, (t * 0.5).min(h * 0.1).max(1e-6), req.grid_ny);
    let nx = xs.len();
    let ny = ys.len();

    let (er_eval, _) = effective_dielectric(req);
    let mut cell_er = vec![1.0; (nx - 1) * (ny - 1)];
    for cj in 0..(ny - 1) {
        let ym = 0.5 * (ys[cj] + ys[cj + 1]);
        let er = match req.kind {
            CrossSectionKind::Stripline => er_eval,
            _ => {
                if ym < h {
                    er_eval
                } else {
                    1.0
                }
            }
        };
        for ci in 0..(nx - 1) {
            cell_er[cj * (nx - 1) + ci] = er;
        }
    }

    let eps = 1e-12;
    let mut node_cond = vec![-1i32; nx * ny];
    for (j, &y) in ys.iter().enumerate() {
        for (i, &x) in xs.iter().enumerate() {
            let idx = j * nx + i;
            for &(x0, x1, y0, y1) in &gnd_boxes {
                if x >= x0 - eps && x <= x1 + eps && y >= y0 - eps && y <= y1 + eps {
                    node_cond[idx] = 0;
                }
            }
            for &(x0, x1, y0, y1, cid) in &cond_boxes {
                if x >= x0 - eps && x <= x1 + eps && y >= y0 - eps && y <= y1 + eps {
                    node_cond[idx] = cid;
                }
            }
        }
    }

    let grid_diel = Grid2D {
        xs: xs.clone(),
        ys: ys.clone(),
        cell_er,
        node_cond: node_cond.clone(),
        left_bc: BoundaryKind::NeumannOpen,
        right_bc: BoundaryKind::NeumannOpen,
        bottom_bc: BoundaryKind::DirichletGround,
        top_bc,
    };
    let grid_vac = Grid2D {
        xs,
        ys,
        cell_er: vec![1.0; (nx - 1) * (ny - 1)],
        node_cond,
        left_bc: BoundaryKind::NeumannOpen,
        right_bc: BoundaryKind::NeumannOpen,
        bottom_bc: BoundaryKind::DirichletGround,
        top_bc,
    };

    Ok((grid_diel, grid_vac))
}

/// Extract quasi-TEM RLGC, Z0 / Zdiff, and 50-ohm S-parameters using the 2D sparse FVM solver.
pub fn extract_transmission_line_2d(
    req: &TransmissionLineRequest,
) -> Result<TransmissionLineReport, String> {
    let (grid_diel, grid_vac) = build_tline_grids(req)?;
    let (er_eval, tan_delta_eval) = effective_dielectric(req);
    let w = req.trace_width_mm * 1e-3;
    let t = req.copper_thickness_mm * 1e-3;
    let nx = grid_diel.nx();
    let ny = grid_diel.ny();

    let rep_diel = extract_maxwell_capacitance_2d(&grid_diel)?;
    let rep_vac = extract_maxwell_capacitance_2d(&grid_vac)?;

    let c_inv_vac = invert_small_matrix(&rep_vac.cap_matrix_f_per_m)?;
    let l_mat: Vec<Vec<f64>> = c_inv_vac
        .iter()
        .map(|row| {
            row.iter()
                .map(|&v| MU0_H_PER_M * EPS0_F_PER_M * v)
                .collect()
        })
        .collect();

    let (z0_ohm, eps_eff, z_even, z_odd, z_diff, z_comm, kc) = if rep_diel.n_conductors == 1 {
        let c = rep_diel.cap_matrix_f_per_m[0][0];
        let c0 = rep_vac.cap_matrix_f_per_m[0][0];
        let l = l_mat[0][0];
        ((l / c).sqrt(), c / c0, None, None, None, None, None)
    } else {
        // Symmetric 2-conductor coupled pair: even mode (C11 + C12, L11 + L12), odd mode (C11 - C12, L11 - L12)
        let c11 = 0.5 * (rep_diel.cap_matrix_f_per_m[0][0] + rep_diel.cap_matrix_f_per_m[1][1]);
        let c12 = rep_diel.cap_matrix_f_per_m[0][1]; // <= 0
        let c0_11 = 0.5 * (rep_vac.cap_matrix_f_per_m[0][0] + rep_vac.cap_matrix_f_per_m[1][1]);
        let c0_12 = rep_vac.cap_matrix_f_per_m[0][1];
        let l11 = 0.5 * (l_mat[0][0] + l_mat[1][1]);
        let l12 = l_mat[0][1]; // >= 0

        let c_even = (c11 + c12).max(1e-18);
        let c_odd = (c11 - c12).max(1e-18);
        let l_even = (l11 + l12).max(1e-18);
        let l_odd = (l11 - l12).max(1e-18);

        let ze = (l_even / c_even).sqrt();
        let zo = (l_odd / c_odd).sqrt();
        let z_single = (l11 / c11).sqrt();
        let eps_odd = c_odd / (c0_11 - c0_12).max(1e-18);
        let kc_val = (-c12) / c11.max(1e-18);
        (
            z_single,
            eps_odd,
            Some(ze),
            Some(zo),
            Some(2.0 * zo),
            Some(0.5 * ze),
            Some(kc_val),
        )
    };

    let velocity = C0_M_PER_S / eps_eff.sqrt();
    let delay_ps_per_mm = (1e-3 / velocity) * 1e12;

    // 2-port S-parameters at `freq_ghz` referenced to 50 ohm (single-ended) or 100 ohm (diff)
    let f_hz = req.freq_ghz.max(0.01) * 1e9;
    let z_ref = if z_diff.is_some() { 100.0 } else { 50.0 };
    let z_line = z_diff.unwrap_or(z0_ohm);
    let len_m = req.length_mm.max(0.1) * 1e-3;
    let rho_cu = 1.68e-8;
    let skin_depth = (rho_cu / (PI * f_hz * MU0_H_PER_M)).sqrt();
    let r_per_m = rho_cu / (w * skin_depth.min(t));
    let alpha_c = r_per_m / (2.0 * z_line);
    let alpha_d = (PI * f_hz / C0_M_PER_S)
        * (er_eval / (er_eval - 1.0).max(0.1))
        * ((eps_eff - 1.0).max(0.0) / eps_eff.sqrt())
        * tan_delta_eval;
    let alpha = alpha_c + alpha_d;
    let beta = 2.0 * PI * f_hz / velocity;

    // Exact lossy transmission line ABCD -> S11, S21
    let gl_re = alpha * len_m;
    let gl_im = beta * len_m;
    let cosh_re = gl_re.cosh() * gl_im.cos();
    let cosh_im = gl_re.sinh() * gl_im.sin();
    let sinh_re = gl_re.sinh() * gl_im.cos();
    let sinh_im = gl_re.cosh() * gl_im.sin();

    let ratio_sum = z_line / z_ref + z_ref / z_line;
    let ratio_diff = z_line / z_ref - z_ref / z_line;
    let denom_re = 2.0 * cosh_re + ratio_sum * sinh_re;
    let denom_im = 2.0 * cosh_im + ratio_sum * sinh_im;
    let denom_mag = (denom_re * denom_re + denom_im * denom_im)
        .sqrt()
        .max(1e-18);

    let s11_mag = (ratio_diff.abs() * (sinh_re * sinh_re + sinh_im * sinh_im).sqrt()) / denom_mag;
    let s21_mag = 2.0 / denom_mag;
    let s11_db = 20.0 * s11_mag.max(1e-12).log10();
    let s21_db = 20.0 * s21_mag.max(1e-12).log10();

    Ok(TransmissionLineReport {
        kind: req.kind,
        grid_dims: [nx, ny],
        cap_matrix_pf_per_m: rep_diel
            .cap_matrix_f_per_m
            .iter()
            .map(|r| r.iter().map(|&v| v * 1e12).collect())
            .collect(),
        cap0_matrix_pf_per_m: rep_vac
            .cap_matrix_f_per_m
            .iter()
            .map(|r| r.iter().map(|&v| v * 1e12).collect())
            .collect(),
        ind_matrix_nh_per_m: l_mat
            .iter()
            .map(|r| r.iter().map(|&v| v * 1e9).collect())
            .collect(),
        z0_ohm,
        eps_eff,
        er_at_freq: er_eval,
        effective_tan_delta: tan_delta_eval,
        velocity_m_per_s: velocity,
        delay_ps_per_mm,
        z_even_ohm: z_even,
        z_odd_ohm: z_odd,
        z_diff_ohm: z_diff,
        z_comm_ohm: z_comm,
        capacitive_coupling_kc: kc,
        s11_db,
        s21_db,
        max_reciprocity_err: rep_diel
            .max_reciprocity_err
            .max(rep_vac.max_reciprocity_err),
        total_pcg_iterations: rep_diel.total_pcg_iterations + rep_vac.total_pcg_iterations,
        max_rel_residual: rep_diel.max_rel_residual.max(rep_vac.max_rel_residual),
    })
}
