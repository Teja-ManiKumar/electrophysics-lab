//! Zero-dependency, fail-closed Intel HEX parser for AVR Flash images (32 KB ATmega328P).

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const FLASH_BYTES: usize = 32 * 1024;
pub const FLASH_WORDS: usize = FLASH_BYTES / 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HexError {
    EmptyInput,
    MissingStartCode {
        line: usize,
    },
    MalformedLine {
        line: usize,
        reason: String,
    },
    ChecksumMismatch {
        line: usize,
        expected: u8,
        actual: u8,
    },
    AddressOutOfRange {
        line: usize,
        addr: u32,
    },
    MissingEofRecord,
}

impl std::fmt::Display for HexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HexError::EmptyInput => write!(f, "empty Intel HEX input"),
            HexError::MissingStartCode { line } => write!(f, "line {line}: missing ':' start code"),
            HexError::MalformedLine { line, reason } => write!(f, "line {line}: {reason}"),
            HexError::ChecksumMismatch {
                line,
                expected,
                actual,
            } => write!(
                f,
                "line {line}: checksum mismatch (expected 0x{expected:02X}, got 0x{actual:02X})"
            ),
            HexError::AddressOutOfRange { line, addr } => {
                write!(
                    f,
                    "line {line}: flash byte address 0x{addr:X} exceeds 32 KB"
                )
            }
            HexError::MissingEofRecord => write!(f, "missing Intel HEX EOF (:00000001FF) record"),
        }
    }
}

impl std::error::Error for HexError {}

#[derive(Debug, Clone)]
pub struct FlashImage {
    pub words: Vec<u16>,
    pub bytes_loaded: usize,
    pub sha256: String,
}

fn parse_hex_byte(s: &str, line: usize) -> Result<u8, HexError> {
    u8::from_str_radix(s, 16).map_err(|_| HexError::MalformedLine {
        line,
        reason: format!("invalid hex byte '{s}'"),
    })
}

/// Parse an Intel HEX string into a 16-bit little-endian AVR Flash image.
pub fn parse_intel_hex(input: &str) -> Result<FlashImage, HexError> {
    let mut bytes = vec![0xFFu8; FLASH_BYTES];
    let mut upper_addr: u32 = 0;
    let mut saw_eof = false;
    let mut saw_any = false;
    let mut bytes_loaded = 0usize;

    for (idx, raw_line) in input.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        saw_any = true;
        if !line.starts_with(':') {
            return Err(HexError::MissingStartCode { line: line_no });
        }
        let hex_part = &line[1..];
        if hex_part.len() < 10 || hex_part.len() % 2 != 0 {
            return Err(HexError::MalformedLine {
                line: line_no,
                reason: "invalid record length".to_string(),
            });
        }

        let mut raw = Vec::with_capacity(hex_part.len() / 2);
        for i in (0..hex_part.len()).step_by(2) {
            raw.push(parse_hex_byte(&hex_part[i..i + 2], line_no)?);
        }

        let byte_count = raw[0] as usize;
        if raw.len() != byte_count + 5 {
            return Err(HexError::MalformedLine {
                line: line_no,
                reason: format!("byte count {byte_count} does not match record payload"),
            });
        }

        let sum: u8 = raw[..raw.len() - 1]
            .iter()
            .fold(0u8, |acc, &b| acc.wrapping_add(b));
        let expected_cksum = (!sum).wrapping_add(1);
        let actual_cksum = *raw.last().unwrap();
        if expected_cksum != actual_cksum {
            return Err(HexError::ChecksumMismatch {
                line: line_no,
                expected: expected_cksum,
                actual: actual_cksum,
            });
        }

        let addr = ((raw[1] as u32) << 8) | (raw[2] as u32);
        let rec_type = raw[3];
        let data = &raw[4..4 + byte_count];

        match rec_type {
            0x00 => {
                for (i, &b) in data.iter().enumerate() {
                    let full_addr = upper_addr + addr + (i as u32);
                    if (full_addr as usize) >= FLASH_BYTES {
                        return Err(HexError::AddressOutOfRange {
                            line: line_no,
                            addr: full_addr,
                        });
                    }
                    bytes[full_addr as usize] = b;
                    bytes_loaded += 1;
                }
            }
            0x01 => {
                saw_eof = true;
                break;
            }
            0x02 => {
                if byte_count != 2 {
                    return Err(HexError::MalformedLine {
                        line: line_no,
                        reason: "type 02 record must carry 2 bytes".to_string(),
                    });
                }
                upper_addr = (((data[0] as u32) << 8) | (data[1] as u32)) << 4;
            }
            0x04 => {
                if byte_count != 2 {
                    return Err(HexError::MalformedLine {
                        line: line_no,
                        reason: "type 04 record must carry 2 bytes".to_string(),
                    });
                }
                upper_addr = (((data[0] as u32) << 8) | (data[1] as u32)) << 16;
            }
            0x03 | 0x05 => {}
            other => {
                return Err(HexError::MalformedLine {
                    line: line_no,
                    reason: format!("unsupported Intel HEX record type 0x{other:02X}"),
                });
            }
        }
    }

    if !saw_any {
        return Err(HexError::EmptyInput);
    }
    if !saw_eof {
        return Err(HexError::MissingEofRecord);
    }

    let mut words = vec![0xFFFFu16; FLASH_WORDS];
    for w in 0..FLASH_WORDS {
        words[w] = u16::from_le_bytes([bytes[2 * w], bytes[2 * w + 1]]);
    }

    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let digest = hasher.finalize();
    let mut sha256 = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut sha256, "{b:02x}");
    }

    Ok(FlashImage {
        words,
        bytes_loaded,
        sha256,
    })
}

/// Encode AVR 16-bit instruction words at `base_word_addr` into a valid Intel HEX string.
pub fn encode_words_to_intel_hex(base_word_addr: u16, words: &[u16]) -> String {
    let mut out = String::new();
    let mut raw_bytes = Vec::with_capacity(words.len() * 2);
    for &w in words {
        raw_bytes.extend_from_slice(&w.to_le_bytes());
    }
    let mut offset = 0usize;
    while offset < raw_bytes.len() {
        let chunk_len = (raw_bytes.len() - offset).min(16);
        let byte_addr = (base_word_addr as usize) * 2 + offset;
        let mut rec = Vec::with_capacity(chunk_len + 4);
        rec.push(chunk_len as u8);
        rec.push(((byte_addr >> 8) & 0xFF) as u8);
        rec.push((byte_addr & 0xFF) as u8);
        rec.push(0x00);
        rec.extend_from_slice(&raw_bytes[offset..offset + chunk_len]);
        let sum: u8 = rec.iter().fold(0u8, |a, &b| a.wrapping_add(b));
        let cksum = (!sum).wrapping_add(1);
        out.push(':');
        for b in rec {
            use std::fmt::Write;
            let _ = write!(&mut out, "{b:02X}");
        }
        use std::fmt::Write;
        let _ = writeln!(&mut out, "{cksum:02X}");
        offset += chunk_len;
    }
    out.push_str(":00000001FF\n");
    out
}
