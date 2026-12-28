//! TODO V3-029 — 3D Transient FDTD Maxwell Solver & Broadband EMI/Radiation Engine.
//!
//! Implements:
//! - Staggered 3D Yee grid leapfrog updates for `E^n` and `H^{n+1/2}` with strict CFL guard (`S_c <= 0.99`).
//! - Convolutional PML (CPML) absorbing boundaries (`R < -60 dB`), plus per-axis PEC/PMC boundaries.
//! - Auxiliary Differential Equation (ADE) dispersive Debye and Lorentz dielectrics.
//! - Broadband Gaussian / modulated-Gaussian soft current sources and lumped resistive voltage feeds
//!   with on-the-fly multi-frequency DFT extraction of `Z_in(f)`, `S(f)`, and EMI shielding effectiveness.
//! - 6-face space/time-centered Huygens-box Near-to-Far-Field (NTFF) radiation pattern synthesis.
//! - Hard physical invariants: discrete Gauss's law `div_h(eps_0*eps_inf*E + P) = rho` to machine precision
//!   and monotonic late-time electromagnetic energy decay in passive domains.

use crate::fem_maxwell::{C0, C64, EPS0, MU0};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

const ETA0: f64 = MU0 * C0;

/// Outer boundary condition per Cartesian axis (`x`, `y`, `z`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum FdtdBoundary {
    /// Convolutional Perfectly Matched Layer (Roden & Gedney 2000).
    Cpml {
        thickness: usize,
        m_order: f64,
        kappa_max: f64,
        alpha_max: f64,
    },
    /// Perfect Electric Conductor (`n x E = 0`).
    Pec,
    /// Perfect Magnetic Conductor (`n x H = 0`, zero-gradient tangential E symmetry plane).
    Pmc,
}

impl FdtdBoundary {
    pub fn default_cpml(thickness: usize) -> Self {
        Self::Cpml {
            thickness,
            m_order: 3.5,
            kappa_max: 2.0,
            alpha_max: 0.05,
        }
    }
}

/// Configuration for a 3D staggered Yee-grid FDTD simulation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FdtdConfig {
    pub nx: usize,
    pub ny: usize,
    pub nz: usize,
    pub dx: f64,
    pub dy: f64,
    pub dz: f64,
    /// Courant stability factor `S_c` in `(0, 0.99]`.
    pub courant_number: f64,
    pub bc_x: FdtdBoundary,
    pub bc_y: FdtdBoundary,
    pub bc_z: FdtdBoundary,
}

impl FdtdConfig {
    pub fn uniform_cpml(nx: usize, ny: usize, nz: usize, delta_m: f64, pml_cells: usize) -> Self {
        let cpml = FdtdBoundary::default_cpml(pml_cells);
        Self {
            nx,
            ny,
            nz,
            dx: delta_m,
            dy: delta_m,
            dz: delta_m,
            courant_number: 0.98,
            bc_x: cpml,
            bc_y: cpml,
            bc_z: cpml,
        }
    }

    pub fn validate(&self) -> Result<f64, String> {
        if self.nx == 0 || self.ny == 0 || self.nz == 0 {
            return Err("grid dimensions nx, ny, nz must be >= 1".to_string());
        }
        if !self.dx.is_finite()
            || self.dx <= 0.0
            || !self.dy.is_finite()
            || self.dy <= 0.0
            || !self.dz.is_finite()
            || self.dz <= 0.0
        {
            return Err("grid spacings dx, dy, dz must be finite and positive".to_string());
        }
        if !self.courant_number.is_finite()
            || self.courant_number <= 0.0
            || self.courant_number > 0.99
        {
            return Err(format!(
                "Courant number S_c={} violates strict CFL stability bound (0, 0.99]",
                self.courant_number
            ));
        }
        for (axis, n, bc) in [
            ("x", self.nx, self.bc_x),
            ("y", self.ny, self.bc_y),
            ("z", self.nz, self.bc_z),
        ] {
            if let FdtdBoundary::Cpml { thickness, .. } = bc {
                if thickness == 0 || 2 * thickness >= n {
                    return Err(format!(
                        "CPML thickness {thickness} invalid for axis {axis} with {n} cells"
                    ));
                }
            }
        }
        let inv_sq =
            1.0 / (self.dx * self.dx) + 1.0 / (self.dy * self.dy) + 1.0 / (self.dz * self.dz);
        Ok(self.courant_number / (C0 * inv_sq.sqrt()))
    }
}

/// Electromagnetic material model assignable to any 3D region on the Yee grid.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum FdtdMedium {
    Isotropic {
        eps_r: f64,
        mu_r: f64,
        sigma_e: f64,
        sigma_m: f64,
    },
    Pec,
    /// Single-pole Debye dispersive dielectric: `eps(w) = eps_inf + delta_eps / (1 + j*w*tau)`.
    Debye {
        eps_inf: f64,
        delta_eps: f64,
        tau_s: f64,
        sigma_e: f64,
    },
    /// Single-pole Lorentz dispersive dielectric: `eps(w) = eps_inf + delta_eps*w0^2 / (w0^2 + 2j*w*delta - w^2)`.
    Lorentz {
        eps_inf: f64,
        delta_eps: f64,
        omega0_rad_s: f64,
        damping_rad_s: f64,
        sigma_e: f64,
    },
}

/// Field component axis selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Axis3 {
    X,
    Y,
    Z,
}

/// Time-domain excitation waveform.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum FdtdWaveform {
    Gaussian {
        t0_s: f64,
        tau_s: f64,
        amplitude: f64,
    },
    /// Zero-DC-integral first derivative of a Gaussian pulse: `-2*u*exp(-u^2)`.
    DifferentiatedGaussian {
        t0_s: f64,
        tau_s: f64,
        amplitude: f64,
    },
    ModulatedGaussian {
        t0_s: f64,
        tau_s: f64,
        f0_hz: f64,
        amplitude: f64,
    },
}

impl FdtdWaveform {
    #[inline]
    pub fn eval(&self, t_s: f64) -> f64 {
        match *self {
            FdtdWaveform::Gaussian {
                t0_s,
                tau_s,
                amplitude,
            } => {
                let u = (t_s - t0_s) / tau_s;
                if u.abs() > 10.0 {
                    0.0
                } else {
                    amplitude * (-u * u).exp()
                }
            }
            FdtdWaveform::DifferentiatedGaussian {
                t0_s,
                tau_s,
                amplitude,
            } => {
                let u = (t_s - t0_s) / tau_s;
                if u.abs() > 10.0 {
                    0.0
                } else {
                    amplitude * (-2.0 * u) * (-u * u).exp()
                }
            }
            FdtdWaveform::ModulatedGaussian {
                t0_s,
                tau_s,
                f0_hz,
                amplitude,
            } => {
                let u = (t_s - t0_s) / tau_s;
                if u.abs() > 10.0 {
                    0.0
                } else {
                    amplitude * (-u * u).exp() * (2.0 * PI * f0_hz * (t_s - t0_s)).cos()
                }
            }
        }
    }
}

/// Soft current density source `J` on a single Yee electric-field edge.
#[derive(Debug, Clone, Copy)]
pub struct SoftCurrentSource {
    pub axis: Axis3,
    pub i: usize,
    pub j: usize,
    pub k: usize,
    pub waveform: FdtdWaveform,
}

/// Lumped resistive voltage source `(V_s(t), R_s)` placed across a single `Ez` feed gap edge,
/// with built-in on-the-fly DFT voltage/current recording for broadband `Z_in(f)` and `S11(f)`.
#[derive(Debug, Clone)]
pub struct LumpedFeedPort {
    pub i: usize,
    pub j: usize,
    pub k: usize,
    pub r_s_ohm: f64,
    pub waveform: FdtdWaveform,
    pub freqs_hz: Vec<f64>,
    pub v_dft: Vec<C64>,
    pub i_dft: Vec<C64>,
}

impl LumpedFeedPort {
    pub fn new(
        i: usize,
        j: usize,
        k: usize,
        r_s_ohm: f64,
        waveform: FdtdWaveform,
        freqs_hz: Vec<f64>,
    ) -> Self {
        let nf = freqs_hz.len();
        Self {
            i,
            j,
            k,
            r_s_ohm,
            waveform,
            freqs_hz,
            v_dft: vec![C64::zero(); nf],
            i_dft: vec![C64::zero(); nf],
        }
    }

    /// Broadband input impedance `Z_in(f) = V(f) / I(f)` across `freqs_hz`.
    pub fn input_impedance(&self) -> Vec<C64> {
        self.v_dft
            .iter()
            .zip(self.i_dft.iter())
            .map(|(&v, &i)| {
                if i.abs() > 1e-30 {
                    v.div(i)
                } else {
                    C64::zero()
                }
            })
            .collect()
    }

    /// Broadband reflection coefficient `S11(f) = (Z_in(f) - Z0) / (Z_in(f) + Z0)`.
    pub fn s11(&self, z0_ohm: f64) -> Vec<C64> {
        let z0 = C64::new(z0_ohm, 0.0);
        self.input_impedance()
            .into_iter()
            .map(|zin| zin.sub(z0).div(zin.add(z0)))
            .collect()
    }
}

/// On-the-fly multi-frequency electric-field DFT probe at one Yee edge.
#[derive(Debug, Clone)]
pub struct EFieldDftProbe {
    pub axis: Axis3,
    pub i: usize,
    pub j: usize,
    pub k: usize,
    pub freqs_hz: Vec<f64>,
    pub e_dft: Vec<C64>,
}

impl EFieldDftProbe {
    pub fn new(axis: Axis3, i: usize, j: usize, k: usize, freqs_hz: Vec<f64>) -> Self {
        let nf = freqs_hz.len();
        Self {
            axis,
            i,
            j,
            k,
            freqs_hz,
            e_dft: vec![C64::zero(); nf],
        }
    }
}

/// 6-face Huygens surface box `[ix0..ix1] x [iy0..iy1] x [iz0..iz1]` accumulating tangential
/// `(E, H)` phasors on the fly for Near-to-Far-Field (NTFF) radiation pattern calculation.
#[derive(Debug, Clone)]
pub struct HuygensBoxNtff {
    pub ix0: usize,
    pub ix1: usize,
    pub iy0: usize,
    pub iy1: usize,
    pub iz0: usize,
    pub iz1: usize,
    pub freq_hz: f64,
    // Surface elements: each stores (position [x,y,z], outward normal [nx,ny,nz], area dA, E_tan phasor, H_tan phasor)
    x_lo_e: Vec<[C64; 2]>, // (Ey, Ez) on x = ix0, size (iy1-iy0)*(iz1-iz0)
    x_lo_h: Vec<[C64; 2]>, // (Hy, Hz)
    x_hi_e: Vec<[C64; 2]>,
    x_hi_h: Vec<[C64; 2]>,
    y_lo_e: Vec<[C64; 2]>, // (Ex, Ez) on y = iy0, size (ix1-ix0)*(iz1-iz0)
    y_lo_h: Vec<[C64; 2]>, // (Hx, Hz)
    y_hi_e: Vec<[C64; 2]>,
    y_hi_h: Vec<[C64; 2]>,
    z_lo_e: Vec<[C64; 2]>, // (Ex, Ey) on z = iz0, size (ix1-ix0)*(iy1-iy0)
    z_lo_h: Vec<[C64; 2]>, // (Hx, Hy)
    z_hi_e: Vec<[C64; 2]>,
    z_hi_h: Vec<[C64; 2]>,
}

impl HuygensBoxNtff {
    pub fn new(
        ix0: usize,
        ix1: usize,
        iy0: usize,
        iy1: usize,
        iz0: usize,
        iz1: usize,
        freq_hz: f64,
    ) -> Self {
        let nx = ix1 - ix0;
        let ny = iy1 - iy0;
        let nz = iz1 - iz0;
        Self {
            ix0,
            ix1,
            iy0,
            iy1,
            iz0,
            iz1,
            freq_hz,
            x_lo_e: vec![[C64::zero(); 2]; ny * nz],
            x_lo_h: vec![[C64::zero(); 2]; ny * nz],
            x_hi_e: vec![[C64::zero(); 2]; ny * nz],
            x_hi_h: vec![[C64::zero(); 2]; ny * nz],
            y_lo_e: vec![[C64::zero(); 2]; nx * nz],
            y_lo_h: vec![[C64::zero(); 2]; nx * nz],
            y_hi_e: vec![[C64::zero(); 2]; nx * nz],
            y_hi_h: vec![[C64::zero(); 2]; nx * nz],
            z_lo_e: vec![[C64::zero(); 2]; nx * ny],
            z_lo_h: vec![[C64::zero(); 2]; nx * ny],
            z_hi_e: vec![[C64::zero(); 2]; nx * ny],
            z_hi_h: vec![[C64::zero(); 2]; nx * ny],
        }
    }

    /// Evaluate complex far-field `(E_theta, E_phi)` (up to common `j*k0*e^{-jk0 r}/(4*pi*r)` factor)
    /// at spherical direction `(theta_rad, phi_rad)` relative to box center.
    pub fn far_field_e_theta_phi(
        &self,
        dx: f64,
        dy: f64,
        dz: f64,
        theta_rad: f64,
        phi_rad: f64,
    ) -> (C64, C64) {
        let k0 = 2.0 * PI * self.freq_hz / C0;
        let st = theta_rad.sin();
        let ct = theta_rad.cos();
        let sp = phi_rad.sin();
        let cp = phi_rad.cos();
        let r_hat = [st * cp, st * sp, ct];
        let th_hat = [ct * cp, ct * sp, -st];
        let ph_hat = [-sp, cp, 0.0];

        let cx = 0.5 * ((self.ix0 + self.ix1) as f64) * dx;
        let cy = 0.5 * ((self.iy0 + self.iy1) as f64) * dy;
        let cz = 0.5 * ((self.iz0 + self.iz1) as f64) * dz;

        let mut n_vec = [C64::zero(); 3];
        let mut l_vec = [C64::zero(); 3];

        let mut accum = |pos: [f64; 3], n_hat: [f64; 3], e: [C64; 3], h: [C64; 3], area: f64| {
            // Js = n x H, Ms = -n x E
            let js = [
                h[2].scale(n_hat[1]).sub(h[1].scale(n_hat[2])),
                h[0].scale(n_hat[2]).sub(h[2].scale(n_hat[0])),
                h[1].scale(n_hat[0]).sub(h[0].scale(n_hat[1])),
            ];
            let ms = [
                e[1].scale(n_hat[2]).sub(e[2].scale(n_hat[1])),
                e[2].scale(n_hat[0]).sub(e[0].scale(n_hat[2])),
                e[0].scale(n_hat[1]).sub(e[1].scale(n_hat[0])),
            ];
            let proj =
                (pos[0] - cx) * r_hat[0] + (pos[1] - cy) * r_hat[1] + (pos[2] - cz) * r_hat[2];
            let ang = k0 * proj;
            let phase = C64::new(ang.cos() * area, ang.sin() * area);
            for d in 0..3 {
                n_vec[d] = n_vec[d].add(js[d].mul(phase));
                l_vec[d] = l_vec[d].add(ms[d].mul(phase));
            }
        };

        let nx = self.ix1 - self.ix0;
        let ny = self.iy1 - self.iy0;
        let nz = self.iz1 - self.iz0;

        // X faces (x = ix0 and x = ix1)
        let da_x = dy * dz;
        for j in 0..ny {
            let py = ((self.iy0 + j) as f64 + 0.5) * dy;
            for k in 0..nz {
                let pz = ((self.iz0 + k) as f64 + 0.5) * dz;
                let idx = j * nz + k;
                let e_lo = [C64::zero(), self.x_lo_e[idx][0], self.x_lo_e[idx][1]];
                let h_lo = [C64::zero(), self.x_lo_h[idx][0], self.x_lo_h[idx][1]];
                accum(
                    [(self.ix0 as f64) * dx, py, pz],
                    [-1.0, 0.0, 0.0],
                    e_lo,
                    h_lo,
                    da_x,
                );

                let e_hi = [C64::zero(), self.x_hi_e[idx][0], self.x_hi_e[idx][1]];
                let h_hi = [C64::zero(), self.x_hi_h[idx][0], self.x_hi_h[idx][1]];
                accum(
                    [(self.ix1 as f64) * dx, py, pz],
                    [1.0, 0.0, 0.0],
                    e_hi,
                    h_hi,
                    da_x,
                );
            }
        }

        // Y faces (y = iy0 and y = iy1)
        let da_y = dx * dz;
        for i in 0..nx {
            let px = ((self.ix0 + i) as f64 + 0.5) * dx;
            for k in 0..nz {
                let pz = ((self.iz0 + k) as f64 + 0.5) * dz;
                let idx = i * nz + k;
                let e_lo = [self.y_lo_e[idx][0], C64::zero(), self.y_lo_e[idx][1]];
                let h_lo = [self.y_lo_h[idx][0], C64::zero(), self.y_lo_h[idx][1]];
                accum(
                    [px, (self.iy0 as f64) * dy, pz],
                    [0.0, -1.0, 0.0],
                    e_lo,
                    h_lo,
                    da_y,
                );

                let e_hi = [self.y_hi_e[idx][0], C64::zero(), self.y_hi_e[idx][1]];
                let h_hi = [self.y_hi_h[idx][0], C64::zero(), self.y_hi_h[idx][1]];
                accum(
                    [px, (self.iy1 as f64) * dy, pz],
                    [0.0, 1.0, 0.0],
                    e_hi,
                    h_hi,
                    da_y,
                );
            }
        }

        // Z faces (z = iz0 and z = iz1)
        let da_z = dx * dy;
        for i in 0..nx {
            let px = ((self.ix0 + i) as f64 + 0.5) * dx;
            for j in 0..ny {
                let py = ((self.iy0 + j) as f64 + 0.5) * dy;
                let idx = i * ny + j;
                let e_lo = [self.z_lo_e[idx][0], self.z_lo_e[idx][1], C64::zero()];
                let h_lo = [self.z_lo_h[idx][0], self.z_lo_h[idx][1], C64::zero()];
                accum(
                    [px, py, (self.iz0 as f64) * dz],
                    [0.0, 0.0, -1.0],
                    e_lo,
                    h_lo,
                    da_z,
                );

                let e_hi = [self.z_hi_e[idx][0], self.z_hi_e[idx][1], C64::zero()];
                let h_hi = [self.z_hi_h[idx][0], self.z_hi_h[idx][1], C64::zero()];
                accum(
                    [px, py, (self.iz1 as f64) * dz],
                    [0.0, 0.0, 1.0],
                    e_hi,
                    h_hi,
                    da_z,
                );
            }
        }

        let n_th = n_vec[0]
            .scale(th_hat[0])
            .add(n_vec[1].scale(th_hat[1]))
            .add(n_vec[2].scale(th_hat[2]));
        let n_ph = n_vec[0]
            .scale(ph_hat[0])
            .add(n_vec[1].scale(ph_hat[1]))
            .add(n_vec[2].scale(ph_hat[2]));
        let l_th = l_vec[0]
            .scale(th_hat[0])
            .add(l_vec[1].scale(th_hat[1]))
            .add(l_vec[2].scale(th_hat[2]));
        let l_ph = l_vec[0]
            .scale(ph_hat[0])
            .add(l_vec[1].scale(ph_hat[1]))
            .add(l_vec[2].scale(ph_hat[2]));

        let e_theta = l_ph.add(n_th.scale(ETA0)).scale(-1.0);
        let e_phi = l_th.sub(n_ph.scale(ETA0));
        (e_theta, e_phi)
    }
}

/// Broadband EMI shielding effectiveness `SE(f) = 20 * log10(|E_free(f)| / |E_shielded(f)|)` in dB.
pub fn compute_shielding_effectiveness_db(e_free: &[C64], e_shielded: &[C64]) -> Vec<f64> {
    e_free
        .iter()
        .zip(e_shielded.iter())
        .map(|(ef, es)| {
            let ratio = ef.abs().max(1e-30) / es.abs().max(1e-30);
            20.0 * ratio.log10()
        })
        .collect()
}

/// 1D CPML grading profiles along one axis for both integer (E) and half-integer (H) coordinates.
#[derive(Debug, Clone)]
struct CpmlAxis1D {
    enabled: bool,
    inv_kappa_e: Vec<f64>,
    b_e: Vec<f64>,
    a_e: Vec<f64>,
    inv_kappa_h: Vec<f64>,
    b_h: Vec<f64>,
    a_h: Vec<f64>,
}

impl CpmlAxis1D {
    fn build(n_cells: usize, delta: f64, dt: f64, bc: FdtdBoundary) -> Self {
        let mut inv_kappa_e = vec![1.0; n_cells + 1];
        let mut b_e = vec![0.0; n_cells + 1];
        let mut a_e = vec![0.0; n_cells + 1];
        let mut inv_kappa_h = vec![1.0; n_cells];
        let mut b_h = vec![0.0; n_cells];
        let mut a_h = vec![0.0; n_cells];

        let FdtdBoundary::Cpml {
            thickness,
            m_order,
            kappa_max,
            alpha_max,
        } = bc
        else {
            return Self {
                enabled: false,
                inv_kappa_e,
                b_e,
                a_e,
                inv_kappa_h,
                b_h,
                a_h,
            };
        };

        let t_f = thickness as f64;
        let sig_max = 0.8 * (m_order + 1.0) / (ETA0 * delta);

        for i in 0..=n_cells {
            let d = if i < thickness {
                (thickness - i) as f64 / t_f
            } else if i > n_cells - thickness {
                (i - (n_cells - thickness)) as f64 / t_f
            } else {
                0.0
            };
            if d > 0.0 {
                let sig = sig_max * d.powf(m_order);
                let kap = 1.0 + (kappa_max - 1.0) * d.powf(m_order);
                let alp = alpha_max * (1.0 - d);
                let b = (-(sig / kap + alp) * dt / EPS0).exp();
                let denom = sig * kap + kap * kap * alp;
                inv_kappa_e[i] = 1.0 / kap;
                b_e[i] = b;
                a_e[i] = if denom > 0.0 {
                    sig * (b - 1.0) / denom
                } else {
                    0.0
                };
            }
        }

        for i in 0..n_cells {
            let pos = (i as f64) + 0.5;
            let d = if pos < t_f {
                (t_f - pos) / t_f
            } else if pos > (n_cells - thickness) as f64 {
                (pos - (n_cells - thickness) as f64) / t_f
            } else {
                0.0
            };
            if d > 0.0 {
                let sig = sig_max * d.powf(m_order);
                let kap = 1.0 + (kappa_max - 1.0) * d.powf(m_order);
                let alp = alpha_max * (1.0 - d);
                let b = (-(sig / kap + alp) * dt / EPS0).exp();
                let denom = sig * kap + kap * kap * alp;
                inv_kappa_h[i] = 1.0 / kap;
                b_h[i] = b;
                a_h[i] = if denom > 0.0 {
                    sig * (b - 1.0) / denom
                } else {
                    0.0
                };
            }
        }

        Self {
            enabled: true,
            inv_kappa_e,
            b_e,
            a_e,
            inv_kappa_h,
            b_h,
            a_h,
        }
    }
}

/// Sparse ADE dispersive pole state attached to a specific electric-field edge index.
#[derive(Debug, Clone)]
enum AdeEdgeState {
    Debye {
        edge_idx: usize,
        eps_inf: f64,
        sigma_e: f64,
        kp: f64,
        bp: f64,
        p_cur: f64,
    },
    Lorentz {
        edge_idx: usize,
        eps_inf: f64,
        sigma_e: f64,
        a1: f64,
        a2: f64,
        a3: f64,
        p_cur: f64,
        p_prev: f64,
    },
}

/// 3D Staggered Yee-Grid Transient FDTD Maxwell Solver.
pub struct Fdtd3D {
    pub cfg: FdtdConfig,
    pub dt: f64,
    pub step_index: usize,
    // Yee electric field arrays:
    // ex: nx * (ny+1) * (nz+1), ey: (nx+1) * ny * (nz+1), ez: (nx+1) * (ny+1) * nz
    pub ex: Vec<f64>,
    pub ey: Vec<f64>,
    pub ez: Vec<f64>,
    // Yee magnetic field arrays:
    // hx: (nx+1) * ny * nz, hy: nx * (ny+1) * nz, hz: nx * ny * (nz+1)
    pub hx: Vec<f64>,
    pub hy: Vec<f64>,
    pub hz: Vec<f64>,
    // Per-edge update coefficients: E^{n+1} = ca * E^n + cb * curl(H)
    ca_x: Vec<f64>,
    cb_x: Vec<f64>,
    ca_y: Vec<f64>,
    cb_y: Vec<f64>,
    ca_z: Vec<f64>,
    cb_z: Vec<f64>,
    eps_x: Vec<f64>,
    eps_y: Vec<f64>,
    eps_z: Vec<f64>,
    // Per-face magnetic update coefficients: H^{n+1/2} = da * H^{n-1/2} - db * curl(E)
    da_x: Vec<f64>,
    db_x: Vec<f64>,
    da_y: Vec<f64>,
    db_y: Vec<f64>,
    da_z: Vec<f64>,
    db_z: Vec<f64>,
    mu_x: Vec<f64>,
    mu_y: Vec<f64>,
    mu_z: Vec<f64>,
    // Sparse ADE dispersive edge states + lookup flags
    is_ade_x: Vec<bool>,
    is_ade_y: Vec<bool>,
    is_ade_z: Vec<bool>,
    ade_x: Vec<AdeEdgeState>,
    ade_y: Vec<AdeEdgeState>,
    ade_z: Vec<AdeEdgeState>,
    // CPML profiles and auxiliary psi arrays (allocated only on enabled axes)
    cpml_x: CpmlAxis1D,
    cpml_y: CpmlAxis1D,
    cpml_z: CpmlAxis1D,
    psi_ex_y: Vec<f64>,
    psi_ex_z: Vec<f64>,
    psi_ey_z: Vec<f64>,
    psi_ey_x: Vec<f64>,
    psi_ez_x: Vec<f64>,
    psi_ez_y: Vec<f64>,
    psi_hx_y: Vec<f64>,
    psi_hx_z: Vec<f64>,
    psi_hy_z: Vec<f64>,
    psi_hy_x: Vec<f64>,
    psi_hz_x: Vec<f64>,
    psi_hz_y: Vec<f64>,
    // Optional Umashankar-Taflove thin-wire sub-cell Faraday-loop scale factors on Hx/Hy faces
    tw_hx_scale: Vec<f64>,
    tw_hy_scale: Vec<f64>,
    // Discrete charge accumulator at vertices (nx+1)*(ny+1)*(nz+1) for exact Gauss's law audit
    rho_v: Vec<f64>,
    // Sources, feed ports, DFT probes, and Huygens boxes
    pub soft_sources: Vec<SoftCurrentSource>,
    pub feed_ports: Vec<LumpedFeedPort>,
    pub dft_probes: Vec<EFieldDftProbe>,
    pub huygens_boxes: Vec<HuygensBoxNtff>,
}

impl Fdtd3D {
    pub fn new(cfg: FdtdConfig) -> Result<Self, String> {
        let dt = cfg.validate()?;
        let (nx, ny, nz) = (cfg.nx, cfg.ny, cfg.nz);

        let n_ex = nx * (ny + 1) * (nz + 1);
        let n_ey = (nx + 1) * ny * (nz + 1);
        let n_ez = (nx + 1) * (ny + 1) * nz;
        let n_hx = (nx + 1) * ny * nz;
        let n_hy = nx * (ny + 1) * nz;
        let n_hz = nx * ny * (nz + 1);
        let n_v = (nx + 1) * (ny + 1) * (nz + 1);

        let cpml_x = CpmlAxis1D::build(nx, cfg.dx, dt, cfg.bc_x);
        let cpml_y = CpmlAxis1D::build(ny, cfg.dy, dt, cfg.bc_y);
        let cpml_z = CpmlAxis1D::build(nz, cfg.dz, dt, cfg.bc_z);

        let psi_ex_y = if cpml_y.enabled {
            vec![0.0; n_ex]
        } else {
            Vec::new()
        };
        let psi_ex_z = if cpml_z.enabled {
            vec![0.0; n_ex]
        } else {
            Vec::new()
        };
        let psi_ey_z = if cpml_z.enabled {
            vec![0.0; n_ey]
        } else {
            Vec::new()
        };
        let psi_ey_x = if cpml_x.enabled {
            vec![0.0; n_ey]
        } else {
            Vec::new()
        };
        let psi_ez_x = if cpml_x.enabled {
            vec![0.0; n_ez]
        } else {
            Vec::new()
        };
        let psi_ez_y = if cpml_y.enabled {
            vec![0.0; n_ez]
        } else {
            Vec::new()
        };

        let psi_hx_y = if cpml_y.enabled {
            vec![0.0; n_hx]
        } else {
            Vec::new()
        };
        let psi_hx_z = if cpml_z.enabled {
            vec![0.0; n_hx]
        } else {
            Vec::new()
        };
        let psi_hy_z = if cpml_z.enabled {
            vec![0.0; n_hy]
        } else {
            Vec::new()
        };
        let psi_hy_x = if cpml_x.enabled {
            vec![0.0; n_hy]
        } else {
            Vec::new()
        };
        let psi_hz_x = if cpml_x.enabled {
            vec![0.0; n_hz]
        } else {
            Vec::new()
        };
        let psi_hz_y = if cpml_y.enabled {
            vec![0.0; n_hz]
        } else {
            Vec::new()
        };

        Ok(Self {
            cfg,
            dt,
            step_index: 0,
            ex: vec![0.0; n_ex],
            ey: vec![0.0; n_ey],
            ez: vec![0.0; n_ez],
            hx: vec![0.0; n_hx],
            hy: vec![0.0; n_hy],
            hz: vec![0.0; n_hz],
            ca_x: vec![1.0; n_ex],
            cb_x: vec![dt / EPS0; n_ex],
            ca_y: vec![1.0; n_ey],
            cb_y: vec![dt / EPS0; n_ey],
            ca_z: vec![1.0; n_ez],
            cb_z: vec![dt / EPS0; n_ez],
            eps_x: vec![1.0; n_ex],
            eps_y: vec![1.0; n_ey],
            eps_z: vec![1.0; n_ez],
            da_x: vec![1.0; n_hx],
            db_x: vec![dt / MU0; n_hx],
            da_y: vec![1.0; n_hy],
            db_y: vec![dt / MU0; n_hy],
            da_z: vec![1.0; n_hz],
            db_z: vec![dt / MU0; n_hz],
            mu_x: vec![1.0; n_hx],
            mu_y: vec![1.0; n_hy],
            mu_z: vec![1.0; n_hz],
            is_ade_x: vec![false; n_ex],
            is_ade_y: vec![false; n_ey],
            is_ade_z: vec![false; n_ez],
            ade_x: Vec::new(),
            ade_y: Vec::new(),
            ade_z: Vec::new(),
            cpml_x,
            cpml_y,
            cpml_z,
            psi_ex_y,
            psi_ex_z,
            psi_ey_z,
            psi_ey_x,
            psi_ez_x,
            psi_ez_y,
            psi_hx_y,
            psi_hx_z,
            psi_hy_z,
            psi_hy_x,
            psi_hz_x,
            psi_hz_y,
            tw_hx_scale: Vec::new(),
            tw_hy_scale: Vec::new(),
            rho_v: vec![0.0; n_v],
            soft_sources: Vec::new(),
            feed_ports: Vec::new(),
            dft_probes: Vec::new(),
            huygens_boxes: Vec::new(),
        })
    }

    #[inline]
    pub fn idx_ex(&self, i: usize, j: usize, k: usize) -> usize {
        (i * (self.cfg.ny + 1) + j) * (self.cfg.nz + 1) + k
    }
    #[inline]
    pub fn idx_ey(&self, i: usize, j: usize, k: usize) -> usize {
        (i * self.cfg.ny + j) * (self.cfg.nz + 1) + k
    }
    #[inline]
    pub fn idx_ez(&self, i: usize, j: usize, k: usize) -> usize {
        (i * (self.cfg.ny + 1) + j) * self.cfg.nz + k
    }
    #[inline]
    pub fn idx_hx(&self, i: usize, j: usize, k: usize) -> usize {
        (i * self.cfg.ny + j) * self.cfg.nz + k
    }
    #[inline]
    pub fn idx_hy(&self, i: usize, j: usize, k: usize) -> usize {
        (i * (self.cfg.ny + 1) + j) * self.cfg.nz + k
    }
    #[inline]
    pub fn idx_hz(&self, i: usize, j: usize, k: usize) -> usize {
        (i * self.cfg.ny + j) * (self.cfg.nz + 1) + k
    }
    #[inline]
    fn idx_v(&self, i: usize, j: usize, k: usize) -> usize {
        (i * (self.cfg.ny + 1) + j) * (self.cfg.nz + 1) + k
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_edge_medium(
        dt: f64,
        edge_idx: usize,
        med: FdtdMedium,
        ca: &mut [f64],
        cb: &mut [f64],
        eps_r_arr: &mut [f64],
        is_ade: &mut [bool],
        ade_list: &mut Vec<AdeEdgeState>,
    ) {
        match med {
            FdtdMedium::Pec => {
                ca[edge_idx] = 0.0;
                cb[edge_idx] = 0.0;
                eps_r_arr[edge_idx] = 1.0;
                is_ade[edge_idx] = false;
            }
            FdtdMedium::Isotropic { eps_r, sigma_e, .. } => {
                let eps = EPS0 * eps_r;
                let half_sig_dt = 0.5 * sigma_e * dt;
                let denom = eps + half_sig_dt;
                ca[edge_idx] = (eps - half_sig_dt) / denom;
                cb[edge_idx] = dt / denom;
                eps_r_arr[edge_idx] = eps_r;
                is_ade[edge_idx] = false;
            }
            FdtdMedium::Debye {
                eps_inf,
                delta_eps,
                tau_s,
                sigma_e,
            } => {
                let kp = (2.0 * tau_s - dt) / (2.0 * tau_s + dt);
                let bp = (EPS0 * delta_eps * dt) / (2.0 * tau_s + dt);
                eps_r_arr[edge_idx] = eps_inf;
                is_ade[edge_idx] = true;
                ade_list.push(AdeEdgeState::Debye {
                    edge_idx,
                    eps_inf,
                    sigma_e,
                    kp,
                    bp,
                    p_cur: 0.0,
                });
            }
            FdtdMedium::Lorentz {
                eps_inf,
                delta_eps,
                omega0_rad_s,
                damping_rad_s,
                sigma_e,
            } => {
                let w0_dt2 = (omega0_rad_s * dt).powi(2);
                let d_dt = damping_rad_s * dt;
                let a1 = (2.0 - w0_dt2) / (1.0 + d_dt);
                let a2 = -(1.0 - d_dt) / (1.0 + d_dt);
                let a3 = (EPS0 * delta_eps * w0_dt2) / (1.0 + d_dt);
                eps_r_arr[edge_idx] = eps_inf;
                is_ade[edge_idx] = true;
                ade_list.push(AdeEdgeState::Lorentz {
                    edge_idx,
                    eps_inf,
                    sigma_e,
                    a1,
                    a2,
                    a3,
                    p_cur: 0.0,
                    p_prev: 0.0,
                });
            }
        }
    }

    /// Assign a material `med` to all electric/magnetic edges inside cell box `[ix0..ix1) x [iy0..iy1) x [iz0..iz1)`.
    #[allow(clippy::too_many_arguments)]
    pub fn set_box_medium(
        &mut self,
        ix0: usize,
        ix1: usize,
        iy0: usize,
        iy1: usize,
        iz0: usize,
        iz1: usize,
        med: FdtdMedium,
    ) {
        let dt = self.dt;
        // Ex edges inside box
        for i in ix0..ix1.min(self.cfg.nx) {
            for j in iy0..=iy1.min(self.cfg.ny) {
                for k in iz0..=iz1.min(self.cfg.nz) {
                    let idx = self.idx_ex(i, j, k);
                    Self::apply_edge_medium(
                        dt,
                        idx,
                        med,
                        &mut self.ca_x,
                        &mut self.cb_x,
                        &mut self.eps_x,
                        &mut self.is_ade_x,
                        &mut self.ade_x,
                    );
                }
            }
        }
        // Ey edges
        for i in ix0..=ix1.min(self.cfg.nx) {
            for j in iy0..iy1.min(self.cfg.ny) {
                for k in iz0..=iz1.min(self.cfg.nz) {
                    let idx = self.idx_ey(i, j, k);
                    Self::apply_edge_medium(
                        dt,
                        idx,
                        med,
                        &mut self.ca_y,
                        &mut self.cb_y,
                        &mut self.eps_y,
                        &mut self.is_ade_y,
                        &mut self.ade_y,
                    );
                }
            }
        }
        // Ez edges
        for i in ix0..=ix1.min(self.cfg.nx) {
            for j in iy0..=iy1.min(self.cfg.ny) {
                for k in iz0..iz1.min(self.cfg.nz) {
                    let idx = self.idx_ez(i, j, k);
                    Self::apply_edge_medium(
                        dt,
                        idx,
                        med,
                        &mut self.ca_z,
                        &mut self.cb_z,
                        &mut self.eps_z,
                        &mut self.is_ade_z,
                        &mut self.ade_z,
                    );
                }
            }
        }
        if let FdtdMedium::Isotropic { mu_r, sigma_m, .. } = med {
            let mu = MU0 * mu_r;
            let hm = 0.5 * sigma_m * dt;
            let da = (mu - hm) / (mu + hm);
            let db = dt / (mu + hm);
            for i in ix0..=ix1.min(self.cfg.nx) {
                for j in iy0..iy1.min(self.cfg.ny) {
                    for k in iz0..iz1.min(self.cfg.nz) {
                        let idx = self.idx_hx(i, j, k);
                        self.da_x[idx] = da;
                        self.db_x[idx] = db;
                        self.mu_x[idx] = mu_r;
                    }
                }
            }
            for i in ix0..ix1.min(self.cfg.nx) {
                for j in iy0..=iy1.min(self.cfg.ny) {
                    for k in iz0..iz1.min(self.cfg.nz) {
                        let idx = self.idx_hy(i, j, k);
                        self.da_y[idx] = da;
                        self.db_y[idx] = db;
                        self.mu_y[idx] = mu_r;
                    }
                }
            }
            for i in ix0..ix1.min(self.cfg.nx) {
                for j in iy0..iy1.min(self.cfg.ny) {
                    for k in iz0..=iz1.min(self.cfg.nz) {
                        let idx = self.idx_hz(i, j, k);
                        self.da_z[idx] = da;
                        self.db_z[idx] = db;
                        self.mu_z[idx] = mu_r;
                    }
                }
            }
        }
    }

    /// Assign a 1-cell-thin PEC wire along `z` at `(i, j)` for `k in kz0..kz1`, leaving `feed_k` open.
    pub fn set_pec_wire_z(
        &mut self,
        i: usize,
        j: usize,
        kz0: usize,
        kz1: usize,
        feed_k: Option<usize>,
    ) {
        for k in kz0..kz1 {
            if feed_k == Some(k) {
                continue;
            }
            let idx = self.idx_ez(i, j, k);
            self.ca_z[idx] = 0.0;
            self.cb_z[idx] = 0.0;
        }
    }

    /// Assign a sub-cell Umashankar-Taflove thin PEC wire of physical radius `radius_m` along `z`
    /// at `(i, j)` for `k in kz0..kz1` (`feed_k` left open for a lumped feed gap).
    /// Modifies the 4 adjacent azimuthal `Hx`/`Hy` Faraday loops by `2 / ln(delta / r0)` (Taflove Eq. 10.17).
    pub fn set_thin_wire_z_subcell(
        &mut self,
        i: usize,
        j: usize,
        kz0: usize,
        kz1: usize,
        feed_k: Option<usize>,
        radius_m: f64,
    ) {
        self.set_pec_wire_z(i, j, kz0, kz1, feed_k);
        let delta = 0.5 * (self.cfg.dx + self.cfg.dy);
        let ratio = (delta / radius_m.max(1e-12)).max(std::f64::consts::E * std::f64::consts::E);
        let factor = (2.0 / ratio.ln()).clamp(0.05, 1.0);
        if self.tw_hx_scale.is_empty() {
            self.tw_hx_scale = vec![1.0; self.hx.len()];
        }
        if self.tw_hy_scale.is_empty() {
            self.tw_hy_scale = vec![1.0; self.hy.len()];
        }
        for k in kz0..kz1 {
            let hx_hi = self.idx_hx(i, j, k);
            let hx_lo = self.idx_hx(i, j - 1, k);
            self.tw_hx_scale[hx_hi] = factor;
            self.tw_hx_scale[hx_lo] = factor;

            let hy_hi = self.idx_hy(i, j, k);
            let hy_lo = self.idx_hy(i - 1, j, k);
            self.tw_hy_scale[hy_hi] = factor;
            self.tw_hy_scale[hy_lo] = factor;
        }
    }

    /// Build a zero-thickness 6-wall PEC rectangular shielding enclosure spanning
    /// `[ix0..ix1] x [iy0..iy1] x [iz0..iz1]`, with an optional rectangular slot aperture
    /// `[ap_x0..ap_x1) x [ap_y0..ap_y1)` cut out of the front wall `z = iz0`.
    #[allow(clippy::too_many_arguments)]
    pub fn set_pec_shielding_box(
        &mut self,
        ix0: usize,
        ix1: usize,
        iy0: usize,
        iy1: usize,
        iz0: usize,
        iz1: usize,
        front_aperture: Option<(usize, usize, usize, usize)>,
    ) {
        let zero_ex = |s: &mut Self, i: usize, j: usize, k: usize| {
            let idx = s.idx_ex(i, j, k);
            s.ca_x[idx] = 0.0;
            s.cb_x[idx] = 0.0;
        };
        let zero_ey = |s: &mut Self, i: usize, j: usize, k: usize| {
            let idx = s.idx_ey(i, j, k);
            s.ca_y[idx] = 0.0;
            s.cb_y[idx] = 0.0;
        };
        let zero_ez = |s: &mut Self, i: usize, j: usize, k: usize| {
            let idx = s.idx_ez(i, j, k);
            s.ca_z[idx] = 0.0;
            s.cb_z[idx] = 0.0;
        };

        // X walls: x = ix0, x = ix1 (tangential Ey, Ez)
        for &iw in &[ix0, ix1] {
            for j in iy0..iy1 {
                for k in iz0..=iz1 {
                    zero_ey(self, iw, j, k);
                }
            }
            for j in iy0..=iy1 {
                for k in iz0..iz1 {
                    zero_ez(self, iw, j, k);
                }
            }
        }
        // Y walls: y = iy0, y = iy1 (tangential Ex, Ez)
        for &jw in &[iy0, iy1] {
            for i in ix0..ix1 {
                for k in iz0..=iz1 {
                    zero_ex(self, i, jw, k);
                }
            }
            for i in ix0..=ix1 {
                for k in iz0..iz1 {
                    zero_ez(self, i, jw, k);
                }
            }
        }
        // Back wall z = iz1 (tangential Ex, Ey)
        for i in ix0..ix1 {
            for j in iy0..=iy1 {
                zero_ex(self, i, j, iz1);
            }
        }
        for i in ix0..=ix1 {
            for j in iy0..iy1 {
                zero_ey(self, i, j, iz1);
            }
        }
        // Front wall z = iz0 (tangential Ex, Ey), omitting edges strictly inside front_aperture
        for i in ix0..ix1 {
            for j in iy0..=iy1 {
                let in_ap = front_aperture
                    .is_some_and(|(ax0, ax1, ay0, ay1)| i >= ax0 && i < ax1 && j > ay0 && j < ay1);
                if !in_ap {
                    zero_ex(self, i, j, iz0);
                }
            }
        }
        for i in ix0..=ix1 {
            for j in iy0..iy1 {
                let in_ap = front_aperture
                    .is_some_and(|(ax0, ax1, ay0, ay1)| i > ax0 && i < ax1 && j >= ay0 && j < ay1);
                if !in_ap {
                    zero_ey(self, i, j, iz0);
                }
            }
        }
    }

    /// Attach a lumped resistive voltage feed port (modifies the feed `Ez` edge's conductivity for `R_s`).
    pub fn add_lumped_feed_port(&mut self, port: LumpedFeedPort) {
        let idx = self.idx_ez(port.i, port.j, port.k);
        let sigma_eff = self.cfg.dz / (port.r_s_ohm * self.cfg.dx * self.cfg.dy);
        let eps = EPS0 * self.eps_z[idx];
        let half_sig_dt = 0.5 * sigma_eff * self.dt;
        self.ca_z[idx] = (eps - half_sig_dt) / (eps + half_sig_dt);
        self.cb_z[idx] = self.dt / (eps + half_sig_dt);
        self.feed_ports.push(port);
    }

    /// Advance the 3D Yee grid by one full leapfrog time step `dt`.
    pub fn step(&mut self) {
        let (nx, ny, nz) = (self.cfg.nx, self.cfg.ny, self.cfg.nz);
        let inv_dx = 1.0 / self.cfg.dx;
        let inv_dy = 1.0 / self.cfg.dy;
        let inv_dz = 1.0 / self.cfg.dz;
        let dt = self.dt;

        // ====================================================================
        // 1. Update Magnetic Field H^{n-1/2} -> H^{n+1/2} from E^n
        // ====================================================================
        // Hx: (nx+1) x ny x nz
        let hx_i_start = if self.cfg.bc_x == FdtdBoundary::Pmc {
            1
        } else {
            0
        };
        let hx_i_end = if self.cfg.bc_x == FdtdBoundary::Pmc {
            nx
        } else {
            nx + 1
        };
        for i in hx_i_start..hx_i_end {
            for j in 0..ny {
                let inv_ky = self.cpml_y.inv_kappa_h[j];
                let by = self.cpml_y.b_h[j];
                let ay = self.cpml_y.a_h[j];
                for k in 0..nz {
                    let idx = (i * ny + j) * nz + k;
                    let mut dez_dy = (self.ez[(i * (ny + 1) + (j + 1)) * nz + k]
                        - self.ez[(i * (ny + 1) + j) * nz + k])
                        * inv_dy;
                    if !self.tw_hx_scale.is_empty() {
                        dez_dy *= self.tw_hx_scale[idx];
                    }
                    let mut dey_dz = (self.ey[(i * ny + j) * (nz + 1) + (k + 1)]
                        - self.ey[(i * ny + j) * (nz + 1) + k])
                        * inv_dz;
                    if self.cpml_y.enabled && ay != 0.0 {
                        let p = by * self.psi_hx_y[idx] + ay * dez_dy;
                        self.psi_hx_y[idx] = p;
                        dez_dy = dez_dy * inv_ky + p;
                    }
                    let az = self.cpml_z.a_h[k];
                    if self.cpml_z.enabled && az != 0.0 {
                        let p = self.cpml_z.b_h[k] * self.psi_hx_z[idx] + az * dey_dz;
                        self.psi_hx_z[idx] = p;
                        dey_dz = dey_dz * self.cpml_z.inv_kappa_h[k] + p;
                    }
                    self.hx[idx] =
                        self.da_x[idx] * self.hx[idx] - self.db_x[idx] * (dez_dy - dey_dz);
                }
            }
        }

        // Hy: nx x (ny+1) x nz
        let hy_j_start = if self.cfg.bc_y == FdtdBoundary::Pmc {
            1
        } else {
            0
        };
        let hy_j_end = if self.cfg.bc_y == FdtdBoundary::Pmc {
            ny
        } else {
            ny + 1
        };
        for i in 0..nx {
            let inv_kx = self.cpml_x.inv_kappa_h[i];
            let bx = self.cpml_x.b_h[i];
            let ax = self.cpml_x.a_h[i];
            for j in hy_j_start..hy_j_end {
                for k in 0..nz {
                    let idx = (i * (ny + 1) + j) * nz + k;
                    let mut dex_dz = (self.ex[(i * (ny + 1) + j) * (nz + 1) + (k + 1)]
                        - self.ex[(i * (ny + 1) + j) * (nz + 1) + k])
                        * inv_dz;
                    let mut dez_dx = (self.ez[((i + 1) * (ny + 1) + j) * nz + k]
                        - self.ez[(i * (ny + 1) + j) * nz + k])
                        * inv_dx;
                    if !self.tw_hy_scale.is_empty() {
                        dez_dx *= self.tw_hy_scale[idx];
                    }
                    let az = self.cpml_z.a_h[k];
                    if self.cpml_z.enabled && az != 0.0 {
                        let p = self.cpml_z.b_h[k] * self.psi_hy_z[idx] + az * dex_dz;
                        self.psi_hy_z[idx] = p;
                        dex_dz = dex_dz * self.cpml_z.inv_kappa_h[k] + p;
                    }
                    if self.cpml_x.enabled && ax != 0.0 {
                        let p = bx * self.psi_hy_x[idx] + ax * dez_dx;
                        self.psi_hy_x[idx] = p;
                        dez_dx = dez_dx * inv_kx + p;
                    }
                    self.hy[idx] =
                        self.da_y[idx] * self.hy[idx] - self.db_y[idx] * (dex_dz - dez_dx);
                }
            }
        }

        // Hz: nx x ny x (nz+1)
        let hz_k_start = if self.cfg.bc_z == FdtdBoundary::Pmc {
            1
        } else {
            0
        };
        let hz_k_end = if self.cfg.bc_z == FdtdBoundary::Pmc {
            nz
        } else {
            nz + 1
        };
        for i in 0..nx {
            let inv_kx = self.cpml_x.inv_kappa_h[i];
            let bx = self.cpml_x.b_h[i];
            let ax = self.cpml_x.a_h[i];
            for j in 0..ny {
                let inv_ky = self.cpml_y.inv_kappa_h[j];
                let by = self.cpml_y.b_h[j];
                let ay = self.cpml_y.a_h[j];
                for k in hz_k_start..hz_k_end {
                    let idx = (i * ny + j) * (nz + 1) + k;
                    let mut dey_dx = (self.ey[((i + 1) * ny + j) * (nz + 1) + k]
                        - self.ey[(i * ny + j) * (nz + 1) + k])
                        * inv_dx;
                    let mut dex_dy = (self.ex[(i * (ny + 1) + (j + 1)) * (nz + 1) + k]
                        - self.ex[(i * (ny + 1) + j) * (nz + 1) + k])
                        * inv_dy;
                    if self.cpml_x.enabled && ax != 0.0 {
                        let p = bx * self.psi_hz_x[idx] + ax * dey_dx;
                        self.psi_hz_x[idx] = p;
                        dey_dx = dey_dx * inv_kx + p;
                    }
                    if self.cpml_y.enabled && ay != 0.0 {
                        let p = by * self.psi_hz_y[idx] + ay * dex_dy;
                        self.psi_hz_y[idx] = p;
                        dex_dy = dex_dy * inv_ky + p;
                    }
                    self.hz[idx] =
                        self.da_z[idx] * self.hz[idx] - self.db_z[idx] * (dey_dx - dex_dy);
                }
            }
        }

        // Accumulate H^{n+1/2} into feed ports and Huygens boxes at exact time t = (n + 0.5) * dt
        let t_h = ((self.step_index as f64) + 0.5) * dt;
        for port in &mut self.feed_ports {
            let (i, j, k) = (port.i, port.j, port.k);
            let i_loop = (self.hy[(i * (ny + 1) + j) * nz + k]
                - self.hy[((i - 1) * (ny + 1) + j) * nz + k])
                * self.cfg.dy
                - (self.hx[(i * ny + j) * nz + k] - self.hx[(i * ny + (j - 1)) * nz + k])
                    * self.cfg.dx;
            for (fi, &freq) in port.freqs_hz.iter().enumerate() {
                let ang = -2.0 * PI * freq * t_h;
                let w = C64::new(ang.cos() * dt, ang.sin() * dt);
                port.i_dft[fi] = port.i_dft[fi].add(w.scale(i_loop));
            }
        }
        self.accumulate_huygens_h(t_h);

        // ====================================================================
        // 2. Update Electric Field E^n -> E^{n+1} from H^{n+1/2}
        // ====================================================================
        // Save curl_H for sparse ADE edges cleanly during the sweep
        let mut ade_curl_x = if self.ade_x.is_empty() {
            Vec::new()
        } else {
            vec![0.0; self.ex.len()]
        };
        let mut ade_curl_y = if self.ade_y.is_empty() {
            Vec::new()
        } else {
            vec![0.0; self.ey.len()]
        };
        let mut ade_curl_z = if self.ade_z.is_empty() {
            Vec::new()
        } else {
            vec![0.0; self.ez.len()]
        };

        // Ex: i in 0..nx, j in j_s..j_e, k in k_s..k_e
        let ex_j_s = if self.cfg.bc_y == FdtdBoundary::Pmc {
            0
        } else {
            1
        };
        let ex_j_e = if self.cfg.bc_y == FdtdBoundary::Pmc {
            ny + 1
        } else {
            ny
        };
        let ex_k_s = if self.cfg.bc_z == FdtdBoundary::Pmc {
            0
        } else {
            1
        };
        let ex_k_e = if self.cfg.bc_z == FdtdBoundary::Pmc {
            nz + 1
        } else {
            nz
        };

        for i in 0..nx {
            for j in ex_j_s..ex_j_e {
                let inv_ky = self.cpml_y.inv_kappa_e[j];
                let by = self.cpml_y.b_e[j];
                let ay = self.cpml_y.a_e[j];
                for k in ex_k_s..ex_k_e {
                    let idx = (i * (ny + 1) + j) * (nz + 1) + k;
                    let hz_hi = if j < ny {
                        self.hz[(i * ny + j) * (nz + 1) + k]
                    } else {
                        0.0
                    };
                    let hz_lo = if j > 0 {
                        self.hz[(i * ny + (j - 1)) * (nz + 1) + k]
                    } else {
                        0.0
                    };
                    let hy_hi = if k < nz {
                        self.hy[(i * (ny + 1) + j) * nz + k]
                    } else {
                        0.0
                    };
                    let hy_lo = if k > 0 {
                        self.hy[(i * (ny + 1) + j) * nz + (k - 1)]
                    } else {
                        0.0
                    };
                    // On PMC boundary j==0: hz_lo = -hz_hi (zero tangential H -> 2*hz_hi / dy)
                    let mut dhz_dy = if j == 0 {
                        2.0 * hz_hi * inv_dy
                    } else if j == ny {
                        -2.0 * hz_lo * inv_dy
                    } else {
                        (hz_hi - hz_lo) * inv_dy
                    };
                    let mut dhy_dz = if k == 0 {
                        2.0 * hy_hi * inv_dz
                    } else if k == nz {
                        -2.0 * hy_lo * inv_dz
                    } else {
                        (hy_hi - hy_lo) * inv_dz
                    };
                    if self.cpml_y.enabled && ay != 0.0 {
                        let p = by * self.psi_ex_y[idx] + ay * dhz_dy;
                        self.psi_ex_y[idx] = p;
                        dhz_dy = dhz_dy * inv_ky + p;
                    }
                    let az = self.cpml_z.a_e[k];
                    if self.cpml_z.enabled && az != 0.0 {
                        let p = self.cpml_z.b_e[k] * self.psi_ex_z[idx] + az * dhy_dz;
                        self.psi_ex_z[idx] = p;
                        dhy_dz = dhy_dz * self.cpml_z.inv_kappa_e[k] + p;
                    }
                    let curl_h = dhz_dy - dhy_dz;
                    if self.is_ade_x[idx] {
                        ade_curl_x[idx] = curl_h;
                    } else {
                        self.ex[idx] = self.ca_x[idx] * self.ex[idx] + self.cb_x[idx] * curl_h;
                    }
                }
            }
        }

        // Ey: i in i_s..i_e, j in 0..ny, k in k_s..k_e
        let ey_i_s = if self.cfg.bc_x == FdtdBoundary::Pmc {
            0
        } else {
            1
        };
        let ey_i_e = if self.cfg.bc_x == FdtdBoundary::Pmc {
            nx + 1
        } else {
            nx
        };
        for i in ey_i_s..ey_i_e {
            let inv_kx = self.cpml_x.inv_kappa_e[i];
            let bx = self.cpml_x.b_e[i];
            let ax = self.cpml_x.a_e[i];
            for j in 0..ny {
                for k in ex_k_s..ex_k_e {
                    let idx = (i * ny + j) * (nz + 1) + k;
                    let hx_hi = if k < nz {
                        self.hx[(i * ny + j) * nz + k]
                    } else {
                        0.0
                    };
                    let hx_lo = if k > 0 {
                        self.hx[(i * ny + j) * nz + (k - 1)]
                    } else {
                        0.0
                    };
                    let hz_hi = if i < nx {
                        self.hz[(i * ny + j) * (nz + 1) + k]
                    } else {
                        0.0
                    };
                    let hz_lo = if i > 0 {
                        self.hz[((i - 1) * ny + j) * (nz + 1) + k]
                    } else {
                        0.0
                    };
                    let mut dhx_dz = if k == 0 {
                        2.0 * hx_hi * inv_dz
                    } else if k == nz {
                        -2.0 * hx_lo * inv_dz
                    } else {
                        (hx_hi - hx_lo) * inv_dz
                    };
                    let mut dhz_dx = if i == 0 {
                        2.0 * hz_hi * inv_dx
                    } else if i == nx {
                        -2.0 * hz_lo * inv_dx
                    } else {
                        (hz_hi - hz_lo) * inv_dx
                    };
                    let az = self.cpml_z.a_e[k];
                    if self.cpml_z.enabled && az != 0.0 {
                        let p = self.cpml_z.b_e[k] * self.psi_ey_z[idx] + az * dhx_dz;
                        self.psi_ey_z[idx] = p;
                        dhx_dz = dhx_dz * self.cpml_z.inv_kappa_e[k] + p;
                    }
                    if self.cpml_x.enabled && ax != 0.0 {
                        let p = bx * self.psi_ey_x[idx] + ax * dhz_dx;
                        self.psi_ey_x[idx] = p;
                        dhz_dx = dhz_dx * inv_kx + p;
                    }
                    let curl_h = dhx_dz - dhz_dx;
                    if self.is_ade_y[idx] {
                        ade_curl_y[idx] = curl_h;
                    } else {
                        self.ey[idx] = self.ca_y[idx] * self.ey[idx] + self.cb_y[idx] * curl_h;
                    }
                }
            }
        }

        // Ez: i in i_s..i_e, j in j_s..j_e, k in 0..nz
        for i in ey_i_s..ey_i_e {
            let inv_kx = self.cpml_x.inv_kappa_e[i];
            let bx = self.cpml_x.b_e[i];
            let ax = self.cpml_x.a_e[i];
            for j in ex_j_s..ex_j_e {
                let inv_ky = self.cpml_y.inv_kappa_e[j];
                let by = self.cpml_y.b_e[j];
                let ay = self.cpml_y.a_e[j];
                for k in 0..nz {
                    let idx = (i * (ny + 1) + j) * nz + k;
                    let hy_hi = if i < nx {
                        self.hy[(i * (ny + 1) + j) * nz + k]
                    } else {
                        0.0
                    };
                    let hy_lo = if i > 0 {
                        self.hy[((i - 1) * (ny + 1) + j) * nz + k]
                    } else {
                        0.0
                    };
                    let hx_hi = if j < ny {
                        self.hx[(i * ny + j) * nz + k]
                    } else {
                        0.0
                    };
                    let hx_lo = if j > 0 {
                        self.hx[(i * ny + (j - 1)) * nz + k]
                    } else {
                        0.0
                    };
                    let mut dhy_dx = if i == 0 {
                        2.0 * hy_hi * inv_dx
                    } else if i == nx {
                        -2.0 * hy_lo * inv_dx
                    } else {
                        (hy_hi - hy_lo) * inv_dx
                    };
                    let mut dhx_dy = if j == 0 {
                        2.0 * hx_hi * inv_dy
                    } else if j == ny {
                        -2.0 * hx_lo * inv_dy
                    } else {
                        (hx_hi - hx_lo) * inv_dy
                    };
                    if self.cpml_x.enabled && ax != 0.0 {
                        let p = bx * self.psi_ez_x[idx] + ax * dhy_dx;
                        self.psi_ez_x[idx] = p;
                        dhy_dx = dhy_dx * inv_kx + p;
                    }
                    if self.cpml_y.enabled && ay != 0.0 {
                        let p = by * self.psi_ez_y[idx] + ay * dhx_dy;
                        self.psi_ez_y[idx] = p;
                        dhx_dy = dhx_dy * inv_ky + p;
                    }
                    let curl_h = dhy_dx - dhx_dy;
                    if self.is_ade_z[idx] {
                        ade_curl_z[idx] = curl_h;
                    } else {
                        self.ez[idx] = self.ca_z[idx] * self.ez[idx] + self.cb_z[idx] * curl_h;
                    }
                }
            }
        }

        // ====================================================================
        // 3. Inject Soft Current Sources (folding ADE edges into curl_H - J)
        // ====================================================================
        for src in &self.soft_sources {
            let j_val = src.waveform.eval(t_h);
            if j_val == 0.0 {
                continue;
            }
            match src.axis {
                Axis3::X => {
                    let idx = self.idx_ex(src.i, src.j, src.k);
                    if self.is_ade_x[idx] {
                        ade_curl_x[idx] -= j_val;
                    } else {
                        self.ex[idx] -= self.cb_x[idx] * j_val;
                    }
                    let v0 = self.idx_v(src.i, src.j, src.k);
                    let v1 = self.idx_v(src.i + 1, src.j, src.k);
                    self.rho_v[v0] -= dt * j_val * inv_dx;
                    self.rho_v[v1] += dt * j_val * inv_dx;
                }
                Axis3::Y => {
                    let idx = self.idx_ey(src.i, src.j, src.k);
                    if self.is_ade_y[idx] {
                        ade_curl_y[idx] -= j_val;
                    } else {
                        self.ey[idx] -= self.cb_y[idx] * j_val;
                    }
                    let v0 = self.idx_v(src.i, src.j, src.k);
                    let v1 = self.idx_v(src.i, src.j + 1, src.k);
                    self.rho_v[v0] -= dt * j_val * inv_dy;
                    self.rho_v[v1] += dt * j_val * inv_dy;
                }
                Axis3::Z => {
                    let idx = self.idx_ez(src.i, src.j, src.k);
                    if self.is_ade_z[idx] {
                        ade_curl_z[idx] -= j_val;
                    } else {
                        self.ez[idx] -= self.cb_z[idx] * j_val;
                    }
                    let v0 = self.idx_v(src.i, src.j, src.k);
                    let v1 = self.idx_v(src.i, src.j, src.k + 1);
                    self.rho_v[v0] -= dt * j_val * inv_dz;
                    self.rho_v[v1] += dt * j_val * inv_dz;
                }
            }
        }

        // Apply sparse ADE dispersive dielectric updates (Debye & Lorentz) with exact curl_H - J
        Self::step_ade_list(&mut self.ade_x, &mut self.ex, &ade_curl_x, dt);
        Self::step_ade_list(&mut self.ade_y, &mut self.ey, &ade_curl_y, dt);
        Self::step_ade_list(&mut self.ade_z, &mut self.ez, &ade_curl_z, dt);

        let cell_area_xy = self.cfg.dx * self.cfg.dy;
        for port in &self.feed_ports {
            let v_s = port.waveform.eval(t_h);
            if v_s != 0.0 {
                let idx = (port.i * (ny + 1) + port.j) * nz + port.k;
                let j_src = v_s / (port.r_s_ohm * cell_area_xy);
                self.ez[idx] -= self.cb_z[idx] * j_src;
            }
        }

        self.step_index += 1;
        let t_e = (self.step_index as f64) * dt;

        // ====================================================================
        // 4. On-the-Fly DFT Accumulation at Exact Integer Time t_e = n * dt
        // ====================================================================
        for port in &mut self.feed_ports {
            let idx = (port.i * (ny + 1) + port.j) * nz + port.k;
            let v_gap = -self.ez[idx] * self.cfg.dz;
            for (fi, &freq) in port.freqs_hz.iter().enumerate() {
                let ang = -2.0 * PI * freq * t_e;
                let w = C64::new(ang.cos() * dt, ang.sin() * dt);
                port.v_dft[fi] = port.v_dft[fi].add(w.scale(v_gap));
            }
        }

        for probe in &mut self.dft_probes {
            let val = match probe.axis {
                Axis3::X => self.ex[(probe.i * (ny + 1) + probe.j) * (nz + 1) + probe.k],
                Axis3::Y => self.ey[(probe.i * ny + probe.j) * (nz + 1) + probe.k],
                Axis3::Z => self.ez[(probe.i * (ny + 1) + probe.j) * nz + probe.k],
            };
            for (fi, &freq) in probe.freqs_hz.iter().enumerate() {
                let ang = -2.0 * PI * freq * t_e;
                let w = C64::new(ang.cos() * dt, ang.sin() * dt);
                probe.e_dft[fi] = probe.e_dft[fi].add(w.scale(val));
            }
        }

        self.accumulate_huygens_e(t_e);
    }

    fn step_ade_list(ades: &mut [AdeEdgeState], e_arr: &mut [f64], curl_arr: &[f64], dt: f64) {
        for st in ades {
            match st {
                AdeEdgeState::Debye {
                    edge_idx,
                    eps_inf,
                    sigma_e,
                    kp,
                    bp,
                    p_cur,
                } => {
                    let idx = *edge_idx;
                    let e_old = e_arr[idx];
                    let eps_i = EPS0 * *eps_inf;
                    let hs = 0.5 * *sigma_e * dt;
                    let denom = eps_i + *bp + hs;
                    let e_new = ((eps_i - *bp - hs) * e_old - (*kp - 1.0) * *p_cur
                        + dt * curl_arr[idx])
                        / denom;
                    *p_cur = *kp * *p_cur + *bp * (e_new + e_old);
                    e_arr[idx] = e_new;
                }
                AdeEdgeState::Lorentz {
                    edge_idx,
                    eps_inf,
                    sigma_e,
                    a1,
                    a2,
                    a3,
                    p_cur,
                    p_prev,
                } => {
                    let idx = *edge_idx;
                    let e_old = e_arr[idx];
                    let p_new = *a1 * *p_cur + *a2 * *p_prev + *a3 * e_old;
                    let dp = p_new - *p_cur;
                    *p_prev = *p_cur;
                    *p_cur = p_new;
                    let eps_i = EPS0 * *eps_inf;
                    let hs = 0.5 * *sigma_e * dt;
                    e_arr[idx] = ((eps_i - hs) * e_old + dt * curl_arr[idx] - dp) / (eps_i + hs);
                }
            }
        }
    }

    fn accumulate_huygens_h(&mut self, t_h: f64) {
        if self.huygens_boxes.is_empty() {
            return;
        }
        let ny = self.cfg.ny;
        let nz = self.cfg.nz;
        let dt = self.dt;
        let hx = &self.hx;
        let hy = &self.hy;
        let hz = &self.hz;

        for hb in &mut self.huygens_boxes {
            let ang = -2.0 * PI * hb.freq_hz * t_h;
            let w = C64::new(ang.cos() * dt, ang.sin() * dt);
            let nx_b = hb.ix1 - hb.ix0;
            let ny_b = hb.iy1 - hb.iy0;
            let nz_b = hb.iz1 - hb.iz0;

            // X faces: average Hy, Hz across x = ix0 +/- 0.5 and x = ix1 +/- 0.5
            for j in 0..ny_b {
                let gj = hb.iy0 + j;
                for k in 0..nz_b {
                    let gk = hb.iz0 + k;
                    let idx = j * nz_b + k;
                    for (gi, out) in [(hb.ix0, &mut hb.x_lo_h[idx]), (hb.ix1, &mut hb.x_hi_h[idx])]
                    {
                        let hy_avg = 0.25
                            * (hy[((gi - 1) * (ny + 1) + gj) * nz + gk]
                                + hy[(gi * (ny + 1) + gj) * nz + gk]
                                + hy[((gi - 1) * (ny + 1) + (gj + 1)) * nz + gk]
                                + hy[(gi * (ny + 1) + (gj + 1)) * nz + gk]);
                        let hz_avg = 0.25
                            * (hz[((gi - 1) * ny + gj) * (nz + 1) + gk]
                                + hz[(gi * ny + gj) * (nz + 1) + gk]
                                + hz[((gi - 1) * ny + gj) * (nz + 1) + (gk + 1)]
                                + hz[(gi * ny + gj) * (nz + 1) + (gk + 1)]);
                        out[0] = out[0].add(w.scale(hy_avg));
                        out[1] = out[1].add(w.scale(hz_avg));
                    }
                }
            }

            // Y faces: average Hx, Hz across y = iy0 +/- 0.5 and y = iy1 +/- 0.5
            for i in 0..nx_b {
                let gi = hb.ix0 + i;
                for k in 0..nz_b {
                    let gk = hb.iz0 + k;
                    let idx = i * nz_b + k;
                    for (gj, out) in [(hb.iy0, &mut hb.y_lo_h[idx]), (hb.iy1, &mut hb.y_hi_h[idx])]
                    {
                        let hx_avg = 0.25
                            * (hx[(gi * ny + (gj - 1)) * nz + gk]
                                + hx[(gi * ny + gj) * nz + gk]
                                + hx[((gi + 1) * ny + (gj - 1)) * nz + gk]
                                + hx[((gi + 1) * ny + gj) * nz + gk]);
                        let hz_avg = 0.25
                            * (hz[(gi * ny + (gj - 1)) * (nz + 1) + gk]
                                + hz[(gi * ny + gj) * (nz + 1) + gk]
                                + hz[(gi * ny + (gj - 1)) * (nz + 1) + (gk + 1)]
                                + hz[(gi * ny + gj) * (nz + 1) + (gk + 1)]);
                        out[0] = out[0].add(w.scale(hx_avg));
                        out[1] = out[1].add(w.scale(hz_avg));
                    }
                }
            }

            // Z faces: average Hx, Hy across z = iz0 +/- 0.5 and z = iz1 +/- 0.5
            for i in 0..nx_b {
                let gi = hb.ix0 + i;
                for j in 0..ny_b {
                    let gj = hb.iy0 + j;
                    let idx = i * ny_b + j;
                    for (gk, out) in [(hb.iz0, &mut hb.z_lo_h[idx]), (hb.iz1, &mut hb.z_hi_h[idx])]
                    {
                        let hx_avg = 0.25
                            * (hx[(gi * ny + gj) * nz + (gk - 1)]
                                + hx[(gi * ny + gj) * nz + gk]
                                + hx[((gi + 1) * ny + gj) * nz + (gk - 1)]
                                + hx[((gi + 1) * ny + gj) * nz + gk]);
                        let hy_avg = 0.25
                            * (hy[(gi * (ny + 1) + gj) * nz + (gk - 1)]
                                + hy[(gi * (ny + 1) + gj) * nz + gk]
                                + hy[(gi * (ny + 1) + (gj + 1)) * nz + (gk - 1)]
                                + hy[(gi * (ny + 1) + (gj + 1)) * nz + gk]);
                        out[0] = out[0].add(w.scale(hx_avg));
                        out[1] = out[1].add(w.scale(hy_avg));
                    }
                }
            }
        }
    }

    fn accumulate_huygens_e(&mut self, t_e: f64) {
        if self.huygens_boxes.is_empty() {
            return;
        }
        let ny = self.cfg.ny;
        let nz = self.cfg.nz;
        let dt = self.dt;
        let ex = &self.ex;
        let ey = &self.ey;
        let ez = &self.ez;

        for hb in &mut self.huygens_boxes {
            let ang = -2.0 * PI * hb.freq_hz * t_e;
            let w = C64::new(ang.cos() * dt, ang.sin() * dt);
            let nx_b = hb.ix1 - hb.ix0;
            let ny_b = hb.iy1 - hb.iy0;
            let nz_b = hb.iz1 - hb.iz0;

            // X faces: Ey, Ez lie directly on x = ix0, ix1
            for j in 0..ny_b {
                let gj = hb.iy0 + j;
                for k in 0..nz_b {
                    let gk = hb.iz0 + k;
                    let idx = j * nz_b + k;
                    for (gi, out) in [(hb.ix0, &mut hb.x_lo_e[idx]), (hb.ix1, &mut hb.x_hi_e[idx])]
                    {
                        let ey_avg = 0.5
                            * (ey[(gi * ny + gj) * (nz + 1) + gk]
                                + ey[(gi * ny + gj) * (nz + 1) + (gk + 1)]);
                        let ez_avg = 0.5
                            * (ez[(gi * (ny + 1) + gj) * nz + gk]
                                + ez[(gi * (ny + 1) + (gj + 1)) * nz + gk]);
                        out[0] = out[0].add(w.scale(ey_avg));
                        out[1] = out[1].add(w.scale(ez_avg));
                    }
                }
            }

            // Y faces: Ex, Ez lie directly on y = iy0, iy1
            for i in 0..nx_b {
                let gi = hb.ix0 + i;
                for k in 0..nz_b {
                    let gk = hb.iz0 + k;
                    let idx = i * nz_b + k;
                    for (gj, out) in [(hb.iy0, &mut hb.y_lo_e[idx]), (hb.iy1, &mut hb.y_hi_e[idx])]
                    {
                        let ex_avg = 0.5
                            * (ex[(gi * (ny + 1) + gj) * (nz + 1) + gk]
                                + ex[(gi * (ny + 1) + gj) * (nz + 1) + (gk + 1)]);
                        let ez_avg = 0.5
                            * (ez[(gi * (ny + 1) + gj) * nz + gk]
                                + ez[((gi + 1) * (ny + 1) + gj) * nz + gk]);
                        out[0] = out[0].add(w.scale(ex_avg));
                        out[1] = out[1].add(w.scale(ez_avg));
                    }
                }
            }

            // Z faces: Ex, Ey lie directly on z = iz0, iz1
            for i in 0..nx_b {
                let gi = hb.ix0 + i;
                for j in 0..ny_b {
                    let gj = hb.iy0 + j;
                    let idx = i * ny_b + j;
                    for (gk, out) in [(hb.iz0, &mut hb.z_lo_e[idx]), (hb.iz1, &mut hb.z_hi_e[idx])]
                    {
                        let ex_avg = 0.5
                            * (ex[(gi * (ny + 1) + gj) * (nz + 1) + gk]
                                + ex[(gi * (ny + 1) + (gj + 1)) * (nz + 1) + gk]);
                        let ey_avg = 0.5
                            * (ey[(gi * ny + gj) * (nz + 1) + gk]
                                + ey[((gi + 1) * ny + gj) * (nz + 1) + gk]);
                        out[0] = out[0].add(w.scale(ex_avg));
                        out[1] = out[1].add(w.scale(ey_avg));
                    }
                }
            }
        }
    }

    /// Total discrete electromagnetic energy `U = 0.5 * int (eps |E|^2 + mu |H|^2) dV` (J).
    pub fn total_em_energy_j(&self) -> f64 {
        let dv = self.cfg.dx * self.cfg.dy * self.cfg.dz;
        let ue_x: f64 = self
            .ex
            .iter()
            .zip(self.eps_x.iter())
            .map(|(&e, &er)| er * e * e)
            .sum();
        let ue_y: f64 = self
            .ey
            .iter()
            .zip(self.eps_y.iter())
            .map(|(&e, &er)| er * e * e)
            .sum();
        let ue_z: f64 = self
            .ez
            .iter()
            .zip(self.eps_z.iter())
            .map(|(&e, &er)| er * e * e)
            .sum();
        let um_x: f64 = self
            .hx
            .iter()
            .zip(self.mu_x.iter())
            .map(|(&h, &mr)| mr * h * h)
            .sum();
        let um_y: f64 = self
            .hy
            .iter()
            .zip(self.mu_y.iter())
            .map(|(&h, &mr)| mr * h * h)
            .sum();
        let um_z: f64 = self
            .hz
            .iter()
            .zip(self.mu_z.iter())
            .map(|(&h, &mr)| mr * h * h)
            .sum();
        0.5 * dv * (EPS0 * (ue_x + ue_y + ue_z) + MU0 * (um_x + um_y + um_z))
    }

    /// Relative discrete Gauss's law residual `max |div_h(eps_0*eps_inf*E + P) - rho| / scale`
    /// evaluated across the interior physical domain `[ix0..ix1] x [iy0..iy1] x [iz0..iz1]`.
    pub fn max_gauss_law_rel_residual(
        &self,
        ix0: usize,
        ix1: usize,
        iy0: usize,
        iy1: usize,
        iz0: usize,
        iz1: usize,
    ) -> f64 {
        let mut dx_arr: Vec<f64> = self
            .ex
            .iter()
            .zip(self.eps_x.iter())
            .map(|(&e, &er)| EPS0 * er * e)
            .collect();
        let mut dy_arr: Vec<f64> = self
            .ey
            .iter()
            .zip(self.eps_y.iter())
            .map(|(&e, &er)| EPS0 * er * e)
            .collect();
        let mut dz_arr: Vec<f64> = self
            .ez
            .iter()
            .zip(self.eps_z.iter())
            .map(|(&e, &er)| EPS0 * er * e)
            .collect();

        for st in &self.ade_x {
            let (idx, p) = match *st {
                AdeEdgeState::Debye {
                    edge_idx, p_cur, ..
                }
                | AdeEdgeState::Lorentz {
                    edge_idx, p_cur, ..
                } => (edge_idx, p_cur),
            };
            dx_arr[idx] += p;
        }
        for st in &self.ade_y {
            let (idx, p) = match *st {
                AdeEdgeState::Debye {
                    edge_idx, p_cur, ..
                }
                | AdeEdgeState::Lorentz {
                    edge_idx, p_cur, ..
                } => (edge_idx, p_cur),
            };
            dy_arr[idx] += p;
        }
        for st in &self.ade_z {
            let (idx, p) = match *st {
                AdeEdgeState::Debye {
                    edge_idx, p_cur, ..
                }
                | AdeEdgeState::Lorentz {
                    edge_idx, p_cur, ..
                } => (edge_idx, p_cur),
            };
            dz_arr[idx] += p;
        }

        let inv_dx = 1.0 / self.cfg.dx;
        let inv_dy = 1.0 / self.cfg.dy;
        let inv_dz = 1.0 / self.cfg.dz;
        let mut max_err = 0.0_f64;
        let mut max_scale = 0.0_f64;

        for i in ix0.max(1)..ix1.min(self.cfg.nx) {
            for j in iy0.max(1)..iy1.min(self.cfg.ny) {
                for k in iz0.max(1)..iz1.min(self.cfg.nz) {
                    let ddx =
                        (dx_arr[self.idx_ex(i, j, k)] - dx_arr[self.idx_ex(i - 1, j, k)]) * inv_dx;
                    let ddy =
                        (dy_arr[self.idx_ey(i, j, k)] - dy_arr[self.idx_ey(i, j - 1, k)]) * inv_dy;
                    let ddz =
                        (dz_arr[self.idx_ez(i, j, k)] - dz_arr[self.idx_ez(i, j, k - 1)]) * inv_dz;
                    let div_d = ddx + ddy + ddz;
                    let rho = self.rho_v[self.idx_v(i, j, k)];
                    max_err = max_err.max((div_d - rho).abs());
                    max_scale = max_scale
                        .max(ddx.abs())
                        .max(ddy.abs())
                        .max(ddz.abs())
                        .max(rho.abs());
                }
            }
        }
        if max_scale <= 1e-30 {
            0.0
        } else {
            max_err / max_scale
        }
    }
}
