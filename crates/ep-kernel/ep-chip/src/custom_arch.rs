//! Wave 8A (#180 / audit Sec. 5) — Custom ISA, Assembler, Disassembler,
//! Cycle-Accurate Pipelined Datapath Debugger & Blank-Chip Floorplan Authoring Engine.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const MAX_REGISTERS: usize = 32;
const MAX_RAM_WORDS: usize = 4096;
const MAX_CYCLES_CAP: u64 = 50_000;
const MAX_TRACE_CAP: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpSemantics {
    Add,
    Sub,
    Mul,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    Addi,
    Movi,
    Load,
    Store,
    Beq,
    Bne,
    Blt,
    Jmp,
    Nop,
    Halt,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomOpDef {
    pub mnemonic: String,
    pub opcode: u8,
    pub semantics: OpSemantics,
    #[serde(default = "default_one_u32")]
    pub latency_cycles: u32,
}

fn default_one_u32() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DieBlockSpec {
    pub id: String,
    pub kind: String, // "core" | "sram" | "alu" | "accelerator" | "io" | "pll"
    pub x_mm: f64,
    pub y_mm: f64,
    pub w_mm: f64,
    pub h_mm: f64,
    #[serde(default)]
    pub power_mw: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlankChipFloorplanSpec {
    pub die_w_mm: f64,
    pub die_h_mm: f64,
    #[serde(default)]
    pub blocks: Vec<DieBlockSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomIsaSpec {
    pub name: String,
    #[serde(default = "default_word_bits")]
    pub word_bits: u8,
    #[serde(default = "default_reg_count")]
    pub reg_count: usize,
    #[serde(default = "default_true")]
    pub r0_hardwired_zero: bool,
    #[serde(default = "default_pipeline_stages")]
    pub pipeline_stages: u32,
    #[serde(default = "default_true")]
    pub forwarding: bool,
    #[serde(default = "default_ram_words")]
    pub ram_words: usize,
    #[serde(default = "default_vdd")]
    pub vdd_v: f64,
    #[serde(default = "default_clock_hz")]
    pub clock_hz: f64,
    #[serde(default = "default_c_eff")]
    pub c_eff_f_per_op: f64,
    pub instructions: Vec<CustomOpDef>,
}

fn default_word_bits() -> u8 {
    32
}
fn default_reg_count() -> usize {
    16
}
fn default_true() -> bool {
    true
}
fn default_pipeline_stages() -> u32 {
    5
}
fn default_ram_words() -> usize {
    256
}
fn default_vdd() -> f64 {
    1.0
}
fn default_clock_hz() -> f64 {
    100e6
}
fn default_c_eff() -> f64 {
    15e-12
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomArchRequest {
    pub isa: CustomIsaSpec,
    pub assembly: String,
    #[serde(default = "default_max_cycles")]
    pub max_cycles: u64,
    #[serde(default)]
    pub breakpoints: Vec<u32>,
    #[serde(default)]
    pub floorplan: Option<BlankChipFloorplanSpec>,
}

fn default_max_cycles() -> u64 {
    2_000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssembledInstruction {
    pub pc: u32,
    pub word_hex: String,
    pub word: u32,
    pub mnemonic: String,
    pub disasm: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugTraceEntry {
    pub step: u64,
    pub cycle: u64,
    pub pc: u32,
    pub disasm: String,
    pub stall_cycles: u32,
    pub flush_cycles: u32,
    pub written_reg: Option<usize>,
    pub written_val: Option<i64>,
    pub breakpoint_hit: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FloorplanReport {
    pub die_area_mm2: f64,
    pub used_area_mm2: f64,
    pub utilization_pct: f64,
    pub total_power_mw: f64,
    pub power_density_mw_per_mm2: f64,
    pub clean: bool,
    pub violations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomArchReport {
    pub isa_name: String,
    pub word_bits: u8,
    pub assembled: Vec<AssembledInstruction>,
    pub labels: BTreeMap<String, u32>,
    pub halted: bool,
    pub halt_reason: String,
    pub instructions_retired: u64,
    pub total_cycles: u64,
    pub stall_cycles: u64,
    pub flush_cycles: u64,
    pub cpi: f64,
    pub dynamic_power_mw: f64,
    pub final_pc: u32,
    pub registers: Vec<i64>,
    pub non_zero_ram: BTreeMap<usize, i64>,
    pub debug_trace: Vec<DebugTraceEntry>,
    pub floorplan: Option<FloorplanReport>,
}

#[derive(Debug, Clone, Copy)]
struct DecodedInstr {
    opcode: u8,
    semantics: OpSemantics,
    latency: u32,
    rd: usize,
    rs1: usize,
    rs2: usize,
    imm: i16,
}

fn mask_word(val: i64, bits: u8) -> i64 {
    match bits {
        8 => (val as i8) as i64,
        16 => (val as i16) as i64,
        _ => (val as i32) as i64,
    }
}

fn parse_reg(tok: &str, reg_count: usize) -> Result<usize, String> {
    let t = tok.trim().trim_end_matches(',');
    let num_str = t
        .strip_prefix('r')
        .or_else(|| t.strip_prefix('R'))
        .or_else(|| t.strip_prefix('x'))
        .or_else(|| t.strip_prefix('X'))
        .ok_or_else(|| format!("expected register r0..r{}, got '{t}'", reg_count - 1))?;
    let idx: usize = num_str
        .parse()
        .map_err(|_| format!("invalid register index '{t}'"))?;
    if idx >= reg_count {
        return Err(format!(
            "register '{t}' out of bounds for {reg_count}-register ISA"
        ));
    }
    Ok(idx)
}

fn parse_imm_or_label(tok: &str, labels: &BTreeMap<String, u32>) -> Result<i16, String> {
    let t = tok.trim().trim_end_matches(',');
    if let Some(&addr) = labels.get(t) {
        return i16::try_from(addr)
            .map_err(|_| format!("label '{t}' address {addr} exceeds 16-bit immediate"));
    }
    let val: i64 = if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16).map_err(|_| format!("invalid hex immediate '{t}'"))?
    } else if let Some(neg_hex) = t.strip_prefix("-0x").or_else(|| t.strip_prefix("-0X")) {
        -i64::from_str_radix(neg_hex, 16).map_err(|_| format!("invalid hex immediate '{t}'"))?
    } else {
        t.parse::<i64>()
            .map_err(|_| format!("unknown label or invalid immediate '{t}'"))?
    };
    i16::try_from(val).map_err(|_| format!("immediate '{t}' ({val}) out of signed 16-bit range"))
}

fn encode_word(opcode: u8, rd: usize, rs1: usize, rs2: usize, imm: i16) -> u32 {
    // 32-bit uniform custom encoding:
    // [31:26] opcode (6b), [25:21] rd (5b), [20:16] rs1 (5b), [15:0] imm16 (low 5b hold rs2 for RRR)
    let op_bits = ((opcode as u32) & 0x3F) << 26;
    let rd_bits = ((rd as u32) & 0x1F) << 21;
    let rs1_bits = ((rs1 as u32) & 0x1F) << 16;
    let low_bits = if imm != 0 {
        (imm as u16) as u32
    } else {
        (rs2 as u32) & 0x1F
    };
    op_bits | rd_bits | rs1_bits | low_bits
}

fn format_disasm(op: &CustomOpDef, d: &DecodedInstr) -> String {
    let m = &op.mnemonic;
    match d.semantics {
        OpSemantics::Add
        | OpSemantics::Sub
        | OpSemantics::Mul
        | OpSemantics::And
        | OpSemantics::Or
        | OpSemantics::Xor
        | OpSemantics::Shl
        | OpSemantics::Shr => format!("{m} r{}, r{}, r{}", d.rd, d.rs1, d.rs2),
        OpSemantics::Addi => format!("{m} r{}, r{}, {}", d.rd, d.rs1, d.imm),
        OpSemantics::Movi => format!("{m} r{}, {}", d.rd, d.imm),
        OpSemantics::Load | OpSemantics::Store => {
            format!("{m} r{}, [r{} + {}]", d.rd, d.rs1, d.imm)
        }
        OpSemantics::Beq | OpSemantics::Bne | OpSemantics::Blt => {
            format!("{m} r{}, r{}, @{}", d.rs1, d.rs2, d.imm)
        }
        OpSemantics::Jmp => format!("{m} @{}", d.imm),
        OpSemantics::Nop | OpSemantics::Halt => m.clone(),
    }
}

fn validate_floorplan(fp: &BlankChipFloorplanSpec) -> Result<FloorplanReport, String> {
    if !fp.die_w_mm.is_finite()
        || !fp.die_h_mm.is_finite()
        || fp.die_w_mm <= 0.0
        || fp.die_h_mm <= 0.0
    {
        return Err("die dimensions must be finite and > 0 mm".to_string());
    }
    let die_area = fp.die_w_mm * fp.die_h_mm;
    let mut used_area = 0.0;
    let mut total_power_mw = 0.0;
    let mut violations = Vec::new();
    let mut ids = BTreeSet::new();

    for b in &fp.blocks {
        if b.id.trim().is_empty() {
            return Err("die block id must be non-empty".to_string());
        }
        if !ids.insert(b.id.clone()) {
            violations.push(format!("duplicate die block id '{}'", b.id));
        }
        if !b.x_mm.is_finite()
            || !b.y_mm.is_finite()
            || !b.w_mm.is_finite()
            || !b.h_mm.is_finite()
            || b.w_mm <= 0.0
            || b.h_mm <= 0.0
            || b.power_mw < 0.0
            || !b.power_mw.is_finite()
        {
            return Err(format!("invalid geometry or power on die block '{}'", b.id));
        }
        if b.x_mm < 0.0
            || b.y_mm < 0.0
            || b.x_mm + b.w_mm > fp.die_w_mm + 1e-9
            || b.y_mm + b.h_mm > fp.die_h_mm + 1e-9
        {
            violations.push(format!(
                "block '{}' exceeds die boundary ({:.2}x{:.2} mm)",
                b.id, fp.die_w_mm, fp.die_h_mm
            ));
        }
        used_area += b.w_mm * b.h_mm;
        total_power_mw += b.power_mw;
    }

    for i in 0..fp.blocks.len() {
        let a = &fp.blocks[i];
        for b in fp.blocks.iter().skip(i + 1) {
            let overlap_x = a.x_mm < b.x_mm + b.w_mm - 1e-9 && b.x_mm < a.x_mm + a.w_mm - 1e-9;
            let overlap_y = a.y_mm < b.y_mm + b.h_mm - 1e-9 && b.y_mm < a.y_mm + a.h_mm - 1e-9;
            if overlap_x && overlap_y {
                violations.push(format!("die blocks '{}' and '{}' overlap", a.id, b.id));
            }
        }
    }

    Ok(FloorplanReport {
        die_area_mm2: die_area,
        used_area_mm2: used_area,
        utilization_pct: (used_area / die_area) * 100.0,
        total_power_mw,
        power_density_mw_per_mm2: total_power_mw / die_area,
        clean: violations.is_empty(),
        violations,
    })
}

/// Assemble, validate, execute, and debug a user-authored Custom ISA + optional Blank-Chip Floorplan.
pub fn run_custom_arch(req: &CustomArchRequest) -> Result<CustomArchReport, String> {
    let isa = &req.isa;
    if isa.name.trim().is_empty() {
        return Err("ISA name must be non-empty".to_string());
    }
    if !matches!(isa.word_bits, 8 | 16 | 32) {
        return Err(format!(
            "wordBits must be 8, 16, or 32 (got {})",
            isa.word_bits
        ));
    }
    if isa.reg_count < 2 || isa.reg_count > MAX_REGISTERS {
        return Err(format!(
            "regCount must be in 2..={MAX_REGISTERS} (got {})",
            isa.reg_count
        ));
    }
    if isa.pipeline_stages == 0 || isa.pipeline_stages > 8 {
        return Err(format!(
            "pipelineStages must be in 1..=8 (got {})",
            isa.pipeline_stages
        ));
    }
    if isa.ram_words == 0 || isa.ram_words > MAX_RAM_WORDS {
        return Err(format!(
            "ramWords must be in 1..={MAX_RAM_WORDS} (got {})",
            isa.ram_words
        ));
    }
    if !isa.vdd_v.is_finite()
        || isa.vdd_v <= 0.0
        || !isa.clock_hz.is_finite()
        || isa.clock_hz <= 0.0
        || !isa.c_eff_f_per_op.is_finite()
        || isa.c_eff_f_per_op < 0.0
    {
        return Err(
            "ISA electrical parameters (vddV, clockHz, cEffFPerOp) must be finite and positive"
                .to_string(),
        );
    }
    if req.max_cycles == 0 || req.max_cycles > MAX_CYCLES_CAP {
        return Err(format!(
            "maxCycles must be in 1..={MAX_CYCLES_CAP} (got {})",
            req.max_cycles
        ));
    }
    if isa.instructions.is_empty() {
        return Err("ISA must define at least one instruction".to_string());
    }

    let mut by_mnemonic: BTreeMap<String, &CustomOpDef> = BTreeMap::new();
    let mut used_opcodes = BTreeSet::new();
    for op in &isa.instructions {
        let m = op.mnemonic.trim().to_ascii_uppercase();
        if m.is_empty() {
            return Err("instruction mnemonic cannot be empty".to_string());
        }
        if op.opcode > 63 {
            return Err(format!(
                "opcode {} for '{}' exceeds 6-bit opcode field (0..=63)",
                op.opcode, m
            ));
        }
        if !used_opcodes.insert(op.opcode) {
            return Err(format!("duplicate opcode {} in custom ISA", op.opcode));
        }
        if by_mnemonic.insert(m.clone(), op).is_some() {
            return Err(format!("duplicate mnemonic '{m}' in custom ISA"));
        }
    }

    // Pass 1: strip comments, collect labels and instruction lines
    let mut labels: BTreeMap<String, u32> = BTreeMap::new();
    let mut lines: Vec<(usize, String)> = Vec::new();
    for (line_idx, raw_line) in req.assembly.lines().enumerate() {
        let stripped = raw_line
            .split([';', '#'])
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if stripped.is_empty() {
            continue;
        }
        let mut rest = stripped.as_str();
        while let Some((lbl, after)) = rest.split_once(':') {
            let name = lbl.trim();
            if name.is_empty() {
                return Err(format!("empty label on line {}", line_idx + 1));
            }
            if labels
                .insert(name.to_string(), lines.len() as u32)
                .is_some()
            {
                return Err(format!("duplicate label '{name}' on line {}", line_idx + 1));
            }
            rest = after.trim();
        }
        if !rest.is_empty() {
            lines.push((line_idx + 1, rest.to_string()));
        }
    }
    if lines.is_empty() {
        return Err("assembly program contains no instructions".to_string());
    }

    // Pass 2: assemble every instruction against custom ISA definitions
    let mut decoded = Vec::with_capacity(lines.len());
    let mut assembled = Vec::with_capacity(lines.len());
    for (pc_idx, (line_no, text)) in lines.iter().enumerate() {
        let parts: Vec<&str> = text
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .collect();
        let mnem = parts[0].to_ascii_uppercase();
        let op = by_mnemonic.get(&mnem).copied().ok_or_else(|| {
            format!(
                "line {line_no}: unknown instruction '{mnem}' in ISA '{}'",
                isa.name
            )
        })?;
        let args = &parts[1..];
        let mut rd = 0usize;
        let mut rs1 = 0usize;
        let mut rs2 = 0usize;
        let mut imm = 0i16;

        match op.semantics {
            OpSemantics::Add
            | OpSemantics::Sub
            | OpSemantics::Mul
            | OpSemantics::And
            | OpSemantics::Or
            | OpSemantics::Xor
            | OpSemantics::Shl
            | OpSemantics::Shr => {
                if args.len() != 3 {
                    return Err(format!(
                        "line {line_no}: {mnem} expects 3 operands (rd, rs1, rs2)"
                    ));
                }
                rd = parse_reg(args[0], isa.reg_count)?;
                rs1 = parse_reg(args[1], isa.reg_count)?;
                rs2 = parse_reg(args[2], isa.reg_count)?;
            }
            OpSemantics::Addi => {
                if args.len() != 3 {
                    return Err(format!(
                        "line {line_no}: {mnem} expects 3 operands (rd, rs1, imm)"
                    ));
                }
                rd = parse_reg(args[0], isa.reg_count)?;
                rs1 = parse_reg(args[1], isa.reg_count)?;
                imm = parse_imm_or_label(args[2], &labels)?;
            }
            OpSemantics::Movi => {
                if args.len() != 2 {
                    return Err(format!(
                        "line {line_no}: {mnem} expects 2 operands (rd, imm)"
                    ));
                }
                rd = parse_reg(args[0], isa.reg_count)?;
                imm = parse_imm_or_label(args[1], &labels)?;
            }
            OpSemantics::Load | OpSemantics::Store => {
                if args.len() != 3 {
                    return Err(format!(
                        "line {line_no}: {mnem} expects 3 operands (rd/rs_val, r_base, offset)"
                    ));
                }
                rd = parse_reg(args[0], isa.reg_count)?;
                rs1 = parse_reg(args[1], isa.reg_count)?;
                imm = parse_imm_or_label(args[2], &labels)?;
            }
            OpSemantics::Beq | OpSemantics::Bne | OpSemantics::Blt => {
                if args.len() != 3 {
                    return Err(format!(
                        "line {line_no}: {mnem} expects 3 operands (rs1, rs2, target)"
                    ));
                }
                rs1 = parse_reg(args[0], isa.reg_count)?;
                rs2 = parse_reg(args[1], isa.reg_count)?;
                imm = parse_imm_or_label(args[2], &labels)?;
            }
            OpSemantics::Jmp => {
                if args.len() != 1 {
                    return Err(format!("line {line_no}: {mnem} expects 1 operand (target)"));
                }
                imm = parse_imm_or_label(args[0], &labels)?;
            }
            OpSemantics::Nop | OpSemantics::Halt => {
                if !args.is_empty() {
                    return Err(format!("line {line_no}: {mnem} takes 0 operands"));
                }
            }
        }

        let d = DecodedInstr {
            opcode: op.opcode,
            semantics: op.semantics,
            latency: op.latency_cycles.max(1),
            rd,
            rs1,
            rs2,
            imm,
        };
        let word = encode_word(d.opcode, d.rd, d.rs1, d.rs2, d.imm);
        let disasm = format_disasm(op, &d);
        assembled.push(AssembledInstruction {
            pc: pc_idx as u32,
            word_hex: format!("0x{word:08X}"),
            word,
            mnemonic: op.mnemonic.clone(),
            disasm,
        });
        decoded.push(d);
    }

    // Pass 3: Cycle-accurate pipelined execution & debugger trace
    let bp_set: BTreeSet<u32> = req.breakpoints.iter().copied().collect();
    let mut regs = vec![0i64; isa.reg_count];
    let mut ram = vec![0i64; isa.ram_words];
    let mut pc: usize = 0;
    let mut cycles: u64 = 0;
    let mut total_stalls: u64 = 0;
    let mut total_flushes: u64 = 0;
    let mut retired: u64 = 0;
    let mut prev_write_reg: Option<usize> = None;
    let mut prev_was_load = false;
    let mut halted = false;
    let mut halt_reason = "CYCLE_LIMIT".to_string();
    let mut trace = Vec::new();

    while cycles < req.max_cycles {
        if pc >= decoded.len() {
            halted = true;
            halt_reason = "END_OF_PROGRAM".to_string();
            break;
        }
        let instr = decoded[pc];
        let mut step_stalls: u32 = 0;
        let mut step_flushes: u32 = 0;

        // Data-hazard RAW check against previous instruction
        let uses_reg = |r: usize| match instr.semantics {
            OpSemantics::Add
            | OpSemantics::Sub
            | OpSemantics::Mul
            | OpSemantics::And
            | OpSemantics::Or
            | OpSemantics::Xor
            | OpSemantics::Shl
            | OpSemantics::Shr
            | OpSemantics::Beq
            | OpSemantics::Bne
            | OpSemantics::Blt => instr.rs1 == r || instr.rs2 == r,
            OpSemantics::Addi | OpSemantics::Load => instr.rs1 == r,
            OpSemantics::Store => instr.rd == r || instr.rs1 == r,
            OpSemantics::Movi | OpSemantics::Jmp | OpSemantics::Nop | OpSemantics::Halt => false,
        };
        if let Some(wr) = prev_write_reg {
            let live_reg = !(isa.r0_hardwired_zero && wr == 0);
            if live_reg && uses_reg(wr) {
                if !isa.forwarding && isa.pipeline_stages >= 3 {
                    step_stalls = (isa.pipeline_stages - 2).min(2);
                } else if prev_was_load && isa.pipeline_stages >= 4 {
                    step_stalls = 1; // classic load-use bubble
                }
            }
        }

        let mut next_pc = pc + 1;
        let mut written_reg: Option<usize> = None;
        let mut written_val: Option<i64> = None;
        let mut is_load = false;
        let mut stop_now = false;

        match instr.semantics {
            OpSemantics::Add => {
                let v = mask_word(regs[instr.rs1].wrapping_add(regs[instr.rs2]), isa.word_bits);
                written_reg = Some(instr.rd);
                written_val = Some(v);
            }
            OpSemantics::Sub => {
                let v = mask_word(regs[instr.rs1].wrapping_sub(regs[instr.rs2]), isa.word_bits);
                written_reg = Some(instr.rd);
                written_val = Some(v);
            }
            OpSemantics::Mul => {
                let v = mask_word(regs[instr.rs1].wrapping_mul(regs[instr.rs2]), isa.word_bits);
                written_reg = Some(instr.rd);
                written_val = Some(v);
            }
            OpSemantics::And => {
                let v = mask_word(regs[instr.rs1] & regs[instr.rs2], isa.word_bits);
                written_reg = Some(instr.rd);
                written_val = Some(v);
            }
            OpSemantics::Or => {
                let v = mask_word(regs[instr.rs1] | regs[instr.rs2], isa.word_bits);
                written_reg = Some(instr.rd);
                written_val = Some(v);
            }
            OpSemantics::Xor => {
                let v = mask_word(regs[instr.rs1] ^ regs[instr.rs2], isa.word_bits);
                written_reg = Some(instr.rd);
                written_val = Some(v);
            }
            OpSemantics::Shl => {
                let sh = (regs[instr.rs2] as u32) & (isa.word_bits as u32 - 1);
                let v = mask_word(regs[instr.rs1].wrapping_shl(sh), isa.word_bits);
                written_reg = Some(instr.rd);
                written_val = Some(v);
            }
            OpSemantics::Shr => {
                let sh = (regs[instr.rs2] as u32) & (isa.word_bits as u32 - 1);
                let v = mask_word(((regs[instr.rs1] as u32) >> sh) as i64, isa.word_bits);
                written_reg = Some(instr.rd);
                written_val = Some(v);
            }
            OpSemantics::Addi => {
                let v = mask_word(
                    regs[instr.rs1].wrapping_add(instr.imm as i64),
                    isa.word_bits,
                );
                written_reg = Some(instr.rd);
                written_val = Some(v);
            }
            OpSemantics::Movi => {
                let v = mask_word(instr.imm as i64, isa.word_bits);
                written_reg = Some(instr.rd);
                written_val = Some(v);
            }
            OpSemantics::Load => {
                let addr = regs[instr.rs1].wrapping_add(instr.imm as i64);
                if addr < 0 || (addr as usize) >= ram.len() {
                    return Err(format!(
                        "RAM load address {addr} out of bounds (0..{}) at PC={pc}",
                        ram.len()
                    ));
                }
                written_reg = Some(instr.rd);
                written_val = Some(ram[addr as usize]);
                is_load = true;
            }
            OpSemantics::Store => {
                let addr = regs[instr.rs1].wrapping_add(instr.imm as i64);
                if addr < 0 || (addr as usize) >= ram.len() {
                    return Err(format!(
                        "RAM store address {addr} out of bounds (0..{}) at PC={pc}",
                        ram.len()
                    ));
                }
                ram[addr as usize] = regs[instr.rd];
            }
            OpSemantics::Beq => {
                if regs[instr.rs1] == regs[instr.rs2] {
                    next_pc = instr.imm.max(0) as usize;
                    step_flushes = isa.pipeline_stages.saturating_sub(2).min(2);
                }
            }
            OpSemantics::Bne => {
                if regs[instr.rs1] != regs[instr.rs2] {
                    next_pc = instr.imm.max(0) as usize;
                    step_flushes = isa.pipeline_stages.saturating_sub(2).min(2);
                }
            }
            OpSemantics::Blt => {
                if regs[instr.rs1] < regs[instr.rs2] {
                    next_pc = instr.imm.max(0) as usize;
                    step_flushes = isa.pipeline_stages.saturating_sub(2).min(2);
                }
            }
            OpSemantics::Jmp => {
                next_pc = instr.imm.max(0) as usize;
                step_flushes = isa.pipeline_stages.saturating_sub(3).min(1);
            }
            OpSemantics::Nop => {}
            OpSemantics::Halt => {
                halted = true;
                halt_reason = "HALT_INSTRUCTION".to_string();
                stop_now = true;
            }
        }

        if let (Some(wr), Some(val)) = (written_reg, written_val) {
            if !(isa.r0_hardwired_zero && wr == 0) {
                regs[wr] = val;
            }
        }

        let step_cycles = (instr.latency + step_stalls + step_flushes) as u64;
        cycles += step_cycles;
        total_stalls += step_stalls as u64;
        total_flushes += step_flushes as u64;
        retired += 1;

        let bp_hit = bp_set.contains(&(pc as u32));
        if trace.len() < MAX_TRACE_CAP {
            trace.push(DebugTraceEntry {
                step: retired,
                cycle: cycles,
                pc: pc as u32,
                disasm: assembled[pc].disasm.clone(),
                stall_cycles: step_stalls,
                flush_cycles: step_flushes,
                written_reg,
                written_val,
                breakpoint_hit: bp_hit,
            });
        }

        prev_write_reg = written_reg;
        prev_was_load = is_load;
        pc = next_pc;

        if stop_now {
            break;
        }
        if bp_hit {
            halted = false;
            halt_reason = format!("BREAKPOINT_AT_PC_{}", pc.saturating_sub(1));
            break;
        }
    }

    let cpi = if retired > 0 {
        cycles as f64 / retired as f64
    } else {
        0.0
    };
    let activity = if cycles > 0 {
        (retired as f64 / cycles as f64).min(1.0)
    } else {
        0.0
    };
    let dynamic_power_mw =
        activity * isa.c_eff_f_per_op * isa.vdd_v * isa.vdd_v * isa.clock_hz * 1e3;

    let non_zero_ram: BTreeMap<usize, i64> = ram
        .iter()
        .enumerate()
        .filter(|(_, v)| **v != 0)
        .map(|(i, v)| (i, *v))
        .collect();

    let floorplan = match &req.floorplan {
        Some(fp) => Some(validate_floorplan(fp)?),
        None => None,
    };

    Ok(CustomArchReport {
        isa_name: isa.name.clone(),
        word_bits: isa.word_bits,
        assembled,
        labels,
        halted,
        halt_reason,
        instructions_retired: retired,
        total_cycles: cycles,
        stall_cycles: total_stalls,
        flush_cycles: total_flushes,
        cpi,
        dynamic_power_mw,
        final_pc: pc as u32,
        registers: regs,
        non_zero_ram,
        debug_trace: trace,
        floorplan,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_isa(forwarding: bool) -> CustomIsaSpec {
        CustomIsaSpec {
            name: "EP-RISC16".to_string(),
            word_bits: 16,
            reg_count: 8,
            r0_hardwired_zero: true,
            pipeline_stages: 5,
            forwarding,
            ram_words: 64,
            vdd_v: 1.0,
            clock_hz: 100e6,
            c_eff_f_per_op: 15e-12,
            instructions: vec![
                CustomOpDef {
                    mnemonic: "MOVI".into(),
                    opcode: 1,
                    semantics: OpSemantics::Movi,
                    latency_cycles: 1,
                },
                CustomOpDef {
                    mnemonic: "ADD".into(),
                    opcode: 2,
                    semantics: OpSemantics::Add,
                    latency_cycles: 1,
                },
                CustomOpDef {
                    mnemonic: "ADDI".into(),
                    opcode: 3,
                    semantics: OpSemantics::Addi,
                    latency_cycles: 1,
                },
                CustomOpDef {
                    mnemonic: "BNE".into(),
                    opcode: 4,
                    semantics: OpSemantics::Bne,
                    latency_cycles: 1,
                },
                CustomOpDef {
                    mnemonic: "ST".into(),
                    opcode: 5,
                    semantics: OpSemantics::Store,
                    latency_cycles: 2,
                },
                CustomOpDef {
                    mnemonic: "LD".into(),
                    opcode: 6,
                    semantics: OpSemantics::Load,
                    latency_cycles: 2,
                },
                CustomOpDef {
                    mnemonic: "HALT".into(),
                    opcode: 63,
                    semantics: OpSemantics::Halt,
                    latency_cycles: 1,
                },
            ],
        }
    }

    #[test]
    fn custom_isa_assembles_runs_loop_checks_forwarding_and_floorplan() {
        let prog = "
            MOVI r1, 0       ; sum = 0
            MOVI r2, 10      ; counter = 10
            loop:
            ADD r1, r1, r2
            ADDI r2, r2, -1
            BNE r2, r0, loop
            ST r1, r0, 4
            LD r3, r0, 4
            HALT
        ";
        let fp = BlankChipFloorplanSpec {
            die_w_mm: 4.0,
            die_h_mm: 4.0,
            blocks: vec![
                DieBlockSpec {
                    id: "core0".into(),
                    kind: "core".into(),
                    x_mm: 0.2,
                    y_mm: 0.2,
                    w_mm: 1.5,
                    h_mm: 1.5,
                    power_mw: 120.0,
                },
                DieBlockSpec {
                    id: "sram0".into(),
                    kind: "sram".into(),
                    x_mm: 2.0,
                    y_mm: 0.2,
                    w_mm: 1.6,
                    h_mm: 2.0,
                    power_mw: 60.0,
                },
            ],
        };
        let rep_fwd = run_custom_arch(&CustomArchRequest {
            isa: sample_isa(true),
            assembly: prog.to_string(),
            max_cycles: 500,
            breakpoints: vec![],
            floorplan: Some(fp.clone()),
        })
        .expect("custom ISA run with forwarding");

        assert!(rep_fwd.halted);
        assert_eq!(rep_fwd.registers[1], 55);
        assert_eq!(rep_fwd.registers[3], 55);
        assert_eq!(rep_fwd.non_zero_ram.get(&4), Some(&55));
        assert!(rep_fwd.floorplan.as_ref().unwrap().clean);

        let rep_nofwd = run_custom_arch(&CustomArchRequest {
            isa: sample_isa(false),
            assembly: prog.to_string(),
            max_cycles: 500,
            breakpoints: vec![],
            floorplan: None,
        })
        .expect("custom ISA run without forwarding");
        assert_eq!(rep_nofwd.registers[1], 55);
        assert!(rep_nofwd.stall_cycles > rep_fwd.stall_cycles);
    }

    #[test]
    fn duplicate_opcode_refuses_fail_closed() {
        let mut isa = sample_isa(true);
        isa.instructions[1].opcode = 1;
        let err = run_custom_arch(&CustomArchRequest {
            isa,
            assembly: "HALT".to_string(),
            max_cycles: 100,
            breakpoints: vec![],
            floorplan: None,
        })
        .expect_err("duplicate opcode must fail closed");
        assert!(err.contains("duplicate opcode"));
    }
}
