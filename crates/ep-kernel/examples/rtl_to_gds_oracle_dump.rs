//! Track 6B / 6B-Ext — Read-only Self-Generated Silicon Oracle Dump.
//!
//! Compiles real Verilog-2005 designs (`full_adder`, `counter3`, and negative
//! control `inv_defect`) through `ep_kernel::rtl_to_gds::compile_rtl_to_gds`
//! and emits the actual binary GDSII (base64), extracted SPICE netlist,
//! mapped `sky130_fd_sc_hd` structural Verilog, and internal DRC/LVS/STA
//! reports as JSON on stdout.
//!
//! The external CI verifier (`scripts/v4-oracles/track6b-silicon-oracle.mjs`)
//! decodes these self-generated artifacts and audits them directly in:
//!   1. Live KLayout C++ (`klayout.db`): SKY130A DRC + `LayoutToNetlist`
//!      connectivity extraction + `NetlistComparer` topological LVS isomorphism
//!      against `spiceNetlist` (plus a fail-closed single-net-swap LVS negative control).
//!   2. Live OpenSTA (`sta`) across pinned FF/TT/SS SKY130A Liberty files for
//!      both combinational (`full_adder`) and sequential reg-to-reg Setup + Hold (`counter3`).
//!
//! Usage: `cargo run --locked -p ep-kernel --example rtl_to_gds_oracle_dump`

use ep_core::ProvenanceBadge;
use ep_kernel::rtl_to_gds::compile_rtl_to_gds;
use serde_json::{json, Value};

#[allow(clippy::too_many_arguments)]
fn compile_case(
    id: &str,
    title: &str,
    verilog: &str,
    clock_period_ps: u64,
    target_rows: usize,
    inject_drc_defect: bool,
    run_opensta: bool,
    clock_port: Option<&str>,
) -> Value {
    let res = compile_rtl_to_gds(
        verilog,
        clock_period_ps,
        target_rows,
        420,
        840,
        150,
        inject_drc_defect,
    )
    .unwrap_or_else(|e| panic!("Track 6B case '{id}' compile_rtl_to_gds failed: {e}"));

    assert!(
        res.gds_round_trip_verified,
        "Track 6B case '{id}' failed internal GDSII round-trip"
    );

    json!({
        "id": id,
        "title": title,
        "moduleName": res.module_name,
        "topCell": res.top_cell,
        "expectDrcClean": !inject_drc_defect,
        "expectLvsClean": true,
        "runOpenSta": run_opensta,
        "clockPort": clock_port,
        "gdsiiSha256": res.gdsii_sha256,
        "gdsiiByteLen": res.gdsii_byte_len,
        "gdsiiBase64": res.gdsii_base64,
        "spiceSha256": res.spice_sha256,
        "spiceNetlist": res.spice_netlist,
        "mappedVerilogSha256": res.mapped_verilog_sha256,
        "mappedVerilog": res.mapped_verilog,
        "epKernel": {
            "signoffPass": res.signoff_pass,
            "drcClean": res.drc.clean,
            "drcViolationCount": res.drc.violations.len(),
            "lvsClean": res.lvs.clean,
            "expectedNmos": res.lvs.expected_nmos,
            "extractedNmos": res.lvs.extracted_nmos,
            "expectedPmos": res.lvs.expected_pmos,
            "extractedPmos": res.lvs.extracted_pmos,
            "stdCellCount": res.pnr.std_cell_count,
            "postRouteCorners": res.post_route_corners
        }
    })
}

fn main() {
    let full_adder_rtl = r#"
module full_adder(
  input a,
  input b,
  input cin,
  output sum,
  output cout
);
  assign sum  = a ^ b ^ cin;
  assign cout = (a & b) | (cin & (a ^ b));
endmodule
"#;

    let counter3_rtl = r#"
module counter3(
  input clk,
  input rst,
  input en,
  output reg [2:0] count
);
  always @(posedge clk) begin
    if (rst)
      count <= 3'd0;
    else if (en)
      count <= count + 3'd1;
  end
endmodule
"#;

    let inv_defect_rtl = r#"
module inv_defect(
  input a,
  output y
);
  assign y = ~a;
endmodule
"#;

    let cases = vec![
        compile_case(
            "sky130-full-adder",
            "Self-Generated SKY130A Full Adder (Combinational)",
            full_adder_rtl,
            400,
            0,
            false,
            true,
            None,
        ),
        compile_case(
            "sky130-counter3",
            "Self-Generated SKY130A 3-Bit Synchronous Counter (Sequential)",
            counter3_rtl,
            600,
            0,
            false,
            true,
            Some("CLK_clk"),
        ),
        compile_case(
            "sky130-inv-defect-negctrl",
            "Fail-Closed Negative Control (Injected 80 nm Poly Width Defect)",
            inv_defect_rtl,
            300,
            1,
            true,
            false,
            None,
        ),
    ];

    let payload = json!({
        "format": "invention-lab/track6b-self-generated-silicon-oracle/1",
        "provenance": ProvenanceBadge::SimulatedArchitecturalModel,
        "cases": cases
    });

    println!(
        "{}",
        serde_json::to_string_pretty(&payload).expect("serialize Track 6B oracle dump")
    );
}
