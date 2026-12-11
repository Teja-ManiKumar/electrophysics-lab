#!/usr/bin/env python3
"""
Track 6B — Independent Headless KLayout (`klayout.db` C++ core) SKY130A DRC &
Transistor-Extraction Audit.

Runs directly on binary GDSII streams emitted by `ep-kernel::rtl_to_gds`.
Checks canonical SKY130A minimum widths, same-layer minimum spacings, and
independently extracts NMOS (`(Diff & Poly) - Nwell`) and PMOS
(`(Diff & Poly) & Nwell`) transistor counts from the flattened GDSII hierarchy.

Invocation:
  python3 scripts/v4-oracles/klayout-sky130-audit.py --gds <design.gds> --out <report.json>
"""

import argparse
import json
from pathlib import Path
import klayout
import klayout.db as db


def load_region(layout: db.Layout, top_cell: db.Cell, layer_num: int, datatype: int) -> db.Region:
    idx = layout.find_layer(layer_num, datatype)
    if idx is None or idx < 0:
        return db.Region()
    reg = db.Region(top_cell.begin_shapes_rec(idx))
    reg.merge()
    return reg


def main() -> None:
    parser = argparse.ArgumentParser(description="Track 6B KLayout SKY130A GDSII auditor")
    parser.add_argument("--gds", required=True, help="Input binary GDSII file path")
    parser.add_argument("--out", required=True, help="Output JSON report path")
    args = parser.parse_args()

    layout = db.Layout()
    layout.read(args.gds)
    top_cells = layout.top_cells()
    if not top_cells:
        raise RuntimeError(f"GDSII contains no top cell: {args.gds}")
    top = top_cells[0]
    top_name = top.name
    cell_count = layout.cells()

    # Flatten hierarchy in-memory for independent polygon DRC & mask extraction.
    top.flatten(True)

    nwell = load_region(layout, top, 64, 20)
    diff  = load_region(layout, top, 65, 20)
    poly  = load_region(layout, top, 66, 20)
    licon = load_region(layout, top, 66, 44)
    li1   = load_region(layout, top, 67, 20)
    mcon  = load_region(layout, top, 67, 44)
    met1  = load_region(layout, top, 68, 20)
    via1  = load_region(layout, top, 68, 44)
    met2  = load_region(layout, top, 69, 20)

    dbu = float(layout.dbu)
    to_dbu = lambda nm: int(round(float(nm) / (dbu * 1000.0)))

    rules = [
        ("Nwell", nwell, 840,  1270),
        ("Diff",  diff,  150,  270),
        ("Poly",  poly,  150,  210),
        ("Licon", licon, 170,  170),
        ("Li1",   li1,   170,  170),
        ("Mcon",  mcon,  170,  190),
        ("Met1",  met1,  140,  140),
        ("Via1",  via1,  150,  170),
        ("Met2",  met2,  140,  140),
    ]

    violations = {}
    total_violations = 0
    for name, region, min_w_nm, min_s_nm in rules:
        w_err = int(region.width_check(to_dbu(min_w_nm)).count())
        s_err = int(region.space_check(to_dbu(min_s_nm)).count())
        if w_err > 0:
            violations[f"{name}.min_width"] = w_err
        if s_err > 0:
            violations[f"{name}.min_space"] = s_err
        total_violations += w_err + s_err

    # Independent transistor gate extraction directly from GDSII mask booleans:
    #   NMOS gate = (Diff & Poly) - Nwell
    #   PMOS gate = (Diff & Poly) & Nwell
    gate_all = diff & poly
    nmos_poly = gate_all - nwell
    nmos_poly.merge()
    pmos_poly = gate_all & nwell
    pmos_poly.merge()

    report = {
        "tool": "klayout.db",
        "klayoutVersion": getattr(klayout, "__version__", "unknown"),
        "topCell": top_name,
        "dbuUm": dbu,
        "cellCount": int(cell_count),
        "drcClean": total_violations == 0,
        "totalViolations": int(total_violations),
        "violations": violations,
        "extractedNmos": int(nmos_poly.count()),
        "extractedPmos": int(pmos_poly.count()),
    }

    Path(args.out).write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()