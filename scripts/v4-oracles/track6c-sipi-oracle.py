#!/usr/bin/env python3
"""
Track 6C — Independent Python/NumPy Differential Oracle for `ep-pcb` SI/PI,
RF Transmission-Line S-Parameters, Multi-Decap PDN Impedance, and JLCPCB
Manufacturing Archive Integrity.

Zero code shared with Rust `ep-pcb`. Recomputes from first principles:
  1. Hammerstad-Jensen microstrip (er_eff, Z0) and Waddell edge-coupled
     differential impedance (k_c, Z_diff, propagation skew).
  2. 2-port complex ABCD matrix -> S11/S21 across all frequency points using
     copper resistivity rho(T), skin depth delta(f), conductor attenuation
     alpha_c(f), dielectric attenuation alpha_d(f), and phase constant beta(f),
     plus strict passivity (|S11|^2 + |S21|^2 <= 1 + 1e-9) and roll-off.
  3. Parallel multi-branch PDN impedance |Z(f)| across 10 kHz .. 1 GHz
     (VRM RL || plane RLC || all decoupling capacitors) and target-impedance
     pass/fail gating (including overload negative control).
  4. JLCPCB ZIP CRC-32 integrity, RS-274X Gerber syntax, Excellon drill,
     and BOM/CPL CSV completeness.
"""

import argparse
import base64
import io
import json
import math
import zipfile
from pathlib import Path
import numpy as np

C0 = 299_792_458.0
MU0 = 4.0e-7 * math.pi
RHO_CU_20C = 1.68e-8
ALPHA_CU_PER_K = 0.00393


def gf(obj: dict, camel: str, snake: str, default=None):
    if camel in obj:
        return obj[camel]
    if snake in obj:
        return obj[snake]
    if default is not None:
        return default
    raise KeyError(f"Missing key '{camel}' / '{snake}' in {list(obj.keys())}")


def copper_resistivity(temp_c: float) -> float:
    return RHO_CU_20C * max(0.1, 1.0 + ALPHA_CU_PER_K * (temp_c - 20.0))


def trace_ac_resistance(length_m: float, width_m: float, thick_m: float, freq_hz: np.ndarray, temp_c: float) -> np.ndarray:
    rho = copper_resistivity(temp_c)
    r_dc = rho * length_m / max(1e-18, width_m * thick_m)
    delta = np.sqrt(rho / (math.pi * np.maximum(1.0, freq_hz) * MU0))
    ratio = thick_m / (2.0 * delta)
    return np.where(delta >= 0.5 * thick_m, r_dc, r_dc * (1.0 + 0.5 * (ratio - 1.0)))


def hammerstad_jensen(width_m: float, height_m: float, er: float) -> tuple[float, float]:
    u = max(1e-4, width_m / max(1e-9, height_m))
    er_eff = 0.5 * (er + 1.0) + 0.5 * (er - 1.0) * ((1.0 + 12.0 / u) ** -0.5)
    sq = math.sqrt(er_eff)
    if u < 1.0:
        z0 = (60.0 / sq) * math.log(8.0 / u + 0.25 * u)
    else:
        z0 = (120.0 * math.pi) / (sq * (u + 1.393 + 0.667 * math.log(u + 1.444)))
    return er_eff, z0


def audit_jlcpcb_zip(zip_b64: str, expected_fp_count: int) -> dict:
    raw = base64.b64decode(zip_b64)
    zf = zipfile.ZipFile(io.BytesIO(raw), "r")
    bad_member = zf.testzip()
    if bad_member is not None:
        raise AssertionError(f"JLCPCB ZIP CRC-32 failure on member: {bad_member}")

    names = zf.namelist()
    gerbers = [n for n in names if n.lower().endswith((".gtl", ".gbl", ".g1", ".g2", ".gts", ".gbs", ".gto", ".gbo", ".gko", ".gbr"))]
    drills = [n for n in names if n.lower().endswith(".drl")]
    boms = [n for n in names if "bom" in n.lower() and n.lower().endswith(".csv")]
    cpls = [n for n in names if "cpl" in n.lower() and n.lower().endswith(".csv")]

    if len(gerbers) < 6:
        raise AssertionError(f"Expected >= 6 Gerber layers in JLCPCB ZIP, found {len(gerbers)}: {names}")
    if len(drills) < 1:
        raise AssertionError(f"Missing Excellon .drl file in JLCPCB ZIP: {names}")
    if len(boms) < 1 or len(cpls) < 1:
        raise AssertionError(f"Missing BOM/CPL CSV in JLCPCB ZIP: {names}")

    for gname in gerbers:
        txt = zf.read(gname).decode("utf-8", errors="strict")
        if "%FSLAX" not in txt or "%MOMM" not in txt or "M02*" not in txt:
            raise AssertionError(f"Gerber {gname} missing required RS-274X header/EOF directives")

    drl_txt = zf.read(drills[0]).decode("utf-8", errors="strict")
    if "M48" not in drl_txt or "METRIC" not in drl_txt or "M30" not in drl_txt:
        raise AssertionError(f"Excellon drill {drills[0]} missing M48/METRIC/M30 directives")

    bom_rows = [l for l in zf.read(boms[0]).decode("utf-8").splitlines() if l.strip()]
    cpl_rows = [l for l in zf.read(cpls[0]).decode("utf-8").splitlines() if l.strip()]
    if len(cpl_rows) - 1 != expected_fp_count:
        raise AssertionError(f"CPL row count mismatch: {len(cpl_rows) - 1} vs {expected_fp_count}")

    return {
        "zipMembers": len(names),
        "gerberFiles": len(gerbers),
        "drillFiles": len(drills),
        "bomRows": len(bom_rows) - 1,
        "cplRows": len(cpl_rows) - 1,
    }


def audit_case(case: dict) -> dict:
    cid = case["id"]
    stackup = case["stackup"]
    cfg = case["config"]
    rep = case["epPcbReport"]

    er = float(gf(stackup, "er", "er"))
    h_mm = float(gf(stackup, "outerDielectricHMm", "outer_dielectric_h_mm"))
    cu_um = float(gf(stackup, "outerCopperUm", "outer_copper_um"))
    tan_d = float(gf(stackup, "tanDelta", "tan_delta"))
    temp_c = float(gf(cfg, "ambientTempC", "ambient_temp_c", 25.0))
    z_ref = float(gf(cfg, "referenceZOhm", "reference_z_ohm", 50.0))

    # 1. Differential pair coupled microstrip check
    diff_pairs = gf(rep, "diffPairs", "diff_pairs")
    if len(diff_pairs) < 1:
        raise AssertionError(f"{cid}: expected >= 1 diff pair in report")
    max_zdiff_rel_err = 0.0
    max_skew_abs_err = 0.0
    for dp in diff_pairs:
        edge_s_mm = float(gf(dp, "edgeSpacingMm", "edge_spacing_mm"))
        z0_rust = float(gf(dp, "z0SingleOhm", "z0_single_ohm"))
        k_rust = float(gf(dp, "couplingK", "coupling_k"))
        zdiff_rust = float(gf(dp, "zDiffOhm", "z_diff_ohm"))
        len_mm_err = float(gf(dp, "lengthMismatchMm", "length_mismatch_mm"))
        skew_rust = float(gf(dp, "skewPs", "skew_ps"))

        dp_width_mm = float(case.get("diffPairWidthMm", 0.32))
        er_eff, z0_ref = hammerstad_jensen(dp_width_mm * 1e-3, h_mm * 1e-3, er)
        k_ref = min(0.48, max(0.0, 0.48 * math.exp(-0.96 * (edge_s_mm / h_mm))))
        zdiff_ref = 2.0 * z0_ref * (1.0 - k_ref)
        skew_ref = (len_mm_err * 1e-3 * math.sqrt(er_eff) / C0) * 1e12

        rel_z0 = abs(z0_rust - z0_ref) / z0_ref
        rel_k = abs(k_rust - k_ref) / max(1e-9, k_ref)
        rel_zd = abs(zdiff_rust - zdiff_ref) / zdiff_ref
        max_zdiff_rel_err = max(max_zdiff_rel_err, rel_z0, rel_k, rel_zd)
        max_skew_abs_err = max(max_skew_abs_err, abs(skew_rust - skew_ref))
        if max_zdiff_rel_err > 1e-9 or max_skew_abs_err > 1e-9:
            raise AssertionError(
                f"{cid} diff pair mismatch: z0={z0_rust}/{z0_ref}, k={k_rust}/{k_ref}, zdiff={zdiff_rust}/{zdiff_ref}"
            )

    # 2. 2-Port ABCD -> S-parameter differential verification (all channels & frequencies)
    if "channel" in rep and rep["channel"] is not None:
        channels = [rep["channel"]]
    else:
        channels = gf(rep, "channels", "channels")
    if len(channels) < 1:
        raise AssertionError(f"{cid}: expected >= 1 channel in report")
    max_s_mag_err = 0.0
    max_s_db_err = 0.0
    total_sparam_pts = 0
    for ch in channels:
        length_m = max(0.5, float(gf(ch, "totalLengthMm", "total_length_mm"))) * 1e-3
        width_m = max(0.08, float(gf(ch, "traceWidthMm", "trace_width_mm"))) * 1e-3
        ch_z_ref = float(gf(ch, "zRefOhm", "z_ref_ohm", z_ref))
        sp_list = gf(ch, "sParams", "s_params")
        freqs_hz = np.array([float(gf(p, "freqMhz", "freq_mhz")) * 1e6 for p in sp_list], dtype=np.float64)

        er_eff, z0 = hammerstad_jensen(width_m, h_mm * 1e-3, er)
        r_ac = trace_ac_resistance(length_m, width_m, cu_um * 1e-6, freqs_hz, temp_c)
        alpha_c = np.maximum(0.0, r_ac / (2.0 * z0 * length_m))
        diel_factor = min(1.0, max(0.0, (er * (er_eff - 1.0)) / max(1e-9, er_eff * (er - 1.0))))
        alpha_d = (math.pi * freqs_hz * math.sqrt(er_eff) / C0) * diel_factor * max(0.0, tan_d)
        beta = 2.0 * math.pi * freqs_hz * math.sqrt(er_eff) / C0

        gamma_l = np.minimum(40.0, (alpha_c + alpha_d) * length_m) + 1j * (beta * length_m)
        A = np.cosh(gamma_l)
        sh = np.sinh(gamma_l)
        B = sh * z0
        C = sh / z0
        D = A

        denom = A + B / ch_z_ref + C * ch_z_ref + D
        s11 = (A + B / ch_z_ref - C * ch_z_ref - D) / denom
        s21 = 2.0 / denom

        s11_mag_ref = np.abs(s11)
        s21_mag_ref = np.abs(s21)
        passive_ref = s11_mag_ref ** 2 + s21_mag_ref ** 2
        if float(np.max(passive_ref)) > 1.0 + 1e-9:
            raise AssertionError(f"{cid}: NumPy S-parameter passivity violated ({np.max(passive_ref)})")

        s11_db_ref = 20.0 * np.log10(np.maximum(1e-12, s11_mag_ref))
        s21_db_ref = 20.0 * np.log10(np.maximum(1e-12, s21_mag_ref))
        if float(s21_db_ref[-1]) >= float(s21_db_ref[0]):
            raise AssertionError(f"{cid}: expected high-frequency S21 roll-off")

        for idx, pt in enumerate(sp_list):
            total_sparam_pts += 1
            e11 = abs(float(gf(pt, "s11Mag", "s11_mag")) - float(s11_mag_ref[idx]))
            e21 = abs(float(gf(pt, "s21Mag", "s21_mag")) - float(s21_mag_ref[idx]))
            edb11 = abs(float(gf(pt, "s11Db", "s11_db")) - float(s11_db_ref[idx]))
            edb21 = abs(float(gf(pt, "s21Db", "s21_db")) - float(s21_db_ref[idx]))
            max_s_mag_err = max(max_s_mag_err, e11, e21)
            max_s_db_err = max(max_s_db_err, edb11, edb21)

    if max_s_mag_err > 1e-7 or max_s_db_err > 1e-5:
        raise AssertionError(
            f"{cid}: S-parameter mismatch vs NumPy ABCD oracle (max_mag={max_s_mag_err:.3e}, max_dB={max_s_db_err:.3e})"
        )

    # 3. Parallel multi-branch PDN impedance Z(f) differential verification
    pdn = gf(rep, "pdn", "pdn")
    sweep = gf(pdn, "sweep", "sweep")
    decaps = gf(pdn, "decapsUsed", "decaps_used")
    plane_cap_f = float(gf(pdn, "planeCapacitancePf", "plane_capacitance_pf")) * 1e-12
    plane_l_h = max(0.05, float(gf(cfg, "planeSpreadingLNh", "plane_spreading_l_nh", 0.45))) * 1e-9
    vrm_r = max(1e-3, float(gf(cfg, "vrmROhm", "vrm_r_ohm", 0.025)))
    vrm_l_h = max(0.1, float(gf(cfg, "vrmLNh", "vrm_l_nh", 15.0))) * 1e-9

    freqs_pdn = np.array([float(gf(p, "freqKhz", "freq_khz")) * 1e3 for p in sweep], dtype=np.float64)
    w = 2.0 * math.pi * freqs_pdn
    y_tot = 1.0 / (vrm_r + 1j * w * vrm_l_h)
    y_tot = y_tot + 1.0 / (0.015 + 1j * (w * plane_l_h - 1.0 / (w * plane_cap_f)))
    for cap in decaps:
        c_f = max(1e-15, float(gf(cap, "capacitanceF", "capacitance_f")))
        esr = max(1e-4, float(gf(cap, "esrOhm", "esr_ohm")))
        esl = max(1e-11, float(gf(cap, "eslH", "esl_h")))
        y_tot = y_tot + 1.0 / (esr + 1j * (w * esl - 1.0 / (w * c_f)))

    z_mag_ref = np.abs(1.0 / y_tot)
    z_mag_rust = np.array([float(gf(p, "zMagOhm", "z_mag_ohm")) for p in sweep], dtype=np.float64)
    max_pdn_rel_err = float(np.max(np.abs(z_mag_rust - z_mag_ref) / np.maximum(1e-12, z_mag_ref)))
    if max_pdn_rel_err > 1e-9:
        raise AssertionError(f"{cid}: PDN |Z(f)| mismatch vs NumPy oracle ({max_pdn_rel_err:.3e})")

    in_band = freqs_pdn <= 100.0e6
    z_peak_ref = float(np.max(z_mag_ref[in_band]))
    z_target_ref = float(gf(pdn, "maxRippleV", "max_ripple_v")) / float(gf(pdn, "transientCurrentA", "transient_current_a"))
    pi_pass_ref = z_peak_ref <= z_target_ref
    if pi_pass_ref != bool(case["expectPiPass"]):
        raise AssertionError(f"{cid}: NumPy PDN pi_pass={pi_pass_ref} != expected {case['expectPiPass']}")

    # 4. JLCPCB manufacturing ZIP / Gerber / Excellon / BOM / CPL verification
    fab = audit_jlcpcb_zip(case["jlcpcbZipBase64"], int(case["footprintCount"]))

    return {
        "id": cid,
        "numpyVersion": np.__version__,
        "diffPairCount": len(diff_pairs),
        "maxZdiffRelErr": max_zdiff_rel_err,
        "sparamPointsVerified": total_sparam_pts,
        "maxSparamMagErr": max_s_mag_err,
        "maxSparamDbErr": max_s_db_err,
        "pdnPointsVerified": len(sweep),
        "maxPdnRelErr": max_pdn_rel_err,
        "zPeakOhm": z_peak_ref,
        "zTargetOhm": z_target_ref,
        "piPass": pi_pass_ref,
        "fab": fab,
    }


def main() -> None:
    parser = argparse.ArgumentParser(description="Track 6C independent NumPy SI/PI + JLCPCB ZIP oracle")
    parser.add_argument("--dump", required=True, help="Track 6C JSON dump path")
    parser.add_argument("--out", required=True, help="Output verification report JSON path")
    args = parser.parse_args()

    dump = json.loads(Path(args.dump).read_text(encoding="utf-8"))
    results = [audit_case(c) for c in dump["cases"]]
    Path(args.out).write_text(
        json.dumps({"tool": "python-numpy", "numpyVersion": np.__version__, "cases": results}, indent=2) + "\n",
        encoding="utf-8",
    )


if __name__ == "__main__":
    main()