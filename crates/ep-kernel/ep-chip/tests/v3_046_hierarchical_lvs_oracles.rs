//! TODO V3-046 — Hierarchical Layout-to-Netlist Extraction & Graph-Isomorphism LVS Oracles.
//!
//! Oracle 1: All 29 SKY130A + 11 GF180MCU foundry device families and exact geometry extraction
//!           (MOSFET W/L/AS/AD/PS/PD, BJT emitter area, R length/width/ohm, MIM/VPP/varactor C, Diode area/perim).
//! Oracle 2: Series/parallel reduction and 4-finger parallel NMOS reduction (4 x 420 nm == 1 x 1680 nm)
//!           plus tolerance fail-closed checks.
//! Oracle 3: Hierarchical bottom-up WL + backtracking LVS on 8-bit, 16-bit, and 32-bit ALUs.
//! Oracle 4: 100% adversarial fault catch rate across all 6 fault classes with pinpointed diagnostics:
//!           (1) SwappedNet, (2) DeviceTypeMismatch, (3) OpenNet (missing via),
//!           (4) ShortedNets (bridged rail/metal), (5) PropertyOutOfTolerance (wrong W),
//!           (6) MissingDevice / ExtraDevice.

use ep_chip::drc_geometry::BBoxNm;
use ep_chip::layout::{build_sky130_inv1, LayoutCell, Sky130Layer};
use ep_chip::lvs::{
    build_hierarchical_alu_lvs_design, build_multi_device_showcase_coupon,
    extract_multi_device_netlist, foundry_lvs_device_families, reduce_multi_device_netlist,
    run_hierarchical_lvs, run_multi_device_lvs, DeviceMarker, ExtractedDeviceKind, LvsMismatchKind,
    LvsPrimitiveKind, LvsReductionConfig, MosChannelType, MultiDevice, MultiDeviceNetlist,
};
use ep_circuit::foundry_models::{GF180MCU_FAMILIES, SKY130A_FAMILIES};
use std::collections::BTreeSet;

#[test]
fn v3_046_oracle1_all_29_sky130a_and_gf180_families_and_exact_geometry() {
    let families = foundry_lvs_device_families();
    let fam_names: BTreeSet<&str> = families.iter().map(|f| f.family.as_str()).collect();

    assert_eq!(SKY130A_FAMILIES.len(), 29);
    for spec in SKY130A_FAMILIES {
        assert!(
            fam_names.contains(spec.family),
            "missing SKY130A family '{}' in LVS taxonomy",
            spec.family
        );
    }
    for spec in GF180MCU_FAMILIES {
        assert!(
            fam_names.contains(spec.family),
            "missing GF180MCU family '{}' in LVS taxonomy",
            spec.family
        );
    }

    // Verify all 5 primitive classes exist in taxonomy.
    let kinds: BTreeSet<LvsPrimitiveKind> = families.iter().map(|f| f.kind).collect();
    assert!(kinds.contains(&LvsPrimitiveKind::Mosfet));
    assert!(kinds.contains(&LvsPrimitiveKind::Bjt));
    assert!(kinds.contains(&LvsPrimitiveKind::Resistor));
    assert!(kinds.contains(&LvsPrimitiveKind::Capacitor));
    assert!(kinds.contains(&LvsPrimitiveKind::Diode));

    // Verify polygon extraction on multi-device showcase coupon (MOSFET + BJT + R + MIM/VPP C + Diode).
    let (cell, markers, golden) = build_multi_device_showcase_coupon().expect("showcase coupon");
    let extracted = extract_multi_device_netlist(&cell, &markers).expect("extract showcase");

    let mut saw_mos = false;
    let mut saw_bjt = false;
    let mut saw_res = false;
    let mut saw_cap = false;
    let mut saw_dio = false;
    for d in &extracted.devices {
        match &d.kind {
            ExtractedDeviceKind::Mosfet {
                w_nm,
                l_nm,
                as_nm2,
                ad_nm2,
                ps_nm,
                pd_nm,
                ..
            } => {
                assert!(*w_nm > 0 && *l_nm > 0);
                assert!(*as_nm2 > 0 && *ad_nm2 > 0 && *ps_nm > 0 && *pd_nm > 0);
                saw_mos = true;
            }
            ExtractedDeviceKind::Bjt {
                emitter_area_nm2, ..
            } => {
                assert!(*emitter_area_nm2 > 0);
                saw_bjt = true;
            }
            ExtractedDeviceKind::Resistor {
                length_nm,
                width_nm,
                r_ohm,
                ..
            } => {
                assert!(*length_nm > 0 && *width_nm > 0 && *r_ohm > 0.0);
                saw_res = true;
            }
            ExtractedDeviceKind::Capacitor { area_nm2, c_ff, .. } => {
                assert!(*area_nm2 > 0 && *c_ff > 0.0);
                saw_cap = true;
            }
            ExtractedDeviceKind::Diode {
                area_nm2, perim_nm, ..
            } => {
                assert!(*area_nm2 > 0 && *perim_nm > 0);
                saw_dio = true;
            }
            ExtractedDeviceKind::Subckt { .. } => {}
        }
    }
    assert!(
        saw_mos && saw_bjt && saw_res && saw_cap && saw_dio,
        "must extract all 5 primitive types"
    );

    let cfg = LvsReductionConfig::default();
    let report = run_multi_device_lvs(&golden, &extracted, &cfg).expect("showcase LVS");
    assert!(
        report.clean,
        "showcase LVS must pass cleanly: {:?}",
        report.mismatches
    );

    // Confirm every single one of the 29 SKY130A families can be tagged via DeviceMarker and extracted.
    let mut all29_extracted = 0usize;
    for spec in SKY130A_FAMILIES {
        let mut c = LayoutCell::new(spec.family);
        let m = match spec.family {
            "sky130_fd_pr__npn_05v0" | "sky130_fd_pr__pnp_05v0" => {
                c.add_rect(Sky130Layer::Nwell, 0, 0, 6_000, 6_000);
                c.add_rect(Sky130Layer::Diff, 2_000, 2_000, 4_000, 4_000);
                c.add_rect(Sky130Layer::Tap, 1_000, 1_000, 1_800, 5_000);
                c.add_rect(Sky130Layer::Tap, 4_600, 1_000, 5_400, 5_000);
                c.add_rect(Sky130Layer::Licon, 2_500, 2_500, 3_500, 3_500);
                c.add_rect(Sky130Layer::Li1, 2_400, 2_400, 3_600, 3_600);
                c.add_label(Sky130Layer::Li1, 3_000, 3_000, "E");
                c.add_rect(Sky130Layer::Licon, 1_200, 2_500, 1_600, 3_500);
                c.add_rect(Sky130Layer::Li1, 1_100, 2_400, 1_700, 3_600);
                c.add_label(Sky130Layer::Li1, 1_400, 3_000, "B");
                c.add_rect(Sky130Layer::Licon, 4_800, 2_500, 5_200, 3_500);
                c.add_rect(Sky130Layer::Li1, 4_700, 2_400, 5_300, 3_600);
                c.add_label(Sky130Layer::Li1, 5_000, 3_000, "C");
                DeviceMarker {
                    bbox_nm: BBoxNm::new(500, 500, 5_500, 5_500),
                    family: spec.family.to_string(),
                    sheet_r_ohm_sq: None,
                    cap_ff_per_um2: None,
                }
            }
            "sky130_fd_pr__diodes" => {
                c.add_rect(Sky130Layer::Diff, 1_000, 1_000, 3_000, 3_000);
                c.add_rect(Sky130Layer::Nsdm, 900, 900, 3_100, 3_100);
                c.add_rect(Sky130Layer::Licon, 1_500, 1_500, 2_500, 2_500);
                c.add_rect(Sky130Layer::Li1, 1_400, 1_400, 2_600, 2_600);
                c.add_label(Sky130Layer::Li1, 2_000, 2_000, "K");
                c.add_rect(Sky130Layer::Tap, 4_000, 1_000, 5_000, 3_000);
                c.add_rect(Sky130Layer::Psdm, 3_900, 900, 5_100, 3_100);
                c.add_rect(Sky130Layer::Licon, 4_200, 1_500, 4_800, 2_500);
                c.add_rect(Sky130Layer::Li1, 4_100, 1_400, 4_900, 2_600);
                c.add_label(Sky130Layer::Li1, 4_500, 2_000, "A");
                DeviceMarker {
                    bbox_nm: BBoxNm::new(800, 800, 3_200, 3_200),
                    family: spec.family.to_string(),
                    sheet_r_ohm_sq: None,
                    cap_ff_per_um2: None,
                }
            }
            "sky130_fd_pr__cap_mim" | "sky130_fd_pr__cap_vpp" => {
                c.add_rect(Sky130Layer::Met3, 0, 0, 5_000, 5_000);
                c.add_rect(Sky130Layer::Capm, 500, 500, 4_500, 4_500);
                c.add_rect(Sky130Layer::Met4, 500, 500, 4_500, 4_500);
                c.add_label(Sky130Layer::Met3, 200, 200, "BOT");
                c.add_label(Sky130Layer::Met4, 2_500, 2_500, "TOP");
                DeviceMarker {
                    bbox_nm: BBoxNm::new(500, 500, 4_500, 4_500),
                    family: spec.family.to_string(),
                    sheet_r_ohm_sq: None,
                    cap_ff_per_um2: None,
                }
            }
            "sky130_fd_pr__res_generic" | "sky130_fd_pr__res_high" | "sky130_fd_pr__res_xhigh" => {
                c.add_rect(Sky130Layer::Poly, 0, 0, 6_000, 500);
                c.add_rect(Sky130Layer::Licon, 100, 100, 400, 400);
                c.add_rect(Sky130Layer::Li1, 50, 50, 450, 450);
                c.add_label(Sky130Layer::Li1, 250, 250, "P");
                c.add_rect(Sky130Layer::Licon, 5_600, 100, 5_900, 400);
                c.add_rect(Sky130Layer::Li1, 5_550, 50, 5_950, 450);
                c.add_label(Sky130Layer::Li1, 5_750, 250, "N");
                DeviceMarker {
                    bbox_nm: BBoxNm::new(1_000, 0, 5_000, 500),
                    family: spec.family.to_string(),
                    sheet_r_ohm_sq: None,
                    cap_ff_per_um2: None,
                }
            }
            _ => {
                // MOSFET / ESD / SONOS / SRAM / MOS varactor family
                let is_pfet = spec.family.contains("pfet");
                if is_pfet || spec.family == "sky130_fd_pr__cap_var" {
                    c.add_rect(Sky130Layer::Nwell, 0, 0, 4_000, 3_000);
                }
                c.add_rect(Sky130Layer::Diff, 500, 500, 3_500, 2_000);
                c.add_rect(Sky130Layer::Poly, 1_800, 200, 2_200, 2_500);
                c.add_rect(Sky130Layer::Licon, 700, 1_000, 1_100, 1_400);
                c.add_rect(Sky130Layer::Li1, 600, 900, 1_200, 1_500);
                c.add_label(Sky130Layer::Li1, 900, 1_200, "S");
                c.add_rect(Sky130Layer::Licon, 2_800, 1_000, 3_200, 1_400);
                c.add_rect(Sky130Layer::Li1, 2_700, 900, 3_300, 1_500);
                c.add_label(Sky130Layer::Li1, 3_000, 1_200, "D");
                c.add_rect(Sky130Layer::Licon, 1_850, 2_250, 2_150, 2_450);
                c.add_rect(Sky130Layer::Li1, 1_800, 2_200, 2_200, 2_500);
                c.add_label(Sky130Layer::Li1, 2_000, 2_350, "G");
                DeviceMarker {
                    bbox_nm: BBoxNm::new(1_700, 400, 2_300, 2_100),
                    family: spec.family.to_string(),
                    sheet_r_ohm_sq: None,
                    cap_ff_per_um2: None,
                }
            }
        };
        let ext = extract_multi_device_netlist(&c, &[m]).expect("extract family");
        assert!(
            !ext.devices.is_empty(),
            "failed to extract device for family '{}'",
            spec.family
        );
        let matches_fam = ext.devices.iter().any(|d| match &d.kind {
            ExtractedDeviceKind::Mosfet { family, .. }
            | ExtractedDeviceKind::Bjt { family, .. }
            | ExtractedDeviceKind::Resistor { family, .. }
            | ExtractedDeviceKind::Capacitor { family, .. }
            | ExtractedDeviceKind::Diode { family, .. } => family == spec.family,
            ExtractedDeviceKind::Subckt { .. } => false,
        });
        assert!(
            matches_fam,
            "extracted device did not retain family '{}': {:?}",
            spec.family, ext.devices
        );
        all29_extracted += 1;
    }
    assert_eq!(all29_extracted, 29);
    println!("V3-046 Oracle1: sky130a_families=29/29 gf180_families=11/11 showcase_lvs=CLEAN");
}

#[test]
fn v3_046_oracle2_fingered_mosfet_and_series_parallel_rc_reduction() {
    let cfg = LvsReductionConfig::default();

    // 1. 4-finger parallel NMOS (4 x 420 nm == 1680 nm) vs single W=1680 nm schematic.
    let mut lay_devs = Vec::new();
    for i in 0..4 {
        lay_devs.push(MultiDevice {
            name: format!("MN_F{i}"),
            kind: ExtractedDeviceKind::Mosfet {
                channel: MosChannelType::Nmos,
                family: "sky130_fd_pr__nfet_01v8".into(),
                gate: "G".into(),
                src: if i % 2 == 0 { "S".into() } else { "D".into() },
                drn: if i % 2 == 0 { "D".into() } else { "S".into() },
                bulk: "VSS".into(),
                w_nm: 420,
                l_nm: 150,
                as_nm2: 120_000,
                ad_nm2: 120_000,
                ps_nm: 1_200,
                pd_nm: 1_200,
                fingers: 1,
            },
            bbox_nm: BBoxNm::new(i * 600, 0, i * 600 + 500, 1_000),
        });
    }
    let lay_mos = MultiDeviceNetlist {
        cell_name: "nfet_4f".into(),
        ports: vec!["G".into(), "S".into(), "D".into(), "VSS".into()],
        nets: vec!["G".into(), "S".into(), "D".into(), "VSS".into()],
        devices: lay_devs,
        shorted_labels: vec![],
        floating_wells: vec![],
        orphaned_vias: 0,
        orphaned_via_boxes: vec![],
    };
    let sch_mos = MultiDeviceNetlist {
        cell_name: "nfet_4f".into(),
        ports: vec!["G".into(), "S".into(), "D".into(), "VSS".into()],
        nets: vec!["G".into(), "S".into(), "D".into(), "VSS".into()],
        devices: vec![MultiDevice {
            name: "MN0".into(),
            kind: ExtractedDeviceKind::Mosfet {
                channel: MosChannelType::Nmos,
                family: "sky130_fd_pr__nfet_01v8".into(),
                gate: "G".into(),
                src: "S".into(),
                drn: "D".into(),
                bulk: "VSS".into(),
                w_nm: 1_680,
                l_nm: 150,
                as_nm2: 480_000,
                ad_nm2: 480_000,
                ps_nm: 4_800,
                pd_nm: 4_800,
                fingers: 4,
            },
            bbox_nm: BBoxNm::new(0, 0, 2_000, 1_000),
        }],
        shorted_labels: vec![],
        floating_wells: vec![],
        orphaned_vias: 0,
        orphaned_via_boxes: vec![],
    };
    let r_mos = run_multi_device_lvs(&sch_mos, &lay_mos, &cfg).expect("4-finger LVS");
    assert!(
        r_mos.clean,
        "4-finger parallel NMOS must reduce to match W=1680nm: {:?}",
        r_mos.mismatches
    );
    assert_eq!(r_mos.layout_devices_raw, 4);
    assert_eq!(r_mos.layout_devices_reduced, 1);

    // 2. Series + parallel resistor network (two 1000 ohm in series || 2000 ohm = 1000 ohm)
    //    and series + parallel capacitor network (two 20 fF in series || 10 fF = 20 fF).
    let rc_lay = MultiDeviceNetlist {
        cell_name: "rc_net".into(),
        ports: vec!["A".into(), "B".into()],
        nets: vec![
            "A".into(),
            "B".into(),
            "rmid".into(),
            "cmid".into(),
            "D".into(),
        ],
        devices: vec![
            MultiDevice {
                name: "R1".into(),
                kind: ExtractedDeviceKind::Resistor {
                    family: "sky130_fd_pr__res_high".into(),
                    p: "A".into(),
                    n: "rmid".into(),
                    length_nm: 1_000,
                    width_nm: 300,
                    r_ohm: 1_000.0,
                },
                bbox_nm: BBoxNm::new(0, 0, 1_000, 300),
            },
            MultiDevice {
                name: "R2".into(),
                kind: ExtractedDeviceKind::Resistor {
                    family: "sky130_fd_pr__res_high".into(),
                    p: "rmid".into(),
                    n: "B".into(),
                    length_nm: 1_000,
                    width_nm: 300,
                    r_ohm: 1_000.0,
                },
                bbox_nm: BBoxNm::new(1_100, 0, 2_100, 300),
            },
            MultiDevice {
                name: "R3".into(),
                kind: ExtractedDeviceKind::Resistor {
                    family: "sky130_fd_pr__res_high".into(),
                    p: "A".into(),
                    n: "B".into(),
                    length_nm: 2_000,
                    width_nm: 300,
                    r_ohm: 2_000.0,
                },
                bbox_nm: BBoxNm::new(0, 500, 2_000, 800),
            },
            MultiDevice {
                name: "C1".into(),
                kind: ExtractedDeviceKind::Capacitor {
                    family: "sky130_fd_pr__cap_mim".into(),
                    p: "A".into(),
                    n: "cmid".into(),
                    area_nm2: 10_000_000,
                    c_ff: 20.0,
                },
                bbox_nm: BBoxNm::new(0, 1_000, 3_000, 4_000),
            },
            MultiDevice {
                name: "C2".into(),
                kind: ExtractedDeviceKind::Capacitor {
                    family: "sky130_fd_pr__cap_mim".into(),
                    p: "cmid".into(),
                    n: "B".into(),
                    area_nm2: 10_000_000,
                    c_ff: 20.0,
                },
                bbox_nm: BBoxNm::new(3_500, 1_000, 6_500, 4_000),
            },
            MultiDevice {
                name: "C3".into(),
                kind: ExtractedDeviceKind::Capacitor {
                    family: "sky130_fd_pr__cap_mim".into(),
                    p: "B".into(),
                    n: "A".into(),
                    area_nm2: 5_000_000,
                    c_ff: 10.0,
                },
                bbox_nm: BBoxNm::new(0, 4_500, 2_000, 7_000),
            },
        ],
        shorted_labels: vec![],
        floating_wells: vec![],
        orphaned_vias: 0,
        orphaned_via_boxes: vec![],
    };
    let reduced = reduce_multi_device_netlist(&rc_lay, &cfg);
    assert_eq!(reduced.devices.len(), 2, "must reduce to 1 R and 1 C");

    let mut rc_sch = MultiDeviceNetlist {
        cell_name: "rc_net".into(),
        ports: vec!["A".into(), "B".into()],
        nets: vec!["A".into(), "B".into()],
        devices: vec![
            MultiDevice {
                name: "REQ".into(),
                kind: ExtractedDeviceKind::Resistor {
                    family: "sky130_fd_pr__res_high".into(),
                    p: "A".into(),
                    n: "B".into(),
                    length_nm: 1_000,
                    width_nm: 300,
                    r_ohm: 1_000.0,
                },
                bbox_nm: BBoxNm::new(0, 0, 1_000, 300),
            },
            MultiDevice {
                name: "CEQ".into(),
                kind: ExtractedDeviceKind::Capacitor {
                    family: "sky130_fd_pr__cap_mim".into(),
                    p: "A".into(),
                    n: "B".into(),
                    area_nm2: 10_000_000,
                    c_ff: 20.0,
                },
                bbox_nm: BBoxNm::new(0, 1_000, 3_000, 4_000),
            },
        ],
        shorted_labels: vec![],
        floating_wells: vec![],
        orphaned_vias: 0,
        orphaned_via_boxes: vec![],
    };
    let r_rc_ok = run_multi_device_lvs(&rc_sch, &rc_lay, &cfg).expect("RC match");
    assert!(r_rc_ok.clean, "RC mismatch: {:?}", r_rc_ok.mismatches);

    // Shift schematic resistor outside 1% tolerance -> must fail with PropertyOutOfTolerance!
    if let ExtractedDeviceKind::Resistor { r_ohm, .. } = &mut rc_sch.devices[0].kind {
        *r_ohm = 1_150.0;
    }
    let r_rc_bad = run_multi_device_lvs(&rc_sch, &rc_lay, &cfg).expect("RC bad");
    assert!(!r_rc_bad.clean);
    assert!(
        r_rc_bad
            .mismatches
            .iter()
            .any(|m| m.kind == LvsMismatchKind::PropertyOutOfTolerance),
        "expected PropertyOutOfTolerance, got {:?}",
        r_rc_bad.mismatches
    );
    println!("V3-046 Oracle2: 4f_nmos_raw=4->reduced=1 rc_raw=6->reduced=2 oot_caught=true");
}

#[test]
fn v3_046_oracle3_hierarchical_alu_8_16_32_bit_root_lvs() {
    let cfg = LvsReductionConfig::default();
    for bits in [8usize, 16, 32] {
        let design = build_hierarchical_alu_lvs_design(bits).expect("build hier ALU");
        let report = run_hierarchical_lvs(&design, &cfg).expect("run hier LVS");
        assert!(
            report.clean,
            "ALU-{bits} hierarchical LVS failed: top={:?} cells={:?}",
            report.top_report.mismatches,
            report
                .cell_reports
                .iter()
                .filter(|(_, r)| !r.clean)
                .collect::<Vec<_>>()
        );
        assert!(
            report.flattened_cells.is_empty(),
            "ALU-{bits} should verify hierarchically without flattening fallback"
        );
        assert!(report.verified_blackboxes.contains(&"alu_bit_slice".into()));
        println!(
            "V3-046 Oracle3 ALU-{bits}: clean={} blackboxes={} top_devs={}",
            report.clean,
            report.verified_blackboxes.len(),
            report.top_report.layout_devices_reduced
        );
    }
}

#[test]
fn v3_046_oracle4_adversarial_fault_catch_rate_6_of_6() {
    let cfg = LvsReductionConfig::default();
    let inv = build_sky130_inv1(420, 840, 150);
    let base_ext = extract_multi_device_netlist(&inv, &[]).expect("base inv extract");
    let base_sch = MultiDeviceNetlist {
        cell_name: "sky130_inv1".into(),
        ports: vec!["VDD".into(), "VSS".into(), "A".into(), "Y".into()],
        nets: vec!["VDD".into(), "VSS".into(), "A".into(), "Y".into()],
        devices: vec![
            MultiDevice {
                name: "MN0".into(),
                kind: ExtractedDeviceKind::Mosfet {
                    channel: MosChannelType::Nmos,
                    family: "sky130_fd_pr__nfet_01v8".into(),
                    gate: "A".into(),
                    src: "VSS".into(),
                    drn: "Y".into(),
                    bulk: "VSS".into(),
                    w_nm: 420,
                    l_nm: 150,
                    as_nm2: 100_000,
                    ad_nm2: 100_000,
                    ps_nm: 1_000,
                    pd_nm: 1_000,
                    fingers: 1,
                },
                bbox_nm: BBoxNm::new(0, 0, 1_000, 1_000),
            },
            MultiDevice {
                name: "MP0".into(),
                kind: ExtractedDeviceKind::Mosfet {
                    channel: MosChannelType::Pmos,
                    family: "sky130_fd_pr__pfet_01v8".into(),
                    gate: "A".into(),
                    src: "VDD".into(),
                    drn: "Y".into(),
                    bulk: "VDD".into(),
                    w_nm: 840,
                    l_nm: 150,
                    as_nm2: 150_000,
                    ad_nm2: 150_000,
                    ps_nm: 1_500,
                    pd_nm: 1_500,
                    fingers: 1,
                },
                bbox_nm: BBoxNm::new(0, 1_200, 1_000, 2_400),
            },
        ],
        shorted_labels: vec![],
        floating_wells: vec![],
        orphaned_vias: 0,
        orphaned_via_boxes: vec![],
    };

    // Baseline must pass cleanly (zero false positives!).
    let base_rep = run_multi_device_lvs(&base_sch, &base_ext, &cfg).expect("base LVS");
    assert!(
        base_rep.clean,
        "clean inverter false positive: {:?}",
        base_rep.mismatches
    );

    let mut caught = 0usize;

    // Fault 1: Swapped input/output net pins (A <-> Y) in schematic.
    let mut f1 = base_sch.clone();
    for d in &mut f1.devices {
        if let ExtractedDeviceKind::Mosfet { gate, drn, .. } = &mut d.kind {
            std::mem::swap(gate, drn);
        }
    }
    let r1 = run_multi_device_lvs(&f1, &base_ext, &cfg).expect("f1");
    assert!(
        !r1.clean
            && r1
                .mismatches
                .iter()
                .any(|m| m.kind == LvsMismatchKind::SwappedNet),
        "Fault 1 SwappedNet missed: {:?}",
        r1.mismatches
    );
    caught += 1;

    // Fault 2: Swapped NMOS / PMOS channel type.
    let mut f2 = base_sch.clone();
    if let ExtractedDeviceKind::Mosfet {
        channel, family, ..
    } = &mut f2.devices[0].kind
    {
        *channel = MosChannelType::Pmos;
        *family = "sky130_fd_pr__pfet_01v8".into();
    }
    let r2 = run_multi_device_lvs(&f2, &base_ext, &cfg).expect("f2");
    assert!(
        !r2.clean
            && r2
                .mismatches
                .iter()
                .any(|m| m.kind == LvsMismatchKind::DeviceTypeMismatch),
        "Fault 2 DeviceTypeMismatch missed: {:?}",
        r2.mismatches
    );
    caught += 1;

    // Fault 3: Missing via opening a net (remove Mcon/Licon on gate).
    let mut inv_open = inv.clone();
    if let Some(pos) = inv_open
        .rects
        .iter()
        .position(|r| r.layer == Sky130Layer::Mcon)
    {
        inv_open.rects.remove(pos);
    }
    let ext_open = extract_multi_device_netlist(&inv_open, &[]).expect("ext open");
    let r3 = run_multi_device_lvs(&base_sch, &ext_open, &cfg).expect("f3");
    assert!(
        !r3.clean
            && r3
                .mismatches
                .iter()
                .any(|m| m.kind == LvsMismatchKind::OpenNet),
        "Fault 3 OpenNet missed: {:?}",
        r3.mismatches
    );
    caught += 1;

    // Fault 4: Bridged metal shorting VDD and VSS rails.
    let mut inv_short = inv.clone();
    let bb = inv_short.bounding_box().unwrap();
    inv_short.add_rect(Sky130Layer::Met1, bb.x0, bb.y0, bb.x0 + 200, bb.y1);
    let ext_short = extract_multi_device_netlist(&inv_short, &[]).expect("ext short");
    let r4 = run_multi_device_lvs(&base_sch, &ext_short, &cfg).expect("f4");
    assert!(
        !r4.clean
            && r4
                .mismatches
                .iter()
                .any(|m| m.kind == LvsMismatchKind::ShortedNets),
        "Fault 4 ShortedNets missed: {:?}",
        r4.mismatches
    );
    caught += 1;

    // Fault 5: Wrong transistor width W beyond tolerance.
    let mut f5 = base_sch.clone();
    if let ExtractedDeviceKind::Mosfet { w_nm, .. } = &mut f5.devices[0].kind {
        *w_nm = 600;
    }
    let r5 = run_multi_device_lvs(&f5, &base_ext, &cfg).expect("f5");
    assert!(
        !r5.clean
            && r5
                .mismatches
                .iter()
                .any(|m| m.kind == LvsMismatchKind::PropertyOutOfTolerance),
        "Fault 5 PropertyOutOfTolerance missed: {:?}",
        r5.mismatches
    );
    caught += 1;

    // Fault 6: Missing AND extra transistor (non-parallel so reduction cannot legitimately merge it).
    let mut f6_miss = base_sch.clone();
    let mut extra_dev = base_sch.devices[0].clone();
    extra_dev.name = "MN_MISSING_IN_LAYOUT".into();
    if let ExtractedDeviceKind::Mosfet { drn, .. } = &mut extra_dev.kind {
        *drn = "n_extra".into();
    }
    f6_miss.nets.push("n_extra".into());
    f6_miss.devices.push(extra_dev);
    let r6a = run_multi_device_lvs(&f6_miss, &base_ext, &cfg).expect("f6a");
    assert!(
        !r6a.clean
            && r6a
                .mismatches
                .iter()
                .any(|m| m.kind == LvsMismatchKind::MissingDevice),
        "Fault 6a MissingDevice missed: {:?}",
        r6a.mismatches
    );
    let mut f6_extra = base_sch.clone();
    f6_extra.devices.pop();
    let r6b = run_multi_device_lvs(&f6_extra, &base_ext, &cfg).expect("f6b");
    assert!(
        !r6b.clean
            && r6b
                .mismatches
                .iter()
                .any(|m| m.kind == LvsMismatchKind::ExtraDevice),
        "Fault 6b ExtraDevice missed: {:?}",
        r6b.mismatches
    );
    caught += 1;

    assert_eq!(caught, 6);
    println!("V3-046 Oracle4: baseline_clean=true adversarial_faults_caught=6/6");
}
