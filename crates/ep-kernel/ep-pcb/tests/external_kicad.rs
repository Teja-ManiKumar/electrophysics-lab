use ep_pcb::{
    compute_ratsnest, export_kicad_pcb_assembly, export_kicad_sch, parse_kicad_pcb_assembly,
    parse_kicad_pcb_assembly_with_diagnostics, parse_kicad_sch_with_diagnostics, run_assembly_drc,
    DrcRules,
};
use std::path::PathBuf;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("external")
        .join("kicad")
        .join(name)
}

#[test]
fn parses_third_party_kicad9_buck_converter_pcb_and_roundtrips() {
    let raw = std::fs::read_to_string(fixture_path("buck-converter.kicad_pcb")).unwrap();
    let (asm, diags) = parse_kicad_pcb_assembly_with_diagnostics(&raw, "buck-converter").unwrap();
    assert_eq!(asm.board.stackup.layer_count, 2);
    assert_eq!(asm.footprints.len(), 16, "buck converter has 16 footprints");
    assert_eq!(
        asm.board.segments.len(),
        42,
        "buck converter has 42 trace segments"
    );
    assert!(
        asm.pours.len() >= 2,
        "expected >= 2 copper pours, got {} (diags: {diags:?})",
        asm.pours.len()
    );
    let _rats = compute_ratsnest(&asm);
    let _drc = run_assembly_drc(&asm, &DrcRules::default());
    // Re-export and re-parse must remain stable
    let exported = export_kicad_pcb_assembly(&asm);
    let reparsed = parse_kicad_pcb_assembly(&exported, "buck-converter-rt").unwrap();
    assert_eq!(reparsed.footprints.len(), asm.footprints.len());
    assert_eq!(reparsed.board.segments.len(), asm.board.segments.len());
}

#[test]
fn parses_third_party_kicad5_stm32f4_4layer_pcb() {
    let raw = std::fs::read_to_string(fixture_path("stm32f4-rev2.kicad_pcb")).unwrap();
    let (asm, diags) = parse_kicad_pcb_assembly_with_diagnostics(&raw, "stm32f4-rev2").unwrap();
    assert_eq!(
        asm.board.stackup.layer_count, 4,
        "STM32F4_REV2 is a 4-layer board"
    );
    assert_eq!(
        asm.footprints.len(),
        54,
        "STM32F4_REV2 has 54 legacy (module ...) footprints"
    );
    assert_eq!(
        asm.board.segments.len(),
        245,
        "STM32F4_REV2 has 245 segments"
    );
    assert_eq!(asm.board.vias.len(), 67, "STM32F4_REV2 has 67 vias");
    let _rats = compute_ratsnest(&asm);
    let _drc = run_assembly_drc(&asm, &DrcRules::default());
    let _ = diags;
}

#[test]
fn parses_third_party_kicad8_and_kicad9_schematics_including_utf8() {
    let buck_raw = std::fs::read_to_string(fixture_path("buck-converter.kicad_sch")).unwrap();
    let (buck, _) = parse_kicad_sch_with_diagnostics(&buck_raw).unwrap();
    assert_eq!(
        buck.symbols.len(),
        14,
        "buck schematic has 14 placed symbols (ignoring lib_symbols)"
    );
    assert_eq!(buck.wires.len(), 38, "buck schematic has 38 wires");
    let rt = parse_kicad_sch_with_diagnostics(&export_kicad_sch(&buck))
        .unwrap()
        .0;
    assert_eq!(rt.symbols.len(), buck.symbols.len());
    assert_eq!(rt.wires.len(), buck.wires.len());

    let fan_raw = std::fs::read_to_string(fixture_path("openjbod-fan.kicad_sch")).unwrap();
    let (fan, _) = parse_kicad_sch_with_diagnostics(&fan_raw).unwrap();
    assert_eq!(
        fan.symbols.len(),
        25,
        "OpenJBOD FanController has 25 placed symbols"
    );
    assert_eq!(fan.wires.len(), 51, "OpenJBOD FanController has 51 wires");
    assert_eq!(fan.labels.len(), 27, "18 local + 9 hierarchical labels");

    let top_raw = std::fs::read_to_string(fixture_path("openjbod-top.kicad_sch")).unwrap();
    let (top, top_diags) = parse_kicad_sch_with_diagnostics(&top_raw).unwrap();
    assert_eq!(top.symbols.len(), 21, "OpenJBOD top has 21 placed symbols");
    assert_eq!(top.wires.len(), 72, "OpenJBOD top has 72 wires");
    assert!(
        top_diags.iter().any(|d| d.token == "sheet"),
        "hierarchical sheets reported"
    );
    // Ensure UTF-8 symbol round-trips cleanly via S-expr parser
    let utf8_sch = "(kicad_sch (version 20250114) (title_block (title \"PCI Express® Gen4\")))";
    let parsed_utf8 = parse_kicad_sch_with_diagnostics(utf8_sch).unwrap().0;
    assert_eq!(parsed_utf8.title, "PCI Express® Gen4");
}

#[test]
fn rejects_malformed_and_unsupported_copper_layers_fail_closed() {
    let err_layer = parse_kicad_pcb_assembly(
        "(kicad_pcb (version 20240108)\n  (segment (start 0 0) (end 10 0) (width 0.25) (layer \"In3.Cu\") (net 0))\n)",
        "bad-layer",
    )
    .unwrap_err();
    assert!(
        err_layer.contains("line 2") && err_layer.contains("In3.Cu"),
        "got: {err_layer}"
    );

    let err_unclosed =
        parse_kicad_pcb_assembly("(kicad_pcb\n  (net 0 \"\")\n", "unclosed").unwrap_err();
    assert!(
        err_unclosed.contains("line 1") && err_unclosed.contains("unclosed"),
        "got: {err_unclosed}"
    );

    let err_str =
        parse_kicad_pcb_assembly("(kicad_pcb (net 1 \"unterminated))", "bad-str").unwrap_err();
    assert!(err_str.contains("unterminated"), "got: {err_str}");

    let err_nan = parse_kicad_pcb_assembly(
        "(kicad_pcb (segment (start NaN 0) (end 1 0) (width 0.2) (layer \"F.Cu\")))",
        "nan",
    )
    .unwrap_err();
    assert!(err_nan.contains("non-finite"), "got: {err_nan}");
}

#[test]
fn parses_openjbod_rp2040_when_staged_externally() {
    let Ok(p) = std::env::var("EP_OPENJBOD_PCB_PATH") else {
        return;
    };
    let raw = std::fs::read_to_string(&p).expect("read staged OpenJBOD PCB");
    let (asm, diags) = parse_kicad_pcb_assembly_with_diagnostics(&raw, "openjbod-rp2040").unwrap();
    let drc = run_assembly_drc(&asm, &DrcRules::default());
    eprintln!(
        "OPENJBOD-RP2040: layers={} fps={} segs={} vias={} pours={} diags={} drc_violations={}",
        asm.board.stackup.layer_count,
        asm.footprints.len(),
        asm.board.segments.len(),
        asm.board.vias.len(),
        asm.pours.len(),
        diags.len(),
        drc.violations.len()
    );
    assert_eq!(asm.board.stackup.layer_count, 4);
    assert_eq!(asm.footprints.len(), 129);
    assert_eq!(asm.board.segments.len(), 882);
    assert_eq!(asm.board.vias.len(), 134);
}
