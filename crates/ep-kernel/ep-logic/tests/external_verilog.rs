use ep_logic::{
    compile_verilog_to_rtl_ir_with_opt, elaborate_sv_project_with_opt, synthesize_verilog,
    RtlOptPipelineConfig, SvProject, VerilogSynthOptions,
};
use std::path::PathBuf;

fn verilog_fixture(name: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("external")
        .join("verilog")
        .join(name);
    std::fs::read_to_string(p).unwrap()
}

#[test]
fn external_tt_um_example_compiles_via_sv_frontend() {
    let src = verilog_fixture("tt_um_example.v");
    let proj = SvProject::single_file("tt_um_example.v", &src);
    let elab = elaborate_sv_project_with_opt(&proj, &RtlOptPipelineConfig::default())
        .expect("tt_um_example should elaborate cleanly");
    assert_eq!(elab.compile_report.module_name, "tt_um_example");
    // Also probe rtl_ir and verilog_synth diagnostics directly
    let rtl_res = compile_verilog_to_rtl_ir_with_opt(&src, &RtlOptPipelineConfig::default());
    let synth_res = synthesize_verilog(&src, VerilogSynthOptions::default());
    eprintln!(
        "tt_um_example: sv=OK (wires={}, opt={:?}), rtl_ir={:?}, verilog_synth={:?}",
        elab.compile_report.wire_count,
        elab.compile_report.opt_stats,
        rtl_res.as_ref().map(|(_, r, _)| r.wire_count),
        synth_res.as_ref().map(|s| s.summary.gate_count)
    );
}

#[test]
fn external_bitty_alu_compiles_via_sv_frontend() {
    let src = verilog_fixture("bitty_alu.v");
    let proj = SvProject::single_file("bitty_alu.v", &src);
    let elab = elaborate_sv_project_with_opt(&proj, &RtlOptPipelineConfig::default())
        .expect("bitty alu should elaborate cleanly");
    assert_eq!(elab.compile_report.module_name, "alu");
    eprintln!(
        "bitty_alu: sv=OK (wires={}, opt={:?})",
        elab.compile_report.wire_count,
        elab.compile_report.opt_stats
    );
}

#[test]
fn external_bitty_uart_tx_compiles_via_sv_frontend() {
    let src = verilog_fixture("bitty_uart_tx.v");
    let proj = SvProject::single_file("bitty_uart_tx.v", &src);
    let elab = elaborate_sv_project_with_opt(&proj, &RtlOptPipelineConfig::default())
        .expect("bitty uart_tx should elaborate cleanly");
    assert_eq!(elab.compile_report.module_name, "uart_tx");
    eprintln!(
        "bitty_uart_tx: sv=OK (wires={}, opt={:?})",
        elab.compile_report.wire_count,
        elab.compile_report.opt_stats
    );
}

#[test]
fn rejects_unsupported_sv_construct_with_location() {
    let bad = "module bad_sv(input logic clk);\n  always @(posedge clk) fork\n    a = 1;\n  join\nendmodule\n";
    let proj = SvProject::single_file("bad_sv.sv", bad);
    let err = elaborate_sv_project_with_opt(&proj, &RtlOptPipelineConfig::default())
        .expect_err("fork/join must fail closed in strict synthesis");
    let msg = err.to_string();
    assert!(msg.contains("bad_sv.sv:"), "missing source location: {msg}");
}
