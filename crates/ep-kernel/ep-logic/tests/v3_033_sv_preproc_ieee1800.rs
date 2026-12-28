//! TODO V3-033 (Pass 1A) — Preprocessor, Cycle Guards & IEEE 1800 §11.8.1 Bit-Width / Signedness Oracles.

use ep_logic::sv_frontend::{
    check_width_truncation, detect_multidriver_conflicts, eval_const_expr_ieee1800,
    eval_const_expr_with_context, infer_expr_type_ieee1800, preprocess_sv_project, tokenize_sv,
    ExprType, SourceLoc, SvBinaryOp, SvConstVal, SvExpr, SvLiteral, SvProject, SvTokKind,
};
use std::collections::BTreeMap;

#[test]
fn v3_033_preprocessor_macros_conditionals_includes_timescale_and_cycle_guard() {
    let mut files = BTreeMap::new();
    files.insert(
        "defs.svh".to_string(),
        r#"
`timescale 1ns / 1ps
`define ADD_SHIFT(a, b, sh) (((a) + (b)) << (sh))
`define WIDTH 16
"#
        .to_string(),
    );
    files.insert(
        "top.sv".to_string(),
        r#"
`include "defs.svh"
`ifdef WIDTH
  localparam W = `WIDTH;
  localparam V = `ADD_SHIFT(3, 5, 2);
`elsif FALLBACK
  localparam W = 8;
`else
  localparam W = 4;
`endif
`ifndef UNDEF_FLAG
  localparam FLAG = 1;
`endif
"#
        .to_string(),
    );

    let proj = SvProject {
        files,
        root_files: vec!["top.sv".to_string()],
        defines: BTreeMap::new(),
        top_module: None,
        strict_synthesis: true,
    };
    let out = preprocess_sv_project(&proj).expect("preprocess must succeed");
    let ts = out.timescale.as_ref().expect("timescale parsed");
    assert_eq!(ts.time_unit, "1ns");
    assert_eq!(ts.time_precision, "1ps");
    assert_eq!(ts.loc.file, "defs.svh");

    let joined: String = out
        .lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains("localparam W = 16;"));
    assert!(joined.contains("localparam V = (((3) + (5)) << (2));"));
    assert!(joined.contains("localparam FLAG = 1;"));

    let toks = tokenize_sv(&out).expect("tokenize must succeed");
    assert!(toks
        .iter()
        .any(|t| matches!(&t.kind, SvTokKind::Ident(s) if s == "localparam")));

    // Fail-closed circular `include detection with exact (file, line, col)
    let mut cyc = BTreeMap::new();
    cyc.insert("a.svh".to_string(), "`include \"b.svh\"\n".to_string());
    cyc.insert("b.svh".to_string(), "\n  `include \"a.svh\"\n".to_string());
    let cyc_proj = SvProject {
        files: cyc,
        root_files: vec!["a.svh".to_string()],
        ..SvProject::default()
    };
    let err = preprocess_sv_project(&cyc_proj).expect_err("circular include must fail closed");
    assert_eq!(err.code, "SV_CIRCULAR_INCLUDE");
    assert_eq!(err.loc.file, "b.svh");
    assert_eq!(err.loc.line, 2);
    assert_eq!(err.loc.col, 3);
}

#[test]
fn v3_033_ieee1800_bitwidth_signedness_and_arithmetic_shift_rules() {
    let loc = SourceLoc::new("test.sv", 10, 1);
    let consts = BTreeMap::new();
    let mut sigs = BTreeMap::new();
    sigs.insert(
        "s8".to_string(),
        ExprType {
            width: 8,
            signed: true,
        },
    );
    sigs.insert(
        "u8".to_string(),
        ExprType {
            width: 8,
            signed: false,
        },
    );
    sigs.insert(
        "u4".to_string(),
        ExprType {
            width: 4,
            signed: false,
        },
    );

    // 1. Signed right-shift >>> preserves sign bit ONLY when operand is signed
    let signed_neg = SvExpr::Literal {
        lit: SvLiteral {
            value: 0xF0, // -16 in 8-bit two's complement
            width: Some(8),
            signed: true,
            dont_care_mask: 0,
        },
        loc: loc.clone(),
    };
    let unsigned_f0 = SvExpr::Literal {
        lit: SvLiteral {
            value: 0xF0,
            width: Some(8),
            signed: false,
            dont_care_mask: 0,
        },
        loc: loc.clone(),
    };
    let two = SvExpr::Literal {
        lit: SvLiteral {
            value: 2,
            width: Some(4),
            signed: false,
            dont_care_mask: 0,
        },
        loc: loc.clone(),
    };

    let ashr_signed = SvExpr::Binary {
        op: SvBinaryOp::AShr,
        lhs: Box::new(signed_neg.clone()),
        rhs: Box::new(two.clone()),
        loc: loc.clone(),
    };
    let ashr_unsigned = SvExpr::Binary {
        op: SvBinaryOp::AShr,
        lhs: Box::new(unsigned_f0.clone()),
        rhs: Box::new(two),
        loc: loc.clone(),
    };
    let v_signed = eval_const_expr_ieee1800(&ashr_signed, &consts).unwrap();
    let v_unsigned = eval_const_expr_ieee1800(&ashr_unsigned, &consts).unwrap();
    assert_eq!(
        v_signed.bits, 0xFC,
        "8'shF0 >>> 2 must sign-extend to 8'hFC (-4)"
    );
    assert!(v_signed.signed);
    assert_eq!(
        v_unsigned.bits, 0x3C,
        "8'hF0 >>> 2 (unsigned) must zero-fill to 8'h3C"
    );
    assert!(!v_unsigned.signed);

    // 2. Mixed signed/unsigned evaluates as UNSIGNED per IEEE 1800 §11.8.1:
    //    8'sd-1 < 8'd1 -> unsigned comparison 255 < 1 == 0!
    let neg_one_s8 = SvExpr::Literal {
        lit: SvLiteral {
            value: 0xFF,
            width: Some(8),
            signed: true,
            dont_care_mask: 0,
        },
        loc: loc.clone(),
    };
    let pos_one_u8 = SvExpr::Literal {
        lit: SvLiteral {
            value: 1,
            width: Some(8),
            signed: false,
            dont_care_mask: 0,
        },
        loc: loc.clone(),
    };
    let pos_one_s8 = SvExpr::Literal {
        lit: SvLiteral {
            value: 1,
            width: Some(8),
            signed: true,
            dont_care_mask: 0,
        },
        loc: loc.clone(),
    };

    let cmp_mixed = SvExpr::Binary {
        op: SvBinaryOp::Lt,
        lhs: Box::new(neg_one_s8.clone()),
        rhs: Box::new(pos_one_u8),
        loc: loc.clone(),
    };
    let cmp_signed = SvExpr::Binary {
        op: SvBinaryOp::Lt,
        lhs: Box::new(neg_one_s8),
        rhs: Box::new(pos_one_s8),
        loc: loc.clone(),
    };
    assert_eq!(
        eval_const_expr_ieee1800(&cmp_mixed, &consts).unwrap().bits,
        0
    );
    assert_eq!(
        eval_const_expr_ieee1800(&cmp_signed, &consts).unwrap().bits,
        1
    );

    // 3. Context-determined addition: 4'hF + 4'h1 in 5-bit context yields 5'h10 (no carry drop)
    let f4 = SvExpr::Literal {
        lit: SvLiteral {
            value: 0xF,
            width: Some(4),
            signed: false,
            dont_care_mask: 0,
        },
        loc: loc.clone(),
    };
    let one4 = SvExpr::Literal {
        lit: SvLiteral {
            value: 1,
            width: Some(4),
            signed: false,
            dont_care_mask: 0,
        },
        loc: loc.clone(),
    };
    let add4 = SvExpr::Binary {
        op: SvBinaryOp::Add,
        lhs: Box::new(f4),
        rhs: Box::new(one4),
        loc: loc.clone(),
    };
    assert_eq!(eval_const_expr_ieee1800(&add4, &consts).unwrap().bits, 0x0);
    assert_eq!(
        eval_const_expr_with_context(
            &add4,
            &consts,
            Some(ExprType {
                width: 5,
                signed: false
            })
        )
        .unwrap()
        .bits,
        0x10
    );

    // 4. Concatenation & replication are always unsigned and sum self-determined widths
    let rep = SvExpr::Replicate {
        count: Box::new(SvExpr::Literal {
            lit: SvLiteral {
                value: 3,
                width: None,
                signed: true,
                dont_care_mask: 0,
            },
            loc: loc.clone(),
        }),
        parts: vec![SvExpr::Ident {
            name: "u4".to_string(),
            loc: loc.clone(),
        }],
        loc: loc.clone(),
    };
    let rep_ty = infer_expr_type_ieee1800(&rep, &sigs, &consts).unwrap();
    assert_eq!(
        rep_ty,
        ExprType {
            width: 12,
            signed: false
        }
    );

    // 5. Width-truncation diagnostic and multi-driver conflict check
    let trunc = check_width_truncation("out_bus", 8, 16, &loc).expect("truncation warning");
    assert_eq!(trunc.code, "SV_WIDTH_TRUNCATION");

    let mut drivers = BTreeMap::new();
    drivers.insert(
        "y".to_string(),
        vec![
            ("always_comb@1".to_string(), SourceLoc::new("a.sv", 5, 3)),
            ("assign@2".to_string(), SourceLoc::new("a.sv", 12, 3)),
        ],
    );
    let md_err = detect_multidriver_conflicts(&drivers).expect_err("multi-driver must fail");
    assert_eq!(md_err.code, "SV_MULTI_DRIVER");
    assert_eq!(md_err.loc.line, 12);

    // Verify SvConstVal sign extension helper
    let neg = SvConstVal::new(0x80, 8, true);
    assert_eq!(neg.extend_to(16), 0xFF80);
}

#[test]
fn v3_033_parser_packages_structs_enums_interfaces_generate_and_guards() {
    use ep_logic::sv_frontend::{parse_sv_project, SvModuleItem, SvTypeDef};

    let mut files = BTreeMap::new();
    files.insert(
        "types_pkg.sv".to_string(),
        r#"
package types_pkg;
    localparam int DATA_W = 8;
    typedef enum logic [1:0] {
        ST_IDLE = 2'd0,
        ST_RUN  = 2'd1,
        ST_DONE = 2'd2
    } state_e;
    typedef struct packed {
        logic valid;
        logic [7:0] payload;
    } pkt_t;
endpackage

interface bus_if;
    logic valid;
    logic [7:0] data;
    modport master (output valid, output data);
    modport slave  (input valid, input data);
endinterface
"#
        .to_string(),
    );
    files.insert(
        "top.sv".to_string(),
        r#"
module pipe_top #(parameter int STAGES = 2) (
    input logic clk,
    input logic rst,
    bus_if.slave in_bus,
    output logic [7:0] dout
);
    import types_pkg::*;
    state_e cur_state;
    pkt_t stage_pkt;
    genvar i;
    generate
        for (i = 0; i < STAGES; i = i + 1) begin : g_stage
            logic [7:0] tmp;
            assign tmp = in_bus.data;
        end
    endgenerate
    always_ff @(posedge clk or posedge rst) begin
        if (rst) begin
            cur_state <= ST_IDLE;
            dout <= 8'd0;
        end else begin
            unique case (cur_state)
                ST_IDLE: cur_state <= ST_RUN;
                ST_RUN:  cur_state <= ST_DONE;
                default: cur_state <= ST_IDLE;
            endcase
            dout <= in_bus.data;
        end
    end
endmodule
"#
        .to_string(),
    );

    let proj = SvProject {
        files,
        root_files: vec!["types_pkg.sv".to_string(), "top.sv".to_string()],
        defines: BTreeMap::new(),
        top_module: Some("pipe_top".to_string()),
        strict_synthesis: true,
    };
    let ast = parse_sv_project(&proj).expect("multi-file SV design must parse");
    assert!(ast.packages.contains_key("types_pkg"));
    assert!(ast.interfaces.contains_key("bus_if"));
    assert!(ast.modules.contains_key("pipe_top"));

    let pkg = &ast.packages["types_pkg"];
    match &pkg.typedefs["pkt_t"] {
        SvTypeDef::PackedStruct {
            total_width,
            fields,
            ..
        } => {
            assert_eq!(*total_width, 9);
            assert_eq!(fields[0].name, "valid");
            assert_eq!((fields[0].msb, fields[0].lsb), (8, 8));
            assert_eq!(fields[1].name, "payload");
            assert_eq!((fields[1].msb, fields[1].lsb), (7, 0));
        }
        other => panic!("expected PackedStruct, got {other:?}"),
    }

    let top = &ast.modules["pipe_top"];
    assert!(top
        .items
        .iter()
        .any(|it| matches!(it, SvModuleItem::GenerateFor { .. })));

    // Fail-closed strict synthesis guards with exact (file, line, col)
    let fork_proj = SvProject::single_file(
        "bad_fork.sv",
        "module bad(input logic a, output logic y);\n  always_comb begin\n    fork\n      y = a;\n    join\n  end\nendmodule\n",
    );
    let err_fork = parse_sv_project(&fork_proj).expect_err("fork/join must fail closed");
    assert_eq!(err_fork.code, "SV_NON_SYNTHESIZABLE");
    assert_eq!(err_fork.loc.file, "bad_fork.sv");
    assert_eq!(err_fork.loc.line, 3);

    let delay_proj = SvProject::single_file(
        "bad_delay.sv",
        "module bad(input logic a, output logic y);\n  assign #5 y = a;\nendmodule\n",
    );
    let err_delay = parse_sv_project(&delay_proj).expect_err("#delay must fail closed");
    assert_eq!(err_delay.code, "SV_NON_SYNTHESIZABLE_DELAY");
    assert_eq!(err_delay.loc.file, "bad_delay.sv");
    assert_eq!(err_delay.loc.line, 2);
}
