//! TODO V3-048 — Lossless LEF 5.8 / DEF 5.8 Round-Trip & Hierarchical 8/16/32-bit ALU Closure Oracles.

use ep_chip::alu_pnr::{run_hierarchical_alu_closure, six_hierarchical_alu_specs, AluCarryArch};
use ep_chip::lef_def::{
    parse_def, parse_lef, write_def, write_lef, DefComponent, DefDesign, DefNet, DefPin,
    DefRouteSeg, DefRow, DefTrack, LefDirection, LefLayer, LefLayerKind, LefLibrary, LefMacro,
    LefPin, LefRect, LefSite,
};

#[test]
fn v3_048_oracle1_lef58_def58_lossless_roundtrip_and_fail_closed() {
    let lef = LefLibrary {
        version: "5.8".into(),
        bus_bit_chars: "[]".into(),
        divider_char: "/".into(),
        units_dbu_per_micron: 1000,
        layers: vec![
            LefLayer {
                name: "MET1".into(),
                kind: LefLayerKind::Routing,
                direction: Some(LefDirection::Horizontal),
                pitch_nm: Some(340),
                width_nm: 140,
                spacing_nm: 140,
            },
            LefLayer {
                name: "VIA1".into(),
                kind: LefLayerKind::Cut,
                direction: None,
                pitch_nm: None,
                width_nm: 150,
                spacing_nm: 170,
            },
        ],
        sites: vec![LefSite {
            name: "unithd".into(),
            class: "CORE".into(),
            width_nm: 460,
            height_nm: 2720,
        }],
        macros: vec![LefMacro {
            name: "sky130_fd_sc_hd__inv_1".into(),
            class: "CORE".into(),
            origin_x_nm: 0,
            origin_y_nm: 0,
            size_x_nm: 1380,
            size_y_nm: 2720,
            symmetry: "X Y".into(),
            site: "unithd".into(),
            pins: vec![LefPin {
                name: "A".into(),
                direction: "INPUT".into(),
                pin_use: "SIGNAL".into(),
                rects: vec![LefRect {
                    layer: "MET1".into(),
                    x0_nm: 200,
                    y0_nm: 1000,
                    x1_nm: 440,
                    y1_nm: 1240,
                }],
            }],
            obs: vec![LefRect {
                layer: "MET1".into(),
                x0_nm: 0,
                y0_nm: 0,
                x1_nm: 1380,
                y1_nm: 240,
            }],
        }],
    };
    let lef_txt = write_lef(&lef).expect("write LEF");
    let lef_back = parse_lef(&lef_txt).expect("parse LEF");
    assert_eq!(lef_back, lef, "LEF 5.8 round-trip must be lossless");

    let def = DefDesign {
        version: "5.8".into(),
        design_name: "alu8_ripple".into(),
        units_dbu_per_micron: 1000,
        die_x0_nm: 0,
        die_y0_nm: 0,
        die_x1_nm: 40_000,
        die_y1_nm: 30_000,
        rows: vec![DefRow {
            name: "ROW_0".into(),
            site: "unithd".into(),
            orig_x_nm: 0,
            orig_y_nm: 0,
            orient: "N".into(),
            num_x: 80,
            num_y: 1,
            step_x_nm: 460,
            step_y_nm: 2720,
        }],
        tracks: vec![DefTrack {
            orient: "X".into(),
            start_nm: 230,
            num_tracks: 80,
            step_nm: 460,
            layer: "MET2".into(),
        }],
        components: vec![DefComponent {
            inst_name: "U1".into(),
            macro_name: "sky130_fd_sc_hd__inv_1".into(),
            status: "PLACED".into(),
            x_nm: 460,
            y_nm: 0,
            orient: "N".into(),
        }],
        pins: vec![DefPin {
            name: "A".into(),
            net_name: "a0".into(),
            direction: "INPUT".into(),
            pin_use: "SIGNAL".into(),
            layer: "MET1".into(),
            x_nm: 460,
            y_nm: 1000,
            orient: "N".into(),
        }],
        special_nets: vec![DefNet {
            name: "VDD".into(),
            pin_conns: vec![("U1".into(), "VPWR".into())],
            segments: vec![DefRouteSeg {
                layer: "MET4".into(),
                x0_nm: 0,
                y0_nm: 0,
                x1_nm: 0,
                y1_nm: 30_000,
                via: None,
            }],
        }],
        nets: vec![DefNet {
            name: "a0".into(),
            pin_conns: vec![("PIN".into(), "A".into()), ("U1".into(), "A".into())],
            segments: vec![
                DefRouteSeg {
                    layer: "MET1".into(),
                    x0_nm: 460,
                    y0_nm: 1000,
                    x1_nm: 2460,
                    y1_nm: 1000,
                    via: Some("VIA1".into()),
                },
                DefRouteSeg {
                    layer: "MET2".into(),
                    x0_nm: 2460,
                    y0_nm: 1000,
                    x1_nm: 2460,
                    y1_nm: 3000,
                    via: None,
                },
            ],
        }],
    };
    let def_txt = write_def(&def).expect("write DEF");
    let def_back = parse_def(&def_txt).expect("parse DEF");
    assert_eq!(def_back, def, "DEF 5.8 round-trip must be lossless");

    // Fail-closed malformed LEF / DEF checks.
    assert!(parse_lef("VERSION 5.8 ;\nLAYER MET1\n").is_err());
    assert!(parse_def("VERSION 5.8 ;\nDESIGN bad ;\nDIEAREA ( 0 0 ) ( 10 10 ) ;\n").is_err());
    assert!(
        parse_def("VERSION 5.8 ;\nDESIGN bad ;\nDIEAREA ( 10 10 ) ( 0 0 ) ;\nEND DESIGN\n")
            .is_err()
    );
    println!(
        "V3-048 Oracle1: LEF 5.8 ({} B) + DEF 5.8 ({} B) lossless round-trip + fail-closed PASS",
        lef_txt.len(),
        def_txt.len()
    );
}

#[test]
fn v3_048_oracle2_six_hierarchical_alus_in_ep_chip() {
    let specs = six_hierarchical_alu_specs();
    assert_eq!(specs.len(), 6);
    let mut prefix_32_delay = 0.0;
    let mut ripple_32_delay = 0.0;
    for spec in &specs {
        let rep = run_hierarchical_alu_closure(spec).expect("ALU signoff closure");
        assert!(rep.signoff_pass, "{} failed signoff: {rep:?}", spec.id);
        assert_eq!(rep.drc_errors, 0, "{} DRC nonzero", spec.id);
        assert!(rep.lvs_clean, "{} root-level LVS failed", spec.id);
        assert!(rep.pdn_kcl_residual_a < 1e-9, "{} PDN KCL fail", spec.id);
        assert!(rep.pdn_ir_pass, "{} PDN IR fail", spec.id);
        assert!(rep.sta_ss_wns_ps >= 0.0 && rep.sta_tt_wns_ps >= 0.0 && rep.sta_ff_wns_ps >= 0.0);
        assert!(rep.gds_roundtrip_ok && rep.lef_roundtrip_ok && rep.def_roundtrip_ok);
        if spec.bit_width == 32 && spec.arch == AluCarryArch::Prefix {
            prefix_32_delay = rep.critical_path_ss_ps;
        }
        if spec.bit_width == 32 && spec.arch == AluCarryArch::Ripple {
            ripple_32_delay = rep.critical_path_ss_ps;
        }
        println!(
            "V3-048 ALU {}: width={} drc=0 lvs=CLEAN ss_wns={:.1}ps pdn_ir={:.4}V gds/lef/def=EXACT sha256={}",
            spec.id,
            spec.bit_width,
            rep.sta_ss_wns_ps,
            rep.pdn_max_drop_v,
            &rep.gds_sha256[..12]
        );
    }
    assert!(
        prefix_32_delay < ripple_32_delay,
        "32-bit prefix ALU ({prefix_32_delay:.1} ps) must beat ripple ALU ({ripple_32_delay:.1} ps)"
    );
}
