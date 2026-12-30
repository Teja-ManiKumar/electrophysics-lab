//! TODO V3-052 — Synthesizable Custom-ISA HDL Generator & Static Validation Oracles.

use ep_chip::isa::encode;
use ep_chip::{
    emit_custom_isa_hdl, emit_systolic_mac_2x2_hdl, eval_custom_op, reference_mac_crc_bitperm_spec,
    run_custom_isa_golden_trace, validate_custom_isa_hdl, Cpu, CpuIsa, CustomHdlMode, CustomOpKind,
    ExtendedCustomIsaHook, PipelineStageSpec,
};

#[test]
fn v3_052_oracle1_fail_closed_opcode_collisions_and_pipeline_hazards() {
    // 1. Collision with standard RV32I opcode space (0x33 = OP).
    let mut rv_hit = reference_mac_crc_bitperm_spec();
    rv_hit.ops[0].opcode_7bit = 0x33;
    assert!(validate_custom_isa_hdl(&rv_hit).is_err());

    // 2. Duplicate (opcode, funct3, funct7) between sibling custom ops.
    let mut dup = reference_mac_crc_bitperm_spec();
    dup.ops[1].funct3 = dup.ops[0].funct3;
    dup.ops[1].funct7 = dup.ops[0].funct7;
    assert!(emit_custom_isa_hdl(&dup).is_err());

    // 3. Unforwarded pipeline write-before-read hazard.
    let mut haz = reference_mac_crc_bitperm_spec();
    haz.pipeline_stages = vec![
        PipelineStageSpec {
            name: "EX".into(),
            stage_index: 1,
            depends_on: vec!["WB".into()],
            bypass_available: false,
        },
        PipelineStageSpec {
            name: "WB".into(),
            stage_index: 2,
            depends_on: vec![],
            bypass_available: false,
        },
    ];
    assert!(emit_custom_isa_hdl(&haz).is_err());

    // 4. Valid SystemVerilog & Verilog-2005 emission.
    let mut sv = reference_mac_crc_bitperm_spec();
    sv.mode = CustomHdlMode::SystemVerilog;
    let art_sv = emit_custom_isa_hdl(&sv).unwrap();
    assert!(art_sv.source.contains("always_comb"));
    let art_sys = emit_systolic_mac_2x2_hdl("ep_sys", 4, CustomHdlMode::Verilog2005).unwrap();
    assert!(art_sys.source.contains("module ep_sys_systolic2x2"));
    println!("V3-052 Oracle1: rv32_collision=REJECTED dup_encoding=REJECTED hazard=REJECTED SV_emit=PASS");
}

#[test]
fn v3_052_oracle2_extended_custom_hook_matches_golden_trace() {
    let spec = reference_mac_crc_bitperm_spec();
    let stream = vec![(0, 3, 5, 7), (1, 0xA5, 0x3C, 0), (2, 0b1011_0010, 0, 0)];
    let golden = run_custom_isa_golden_trace(&spec, &stream).unwrap();
    assert_eq!(golden[0].rd_val, 22);
    assert_eq!(
        golden[1].rd_val,
        eval_custom_op(&CustomOpKind::Crc8Step, 0xA5, 0x3C, 0, 8)
    );
    assert_eq!(golden[2].rd_val, 0b0100_1101);

    // Verify ExtendedCustomIsaHook executes cleanly inside production `Cpu`.
    let prog = vec![
        encode::op_imm(0, 1, 0, 3),
        encode::op_imm(0, 2, 0, 5),
        encode::op_imm(0, 3, 0, 7),
        encode::r_type(0x01, 2, 1, 0, 3, 0x0B), // CUSTOM.MAC x3 = 3*5+7 = 22
        encode::op_imm(0, 4, 0, 0xA5),
        encode::op_imm(0, 5, 0, 0x3C),
        encode::r_type(0x02, 5, 4, 1, 6, 0x0B), // CUSTOM.CRC8 x6
        encode::op_imm(0, 7, 0, 0b1011_0010),
        encode::r_type(0x03, 0, 7, 2, 8, 0x0B), // CUSTOM.BITPERM x8
        encode::ebreak(),
    ];
    let mut cpu = Cpu::new(&prog, 1024, 0, 0, 64, CpuIsa::Rv32im).unwrap();
    cpu.set_custom_hook(Box::new(ExtendedCustomIsaHook::mac_crc_bitperm_default()));
    let res = cpu.run(100).unwrap();
    assert!(res.ok);
    assert_eq!(res.regs[3], golden[0].rd_val as u32);
    assert_eq!(res.regs[6], golden[1].rd_val as u32);
    assert_eq!(res.regs[8], golden[2].rd_val as u32);
    println!("V3-052 Oracle2: ExtendedCustomIsaHook CPU parity=PASS");
}
