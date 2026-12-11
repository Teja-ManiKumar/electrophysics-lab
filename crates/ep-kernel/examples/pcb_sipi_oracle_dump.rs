//! Track 6C — Read-only Self-Generated PCB & SI/PI Oracle Dump.
//!
//! Builds real 4-layer routed PCB assemblies through `ep-pcb`, runs closed-loop
//! DRC + SI/PI + Thermal + Fab signoff (`run_pcb_sipi_signoff`), exports strict
//! KiCad 7/8 `.kicad_pcb` S-expressions (with internal round-trip verification)
//! and JLCPCB manufacturing `.zip` archives, and prints a SHA-256-sealed JSON
//! bundle on stdout.
//!
//! The external CI verifier (`scripts/v4-oracles/track6c-pcb-oracle.mjs`) pipes
//! these self-generated artifacts directly into:
//!   1. Live `kicad-cli pcb drc --format json` (clean = 0 errors & 0 unconnected;
//!      shorting-copper negative control >= 1 DRC error) + `kicad-cli pcb export`
//!      Gerbers & Excellon drill files.
//!   2. Independent Python/NumPy RF + SI/PI + JLCPCB-ZIP differential oracle
//!      (`scripts/v4-oracles/track6c-sipi-oracle.py`).
//!
//! Usage: `cargo run --locked -p ep-kernel --example pcb_sipi_oracle_dump`

use ep_core::ProvenanceBadge;
use ep_pcb::{
    encode_base64, export_jlcpcb_zip, export_kicad_pcb_assembly, export_manufacturing_bundle,
    parse_kicad_pcb_assembly, place_footprint, run_pcb_sipi_signoff, CopperLayer, CopperPour,
    DrcRules, FootprintPackage, PcbAssembly, PcbBoard, PcbSipiSignoffConfig, PcbStackup,
    TraceSegment, Via,
};
use serde_json::{json, Value};
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for block in (0..msg.len()).step_by(64) {
        let mut w = [0u32; 64];
        for (i, slot) in w.iter_mut().take(16).enumerate() {
            let o = block + i * 4;
            *slot = u32::from_be_bytes([msg[o], msg[o + 1], msg[o + 2], msg[o + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }
    state.iter().map(|v| format!("{v:08x}")).collect()
}

fn build_routed_4l_usb_pdn_assembly(name: &str, inject_copper_short: bool) -> PcbAssembly {
    let stackup = PcbStackup::fr4_4layer_1oz();
    let pins_3v3: [(&str, &str); 2] = [("1", "3V3"), ("2", "GND")];

    let footprints = vec![
        place_footprint(
            "C1",
            "10uF",
            "CL21A106",
            FootprintPackage::Smd0805,
            12.0,
            10.0,
            0.0,
            false,
            &pins_3v3,
        ),
        place_footprint(
            "C2",
            "100nF",
            "CL10B104",
            FootprintPackage::Smd0603,
            20.0,
            10.0,
            0.0,
            false,
            &pins_3v3,
        ),
        place_footprint(
            "C3",
            "10nF",
            "CL05B103",
            FootprintPackage::Smd0603,
            28.0,
            10.0,
            0.0,
            false,
            &pins_3v3,
        ),
    ];

    let mut segments: Vec<TraceSegment> = Vec::new();
    let mut vias: Vec<Via> = Vec::new();
    let mut p1_xs: Vec<f64> = Vec::new();
    let mut p2_xs: Vec<f64> = Vec::new();

    // Physically route every capacitor's pin 1 (3V3) to a top rail (y=14 mm) and
    // pin 2 (GND) to a bottom rail (y=6 mm) + stitching vias to B.Cu so KiCad DRC
    // verifies 100% copper connectivity (zero unconnected_items).
    for (idx, fp) in footprints.iter().enumerate() {
        let p1 = fp
            .local_pads
            .iter()
            .find(|p| p.pin == "1")
            .expect("cap pin 1");
        let p2 = fp
            .local_pads
            .iter()
            .find(|p| p.pin == "2")
            .expect("cap pin 2");
        let p1x = fp.x_mm + p1.x_mm;
        let p1y = fp.y_mm + p1.y_mm;
        let p2x = fp.x_mm + p2.x_mm;
        let p2y = fp.y_mm + p2.y_mm;
        p1_xs.push(p1x);
        p2_xs.push(p2x);

        segments.push(TraceSegment {
            id: format!("T_3V3_DROP_{idx}"),
            net: "3V3".into(),
            layer: CopperLayer::FCu,
            x1_mm: p1x,
            y1_mm: p1y,
            x2_mm: p1x,
            y2_mm: 14.0,
            width_mm: 0.45,
            is_power_net: true,
            max_voltage_v: 3.3,
        });
        segments.push(TraceSegment {
            id: format!("T_GND_DROP_{idx}"),
            net: "GND".into(),
            layer: CopperLayer::FCu,
            x1_mm: p2x,
            y1_mm: p2y,
            x2_mm: p2x,
            y2_mm: 6.0,
            width_mm: 0.45,
            is_power_net: true,
            max_voltage_v: 0.0,
        });
        vias.push(Via {
            id: format!("V_GND_{idx}"),
            net: "GND".into(),
            x_mm: p2x,
            y_mm: 6.0,
            drill_mm: 0.30,
            pad_diameter_mm: 0.60,
        });
    }

    // Horizontal 3V3 bus (F.Cu y=14 mm) and GND return bus (F.Cu & B.Cu y=6 mm)
    segments.push(TraceSegment {
        id: "T_3V3_BUS".into(),
        net: "3V3".into(),
        layer: CopperLayer::FCu,
        x1_mm: p1_xs[0],
        y1_mm: 14.0,
        x2_mm: *p1_xs.last().unwrap(),
        y2_mm: 14.0,
        width_mm: 0.60,
        is_power_net: true,
        max_voltage_v: 3.3,
    });
    segments.push(TraceSegment {
        id: "T_GND_BUS_TOP".into(),
        net: "GND".into(),
        layer: CopperLayer::FCu,
        x1_mm: p2_xs[0],
        y1_mm: 6.0,
        x2_mm: *p2_xs.last().unwrap(),
        y2_mm: 6.0,
        width_mm: 0.60,
        is_power_net: true,
        max_voltage_v: 0.0,
    });
    segments.push(TraceSegment {
        id: "T_GND_BUS_BOT".into(),
        net: "GND".into(),
        layer: CopperLayer::BCu,
        x1_mm: p2_xs[0],
        y1_mm: 6.0,
        x2_mm: *p2_xs.last().unwrap(),
        y2_mm: 6.0,
        width_mm: 0.80,
        is_power_net: true,
        max_voltage_v: 0.0,
    });

    // 90-Ohm USB differential pair (0.28 mm width, 0.22 mm edge spacing over 0.20 mm FR-4)
    segments.push(TraceSegment {
        id: "T_USB_DP".into(),
        net: "USB_DP".into(),
        layer: CopperLayer::FCu,
        x1_mm: 6.0,
        y1_mm: 24.00,
        x2_mm: 46.0,
        y2_mm: 24.00,
        width_mm: 0.32,
        is_power_net: false,
        max_voltage_v: 3.3,
    });
    segments.push(TraceSegment {
        id: "T_USB_DN".into(),
        net: "USB_DN".into(),
        layer: CopperLayer::FCu,
        x1_mm: 6.0,
        y1_mm: 24.54,
        x2_mm: 46.0,
        y2_mm: 24.54,
        width_mm: 0.32,
        is_power_net: false,
        max_voltage_v: 3.3,
    });

    // 50-Ohm single-ended clock channel (0.35 mm width, 40 mm length)
    segments.push(TraceSegment {
        id: "T_CLK_50R".into(),
        net: "CLK_50R".into(),
        layer: CopperLayer::FCu,
        x1_mm: 6.0,
        y1_mm: 32.00,
        x2_mm: 46.0,
        y2_mm: 32.00,
        width_mm: 0.35,
        is_power_net: false,
        max_voltage_v: 3.3,
    });

    // Fail-closed DRC negative control: deliberate copper short across USB_DP & USB_DN
    if inject_copper_short {
        segments.push(TraceSegment {
            id: "T_INJECTED_SHORT".into(),
            net: "3V3".into(),
            layer: CopperLayer::FCu,
            x1_mm: 16.0,
            y1_mm: 6.0,
            x2_mm: 16.0,
            y2_mm: 26.5,
            width_mm: 0.30,
            is_power_net: true,
            max_voltage_v: 3.3,
        });
    }

    let pours = vec![CopperPour {
        id: "POUR_GND".into(),
        net: "GND".into(),
        layer: CopperLayer::In1Cu,
        x0_mm: 1.5,
        y0_mm: 1.5,
        x1_mm: 53.5,
        y1_mm: 38.5,
        clearance_mm: 0.25,
        thermal_spoke_width_mm: 0.30,
        thermal_gap_mm: 0.25,
        solid_connect: false,
    }];

    PcbAssembly {
        board: PcbBoard {
            name: name.into(),
            width_mm: 55.0,
            height_mm: 40.0,
            stackup,
            segments,
            vias,
        },
        footprints,
        pours,
    }
}

fn evaluate_case(
    id: &str,
    title: &str,
    inject_copper_short: bool,
    transient_current_override: Option<f64>,
    expect_drc_clean: bool,
    expect_pi_pass: bool,
    expect_overall_pass: bool,
) -> Value {
    let asm = build_routed_4l_usb_pdn_assembly(id, inject_copper_short);
    let rules = DrcRules::default();
    let mut cfg = PcbSipiSignoffConfig::default();
    if let Some(i_trans) = transient_current_override {
        cfg.transient_current_a = i_trans;
    }

    let report = run_pcb_sipi_signoff(&asm, &cfg, &rules, false)
        .unwrap_or_else(|e| panic!("Track 6C case '{id}' run_pcb_sipi_signoff failed: {e}"));

    assert_eq!(
        report.drc_clean, expect_drc_clean,
        "Track 6C case '{id}': unexpected ep-pcb drc_clean"
    );
    assert_eq!(
        report.pi_pass, expect_pi_pass,
        "Track 6C case '{id}': unexpected ep-pcb pi_pass"
    );
    assert_eq!(
        report.overall_signoff_pass, expect_overall_pass,
        "Track 6C case '{id}': unexpected ep-pcb overall_signoff_pass (blocked by: {:?})",
        report.blocking_reasons
    );

    let kicad_pcb = export_kicad_pcb_assembly(&asm);
    let parsed_back = parse_kicad_pcb_assembly(&kicad_pcb, id)
        .unwrap_or_else(|e| panic!("Track 6C case '{id}' KiCad round-trip failed: {e}"));
    assert_eq!(parsed_back.footprints.len(), asm.footprints.len());
    assert_eq!(parsed_back.board.segments.len(), asm.board.segments.len());
    assert_eq!(parsed_back.board.vias.len(), asm.board.vias.len());
    assert_eq!(parsed_back.pours.len(), asm.pours.len());

    let bundle = export_manufacturing_bundle(&asm, &rules);
    let zip_bytes = export_jlcpcb_zip(&bundle);

    json!({
        "id": id,
        "title": title,
        "expectDrcClean": expect_drc_clean,
        "expectPiPass": expect_pi_pass,
        "expectOverallPass": expect_overall_pass,
        "runKicadExport": expect_drc_clean && expect_overall_pass,
        "stackup": asm.board.stackup,
        "config": cfg,
        "footprintCount": asm.footprints.len(),
        "segmentCount": asm.board.segments.len(),
        "viaCount": asm.board.vias.len(),
        "diffPairWidthMm": 0.32,
        "kicadPcbSha256": sha256_hex(kicad_pcb.as_bytes()),
        "kicadPcb": kicad_pcb,
        "jlcpcbZipSha256": sha256_hex(&zip_bytes),
        "jlcpcbZipByteLen": zip_bytes.len(),
        "jlcpcbZipBase64": encode_base64(&zip_bytes),
        "epPcbReport": report,
    })
}

fn main() {
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let cases = vec![
        evaluate_case(
            "pcb-4l-clean-usb-pdn",
            "Self-Generated 4-Layer USB-90R / CLK-50R / 3V3-PDN Reference Assembly",
            false,
            None,
            true,
            true,
            true,
        ),
        evaluate_case(
            "pcb-4l-drc-short-negctrl",
            "Fail-Closed DRC Negative Control (Injected 3V3-to-USB Copper Short)",
            true,
            None,
            false,
            true,
            false,
        ),
        evaluate_case(
            "pcb-4l-pdn-overload-negctrl",
            "Fail-Closed PDN Negative Control (12A Transient Load Exceeds Z_target)",
            false,
            Some(12.0),
            true,
            false,
            false,
        ),
    ];

    let payload = json!({
        "format": "invention-lab/track6c-self-generated-pcb-sipi-oracle/1",
        "provenance": ProvenanceBadge::SimulatedArchitecturalModel,
        "cases": cases,
    });

    println!(
        "{}",
        serde_json::to_string_pretty(&payload).expect("serialize Track 6C oracle dump")
    );
}
