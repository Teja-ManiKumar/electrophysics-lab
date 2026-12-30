//! TODO V3-040 — Real Multi-Thousand-Gate Open-RTL Regression Suite.
//!
//! Exercises the complete Track 04 pipeline end-to-end on 5 real hardware cores stored in
//! `benchmarks/v3_rtl/`:
//!   1. `serial_parallel_mul16`  — 16x16 radix-4 serial-parallel unsigned multiplier
//!   2. `pipelined_div16`        — 4-stage pipelined 16-bit restoring divider
//!   3. `xtea_aes_cipher`        — dual-mode 64-bit XTEA Feistel + 32-bit AES column cipher
//!   4. `comm_uart_spi_usb_cdc`  — integrated UART 8N1 + SPI-16 + USB-CDC NRZI/stuff/CRC5 + 2-FF CDC
//!   5. `rv32i_core`             — 32-bit RV32I processor core (R/I/S/B/U/J decode, ALU, branches, LSU)
//!
//! Every core must achieve:
//! - Clean SystemVerilog elaboration (`0` errors, `0` warnings) & RTL IR optimization
//! - Full AIG/MIG synthesis + SKY130A `sky130_fd_sc_hd` Liberty technology mapping
//! - 100% formal equivalence (`synthesize_and_techmap_rtl` CEC + V3-039 `cdcl_cec_aigs` miter proof)
//! - Exact cycle-for-cycle golden functional parity across RTL IR sim, mapped netlist sim,
//!   and `CompiledCycleSim`
//! - Finite positive-frequency MCMM STA signoff across `SS_125C_1V62`, `TT_25C_1V80`, `FF_M40C_1V98`

use ep_logic::{
    analyze_mcmm_sta, bitblast_rtl_module, cdcl_cec_aigs, compile_sv_to_rtl_ir,
    mapped_netlist_to_aig, parse_sdc, simulate_mapped_netlist, simulate_rtl_ir,
    sky130a_hd_builtin_liberty, synthesize_and_techmap_rtl, CdclCecVerdict, CdclConfig,
    CompiledCycleSim, Logic4Vec, MapObjective, MappedNetlist, McmmStaReport, RtlModule, SimNetlist,
    StaCornerConfig, StaModeConfig, SynthesisTechMapResult,
};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn benchmarks_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
        .join("benchmarks")
        .join("v3_rtl")
}

fn load_core_files(id: &str) -> (String, String) {
    let dir = benchmarks_dir();
    let sv = std::fs::read_to_string(dir.join(format!("{id}.sv")))
        .unwrap_or_else(|e| panic!("failed to read {id}.sv: {e}"));
    let sdc = std::fs::read_to_string(dir.join(format!("{id}.sdc")))
        .unwrap_or_else(|e| panic!("failed to read {id}.sdc: {e}"));
    (sv, sdc)
}

struct CorePipelineArtifacts {
    rtl: RtlModule,
    synth: SynthesisTechMapResult,
    sta: McmmStaReport,
    pre_aig_ands: usize,
}

/// Run full Track 04 pipeline: SV elaborate -> AIG bitblast -> AIG/MIG synth + SKY130 techmap
/// -> V3-039 CDCL miter CEC -> MCMM STA (SS/TT/FF with parsed SDC).
fn run_full_track4_pipeline(core_id: &str, top_module: &str) -> CorePipelineArtifacts {
    let (sv_src, sdc_src) = load_core_files(core_id);
    let lib = sky130a_hd_builtin_liberty();

    // 1. SV/Verilog parse, elaborate & word-level RTL optimization
    let elab = compile_sv_to_rtl_ir(&sv_src, Some(top_module))
        .unwrap_or_else(|e| panic!("[{core_id}] SV elaboration failed: {e:?}"));
    assert_eq!(elab.top_module, top_module);
    assert!(
        elab.diagnostics.is_empty(),
        "[{core_id}] expected zero elaboration diagnostics, got: {:?}",
        elab.diagnostics
    );

    // 2. Pre-synthesis AIG bitblast
    let pre_aig = bitblast_rtl_module(&elab.rtl_module)
        .unwrap_or_else(|e| panic!("[{core_id}] AIG bitblast failed: {e}"));
    let pre_aig_ands = pre_aig.and_gate_count();
    assert!(
        pre_aig_ands > 0,
        "[{core_id}] expected non-trivial AIG gate count"
    );

    // 3. AIG/MIG optimization + SKY130 Liberty technology mapping + integrated CEC
    let synth = synthesize_and_techmap_rtl(&elab.rtl_module, &lib, MapObjective::MinDelay)
        .unwrap_or_else(|e| panic!("[{core_id}] synth+techmap failed: {e}"));
    assert!(
        synth.netlist.total_cells > 0,
        "[{core_id}] mapped netlist must have >0 cells"
    );
    assert!(
        synth.cec_report.equivalent,
        "[{core_id}] synthesize_and_techmap_rtl CEC failed: {:?}",
        synth.cec_report
    );

    // 4. Independent V3-039 clean-room CDCL SAT Miter CEC proof
    let post_aig = mapped_netlist_to_aig(&synth.netlist, &lib)
        .unwrap_or_else(|e| panic!("[{core_id}] mapped_netlist_to_aig failed: {e}"));
    let cdcl_rep = cdcl_cec_aigs(&pre_aig, &post_aig, CdclConfig::default())
        .unwrap_or_else(|e| panic!("[{core_id}] CDCL CEC failed: {e}"));
    assert!(
        matches!(cdcl_rep.verdict, CdclCecVerdict::ProvenEquivalent { .. }),
        "[{core_id}] CDCL CEC did not prove equivalence: {:?}",
        cdcl_rep.verdict
    );

    // 5. Parse SDC & run 3-corner MCMM STA (SS/TT/FF)
    let sdc = parse_sdc(&sdc_src).unwrap_or_else(|e| panic!("[{core_id}] SDC parse failed: {e}"));
    let corners = StaCornerConfig::standard_ss_tt_ff();
    let modes = vec![StaModeConfig {
        name: "func".into(),
        sdc,
    }];
    let sta = analyze_mcmm_sta(&synth.netlist, &lib, None, None, &corners, &modes)
        .unwrap_or_else(|e| panic!("[{core_id}] MCMM STA failed: {e}"));

    assert_eq!(
        sta.scenarios.len(),
        3,
        "[{core_id}] expected 3 PVT scenarios"
    );
    let fmax = sta
        .signoff_f_max_mhz
        .unwrap_or_else(|| panic!("[{core_id}] signoff_f_max_mhz must be Some"));
    assert!(
        fmax.is_finite() && fmax > 0.0,
        "[{core_id}] signoff_f_max_mhz must be finite positive, got {fmax}"
    );
    // Verify SS <= TT <= FF setup slack physical monotonicity
    let ss_slack = sta.scenarios[0].worst_setup_slack_ns;
    let tt_slack = sta.scenarios[1].worst_setup_slack_ns;
    let ff_slack = sta.scenarios[2].worst_setup_slack_ns;
    assert!(
        ss_slack <= tt_slack + 1e-6 && tt_slack <= ff_slack + 1e-6,
        "[{core_id}] PVT monotonicity violated: SS={ss_slack:.3}ns TT={tt_slack:.3}ns FF={ff_slack:.3}ns"
    );

    println!(
        "[V3-040] {:<24} | pre_AIG_ANDs={:5} | mapped_cells={:5} (seq={:3}, comb={:5}) | CDCL_CEC=PROVEN | fmax={:6.1} MHz | SS_slack={:+.3} ns",
        core_id,
        pre_aig_ands,
        synth.netlist.total_cells,
        synth.netlist.sequential_cells,
        synth.netlist.combinational_cells,
        fmax,
        ss_slack
    );

    CorePipelineArtifacts {
        rtl: elab.rtl_module,
        synth,
        sta,
        pre_aig_ands,
    }
}

/// Drive synchronous clock cycles on `CompiledCycleSim` matching `simulate_rtl_ir` &
/// `simulate_mapped_netlist` pre-posedge snapshot semantics.
fn compiled_sim_run_cycles(
    netlist: &MappedNetlist,
    cycles: &[BTreeMap<String, u64>],
    output_widths: &[(&str, u16)],
) -> Vec<BTreeMap<String, u64>> {
    let sim_netlist = SimNetlist::from_mapped_netlist(netlist)
        .expect("SimNetlist::from_mapped_netlist must succeed");
    let mut sim =
        CompiledCycleSim::compile(&sim_netlist).expect("CompiledCycleSim::compile must succeed");
    sim.init_dffs_to_reset();

    let mut in_widths: BTreeMap<String, u16> = BTreeMap::new();
    for (name, w) in &netlist.primary_inputs {
        let entry = in_widths.entry(name.clone()).or_insert(0);
        *entry = (*entry).max((*w).max(1));
    }

    let set_port = |sim: &mut CompiledCycleSim, name: &str, width: u16, val: u64| {
        if width == 1 {
            let v = if (val & 1) != 0 {
                Logic4Vec::ones(1)
            } else {
                Logic4Vec::zero(1)
            };
            if let Some(id) = sim.net_id(name) {
                sim.set_net_by_id(id, v);
            }
            if let Some(id) = sim.net_id(&format!("{name}[0]")) {
                sim.set_net_by_id(id, v);
            }
        } else {
            for b in 0..width {
                let bit = ((val >> b) & 1) != 0;
                let v = if bit {
                    Logic4Vec::ones(1)
                } else {
                    Logic4Vec::zero(1)
                };
                if let Some(id) = sim.net_id(&format!("{name}[{b}]")) {
                    sim.set_net_by_id(id, v);
                }
            }
        }
    };

    let read_port = |sim: &CompiledCycleSim, name: &str, width: u16| -> u64 {
        let mut out = 0u64;
        for b in 0..width {
            let bit_name = format!("{name}[{b}]");
            let v = sim
                .get_net(&bit_name)
                .or_else(|_| sim.get_net(name))
                .expect("output net must exist in CompiledCycleSim");
            if v.to_vcd_string() == "1" {
                out |= 1u64 << b;
            }
        }
        out
    };

    let mut time_ps = 0u64;
    set_port(&mut sim, "clk", 1, 0);
    sim.eval_comb(time_ps);

    let mut results = Vec::with_capacity(cycles.len());
    for cyc in cycles {
        // Apply non-clock inputs while clk=0 and evaluate combinational outputs (pre-posedge)
        for (name, &w) in &in_widths {
            if name == "clk" {
                continue;
            }
            let val = cyc.get(name).copied().unwrap_or(0);
            set_port(&mut sim, name, w, val);
        }
        set_port(&mut sim, "clk", 1, 0);
        time_ps += 5_000;
        sim.eval_comb(time_ps);

        // Sample outputs before posedge (matches simulate_rtl_ir & simulate_mapped_netlist)
        let mut sample = BTreeMap::new();
        for &(oname, ow) in output_widths {
            sample.insert(oname.to_string(), read_port(&sim, oname, ow));
        }
        results.push(sample);

        // Commit prev_state with clk=0, then trigger rising edge of clk for next-cycle registers
        sim.step_at(time_ps, false);
        set_port(&mut sim, "clk", 1, 1);
        time_ps += 5_000;
        sim.step_at(time_ps, false);
    }
    results
}

fn assert_three_way_sim_parity(
    core_id: &str,
    rtl: &RtlModule,
    netlist: &MappedNetlist,
    cycles: &[BTreeMap<String, u64>],
    output_widths: &[(&str, u16)],
) -> Vec<BTreeMap<String, u64>> {
    let lib = sky130a_hd_builtin_liberty();
    let rtl_sim = simulate_rtl_ir(rtl, cycles)
        .unwrap_or_else(|e| panic!("[{core_id}] simulate_rtl_ir failed: {e}"));
    let gate_sim = simulate_mapped_netlist(netlist, &lib, cycles)
        .unwrap_or_else(|e| panic!("[{core_id}] simulate_mapped_netlist failed: {e}"));
    let comp_sim = compiled_sim_run_cycles(netlist, cycles, output_widths);

    assert_eq!(rtl_sim.len(), cycles.len());
    assert_eq!(gate_sim.len(), cycles.len());
    assert_eq!(comp_sim.len(), cycles.len());

    for t in 0..cycles.len() {
        for &(oname, _) in output_widths {
            let rv = rtl_sim[t].get(oname).copied().unwrap_or(0);
            let gv = gate_sim[t].get(oname).copied().unwrap_or(0);
            let cv = comp_sim[t].get(oname).copied().unwrap_or(0);
            assert_eq!(
                rv, gv,
                "[{core_id}] cycle {t} port '{oname}': RTL={rv:#x} != gate_sim={gv:#x}"
            );
            assert_eq!(
                rv, cv,
                "[{core_id}] cycle {t} port '{oname}': RTL={rv:#x} != CompiledCycleSim={cv:#x}"
            );
        }
    }
    rtl_sim
}

#[test]
fn v3_040_core1_serial_parallel_mul16_full_pipeline_and_parity() {
    let art = run_full_track4_pipeline("serial_parallel_mul16", "serial_parallel_mul16");

    let pairs: &[(u64, u64)] = &[(0x1234, 0x5678), (0xFFFF, 0x0002), (0x00AB, 0x00CD)];
    let mut cycles = Vec::new();
    // Cycle 0: synchronous reset
    cycles.push(BTreeMap::from([("rst".into(), 1)]));

    let mut check_cycles = Vec::new();
    for &(a, b) in pairs {
        // Launch cycle
        cycles.push(BTreeMap::from([
            ("rst".into(), 0),
            ("start".into(), 1),
            ("a".into(), a),
            ("b".into(), b),
        ]));
        // 8 radix-4 multiply cycles; result is visible on the following cycle
        for _ in 0..8 {
            cycles.push(BTreeMap::from([("rst".into(), 0), ("start".into(), 0)]));
        }
        check_cycles.push((cycles.len(), a * b));
    }
    // Trailing observation cycle for final pair's done/product
    cycles.push(BTreeMap::from([("rst".into(), 0), ("start".into(), 0)]));

    let out = assert_three_way_sim_parity(
        "serial_parallel_mul16",
        &art.rtl,
        &art.synth.netlist,
        &cycles,
        &[("product", 32), ("busy", 1), ("done", 1)],
    );

    for (idx, expected) in check_cycles {
        assert_eq!(out[idx]["done"], 1, "expected done=1 at cycle {idx}");
        assert_eq!(out[idx]["busy"], 0, "expected busy=0 at cycle {idx}");
        assert_eq!(
            out[idx]["product"], expected,
            "product mismatch at cycle {idx}"
        );
    }
}

#[test]
fn v3_040_core2_pipelined_div16_full_pipeline_and_parity() {
    let art = run_full_track4_pipeline("pipelined_div16", "pipelined_div16");

    let ops: &[(u64, u64, u64, u64, u64)] = &[
        (1000, 7, 142, 6, 0),
        (65535, 257, 255, 0, 0),
        (12345, 100, 123, 45, 0),
        (42, 0, 0xFFFF, 42, 1), // divide-by-zero RISC-V convention
        (0, 13, 0, 0, 0),
    ];

    let mut cycles = Vec::new();
    cycles.push(BTreeMap::from([("rst".into(), 1)]));
    for &(dvd, dvs, _, _, _) in ops {
        cycles.push(BTreeMap::from([
            ("rst".into(), 0),
            ("valid_in".into(), 1),
            ("dividend".into(), dvd),
            ("divisor".into(), dvs),
        ]));
    }
    // 4 flush cycles to drain 4-stage pipeline
    for _ in 0..4 {
        cycles.push(BTreeMap::from([("rst".into(), 0), ("valid_in".into(), 0)]));
    }

    let out = assert_three_way_sim_parity(
        "pipelined_div16",
        &art.rtl,
        &art.synth.netlist,
        &cycles,
        &[
            ("quotient", 16),
            ("remainder", 16),
            ("div_by_zero", 1),
            ("valid_out", 1),
        ],
    );

    // 4-stage pipeline: input issued at cycle 1+i appears at pre-posedge cycle 5+i
    for (i, &(_, _, exp_q, exp_r, exp_dbz)) in ops.iter().enumerate() {
        let t = 5 + i;
        assert_eq!(out[t]["valid_out"], 1, "valid_out at cycle {t}");
        assert_eq!(out[t]["div_by_zero"], exp_dbz, "div_by_zero at cycle {t}");
        assert_eq!(out[t]["quotient"], exp_q, "quotient at cycle {t}");
        assert_eq!(out[t]["remainder"], exp_r, "remainder at cycle {t}");
    }
}

fn ref_xtea_round(v0: u32, v1: u32, sum: u32, k: [u32; 4]) -> (u32, u32, u32) {
    let ks0 = k[(sum & 3) as usize];
    let f0 = ((v1 << 4) ^ (v1 >> 5)).wrapping_add(v1) ^ sum.wrapping_add(ks0);
    let v0n = v0.wrapping_add(f0);
    let sumn = sum.wrapping_add(0x9E37_79B9);
    let ks1 = k[((sumn >> 11) & 3) as usize];
    let f1 = ((v0n << 4) ^ (v0n >> 5)).wrapping_add(v0n) ^ sumn.wrapping_add(ks1);
    let v1n = v1.wrapping_add(f1);
    (v0n, v1n, sumn)
}

fn ref_aes_affine_byte(x: u8) -> u8 {
    let mix = x ^ x.rotate_left(1) ^ (x.rotate_left(2) & x.rotate_left(3));
    mix ^ mix.rotate_left(1) ^ mix.rotate_left(2) ^ mix.rotate_left(3) ^ mix.rotate_left(4) ^ 0x63
}

fn ref_xtime(a: u8) -> u8 {
    let sh = a << 1;
    if (a & 0x80) != 0 {
        sh ^ 0x1B
    } else {
        sh
    }
}

fn ref_aes_col_round(v0: u32, v1: u32, rcnt: u32, k: [u32; 4]) -> (u32, u32) {
    let ark = v0 ^ k[(rcnt & 3) as usize];
    let sb0 = ref_aes_affine_byte((ark & 0xFF) as u8);
    let sb1 = ref_aes_affine_byte(((ark >> 8) & 0xFF) as u8);
    let sb2 = ref_aes_affine_byte(((ark >> 16) & 0xFF) as u8);
    let sb3 = ref_aes_affine_byte(((ark >> 24) & 0xFF) as u8);
    let t = sb0 ^ sb1 ^ sb2 ^ sb3;
    let mc0 = sb0 ^ t ^ ref_xtime(sb0 ^ sb1);
    let mc1 = sb1 ^ t ^ ref_xtime(sb1 ^ sb2);
    let mc2 = sb2 ^ t ^ ref_xtime(sb2 ^ sb3);
    let mc3 = sb3 ^ t ^ ref_xtime(sb3 ^ sb0);
    let v0n = u32::from_le_bytes([mc0, mc1, mc2, mc3]) ^ v1;
    let v1n = u32::from_le_bytes([sb3, sb0, sb1, sb2]) ^ k[1];
    (v0n, v1n)
}

#[test]
fn v3_040_core3_xtea_aes_cipher_full_pipeline_and_parity() {
    let art = run_full_track4_pipeline("xtea_aes_cipher", "xtea_aes_cipher");

    let k = [0x0123_4567u32, 0x89AB_CDEF, 0xFEDC_BA98, 0x7654_3210];
    let d0 = 0xDEAD_BEEFu32;
    let d1 = 0xCAFE_BABEu32;

    let base_keys = |m: &mut BTreeMap<String, u64>| {
        m.insert("key0".into(), u64::from(k[0]));
        m.insert("key1".into(), u64::from(k[1]));
        m.insert("key2".into(), u64::from(k[2]));
        m.insert("key3".into(), u64::from(k[3]));
    };

    let mut cycles = Vec::new();
    // Cycle 0: reset
    let mut c0 = BTreeMap::from([("rst".into(), 1)]);
    base_keys(&mut c0);
    cycles.push(c0);

    // Cycle 1: load plaintext
    let mut c1 = BTreeMap::from([
        ("rst".into(), 0),
        ("load".into(), 1),
        ("din0".into(), u64::from(d0)),
        ("din1".into(), u64::from(d1)),
    ]);
    base_keys(&mut c1);
    cycles.push(c1);

    // Cycles 2..=5: 4 XTEA rounds (mode_aes = 0)
    for _ in 0..4 {
        let mut c = BTreeMap::from([
            ("rst".into(), 0),
            ("step".into(), 1),
            ("mode_aes".into(), 0),
        ]);
        base_keys(&mut c);
        cycles.push(c);
    }

    // Cycles 6..=8: 3 AES column rounds (mode_aes = 1)
    for _ in 0..3 {
        let mut c = BTreeMap::from([
            ("rst".into(), 0),
            ("step".into(), 1),
            ("mode_aes".into(), 1),
        ]);
        base_keys(&mut c);
        cycles.push(c);
    }

    // Cycle 9: trailing idle cycle to observe final AES round register state
    let mut c9 = BTreeMap::from([
        ("rst".into(), 0),
        ("step".into(), 0),
        ("mode_aes".into(), 1),
    ]);
    base_keys(&mut c9);
    cycles.push(c9);

    let out = assert_three_way_sim_parity(
        "xtea_aes_cipher",
        &art.rtl,
        &art.synth.netlist,
        &cycles,
        &[("dout0", 32), ("dout1", 32), ("round_cnt", 6)],
    );

    let mut rv0 = d0;
    let mut rv1 = d1;
    let mut rsum = 0u32;
    for r in 0..4u32 {
        (rv0, rv1, rsum) = ref_xtea_round(rv0, rv1, rsum, k);
        let t = 3 + r as usize;
        assert_eq!(out[t]["dout0"], u64::from(rv0), "XTEA round {r} dout0");
        assert_eq!(out[t]["dout1"], u64::from(rv1), "XTEA round {r} dout1");
        assert_eq!(out[t]["round_cnt"], u64::from(r + 1));
    }
    for r in 0..3u32 {
        (rv0, rv1) = ref_aes_col_round(rv0, rv1, 4 + r, k);
        let t = 7 + r as usize;
        assert_eq!(out[t]["dout0"], u64::from(rv0), "AES round {r} dout0");
        assert_eq!(out[t]["dout1"], u64::from(rv1), "AES round {r} dout1");
        assert_eq!(out[t]["round_cnt"], u64::from(5 + r));
    }
}

#[test]
fn v3_040_core4_comm_uart_spi_usb_cdc_full_pipeline_and_parity() {
    let art = run_full_track4_pipeline("comm_uart_spi_usb_cdc", "comm_uart_spi_usb_cdc");

    let mut cycles = Vec::new();
    // Cycle 0: reset
    cycles.push(BTreeMap::from([("rst".into(), 1)]));

    // Drive UART TX 0xA5 (baud_div=0), SPI 16-bit word 0xC35A with MISO=0xA5C3,
    // USB 7 consecutive '1's (triggering bit-stuff on 7th valid cycle), and async_sof_in pulse.
    let miso_word: u16 = 0xA5C3;
    for t in 0..35usize {
        let mut c = BTreeMap::from([
            ("rst".into(), 0u64),
            ("uart_start".into(), u64::from(t == 0)),
            ("uart_tx_data".into(), 0xA5),
            ("uart_baud_div".into(), 0),
            ("spi_start".into(), u64::from(t == 0)),
            ("spi_tx_word".into(), 0xC35A),
            ("usb_token_data".into(), 0x2B5),
            ("async_sof_in".into(), u64::from(t >= 2)),
        ]);
        // MISO sampled on rising edges of SCLK (t = 1, 3, 5, ..., 31 -> bit 15 down to 0)
        let bit_idx = if t >= 1 { ((t - 1) / 2).min(15) } else { 0 };
        let miso_bit = ((miso_word >> (15 - bit_idx)) & 1) as u64;
        c.insert("spi_miso".into(), miso_bit);

        // USB valid for t=0..=7 with continuous '1' input -> stuff activates at cycle 8
        c.insert("usb_valid".into(), u64::from(t <= 7));
        c.insert("usb_bit_in".into(), 1);
        cycles.push(c);
    }

    let out = assert_three_way_sim_parity(
        "comm_uart_spi_usb_cdc",
        &art.rtl,
        &art.synth.netlist,
        &cycles,
        &[
            ("uart_tx", 1),
            ("uart_busy", 1),
            ("spi_sclk", 1),
            ("spi_mosi", 1),
            ("spi_cs_n", 1),
            ("spi_rx_word", 16),
            ("spi_done", 1),
            ("usb_nrzi_out", 1),
            ("usb_stuff_active", 1),
            ("usb_crc5", 5),
            ("sof_sync_out", 1),
        ],
    );

    // 1. UART 8N1 frame for 0xA5: start(0), 1, 0, 1, 0, 0, 1, 0, 1, stop(1)
    let expected_uart: [u64; 10] = [0, 1, 0, 1, 0, 0, 1, 0, 1, 1];
    for (i, &ebit) in expected_uart.iter().enumerate() {
        assert_eq!(out[2 + i]["uart_tx"], ebit, "UART bit {i} mismatch");
    }
    assert_eq!(
        out[12]["uart_busy"], 0,
        "UART should return idle after stop bit"
    );

    // 2. SPI 16-bit full-duplex completion after 32 half-cycles -> visible at cycle 34
    assert_eq!(out[34]["spi_done"], 1, "SPI should complete at cycle 34");
    assert_eq!(
        out[34]["spi_rx_word"],
        u64::from(miso_word),
        "SPI RX word must match shifted MISO pattern"
    );

    // 3. USB-CDC bit stuffing triggers after 6 consecutive '1's (visible at cycle 8)
    assert_eq!(
        out[8]["usb_stuff_active"], 1,
        "USB bit-stuffer must activate after 6 consecutive 1s"
    );

    // 4. 2-FF CDC synchronizer latency: async_sof_in asserted at cycle 3 -> sof_sync_out high at cycle 5
    assert_eq!(out[4]["sof_sync_out"], 0);
    assert_eq!(out[5]["sof_sync_out"], 1);
}

// RV32I instruction encoders
fn rv_addi(rd: u32, rs1: u32, imm: i32) -> u32 {
    (((imm as u32) & 0xFFF) << 20) | (rs1 << 15) | (rd << 7) | 0b001_0011
}
fn rv_r(funct7: u32, rs2: u32, rs1: u32, funct3: u32, rd: u32) -> u32 {
    (funct7 << 25) | (rs2 << 20) | (rs1 << 15) | (funct3 << 12) | (rd << 7) | 0b011_0011
}
fn rv_beq(rs1: u32, rs2: u32, imm: i32) -> u32 {
    let u = imm as u32;
    (((u >> 12) & 1) << 31)
        | (((u >> 5) & 0x3F) << 25)
        | (rs2 << 20)
        | (rs1 << 15)
        | (((u >> 1) & 0xF) << 8)
        | (((u >> 11) & 1) << 7)
        | 0b110_0011
}
fn rv_sw(rs1: u32, rs2: u32, imm: i32) -> u32 {
    let u = imm as u32;
    (((u >> 5) & 0x7F) << 25)
        | (rs2 << 20)
        | (rs1 << 15)
        | (0b010 << 12)
        | ((u & 0x1F) << 7)
        | 0b010_0011
}

#[test]
fn v3_040_core5_rv32i_32bit_core_full_pipeline_and_parity() {
    let art = run_full_track4_pipeline("rv32i_core", "rv32i_core");

    // Program executing arithmetic, taken branch (skipping poison ADDI), and store
    let prog: [u32; 7] = [
        rv_addi(1, 0, 10),          // PC=0x00: x1 = 10
        rv_addi(2, 0, 25),          // PC=0x04: x2 = 25
        rv_r(0, 2, 1, 0b000, 3),    // PC=0x08: x3 = x1 + x2 = 35
        rv_r(0x20, 1, 2, 0b000, 4), // PC=0x0C: x4 = x2 - x1 = 15
        rv_beq(3, 3, 8),            // PC=0x10: taken -> PC=0x18 (skips PC=0x14)
        rv_addi(1, 0, 99),          // PC=0x14: SKIPPED poison instruction
        rv_sw(4, 3, 16),            // PC=0x18: SW x3 (35) to addr x4+16 = 31
    ];

    let fetch_pcs: [usize; 6] = [0, 1, 2, 3, 4, 6];
    let mut cycles = Vec::new();
    cycles.push(BTreeMap::from([("rst".into(), 1)]));
    for &idx in &fetch_pcs {
        cycles.push(BTreeMap::from([
            ("rst".into(), 0),
            ("imem_rdata".into(), u64::from(prog[idx])),
            ("dmem_rdata".into(), 0),
        ]));
    }
    // Trailing NOP cycle so post-store PC & architectural registers are visible
    cycles.push(BTreeMap::from([
        ("rst".into(), 0),
        ("imem_rdata".into(), u64::from(rv_addi(0, 0, 0))),
        ("dmem_rdata".into(), 0),
    ]));

    let out = assert_three_way_sim_parity(
        "rv32i_core",
        &art.rtl,
        &art.synth.netlist,
        &cycles,
        &[
            ("imem_addr", 32),
            ("dmem_addr", 32),
            ("dmem_wdata", 32),
            ("dmem_we", 1),
            ("dbg_wb_data", 32),
            ("dbg_x1", 32),
            ("dbg_x2", 32),
            ("dbg_x3", 32),
        ],
    );

    // Pre-posedge snapshots: cycle 1 executes PC=0 (ADDI x1=10), visible at cycle 2
    assert_eq!(out[1]["imem_addr"], 0);
    assert_eq!(out[2]["imem_addr"], 4);
    assert_eq!(out[2]["dbg_x1"], 10);
    assert_eq!(out[3]["dbg_x2"], 25);
    assert_eq!(out[4]["dbg_x3"], 35);
    // Cycle 5 executes taken BEQ at PC=0x10 -> jumps to PC=0x18 (skipping poison ADDI x1=99)
    assert_eq!(out[5]["imem_addr"], 0x10);
    assert_eq!(out[6]["imem_addr"], 0x18);
    assert_eq!(out[6]["dbg_x1"], 10, "branch must skip poison ADDI x1=99");
    // Cycle 6 executes SW x3 (35) to addr x4+16 = 31
    assert_eq!(out[6]["dmem_we"], 1);
    assert_eq!(out[6]["dmem_addr"], 31);
    assert_eq!(out[6]["dmem_wdata"], 35);
    // Cycle 7 confirms post-store PC & architectural registers
    assert_eq!(out[7]["imem_addr"], 0x1C);
    assert_eq!(out[7]["dbg_x1"], 10);
    assert_eq!(out[7]["dbg_x2"], 25);
    assert_eq!(out[7]["dbg_x3"], 35);
}

#[test]
fn v3_040_suite_manifest_and_multithousand_gate_scale_oracle() {
    let manifest_raw = std::fs::read_to_string(benchmarks_dir().join("manifest.json"))
        .expect("benchmarks/v3_rtl/manifest.json must exist");
    let manifest: serde_json::Value =
        serde_json::from_str(&manifest_raw).expect("manifest.json must be valid JSON");
    let cores = manifest["cores"]
        .as_array()
        .expect("manifest.cores must be array");
    assert_eq!(cores.len(), 5, "suite must cover all 5 regression cores");

    let mut total_pre_aig_ands = 0usize;
    let mut total_mapped_cells = 0usize;
    for entry in cores {
        let id = entry["id"].as_str().expect("core id");
        let top = entry["top"].as_str().expect("core top");
        let art = run_full_track4_pipeline(id, top);
        total_pre_aig_ands += art.pre_aig_ands;
        total_mapped_cells += art.synth.netlist.total_cells;
        assert!(art.sta.signoff_f_max_mhz.unwrap_or(0.0) > 0.0);
    }

    println!(
        "[V3-040] TOTAL REGRESSION SUITE: cores=5 | pre_AIG_ANDs={} | SKY130_mapped_cells={}",
        total_pre_aig_ands, total_mapped_cells
    );
    assert!(
        total_pre_aig_ands >= 4_000,
        "suite must exercise multi-thousand-gate RTL (got {total_pre_aig_ands} AIG AND gates)"
    );
    assert!(
        total_mapped_cells >= 2_500,
        "suite must map multi-thousand standard cells (got {total_mapped_cells} SKY130 cells)"
    );
}
