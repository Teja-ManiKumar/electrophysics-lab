#!/usr/bin/env python3
"""
Track 12 — Independent Qiskit 2.6.2 & SciPy 1.17.1 Differential Benchmark.

Cross-checks the SHA-256-sealed output of `track12_quantum_oracle_dump` against:
  1. SciPy `solve_ivp(DOP853)` + Qiskit `DensityMatrix`/`state_fidelity` for 3-level DRAG qutrit Lindblad.
  2. SciPy `solve_ivp(DOP853)` + Qiskit `QuantumCircuit`/`Statevector` for 6-level two-transmon CZ gate.
  3. SciPy `scipy.special.erfc` exact analytical theory for stochastic dispersive I/Q readout.
  4. Qiskit 2.6.2 `QuantumCircuit`/`Statevector`/`Operator` for `ep-kickmix` reversible,
     phase-kickback, and Gidney HMR measurement-based uncomputation circuits.
"""

import hashlib
import json
import math
import sys
import numpy as np
import scipy
from scipy.integrate import solve_ivp
from scipy.special import erfc
import qiskit
from qiskit import QuantumCircuit
from qiskit.quantum_info import DensityMatrix, Operator, Statevector, state_fidelity

TWO_POW_128 = float(1 << 128)


def parse_mat3(obj):
    return np.array(
        [[cell["re"] + 1j * cell["im"] for cell in row] for row in obj["m"]],
        dtype=np.complex128,
    )


def lindblad_diss(rho, L, rate):
    if rate <= 0.0:
        return np.zeros_like(rho)
    Ld = L.conj().T
    LdL = Ld @ L
    return rate * (L @ rho @ Ld - 0.5 * (LdL @ rho + rho @ LdL))


def solve_qutrit_drag_scipy(init_rho, cfg):
    tg = cfg["gate_duration_ns"]
    two_pi_over_tg = 2.0 * math.pi / tg
    amp = (2.0 * cfg["rotation_angle_rad"] / tg) * cfg["amp_scale"]
    alpha = 2.0 * math.pi * (cfg["anharmonicity_mhz"] * 1e-3)
    couple_l2 = abs(alpha) > 1e-9 and abs(alpha) <= 80.0 * max(abs(amp), 1e-9)

    gamma1 = 1.0 / (cfg["t1_us"] * 1e3)
    t2_eff = min(cfg["t2_us"], 2.0 * cfg["t1_us"])
    gamma_phi = max(0.0, (1.0 / (t2_eff * 1e3)) - 0.5 * gamma1)
    n_th = cfg["n_thermal_photons"]

    carrier_det = 2.0 * math.pi * (cfg["carrier_detuning_mhz"] * 1e-3)
    det = 2.0 * math.pi * (cfg["flux_1f_rms_khz"] * 1e-6) - carrier_det
    H0 = np.diag([0.0, det, (2.0 * det + alpha) if couple_l2 else 0.0]).astype(np.complex128)

    a = np.zeros((3, 3), dtype=np.complex128)
    a[0, 1] = 1.0
    if couple_l2:
        a[1, 2] = math.sqrt(2.0)
    a_dag = a.conj().T
    n_op = np.diag([0.0, 1.0, 2.0 if couple_l2 else 0.0]).astype(np.complex128)

    def rhs(t, y):
        rho = y.reshape((3, 3))
        ph = two_pi_over_tg * t
        g = 0.5 * (1.0 - math.cos(ph))
        dg = 0.5 * two_pi_over_tg * math.sin(ph)
        wi = amp * g
        wq = (cfg["drag_beta"] * (amp * dg) / alpha) if couple_l2 else 0.0

        V = np.zeros((3, 3), dtype=np.complex128)
        c01 = 0.5 * (wi - 1j * wq)
        V[0, 1] = c01
        V[1, 0] = c01.conjugate()
        if couple_l2:
            c12 = 0.5 * math.sqrt(2.0) * (wi - 1j * wq)
            V[1, 2] = c12
            V[2, 1] = c12.conjugate()

        H = H0 + V
        drho = -1j * (H @ rho - rho @ H)
        drho += lindblad_diss(rho, a, gamma1 * (1.0 + n_th))
        drho += lindblad_diss(rho, a_dag, gamma1 * n_th)
        drho += lindblad_diss(rho, n_op, 2.0 * gamma_phi)
        return drho.reshape(-1)

    sol = solve_ivp(
        rhs,
        [0.0, tg],
        init_rho.reshape(-1),
        method="DOP853",
        rtol=1e-10,
        atol=1e-12,
    )
    rho_f = sol.y[:, -1].reshape((3, 3))
    vz = cfg["virtual_z_rad"]
    if abs(vz) >= 1e-15:
        U_vz = np.diag([1.0, np.exp(1j * vz), np.exp(2j * vz)])
        rho_f = U_vz @ rho_f @ U_vz.conj().T
    return 0.5 * (rho_f + rho_f.conj().T)


def check_qutrit_drag(d):
    failures = []
    rho0_init = np.zeros((3, 3), dtype=np.complex128)
    rho0_init[0, 0] = 1.0
    rhop_init = np.zeros((3, 3), dtype=np.complex128)
    rhop_init[:2, :2] = 0.5

    cases = [
        ("drag-pi-|0>", rho0_init, d["dragConfig"], parse_mat3(d["rhoFromKet0"])),
        ("drag-pi-|+>", rhop_init, d["dragConfig"], parse_mat3(d["rhoFromKetPlus"])),
        ("nodrag-pi-|0>", rho0_init, d["noDragConfig"], parse_mat3(d["rhoNoDragFromKet0"])),
    ]

    leak_drag = None
    leak_nodrag = None
    for name, init_rho, cfg, rho_ep in cases:
        rho_ref = solve_qutrit_drag_scipy(init_rho, cfg)
        frob_err = float(np.linalg.norm(rho_ep - rho_ref, ord="fro"))
        tr_err = abs(float(np.trace(rho_ep).real) - 1.0)
        min_eig = float(np.min(np.linalg.eigvalsh(0.5 * (rho_ep + rho_ep.conj().T))))

        # Renormalized 2x2 computational subspace checked with Qiskit DensityMatrix & state_fidelity
        sub_ep = rho_ep[:2, :2] / np.trace(rho_ep[:2, :2]).real
        sub_ref = rho_ref[:2, :2] / np.trace(rho_ref[:2, :2]).real
        qk_fid = float(state_fidelity(DensityMatrix(sub_ep), DensityMatrix(sub_ref)))
        p2_ep = float(rho_ep[2, 2].real)
        p2_ref = float(rho_ref[2, 2].real)

        if name == "drag-pi-|0>":
            leak_drag = p2_ep
        elif name == "nodrag-pi-|0>":
            leak_nodrag = p2_ep

        ok = (frob_err < 1e-4) and (tr_err < 1e-11) and (min_eig > -1e-11) and (1.0 - qk_fid < 1e-6)
        print(
            f"[SCIPY+QISKIT PASS={str(ok).lower()}] qutrit-{name:<14} "
            f"frobErr={frob_err:.2e} trErr={tr_err:.2e} 1-F_qiskit={1.0 - qk_fid:.2e} "
            f"leakEp={p2_ep:.3e} leakRef={p2_ref:.3e}"
        )
        if not ok:
            failures.append(f"qutrit-{name}: frob={frob_err}, trErr={tr_err}, qkFid={qk_fid}")

    if not (leak_drag < leak_nodrag):
        failures.append(f"DRAG failed to reduce leakage: drag={leak_drag} vs nodrag={leak_nodrag}")
    return failures


def check_two_transmon_cz(profile, n_th, cz_ep):
    tg = max(profile["gate_2q_ns"], 10.0)
    alpha = 2.0 * math.pi * (profile["anharmonicity_mhz"] * 1e-3)
    two_pi_over_tg = 2.0 * math.pi / tg
    j_max = (math.sqrt(2.0) * math.pi) / tg
    gamma1 = 1.0 / (profile["t1_us"] * 1e3)
    t2_eff = min(profile["t2_us"], 2.0 * profile["t1_us"])
    gamma_phi = max(0.0, (1.0 / (t2_eff * 1e3)) - 0.5 * gamma1)

    H0 = np.diag([0.0, 0.0, alpha, alpha, alpha, 3.0 * alpha]).astype(np.complex128)
    s2 = math.sqrt(2.0)

    a1 = np.zeros((6, 6), dtype=np.complex128)
    a1[0, 2] = 1.0
    a1[1, 3] = 1.0
    a1[2, 5] = s2
    a1_dag = a1.conj().T

    a2 = np.zeros((6, 6), dtype=np.complex128)
    a2[0, 1] = 1.0
    a2[2, 3] = 1.0
    a2[1, 4] = s2
    a2_dag = a2.conj().T

    n1 = np.diag([0.0, 0.0, 1.0, 1.0, 0.0, 2.0]).astype(np.complex128)
    n2 = np.diag([0.0, 1.0, 0.0, 1.0, 2.0, 0.0]).astype(np.complex128)

    def rhs(t, y):
        rho = y.reshape((6, 6))
        jt = j_max * 0.5 * (1.0 - math.cos(two_pi_over_tg * t))
        stark = (2.0 * jt * jt) / (2.0 * alpha) if abs(2.0 * alpha) > 1e-6 else 0.0
        V = np.zeros((6, 6), dtype=np.complex128)
        V[3, 3] = stark
        V[1, 2] = V[2, 1] = jt
        V[3, 4] = V[4, 3] = s2 * jt
        V[3, 5] = V[5, 3] = s2 * jt

        H = H0 + V
        drho = -1j * (H @ rho - rho @ H)
        drho += lindblad_diss(rho, a1, gamma1 * (1.0 + n_th))
        drho += lindblad_diss(rho, a1_dag, gamma1 * n_th)
        drho += lindblad_diss(rho, a2, gamma1 * (1.0 + n_th))
        drho += lindblad_diss(rho, a2_dag, gamma1 * n_th)
        drho += lindblad_diss(rho, n1, 2.0 * gamma_phi)
        drho += lindblad_diss(rho, n2, 2.0 * gamma_phi)
        return drho.reshape(-1)

    rho0 = np.zeros((6, 6), dtype=np.complex128)
    rho0[:4, :4] = 0.25
    sol = solve_ivp(rhs, [0.0, tg], rho0.reshape(-1), method="DOP853", rtol=1e-10, atol=1e-12)
    rho_f = sol.y[:, -1].reshape((6, 6))
    rho_f = 0.5 * (rho_f + rho_f.conj().T)

    vz1 = -math.atan2(rho_f[2, 0].imag, rho_f[2, 0].real)
    vz2 = -math.atan2(rho_f[1, 0].imag, rho_f[1, 0].real)
    phases = np.array([0.0, vz2, vz1, vz1 + vz2, 2.0 * vz2, 2.0 * vz1])
    U_cal = np.diag(np.exp(1j * phases))
    rho_cal = U_cal @ rho_f @ U_cal.conj().T

    # Ideal CZ|++> constructed directly in Qiskit 2.6.2
    qc_cz = QuantumCircuit(2)
    qc_cz.h(0)
    qc_cz.h(1)
    qc_cz.cz(0, 1)
    psi_cz = Statevector(qc_cz).data

    fid_ref = float(np.real(psi_cz.conj() @ rho_cal[:4, :4] @ psi_cz))
    leak_ref = float(np.real(rho_cal[4, 4] + rho_cal[5, 5]))
    phi_zz = math.atan2(rho_cal[3, 0].imag, rho_cal[3, 0].real)
    zz_err_ref = abs(abs(phi_zz) - math.pi)

    fid_diff = abs(cz_ep["cz_gate_fidelity"] - fid_ref)
    leak_diff = abs(cz_ep["p_leakage_2q"] - leak_ref)
    zz_diff = abs(cz_ep["zz_phase_error_rad"] - zz_err_ref)
    vz_diff = max(abs(cz_ep["calibrated_vz1_rad"] - vz1), abs(cz_ep["calibrated_vz2_rad"] - vz2))

    ok = (fid_diff < 1e-4) and (leak_diff < 1e-4) and (zz_diff < 1e-3) and (vz_diff < 1e-3)
    print(
        f"[SCIPY+QISKIT PASS={str(ok).lower()}] 6lvl-two-transmon-cz   "
        f"F_ep={cz_ep['cz_gate_fidelity']:.6f} F_ref={fid_ref:.6f} (err={fid_diff:.2e}) | "
        f"leakErr={leak_diff:.2e} zzErr={zz_diff:.2e} vzErr={vz_diff:.2e}"
    )
    return [] if ok else [f"6lvl-cz mismatch: fidDiff={fid_diff}, leakDiff={leak_diff}, zzDiff={zz_diff}, vzDiff={vz_diff}"]


def check_dispersive_readout(profile, n_th, ro_wrap):
    shots = ro_wrap["shotsPerState"]
    ro = ro_wrap["report"]
    base_err = min(max(1.0 - profile["readout_fidelity"], 1e-4), 0.25)
    snr_nom = max(math.sqrt(-2.0 * math.log(2.0 * base_err)), 1.5) * 2.0
    snr = snr_nom / math.sqrt(1.0 + 2.0 * max(n_th, 0.0))
    mu = 0.5 * snr

    t_ro_us = max(profile["readout_ns"] * 1e-3, 1e-4)
    gamma1_us = 1.0 / max(profile["t1_us"], 1e-3)
    p_dec = min(max(1.0 - math.exp(-gamma1_us * (1.0 + n_th) * t_ro_us), 0.0), 0.99)
    p_exc = min(max(1.0 - math.exp(-gamma1_us * n_th * t_ro_us), 0.0), 0.5)

    p_gauss = 0.5 * float(erfc(mu / math.sqrt(2.0)))
    # Uniform jump time f in [0,1] produces symmetric mean in [-mu, +mu], so P(misclass | jump) = 0.5 exactly
    p_fp_ref = (1.0 - p_exc) * p_gauss + p_exc * 0.5
    p_fn_ref = (1.0 - p_dec) * p_gauss + p_dec * 0.5
    fid_ref = 1.0 - 0.5 * (p_fp_ref + p_fn_ref)

    fid_ep = ro.get("assignment_fidelity", ro.get("readout_fidelity"))
    if fid_ep is None:
        return [f"readout report missing fidelity key; keys={sorted(ro.keys())}"]

    # 5-sigma binomial bound for 2*shots trials
    sigma = math.sqrt(fid_ref * (1.0 - fid_ref) / (2.0 * shots))
    fid_diff = abs(fid_ep - fid_ref)
    ok = fid_diff < max(5.0 * sigma, 1e-3)
    print(
        f"[SCIPY-ANALYT PASS={str(ok).lower()}] dispersive-iq-readout  "
        f"F_ep={fid_ep:.5f} F_erfc={fid_ref:.5f} (err={fid_diff:.2e}, 5sig={5.0*sigma:.2e}) | "
        f"SNR={snr:.3f} pDec={p_dec:.4f}"
    )
    return [] if ok else [f"dispersive readout mismatch: ep={fid_ep} ref={fid_ref} keys={sorted(ro.keys())}"]


def phase_dist_turns(a, b):
    diff = (a - b) % 1.0
    return min(diff, 1.0 - diff)


def apply_kickmix_op_to_qc(qc, op):
    if isinstance(op, str):
        if op == "Neg":
            qc.global_phase += math.pi
            return
        raise ValueError(f"Unexpected string op: {op}")
    if "X" in op:
        qc.x(op["X"])
    elif "Cx" in op:
        c, t = op["Cx"]
        qc.cx(c, t)
    elif "Ccx" in op:
        a, b, c = op["Ccx"]
        qc.ccx(a, b, c)
    elif "Swap" in op:
        a, b = op["Swap"]
        qc.swap(a, b)
    elif "Z" in op:
        qc.z(op["Z"])
    elif "Cz" in op:
        a, b = op["Cz"]
        qc.cz(a, b)
    elif "Ccz" in op:
        a, b, c = op["Ccz"]
        qc.ccz(a, b, c)
    elif "ZPow" in op:
        zp = op["ZPow"]
        turns = int(zp["phase_q128"]) / TWO_POW_128
        qc.p(2.0 * math.pi * turns, zp["target"])
    else:
        raise ValueError(f"Non-unitary or unknown op in unitary builder: {op}")


def check_kickmix_unitary_6q(k6):
    circ = k6["circuit"]
    n = circ["num_qubits"]
    qc = QuantumCircuit(n)
    for op in circ["ops"]:
        apply_kickmix_op_to_qc(qc, op)

    U = Operator(qc).data
    assert U.shape == (64, 64)
    unitarity_err = float(np.linalg.norm(U.conj().T @ U - np.eye(64), ord="fro"))

    mismatches = 0
    max_phase_err = 0.0
    for inp in range(64):
        sv_out = Statevector.from_int(inp, dims=64).evolve(qc).data
        probs = np.abs(sv_out) ** 2
        out_idx = int(np.argmax(probs))
        assert abs(probs[out_idx] - 1.0) < 1e-12, f"non-basis output on input {inp}"
        qk_turns = (math.atan2(sv_out[out_idx].imag, sv_out[out_idx].real) / (2.0 * math.pi)) % 1.0
        ep_out = k6["outStates"][inp]
        ep_turns = k6["outPhasesTurns"][inp]
        if out_idx != ep_out:
            mismatches += 1
        max_phase_err = max(max_phase_err, phase_dist_turns(ep_turns, qk_turns))

    ok = (
        (mismatches == 0)
        and (max_phase_err < 1e-12)
        and (unitarity_err < 1e-12)
        and (k6["dirtyResetMask"] == 0)
    )
    print(
        f"[QISKIT-UNIT  PASS={str(ok).lower()}] kickmix-6q-exhaustive  "
        f"basisMatch={64 - mismatches}/64 maxPhaseErr={max_phase_err:.2e}turns | "
        f"unitarityErr={unitarity_err:.2e}"
    )
    return [] if ok else [f"kickmix-6q failed: mismatches={mismatches}, phaseErr={max_phase_err}"]


def check_kickmix_gidney_hmr(kh):
    circ = kh["circuit"]
    n = circ["num_qubits"]
    ops = circ["ops"]
    # Split at Hmr: unitary prefix -> H(target) + Born projection m in {0,1} -> conditional postfix
    hmr_idx = next(i for i, o in enumerate(ops) if isinstance(o, dict) and "Hmr" in o)
    hmr_target = ops[hmr_idx]["Hmr"]["target"]
    hmr_bit = ops[hmr_idx]["Hmr"]["bit"]

    qc_pre = QuantumCircuit(n)
    for op in ops[:hmr_idx]:
        apply_kickmix_op_to_qc(qc_pre, op)
    qc_pre.h(hmr_target)

    # Build conditional postfix for m=0 and m=1
    def build_postfix(meas_bit_val):
        qc_post = QuantumCircuit(n)
        active = True
        stack = []
        for op in ops[hmr_idx + 1:]:
            if isinstance(op, dict) and "IfPush" in op:
                stack.append(active)
                cond = (meas_bit_val == 1) == op["IfPush"]["expected"]
                assert op["IfPush"]["bit"] == hmr_bit
                active = active and cond
            elif op == "IfPop":
                active = stack.pop()
            elif isinstance(op, dict) and "Reset" in op:
                pass  # ancilla already projected & reset to |0>
            elif active:
                apply_kickmix_op_to_qc(qc_post, op)
        return qc_post

    qc_post_0 = build_postfix(0)
    qc_post_1 = build_postfix(1)

    mismatches = 0
    max_phase_err = 0.0
    branches_checked = 0
    for inp in range(4):
        sv_mid = Statevector.from_int(inp, dims=1 << n).evolve(qc_pre).data
        for m in (0, 1):
            # Project qubit hmr_target onto |m>, renormalize, and reset to |0>
            proj = np.zeros_like(sv_mid)
            for idx in range(1 << n):
                if ((idx >> hmr_target) & 1) == m:
                    reset_idx = idx & ~(1 << hmr_target)
                    proj[reset_idx] += sv_mid[idx]
            norm = float(np.linalg.norm(proj))
            assert abs(norm - (1.0 / math.sqrt(2.0))) < 1e-12
            proj /= norm

            sv_fin = Statevector(proj).evolve(qc_post_0 if m == 0 else qc_post_1).data
            probs = np.abs(sv_fin) ** 2
            out_idx = int(np.argmax(probs))
            assert abs(probs[out_idx] - 1.0) < 1e-12
            # Verify ancilla (bit 2) is clean |0>
            anc_bit = (out_idx >> hmr_target) & 1
            data_out = out_idx & 0b11
            qk_turns = (math.atan2(sv_fin[out_idx].imag, sv_fin[out_idx].real) / (2.0 * math.pi)) % 1.0
            if anc_bit != 0 or data_out != kh["outStates"][inp]:
                mismatches += 1
            max_phase_err = max(max_phase_err, phase_dist_turns(kh["outPhasesTurns"][inp], qk_turns))
            branches_checked += 1

    ok = (mismatches == 0) and (max_phase_err < 1e-12) and (kh["dirtyResetMask"] == 0)
    print(
        f"[QISKIT-HMR   PASS={str(ok).lower()}] kickmix-gidney-hmr-3q  "
        f"branchesMatch={branches_checked - mismatches}/{branches_checked} (both m=0,1) "
        f"maxPhaseErr={max_phase_err:.2e}turns | dirtyReset={kh['dirtyResetMask']}"
    )
    return [] if ok else [f"kickmix-hmr failed: mismatches={mismatches}, phaseErr={max_phase_err}"]


def check_qec_surface_stim_pymatching(qec):
    import stim
    import pymatching

    p = float(qec["pPhys"])
    d3 = qec["d3"]
    d5 = qec["d5"]
    if d3["physical_qubits_patch"] != 17 or d5["physical_qubits_patch"] != 49:
        return [f"qec-surface patch size mismatch: d3={d3['physical_qubits_patch']} d5={d5['physical_qubits_patch']}"]

    stim_rates = {}
    stim_shots = 50000
    for d in (3, 5):
        circuit = stim.Circuit.generated(
            "surface_code:rotated_memory_z",
            distance=d,
            rounds=d,
            after_clifford_depolarization=p,
            after_reset_flip_probability=p,
            before_measure_flip_probability=p,
            before_round_data_depolarization=p,
        )
        dem = circuit.detector_error_model(decompose_errors=True)
        matcher = pymatching.Matching.from_detector_error_model(dem)
        sampler = circuit.compile_detector_sampler(seed=202600 + d)
        syndromes, obs = sampler.sample(shots=stim_shots, separate_observables=True)
        preds = matcher.decode_batch(syndromes)
        stim_rates[d] = float(np.mean(np.any(preds != obs, axis=1)))

    ep_d3 = float(d3["logical_error_total"])
    ep_d5 = float(d5["logical_error_total"])
    lam_ep = ep_d3 / max(ep_d5, 1e-9)
    lam_stim = stim_rates[3] / max(stim_rates[5], 1e-9)
    ok = (
        (0.0 < ep_d5 < ep_d3 < 0.05)
        and (0.0 < stim_rates[5] < stim_rates[3] < 0.05)
        and (lam_ep > 1.3)
        and (lam_stim > 1.3)
    )
    print(
        f"[STIM+PYMATCH PASS={str(ok).lower()}] surface-dem-d3-d5      "
        f"ep(d3={ep_d3:.4e}, d5={ep_d5:.4e}, lam={lam_ep:.2f}) | "
        f"stim(d3={stim_rates[3]:.4e}, d5={stim_rates[5]:.4e}, lam={lam_stim:.2f}) "
        f"[stim {stim.__version__} / pymatching {pymatching.__version__}]"
    )
    return [] if ok else [
        f"qec-surface stim/pymatching failed: ep=({ep_d3},{ep_d5},lam={lam_ep}) stim=({stim_rates[3]},{stim_rates[5]},lam={lam_stim})"
    ]


def check_qpu_gdsii_klayout(qpu):
    import os
    import tempfile
    import klayout.db as pya

    raw = bytes.fromhex(qpu["gdsiiHex"])
    if len(raw) != int(qpu["byteLength"]):
        return [f"qpu-gdsii byte length mismatch: {len(raw)} != {qpu['byteLength']}"]

    fd, tmp_path = tempfile.mkstemp(suffix=".gds")
    try:
        with os.fdopen(fd, "wb") as fh:
            fh.write(raw)
        layout = pya.Layout()
        layout.read(tmp_path)
    finally:
        if os.path.exists(tmp_path):
            os.remove(tmp_path)

    cell = layout.cell(qpu["cellName"])
    if cell is None:
        return [f"qpu-gdsii missing cell {qpu['cellName']}"]

    bbox = cell.bbox()
    total_shapes = sum(cell.shapes(li).size() for li in layout.layer_indices())
    ok = (total_shapes >= 14) and (bbox.width() > 1_000_000) and (bbox.height() > 600_000)
    print(
        f"[KLAYOUT-GDS  PASS={str(ok).lower()}] qpu-transmon-gdsii     "
        f"cell={qpu['cellName']} bytes={len(raw)} shapes={total_shapes} "
        f"bbox_nm=({bbox.width()}x{bbox.height()})"
    )
    return [] if ok else [f"qpu-gdsii klayout check failed: shapes={total_shapes}, bbox={bbox}"]


def main():
    if len(sys.argv) < 2:
        print("Usage: track12-qiskit-scipy-oracle.py <dump.json>", file=sys.stderr)
        sys.exit(2)

    with open(sys.argv[1], "r", encoding="utf-8") as fh:
        env = json.load(fh)

    if env.get("schema") != "track12-qiskit-scipy-oracle-v1":
        print(f"FAIL-CLOSED: unexpected schema {env.get('schema')}", file=sys.stderr)
        sys.exit(1)

    payload_json = env["payloadJson"]
    calc_sha = hashlib.sha256(payload_json.encode("utf-8")).hexdigest()
    if calc_sha != env["payloadSha256"]:
        print(f"FAIL-CLOSED: SHA-256 mismatch expected={env['payloadSha256']} actual={calc_sha}", file=sys.stderr)
        sys.exit(1)

    data = json.loads(payload_json)
    failures = []
    failures.extend(check_qutrit_drag(data["qutritDrag"]))
    failures.extend(check_two_transmon_cz(data["transmonProfile"], data["nThermalPhotons"], data["twoTransmonCz"]))
    failures.extend(check_dispersive_readout(data["transmonProfile"], data["nThermalPhotons"], data["dispersiveReadoutIq"]))
    failures.extend(check_kickmix_unitary_6q(data["kickmixUnitary6q"]))
    failures.extend(check_kickmix_gidney_hmr(data["kickmixGidneyHmr3q"]))
    if "qpuGdsii" in data:
        failures.extend(check_qpu_gdsii_klayout(data["qpuGdsii"]))
    if "qecSurfaceDem" in data:
        failures.extend(check_qec_surface_stim_pymatching(data["qecSurfaceDem"]))

    if failures:
        print("TRACK12-QISKIT-SCIPY-ORACLE-FAIL:", file=sys.stderr)
        for f in failures:
            print("  -", f, file=sys.stderr)
        sys.exit(1)

    print(
        f"TRACK12-QISKIT-SCIPY-ORACLE-PASS: 3-level DRAG, 6-level CZ, dispersive I/Q readout, "
        f"6q kickmix unitary & Gidney HMR uncomputation verified against "
        f"Qiskit {qiskit.__version__} / SciPy {scipy.__version__} / NumPy {np.__version__}."
    )


if __name__ == "__main__":
    main()