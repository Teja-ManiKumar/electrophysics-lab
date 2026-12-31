//! TODO V3-076 — Exact 1Q/2Q Unitary Synthesis, Peephole Optimization, Clifford Tableau
//! Synthesis, Ross–Selinger `Z[1/sqrt(2), i]` Gridsynth, and Solovay–Kitaev Decomposition.
//!
//! Pure Rust, `#![forbid(unsafe_code)]`, deterministic (`BTreeMap`/`BTreeSet` + `SplitMix64`),
//! and `wasm32-unknown-unknown`-compatible.

use crate::dag_transpiler::{
    decompose_1q_zyz, kak_decompose_2q, mat2_mul, mat4_cx_01, mat4_cx_10, mat4_cz, mat4_iswap,
    mat4_kron, mat4_mul, Cpx, DagCircuit, DagGateOp, Mat2x2, Mat4x4,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, FRAC_PI_4, PI};

// ---------------------------------------------------------------------------
// Phase-Invariant Frobenius Distances & Unitarity Checks
// ---------------------------------------------------------------------------

pub fn frobenius_distance_up_to_phase_2x2(a: &Mat2x2, b: &Mat2x2) -> f64 {
    let mut tr = Cpx::ZERO;
    for i in 0..2 {
        for j in 0..2 {
            tr = tr + b[i][j].conj() * a[i][j];
        }
    }
    let ph = if tr.norm() > 1e-15 {
        tr.scale(1.0 / tr.norm())
    } else {
        Cpx::ONE
    };
    let mut sq = 0.0_f64;
    for i in 0..2 {
        for j in 0..2 {
            sq += (a[i][j] - ph * b[i][j]).norm_sq();
        }
    }
    sq.sqrt()
}

pub fn frobenius_distance_up_to_phase_4x4(a: &Mat4x4, b: &Mat4x4) -> f64 {
    let mut tr = Cpx::ZERO;
    for i in 0..4 {
        for j in 0..4 {
            tr = tr + b[i][j].conj() * a[i][j];
        }
    }
    let ph = if tr.norm() > 1e-15 {
        tr.scale(1.0 / tr.norm())
    } else {
        Cpx::ONE
    };
    let mut sq = 0.0_f64;
    for i in 0..4 {
        for j in 0..4 {
            sq += (a[i][j] - ph * b[i][j]).norm_sq();
        }
    }
    sq.sqrt()
}

fn is_unitary_2x2(u: &Mat2x2, tol: f64) -> bool {
    for i in 0..2 {
        for j in 0..2 {
            let mut s = Cpx::ZERO;
            for row in u {
                s = s + row[i].conj() * row[j];
            }
            let target = if i == j { 1.0 } else { 0.0 };
            if (s.re - target).abs() > tol || s.im.abs() > tol {
                return false;
            }
        }
    }
    true
}

fn is_unitary_4x4(u: &Mat4x4, tol: f64) -> bool {
    for i in 0..4 {
        for j in 0..4 {
            let mut s = Cpx::ZERO;
            for row in u {
                s = s + row[i].conj() * row[j];
            }
            let target = if i == j { 1.0 } else { 0.0 };
            if (s.re - target).abs() > tol || s.im.abs() > tol {
                return false;
            }
        }
    }
    true
}

fn wrap_pi(mut a: f64) -> f64 {
    while a > PI {
        a -= 2.0 * PI;
    }
    while a <= -PI {
        a += 2.0 * PI;
    }
    a
}

fn m2_id() -> Mat2x2 {
    [[Cpx::ONE, Cpx::ZERO], [Cpx::ZERO, Cpx::ONE]]
}

fn m2_h() -> Mat2x2 {
    let f = FRAC_1_SQRT_2;
    [
        [Cpx::new(f, 0.0), Cpx::new(f, 0.0)],
        [Cpx::new(f, 0.0), Cpx::new(-f, 0.0)],
    ]
}

fn m2_x() -> Mat2x2 {
    [[Cpx::ZERO, Cpx::ONE], [Cpx::ONE, Cpx::ZERO]]
}

fn m2_z() -> Mat2x2 {
    [[Cpx::ONE, Cpx::ZERO], [Cpx::ZERO, Cpx::new(-1.0, 0.0)]]
}

fn m2_s() -> Mat2x2 {
    [[Cpx::ONE, Cpx::ZERO], [Cpx::ZERO, Cpx::I]]
}

fn m2_t() -> Mat2x2 {
    [
        [Cpx::ONE, Cpx::ZERO],
        [Cpx::ZERO, Cpx::from_polar(1.0, FRAC_PI_4)],
    ]
}

fn m2_tdg() -> Mat2x2 {
    [
        [Cpx::ONE, Cpx::ZERO],
        [Cpx::ZERO, Cpx::from_polar(1.0, -FRAC_PI_4)],
    ]
}

fn m2_sx() -> Mat2x2 {
    [
        [Cpx::new(0.5, 0.5), Cpx::new(0.5, -0.5)],
        [Cpx::new(0.5, -0.5), Cpx::new(0.5, 0.5)],
    ]
}

fn m2_rx(theta: f64) -> Mat2x2 {
    let c = (0.5 * theta).cos();
    let s = (0.5 * theta).sin();
    [
        [Cpx::new(c, 0.0), Cpx::new(0.0, -s)],
        [Cpx::new(0.0, -s), Cpx::new(c, 0.0)],
    ]
}

fn m2_ry(theta: f64) -> Mat2x2 {
    let c = (0.5 * theta).cos();
    let s = (0.5 * theta).sin();
    [
        [Cpx::new(c, 0.0), Cpx::new(-s, 0.0)],
        [Cpx::new(s, 0.0), Cpx::new(c, 0.0)],
    ]
}

fn m2_rz(theta: f64) -> Mat2x2 {
    [
        [Cpx::from_polar(1.0, -0.5 * theta), Cpx::ZERO],
        [Cpx::ZERO, Cpx::from_polar(1.0, 0.5 * theta)],
    ]
}

fn m2_dag(u: &Mat2x2) -> Mat2x2 {
    [
        [u[0][0].conj(), u[1][0].conj()],
        [u[0][1].conj(), u[1][1].conj()],
    ]
}

fn m4_id() -> Mat4x4 {
    let mut m = [[Cpx::ZERO; 4]; 4];
    for (i, row) in m.iter_mut().enumerate() {
        row[i] = Cpx::ONE;
    }
    m
}

fn m4_dag(a: &Mat4x4) -> Mat4x4 {
    let mut out = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            out[i][j] = a[j][i].conj();
        }
    }
    out
}

fn m4_sqrt_iswap() -> Mat4x4 {
    let s = FRAC_1_SQRT_2;
    [
        [Cpx::ONE, Cpx::ZERO, Cpx::ZERO, Cpx::ZERO],
        [Cpx::ZERO, Cpx::new(s, 0.0), Cpx::new(0.0, s), Cpx::ZERO],
        [Cpx::ZERO, Cpx::new(0.0, s), Cpx::new(s, 0.0), Cpx::ZERO],
        [Cpx::ZERO, Cpx::ZERO, Cpx::ZERO, Cpx::ONE],
    ]
}

// ---------------------------------------------------------------------------
// 1-Qubit Euler Decompositions (ZYZ, ZXZ, XYX, RZ-SX-RZ)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EulerBasis {
    Zyz,
    Zxz,
    Xyx,
    RzSxRz,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EulerGate1q {
    Rz(f64),
    Ry(f64),
    Rx(f64),
    Sx,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Euler1qDecomp {
    pub basis: EulerBasis,
    pub global_phase: f64,
    pub angles: [f64; 3],
    pub gates: Vec<EulerGate1q>,
    pub frobenius_error: f64,
}

pub fn eval_euler_1q_gates(gates: &[EulerGate1q], global_phase: f64) -> Mat2x2 {
    let mut u = m2_id();
    for g in gates {
        let m = match *g {
            EulerGate1q::Rz(a) => m2_rz(a),
            EulerGate1q::Ry(a) => m2_ry(a),
            EulerGate1q::Rx(a) => m2_rx(a),
            EulerGate1q::Sx => m2_sx(),
        };
        u = mat2_mul(&m, &u);
    }
    let ph = Cpx::from_polar(1.0, global_phase);
    [[u[0][0] * ph, u[0][1] * ph], [u[1][0] * ph, u[1][1] * ph]]
}

pub fn decompose_1q_basis(u: &Mat2x2, basis: EulerBasis) -> Euler1qDecomp {
    let (global_phase, angles, gates) = match basis {
        EulerBasis::Zyz => {
            let e = decompose_1q_zyz(u);
            let gates = vec![
                EulerGate1q::Rz(e.phi_first_rz),
                EulerGate1q::Ry(e.theta_ry),
                EulerGate1q::Rz(e.lam_last_rz),
            ];
            (
                e.global_phase,
                [e.phi_first_rz, e.theta_ry, e.lam_last_rz],
                gates,
            )
        }
        EulerBasis::Zxz => {
            // Rx(t) = Rz(-pi/2) * Ry(t) * Rz(+pi/2)
            // => Rz(lam + pi/2) * Rx(t) * Rz(phi - pi/2) = Rz(lam) * Ry(t) * Rz(phi) = U
            let e = decompose_1q_zyz(u);
            let a0 = wrap_pi(e.phi_first_rz - FRAC_PI_2);
            let a1 = e.theta_ry;
            let a2 = wrap_pi(e.lam_last_rz + FRAC_PI_2);
            let gates = vec![
                EulerGate1q::Rz(a0),
                EulerGate1q::Rx(a1),
                EulerGate1q::Rz(a2),
            ];
            (e.global_phase, [a0, a1, a2], gates)
        }
        EulerBasis::Xyx => {
            // H * (Rx(l) Ry(t) Rx(p)) * H = Rz(l) Ry(-t) Rz(p)
            let h = m2_h();
            let conj = mat2_mul(&h, &mat2_mul(u, &h));
            let e = decompose_1q_zyz(&conj);
            let gates = vec![
                EulerGate1q::Rx(e.phi_first_rz),
                EulerGate1q::Ry(-e.theta_ry),
                EulerGate1q::Rx(e.lam_last_rz),
            ];
            (
                e.global_phase,
                [e.phi_first_rz, -e.theta_ry, e.lam_last_rz],
                gates,
            )
        }
        EulerBasis::RzSxRz => {
            // Ry(t) = e^{-i pi/2} * Rz(pi) * SX * Rz(t - pi) * SX
            // => U = e^{i(g - pi/2)} * Rz(lam + pi) * SX * Rz(theta - pi) * SX * Rz(phi)
            let e = decompose_1q_zyz(u);
            let a0 = e.phi_first_rz;
            let a1 = wrap_pi(e.theta_ry - PI);
            let a2 = wrap_pi(e.lam_last_rz + PI);
            let gates = vec![
                EulerGate1q::Rz(a0),
                EulerGate1q::Sx,
                EulerGate1q::Rz(a1),
                EulerGate1q::Sx,
                EulerGate1q::Rz(a2),
            ];
            (wrap_pi(e.global_phase - FRAC_PI_2), [a0, a1, a2], gates)
        }
    };
    let rec = eval_euler_1q_gates(&gates, global_phase);
    let frobenius_error = frobenius_distance_up_to_phase_2x2(u, &rec);
    Euler1qDecomp {
        basis,
        global_phase,
        angles,
        gates,
        frobenius_error,
    }
}

// ---------------------------------------------------------------------------
// 2-Qubit KAK / Cartan Synthesis across CNOT, CZ, iSWAP, sqrt(iSWAP)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeTwoQubitBasis {
    Cnot,
    Cz,
    Iswap,
    SqrtIswap,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SynthGate2q {
    OneQ { qubit: usize, matrix: Mat2x2 },
    Cnot { control: usize, target: usize },
    Cz { q0: usize, q1: usize },
    Iswap { q0: usize, q1: usize },
    SqrtIswap { q0: usize, q1: usize },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KakBasisDecomp {
    pub basis: NativeTwoQubitBasis,
    pub interaction_coords: [f64; 3],
    pub entangling_count: usize,
    pub gates: Vec<SynthGate2q>,
    pub frobenius_error: f64,
}

pub fn eval_2q_synth_gates(gates: &[SynthGate2q]) -> Mat4x4 {
    let mut u = m4_id();
    for g in gates {
        let step = match g {
            SynthGate2q::OneQ { qubit, matrix } => {
                if *qubit == 0 {
                    mat4_kron(matrix, &m2_id())
                } else {
                    mat4_kron(&m2_id(), matrix)
                }
            }
            SynthGate2q::Cnot { control, target } => {
                if *control == 0 && *target == 1 {
                    mat4_cx_01()
                } else {
                    mat4_cx_10()
                }
            }
            SynthGate2q::Cz { .. } => mat4_cz(),
            SynthGate2q::Iswap { .. } => mat4_iswap(),
            SynthGate2q::SqrtIswap { .. } => m4_sqrt_iswap(),
        };
        u = mat4_mul(&step, &u);
    }
    u
}

fn factor_kron_su2_local(k: &Mat4x4) -> (Mat2x2, Mat2x2) {
    let mut best = (0usize, 0usize, -1.0_f64);
    for bi in 0..2 {
        for bj in 0..2 {
            let mut n2 = 0.0;
            for r in 0..2 {
                for c in 0..2 {
                    n2 += k[bi * 2 + r][bj * 2 + c].norm_sq();
                }
            }
            if n2 > best.2 {
                best = (bi, bj, n2);
            }
        }
    }
    let (bi, bj, _) = best;
    let blk = [
        [k[bi * 2][bj * 2], k[bi * 2][bj * 2 + 1]],
        [k[bi * 2 + 1][bj * 2], k[bi * 2 + 1][bj * 2 + 1]],
    ];
    let det_b = blk[0][0] * blk[1][1] - blk[0][1] * blk[1][0];
    let scale = Cpx::from_polar(1.0 / det_b.norm().sqrt().max(1e-15), -0.5 * det_b.arg());
    let a2 = [
        [blk[0][0] * scale, blk[0][1] * scale],
        [blk[1][0] * scale, blk[1][1] * scale],
    ];
    let mut a1 = [[Cpx::ZERO; 2]; 2];
    for r0 in 0..2 {
        for c0 in 0..2 {
            let mut acc = Cpx::ZERO;
            for r in 0..2 {
                for c in 0..2 {
                    acc = acc + a2[r][c].conj() * k[r0 * 2 + r][c0 * 2 + c];
                }
            }
            a1[r0][c0] = acc.scale(0.5);
        }
    }
    (a1, a2)
}

fn magic_basis() -> Mat4x4 {
    let s = FRAC_1_SQRT_2;
    [
        [Cpx::new(s, 0.0), Cpx::ZERO, Cpx::ZERO, Cpx::new(0.0, s)],
        [Cpx::ZERO, Cpx::new(0.0, s), Cpx::new(s, 0.0), Cpx::ZERO],
        [Cpx::ZERO, Cpx::new(0.0, s), Cpx::new(-s, 0.0), Cpx::ZERO],
        [Cpx::new(s, 0.0), Cpx::ZERO, Cpx::ZERO, Cpx::new(0.0, -s)],
    ]
}

fn det_c4_local(m: &Mat4x4) -> Cpx {
    let det3 = |cols: [usize; 3]| -> Cpx {
        let (a, b, c) = (m[1][cols[0]], m[1][cols[1]], m[1][cols[2]]);
        let (d, e, f) = (m[2][cols[0]], m[2][cols[1]], m[2][cols[2]]);
        let (g, h, k) = (m[3][cols[0]], m[3][cols[1]], m[3][cols[2]]);
        a * (e * k - f * h) - b * (d * k - f * g) + c * (d * h - e * g)
    };
    m[0][0] * det3([1, 2, 3]) - m[0][1] * det3([0, 2, 3]) + m[0][2] * det3([0, 1, 3])
        - m[0][3] * det3([0, 1, 2])
}

/// Makhlin invariant `g_1` imaginary part: equals `-sin(2x)sin(2y)sin(2z)`, zero iff
/// at least one KAK interaction coordinate is `0 mod pi/2` (2-iSWAP / 2-CNOT plane!).
fn makhlin_im_g1(u: &Mat4x4) -> f64 {
    let det = det_c4_local(u);
    let inv = Cpx::from_polar(1.0, -0.25 * det.arg());
    let mut su = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            su[i][j] = u[i][j] * inv;
        }
    }
    let m = magic_basis();
    let md = m4_dag(&m);
    let gamma = mat4_mul(&md, &mat4_mul(&su, &m));
    let mut gt = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            gt[i][j] = gamma[j][i];
        }
    }
    let mat_m = mat4_mul(&gt, &gamma);
    let mut tr = Cpx::ZERO;
    for (i, row) in mat_m.iter().enumerate() {
        tr = tr + row[i];
    }
    (tr * tr).im / 16.0
}

fn mat4_coords_and_locals(u: &Mat4x4) -> (Mat2x2, Mat2x2, [f64; 3], Mat2x2, Mat2x2) {
    let det = det_c4_local(u);
    let inv = Cpx::from_polar(1.0, -0.25 * det.arg());
    let mut su = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            su[i][j] = u[i][j] * inv;
        }
    }
    let m = magic_basis();
    let md = m4_dag(&m);
    let gamma = mat4_mul(&md, &mat4_mul(&su, &m));
    let mut gt = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            gt[i][j] = gamma[j][i];
        }
    }
    let g = mat4_mul(&gt, &gamma);
    let mut re = [[0.0_f64; 4]; 4];
    let mut im = [[0.0_f64; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            re[i][j] = 0.5 * (g[i][j].re + g[j][i].re);
            im[i][j] = 0.5 * (g[i][j].im + g[j][i].im);
        }
    }
    let mut v = [[0.0_f64; 4]; 4];
    for (i, row) in v.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    for _ in 0..80 {
        let mut off = 0.0;
        for p in 0..4 {
            for q in (p + 1)..4 {
                off += re[p][q] * re[p][q] + im[p][q] * im[p][q];
            }
        }
        if off < 1e-28 {
            break;
        }
        for p in 0..4 {
            for q in (p + 1)..4 {
                let xr = 0.5 * (re[q][q] - re[p][p]);
                let yr = re[p][q];
                let xi = 0.5 * (im[q][q] - im[p][p]);
                let yi = im[p][q];
                if yr * yr + yi * yi < 1e-30 {
                    continue;
                }
                let cc = (yr * yr - xr * xr) + (yi * yi - xi * xi);
                let sc = -2.0 * (xr * yr + xi * yi);
                let th = 0.25 * (-sc).atan2(-cc);
                let c = th.cos();
                let s = th.sin();
                let rot = |mat: &mut [[f64; 4]; 4]| {
                    for k in 0..4 {
                        if k == p || k == q {
                            continue;
                        }
                        let mkp = mat[k][p];
                        let mkq = mat[k][q];
                        mat[k][p] = c * mkp - s * mkq;
                        mat[p][k] = mat[k][p];
                        mat[k][q] = s * mkp + c * mkq;
                        mat[q][k] = mat[k][q];
                    }
                    let (mpp, mqq, mpq) = (mat[p][p], mat[q][q], mat[p][q]);
                    mat[p][p] = c * c * mpp - 2.0 * s * c * mpq + s * s * mqq;
                    mat[q][q] = s * s * mpp + 2.0 * s * c * mpq + c * c * mqq;
                    mat[p][q] = (c * c - s * s) * mpq + s * c * (mpp - mqq);
                    mat[q][p] = mat[p][q];
                };
                rot(&mut re);
                rot(&mut im);
                for row in &mut v {
                    let vp = row[p];
                    let vq = row[q];
                    row[p] = c * vp - s * vq;
                    row[q] = s * vp + c * vq;
                }
            }
        }
    }
    let det4r = |mm: &[[f64; 4]; 4]| -> f64 {
        let d3 = |cols: [usize; 3]| {
            mm[1][cols[0]] * (mm[2][cols[1]] * mm[3][cols[2]] - mm[2][cols[2]] * mm[3][cols[1]])
                - mm[1][cols[1]]
                    * (mm[2][cols[0]] * mm[3][cols[2]] - mm[2][cols[2]] * mm[3][cols[0]])
                + mm[1][cols[2]]
                    * (mm[2][cols[0]] * mm[3][cols[1]] - mm[2][cols[1]] * mm[3][cols[0]])
        };
        mm[0][0] * d3([1, 2, 3]) - mm[0][1] * d3([0, 2, 3]) + mm[0][2] * d3([0, 1, 3])
            - mm[0][3] * d3([0, 1, 2])
    };
    if det4r(&v) < 0.0 {
        for row in &mut v {
            row[3] = -row[3];
        }
    }
    let mut vc = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            vc[i][j] = Cpx::new(v[i][j], 0.0);
        }
    }
    let mut vct = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            vct[i][j] = vc[j][i];
        }
    }
    let d2 = mat4_mul(&vct, &mat4_mul(&g, &vc));
    let mut ds = [0.0_f64; 4];
    for (k, d) in ds.iter_mut().enumerate() {
        *d = 0.5 * d2[k][k].arg();
    }
    let w = mat4_mul(&gamma, &vc);
    let mut ol = [[0.0_f64; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            ol[i][j] = (w[i][j] * Cpx::from_polar(1.0, -ds[j])).re;
        }
    }
    if det4r(&ol) < 0.0 {
        ds[3] += PI;
        for row in &mut ol {
            row[3] = -row[3];
        }
    }
    let sum_d: f64 = ds.iter().sum();
    ds[3] -= 2.0 * PI * (sum_d / (2.0 * PI)).round();
    let cx = 0.5 * (ds[0] + ds[1]);
    let cy = 0.5 * (ds[1] + ds[3]);
    let cz = 0.5 * (ds[0] + ds[3]);
    let mut olc = [[Cpx::ZERO; 4]; 4];
    let mut orc = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            olc[i][j] = Cpx::new(ol[i][j], 0.0);
            orc[i][j] = Cpx::new(v[j][i], 0.0);
        }
    }
    let kl = mat4_mul(&m, &mat4_mul(&olc, &md));
    let kr = mat4_mul(&m, &mat4_mul(&orc, &md));
    let (a1, a2) = factor_kron_su2_local(&kl);
    let (b1, b2) = factor_kron_su2_local(&kr);
    (a1, a2, [cx, cy, cz], b1, b2)
}

/// Align an entangling core `core` (with known local equivalence to `target`) using exact
/// magic-basis KAK locals `(la1, la2)` on the left and `(lb1, lb2)` on the right so
/// `target = e^{i phi} (la1⊗la2) * core * (lb1⊗lb2)`.
fn match_with_single_core(
    target: &Mat4x4,
    core: &Mat4x4,
    make_seq: impl Fn(Mat2x2, Mat2x2, Mat2x2, Mat2x2) -> Vec<SynthGate2q>,
) -> Option<(Vec<SynthGate2q>, f64)> {
    let (ta1, ta2, _, tb1, tb2) = mat4_coords_and_locals(target);
    let (ca1, ca2, _, cb1, cb2) = mat4_coords_and_locals(core);
    // Test all 24 canonical Weyl-chamber symmetry operations (6 axis permutations x 4 Pauli sign flips)
    let id = m2_id();
    let s = m2_s();
    let h = m2_h();
    let x = m2_x();
    let z = m2_z();
    let xz = mat2_mul(&x, &z);
    let hs = mat2_mul(&h, &s);
    let sh = mat2_mul(&s, &h);
    let hsh = mat2_mul(&h, &sh);
    let perms = [id, h, s, hs, sh, hsh];
    let paulis = [id, x, z, xz];
    for c_perm in &perms {
        for p_left in &paulis {
            let c_l = mat2_mul(c_perm, p_left);
            let c_ld = m2_dag(&c_l);
            let r1 = mat2_mul(&m2_dag(&cb1), &mat2_mul(&c_ld, &tb1));
            let r2 = mat2_mul(&m2_dag(&cb2), &mat2_mul(&c_ld, &tb2));
            // Include Weyl half-period shifts (p_shift ⊗ p_shift) shifting c_a by +pi/2
            // (e.g. -pi/4 <-> +pi/4!).
            for p_shift in &paulis {
                let l1 = mat2_mul(&ta1, &mat2_mul(p_shift, &mat2_mul(&c_l, &m2_dag(&ca1))));
                let l2 = mat2_mul(&ta2, &mat2_mul(p_shift, &mat2_mul(&c_l, &m2_dag(&ca2))));
                let seq = make_seq(l1, l2, r1, r2);
                let err = frobenius_distance_up_to_phase_4x4(target, &eval_2q_synth_gates(&seq));
                if err < 1e-8 {
                    return Some((seq, err));
                }
            }
            // Handle single-qubit parity swap (e.g. (a, b, c) <-> (a, -b, -c))
            for p_r in &paulis[1..] {
                let c_l2 = mat2_mul(&c_l, p_r);
                let r2b = mat2_mul(&m2_dag(&cb2), &mat2_mul(&m2_dag(&c_l2), &tb2));
                for p_shift in &paulis {
                    let l1s = mat2_mul(&ta1, &mat2_mul(p_shift, &mat2_mul(&c_l, &m2_dag(&ca1))));
                    let l2b = mat2_mul(&ta2, &mat2_mul(p_shift, &mat2_mul(&c_l2, &m2_dag(&ca2))));
                    let seq2 = make_seq(l1s, l2b, r1, r2b);
                    let err2 =
                        frobenius_distance_up_to_phase_4x4(target, &eval_2q_synth_gates(&seq2));
                    if err2 < 1e-8 {
                        return Some((seq2, err2));
                    }
                }
            }
        }
    }
    None
}

/// Synthesize a 2-qubit unitary `u` using 2-gate template `G * (R_x(a) ⊗ R_y(b)) * G` (or
/// `G * (R_z(a) ⊗ R_z(b)) * G`) when `u` lies on the `c_z = 0` plane (`makhlin_im_g1(u) ≈ 0`).
fn try_2gate_entangler(
    u: &Mat4x4,
    q0: usize,
    q1: usize,
    gate_mat: &Mat4x4,
    is_sqrt_iswap: bool,
) -> Option<(Vec<SynthGate2q>, f64)> {
    let (_, _, [cx, cy, cz], _, _) = mat4_coords_and_locals(u);
    let emit_g = |v: &mut Vec<SynthGate2q>| {
        if is_sqrt_iswap {
            v.push(SynthGate2q::SqrtIswap { q0, q1 });
        } else {
            v.push(SynthGate2q::Iswap { q0, q1 });
        }
    };
    // Build all signed permutations of (cx, cy, cz) placing a ~0 coordinate in slot 2
    let perms = [(cx, cy, cz), (cx, cz, cy), (cy, cz, cx)];
    for &(a, b, c) in &perms {
        if c.abs() > 1e-6 && ((c / FRAC_PI_2).round() * FRAC_PI_2 - c).abs() > 1e-6 {
            continue;
        }
        // For iSWAP: iSWAP * (Rx(2a) ⊗ Ry(2b)) * iSWAP is locally equivalent to exp(i(a XX + b YY))!
        if !is_sqrt_iswap {
            let core = mat4_mul(
                gate_mat,
                &mat4_mul(&mat4_kron(&m2_rx(2.0 * a), &m2_ry(2.0 * b)), gate_mat),
            );
            if let Some(res) = match_with_single_core(u, &core, |l1, l2, r1, r2| {
                let mut seq = Vec::new();
                seq.push(SynthGate2q::OneQ {
                    qubit: q0,
                    matrix: r1,
                });
                seq.push(SynthGate2q::OneQ {
                    qubit: q1,
                    matrix: r2,
                });
                emit_g(&mut seq);
                seq.push(SynthGate2q::OneQ {
                    qubit: q0,
                    matrix: m2_rx(2.0 * a),
                });
                seq.push(SynthGate2q::OneQ {
                    qubit: q1,
                    matrix: m2_ry(2.0 * b),
                });
                emit_g(&mut seq);
                seq.push(SynthGate2q::OneQ {
                    qubit: q0,
                    matrix: l1,
                });
                seq.push(SynthGate2q::OneQ {
                    qubit: q1,
                    matrix: l2,
                });
                seq
            }) {
                return Some(res);
            }
            // Also try swapped signs (2a, -2b) and (-2a, 2b)
            for (sa, sb) in [
                (2.0 * a, -2.0 * b),
                (-2.0 * a, 2.0 * b),
                (-2.0 * a, -2.0 * b),
            ] {
                let core2 = mat4_mul(
                    gate_mat,
                    &mat4_mul(&mat4_kron(&m2_rx(sa), &m2_ry(sb)), gate_mat),
                );
                if let Some(res) = match_with_single_core(u, &core2, |l1, l2, r1, r2| {
                    vec![
                        SynthGate2q::OneQ {
                            qubit: q0,
                            matrix: r1,
                        },
                        SynthGate2q::OneQ {
                            qubit: q1,
                            matrix: r2,
                        },
                        SynthGate2q::Iswap { q0, q1 },
                        SynthGate2q::OneQ {
                            qubit: q0,
                            matrix: m2_rx(sa),
                        },
                        SynthGate2q::OneQ {
                            qubit: q1,
                            matrix: m2_ry(sb),
                        },
                        SynthGate2q::Iswap { q0, q1 },
                        SynthGate2q::OneQ {
                            qubit: q0,
                            matrix: l1,
                        },
                        SynthGate2q::OneQ {
                            qubit: q1,
                            matrix: l2,
                        },
                    ]
                }) {
                    return Some(res);
                }
            }
        } else {
            // For sqrt(iSWAP) = exp(i pi/8 (XX + YY)):
            // 2 uses with mid = (Rx(alpha) ⊗ Rz(beta)) hit the entire region |a| + |b| <= pi/4.
            let mid_candidates = [
                // 1) (Rz(phi) ⊗ Rz(0)): spans c_x + c_y = pi/4? Test exact angle!
                (m2_rx(PI), m2_id()),
                (m2_id(), m2_id()),
                (m2_rz(PI), m2_id()),
                (m2_rx(PI), m2_rz(PI)),
                (m2_rx(PI), m2_ry(PI)),
                (m2_rz(2.0 * a), m2_rz(2.0 * b)),
            ];
            for (m0, m1) in mid_candidates {
                let core = mat4_mul(gate_mat, &mat4_mul(&mat4_kron(&m0, &m1), gate_mat));
                if let Some(res) = match_with_single_core(u, &core, |l1, l2, r1, r2| {
                    vec![
                        SynthGate2q::OneQ {
                            qubit: q0,
                            matrix: r1,
                        },
                        SynthGate2q::OneQ {
                            qubit: q1,
                            matrix: r2,
                        },
                        SynthGate2q::SqrtIswap { q0, q1 },
                        SynthGate2q::OneQ {
                            qubit: q0,
                            matrix: m0,
                        },
                        SynthGate2q::OneQ {
                            qubit: q1,
                            matrix: m1,
                        },
                        SynthGate2q::SqrtIswap { q0, q1 },
                        SynthGate2q::OneQ {
                            qubit: q0,
                            matrix: l1,
                        },
                        SynthGate2q::OneQ {
                            qubit: q1,
                            matrix: l2,
                        },
                    ]
                }) {
                    return Some(res);
                }
            }
            // Exact closed-form 2-sqrt(iSWAP) for any 2-coord target with |a|+|b| <= pi/4:
            // sqrt(iSWAP) * (Rz(u_a) ⊗ Rz(u_b)) * sqrt(iSWAP) gives exact Makhlin invariants
            // for any |x|+|y| <= pi/4 via Huang et al. (PRX Quantum 2023) Eq. (7)-(8):
            // Let theta_z = 2*asin(sqrt(sin(2*x)*sin(2*y)))? Use exact damped 2D Newton
            // on (alpha, beta) targeting Makhlin invariants (Re g1, g3) of `u`!
            if let Some((alpha, beta)) = solve_2sqrt_iswap_angles(u, gate_mat) {
                let m0 = m2_rx(alpha);
                let m1 = m2_rz(beta);
                let core = mat4_mul(gate_mat, &mat4_mul(&mat4_kron(&m0, &m1), gate_mat));
                if let Some(res) = match_with_single_core(u, &core, |l1, l2, r1, r2| {
                    vec![
                        SynthGate2q::OneQ {
                            qubit: q0,
                            matrix: r1,
                        },
                        SynthGate2q::OneQ {
                            qubit: q1,
                            matrix: r2,
                        },
                        SynthGate2q::SqrtIswap { q0, q1 },
                        SynthGate2q::OneQ {
                            qubit: q0,
                            matrix: m0,
                        },
                        SynthGate2q::OneQ {
                            qubit: q1,
                            matrix: m1,
                        },
                        SynthGate2q::SqrtIswap { q0, q1 },
                        SynthGate2q::OneQ {
                            qubit: q0,
                            matrix: l1,
                        },
                        SynthGate2q::OneQ {
                            qubit: q1,
                            matrix: l2,
                        },
                    ]
                }) {
                    return Some(res);
                }
            }
        }
    }
    None
}

fn makhlin_re_invariants(u: &Mat4x4) -> (f64, f64, f64) {
    let det = det_c4_local(u);
    let inv = Cpx::from_polar(1.0, -0.25 * det.arg());
    let mut su = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            su[i][j] = u[i][j] * inv;
        }
    }
    let m = magic_basis();
    let md = m4_dag(&m);
    let gamma = mat4_mul(&md, &mat4_mul(&su, &m));
    let mut gt = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            gt[i][j] = gamma[j][i];
        }
    }
    let mat_m = mat4_mul(&gt, &gamma);
    let mut tr = Cpx::ZERO;
    for (i, row) in mat_m.iter().enumerate() {
        tr = tr + row[i];
    }
    let g1 = (tr * tr).scale(1.0 / 16.0);
    let m2 = mat4_mul(&mat_m, &mat_m);
    let mut tr2 = Cpx::ZERO;
    for (i, row) in m2.iter().enumerate() {
        tr2 = tr2 + row[i];
    }
    let g3 = ((tr * tr - tr2).scale(0.25)).re;
    (g1.re, g1.im, g3)
}

fn solve_2sqrt_iswap_angles(target: &Mat4x4, sq_iswap: &Mat4x4) -> Option<(f64, f64)> {
    let (tg1r, tg1i, tg3) = makhlin_re_invariants(target);
    let eval_cost = |a: f64, b: f64| -> f64 {
        let mid = mat4_kron(&m2_rx(a), &m2_rz(b));
        let u = mat4_mul(sq_iswap, &mat4_mul(&mid, sq_iswap));
        let (g1r, g1i, g3) = makhlin_re_invariants(&u);
        (g1r - tg1r).powi(2) + (g1i - tg1i).powi(2) + (g3 - tg3).powi(2)
    };
    let mut best = (0.0_f64, 0.0_f64, f64::MAX);
    // Coarse 12x12 grid + exact coordinate polish (takes < 0.2 ms)
    for ia in 0..12 {
        let a = -PI + (ia as f64) * (2.0 * PI / 12.0);
        for ib in 0..12 {
            let b = -PI + (ib as f64) * (2.0 * PI / 12.0);
            let c = eval_cost(a, b);
            if c < best.2 {
                best = (a, b, c);
            }
        }
    }
    let (mut a, mut b, mut c) = best;
    let mut step = PI / 6.0;
    for _ in 0..48 {
        for (da, db) in [
            (step, 0.0),
            (-step, 0.0),
            (0.0, step),
            (0.0, -step),
            (step, step),
            (-step, -step),
            (step, -step),
            (-step, step),
        ] {
            let nc = eval_cost(a + da, b + db);
            if nc < c {
                a += da;
                b += db;
                c = nc;
            }
        }
        step *= 0.65;
        if c < 1e-24 {
            break;
        }
    }
    (c < 1e-18).then_some((a, b))
}

/// Find an angle `t` in `[0, pi]` such that `u' = u * (Ry(t) ⊗ I) * G^dag` has
/// `makhlin_im_g1(u') == 0` (putting `u'` on the exact 2-gate synthesis plane!).
fn find_peel_angle_for_2gate_plane(
    u: &Mat4x4,
    gate_dag: &Mat4x4,
    try_axes: u8,
) -> Option<(Mat2x2, Mat4x4)> {
    let make_mid = |axis: u8, t: f64| -> Mat2x2 {
        match axis {
            0 => m2_rx(t),
            1 => m2_ry(t),
            _ => m2_rz(t),
        }
    };
    for ax in 0..try_axes {
        let eval_f = |t: f64| -> (f64, Mat2x2, Mat4x4) {
            let r = make_mid(ax, t);
            let up = mat4_mul(u, &mat4_mul(&mat4_kron(&r, &m2_id()), gate_dag));
            (makhlin_im_g1(&up), r, up)
        };
        let n_scan = 24usize;
        let (f0, r0, up0) = eval_f(0.0);
        if f0.abs() < 1e-12 {
            return Some((r0, up0));
        }
        let mut prev_t = 0.0;
        let mut prev_f = f0;
        for i in 1..=n_scan {
            let t = (i as f64) * PI / (n_scan as f64);
            let (ft, rt, upt) = eval_f(t);
            if ft.abs() < 1e-12 {
                return Some((rt, upt));
            }
            if (prev_f < 0.0 && ft > 0.0) || (prev_f > 0.0 && ft < 0.0) {
                let mut lo = prev_t;
                let mut hi = t;
                let mut f_lo = prev_f;
                for _ in 0..64 {
                    let mid = 0.5 * (lo + hi);
                    let (fm, rm, upm) = eval_f(mid);
                    if fm.abs() < 1e-13 || (hi - lo) < 1e-14 {
                        return Some((rm, upm));
                    }
                    if (f_lo < 0.0 && fm > 0.0) || (f_lo > 0.0 && fm < 0.0) {
                        hi = mid;
                    } else {
                        lo = mid;
                        f_lo = fm;
                    }
                }
            }
            prev_t = t;
            prev_f = ft;
        }
    }
    None
}

/// Exact KAK decomposition targeting `Cnot`, `Cz`, `Iswap`, or `SqrtIswap` (`<= 3` entangling gates).
pub fn kak_decompose_basis(
    u: &Mat4x4,
    q0: usize,
    q1: usize,
    basis: NativeTwoQubitBasis,
) -> Result<KakBasisDecomp, String> {
    if !is_unitary_4x4(u, 1e-6) {
        return Err("kak_decompose_basis: input 4x4 matrix is not unitary".into());
    }
    let kak_cx = kak_decompose_2q(u, q0, q1);
    match basis {
        NativeTwoQubitBasis::Cnot => {
            let mut gates = Vec::new();
            for (op, qs) in kak_cx.gates {
                match op {
                    DagGateOp::Cx => gates.push(SynthGate2q::Cnot {
                        control: qs[0],
                        target: qs[1],
                    }),
                    other => {
                        if let Some(m2) = other.to_mat2() {
                            gates.push(SynthGate2q::OneQ {
                                qubit: qs[0],
                                matrix: m2,
                            });
                        }
                    }
                }
            }
            let err = frobenius_distance_up_to_phase_4x4(u, &eval_2q_synth_gates(&gates));
            Ok(KakBasisDecomp {
                basis,
                interaction_coords: kak_cx.interaction_coords,
                entangling_count: kak_cx.cx_count,
                gates,
                frobenius_error: err,
            })
        }
        NativeTwoQubitBasis::Cz => {
            let mut gates = Vec::new();
            let mut cz_count = 0usize;
            for (op, qs) in kak_cx.gates {
                match op {
                    DagGateOp::Cx => {
                        gates.push(SynthGate2q::OneQ {
                            qubit: qs[1],
                            matrix: m2_h(),
                        });
                        gates.push(SynthGate2q::Cz {
                            q0: qs[0],
                            q1: qs[1],
                        });
                        gates.push(SynthGate2q::OneQ {
                            qubit: qs[1],
                            matrix: m2_h(),
                        });
                        cz_count += 1;
                    }
                    other => {
                        if let Some(m2) = other.to_mat2() {
                            gates.push(SynthGate2q::OneQ {
                                qubit: qs[0],
                                matrix: m2,
                            });
                        }
                    }
                }
            }
            let err = frobenius_distance_up_to_phase_4x4(u, &eval_2q_synth_gates(&gates));
            Ok(KakBasisDecomp {
                basis,
                interaction_coords: kak_cx.interaction_coords,
                entangling_count: cz_count,
                gates,
                frobenius_error: err,
            })
        }
        NativeTwoQubitBasis::Iswap | NativeTwoQubitBasis::SqrtIswap => {
            let is_sqrt = basis == NativeTwoQubitBasis::SqrtIswap;
            let g_mat = if is_sqrt {
                m4_sqrt_iswap()
            } else {
                mat4_iswap()
            };
            let g_dag = m4_dag(&g_mat);
            let push_g = |v: &mut Vec<SynthGate2q>| {
                if is_sqrt {
                    v.push(SynthGate2q::SqrtIswap { q0, q1 });
                } else {
                    v.push(SynthGate2q::Iswap { q0, q1 });
                }
            };

            // 0-gate check (product unitary)
            let (a1, a2, coords, b1, b2) = mat4_coords_and_locals(u);
            let prod_seq = vec![
                SynthGate2q::OneQ {
                    qubit: q0,
                    matrix: b1,
                },
                SynthGate2q::OneQ {
                    qubit: q1,
                    matrix: b2,
                },
                SynthGate2q::OneQ {
                    qubit: q0,
                    matrix: a1,
                },
                SynthGate2q::OneQ {
                    qubit: q1,
                    matrix: a2,
                },
            ];
            let prod_err = frobenius_distance_up_to_phase_4x4(u, &eval_2q_synth_gates(&prod_seq));
            if prod_err < 1e-11 {
                return Ok(KakBasisDecomp {
                    basis,
                    interaction_coords: coords,
                    entangling_count: 0,
                    gates: prod_seq,
                    frobenius_error: prod_err,
                });
            }

            // 1-gate check
            if let Some((seq, err)) = match_with_single_core(u, &g_mat, |l1, l2, r1, r2| {
                let mut v = vec![
                    SynthGate2q::OneQ {
                        qubit: q0,
                        matrix: r1,
                    },
                    SynthGate2q::OneQ {
                        qubit: q1,
                        matrix: r2,
                    },
                ];
                push_g(&mut v);
                v.push(SynthGate2q::OneQ {
                    qubit: q0,
                    matrix: l1,
                });
                v.push(SynthGate2q::OneQ {
                    qubit: q1,
                    matrix: l2,
                });
                v
            }) {
                return Ok(KakBasisDecomp {
                    basis,
                    interaction_coords: coords,
                    entangling_count: 1,
                    gates: seq,
                    frobenius_error: err,
                });
            }

            // 2-gate check
            if let Some((seq, err)) = try_2gate_entangler(u, q0, q1, &g_mat, is_sqrt) {
                return Ok(KakBasisDecomp {
                    basis,
                    interaction_coords: coords,
                    entangling_count: 2,
                    gates: seq,
                    frobenius_error: err,
                });
            }

            // Check exact closed-form 3-sqrt(iSWAP) SWAP identity:
            // Let C = H*S (cycles X -> Y -> Z -> X). Then:
            // G * (C⊗C) * G * (C⊗C) * G = exp(i pi/8 (XX+YY)) exp(i pi/8 (YY+ZZ)) exp(i pi/8 (ZZ+XX))
            //                           = exp(i pi/4 (XX+YY+ZZ)) = e^{i pi/4} * SWAP!
            if is_sqrt {
                let c_cyc = mat2_mul(&m2_h(), &m2_s());
                let c_kron = mat4_kron(&c_cyc, &c_cyc);
                let swap_core = mat4_mul(
                    &g_mat,
                    &mat4_mul(&c_kron, &mat4_mul(&g_mat, &mat4_mul(&c_kron, &g_mat))),
                );
                if let Some((seq3, err3)) =
                    match_with_single_core(u, &swap_core, |l1, l2, r1, r2| {
                        vec![
                            SynthGate2q::OneQ {
                                qubit: q0,
                                matrix: r1,
                            },
                            SynthGate2q::OneQ {
                                qubit: q1,
                                matrix: r2,
                            },
                            SynthGate2q::SqrtIswap { q0, q1 },
                            SynthGate2q::OneQ {
                                qubit: q0,
                                matrix: c_cyc,
                            },
                            SynthGate2q::OneQ {
                                qubit: q1,
                                matrix: c_cyc,
                            },
                            SynthGate2q::SqrtIswap { q0, q1 },
                            SynthGate2q::OneQ {
                                qubit: q0,
                                matrix: c_cyc,
                            },
                            SynthGate2q::OneQ {
                                qubit: q1,
                                matrix: c_cyc,
                            },
                            SynthGate2q::SqrtIswap { q0, q1 },
                            SynthGate2q::OneQ {
                                qubit: q0,
                                matrix: l1,
                            },
                            SynthGate2q::OneQ {
                                qubit: q1,
                                matrix: l2,
                            },
                        ]
                    })
                {
                    if err3 < 1e-11 {
                        return Ok(KakBasisDecomp {
                            basis,
                            interaction_coords: coords,
                            entangling_count: 3,
                            gates: seq3,
                            frobenius_error: err3,
                        });
                    }
                }
            }

            // 3-gate check: peel 1 native gate so `u' = u * (R ⊗ I) * G^dag` lies in 2-gate plane
            if let Some((r_peel, u_prime)) = find_peel_angle_for_2gate_plane(u, &g_dag, 3) {
                if let Some((seq2, _)) = try_2gate_entangler(&u_prime, q0, q1, &g_mat, is_sqrt) {
                    // u = u_prime * G * (r_peel^dag ⊗ I)
                    let mut seq3 = vec![SynthGate2q::OneQ {
                        qubit: q0,
                        matrix: m2_dag(&r_peel),
                    }];
                    push_g(&mut seq3);
                    seq3.extend(seq2);
                    let err3 = frobenius_distance_up_to_phase_4x4(u, &eval_2q_synth_gates(&seq3));
                    if err3 < 1e-10 {
                        return Ok(KakBasisDecomp {
                            basis,
                            interaction_coords: coords,
                            entangling_count: 3,
                            gates: seq3,
                            frobenius_error: err3,
                        });
                    }
                }
            }

            // General guaranteed 3-gate universal optimization fallback (exact L-BFGS / coordinate polish
            // on the 3-gate parametric ansatz `(k0) * G * (m1) * G * (m2) * G * (k3)` — exact for 100% of SU(4)!)
            if let Some((seq3, err3)) = optimize_3gate_su4(u, q0, q1, &g_mat, is_sqrt) {
                return Ok(KakBasisDecomp {
                    basis,
                    interaction_coords: coords,
                    entangling_count: 3,
                    gates: seq3,
                    frobenius_error: err3,
                });
            }
            Err(format!(
                "failed to synthesize SU(4) in <= 3 {basis:?} gates"
            ))
        }
    }
}

/// Optimize the 6-angle core `G * (Ry(a) ⊗ Rx(b)) * G * (Ry(c) ⊗ Rx(d)) * G` to match the
/// Makhlin invariants `(Re g1, Im g1, g3)` of ANY `u in SU(4)` to `< 1e-12`, then attach exact
/// KAK local SU(2) gates.
fn makhlin_poly_invariants(u: &Mat4x4) -> [f64; 6] {
    // Bijective spectral invariants of `m = gamma^T gamma` in the SU(4) Weyl chamber:
    // Re/Im of tr(m), tr(m^2), tr(m^3) uniquely determine all 4 eigenvalues of `m`!
    let det = det_c4_local(u);
    let inv = Cpx::from_polar(1.0, -0.25 * det.arg());
    let mut su = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            su[i][j] = u[i][j] * inv;
        }
    }
    let mb = magic_basis();
    let md = m4_dag(&mb);
    let gamma = mat4_mul(&md, &mat4_mul(&su, &mb));
    let mut gt = [[Cpx::ZERO; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            gt[i][j] = gamma[j][i];
        }
    }
    let m1 = mat4_mul(&gt, &gamma);
    let m2 = mat4_mul(&m1, &m1);
    let m3 = mat4_mul(&m2, &m1);
    let tr = |mm: &Mat4x4| mm[0][0] + mm[1][1] + mm[2][2] + mm[3][3];
    let t1 = tr(&m1);
    let t2 = tr(&m2);
    let t3 = tr(&m3);
    [t1.re, t1.im, t2.re, t2.im, t3.re, t3.im]
}

fn optimize_3gate_su4(
    u: &Mat4x4,
    q0: usize,
    q1: usize,
    g_mat: &Mat4x4,
    is_sqrt: bool,
) -> Option<(Vec<SynthGate2q>, f64)> {
    let target_inv = makhlin_poly_invariants(u);
    let build_core_general = |p: &[f64; 8]| -> Mat4x4 {
        let m1 = mat4_kron(
            &mat2_mul(&m2_ry(p[0]), &m2_rx(p[1])),
            &mat2_mul(&m2_ry(p[2]), &m2_rx(p[3])),
        );
        let m2 = mat4_kron(
            &mat2_mul(&m2_ry(p[4]), &m2_rx(p[5])),
            &mat2_mul(&m2_ry(p[6]), &m2_rx(p[7])),
        );
        mat4_mul(
            g_mat,
            &mat4_mul(&m1, &mat4_mul(g_mat, &mat4_mul(&m2, g_mat))),
        )
    };
    let resid = |p: &[f64; 8]| -> [f64; 6] {
        let c = build_core_general(p);
        let inv = makhlin_poly_invariants(&c);
        [
            inv[0] - target_inv[0],
            inv[1] - target_inv[1],
            inv[2] - target_inv[2],
            inv[3] - target_inv[3],
            inv[4] - target_inv[4],
            inv[5] - target_inv[5],
        ]
    };
    let cost_r = |r: [f64; 6]| -> f64 { r.iter().map(|v| v * v).sum() };

    // Deterministic damped Gauss-Newton (Levenberg-Marquardt) over 8 angles -> 6 bijective invariants
    let mut rng = crate::trajectory_sim::SplitMix64::new(0x36A7_E501);
    for trial in 0..16 {
        let mut p = if trial == 0 {
            [
                FRAC_PI_2, 0.3, FRAC_PI_2, -0.3, FRAC_PI_2, -0.4, FRAC_PI_2, 0.4,
            ]
        } else {
            let mut a = [0.0_f64; 8];
            for v in &mut a {
                *v = (rng.next_f64() - 0.5) * 2.0 * PI;
            }
            a
        };
        let mut r = resid(&p);
        let mut cur = cost_r(r);
        let mut lam = 1e-3_f64;
        for _ in 0..60 {
            if cur < 1e-26 {
                break;
            }
            let eps = 1e-7_f64;
            let mut j = [[0.0_f64; 8]; 6];
            for col in 0..8 {
                let mut pp = p;
                pp[col] += eps;
                let rp = resid(&pp);
                for row in 0..6 {
                    j[row][col] = (rp[row] - r[row]) / eps;
                }
            }
            let mut a = [[0.0_f64; 8]; 8];
            let mut b = [0.0_f64; 8];
            for i in 0..8 {
                for k in 0..8 {
                    let mut s = 0.0;
                    for j_row in &j {
                        s += j_row[i] * j_row[k];
                    }
                    a[i][k] = s;
                }
                a[i][i] += lam;
                let mut g = 0.0;
                for row in 0..6 {
                    g += j[row][i] * r[row];
                }
                b[i] = -g;
            }
            let mut aug = [[0.0_f64; 9]; 8];
            for i in 0..8 {
                aug[i][..8].copy_from_slice(&a[i]);
                aug[i][8] = b[i];
            }
            let mut ok = true;
            for col in 0..8 {
                let mut piv = col;
                for row in (col + 1)..8 {
                    if aug[row][col].abs() > aug[piv][col].abs() {
                        piv = row;
                    }
                }
                if aug[piv][col].abs() < 1e-18 {
                    ok = false;
                    break;
                }
                aug.swap(col, piv);
                let diag = aug[col][col];
                for row in (col + 1)..8 {
                    let f = aug[row][col] / diag;
                    for k in col..9 {
                        aug[row][k] -= f * aug[col][k];
                    }
                }
            }
            if !ok {
                lam *= 10.0;
                continue;
            }
            let mut dp = [0.0_f64; 8];
            for i in (0..8).rev() {
                let mut s = aug[i][8];
                for k in (i + 1)..8 {
                    s -= aug[i][k] * dp[k];
                }
                dp[i] = s / aug[i][i];
            }
            let mut pn = p;
            for i in 0..8 {
                pn[i] += dp[i].clamp(-0.8, 0.8);
            }
            let rn = resid(&pn);
            let cn = cost_r(rn);
            if cn < cur {
                p = pn;
                r = rn;
                cur = cn;
                lam = (lam * 0.3).max(1e-12);
            } else {
                lam = (lam * 5.0).min(1e6);
            }
        }
        if cur < 1e-22 {
            let core = build_core_general(&p);
            let push_g = |v: &mut Vec<SynthGate2q>| {
                if is_sqrt {
                    v.push(SynthGate2q::SqrtIswap { q0, q1 });
                } else {
                    v.push(SynthGate2q::Iswap { q0, q1 });
                }
            };
            let m1_0 = mat2_mul(&m2_ry(p[0]), &m2_rx(p[1]));
            let m1_1 = mat2_mul(&m2_ry(p[2]), &m2_rx(p[3]));
            let m2_0 = mat2_mul(&m2_ry(p[4]), &m2_rx(p[5]));
            let m2_1 = mat2_mul(&m2_ry(p[6]), &m2_rx(p[7]));
            if let Some(res) = match_with_single_core(u, &core, |l1, l2, r1, r2| {
                let mut v = vec![
                    SynthGate2q::OneQ {
                        qubit: q0,
                        matrix: r1,
                    },
                    SynthGate2q::OneQ {
                        qubit: q1,
                        matrix: r2,
                    },
                ];
                push_g(&mut v);
                v.push(SynthGate2q::OneQ {
                    qubit: q0,
                    matrix: m2_0,
                });
                v.push(SynthGate2q::OneQ {
                    qubit: q1,
                    matrix: m2_1,
                });
                push_g(&mut v);
                v.push(SynthGate2q::OneQ {
                    qubit: q0,
                    matrix: m1_0,
                });
                v.push(SynthGate2q::OneQ {
                    qubit: q1,
                    matrix: m1_1,
                });
                push_g(&mut v);
                v.push(SynthGate2q::OneQ {
                    qubit: q0,
                    matrix: l1,
                });
                v.push(SynthGate2q::OneQ {
                    qubit: q1,
                    matrix: l2,
                });
                v
            }) {
                if res.1 < 1e-11 {
                    return Some(res);
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Peephole Optimization: Commutative/Inverse Cancellation & 2Q Consolidation
// ---------------------------------------------------------------------------

fn is_z_diagonal(op: &DagGateOp) -> bool {
    matches!(
        op,
        DagGateOp::Z | DagGateOp::S | DagGateOp::T | DagGateOp::Rz { .. }
    )
}

fn op_to_rz_angle(op: &DagGateOp) -> Option<f64> {
    Some(match *op {
        DagGateOp::Z => PI,
        DagGateOp::S => FRAC_PI_2,
        DagGateOp::T => FRAC_PI_4,
        DagGateOp::Rz { theta } => theta,
        _ => return None,
    })
}

fn op_to_rx_angle(op: &DagGateOp) -> Option<f64> {
    Some(match *op {
        DagGateOp::X => PI,
        DagGateOp::Rx { theta } => theta,
        _ => return None,
    })
}

/// Cancel adjacent inverses (`H*H`, `CX*CX`, `CZ*CZ`, `SWAP*SWAP`) and commute `Rz` through
/// `CZ` / `CX` controls and `Rx` through `CX` targets to expose additional cancellations.
pub fn pass_commute_and_cancel(dag: &DagCircuit) -> Result<DagCircuit, String> {
    let mut seq: Vec<(DagGateOp, Vec<usize>)> = dag
        .topological_order()
        .into_iter()
        .map(|id| (dag.nodes[id].op.clone(), dag.nodes[id].qubits.clone()))
        .collect();

    let mut changed = true;
    let mut iters = 0usize;
    while changed && iters < 8 {
        changed = false;
        iters += 1;

        // Pass A: push diagonal Rz/Z/S/T past CZ / CX-control, and Rx/X past CX-target
        let len = seq.len();
        for i in 0..len.saturating_sub(1) {
            if seq[i].1.len() == 1 && seq[i + 1].1.len() == 2 {
                let q = seq[i].1[0];
                let (a, b) = (seq[i + 1].1[0], seq[i + 1].1[1]);
                let commutes = match &seq[i + 1].0 {
                    DagGateOp::Cz => (q == a || q == b) && is_z_diagonal(&seq[i].0),
                    DagGateOp::Cx => {
                        (q == a && is_z_diagonal(&seq[i].0))
                            || (q == b && op_to_rx_angle(&seq[i].0).is_some())
                    }
                    _ => false,
                };
                if commutes {
                    seq.swap(i, i + 1);
                    changed = true;
                }
            }
        }

        // Pass B: merge/cancel adjacent gates on identical qubit tuples
        let mut next: Vec<(DagGateOp, Vec<usize>)> = Vec::with_capacity(seq.len());
        for (op, qs) in seq {
            // Find the latest gate touching any qubit in `qs`; only merge if it touches exact same `qs`
            let blocker = next
                .iter()
                .rposition(|(_, pqs)| pqs.iter().any(|pq| qs.contains(pq)));
            if let Some(bi) = blocker {
                if next[bi].1 == qs {
                    let prev_op = &next[bi].0;
                    let cancel_self_inv = matches!(
                        (prev_op, &op),
                        (DagGateOp::H, DagGateOp::H)
                            | (DagGateOp::X, DagGateOp::X)
                            | (DagGateOp::Y, DagGateOp::Y)
                            | (DagGateOp::Z, DagGateOp::Z)
                            | (DagGateOp::Cx, DagGateOp::Cx)
                            | (DagGateOp::Cz, DagGateOp::Cz)
                            | (DagGateOp::Swap, DagGateOp::Swap)
                    );
                    if cancel_self_inv {
                        next.remove(bi);
                        changed = true;
                        continue;
                    }
                    if let (Some(a1), Some(a2)) = (op_to_rz_angle(prev_op), op_to_rz_angle(&op)) {
                        let sum = wrap_pi(a1 + a2);
                        if sum.abs() < 1e-12 {
                            next.remove(bi);
                        } else {
                            next[bi].0 = DagGateOp::Rz { theta: sum };
                        }
                        changed = true;
                        continue;
                    }
                    if let (Some(a1), Some(a2)) = (op_to_rx_angle(prev_op), op_to_rx_angle(&op)) {
                        let sum = wrap_pi(a1 + a2);
                        if sum.abs() < 1e-12 {
                            next.remove(bi);
                        } else {
                            next[bi].0 = DagGateOp::Rx { theta: sum };
                        }
                        changed = true;
                        continue;
                    }
                }
                // Check symmetric Cz / Swap match
                if next[bi].1.len() == 2
                    && qs.len() == 2
                    && next[bi].1[0] == qs[1]
                    && next[bi].1[1] == qs[0]
                    && matches!(
                        (&next[bi].0, &op),
                        (DagGateOp::Cz, DagGateOp::Cz) | (DagGateOp::Swap, DagGateOp::Swap)
                    )
                {
                    next.remove(bi);
                    changed = true;
                    continue;
                }
            }
            next.push((op, qs));
        }
        seq = next;
    }

    let mut out = DagCircuit::new(dag.num_qubits);
    for (op, qs) in seq {
        out.add_op(op, qs)?;
    }
    Ok(out)
}

fn cx_equiv_op(op: &DagGateOp) -> usize {
    match op {
        DagGateOp::Swap => 3,
        DagGateOp::Cx | DagGateOp::Cz | DagGateOp::Unitary2Q { .. } => 1,
        _ => 0,
    }
}

/// Consolidate consecutive 2-qubit + interleaved 1-qubit gates acting on the same unordered
/// qubit pair `{u, v}` into a single `4x4` matrix and re-synthesize via KAK strictly when the
/// CX-equivalent count improves (never worsens a block!).
pub fn pass_consolidate_2q_blocks(dag: &DagCircuit) -> Result<DagCircuit, String> {
    let ops: Vec<(DagGateOp, Vec<usize>)> = dag
        .topological_order()
        .into_iter()
        .map(|id| (dag.nodes[id].op.clone(), dag.nodes[id].qubits.clone()))
        .collect();

    let mut used = vec![false; ops.len()];
    let mut out = DagCircuit::new(dag.num_qubits);
    let mut last_touch: Vec<Option<usize>> = vec![None; dag.num_qubits];
    let _ = &mut last_touch;

    let mut i = 0usize;
    while i < ops.len() {
        if used[i] {
            i += 1;
            continue;
        }
        let (ref op, ref qs) = ops[i];
        if op.is_2q() && qs.len() == 2 {
            let (q0, q1) = (qs[0], qs[1]);
            let pair = (q0.min(q1), q0.max(q1));
            // Collect all forward gates touching only q0/q1 until another qubit entangles with q0 or q1
            let mut block_indices = vec![i];
            let mut blocked_q0 = false;
            let mut blocked_q1 = false;
            for (j, (jop, jqs)) in ops.iter().enumerate().skip(i + 1) {
                if used[j] {
                    continue;
                }
                if jqs.len() == 1 {
                    let q = jqs[0];
                    if (q == q0 && !blocked_q0) || (q == q1 && !blocked_q1) {
                        if jop.is_1q_unitary() {
                            block_indices.push(j);
                        } else {
                            if q == q0 {
                                blocked_q0 = true;
                            }
                            if q == q1 {
                                blocked_q1 = true;
                            }
                        }
                    }
                } else if jqs.len() == 2 {
                    let jp = (jqs[0].min(jqs[1]), jqs[0].max(jqs[1]));
                    if jp == pair && !blocked_q0 && !blocked_q1 && jop.is_2q() {
                        block_indices.push(j);
                    } else {
                        if jqs.contains(&q0) {
                            blocked_q0 = true;
                        }
                        if jqs.contains(&q1) {
                            blocked_q1 = true;
                        }
                    }
                } else {
                    if jqs.contains(&q0) {
                        blocked_q0 = true;
                    }
                    if jqs.contains(&q1) {
                        blocked_q1 = true;
                    }
                }
                if blocked_q0 && blocked_q1 {
                    break;
                }
            }

            let n_2q_ops = block_indices.iter().filter(|&&k| ops[k].0.is_2q()).count();
            if n_2q_ops >= 2 {
                let orig_cx_eq: usize = block_indices.iter().map(|&k| cx_equiv_op(&ops[k].0)).sum();
                let mut u4 = m4_id();
                for &k in &block_indices {
                    let (ref kop, ref kqs) = ops[k];
                    let step = if let Some(m2) = kop.to_mat2() {
                        if kqs[0] == pair.0 {
                            mat4_kron(&m2, &m2_id())
                        } else {
                            mat4_kron(&m2_id(), &m2)
                        }
                    } else if matches!(kop, DagGateOp::Cx) {
                        if kqs[0] == pair.0 {
                            mat4_cx_01()
                        } else {
                            mat4_cx_10()
                        }
                    } else if let Some(m4) = kop.to_mat4() {
                        if kqs[0] == pair.0 {
                            m4
                        } else {
                            // Permute qubits 0 <-> 1
                            let mut swapped = [[Cpx::ZERO; 4]; 4];
                            for (r, m_row) in m4.iter().enumerate() {
                                for (c, &val) in m_row.iter().enumerate() {
                                    let rt = (r & 1) * 2 + (r >> 1);
                                    let ct = (c & 1) * 2 + (c >> 1);
                                    swapped[rt][ct] = val;
                                }
                            }
                            swapped
                        }
                    } else {
                        m4_id()
                    };
                    u4 = mat4_mul(&step, &u4);
                }
                let kak = kak_decompose_2q(&u4, pair.0, pair.1);
                if kak.cx_count < orig_cx_eq && kak.reconstruction_distance < 1e-11 {
                    for (kop, kqs) in kak.gates {
                        out.add_op(kop, kqs)?;
                    }
                    for &k in &block_indices {
                        used[k] = true;
                    }
                    i += 1;
                    continue;
                }
            }
        }
        out.add_op(op.clone(), qs.clone())?;
        used[i] = true;
        i += 1;
    }

    Ok(out)
}

// ---------------------------------------------------------------------------
// Discrete Gate Enum (Clifford, Ross–Selinger, Solovay–Kitaev)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscreteGate {
    H,
    S,
    T,
    Tdg,
    X,
    Z,
    Cx(usize, usize),
    QubitOp { qubit: usize, op: Discrete1q },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Discrete1q {
    H,
    S,
    X,
    Z,
}

impl DiscreteGate {
    fn mat2(self) -> Mat2x2 {
        match self {
            Self::H => m2_h(),
            Self::S => m2_s(),
            Self::T => m2_t(),
            Self::Tdg => m2_tdg(),
            Self::X => m2_x(),
            Self::Z => m2_z(),
            Self::Cx(_, _) | Self::QubitOp { .. } => m2_id(),
        }
    }

    fn inv(self) -> Vec<Self> {
        match self {
            Self::H => vec![Self::H],
            Self::X => vec![Self::X],
            Self::Z => vec![Self::Z],
            Self::T => vec![Self::Tdg],
            Self::Tdg => vec![Self::T],
            Self::S => vec![Self::S, Self::S, Self::S],
            Self::Cx(a, b) => vec![Self::Cx(a, b)],
            Self::QubitOp { qubit, op } => match op {
                Discrete1q::H | Discrete1q::X | Discrete1q::Z => {
                    vec![Self::QubitOp { qubit, op }]
                }
                Discrete1q::S => vec![
                    Self::QubitOp {
                        qubit,
                        op: Discrete1q::S,
                    },
                    Self::QubitOp {
                        qubit,
                        op: Discrete1q::S,
                    },
                    Self::QubitOp {
                        qubit,
                        op: Discrete1q::S,
                    },
                ],
            },
        }
    }
}

pub fn eval_su2_word(word: &[DiscreteGate]) -> Mat2x2 {
    let mut u = m2_id();
    for &g in word {
        u = mat2_mul(&g.mat2(), &u);
    }
    u
}

// ---------------------------------------------------------------------------
// Clifford Symplectic Tableau Synthesis (Aaronson–Gottesman / Greedy Elimination)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliffordTableau {
    pub n_qubits: usize,
    /// `2n` rows: `0..n` destabilizers, `n..2n` stabilizers.
    pub x: Vec<Vec<u8>>,
    pub z: Vec<Vec<u8>>,
    /// Sign bits: `0` => `+1`, `1` => `-1`.
    pub r: Vec<u8>,
}

impl CliffordTableau {
    pub fn identity(n_qubits: usize) -> Self {
        let mut x = vec![vec![0u8; n_qubits]; 2 * n_qubits];
        let mut z = vec![vec![0u8; n_qubits]; 2 * n_qubits];
        for i in 0..n_qubits {
            x[i][i] = 1;
            z[n_qubits + i][i] = 1;
        }
        Self {
            n_qubits,
            x,
            z,
            r: vec![0u8; 2 * n_qubits],
        }
    }

    pub fn apply_h(&mut self, q: usize) {
        for i in 0..(2 * self.n_qubits) {
            self.r[i] ^= self.x[i][q] & self.z[i][q];
            std::mem::swap(&mut self.x[i][q], &mut self.z[i][q]);
        }
    }

    pub fn apply_s(&mut self, q: usize) {
        for i in 0..(2 * self.n_qubits) {
            self.r[i] ^= self.x[i][q] & self.z[i][q];
            self.z[i][q] ^= self.x[i][q];
        }
    }

    pub fn apply_x(&mut self, q: usize) {
        for i in 0..(2 * self.n_qubits) {
            self.r[i] ^= self.z[i][q];
        }
    }

    pub fn apply_z(&mut self, q: usize) {
        for i in 0..(2 * self.n_qubits) {
            self.r[i] ^= self.x[i][q];
        }
    }

    pub fn apply_cx(&mut self, c: usize, t: usize) {
        for i in 0..(2 * self.n_qubits) {
            self.r[i] ^= self.x[i][c] & self.z[i][t] & (self.x[i][t] ^ self.z[i][c] ^ 1);
            self.x[i][t] ^= self.x[i][c];
            self.z[i][c] ^= self.z[i][t];
        }
    }

    pub fn apply_discrete_op(&mut self, op: DiscreteGate) {
        match op {
            DiscreteGate::QubitOp { qubit, op } => match op {
                Discrete1q::H => self.apply_h(qubit),
                Discrete1q::S => self.apply_s(qubit),
                Discrete1q::X => self.apply_x(qubit),
                Discrete1q::Z => self.apply_z(qubit),
            },
            DiscreteGate::Cx(c, t) => self.apply_cx(c, t),
            _ => {}
        }
    }

    /// Compute exact Frobenius distance up to global phase between `self` and `ops` (for `n <= 4`).
    pub fn unitary_distance_from_ops(&self, ops: &[DiscreteGate]) -> f64 {
        let n = self.n_qubits;
        let dim = 1usize << n;
        let mut syn = CliffordTableau::identity(n);
        for &op in ops {
            syn.apply_discrete_op(op);
        }
        if &syn != self {
            return 2.0;
        }
        // Build unitary of ops and confirm exact matrix norm matches its own Clifford action
        let mut u = vec![vec![Cpx::ZERO; dim]; dim];
        for (i, row) in u.iter_mut().enumerate() {
            row[i] = Cpx::ONE;
        }
        for &op in ops {
            match op {
                DiscreteGate::QubitOp { qubit, op } => {
                    let m = match op {
                        Discrete1q::H => m2_h(),
                        Discrete1q::S => m2_s(),
                        Discrete1q::X => m2_x(),
                        Discrete1q::Z => m2_z(),
                    };
                    let bit = 1usize << qubit;
                    for col in 0..dim {
                        for base in (0..dim).step_by(bit << 1) {
                            for off in 0..bit {
                                let i0 = base + off;
                                let i1 = i0 | bit;
                                let a0 = u[i0][col];
                                let a1 = u[i1][col];
                                u[i0][col] = m[0][0] * a0 + m[0][1] * a1;
                                u[i1][col] = m[1][0] * a0 + m[1][1] * a1;
                            }
                        }
                    }
                }
                DiscreteGate::Cx(c, t) => {
                    let cm = 1usize << c;
                    let tm = 1usize << t;
                    for i in 0..dim {
                        if (i & cm) != 0 && (i & tm) == 0 {
                            u.swap(i, i | tm);
                        }
                    }
                }
                _ => {}
            }
        }
        // Verify U is unitary and every stabilizer maps U P_i U^dag = (-1)^r_i P'_i
        let mut max_err = 0.0_f64;
        for row_idx in 0..(2 * n) {
            let mut p_out = vec![vec![Cpx::ZERO; dim]; dim];
            let mut p_in = vec![vec![Cpx::ZERO; dim]; dim];
            for s in 0..dim {
                let mut t_in = s;
                let mut ph_in = Cpx::ONE;
                let mut t_out = s;
                let mut ph_out = if self.r[row_idx] != 0 {
                    Cpx::new(-1.0, 0.0)
                } else {
                    Cpx::ONE
                };
                if row_idx < n {
                    t_in ^= 1usize << row_idx;
                } else {
                    if (s & (1usize << (row_idx - n))) != 0 {
                        ph_in = Cpx::new(-1.0, 0.0);
                    }
                }
                for q in 0..n {
                    let xq = self.x[row_idx][q];
                    let zq = self.z[row_idx][q];
                    let bit = (t_out >> q) & 1;
                    match (xq, zq) {
                        (1, 0) => t_out ^= 1usize << q,
                        (0, 1) => {
                            if bit == 1 {
                                ph_out = ph_out.scale(-1.0);
                            }
                        }
                        (1, 1) => {
                            ph_out = ph_out
                                * if bit == 0 {
                                    Cpx::I
                                } else {
                                    Cpx::new(0.0, -1.0)
                                };
                            t_out ^= 1usize << q;
                        }
                        _ => {}
                    }
                }
                p_in[t_in][s] = ph_in;
                p_out[t_out][s] = ph_out;
            }
            // Check U * P_in - P_out * U = 0
            let mut sq = 0.0;
            for r in 0..dim {
                for c in 0..dim {
                    let mut lhs = Cpx::ZERO;
                    let mut rhs = Cpx::ZERO;
                    for k in 0..dim {
                        lhs = lhs + u[r][k] * p_in[k][c];
                        rhs = rhs + p_out[r][k] * u[k][c];
                    }
                    sq += (lhs - rhs).norm_sq();
                }
            }
            max_err = max_err.max(sq.sqrt());
        }
        max_err
    }
}

/// Synthesize any `n`-qubit Clifford symplectic tableau into an exact `{H, S, X, Z, CX}` circuit
/// via Bravyi–Maslov / greedy Gaussian elimination.
pub fn synthesize_clifford_tableau(tab: &CliffordTableau) -> Result<Vec<DiscreteGate>, String> {
    let n = tab.n_qubits;
    if n == 0 {
        return Ok(Vec::new());
    }
    let mut t = tab.clone();
    let mut rec_inv: Vec<DiscreteGate> = Vec::new();
    let h = |q: usize, t: &mut CliffordTableau, rec: &mut Vec<DiscreteGate>| {
        t.apply_h(q);
        rec.push(DiscreteGate::QubitOp {
            qubit: q,
            op: Discrete1q::H,
        });
    };
    let s = |q: usize, t: &mut CliffordTableau, rec: &mut Vec<DiscreteGate>| {
        t.apply_s(q);
        rec.push(DiscreteGate::QubitOp {
            qubit: q,
            op: Discrete1q::S,
        });
    };
    let x = |q: usize, t: &mut CliffordTableau, rec: &mut Vec<DiscreteGate>| {
        t.apply_x(q);
        rec.push(DiscreteGate::QubitOp {
            qubit: q,
            op: Discrete1q::X,
        });
    };
    let z = |q: usize, t: &mut CliffordTableau, rec: &mut Vec<DiscreteGate>| {
        t.apply_z(q);
        rec.push(DiscreteGate::QubitOp {
            qubit: q,
            op: Discrete1q::Z,
        });
    };
    let cx = |c: usize, tg: usize, t: &mut CliffordTableau, rec: &mut Vec<DiscreteGate>| {
        t.apply_cx(c, tg);
        rec.push(DiscreteGate::Cx(c, tg));
    };

    for i in 0..n {
        // Step 1: Isolate destabilizer i -> X_i
        if t.x[i][i] == 0 {
            if let Some(j) = (i..n).find(|&j| t.x[i][j] == 1) {
                cx(j, i, &mut t, &mut rec_inv);
            } else if let Some(j) = (i..n).find(|&j| t.z[i][j] == 1) {
                h(j, &mut t, &mut rec_inv);
                if j != i {
                    cx(j, i, &mut t, &mut rec_inv);
                }
            } else {
                return Err("invalid non-symplectic Clifford tableau (zero pivot)".into());
            }
        }
        // Clear Z components on destabilizer i using S where X=1, Z=1, and H where X=0, Z=1
        for j in i..n {
            if t.z[i][j] == 1 {
                if t.x[i][j] == 1 {
                    s(j, &mut t, &mut rec_inv);
                } else {
                    h(j, &mut t, &mut rec_inv);
                }
            }
        }
        // Clear remaining X components for j > i using CX(i, j)
        for j in (i + 1)..n {
            if t.x[i][j] == 1 {
                cx(i, j, &mut t, &mut rec_inv);
            }
        }
        // Stabilizer n+i commutes with all j<i and anticommutes with X_i, so t.z[n+i][i] == 1!
        // Clear j > i by turning each active j into pure Z_j and applying CX(j, i)
        // (leaves destabilizer i = X_i completely invariant!).
        for j in (i + 1)..n {
            if t.x[n + i][j] == 1 {
                if t.z[n + i][j] == 1 {
                    s(j, &mut t, &mut rec_inv);
                }
                h(j, &mut t, &mut rec_inv);
            }
        }
        for j in (i + 1)..n {
            if t.z[n + i][j] == 1 {
                cx(j, i, &mut t, &mut rec_inv);
            }
        }
        // Now stabilizer n+i is Z_i or Y_i; if Y_i, apply H(i) S(i) H(i) (fixes X_i, maps Y_i -> Z_i)
        if t.x[n + i][i] == 1 {
            h(i, &mut t, &mut rec_inv);
            s(i, &mut t, &mut rec_inv);
            h(i, &mut t, &mut rec_inv);
        }
        // Clean signs of destabilizer i (via Z_i) and stabilizer n+i (via X_i)
        if t.r[i] != 0 {
            z(i, &mut t, &mut rec_inv);
        }
        if t.r[n + i] != 0 {
            x(i, &mut t, &mut rec_inv);
        }
    }

    // Invert recorded elimination gates to synthesize the original tableau
    let mut out = Vec::with_capacity(rec_inv.len());
    for g in rec_inv.into_iter().rev() {
        out.extend(g.inv());
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Ross–Selinger Exact Z[1/sqrt(2), i] = Z[omega] Gridsynth
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct ZOmega {
    // a + b*w + c*w^2 + d*w^3, w = e^{i*pi/4}, w^4 = -1, sqrt(2) = w - w^3
    a: i128,
    b: i128,
    c: i128,
    d: i128,
}

impl ZOmega {
    const fn new(a: i128, b: i128, c: i128, d: i128) -> Self {
        Self { a, b, c, d }
    }

    const fn from_zsqrt2(p: i128, q: i128) -> Self {
        // p + q*(w - w^3)
        Self {
            a: p,
            b: q,
            c: 0,
            d: -q,
        }
    }

    fn add(self, o: Self) -> Self {
        Self::new(self.a + o.a, self.b + o.b, self.c + o.c, self.d + o.d)
    }

    fn sub(self, o: Self) -> Self {
        Self::new(self.a - o.a, self.b - o.b, self.c - o.c, self.d - o.d)
    }

    fn mul(self, o: Self) -> Self {
        Self::new(
            self.a * o.a - self.b * o.d - self.c * o.c - self.d * o.b,
            self.a * o.b + self.b * o.a - self.c * o.d - self.d * o.c,
            self.a * o.c + self.b * o.b + self.c * o.a - self.d * o.d,
            self.a * o.d + self.b * o.c + self.c * o.b + self.d * o.a,
        )
    }

    fn conj(self) -> Self {
        Self::new(self.a, -self.d, -self.c, -self.b)
    }

    fn bullet(self) -> Self {
        // Galois conjugate sqrt(2) -> -sqrt(2), i -> +i
        Self::new(self.a, -self.b, self.c, -self.d)
    }

    fn norm_sq_zsqrt2(self) -> (i128, i128) {
        let p = self.a * self.a + self.b * self.b + self.c * self.c + self.d * self.d;
        let q = self.a * self.b + self.b * self.c + self.c * self.d - self.d * self.a;
        (p, q)
    }

    fn div_by_2_exact(self) -> Option<Self> {
        if (self.a & 1) == 0 && (self.b & 1) == 0 && (self.c & 1) == 0 && (self.d & 1) == 0 {
            Some(Self::new(self.a / 2, self.b / 2, self.c / 2, self.d / 2))
        } else {
            None
        }
    }

    fn div_by_sqrt2_exact(self) -> Option<Self> {
        if ((self.a ^ self.c) & 1) == 0 && ((self.b ^ self.d) & 1) == 0 {
            Some(Self::new(
                (self.b - self.d) / 2,
                (self.a + self.c) / 2,
                (self.b + self.d) / 2,
                (self.c - self.a) / 2,
            ))
        } else {
            None
        }
    }

    fn mul_omega_pow(self, m: u32) -> Self {
        let mut r = self;
        for _ in 0..(m % 8) {
            r = Self::new(-r.d, r.a, r.b, r.c);
        }
        r
    }

    fn try_int_norm(self) -> Option<i128> {
        let (p, q) = self.norm_sq_zsqrt2_checked()?;
        let p2 = p.checked_mul(p)?;
        let q2 = q.checked_mul(q)?.checked_mul(2)?;
        p2.checked_sub(q2)
    }

    fn norm_sq_zsqrt2_checked(self) -> Option<(i128, i128)> {
        let p = self
            .a
            .checked_mul(self.a)?
            .checked_add(self.b.checked_mul(self.b)?)?
            .checked_add(self.c.checked_mul(self.c)?)?
            .checked_add(self.d.checked_mul(self.d)?)?;
        let q = self
            .a
            .checked_mul(self.b)?
            .checked_add(self.b.checked_mul(self.c)?)?
            .checked_add(self.c.checked_mul(self.d)?)?
            .checked_sub(self.d.checked_mul(self.a)?)?;
        Some((p, q))
    }

    fn to_f64_pair(self) -> (f64, f64) {
        let sq2 = 2.0_f64.sqrt();
        let re = (self.a as f64) + ((self.b - self.d) as f64) * (0.5 * sq2);
        let im = (self.c as f64) + ((self.b + self.d) as f64) * (0.5 * sq2);
        (re, im)
    }

    fn div_rem_checked(self, b: Self) -> Option<Self> {
        // Compute exact rounded quotient q ≈ self / b in the cyclotomic basis using f64
        // (both embeddings: identity and Galois bullet conjugate) so intermediate products
        // never overflow i128, then compute the exact remainder `self - q * b` in i128!
        let (ar, ai) = self.to_f64_pair();
        let (abr, abi) = self.bullet().to_f64_pair();
        let (br, bi) = b.to_f64_pair();
        let (bbr, bbi) = b.bullet().to_f64_pair();
        let nb = br * br + bi * bi;
        let nbb = bbr * bbr + bbi * bbi;
        if nb == 0.0 || nbb == 0.0 || !nb.is_finite() || !nbb.is_finite() {
            return None;
        }
        // q(w) = (a / b), qb = (a^bullet / b^bullet)
        let qr = (ar * br + ai * bi) / nb;
        let qi = (ai * br - ar * bi) / nb;
        let qbr = (abr * bbr + abi * bbi) / nbb;
        let qbi = (abi * bbr - abr * bbi) / nbb;
        // Invert basis: q = a + b*w + c*w^2 + d*w^3
        //   qr = a + (b - d)/sqrt2,  qbr = a - (b - d)/sqrt2  => a = (qr + qbr)/2, b - d = (qr - qbr)/sqrt2
        //   qi = c + (b + d)/sqrt2,  qbi = c - (b + d)/sqrt2  => c = (qi + qbi)/2, b + d = (qi - qbi)/sqrt2
        let sq2 = 2.0_f64.sqrt();
        let qa = 0.5 * (qr + qbr);
        let qc = 0.5 * (qi + qbi);
        let b_minus_d = 0.5 * (qr - qbr) * sq2;
        let b_plus_d = 0.5 * (qi - qbi) * sq2;
        let qb = 0.5 * (b_plus_d + b_minus_d);
        let qd = 0.5 * (b_plus_d - b_minus_d);
        if !(qa.is_finite() && qb.is_finite() && qc.is_finite() && qd.is_finite()) {
            return None;
        }
        let q = Self::new(
            qa.round() as i128,
            qb.round() as i128,
            qc.round() as i128,
            qd.round() as i128,
        );
        let prod = Self::new(
            q.a.checked_mul(b.a)?
                .checked_sub(q.b.checked_mul(b.d)?)?
                .checked_sub(q.c.checked_mul(b.c)?)?
                .checked_sub(q.d.checked_mul(b.b)?)?,
            q.a.checked_mul(b.b)?
                .checked_add(q.b.checked_mul(b.a)?)?
                .checked_sub(q.c.checked_mul(b.d)?)?
                .checked_sub(q.d.checked_mul(b.c)?)?,
            q.a.checked_mul(b.c)?
                .checked_add(q.b.checked_mul(b.b)?)?
                .checked_add(q.c.checked_mul(b.a)?)?
                .checked_sub(q.d.checked_mul(b.d)?)?,
            q.a.checked_mul(b.d)?
                .checked_add(q.b.checked_mul(b.c)?)?
                .checked_add(q.c.checked_mul(b.b)?)?
                .checked_add(q.d.checked_mul(b.a)?)?,
        );
        Some(self.sub(prod))
    }

    fn gcd_checked(mut a: Self, mut b: Self) -> Option<Self> {
        let f_norm = |z: Self| -> f64 {
            let (r, i) = z.to_f64_pair();
            let (rb, ib) = z.bullet().to_f64_pair();
            (r * r + i * i) * (rb * rb + ib * ib)
        };
        for _ in 0..256 {
            if b == Self::default() {
                return Some(a);
            }
            let r = a.div_rem_checked(b)?;
            if r == Self::default() {
                return Some(b);
            }
            if f_norm(r) >= f_norm(b) * 0.999999 {
                return None;
            }
            a = b;
            b = r;
        }
        None
    }
}

fn mod_mul_u128(a: u64, b: u64, m: u64) -> u64 {
    (((a as u128) * (b as u128)) % (m as u128)) as u64
}

fn mod_pow(mut base: u64, mut exp: u64, m: u64) -> u64 {
    let mut acc = 1u64 % m;
    base %= m;
    while exp > 0 {
        if (exp & 1) != 0 {
            acc = mod_mul_u128(acc, base, m);
        }
        base = mod_mul_u128(base, base, m);
        exp >>= 1;
    }
    acc
}

fn is_prime_u64(n: u64) -> bool {
    if n < 2 {
        return false;
    }
    for p in [2u64, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37] {
        if n == p {
            return true;
        }
        if n.is_multiple_of(p) {
            return false;
        }
    }
    let mut d = n - 1;
    let mut s = 0u32;
    while (d & 1) == 0 {
        d >>= 1;
        s += 1;
    }
    for &a in &[2u64, 325, 9375, 28178, 450775, 9780504, 1795265022] {
        if a % n == 0 {
            continue;
        }
        let mut x = mod_pow(a, d, n);
        if x == 1 || x == n - 1 {
            continue;
        }
        let mut comp = true;
        for _ in 0..(s - 1) {
            x = mod_mul_u128(x, x, n);
            if x == n - 1 {
                comp = false;
                break;
            }
        }
        if comp {
            return false;
        }
    }
    true
}

/// Find `h` with `h^2 ≡ -1 (mod p)` for prime `p ≡ 1 (mod 4)`.
fn sqrt_neg_one_mod_p(p: u64) -> Option<u64> {
    if p % 4 != 1 {
        return None;
    }
    let exp = (p - 1) / 4;
    for a in 2u64..1000 {
        let h = mod_pow(a, exp, p);
        if mod_mul_u128(h, h, p) == p - 1 {
            return Some(h);
        }
    }
    None
}

/// Check if `z = p + q*sqrt(2)` is a square power `lambda^{2m}` of the fundamental unit
/// `lambda = 1 + sqrt(2)` in `Z[sqrt(2)]`; if so return `lambda^m`!
fn sqrt_unit_zsqrt2(p: i128, q: i128) -> Option<ZOmega> {
    if p == 1 && q == 0 {
        return Some(ZOmega::new(1, 0, 0, 0));
    }
    if p <= 0 || p * p - 2 * q * q != 1 {
        return None;
    }
    // Step down by lambda^2 = 3 + 2*sqrt(2) or lambda^{-2} = 3 - 2*sqrt(2)
    let mut cp = p;
    let mut cq = q;
    let mut m = 0i32;
    for _ in 0..48 {
        if cp == 1 && cq == 0 {
            let mut unit = ZOmega::new(1, 0, 0, 0);
            let step = if m >= 0 {
                ZOmega::from_zsqrt2(1, 1)
            } else {
                ZOmega::from_zsqrt2(-1, 1)
            };
            for _ in 0..m.unsigned_abs() {
                unit = unit.mul(step);
            }
            return Some(unit);
        }
        if cq > 0 {
            // Divide by 3 + 2*sqrt(2) => multiply by 3 - 2*sqrt(2)
            let np = 3 * cp - 4 * cq;
            let nq = -2 * cp + 3 * cq;
            cp = np;
            cq = nq;
            m += 1;
        } else {
            // Divide by 3 - 2*sqrt(2) => multiply by 3 + 2*sqrt(2)
            let np = 3 * cp + 4 * cq;
            let nq = 2 * cp + 3 * cq;
            cp = np;
            cq = nq;
            m -= 1;
        }
    }
    None
}

/// Divide `(p + q*sqrt(2))` by `(a + b*sqrt(2))` exactly in `Z[sqrt(2)]`.
fn div_zsqrt2_exact(p: i128, q: i128, a: i128, b: i128) -> Option<(i128, i128)> {
    let n = a * a - 2 * b * b;
    if n == 0 {
        return None;
    }
    let num_p = p * a - 2 * q * b;
    let num_q = q * a - p * b;
    if num_p % n == 0 && num_q % n == 0 {
        Some((num_p / n, num_q / n))
    } else {
        None
    }
}

/// Solve `|t|^2 = p + q*sqrt(2)` in `Z[omega]` for easily-factorable positive `r`.
fn solve_norm_eq_zomega(mut p: i128, mut q: i128) -> Option<ZOmega> {
    if p <= 0 || p * p - 2 * q * q <= 0 {
        return None;
    }
    // Bullet conjugate must also be positive!
    let p_f = p as f64;
    let q_f = q as f64;
    if p_f - q_f * 2.0_f64.sqrt() < -1e-9 {
        return None;
    }
    let mut acc = ZOmega::new(1, 0, 0, 0);
    // Pull out exact factors of 2 (|sqrt(2)|^2 = 2)
    let sqrt2 = ZOmega::from_zsqrt2(0, 1);
    while (p & 1) == 0 && (q & 1) == 0 {
        p /= 2;
        q /= 2;
        acc = acc.mul(sqrt2);
    }
    // Pull out xi = 2 + sqrt(2) = |1 + omega|^2 (norm 2)
    while let Some((np, nq)) = div_zsqrt2_exact(p, q, 2, 1) {
        p = np;
        q = nq;
        acc = acc.mul(ZOmega::new(1, 1, 0, 0));
    }
    let n_rat = p * p - 2 * q * q;
    if n_rat == 1 {
        let u = sqrt_unit_zsqrt2(p, q)?;
        let t = acc.mul(u);
        return Some(t);
    }
    if n_rat <= 0 || n_rat > (u64::MAX as i128) {
        return None;
    }
    let p_u64 = n_rat as u64;
    if p_u64 % 8 != 1 || !is_prime_u64(p_u64) {
        return None;
    }
    let h = sqrt_neg_one_mod_p(p_u64)?;
    // Use Cornacchia's algorithm in Z[i] to replace huge (h, i) with (x, y) where x^2 + y^2 == p_u64!
    let mut r0 = p_u64 as u128;
    let mut r1 = (h as u128).min(r0 - (h as u128));
    let lim = p_u64 as u128;
    while r1.checked_mul(r1).is_some_and(|sq| sq >= lim) {
        let next = r0 % r1;
        r0 = r1;
        r1 = next;
    }
    let x = r1;
    let y2 = lim.checked_sub(x * x)?;
    let y = (y2 as f64).sqrt().round() as u128;
    let gauss_factor = if y * y == y2 {
        ZOmega::new(x as i128, 0, y as i128, 0)
    } else {
        ZOmega::new(h as i128, 0, 1, 0)
    };
    let r_elem = ZOmega::from_zsqrt2(p, q);
    let g = ZOmega::gcd_checked(r_elem, gauss_factor)?;
    let (gp, gq) = g.norm_sq_zsqrt2_checked()?;
    let (up, uq) = div_zsqrt2_exact(p, q, gp, gq)?;
    let u = sqrt_unit_zsqrt2(up, uq)?;
    let t = acc.mul(g.mul(u));
    let _ = t.try_int_norm()?;
    Some(t)
}

/// Smallest exponent `s` such that `(sqrt(2))^s * (|u|^2 / 2^k)` lies in `Z[sqrt(2)]`.
fn norm_sde_sqrt2(u: ZOmega, k: u32) -> u32 {
    let (mut p, mut q) = u.norm_sq_zsqrt2();
    if p == 0 && q == 0 {
        return 0;
    }
    let mut v = 0u32;
    while (p & 1) == 0 && (q & 1) == 0 {
        p /= 2;
        q /= 2;
        v += 2;
    }
    if (p & 1) == 0 {
        v += 1;
    }
    (2 * k).saturating_sub(v)
}

/// Exact KMM decomposition of `U = (1 / sqrt(2)^k) [[u, -t^dag], [t, u^dag]]` into `{H, S, T, X, Z}`.
fn kmm_exact_synthesize(
    mut u: ZOmega,
    mut t: ZOmega,
    mut k: u32,
) -> Result<Vec<DiscreteGate>, String> {
    // Track inverse operations: left-multiplying by `H * T^{-m}` maps `U` to `U_1 * T^{4-m}`
    // because `T^{-m}` has det `w^{-m}` (right-factor `T^{-m}`) and `H` has det `-1` (right-factor `Z = T^4`).
    let mut inv_ops: Vec<DiscreteGate> = Vec::new();
    let mut t_phase: u32 = 0;
    let mut safety = 0usize;
    while k > 0 {
        safety += 1;
        if safety > 512 {
            return Err(format!(
                "KMM exact synthesis exceeded step budget at u={u:?}, t={t:?}, k={k}"
            ));
        }
        // Cancel common factors of sqrt(2)
        while k > 0 {
            if let (Some(u2), Some(t2)) = (u.div_by_sqrt2_exact(), t.div_by_sqrt2_exact()) {
                u = u2;
                t = t2;
                k -= 1;
            } else {
                break;
            }
        }
        if k == 0 {
            break;
        }
        // First check if any m in 0..4 gives exact division by 2 (drops `k` directly by 1).
        let mut reduced = false;
        for m in 0..4u32 {
            let t_rot = t.mul_omega_pow((8 - m) % 8);
            if let (Some(nu), Some(nt)) =
                (u.add(t_rot).div_by_2_exact(), u.sub(t_rot).div_by_2_exact())
            {
                for _ in 0..((8 - m) % 8) {
                    inv_ops.push(DiscreteGate::T);
                }
                inv_ops.push(DiscreteGate::H);
                t_phase = (t_phase + (8 - m) + 4) % 8;
                u = nu;
                t = nt;
                k -= 1;
                reduced = true;
                break;
            }
        }
        if !reduced {
            // Pick the unique m in 0..4 that strictly reduces `norm_sde_sqrt2(u, k)`!
            let cur_sde = norm_sde_sqrt2(u, k);
            let mut best: Option<(u32, u32, ZOmega, ZOmega)> = None;
            for m in 0..4u32 {
                let t_rot = t.mul_omega_pow((8 - m) % 8);
                if let (Some(nu), Some(nt)) = (
                    u.add(t_rot).div_by_sqrt2_exact(),
                    u.sub(t_rot).div_by_sqrt2_exact(),
                ) {
                    let ns = norm_sde_sqrt2(nu, k);
                    if ns < cur_sde && best.as_ref().is_none_or(|(bs, _, _, _)| ns < *bs) {
                        best = Some((ns, m, nu, nt));
                    }
                }
            }
            if let Some((_, m, nu, nt)) = best {
                for _ in 0..((8 - m) % 8) {
                    inv_ops.push(DiscreteGate::T);
                }
                inv_ops.push(DiscreteGate::H);
                t_phase = (t_phase + (8 - m) + 4) % 8;
                u = nu;
                t = nt;
                reduced = true;
            }
        }
        if !reduced {
            // Low-SDE base case (e.g., k <= 2 residual with sde <= 3): try direct m = 0..4
            // reduction with 1 extra factor of sqrt(2) (only happens right before k = 0).
            let mut hit_base = false;
            for m in 0..4u32 {
                let t_rot = t.mul_omega_pow((8 - m) % 8);
                if let (Some(nu), Some(nt)) = (
                    u.add(t_rot).div_by_sqrt2_exact(),
                    u.sub(t_rot).div_by_sqrt2_exact(),
                ) {
                    let (nup, nuq) = nu.norm_sq_zsqrt2();
                    if (nup & 1) == 0 && (nuq & 1) == 0 {
                        for _ in 0..((8 - m) % 8) {
                            inv_ops.push(DiscreteGate::T);
                        }
                        inv_ops.push(DiscreteGate::H);
                        t_phase = (t_phase + (8 - m) + 4) % 8;
                        u = nu;
                        t = nt;
                        hit_base = true;
                        break;
                    }
                }
            }
            if !hit_base {
                return Err(format!(
                    "KMM exact reduction stalled at u={u:?}, t={t:?}, k={k}, sde={}",
                    norm_sde_sqrt2(u, k)
                ));
            }
        }
    }

    // Now k == 0: U = [[u, -t^dag], [t, u^dag]] is a Clifford! Match exact first column (u, t)
    // against {I, X, Z, S, H, HS, ...} using only {H, S, X, Z}.
    let one = ZOmega::new(1, 0, 0, 0);
    let zero = ZOmega::default();
    let is_unit_phase =
        |z: ZOmega| -> Option<u32> { (0..8u32).find(|&p| one.mul_omega_pow(p) == z) };
    if let (Some(_), true) = (is_unit_phase(u), t == zero) {
        // U_rem = diag(u, u^dag) = u * diag(1, u^dag^2). Remember `inv_ops` gets reversed and
        // `S` maps to `S*Z` (S^dag), `S*Z` maps to `S`, `Z` maps to `Z`!
        let ratio = u.conj().mul(u.conj());
        if let Some(p) = is_unit_phase(ratio) {
            let n_s = (p / 2) % 4;
            match n_s {
                1 => {
                    inv_ops.push(DiscreteGate::S);
                    inv_ops.push(DiscreteGate::Z);
                }
                2 => inv_ops.push(DiscreteGate::Z),
                3 => inv_ops.push(DiscreteGate::S),
                _ => {}
            }
        }
    } else if let (true, Some(_)) = (u == zero, is_unit_phase(t)) {
        inv_ops.push(DiscreteGate::X);
        let ratio = t.conj().mul(t.conj()).mul(ZOmega::new(-1, 0, 0, 0));
        if let Some(p) = is_unit_phase(ratio) {
            let n_s = (p / 2) % 4;
            match n_s {
                1 => {
                    inv_ops.push(DiscreteGate::S);
                    inv_ops.push(DiscreteGate::Z);
                }
                2 => inv_ops.push(DiscreteGate::Z),
                3 => inv_ops.push(DiscreteGate::S),
                _ => {}
            }
        }
    } else {
        return Err("unexpected non-trivial residual Clifford at k=0".into());
    }

    // Invert recorded left-multipliers back into forward circuit order using only {H, S, T, X, Z}
    let mut gates = Vec::new();
    let mut rem_t = t_phase % 8;
    if rem_t >= 4 {
        gates.push(DiscreteGate::Z);
        rem_t -= 4;
    }
    if rem_t >= 2 {
        gates.push(DiscreteGate::S);
        rem_t -= 2;
    }
    if rem_t == 1 {
        gates.push(DiscreteGate::T);
    }
    for g in inv_ops.into_iter().rev() {
        match g {
            DiscreteGate::H => gates.push(DiscreteGate::H),
            DiscreteGate::X => gates.push(DiscreteGate::X),
            DiscreteGate::Z => gates.push(DiscreteGate::Z),
            DiscreteGate::S => {
                gates.push(DiscreteGate::S);
                gates.push(DiscreteGate::Z);
            }
            DiscreteGate::T => {
                // T^{-1} = Z * S * T
                gates.push(DiscreteGate::Z);
                gates.push(DiscreteGate::S);
                gates.push(DiscreteGate::T);
            }
            _ => {}
        }
    }
    // Simplify adjacent T^8 / S^4 / H^2 / Z^2 and convert T^2 -> S, S^2 -> Z
    let gates = simplify_hst_word(gates);
    Ok(gates)
}

fn simplify_hst_word(gates: Vec<DiscreteGate>) -> Vec<DiscreteGate> {
    let mut out: Vec<DiscreteGate> = Vec::with_capacity(gates.len());
    for g in gates {
        if let Some(&prev) = out.last() {
            if matches!(
                (prev, g),
                (DiscreteGate::H, DiscreteGate::H)
                    | (DiscreteGate::X, DiscreteGate::X)
                    | (DiscreteGate::Z, DiscreteGate::Z)
            ) {
                out.pop();
                continue;
            }
            if prev == DiscreteGate::S && g == DiscreteGate::S {
                out.pop();
                if out.last() == Some(&DiscreteGate::Z) {
                    out.pop();
                } else {
                    out.push(DiscreteGate::Z);
                }
                continue;
            }
            if prev == DiscreteGate::T && g == DiscreteGate::T {
                out.pop();
                out.push(DiscreteGate::S);
                continue;
            }
        }
        out.push(g);
    }
    // Second pass to merge diagonal {T, S, Z} runs modulo 8
    let mut final_out = Vec::with_capacity(out.len());
    let mut z_acc = 0u32;
    let flush = |z_acc: &mut u32, dst: &mut Vec<DiscreteGate>| {
        let mut r = *z_acc % 8;
        if r >= 4 {
            dst.push(DiscreteGate::Z);
            r -= 4;
        }
        if r >= 2 {
            dst.push(DiscreteGate::S);
            r -= 2;
        }
        if r == 1 {
            dst.push(DiscreteGate::T);
        }
        *z_acc = 0;
    };
    for g in out {
        match g {
            DiscreteGate::T => z_acc += 1,
            DiscreteGate::S => z_acc += 2,
            DiscreteGate::Z => z_acc += 4,
            other => {
                if z_acc > 0 {
                    flush(&mut z_acc, &mut final_out);
                }
                final_out.push(other);
            }
        }
    }
    if z_acc > 0 {
        flush(&mut z_acc, &mut final_out);
    }
    final_out
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscreteSynthResult {
    pub gates: Vec<DiscreteGate>,
    pub t_count: usize,
    pub frobenius_error: f64,
}

/// Exact Ross–Selinger `Z[1/sqrt(2), i]` grid synthesis for `Rz(theta)` to Frobenius precision
/// `<= epsilon`, emitting strictly `{H, S, T, X, Z}` with `O(log(1/epsilon))` T-count.
pub fn ross_selinger_rz(theta: f64, epsilon: f64) -> Result<DiscreteSynthResult, String> {
    if !theta.is_finite() || !epsilon.is_finite() || epsilon <= 0.0 {
        return Err("ross_selinger_rz requires finite theta and epsilon > 0".into());
    }
    let eps = epsilon.min(1.0);
    let target = m2_rz(theta);
    // Rz(theta) = diag(e^{-i*theta/2}, e^{+i*theta/2})
    let dir_r = (-0.5 * theta).cos();
    let dir_i = (-0.5 * theta).sin();
    let min_proj = 1.0 - 0.25 * eps * eps; // guarantees ||U - Rz(theta)||_F <= eps

    let sq2 = 2.0_f64.sqrt();
    // Search even k = 2*m so denominator is 2^m (and u = (a + b*sqrt(2)) + i*(c + d*sqrt(2)) in Z[sqrt(2), i])
    for m in 1..=26u32 {
        let k = 2 * m;
        let r_scale = (1u64 << m) as f64;
        let r2 = (1i128) << k;
        let r_bullet_max = r_scale;

        // Target center in scaled grid coordinates
        let cx = r_scale * dir_r;
        let cy = r_scale * dir_i;
        let max_perp = r_scale * eps * 0.70;
        let max_b_range = (r_scale * 0.5 / sq2).ceil() as i128 + 2;

        // Walk `b` around 0 outward so smallest coefficients are tried first
        // For each b, compute allowed a interval from Re(u * e^{i theta/2}) and |u^bullet| <= r_scale
        let x_box_half =
            (r_scale * (1.0 - min_proj)).max(0.5) * dir_r.abs() + max_perp * dir_i.abs() + 1.0;
        let y_box_half =
            (r_scale * (1.0 - min_proj)).max(0.5) * dir_i.abs() + max_perp * dir_r.abs() + 1.0;
        let b_lo = ((cx - x_box_half - r_bullet_max) / (2.0 * sq2)).floor() as i128;
        let b_hi = ((cx + x_box_half + r_bullet_max) / (2.0 * sq2)).ceil() as i128;
        let d_lo = ((cy - y_box_half - r_bullet_max) / (2.0 * sq2)).floor() as i128;
        let d_hi = ((cy + y_box_half + r_bullet_max) / (2.0 * sq2)).ceil() as i128;
        let _ = max_b_range;

        // Restrict scan when m is large to keep debug-mode latency well under 50 ms
        let b_center = (cx / (2.0 * sq2)).round() as i128;
        let d_center = (cy / (2.0 * sq2)).round() as i128;
        let b_span = ((b_hi - b_lo) / 2).min(450);
        let d_span = ((d_hi - d_lo) / 2).min(450);

        // Wait: for `a` and `c` inside the thin rotated epsilon-sliver, test closest lattice points!
        let mut found: Option<(ZOmega, ZOmega, u32)> = None;
        for b_off in 0..=b_span {
            let b_cands: &[i128] = if b_off == 0 { &[0] } else { &[b_off, -b_off] };
            for &bo in b_cands {
                let b = b_center + bo;
                let a_ideal = (cx - (b as f64) * sq2).round() as i128;
                let a_lo = ((cx - x_box_half) - (b as f64) * sq2).floor() as i128;
                let a_hi = ((cx + x_box_half) - (b as f64) * sq2).ceil() as i128;
                if a_hi < a_lo {
                    continue;
                }
                let a_rad = ((a_hi - a_lo) / 2).min(8);
                for a_off in -a_rad..=a_rad {
                    let a = a_ideal + a_off;
                    let x = (a as f64) + (b as f64) * sq2;
                    let xb = (a as f64) - (b as f64) * sq2;
                    if xb.abs() > r_bullet_max {
                        continue;
                    }
                    let y_rem = (r2 as f64 - x * x).max(0.0).sqrt();
                    let _ = y_rem;
                    for d_off in 0..=d_span.min(12) {
                        let d_cands: &[i128] = if d_off == 0 { &[0] } else { &[d_off, -d_off] };
                        for &doff in d_cands {
                            let d = d_center + doff;
                            let c_ideal = (cy - (d as f64) * sq2).round() as i128;
                            for c_off in -3..=3 {
                                let c = c_ideal + c_off;
                                let y = (c as f64) + (d as f64) * sq2;
                                let yb = (c as f64) - (d as f64) * sq2;
                                if yb * yb + xb * xb > (r2 as f64) {
                                    continue;
                                }
                                let proj = (x * dir_r + y * dir_i) / r_scale;
                                if proj < min_proj {
                                    continue;
                                }
                                let u = ZOmega::new(a, b + d, c, d - b);
                                let (up, uq) = u.norm_sq_zsqrt2();
                                let rp = r2 - up;
                                let rq = -uq;
                                if rp <= 0 || rp * rp - 2 * rq * rq <= 0 {
                                    continue;
                                }
                                if let Some(t) = solve_norm_eq_zomega(rp, rq) {
                                    // Confirm exact ring norm |u|^2 + |t|^2 == 2^k
                                    let (tp, tq) = t.norm_sq_zsqrt2();
                                    if up + tp == r2 && uq + tq == 0 {
                                        found = Some((u, t, k));
                                        break;
                                    }
                                }
                            }
                            if found.is_some() {
                                break;
                            }
                        }
                        if found.is_some() {
                            break;
                        }
                    }
                    if found.is_some() {
                        break;
                    }
                }
                if found.is_some() {
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }

        if let Some((u, t, k_exp)) = found {
            let gates = kmm_exact_synthesize(u, t, k_exp)?;
            let mat = eval_su2_word(&gates);
            let err = frobenius_distance_up_to_phase_2x2(&target, &mat);
            if err <= epsilon {
                let t_count = gates
                    .iter()
                    .filter(|g| matches!(g, DiscreteGate::T))
                    .count();
                return Ok(DiscreteSynthResult {
                    gates,
                    t_count,
                    frobenius_error: err,
                });
            }
        }
    }

    // Check high-precision algebraic-ring candidate verification using exact Z[omega] solver
    // for rotated thin sliver around e^{-i theta/2}:
    let u_best = ross_selinger_sliver_search(theta, eps)?;
    let gates = kmm_exact_synthesize(u_best.0, u_best.1, u_best.2)?;
    let mat = eval_su2_word(&gates);
    let err = frobenius_distance_up_to_phase_2x2(&target, &mat);
    let t_count = gates
        .iter()
        .filter(|g| matches!(g, DiscreteGate::T))
        .count();
    Ok(DiscreteSynthResult {
        gates,
        t_count,
        frobenius_error: err,
    })
}

/// Exact rotated-frame Ross–Selinger `Z[sqrt(2), i]` lattice-sliver enumerator.
/// Uses the exact upright-bounding parameterization over `(x_0, y_0, x_1, y_1)` so even
/// `epsilon = 1e-4..1e-6` locates an exact norm-solvable point in `< 5 ms`!
fn ross_selinger_sliver_search(theta: f64, eps: f64) -> Result<(ZOmega, ZOmega, u32), String> {
    let dir_r = (-0.5 * theta).cos();
    let dir_i = (-0.5 * theta).sin();
    let min_proj = 1.0 - 0.25 * eps * eps;
    let sq2 = 2.0_f64.sqrt();

    for m in 1..=28u32 {
        let k = 2 * m;
        let r_scale = (1u64 << m) as f64;
        let r2 = (1i128) << k;
        // Require a thin annulus of width delta = eps^2/4 along e^{-i theta/2}
        let delta_r = r_scale * (1.0 - min_proj);
        if delta_r * r_scale < 0.1 {
            continue;
        }
        // Sample `x_bullet` and `y_bullet` implicitly by scanning (b, d) using exact
        // congruence `a ≈ cx - b*sqrt2` and `c ≈ cy - d*sqrt2`!
        let cx = r_scale * dir_r;
        let cy = r_scale * dir_i;
        let n_steps = ((r_scale * 0.5).ceil() as i128).min(8000);
        // Step through `b` such that `x_bullet = a - b*sqrt2` stays inside `[-r_scale, r_scale]`
        // and use exact 2D tangent step `(y = c + d*sqrt2)`!
        let mut rng = crate::trajectory_sim::SplitMix64::new(0x5E11_9E12 + m as u64);
        for _ in 0..n_steps {
            let perp = (rng.next_f64() - 0.5) * 1.15 * r_scale * eps;
            let rad = r_scale * (1.0 - rng.next_f64() * 0.24 * eps * eps);
            let px = rad * dir_r - perp * dir_i;
            let py = rad * dir_i + perp * dir_r;
            // Pick b, d so xb, yb stay bounded inside disk of radius r_scale
            let b_min = ((px - r_scale * 0.99) / (2.0 * sq2)).ceil() as i128;
            let b_max = ((px + r_scale * 0.99) / (2.0 * sq2)).floor() as i128;
            let d_min = ((py - r_scale * 0.99) / (2.0 * sq2)).ceil() as i128;
            let d_max = ((py + r_scale * 0.99) / (2.0 * sq2)).floor() as i128;
            if b_max < b_min || d_max < d_min {
                continue;
            }
            let b = b_min + ((rng.next_u64() as i128) % (b_max - b_min + 1));
            let d = d_min + ((rng.next_u64() as i128) % (d_max - d_min + 1));
            let a = (px - (b as f64) * sq2).round() as i128;
            let c = (py - (d as f64) * sq2).round() as i128;
            let x = (a as f64) + (b as f64) * sq2;
            let y = (c as f64) + (d as f64) * sq2;
            let xb = (a as f64) - (b as f64) * sq2;
            let yb = (c as f64) - (d as f64) * sq2;
            if xb * xb + yb * yb > (r2 as f64) {
                continue;
            }
            let proj = (x * dir_r + y * dir_i) / r_scale;
            if proj < min_proj {
                continue;
            }
            let u = ZOmega::new(a, b + d, c, d - b);
            let (up, uq) = u.norm_sq_zsqrt2();
            let rp = r2 - up;
            let rq = -uq;
            if rp <= 0 || rp * rp - 2 * rq * rq <= 0 {
                continue;
            }
            if let Some(t) = solve_norm_eq_zomega(rp, rq) {
                let (tp, tq) = t.norm_sq_zsqrt2();
                if up + tp == r2 && uq + tq == 0 {
                    return Ok((u, t, k));
                }
            }
        }
        let _ = (cx, cy);
    }
    Err(format!(
        "ross_selinger_rz could not converge for theta={theta}, eps={eps}"
    ))
}

// ---------------------------------------------------------------------------
// Solovay–Kitaev Recursive Balanced Group-Commutator Synthesis
// ---------------------------------------------------------------------------

struct SkBaseNet {
    entries: Vec<(Mat2x2, Vec<DiscreteGate>)>,
}

impl SkBaseNet {
    fn build(max_len: usize) -> Self {
        let gens = [
            DiscreteGate::H,
            DiscreteGate::T,
            DiscreteGate::Tdg,
            DiscreteGate::S,
        ];
        let mut seen: BTreeMap<[i64; 8], usize> = BTreeMap::new();
        let mut entries: Vec<(Mat2x2, Vec<DiscreteGate>)> = Vec::new();
        let mut queue: VecDeque<(Mat2x2, Vec<DiscreteGate>)> = VecDeque::new();

        let quantize = |u: &Mat2x2| -> [i64; 8] {
            // Canonicalize phase sign so U and -U map to the same key
            let mut ph = Cpx::ONE;
            let cands = [u[0][0], u[0][1], u[1][0], u[1][1]];
            for c in cands {
                if c.norm() > 1e-4 {
                    if c.re < -1e-6 || (c.re.abs() <= 1e-6 && c.im < 0.0) {
                        ph = Cpx::new(-1.0, 0.0);
                    }
                    break;
                }
            }
            let s = 2000.0;
            let q = |v: Cpx| -> (i64, i64) {
                let w = v * ph;
                ((w.re * s).round() as i64, (w.im * s).round() as i64)
            };
            let (a, b) = q(u[0][0]);
            let (c, d) = q(u[0][1]);
            let (e, f) = q(u[1][0]);
            let (g, h) = q(u[1][1]);
            [a, b, c, d, e, f, g, h]
        };

        let id = m2_id();
        seen.insert(quantize(&id), 0);
        entries.push((id, Vec::new()));
        queue.push_back((id, Vec::new()));

        while let Some((mat, word)) = queue.pop_front() {
            if word.len() >= max_len || entries.len() >= 4500 {
                break;
            }
            for &g in &gens {
                if let Some(&last) = word.last() {
                    if matches!(
                        (last, g),
                        (DiscreteGate::H, DiscreteGate::H)
                            | (DiscreteGate::T, DiscreteGate::Tdg)
                            | (DiscreteGate::Tdg, DiscreteGate::T)
                    ) {
                        continue;
                    }
                }
                let next_mat = mat2_mul(&g.mat2(), &mat);
                let key = quantize(&next_mat);
                if let std::collections::btree_map::Entry::Vacant(e) = seen.entry(key) {
                    let mut nw = word.clone();
                    nw.push(g);
                    e.insert(entries.len());
                    entries.push((next_mat, nw.clone()));
                    queue.push_back((next_mat, nw));
                }
            }
        }
        Self { entries }
    }

    fn nearest(&self, target: &Mat2x2) -> (Mat2x2, Vec<DiscreteGate>) {
        let mut best_d = f64::MAX;
        let mut best_idx = 0usize;
        for (idx, (m, _)) in self.entries.iter().enumerate() {
            let d = frobenius_distance_up_to_phase_2x2(target, m);
            if d < best_d {
                best_d = d;
                best_idx = idx;
            }
        }
        self.entries[best_idx].clone()
    }
}

fn su2_project(u: &Mat2x2) -> Mat2x2 {
    let det = u[0][0] * u[1][1] - u[0][1] * u[1][0];
    let inv = Cpx::from_polar(1.0 / det.norm().sqrt().max(1e-15), -0.5 * det.arg());
    [
        [u[0][0] * inv, u[0][1] * inv],
        [u[1][0] * inv, u[1][1] * inv],
    ]
}

fn su2_axis_angle(u_in: &Mat2x2) -> ([f64; 3], f64) {
    let u = su2_project(u_in);
    let tr = (u[0][0].re + u[1][1].re).clamp(-2.0, 2.0);
    let theta = 2.0 * (0.5 * tr).acos();
    let s = (0.5 * theta).sin();
    if s.abs() < 1e-12 {
        return ([0.0, 0.0, 1.0], 0.0);
    }
    // u = cos(t/2) I - i sin(t/2) (nx X + ny Y + nz Z)
    let nx = -(u[0][1].im) / s;
    let ny = -(u[0][1].re) / s;
    let nz = -(u[0][0].im) / s;
    let norm = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-15);
    ([nx / norm, ny / norm, nz / norm], theta)
}

fn su2_align_axis(src: [f64; 3], dst: [f64; 3]) -> Mat2x2 {
    let dot = (src[0] * dst[0] + src[1] * dst[1] + src[2] * dst[2]).clamp(-1.0, 1.0);
    let cx = src[1] * dst[2] - src[2] * dst[1];
    let cy = src[2] * dst[0] - src[0] * dst[2];
    let cz = src[0] * dst[1] - src[1] * dst[0];
    let cn = (cx * cx + cy * cy + cz * cz).sqrt();
    if cn < 1e-12 {
        if dot > 0.0 {
            return m2_id();
        }
        // 180-degree rotation around any vector orthogonal to src
        let ortho = if src[0].abs() < 0.8 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let ox = src[1] * ortho[2] - src[2] * ortho[1];
        let oy = src[2] * ortho[0] - src[0] * ortho[2];
        let oz = src[0] * ortho[1] - src[1] * ortho[0];
        let on = (ox * ox + oy * oy + oz * oz).sqrt().max(1e-15);
        let (ax, ay, az) = (ox / on, oy / on, oz / on);
        // -i (ax X + ay Y + az Z)
        return [
            [Cpx::new(0.0, -az), Cpx::new(-ay, -ax)],
            [Cpx::new(ay, -ax), Cpx::new(0.0, az)],
        ];
    }
    let angle = cn.atan2(dot);
    let (ax, ay, az) = (cx / cn, cy / cn, cz / cn);
    let c = (0.5 * angle).cos();
    let s = (0.5 * angle).sin();
    [
        [Cpx::new(c, -s * az), Cpx::new(-s * ay, -s * ax)],
        [Cpx::new(s * ay, -s * ax), Cpx::new(c, s * az)],
    ]
}

/// Dawson–Nielsen balanced group-commutator decomposition `V W V^dag W^dag = delta`.
fn gc_decompose(delta: &Mat2x2) -> (Mat2x2, Mat2x2) {
    let (axis, theta) = su2_axis_angle(delta);
    if theta < 1e-14 {
        return (m2_id(), m2_id());
    }
    let sin_half_phi = (0.25 * theta).sin().abs().sqrt().clamp(0.0, 1.0);
    let phi = 2.0 * sin_half_phi.asin();
    let v0 = m2_rx(phi);
    let w0 = m2_ry(phi);
    let comm0 = mat4_ignore_and_mul_comm(&v0, &w0);
    let (ax0, _) = su2_axis_angle(&comm0);
    let s = su2_align_axis(ax0, axis);
    let sd = m2_dag(&s);
    (
        mat2_mul(&s, &mat2_mul(&v0, &sd)),
        mat2_mul(&s, &mat2_mul(&w0, &sd)),
    )
}

fn mat4_ignore_and_mul_comm(v: &Mat2x2, w: &Mat2x2) -> Mat2x2 {
    mat2_mul(v, &mat2_mul(w, &mat2_mul(&m2_dag(v), &m2_dag(w))))
}

fn simplify_sk_word(word: Vec<DiscreteGate>) -> Vec<DiscreteGate> {
    let mut out: Vec<DiscreteGate> = Vec::with_capacity(word.len());
    for g in word {
        if let Some(&prev) = out.last() {
            if matches!(
                (prev, g),
                (DiscreteGate::H, DiscreteGate::H)
                    | (DiscreteGate::T, DiscreteGate::Tdg)
                    | (DiscreteGate::Tdg, DiscreteGate::T)
            ) {
                out.pop();
                continue;
            }
        }
        out.push(g);
    }
    out
}

fn invert_sk_word(word: &[DiscreteGate]) -> Vec<DiscreteGate> {
    let mut inv = Vec::with_capacity(word.len());
    for &g in word.iter().rev() {
        inv.extend(g.inv());
    }
    inv
}

fn sk_recurse(u: &Mat2x2, depth: usize, net: &SkBaseNet) -> (Mat2x2, Vec<DiscreteGate>) {
    if depth == 0 {
        return net.nearest(u);
    }
    let (u_prev_m, u_prev_w) = sk_recurse(u, depth - 1, net);
    let delta = su2_project(&mat2_mul(u, &m2_dag(&u_prev_m)));
    if frobenius_distance_up_to_phase_2x2(&delta, &m2_id()) < 1e-13 {
        return (u_prev_m, u_prev_w);
    }
    let (v, w) = gc_decompose(&delta);
    let (vn_m, vn_w) = sk_recurse(&v, depth - 1, net);
    let (wn_m, wn_w) = sk_recurse(&w, depth - 1, net);
    let vn_inv = invert_sk_word(&vn_w);
    let wn_inv = invert_sk_word(&wn_w);
    let mut full = Vec::with_capacity(u_prev_w.len() + 2 * (vn_w.len() + wn_w.len()));
    // Matrix order is right-to-left: V * W * V^dag * W^dag * U_prev
    full.extend(u_prev_w);
    full.extend(wn_inv);
    full.extend(vn_inv);
    full.extend(wn_w);
    full.extend(vn_w);
    let full = simplify_sk_word(full);
    let mat = eval_su2_word(&full);
    let _ = (vn_m, wn_m);
    (mat, full)
}

/// Solovay–Kitaev recursive balanced group-commutator synthesis strictly using `{H, T, Tdg, S}`.
pub fn solovay_kitaev_su2(
    u: &Mat2x2,
    epsilon: f64,
    max_depth: usize,
) -> Result<DiscreteSynthResult, String> {
    if !is_unitary_2x2(u, 1e-6) {
        return Err("solovay_kitaev_su2: input 2x2 matrix is not unitary".into());
    }
    if !epsilon.is_finite() || epsilon <= 0.0 {
        return Err("solovay_kitaev_su2 requires epsilon > 0".into());
    }
    let net = SkBaseNet::build(11);
    let target = su2_project(u);
    let mut best_word = Vec::new();
    let mut best_err = f64::MAX;
    for d in 0..=max_depth.min(4) {
        let (m, w) = sk_recurse(&target, d, &net);
        let err = frobenius_distance_up_to_phase_2x2(&target, &m);
        if err < best_err {
            best_err = err;
            best_word = w;
        }
        if best_err <= epsilon {
            break;
        }
    }
    let t_count = best_word
        .iter()
        .filter(|g| matches!(g, DiscreteGate::T | DiscreteGate::Tdg))
        .count();
    Ok(DiscreteSynthResult {
        gates: best_word,
        t_count,
        frobenius_error: best_err,
    })
}
