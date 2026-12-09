//! Compact AVR8 instruction encoders (ATmega328P) for offline firmware tests & benchmarks.

pub const NOP: u16 = 0x0000;
pub const RET: u16 = 0x9508;
pub const RETI: u16 = 0x9518;
pub const SLEEP: u16 = 0x9588;
pub const BREAK: u16 = 0x9598;
pub const WDR: u16 = 0x95A8;
pub const SEI: u16 = 0x9478;
pub const CLI: u16 = 0x94F8;
pub const SEC: u16 = 0x9408;
pub const CLC: u16 = 0x9488;
pub const LPM_R0: u16 = 0x95C8;

fn enc_rd_rr(base: u16, d: u8, r: u8) -> u16 {
    debug_assert!(d < 32 && r < 32);
    base | (((r as u16) & 0x10) << 5) | (((d as u16) & 0x1F) << 4) | ((r as u16) & 0x0F)
}

fn enc_imm(base: u16, d: u8, k: u8) -> u16 {
    debug_assert!((16..32).contains(&d));
    base | (((k as u16) & 0xF0) << 4) | (((d as u16 - 16) & 0x0F) << 4) | ((k as u16) & 0x0F)
}

pub fn add(d: u8, r: u8) -> u16 {
    enc_rd_rr(0x0C00, d, r)
}
pub fn adc(d: u8, r: u8) -> u16 {
    enc_rd_rr(0x1C00, d, r)
}
pub fn sub(d: u8, r: u8) -> u16 {
    enc_rd_rr(0x1800, d, r)
}
pub fn sbc(d: u8, r: u8) -> u16 {
    enc_rd_rr(0x0800, d, r)
}
pub fn cp(d: u8, r: u8) -> u16 {
    enc_rd_rr(0x1400, d, r)
}
pub fn cpc(d: u8, r: u8) -> u16 {
    enc_rd_rr(0x0400, d, r)
}
pub fn and(d: u8, r: u8) -> u16 {
    enc_rd_rr(0x2000, d, r)
}
pub fn eor(d: u8, r: u8) -> u16 {
    enc_rd_rr(0x2400, d, r)
}
pub fn or(d: u8, r: u8) -> u16 {
    enc_rd_rr(0x2800, d, r)
}
pub fn mov(d: u8, r: u8) -> u16 {
    enc_rd_rr(0x2C00, d, r)
}
pub fn mul(d: u8, r: u8) -> u16 {
    enc_rd_rr(0x9C00, d, r)
}
pub fn cpse(d: u8, r: u8) -> u16 {
    enc_rd_rr(0x1000, d, r)
}

pub fn ldi(d: u8, k: u8) -> u16 {
    enc_imm(0xE000, d, k)
}
pub fn cpi(d: u8, k: u8) -> u16 {
    enc_imm(0x3000, d, k)
}
pub fn subi(d: u8, k: u8) -> u16 {
    enc_imm(0x5000, d, k)
}
pub fn sbci(d: u8, k: u8) -> u16 {
    enc_imm(0x4000, d, k)
}
pub fn ori(d: u8, k: u8) -> u16 {
    enc_imm(0x6000, d, k)
}
pub fn andi(d: u8, k: u8) -> u16 {
    enc_imm(0x7000, d, k)
}

pub fn inc(d: u8) -> u16 {
    0x9403 | (((d as u16) & 0x1F) << 4)
}
pub fn dec(d: u8) -> u16 {
    0x940A | (((d as u16) & 0x1F) << 4)
}
pub fn push(r: u8) -> u16 {
    0x920F | (((r as u16) & 0x1F) << 4)
}
pub fn pop(d: u8) -> u16 {
    0x900F | (((d as u16) & 0x1F) << 4)
}

pub fn adiw(reg_pair_lo: u8, k6: u8) -> u16 {
    debug_assert!(matches!(reg_pair_lo, 24 | 26 | 28 | 30) && k6 < 64);
    let p = ((reg_pair_lo - 24) / 2) as u16;
    0x9600 | (((k6 as u16) & 0x30) << 2) | (p << 4) | ((k6 as u16) & 0x0F)
}

pub fn sbiw(reg_pair_lo: u8, k6: u8) -> u16 {
    debug_assert!(matches!(reg_pair_lo, 24 | 26 | 28 | 30) && k6 < 64);
    let p = ((reg_pair_lo - 24) / 2) as u16;
    0x9700 | (((k6 as u16) & 0x30) << 2) | (p << 4) | ((k6 as u16) & 0x0F)
}

pub fn io_in(d: u8, io_addr: u8) -> u16 {
    debug_assert!(d < 32 && io_addr < 64);
    0xB000
        | (((io_addr as u16) & 0x30) << 5)
        | (((d as u16) & 0x1F) << 4)
        | ((io_addr as u16) & 0x0F)
}

pub fn io_out(io_addr: u8, r: u8) -> u16 {
    debug_assert!(r < 32 && io_addr < 64);
    0xB800
        | (((io_addr as u16) & 0x30) << 5)
        | (((r as u16) & 0x1F) << 4)
        | ((io_addr as u16) & 0x0F)
}

pub fn sbi(io_addr: u8, bit: u8) -> u16 {
    debug_assert!(io_addr < 32 && bit < 8);
    0x9A00 | ((io_addr as u16) << 3) | (bit as u16)
}

pub fn cbi(io_addr: u8, bit: u8) -> u16 {
    debug_assert!(io_addr < 32 && bit < 8);
    0x9800 | ((io_addr as u16) << 3) | (bit as u16)
}

pub fn lds(d: u8, data_addr: u16) -> [u16; 2] {
    [0x9000 | (((d as u16) & 0x1F) << 4), data_addr]
}

pub fn sts(data_addr: u16, r: u8) -> [u16; 2] {
    [0x9200 | (((r as u16) & 0x1F) << 4), data_addr]
}

pub fn rjmp(offset_words: i16) -> u16 {
    0xC000 | ((offset_words as u16) & 0x0FFF)
}

pub fn rcall(offset_words: i16) -> u16 {
    0xD000 | ((offset_words as u16) & 0x0FFF)
}

pub fn brbs(sreg_bit: u8, offset_words: i8) -> u16 {
    0xF000 | (((offset_words as u16) & 0x7F) << 3) | ((sreg_bit as u16) & 7)
}

pub fn brbc(sreg_bit: u8, offset_words: i8) -> u16 {
    0xF400 | (((offset_words as u16) & 0x7F) << 3) | ((sreg_bit as u16) & 7)
}

pub fn breq(offset_words: i8) -> u16 {
    brbs(1, offset_words)
}
pub fn brne(offset_words: i8) -> u16 {
    brbc(1, offset_words)
}

// v8.0 Phase 5 — Extended AVR8 Encoders
pub const IJMP: u16 = 0x9409;
pub const ICALL: u16 = 0x9509;

pub fn movw(d_even: u8, r_even: u8) -> u16 {
    debug_assert!(
        d_even < 32 && r_even < 32 && d_even.is_multiple_of(2) && r_even.is_multiple_of(2)
    );
    0x0100 | (((d_even as u16) >> 1) << 4) | ((r_even as u16) >> 1)
}

pub fn com(d: u8) -> u16 {
    0x9400 | (((d as u16) & 0x1F) << 4)
}
pub fn neg(d: u8) -> u16 {
    0x9401 | (((d as u16) & 0x1F) << 4)
}
pub fn swap(d: u8) -> u16 {
    0x9402 | (((d as u16) & 0x1F) << 4)
}
pub fn asr(d: u8) -> u16 {
    0x9405 | (((d as u16) & 0x1F) << 4)
}
pub fn lsr(d: u8) -> u16 {
    0x9406 | (((d as u16) & 0x1F) << 4)
}
pub fn ror(d: u8) -> u16 {
    0x9407 | (((d as u16) & 0x1F) << 4)
}
pub fn lsl(d: u8) -> u16 {
    add(d, d)
}
pub fn rol(d: u8) -> u16 {
    adc(d, d)
}

pub fn ld_z(d: u8) -> u16 {
    0x8000 | (((d as u16) & 0x1F) << 4)
}
pub fn st_z(r: u8) -> u16 {
    0x8200 | (((r as u16) & 0x1F) << 4)
}
pub fn ld_z_inc(d: u8) -> u16 {
    0x9001 | (((d as u16) & 0x1F) << 4)
}
pub fn st_z_inc(r: u8) -> u16 {
    0x9201 | (((r as u16) & 0x1F) << 4)
}
pub fn ld_x_inc(d: u8) -> u16 {
    0x900D | (((d as u16) & 0x1F) << 4)
}
pub fn st_x_inc(r: u8) -> u16 {
    0x920D | (((r as u16) & 0x1F) << 4)
}

pub fn sbic(io_addr: u8, bit: u8) -> u16 {
    debug_assert!(io_addr < 32 && bit < 8);
    0x9900 | ((io_addr as u16) << 3) | (bit as u16)
}

pub fn sbis(io_addr: u8, bit: u8) -> u16 {
    debug_assert!(io_addr < 32 && bit < 8);
    0x9B00 | ((io_addr as u16) << 3) | (bit as u16)
}

pub fn sbrc(r: u8, bit: u8) -> u16 {
    debug_assert!(r < 32 && bit < 8);
    0xFC00 | (((r as u16) & 0x1F) << 4) | (bit as u16)
}

pub fn sbrs(r: u8, bit: u8) -> u16 {
    debug_assert!(r < 32 && bit < 8);
    0xFE00 | (((r as u16) & 0x1F) << 4) | (bit as u16)
}

pub fn brlo(offset_words: i8) -> u16 {
    brbs(0, offset_words)
}
pub fn brsh(offset_words: i8) -> u16 {
    brbc(0, offset_words)
}
pub fn brlt(offset_words: i8) -> u16 {
    brbs(4, offset_words)
}
pub fn brge(offset_words: i8) -> u16 {
    brbc(4, offset_words)
}

pub fn jmp(word_addr: u32) -> [u16; 2] {
    let hi = (((word_addr >> 17) & 0x1F) << 4) | ((word_addr >> 16) & 0x01);
    [0x940C | (hi as u16), (word_addr & 0xFFFF) as u16]
}

pub fn call(word_addr: u32) -> [u16; 2] {
    let hi = (((word_addr >> 17) & 0x1F) << 4) | ((word_addr >> 16) & 0x01);
    [0x940E | (hi as u16), (word_addr & 0xFFFF) as u16]
}
