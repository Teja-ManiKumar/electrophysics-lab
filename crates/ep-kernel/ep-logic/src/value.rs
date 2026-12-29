//! Logic values — a digit in `0..radix` or high-impedance `'Z'`.
//!
//! Mirrors the Phase 0 `js/labs/logic` engine exactly: inputs start `'Z'`,
//! `'Z'` propagates through every primitive (an unconnected input is a real
//! design defect the engine reports), and multi-driver inputs resolve
//! last-write-wins by `(time, seq)` event order with a contention warning.
//!
//! Custom radix: any `R ≥ 2`; digits are stored as `u8` (the Phase 0 value
//! parameter caps at 15, so `R ≤ 16` covers every representable digit).

use serde::{Deserialize, Serialize};

/// A multi-valued logic value: a digit (`0..=15`, validity `R`-checked) or `'Z'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogicValue {
    /// High-impedance / unknown — propagates through every primitive.
    #[default]
    Z,
    /// A valid digit in `0..radix`.
    Digit(u8),
}

impl LogicValue {
    /// The digit, or `None` for `'Z'`.
    pub fn digit(self) -> Option<u8> {
        match self {
            LogicValue::Digit(d) => Some(d),
            LogicValue::Z => None,
        }
    }

    /// `true` when this is `'Z'`.
    pub fn is_z(self) -> bool {
        matches!(self, LogicValue::Z)
    }
}

/// Serialize a digit as a JSON number and `'Z'` as the string `"Z"` — the
/// exact Phase 0 oracle encoding (`tests/fixtures/*.json`).
impl Serialize for LogicValue {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            LogicValue::Digit(d) => serializer.serialize_u8(*d),
            LogicValue::Z => serializer.serialize_str("Z"),
        }
    }
}

impl<'de> Deserialize<'de> for LogicValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = LogicValue;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a digit number or the string \"Z\"")
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                u8::try_from(v)
                    .map(LogicValue::Digit)
                    .map_err(|_| E::custom(format!("digit {v} out of range")))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                if v == "Z" {
                    Ok(LogicValue::Z)
                } else {
                    Err(E::custom(format!("unknown logic value \"{v}\"")))
                }
            }
        }
        deserializer.deserialize_any(V)
    }
}

/// Single IEEE-1364 4-state scalar bit (`0`, `1`, `X`, `Z`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Bit4 {
    Zero,
    One,
    X,
    Z,
}

impl Bit4 {
    #[must_use]
    pub const fn to_char(self) -> char {
        match self {
            Bit4::Zero => '0',
            Bit4::One => '1',
            Bit4::X => 'x',
            Bit4::Z => 'z',
        }
    }

    pub fn from_char(c: char) -> Result<Self, String> {
        match c {
            '0' => Ok(Bit4::Zero),
            '1' => Ok(Bit4::One),
            'x' | 'X' => Ok(Bit4::X),
            'z' | 'Z' => Ok(Bit4::Z),
            _ => Err(format!("invalid 4-state logic char '{c}'")),
        }
    }

    #[must_use]
    pub const fn is_known(self) -> bool {
        matches!(self, Bit4::Zero | Bit4::One)
    }

    #[must_use]
    pub const fn is_unknown_or_z(self) -> bool {
        matches!(self, Bit4::X | Bit4::Z)
    }
}

/// Bit-sliced IEEE 4-state packed vector (`width in 1..=64`).
///
/// Encoding per bit position `i`:
/// - `0`: `val[i] = 0, unk[i] = 0`
/// - `1`: `val[i] = 1, unk[i] = 0`
/// - `Z`: `val[i] = 0, unk[i] = 1`
/// - `X`: `val[i] = 1, unk[i] = 1`
///
/// All bitwise primitives execute branchlessly on the full `u64` word in O(1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Logic4Vec {
    pub width: u8,
    pub val: u64,
    pub unk: u64,
}

impl Logic4Vec {
    #[inline]
    #[must_use]
    pub const fn width_mask(width: u8) -> u64 {
        if width == 0 {
            0
        } else if width >= 64 {
            u64::MAX
        } else {
            (1u64 << width) - 1
        }
    }

    #[inline]
    #[must_use]
    pub const fn from_raw(width: u8, val: u64, unk: u64) -> Self {
        let w = if width == 0 {
            1
        } else if width > 64 {
            64
        } else {
            width
        };
        let mask = Self::width_mask(w);
        Self {
            width: w,
            val: val & mask,
            unk: unk & mask,
        }
    }

    #[inline]
    #[must_use]
    pub const fn from_u64(width: u8, val: u64) -> Self {
        Self::from_raw(width, val, 0)
    }

    #[inline]
    #[must_use]
    pub const fn zero(width: u8) -> Self {
        Self::from_raw(width, 0, 0)
    }

    #[inline]
    #[must_use]
    pub const fn ones(width: u8) -> Self {
        let mask = Self::width_mask(width);
        Self::from_raw(width, mask, 0)
    }

    #[inline]
    #[must_use]
    pub const fn all_x(width: u8) -> Self {
        let mask = Self::width_mask(width);
        Self::from_raw(width, mask, mask)
    }

    #[inline]
    #[must_use]
    pub const fn all_z(width: u8) -> Self {
        let mask = Self::width_mask(width);
        Self::from_raw(width, 0, mask)
    }

    #[inline]
    #[must_use]
    pub const fn from_bit(bit: Bit4) -> Self {
        match bit {
            Bit4::Zero => Self::from_raw(1, 0, 0),
            Bit4::One => Self::from_raw(1, 1, 0),
            Bit4::Z => Self::from_raw(1, 0, 1),
            Bit4::X => Self::from_raw(1, 1, 1),
        }
    }

    #[inline]
    #[must_use]
    pub const fn bit(self, idx: u8) -> Bit4 {
        if idx >= self.width {
            return Bit4::Zero;
        }
        let v = (self.val >> idx) & 1;
        let u = (self.unk >> idx) & 1;
        match (v, u) {
            (0, 0) => Bit4::Zero,
            (1, 0) => Bit4::One,
            (0, 1) => Bit4::Z,
            _ => Bit4::X,
        }
    }

    #[inline]
    #[must_use]
    pub const fn with_bit(self, idx: u8, bit: Bit4) -> Self {
        if idx >= self.width {
            return self;
        }
        let bit_mask = 1u64 << idx;
        let (v, u) = match bit {
            Bit4::Zero => (0u64, 0u64),
            Bit4::One => (bit_mask, 0u64),
            Bit4::Z => (0u64, bit_mask),
            Bit4::X => (bit_mask, bit_mask),
        };
        Self::from_raw(
            self.width,
            (self.val & !bit_mask) | v,
            (self.unk & !bit_mask) | u,
        )
    }

    #[inline]
    #[must_use]
    pub const fn is_fully_known(self) -> bool {
        self.unk == 0
    }

    #[inline]
    #[must_use]
    pub const fn to_known_u64(self) -> Option<u64> {
        if self.unk == 0 {
            Some(self.val)
        } else {
            None
        }
    }

    /// Branchless IEEE 4-state bitwise NOT (`Z` and `X` both yield `X`).
    #[inline]
    #[must_use]
    pub const fn bit_not(self) -> Self {
        let mask = Self::width_mask(self.width);
        let unk = self.unk & mask;
        let val = (!self.val | unk) & mask;
        Self {
            width: self.width,
            val,
            unk,
        }
    }

    /// Branchless IEEE 4-state bitwise AND (controlling value `0` masks `X`/`Z`).
    #[inline]
    #[must_use]
    pub const fn bit_and(self, rhs: Self) -> Self {
        let w = if self.width >= rhs.width {
            self.width
        } else {
            rhs.width
        };
        let mask = Self::width_mask(w);
        let k0 = !(self.val | self.unk) | !(rhs.val | rhs.unk);
        let k1 = (self.val & !self.unk) & (rhs.val & !rhs.unk);
        let unk = (!k0 & !k1) & mask;
        let val = (k1 | unk) & mask;
        Self { width: w, val, unk }
    }

    /// Branchless IEEE 4-state bitwise OR (controlling value `1` masks `X`/`Z`).
    #[inline]
    #[must_use]
    pub const fn bit_or(self, rhs: Self) -> Self {
        let w = if self.width >= rhs.width {
            self.width
        } else {
            rhs.width
        };
        let mask = Self::width_mask(w);
        let k1 = (self.val & !self.unk) | (rhs.val & !rhs.unk);
        let k0 = !(self.val | self.unk) & !(rhs.val | rhs.unk);
        let unk = (!k0 & !k1) & mask;
        let val = (k1 | unk) & mask;
        Self { width: w, val, unk }
    }

    /// Branchless IEEE 4-state bitwise XOR (any `X`/`Z` bit propagates `X`).
    #[inline]
    #[must_use]
    pub const fn bit_xor(self, rhs: Self) -> Self {
        let w = if self.width >= rhs.width {
            self.width
        } else {
            rhs.width
        };
        let mask = Self::width_mask(w);
        let unk = (self.unk | rhs.unk) & mask;
        let val = ((self.val ^ rhs.val) | unk) & mask;
        Self { width: w, val, unk }
    }

    #[inline]
    #[must_use]
    pub const fn bit_nand(self, rhs: Self) -> Self {
        self.bit_and(rhs).bit_not()
    }

    #[inline]
    #[must_use]
    pub const fn bit_nor(self, rhs: Self) -> Self {
        self.bit_or(rhs).bit_not()
    }

    #[inline]
    #[must_use]
    pub const fn bit_xnor(self, rhs: Self) -> Self {
        self.bit_xor(rhs).bit_not()
    }

    /// IEEE-1364 4-state 2:1 multiplexer (`sel = 1 ? d1 : d0`, optimistic when `sel` is `X`/`Z`
    /// and matching bit positions of `d0` and `d1` are equal known values).
    #[inline]
    #[must_use]
    pub const fn mux2(sel: Bit4, d0: Self, d1: Self) -> Self {
        let w = if d0.width >= d1.width {
            d0.width
        } else {
            d1.width
        };
        let mask = Self::width_mask(w);
        match sel {
            Bit4::Zero => Self::from_raw(w, d0.val | d0.unk, d0.unk),
            Bit4::One => Self::from_raw(w, d1.val | d1.unk, d1.unk),
            Bit4::X | Bit4::Z => {
                let same_known = !d0.unk & !d1.unk & !(d0.val ^ d1.val);
                let unk = (!same_known) & mask;
                let val = ((d0.val & same_known) | unk) & mask;
                Self { width: w, val, unk }
            }
        }
    }

    /// IEEE-1364 4-state tri-state buffer (`bufif1`): `en=0 -> Z`, `en=1 -> data` (`Z->X`),
    /// `en=X/Z -> X`.
    #[inline]
    #[must_use]
    pub const fn tristate_buf(self, en: Bit4) -> Self {
        match en {
            Bit4::Zero => Self::all_z(self.width),
            Bit4::One => Self::from_raw(self.width, self.val | self.unk, self.unk),
            Bit4::X | Bit4::Z => Self::all_x(self.width),
        }
    }

    /// IEEE-1364 4-state addition: any unknown/Z bit in either operand yields all-`X`.
    #[inline]
    #[must_use]
    pub const fn add(self, rhs: Self) -> Self {
        let w = if self.width >= rhs.width {
            self.width
        } else {
            rhs.width
        };
        if self.unk != 0 || rhs.unk != 0 {
            Self::all_x(w)
        } else {
            Self::from_u64(w, self.val.wrapping_add(rhs.val))
        }
    }

    /// IEEE-1364 4-state subtraction: any unknown/Z bit in either operand yields all-`X`.
    #[inline]
    #[must_use]
    pub const fn sub(self, rhs: Self) -> Self {
        let w = if self.width >= rhs.width {
            self.width
        } else {
            rhs.width
        };
        if self.unk != 0 || rhs.unk != 0 {
            Self::all_x(w)
        } else {
            Self::from_u64(w, self.val.wrapping_sub(rhs.val))
        }
    }

    /// Format as MSB-first VCD binary string (e.g. `"01xz"`).
    #[must_use]
    pub fn to_vcd_string(self) -> String {
        let mut s = String::with_capacity(usize::from(self.width));
        for bit in (0..self.width).rev() {
            s.push(self.bit(bit).to_char());
        }
        s
    }

    /// Parse an MSB-first 4-state string (e.g. `"10xz"`).
    pub fn from_vcd_string(s: &str) -> Result<Self, String> {
        let trimmed = s.trim();
        if trimmed.is_empty() || trimmed.len() > 64 {
            return Err(format!(
                "invalid 4-state vector string length {} (expected 1..=64)",
                trimmed.len()
            ));
        }
        let width = trimmed.len() as u8;
        let mut out = Self::zero(width);
        for (i, ch) in trimmed.chars().rev().enumerate() {
            out = out.with_bit(i as u8, Bit4::from_char(ch)?);
        }
        Ok(out)
    }
}

/// 7-state drive-strength scalar for tri-state bus & net resolution (`TODO V3-037`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Strength7 {
    Strong0,
    Strong1,
    Weak0,
    Weak1,
    HighZ,
    Unknown,
    Contention,
}

impl Strength7 {
    /// Project a 7-state strength scalar onto its IEEE 4-state value (`Contention -> X`).
    #[inline]
    #[must_use]
    pub const fn to_bit4(self) -> Bit4 {
        match self {
            Strength7::Strong0 | Strength7::Weak0 => Bit4::Zero,
            Strength7::Strong1 | Strength7::Weak1 => Bit4::One,
            Strength7::HighZ => Bit4::Z,
            Strength7::Unknown | Strength7::Contention => Bit4::X,
        }
    }

    /// Convert a 4-state bit driven at a given strength (`strong = true` -> Strong, else Weak).
    #[inline]
    #[must_use]
    pub const fn from_bit4(bit: Bit4, strong: bool) -> Self {
        match (bit, strong) {
            (Bit4::Zero, true) => Strength7::Strong0,
            (Bit4::One, true) => Strength7::Strong1,
            (Bit4::Zero, false) => Strength7::Weak0,
            (Bit4::One, false) => Strength7::Weak1,
            (Bit4::Z, _) => Strength7::HighZ,
            (Bit4::X, _) => Strength7::Unknown,
        }
    }
}

/// Resolution result for a 7-state shared tri-state bus net.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Strength7Resolution {
    pub state: Strength7,
    pub bit4: Bit4,
    pub contention: bool,
    pub active_drivers: usize,
}

/// Resolve multiple 7-state drivers on a shared wire (`Strong > Weak > HighZ`).
///
/// Hard invariant (`TODO V3-037`): opposing strong drivers (`Strong0` vs `Strong1`) always
/// resolve to `Strength7::Contention` (`bit4 == Bit4::X`) with `contention = true`.
#[must_use]
pub fn resolve_strength7_bus(drivers: &[Strength7]) -> Strength7Resolution {
    let mut s0 = false;
    let mut s1 = false;
    let mut s_unk = false;
    let mut s_cont = false;
    let mut w0 = false;
    let mut w1 = false;
    let mut active = 0usize;

    for &d in drivers {
        match d {
            Strength7::Strong0 => {
                s0 = true;
                active += 1;
            }
            Strength7::Strong1 => {
                s1 = true;
                active += 1;
            }
            Strength7::Unknown => {
                s_unk = true;
                active += 1;
            }
            Strength7::Contention => {
                s_cont = true;
                active += 1;
            }
            Strength7::Weak0 => {
                w0 = true;
                active += 1;
            }
            Strength7::Weak1 => {
                w1 = true;
                active += 1;
            }
            Strength7::HighZ => {}
        }
    }

    let (state, contention) = if s_cont || (s0 && s1) {
        (Strength7::Contention, true)
    } else if s_unk {
        (Strength7::Unknown, false)
    } else if s0 {
        (Strength7::Strong0, false)
    } else if s1 {
        (Strength7::Strong1, false)
    } else if w0 && w1 {
        (Strength7::Unknown, true)
    } else if w0 {
        (Strength7::Weak0, false)
    } else if w1 {
        (Strength7::Weak1, false)
    } else {
        (Strength7::HighZ, false)
    };

    Strength7Resolution {
        state,
        bit4: state.to_bit4(),
        contention,
        active_drivers: active,
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serde_matches_phase0_oracle_encoding() {
        assert_eq!(
            serde_json::to_value(LogicValue::Digit(3)).unwrap(),
            serde_json::json!(3)
        );
        assert_eq!(
            serde_json::to_value(LogicValue::Z).unwrap(),
            serde_json::json!("Z")
        );
        assert_eq!(
            serde_json::from_str::<LogicValue>("2").unwrap(),
            LogicValue::Digit(2)
        );
        assert_eq!(
            serde_json::from_str::<LogicValue>("\"Z\"").unwrap(),
            LogicValue::Z
        );
        assert!(serde_json::from_str::<LogicValue>("\"X\"").is_err());
    }
}
