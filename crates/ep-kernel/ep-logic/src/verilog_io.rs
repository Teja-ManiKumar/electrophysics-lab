//! v8.0 Phase 2 — Zero-Dependency Pure-Rust IEEE 1364-2005 Verilog RTL & VCD Exporters.
//! Exports both binary (R=2) and binary-encoded multi-radix (R=3, Q4, R<=16)
//! combinational and sequential diagrams to synthesizable Verilog-2005 and IEEE 1364 VCD.

use crate::components::{ComponentKind, PortDir};
use crate::engine::{LogicDiagram, RunResult};
use crate::value::LogicValue;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerilogError {
    pub message: String,
}

impl std::fmt::Display for VerilogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Verilog export error: {}", self.message)
    }
}

impl std::error::Error for VerilogError {}

fn sanitize_ident(raw: &str) -> String {
    let mut s = String::with_capacity(raw.len() + 2);
    for (i, ch) in raw.chars().enumerate() {
        let ok = ch.is_ascii_alphanumeric() || ch == '_';
        if i == 0 && ch.is_ascii_digit() {
            s.push_str("n_");
        }
        s.push(if ok { ch } else { '_' });
    }
    if s.is_empty() {
        "u_sig".to_string()
    } else {
        s
    }
}

fn bits_for_radix(radix: u32) -> u32 {
    if radix <= 2 {
        1
    } else {
        32 - (radix - 1).leading_zeros()
    }
}

fn width_decl(bits: u32) -> String {
    if bits <= 1 {
        String::new()
    } else {
        format!("[{}:0] ", bits - 1)
    }
}

fn const_lit(bits: u32, val: u32) -> String {
    format!("{bits}'d{val}")
}

fn net_name(block_id: &str, port_id: &str) -> String {
    format!("w_{}_{}", sanitize_ident(block_id), sanitize_ident(port_id))
}

/// Export a `LogicDiagram` into synthesizable IEEE 1364-2005 Verilog RTL.
pub fn export_verilog(diagram: &LogicDiagram, module_name: &str) -> Result<String, VerilogError> {
    let r = diagram.radix.get();
    if r < 2 {
        return Err(VerilogError {
            message: "Radix must be >= 2".into(),
        });
    }
    let bits = bits_for_radix(r);
    let max_d = diagram.radix.max_digit() as u32;
    let wdecl = width_decl(bits);
    let mod_id = sanitize_ident(module_name);

    // Map (to_block, to_port) -> (from_block, from_port)
    let mut drivers: HashMap<(String, String), (String, String)> = HashMap::new();
    for w in &diagram.wires {
        drivers.insert(
            (w.to.block.clone(), w.to.port.clone()),
            (w.from.block.clone(), w.from.port.clone()),
        );
    }

    let mut ports: Vec<(bool, String, String)> = Vec::new(); // (is_input, port_name, block_id)
    for b in &diagram.blocks {
        match b.kind {
            ComponentKind::In | ComponentKind::Clock => {
                ports.push((true, sanitize_ident(&b.id), b.id.clone()));
            }
            ComponentKind::Probe => {
                let pname = sanitize_ident(b.params.name.as_deref().unwrap_or(&b.id));
                ports.push((false, pname, b.id.clone()));
            }
            _ => {}
        }
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "// Generated natively by Electrophysics Lab ep-logic (v8.0 Phase 2)"
    );
    let _ = writeln!(out, "// Radix: R={r} (bit-width={bits})");
    let _ = writeln!(out, "`timescale 1ps / 1ps");
    let _ = write!(out, "module {mod_id} (");
    if !ports.is_empty() {
        let _ = writeln!(out);
        for (idx, (is_in, pname, _)) in ports.iter().enumerate() {
            let dir = if *is_in { "input  wire" } else { "output wire" };
            let comma = if idx + 1 < ports.len() { "," } else { "" };
            let _ = writeln!(out, "    {dir} {wdecl}{pname}{comma}");
        }
    }
    let _ = writeln!(out, ");");
    let _ = writeln!(out);

    let driver_expr = |block_id: &str, port_id: &str| -> String {
        if let Some((fb, fp)) = drivers.get(&(block_id.to_string(), port_id.to_string())) {
            if let Some(src) = diagram.blocks.iter().find(|b| &b.id == fb) {
                if matches!(src.kind, ComponentKind::In | ComponentKind::Clock) {
                    return sanitize_ident(&src.id);
                }
            }
            net_name(fb, fp)
        } else {
            format!("{bits}'bz")
        }
    };

    // Declare internal wires and regs for all non-IO blocks
    for b in &diagram.blocks {
        if matches!(
            b.kind,
            ComponentKind::In | ComponentKind::Clock | ComponentKind::Probe
        ) {
            continue;
        }
        for p in b.kind.ports().iter().filter(|p| p.dir == PortDir::Out) {
            let sig = net_name(&b.id, p.id);
            let is_reg = match b.kind {
                ComponentKind::Dff
                | ComponentKind::DffRst
                | ComponentKind::Jkff
                | ComponentKind::Tff
                | ComponentKind::Dlatch
                | ComponentKind::Counter => p.id == "q",
                ComponentKind::Fsm => matches!(p.id, "state" | "out"),
                _ => false,
            };
            if is_reg {
                let _ = writeln!(out, "    reg  {wdecl}{sig};");
            } else {
                let _ = writeln!(out, "    wire {wdecl}{sig};");
            }
        }
    }
    let _ = writeln!(out);

    // Emit logic & sequential bodies
    for b in &diagram.blocks {
        match b.kind {
            ComponentKind::In | ComponentKind::Clock => {}
            ComponentKind::Const => {
                let y = net_name(&b.id, "out");
                let _ = writeln!(
                    out,
                    "    assign {y} = {};",
                    const_lit(bits, b.params.value.min(max_d))
                );
            }
            ComponentKind::Probe => {
                let pname = sanitize_ident(b.params.name.as_deref().unwrap_or(&b.id));
                let src = driver_expr(&b.id, "in");
                let _ = writeln!(out, "    assign {pname} = {src};");
            }
            ComponentKind::Buf | ComponentKind::Q4ThreshDet => {
                let a = driver_expr(&b.id, "a");
                let y = net_name(&b.id, "y");
                let _ = writeln!(out, "    assign {y} = {a};");
            }
            ComponentKind::Not => {
                let a = driver_expr(&b.id, "a");
                let y = net_name(&b.id, "y");
                if r == 2 {
                    let _ = writeln!(out, "    assign {y} = ~{a};");
                } else {
                    let _ = writeln!(out, "    assign {y} = {} - {a};", const_lit(bits, max_d));
                }
            }
            ComponentKind::Q4Inv => {
                let a = driver_expr(&b.id, "a");
                let y = net_name(&b.id, "y");
                let _ = writeln!(out, "    assign {y} = {} - {a};", const_lit(bits, 3));
            }
            ComponentKind::TernaryInv => {
                let a = driver_expr(&b.id, "a");
                let y = net_name(&b.id, "y");
                let _ = writeln!(out, "    assign {y} = {} - {a};", const_lit(bits, 2));
            }
            ComponentKind::And => {
                let a = driver_expr(&b.id, "a");
                let bb = driver_expr(&b.id, "b");
                let y = net_name(&b.id, "y");
                if r == 2 {
                    let _ = writeln!(out, "    assign {y} = {a} & {bb};");
                } else {
                    let _ = writeln!(out, "    assign {y} = ({a} < {bb}) ? {a} : {bb};");
                }
            }
            ComponentKind::Or => {
                let a = driver_expr(&b.id, "a");
                let bb = driver_expr(&b.id, "b");
                let y = net_name(&b.id, "y");
                if r == 2 {
                    let _ = writeln!(out, "    assign {y} = {a} | {bb};");
                } else {
                    let _ = writeln!(out, "    assign {y} = ({a} > {bb}) ? {a} : {bb};");
                }
            }
            ComponentKind::Nand => {
                let a = driver_expr(&b.id, "a");
                let bb = driver_expr(&b.id, "b");
                let y = net_name(&b.id, "y");
                if r == 2 {
                    let _ = writeln!(out, "    assign {y} = ~({a} & {bb});");
                } else {
                    let _ = writeln!(
                        out,
                        "    assign {y} = {} - (({a} < {bb}) ? {a} : {bb});",
                        const_lit(bits, max_d)
                    );
                }
            }
            ComponentKind::Nor => {
                let a = driver_expr(&b.id, "a");
                let bb = driver_expr(&b.id, "b");
                let y = net_name(&b.id, "y");
                if r == 2 {
                    let _ = writeln!(out, "    assign {y} = ~({a} | {bb});");
                } else {
                    let _ = writeln!(
                        out,
                        "    assign {y} = {} - (({a} > {bb}) ? {a} : {bb});",
                        const_lit(bits, max_d)
                    );
                }
            }
            ComponentKind::Xor => {
                let a = driver_expr(&b.id, "a");
                let bb = driver_expr(&b.id, "b");
                let y = net_name(&b.id, "y");
                if r == 2 {
                    let _ = writeln!(out, "    assign {y} = {a} ^ {bb};");
                } else {
                    let _ = writeln!(out, "    assign {y} = ({a} + {bb}) % {r};");
                }
            }
            ComponentKind::Xnor => {
                let a = driver_expr(&b.id, "a");
                let bb = driver_expr(&b.id, "b");
                let y = net_name(&b.id, "y");
                if r == 2 {
                    let _ = writeln!(out, "    assign {y} = ~({a} ^ {bb});");
                } else {
                    let _ = writeln!(
                        out,
                        "    assign {y} = {} - (({a} + {bb}) % {r});",
                        const_lit(bits, max_d)
                    );
                }
            }
            ComponentKind::AddN => {
                let a = driver_expr(&b.id, "a");
                let bb = driver_expr(&b.id, "b");
                let cin = driver_expr(&b.id, "cin");
                let sum = net_name(&b.id, "sum");
                let cout = net_name(&b.id, "cout");
                if r == 2 {
                    let _ = writeln!(out, "    assign {{{cout}, {sum}}} = {a} + {bb} + {cin};");
                } else {
                    let _ = writeln!(out, "    assign {sum} = ({a} + {bb} + {cin}) % {r};");
                    let _ = writeln!(out, "    assign {cout} = ({a} + {bb} + {cin}) / {r};");
                }
            }
            ComponentKind::Q4HalfAdder | ComponentKind::TernaryHalfAdder => {
                let base = if b.kind == ComponentKind::Q4HalfAdder {
                    4
                } else {
                    3
                };
                let a = driver_expr(&b.id, "a");
                let bb = driver_expr(&b.id, "b");
                let sum = net_name(&b.id, "sum");
                let carry = net_name(&b.id, "carry");
                let _ = writeln!(out, "    assign {sum} = ({a} + {bb}) % {base};");
                let _ = writeln!(out, "    assign {carry} = ({a} + {bb}) / {base};");
            }
            ComponentKind::CmpN => {
                let a = driver_expr(&b.id, "a");
                let bb = driver_expr(&b.id, "b");
                let gt = net_name(&b.id, "gt");
                let eq = net_name(&b.id, "eq");
                let hi = const_lit(bits, max_d);
                let lo = const_lit(bits, 0);
                let _ = writeln!(out, "    assign {gt} = ({a} > {bb}) ? {hi} : {lo};");
                let _ = writeln!(out, "    assign {eq} = ({a} == {bb}) ? {hi} : {lo};");
            }
            ComponentKind::Mux2 => {
                let sel = driver_expr(&b.id, "sel");
                let a = driver_expr(&b.id, "a");
                let bb = driver_expr(&b.id, "b");
                let y = net_name(&b.id, "y");
                let _ = writeln!(
                    out,
                    "    assign {y} = ({sel} == {}) ? {a} : {bb};",
                    const_lit(bits, 0)
                );
            }
            ComponentKind::Q4Mux4 => {
                let sel = driver_expr(&b.id, "sel");
                let d0 = driver_expr(&b.id, "d0");
                let d1 = driver_expr(&b.id, "d1");
                let d2 = driver_expr(&b.id, "d2");
                let d3 = driver_expr(&b.id, "d3");
                let y = net_name(&b.id, "y");
                let _ = writeln!(
                    out,
                    "    assign {y} = ({sel} == 2'd0) ? {d0} : ({sel} == 2'd1) ? {d1} : ({sel} == 2'd2) ? {d2} : {d3};"
                );
            }
            ComponentKind::Dff => {
                let clk = driver_expr(&b.id, "clk");
                let d = driver_expr(&b.id, "d");
                let q = net_name(&b.id, "q");
                let _ = writeln!(out, "    always @(posedge {clk}) begin");
                let _ = writeln!(out, "        {q} <= {d};");
                let _ = writeln!(out, "    end");
            }
            ComponentKind::DffRst => {
                let clk = driver_expr(&b.id, "clk");
                let rst = driver_expr(&b.id, "rst");
                let en = driver_expr(&b.id, "en");
                let d = driver_expr(&b.id, "d");
                let q = net_name(&b.id, "q");
                let qn = net_name(&b.id, "qn");
                let _ = writeln!(out, "    always @(posedge {clk} or posedge {rst}) begin");
                let _ = writeln!(out, "        if ({rst}) {q} <= {};", const_lit(bits, 0));
                let _ = writeln!(out, "        else if ({en}) {q} <= {d};");
                let _ = writeln!(out, "    end");
                let _ = writeln!(out, "    assign {qn} = {} - {q};", const_lit(bits, max_d));
            }
            ComponentKind::Jkff => {
                let clk = driver_expr(&b.id, "clk");
                let rst = driver_expr(&b.id, "rst");
                let j = driver_expr(&b.id, "j");
                let k = driver_expr(&b.id, "k");
                let q = net_name(&b.id, "q");
                let qn = net_name(&b.id, "qn");
                let hi = const_lit(bits, max_d);
                let lo = const_lit(bits, 0);
                let _ = writeln!(out, "    always @(posedge {clk} or posedge {rst}) begin");
                let _ = writeln!(out, "        if ({rst}) {q} <= {lo};");
                let _ = writeln!(out, "        else case ({{|{j}, |{k}}})");
                let _ = writeln!(out, "            2'b01: {q} <= {lo};");
                let _ = writeln!(out, "            2'b10: {q} <= {hi};");
                let _ = writeln!(out, "            2'b11: {q} <= {hi} - {q};");
                let _ = writeln!(out, "            default: {q} <= {q};");
                let _ = writeln!(out, "        endcase");
                let _ = writeln!(out, "    end");
                let _ = writeln!(out, "    assign {qn} = {hi} - {q};");
            }
            ComponentKind::Tff => {
                let clk = driver_expr(&b.id, "clk");
                let rst = driver_expr(&b.id, "rst");
                let t = driver_expr(&b.id, "t");
                let q = net_name(&b.id, "q");
                let qn = net_name(&b.id, "qn");
                let hi = const_lit(bits, max_d);
                let lo = const_lit(bits, 0);
                let _ = writeln!(out, "    always @(posedge {clk} or posedge {rst}) begin");
                let _ = writeln!(out, "        if ({rst}) {q} <= {lo};");
                let _ = writeln!(out, "        else if (|{t}) {q} <= {hi} - {q};");
                let _ = writeln!(out, "    end");
                let _ = writeln!(out, "    assign {qn} = {hi} - {q};");
            }
            ComponentKind::Dlatch => {
                let en = driver_expr(&b.id, "en");
                let d = driver_expr(&b.id, "d");
                let q = net_name(&b.id, "q");
                let qn = net_name(&b.id, "qn");
                let _ = writeln!(out, "    always @(*) begin");
                let _ = writeln!(out, "        if (|{en}) {q} = {d};");
                let _ = writeln!(out, "    end");
                let _ = writeln!(out, "    assign {qn} = {} - {q};", const_lit(bits, max_d));
            }
            ComponentKind::Counter => {
                let clk = driver_expr(&b.id, "clk");
                let rst = driver_expr(&b.id, "rst");
                let en = driver_expr(&b.id, "en");
                let q = net_name(&b.id, "q");
                let tc = net_name(&b.id, "tc");
                let modulus = if b.params.modulus >= 2 {
                    b.params.modulus.min(16)
                } else {
                    r
                };
                let lo = const_lit(bits, 0);
                let hi = const_lit(bits, max_d);
                let top_cnt = const_lit(bits, modulus - 1);
                let _ = writeln!(out, "    always @(posedge {clk} or posedge {rst}) begin");
                let _ = writeln!(out, "        if ({rst}) {q} <= {lo};");
                let _ = writeln!(
                    out,
                    "        else if (|{en}) {q} <= ({q} == {top_cnt}) ? {lo} : ({q} + {});",
                    const_lit(bits, 1)
                );
                let _ = writeln!(out, "    end");
                let _ = writeln!(out, "    assign {tc} = ({q} == {top_cnt}) ? {hi} : {lo};");
            }
            ComponentKind::Fsm => {
                let clk = driver_expr(&b.id, "clk");
                let rst = driver_expr(&b.id, "rst");
                let inp = driver_expr(&b.id, "in");
                let st_sig = net_name(&b.id, "state");
                let out_sig = net_name(&b.id, "out");
                let init_s = const_lit(bits, b.params.init.min(max_d));
                let lo = const_lit(bits, 0);
                let _ = writeln!(out, "    always @(posedge {clk} or posedge {rst}) begin");
                let _ = writeln!(out, "        if ({rst}) begin");
                let _ = writeln!(out, "            {st_sig} <= {init_s};");
                let _ = writeln!(out, "            {out_sig} <= {lo};");
                let _ = writeln!(out, "        end else begin");
                let _ = writeln!(out, "            case ({{{st_sig}, {inp}}})");
                for tr in &b.params.fsm_table {
                    let s_lit = const_lit(bits, u32::from(tr.state).min(max_d));
                    let i_lit = const_lit(bits, u32::from(tr.input).min(max_d));
                    let ns_lit = const_lit(bits, u32::from(tr.next_state).min(max_d));
                    let o_lit = const_lit(bits, u32::from(tr.output).min(max_d));
                    let _ = writeln!(
                        out,
                        "                {{{s_lit}, {i_lit}}}: begin {st_sig} <= {ns_lit}; {out_sig} <= {o_lit}; end"
                    );
                }
                let _ = writeln!(
                    out,
                    "                default: begin {st_sig} <= {st_sig}; {out_sig} <= {lo}; end"
                );
                let _ = writeln!(out, "            endcase");
                let _ = writeln!(out, "        end");
                let _ = writeln!(out, "    end");
            }
        }
    }

    let _ = writeln!(out, "endmodule");
    Ok(out)
}

fn vcd_id_code(mut idx: usize) -> String {
    let mut chars = Vec::new();
    loop {
        chars.push((33 + (idx % 94)) as u8 as char);
        idx /= 94;
        if idx == 0 {
            break;
        }
        idx -= 1;
    }
    chars.into_iter().rev().collect()
}

fn format_vcd_val(val: LogicValue, bits: u32, id_code: &str) -> String {
    if bits <= 1 {
        match val {
            LogicValue::Digit(0) => format!("0{id_code}"),
            LogicValue::Digit(_) => format!("1{id_code}"),
            LogicValue::Z => format!("z{id_code}"),
        }
    } else {
        match val {
            LogicValue::Digit(d) => format!("b{:0width$b} {id_code}", d, width = bits as usize),
            LogicValue::Z => format!("b{} {id_code}", "z".repeat(bits as usize)),
        }
    }
}

/// Export simulation probe waveforms to standard IEEE 1364 Value Change Dump (`.vcd`).
pub fn export_vcd(diagram: &LogicDiagram, result: &RunResult, scope_name: &str) -> String {
    let bits = bits_for_radix(diagram.radix.get());
    let scope = sanitize_ident(scope_name);

    let mut out = String::new();
    let _ = writeln!(out, "$version Electrophysics Lab ep-logic v8.0 $end");
    let _ = writeln!(out, "$timescale 1ps $end");
    let _ = writeln!(out, "$scope module {scope} $end");

    let mut codes: Vec<(String, String)> = Vec::new();
    for (idx, (_id, rec)) in result.probes.iter().enumerate() {
        let code = vcd_id_code(idx);
        let label = sanitize_ident(&rec.label);
        let _ = writeln!(out, "$var wire {bits} {code} {label} $end");
        codes.push((code, label));
    }
    let _ = writeln!(out, "$upscope $end");
    let _ = writeln!(out, "$enddefinitions $end");

    let mut timeline: BTreeMap<u64, Vec<(String, LogicValue)>> = BTreeMap::new();
    for ((_id, rec), (code, _)) in result.probes.iter().zip(codes.iter()) {
        for (&t, &v) in rec.times.iter().zip(rec.values.iter()) {
            timeline.entry(t).or_default().push((code.clone(), v));
        }
    }

    let _ = writeln!(out, "#0");
    let _ = writeln!(out, "$dumpvars");
    if let Some(at0) = timeline.remove(&0) {
        for (code, v) in at0 {
            let _ = writeln!(out, "{}", format_vcd_val(v, bits, &code));
        }
    }
    let _ = writeln!(out, "$end");

    for (t, changes) in timeline {
        let _ = writeln!(out, "#{t}");
        for (code, v) in changes {
            let _ = writeln!(out, "{}", format_vcd_val(v, bits, &code));
        }
    }

    out
}

/// Export an elaborated word-level `RtlModule` to canonical IEEE 1800 SystemVerilog.
pub fn export_rtl_module_systemverilog(module: &crate::rtl_ir::RtlModule) -> String {
    use crate::rtl_ir::PortDir as RtlPortDir;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "// Generated by ep-logic IEEE 1800 SystemVerilog exporter"
    );
    let mod_name = sanitize_ident(&module.name);
    let ports: Vec<_> = module
        .wires
        .values()
        .filter(|w| w.dir != RtlPortDir::Internal)
        .collect();
    let _ = writeln!(out, "module {mod_name} (");
    for (idx, w) in ports.iter().enumerate() {
        let dir = match w.dir {
            RtlPortDir::Input => "input ",
            RtlPortDir::Output => "output",
            RtlPortDir::Inout => "inout ",
            RtlPortDir::Internal => unreachable!(),
        };
        let sgn = if w.signed { "signed " } else { "" };
        let rng = width_decl(u32::from(w.width));
        let comma = if idx + 1 < ports.len() { "," } else { "" };
        let _ = writeln!(
            out,
            "    {dir} logic {sgn}{rng}{}{comma}",
            sanitize_ident(&w.name)
        );
    }
    let _ = writeln!(out, ");");
    for (pname, (pval, pw)) in &module.params {
        let _ = writeln!(
            out,
            "    localparam logic [{}:0] {} = {}'d{};",
            pw.saturating_sub(1),
            sanitize_ident(pname),
            pw,
            pval
        );
    }
    for w in module
        .wires
        .values()
        .filter(|w| w.dir == RtlPortDir::Internal)
    {
        let sgn = if w.signed { "signed " } else { "" };
        let rng = width_decl(u32::from(w.width));
        if let Some(depth) = w.memory_depth {
            let _ = writeln!(
                out,
                "    logic {sgn}{rng}{} [0:{}];",
                sanitize_ident(&w.name),
                depth.saturating_sub(1)
            );
        } else {
            let _ = writeln!(out, "    logic {sgn}{rng}{};", sanitize_ident(&w.name));
        }
    }
    let _ = writeln!(out, "endmodule");
    out
}
