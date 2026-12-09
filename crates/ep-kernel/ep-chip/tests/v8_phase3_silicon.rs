use ep_chip::{
    build_fabrication_bundle, build_sky130_buf2_library, build_sky130_inv1, build_sky130_nand2,
    build_sky130_nor2, extract_layout_netlist, extract_rcx, f64_to_ibm_real8, ibm_real8_to_f64,
    read_gdsii, run_drc, run_lvs, schematic_buf2, schematic_inv1, schematic_nand2, schematic_nor2,
    sha256_hex, write_gdsii, LayoutLibrary, LvsOptions, Sky130Layer,
};

#[test]
fn v8_p3_standard_cells_pass_sky130_drc_and_lvs() {
    let cases = [
        (
            build_sky130_inv1(420, 840, 150),
            schematic_inv1(420, 840, 150),
        ),
        (
            build_sky130_nand2(420, 840, 150),
            schematic_nand2(420, 840, 150),
        ),
        (
            build_sky130_nor2(420, 840, 150),
            schematic_nor2(420, 840, 150),
        ),
    ];

    for (cell, golden) in cases {
        let drc = run_drc(&cell);
        assert!(drc.clean, "{} failed DRC: {:?}", cell.name, drc.violations);

        let extracted = extract_layout_netlist(&cell);
        let lvs = run_lvs(&golden, &extracted, LvsOptions::default());
        assert!(
            lvs.clean,
            "{} failed LVS: {:?} (extracted devices: {:?})",
            cell.name, lvs.mismatches, extracted.devices
        );
        assert_eq!(lvs.matched_devices, golden.devices.len());
    }
}

#[test]
fn v8_p3_drc_and_lvs_fail_closed_on_real_defects() {
    // 1. DRC must reject sub-minimum poly width (< 150 nm)
    let mut bad_drc = build_sky130_inv1(420, 840, 150);
    bad_drc.add_rect(Sky130Layer::Poly, 10, 10, 90, 300); // 80 nm wide
    let drc = run_drc(&bad_drc);
    assert!(!drc.clean);
    assert!(drc.violations.iter().any(|v| v.rule == "Poly.min_width"));

    // 2. LVS must reject wrong W/L sizing
    let inv = build_sky130_inv1(420, 840, 150);
    let extracted = extract_layout_netlist(&inv);
    let wrong_size = schematic_inv1(600, 840, 150);
    let lvs_size = run_lvs(&wrong_size, &extracted, LvsOptions::default());
    assert!(
        !lvs_size.clean,
        "LVS must reject W mismatch (420 vs 600 nm)"
    );

    // 3. LVS must reject swapped power pins or wrong schematic topology (NAND vs NOR)
    let nand_cell = build_sky130_nand2(420, 840, 150);
    let nand_ext = extract_layout_netlist(&nand_cell);
    let nor_sch = schematic_nor2(420, 840, 150);
    let lvs_topo = run_lvs(&nor_sch, &nand_ext, LvsOptions::default());
    assert!(
        !lvs_topo.clean,
        "LVS must reject NOR schematic against NAND layout"
    );
}

#[test]
fn v8_p3_rcx_extracts_physical_parasitics_and_elmore_delay() {
    let inv = build_sky130_inv1(420, 840, 150);
    let ext = extract_layout_netlist(&inv);
    let rcx = extract_rcx(&ext);

    let net_a = &rcx.nets["A"];
    let net_y = &rcx.nets["Y"];
    // Input A drives both NMOS (0.42*0.15) and PMOS (0.84*0.15) gate oxide = 0.189 um^2 * 8.32 fF/um^2 ~= 1.57 fF
    assert!(
        net_a.gate_cap_ff > 1.4 && net_a.gate_cap_ff < 1.8,
        "expected ~1.57 fF gate cap on A, got {}",
        net_a.gate_cap_ff
    );
    assert!(
        net_a.resistance_ohm > 50.0,
        "Poly + Licon + Mcon should contribute >50 Ohm"
    );
    assert!(
        net_y.wire_cap_ff > 0.1,
        "Output Y should have positive wire/diff capacitance"
    );
    assert!(net_y.elmore_delay_ps > 0.0);
}

#[test]
fn v8_p3_ibm_real8_and_hierarchical_gdsii_roundtrip() {
    // 1. Exact IBM Real*8 float verification (including textbook 1.0 == 0x4110_0000_0000_0000)
    assert_eq!(
        f64_to_ibm_real8(1.0),
        [0x41, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]
    );
    for val in [1.0e-3, 1.0e-9, 0.25, -42.5, 0.0] {
        let rt = ibm_real8_to_f64(f64_to_ibm_real8(val));
        let err = if val == 0.0 {
            rt.abs()
        } else {
            ((rt - val) / val).abs()
        };
        assert!(
            err < 1e-14,
            "IBM float roundtrip failed for {val}: got {rt}"
        );
    }

    // 2. Hierarchical GDSII stream write -> parse round-trip on sky130_buf2 (2 SREF instances)
    let lib = build_sky130_buf2_library();
    let bytes = write_gdsii(&lib);
    // Verify GDSII HEADER magic: len=6, tag=0x0002, version=600 (0x0258)
    assert_eq!(&bytes[0..6], &[0x00, 0x06, 0x00, 0x02, 0x02, 0x58]);
    // Verify ENDLIB terminator: len=4, tag=0x0400
    assert_eq!(&bytes[bytes.len() - 4..], &[0x00, 0x04, 0x04, 0x00]);

    let parsed = read_gdsii(&bytes).expect("GDSII binary stream must parse cleanly");
    assert_eq!(parsed.name, lib.name);
    assert_eq!(parsed.cells.len(), 2);
    assert_eq!(parsed.cell("sky130_buf2").unwrap().refs.len(), 2);
    assert_eq!(
        parsed.cell("sky130_inv1").unwrap().rects.len(),
        lib.cell("sky130_inv1").unwrap().rects.len()
    );
}

#[test]
fn v8_p3_hierarchical_fabrication_bundle_signoff_and_sha256() {
    // FIPS 180-4 known SHA-256 test vector ("abc")
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );

    let lib = build_sky130_buf2_library();
    let golden = schematic_buf2(420, 840, 150);
    let bundle = build_fabrication_bundle(&lib, "sky130_buf2", &golden)
        .expect("hierarchical tape-out bundle must succeed");

    assert!(
        bundle.drc.clean,
        "buf2 DRC violations: {:?}",
        bundle.drc.violations
    );
    assert!(
        bundle.lvs.clean,
        "buf2 LVS mismatches: {:?}",
        bundle.lvs.mismatches
    );
    assert!(bundle.signoff_pass);
    assert_eq!(bundle.lvs.matched_devices, 4);
    assert!(bundle
        .spice_netlist
        .contains(".subckt sky130_buf2 VDD VSS A Y"));
    assert!(bundle.spice_netlist.contains("sky130_fd_pr__nfet_01v8"));
    assert!(bundle.spice_netlist.contains("C_par_"));
    assert_eq!(bundle.gdsii_sha256.len(), 64);
    assert_eq!(bundle.spice_sha256.len(), 64);

    // Determinism check: identical library produces bit-identical GDSII SHA-256
    let mut single_lib = LayoutLibrary::new("EP_SINGLE");
    single_lib.add_cell(build_sky130_inv1(420, 840, 150));
    let b1 = build_fabrication_bundle(&single_lib, "sky130_inv1", &schematic_inv1(420, 840, 150))
        .unwrap();
    let b2 = build_fabrication_bundle(&single_lib, "sky130_inv1", &schematic_inv1(420, 840, 150))
        .unwrap();
    assert_eq!(b1.gdsii_sha256, b2.gdsii_sha256);
    assert_eq!(b1.spice_sha256, b2.spice_sha256);
}
