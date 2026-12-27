//! TODO V3-028 — Full-Wave Multi-Port S/Y/Z Extraction & Passivity-Enforced Circuit Macromodels.
//!
//! Provides:
//! - Multi-port N x N scattering matrix S(omega) extraction from 3D Nedelec curl-curl FEM port fields,
//!   plus exact S <-> Y <-> Z conversions.
//! - IEEE Touchstone 1.1 and 2.0 (`.sNp`) export and parser (RI / MA / DB formats).
//! - Gustavsen-Semlyen Relaxed Rational Vector Fitting with stable LHP poles (`Re(a_k) < 0`)
//!   and exact reciprocity (`R_k = R_k^T`, `D = D^T`).
//! - Hamiltonian matrix eigenvalue passivity verification (pure-Rust Francis double-shift real QR)
//!   and cumulative full-Gramian constrained QP residue perturbation via Hildreth dual coordinate descent.
//! - Hard physical invariant checks: passivity (`sigma_max(S) <= 1 + 1e-10`), reciprocity
//!   (`||S - S^T||_F < 1e-6`), causality (Kramers-Kronig + zero pre-cursor impulse), and SPICE `.SUBCKT` synthesis.

use crate::fem_maxwell::{
    extract_te10_modal_amplitude, solve_maxwell_fem, BoundaryFaceBc, ElementOrder, EmMaterial,
    FaceBoundaryCondition, FemLinearSolver, MaxwellFemConfig, PortIncidentField, C0, C64,
};
use crate::mesh::TetMesh3D;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;
use std::fmt::Write as _;

/// Frequency-tabulated N-port network scattering parameters `S(f)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiPortNetwork {
    pub num_ports: usize,
    pub z0_ohm: f64,
    pub freqs_hz: Vec<f64>,
    pub s_params: Vec<Vec<Vec<C64>>>,
}

/// Touchstone complex number format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TouchstoneFormat {
    Ri,
    Ma,
    Db,
}

fn dense_solve_c64(a_in: &[Vec<C64>], b_in: &[Vec<C64>]) -> Result<Vec<Vec<C64>>, String> {
    let n = a_in.len();
    let m = b_in[0].len();
    let mut a = a_in.to_vec();
    let mut b = b_in.to_vec();

    for col in 0..n {
        let mut piv = col;
        let mut max_abs = a[col][col].abs();
        for (r, row) in a.iter().enumerate().skip(col + 1) {
            let v = row[col].abs();
            if v > max_abs {
                max_abs = v;
                piv = r;
            }
        }
        if max_abs < 1e-18 || !max_abs.is_finite() {
            return Err(format!("singular complex matrix at pivot column {col}"));
        }
        if piv != col {
            a.swap(col, piv);
            b.swap(col, piv);
        }
        let diag = a[col][col];
        for r in 0..n {
            if r == col {
                continue;
            }
            let factor = a[r][col].div(diag);
            if factor.norm_sq() == 0.0 {
                continue;
            }
            for c in col..n {
                let sv = factor.mul(a[col][c]);
                a[r][c] = a[r][c].sub(sv);
            }
            for c in 0..m {
                let sv = factor.mul(b[col][c]);
                b[r][c] = b[r][c].sub(sv);
            }
        }
        for val in &mut a[col][col..n] {
            *val = val.div(diag);
        }
        for val in &mut b[col][..m] {
            *val = val.div(diag);
        }
    }
    Ok(b)
}

/// Convert `N x N` scattering matrix `S` to admittance matrix `Y = (1/Z0) * (I + S)^{-1} (I - S)`.
pub fn s_to_y(s: &[Vec<C64>], z0_ohm: f64) -> Result<Vec<Vec<C64>>, String> {
    let n = s.len();
    let mut ip = vec![vec![C64::zero(); n]; n];
    let mut im = vec![vec![C64::zero(); n]; n];
    for i in 0..n {
        for j in 0..n {
            let eye = if i == j { C64::one() } else { C64::zero() };
            ip[i][j] = eye.add(s[i][j]);
            im[i][j] = eye.sub(s[i][j]);
        }
    }
    let mut y = dense_solve_c64(&ip, &im)?;
    let inv_z0 = 1.0 / z0_ohm;
    for row in &mut y {
        for val in row {
            *val = val.scale(inv_z0);
        }
    }
    Ok(y)
}

/// Convert `N x N` admittance matrix `Y` to scattering matrix `S = (I + Z0*Y)^{-1} (I - Z0*Y)`.
pub fn y_to_s(y: &[Vec<C64>], z0_ohm: f64) -> Result<Vec<Vec<C64>>, String> {
    let n = y.len();
    let mut ip = vec![vec![C64::zero(); n]; n];
    let mut im = vec![vec![C64::zero(); n]; n];
    for i in 0..n {
        for j in 0..n {
            let eye = if i == j { C64::one() } else { C64::zero() };
            let zy = y[i][j].scale(z0_ohm);
            ip[i][j] = eye.add(zy);
            im[i][j] = eye.sub(zy);
        }
    }
    dense_solve_c64(&ip, &im)
}

/// Convert `N x N` scattering matrix `S` to impedance matrix `Z = Z0 * (I - S)^{-1} (I + S)`.
pub fn s_to_z(s: &[Vec<C64>], z0_ohm: f64) -> Result<Vec<Vec<C64>>, String> {
    let n = s.len();
    let mut im = vec![vec![C64::zero(); n]; n];
    let mut ip = vec![vec![C64::zero(); n]; n];
    for i in 0..n {
        for j in 0..n {
            let eye = if i == j { C64::one() } else { C64::zero() };
            im[i][j] = eye.sub(s[i][j]);
            ip[i][j] = eye.add(s[i][j]);
        }
    }
    let mut z = dense_solve_c64(&im, &ip)?;
    for row in &mut z {
        for val in row {
            *val = val.scale(z0_ohm);
        }
    }
    Ok(z)
}

/// Convert `N x N` impedance matrix `Z` to scattering matrix `S = (Z + Z0*I)^{-1} (Z - Z0*I)`.
pub fn z_to_s(z: &[Vec<C64>], z0_ohm: f64) -> Result<Vec<Vec<C64>>, String> {
    let n = z.len();
    let mut zp = vec![vec![C64::zero(); n]; n];
    let mut zm = vec![vec![C64::zero(); n]; n];
    for i in 0..n {
        for j in 0..n {
            let z0_i = if i == j {
                C64::new(z0_ohm, 0.0)
            } else {
                C64::zero()
            };
            zp[i][j] = z[i][j].add(z0_i);
            zm[i][j] = z[i][j].sub(z0_i);
        }
    }
    dense_solve_c64(&zp, &zm)
}

/// Specification of one modal waveguide port on a 3D tetrahedral mesh.
#[derive(Debug, Clone)]
pub struct FemTe10Port {
    pub port_id: usize,
    pub faces: Vec<[usize; 3]>,
    pub width_a: f64,
    pub y_port: C64,
}

/// Extract the full `N x N` scattering matrix `S(freq_hz)` from 3D Nedelec curl-curl FEM.
pub fn extract_multiport_s_from_fem<M>(
    mesh: &TetMesh3D,
    freq_hz: f64,
    order: ElementOrder,
    pec_faces: &[[usize; 3]],
    ports: &[FemTe10Port],
    material_for_tet: M,
) -> Result<Vec<Vec<C64>>, String>
where
    M: Fn(usize, u32, [f64; 3]) -> EmMaterial,
{
    let n_ports = ports.len();
    if n_ports == 0 {
        return Err("at least one port is required".to_string());
    }
    let mut s_mat = vec![vec![C64::zero(); n_ports]; n_ports];

    for (j, exc_port) in ports.iter().enumerate() {
        let mut bcs: Vec<BoundaryFaceBc> = Vec::new();
        for &f in pec_faces {
            bcs.push(BoundaryFaceBc {
                vertices: f,
                bc: FaceBoundaryCondition::Pec,
            });
        }
        for (p_idx, port) in ports.iter().enumerate() {
            let e_inc = if p_idx == j {
                PortIncidentField::Te10 {
                    width_a: port.width_a,
                    amplitude: C64::one(),
                }
            } else {
                PortIncidentField::None
            };
            for &f in &port.faces {
                bcs.push(BoundaryFaceBc {
                    vertices: f,
                    bc: FaceBoundaryCondition::Port {
                        port_id: port.port_id,
                        y_port: port.y_port,
                        e_inc,
                    },
                });
            }
        }

        let mut cfg = MaxwellFemConfig::new(freq_hz);
        cfg.order = order;
        cfg.solver = FemLinearSolver::DirectLu;
        let sol = solve_maxwell_fem(mesh, &cfg, &material_for_tet, &bcs)?;

        let yj_re = exc_port.y_port.re.max(1e-30);
        for (i, obs_port) in ports.iter().enumerate() {
            let e_tot = extract_te10_modal_amplitude(mesh, &sol, &obs_port.faces, obs_port.width_a);
            let e_scat = if i == j { e_tot.sub(C64::one()) } else { e_tot };
            let yi_re = obs_port.y_port.re.max(1e-30);
            s_mat[i][j] = e_scat.scale((yi_re / yj_re).sqrt());
        }
    }

    Ok(s_mat)
}

fn format_c64_touchstone(val: C64, fmt: TouchstoneFormat) -> (f64, f64) {
    match fmt {
        TouchstoneFormat::Ri => (val.re, val.im),
        TouchstoneFormat::Ma => (val.abs(), val.arg().to_degrees()),
        TouchstoneFormat::Db => (20.0 * val.abs().max(1e-30).log10(), val.arg().to_degrees()),
    }
}

fn parse_c64_touchstone(a: f64, b: f64, fmt: TouchstoneFormat) -> C64 {
    match fmt {
        TouchstoneFormat::Ri => C64::new(a, b),
        TouchstoneFormat::Ma => {
            let rad = b.to_radians();
            C64::new(a * rad.cos(), a * rad.sin())
        }
        TouchstoneFormat::Db => {
            let mag = 10.0_f64.powf(a / 20.0);
            let rad = b.to_radians();
            C64::new(mag * rad.cos(), mag * rad.sin())
        }
    }
}

fn fmt_token(fmt: TouchstoneFormat) -> &'static str {
    match fmt {
        TouchstoneFormat::Ri => "RI",
        TouchstoneFormat::Ma => "MA",
        TouchstoneFormat::Db => "DB",
    }
}

/// Export a `MultiPortNetwork` as IEEE Touchstone 1.1 (`.sNp`).
pub fn export_touchstone_1_1(net: &MultiPortNetwork, fmt: TouchstoneFormat) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "! Electrophysics-Lab Touchstone 1.1 Export ({}-port)",
        net.num_ports
    );
    let _ = writeln!(out, "# GHz S {} R {:.6}", fmt_token(fmt), net.z0_ohm);

    for (fi, &freq) in net.freqs_hz.iter().enumerate() {
        let f_ghz = freq * 1e-9;
        let s = &net.s_params[fi];
        if net.num_ports == 2 {
            let pairs = [
                format_c64_touchstone(s[0][0], fmt),
                format_c64_touchstone(s[1][0], fmt),
                format_c64_touchstone(s[0][1], fmt),
                format_c64_touchstone(s[1][1], fmt),
            ];
            let _ = writeln!(
                out,
                "{f_ghz:.9e} {:.9e} {:.9e} {:.9e} {:.9e} {:.9e} {:.9e} {:.9e} {:.9e}",
                pairs[0].0,
                pairs[0].1,
                pairs[1].0,
                pairs[1].1,
                pairs[2].0,
                pairs[2].1,
                pairs[3].0,
                pairs[3].1
            );
        } else {
            for (i, row) in s.iter().enumerate() {
                if i == 0 {
                    let _ = write!(out, "{f_ghz:.9e}");
                } else {
                    let _ = write!(out, "             ");
                }
                for &val in row {
                    let (p1, p2) = format_c64_touchstone(val, fmt);
                    let _ = write!(out, " {p1:.9e} {p2:.9e}");
                }
                let _ = writeln!(out);
            }
        }
    }
    out
}

/// Export a `MultiPortNetwork` as IEEE Touchstone 2.0 (`.sNp`).
pub fn export_touchstone_2_0(net: &MultiPortNetwork, fmt: TouchstoneFormat) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "! Electrophysics-Lab Touchstone 2.0 Export ({}-port)",
        net.num_ports
    );
    let _ = writeln!(out, "[Version] 2.0");
    let _ = writeln!(out, "# GHz S {} R {:.6}", fmt_token(fmt), net.z0_ohm);
    let _ = writeln!(out, "[Number of Ports] {}", net.num_ports);
    if net.num_ports == 2 {
        let _ = writeln!(out, "[Two-Port Data Order] 12_21");
    }
    let _ = writeln!(out, "[Number of Frequencies] {}", net.freqs_hz.len());
    let _ = write!(out, "[Reference]");
    for _ in 0..net.num_ports {
        let _ = write!(out, " {:.6}", net.z0_ohm);
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "[Network Data]");

    for (fi, &freq) in net.freqs_hz.iter().enumerate() {
        let f_ghz = freq * 1e-9;
        let s = &net.s_params[fi];
        for (i, row) in s.iter().enumerate() {
            if i == 0 {
                let _ = write!(out, "{f_ghz:.9e}");
            } else {
                let _ = write!(out, "             ");
            }
            for &val in row {
                let (p1, p2) = format_c64_touchstone(val, fmt);
                let _ = write!(out, " {p1:.9e} {p2:.9e}");
            }
            let _ = writeln!(out);
        }
    }
    let _ = writeln!(out, "[End]");
    out
}

/// Parse an IEEE Touchstone 1.1 or 2.0 `.sNp` string into a `MultiPortNetwork`.
pub fn parse_touchstone(text: &str, num_ports_hint: usize) -> Result<MultiPortNetwork, String> {
    let mut freq_scale = 1.0e9_f64;
    let mut fmt = TouchstoneFormat::Ma;
    let mut z0_ohm = 50.0_f64;
    let mut num_ports = num_ports_hint;
    let mut two_port_order_12_21 = false;
    let mut is_v2 = false;
    let mut in_data = true;
    let mut numbers: Vec<f64> = Vec::new();

    for raw_line in text.lines() {
        let line = raw_line.split('!').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('#') {
            let tokens: Vec<&str> = rest.split_whitespace().collect();
            let mut idx = 0usize;
            while idx < tokens.len() {
                match tokens[idx].to_ascii_uppercase().as_str() {
                    "HZ" => freq_scale = 1.0,
                    "KHZ" => freq_scale = 1.0e3,
                    "MHZ" => freq_scale = 1.0e6,
                    "GHZ" => freq_scale = 1.0e9,
                    "RI" => fmt = TouchstoneFormat::Ri,
                    "MA" => fmt = TouchstoneFormat::Ma,
                    "DB" => fmt = TouchstoneFormat::Db,
                    "R" if idx + 1 < tokens.len() => {
                        z0_ohm = tokens[idx + 1]
                            .parse::<f64>()
                            .map_err(|_| "invalid Touchstone reference R".to_string())?;
                        idx += 1;
                    }
                    _ => {}
                }
                idx += 1;
            }
            continue;
        }
        if line.starts_with('[') {
            let upper = line.to_ascii_uppercase();
            if upper.starts_with("[VERSION]") {
                is_v2 = true;
                in_data = false;
            } else if upper.starts_with("[NUMBER OF PORTS]") {
                let val_str = line.split(']').nth(1).unwrap_or("").trim();
                num_ports = val_str
                    .parse::<usize>()
                    .map_err(|_| "invalid [Number of Ports]".to_string())?;
            } else if upper.starts_with("[TWO-PORT DATA ORDER]") {
                two_port_order_12_21 = upper.contains("12_21");
            } else if upper.starts_with("[NETWORK DATA]") {
                in_data = true;
            } else if upper.starts_with("[END]") {
                break;
            }
            continue;
        }
        if in_data {
            for tok in line.split_whitespace() {
                let v = tok
                    .parse::<f64>()
                    .map_err(|_| format!("invalid Touchstone float token '{tok}'"))?;
                numbers.push(v);
            }
        }
    }

    if num_ports == 0 {
        return Err("Touchstone num_ports must be >= 1".to_string());
    }
    let stride = 1 + 2 * num_ports * num_ports;
    if numbers.is_empty() || !numbers.len().is_multiple_of(stride) {
        return Err(format!(
            "Touchstone token count {} is not a positive multiple of {stride}",
            numbers.len()
        ));
    }

    let n_freq = numbers.len() / stride;
    let mut freqs_hz = Vec::with_capacity(n_freq);
    let mut s_params = Vec::with_capacity(n_freq);

    for k in 0..n_freq {
        let base = k * stride;
        freqs_hz.push(numbers[base] * freq_scale);
        let mut s = vec![vec![C64::zero(); num_ports]; num_ports];
        if num_ports == 2 && (!is_v2 || !two_port_order_12_21) {
            s[0][0] = parse_c64_touchstone(numbers[base + 1], numbers[base + 2], fmt);
            s[1][0] = parse_c64_touchstone(numbers[base + 3], numbers[base + 4], fmt);
            s[0][1] = parse_c64_touchstone(numbers[base + 5], numbers[base + 6], fmt);
            s[1][1] = parse_c64_touchstone(numbers[base + 7], numbers[base + 8], fmt);
        } else {
            let mut cursor = base + 1;
            for row in s.iter_mut().take(num_ports) {
                for cell in row.iter_mut().take(num_ports) {
                    *cell = parse_c64_touchstone(numbers[cursor], numbers[cursor + 1], fmt);
                    cursor += 2;
                }
            }
        }
        s_params.push(s);
    }

    Ok(MultiPortNetwork {
        num_ports,
        z0_ohm,
        freqs_hz,
        s_params,
    })
}

fn householder_qr(a_in: &[Vec<f64>], rhs_opt: Option<&[f64]>) -> (Vec<Vec<f64>>, Vec<f64>) {
    let m = a_in.len();
    let n = a_in[0].len();
    let mut r = a_in.to_vec();
    let mut qt_b = rhs_opt.map(|b| b.to_vec()).unwrap_or_default();

    for k in 0..n.min(m) {
        let mut norm_sq = 0.0_f64;
        for row in r.iter().skip(k) {
            norm_sq += row[k] * row[k];
        }
        let norm_x = norm_sq.sqrt();
        if norm_x < 1e-30 {
            continue;
        }
        let sign = if r[k][k] >= 0.0 { 1.0 } else { -1.0 };
        let v0 = r[k][k] + sign * norm_x;
        let mut v = vec![0.0_f64; m - k];
        v[0] = v0;
        let mut v_norm_sq = v0 * v0;
        for i in 1..(m - k) {
            v[i] = r[k + i][k];
            v_norm_sq += v[i] * v[i];
        }
        if v_norm_sq < 1e-30 {
            continue;
        }
        let beta = 2.0 / v_norm_sq;

        for c in k..n {
            let mut dot = 0.0_f64;
            for i in 0..(m - k) {
                dot += v[i] * r[k + i][c];
            }
            let scale = beta * dot;
            for i in 0..(m - k) {
                r[k + i][c] -= scale * v[i];
            }
        }
        if rhs_opt.is_some() {
            let mut dot = 0.0_f64;
            for i in 0..(m - k) {
                dot += v[i] * qt_b[k + i];
            }
            let scale = beta * dot;
            for i in 0..(m - k) {
                qt_b[k + i] -= scale * v[i];
            }
        }
    }

    let r_top: Vec<Vec<f64>> = r.into_iter().take(n).collect();
    (r_top, qt_b)
}

fn real_lstsq(a: &[Vec<f64>], b: &[f64]) -> Vec<f64> {
    let n = a[0].len();
    let (r, qt_b) = householder_qr(a, Some(b));
    let mut x = vec![0.0_f64; n];
    for i in (0..n).rev() {
        let mut s = qt_b[i];
        for j in (i + 1)..n {
            s -= r[i][j] * x[j];
        }
        let diag = r[i][i];
        x[i] = if diag.abs() > 1e-14 { s / diag } else { 0.0 };
    }
    x
}

fn dense_invert_real(a_in: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, String> {
    let n = a_in.len();
    let mut a = a_in.to_vec();
    let mut inv = vec![vec![0.0_f64; n]; n];
    for (i, row) in inv.iter_mut().enumerate() {
        row[i] = 1.0;
    }

    for col in 0..n {
        let mut piv = col;
        let mut max_abs = a[col][col].abs();
        for (r, row) in a.iter().enumerate().skip(col + 1) {
            if row[col].abs() > max_abs {
                max_abs = row[col].abs();
                piv = r;
            }
        }
        if max_abs < 1e-24 || !max_abs.is_finite() {
            return Err(format!("singular real matrix at column {col}"));
        }
        if piv != col {
            a.swap(col, piv);
            inv.swap(col, piv);
        }
        let diag = a[col][col];
        for c in 0..n {
            a[col][c] /= diag;
            inv[col][c] /= diag;
        }
        for r in 0..n {
            if r == col {
                continue;
            }
            let f = a[r][col];
            if f == 0.0 {
                continue;
            }
            for c in 0..n {
                a[r][c] -= f * a[col][c];
                inv[r][c] -= f * inv[col][c];
            }
        }
    }
    Ok(inv)
}

fn hessenberg_reduce_real(a_in: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let n = a_in.len();
    let mut h = a_in.to_vec();
    if n <= 2 {
        return h;
    }
    for k in 0..(n - 2) {
        let len = n - k - 1;
        let mut v = vec![0.0_f64; len];
        let mut norm_sq = 0.0_f64;
        for i in 0..len {
            v[i] = h[k + 1 + i][k];
            norm_sq += v[i] * v[i];
        }
        let norm_x = norm_sq.sqrt();
        if norm_x < 1e-30 {
            continue;
        }
        v[0] += if v[0] >= 0.0 { norm_x } else { -norm_x };
        let v_norm_sq: f64 = v.iter().map(|&x| x * x).sum();
        if v_norm_sq < 1e-30 {
            continue;
        }
        let beta = 2.0 / v_norm_sq;

        for c in k..n {
            let mut dot = 0.0_f64;
            for i in 0..len {
                dot += v[i] * h[k + 1 + i][c];
            }
            let sc = beta * dot;
            for i in 0..len {
                h[k + 1 + i][c] -= sc * v[i];
            }
        }
        for row in &mut h {
            let mut dot = 0.0_f64;
            for i in 0..len {
                dot += row[k + 1 + i] * v[i];
            }
            let sc = beta * dot;
            for i in 0..len {
                row[k + 1 + i] -= sc * v[i];
            }
        }
        for row in h.iter_mut().skip(k + 2) {
            row[k] = 0.0;
        }
    }
    h
}

/// Francis double-shift real QR algorithm returning all complex eigenvalues of a real `n x n` matrix.
pub fn francis_real_eigvals(a_in: &[Vec<f64>]) -> Vec<C64> {
    let n = a_in.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![C64::new(a_in[0][0], 0.0)];
    }

    let mut h = hessenberg_reduce_real(a_in);
    let eps = 1e-13;
    let mut evals = Vec::with_capacity(n);
    let mut hi = n - 1;
    let mut total_iter = 0usize;
    let max_iter = 80 * n;

    while total_iter < max_iter {
        if hi == 0 {
            evals.push(C64::new(h[0][0], 0.0));
            break;
        }

        let mut lo = hi;
        while lo > 0 {
            let mut s = h[lo - 1][lo - 1].abs() + h[lo][lo].abs();
            if s == 0.0 {
                s = 1.0;
            }
            if h[lo][lo - 1].abs() <= eps * s {
                h[lo][lo - 1] = 0.0;
                break;
            }
            lo -= 1;
        }

        if lo == hi {
            evals.push(C64::new(h[hi][hi], 0.0));
            if hi == 0 {
                break;
            }
            hi -= 1;
            continue;
        }
        if lo + 1 == hi {
            let a = h[lo][lo];
            let b = h[lo][hi];
            let c = h[hi][lo];
            let d = h[hi][hi];
            let tr = a + d;
            let det = a * d - b * c;
            let disc = tr * tr - 4.0 * det;
            if disc >= 0.0 {
                let sd = disc.sqrt();
                evals.push(C64::new(0.5 * (tr + sd), 0.0));
                evals.push(C64::new(0.5 * (tr - sd), 0.0));
            } else {
                let sd = (-disc).sqrt();
                evals.push(C64::new(0.5 * tr, 0.5 * sd));
                evals.push(C64::new(0.5 * tr, -0.5 * sd));
            }
            if lo == 0 {
                break;
            }
            hi = lo - 1;
            continue;
        }

        total_iter += 1;
        let (tr, det) = if total_iter.is_multiple_of(10) {
            let s_sh = h[hi][hi - 1].abs() + h[hi - 1][hi - 2].abs();
            (1.5 * s_sh, 0.5625 * s_sh * s_sh)
        } else {
            (
                h[hi - 1][hi - 1] + h[hi][hi],
                h[hi - 1][hi - 1] * h[hi][hi] - h[hi - 1][hi] * h[hi][hi - 1],
            )
        };

        let h00 = h[lo][lo];
        let h10 = h[lo + 1][lo];
        let h01 = h[lo][lo + 1];
        let h11 = h[lo + 1][lo + 1];
        let h21 = h[lo + 2][lo + 1];

        let mut x = h00 * h00 + h01 * h10 - tr * h00 + det;
        let mut y = h10 * (h00 + h11 - tr);
        let mut z = h10 * h21;

        for k in lo..(hi - 1) {
            let mut v = [x, y, z];
            let nv = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            if nv > 1e-30 {
                v[0] += if v[0] >= 0.0 { nv } else { -nv };
                let beta = 2.0 / (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]);
                let c_start = if k > lo { k - 1 } else { lo };
                for c in c_start..=hi {
                    let dot = v[0] * h[k][c] + v[1] * h[k + 1][c] + v[2] * h[k + 2][c];
                    let sc = beta * dot;
                    h[k][c] -= sc * v[0];
                    h[k + 1][c] -= sc * v[1];
                    h[k + 2][c] -= sc * v[2];
                }
                let r_end = (k + 3).min(hi);
                for row in h.iter_mut().take(r_end + 1).skip(lo) {
                    let dot = row[k] * v[0] + row[k + 1] * v[1] + row[k + 2] * v[2];
                    let sc = beta * dot;
                    row[k] -= sc * v[0];
                    row[k + 1] -= sc * v[1];
                    row[k + 2] -= sc * v[2];
                }
            }
            x = h[k + 1][k];
            y = h[k + 2][k];
            z = if k + 3 <= hi { h[k + 3][k] } else { 0.0 };
        }

        let mut v2 = [x, y];
        let nv2 = v2[0].hypot(v2[1]);
        if nv2 > 1e-30 {
            v2[0] += if v2[0] >= 0.0 { nv2 } else { -nv2 };
            let beta = 2.0 / (v2[0] * v2[0] + v2[1] * v2[1]);
            for c in (hi - 2)..=hi {
                let dot = v2[0] * h[hi - 1][c] + v2[1] * h[hi][c];
                let sc = beta * dot;
                h[hi - 1][c] -= sc * v2[0];
                h[hi][c] -= sc * v2[1];
            }
            for row in h.iter_mut().take(hi + 1).skip(lo) {
                let dot = row[hi - 1] * v2[0] + row[hi] * v2[1];
                let sc = beta * dot;
                row[hi - 1] -= sc * v2[0];
                row[hi] -= sc * v2[1];
            }
        }
    }

    evals
}

fn jacobi_hermitian_eigh_sorted(h_in: &[Vec<C64>]) -> (Vec<f64>, Vec<Vec<C64>>) {
    let m = h_in.len();
    let mut a = h_in.to_vec();
    let mut v = vec![vec![C64::zero(); m]; m];
    for (i, row) in v.iter_mut().enumerate() {
        row[i] = C64::one();
    }

    for _ in 0..50 {
        let mut max_off = 0.0_f64;
        for (p, row_p) in a.iter().enumerate() {
            for val in row_p.iter().skip(p + 1) {
                max_off = max_off.max(val.abs());
            }
        }
        if max_off < 1e-14 {
            break;
        }
        for p in 0..m {
            for q in (p + 1)..m {
                let apq = a[p][q];
                let r = apq.abs();
                if r < 1e-16 {
                    continue;
                }
                let phase = apq.scale(1.0 / r);
                let phase_c = phase.conj();
                let app = a[p][p].re;
                let aqq = a[q][q].re;
                let tau = (aqq - app) / (2.0 * r);
                let t = if tau >= 0.0 {
                    1.0 / (tau + (1.0 + tau * tau).sqrt())
                } else {
                    -1.0 / (-tau + (1.0 + tau * tau).sqrt())
                };
                let c = 1.0 / (1.0 + t * t).sqrt();
                let s = t * c;
                let sp = phase.scale(s);
                let spc = phase_c.scale(s);

                for k in 0..m {
                    if k == p || k == q {
                        continue;
                    }
                    let akp = a[k][p];
                    let akq = a[k][q];
                    let nkp = akp.scale(c).sub(akq.mul(spc));
                    let nkq = akp.mul(sp).add(akq.scale(c));
                    a[k][p] = nkp;
                    a[p][k] = nkp.conj();
                    a[k][q] = nkq;
                    a[q][k] = nkq.conj();
                }
                a[p][p] = C64::new(app - t * r, 0.0);
                a[q][q] = C64::new(aqq + t * r, 0.0);
                a[p][q] = C64::zero();
                a[q][p] = C64::zero();

                for row_v in &mut v {
                    let vp = row_v[p];
                    let vq = row_v[q];
                    row_v[p] = vp.scale(c).sub(vq.mul(spc));
                    row_v[q] = vp.mul(sp).add(vq.scale(c));
                }
            }
        }
    }

    let mut pairs: Vec<(f64, Vec<C64>)> = (0..m)
        .map(|c| {
            let col: Vec<C64> = (0..m).map(|r| v[r][c]).collect();
            (a[c][c].re, col)
        })
        .collect();
    pairs.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
    let evals = pairs.iter().map(|p| p.0).collect();
    let cols = pairs.into_iter().map(|p| p.1).collect();
    (evals, cols)
}

/// Largest singular value `sigma_max(S)` via maximum eigenvalue of Hermitian `S^H S`.
pub fn max_singular_value(s: &[Vec<C64>]) -> f64 {
    let n = s.len();
    let mut sh_s = vec![vec![C64::zero(); n]; n];
    for i in 0..n {
        for j in i..n {
            let mut acc = C64::zero();
            for row in s {
                acc = acc.add(row[i].conj().mul(row[j]));
            }
            if i == j {
                sh_s[i][i] = C64::new(acc.re, 0.0);
            } else {
                sh_s[i][j] = acc;
                sh_s[j][i] = acc.conj();
            }
        }
    }
    let (evals, _) = jacobi_hermitian_eigh_sorted(&sh_s);
    evals.last().copied().unwrap_or(0.0).max(0.0).sqrt()
}

/// Frobenius norm `||S - S^T||_F` quantifying reciprocity error.
pub fn reciprocity_error_frobenius(s: &[Vec<C64>]) -> f64 {
    let n = s.len();
    let mut acc = 0.0_f64;
    for i in 0..n {
        for j in 0..n {
            acc += s[i][j].sub(s[j][i]).norm_sq();
        }
    }
    acc.sqrt()
}

/// A single real pole or real-form complex conjugate pole pair of a reciprocal rational admittance `Y(s)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RationalPoleBlock {
    Real {
        pole: f64,
        residue: Vec<Vec<f64>>,
    },
    ConjPair {
        sigma: f64,
        omega: f64,
        r1: Vec<Vec<f64>>,
        r2: Vec<Vec<f64>>,
    },
}

/// Rational admittance macromodel `Y(s) = D + s*E + sum_k Y_k(s)` with guaranteed LHP poles.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RationalAdmittanceModel {
    pub num_ports: usize,
    pub z0_ohm: f64,
    pub poles: Vec<RationalPoleBlock>,
    pub d_mat: Vec<Vec<f64>>,
    pub e_mat: Vec<Vec<f64>>,
    pub max_fit_freq_hz: f64,
}

/// Real state-space realization `(A, B, C, D)` of `Y(s) = C*(sI - A)^{-1}*B + D`.
#[derive(Debug, Clone)]
pub struct StateSpaceRealization {
    pub n_states: usize,
    pub n_ports: usize,
    pub a: Vec<Vec<f64>>,
    pub b: Vec<Vec<f64>>,
    pub c: Vec<Vec<f64>>,
    pub d: Vec<Vec<f64>>,
}

/// Passivity enforcement & physical invariant verification telemetry.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacromodelInvariantReport {
    pub qp_outer_iterations: usize,
    pub hamiltonian_imag_crossings: usize,
    pub min_g_eigenvalue_sweep: f64,
    pub max_singular_value_s: f64,
    pub max_reciprocity_error_frob: f64,
    pub max_pole_real_part: f64,
    pub max_precursor_impulse: f64,
    pub kramers_kronig_rel_error: f64,
    pub max_inband_s_db_error: f64,
    pub max_inband_s_abs_error: f64,
}

impl RationalAdmittanceModel {
    pub fn eval_y(&self, s: C64) -> Vec<Vec<C64>> {
        let n = self.num_ports;
        let mut y = vec![vec![C64::zero(); n]; n];
        for i in 0..n {
            for j in 0..n {
                y[i][j] = C64::new(self.d_mat[i][j], 0.0).add(s.scale(self.e_mat[i][j]));
            }
        }
        for block in &self.poles {
            match block {
                RationalPoleBlock::Real { pole, residue } => {
                    let inv = C64::one().div(s.sub(C64::new(*pole, 0.0)));
                    for i in 0..n {
                        for j in 0..n {
                            y[i][j] = y[i][j].add(inv.scale(residue[i][j]));
                        }
                    }
                }
                RationalPoleBlock::ConjPair {
                    sigma,
                    omega,
                    r1,
                    r2,
                } => {
                    let p = C64::new(*sigma, *omega);
                    let pc = p.conj();
                    let inv_p = C64::one().div(s.sub(p));
                    let inv_pc = C64::one().div(s.sub(pc));
                    let b1 = inv_p.add(inv_pc);
                    let b2 = C64::j().mul(inv_p).sub(C64::j().mul(inv_pc));
                    for i in 0..n {
                        for j in 0..n {
                            y[i][j] = y[i][j].add(b1.scale(r1[i][j])).add(b2.scale(r2[i][j]));
                        }
                    }
                }
            }
        }
        y
    }

    pub fn eval_s_at_freq(&self, freq_hz: f64) -> Result<Vec<Vec<C64>>, String> {
        let y = self.eval_y(C64::new(0.0, 2.0 * PI * freq_hz));
        y_to_s(&y, self.z0_ohm)
    }

    /// Causal analytical impulse response `h_Y(t)` (strictly zero for `t < 0`).
    pub fn eval_impulse_y(&self, t_s: f64) -> Vec<Vec<f64>> {
        let n = self.num_ports;
        let mut h = vec![vec![0.0_f64; n]; n];
        if t_s < 0.0 {
            return h;
        }
        for block in &self.poles {
            match block {
                RationalPoleBlock::Real { pole, residue } => {
                    let e = (pole * t_s).exp();
                    for i in 0..n {
                        for j in 0..n {
                            h[i][j] += residue[i][j] * e;
                        }
                    }
                }
                RationalPoleBlock::ConjPair {
                    sigma,
                    omega,
                    r1,
                    r2,
                } => {
                    let e = 2.0 * (sigma * t_s).exp();
                    let c = (omega * t_s).cos();
                    let s = (omega * t_s).sin();
                    for i in 0..n {
                        for j in 0..n {
                            h[i][j] += e * (r1[i][j] * c - r2[i][j] * s);
                        }
                    }
                }
            }
        }
        h
    }

    pub fn to_state_space_scaled(&self, w_scale: f64) -> StateSpaceRealization {
        let n = self.num_ports;
        let p_dim: usize = self
            .poles
            .iter()
            .map(|b| match b {
                RationalPoleBlock::Real { .. } => 1,
                RationalPoleBlock::ConjPair { .. } => 2,
            })
            .sum();
        let ns = n * p_dim;
        let inv_w = 1.0 / w_scale;

        let mut a = vec![vec![0.0_f64; ns]; ns];
        let mut b = vec![vec![0.0_f64; n]; ns];
        let mut c = vec![vec![0.0_f64; ns]; n];

        for p_col in 0..n {
            let off = p_col * p_dim;
            let mut row = 0usize;
            for block in &self.poles {
                match block {
                    RationalPoleBlock::Real { pole, residue } => {
                        a[off + row][off + row] = pole * inv_w;
                        b[off + row][p_col] = 1.0;
                        for (out_r, c_row) in c.iter_mut().enumerate() {
                            c_row[off + row] = residue[out_r][p_col] * inv_w;
                        }
                        row += 1;
                    }
                    RationalPoleBlock::ConjPair {
                        sigma,
                        omega,
                        r1,
                        r2,
                    } => {
                        a[off + row][off + row] = sigma * inv_w;
                        a[off + row][off + row + 1] = omega * inv_w;
                        a[off + row + 1][off + row] = -omega * inv_w;
                        a[off + row + 1][off + row + 1] = sigma * inv_w;
                        b[off + row][p_col] = 2.0;
                        for (out_r, c_row) in c.iter_mut().enumerate() {
                            c_row[off + row] = r1[out_r][p_col] * inv_w;
                            c_row[off + row + 1] = r2[out_r][p_col] * inv_w;
                        }
                        row += 2;
                    }
                }
            }
        }

        StateSpaceRealization {
            n_states: ns,
            n_ports: n,
            a,
            b,
            c,
            d: self.d_mat.clone(),
        }
    }

    /// Compute all purely imaginary eigenvalues `omega > 0` (rad/s) of the passivity Hamiltonian.
    pub fn hamiltonian_imaginary_crossings(&self) -> Option<Vec<f64>> {
        let n = self.num_ports;
        let mut gd = vec![vec![0.0_f64; n]; n];
        let mut gd_c = vec![vec![C64::zero(); n]; n];
        for i in 0..n {
            for j in 0..n {
                let v = self.d_mat[i][j] + self.d_mat[j][i];
                gd[i][j] = v;
                gd_c[i][j] = C64::new(v, 0.0);
            }
        }
        let (ev_d, _) = jacobi_hermitian_eigh_sorted(&gd_c);
        if ev_d[0] <= 1e-10 {
            return None;
        }
        let gd_inv = dense_invert_real(&gd).ok()?;

        let w_scale = (2.0 * PI * self.max_fit_freq_hz).max(1.0);
        let ss = self.to_state_space_scaled(w_scale);
        let ns = ss.n_states;

        let mut gd_inv_c = vec![vec![0.0_f64; ns]; n];
        let mut gd_inv_bt = vec![vec![0.0_f64; ns]; n];
        for i in 0..n {
            for j in 0..ns {
                let mut sc = 0.0;
                let mut sb = 0.0;
                for k in 0..n {
                    sc += gd_inv[i][k] * ss.c[k][j];
                    sb += gd_inv[i][k] * ss.b[j][k];
                }
                gd_inv_c[i][j] = sc;
                gd_inv_bt[i][j] = sb;
            }
        }

        let mut ham = vec![vec![0.0_f64; 2 * ns]; 2 * ns];
        for i in 0..ns {
            for j in 0..ns {
                let mut bgc = 0.0;
                let mut bgb = 0.0;
                let mut cgc = 0.0;
                for k in 0..n {
                    bgc += ss.b[i][k] * gd_inv_c[k][j];
                    bgb += ss.b[i][k] * gd_inv_bt[k][j];
                    cgc += ss.c[k][i] * gd_inv_c[k][j];
                }
                let m11 = ss.a[i][j] - bgc;
                ham[i][j] = m11;
                ham[i][ns + j] = bgb;
                ham[ns + i][j] = -cgc;
                ham[ns + j][ns + i] = -m11;
            }
        }

        let evals = francis_real_eigvals(&ham);
        let mut crossings: Vec<f64> = evals
            .into_iter()
            .filter_map(|z| {
                if z.im > 1e-9 && z.re.abs() < 1e-4 * z.im.max(1.0) {
                    Some(z.im * w_scale)
                } else {
                    None
                }
            })
            .collect();
        crossings.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        Some(crossings)
    }

    /// Synthesize a passive SPICE `.SUBCKT` equivalent circuit for this rational admittance macromodel.
    pub fn synthesize_spice_subckt(&self, subckt_name: &str) -> String {
        let n = self.num_ports;
        let mut out = String::new();
        let port_names: Vec<String> = (1..=n).map(|k| format!("p{k}")).collect();
        let _ = writeln!(
            out,
            "* Passive State-Space Macromodel synthesized by Electrophysics-Lab"
        );
        let _ = writeln!(out, ".SUBCKT {subckt_name} {} gnd", port_names.join(" "));

        for (i, d_row) in self.d_mat.iter().enumerate().take(n) {
            let mut g_shunt = d_row[i];
            for (j, &d_ij) in d_row.iter().enumerate().take(n) {
                if i != j {
                    g_shunt += d_ij;
                }
            }
            if g_shunt.abs() > 1e-14 {
                let _ = writeln!(out, "GD_{0}_{0} p{0} gnd p{0} gnd {1:.9e}", i + 1, g_shunt);
            }
            for (j, &d_ij) in d_row.iter().enumerate().take(n).skip(i + 1) {
                let g_ij = -d_ij;
                if g_ij.abs() > 1e-14 {
                    let _ = writeln!(
                        out,
                        "GD_{0}_{1} p{0} p{1} p{0} p{1} {2:.9e}",
                        i + 1,
                        j + 1,
                        g_ij
                    );
                }
            }
        }

        for p_col in 0..n {
            for (b_idx, block) in self.poles.iter().enumerate() {
                match block {
                    RationalPoleBlock::Real { pole, residue } => {
                        let xnode = format!("xr_{}_{}", p_col + 1, b_idx + 1);
                        let _ = writeln!(out, "C_{xnode} {xnode} gnd 1.0");
                        let _ = writeln!(out, "R_{xnode} {xnode} gnd {:.9e}", -1.0 / pole);
                        let _ = writeln!(out, "GIN_{xnode} gnd {xnode} p{} gnd 1.0", p_col + 1);
                        for (out_r, r_row) in residue.iter().enumerate() {
                            let val = r_row[p_col];
                            if val.abs() > 1e-15 {
                                let _ = writeln!(
                                    out,
                                    "GOUT_{xnode}_p{} p{} gnd {xnode} gnd {:.9e}",
                                    out_r + 1,
                                    out_r + 1,
                                    val
                                );
                            }
                        }
                    }
                    RationalPoleBlock::ConjPair {
                        sigma,
                        omega,
                        r1,
                        r2,
                    } => {
                        let x1 = format!("xc1_{}_{}", p_col + 1, b_idx + 1);
                        let x2 = format!("xc2_{}_{}", p_col + 1, b_idx + 1);
                        let _ = writeln!(out, "C_{x1} {x1} gnd 1.0");
                        let _ = writeln!(out, "R_{x1} {x1} gnd {:.9e}", -1.0 / sigma);
                        let _ = writeln!(out, "G12_{x1} gnd {x1} {x2} gnd {:.9e}", omega);
                        let _ = writeln!(out, "GIN_{x1} gnd {x1} p{} gnd 2.0", p_col + 1);
                        let _ = writeln!(out, "C_{x2} {x2} gnd 1.0");
                        let _ = writeln!(out, "R_{x2} {x2} gnd {:.9e}", -1.0 / sigma);
                        let _ = writeln!(out, "G21_{x2} {x2} gnd {x1} gnd {:.9e}", omega);
                        for out_r in 0..n {
                            let v1 = r1[out_r][p_col];
                            let v2 = r2[out_r][p_col];
                            if v1.abs() > 1e-15 {
                                let _ = writeln!(
                                    out,
                                    "GOUT_{x1}_p{} p{} gnd {x1} gnd {:.9e}",
                                    out_r + 1,
                                    out_r + 1,
                                    v1
                                );
                            }
                            if v2.abs() > 1e-15 {
                                let _ = writeln!(
                                    out,
                                    "GOUT_{x2}_p{} p{} gnd {x2} gnd {:.9e}",
                                    out_r + 1,
                                    out_r + 1,
                                    v2
                                );
                            }
                        }
                    }
                }
            }
        }

        let _ = writeln!(out, ".ENDS {subckt_name}");
        out
    }
}

#[derive(Clone, Copy)]
enum NormPoleMeta {
    Real(f64),
    Conj(C64),
}

fn build_vf_basis(s: &[C64], poles: &[C64]) -> (Vec<Vec<C64>>, Vec<NormPoleMeta>) {
    let m = s.len();
    let mut cols: Vec<Vec<C64>> = Vec::new();
    let mut meta: Vec<NormPoleMeta> = Vec::new();
    let mut i = 0usize;
    while i < poles.len() {
        let a = poles[i];
        if a.im.abs() < 1e-12 {
            let col: Vec<C64> = s.iter().map(|&sk| C64::one().div(sk.sub(a))).collect();
            cols.push(col);
            meta.push(NormPoleMeta::Real(a.re));
            i += 1;
        } else {
            let ac = a.conj();
            let mut c1 = Vec::with_capacity(m);
            let mut c2 = Vec::with_capacity(m);
            for &sk in s {
                let t1 = C64::one().div(sk.sub(a));
                let t2 = C64::one().div(sk.sub(ac));
                c1.push(t1.add(t2));
                c2.push(C64::j().mul(t1).sub(C64::j().mul(t2)));
            }
            cols.push(c1);
            cols.push(c2);
            meta.push(NormPoleMeta::Conj(a));
            i += 2;
        }
    }
    (cols, meta)
}

/// Gustavsen-Semlyen Relaxed Vector Fitting producing a reciprocal, strictly stable rational `Y(s)`.
pub fn vector_fit_admittance(
    net: &MultiPortNetwork,
    num_poles: usize,
    vf_iters: usize,
) -> Result<RationalAdmittanceModel, String> {
    let n = net.num_ports;
    let m = net.freqs_hz.len();
    if n == 0 || m < 4 || num_poles < 2 {
        return Err("vector fitting requires >= 1 port, >= 4 frequencies, >= 2 poles".to_string());
    }

    let mut y_list = Vec::with_capacity(m);
    for s_mat in &net.s_params {
        let y = s_to_y(s_mat, net.z0_ohm)?;
        let mut y_sym = vec![vec![C64::zero(); n]; n];
        for i in 0..n {
            for j in 0..n {
                y_sym[i][j] = y[i][j].add(y[j][i]).scale(0.5);
            }
        }
        y_list.push(y_sym);
    }

    let max_f = net
        .freqs_hz
        .iter()
        .copied()
        .fold(0.0_f64, f64::max)
        .max(1.0);
    let w_scale = 2.0 * PI * max_f;
    let s_norm: Vec<C64> = net
        .freqs_hz
        .iter()
        .map(|&f| C64::new(0.0, 2.0 * PI * f / w_scale))
        .collect();

    let mut pairs = Vec::new();
    for i in 0..n {
        for j in i..n {
            pairs.push((i, j));
        }
    }

    let w_min = s_norm.iter().map(|c| c.abs()).fold(f64::INFINITY, f64::min);
    let w_max = s_norm.iter().map(|c| c.abs()).fold(0.0_f64, f64::max);

    let mut poles: Vec<C64> = Vec::with_capacity(num_poles);
    let n_pairs = num_poles / 2;
    if num_poles % 2 == 1 {
        poles.push(C64::new(-0.1 * (w_min + w_max).max(0.1), 0.0));
    }
    for k in 0..n_pairs {
        let wk = w_min + (w_max - w_min) * ((k as f64) + 0.5) / (n_pairs.max(1) as f64);
        let alpha = -0.02 * wk.max(0.05);
        poles.push(C64::new(alpha, wk));
        poles.push(C64::new(alpha, -wk));
    }

    for _ in 0..vf_iters {
        let (phi_cols, meta) = build_vf_basis(&s_norm, &poles);
        let p_dim = phi_cols.len();
        let n_fcols = p_dim + 2;
        let n_scols = p_dim + 1;
        let n_tot = n_fcols + n_scols;

        let mut r22_rows: Vec<Vec<f64>> = Vec::new();
        let mut r22_frob_sq = 0.0_f64;

        for &(ri, cj) in &pairs {
            let mut a_real = vec![vec![0.0_f64; n_tot]; 2 * m];
            for k in 0..m {
                let fk = y_list[k][ri][cj];
                for c in 0..p_dim {
                    let phi_kc = phi_cols[c][k];
                    a_real[k][c] = phi_kc.re;
                    a_real[m + k][c] = phi_kc.im;
                    let mf = fk.mul(phi_kc);
                    a_real[k][n_fcols + c] = -mf.re;
                    a_real[m + k][n_fcols + c] = -mf.im;
                }
                a_real[k][p_dim] = 1.0;
                a_real[k][p_dim + 1] = s_norm[k].re;
                a_real[m + k][p_dim + 1] = s_norm[k].im;
                a_real[k][n_fcols + p_dim] = -fk.re;
                a_real[m + k][n_fcols + p_dim] = -fk.im;
            }
            let (r_mat, _) = householder_qr(&a_real, None);
            for r_row in r_mat.iter().take(n_tot).skip(n_fcols) {
                let row: Vec<f64> = r_row[n_fcols..n_tot].to_vec();
                for &v in &row {
                    r22_frob_sq += v * v;
                }
                r22_rows.push(row);
            }
        }

        let mut nt_row = vec![0.0_f64; n_scols];
        for (c, col) in phi_cols.iter().enumerate() {
            nt_row[c] = col.iter().map(|z| z.re).sum();
        }
        nt_row[p_dim] = m as f64;
        let nt_norm = nt_row.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-12);
        let scale_w = (r22_frob_sq.sqrt() / nt_norm) * 1e-2;
        let scaled_nt: Vec<f64> = nt_row.iter().map(|&v| v * scale_w).collect();

        let mut a_sig = r22_rows;
        a_sig.push(scaled_nt);
        let mut b_sig = vec![0.0_f64; a_sig.len()];
        *b_sig.last_mut().unwrap() = scale_w * (m as f64);

        let x_sig = real_lstsq(&a_sig, &b_sig);
        let mut d_tilde = x_sig[p_dim];
        if d_tilde.abs() < 1e-6 {
            d_tilde = if d_tilde >= 0.0 { 1e-6 } else { -1e-6 };
        }

        let mut h_zeros = vec![vec![0.0_f64; p_dim]; p_dim];
        let mut col_i = 0usize;
        for &pm in &meta {
            match pm {
                NormPoleMeta::Real(a_re) => {
                    h_zeros[col_i][col_i] = a_re;
                    for (c, &xc) in x_sig.iter().take(p_dim).enumerate() {
                        h_zeros[col_i][c] -= xc / d_tilde;
                    }
                    col_i += 1;
                }
                NormPoleMeta::Conj(a_c) => {
                    h_zeros[col_i][col_i] = a_c.re;
                    h_zeros[col_i][col_i + 1] = a_c.im;
                    h_zeros[col_i + 1][col_i] = -a_c.im;
                    h_zeros[col_i + 1][col_i + 1] = a_c.re;
                    for (c, &xc) in x_sig.iter().take(p_dim).enumerate() {
                        h_zeros[col_i][c] -= 2.0 * xc / d_tilde;
                    }
                    col_i += 2;
                }
            }
        }

        let raw_new = francis_real_eigvals(&h_zeros);
        let mut stabilized = Vec::with_capacity(p_dim);
        let mut used = vec![false; raw_new.len()];
        for i in 0..raw_new.len() {
            if used[i] {
                continue;
            }
            let p = raw_new[i];
            let re_p = if p.re.abs() > 1e-6 {
                -p.re.abs()
            } else {
                -1e-6
            };
            if p.im.abs() < 1e-9 {
                stabilized.push(C64::new(re_p, 0.0));
                used[i] = true;
            } else {
                let mut partner = None;
                let mut best_d = f64::INFINITY;
                for (j, &pj) in raw_new.iter().enumerate().skip(i + 1) {
                    if !used[j] {
                        let d = pj.sub(p.conj()).abs();
                        if d < best_d {
                            best_d = d;
                            partner = Some(j);
                        }
                    }
                }
                let im_p = p.im.abs();
                stabilized.push(C64::new(re_p, im_p));
                stabilized.push(C64::new(re_p, -im_p));
                used[i] = true;
                if let Some(pj) = partner {
                    used[pj] = true;
                }
            }
        }
        if stabilized.len() == p_dim {
            poles = stabilized;
        }
    }

    let (phi_cols, meta) = build_vf_basis(&s_norm, &poles);
    let p_dim = phi_cols.len();
    let nv = p_dim + 1;
    let mut a_real = vec![vec![0.0_f64; nv]; 2 * m];
    for k in 0..m {
        for c in 0..p_dim {
            a_real[k][c] = phi_cols[c][k].re;
            a_real[m + k][c] = phi_cols[c][k].im;
        }
        a_real[k][p_dim] = 1.0;
    }

    let mut r_blocks = vec![vec![vec![0.0_f64; n]; n]; p_dim];
    let mut d_mat = vec![vec![0.0_f64; n]; n];
    for &(ri, cj) in &pairs {
        let mut b_real = vec![0.0_f64; 2 * m];
        for k in 0..m {
            b_real[k] = y_list[k][ri][cj].re;
            b_real[m + k] = y_list[k][ri][cj].im;
        }
        let sol = real_lstsq(&a_real, &b_real);
        for (k, r_blk) in r_blocks.iter_mut().enumerate() {
            let val = sol[k] * w_scale;
            r_blk[ri][cj] = val;
            r_blk[cj][ri] = val;
        }
        d_mat[ri][cj] = sol[p_dim];
        d_mat[cj][ri] = sol[p_dim];
    }

    let mut phys_poles = Vec::new();
    let mut col = 0usize;
    for pm in meta {
        match pm {
            NormPoleMeta::Real(a_re) => {
                phys_poles.push(RationalPoleBlock::Real {
                    pole: a_re * w_scale,
                    residue: r_blocks[col].clone(),
                });
                col += 1;
            }
            NormPoleMeta::Conj(a_c) => {
                phys_poles.push(RationalPoleBlock::ConjPair {
                    sigma: a_c.re * w_scale,
                    omega: a_c.im * w_scale,
                    r1: r_blocks[col].clone(),
                    r2: r_blocks[col + 1].clone(),
                });
                col += 2;
            }
        }
    }

    Ok(RationalAdmittanceModel {
        num_ports: n,
        z0_ohm: net.z0_ohm,
        poles: phys_poles,
        d_mat,
        e_mat: vec![vec![0.0_f64; n]; n],
        max_fit_freq_hz: max_f,
    })
}

/// Enforce global passivity across `[0, infinity)` via Hamiltonian crossing detection and
/// cumulative full-Gramian constrained QP residue perturbation (Hildreth dual coordinate descent).
pub fn enforce_passivity_qp(
    model: &mut RationalAdmittanceModel,
    fit_freqs_hz: &[f64],
    margin: f64,
    max_outer: usize,
) -> Result<(usize, usize), String> {
    let n = model.num_ports;
    let p_dim: usize = model
        .poles
        .iter()
        .map(|b| match b {
            RationalPoleBlock::Real { .. } => 1,
            RationalPoleBlock::ConjPair { .. } => 2,
        })
        .sum();
    let nv = p_dim + 1;

    let mut pairs = Vec::new();
    for i in 0..n {
        for j in i..n {
            pairs.push((i, j));
        }
    }
    let n_pairs = pairs.len();

    let max_f = fit_freqs_hz
        .iter()
        .copied()
        .fold(model.max_fit_freq_hz, f64::max)
        .max(1.0);
    let min_f = fit_freqs_hz
        .iter()
        .copied()
        .fold(f64::INFINITY, f64::min)
        .max(1e5);
    let w_scale = 2.0 * PI * max_f;

    let orig_model = model.clone();
    let basis_at_w = |w_opt: Option<f64>| -> Vec<C64> {
        let mut b = vec![C64::zero(); nv];
        let Some(w) = w_opt else {
            b[p_dim] = C64::one();
            return b;
        };
        let s = C64::new(0.0, w);
        let mut col = 0usize;
        for block in &orig_model.poles {
            match block {
                RationalPoleBlock::Real { pole, .. } => {
                    b[col] = C64::new(w_scale, 0.0).div(s.sub(C64::new(*pole, 0.0)));
                    col += 1;
                }
                RationalPoleBlock::ConjPair { sigma, omega, .. } => {
                    let p = C64::new(*sigma, *omega);
                    let pc = p.conj();
                    let t1 = C64::new(w_scale, 0.0).div(s.sub(p));
                    let t2 = C64::new(w_scale, 0.0).div(s.sub(pc));
                    b[col] = t1.add(t2);
                    b[col + 1] = C64::j().mul(t1).sub(C64::j().mul(t2));
                    col += 2;
                }
            }
        }
        b[p_dim] = C64::one();
        b
    };

    let m_fit = fit_freqs_hz.len().max(1);
    let mut h_fit = vec![vec![0.0_f64; nv]; nv];
    for &f in fit_freqs_hz {
        let bv = basis_at_w(Some(2.0 * PI * f));
        for i in 0..nv {
            for j in 0..nv {
                h_fit[i][j] += (bv[i].re * bv[j].re + bv[i].im * bv[j].im) / (m_fit as f64);
            }
        }
    }
    for (i, row) in h_fit.iter_mut().enumerate() {
        let d = row[i].max(1e-18);
        row[i] += 1e-7 * d;
    }
    let h_inv = dense_invert_real(&h_fit)?;
    let mut active_constraints: Vec<(Option<f64>, Vec<C64>)> = Vec::new();

    for outer in 0..max_outer {
        let mut gd_c = vec![vec![C64::zero(); n]; n];
        for i in 0..n {
            for j in 0..n {
                gd_c[i][j] = C64::new(model.d_mat[i][j] + model.d_mat[j][i], 0.0);
            }
        }
        let (ev_d, u_d) = jacobi_hermitian_eigh_sorted(&gd_c);
        let mut new_inf_viols: Vec<(f64, Option<f64>, Vec<C64>)> = Vec::new();
        for (k, &lam) in ev_d.iter().enumerate() {
            if lam < margin * 0.5 {
                new_inf_viols.push((lam, None, u_d[k].clone()));
            }
        }

        let crossings = model.hamiltonian_imaginary_crossings();

        let mut test_ws: Vec<f64> = Vec::with_capacity(400);
        for k in 0..=200 {
            test_ws.push(2.0 * PI * (2.5 * max_f) * (k as f64) / 200.0);
        }
        let log_lo = (min_f * 0.05).max(1e5).ln();
        let log_hi = (max_f * 40.0).ln();
        for k in 0..=120 {
            let f = (log_lo + (log_hi - log_lo) * (k as f64) / 120.0).exp();
            test_ws.push(2.0 * PI * f);
        }
        if let Some(ref crs) = crossings {
            if !crs.is_empty() {
                let mut pts = Vec::with_capacity(crs.len() + 2);
                pts.push(0.0);
                pts.extend_from_slice(crs);
                pts.push(crs[crs.len() - 1] * 2.5);
                for win in pts.windows(2) {
                    test_ws.push(0.5 * (win[0] + win[1]));
                    test_ws.push(0.25 * win[0] + 0.75 * win[1]);
                    test_ws.push(0.75 * win[0] + 0.25 * win[1]);
                }
            }
        }

        let mut freq_viols: Vec<(f64, f64, Vec<C64>)> = Vec::new();
        for w in test_ws {
            let y = model.eval_y(C64::new(0.0, w));
            let mut g_mat = vec![vec![C64::zero(); n]; n];
            for i in 0..n {
                for j in 0..n {
                    g_mat[i][j] = y[i][j].add(y[j][i].conj());
                }
            }
            let (ev, u) = jacobi_hermitian_eigh_sorted(&g_mat);
            if ev[0] < margin * 0.25 {
                freq_viols.push((ev[0], w, u[0].clone()));
            }
        }

        if new_inf_viols.is_empty()
            && freq_viols.is_empty()
            && crossings.as_ref().is_some_and(Vec::is_empty)
        {
            return Ok((outer, 0));
        }

        if new_inf_viols.is_empty() && freq_viols.is_empty() {
            if let Some(ref crs) = crossings {
                for &w in crs {
                    let y = model.eval_y(C64::new(0.0, w));
                    let mut g_mat = vec![vec![C64::zero(); n]; n];
                    for i in 0..n {
                        for j in 0..n {
                            g_mat[i][j] = y[i][j].add(y[j][i].conj());
                        }
                    }
                    let (ev, u) = jacobi_hermitian_eigh_sorted(&g_mat);
                    freq_viols.push((ev[0], w, u[0].clone()));
                }
            }
        }

        freq_viols.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut added = 0usize;
        for (_, w_opt, u) in new_inf_viols {
            active_constraints.push((w_opt, u));
            added += 1;
        }
        for (_, w, u) in freq_viols {
            let tail_start = active_constraints.len().saturating_sub(12);
            let distinct = active_constraints[tail_start..]
                .iter()
                .all(|(cw, _)| cw.is_none_or(|cwf| (w - cwf).abs() > 5e-4 * w_scale));
            if distinct {
                active_constraints.push((Some(w), u));
                added += 1;
            }
            if added >= 12 {
                break;
            }
        }
        if active_constraints.len() > 96 {
            let drain_n = active_constraints.len() - 96;
            active_constraints.drain(0..drain_n);
        }

        let m_con = active_constraints.len();
        let n_vars = n_pairs * nv;
        let mut g_con = vec![vec![0.0_f64; n_vars]; m_con];
        let mut b_con = vec![0.0_f64; m_con];

        for (ci, (w_opt, u)) in active_constraints.iter().enumerate() {
            let bv = basis_at_w(*w_opt);
            for (p_idx, &(i, j)) in pairs.iter().enumerate() {
                let u_ij = if i == j {
                    u[i].conj().mul(u[j])
                } else {
                    u[i].conj().mul(u[j]).add(u[j].conj().mul(u[i]))
                };
                for (k, &bvk) in bv.iter().enumerate() {
                    g_con[ci][p_idx * nv + k] = 2.0 * u_ij.mul(bvk).re;
                }
            }
            let lam0 = match w_opt {
                None => {
                    let mut acc = 0.0_f64;
                    for i in 0..n {
                        for j in 0..n {
                            let g0 = orig_model.d_mat[i][j] + orig_model.d_mat[j][i];
                            acc += u[i].conj().mul(u[j]).re * g0;
                        }
                    }
                    acc
                }
                Some(w) => {
                    let y0 = orig_model.eval_y(C64::new(0.0, *w));
                    let mut acc = C64::zero();
                    for i in 0..n {
                        for j in 0..n {
                            let g0 = y0[i][j].add(y0[j][i].conj());
                            acc = acc.add(u[i].conj().mul(g0).mul(u[j]));
                        }
                    }
                    acc.re
                }
            };
            b_con[ci] = margin - lam0;
        }

        let mut w_inv_gt = vec![vec![0.0_f64; m_con]; n_vars];
        for (p_idx, &(i, j)) in pairs.iter().enumerate() {
            let inv_sym = if i == j { 1.0 } else { 0.5 };
            let off = p_idx * nv;
            for (ci, g_row) in g_con.iter().enumerate() {
                for r in 0..nv {
                    let mut acc = 0.0_f64;
                    for c in 0..nv {
                        acc += h_inv[r][c] * g_row[off + c];
                    }
                    w_inv_gt[off + r][ci] = acc * inv_sym;
                }
            }
        }

        let mut q_dual = vec![vec![0.0_f64; m_con]; m_con];
        for i in 0..m_con {
            for j in i..m_con {
                let mut acc = 0.0_f64;
                for v in 0..n_vars {
                    acc += g_con[i][v] * w_inv_gt[v][j];
                }
                q_dual[i][j] = acc;
                q_dual[j][i] = acc;
            }
        }

        let mut mu = vec![0.0_f64; m_con];
        for _ in 0..800 {
            let mut max_d = 0.0_f64;
            for i in 0..m_con {
                let diag = q_dual[i][i];
                if diag <= 1e-30 {
                    continue;
                }
                let dot: f64 = q_dual[i].iter().zip(mu.iter()).map(|(q, m)| q * m).sum();
                let new_mu = (mu[i] + (b_con[i] - dot) / diag).max(0.0);
                max_d = max_d.max((new_mu - mu[i]).abs());
                mu[i] = new_mu;
            }
            if max_d < 1e-13 {
                break;
            }
        }

        let dx: Vec<f64> = w_inv_gt
            .iter()
            .map(|row| row.iter().zip(mu.iter()).map(|(w, m)| w * m).sum())
            .collect();

        *model = orig_model.clone();
        for (p_idx, &(i, j)) in pairs.iter().enumerate() {
            let off = p_idx * nv;
            let mut col = 0usize;
            for block in &mut model.poles {
                match block {
                    RationalPoleBlock::Real { residue, .. } => {
                        let dv = dx[off + col] * w_scale;
                        residue[i][j] += dv;
                        if i != j {
                            residue[j][i] += dv;
                        }
                        col += 1;
                    }
                    RationalPoleBlock::ConjPair { r1, r2, .. } => {
                        let d1 = dx[off + col] * w_scale;
                        let d2 = dx[off + col + 1] * w_scale;
                        r1[i][j] += d1;
                        r2[i][j] += d2;
                        if i != j {
                            r1[j][i] += d1;
                            r2[j][i] += d2;
                        }
                        col += 2;
                    }
                }
            }
            let dd = dx[off + p_dim];
            model.d_mat[i][j] += dd;
            if i != j {
                model.d_mat[j][i] += dd;
            }
        }
    }

    let rem_cross = model
        .hamiltonian_imaginary_crossings()
        .map_or(usize::MAX, |v| v.len());
    Ok((max_outer, rem_cross))
}

/// Verify passivity, reciprocity, causality (Kramers-Kronig & pre-cursor), and in-band accuracy.
pub fn verify_macromodel_invariants(
    model: &RationalAdmittanceModel,
    ref_net: &MultiPortNetwork,
    qp_iters: usize,
) -> Result<MacromodelInvariantReport, String> {
    let n = model.num_ports;
    let crossings = model.hamiltonian_imaginary_crossings();
    let num_crossings = crossings.as_ref().map_or(usize::MAX, Vec::len);

    let mut max_pole_re = f64::NEG_INFINITY;
    for b in &model.poles {
        match b {
            RationalPoleBlock::Real { pole, .. } => max_pole_re = max_pole_re.max(*pole),
            RationalPoleBlock::ConjPair { sigma, .. } => max_pole_re = max_pole_re.max(*sigma),
        }
    }

    let max_f = model.max_fit_freq_hz.max(1.0);
    let mut sweep_freqs = Vec::with_capacity(300);
    for k in 0..=150 {
        sweep_freqs.push(2.0 * max_f * (k as f64) / 150.0);
    }
    let l0 = (max_f * 1e-3).ln();
    let l1 = (max_f * 50.0).ln();
    for k in 0..=100 {
        sweep_freqs.push((l0 + (l1 - l0) * (k as f64) / 100.0).exp());
    }

    let mut min_g_ev = f64::INFINITY;
    let mut max_sv = 0.0_f64;
    let mut max_rec = 0.0_f64;
    for f in sweep_freqs {
        let y = model.eval_y(C64::new(0.0, 2.0 * PI * f));
        let mut g_mat = vec![vec![C64::zero(); n]; n];
        for i in 0..n {
            for j in 0..n {
                g_mat[i][j] = y[i][j].add(y[j][i].conj());
            }
        }
        let (ev, _) = jacobi_hermitian_eigh_sorted(&g_mat);
        min_g_ev = min_g_ev.min(ev[0]);
        let s = y_to_s(&y, model.z0_ohm)?;
        max_sv = max_sv.max(max_singular_value(&s));
        max_rec = max_rec.max(reciprocity_error_frobenius(&s));
    }

    let mut max_db_err = 0.0_f64;
    let mut max_abs_err = 0.0_f64;
    for (fi, &f) in ref_net.freqs_hz.iter().enumerate() {
        let s_fit = model.eval_s_at_freq(f)?;
        let s_ref = &ref_net.s_params[fi];
        for i in 0..n {
            for j in 0..n {
                max_abs_err = max_abs_err.max(s_fit[i][j].sub(s_ref[i][j]).abs());
                let ref_mag = s_ref[i][j].abs();
                if ref_mag > 0.03 {
                    let db_fit = 20.0 * s_fit[i][j].abs().max(1e-12).log10();
                    let db_ref = 20.0 * ref_mag.log10();
                    max_db_err = max_db_err.max((db_fit - db_ref).abs());
                }
            }
        }
    }

    let mut max_precursor = 0.0_f64;
    for k in 1..=10 {
        for row in model.eval_impulse_y(-(k as f64) * 1e-11) {
            for v in row {
                max_precursor = max_precursor.max(v.abs());
            }
        }
    }

    let w_probe = 2.0 * PI * (0.5 * max_f);
    let y_probe = model.eval_y(C64::new(0.0, w_probe));
    let h_probe = y_probe[0][0].sub(C64::new(model.d_mat[0][0], 0.0));
    // Symmetric log-ratio quadrature u = w_probe * exp(x), x in [-20, 20] (even midpoint panels -> exact P.V. around x=0)
    let n_kk = 60000usize;
    let x_max = 16.0_f64;
    let dx = (2.0 * x_max) / (n_kk as f64);
    let mut kk_re_est = 0.0_f64;
    for k in 0..n_kk {
        let x = -x_max + ((k as f64) + 0.5) * dx;
        let u = w_probe * x.exp();
        let im_u = model.eval_y(C64::new(0.0, u))[0][0].im;
        kk_re_est -= (1.0 / PI) * ((u * im_u - w_probe * h_probe.im) / (w_probe * x.sinh())) * dx;
    }
    let kk_rel_err = (kk_re_est - h_probe.re).abs() / h_probe.abs().max(1e-9);

    Ok(MacromodelInvariantReport {
        qp_outer_iterations: qp_iters,
        hamiltonian_imag_crossings: num_crossings,
        min_g_eigenvalue_sweep: min_g_ev,
        max_singular_value_s: max_sv,
        max_reciprocity_error_frob: max_rec,
        max_pole_real_part: max_pole_re,
        max_precursor_impulse: max_precursor,
        kramers_kronig_rel_error: kk_rel_err,
        max_inband_s_db_error: max_db_err,
        max_inband_s_abs_error: max_abs_err,
    })
}

/// Exact analytic 2-port lossy microstrip transmission-line S-parameters across `freqs_hz`.
pub fn analytic_microstrip_2port(
    freqs_hz: &[f64],
    z0_ohm: f64,
    z_line_ohm: f64,
    eps_eff: f64,
    length_m: f64,
    alpha_db_per_m_at_1ghz: f64,
) -> MultiPortNetwork {
    let mut s_params = Vec::with_capacity(freqs_hz.len());
    for &f in freqs_hz {
        let beta = 2.0 * PI * f * eps_eff.sqrt() / C0;
        let alpha = (alpha_db_per_m_at_1ghz / 8.685_889_6) * (f / 1e9).max(1e-6).sqrt();
        let gl = C64::new(alpha * length_m, beta * length_m);
        let ep = gl.exp();
        let em = C64::new(-gl.re, -gl.im).exp();
        let ch = ep.add(em).scale(0.5);
        let sh = ep.sub(em).scale(0.5);

        let a = ch;
        let b = sh.scale(z_line_ohm);
        let c = sh.scale(1.0 / z_line_ohm);
        let d = ch;
        let denom = a.add(b.scale(1.0 / z0_ohm)).add(c.scale(z0_ohm)).add(d);
        let s11 = a
            .add(b.scale(1.0 / z0_ohm))
            .sub(c.scale(z0_ohm))
            .sub(d)
            .div(denom);
        let s21 = C64::new(2.0, 0.0).div(denom);
        s_params.push(vec![vec![s11, s21], vec![s21, s11]]);
    }
    MultiPortNetwork {
        num_ports: 2,
        z0_ohm,
        freqs_hz: freqs_hz.to_vec(),
        s_params,
    }
}

/// Exact analytic 4-port symmetric coupled-line directional coupler S-parameters.
pub fn analytic_coupled_line_4port(
    freqs_hz: &[f64],
    z0_ohm: f64,
    z0_even_ohm: f64,
    z0_odd_ohm: f64,
    eps_eff: f64,
    length_m: f64,
    alpha_np_per_m_at_1ghz: f64,
) -> MultiPortNetwork {
    let mut s_params = Vec::with_capacity(freqs_hz.len());
    for &f in freqs_hz {
        let beta = 2.0 * PI * f * eps_eff.sqrt() / C0;
        let alpha = alpha_np_per_m_at_1ghz * (f / 1e9).max(1e-6).sqrt();
        let gl = C64::new(alpha * length_m, beta * length_m);
        let ep = gl.exp();
        let em = C64::new(-gl.re, -gl.im).exp();
        let ch = ep.add(em).scale(0.5);
        let sh = ep.sub(em).scale(0.5);

        let tline_s = |zc: f64| -> (C64, C64) {
            let den = ch.scale(2.0).add(sh.scale(zc / z0_ohm + z0_ohm / zc));
            let s11 = sh.scale(zc / z0_ohm - z0_ohm / zc).div(den);
            let s21 = C64::new(2.0, 0.0).div(den);
            (s11, s21)
        };
        let (se11, se21) = tline_s(z0_even_ohm);
        let (so11, so21) = tline_s(z0_odd_ohm);

        let s11 = se11.add(so11).scale(0.5);
        let s21 = se21.add(so21).scale(0.5);
        let s31 = se11.sub(so11).scale(0.5);
        let s41 = se21.sub(so21).scale(0.5);

        s_params.push(vec![
            vec![s11, s21, s31, s41],
            vec![s21, s11, s41, s31],
            vec![s31, s41, s11, s21],
            vec![s41, s31, s21, s11],
        ]);
    }
    MultiPortNetwork {
        num_ports: 4,
        z0_ohm,
        freqs_hz: freqs_hz.to_vec(),
        s_params,
    }
}
