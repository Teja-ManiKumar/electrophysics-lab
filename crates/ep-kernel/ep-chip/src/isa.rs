//! RV32IM instruction-field extraction and reference-exact encoders.
//!
//! The encoders mirror `packages/chip-engine/src/rv32.mjs`'s `asm` helpers
//! bit-for-bit (word-level little-endian packing), so test programs assembled
//! here decode identically under both JS reference engines and this crate.

/// Decoded instruction fields of one 32-bit RV32 word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fields {
    pub word: u32,
    pub opcode: u32,
    pub rd: usize,
    pub f3: u32,
    pub rs1: usize,
    pub rs2: usize,
    pub f7: u32,
    /// Sign-extended I-type immediate.
    pub imm_i: i32,
    /// Sign-extended S-type immediate.
    pub imm_s: i32,
    /// Sign-extended B-type immediate.
    pub imm_b: i32,
    /// U-type upper immediate (already shifted: `word & 0xfffff000`).
    pub imm_u: u32,
    /// Sign-extended J-type immediate.
    pub imm_j: i32,
}

/// Extract the exact field set used by both reference engines.
///
/// The JS engines sign-extend via `<< (32-n) >> (32-n)` on int32 values; the
/// arithmetic below produces identical two's-complement results for every
/// 32-bit word.
#[must_use]
pub fn decode(word: u32) -> Fields {
    let imm_i = ((((word >> 20) & 0xfff) << 20) as i32) >> 20;
    let imm_s = ((((((word >> 25) & 0x7f) << 5) | ((word >> 7) & 0x1f)) << 20) as i32) >> 20;
    let imm_b = ((((((word >> 31) & 1) << 12)
        | (((word >> 7) & 1) << 11)
        | (((word >> 25) & 0x3f) << 5)
        | (((word >> 8) & 0xf) << 1)) as i32)
        << 19)
        >> 19;
    let imm_j = ((((((word >> 31) & 1) << 20)
        | (((word >> 12) & 0xff) << 12)
        | (((word >> 20) & 1) << 11)
        | (((word >> 21) & 0x3ff) << 1)) as i32)
        << 11)
        >> 11;
    Fields {
        word,
        opcode: word & 0x7f,
        rd: ((word >> 7) & 0x1f) as usize,
        f3: (word >> 12) & 0x7,
        rs1: ((word >> 15) & 0x1f) as usize,
        rs2: ((word >> 20) & 0x1f) as usize,
        f7: word >> 25,
        imm_i,
        imm_s,
        imm_b,
        imm_u: word & 0xffff_f000,
        imm_j,
    }
}

/// Reference-exact word encoders (`asm` helpers of `packages/chip-engine/src/rv32.mjs`).
pub mod encode {
    /// `asm.R(f7, rs2, rs1, f3, rd, op)`
    #[must_use]
    pub fn r_type(f7: u32, rs2: u32, rs1: u32, f3: u32, rd: u32, opcode: u32) -> u32 {
        (f7 << 25) | (rs2 << 20) | (rs1 << 15) | (f3 << 12) | (rd << 7) | opcode
    }
    /// `asm.I(imm, rs1, f3, rd, op)`
    #[must_use]
    pub fn i_type(imm: i32, rs1: u32, f3: u32, rd: u32, opcode: u32) -> u32 {
        (((imm & 0xfff) as u32) << 20) | (rs1 << 15) | (f3 << 12) | (rd << 7) | opcode
    }
    /// `asm.S(imm, rs2, rs1, f3, op)`
    #[must_use]
    pub fn s_type(imm: i32, rs2: u32, rs1: u32, f3: u32, opcode: u32) -> u32 {
        let imm12 = (imm & 0xfff) as u32;
        (((imm12 >> 5) & 0x7f) << 25)
            | (rs2 << 20)
            | (rs1 << 15)
            | (f3 << 12)
            | ((imm12 & 0x1f) << 7)
            | opcode
    }
    /// `asm.B(imm, rs2, rs1, f3, op)`
    #[must_use]
    pub fn b_type(imm: i32, rs2: u32, rs1: u32, f3: u32, opcode: u32) -> u32 {
        let imm13 = (imm & 0x1fff) as u32;
        (((imm13 >> 12) & 1) << 31)
            | (((imm13 >> 5) & 0x3f) << 25)
            | (rs2 << 20)
            | (rs1 << 15)
            | (f3 << 12)
            | (((imm13 >> 1) & 0xf) << 8)
            | (((imm13 >> 11) & 1) << 7)
            | opcode
    }
    /// `asm.J(imm, rd, op)`
    #[must_use]
    pub fn j_type(imm: i32, rd: u32, opcode: u32) -> u32 {
        let imm21 = (imm & 0x1f_ffff) as u32;
        (((imm21 >> 20) & 1) << 31)
            | (((imm21 >> 1) & 0x3ff) << 21)
            | (((imm21 >> 11) & 1) << 20)
            | (((imm21 >> 12) & 0xff) << 12)
            | (rd << 7)
            | opcode
    }
    /// `asm.opImm(f3, rd, rs1, imm)` — OP-IMM with opcode 0x13.
    #[must_use]
    pub fn op_imm(f3: u32, rd: u32, rs1: u32, imm: i32) -> u32 {
        i_type(imm, rs1, f3, rd, 0x13)
    }
    /// `asm.halt()` — `addi x0, x0, 1` HALT sentinel of the twin harness.
    #[must_use]
    pub fn halt_sentinel() -> u32 {
        i_type(1, 0, 0, 0, 0x13)
    }
    /// EBREAK `0x00100073` — strict-harness stop (`ok: true`).
    #[must_use]
    pub const fn ebreak() -> u32 {
        0x0010_0073
    }
    /// ECALL `0x00000073` — strict-harness environment-call trap (`ok: false`).
    #[must_use]
    pub const fn ecall() -> u32 {
        0x0000_0073
    }
    /// M-extension OP with `f7 = 0x01` and the given `funct3`.
    #[must_use]
    pub fn m_ext(f3: u32, rd: u32, rs1: u32, rs2: u32) -> u32 {
        r_type(1, rs2, rs1, f3, rd, 0x33)
    }
    /// LUI (opcode 0x37) with a raw 20-bit immediate.
    #[must_use]
    pub fn u_lui(rd: u32, imm20: u32) -> u32 {
        ((imm20 & 0xf_ffff) << 12) | (rd << 7) | 0x37
    }
    /// AUIPC (opcode 0x17) with a raw 20-bit immediate.
    #[must_use]
    pub fn u_auipc(rd: u32, imm20: u32) -> u32 {
        ((imm20 & 0xf_ffff) << 12) | (rd << 7) | 0x17
    }
}

/// Canonical quiet NaN bit patterns required by the RISC-V F/D specifications.
pub const CANONICAL_QNAN_F32: u32 = 0x7FC0_0000;
pub const CANONICAL_QNAN_F64: u64 = 0x7FF8_0000_0000_0000;

/// Strict IEEE-754 single-precision NaN-boxing inside a 64-bit FLEN=64 register.
#[inline]
#[must_use]
pub const fn nan_box_f32(bits: u32) -> u64 {
    0xFFFF_FFFF_0000_0000 | (bits as u64)
}

/// Unbox a single-precision value from a 64-bit FP register; unboxed inputs become canonical quiet NaN.
#[inline]
#[must_use]
pub const fn unbox_f32(reg_val: u64) -> u32 {
    if (reg_val >> 32) == 0xFFFF_FFFF {
        reg_val as u32
    } else {
        CANONICAL_QNAN_F32
    }
}

/// Expand a 16-bit RISC-V Compressed (RVC) instruction into its canonical 32-bit equivalent.
/// Supports RV32 (`xlen == 32`) and RV64 (`xlen == 64`) quadrants 0, 1, and 2.
/// Returns `None` for illegal or reserved 16-bit encodings.
#[must_use]
pub fn expand_rvc(hw: u16, xlen: u8) -> Option<u32> {
    let op = hw & 0b11;
    let f3 = (hw >> 13) & 0b111;
    let rd_p = u32::from(((hw >> 2) & 0b111) + 8);
    let rs1_p = u32::from(((hw >> 7) & 0b111) + 8);
    let rd_full = u32::from((hw >> 7) & 0x1F);
    let rs2_full = u32::from((hw >> 2) & 0x1F);
    let b = |idx: u16| u32::from((hw >> idx) & 1);
    let is64 = xlen == 64;

    match (op, f3) {
        // ---- Quadrant 0 ----
        (0b00, 0b000) => {
            // C.ADDI4SPN -> addi rd', x2, nzuimm
            let imm = (b(6) << 2)
                | (b(5) << 3)
                | (b(11) << 4)
                | (b(12) << 5)
                | (b(7) << 6)
                | (b(8) << 7)
                | (b(9) << 8)
                | (b(10) << 9);
            if imm == 0 {
                return None; // Reserved (illegal).
            }
            Some(encode::i_type(imm as i32, 2, 0, rd_p, 0x13))
        }
        (0b00, 0b010) => {
            // C.LW -> lw rd', uimm(rs1')
            let imm = (b(6) << 2) | (b(10) << 3) | (b(11) << 4) | (b(12) << 5) | (b(5) << 6);
            Some(encode::i_type(imm as i32, rs1_p, 2, rd_p, 0x03))
        }
        (0b00, 0b011) => {
            let imm = (b(10) << 3) | (b(11) << 4) | (b(12) << 5) | (b(5) << 6) | (b(6) << 7);
            if is64 {
                // C.LD -> ld rd', uimm(rs1')
                Some(encode::i_type(imm as i32, rs1_p, 3, rd_p, 0x03))
            } else {
                // C.FLW -> flw rd', uimm(rs1')
                let immw = (b(6) << 2) | (b(10) << 3) | (b(11) << 4) | (b(12) << 5) | (b(5) << 6);
                Some(encode::i_type(immw as i32, rs1_p, 2, rd_p, 0x07))
            }
        }
        (0b00, 0b001) => {
            // C.FLD -> fld rd', uimm(rs1')
            let imm = (b(10) << 3) | (b(11) << 4) | (b(12) << 5) | (b(5) << 6) | (b(6) << 7);
            Some(encode::i_type(imm as i32, rs1_p, 3, rd_p, 0x07))
        }
        (0b00, 0b101) => {
            // C.FSD -> fsd rs2', uimm(rs1')
            let imm = (b(10) << 3) | (b(11) << 4) | (b(12) << 5) | (b(5) << 6) | (b(6) << 7);
            Some(encode::s_type(imm as i32, rd_p, rs1_p, 3, 0x27))
        }
        (0b00, 0b110) => {
            // C.SW -> sw rs2', uimm(rs1')
            let imm = (b(6) << 2) | (b(10) << 3) | (b(11) << 4) | (b(12) << 5) | (b(5) << 6);
            Some(encode::s_type(imm as i32, rd_p, rs1_p, 2, 0x23))
        }
        (0b00, 0b111) => {
            if is64 {
                // C.SD -> sd rs2', uimm(rs1')
                let imm = (b(10) << 3) | (b(11) << 4) | (b(12) << 5) | (b(5) << 6) | (b(6) << 7);
                Some(encode::s_type(imm as i32, rd_p, rs1_p, 3, 0x23))
            } else {
                // C.FSW -> fsw rs2', uimm(rs1')
                let immw = (b(6) << 2) | (b(10) << 3) | (b(11) << 4) | (b(12) << 5) | (b(5) << 6);
                Some(encode::s_type(immw as i32, rd_p, rs1_p, 2, 0x27))
            }
        }
        // ---- Quadrant 1 ----
        (0b01, 0b000) => {
            // C.NOP / C.ADDI
            let imm_u = u32::from((hw >> 2) & 0x1F) | (b(12) << 5);
            let imm = ((imm_u << 26) as i32) >> 26;
            Some(encode::i_type(imm, rd_full, 0, rd_full, 0x13))
        }
        (0b01, 0b001) => {
            if is64 {
                // C.ADDIW -> addiw rd, rd, imm (rd == 0 reserved)
                if rd_full == 0 {
                    return None;
                }
                let imm_u = u32::from((hw >> 2) & 0x1F) | (b(12) << 5);
                let imm = ((imm_u << 26) as i32) >> 26;
                Some(encode::i_type(imm, rd_full, 0, rd_full, 0x1B))
            } else {
                // C.JAL -> jal x1, offset
                let imm = rvc_j_imm(hw);
                Some(encode::j_type(imm, 1, 0x6F))
            }
        }
        (0b01, 0b010) => {
            // C.LI -> addi rd, x0, imm
            let imm_u = u32::from((hw >> 2) & 0x1F) | (b(12) << 5);
            let imm = ((imm_u << 26) as i32) >> 26;
            Some(encode::i_type(imm, 0, 0, rd_full, 0x13))
        }
        (0b01, 0b011) => {
            if rd_full == 2 {
                // C.ADDI16SP
                let imm_u = (b(6) << 4)
                    | (b(2) << 5)
                    | (b(5) << 6)
                    | (b(3) << 7)
                    | (b(4) << 8)
                    | (b(12) << 9);
                if imm_u == 0 {
                    return None;
                }
                let imm = ((imm_u << 22) as i32) >> 22;
                Some(encode::i_type(imm, 2, 0, 2, 0x13))
            } else {
                // C.LUI
                let imm_u = u32::from((hw >> 2) & 0x1F) | (b(12) << 5);
                if imm_u == 0 {
                    return None;
                }
                let imm = ((imm_u << 26) as i32) >> 26;
                Some(encode::u_lui(rd_full, (imm as u32) & 0xF_FFFF))
            }
        }
        (0b01, 0b100) => {
            let sub = (hw >> 10) & 0b11;
            let shamt = u32::from((hw >> 2) & 0x1F) | (b(12) << 5);
            match sub {
                0b00 => {
                    // C.SRLI
                    if !is64 && (shamt & 0x20) != 0 {
                        return None;
                    }
                    Some(((shamt & 0x3F) << 20) | (rs1_p << 15) | (5 << 12) | (rs1_p << 7) | 0x13)
                }
                0b01 => {
                    // C.SRAI
                    if !is64 && (shamt & 0x20) != 0 {
                        return None;
                    }
                    Some(
                        (0x20 << 25)
                            | ((shamt & 0x3F) << 20)
                            | (rs1_p << 15)
                            | (5 << 12)
                            | (rs1_p << 7)
                            | 0x13,
                    )
                }
                0b10 => {
                    // C.ANDI
                    let imm_u = u32::from((hw >> 2) & 0x1F) | (b(12) << 5);
                    let imm = ((imm_u << 26) as i32) >> 26;
                    Some(encode::i_type(imm, rs1_p, 7, rs1_p, 0x13))
                }
                _ => {
                    let f2 = (hw >> 5) & 0b11;
                    let high = (hw >> 12) & 1;
                    match (high, f2) {
                        (0, 0b00) => Some(encode::r_type(0x20, rd_p, rs1_p, 0, rs1_p, 0x33)), // C.SUB
                        (0, 0b01) => Some(encode::r_type(0x00, rd_p, rs1_p, 4, rs1_p, 0x33)), // C.XOR
                        (0, 0b10) => Some(encode::r_type(0x00, rd_p, rs1_p, 6, rs1_p, 0x33)), // C.OR
                        (0, 0b11) => Some(encode::r_type(0x00, rd_p, rs1_p, 7, rs1_p, 0x33)), // C.AND
                        (1, 0b00) if is64 => {
                            Some(encode::r_type(0x20, rd_p, rs1_p, 0, rs1_p, 0x3B))
                        } // C.SUBW
                        (1, 0b01) if is64 => {
                            Some(encode::r_type(0x00, rd_p, rs1_p, 0, rs1_p, 0x3B))
                        } // C.ADDW
                        _ => None,
                    }
                }
            }
        }
        (0b01, 0b101) => Some(encode::j_type(rvc_j_imm(hw), 0, 0x6F)), // C.J
        (0b01, 0b110) => Some(encode::b_type(rvc_b_imm(hw), 0, rs1_p, 0, 0x63)), // C.BEQZ
        (0b01, 0b111) => Some(encode::b_type(rvc_b_imm(hw), 0, rs1_p, 1, 0x63)), // C.BNEZ
        // ---- Quadrant 2 ----
        (0b10, 0b000) => {
            // C.SLLI
            let shamt = u32::from((hw >> 2) & 0x1F) | (b(12) << 5);
            if !is64 && (shamt & 0x20) != 0 {
                return None;
            }
            Some(((shamt & 0x3F) << 20) | (rd_full << 15) | (1 << 12) | (rd_full << 7) | 0x13)
        }
        (0b10, 0b010) => {
            // C.LWSP
            if rd_full == 0 {
                return None;
            }
            let imm =
                (b(4) << 2) | (b(5) << 3) | (b(6) << 4) | (b(12) << 5) | (b(2) << 6) | (b(3) << 7);
            Some(encode::i_type(imm as i32, 2, 2, rd_full, 0x03))
        }
        (0b10, 0b011) => {
            if is64 {
                // C.LDSP
                if rd_full == 0 {
                    return None;
                }
                let imm = (b(5) << 3)
                    | (b(6) << 4)
                    | (b(12) << 5)
                    | (b(2) << 6)
                    | (b(3) << 7)
                    | (b(4) << 8);
                Some(encode::i_type(imm as i32, 2, 3, rd_full, 0x03))
            } else {
                // C.FLWSP
                let imm = (b(4) << 2)
                    | (b(5) << 3)
                    | (b(6) << 4)
                    | (b(12) << 5)
                    | (b(2) << 6)
                    | (b(3) << 7);
                Some(encode::i_type(imm as i32, 2, 2, rd_full, 0x07))
            }
        }
        (0b10, 0b001) => {
            // C.FLDSP
            let imm =
                (b(5) << 3) | (b(6) << 4) | (b(12) << 5) | (b(2) << 6) | (b(3) << 7) | (b(4) << 8);
            Some(encode::i_type(imm as i32, 2, 3, rd_full, 0x07))
        }
        (0b10, 0b100) => {
            let bit12 = b(12);
            match (bit12, rd_full, rs2_full) {
                (0, 0, 0) => None,                                         // Reserved.
                (0, r, 0) => Some(encode::i_type(0, r, 0, 0, 0x67)),       // C.JR
                (0, r, s) => Some(encode::r_type(0x00, s, 0, 0, r, 0x33)), // C.MV
                (1, 0, 0) => Some(encode::ebreak()),                       // C.EBREAK
                (1, r, 0) => Some(encode::i_type(0, r, 0, 1, 0x67)),       // C.JALR
                (1, r, s) => Some(encode::r_type(0x00, s, r, 0, r, 0x33)), // C.ADD
                _ => None,
            }
        }
        (0b10, 0b101) => {
            // C.FSDSP
            let imm = (b(10) << 3)
                | (b(11) << 4)
                | (b(12) << 5)
                | (b(7) << 6)
                | (b(8) << 7)
                | (b(9) << 8);
            Some(encode::s_type(imm as i32, rs2_full, 2, 3, 0x27))
        }
        (0b10, 0b110) => {
            // C.SWSP
            let imm = (b(9) << 2)
                | (b(10) << 3)
                | (b(11) << 4)
                | (b(12) << 5)
                | (b(7) << 6)
                | (b(8) << 7);
            Some(encode::s_type(imm as i32, rs2_full, 2, 2, 0x23))
        }
        (0b10, 0b111) => {
            if is64 {
                // C.SDSP
                let imm = (b(10) << 3)
                    | (b(11) << 4)
                    | (b(12) << 5)
                    | (b(7) << 6)
                    | (b(8) << 7)
                    | (b(9) << 8);
                Some(encode::s_type(imm as i32, rs2_full, 2, 3, 0x23))
            } else {
                // C.FSWSP
                let imm = (b(9) << 2)
                    | (b(10) << 3)
                    | (b(11) << 4)
                    | (b(12) << 5)
                    | (b(7) << 6)
                    | (b(8) << 7);
                Some(encode::s_type(imm as i32, rs2_full, 2, 2, 0x27))
            }
        }
        _ => None,
    }
}

fn rvc_j_imm(hw: u16) -> i32 {
    let b = |idx: u16| u32::from((hw >> idx) & 1);
    let raw = (b(3) << 1)
        | (b(4) << 2)
        | (b(5) << 3)
        | (b(11) << 4)
        | (b(2) << 5)
        | (b(7) << 6)
        | (b(6) << 7)
        | (b(9) << 8)
        | (b(10) << 9)
        | (b(8) << 10)
        | (b(12) << 11);
    ((raw << 20) as i32) >> 20
}

fn rvc_b_imm(hw: u16) -> i32 {
    let b = |idx: u16| u32::from((hw >> idx) & 1);
    let raw = (b(3) << 1)
        | (b(4) << 2)
        | (b(10) << 3)
        | (b(11) << 4)
        | (b(2) << 5)
        | (b(5) << 6)
        | (b(6) << 7)
        | (b(12) << 8);
    ((raw << 23) as i32) >> 23
}

/// Encoders for RV64I/M/A/F/D/C/privileged instructions (V3-051).
pub mod encode64 {
    use super::encode;

    #[must_use]
    pub fn csr(csr_addr: u16, rs1_or_uimm: u32, f3: u32, rd: u32) -> u32 {
        (u32::from(csr_addr) << 20) | (rs1_or_uimm << 15) | (f3 << 12) | (rd << 7) | 0x73
    }
    #[must_use]
    pub const fn mret() -> u32 {
        0x3020_0073
    }
    #[must_use]
    pub const fn sret() -> u32 {
        0x1020_0073
    }
    #[must_use]
    pub const fn wfi() -> u32 {
        0x1050_0073
    }
    #[must_use]
    pub fn sfence_vma(rs1: u32, rs2: u32) -> u32 {
        encode::r_type(0x09, rs2, rs1, 0, 0, 0x73)
    }
    #[must_use]
    pub const fn fence_i() -> u32 {
        0x0000_100F
    }
    #[must_use]
    pub fn amo(funct5: u32, aq: bool, rl: bool, rs2: u32, rs1: u32, f3: u32, rd: u32) -> u32 {
        let f7 = (funct5 << 2) | (u32::from(aq) << 1) | u32::from(rl);
        encode::r_type(f7, rs2, rs1, f3, rd, 0x2F)
    }
    #[must_use]
    pub fn fp_r(f7: u32, rs2: u32, rs1: u32, rm: u32, rd: u32) -> u32 {
        encode::r_type(f7, rs2, rs1, rm, rd, 0x53)
    }
    #[must_use]
    pub fn fp_r4(opcode: u32, fmt: u32, rs3: u32, rs2: u32, rs1: u32, rm: u32, rd: u32) -> u32 {
        (rs3 << 27) | (fmt << 25) | (rs2 << 20) | (rs1 << 15) | (rm << 12) | (rd << 7) | opcode
    }
    #[must_use]
    pub fn c_addi(rd: u16, imm6: i8) -> u16 {
        let u = (imm6 as u16) & 0x3F;
        (((u >> 5) & 1) << 12) | (rd << 7) | ((u & 0x1F) << 2) | 0b01
    }
    #[must_use]
    pub fn c_li(rd: u16, imm6: i8) -> u16 {
        let u = (imm6 as u16) & 0x3F;
        (0b010 << 13) | (((u >> 5) & 1) << 12) | (rd << 7) | ((u & 0x1F) << 2) | 0b01
    }
    #[must_use]
    pub const fn c_mv(rd: u16, rs2: u16) -> u16 {
        (0b100 << 13) | (rd << 7) | (rs2 << 2) | 0b10
    }
    #[must_use]
    pub const fn c_add(rd: u16, rs2: u16) -> u16 {
        (0b100 << 13) | (1 << 12) | (rd << 7) | (rs2 << 2) | 0b10
    }
    #[must_use]
    pub const fn c_nop() -> u16 {
        0x0001
    }
    #[must_use]
    pub const fn c_ebreak() -> u16 {
        0x9002
    }
    #[must_use]
    pub const fn c_jr(rs1: u16) -> u16 {
        (0b100 << 13) | (rs1 << 7) | 0b10
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encoder/decoder round-trips must hold for representative operands
    /// (same invariants the JS `asm` helpers satisfy in tests/rv32i.test.mjs).
    #[test]
    fn encode_decode_round_trip() {
        let w = encode::r_type(0x20, 2, 1, 0, 3, 0x33);
        let f = decode(w);
        assert_eq!(
            (f.f7, f.rs2, f.rs1, f.f3, f.rd, f.opcode),
            (0x20, 2, 1, 0, 3, 0x33)
        );

        let w = encode::i_type(-2048, 1, 2, 3, 0x03);
        let f = decode(w);
        assert_eq!(f.imm_i, -2048);
        assert_eq!((f.rs1, f.f3, f.rd, f.opcode), (1, 2, 3, 0x03));

        let w = encode::s_type(-4, 2, 1, 2, 0x23);
        let f = decode(w);
        assert_eq!(f.imm_s, -4);
        assert_eq!((f.rs2, f.rs1, f.f3, f.opcode), (2, 1, 2, 0x23));

        let w = encode::b_type(-8, 0, 1, 1, 0x63);
        let f = decode(w);
        assert_eq!(f.imm_b, -8);

        let w = encode::b_type(4094, 0, 1, 1, 0x63);
        assert_eq!(decode(w).imm_b, 4094);

        let w = encode::j_type(-2, 1, 0x6f);
        let f = decode(w);
        assert_eq!(f.imm_j, -2);

        // J immediates carry an implicit zero LSB: 0xf_fffe is the largest
        // positive encodable value.
        let w = encode::j_type(0xf_fffe, 1, 0x6f);
        assert_eq!(decode(w).imm_j, 0xf_fffe);
        // The J immediate is signed 21-bit: bit 20 set wraps negative.
        let w = encode::j_type(0x10_0000, 1, 0x6f);
        assert_eq!(decode(w).imm_j, -1_048_576);

        // HALT sentinel decodes to addi x0, x0, 1.
        let f = decode(encode::halt_sentinel());
        assert_eq!((f.opcode, f.rd, f.rs1, f.imm_i), (0x13, 0, 0, 1));
    }

    /// Reference-exact encodings for hand-assembled Phase 8 program words.
    #[test]
    fn reference_word_matches() {
        // addi x1, x0, 5 (tests/rv32i.test.mjs: 0x00500093)
        assert_eq!(encode::op_imm(0, 1, 0, 5), 0x0050_0093);
        // lui x5, 0x80000 (benchmarks/phase8: 0x800002b7)
        assert_eq!(encode::u_lui(5, 0x8_0000), 0x8_00002b7);
        // ebreak/ecall fixed words
        assert_eq!(encode::ebreak(), 0x0010_0073);
        assert_eq!(encode::ecall(), 0x0000_0073);
    }
}
