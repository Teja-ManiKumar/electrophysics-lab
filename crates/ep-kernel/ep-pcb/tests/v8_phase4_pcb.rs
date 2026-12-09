use ep_pcb::{
    evaluate_copper_pour, export_manufacturing_bundle, place_footprint, run_assembly_drc,
    validate_excellon_drl, validate_gerber_rs274x, AssemblyDrcKind, CopperLayer, CopperPour,
    DrcRules, FootprintPackage, PcbAssembly, PcbBoard, PcbStackup, TraceSegment, Via,
};

fn build_demo_4layer_assembly() -> PcbAssembly {
    let board = PcbBoard {
        name: "EP_MCU_4L_REV1".into(),
        width_mm: 50.0,
        height_mm: 40.0,
        stackup: PcbStackup::fr4_4layer_1oz(),
        segments: vec![
            TraceSegment {
                id: "T_SIG1".into(),
                net: "SIG_CLK".into(),
                layer: CopperLayer::FCu,
                x1_mm: 15.0,
                y1_mm: 20.0,
                x2_mm: 30.0,
                y2_mm: 20.0,
                width_mm: 0.25,
                is_power_net: false,
                max_voltage_v: 3.3,
            },
            TraceSegment {
                id: "T_PWR1".into(),
                net: "VCC_3V3".into(),
                layer: CopperLayer::BCu,
                x1_mm: 10.0,
                y1_mm: 30.0,
                x2_mm: 40.0,
                y2_mm: 30.0,
                width_mm: 0.50,
                is_power_net: true,
                max_voltage_v: 3.3,
            },
        ],
        vias: vec![
            Via {
                id: "V_GND1".into(),
                net: "GND".into(),
                x_mm: 25.0,
                y_mm: 12.0,
                drill_mm: 0.30,
                pad_diameter_mm: 0.60,
            },
            Via {
                id: "V_SIG1".into(),
                net: "SIG_CLK".into(),
                x_mm: 30.0,
                y_mm: 20.0,
                drill_mm: 0.30,
                pad_diameter_mm: 0.60,
            },
        ],
    };

    let footprints = vec![
        place_footprint(
            "R1",
            "10k",
            "RC0805FR-0710KL",
            FootprintPackage::Smd0805,
            10.0,
            20.0,
            0.0,
            false,
            &[("1", "VCC_3V3"), ("2", "SIG_CLK")],
        ),
        place_footprint(
            "R2",
            "10k",
            "RC0805FR-0710KL",
            FootprintPackage::Smd0805,
            10.0,
            14.0,
            90.0,
            false,
            &[("1", "SIG_CLK"), ("2", "GND")],
        ),
        place_footprint(
            "U1",
            "LM358",
            "LM358DR",
            FootprintPackage::Soic8,
            35.0,
            20.0,
            0.0,
            false,
            &[("4", "GND"), ("8", "VCC_3V3")],
        ),
        place_footprint(
            "J1",
            "HDR_1x4",
            "61300411121",
            FootprintPackage::PinHeader1xN(4),
            5.0,
            20.0,
            0.0,
            false,
            &[
                ("1", "VCC_3V3"),
                ("2", "SIG_CLK"),
                ("3", "IO_A"),
                ("4", "GND"),
            ],
        ),
    ];

    let pours = vec![
        CopperPour::ground_plane("POUR_IN1_GND", CopperLayer::In1Cu, 50.0, 40.0, 0.50),
        CopperPour::ground_plane("POUR_BCU_GND", CopperLayer::BCu, 50.0, 40.0, 0.50),
    ];

    PcbAssembly {
        board,
        footprints,
        pours,
    }
}

#[test]
fn v8_p4_four_layer_manufacturing_bundle_passes_drc_and_validators() {
    let asm = build_demo_4layer_assembly();
    let rules = DrcRules::default();
    let bundle = export_manufacturing_bundle(&asm, &rules);

    assert!(
        bundle.signoff_pass,
        "DRC violations: {:?}",
        bundle.drc.violations
    );
    assert_eq!(bundle.layer_count, 4);
    assert!(bundle.gerber_in1_cu.is_some());
    assert!(bundle.gerber_in2_cu.is_some());

    for g in [
        bundle.gerber_f_cu.as_str(),
        bundle.gerber_b_cu.as_str(),
        bundle.gerber_in1_cu.as_deref().unwrap(),
        bundle.gerber_in2_cu.as_deref().unwrap(),
        bundle.gerber_f_mask.as_str(),
        bundle.gerber_b_mask.as_str(),
        bundle.gerber_f_silk.as_str(),
        bundle.gerber_b_silk.as_str(),
        bundle.gerber_edge_cuts.as_str(),
    ] {
        validate_gerber_rs274x(g).expect("Gerber RS-274X must validate cleanly");
    }
    validate_excellon_drl(&bundle.excellon_drl).expect("Excellon drill must validate cleanly");

    // Verify 4-layer copper X2 tags, copper pour G36/G37 + clear anti-pads, and 2 drill tools (0.30 mm via + 1.00 mm header)
    assert!(bundle
        .gerber_f_cu
        .contains("%TF.FileFunction,Copper,L1,Top*%"));
    assert!(bundle
        .gerber_in1_cu
        .as_ref()
        .unwrap()
        .contains("%TF.FileFunction,Copper,L2,Inr*%"));
    assert!(bundle
        .gerber_b_cu
        .contains("%TF.FileFunction,Copper,L4,Bot*%"));
    assert!(bundle.gerber_in1_cu.as_ref().unwrap().contains("G36*"));
    assert!(bundle.gerber_in1_cu.as_ref().unwrap().contains("%LPC*%"));
    assert!(bundle.excellon_drl.contains("T1C0.3000"));
    assert!(bundle.excellon_drl.contains("T2C1.0000"));

    // Grouped BOM merges R1 & R2 (both 10k 0805) into Quantity=2
    assert!(bundle
        .bom_csv
        .contains("R1 R2,2,10k,R_0805_2012Metric,RC0805FR-0710KL,SMD"));
    assert!(bundle
        .cpl_csv
        .contains("U1,LM358,SOIC-8_3.9x4.9mm_P1.27mm,35.0000,20.0000,0.0,top"));
    assert_eq!(bundle.bundle_sha256.len(), 64);

    // Determinism check
    let bundle2 = export_manufacturing_bundle(&asm, &rules);
    assert_eq!(bundle.bundle_sha256, bundle2.bundle_sha256);
}

#[test]
fn v8_p4_copper_pour_computes_thermal_reliefs_antipads_and_capacitance() {
    let asm = build_demo_4layer_assembly();
    let analysis = evaluate_copper_pour(&asm.pours[0], &asm.board, &asm.footprints);

    assert!(analysis.gross_area_mm2 > 1800.0);
    assert!(analysis.net_copper_area_mm2 < analysis.gross_area_mm2);
    // J1 pin 4 is GND THT -> gets a 4-spoke thermal relief on In1.Cu
    assert_eq!(analysis.thermal_reliefs.len(), 1);
    assert_eq!(analysis.thermal_reliefs[0].target_id, "J1.4");
    assert_eq!(analysis.thermal_reliefs[0].spoke_count, 4);
    // Foreign nets (J1 pins 1..3 + V_SIG1 via) get anti-pad clearance voids
    assert_eq!(analysis.anti_pads.len(), 4);
    // V_GND1 connects solidly to GND plane
    assert_eq!(analysis.solid_connections, 1);
    assert!(analysis.plane_capacitance_pf > 300.0);
}

#[test]
fn v8_p4_assembly_drc_catches_courtyard_overlap_pad_clearance_and_edge_keepout() {
    let mut asm = build_demo_4layer_assembly();
    // Place R3 overlapping R1's courtyard & pad on different net
    asm.footprints.push(place_footprint(
        "R3",
        "4.7k",
        "RC0805FR-074K7L",
        FootprintPackage::Smd0805,
        10.5,
        20.0,
        0.0,
        false,
        &[("1", "NET_BAD1"), ("2", "NET_BAD2")],
    ));
    // Place R4 right on board edge (violates 0.30 mm edge keepout)
    asm.footprints.push(place_footprint(
        "R4",
        "1k",
        "RC0603FR-071KL",
        FootprintPackage::Smd0603,
        0.5,
        5.0,
        0.0,
        false,
        &[("1", "NET_EDGE1"), ("2", "NET_EDGE2")],
    ));

    let report = run_assembly_drc(&asm, &DrcRules::default());
    assert!(!report.clean);
    assert!(report
        .violations
        .iter()
        .any(|v| v.kind == AssemblyDrcKind::CourtyardOverlap));
    assert!(report
        .violations
        .iter()
        .any(|v| v.kind == AssemblyDrcKind::PadToPadClearance));
    assert!(report
        .violations
        .iter()
        .any(|v| v.kind == AssemblyDrcKind::PadEdgeKeepout));
}

#[test]
fn v8_p4_all_standard_footprints_generate_expected_pin_counts() {
    let cases = [
        (FootprintPackage::Smd0603, 2),
        (FootprintPackage::Smd0805, 2),
        (FootprintPackage::Smd1206, 2),
        (FootprintPackage::Sot23, 3),
        (FootprintPackage::Soic8, 8),
        (FootprintPackage::Dip8, 8),
        (FootprintPackage::AxialTht, 2),
        (FootprintPackage::PinHeader1xN(6), 6),
        (FootprintPackage::Tqfp32, 32),
    ];
    for (pkg, expected_pins) in cases {
        let fp = place_footprint("U", "VAL", "MPN", pkg, 25.0, 20.0, 0.0, false, &[]);
        assert_eq!(
            fp.absolute_pads().len(),
            expected_pins,
            "pin count mismatch for {:?}",
            pkg
        );
    }
}
