#!/usr/bin/env python3
"""
Track 10A (#182) — Independent SciPy Sparse Direct LU Differential Oracle for `ep-em`.

Independently assembles the 2D and 3D Finite-Volume Laplace-Poisson sparse matrices
from the SHA-256 sealed `em_oracle_dump.json`, solves every boundary-value problem
with `scipy.sparse.linalg.spsolve` (SuperLU direct factorization), and verifies:
  1. SHA-256 seal integrity (fail-closed on 1-byte tamper).
  2. Stratified 2-layer dielectric capacitor vs exact closed-form capacitance (< 1e-8).
  3. 50-ohm FR-4 microstrip C, C0, L, Z0, eps_eff vs `ep-em` (< 1e-5 relative).
  4. Coupled differential microstrip 2x2 Maxwell C, L, Z_even, Z_odd, Z_diff (< 1e-5 relative).
  5. 3D planar superconducting transmon 2x2 Maxwell C matrix & C_diff (< 1e-4 relative).
"""

import hashlib
import json
import math
import sys
import numpy as np
from scipy import sparse
from scipy.sparse.linalg import spsolve

EPS0 = 8.8541878128e-12
MU0 = 1.25663706212e-6


def solve_maxwell_2d_scipy(g):
    xs = np.asarray(g["xs"], dtype=np.float64)
    ys = np.asarray(g["ys"], dtype=np.float64)
    nx, ny = len(xs), len(ys)
    n = nx * ny
    cell_er = np.asarray(g["cellEr"], dtype=np.float64).reshape((ny - 1, nx - 1))
    eff_cond = np.asarray(g["nodeCond"], dtype=np.int32).copy().reshape((ny, nx))

    if g["leftBc"] == "dirichlet_ground":
        eff_cond[:, 0] = np.where(eff_cond[:, 0] < 0, 0, eff_cond[:, 0])
    if g["rightBc"] == "dirichlet_ground":
        eff_cond[:, -1] = np.where(eff_cond[:, -1] < 0, 0, eff_cond[:, -1])
    if g["bottomBc"] == "dirichlet_ground":
        eff_cond[0, :] = np.where(eff_cond[0, :] < 0, 0, eff_cond[0, :])
    if g["topBc"] == "dirichlet_ground":
        eff_cond[-1, :] = np.where(eff_cond[-1, :] < 0, 0, eff_cond[-1, :])

    eff_flat = eff_cond.ravel()
    m = int(eff_flat.max())
    rows, cols, vals = [], [], []

    # Horizontal edges
    dx = xs[1:] - xs[:-1]  # (nx-1,)
    dy_s = np.zeros(ny)
    dy_s[1:] = 0.5 * (ys[1:] - ys[:-1])
    dy_n = np.zeros(ny)
    dy_n[:-1] = 0.5 * (ys[1:] - ys[:-1])

    er_dy = np.zeros((ny, nx - 1))
    er_dy[1:, :] += cell_er * dy_s[1:, None]
    er_dy[:-1, :] += cell_er * dy_n[:-1, None]
    w_x = EPS0 * er_dy / dx[None, :]

    jj, ii = np.meshgrid(np.arange(ny), np.arange(nx - 1), indexing="ij")
    p = (jj * nx + ii).ravel()
    q = (jj * nx + (ii + 1)).ravel()
    wx = w_x.ravel()
    rows.extend([p, q, p, q])
    cols.extend([p, q, q, p])
    vals.extend([wx, wx, -wx, -wx])

    # Vertical edges
    dy = ys[1:] - ys[:-1]  # (ny-1,)
    dx_w = np.zeros(nx)
    dx_w[1:] = 0.5 * (xs[1:] - xs[:-1])
    dx_e = np.zeros(nx)
    dx_e[:-1] = 0.5 * (xs[1:] - xs[:-1])

    er_dx = np.zeros((ny - 1, nx))
    er_dx[:, 1:] += cell_er * dx_w[None, 1:]
    er_dx[:, :-1] += cell_er * dx_e[None, :-1]
    w_y = EPS0 * er_dx / dy[:, None]

    jj, ii = np.meshgrid(np.arange(ny - 1), np.arange(nx), indexing="ij")
    p = (jj * nx + ii).ravel()
    q = ((jj + 1) * nx + ii).ravel()
    wy = w_y.ravel()
    rows.extend([p, q, p, q])
    cols.extend([p, q, q, p])
    vals.extend([wy, wy, -wy, -wy])

    A = sparse.coo_matrix(
        (np.concatenate(vals), (np.concatenate(rows), np.concatenate(cols))),
        shape=(n, n),
    ).tocsc()

    free = np.where(eff_flat < 0)[0]
    fixed = np.where(eff_flat >= 0)[0]
    A_ff = A[free, :][:, free]
    A_fd = A[free, :][:, fixed]

    cap = np.zeros((m, m), dtype=np.float64)
    for k in range(1, m + 1):
        phi = np.zeros(n, dtype=np.float64)
        phi[eff_flat == k] = 1.0
        rhs = -(A_fd @ phi[fixed])
        phi[free] = spsolve(A_ff, rhs)
        flux = A @ phi
        for c in range(1, m + 1):
            cap[c - 1, k - 1] = float(flux[eff_flat == c].sum())
    return cap


def solve_maxwell_3d_scipy(g):
    xs = np.asarray(g["xs"], dtype=np.float64)
    ys = np.asarray(g["ys"], dtype=np.float64)
    zs = np.asarray(g["zs"], dtype=np.float64)
    nx, ny, nz = len(xs), len(ys), len(zs)
    n = nx * ny * nz
    cell_er = np.asarray(g["cellEr"], dtype=np.float64).reshape((nz - 1, ny - 1, nx - 1))
    eff_cond = np.asarray(g["nodeCond"], dtype=np.int32).copy().reshape((nz, ny, nx))

    if g["outerBc"] == "dirichlet_ground":
        for sl in (
            (0, slice(None), slice(None)),
            (-1, slice(None), slice(None)),
            (slice(None), 0, slice(None)),
            (slice(None), -1, slice(None)),
            (slice(None), slice(None), 0),
            (slice(None), slice(None), -1),
        ):
            eff_cond[sl] = np.where(eff_cond[sl] < 0, 0, eff_cond[sl])

    eff_flat = eff_cond.ravel()
    m = int(eff_flat.max())

    dx = xs[1:] - xs[:-1]
    dy = ys[1:] - ys[:-1]
    dz = zs[1:] - zs[:-1]

    dx_m = np.zeros(nx); dx_m[1:] = 0.5 * dx
    dx_p = np.zeros(nx); dx_p[:-1] = 0.5 * dx
    dy_m = np.zeros(ny); dy_m[1:] = 0.5 * dy
    dy_p = np.zeros(ny); dy_p[:-1] = 0.5 * dy
    dz_m = np.zeros(nz); dz_m[1:] = 0.5 * dz
    dz_p = np.zeros(nz); dz_p[:-1] = 0.5 * dz

    rows, cols, vals = [], [], []
    plane = nx * ny

    # X edges: (nz, ny, nx-1)
    er_a = np.zeros((nz, ny, nx - 1))
    er_a[1:, 1:, :] += cell_er * dz_m[1:, None, None] * dy_m[None, 1:, None]
    er_a[1:, :-1, :] += cell_er * dz_m[1:, None, None] * dy_p[None, :-1, None]
    er_a[:-1, 1:, :] += cell_er * dz_p[:-1, None, None] * dy_m[None, 1:, None]
    er_a[:-1, :-1, :] += cell_er * dz_p[:-1, None, None] * dy_p[None, :-1, None]
    wx = (EPS0 * er_a / dx[None, None, :]).ravel()
    kk, jj, ii = np.meshgrid(np.arange(nz), np.arange(ny), np.arange(nx - 1), indexing="ij")
    p = (kk * plane + jj * nx + ii).ravel()
    q = p + 1
    rows.extend([p, q, p, q]); cols.extend([p, q, q, p]); vals.extend([wx, wx, -wx, -wx])

    # Y edges: (nz, ny-1, nx)
    er_a = np.zeros((nz, ny - 1, nx))
    er_a[1:, :, 1:] += cell_er * dz_m[1:, None, None] * dx_m[None, None, 1:]
    er_a[1:, :, :-1] += cell_er * dz_m[1:, None, None] * dx_p[None, None, :-1]
    er_a[:-1, :, 1:] += cell_er * dz_p[:-1, None, None] * dx_m[None, None, 1:]
    er_a[:-1, :, :-1] += cell_er * dz_p[:-1, None, None] * dx_p[None, None, :-1]
    wy = (EPS0 * er_a / dy[None, :, None]).ravel()
    kk, jj, ii = np.meshgrid(np.arange(nz), np.arange(ny - 1), np.arange(nx), indexing="ij")
    p = (kk * plane + jj * nx + ii).ravel()
    q = p + nx
    rows.extend([p, q, p, q]); cols.extend([p, q, q, p]); vals.extend([wy, wy, -wy, -wy])

    # Z edges: (nz-1, ny, nx)
    er_a = np.zeros((nz - 1, ny, nx))
    er_a[:, 1:, 1:] += cell_er * dy_m[None, 1:, None] * dx_m[None, None, 1:]
    er_a[:, 1:, :-1] += cell_er * dy_m[None, 1:, None] * dx_p[None, None, :-1]
    er_a[:, :-1, 1:] += cell_er * dy_p[None, :-1, None] * dx_m[None, None, 1:]
    er_a[:, :-1, :-1] += cell_er * dy_p[None, :-1, None] * dx_p[None, None, :-1]
    wz = (EPS0 * er_a / dz[:, None, None]).ravel()
    kk, jj, ii = np.meshgrid(np.arange(nz - 1), np.arange(ny), np.arange(nx), indexing="ij")
    p = (kk * plane + jj * nx + ii).ravel()
    q = p + plane
    rows.extend([p, q, p, q]); cols.extend([p, q, q, p]); vals.extend([wz, wz, -wz, -wz])

    A = sparse.coo_matrix(
        (np.concatenate(vals), (np.concatenate(rows), np.concatenate(cols))),
        shape=(n, n),
    ).tocsc()

    free = np.where(eff_flat < 0)[0]
    fixed = np.where(eff_flat >= 0)[0]
    A_ff = A[free, :][:, free]
    A_fd = A[free, :][:, fixed]

    cap_f = np.zeros((m, m), dtype=np.float64)
    for k in range(1, m + 1):
        phi = np.zeros(n, dtype=np.float64)
        phi[eff_flat == k] = 1.0
        rhs = -(A_fd @ phi[fixed])
        phi[free] = spsolve(A_ff, rhs)
        flux = A @ phi
        for c in range(1, m + 1):
            cap_f[c - 1, k - 1] = float(flux[eff_flat == c].sum())
    return cap_f * 1e15


def djordjevic_sarkar_dielectric(er_ref, tan_delta_ref, freq_hz):
    """Causal Djordjevic-Sarkar wideband dielectric model matching `ep_em::tline`."""
    if er_ref <= 1.0 or tan_delta_ref <= 0.0 or freq_hz <= 0.0:
        return er_ref, tan_delta_ref
    f_ref = 1.0e9
    f_low = 1.0e3
    f_high = 1.0e12
    ln_band = math.log(f_high / f_low)
    e_double_prime_ref = er_ref * tan_delta_ref
    atan_span_ref = math.atan(f_high / f_ref) - math.atan(f_low / f_ref)
    delta_er = max(0.0, e_double_prime_ref * ln_band / max(atan_span_ref, 1e-6))
    er_inf = max(
        1.0,
        er_ref
        - (delta_er / (2.0 * ln_band))
        * math.log((f_high * f_high + f_ref * f_ref) / (f_low * f_low + f_ref * f_ref)),
    )
    er_f = max(
        1.0,
        er_inf
        + (delta_er / (2.0 * ln_band))
        * math.log((f_high * f_high + freq_hz * freq_hz) / (f_low * f_low + freq_hz * freq_hz)),
    )
    atan_span_f = math.atan(f_high / freq_hz) - math.atan(f_low / freq_hz)
    e_double_prime_f = (delta_er / ln_band) * atan_span_f
    tan_d_f = max(0.0, e_double_prime_f / er_f)
    return er_f, tan_d_f


def effective_dielectric_ref(req):
    if (
        req["kind"] == "microstrip"
        and req["freqGhz"] > 0.0
        and req["substrateEr"] > 1.0
        and req["tanDelta"] > 0.0
    ):
        return djordjevic_sarkar_dielectric(
            req["substrateEr"], req["tanDelta"], req["freqGhz"] * 1e9
        )
    return req["substrateEr"], req["tanDelta"]


def max_substrate_er_rel_err(grid_diel, expected_er):
    cell_er = np.asarray(grid_diel["cellEr"], dtype=np.float64)
    if expected_er == 1.0:
        return float(np.max(np.abs(cell_er - 1.0)))
    diel_cells = cell_er[cell_er != 1.0]
    if diel_cells.size == 0:
        return float("inf")
    return float(np.max(np.abs(diel_cells - expected_er)) / max(abs(expected_er), 1e-18))


def rel_err(a, b):
    return abs(a - b) / max(abs(b), 1e-18)


def main():
    if len(sys.argv) < 2:
        print("Usage: track10a-em-scipy-oracle.py <em_oracle_dump.json>", file=sys.stderr)
        sys.exit(2)

    with open(sys.argv[1], "r", encoding="utf-8") as fh:
        dump = json.load(fh)

    if dump.get("schema") != "ep-em-scipy-oracle/1":
        raise SystemExit(f"FAIL: unexpected schema {dump.get('schema')}")

    payload_json = dump["payloadJson"]
    actual_sha = hashlib.sha256(payload_json.encode("utf-8")).hexdigest()
    if actual_sha != dump["payloadSha256"]:
        raise SystemExit(f"FAIL: SHA-256 mismatch (got {actual_sha}, expected {dump['payloadSha256']})")

    p = json.loads(payload_json)
    checks = []

    # 1. Stratified 2-layer capacitor
    s2 = p["stratified2d"]
    cap_s2 = solve_maxwell_2d_scipy(s2["grid"])
    e_analytic = rel_err(s2["epCapMatrixFPerM"][0][0], s2["analyticCapFPerM"])
    e_scipy = rel_err(s2["epCapMatrixFPerM"][0][0], cap_s2[0, 0])
    checks.append(("stratified_2d_vs_analytic", e_analytic, 1e-8))
    checks.append(("stratified_2d_vs_scipy_spsolve", e_scipy, 1e-8))

    # 2. 50-ohm FR-4 microstrip (causal Djordjevic-Sarkar dispersion + sparse FVM parity)
    ms = p["microstrip50ohm"]
    er_ms_ds, td_ms_ds = effective_dielectric_ref(ms["request"])
    c_ms = solve_maxwell_2d_scipy(ms["gridDiel"])
    c0_ms = solve_maxwell_2d_scipy(ms["gridVac"])
    l_ms = MU0 * EPS0 / c0_ms[0, 0]
    z0_ms = math.sqrt(l_ms / c_ms[0, 0])
    eps_ms = c_ms[0, 0] / c0_ms[0, 0]
    ep_ms = ms["epReport"]
    checks.append(("microstrip_erAtFreq_vs_ds", rel_err(ep_ms["erAtFreq"], er_ms_ds), 1e-12))
    checks.append(("microstrip_tanDelta_vs_ds", rel_err(ep_ms["effectiveTanDelta"], td_ms_ds), 1e-12))
    checks.append(("microstrip_grid_er_vs_ds", max_substrate_er_rel_err(ms["gridDiel"], er_ms_ds), 1e-12))
    checks.append(("microstrip_C_vs_scipy", rel_err(ep_ms["capMatrixPfPerM"][0][0], c_ms[0, 0] * 1e12), 1e-6))
    checks.append(("microstrip_Z0_vs_scipy", rel_err(ep_ms["z0Ohm"], z0_ms), 1e-6))
    checks.append(("microstrip_epsEff_vs_scipy", rel_err(ep_ms["epsEff"], eps_ms), 1e-6))

    # 3. Coupled differential microstrip
    dm = p["diffMicrostrip"]
    er_dm_ds, td_dm_ds = effective_dielectric_ref(dm["request"])
    c_dm = solve_maxwell_2d_scipy(dm["gridDiel"])
    c0_dm = solve_maxwell_2d_scipy(dm["gridVac"])
    l_dm = MU0 * EPS0 * np.linalg.inv(c0_dm)
    c11 = 0.5 * (c_dm[0, 0] + c_dm[1, 1])
    c12 = 0.5 * (c_dm[0, 1] + c_dm[1, 0])
    l11 = 0.5 * (l_dm[0, 0] + l_dm[1, 1])
    l12 = 0.5 * (l_dm[0, 1] + l_dm[1, 0])
    z_even = math.sqrt((l11 + l12) / (c11 + c12))
    z_odd = math.sqrt((l11 - l12) / (c11 - c12))
    ep_dm = dm["epReport"]
    checks.append(("diff_microstrip_erAtFreq_vs_ds", rel_err(ep_dm["erAtFreq"], er_dm_ds), 1e-12))
    checks.append(("diff_microstrip_tanDelta_vs_ds", rel_err(ep_dm["effectiveTanDelta"], td_dm_ds), 1e-12))
    checks.append(("diff_microstrip_grid_er_vs_ds", max_substrate_er_rel_err(dm["gridDiel"], er_dm_ds), 1e-12))
    checks.append(("diff_microstrip_C11_vs_scipy", rel_err(ep_dm["capMatrixPfPerM"][0][0], c_dm[0, 0] * 1e12), 1e-6))
    checks.append(("diff_microstrip_C12_vs_scipy", rel_err(ep_dm["capMatrixPfPerM"][0][1], c_dm[0, 1] * 1e12), 1e-6))
    checks.append(("diff_microstrip_Zeven_vs_scipy", rel_err(ep_dm["zEvenOhm"], z_even), 1e-6))
    checks.append(("diff_microstrip_Zdiff_vs_scipy", rel_err(ep_dm["zDiffOhm"], 2.0 * z_odd), 1e-6))

    # 4. 3D planar superconducting transmon
    tm = p["transmon3d"]
    cap_tm = solve_maxwell_3d_scipy(tm["grid"])
    c_inter = max(0.0, -0.5 * (cap_tm[0, 1] + cap_tm[1, 0]))
    ca_g = max(0.0, cap_tm[0, 0] + cap_tm[0, 1])
    cb_g = max(0.0, cap_tm[1, 1] + cap_tm[1, 0])
    c_diff_ref = c_inter + (ca_g * cb_g) / (ca_g + cb_g)
    ep_tm = tm["epReport"]
    checks.append(("transmon3d_C11_vs_scipy", rel_err(ep_tm["maxwellCapMatrixFf"][0][0], cap_tm[0, 0]), 1e-4))
    checks.append(("transmon3d_C12_vs_scipy", rel_err(ep_tm["maxwellCapMatrixFf"][0][1], cap_tm[0, 1]), 1e-4))
    checks.append(("transmon3d_Cdiff_vs_scipy", rel_err(ep_tm["cDiffFf"], c_diff_ref), 1e-4))

    failed = []
    for name, err, tol in checks:
        ok = math.isfinite(err) and err <= tol
        print(f"[{'PASS' if ok else 'FAIL'}] {name}: rel_err={err:.3e} (tol={tol:.1e})")
        if not ok:
            failed.append((name, err, tol))

    if failed:
        raise SystemExit(f"Track 10A SciPy EM oracle FAILED {len(failed)} check(s)")
    print(f"ALL {len(checks)}/{len(checks)} Track 10A SciPy sparse direct-LU EM checks PASSED.")


if __name__ == "__main__":
    main()