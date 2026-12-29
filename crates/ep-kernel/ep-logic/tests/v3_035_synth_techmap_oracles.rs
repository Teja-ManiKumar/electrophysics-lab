//! TODO V3-035 — Industrial AIG/MIG Logic Synthesis & Delay/Area-Driven Technology Mapping Oracles.
//!
//! Covers:
//! 1. 32-bit Kogge-Stone & ripple-carry ALU synthesis, area/depth overhead <= 15%, 100% SAT CEC.
//! 2. Exact FIPS-197 AES S-box mapped onto SKY130A HD & GF180MCU with 256/256 parity + 100% SAT CEC.
//! 3. Sequential UART TX controller mapped onto SKY130A HD & GF180MCU with cycle parity + SAT CEC.
//! 4. Fail-closed incomplete `.lib` negative controls, custom `.lib` mapping, and `_1`/`_2`/`_4` sizing.

use ep_logic::{
    aig_levels, bitblast_rtl_module, cec_verify_aigs, compile_verilog_to_rtl_ir,
    gf180mcu_fd_sc_mcu7t5v0_builtin_liberty, parse_liberty, simulate_mapped_netlist,
    simulate_rtl_ir, sky130a_hd_builtin_liberty, synthesize_and_techmap_rtl,
    synthesize_and_techmap_verilog, techmap_aig, MapObjective,
};
use std::collections::BTreeMap;

/// Reference FIPS-197 AES S-box computed independently in Rust over GF(2^8) mod 0x11B.
fn fips197_sbox(x: u8) -> u8 {
    fn gf_mul(mut a: u8, mut b: u8) -> u8 {
        let mut p = 0u8;
        for _ in 0..8 {
            if (b & 1) != 0 {
                p ^= a;
            }
            let hi = (a & 0x80) != 0;
            a <<= 1;
            if hi {
                a ^= 0x1B;
            }
            b >>= 1;
        }
        p
    }
    let inv = if x == 0 {
        0u8
    } else {
        let mut acc = 1u8;
        let mut base = x;
        let mut exp = 254u8;
        while exp > 0 {
            if (exp & 1) != 0 {
                acc = gf_mul(acc, base);
            }
            base = gf_mul(base, base);
            exp >>= 1;
        }
        acc
    };
    let mut y = 0x63u8;
    for i in 0..8 {
        let bit = ((inv >> i) & 1)
            ^ ((inv >> ((i + 4) % 8)) & 1)
            ^ ((inv >> ((i + 5) % 8)) & 1)
            ^ ((inv >> ((i + 6) % 8)) & 1)
            ^ ((inv >> ((i + 7) % 8)) & 1);
        y ^= bit << i;
    }
    y
}

/// Generate pure combinational Verilog for the exact FIPS-197 AES S-box using the 4-multiply
/// Itoh-Tsujii inversion chain (`x^254`) over GF(2^8) mod `x^8+x^4+x^3+x+1` plus affine transform.
fn aes_sbox_verilog() -> String {
    let mut s = String::from("module aes_sbox(\n    input [7:0] x,\n    output [7:0] y\n);\n");

    // Emit linear GF(2^8) squaring `out = in^2 mod 0x11B` using full-signal assigns + concat
    let emit_sq = |buf: &mut String, out: &str, inp: &str| {
        buf.push_str(&format!("    wire [7:0] {out};\n"));
        let rows: [&str; 8] = [
            "0 ^ 4 ^ 6",
            "4 ^ 6 ^ 7",
            "1 ^ 5",
            "4 ^ 5 ^ 6 ^ 7",
            "2 ^ 4 ^ 7",
            "5 ^ 6",
            "3 ^ 5",
            "6 ^ 7",
        ];
        for (bit, expr) in rows.iter().enumerate() {
            let terms: Vec<String> = expr.split(" ^ ").map(|k| format!("{inp}[{k}]")).collect();
            buf.push_str(&format!(
                "    wire {out}_b{bit};\n    assign {out}_b{bit} = {};\n",
                terms.join(" ^ ")
            ));
        }
        buf.push_str(&format!(
            "    assign {out} = {{{out}_b7, {out}_b6, {out}_b5, {out}_b4, {out}_b3, {out}_b2, {out}_b1, {out}_b0}};\n"
        ));
    };

    // Emit GF(2^8) multiply `out = a * b mod 0x11B`
    let emit_mul = |buf: &mut String, out: &str, a: &str, b: &str| {
        let mut red = [0u8; 15];
        for (k, slot) in red.iter_mut().enumerate() {
            let mut v = 1u16 << k;
            for deg in (8..15).rev() {
                if (v & (1u16 << deg)) != 0 {
                    v ^= 0x11Bu16 << (deg - 8);
                }
            }
            *slot = v as u8;
        }
        buf.push_str(&format!("    wire [7:0] {out};\n"));
        for bit in 0..8 {
            let mut terms = Vec::new();
            for i in 0..8 {
                for j in 0..8 {
                    if ((red[i + j] >> bit) & 1) != 0 {
                        terms.push(format!("({a}[{i}] & {b}[{j}])"));
                    }
                }
            }
            buf.push_str(&format!(
                "    wire {out}_b{bit};\n    assign {out}_b{bit} = {};\n",
                terms.join(" ^ ")
            ));
        }
        buf.push_str(&format!(
            "    assign {out} = {{{out}_b7, {out}_b6, {out}_b5, {out}_b4, {out}_b3, {out}_b2, {out}_b1, {out}_b0}};\n"
        ));
    };

    // Itoh-Tsujii chain: x^2 -> x^3 -> x^6 -> x^12 -> x^15 -> x^30 -> x^60 -> x^63 -> x^126 -> x^127 -> x^254
    emit_sq(&mut s, "x2", "x");
    emit_mul(&mut s, "x3", "x2", "x");
    emit_sq(&mut s, "x6", "x3");
    emit_sq(&mut s, "x12", "x6");
    emit_mul(&mut s, "x15", "x12", "x3");
    emit_sq(&mut s, "x30", "x15");
    emit_sq(&mut s, "x60", "x30");
    emit_mul(&mut s, "x63", "x60", "x3");
    emit_sq(&mut s, "x126", "x63");
    emit_mul(&mut s, "x127", "x126", "x");
    emit_sq(&mut s, "inv", "x127");

    // FIPS-197 affine transformation `y = M * inv ^ 0x63`
    for i in 0..8 {
        let c = (0x63u8 >> i) & 1;
        let inv_str = format!(
            "inv[{i}] ^ inv[{}] ^ inv[{}] ^ inv[{}] ^ inv[{}]",
            (i + 4) % 8,
            (i + 5) % 8,
            (i + 6) % 8,
            (i + 7) % 8
        );
        if c == 1 {
            s.push_str(&format!(
                "    wire y_b{i};\n    assign y_b{i} = ~({inv_str});\n"
            ));
        } else {
            s.push_str(&format!(
                "    wire y_b{i};\n    assign y_b{i} = {inv_str};\n"
            ));
        }
    }
    s.push_str("    assign y = {y_b7, y_b6, y_b5, y_b4, y_b3, y_b2, y_b1, y_b0};\n");
    s.push_str("endmodule\n");
    s
}

#[test]
fn v3_035_32bit_kogge_stone_and_ripple_alu_synth_and_cec() {
    let sky = sky130a_hd_builtin_liberty();
    let gf = gf180mcu_fd_sc_mcu7t5v0_builtin_liberty();

    // 32-bit Kogge-Stone parallel-prefix ALU (add/sub/and/or/xor)
    let ks_alu = r#"
module alu32_ks(
    input [31:0] a,
    input [31:0] b,
    input [2:0] op,
    output [31:0] y
);
    wire sub;
    wire [31:0] b_eff;
    wire [31:0] p0;
    wire [31:0] g0_raw;
    wire [31:0] g0;
    wire [31:0] p1;
    wire [31:0] g1;
    wire [31:0] p2;
    wire [31:0] g2;
    wire [31:0] p3;
    wire [31:0] g3;
    wire [31:0] p4;
    wire [31:0] g4;
    wire [31:0] g5;
    wire [31:0] sum_ks;

    assign sub = (op == 3'd1);
    assign b_eff = sub ? (~b) : b;
    assign p0 = a ^ b_eff;
    assign g0_raw = a & b_eff;
    assign g0 = g0_raw | {31'd0, p0[0] & sub};
    assign g1 = g0 | (p0 & (g0 << 1));
    assign p1 = p0 & (p0 << 1);
    assign g2 = g1 | (p1 & (g1 << 2));
    assign p2 = p1 & (p1 << 2);
    assign g3 = g2 | (p2 & (g2 << 4));
    assign p3 = p2 & (p2 << 4);
    assign g4 = g3 | (p3 & (g3 << 8));
    assign p4 = p3 & (p3 << 8);
    assign g5 = g4 | (p4 & (g4 << 16));
    assign sum_ks = p0 ^ ((g5 << 1) | {31'd0, sub});

    assign y = (op == 3'd0 || op == 3'd1) ? sum_ks :
               (op == 3'd2) ? (a & b) :
               (op == 3'd3) ? (a | b) : (a ^ b);
endmodule
"#;

    // 32-bit ripple-carry reference ALU for formal Kogge-Stone vs ripple equivalence
    let ripple_alu = r#"
module alu32_ripple(
    input [31:0] a,
    input [31:0] b,
    input [2:0] op,
    output [31:0] y
);
    assign y = (op == 3'd0) ? (a + b) :
               (op == 3'd1) ? (a - b) :
               (op == 3'd2) ? (a & b) :
               (op == 3'd3) ? (a | b) : (a ^ b);
endmodule
"#;

    let (ks_rtl, _) = compile_verilog_to_rtl_ir(ks_alu).unwrap();
    let (rip_rtl, _) = compile_verilog_to_rtl_ir(ripple_alu).unwrap();
    let ks_aig = bitblast_rtl_module(&ks_rtl).unwrap();
    let rip_aig = bitblast_rtl_module(&rip_rtl).unwrap();

    // Formal SAT CEC proving 32-bit Kogge-Stone ALU == 32-bit Ripple ALU for all 2^67 inputs
    let cross_cec = cec_verify_aigs(&ks_aig, &rip_aig).unwrap();
    assert!(
        cross_cec.equivalent,
        "32-bit Kogge-Stone ALU must be SAT-equivalent to 32-bit ripple ALU: {cross_cec:?}"
    );
    assert_eq!(cross_cec.outputs_checked, 32);

    // Baseline unoptimized mapping vs full AIG/MIG synthesis + k<=6 techmap on SKY130A
    let baseline_sky = techmap_aig(&ks_aig, &sky, MapObjective::MinDelay).unwrap();
    let res_ks_delay = synthesize_and_techmap_rtl(&ks_rtl, &sky, MapObjective::MinDelay).unwrap();
    let res_ks_area = synthesize_and_techmap_rtl(&ks_rtl, &sky, MapObjective::MinArea).unwrap();
    let res_rip_gf = synthesize_and_techmap_rtl(&rip_rtl, &gf, MapObjective::MinDelay).unwrap();

    assert!(res_ks_delay.cec_report.equivalent);
    assert!(res_ks_area.cec_report.equivalent);
    assert!(res_rip_gf.cec_report.equivalent);

    // Area and delay must be within <= 15% overhead of baseline (in practice lower or equal)
    assert!(
        res_ks_area.netlist.total_area_um2 <= baseline_sky.total_area_um2 * 1.15,
        "MinArea overhead exceeded 15%: opt={} vs base={}",
        res_ks_area.netlist.total_area_um2,
        baseline_sky.total_area_um2
    );
    assert!(
        res_ks_delay.netlist.critical_path_ns <= baseline_sky.critical_path_ns * 1.15,
        "MinDelay overhead exceeded 15%: opt={} vs base={}",
        res_ks_delay.netlist.critical_path_ns,
        baseline_sky.critical_path_ns
    );

    // Verify Kogge-Stone has substantially lower combinational AIG depth than ripple-carry
    let (_, ks_depth) = aig_levels(&ks_aig);
    let (_, rip_depth) = aig_levels(&rip_aig);
    assert!(
        ks_depth < rip_depth,
        "expected Kogge-Stone depth ({ks_depth}) < ripple depth ({rip_depth})"
    );

    // Multi-output Half Adder fusion (`ha_1` / `addh_1`) should trigger on p0=a^b, g0=a&b
    assert!(
        res_ks_delay.multi_output_cells_used > 0,
        "expected multi-output HA cells in Kogge-Stone ALU: {:?}",
        res_ks_delay.netlist.cell_histogram
    );

    // Verify GF180MCU library cells were used for the GF180MCU run
    assert!(res_rip_gf
        .netlist
        .cell_histogram
        .keys()
        .all(|k| k.starts_with("gf180mcu_fd_sc_mcu7t5v0__")));

    // Functional spot-check on 32-bit edge values
    let vectors = [
        (0xFFFF_FFFFu64, 0x0000_0001u64, 0u64, 0x0000_0000u64),
        (0x1234_5678u64, 0x9ABC_DEF0u64, 0u64, 0xACF1_3568u64),
        (0x8000_0000u64, 0x0000_0001u64, 1u64, 0x7FFF_FFFFu64),
        (0xA5A5_5A5Au64, 0xFF00_0F0Fu64, 2u64, 0xA500_0A0Au64),
        (
            0xA5A5_5A5Au64,
            0x00FF_F0F0u64,
            4u64,
            0xA55A_AAAFu64 ^ 0x0000_0005,
        ),
    ];
    let cycs: Vec<BTreeMap<String, u64>> = vectors
        .iter()
        .map(|&(a, b, op, _)| BTreeMap::from([("a".into(), a), ("b".into(), b), ("op".into(), op)]))
        .collect();
    let rtl_sim = simulate_rtl_ir(&ks_rtl, &cycs).unwrap();
    let sky_sim = simulate_mapped_netlist(&res_ks_delay.netlist, &sky, &cycs).unwrap();
    let gf_sim = simulate_mapped_netlist(&res_rip_gf.netlist, &gf, &cycs).unwrap();
    assert_eq!(rtl_sim, sky_sim);
    assert_eq!(rtl_sim, gf_sim);
    assert_eq!(sky_sim[0]["y"], 0x0000_0000);
    assert_eq!(sky_sim[1]["y"], 0xACF1_3568);
    assert_eq!(sky_sim[2]["y"], 0x7FFF_FFFF);
}

#[test]
fn v3_035_aes_sbox_synth_techmap_sky130_and_gf180mcu_cec() {
    let sky = sky130a_hd_builtin_liberty();
    let gf = gf180mcu_fd_sc_mcu7t5v0_builtin_liberty();
    let src = aes_sbox_verilog();

    let (rtl, _) = compile_verilog_to_rtl_ir(&src).unwrap();
    let pre_aig = bitblast_rtl_module(&rtl).unwrap();
    let base_sky = techmap_aig(&pre_aig, &sky, MapObjective::MinArea).unwrap();

    let sky_res = synthesize_and_techmap_rtl(&rtl, &sky, MapObjective::MinArea).unwrap();
    let gf_res = synthesize_and_techmap_rtl(&rtl, &gf, MapObjective::MinDelay).unwrap();

    assert!(sky_res.cec_report.equivalent);
    assert!(gf_res.cec_report.equivalent);
    assert_eq!(sky_res.cec_report.outputs_checked, 8);
    assert_eq!(gf_res.cec_report.outputs_checked, 8);

    // AIG/MIG optimization should compress redundant cones and stay <= 15% overhead vs baseline
    assert!(
        sky_res.synth_report.and_nodes_after <= sky_res.synth_report.and_nodes_before,
        "AIG/MIG synth should not bloat AES S-box: {:?}",
        sky_res.synth_report
    );
    assert!(
        sky_res.netlist.total_area_um2 <= base_sky.total_area_um2 * 1.15,
        "AES S-box area exceeded 15% bound: {} vs {}",
        sky_res.netlist.total_area_um2,
        base_sky.total_area_um2
    );

    // Exhaustive 256/256 FIPS-197 truth-table verification on both SKY130A and GF180MCU netlists
    let all_inputs: Vec<BTreeMap<String, u64>> = (0u64..256)
        .map(|x| BTreeMap::from([("x".into(), x)]))
        .collect();
    let sky_out = simulate_mapped_netlist(&sky_res.netlist, &sky, &all_inputs).unwrap();
    let gf_out = simulate_mapped_netlist(&gf_res.netlist, &gf, &all_inputs).unwrap();

    assert_eq!(sky_out[0x00]["y"], 0x63);
    assert_eq!(sky_out[0x01]["y"], 0x7C);
    assert_eq!(sky_out[0x53]["y"], 0xED);
    assert_eq!(sky_out[0xFF]["y"], 0x16);

    for x in 0usize..256 {
        let expected = u64::from(fips197_sbox(x as u8));
        assert_eq!(
            sky_out[x]["y"], expected,
            "SKY130A AES S-box mismatch at x=0x{x:02X}"
        );
        assert_eq!(
            gf_out[x]["y"], expected,
            "GF180MCU AES S-box mismatch at x=0x{x:02X}"
        );
    }
}

#[test]
fn v3_035_uart_tx_controller_sequential_synth_and_cec() {
    let sky = sky130a_hd_builtin_liberty();
    let gf = gf180mcu_fd_sc_mcu7t5v0_builtin_liberty();

    let uart_verilog = r#"
module uart_tx_ctrl(
    input clk,
    input rst,
    input tx_start,
    input [7:0] tx_data,
    output tx_out,
    output tx_busy
);
    reg [1:0] state;
    reg [2:0] bit_idx;
    reg [7:0] shift_reg;
    reg tx_line;

    assign tx_out = tx_line;
    assign tx_busy = (state != 2'd0);

    always @(posedge clk or posedge rst) begin
        if (rst) begin
            state <= 2'd0;
            bit_idx <= 3'd0;
            shift_reg <= 8'd0;
            tx_line <= 1'b1;
        end else begin
            if (state == 2'd0) begin
                tx_line <= 1'b1;
                if (tx_start) begin
                    shift_reg <= tx_data;
                    bit_idx <= 3'd0;
                    state <= 2'd1;
                    tx_line <= 1'b0;
                end
            end else if (state == 2'd1) begin
                tx_line <= shift_reg[0];
                shift_reg <= {1'b0, shift_reg[7:1]};
                if (bit_idx == 3'd7) begin
                    state <= 2'd2;
                end else begin
                    bit_idx <= bit_idx + 3'd1;
                end
            end else begin
                tx_line <= 1'b1;
                state <= 2'd0;
            end
        end
    end
endmodule
"#;

    let (rtl, _) = compile_verilog_to_rtl_ir(uart_verilog).unwrap();
    let pre_aig = bitblast_rtl_module(&rtl).unwrap();
    let base_sky = techmap_aig(&pre_aig, &sky, MapObjective::MinDelay).unwrap();

    let sky_res = synthesize_and_techmap_rtl(&rtl, &sky, MapObjective::MinDelay).unwrap();
    let gf_res = synthesize_and_techmap_rtl(&rtl, &gf, MapObjective::MinDelay).unwrap();

    // 100% combinational + sequential (all DFF D-cones) SAT CEC proof
    assert!(sky_res.cec_report.equivalent);
    assert!(gf_res.cec_report.equivalent);
    assert_eq!(sky_res.netlist.sequential_cells, 14); // state(2)+bit_idx(3)+shift_reg(8)+tx_line(1)
    assert_eq!(gf_res.netlist.sequential_cells, 14);
    assert_eq!(sky_res.cec_report.dffs_checked, 14);
    assert!(sky_res.netlist.total_area_um2 <= base_sky.total_area_um2 * 1.15);

    // Check library-specific sequential DFF cells (both reset & preset variants)
    assert!(sky_res
        .netlist
        .cell_histogram
        .contains_key("sky130_fd_sc_hd__dfrtp_1"));
    assert!(sky_res
        .netlist
        .cell_histogram
        .contains_key("sky130_fd_sc_hd__dfstp_1"));
    assert!(gf_res
        .netlist
        .cell_histogram
        .contains_key("gf180mcu_fd_sc_mcu7t5v0__dffrnq_1"));
    assert!(gf_res
        .netlist
        .cell_histogram
        .contains_key("gf180mcu_fd_sc_mcu7t5v0__dffsnq_1"));

    // Simulate full 10-bit UART frame for byte 0xA5 (start=0, LSB..MSB=1,0,1,0,0,1,0,1, stop=1)
    let mut trace = Vec::new();
    let push_cyc = |t: &mut Vec<BTreeMap<String, u64>>, rst: u64, start: u64, data: u64| {
        t.push(BTreeMap::from([
            ("rst".into(), rst),
            ("tx_start".into(), start),
            ("tx_data".into(), data),
        ]));
    };
    push_cyc(&mut trace, 1, 0, 0x00); // reset
    push_cyc(&mut trace, 0, 1, 0xA5); // launch frame
    for _ in 0..12 {
        push_cyc(&mut trace, 0, 0, 0xA5);
    }

    let rtl_sim = simulate_rtl_ir(&rtl, &trace).unwrap();
    let sky_sim = simulate_mapped_netlist(&sky_res.netlist, &sky, &trace).unwrap();
    let gf_sim = simulate_mapped_netlist(&gf_res.netlist, &gf, &trace).unwrap();
    assert_eq!(rtl_sim, sky_sim, "SKY130A UART mismatch vs RTL");
    assert_eq!(rtl_sim, gf_sim, "GF180MCU UART mismatch vs RTL");
    // Idle high -> start bit low -> 8 data bits -> stop bit high
    assert_eq!(sky_sim[1]["tx_out"], 1);
    assert_eq!(sky_sim[2]["tx_out"], 0);
    assert_eq!(sky_sim[2]["tx_busy"], 1);
}

#[test]
fn v3_035_fail_closed_incomplete_liberty_custom_lib_and_drive_sizing() {
    let simple_v =
        "module m(input a, input b, input c, output y); assign y = (a & b) ^ c; endmodule";

    // 1. Fail-closed: `.lib` missing inverter (!A) must be refused before mapping
    let no_inv_lib = parse_liberty(
        r#"library (no_inv) {
        cell (nand2) {
            area : 4.0;
            pin (A) { direction : input; capacitance : 0.003; }
            pin (B) { direction : input; capacitance : 0.003; }
            pin (Y) { direction : output; function : "!(A & B)"; }
        }
    }"#,
    )
    .unwrap();
    let err1 = synthesize_and_techmap_verilog(simple_v, Some(&no_inv_lib), MapObjective::MinArea)
        .unwrap_err();
    assert!(
        err1.contains("LIB_INCOMPLETE_BASIS"),
        "expected LIB_INCOMPLETE_BASIS for missing inverter, got: {err1}"
    );

    // 2. Fail-closed: `.lib` with inverter + buffer only (no 2-input nonlinear gate) refused
    let inv_only_lib = parse_liberty(
        r#"library (inv_only) {
        cell (inv) {
            area : 2.0;
            pin (A) { direction : input; capacitance : 0.003; }
            pin (Y) { direction : output; function : "!A"; }
        }
        cell (buf) {
            area : 3.0;
            pin (A) { direction : input; capacitance : 0.003; }
            pin (X) { direction : output; function : "A"; }
        }
    }"#,
    )
    .unwrap();
    let err2 = synthesize_and_techmap_verilog(simple_v, Some(&inv_only_lib), MapObjective::MinArea)
        .unwrap_err();
    assert!(
        err2.contains("LIB_INCOMPLETE_BASIS"),
        "expected LIB_INCOMPLETE_BASIS for missing NAND/NOR basis, got: {err2}"
    );

    // 3. Arbitrary minimal custom user `.lib` succeeds with 100% SAT CEC
    let custom_lib = parse_liberty(
        r#"library (custom_stdcell_180) {
        time_unit : "1ns";
        capacitive_load_unit (1, pf);
        cell (u_inv_1) {
            area : 2.5;
            pin (I) { direction : input; capacitance : 0.003; }
            pin (ZN) { direction : output; function : "!I"; }
        }
        cell (u_nand2_1) {
            area : 4.0;
            pin (A1) { direction : input; capacitance : 0.003; }
            pin (A2) { direction : input; capacitance : 0.003; }
            pin (ZN) { direction : output; function : "!(A1 & A2)"; }
        }
        cell (u_aoi21_1) {
            area : 5.5;
            pin (A1) { direction : input; capacitance : 0.003; }
            pin (A2) { direction : input; capacitance : 0.003; }
            pin (B)  { direction : input; capacitance : 0.003; }
            pin (ZN) { direction : output; function : "!((A1 & A2) | B)"; }
        }
    }"#,
    )
    .unwrap();
    let custom_res =
        synthesize_and_techmap_verilog(simple_v, Some(&custom_lib), MapObjective::MinDelay)
            .unwrap();
    assert!(custom_res.cec_report.equivalent);
    assert!(custom_res
        .netlist
        .cell_histogram
        .keys()
        .all(|k| k.starts_with("u_")));

    // 4. Fanout/slew-aware `_2`/`_4` drive-strength upsizing on high-fanout critical net
    let sky = sky130a_hd_builtin_liberty();
    let high_fanout_v = r#"
module high_fanout(
    input a,
    input b,
    input [15:0] d,
    output [15:0] y
);
    wire shared;
    assign shared = a & b;
    assign y = {shared, shared, shared, shared, shared, shared, shared, shared, shared, shared, shared, shared, shared, shared, shared, shared} ^ d;
endmodule
"#;
    let hf_res =
        synthesize_and_techmap_verilog(high_fanout_v, Some(&sky), MapObjective::MinDelay).unwrap();
    assert!(hf_res.cec_report.equivalent);
    let has_upsized = hf_res.drive_strength_histogram.contains_key("_2")
        || hf_res.drive_strength_histogram.contains_key("_4");
    assert!(
        has_upsized,
        "expected fanout/slew-aware _2 or _4 drive strength selection, got: {:?}",
        hf_res.drive_strength_histogram
    );
}
