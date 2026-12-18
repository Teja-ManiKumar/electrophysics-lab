use crate::ir::{Circuit, Op};
use sha2::{Digest, Sha256};

const KMB_MAGIC: &[u8; 4] = b"KMB1";

/// Encodes a validated kickmix circuit into a compact SHA-256-sealed binary `.kmb` buffer.
pub fn to_kmb(circuit: &Circuit) -> Result<Vec<u8>, String> {
    circuit.validate()?;
    let mut buf = Vec::with_capacity(circuit.ops.len() * 10 + 64);
    buf.extend_from_slice(KMB_MAGIC);
    buf.extend_from_slice(&circuit.num_qubits.to_le_bytes());
    buf.extend_from_slice(&circuit.num_cbits.to_le_bytes());
    buf.extend_from_slice(&(circuit.scope_names.len() as u32).to_le_bytes());
    for name in &circuit.scope_names {
        let b = name.as_bytes();
        buf.extend_from_slice(&(b.len() as u32).to_le_bytes());
        buf.extend_from_slice(b);
    }
    buf.extend_from_slice(&(circuit.ops.len() as u32).to_le_bytes());
    for &op in &circuit.ops {
        match op {
            Op::X(q) => {
                buf.push(1);
                buf.extend_from_slice(&q.to_le_bytes());
            }
            Op::Cx(a, b) => {
                buf.push(2);
                buf.extend_from_slice(&a.to_le_bytes());
                buf.extend_from_slice(&b.to_le_bytes());
            }
            Op::Ccx(a, b, c) => {
                buf.push(3);
                buf.extend_from_slice(&a.to_le_bytes());
                buf.extend_from_slice(&b.to_le_bytes());
                buf.extend_from_slice(&c.to_le_bytes());
            }
            Op::Swap(a, b) => {
                buf.push(4);
                buf.extend_from_slice(&a.to_le_bytes());
                buf.extend_from_slice(&b.to_le_bytes());
            }
            Op::Z(q) => {
                buf.push(5);
                buf.extend_from_slice(&q.to_le_bytes());
            }
            Op::Cz(a, b) => {
                buf.push(6);
                buf.extend_from_slice(&a.to_le_bytes());
                buf.extend_from_slice(&b.to_le_bytes());
            }
            Op::Ccz(a, b, c) => {
                buf.push(7);
                buf.extend_from_slice(&a.to_le_bytes());
                buf.extend_from_slice(&b.to_le_bytes());
                buf.extend_from_slice(&c.to_le_bytes());
            }
            Op::ZPow { target, phase_q128 } => {
                buf.push(8);
                buf.extend_from_slice(&target.to_le_bytes());
                buf.extend_from_slice(&phase_q128.to_le_bytes());
            }
            Op::Neg => buf.push(9),
            Op::Hmr { target, bit } => {
                buf.push(10);
                buf.extend_from_slice(&target.to_le_bytes());
                buf.extend_from_slice(&bit.to_le_bytes());
            }
            Op::Reset(q) => {
                buf.push(11);
                buf.extend_from_slice(&q.to_le_bytes());
            }
            Op::BitStore0(b) => {
                buf.push(12);
                buf.extend_from_slice(&b.to_le_bytes());
            }
            Op::BitStore1(b) => {
                buf.push(13);
                buf.extend_from_slice(&b.to_le_bytes());
            }
            Op::BitInvert(b) => {
                buf.push(14);
                buf.extend_from_slice(&b.to_le_bytes());
            }
            Op::IfPush { bit, expected } => {
                buf.push(15);
                buf.extend_from_slice(&bit.to_le_bytes());
                buf.push(u8::from(expected));
            }
            Op::IfPop => buf.push(16),
            Op::ScopeBegin(sid) => {
                buf.push(17);
                buf.extend_from_slice(&sid.to_le_bytes());
            }
            Op::ScopeEnd => buf.push(18),
        }
    }
    let digest: [u8; 32] = Sha256::digest(&buf).into();
    buf.extend_from_slice(&digest);
    Ok(buf)
}

pub fn circuit_sha256(circuit: &Circuit) -> Result<[u8; 32], String> {
    let bytes = to_kmb(circuit)?;
    let n = bytes.len();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes[n - 32..]);
    Ok(out)
}

fn take<'a>(bytes: &'a [u8], pos: &mut usize, len: usize) -> Result<&'a [u8], String> {
    if *pos + len > bytes.len() {
        return Err("Unexpected EOF decoding KMB binary".to_string());
    }
    let slice = &bytes[*pos..*pos + len];
    *pos += len;
    Ok(slice)
}

fn take_u32(bytes: &[u8], pos: &mut usize) -> Result<u32, String> {
    let s = take(bytes, pos, 4)?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn take_u128(bytes: &[u8], pos: &mut usize) -> Result<u128, String> {
    let s = take(bytes, pos, 16)?;
    let mut arr = [0u8; 16];
    arr.copy_from_slice(s);
    Ok(u128::from_le_bytes(arr))
}

/// Decodes and SHA-256-verifies a `.kmb` binary buffer (fail-closed on 1-byte tamper).
pub fn from_kmb(bytes: &[u8]) -> Result<Circuit, String> {
    if bytes.len() < 4 + 32 {
        return Err("KMB buffer too short".to_string());
    }
    let payload_len = bytes.len() - 32;
    let payload = &bytes[..payload_len];
    let stored_hash = &bytes[payload_len..];
    let computed: [u8; 32] = Sha256::digest(payload).into();
    if stored_hash != computed {
        return Err("KMB SHA-256 integrity verification failed (tampered binary)".to_string());
    }

    let mut pos = 0usize;
    let magic = take(payload, &mut pos, 4)?;
    if magic != KMB_MAGIC {
        return Err("Invalid KMB magic header".to_string());
    }
    let num_qubits = take_u32(payload, &mut pos)?;
    let num_cbits = take_u32(payload, &mut pos)?;
    let scope_count = take_u32(payload, &mut pos)? as usize;
    let mut scope_names = Vec::with_capacity(scope_count);
    for _ in 0..scope_count {
        let slen = take_u32(payload, &mut pos)? as usize;
        let sbytes = take(payload, &mut pos, slen)?;
        let s = std::str::from_utf8(sbytes)
            .map_err(|_| "Invalid UTF-8 scope name in KMB".to_string())?
            .to_string();
        scope_names.push(s);
    }
    let op_count = take_u32(payload, &mut pos)? as usize;
    let mut ops = Vec::with_capacity(op_count);
    for _ in 0..op_count {
        let tag = take(payload, &mut pos, 1)?[0];
        let op = match tag {
            1 => Op::X(take_u32(payload, &mut pos)?),
            2 => Op::Cx(take_u32(payload, &mut pos)?, take_u32(payload, &mut pos)?),
            3 => Op::Ccx(
                take_u32(payload, &mut pos)?,
                take_u32(payload, &mut pos)?,
                take_u32(payload, &mut pos)?,
            ),
            4 => Op::Swap(take_u32(payload, &mut pos)?, take_u32(payload, &mut pos)?),
            5 => Op::Z(take_u32(payload, &mut pos)?),
            6 => Op::Cz(take_u32(payload, &mut pos)?, take_u32(payload, &mut pos)?),
            7 => Op::Ccz(
                take_u32(payload, &mut pos)?,
                take_u32(payload, &mut pos)?,
                take_u32(payload, &mut pos)?,
            ),
            8 => Op::ZPow {
                target: take_u32(payload, &mut pos)?,
                phase_q128: take_u128(payload, &mut pos)?,
            },
            9 => Op::Neg,
            10 => Op::Hmr {
                target: take_u32(payload, &mut pos)?,
                bit: take_u32(payload, &mut pos)?,
            },
            11 => Op::Reset(take_u32(payload, &mut pos)?),
            12 => Op::BitStore0(take_u32(payload, &mut pos)?),
            13 => Op::BitStore1(take_u32(payload, &mut pos)?),
            14 => Op::BitInvert(take_u32(payload, &mut pos)?),
            15 => {
                let bit = take_u32(payload, &mut pos)?;
                let exp_byte = take(payload, &mut pos, 1)?[0];
                Op::IfPush {
                    bit,
                    expected: exp_byte != 0,
                }
            }
            16 => Op::IfPop,
            17 => Op::ScopeBegin(take_u32(payload, &mut pos)?),
            18 => Op::ScopeEnd,
            other => return Err(format!("Unknown KMB opcode tag {other}")),
        };
        ops.push(op);
    }
    if pos != payload.len() {
        return Err("Trailing unparsed bytes in KMB payload".to_string());
    }

    let circuit = Circuit {
        num_qubits,
        num_cbits,
        scope_names,
        ops,
    };
    circuit.validate()?;
    Ok(circuit)
}
