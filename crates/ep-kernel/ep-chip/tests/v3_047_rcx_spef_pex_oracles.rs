//! TODO V3-047 — Layer-Accurate 2.5D/3D RCX, Corner-Square Correction,
//! Multi-Corner IEEE 1481 SPEF/PEX SPICE Conservation, and GDSII v6.0 SREF+AREF Oracles.

use ep_chip::foundry_rules::{
    build_sky130_foundry_5metal_coupon, extract_foundry_rcx, Sky130FoundryRulePack,
};
use ep_chip::gdsii::{read_gdsii, write_gdsii};
use ep_chip::layout::{ArrayRef, LayoutCell, LayoutLibrary, Sky130Layer};
use ep_chip::lvs::extract_layout_netlist;
use ep_chip::rcx::{
    export_pex_spice_25d, export_spef_25d, extract_rcx_25d, extract_rcx_multicorner, RcxCorner,
    SpefPinConn,
};
use std::collections::BTreeMap;

fn parse_spef_total_cap_ff(spef: &str) -> f64 {
    let mut name_map = BTreeMap::new();
    let mut in_nmap = false;
    let mut in_cap = false;
    let mut total = 0.0_f64;
    for line in spef.lines().map(str::trim) {
        if line.is_empty() {
            continue;
        }
        if line.starts_with("*NAME_MAP") {
            in_nmap = true;
            in_cap = false;
            continue;
        }
        if line.starts_with("*D_NET") || line.starts_with("*PORTS") {
            in_nmap = false;
            in_cap = false;
            continue;
        }
        if line.starts_with("*CAP") {
            in_cap = true;
            continue;
        }
        if line.starts_with("*RES") || line.starts_with("*END") {
            in_cap = false;
            continue;
        }
        if in_nmap {
            let toks: Vec<&str> = line.split_whitespace().collect();
            if toks.len() >= 2 {
                name_map.insert(toks[0].to_string(), toks[1].to_string());
            }
            continue;
        }
        if in_cap {
            let toks: Vec<&str> = line.split_whitespace().collect();
            if toks.len() == 3 {
                total += toks[2].parse::<f64>().unwrap();
            } else if toks.len() >= 4 {
                // Coupling cap counted on both incident nets' D_NET totals -> sum unique pairs once via 0.5x here.
                total += toks[3].parse::<f64>().unwrap();
            }
        }
    }
    total
}

fn parse_pex_total_cap_ff(spice: &str) -> f64 {
    let mut total = 0.0_f64;
    for line in spice.lines().map(str::trim) {
        let toks: Vec<&str> = line.split_whitespace().collect();
        if toks.len() >= 4 && toks[0].starts_with("C_gnd_") {
            total += toks[3].parse::<f64>().unwrap() * 1e15;
        } else if toks.len() >= 4 && toks[0].starts_with("C_cpl_") {
            // Each coupling capacitor appears ONCE in SPICE (connecting net_a and net_b), contributing to BOTH nets' D_NET totals.
            total += 2.0 * toks[3].parse::<f64>().unwrap() * 1e15;
        }
    }
    total
}

#[test]
fn v3_047_oracle1_foundry_rcx_parity_under_5_percent() {
    let rules = Sky130FoundryRulePack::load_verified_default().expect("load SKY130A rules");
    let coupon = build_sky130_foundry_5metal_coupon(0, false);
    let extracted = extract_layout_netlist(&coupon);
    let ref_rcx = extract_foundry_rcx(&extracted, &rules);
    let rcx_25d = extract_rcx_25d(&extracted, RcxCorner::Nom, &rules, None).expect("2.5D RCX nom");

    // Compare total capacitance and total resistance across the coupon against foundry reference.
    let ref_r_sum: f64 = ref_rcx.nets.values().map(|n| n.resistance_ohm).sum();
    let r_25d_sum: f64 = rcx_25d.total_resistance_ohm;
    let r_rel = ((r_25d_sum - ref_r_sum).abs() / ref_r_sum.max(1e-9)) * 100.0;
    let c_rel = ((rcx_25d.total_capacitance_ff - ref_rcx.total_capacitance_ff).abs()
        / ref_rcx.total_capacitance_ff.max(1e-9))
        * 100.0;

    println!(
        "V3-047 Oracle1 (5-metal coupon): ref_R={ref_r_sum:.4} 25d_R={r_25d_sum:.4} (delta={r_rel:.2}%) | ref_C={:.4} fF 25d_C={:.4} fF (delta={c_rel:.2}%)",
        ref_rcx.total_capacitance_ff, rcx_25d.total_capacitance_ff
    );
    assert!(
        r_rel < 5.0,
        "2.5D RCX resistance delta {r_rel:.2}% exceeds 5% parity vs foundry reference"
    );
    assert!(
        c_rel < 5.0,
        "2.5D RCX capacitance delta {c_rel:.2}% exceeds 5% parity vs foundry reference"
    );
}

#[test]
fn v3_047_oracle2_corner_monotonicity_coupling_symmetry_and_spef_pex_conservation() {
    let rules = Sky130FoundryRulePack::load_verified_default().expect("load SKY130A rules");
    let mut cell = LayoutCell::new("rcx_test_coupon");
    // Two parallel Met2 lines with an L-bend on SIG_A; close spacing (300 nm) vs wide spacing (900 nm).
    cell.add_rect(Sky130Layer::Met2, 0, 0, 10_000, 300);
    cell.add_rect(Sky130Layer::Met2, 9_700, 0, 10_000, 6_000); // L-bend!
    cell.add_label(Sky130Layer::Met2, 500, 150, "SIG_A");
    cell.add_rect(Sky130Layer::Met2, 0, 600, 8_000, 900); // 300 nm gap from SIG_A
    cell.add_label(Sky130Layer::Met2, 500, 750, "SIG_B");
    cell.add_rect(Sky130Layer::Met2, 0, 1_800, 8_000, 2_100); // 900 nm gap from SIG_B
    cell.add_label(Sky130Layer::Met2, 500, 1_950, "SIG_C");
    // Crossing Met3 wire over SIG_A (broadside interlayer overlap).
    cell.add_rect(Sky130Layer::Met3, 3_000, -1_000, 4_000, 3_000);
    cell.add_label(Sky130Layer::Met3, 3_500, 2_500, "CROSS");

    let ext = extract_layout_netlist(&cell);
    let mc = extract_rcx_multicorner(&ext, &rules, None).expect("multicorner RCX");

    // 1. Strict Min < Nom < Max monotonicity for both R and C.
    assert!(
        mc.monotonic_r,
        "R must be strictly monotonic Min < Nom < Max"
    );
    assert!(
        mc.monotonic_c,
        "C must be strictly monotonic Min < Nom < Max"
    );
    assert!(mc.min.total_resistance_ohm < mc.nom.total_resistance_ohm);
    assert!(mc.nom.total_resistance_ohm < mc.max.total_resistance_ohm);
    assert!(mc.min.total_capacitance_ff < mc.nom.total_capacitance_ff);
    assert!(mc.nom.total_capacitance_ff < mc.max.total_capacitance_ff);

    // 2. Corner-square conformal correction: L-bend detected and resistance < naive sum.
    let sig_a = &mc.nom.nets["SIG_A"];
    assert!(sig_a.l_bends >= 1, "expected L-bend detection on SIG_A");
    let r_sq_m2 = rules.rcx_tables.sheet_resistance_mohm_per_sq[&Sky130Layer::Met2] * 1e-3;
    let naive_r = r_sq_m2 * (10.0 / 0.3 + 6.0 / 0.3);
    assert!(
        sig_a.wire_resistance_ohm < naive_r,
        "conformal corner correction ({:.4}) must be < naive Manhattan ({:.4})",
        sig_a.wire_resistance_ohm,
        naive_r
    );

    // 3. Lateral coupling strictly positive and monotonically decreasing with spacing.
    let c_ab = mc
        .nom
        .coupling_caps
        .iter()
        .find(|c| c.is_lateral && c.net_a == "SIG_A" && c.net_b == "SIG_B")
        .expect("SIG_A-SIG_B coupling")
        .cap_ff;
    let c_bc = mc
        .nom
        .coupling_caps
        .iter()
        .find(|c| c.is_lateral && c.net_a == "SIG_B" && c.net_b == "SIG_C")
        .expect("SIG_B-SIG_C coupling")
        .cap_ff;
    assert!(c_ab > 0.0 && c_bc > 0.0);
    assert!(
        c_ab > c_bc,
        "closer 300nm spacing ({c_ab:.5} fF) must have larger coupling than 900nm ({c_bc:.5} fF)"
    );

    // 4. Total capacitance conservation C_total == C_gnd + sum(C_couple) per net.
    for (name, np) in &mc.nom.nets {
        assert!(np.resistance_ohm > 0.0, "net {name} R must be > 0");
        assert!(np.c_gnd_ff >= 0.0, "net {name} C_gnd must be >= 0");
        let sum_cpl: f64 = mc
            .nom
            .coupling_caps
            .iter()
            .filter(|c| &c.net_a == name || &c.net_b == name)
            .map(|c| c.cap_ff)
            .sum();
        assert!(
            (np.c_coupling_ff - sum_cpl).abs() < 1e-12,
            "symmetric coupling sum mismatch on {name}"
        );
        assert!((np.c_total_ff - (np.c_gnd_ff + np.c_coupling_ff)).abs() < 1e-12);
    }

    // 5. SPEF vs PEX SPICE capacitance conservation to < 1e-9 relative error.
    let ports: Vec<(String, char)> = vec![
        ("SIG_A".into(), 'I'),
        ("SIG_B".into(), 'O'),
        ("SIG_C".into(), 'O'),
        ("CROSS".into(), 'I'),
    ];
    let mut conns = BTreeMap::new();
    for (p, dir) in &ports {
        conns.insert(
            p.clone(),
            vec![
                SpefPinConn {
                    is_port: true,
                    name: p.clone(),
                    dir: *dir,
                },
                SpefPinConn {
                    is_port: false,
                    name: format!("U_{p}:A"),
                    dir: 'I',
                },
            ],
        );
    }
    let spef = export_spef_25d("rcx_test_coupon", &ports, &conns, &mc.nom, true);
    let spice = export_pex_spice_25d(
        &ext,
        &mc.nom,
        &[
            "SIG_A".into(),
            "SIG_B".into(),
            "SIG_C".into(),
            "CROSS".into(),
        ],
    );
    let c_spef = parse_spef_total_cap_ff(&spef);
    let c_pex = parse_pex_total_cap_ff(&spice);
    let rel_err = (c_spef - c_pex).abs() / c_spef.max(1e-12);
    println!(
        "V3-047 Oracle2: R=[{:.4}, {:.4}, {:.4}] C=[{:.4}, {:.4}, {:.4}] fF | c_ab={c_ab:.4} > c_bc={c_bc:.4} | spef_vs_pex_rel={rel_err:.2e}",
        mc.min.total_resistance_ohm,
        mc.nom.total_resistance_ohm,
        mc.max.total_resistance_ohm,
        mc.min.total_capacitance_ff,
        mc.nom.total_capacitance_ff,
        mc.max.total_capacitance_ff
    );
    assert!(
        rel_err < 1e-9,
        "SPEF ({c_spef:.12}) vs PEX SPICE ({c_pex:.12}) cap conservation err {rel_err:.3e} >= 1e-9"
    );
}

#[test]
fn v3_047_oracle3_gdsii_sref_and_aref_transform_roundtrip() {
    let mut lib = LayoutLibrary::new("sref_aref_lib");
    let mut leaf = LayoutCell::new("unit_cell");
    leaf.add_rect(Sky130Layer::Met1, 0, 0, 400, 200);
    leaf.add_label(Sky130Layer::Met1Label, 200, 100, "P");
    lib.add_cell(leaf);

    let mut top = LayoutCell::new("top_array");
    top.add_ref_transformed("unit_cell", 1_000, 2_000, 0x8000, 90_000);
    top.add_aref(ArrayRef {
        cell_name: "unit_cell".into(),
        origin_x_nm: 5_000,
        origin_y_nm: 6_000,
        cols: 4,
        rows: 3,
        col_step_x_nm: 1_000,
        col_step_y_nm: 0,
        row_step_x_nm: 0,
        row_step_y_nm: 800,
        strans: 0x8000,
        angle_mdeg: 180_000,
    });
    lib.add_cell(top);

    let bytes = write_gdsii(&lib);
    let parsed = read_gdsii(&bytes).expect("parse SREF+AREF GDSII");
    assert_eq!(
        parsed, lib,
        "GDSII SREF+AREF round-trip must match bit-for-bit"
    );

    // Verify flatten expands 1 SREF + 4x3 = 12 AREF = 13 rects total.
    let flat = parsed.flatten("top_array").expect("flatten SREF+AREF");
    assert_eq!(flat.rects.len(), 13);

    // Malformed AREF stream (truncated) must fail closed.
    assert!(read_gdsii(&bytes[..bytes.len() - 4]).is_err());
    println!(
        "V3-047 Oracle3: gdsii_bytes={} sref=1 aref=4x3 flat_rects={} roundtrip=EXACT",
        bytes.len(),
        flat.rects.len()
    );
}
