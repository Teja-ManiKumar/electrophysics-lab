use ep_pcb::{
    compute_ratsnest, crc32_ieee, encode_base64, export_jlcpcb_zip, export_manufacturing_bundle,
    place_footprint, route_octilinear_45, stitch_ground_vias, validate_gerber_rs274x, CopperLayer,
    CopperPour, DrcRules, FootprintPackage, NetClass, PcbAssembly, PcbBoard, PcbStackup,
};

#[test]
fn v9_t1_jlcpcb_zip_archive_paste_gerbers_and_crc32() {
    assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
    assert_eq!(encode_base64(b"EP-PCB"), "RVAtUENC");

    let board = PcbBoard {
        name: "EP_USB_DEV_4L".into(),
        width_mm: 60.0,
        height_mm: 45.0,
        stackup: PcbStackup::fr4_4layer_1oz(),
        segments: Vec::new(),
        vias: Vec::new(),
    };
    let footprints = vec![
        place_footprint(
            "J1",
            "USB-C",
            "TYPE-C-31-M-12",
            FootprintPackage::UsbCReceptacle,
            12.0,
            22.5,
            0.0,
            false,
            &[("VBUS1", "VBUS"), ("GND1", "GND")],
        ),
        place_footprint(
            "U1",
            "AMS1117-3.3",
            "AMS1117-3.3",
            FootprintPackage::Sot223,
            28.0,
            22.5,
            0.0,
            false,
            &[("1", "GND"), ("2", "3V3"), ("3", "VBUS"), ("4", "3V3")],
        ),
        place_footprint(
            "U2",
            "MCU-QFN24",
            "ATMEGA328P-MU",
            FootprintPackage::Qfn24,
            44.0,
            22.5,
            0.0,
            false,
            &[("EP", "GND"), ("4", "3V3")],
        ),
        place_footprint(
            "H1",
            "M3",
            "M3_NPTH",
            FootprintPackage::MountingHoleM3,
            5.0,
            5.0,
            0.0,
            false,
            &[],
        ),
    ];
    let pours = vec![CopperPour::ground_plane(
        "GND_IN1",
        CopperLayer::In1Cu,
        60.0,
        45.0,
        0.50,
    )];
    let asm = PcbAssembly {
        board,
        footprints,
        pours,
    };

    let bundle = export_manufacturing_bundle(&asm, &DrcRules::default());
    assert!(
        bundle.signoff_pass,
        "DRC violations: {:?}",
        bundle.drc.violations
    );
    validate_gerber_rs274x(&bundle.gerber_f_paste).expect("F.Paste RS-274X must validate");
    validate_gerber_rs274x(&bundle.gerber_b_paste).expect("B.Paste RS-274X must validate");
    assert!(bundle
        .gerber_f_paste
        .contains("%TF.FileFunction,Paste,Top*%"));

    let zip = export_jlcpcb_zip(&bundle);
    // PKZIP local header magic 0x04034b50 and End-of-Central-Directory magic 0x06054b50
    assert_eq!(&zip[0..4], &[0x50, 0x4B, 0x03, 0x04]);
    let eocd_sig = [0x50, 0x4B, 0x05, 0x06];
    assert!(
        zip.windows(4).any(|w| w == eocd_sig),
        "missing PKZIP EOCD signature"
    );
    let zip_str = String::from_utf8_lossy(&zip);
    for expected_entry in [
        "EP_USB_DEV_4L.GTL",
        "EP_USB_DEV_4L.GTP",
        "EP_USB_DEV_4L.G1",
        "EP_USB_DEV_4L-PTH.DRL",
        "EP_USB_DEV_4L-BOM.csv",
        "EP_USB_DEV_4L-CPL.csv",
        "DRC-SIGNOFF.txt",
    ] {
        assert!(
            zip_str.contains(expected_entry),
            "ZIP missing entry {expected_entry}"
        );
    }
}

#[test]
fn v9_t1_mst_ratsnest_octilinear_router_and_via_stitching() {
    let mut board = PcbBoard {
        name: "ROUTE_TEST".into(),
        width_mm: 50.0,
        height_mm: 40.0,
        stackup: PcbStackup::fr4_2layer_1oz(),
        segments: Vec::new(),
        vias: Vec::new(),
    };
    let r1 = place_footprint(
        "R1",
        "1k",
        "RC0805",
        FootprintPackage::Smd0805,
        10.0,
        10.0,
        0.0,
        false,
        &[("1", "SIG_A"), ("2", "GND")],
    );
    let r2 = place_footprint(
        "R2",
        "1k",
        "RC0805",
        FootprintPackage::Smd0805,
        22.0,
        16.0,
        0.0,
        false,
        &[("1", "SIG_A"), ("2", "GND")],
    );
    let p1 = r1.absolute_pads()[0].clone();
    let p2 = r2.absolute_pads()[0].clone();

    let pour = CopperPour::ground_plane("GND_BOT", CopperLayer::BCu, 50.0, 40.0, 0.50);
    let asm0 = PcbAssembly {
        board: board.clone(),
        footprints: vec![r1, r2],
        pours: vec![pour.clone()],
    };

    // Before routing SIG_A, ratsnest reports 1 airwire on SIG_A (GND is connected by the copper pour!)
    let unrouted = compute_ratsnest(&asm0);
    assert_eq!(unrouted.len(), 1);
    assert_eq!(unrouted[0].net, "SIG_A");

    // Route SIG_A with 45° octilinear segments
    let nc = NetClass::default_signal();
    let segs = route_octilinear_45(
        "T_SIG",
        "SIG_A",
        CopperLayer::FCu,
        nc.trace_width_mm,
        false,
        3.3,
        p1.x_mm,
        p1.y_mm,
        p2.x_mm,
        p2.y_mm,
        true,
    );
    assert_eq!(segs.len(), 2);
    board.segments.extend(segs);

    // Stitch ground vias
    let stitched = stitch_ground_vias(
        &pour,
        &board.vias,
        12.0,
        nc.via_drill_mm,
        nc.via_diameter_mm,
    );
    assert!(stitched.len() >= 6);
    board.vias.extend(stitched);

    let asm1 = PcbAssembly {
        board,
        footprints: asm0.footprints,
        pours: asm0.pours,
    };
    assert!(
        compute_ratsnest(&asm1).is_empty(),
        "all nets must be 100% routed"
    );
}
