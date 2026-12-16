#!/usr/bin/env python3
"""
Track 6B-Ext — Independent Headless KLayout (`klayout.db` C++ core) SKY130A
DRC + Full Topological Connectivity LVS (`LayoutToNetlist` + `NetlistComparer`).

Runs directly on binary GDSII streams and extracted SPICE netlists emitted by
`ep-kernel::rtl_to_gds`:
  1. Checks canonical SKY130A minimum widths and same-layer minimum spacings.
  2. Extracts full transistor-level connectivity (`Diff`/`Poly`/`Nwell` MOS3
     devices + `Licon`/`Li1`/`Mcon`/`Met1`/`Via1`/`Met2`/`Met1Label`) via
     KLayout's C++ `LayoutToNetlist` engine.
  3. Parses `ep-kernel`'s emitted SPICE `.subckt` MOSFETs into a KLayout
     reference `db.Netlist` and runs KLayout's C++ `NetlistComparer` for full
     topological graph-isomorphism LVS (including S/D symmetry & W/L sizing).

Invocation:
  python3 scripts/v4-oracles/klayout-sky130-audit.py \
    --gds <design.gds> --spice <design.spice> --out <report.json>
"""

import argparse
import json
import re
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


def parse_spice_to_netlist(spice_text: str, circuit_name: str) -> tuple[db.Netlist, int, int, list[str]]:
    """Parse MOSFET lines from ep-chip's extracted SPICE into a KLayout db.Netlist."""
    nl = db.Netlist()
    nmos_cls = db.DeviceClassMOS3Transistor()
    nmos_cls.name = "NMOS"
    pmos_cls = db.DeviceClassMOS3Transistor()
    pmos_cls.name = "PMOS"
    nl.add(nmos_cls)
    nl.add(pmos_cls)

    ckt = db.Circuit()
    ckt.name = circuit_name
    nl.add(ckt)

    nets: dict[str, db.Net] = {}

    def get_net(name: str) -> db.Net:
        if name not in nets:
            n = ckt.create_net(name)
            nets[name] = n
        return nets[name]

    subckt_ports: list[str] = []
    nmos_count = 0
    pmos_count = 0

    for raw_line in spice_text.splitlines():
        line = raw_line.strip()
        if not line or line.startswith("*"):
            continue
        low = line.lower()
        if low.startswith(".subckt "):
            tokens = line.split()
            if len(tokens) > 2:
                subckt_ports = tokens[2:]
            continue
        if low.startswith(".") or low.startswith("c"):
            continue
        if low.startswith("m"):
            # Format: MN0 drn gate src bulk model W=4.200e-7 L=1.500e-7
            tokens = line.split()
            if len(tokens) < 6:
                raise ValueError(f"Malformed MOSFET SPICE line: {line}")
            dev_name = tokens[0]
            drn, gate, src, _bulk, model = tokens[1], tokens[2], tokens[3], tokens[4], tokens[5]
            w_m = re.search(r"\bW=([0-9.eE+-]+)", line)
            l_m = re.search(r"\bL=([0-9.eE+-]+)", line)
            if not w_m or not l_m:
                raise ValueError(f"MOSFET SPICE line missing W/L: {line}")
            w_um = float(w_m.group(1)) * 1e6
            l_um = float(l_m.group(1)) * 1e6

            if "nfet" in model.lower() or dev_name.upper().startswith("MN"):
                cls = nmos_cls
                nmos_count += 1
            elif "pfet" in model.lower() or dev_name.upper().startswith("MP"):
                cls = pmos_cls
                pmos_count += 1
            else:
                raise ValueError(f"Unknown MOSFET model in SPICE line: {line}")

            dev = ckt.create_device(cls, dev_name)
            dev.connect_terminal("D", get_net(drn))
            dev.connect_terminal("G", get_net(gate))
            dev.connect_terminal("S", get_net(src))
            dev.set_parameter("W", w_um)
            dev.set_parameter("L", l_um)

    nl.purge_nets()
    return nl, nmos_count, pmos_count, subckt_ports


def extract_layout_netlist_klayout(gds_path: str) -> tuple[db.Layout, db.LayoutToNetlist, db.Netlist, str, float, int, dict[str, int], int, int]:
    """Run SKY130A DRC + full KLayout LayoutToNetlist physical connectivity extraction."""
    layout = db.Layout()
    layout.read(gds_path)
    top_cells = layout.top_cells()
    if not top_cells:
        raise RuntimeError(f"GDSII contains no top cell: {gds_path}")
    top = top_cells[0]
    top_name = top.name
    cell_count = int(layout.cells())
    dbu = float(layout.dbu)

    # Flatten a copy for exact DRC checks.
    flat = db.Layout()
    flat.dbu = dbu
    flat_top = flat.create_cell(top_name)
    flat_top.copy_tree(top)
    flat_top.flatten(True)

    nwell = load_region(flat, flat_top, 64, 20)
    diff  = load_region(flat, flat_top, 65, 20)
    tap   = load_region(flat, flat_top, 65, 44)
    poly  = load_region(flat, flat_top, 66, 20)
    licon = load_region(flat, flat_top, 66, 44)
    li1   = load_region(flat, flat_top, 67, 20)
    mcon  = load_region(flat, flat_top, 67, 44)
    met1  = load_region(flat, flat_top, 68, 20)
    via1  = load_region(flat, flat_top, 68, 44)
    met2  = load_region(flat, flat_top, 69, 20)
    via2  = load_region(flat, flat_top, 69, 44)
    met3  = load_region(flat, flat_top, 70, 20)
    via3  = load_region(flat, flat_top, 70, 44)
    met4  = load_region(flat, flat_top, 71, 20)

    to_dbu = lambda nm: int(round(float(nm) / (dbu * 1000.0)))
    rules = [
        ("Nwell", nwell, 840,  1270),
        ("Diff",  diff,  150,  270),
        ("Tap",   tap,   150,  270),
        ("Poly",  poly,  150,  210),
        ("Licon", licon, 170,  170),
        ("Li1",   li1,   170,  170),
        ("Mcon",  mcon,  170,  190),
        ("Met1",  met1,  140,  140),
        ("Via1",  via1,  150,  170),
        ("Met2",  met2,  140,  140),
        ("Via2",  via2,  200,  200),
        ("Met3",  met3,  300,  300),
        ("Via3",  via3,  200,  200),
        ("Met4",  met4,  300,  300),
    ]

    violations: dict[str, int] = {}
    for name, region, min_w_nm, min_s_nm in rules:
        w_err = int(region.width_check(to_dbu(min_w_nm)).count())
        s_err = int(region.space_check(to_dbu(min_s_nm)).count())
        if w_err > 0:
            violations[f"{name}.min_width"] = w_err
        if s_err > 0:
            violations[f"{name}.min_space"] = s_err

    # Independent physical LayoutToNetlist extraction on the flattened layout.
    l2n = db.LayoutToNetlist(db.RecursiveShapeIterator(flat, flat_top, []))

    def make_l2n_poly(layer_num: int, datatype: int, name: str) -> db.Region:
        idx = flat.find_layer(layer_num, datatype)
        if idx is None or idx < 0:
            return l2n.make_layer(name)
        return l2n.make_polygon_layer(idx, name)

    def make_l2n_texts(layer_num: int, datatype: int, name: str) -> db.Texts:
        idx = flat.find_layer(layer_num, datatype)
        if idx is None or idx < 0:
            return db.Texts()
        return l2n.make_text_layer(idx, name)

    l_nwell = make_l2n_poly(64, 20, "nwell")
    l_diff  = make_l2n_poly(65, 20, "diff")
    l_poly  = make_l2n_poly(66, 20, "poly")
    l_licon = make_l2n_poly(66, 44, "licon")
    l_li1   = make_l2n_poly(67, 20, "li1")
    l_mcon  = make_l2n_poly(67, 44, "mcon")
    l_met1  = make_l2n_poly(68, 20, "met1")
    l_via1  = make_l2n_poly(68, 44, "via1")
    l_met2  = make_l2n_poly(69, 20, "met2")
    l_via2  = make_l2n_poly(69, 44, "via2")
    l_met3  = make_l2n_poly(70, 20, "met3")
    l_via3  = make_l2n_poly(70, 44, "via3")
    l_met4  = make_l2n_poly(71, 20, "met4")
    l_m1lbl = make_l2n_texts(68, 5, "met1_lbl")

    l_ngate = (l_diff & l_poly) - l_nwell
    l_pgate = (l_diff & l_poly) & l_nwell
    l_nsd   = (l_diff - l_nwell) - l_poly
    l_psd   = (l_diff & l_nwell) - l_poly

    l2n.extract_devices(
        db.DeviceExtractorMOS3Transistor("NMOS"),
        {"SD": l_nsd, "G": l_ngate, "P": l_poly, "tS": l_nsd, "tD": l_nsd, "tG": l_poly},
    )
    l2n.extract_devices(
        db.DeviceExtractorMOS3Transistor("PMOS"),
        {"SD": l_psd, "G": l_pgate, "P": l_poly, "tS": l_psd, "tD": l_psd, "tG": l_poly},
    )

    # Intra-layer connectivity for all conductive layers
    for layer in (l_nsd, l_psd, l_poly, l_licon, l_li1, l_mcon, l_met1, l_via1, l_met2, l_via2, l_met3, l_via3, l_met4):
        l2n.connect(layer)

    # Inter-layer via/contact connectivity
    l2n.connect(l_nsd, l_licon)
    l2n.connect(l_psd, l_licon)
    l2n.connect(l_poly, l_licon)
    l2n.connect(l_licon, l_li1)
    l2n.connect(l_li1, l_mcon)
    l2n.connect(l_mcon, l_met1)
    l2n.connect(l_met1, l_via1)
    l2n.connect(l_via1, l_met2)
    l2n.connect(l_met2, l_via2)
    l2n.connect(l_via2, l_met3)
    l2n.connect(l_met3, l_via3)
    l2n.connect(l_via3, l_met4)
    l2n.connect(l_met1, l_m1lbl)

    l2n.extract_netlist()
    ext_nl = l2n.netlist()
    ext_nl.purge_nets()

    # Count extracted NMOS/PMOS directly from KLayout's netlist devices.
    top_ckt = ext_nl.circuit_by_name(top_name)
    if top_ckt is None:
        raise RuntimeError(f"KLayout L2N did not produce top circuit '{top_name}'")
    ext_nmos = 0
    ext_pmos = 0
    for dev in top_ckt.each_device():
        cname = dev.device_class().name
        if cname == "NMOS":
            ext_nmos += 1
        elif cname == "PMOS":
            ext_pmos += 1

    return flat, l2n, ext_nl, top_name, dbu, cell_count, violations, ext_nmos, ext_pmos


def main() -> None:
    parser = argparse.ArgumentParser(description="Track 6B-Ext KLayout SKY130A DRC + LVS auditor")
    parser.add_argument("--gds", required=True, help="Input binary GDSII file path")
    parser.add_argument("--spice", required=False, help="Reference SPICE netlist for topological LVS")
    parser.add_argument("--out", required=True, help="Output JSON report path")
    args = parser.parse_args()

    _flat_keepalive, _l2n_keepalive, ext_nl, top_name, dbu, cell_count, violations, ext_nmos, ext_pmos = extract_layout_netlist_klayout(
        args.gds
    )
    total_violations = sum(violations.values())

    ext_top = ext_nl.circuit_by_name(top_name)
    ext_net_count = sum(1 for _ in ext_top.each_net())

    lvs_performed = False
    lvs_match = False
    ref_nmos = 0
    ref_pmos = 0
    ref_net_count = 0
    missing_ports: list[str] = []

    if args.spice:
        lvs_performed = True
        spice_text = Path(args.spice).read_text(encoding="utf-8")
        ref_nl, ref_nmos, ref_pmos, subckt_ports = parse_spice_to_netlist(spice_text, top_name)
        ref_top = ref_nl.circuit_by_name(top_name)
        ref_net_count = sum(1 for _ in ref_top.each_net())

        # Verify all primary SPICE ports appear as labeled nets on Met1 in the GDSII layout.
        extracted_label_tokens: set[str] = set()
        for n in ext_top.each_net():
            if n.name:
                for tok in n.name.split(","):
                    extracted_label_tokens.add(tok.strip())
        for port in subckt_ports:
            if port not in extracted_label_tokens:
                missing_ports.append(port)

        # Full C++ topological graph-isomorphism comparison (devices, nets, S/D symmetry, W/L).
        comparer = db.NetlistComparer()
        lvs_match = bool(comparer.compare(ext_nl, ref_nl)) and (len(missing_ports) == 0)

    report = {
        "tool": "klayout.db",
        "klayoutVersion": getattr(klayout, "__version__", "unknown"),
        "topCell": top_name,
        "dbuUm": dbu,
        "cellCount": cell_count,
        "drcClean": total_violations == 0,
        "totalViolations": int(total_violations),
        "violations": violations,
        "extractedNmos": int(ext_nmos),
        "extractedPmos": int(ext_pmos),
        "extractedNets": int(ext_net_count),
        "lvsPerformed": lvs_performed,
        "lvsMatch": lvs_match,
        "refNmos": int(ref_nmos),
        "refPmos": int(ref_pmos),
        "refNets": int(ref_net_count),
        "missingLabeledPorts": missing_ports,
    }

    Path(args.out).write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()