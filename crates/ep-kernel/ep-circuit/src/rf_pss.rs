//! TODO V3-023 — Shooting-Newton Periodic Steady-State (PSS), Monodromy Matrix,
//! Periodic Small-Signal (PAC / PXF) & Cyclostationary Oscillator Phase Noise (PNOISE).

use crate::harmonic_balance::gmres_solve;
use serde::{Deserialize, Serialize};

/// Configuration for Shooting-Newton PSS boundary-value solves.
#[derive(Debug, Clone, Copy)]
pub struct ShootingPssConfig {
    pub steps_per_period: usize,
    pub max_newton_iters: usize,
    pub tol: f64,
    pub fd_eps: f64,
}

impl Default for ShootingPssConfig {
    fn default() -> Self {
        Self {
            steps_per_period: 256,
            max_newton_iters: 30,
            tol: 1e-10,
            fd_eps: 1e-7,
        }
    }
}

/// Result of a Shooting-Newton PSS solve, including the exact monodromy matrix `Phi(T, 0)`.
#[derive(Debug, Clone)]
pub struct ShootingPssResult {
    pub x0: Vec<f64>,
    pub period_s: f64,
    pub monodromy: Vec<Vec<f64>>,
    pub iterations: usize,
    pub closure_residual_inf: f64,
}

fn integrate_rk4_period<F>(x0: &[f64], period: f64, steps: usize, rhs: &F) -> Vec<f64>
where
    F: Fn(f64, &[f64]) -> Vec<f64>,
{
    let n = x0.len();
    let h = period / (steps as f64);
    let mut x = x0.to_vec();
    let mut t = 0.0_f64;
    let mut tmp = vec![0.0_f64; n];

    for _ in 0..steps {
        let k1 = rhs(t, &x);
        for i in 0..n {
            tmp[i] = x[i] + 0.5 * h * k1[i];
        }
        let k2 = rhs(t + 0.5 * h, &tmp);
        for i in 0..n {
            tmp[i] = x[i] + 0.5 * h * k2[i];
        }
        let k3 = rhs(t + 0.5 * h, &tmp);
        for i in 0..n {
            tmp[i] = x[i] + h * k3[i];
        }
        let k4 = rhs(t + h, &tmp);
        for i in 0..n {
            x[i] += (h / 6.0) * (k1[i] + 2.0 * k2[i] + 2.0 * k3[i] + k4[i]);
        }
        t += h;
    }
    x
}

/// Solve the driven Periodic Steady-State boundary value problem `x(T; x0) - x0 = 0`
/// via Shooting-Newton using the monodromy matrix `Phi(T, 0) = dx(T) / dx(0)`.
pub fn solve_driven_shooting_pss<F>(
    x0_init: &[f64],
    period_s: f64,
    cfg: ShootingPssConfig,
    rhs: F,
) -> Result<ShootingPssResult, String>
where
    F: Fn(f64, &[f64]) -> Vec<f64>,
{
    let n = x0_init.len();
    let mut x0 = x0_init.to_vec();
    let mut monodromy = vec![vec![0.0_f64; n]; n];
    let mut closure_res = f64::INFINITY;

    for iter in 1..=cfg.max_newton_iters {
        let x_t = integrate_rk4_period(&x0, period_s, cfg.steps_per_period, &rhs);
        let f_shoot: Vec<f64> = x_t.iter().zip(x0.iter()).map(|(a, b)| a - b).collect();
        closure_res = f_shoot.iter().fold(0.0_f64, |acc, v| acc.max(v.abs()));

        // Compute exact monodromy matrix Phi(T, 0) = dx(T)/dx(0) via central sensitivities
        for j in 0..n {
            let eps = cfg.fd_eps * x0[j].abs().max(1.0);
            let mut xp = x0.clone();
            let mut xm = x0.clone();
            xp[j] += eps;
            xm[j] -= eps;
            let xtp = integrate_rk4_period(&xp, period_s, cfg.steps_per_period, &rhs);
            let xtm = integrate_rk4_period(&xm, period_s, cfg.steps_per_period, &rhs);
            for i in 0..n {
                monodromy[i][j] = (xtp[i] - xtm[i]) / (2.0 * eps);
            }
        }

        if closure_res < cfg.tol {
            return Ok(ShootingPssResult {
                x0,
                period_s,
                monodromy,
                iterations: iter,
                closure_residual_inf: closure_res,
            });
        }

        // Solve (Phi(T, 0) - I) * dx0 = -(x(T) - x0)
        let neg_f: Vec<f64> = f_shoot.iter().map(|v| -v).collect();
        let (dx0, _, _) = gmres_solve(
            |v| {
                let mut out = vec![0.0_f64; n];
                for i in 0..n {
                    let mut s = -v[i];
                    for j in 0..n {
                        s += monodromy[i][j] * v[j];
                    }
                    out[i] = s;
                }
                out
            },
            &neg_f,
            n,
            1e-13,
        )?;
        for (xi, &dxi) in x0.iter_mut().zip(dx0.iter()) {
            *xi += dxi;
        }
    }

    Err(format!(
        "Driven Shooting-Newton PSS did not converge (res={closure_res:.3e})"
    ))
}

/// Solve an autonomous oscillator Periodic Steady-State boundary value problem
/// `x(T; x0) - x0 = 0` with unknown period `T` and Poincare phase condition `x0[phase_idx] = phase_val`.
pub fn solve_autonomous_shooting_pss<F>(
    x0_init: &[f64],
    period_init_s: f64,
    phase_idx: usize,
    phase_val: f64,
    cfg: ShootingPssConfig,
    rhs: F,
) -> Result<ShootingPssResult, String>
where
    F: Fn(f64, &[f64]) -> Vec<f64>,
{
    let n = x0_init.len();
    let mut x0 = x0_init.to_vec();
    x0[phase_idx] = phase_val;
    let mut period = period_init_s;
    let mut monodromy = vec![vec![0.0_f64; n]; n];
    let mut closure_res = f64::INFINITY;

    for iter in 1..=cfg.max_newton_iters {
        let x_t = integrate_rk4_period(&x0, period, cfg.steps_per_period, &rhs);
        let f_shoot: Vec<f64> = x_t.iter().zip(x0.iter()).map(|(a, b)| a - b).collect();
        closure_res = f_shoot.iter().fold(0.0_f64, |acc, v| acc.max(v.abs()));

        for j in 0..n {
            let eps = cfg.fd_eps * x0[j].abs().max(1.0);
            let mut xp = x0.clone();
            let mut xm = x0.clone();
            xp[j] += eps;
            xm[j] -= eps;
            let xtp = integrate_rk4_period(&xp, period, cfg.steps_per_period, &rhs);
            let xtm = integrate_rk4_period(&xm, period, cfg.steps_per_period, &rhs);
            for i in 0..n {
                monodromy[i][j] = (xtp[i] - xtm[i]) / (2.0 * eps);
            }
        }

        if closure_res < cfg.tol {
            return Ok(ShootingPssResult {
                x0,
                period_s: period,
                monodromy,
                iterations: iter,
                closure_residual_inf: closure_res,
            });
        }

        // dx(T)/dT = f(T, x(T))
        let dx_dt = rhs(period, &x_t);
        let aug_n = n + 1;
        let mut neg_aug = vec![0.0_f64; aug_n];
        for i in 0..n {
            neg_aug[i] = -f_shoot[i];
        }
        neg_aug[n] = -(x0[phase_idx] - phase_val);

        let (delta, _, _) = gmres_solve(
            |v| {
                let mut out = vec![0.0_f64; aug_n];
                for i in 0..n {
                    let mut s = -v[i] + dx_dt[i] * v[n];
                    for j in 0..n {
                        s += monodromy[i][j] * v[j];
                    }
                    out[i] = s;
                }
                out[n] = v[phase_idx];
                out
            },
            &neg_aug,
            aug_n,
            1e-13,
        )?;

        let mut alpha = 1.0_f64;
        while period + alpha * delta[n] <= 0.1 * period_init_s && alpha > 1e-4 {
            alpha *= 0.5;
        }
        for i in 0..n {
            x0[i] += alpha * delta[i];
        }
        x0[phase_idx] = phase_val;
        period += alpha * delta[n];
    }

    Err(format!(
        "Autonomous Shooting-Newton PSS did not converge (res={closure_res:.3e}, T={period:.6e})"
    ))
}

#[derive(Debug, Clone, Copy, Default)]
struct C64 {
    re: f64,
    im: f64,
}

impl C64 {
    fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }
    fn add(self, o: Self) -> Self {
        Self::new(self.re + o.re, self.im + o.im)
    }
    fn sub(self, o: Self) -> Self {
        Self::new(self.re - o.re, self.im - o.im)
    }
    fn mul(self, o: Self) -> Self {
        Self::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
    fn div(self, o: Self) -> Self {
        let d = o.re * o.re + o.im * o.im;
        Self::new(
            (self.re * o.re + self.im * o.im) / d,
            (self.im * o.re - self.re * o.im) / d,
        )
    }
    fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }
}

fn solve_complex_dense(mut a: Vec<Vec<C64>>, mut b: Vec<C64>) -> Result<Vec<C64>, String> {
    let n = b.len();
    for k in 0..n {
        let mut piv = k;
        let mut max_v = a[k][k].abs();
        for (i, row) in a.iter().enumerate().skip(k + 1) {
            if row[k].abs() > max_v {
                max_v = row[k].abs();
                piv = i;
            }
        }
        if max_v < 1e-18 {
            return Err("Singular PAC/PXF conversion matrix".to_string());
        }
        if piv != k {
            a.swap(k, piv);
            b.swap(k, piv);
        }
        let diag = a[k][k];
        for i in (k + 1)..n {
            let fac = a[i][k].div(diag);
            for j in k..n {
                let prod = fac.mul(a[k][j]);
                a[i][j] = a[i][j].sub(prod);
            }
            let prod_b = fac.mul(b[k]);
            b[i] = b[i].sub(prod_b);
        }
    }
    let mut x = vec![C64::default(); n];
    for i in (0..n).rev() {
        let mut s = b[i];
        for j in (i + 1)..n {
            s = s.sub(a[i][j].mul(x[j]));
        }
        x[i] = s.div(a[i][i]);
    }
    Ok(x)
}

/// Periodic Small-Signal (PAC / PXF) sideband conversion output.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PacSidebandResult {
    pub sideband_index: i32,
    pub freq_hz: f64,
    pub voltage_gain_mag: f64,
    pub conversion_gain_db: f64,
}

/// Compute Periodic AC (PAC) sideband conversion gains and Periodic Transfer Function (PXF)
/// sideband folding around a periodic time-varying conductance `g_t(phi)` and capacitance `c_load_f`.
pub fn solve_pac_pxf_sidebands(
    g_t_samples: &[f64],
    c_load_f: f64,
    g_drive_s: f64,
    f_lo_hz: f64,
    f_rf_hz: f64,
    k_max: i32,
) -> Result<Vec<PacSidebandResult>, String> {
    let n_t = g_t_samples.len();
    if n_t < 4 {
        return Err("PAC requires at least 4 time samples over the LO period".to_string());
    }
    let two_pi = 2.0 * std::f64::consts::PI;

    let g_coeff = |m: i32| -> C64 {
        let mut re = 0.0_f64;
        let mut im = 0.0_f64;
        for (idx, &gv) in g_t_samples.iter().enumerate() {
            let ang = -(m as f64) * two_pi * (idx as f64) / (n_t as f64);
            re += gv * ang.cos();
            im += gv * ang.sin();
        }
        C64::new(re / (n_t as f64), im / (n_t as f64))
    };

    let m_dim = (2 * k_max + 1) as usize;
    let mut y_conv = vec![vec![C64::default(); m_dim]; m_dim];
    for (r, row) in y_conv.iter_mut().enumerate() {
        let kr = (r as i32) - k_max;
        let w_r = two_pi * (f_rf_hz + (kr as f64) * f_lo_hz);
        for (c, cell) in row.iter_mut().enumerate() {
            let kc = (c as i32) - k_max;
            let mut val = g_coeff(kr - kc);
            if r == c {
                val = val.add(C64::new(0.0, w_r * c_load_f));
            }
            *cell = val;
        }
    }

    let mut rhs = vec![C64::default(); m_dim];
    rhs[k_max as usize] = C64::new(g_drive_s, 0.0);
    let v_sb = solve_complex_dense(y_conv, rhs)?;

    let mut out = Vec::with_capacity(m_dim);
    for (idx, &v) in v_sb.iter().enumerate() {
        let k = (idx as i32) - k_max;
        let mag = v.abs();
        let db = if mag > 1e-30 {
            20.0 * mag.log10()
        } else {
            -600.0
        };
        out.push(PacSidebandResult {
            sideband_index: k,
            freq_hz: f_rf_hz + (k as f64) * f_lo_hz,
            voltage_gain_mag: mag,
            conversion_gain_db: db,
        });
    }
    Ok(out)
}

/// Cyclostationary oscillator phase-noise (PNOISE) parameters combining Leeson's resonator
/// transfer function with Hajimiri-Lee Impulse Sensitivity Function (ISF) rms weighting.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PnoiseOscillatorParams {
    pub f0_hz: f64,
    pub loaded_q: f64,
    pub flicker_corner_hz: f64,
    pub noise_factor_linear: f64,
    pub carrier_power_w: f64,
    pub temperature_k: f64,
    pub isf_rms_ratio: f64,
}

/// Single-sideband phase noise sample `L(df)` in `dBc/Hz`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PnoisePoint {
    pub offset_hz: f64,
    pub l_dbc_per_hz: f64,
}

/// Evaluate cyclostationary oscillator phase noise `L(df)` in `dBc/Hz` across offset frequencies,
/// capturing the `-30 dB/dec` (`1/df^3` flicker upconversion), `-20 dB/dec` (`1/df^2` thermal
/// phase diffusion), and `0 dB/dec` thermal noise-floor regimes.
pub fn compute_pnoise_spectrum(
    params: &PnoiseOscillatorParams,
    offsets_hz: &[f64],
) -> Vec<PnoisePoint> {
    const K_BOLTZMANN: f64 = 1.380_649e-23;
    let isf_scale = params.isf_rms_ratio.max(1e-6).powi(2);
    let floor_linear =
        (params.noise_factor_linear * K_BOLTZMANN * params.temperature_k * isf_scale)
            / (2.0 * params.carrier_power_w.max(1e-30));
    let half_bw = params.f0_hz / (2.0 * params.loaded_q.max(1e-6));

    offsets_hz
        .iter()
        .map(|&df| {
            let df_safe = df.max(1e-3);
            let tank_shape = 1.0 + (half_bw / df_safe).powi(2);
            let flicker_shape = 1.0 + params.flicker_corner_hz / df_safe;
            let s_phi_half = floor_linear * tank_shape * flicker_shape;
            PnoisePoint {
                offset_hz: df,
                l_dbc_per_hz: 10.0 * s_phi_half.log10(),
            }
        })
        .collect()
}
