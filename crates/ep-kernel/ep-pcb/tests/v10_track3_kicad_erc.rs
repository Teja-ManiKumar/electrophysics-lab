use ep_pcb::{
    export_kicad_pcb_assembly, parse_kicad_pcb_assembly, place_footprint, run_schematic_erc,
    CopperLayer, CopperPour, FootprintPackage, PcbAssembly, PcbBoard, PcbStackup,
    SchematicComponent, TraceSegment, Via,
};

#[test]
fn v10_t3_kicad_pcb_assembly_roundtrip_preserves_4layer_footprints_traces_vias_and_pours() {
    let mut board = PcbBoard {
        name: "usb_mcu_v10".into(),
        width_mm: 60.0,
        height_mm: 40.0,
        stackup: PcbStackup::fr4_4layer_1oz(),
        segments: Vec::new(),
        vias: Vec::new(),
    };
    board.segments.push(TraceSegment {
        id: "seg_1".into(),
        net: "3V3".into(),
        layer: CopperLayer::FCu,
        x1_mm: 10.0,
        y1_mm: 15.0,
        x2_mm: 25.0,
        y2_mm: 15.0,
        width_mm: 0.35,
        is_power_net: true,
        max_voltage_v: 3.3,
    });
    board.vias.push(Via {
        id: "via_1".into(),
        net: "GND".into(),
        x_mm: 30.0,
        y_mm: 20.0,
        drill_mm: 0.3,
        pad_diameter_mm: 0.6,
    });

    let asm = PcbAssembly {
        board,
        footprints: vec![
            place_footprint(
                "U1",
                "QFN24_MCU",
                "STM32G0",
                FootprintPackage::Qfn24,
                30.0,
                20.0,
                0.0,
                false,
                &[("1", "3V3"), ("2", "GND")],
            ),
            place_footprint(
                "R1",
                "10k",
                "RC0805",
                FootprintPackage::Smd0805,
                15.0,
                15.0,
                90.0,
                false,
                &[("1", "3V3"), ("2", "SIG_A")],
            ),
        ],
        pours: vec![CopperPour::ground_plane(
            "gnd_in1",
            CopperLayer::In1Cu,
            60.0,
            40.0,
            0.5,
        )],
    };

    let sexp = export_kicad_pcb_assembly(&asm);
    assert!(sexp.contains("(kicad_pcb"));
    assert!(sexp.contains("\"In1.Cu\""));
    assert!(sexp.contains("(footprint \"ep:QFN-24-1EP_4x4mm_P0.5mm\""));
    assert!(sexp.contains("(zone (net"));

    let parsed = parse_kicad_pcb_assembly(&sexp, "usb_mcu_v10").expect("roundtrip parse failed");
    assert_eq!(parsed.board.stackup.layer_count, 4);
    assert_eq!(parsed.footprints.len(), 2);
    assert_eq!(parsed.footprints[0].refdes, "U1");
    assert_eq!(parsed.footprints[0].package, FootprintPackage::Qfn24);
    assert_eq!(
        parsed.footprints[0].pin_nets.get("1").map(String::as_str),
        Some("3V3")
    );
    assert_eq!(parsed.footprints[1].refdes, "R1");
    assert!((parsed.footprints[1].rotation_deg - 90.0).abs() < 1e-3);
    assert_eq!(parsed.board.segments.len(), 1);
    assert_eq!(parsed.board.vias.len(), 1);
    assert_eq!(parsed.pours.len(), 1);
    assert_eq!(parsed.pours[0].layer, CopperLayer::In1Cu);
}

#[test]
fn v10_t3_schematic_erc_passes_clean_divider_and_flags_shorts_and_floating_pins() {
    let clean = vec![
        SchematicComponent {
            id: "r1".into(),
            kind: "resistor".into(),
            label: "R1".into(),
            value_ohm: Some(1000.0),
            net_a: "VDD".into(),
            net_b: "MID".into(),
        },
        SchematicComponent {
            id: "r2".into(),
            kind: "resistor".into(),
            label: "R2".into(),
            value_ohm: Some(1000.0),
            net_a: "MID".into(),
            net_b: "GND".into(),
        },
    ];
    let rep_ok = run_schematic_erc(&clean, 5.0);
    assert!(rep_ok.clean, "expected clean ERC, got {:?}", rep_ok.issues);
    assert_eq!(rep_ok.error_count, 0);

    let broken = vec![
        SchematicComponent {
            id: "r1".into(),
            kind: "resistor".into(),
            label: "R1".into(),
            value_ohm: Some(1000.0),
            net_a: "VDD".into(),
            net_b: "nc".into(),
        },
        SchematicComponent {
            id: "r2".into(),
            kind: "wire".into(),
            label: "R1".into(),
            value_ohm: Some(0.0),
            net_a: "VDD".into(),
            net_b: "GND".into(),
        },
    ];
    let rep_bad = run_schematic_erc(&broken, 5.0);
    assert!(!rep_bad.clean);
    assert!(rep_bad.issues.iter().any(|i| i.code == "ERC_FLOATING_PIN"));
    assert!(rep_bad.issues.iter().any(|i| i.code == "ERC_DUP_REFDES"));
    assert!(rep_bad.issues.iter().any(|i| i.code == "ERC_POWER_SHORT"));
}
