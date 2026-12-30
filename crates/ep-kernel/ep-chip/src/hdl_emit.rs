//! TODO V3-052 — Synthesizable IEEE 1364 Verilog-2005 / SystemVerilog Generator
//! for Custom-Invented ISAs, Multi-Stage Pipelines & Systolic/Vector Accelerators.
//!
//! Performs static fail-closed validation (opcode/funct3/funct7 collision checks
//! against standard RV32I + sibling custom ops, and pipeline stage dependency /
//! hazard cycle detection) BEFORE emitting clean, lint-clean HDL ready for Track 4
//! `ep_logic::rtl_ir::compile_verilog_to_rtl_ir` + `techmap_verilog`.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Standard RV32I 7-bit opcodes that custom instructions must not collide with.
pub const STANDARD_RV32I_OPCODES: &[u8] = &[
    0x37, // LUI
    0x17, // AUIPC
    0x6F, // JAL
    0x67, // JALR
    0x63, // BRANCH
    0x03, // LOAD
    0x23, // STORE
    0x13, // OP-IMM
    0x33, // OP
    0x0F, // FENCE
    0x73, // SYSTEM
];

/// Output HDL dialect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomHdlMode {
    Verilog2005,
    SystemVerilog,
}

/// Synthesizable custom instruction micro-operation semantics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CustomOpKind {
    /// Fused multiply-accumulate: `rd = (rs1 * rs2 + acc) & mask`.
    Mac,
    /// Unrolled 8-bit CRC-8 polynomial `0x07` step on `rs1 ^ rs2`.
    Crc8Step,
    /// Exact bit permutation over the low 8 bits (`out[i] = rs1[map[i]]`).
    BitPerm { map: [u8; 8] },
    /// Population count over `data_bits`.
    PopCount,
    /// Unsigned saturating add.
    SatAdd,
    /// Unsigned saturating subtract.
    SatSub,
    /// Barrel rotate-left by `shamt % data_bits`.
    RotateLeft { shamt: u8 },
}

/// Encoding + micro-op definition for one custom instruction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomEncodingSpec {
    pub mnemonic: String,
    pub opcode_7bit: u8,
    pub funct3: u8,
    pub funct7: u8,
    pub kind: CustomOpKind,
}

/// Pipeline stage dependency descriptor for static hazard validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineStageSpec {
    pub name: String,
    pub stage_index: usize,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub bypass_available: bool,
}

/// Full specification for compiling a custom-invented ISA execute unit to HDL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomIsaHdlSpec {
    pub name: String,
    #[serde(default = "default_data_bits")]
    pub data_bits: u16,
    #[serde(default = "default_hdl_mode")]
    pub mode: CustomHdlMode,
    pub ops: Vec<CustomEncodingSpec>,
    #[serde(default)]
    pub pipeline_stages: Vec<PipelineStageSpec>,
}

fn default_data_bits() -> u16 {
    8
}

fn default_hdl_mode() -> CustomHdlMode {
    CustomHdlMode::Verilog2005
}

/// Generated synthesizable HDL bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmittedHdlArtifact {
    pub module_name: String,
    pub mode: CustomHdlMode,
    pub source: String,
    pub op_count: usize,
    pub sel_bits: u16,
}

/// One retired behavioral golden trace step for RTL simulation parity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomTraceEntry {
    pub pc: u32,
    pub op_idx: usize,
    pub mnemonic: String,
    pub rd_val: u64,
}

#[inline]
fn data_mask(bits: u16) -> u64 {
    if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    }
}

/// Exact bit-accurate evaluation of a custom instruction matching emitted HDL.
pub fn eval_custom_op(kind: &CustomOpKind, rs1: u64, rs2: u64, acc: u64, data_bits: u16) -> u64 {
    let mask = data_mask(data_bits);
    let a = rs1 & mask;
    let b = rs2 & mask;
    let c = acc & mask;
    match kind {
        CustomOpKind::Mac => a.wrapping_mul(b).wrapping_add(c) & mask,
        CustomOpKind::Crc8Step => {
            let mut crc = ((a ^ b) & 0xFF) as u8;
            for _ in 0..8 {
                if (crc & 0x80) != 0 {
                    crc = (crc << 1) ^ 0x07;
                } else {
                    crc <<= 1;
                }
            }
            u64::from(crc) & mask
        }
        CustomOpKind::BitPerm { map } => {
            let mut out = 0u64;
            for (dst_bit, &src_bit) in map.iter().enumerate() {
                if src_bit < 64 && ((a >> src_bit) & 1) != 0 {
                    out |= 1u64 << dst_bit;
                }
            }
            out & mask
        }
        CustomOpKind::PopCount => u64::from(a.count_ones()) & mask,
        CustomOpKind::SatAdd => (a + b).min(mask),
        CustomOpKind::SatSub => a.saturating_sub(b) & mask,
        CustomOpKind::RotateLeft { shamt } => {
            let s = (*shamt as u32) % (data_bits as u32);
            if s == 0 {
                a
            } else {
                ((a << s) | (a >> ((data_bits as u32) - s))) & mask
            }
        }
    }
}

/// Validate custom instruction encodings and pipeline hazards fail-closed before HDL emission.
pub fn validate_custom_isa_hdl(spec: &CustomIsaHdlSpec) -> Result<(), String> {
    if spec.name.trim().is_empty()
        || !spec
            .name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(format!("invalid HDL module name '{}'", spec.name));
    }
    if !(4..=32).contains(&spec.data_bits) {
        return Err(format!(
            "data_bits {} out of synthesizable range 4..=32",
            spec.data_bits
        ));
    }
    if spec.ops.is_empty() {
        return Err("custom ISA HDL spec requires at least 1 instruction".into());
    }

    let mut seen_encodings: BTreeMap<(u8, u8, u8), String> = BTreeMap::new();
    let mut seen_names: BTreeSet<String> = BTreeSet::new();

    for op in &spec.ops {
        if op.mnemonic.trim().is_empty() {
            return Err("custom op mnemonic cannot be empty".into());
        }
        if !seen_names.insert(op.mnemonic.clone()) {
            return Err(format!("duplicate custom op mnemonic '{}'", op.mnemonic));
        }
        if op.opcode_7bit > 0x7F || op.funct3 > 0x07 || op.funct7 > 0x7F {
            return Err(format!(
                "encoding out of bitfield range on '{}': opcode=0x{:x}, f3={}, f7=0x{:x}",
                op.mnemonic, op.opcode_7bit, op.funct3, op.funct7
            ));
        }
        if STANDARD_RV32I_OPCODES.contains(&op.opcode_7bit) {
            return Err(format!(
                "custom op '{}' opcode 0x{:02x} collides with standard RV32I opcode space",
                op.mnemonic, op.opcode_7bit
            ));
        }
        let key = (op.opcode_7bit, op.funct3, op.funct7);
        if let Some(prev) = seen_encodings.insert(key, op.mnemonic.clone()) {
            return Err(format!(
                "encoding collision between '{}' and '{}' at (opcode=0x{:02x}, f3={}, f7=0x{:02x})",
                prev, op.mnemonic, key.0, key.1, key.2
            ));
        }
        if let CustomOpKind::BitPerm { map } = &op.kind {
            for &src_bit in map {
                if u16::from(src_bit) >= spec.data_bits {
                    return Err(format!(
                        "bit_perm '{}' references bit {} >= data_bits {}",
                        op.mnemonic, src_bit, spec.data_bits
                    ));
                }
            }
        }
    }

    // Validate pipeline stage graph for missing refs, inversions without bypass, and cycles.
    if !spec.pipeline_stages.is_empty() {
        let mut by_name: BTreeMap<&str, &PipelineStageSpec> = BTreeMap::new();
        for st in &spec.pipeline_stages {
            if st.name.trim().is_empty() || by_name.insert(st.name.as_str(), st).is_some() {
                return Err(format!("invalid or duplicate pipeline stage '{}'", st.name));
            }
        }
        for st in &spec.pipeline_stages {
            for dep in &st.depends_on {
                let Some(d) = by_name.get(dep.as_str()) else {
                    return Err(format!(
                        "pipeline stage '{}' depends on unknown stage '{}'",
                        st.name, dep
                    ));
                };
                if d.stage_index >= st.stage_index && !d.bypass_available && !st.bypass_available {
                    return Err(format!(
                        "unforwarded pipeline hazard: stage '{}' (idx {}) depends on '{}' (idx {}) without bypass",
                        st.name, st.stage_index, d.name, d.stage_index
                    ));
                }
            }
        }
        let mut color: BTreeMap<&str, u8> = BTreeMap::new();
        fn dfs<'a>(
            u: &'a str,
            by_name: &BTreeMap<&'a str, &'a PipelineStageSpec>,
            color: &mut BTreeMap<&'a str, u8>,
        ) -> Option<String> {
            color.insert(u, 1);
            if let Some(st) = by_name.get(u) {
                for dep in &st.depends_on {
                    match color.get(dep.as_str()).copied().unwrap_or(0) {
                        1 => return Some(format!("{u} -> {dep}")),
                        0 => {
                            if let Some(c) = dfs(dep.as_str(), by_name, color) {
                                return Some(c);
                            }
                        }
                        _ => {}
                    }
                }
            }
            color.insert(u, 2);
            None
        }
        for &name in by_name.keys() {
            if color.get(name).copied().unwrap_or(0) == 0 {
                if let Some(cyc) = dfs(name, &by_name, &mut color) {
                    return Err(format!("pipeline feedback hazard cycle detected: {cyc}"));
                }
            }
        }
    }
    Ok(())
}

fn format_op_wires(idx: usize, kind: &CustomOpKind, w: u16) -> (String, String) {
    let mut decls = String::new();
    let res_name = format!("op_{idx}_res");
    match kind {
        CustomOpKind::Mac => {
            decls.push_str(&format!(
                "    wire [{}:0] {res_name} = (rs1 * rs2) + acc;\n",
                w - 1
            ));
        }
        CustomOpKind::Crc8Step => {
            let mut prev = format!("crc_{idx}_0");
            decls.push_str(&format!("    wire [7:0] {prev} = rs1[7:0] ^ rs2[7:0];\n"));
            for step in 1..=8 {
                let next = format!("crc_{idx}_{step}");
                decls.push_str(&format!(
                    "    wire [7:0] {next} = {prev}[7] ? (({prev} << 1) ^ 8'h07) : ({prev} << 1);\n"
                ));
                prev = next;
            }
            if w == 8 {
                decls.push_str(&format!("    wire [7:0] {res_name} = {prev};\n"));
            } else {
                decls.push_str(&format!(
                    "    wire [{}:0] {res_name} = {{{}'d0, {prev}}};\n",
                    w - 1,
                    w - 8
                ));
            }
        }
        CustomOpKind::BitPerm { map } => {
            let elems: Vec<String> = map.iter().rev().map(|&bit| format!("rs1[{bit}]")).collect();
            if w == 8 {
                decls.push_str(&format!(
                    "    wire [7:0] {res_name} = {{{}}};\n",
                    elems.join(", ")
                ));
            } else {
                decls.push_str(&format!(
                    "    wire [{}:0] {res_name} = {{{}'d0, {}}};\n",
                    w - 1,
                    w - 8,
                    elems.join(", ")
                ));
            }
        }
        CustomOpKind::PopCount => {
            let terms: Vec<String> = (0..w)
                .map(|b| format!("{{{}'d0, rs1[{b}]}}", w - 1))
                .collect();
            decls.push_str(&format!(
                "    wire [{}:0] {res_name} = {};\n",
                w - 1,
                terms.join(" + ")
            ));
        }
        CustomOpKind::SatAdd => {
            decls.push_str(&format!(
                "    wire [{w}:0] sat_add_{idx} = {{1'b0, rs1}} + {{1'b0, rs2}};\n\
                 \x20   wire [{}:0] {res_name} = sat_add_{idx}[{w}] ? {{{w}{{1'b1}}}} : sat_add_{idx}[{}:0];\n",
                w - 1,
                w - 1
            ));
        }
        CustomOpKind::SatSub => {
            decls.push_str(&format!(
                "    wire [{}:0] {res_name} = (rs1 >= rs2) ? (rs1 - rs2) : {w}'d0;\n",
                w - 1
            ));
        }
        CustomOpKind::RotateLeft { shamt } => {
            let s = (*shamt as u16) % w;
            if s == 0 {
                decls.push_str(&format!("    wire [{}:0] {res_name} = rs1;\n", w - 1));
            } else {
                decls.push_str(&format!(
                    "    wire [{}:0] {res_name} = {{rs1[{}:0], rs1[{}:{}]}}; \n",
                    w - 1,
                    w - s - 1,
                    w - 1,
                    w - s
                ));
            }
        }
    }
    (decls, res_name)
}

/// Emit clean, synthesizable IEEE 1364 Verilog-2005 (or SystemVerilog) for a custom ISA execute unit.
pub fn emit_custom_isa_hdl(spec: &CustomIsaHdlSpec) -> Result<EmittedHdlArtifact, String> {
    validate_custom_isa_hdl(spec)?;
    let w = spec.data_bits;
    let sel_bits = (spec.ops.len().next_power_of_two().trailing_zeros() as u16).max(1);
    let module_name = format!("{}_exec_unit", spec.name);
    let comb_kw = match spec.mode {
        CustomHdlMode::Verilog2005 => "always @*",
        CustomHdlMode::SystemVerilog => "always_comb",
    };

    let mut wire_decls = String::new();
    let mut case_arms = String::new();
    for (idx, op) in spec.ops.iter().enumerate() {
        let (decls, res_name) = format_op_wires(idx, &op.kind, w);
        wire_decls.push_str(&decls);
        case_arms.push_str(&format!(
            "            {sel_bits}'d{idx}: rd_out = {res_name}; // {}\n",
            op.mnemonic
        ));
    }

    let source = format!(
        "module {module_name}(\n\
         \x20   input [{}:0] op_sel,\n\
         \x20   input [{}:0] rs1,\n\
         \x20   input [{}:0] rs2,\n\
         \x20   input [{}:0] acc,\n\
         \x20   output reg [{}:0] rd_out\n\
         );\n\
         {wire_decls}\
         \x20   {comb_kw} begin\n\
         \x20       case (op_sel)\n\
         {case_arms}\
         \x20           default: rd_out = {w}'d0;\n\
         \x20       endcase\n\
         \x20   end\n\
         endmodule\n",
        sel_bits - 1,
        w - 1,
        w - 1,
        w - 1,
        w - 1
    );

    Ok(EmittedHdlArtifact {
        module_name,
        mode: spec.mode,
        source,
        op_count: spec.ops.len(),
        sel_bits,
    })
}

/// Emit a synthesizable 2x2 systolic/vector MAC accelerator module (`C = A * B`, exact combinational
/// + registered output streaming) compatible with Track 4 `ep_logic` synthesis & simulation.
pub fn emit_systolic_mac_2x2_hdl(
    name: &str,
    data_bits: u16,
    mode: CustomHdlMode,
) -> Result<EmittedHdlArtifact, String> {
    if name.trim().is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!("invalid systolic module name '{name}'"));
    }
    if !(2..=8).contains(&data_bits) {
        return Err(format!(
            "systolic 2x2 data_bits {data_bits} out of range 2..=8"
        ));
    }
    let out_bits = data_bits * 2 + 1;
    let module_name = format!("{name}_systolic2x2");
    let ff_kw = match mode {
        CustomHdlMode::Verilog2005 => "always @(posedge clk or posedge rst)",
        CustomHdlMode::SystemVerilog => "always_ff @(posedge clk or posedge rst)",
    };
    let source = format!(
        "module {module_name}(\n\
         \x20   input clk,\n\
         \x20   input rst,\n\
         \x20   input [{}:0] a00,\n\
         \x20   input [{}:0] a01,\n\
         \x20   input [{}:0] a10,\n\
         \x20   input [{}:0] a11,\n\
         \x20   input [{}:0] b00,\n\
         \x20   input [{}:0] b01,\n\
         \x20   input [{}:0] b10,\n\
         \x20   input [{}:0] b11,\n\
         \x20   output reg [{}:0] c00,\n\
         \x20   output reg [{}:0] c01,\n\
         \x20   output reg [{}:0] c10,\n\
         \x20   output reg [{}:0] c11\n\
         );\n\
         \x20   {ff_kw} begin\n\
         \x20       if (rst) begin\n\
         \x20           c00 <= {out_bits}'d0;\n\
         \x20           c01 <= {out_bits}'d0;\n\
         \x20           c10 <= {out_bits}'d0;\n\
         \x20           c11 <= {out_bits}'d0;\n\
         \x20       end else begin\n\
         \x20           c00 <= (a00 * b00) + (a01 * b10);\n\
         \x20           c01 <= (a00 * b01) + (a01 * b11);\n\
         \x20           c10 <= (a10 * b00) + (a11 * b10);\n\
         \x20           c11 <= (a10 * b01) + (a11 * b11);\n\
         \x20       end\n\
         \x20   end\n\
         endmodule\n",
        data_bits - 1,
        data_bits - 1,
        data_bits - 1,
        data_bits - 1,
        data_bits - 1,
        data_bits - 1,
        data_bits - 1,
        data_bits - 1,
        out_bits - 1,
        out_bits - 1,
        out_bits - 1,
        out_bits - 1,
    );
    Ok(EmittedHdlArtifact {
        module_name,
        mode,
        source,
        op_count: 4,
        sel_bits: 2,
    })
}

/// Produce an exact behavioral golden trace `(pc, op_idx, rd_val)` for a stream of custom ops.
pub fn run_custom_isa_golden_trace(
    spec: &CustomIsaHdlSpec,
    stream: &[(usize, u64, u64, u64)],
) -> Result<Vec<CustomTraceEntry>, String> {
    validate_custom_isa_hdl(spec)?;
    let mut trace = Vec::with_capacity(stream.len());
    for (i, &(op_idx, rs1, rs2, acc)) in stream.iter().enumerate() {
        let Some(op) = spec.ops.get(op_idx) else {
            return Err(format!(
                "op_idx {op_idx} out of range 0..{}",
                spec.ops.len()
            ));
        };
        let rd_val = eval_custom_op(&op.kind, rs1, rs2, acc, spec.data_bits);
        trace.push(CustomTraceEntry {
            pc: (i * 4) as u32,
            op_idx,
            mnemonic: op.mnemonic.clone(),
            rd_val,
        });
    }
    Ok(trace)
}

/// Built-in reference 3-instruction custom ISA (`CUSTOM_MAC`, `CUSTOM_CRC8`, `CUSTOM_BITPERM`).
pub fn reference_mac_crc_bitperm_spec() -> CustomIsaHdlSpec {
    CustomIsaHdlSpec {
        name: "ep_custom_accel".into(),
        data_bits: 8,
        mode: CustomHdlMode::Verilog2005,
        ops: vec![
            CustomEncodingSpec {
                mnemonic: "CUSTOM_MAC".into(),
                opcode_7bit: 0x0B,
                funct3: 0,
                funct7: 0x01,
                kind: CustomOpKind::Mac,
            },
            CustomEncodingSpec {
                mnemonic: "CUSTOM_CRC8".into(),
                opcode_7bit: 0x0B,
                funct3: 1,
                funct7: 0x02,
                kind: CustomOpKind::Crc8Step,
            },
            CustomEncodingSpec {
                mnemonic: "CUSTOM_BITPERM".into(),
                opcode_7bit: 0x0B,
                funct3: 2,
                funct7: 0x03,
                kind: CustomOpKind::BitPerm {
                    map: [7, 6, 5, 4, 3, 2, 1, 0],
                },
            },
        ],
        pipeline_stages: vec![
            PipelineStageSpec {
                name: "DECODE".into(),
                stage_index: 0,
                depends_on: vec![],
                bypass_available: false,
            },
            PipelineStageSpec {
                name: "EXEC".into(),
                stage_index: 1,
                depends_on: vec!["DECODE".into()],
                bypass_available: true,
            },
            PipelineStageSpec {
                name: "WB".into(),
                stage_index: 2,
                depends_on: vec!["EXEC".into()],
                bypass_available: false,
            },
        ],
    }
}
