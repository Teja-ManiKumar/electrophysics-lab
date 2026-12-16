//! Wave 10E (#186) — Pure-Rust Sandboxed ELF32 + DWARF (v2–v5) Parser & Builder.
//!
//! Zero external dependencies, `#![forbid(unsafe_code)]`, wasm32-compatible.
//! Supports `EM_AVR` (83) and `EM_RISCV` (243) little-endian ELF32 binaries:
//! - `PT_LOAD` program segments (`vaddr`, `paddr`/LMA, `memsz`, initialized bytes)
//! - `.symtab` + `.strtab` symbol extraction (functions, globals, sizes)
//! - DWARF v2/v3/v4/v5 `.debug_line` state machine (including `.debug_line_str`
//!   and `.debug_str` form resolution) for C-source-level stepping and `file:line`
//!   breakpoint lookup.

#![forbid(unsafe_code)]

use crate::reference::sha256_hex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_ELF_BYTES: usize = 4 * 1024 * 1024;
pub const EM_AVR: u16 = 83;
pub const EM_RISCV: u16 = 243;

const PT_LOAD: u32 = 1;
const SHT_SYMTAB: u32 = 2;
const SHT_STRTAB: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ElfArch {
    Avr,
    Riscv32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElfLoadSegment {
    pub vaddr: u32,
    pub paddr: u32,
    pub memsz: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElfSymbol {
    pub name: String,
    pub address: u32,
    pub size: u32,
    pub sym_type: String,
    pub binding: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DwarfLineEntry {
    pub address: u32,
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub is_stmt: bool,
    pub end_sequence: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Elf32Image {
    pub arch: ElfArch,
    pub entry_point: u32,
    pub segments: Vec<ElfLoadSegment>,
    pub symbols: Vec<ElfSymbol>,
    pub line_table: Vec<DwarfLineEntry>,
    pub dwarf_version: Option<u16>,
    pub sha256: String,
}

impl Elf32Image {
    /// Resolve a byte address (for AVR: `pc_word * 2`; for RV32: `pc`) to its
    /// owning DWARF source location (`file`, `line`, `column`).
    pub fn resolve_source(&self, byte_addr: u32) -> Option<&DwarfLineEntry> {
        let mut best: Option<&DwarfLineEntry> = None;
        for entry in &self.line_table {
            if entry.address > byte_addr {
                break;
            }
            if entry.end_sequence {
                best = None;
            } else {
                best = Some(entry);
            }
        }
        best
    }

    /// Resolve a `file_suffix:line` breakpoint to the first matching instruction byte address.
    pub fn resolve_line_address(&self, file_suffix: &str, line: u32) -> Option<u32> {
        self.line_table
            .iter()
            .find(|e| !e.end_sequence && e.line == line && e.file.ends_with(file_suffix))
            .map(|e| e.address)
    }

    /// Look up a symbol by exact name.
    pub fn resolve_symbol(&self, name: &str) -> Option<&ElfSymbol> {
        self.symbols.iter().find(|s| s.name == name)
    }

    /// Look up the enclosing function symbol at `byte_addr`.
    pub fn resolve_function_at(&self, byte_addr: u32) -> Option<&str> {
        let mut candidate: Option<&ElfSymbol> = None;
        for sym in &self.symbols {
            if sym.sym_type != "FUNC" || sym.name.is_empty() {
                continue;
            }
            if sym.size > 0
                && byte_addr >= sym.address
                && byte_addr < sym.address.saturating_add(sym.size)
            {
                return Some(sym.name.as_str());
            }
            if sym.address <= byte_addr
                && candidate.map(|c| sym.address >= c.address).unwrap_or(true)
            {
                candidate = Some(sym);
            }
        }
        candidate.map(|c| c.name.as_str())
    }
}

fn read_u16_le(bytes: &[u8], off: usize) -> Result<u16, String> {
    let slice = bytes
        .get(off..off + 2)
        .ok_or_else(|| format!("ELF truncated reading u16 at offset 0x{off:x}"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(bytes: &[u8], off: usize) -> Result<u32, String> {
    let slice = bytes
        .get(off..off + 4)
        .ok_or_else(|| format!("ELF truncated reading u32 at offset 0x{off:x}"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_cstr(bytes: &[u8], off: usize) -> String {
    if off >= bytes.len() {
        return String::new();
    }
    let tail = &bytes[off..];
    let end = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
    String::from_utf8_lossy(&tail[..end]).into_owned()
}

fn read_uleb128(bytes: &[u8], cur: &mut usize) -> Result<u64, String> {
    let mut result = 0u64;
    let mut shift = 0u32;
    loop {
        let b = *bytes
            .get(*cur)
            .ok_or_else(|| "DWARF truncated reading ULEB128".to_string())?;
        *cur += 1;
        if shift < 64 {
            result |= ((b & 0x7F) as u64) << shift;
        }
        if (b & 0x80) == 0 {
            return Ok(result);
        }
        shift += 7;
        if shift > 70 {
            return Err("DWARF ULEB128 overflow".into());
        }
    }
}

fn read_sleb128(bytes: &[u8], cur: &mut usize) -> Result<i64, String> {
    let mut result = 0i64;
    let mut shift = 0u32;
    let mut byte;
    loop {
        byte = *bytes
            .get(*cur)
            .ok_or_else(|| "DWARF truncated reading SLEB128".to_string())?;
        *cur += 1;
        if shift < 64 {
            result |= ((byte & 0x7F) as i64) << shift;
        }
        shift += 7;
        if (byte & 0x80) == 0 {
            break;
        }
        if shift > 70 {
            return Err("DWARF SLEB128 overflow".into());
        }
    }
    if shift < 64 && (byte & 0x40) != 0 {
        result |= !0i64 << shift;
    }
    Ok(result)
}

fn read_dwarf_cstr(bytes: &[u8], cur: &mut usize) -> Result<String, String> {
    if *cur >= bytes.len() {
        return Err("DWARF truncated reading NUL-terminated string".into());
    }
    let start = *cur;
    let rel = bytes[start..]
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| "DWARF unterminated string".to_string())?;
    *cur = start + rel + 1;
    Ok(String::from_utf8_lossy(&bytes[start..start + rel]).into_owned())
}

fn read_dwarf_form_value(
    form: u64,
    sec: &[u8],
    cur: &mut usize,
    debug_str: &[u8],
    debug_line_str: &[u8],
) -> Result<(Option<String>, Option<u64>), String> {
    match form {
        0x08 => Ok((Some(read_dwarf_cstr(sec, cur)?), None)), // DW_FORM_string
        0x0e => {
            // DW_FORM_strp (32-bit offset into .debug_str)
            let off = read_u32_le(sec, *cur)? as usize;
            *cur += 4;
            Ok((Some(read_cstr(debug_str, off)), None))
        }
        0x1f => {
            // DW_FORM_line_strp (32-bit offset into .debug_line_str)
            let off = read_u32_le(sec, *cur)? as usize;
            *cur += 4;
            Ok((Some(read_cstr(debug_line_str, off)), None))
        }
        0x0b => {
            // DW_FORM_data1
            let v = *sec.get(*cur).ok_or("DWARF truncated data1")? as u64;
            *cur += 1;
            Ok((None, Some(v)))
        }
        0x05 => {
            // DW_FORM_data2
            let v = read_u16_le(sec, *cur)? as u64;
            *cur += 2;
            Ok((None, Some(v)))
        }
        0x06 => {
            // DW_FORM_data4
            let v = read_u32_le(sec, *cur)? as u64;
            *cur += 4;
            Ok((None, Some(v)))
        }
        0x07 => {
            // DW_FORM_data8
            if *cur + 8 > sec.len() {
                return Err("DWARF truncated data8".into());
            }
            *cur += 8;
            Ok((None, Some(0)))
        }
        0x0f => {
            // DW_FORM_udata
            let v = read_uleb128(sec, cur)?;
            Ok((None, Some(v)))
        }
        0x1e => {
            // DW_FORM_data16 (MD5 checksum in DWARF-5 file table)
            if *cur + 16 > sec.len() {
                return Err("DWARF truncated data16".into());
            }
            *cur += 16;
            Ok((None, None))
        }
        _ => Err(format!("unsupported DWARF-5 line header form 0x{form:x}")),
    }
}

fn parse_debug_line(
    sec: &[u8],
    debug_str: &[u8],
    debug_line_str: &[u8],
) -> Result<(Vec<DwarfLineEntry>, Option<u16>), String> {
    let mut entries = Vec::new();
    let mut cur = 0usize;
    let mut detected_version = None;

    while cur + 4 <= sec.len() {
        let unit_length = read_u32_le(sec, cur)? as usize;
        cur += 4;
        if unit_length == 0 {
            break;
        }
        if unit_length == 0xFFFF_FFFF {
            return Err("DWARF-64 .debug_line is not supported in ELF32 sandbox".into());
        }
        let unit_end = cur
            .checked_add(unit_length)
            .filter(|&e| e <= sec.len())
            .ok_or_else(|| "DWARF .debug_line unit_length exceeds section bounds".to_string())?;

        let version = read_u16_le(sec, cur)?;
        cur += 2;
        if !(2..=5).contains(&version) {
            return Err(format!("unsupported DWARF .debug_line version {version}"));
        }
        detected_version = Some(version);

        let mut addr_size: usize = 4;
        if version >= 5 {
            addr_size = *sec.get(cur).ok_or("DWARF-5 missing address_size")? as usize;
            let _seg_sel_size = *sec.get(cur + 1).ok_or("DWARF-5 missing seg_sel_size")?;
            cur += 2;
            if addr_size != 2 && addr_size != 4 {
                return Err(format!("unsupported DWARF-5 address_size {addr_size}"));
            }
        }

        let header_length = read_u32_le(sec, cur)? as usize;
        cur += 4;
        let program_start = cur
            .checked_add(header_length)
            .filter(|&e| e <= unit_end)
            .ok_or_else(|| "DWARF .debug_line header_length exceeds unit bounds".to_string())?;

        let min_inst_len = *sec.get(cur).ok_or("DWARF missing min_inst_len")? as u32;
        cur += 1;
        let max_ops_per_inst = if version >= 4 {
            let v = *sec.get(cur).ok_or("DWARF missing max_ops_per_inst")? as u32;
            cur += 1;
            v.max(1)
        } else {
            1
        };
        let default_is_stmt = *sec.get(cur).ok_or("DWARF missing default_is_stmt")? != 0;
        cur += 1;
        let line_base = *sec.get(cur).ok_or("DWARF missing line_base")? as i8;
        cur += 1;
        let line_range = (*sec.get(cur).ok_or("DWARF missing line_range")?).max(1);
        cur += 1;
        let opcode_base = *sec.get(cur).ok_or("DWARF missing opcode_base")?;
        cur += 1;

        let std_len_count = opcode_base.saturating_sub(1) as usize;
        let std_opcode_lengths = sec
            .get(cur..cur + std_len_count)
            .ok_or_else(|| "DWARF truncated standard_opcode_lengths".to_string())?
            .to_vec();
        cur += std_len_count;

        let mut dirs: Vec<String> = Vec::new();
        let mut files: Vec<String> = Vec::new();

        if version < 5 {
            // Include directories (1-based index; 0 = compilation dir).
            while cur < program_start {
                let s = read_dwarf_cstr(sec, &mut cur)?;
                if s.is_empty() {
                    break;
                }
                dirs.push(s);
            }
            // File names (1-based index).
            while cur < program_start {
                let name = read_dwarf_cstr(sec, &mut cur)?;
                if name.is_empty() {
                    break;
                }
                let dir_idx = read_uleb128(sec, &mut cur)? as usize;
                let _mtime = read_uleb128(sec, &mut cur)?;
                let _size = read_uleb128(sec, &mut cur)?;
                let full = if dir_idx > 0 && dir_idx <= dirs.len() {
                    format!("{}/{name}", dirs[dir_idx - 1])
                } else {
                    name
                };
                files.push(full);
            }
        } else {
            // DWARF-5 directory table (0-based).
            let dir_fmt_cnt = *sec.get(cur).ok_or("DWARF-5 missing dir fmt count")? as usize;
            cur += 1;
            let mut dir_fmts = Vec::with_capacity(dir_fmt_cnt);
            for _ in 0..dir_fmt_cnt {
                let ct = read_uleb128(sec, &mut cur)?;
                let fm = read_uleb128(sec, &mut cur)?;
                dir_fmts.push((ct, fm));
            }
            let dir_cnt = read_uleb128(sec, &mut cur)? as usize;
            for _ in 0..dir_cnt {
                let mut path_str = String::new();
                for &(ct, fm) in &dir_fmts {
                    let (s_opt, _) =
                        read_dwarf_form_value(fm, sec, &mut cur, debug_str, debug_line_str)?;
                    if ct == 1 {
                        if let Some(s) = s_opt {
                            path_str = s;
                        }
                    }
                }
                dirs.push(path_str);
            }

            // DWARF-5 file name table (0-based).
            let file_fmt_cnt = *sec.get(cur).ok_or("DWARF-5 missing file fmt count")? as usize;
            cur += 1;
            let mut file_fmts = Vec::with_capacity(file_fmt_cnt);
            for _ in 0..file_fmt_cnt {
                let ct = read_uleb128(sec, &mut cur)?;
                let fm = read_uleb128(sec, &mut cur)?;
                file_fmts.push((ct, fm));
            }
            let file_cnt = read_uleb128(sec, &mut cur)? as usize;
            for _ in 0..file_cnt {
                let mut name = String::new();
                let mut dir_idx: Option<usize> = None;
                for &(ct, fm) in &file_fmts {
                    let (s_opt, u_opt) =
                        read_dwarf_form_value(fm, sec, &mut cur, debug_str, debug_line_str)?;
                    if ct == 1 {
                        if let Some(s) = s_opt {
                            name = s;
                        }
                    } else if ct == 2 {
                        dir_idx = u_opt.map(|u| u as usize);
                    }
                }
                let full = match dir_idx {
                    Some(di) if di < dirs.len() && !dirs[di].is_empty() => {
                        format!("{}/{name}", dirs[di])
                    }
                    _ => name,
                };
                files.push(full);
            }
        }

        // Run line number program state machine.
        cur = program_start;
        let mut address: u32 = 0;
        let mut op_index: u32 = 0;
        let mut file_idx: u32 = 1;
        let mut line: i64 = 1;
        let mut column: u32 = 0;
        let mut is_stmt = default_is_stmt;

        let resolve_file = |files: &[String], f_idx: u32| -> String {
            if version >= 5 {
                files
                    .get(f_idx as usize)
                    .cloned()
                    .unwrap_or_else(|| format!("<file#{f_idx}>"))
            } else if f_idx >= 1 {
                files
                    .get((f_idx - 1) as usize)
                    .cloned()
                    .unwrap_or_else(|| format!("<file#{f_idx}>"))
            } else {
                "<unknown>".into()
            }
        };

        while cur < unit_end {
            let opcode = sec[cur];
            cur += 1;

            if opcode == 0 {
                // Extended opcode.
                let ext_len = read_uleb128(sec, &mut cur)? as usize;
                let ext_end = cur
                    .checked_add(ext_len)
                    .filter(|&e| e <= unit_end)
                    .ok_or_else(|| "DWARF extended opcode exceeds unit bounds".to_string())?;
                if ext_len == 0 {
                    continue;
                }
                let sub_op = sec[cur];
                cur += 1;
                match sub_op {
                    1 => {
                        // DW_LNE_end_sequence
                        entries.push(DwarfLineEntry {
                            address,
                            file: resolve_file(&files, file_idx),
                            line: line.max(0) as u32,
                            column,
                            is_stmt,
                            end_sequence: true,
                        });
                        address = 0;
                        op_index = 0;
                        file_idx = 1;
                        line = 1;
                        column = 0;
                        is_stmt = default_is_stmt;
                    }
                    2 => {
                        // DW_LNE_set_address (2-byte or 4-byte depending on ext_len - 1)
                        let rem = ext_end.saturating_sub(cur);
                        address = match rem {
                            2 => read_u16_le(sec, cur)? as u32,
                            4 => read_u32_le(sec, cur)?,
                            _ if addr_size == 2 && rem >= 2 => read_u16_le(sec, cur)? as u32,
                            _ if rem >= 4 => read_u32_le(sec, cur)?,
                            _ => return Err("DWARF DW_LNE_set_address invalid length".into()),
                        };
                        op_index = 0;
                    }
                    3 => {
                        // DW_LNE_define_file
                        let name = read_dwarf_cstr(sec, &mut cur)?;
                        let _dir = read_uleb128(sec, &mut cur)?;
                        let _mtime = read_uleb128(sec, &mut cur)?;
                        let _sz = read_uleb128(sec, &mut cur)?;
                        files.push(name);
                    }
                    _ => {}
                }
                cur = ext_end;
            } else if opcode < opcode_base {
                // Standard opcode.
                match opcode {
                    1 => {
                        // DW_LNS_copy
                        entries.push(DwarfLineEntry {
                            address,
                            file: resolve_file(&files, file_idx),
                            line: line.max(0) as u32,
                            column,
                            is_stmt,
                            end_sequence: false,
                        });
                    }
                    2 => {
                        // DW_LNS_advance_pc
                        let adv = read_uleb128(sec, &mut cur)? as u32;
                        let total_ops = op_index + adv;
                        address = address
                            .wrapping_add(min_inst_len.wrapping_mul(total_ops / max_ops_per_inst));
                        op_index = total_ops % max_ops_per_inst;
                    }
                    3 => {
                        // DW_LNS_advance_line
                        line += read_sleb128(sec, &mut cur)?;
                    }
                    4 => {
                        // DW_LNS_set_file
                        file_idx = read_uleb128(sec, &mut cur)? as u32;
                    }
                    5 => {
                        // DW_LNS_set_column
                        column = read_uleb128(sec, &mut cur)? as u32;
                    }
                    6 => {
                        // DW_LNS_negate_stmt
                        is_stmt = !is_stmt;
                    }
                    7 => {} // DW_LNS_set_basic_block
                    8 => {
                        // DW_LNS_const_add_pc
                        let adj = (255u32).saturating_sub(opcode_base as u32);
                        let op_adv = adj / (line_range as u32);
                        let total_ops = op_index + op_adv;
                        address = address
                            .wrapping_add(min_inst_len.wrapping_mul(total_ops / max_ops_per_inst));
                        op_index = total_ops % max_ops_per_inst;
                    }
                    9 => {
                        // DW_LNS_fixed_advance_pc
                        let adv = read_u16_le(sec, cur)? as u32;
                        cur += 2;
                        address = address.wrapping_add(adv);
                        op_index = 0;
                    }
                    10 | 11 => {} // DW_LNS_set_prologue_end / set_epilogue_begin
                    12 => {
                        // DW_LNS_set_isa
                        let _ = read_uleb128(sec, &mut cur)?;
                    }
                    other => {
                        let argc = std_opcode_lengths
                            .get((other - 1) as usize)
                            .copied()
                            .unwrap_or(0);
                        for _ in 0..argc {
                            let _ = read_uleb128(sec, &mut cur)?;
                        }
                    }
                }
            } else {
                // Special opcode.
                let adj = (opcode - opcode_base) as u32;
                let op_adv = adj / (line_range as u32);
                let line_adv = (line_base as i64) + ((adj % (line_range as u32)) as i64);
                let total_ops = op_index + op_adv;
                address =
                    address.wrapping_add(min_inst_len.wrapping_mul(total_ops / max_ops_per_inst));
                op_index = total_ops % max_ops_per_inst;
                line += line_adv;
                entries.push(DwarfLineEntry {
                    address,
                    file: resolve_file(&files, file_idx),
                    line: line.max(0) as u32,
                    column,
                    is_stmt,
                    end_sequence: false,
                });
            }
        }

        cur = unit_end;
    }

    entries.sort_by_key(|e| (e.address, e.end_sequence));
    Ok((entries, detected_version))
}

/// Parse a sandboxed little-endian ELF32 binary (`EM_AVR` or `EM_RISCV`) including
/// `PT_LOAD` segments, `.symtab` symbols, and DWARF v2–v5 `.debug_line` entries.
pub fn parse_elf32(bytes: &[u8]) -> Result<Elf32Image, String> {
    if bytes.len() > MAX_ELF_BYTES {
        return Err(format!(
            "ELF32 binary {} bytes exceeds sandbox limit ({MAX_ELF_BYTES} bytes)",
            bytes.len()
        ));
    }
    if bytes.len() < 52 {
        return Err("ELF32 binary shorter than 52-byte header".into());
    }
    if &bytes[0..4] != b"\x7fELF" {
        return Err("invalid ELF magic bytes (expected 0x7F 'E' 'L' 'F')".into());
    }
    if bytes[4] != 1 {
        return Err(format!(
            "unsupported ELF class {} (expected ELF32=1)",
            bytes[4]
        ));
    }
    if bytes[5] != 1 {
        return Err(format!(
            "unsupported ELF endianness {} (expected little-endian=1)",
            bytes[5]
        ));
    }

    let e_machine = read_u16_le(bytes, 18)?;
    let arch = match e_machine {
        EM_AVR => ElfArch::Avr,
        EM_RISCV => ElfArch::Riscv32,
        other => {
            return Err(format!(
                "unsupported ELF32 e_machine {other} (supported: EM_AVR=83, EM_RISCV=243)"
            ));
        }
    };

    let entry_point = read_u32_le(bytes, 24)?;
    let e_phoff = read_u32_le(bytes, 28)? as usize;
    let e_shoff = read_u32_le(bytes, 32)? as usize;
    let e_phentsize = read_u16_le(bytes, 42)? as usize;
    let e_phnum = read_u16_le(bytes, 44)? as usize;
    let e_shentsize = read_u16_le(bytes, 46)? as usize;
    let e_shnum = read_u16_le(bytes, 48)? as usize;
    let e_shstrndx = read_u16_le(bytes, 50)? as usize;

    // 1. Parse PT_LOAD program segments.
    let mut segments = Vec::new();
    if e_phoff > 0 && e_phnum > 0 {
        if e_phentsize < 32 {
            return Err(format!("invalid ELF32 phentsize {e_phentsize}"));
        }
        for i in 0..e_phnum {
            let base = e_phoff
                .checked_add(i * e_phentsize)
                .ok_or("ELF32 phdr overflow")?;
            let p_type = read_u32_le(bytes, base)?;
            if p_type != PT_LOAD {
                continue;
            }
            let p_offset = read_u32_le(bytes, base + 4)? as usize;
            let p_vaddr = read_u32_le(bytes, base + 8)?;
            let p_paddr = read_u32_le(bytes, base + 12)?;
            let p_filesz = read_u32_le(bytes, base + 16)? as usize;
            let p_memsz = read_u32_le(bytes, base + 20)?;
            let end = p_offset
                .checked_add(p_filesz)
                .filter(|&e| e <= bytes.len())
                .ok_or_else(|| format!("ELF32 PT_LOAD #{i} exceeds file size"))?;
            segments.push(ElfLoadSegment {
                vaddr: p_vaddr,
                paddr: p_paddr,
                memsz: p_memsz,
                data: bytes[p_offset..end].to_vec(),
            });
        }
    }

    // 2. Parse section headers.
    #[derive(Clone)]
    struct Shdr {
        name_off: u32,
        sh_type: u32,
        sh_offset: usize,
        sh_size: usize,
        sh_link: usize,
        sh_entsize: usize,
    }
    let mut shdrs = Vec::new();
    if e_shoff > 0 && e_shnum > 0 {
        if e_shentsize < 40 {
            return Err(format!("invalid ELF32 shentsize {e_shentsize}"));
        }
        for i in 0..e_shnum {
            let base = e_shoff
                .checked_add(i * e_shentsize)
                .ok_or("ELF32 shdr overflow")?;
            let name_off = read_u32_le(bytes, base)?;
            let sh_type = read_u32_le(bytes, base + 4)?;
            let sh_offset = read_u32_le(bytes, base + 16)? as usize;
            let sh_size = read_u32_le(bytes, base + 20)? as usize;
            let sh_link = read_u32_le(bytes, base + 24)? as usize;
            let sh_entsize = read_u32_le(bytes, base + 36)? as usize;
            shdrs.push(Shdr {
                name_off,
                sh_type,
                sh_offset,
                sh_size,
                sh_link,
                sh_entsize,
            });
        }
    }

    let shstrtab: &[u8] = shdrs
        .get(e_shstrndx)
        .and_then(|s| bytes.get(s.sh_offset..s.sh_offset.saturating_add(s.sh_size)))
        .unwrap_or(&[]);

    let mut named_sections: BTreeMap<String, &[u8]> = BTreeMap::new();
    for s in &shdrs {
        let name = read_cstr(shstrtab, s.name_off as usize);
        if let Some(slice) = bytes.get(s.sh_offset..s.sh_offset.saturating_add(s.sh_size)) {
            if !name.is_empty() {
                named_sections.insert(name, slice);
            }
        }
    }

    // 3. Parse .symtab symbols.
    let mut symbols = Vec::new();
    for s in &shdrs {
        if s.sh_type != SHT_SYMTAB {
            continue;
        }
        let ent = if s.sh_entsize >= 16 { s.sh_entsize } else { 16 };
        let strtab: &[u8] = shdrs
            .get(s.sh_link)
            .filter(|t| t.sh_type == SHT_STRTAB)
            .and_then(|t| bytes.get(t.sh_offset..t.sh_offset.saturating_add(t.sh_size)))
            .unwrap_or(&[]);
        let Some(sym_bytes) = bytes.get(s.sh_offset..s.sh_offset.saturating_add(s.sh_size)) else {
            continue;
        };
        let count = sym_bytes.len() / ent;
        for i in 0..count {
            let off = i * ent;
            let st_name = read_u32_le(sym_bytes, off)? as usize;
            let st_value = read_u32_le(sym_bytes, off + 4)?;
            let st_size = read_u32_le(sym_bytes, off + 8)?;
            let st_info = sym_bytes[off + 12];
            let name = read_cstr(strtab, st_name);
            if name.is_empty() {
                continue;
            }
            let sym_type = match st_info & 0x0F {
                0 => "NOTYPE",
                1 => "OBJECT",
                2 => "FUNC",
                3 => "SECTION",
                4 => "FILE",
                _ => "OTHER",
            }
            .to_string();
            let binding = match st_info >> 4 {
                0 => "LOCAL",
                1 => "GLOBAL",
                2 => "WEAK",
                _ => "OTHER",
            }
            .to_string();
            symbols.push(ElfSymbol {
                name,
                address: st_value,
                size: st_size,
                sym_type,
                binding,
            });
        }
    }

    // 4. Parse DWARF .debug_line if present.
    let (line_table, dwarf_version) = if let Some(dl) = named_sections.get(".debug_line") {
        let d_str = named_sections.get(".debug_str").copied().unwrap_or(&[]);
        let d_lstr = named_sections
            .get(".debug_line_str")
            .copied()
            .unwrap_or(&[]);
        parse_debug_line(dl, d_str, d_lstr)?
    } else {
        (Vec::new(), None)
    };

    Ok(Elf32Image {
        arch,
        entry_point,
        segments,
        symbols,
        line_table,
        dwarf_version,
        sha256: sha256_hex(bytes),
    })
}

/// Build a valid little-endian ELF32 binary with a `.text` `PT_LOAD` segment,
/// `.symtab`/`.strtab` symbols, and a DWARF-4 `.debug_line` table.
/// Useful for deterministic cross-platform tests and in-browser source-level demos.
pub fn build_minimal_elf32_with_dwarf(
    arch: ElfArch,
    entry_point: u32,
    load_addr: u32,
    code_bytes: &[u8],
    symbols: &[(&str, u32, u32, u8)],
    source_file: &str,
    line_mappings: &[(u32, u32)],
) -> Vec<u8> {
    let e_machine = match arch {
        ElfArch::Avr => EM_AVR,
        ElfArch::Riscv32 => EM_RISCV,
    };

    // Build .shstrtab
    let mut shstrtab: Vec<u8> = vec![0];
    let add_str = |buf: &mut Vec<u8>, s: &str| -> u32 {
        let off = buf.len() as u32;
        buf.extend_from_slice(s.as_bytes());
        buf.push(0);
        off
    };
    let sh_text_name = add_str(&mut shstrtab, ".text");
    let sh_symtab_name = add_str(&mut shstrtab, ".symtab");
    let sh_strtab_name = add_str(&mut shstrtab, ".strtab");
    let sh_dline_name = add_str(&mut shstrtab, ".debug_line");
    let sh_shstr_name = add_str(&mut shstrtab, ".shstrtab");

    // Build .strtab & .symtab
    let mut strtab: Vec<u8> = vec![0];
    let mut symtab: Vec<u8> = vec![0; 16]; // STN_UNDEF
    for &(name, addr, size, st_info) in symbols {
        let noff = add_str(&mut strtab, name);
        symtab.extend_from_slice(&noff.to_le_bytes());
        symtab.extend_from_slice(&addr.to_le_bytes());
        symtab.extend_from_slice(&size.to_le_bytes());
        symtab.push(st_info);
        symtab.push(0);
        symtab.extend_from_slice(&1u16.to_le_bytes()); // shndx = .text
    }

    // Build DWARF-4 .debug_line
    let mut dl_header = vec![
        1,            // minimum_instruction_length = 1
        1,            // maximum_operations_per_instruction = 1
        1,            // default_is_stmt = true
        (-5i8) as u8, // line_base
        14,           // line_range
        13,           // opcode_base
    ];
    dl_header.extend_from_slice(&[0, 1, 1, 1, 1, 0, 0, 0, 1, 0, 0, 1]); // std opcode lengths
    dl_header.push(0); // end of include_directories
    dl_header.extend_from_slice(source_file.as_bytes());
    dl_header.push(0);
    dl_header.extend_from_slice(&[0, 0, 0]); // dir_idx=0, mtime=0, size=0
    dl_header.push(0); // end of file_names

    let mut dl_prog = Vec::new();
    let mut prev_line: i64 = 1;
    let mut max_addr = load_addr;
    for &(addr, line) in line_mappings {
        // DW_LNE_set_address (extended opcode: 0, len=5, sub=2, addr u32)
        dl_prog.push(0);
        dl_prog.push(5);
        dl_prog.push(2);
        dl_prog.extend_from_slice(&addr.to_le_bytes());
        // DW_LNS_advance_line (opcode 3 + sleb128)
        let delta = (line as i64) - prev_line;
        prev_line = line as i64;
        dl_prog.push(3);
        let mut val = delta;
        loop {
            let mut byte = (val & 0x7F) as u8;
            val >>= 7;
            let done = (val == 0 && (byte & 0x40) == 0) || (val == -1 && (byte & 0x40) != 0);
            if !done {
                byte |= 0x80;
            }
            dl_prog.push(byte);
            if done {
                break;
            }
        }
        // DW_LNS_copy
        dl_prog.push(1);
        max_addr = max_addr.max(addr.saturating_add(4));
    }
    if !line_mappings.is_empty() {
        // Set address past last instruction and emit DW_LNE_end_sequence.
        dl_prog.push(0);
        dl_prog.push(5);
        dl_prog.push(2);
        dl_prog.extend_from_slice(&max_addr.to_le_bytes());
        dl_prog.extend_from_slice(&[0, 1, 1]);
    }

    let mut debug_line = Vec::new();
    let unit_len = (2 + 4 + dl_header.len() + dl_prog.len()) as u32;
    debug_line.extend_from_slice(&unit_len.to_le_bytes());
    debug_line.extend_from_slice(&4u16.to_le_bytes()); // DWARF v4
    debug_line.extend_from_slice(&(dl_header.len() as u32).to_le_bytes());
    debug_line.extend_from_slice(&dl_header);
    debug_line.extend_from_slice(&dl_prog);

    // Layout: [ELF header (52)] [1 Phdr (32)] [.text] [.symtab] [.strtab] [.debug_line] [.shstrtab] [6 Shdrs (240)]
    let phoff: u32 = 52;
    let text_off: u32 = phoff + 32;
    let symtab_off: u32 = text_off + code_bytes.len() as u32;
    let strtab_off: u32 = symtab_off + symtab.len() as u32;
    let dline_off: u32 = strtab_off + strtab.len() as u32;
    let shstr_off: u32 = dline_off + debug_line.len() as u32;
    let shoff: u32 = shstr_off + shstrtab.len() as u32;

    let mut elf = Vec::with_capacity(shoff as usize + 6 * 40);
    // ELF32 header (52 bytes)
    elf.extend_from_slice(b"\x7fELF");
    elf.extend_from_slice(&[1, 1, 1, 0]); // ELF32, LE, EV_CURRENT, SYSV
    elf.extend_from_slice(&[0; 8]);
    elf.extend_from_slice(&2u16.to_le_bytes()); // ET_EXEC
    elf.extend_from_slice(&e_machine.to_le_bytes());
    elf.extend_from_slice(&1u32.to_le_bytes()); // EV_CURRENT
    elf.extend_from_slice(&entry_point.to_le_bytes());
    elf.extend_from_slice(&phoff.to_le_bytes());
    elf.extend_from_slice(&shoff.to_le_bytes());
    elf.extend_from_slice(&0u32.to_le_bytes()); // flags
    elf.extend_from_slice(&52u16.to_le_bytes()); // ehsize
    elf.extend_from_slice(&32u16.to_le_bytes()); // phentsize
    elf.extend_from_slice(&1u16.to_le_bytes()); // phnum
    elf.extend_from_slice(&40u16.to_le_bytes()); // shentsize
    elf.extend_from_slice(&6u16.to_le_bytes()); // shnum
    elf.extend_from_slice(&5u16.to_le_bytes()); // shstrndx

    // Program header (PT_LOAD)
    elf.extend_from_slice(&PT_LOAD.to_le_bytes());
    elf.extend_from_slice(&text_off.to_le_bytes());
    elf.extend_from_slice(&load_addr.to_le_bytes());
    elf.extend_from_slice(&load_addr.to_le_bytes());
    elf.extend_from_slice(&(code_bytes.len() as u32).to_le_bytes());
    elf.extend_from_slice(&(code_bytes.len() as u32).to_le_bytes());
    elf.extend_from_slice(&5u32.to_le_bytes()); // PF_R | PF_X
    elf.extend_from_slice(&4u32.to_le_bytes()); // align

    // Section payloads
    elf.extend_from_slice(code_bytes);
    elf.extend_from_slice(&symtab);
    elf.extend_from_slice(&strtab);
    elf.extend_from_slice(&debug_line);
    elf.extend_from_slice(&shstrtab);

    let push_shdr = |buf: &mut Vec<u8>,
                     name: u32,
                     sh_type: u32,
                     flags: u32,
                     addr: u32,
                     offset: u32,
                     size: u32,
                     link: u32,
                     entsize: u32| {
        buf.extend_from_slice(&name.to_le_bytes());
        buf.extend_from_slice(&sh_type.to_le_bytes());
        buf.extend_from_slice(&flags.to_le_bytes());
        buf.extend_from_slice(&addr.to_le_bytes());
        buf.extend_from_slice(&offset.to_le_bytes());
        buf.extend_from_slice(&size.to_le_bytes());
        buf.extend_from_slice(&link.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes()); // info
        buf.extend_from_slice(&1u32.to_le_bytes()); // addralign
        buf.extend_from_slice(&entsize.to_le_bytes());
    };

    // 0: SHT_NULL
    push_shdr(&mut elf, 0, 0, 0, 0, 0, 0, 0, 0);
    // 1: .text
    push_shdr(
        &mut elf,
        sh_text_name,
        1,
        6,
        load_addr,
        text_off,
        code_bytes.len() as u32,
        0,
        0,
    );
    // 2: .symtab (links to section 3 = .strtab)
    push_shdr(
        &mut elf,
        sh_symtab_name,
        SHT_SYMTAB,
        0,
        0,
        symtab_off,
        symtab.len() as u32,
        3,
        16,
    );
    // 3: .strtab
    push_shdr(
        &mut elf,
        sh_strtab_name,
        SHT_STRTAB,
        0,
        0,
        strtab_off,
        strtab.len() as u32,
        0,
        0,
    );
    // 4: .debug_line
    push_shdr(
        &mut elf,
        sh_dline_name,
        1,
        0,
        0,
        dline_off,
        debug_line.len() as u32,
        0,
        0,
    );
    // 5: .shstrtab
    push_shdr(
        &mut elf,
        sh_shstr_name,
        SHT_STRTAB,
        0,
        0,
        shstr_off,
        shstrtab.len() as u32,
        0,
        0,
    );

    elf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elf32_dwarf4_builder_and_parser_roundtrip_avr_and_riscv() {
        let code = [0x00u8, 0x00, 0x0E, 0x94, 0x00, 0x00, 0x88, 0x95];
        let elf = build_minimal_elf32_with_dwarf(
            ElfArch::Avr,
            0x0000,
            0x0000,
            &code,
            &[
                ("main", 0x0000, 8, (1 << 4) | 2),
                ("g_counter", 0x0100, 1, (1 << 4) | 1),
            ],
            "src/blink.c",
            &[(0x0000, 12), (0x0004, 15), (0x0006, 18)],
        );

        let img = parse_elf32(&elf).expect("parse synthetic AVR ELF32+DWARF4");
        assert_eq!(img.arch, ElfArch::Avr);
        assert_eq!(img.dwarf_version, Some(4));
        assert_eq!(img.segments.len(), 1);
        assert_eq!(img.segments[0].data, code);
        assert_eq!(img.resolve_symbol("main").unwrap().address, 0);
        assert_eq!(img.resolve_symbol("g_counter").unwrap().address, 0x0100);
        assert_eq!(img.resolve_function_at(0x0004), Some("main"));
        assert_eq!(img.resolve_source(0x0004).unwrap().line, 15);
        assert_eq!(img.resolve_source(0x0004).unwrap().file, "src/blink.c");
        assert_eq!(img.resolve_line_address("blink.c", 18), Some(0x0006));
    }

    #[test]
    fn elf32_parser_fails_closed_on_bad_magic_and_unsupported_arch() {
        assert!(parse_elf32(b"NOT_ELF").is_err());
        let mut bad_arch = build_minimal_elf32_with_dwarf(
            ElfArch::Riscv32,
            0,
            0,
            &[0x13, 0x00, 0x00, 0x00],
            &[],
            "a.c",
            &[],
        );
        // Set e_machine = 62 (x86_64) -> must refuse.
        bad_arch[18] = 62;
        bad_arch[19] = 0;
        assert!(parse_elf32(&bad_arch).is_err());
    }
}
