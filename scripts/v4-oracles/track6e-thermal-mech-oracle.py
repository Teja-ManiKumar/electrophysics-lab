#!/usr/bin/env python3
"""
Track 6E — Independent Python/SciPy Differential Oracle for `ep-thermal` & `ep-mech`.

Verifies the SHA-256-sealed dump from `thermal_mech_oracle_dump` against:
  1. 2D Dirichlet+convection thermal PDE: `scipy.sparse.linalg.splu` exact discrete BE
     parity (< 1e-10 K) + `spsolve`/`expm_multiply` continuous PDE reference (< 2%).
  2. 2D Insulated Neumann thermal PDE: `scipy.sparse.linalg.splu` exact discrete BE
     parity (< 1e-10 K) + exact discrete energy conservation (< 1e-11) + `expm_multiply`.
  3. Dilution cryostat (Bluefors XLD400): `scipy.integrate.solve_ivp(Radau)` ODE
     integration for exact 12 mW non-quench cooling and 0.80 W quench + Al Tc BCS collapse.
  4. Coupled DC motor transient: `scipy.integrate.solve_ivp(Radau)` 4-state nonlinear
     ODE `[i, omega, theta, T_coil]` vs symplectic midpoint checkpoints + energy conservation.
  5. Locked-rotor stall negative control: `solve_ivp(Radau)` TCR self-limiting current
     + overtemp (> 130 C) and fail-closed `MECH_COIL_OVERTEMP` / `MECH_ROTOR_STALLED`.
  6. Heatsink enclosure forced vs still-air overload negative control + 200x200 admission gate.
"""

import hashlib
import json
import math
import sys
import numpy as np
import scipy
from scipy import sparse
from scipy.sparse.linalg import expm_multiply, splu, spsolve
from scipy.integrate import solve_ivp


def check_thermal_2d_dirichlet(c):
    nx, ny = c["nx"], c["ny"]
    dx, thick = c["dxM"], c["thicknessM"]
    rho_c, k = c["rhoC"], c["k"]
    amb, h_conv = c["ambientK"], c["hConv"]
    dt, steps = c["dt"], c["steps"]
    power = np.asarray(c["powerW"], dtype=np.float64)
    ep_temp = np.asarray(c["finalTempK"], dtype=np.float64)

    ix, iy = nx - 2, ny - 2
    n = ix * iy
    coeff = (k / rho_c) / (dx * dx)
    conv = h_conv / (rho_c * thick)
    inv_cap = 1.0 / (rho_c * dx * dx * thick)

    rows, cols, vals = [], [], []
    b_cont = np.zeros(n, dtype=np.float64)

    for y in range(iy):
        for x in range(ix):
            i = y * ix + x
            gi = (y + 1) * nx + (x + 1)
            pinned = (1 if x == 0 else 0) + (1 if x + 1 == ix else 0) + (1 if y == 0 else 0) + (1 if y + 1 == iy else 0)
            rows.append(i); cols.append(i); vals.append(conv + 4.0 * coeff)
            if x > 0:
                rows.append(i); cols.append(i - 1); vals.append(-coeff)
            if x + 1 < ix:
                rows.append(i); cols.append(i + 1); vals.append(-coeff)
            if y > 0:
                rows.append(i); cols.append(i - ix); vals.append(-coeff)
            if y + 1 < iy:
                rows.append(i); cols.append(i + ix); vals.append(-coeff)
            b_cont[i] = power[gi] * inv_cap + conv * amb + coeff * pinned * amb

    A = sparse.csc_matrix((vals, (rows, cols)), shape=(n, n))
    M = sparse.eye(n, format="csc") + dt * A
    lu = splu(M)

    t_int = np.full(n, amb, dtype=np.float64)
    for _ in range(steps):
        t_int = lu.solve(t_int + dt * b_cont)

    ref_be = np.full((ny, nx), amb, dtype=np.float64)
    ref_be[1:-1, 1:-1] = t_int.reshape((iy, ix))
    be_max_err = float(np.max(np.abs(ep_temp - ref_be.ravel())))

    # Exact continuous-time PDE solution via steady-state + matrix exponential
    t_total = dt * steps
    t_ss = spsolve(A, b_cont)
    t_cont_int = t_ss + expm_multiply(-t_total * A, np.full(n, amb) - t_ss)
    ep_int = ep_temp.reshape((ny, nx))[1:-1, 1:-1].ravel()
    cont_max_err = float(np.max(np.abs(ep_int - t_cont_int)))
    cont_rel_err = cont_max_err / max(1.0, float(np.max(t_cont_int - amb)))

    ok = (be_max_err < 1e-10) and (cont_rel_err < 0.02)
    print(
        f"[SCIPY-PDE PASS={str(ok).lower()}] thermal-2d-dirichlet-be   "
        f"spluMaxErr={be_max_err:.2e}K | expmContMaxErr={cont_max_err:.3e}K ({cont_rel_err*100:.3f}%) | "
        f"Tmax={c['maxTempK']:.3f}K"
    )
    return [] if ok else [f"thermal-2d-dirichlet-be failed: be_max_err={be_max_err}, cont_rel_err={cont_rel_err}"]


def check_thermal_2d_insulated(c):
    nx, ny = c["nx"], c["ny"]
    dx, rho_c, k = c["dxM"], c["rhoC"], c["k"]
    dt, steps = c["dt"], c["steps"]
    t0 = np.asarray(c["initialTempK"], dtype=np.float64)
    ep_temp = np.asarray(c["finalTempK"], dtype=np.float64)

    n = nx * ny
    coeff = (k / rho_c) / (dx * dx)
    rows, cols, vals = [], [], []
    for y in range(ny):
        for x in range(nx):
            i = y * nx + x
            nbrs = []
            if x > 0: nbrs.append(i - 1)
            if x + 1 < nx: nbrs.append(i + 1)
            if y > 0: nbrs.append(i - nx)
            if y + 1 < ny: nbrs.append(i + nx)
            rows.append(i); cols.append(i); vals.append(len(nbrs) * coeff)
            for j in nbrs:
                rows.append(i); cols.append(j); vals.append(-coeff)

    A = sparse.csc_matrix((vals, (rows, cols)), shape=(n, n))
    lu = splu(sparse.eye(n, format="csc") + dt * A)
    t_be = t0.copy()
    for _ in range(steps):
        t_be = lu.solve(t_be)

    be_max_err = float(np.max(np.abs(ep_temp - t_be)))
    t_cont = expm_multiply(-(dt * steps) * A, t0)
    cont_max_err = float(np.max(np.abs(ep_temp - t_cont)))
    energy_rel_err = abs(c["energyEndJ"] / c["energyStartJ"] - 1.0)

    ok = (be_max_err < 1e-10) and (energy_rel_err < 1e-11) and (cont_max_err < 0.25)
    print(
        f"[SCIPY-PDE PASS={str(ok).lower()}] thermal-2d-insulated-be   "
        f"spluMaxErr={be_max_err:.2e}K | dE/E={energy_rel_err:.2e} | expmContMaxErr={cont_max_err:.3e}K"
    )
    return [] if ok else [f"thermal-2d-insulated-be failed: be={be_max_err}, dE={energy_rel_err}, cont={cont_max_err}"]


def check_cryo_dilution(c):
    spec = c["spec"]
    q15, q100, q4k = spec["stage15mKW"], spec["stage100mKW"], spec["stage4KW"]
    tc_al = spec["alTransitionK"]
    c_th = c["cTh"]

    def q_cool(t_k):
        if t_k <= 0.1:
            f = max(t_k, 1e-6) / 0.1
            return max(q15, q100 * f * f)
        if t_k <= 4.0:
            return q100 + (q4k - q100) * (t_k - 0.1) / 3.9
        return q4k

    failures = []

    # 1. Nominal exact-boundary cooling (12 mW -> no quench, settles near 34.64 mK)
    nom = c["nominal"]
    t_end_nom = nom["dt"] * nom["steps"]
    sol_nom = solve_ivp(
        lambda _t, y: [(nom["loadW"] - q_cool(y[0])) / c_th],
        [0.0, t_end_nom],
        [nom["initialK"]],
        method="Radau",
        rtol=1e-10,
        atol=1e-12,
    )
    nom_ref_k = float(sol_nom.y[0, -1])
    nom_err_k = abs(nom["finalTempK"] - nom_ref_k)
    nom_ok = (
        (nom_err_k < 1e-3)
        and (nom["isQuench"] is False)
        and (nom["superconductingCollapsed"] is False)
        and abs(nom["t1EffUs"] - 120.0) < 1e-12
    )
    print(
        f"[SCIPY-ODE PASS={str(nom_ok).lower()}] cryo-nominal-12mW-bound   "
        f"epT={nom['finalTempK']*1e3:.3f}mK refT={nom_ref_k*1e3:.3f}mK err={nom_err_k:.2e}K | quench=false"
    )
    if not nom_ok:
        failures.append(f"cryo-nominal failed: err={nom_err_k}, quench={nom['isQuench']}")

    # 2. Overload quench (0.80 W -> quench=true, warms above Al Tc, BCS coherence collapse)
    q = c["quenchNegctrl"]
    t_end_q = q["dt"] * q["steps"]
    sol_q = solve_ivp(
        lambda _t, y: [(q["loadW"] - q_cool(y[0])) / c_th],
        [0.0, t_end_q],
        [q["initialK"]],
        method="Radau",
        rtol=1e-10,
        atol=1e-12,
    )
    q_ref_k = float(sol_q.y[0, -1])
    q_err_k = abs(q["finalTempK"] - q_ref_k)
    expected_t1 = max(1e-3, q["t1InUs"] * ((tc_al / q["finalTempK"]) ** 3))
    expected_t2 = max(1e-3, q["t2InUs"] * ((tc_al / q["finalTempK"]) ** 3))
    bcs_err = max(abs(q["t1EffUs"] - expected_t1), abs(q["t2EffUs"] - expected_t2))
    q_ok = (
        (q_err_k < 5e-3)
        and (q["finalTempK"] > tc_al)
        and (q["isQuench"] is True)
        and (q["superconductingCollapsed"] is True)
        and (bcs_err < 1e-11)
    )
    print(
        f"[SCIPY-ODE PASS={str(q_ok).lower()}] cryo-quench-0.80W-negctrl "
        f"epT={q['finalTempK']:.4f}K refT={q_ref_k:.4f}K err={q_err_k:.2e}K | "
        f"T1={q['t1EffUs']:.2f}us bcsErr={bcs_err:.2e}"
    )
    if not q_ok:
        failures.append(f"cryo-quench failed: err={q_err_k}, bcs_err={bcs_err}, collapsed={q['superconductingCollapsed']}")

    return failures


def check_mech_dc_motor(c):
    p = c["params"]
    v_sup = c["vSupplyV"]
    tau_ext = c["tauExtNm"]
    checkpoints = c["checkpoints"]
    t_eval = [cp["timeS"] for cp in checkpoints]

    def r_at(temp_c):
        return p["r_ohm"] * max(0.2, 1.0 + p["alpha_cu_per_c"] * (temp_c - p["t_ref_c"]))

    def rhs(_t, y):
        i, w, _th, tc = y
        r = r_at(tc)
        di = (v_sup - r * i - p["k_e_vs_per_rad"] * w) / p["l_h"]
        dw = (
            p["k_t_nm_per_a"] * i
            - p["damping_nm_s_per_rad"] * w
            - p["fan_quad_k_nm_s2_per_rad2"] * w * abs(w)
            - tau_ext
        ) / p["inertia_kg_m2"]
        dth = w
        dtc = (r * i * i - (tc - p["t_amb_c"]) / p["r_th_c_per_w"]) / p["c_th_j_per_c"]
        return [di, dw, dth, dtc]

    sol = solve_ivp(rhs, [0.0, t_eval[-1]], [0.0, 0.0, 0.0, p["t_amb_c"]], method="Radau", t_eval=t_eval, rtol=1e-10, atol=1e-12)

    max_i_err = max(abs(cp["currentA"] - float(sol.y[0, idx])) for idx, cp in enumerate(checkpoints))
    max_w_err = max(abs(cp["omegaRadS"] - float(sol.y[1, idx])) for idx, cp in enumerate(checkpoints))
    max_th_err = max(abs(cp["angleRad"] - float(sol.y[2, idx])) for idx, cp in enumerate(checkpoints))
    max_tc_err = max(abs(cp["coilTempC"] - float(sol.y[3, idx])) for idx, cp in enumerate(checkpoints))
    max_e_err = max(cp["energyRelErr"] for cp in checkpoints)

    ok = (
        (max_i_err < 1e-3)
        and (max_w_err < 0.1)
        and (max_th_err < 1e-2)
        and (max_tc_err < 5e-3)
        and (max_e_err < 1e-10)
        and (c["overtempFault"] is False)
        and (len(c["traceSha256"]) == 64)
    )
    print(
        f"[SCIPY-ODE PASS={str(ok).lower()}] mech-dc-motor-coupled     "
        f"maxIErr={max_i_err:.2e}A maxWErr={max_w_err:.2e}rad/s maxTErr={max_tc_err:.2e}C | "
        f"dE/E={max_e_err:.2e} RPM={checkpoints[-1]['rpm']:.1f}"
    )
    return [] if ok else [f"mech-dc-motor failed: i={max_i_err}, w={max_w_err}, tc={max_tc_err}, e={max_e_err}"]


def check_mech_locked_rotor(c):
    p = c["params"]
    v_sup = c["vSupplyV"]
    t_end = c["dtS"] * c["steps"]

    def r_at(temp_c):
        return p["r_ohm"] * max(0.2, 1.0 + p["alpha_cu_per_c"] * (temp_c - p["t_ref_c"]))

    def rhs(_t, y):
        i, tc = y
        r = r_at(tc)
        di = (v_sup - r * i) / p["l_h"]
        dtc = (r * i * i - (tc - p["t_amb_c"]) / p["r_th_c_per_w"]) / p["c_th_j_per_c"]
        return [di, dtc]

    sol = solve_ivp(rhs, [0.0, t_end], [0.0, p["t_amb_c"]], method="Radau", rtol=1e-10, atol=1e-12)
    ref_i = float(sol.y[0, -1])
    ref_tc = float(sol.y[1, -1])
    i_err = abs(c["finalCurrentA"] - ref_i)
    tc_err = abs(c["finalCoilTempC"] - ref_tc)

    codes = set(c["failureCodes"])
    ok = (
        (i_err < 1e-3)
        and (tc_err < 0.05)
        and (c["finalOmegaRadS"] == 0.0)
        and (c["finalCoilTempC"] > p["max_coil_temp_c"])
        and (c["overtempFault"] is True)
        and ("MECH_COIL_OVERTEMP" in codes)
        and ("MECH_ROTOR_STALLED" in codes)
        and c["physicalQualification"].startswith("UNQUALIFIED_NO_GO")
    )
    print(
        f"[SCIPY-ODE PASS={str(ok).lower()}] mech-locked-rotor-negctrl "
        f"epT={c['finalCoilTempC']:.2f}C refT={ref_tc:.2f}C err={tc_err:.2e}C | "
        f"I={c['finalCurrentA']:.4f}A (err={i_err:.2e}A) faults={sorted(codes)}"
    )
    return [] if ok else [f"mech-locked-rotor failed: i_err={i_err}, tc_err={tc_err}, codes={codes}"]


def check_enclosure_and_admission(enc_c, adm_c):
    p = enc_c["params"]
    failures = []

    def eval_ref(power_w, airflow):
        v_norm = airflow / max(p["v_char_m_per_s"], 1e-3)
        r_sa = p["r_sa_min_c_per_w"] + (p["r_sa_still_c_per_w"] - p["r_sa_min_c_per_w"]) / (1.0 + math.sqrt(v_norm))
        r_ja = p["r_jc_c_per_w"] + p["r_cs_c_per_w"] + r_sa
        return p["t_amb_c"] + power_w * r_ja

    f_ref = eval_ref(enc_c["forced"]["powerW"], enc_c["forced"]["airflowMS"])
    s_ref = eval_ref(enc_c["stillAirNegctrl"]["powerW"], enc_c["stillAirNegctrl"]["airflowMS"])
    err = max(abs(enc_c["forced"]["junctionTempC"] - f_ref), abs(enc_c["stillAirNegctrl"]["junctionTempC"] - s_ref))
    ok = (
        (err < 1e-12)
        and (enc_c["forced"]["vaultFlagCount"] == 0)
        and (enc_c["stillAirNegctrl"]["vaultFlagCount"] > 0)
        and (adm_c["oversizeGridRefused"] is True)
    )
    print(
        f"[SCIPY-CHK PASS={str(ok).lower()}] mech-enclosure+admission  "
        f"TjForced={enc_c['forced']['junctionTempC']:.2f}C(flags=0) "
        f"TjStill={enc_c['stillAirNegctrl']['junctionTempC']:.2f}C(flags={enc_c['stillAirNegctrl']['vaultFlagCount']}) "
        f"err={err:.2e}C | oversizeRefused={adm_c['oversizeGridRefused']}"
    )
    if not ok:
        failures.append(f"enclosure/admission failed: err={err}, forcedFlags={enc_c['forced']['vaultFlagCount']}, stillFlags={enc_c['stillAirNegctrl']['vaultFlagCount']}")
    return failures


def main():
    if len(sys.argv) < 2:
        print("Usage: track6e-thermal-mech-oracle.py <dump.json>", file=sys.stderr)
        sys.exit(2)

    with open(sys.argv[1], "r", encoding="utf-8") as fh:
        env = json.load(fh)

    payload_json = env["payloadJson"]
    calc_sha = hashlib.sha256(payload_json.encode("utf-8")).hexdigest()
    if calc_sha != env["payloadSha256"]:
        print(f"FAIL-CLOSED: SHA-256 mismatch expected={env['payloadSha256']} actual={calc_sha}", file=sys.stderr)
        sys.exit(1)

    data = json.loads(payload_json)
    failures = []
    failures.extend(check_thermal_2d_dirichlet(data["thermal2dDirichlet"]))
    failures.extend(check_thermal_2d_insulated(data["thermal2dInsulated"]))
    failures.extend(check_cryo_dilution(data["cryoDilution"]))
    failures.extend(check_mech_dc_motor(data["mechDcMotor"]))
    failures.extend(check_mech_locked_rotor(data["mechLockedRotorNegctrl"]))
    failures.extend(check_enclosure_and_admission(data["mechEnclosure"], data["thermalAdmissionNegctrl"]))

    if failures:
        print("TRACK6E-THERMAL-MECH-ORACLE-FAIL:", file=sys.stderr)
        for f in failures:
            print("  -", f, file=sys.stderr)
        sys.exit(1)

    print(
        f"TRACK6E-THERMAL-MECH-ORACLE-PASS: 6 ep-thermal/ep-mech PDE, cryo-quench & symplectic motor benchmarks + "
        f"3 fail-closed negative controls verified against SciPy {scipy.__version__} / NumPy {np.__version__}."
    )


if __name__ == "__main__":
    main()