use crate::ir::{turns_to_q128, Circuit, Op};

/// Serializes a kickmix circuit into deterministic human-readable `.kmx` text.
pub fn to_kmx(circuit: &Circuit) -> Result<String, String> {
    circuit.validate()?;
    let mut out = String::with_capacity(circuit.ops.len() * 18 + 64);
    out.push_str("# KMX v1\n");
    out.push_str(&format!("QUBITS {}\n", circuit.num_qubits));
    out.push_str(&format!("CBITS {}\n", circuit.num_cbits));
    for name in &circuit.scope_names {
        out.push_str(&format!("SCOPE_DEF {name}\n"));
    }
    for &op in &circuit.ops {
        match op {
            Op::X(q) => out.push_str(&format!("X q{q}\n")),
            Op::Cx(c, t) => out.push_str(&format!("CX q{c} q{t}\n")),
            Op::Ccx(a, b, c) => out.push_str(&format!("CCX q{a} q{b} q{c}\n")),
            Op::Swap(a, b) => out.push_str(&format!("SWAP q{a} q{b}\n")),
            Op::Z(q) => out.push_str(&format!("Z q{q}\n")),
            Op::Cz(c, t) => out.push_str(&format!("CZ q{c} q{t}\n")),
            Op::Ccz(a, b, c) => out.push_str(&format!("CCZ q{a} q{b} q{c}\n")),
            Op::ZPow { target, phase_q128 } => {
                out.push_str(&format!("Z_POW q{target} 0x{phase_q128:032x}\n"));
            }
            Op::Neg => out.push_str("NEG\n"),
            Op::Hmr { target, bit } => out.push_str(&format!("HMR q{target} b{bit}\n")),
            Op::Reset(q) => out.push_str(&format!("R q{q}\n")),
            Op::BitStore0(b) => out.push_str(&format!("BIT_STORE0 b{b}\n")),
            Op::BitStore1(b) => out.push_str(&format!("BIT_STORE1 b{b}\n")),
            Op::BitInvert(b) => out.push_str(&format!("BIT_INVERT b{b}\n")),
            Op::IfPush { bit, expected } => {
                out.push_str(&format!("IF b{bit} {}\n", if expected { 1 } else { 0 }));
            }
            Op::IfPop => out.push_str("ENDIF\n"),
            Op::ScopeBegin(sid) => out.push_str(&format!("SCOPE_BEGIN {sid}\n")),
            Op::ScopeEnd => out.push_str("SCOPE_END\n"),
        }
    }
    Ok(out)
}

fn parse_q(tok: &str, line_no: usize) -> Result<u32, String> {
    let raw = tok.strip_prefix('q').unwrap_or(tok);
    raw.parse::<u32>()
        .map_err(|_| format!("Line {line_no}: invalid qubit token '{tok}'"))
}

fn parse_b(tok: &str, line_no: usize) -> Result<u32, String> {
    let raw = tok.strip_prefix('b').unwrap_or(tok);
    raw.parse::<u32>()
        .map_err(|_| format!("Line {line_no}: invalid classical bit token '{tok}'"))
}

/// Parses `.kmx` text into a validated kickmix `Circuit` (fail-closed on any unknown opcode).
pub fn from_kmx(text: &str) -> Result<Circuit, String> {
    let mut num_qubits: Option<u32> = None;
    let mut num_cbits: Option<u32> = None;
    let mut scope_names: Vec<String> = Vec::new();
    let mut ops: Vec<Op> = Vec::new();
    let mut max_q: u32 = 0;
    let mut max_b: u32 = 0;
    let mut saw_q = false;
    let mut saw_b = false;

    for (idx, raw_line) in text.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        match parts[0] {
            "QUBITS" if parts.len() == 2 => {
                num_qubits = Some(
                    parts[1]
                        .parse::<u32>()
                        .map_err(|_| format!("Line {line_no}: invalid QUBITS"))?,
                );
            }
            "CBITS" if parts.len() == 2 => {
                num_cbits = Some(
                    parts[1]
                        .parse::<u32>()
                        .map_err(|_| format!("Line {line_no}: invalid CBITS"))?,
                );
            }
            "SCOPE_DEF" if parts.len() >= 2 => {
                scope_names.push(parts[1..].join(" "));
            }
            "X" if parts.len() == 2 => {
                let q = parse_q(parts[1], line_no)?;
                saw_q = true;
                max_q = max_q.max(q);
                ops.push(Op::X(q));
            }
            "CX" if parts.len() == 3 => {
                let a = parse_q(parts[1], line_no)?;
                let b = parse_q(parts[2], line_no)?;
                saw_q = true;
                max_q = max_q.max(a).max(b);
                ops.push(Op::Cx(a, b));
            }
            "CCX" if parts.len() == 4 => {
                let a = parse_q(parts[1], line_no)?;
                let b = parse_q(parts[2], line_no)?;
                let c = parse_q(parts[3], line_no)?;
                saw_q = true;
                max_q = max_q.max(a).max(b).max(c);
                ops.push(Op::Ccx(a, b, c));
            }
            "SWAP" if parts.len() == 3 => {
                let a = parse_q(parts[1], line_no)?;
                let b = parse_q(parts[2], line_no)?;
                saw_q = true;
                max_q = max_q.max(a).max(b);
                ops.push(Op::Swap(a, b));
            }
            "Z" if parts.len() == 2 => {
                let q = parse_q(parts[1], line_no)?;
                saw_q = true;
                max_q = max_q.max(q);
                ops.push(Op::Z(q));
            }
            "CZ" if parts.len() == 3 => {
                let a = parse_q(parts[1], line_no)?;
                let b = parse_q(parts[2], line_no)?;
                saw_q = true;
                max_q = max_q.max(a).max(b);
                ops.push(Op::Cz(a, b));
            }
            "CCZ" if parts.len() == 4 => {
                let a = parse_q(parts[1], line_no)?;
                let b = parse_q(parts[2], line_no)?;
                let c = parse_q(parts[3], line_no)?;
                saw_q = true;
                max_q = max_q.max(a).max(b).max(c);
                ops.push(Op::Ccz(a, b, c));
            }
            "Z_POW" if parts.len() == 3 => {
                let target = parse_q(parts[1], line_no)?;
                saw_q = true;
                max_q = max_q.max(target);
                let phase_q128 = if let Some(hex) = parts[2].strip_prefix("0x") {
                    u128::from_str_radix(hex, 16)
                        .map_err(|_| format!("Line {line_no}: invalid hex phase"))?
                } else {
                    let turns = parts[2]
                        .parse::<f64>()
                        .map_err(|_| format!("Line {line_no}: invalid float phase"))?;
                    turns_to_q128(turns)
                };
                ops.push(Op::ZPow { target, phase_q128 });
            }
            "NEG" if parts.len() == 1 => ops.push(Op::Neg),
            "HMR" if parts.len() == 3 => {
                let target = parse_q(parts[1], line_no)?;
                let bit = parse_b(parts[2], line_no)?;
                saw_q = true;
                max_q = max_q.max(target);
                saw_b = true;
                max_b = max_b.max(bit);
                ops.push(Op::Hmr { target, bit });
            }
            "R" if parts.len() == 2 => {
                let q = parse_q(parts[1], line_no)?;
                saw_q = true;
                max_q = max_q.max(q);
                ops.push(Op::Reset(q));
            }
            "BIT_STORE0" if parts.len() == 2 => {
                let b = parse_b(parts[1], line_no)?;
                saw_b = true;
                max_b = max_b.max(b);
                ops.push(Op::BitStore0(b));
            }
            "BIT_STORE1" if parts.len() == 2 => {
                let b = parse_b(parts[1], line_no)?;
                saw_b = true;
                max_b = max_b.max(b);
                ops.push(Op::BitStore1(b));
            }
            "BIT_INVERT" if parts.len() == 2 => {
                let b = parse_b(parts[1], line_no)?;
                saw_b = true;
                max_b = max_b.max(b);
                ops.push(Op::BitInvert(b));
            }
            "IF" if parts.len() == 3 => {
                let bit = parse_b(parts[1], line_no)?;
                saw_b = true;
                max_b = max_b.max(bit);
                let expected = match parts[2] {
                    "1" | "true" => true,
                    "0" | "false" => false,
                    other => return Err(format!("Line {line_no}: invalid IF expected '{other}'")),
                };
                ops.push(Op::IfPush { bit, expected });
            }
            "ENDIF" if parts.len() == 1 => ops.push(Op::IfPop),
            "SCOPE_BEGIN" if parts.len() == 2 => {
                let sid = parts[1]
                    .parse::<u32>()
                    .map_err(|_| format!("Line {line_no}: invalid scope id"))?;
                ops.push(Op::ScopeBegin(sid));
            }
            "SCOPE_END" if parts.len() == 1 => ops.push(Op::ScopeEnd),
            other => {
                return Err(format!(
                    "Line {line_no}: unsupported or malformed KMX op '{other}'"
                ))
            }
        }
    }

    let circuit = Circuit {
        num_qubits: num_qubits.unwrap_or(if saw_q { max_q + 1 } else { 0 }),
        num_cbits: num_cbits.unwrap_or(if saw_b { max_b + 1 } else { 0 }),
        scope_names,
        ops,
    };
    circuit.validate()?;
    Ok(circuit)
}
