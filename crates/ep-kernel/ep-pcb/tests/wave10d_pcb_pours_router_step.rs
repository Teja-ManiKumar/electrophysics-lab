//! Wave 10D (#185) — 2D Polygon Boolean Copper Pours, A* Rip-Up-and-Reroute Router,
//! Lossless KiCad 8 .kicad_sch Round-Trip & Sandboxed ISO-10303-21 STEP Reader/Exporter Tests.

use ep_pcb::{
    compute_copper_pour_polygons, export_assembly_step, export_kicad_sch, parse_kicad_sch,
    parse_step_sandboxed, place_footprint, route_assembly_astar_ripup, AStarRouterConfig,
    CopperLayer, CopperPour, FootprintPackage, KicadSchLabel, KicadSchSymbol, KicadSchWire,
    KicadSchematic, PcbAssembly, PcbBoard, PcbStackup, PourBooleanConfig, TraceSegment, Via,
};

fn sample_assembly() -> PcbAssembly {
    let mut board = PcbBoard {
        name: "wave10d_demo".into(),
        width_mm: 40.0,
        height_mm: 30.0,
        stackup: PcbStackup::fr4_4layer_1oz(),
        segments: Vec::new(),
        vias: Vec::new(),
    };
    // Foreign-net barrier trace bisecting the right side of the pour to test dead-copper pruning.
    board.segments.push(TraceSegment {
        id: "barrier_1".into(),
        net: "SIG_BARRIER".into(),
        layer: CopperLayer::FCu,
        x1_mm: 30.0,
        y1_mm: 1.0,
        x2_mm: 30.0,
        y2_mm: 29.0,
        width_mm: 1.0,
        is_power_net: false,
        max_voltage_v: 5.0,
    });
    board.vias.push(Via {
        id: "v_gnd_1".into(),
        net: "GND".into(),
        x_mm: 8.0,
        y_mm: 8.0,
        drill_mm: 0.30,
        pad_diameter_mm: 0.60,
    });

    let r1 = place_footprint(
        "R1",
        "10k",
        "RC0805FR-0710KL",
        FootprintPackage::Smd0805,
        10.0,
        15.0,
        0.0,
        false,
        &[("1", "GND"), ("2", "NET_A")],
    );
    let r2 = place_footprint(
        "R2",
        "4.7k",
        "RC0805FR-074K7L",
        FootprintPackage::Smd0805,
        22.0,
        15.0,
        0.0,
        false,
        &[("1", "NET_A"), ("2", "NET_B")],
    );
    let r3 = place_footprint(
        "R3",
        "1k",
        "RC0805FR-071KL",
        FootprintPackage::Smd0805,
        22.0,
        23.0,
        0.0,
        false,
        &[("1", "NET_B"), ("2", "GND")],
    );

    let pour = CopperPour::ground_plane("gnd_fcu", CopperLayer::FCu, 40.0, 30.0, 1.0);
    PcbAssembly {
        board,
        footprints: vec![r1, r2, r3],
        pours: vec![pour],
    }
}

#[test]
fn wave10d_2d_polygon_pour_subtracts_clearances_carves_thermals_and_prunes_dead_copper() {
    let asm = sample_assembly();
    let res = compute_copper_pour_polygons(
        &asm.pours[0],
        &asm.board,
        &asm.footprints,
        &PourBooleanConfig::default(),
    )
    .expect("compute copper pour polygons");

    assert!(res.surviving_area_mm2 > 100.0 && res.surviving_area_mm2 < res.gross_area_mm2);
    assert!(
        res.thermal_relief_count >= 2,
        "expected >=2 same-net GND thermal reliefs"
    );
    assert!(
        res.foreign_clearance_cutouts >= 4,
        "expected foreign pad/trace clearance cutouts"
    );
    assert!(
        res.pruned_dead_copper_islands >= 1,
        "expected isolated right-hand copper island behind SIG_BARRIER to be pruned"
    );
    assert!(!res.islands.is_empty());
    assert!(res.islands[0].vertices.len() >= 4);
    assert!(res.islands[0].connected_anchors >= 1);
}

#[test]
fn wave10d_astar_ripup_router_routes_all_airwires_with_octilinear_segments() {
    let asm = sample_assembly();
    let rep = route_assembly_astar_ripup(&asm, &AStarRouterConfig::default())
        .expect("run A* rip-up-and-reroute");

    assert!(rep.total_airwires >= 2);
    assert_eq!(rep.unrouted_airwires, 0, "expected 100% routing completion");
    assert_eq!(rep.routed_airwires, rep.total_airwires);
    assert!(rep.segments_added >= 2);
    assert!(rep.total_length_mm > 5.0);
}

#[test]
fn wave10d_step_export_and_sandboxed_reader_roundtrip_and_fail_closed() {
    let asm = sample_assembly();
    let step = export_assembly_step(&asm);
    let rep = parse_step_sandboxed(&step).expect("parse exported STEP");

    assert_eq!(rep.schema, "AUTOMOTIVE_DESIGN");
    assert_eq!(rep.solid_count, 1 + asm.footprints.len());
    assert_eq!(rep.face_count, (1 + asm.footprints.len()) * 6);
    assert!(rep.bounding_box_mm.size_mm[0] >= 39.9);
    assert!(rep.bounding_box_mm.size_mm[1] >= 29.9);
    assert!(rep.bounding_box_mm.size_mm[2] >= 3.1); // 1.6mm board + 1.6mm component

    // Fail-closed checks: missing framing, NUL byte, malformed coordinate.
    assert!(parse_step_sandboxed("NOT_A_STEP_FILE").is_err());
    assert!(parse_step_sandboxed("ISO-10303-21;\0END-ISO-10303-21;").is_err());
    assert!(parse_step_sandboxed(
        "ISO-10303-21;HEADER;FILE_SCHEMA(('AP214'));ENDSEC;DATA;#1=CARTESIAN_POINT('p',(NaN,0,0));ENDSEC;END-ISO-10303-21;"
    ).is_err());
}

#[test]
fn wave10d_kicad_sch_lossless_roundtrip() {
    let sch = KicadSchematic {
        title: "Wave10D_Filter".into(),
        symbols: vec![
            KicadSchSymbol {
                lib_id: "Device:R".into(),
                refdes: "R1".into(),
                value: "10k".into(),
                x_mm: 50.8,
                y_mm: 40.64,
                rotation_deg: 0.0,
            },
            KicadSchSymbol {
                lib_id: "Device:C".into(),
                refdes: "C1".into(),
                value: "100nF".into(),
                x_mm: 76.2,
                y_mm: 40.64,
                rotation_deg: 90.0,
            },
        ],
        wires: vec![KicadSchWire {
            x1_mm: 50.8,
            y1_mm: 40.64,
            x2_mm: 76.2,
            y2_mm: 40.64,
        }],
        labels: vec![KicadSchLabel {
            text: "VOUT".into(),
            x_mm: 63.5,
            y_mm: 40.64,
        }],
    };
    let text = export_kicad_sch(&sch);
    let parsed = parse_kicad_sch(&text).expect("parse exported kicad_sch");
    assert_eq!(parsed, sch);
    assert!(parse_kicad_sch("(not_a_sch)").is_err());
}
