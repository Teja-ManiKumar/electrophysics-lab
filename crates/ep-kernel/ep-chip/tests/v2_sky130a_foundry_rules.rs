//! TODO V2-1.1 — SKY130A Foundry Rule-Table Engine verification:
//! 1. On-disk `data/foundry-rules/MANIFEST.json` SHA-256 verification & 1-byte tamper refusal.
//! 2. Full 5-metal (`Li1`..`Met5`, `Via1`..`Via4`, `Dnwell`, `Nwell`) DRC & GDSII round-trip.
//! 3. S8P Table Ie plasma antenna checks & diffusion-diode protection credit (`+K*A_diode + 2200`).
//! 4. Authoritative foundry sheet/via resistance & 6x6 interlayer parallel/fringe RCX tables.

use ep_chip::foundry_rules::{
    build_sky130_foundry_5metal_coupon, extract_foundry_rcx, load_foundry_rule_pack_from_dir,
    run_foundry_antenna_check, run_foundry_drc, run_sky130a_foundry_signoff,
    verify_and_parse_foundry_rule_pack, Sky130FoundryRulePack, FOUNDRY_RULE_PACK_FORMAT,
};
use ep_chip::{
    extract_layout_netlist, read_gdsii, write_gdsii, LayoutCell, LayoutLibrary, Sky130Layer,
};
use std::path::PathBuf;

fn foundry_rules_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
        .join("data")
        .join("foundry-rules")
}

#[test]
fn v2_1_1_foundry_rule_pack_verifies_on_disk_and_refuses_tamper_fail_closed() {
    let dir = foundry_rules_dir();
    let disk_rules = load_foundry_rule_pack_from_dir(&dir, "sky130a_foundry_rules.json")
        .expect("on-disk foundry rules verify cleanly");
    let default_rules =
        Sky130FoundryRulePack::load_verified_default().expect("embedded foundry rules verify");

    assert_eq!(disk_rules.format, FOUNDRY_RULE_PACK_FORMAT);
    assert_eq!(disk_rules.process_node, "SKY130A");
    assert_eq!(disk_rules.verified_sha256, default_rules.verified_sha256);
    assert_eq!(disk_rules.gds_layers.len(), 23);
    assert_eq!(disk_rules.antenna_rules.len(), 13);
    assert_eq!(disk_rules.rcx_tables.interlayer_cap_entries.len(), 21);

    // 1-byte tamper in rule bytes MUST fail closed
    let manifest_bytes = std::fs::read(dir.join("MANIFEST.json")).unwrap();
    let mut tampered = std::fs::read(dir.join("sky130a_foundry_rules.json")).unwrap();
    tampered[10] ^= 0x01;
    assert!(
        verify_and_parse_foundry_rule_pack(
            &manifest_bytes,
            "sky130a_foundry_rules.json",
            &tampered
        )
        .is_err(),
        "1-byte tamper must fail SHA-256 verification"
    );
}

#[test]
fn v2_1_1_full_5metal_drc_enclosure_area_well_rules_and_gdsii_roundtrip() {
    let rules = Sky130FoundryRulePack::load_verified_default().unwrap();
    let coupon = build_sky130_foundry_5metal_coupon(0, false);

    // Clean 5-metal coupon passes strict foundry DRC + antenna + GDSII round-trip
    let signoff = run_sky130a_foundry_signoff(&coupon, &rules);
    assert!(
        signoff.drc.clean,
        "expected clean 5M foundry DRC, got: {:?}",
        signoff.drc.violations
    );
    assert!(
        signoff.antenna.clean,
        "expected clean baseline antenna, got: {:?}",
        signoff.antenna.violations
    );
    assert!(signoff.signoff_pass);

    // GDSII v6.0 round-trip preserves Met5, Via4, Dnwell, Nwell
    let mut lib = LayoutLibrary::new("sky130a_5m_lib");
    lib.add_cell(coupon.clone());
    let gds_bytes = write_gdsii(&lib);
    let restored = read_gdsii(&gds_bytes).expect("GDSII round-trip");
    let rcell = restored.cell("sky130a_foundry_5m_coupon").unwrap();
    assert!(rcell.rects.iter().any(|r| r.layer == Sky130Layer::Met5));
    assert!(rcell.rects.iter().any(|r| r.layer == Sky130Layer::Via4));
    assert!(rcell.rects.iter().any(|r| r.layer == Sky130Layer::Dnwell));

    // Inject strict foundry defects and confirm each rule catches them
    let mut bad = LayoutCell::new("bad_5m_defects");
    // 1. Via4 enclosure by Met5 = 200 nm < 310 nm (m5.3) & Met5 area < 4.0 um^2 (m5.4)
    bad.add_rect(Sky130Layer::Met4, 0, 0, 1400, 1400);
    bad.add_rect(Sky130Layer::Via4, 300, 300, 1100, 1100); // 800x800 exact
    bad.add_rect(Sky130Layer::Met5, 100, 100, 1300, 1300); // enc=200 < 310, width=1200 < 1600, area=1.44 um^2 < 4.0 um^2
                                                           // 2. Non-square Via4 cut (via4.1)
    bad.add_rect(Sky130Layer::Via4, 5000, 0, 5700, 800);
    // 3. p+ diff with N-well enclosure 100 nm < 180 nm (difftap.8)
    bad.add_rect(Sky130Layer::Nwell, 0, 5000, 2000, 7000);
    bad.add_rect(Sky130Layer::Diff, 100, 5100, 1200, 5700);
    bad.add_rect(Sky130Layer::Psdm, 0, 5000, 1300, 5800);

    let drc = run_foundry_drc(&bad, &rules);
    assert!(!drc.clean);
    let rule_ids: Vec<&str> = drc.violations.iter().map(|v| v.rule.as_str()).collect();
    assert!(rule_ids.contains(&"m5.1"), "missing m5.1 in {rule_ids:?}");
    assert!(rule_ids.contains(&"m5.3"), "missing m5.3 in {rule_ids:?}");
    assert!(rule_ids.contains(&"m5.4"), "missing m5.4 in {rule_ids:?}");
    assert!(
        rule_ids.contains(&"via4.1"),
        "missing via4.1 in {rule_ids:?}"
    );
    assert!(
        rule_ids.contains(&"difftap.8"),
        "missing difftap.8 in {rule_ids:?}"
    );
}

#[test]
fn v2_1_1_antenna_table_ie_catches_long_met5_and_diode_bonus_repairs_it() {
    let rules = Sky130FoundryRulePack::load_verified_default().unwrap();

    // Two 0.6 um x 0.15 um gates = 0.18 um^2 total gate area.
    // A 30 um long Met5 tail (perim ~ 68 um, FLT=2.0 um -> sidewall ~ 136 um^2) yields ratio ~ 755 > 400 (FAIL without diode)
    // With a 1.0 um^2 protection diode tied to GATE_IN, SKY130 Table Ie grants 400 + 400*1.0 + 2200 = 3000 -> PASS!
    let long_no_diode = build_sky130_foundry_5metal_coupon(30_000, false);
    let ext_fail = extract_layout_netlist(&long_no_diode);
    let ant_fail = run_foundry_antenna_check(&long_no_diode, &ext_fail, &rules);
    assert!(
        !ant_fail.clean,
        "30 um Met5 tail on 0.18 um^2 gate must fail ar_q.met5.1 without diode"
    );
    assert!(ant_fail
        .violations
        .iter()
        .any(|v| v.rule_id == "ar_q.met5.1" && v.ratio > 400.0 && v.allowed_ratio == 400.0));

    let long_with_diode = build_sky130_foundry_5metal_coupon(30_000, true);
    let ext_pass = extract_layout_netlist(&long_with_diode);
    let ant_pass = run_foundry_antenna_check(&long_with_diode, &ext_pass, &rules);
    assert!(
        ant_pass.clean,
        "1 um^2 protection diode must clear Met5 antenna violation via SKY130 Table Ie bonus: {:?}",
        ant_pass.violations
    );
}

#[test]
fn v2_1_1_foundry_rcx_matches_authoritative_sky130a_resistance_and_6x6_cap_tables() {
    let rules = Sky130FoundryRulePack::load_verified_default().unwrap();

    // Build two overlapping nets: NET_A on Met1 (2 um x 10 um = 20 um^2) and NET_B on Met2 (2 um x 10 um)
    // plus a Via4 + Met5 strap (2 um x 20 um -> 10 squares * 29 mOhm/sq = 0.29 Ohm + 0.38 Ohm via4)
    let mut cell = LayoutCell::new("rcx_table_check");
    cell.add_rect(Sky130Layer::Met1, 0, 0, 2_000, 10_000);
    cell.add_label(Sky130Layer::Met1Label, 1_000, 5_000, "NET_A");

    cell.add_rect(Sky130Layer::Met2, 0, 0, 2_000, 10_000);
    cell.add_label(Sky130Layer::Met2, 1_000, 5_000, "NET_B");

    cell.add_rect(Sky130Layer::Met4, 20_000, 0, 22_000, 2_000);
    cell.add_rect(Sky130Layer::Via4, 20_600, 600, 21_400, 1_400);
    cell.add_rect(Sky130Layer::Met5, 20_000, 0, 40_000, 2_000);
    cell.add_label(Sky130Layer::Met5, 25_000, 1_000, "NET_TOP");

    let ext = extract_layout_netlist(&cell);
    let rcx = extract_foundry_rcx(&ext, &rules);

    // Check Met1-Met2 broadside coupling uses exact 133.861 aF/um^2 + fringe from SKY130A TSV
    let c_m1_m2 = rcx
        .coupling_caps
        .iter()
        .find(|c| c.layer_pair == "MET1-MET2")
        .expect("MET1-MET2 coupling cap");
    // Parallel = 133.861 * 20 = 2677.22 aF; fringe = 0.25*(67.045+48.193)*24 = 691.428 aF -> 3.3686 fF
    assert!(
        (c_m1_m2.cap_ff - 3.3686).abs() < 0.01,
        "unexpected MET1-MET2 cap_ff={}",
        c_m1_m2.cap_ff
    );

    // Check Met5 + Via4 resistance: Met4 1 sq (0.047) + Met5 10 sq (0.290) + Via4 (0.380) = 0.717 Ohm
    let top = rcx.nets.get("NET_TOP").expect("NET_TOP parasitics");
    assert_eq!(top.via4_cuts, 1);
    assert!(
        (top.resistance_ohm - 0.717).abs() < 1e-4,
        "expected 0.717 Ohm, got {}",
        top.resistance_ohm
    );
}
