//! TODO V3-064 — Open CAD Interchange & Production Fab Package Exporter Oracles.
//!
//! Oracle 1: Lossless <= 1 nm DBU round-trip of an 8-layer OpenSexprBoard (arcs, zones,
//!           diff-pairs, cutouts, footprints, net classes) and multi-symbol OpenSexprSchematic.
//! Oracle 2: All automated validators return 0 errors across every emitted ZIP archive entry:
//!           Gerber X2, Excellon PTH/NPTH/G85 slots, IPC-2581B XML, STEP AP242 + cutouts,
//!           CRC-32, and SHA-256 MANIFEST verification.
//! Oracle 3: Fail-closed DRC gate on copper short + UNVERIFIED_DRAFT explicit override stamp.

use ep_pcb::{
    build_reference_eda_artifacts, default_copper_layer_names, export_open_sexpr_board,
    export_open_sexpr_schematic, export_production_fab_package, open_sexpr_board_max_delta_nm,
    parse_open_sexpr_board, parse_open_sexpr_schematic, validate_excellon_strict,
    validate_gerber_x2, validate_ipc2581_xml, validate_step_brep_solids, verify_stored_zip_crc32,
    BoardCutoutRect, BoardSlot, CopperLayer, DrcRules, FabPackageRequest, NpthHole, OpenSexprArc,
    OpenSexprBoard, OpenSexprCutout, OpenSexprDiffPair, OpenSexprFootprint, OpenSexprNetClass,
    OpenSexprPad, OpenSexprPowerFlag, OpenSexprSchLabel, OpenSexprSchPin, OpenSexprSchSymbol,
    OpenSexprSchWire, OpenSexprSchematic, OpenSexprTrack, OpenSexprVia, OpenSexprZone,
    TraceSegment,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn v3_064_oracle1_open_sexpr_8layer_board_and_schematic_1nm_roundtrip() {
    let layers = default_copper_layer_names(8);
    let board = OpenSexprBoard {
        name: "sovereign_8l_carrier".into(),
        thickness_mm: 1.612345,
        width_mm: 85.123456,
        height_mm: 55.654321,
        layers: layers.clone(),
        net_classes: vec![
            OpenSexprNetClass {
                name: "Default".into(),
                trace_width_mm: 0.152400,
                clearance_mm: 0.127000,
                via_dia_mm: 0.500000,
                via_drill_mm: 0.250000,
            },
            OpenSexprNetClass {
                name: "Diff90".into(),
                trace_width_mm: 0.125123,
                clearance_mm: 0.150456,
                via_dia_mm: 0.450000,
                via_drill_mm: 0.200000,
            },
        ],
        nets: vec![
            "GND".into(),
            "USB_DP".into(),
            "USB_DM".into(),
            "VDD_1V8".into(),
        ],
        tracks: vec![
            OpenSexprTrack {
                id: "trk_1".into(),
                net: "USB_DP".into(),
                layer: "F.Cu".into(),
                start_mm: [10.123456, 20.654321],
                end_mm: [35.000001, 20.654321],
                width_mm: 0.125123,
            },
            OpenSexprTrack {
                id: "trk_2".into(),
                net: "VDD_1V8".into(),
                layer: "In3.Cu".into(),
                start_mm: [5.250000, 12.750000],
                end_mm: [60.875123, 12.750000],
                width_mm: 0.400000,
            },
        ],
        arcs: vec![OpenSexprArc {
            id: "arc_1".into(),
            net: "USB_DM".into(),
            layer: "F.Cu".into(),
            start_mm: [10.000111, 21.500222],
            mid_mm: [12.121320, 22.378901],
            end_mm: [14.000333, 21.500222],
            width_mm: 0.125123,
        }],
        vias: vec![OpenSexprVia {
            id: "via_1".into(),
            net: "GND".into(),
            at_mm: [42.111222, 27.333444],
            pad_dia_mm: 0.500000,
            drill_mm: 0.250000,
            start_layer: "F.Cu".into(),
            end_layer: "B.Cu".into(),
        }],
        zones: vec![OpenSexprZone {
            id: "zone_gnd_in1".into(),
            net: "GND".into(),
            layer: "In1.Cu".into(),
            clearance_mm: 0.200001,
            polygon_mm: vec![
                [1.0, 1.0],
                [84.123456, 1.0],
                [84.123456, 54.654321],
                [1.0, 54.654321],
            ],
        }],
        diff_pairs: vec![OpenSexprDiffPair {
            name: "USB_HS".into(),
            pos_net: "USB_DP".into(),
            neg_net: "USB_DM".into(),
            target_zdiff_ohm: 90.0,
            max_skew_mm: 0.050000,
        }],
        cutouts: vec![OpenSexprCutout {
            id: "cut_rf".into(),
            polygon_mm: vec![[70.0, 10.0], [76.5, 10.0], [76.5, 14.25], [70.0, 14.25]],
        }],
        footprints: vec![OpenSexprFootprint {
            refdes: "U1".into(),
            value: "MCU_RV32".into(),
            package: "QFN-32".into(),
            at_mm: [25.123456, 30.987654],
            rotation_deg: 90.0,
            bottom_side: false,
            height_mm: 0.900000,
            pads: vec![
                OpenSexprPad {
                    number: "1".into(),
                    net: "USB_DP".into(),
                    pad_type: "smd".into(),
                    shape: "roundrect".into(),
                    at_mm: [22.623456, 30.487654],
                    size_mm: [0.800001, 0.280002],
                    drill_mm: None,
                    layers: vec!["F.Cu".into(), "F.Mask".into(), "F.Paste".into()],
                },
                OpenSexprPad {
                    number: "EP".into(),
                    net: "GND".into(),
                    pad_type: "thru_hole".into(),
                    shape: "rect".into(),
                    at_mm: [25.123456, 30.987654],
                    size_mm: [3.200000, 3.200000],
                    drill_mm: Some(0.300000),
                    layers: vec!["F.Cu".into(), "B.Cu".into()],
                },
            ],
        }],
    };

    let text = export_open_sexpr_board(&board).expect("export 8L open board");
    let parsed = parse_open_sexpr_board(&text).expect("parse 8L open board");
    let max_delta_nm = open_sexpr_board_max_delta_nm(&board, &parsed).expect("compare 8L board");
    println!(
        "V3-064 O1 8L board roundtrip: max_delta={max_delta_nm:.6} nm (bytes={})",
        text.len()
    );
    assert!(
        max_delta_nm <= 1.0,
        "8L round-trip coordinate delta {max_delta_nm:.4} nm > 1 nm"
    );

    // Multi-symbol schematic round-trip.
    let sch = OpenSexprSchematic {
        title: "Sovereign_Power_FrontEnd".into(),
        net_classes: board.net_classes.clone(),
        symbols: vec![
            OpenSexprSchSymbol {
                refdes: "U1".into(),
                lib_id: "Analog:OPAMP".into(),
                value: "EP_AMP".into(),
                at_mm: [50.800001, 40.640002],
                rotation_deg: 0.0,
                pins: vec![
                    OpenSexprSchPin {
                        number: "1".into(),
                        name: "IN+".into(),
                        electrical_type: "input".into(),
                        at_mm: [43.180001, 43.180002],
                    },
                    OpenSexprSchPin {
                        number: "2".into(),
                        name: "OUT".into(),
                        electrical_type: "output".into(),
                        at_mm: [58.420001, 40.640002],
                    },
                ],
            },
            OpenSexprSchSymbol {
                refdes: "R1".into(),
                lib_id: "Device:R".into(),
                value: "10k".into(),
                at_mm: [70.000000, 40.640002],
                rotation_deg: 0.0,
                pins: vec![OpenSexprSchPin {
                    number: "1".into(),
                    name: "A".into(),
                    electrical_type: "passive".into(),
                    at_mm: [66.190000, 40.640002],
                }],
            },
        ],
        wires: vec![OpenSexprSchWire {
            start_mm: [58.420001, 40.640002],
            end_mm: [66.190000, 40.640002],
        }],
        labels: vec![OpenSexprSchLabel {
            name: "VOUT".into(),
            net_class: "Default".into(),
            at_mm: [62.000000, 40.640002],
        }],
        power_flags: vec![OpenSexprPowerFlag {
            net: "GND".into(),
            at_mm: [50.800001, 60.000000],
        }],
    };
    let sch_text = export_open_sexpr_schematic(&sch);
    let sch_parsed = parse_open_sexpr_schematic(&sch_text).expect("parse open schematic");
    assert_eq!(sch_parsed, sch);

    // Fail-closed on unsupported layer count (1 layer).
    let mut bad = board.clone();
    bad.layers = vec!["F.Cu".into()];
    assert!(export_open_sexpr_board(&bad).is_err());
}

#[test]
fn v3_064_oracle2_and_3_full_fab_bundle_validators_sha256_and_drc_gate() {
    let (_, _, mut asm) = build_reference_eda_artifacts();
    asm.board.stackup.layer_count = 4;
    let req = FabPackageRequest {
        assembly: asm.clone(),
        rules: DrcRules::default(),
        layer_names: default_copper_layer_names(4),
        cutouts: vec![BoardCutoutRect {
            id: "SLOT1".into(),
            x0_mm: 28.0,
            y0_mm: 4.0,
            x1_mm: 32.0,
            y1_mm: 6.0,
        }],
        npth_holes: vec![NpthHole {
            id: "MTG1".into(),
            x_mm: 3.5,
            y_mm: 3.5,
            diameter_mm: 3.2,
        }],
        slots: vec![
            BoardSlot {
                id: "PLATED_TAB".into(),
                x1_mm: 10.0,
                y1_mm: 3.0,
                x2_mm: 12.0,
                y2_mm: 3.0,
                width_mm: 0.8,
                plated: true,
            },
            BoardSlot {
                id: "NPTH_SLOT".into(),
                x1_mm: 30.0,
                y1_mm: 10.0,
                x2_mm: 32.0,
                y2_mm: 10.0,
                width_mm: 1.0,
                plated: false,
            },
        ],
        component_heights_mm: BTreeMap::from([("R1".into(), 0.55), ("R2".into(), 0.55)]),
        allow_unverified_draft: false,
        step_ap242: true,
    };

    let pkg = export_production_fab_package(&req).expect("clean fab package");
    assert_eq!(pkg.draft_status, "DRC_CLEAN_VERIFIED");
    assert_eq!(pkg.blocking_drc_violations, 0);
    assert!(pkg.zip_crc_ok);
    assert!(pkg
        .manifest_sha256_txt
        .contains("STATUS: DRC_CLEAN_VERIFIED"));

    // Unpack ZIP verifying IEEE 802.3 CRC-32 of every entry.
    let entries = verify_stored_zip_crc32(&pkg.zip_bytes).expect("ZIP CRC-32 verification");
    let mut gerber_checked = 0usize;
    let mut drl_checked = 0usize;
    let mut ipc_checked = false;
    let mut step_checked = false;

    for (name, bytes) in &entries {
        if name == "MANIFEST.sha256" {
            continue;
        }
        let expected_hex = pkg
            .sha256_by_file
            .get(name)
            .unwrap_or_else(|| panic!("missing manifest SHA-256 for {name}"));
        assert_eq!(
            &sha256_hex(bytes),
            expected_hex,
            "SHA-256 mismatch for {name}"
        );

        let text = std::str::from_utf8(bytes).expect("UTF-8 fab artifact");
        if name.ends_with(".gbr")
            || [".GTS", ".GBS", ".GTP", ".GBP", ".GTO", ".GBO", ".GKO"]
                .iter()
                .any(|ext| name.ends_with(ext))
        {
            let rep = validate_gerber_x2(text).unwrap_or_else(|e| panic!("{name}: {e}"));
            if name.ends_with(".gbr") {
                assert!(rep.aperture_macro_count >= 1, "{name} missing %AM macro");
            }
            gerber_checked += 1;
        } else if name.ends_with(".DRL") {
            let rep = validate_excellon_strict(text).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(rep.g85_slot_count >= 1, "{name} missing G85 slot");
            drl_checked += 1;
        } else if name.ends_with(".ipc2581.xml") {
            let rep = validate_ipc2581_xml(text).expect("validate IPC-2581B XML");
            assert_eq!(rep.revision, "B");
            assert_eq!(rep.cutout_count, 1);
            ipc_checked = true;
        } else if name.ends_with(".step") {
            let rep = validate_step_brep_solids(text).expect("validate STEP AP242 solids");
            assert_eq!(rep.read.schema, "AP242_MANAGED_MODEL_BASED_3D_ENGINEERING");
            assert_eq!(rep.cutout_count, 1);
            assert_eq!(rep.dangling_ref_count, 0);
            step_checked = true;
        }
    }
    println!(
        "V3-064 O2 validators: gerber_x2={gerber_checked} excellon={drl_checked} ipc2581={ipc_checked} step_ap242={step_checked} zip_entries={}",
        entries.len()
    );
    assert_eq!(gerber_checked, 11); // 4 copper + 2 mask + 2 paste + 2 silk + 1 profile
    assert_eq!(drl_checked, 2); // PTH + NPTH
    assert!(ipc_checked && step_checked);

    // Negative validator controls.
    assert!(validate_gerber_x2("%FSLAX46Y46*%\n%MOMM*%\n%TF.GenerationSoftware,A,B,1*%\n%TF.Part,Single*%\n%TF.FileFunction,Copper,L1,Top*%\n%TF.FilePolarity,Positive*%\nD99*\nM02*").is_err());
    assert!(validate_ipc2581_xml("<IPC-2581 revision=\"B\"><Broken></IPC-2581>").is_err());

    // Oracle 3: Inject copper short -> refused without allow_unverified_draft; stamped with UNVERIFIED_DRAFT when allowed.
    let mut short_req = req.clone();
    short_req.assembly.board.segments.push(TraceSegment {
        id: "short_seg".into(),
        net: "SHORT_FAULT".into(),
        layer: CopperLayer::FCu,
        x1_mm: 5.0,
        y1_mm: 16.0,
        x2_mm: 20.0,
        y2_mm: 16.0,
        width_mm: 0.25,
        is_power_net: false,
        max_voltage_v: 3.3,
    });
    assert!(
        export_production_fab_package(&short_req).is_err(),
        "blocking copper short must be refused fail-closed"
    );

    short_req.allow_unverified_draft = true;
    let draft_pkg = export_production_fab_package(&short_req).expect("explicit draft override");
    assert_eq!(draft_pkg.draft_status, "UNVERIFIED_DRAFT");
    assert!(draft_pkg.blocking_drc_violations >= 1);
    assert!(draft_pkg
        .manifest_sha256_txt
        .contains("STATUS: UNVERIFIED_DRAFT"));
}
