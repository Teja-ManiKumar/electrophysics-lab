//! Wave 10D (#185) — SHA-256 Sealed PCB 2D Polygon Pour, A* Rip-Up-and-Reroute,
//! KiCad 8 .kicad_sch/.kicad_pcb & Sandboxed STEP (ISO-10303-21) Oracle Dump.

use ep_pcb::{
    compute_copper_pour_polygons, compute_ratsnest, export_assembly_step,
    export_kicad_pcb_assembly, export_kicad_sch, parse_kicad_pcb_assembly, parse_kicad_sch,
    parse_step_sandboxed, place_footprint, route_assembly_astar_ripup, AStarRouterConfig,
    CopperLayer, CopperPour, FootprintPackage, KicadSchLabel, KicadSchSymbol, KicadSchWire,
    KicadSchematic, PcbAssembly, PcbBoard, PcbStackup, PourBooleanConfig, TraceSegment, Via,
};
use serde_json::json;
use sha2::{Digest, Sha256};

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn build_routed_4layer_assembly() -> PcbAssembly {
    let mut board = PcbBoard {
        name: "wave10d_4l_astar_pour".into(),
        width_mm: 50.0,
        height_mm: 36.0,
        stackup: PcbStackup::fr4_4layer_1oz(),
        segments: Vec::new(),
        vias: Vec::new(),
    };
    board.vias.push(Via {
        id: "gnd_stitch_1".into(),
        net: "GND".into(),
        x_mm: 6.0,
        y_mm: 6.0,
        drill_mm: 0.30,
        pad_diameter_mm: 0.60,
    });

    let r1 = place_footprint(
        "R1",
        "10k",
        "RC0805FR-0710KL",
        FootprintPackage::Smd0805,
        12.0,
        14.0,
        0.0,
        false,
        &[("1", "GND"), ("2", "NET_SENSE")],
    );
    let r2 = place_footprint(
        "R2",
        "4.7k",
        "RC0805FR-074K7L",
        FootprintPackage::Smd0805,
        28.0,
        14.0,
        0.0,
        false,
        &[("1", "NET_SENSE"), ("2", "NET_OUT")],
    );
    let r3 = place_footprint(
        "R3",
        "1k",
        "RC0805FR-071KL",
        FootprintPackage::Smd0805,
        28.0,
        24.0,
        0.0,
        false,
        &[("1", "NET_OUT"), ("2", "GND")],
    );

    let pour = CopperPour::ground_plane("gnd_bcu", CopperLayer::BCu, 50.0, 36.0, 1.0);
    let mut asm = PcbAssembly {
        board,
        footprints: vec![r1, r2, r3],
        pours: vec![pour],
    };

    let route_rep = route_assembly_astar_ripup(&asm, &AStarRouterConfig::default())
        .expect("A* ripup route clean 4L assembly");
    assert_eq!(route_rep.unrouted_airwires, 0, "all airwires must route");
    asm.board.segments.extend(route_rep.segments);
    asm.board.vias.extend(route_rep.vias);
    let remaining = compute_ratsnest(&asm);
    assert!(
        remaining.is_empty(),
        "expected 0 remaining airwires after A* routing, found: {remaining:?}"
    );
    let mfg = ep_pcb::export_manufacturing_bundle(&asm, &ep_pcb::DrcRules::default());
    assert!(
        mfg.signoff_pass,
        "expected clean assembly DRC after A* routing, found: core={:?} asm={:?}",
        mfg.drc.core_violations, mfg.drc.violations
    );
    asm
}

fn main() {
    let clean_asm = build_routed_4layer_assembly();
    let pour_res = compute_copper_pour_polygons(
        &clean_asm.pours[0],
        &clean_asm.board,
        &clean_asm.footprints,
        &PourBooleanConfig::default(),
    )
    .expect("compute 2D polygon pour");
    assert!(!pour_res.islands.is_empty());

    let clean_kicad_pcb = export_kicad_pcb_assembly(&clean_asm);
    let parsed_pcb = parse_kicad_pcb_assembly(&clean_kicad_pcb, "wave10d_4l_astar_pour")
        .expect("roundtrip parse kicad_pcb");
    assert_eq!(parsed_pcb.footprints.len(), clean_asm.footprints.len());

    let step_text = export_assembly_step(&clean_asm);
    let step_report = parse_step_sandboxed(&step_text).expect("roundtrip parse STEP");
    assert_eq!(step_report.solid_count, 1 + clean_asm.footprints.len());

    let sch = KicadSchematic {
        title: "Wave10D_SensorFrontEnd".into(),
        symbols: vec![
            KicadSchSymbol {
                lib_id: "Device:R".into(),
                refdes: "R1".into(),
                value: "10k".into(),
                x_mm: 50.8,
                y_mm: 38.1,
                rotation_deg: 0.0,
            },
            KicadSchSymbol {
                lib_id: "Device:R".into(),
                refdes: "R2".into(),
                value: "4.7k".into(),
                x_mm: 76.2,
                y_mm: 38.1,
                rotation_deg: 0.0,
            },
        ],
        wires: vec![KicadSchWire {
            x1_mm: 50.8,
            y1_mm: 38.1,
            x2_mm: 76.2,
            y2_mm: 38.1,
        }],
        labels: vec![KicadSchLabel {
            text: "NET_SENSE".into(),
            x_mm: 63.5,
            y_mm: 38.1,
        }],
    };
    let kicad_sch = export_kicad_sch(&sch);
    let parsed_sch = parse_kicad_sch(&kicad_sch).expect("roundtrip parse kicad_sch");
    assert_eq!(parsed_sch, sch);

    // Deliberate copper-short negative control for live kicad-cli DRC verification.
    let mut short_asm = clean_asm.clone();
    short_asm.board.segments.push(TraceSegment {
        id: "deliberate_short".into(),
        net: "VCC_SHORT".into(),
        layer: CopperLayer::FCu,
        x1_mm: 11.0,
        y1_mm: 14.0,
        x2_mm: 29.0,
        y2_mm: 14.0,
        width_mm: 0.40,
        is_power_net: true,
        max_voltage_v: 5.0,
    });
    let short_kicad_pcb = export_kicad_pcb_assembly(&short_asm);

    let payload = json!({
        "cleanBoard": {
            "id": "wave10d_routed_4l_pour",
            "kicadPcb": clean_kicad_pcb,
            "kicadPcbSha256": sha256_hex(clean_kicad_pcb.as_bytes()),
            "kicadSch": kicad_sch,
            "kicadSchSha256": sha256_hex(kicad_sch.as_bytes()),
            "stepText": step_text,
            "stepSha256": sha256_hex(step_text.as_bytes()),
            "stepReport": step_report,
            "pourResult": pour_res,
        },
        "shortNegCtrl": {
            "id": "wave10d_short_negctrl",
            "kicadPcb": short_kicad_pcb,
            "kicadPcbSha256": sha256_hex(short_kicad_pcb.as_bytes()),
        }
    });

    let payload_json = serde_json::to_string(&payload).expect("serialize Wave 10D payload");
    let envelope = json!({
        "schema": "ep-pcb-wave10d-oracle/1",
        "crateName": "ep-pcb",
        "payloadJson": payload_json,
        "payloadSha256": sha256_hex(payload_json.as_bytes()),
    });
    println!(
        "{}",
        serde_json::to_string(&envelope).expect("serialize envelope")
    );
}
