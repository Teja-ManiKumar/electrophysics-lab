//! SI unit types (Law: every quantity carries its unit; conversions are
//! explicit and total). Units are newtype-wrapped `f64`s; arithmetic is only
//! allowed where dimensionally correct.

use serde::{Deserialize, Serialize};

macro_rules! si_unit {
    ($(#[$meta:meta])* $name:ident, $symbol:expr) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Serialize, Deserialize, Default)]
        pub struct $name(pub f64);

        impl $name {
            pub const SYMBOL: &'static str = $symbol;
            pub fn new(v: f64) -> Self { Self(v) }
            pub fn value(&self) -> f64 { self.0 }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{:.6} {}", self.0, $symbol)
            }
        }

        impl std::ops::Add for $name {
            type Output = $name;
            fn add(self, rhs: $name) -> $name { Self(self.0 + rhs.0) }
        }
        impl std::ops::Sub for $name {
            type Output = $name;
            fn sub(self, rhs: $name) -> $name { Self(self.0 - rhs.0) }
        }
        impl std::ops::Mul<f64> for $name {
            type Output = $name;
            fn mul(self, k: f64) -> $name { Self(self.0 * k) }
        }
    };
}

si_unit!(Meter, "m");
si_unit!(Second, "s");
si_unit!(Kelvin, "K");
si_unit!(Volt, "V");
si_unit!(Ampere, "A");
si_unit!(Ohm, "Ω");
si_unit!(Watt, "W");
si_unit!(Celsius, "°C");

impl Kelvin {
    /// Absolute zero anchor: K = °C + 273.15 (exact by SI definition).
    pub fn from_celsius(c: Celsius) -> Self {
        Self(c.0 + 273.15)
    }
    pub fn to_celsius(&self) -> Celsius {
        Celsius(self.0 - 273.15)
    }
}

impl Celsius {
    pub fn from_kelvin(k: Kelvin) -> Self {
        Self(k.0 - 273.15)
    }
    pub fn to_kelvin(&self) -> Kelvin {
        Kelvin(self.0 + 273.15)
    }
}

impl Volt {
    /// Ohm's law: V = I·R.
    pub fn from_ohms_law(i: Ampere, r: Ohm) -> Self {
        Self(i.0 * r.0)
    }
}

impl Watt {
    /// Joule heating: P = I²·R (physics-engine parity: P = I²·R(T)).
    pub fn joule_heating(i: Ampere, r: Ohm) -> Self {
        Self(i.0 * i.0 * r.0)
    }
    /// Dynamic switching power: P = α·C·V²·f (05_chip_architecture_benchmarks.json).
    pub fn switching(alpha: f64, cap_farads: f64, v: Volt, freq_hz: f64) -> Self {
        Self(alpha * cap_farads * v.0 * v.0 * freq_hz)
    }
}

impl Ohm {
    /// Temperature-dependent resistance: R(T) = R₀·(1 + α·(T − T₀)) (02 JSON TCR).
    pub fn at_temperature(r0: Ohm, alpha_per_k: f64, temp_k: Kelvin, ref_k: Kelvin) -> Self {
        Self(r0.0 * (1.0 + alpha_per_k * (temp_k.0 - ref_k.0)))
    }
}

/// Exact 7-exponent SI base dimension vector: `[m, kg, s, A, K, mol, cd]`.
/// Used for compile-time dimensional checking across multiphysics connectors and equations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SiDim {
    pub m: i8,
    pub kg: i8,
    pub s: i8,
    pub a: i8,
    pub k: i8,
    pub mol: i8,
    pub cd: i8,
}

impl SiDim {
    pub const DIMENSIONLESS: Self = Self {
        m: 0,
        kg: 0,
        s: 0,
        a: 0,
        k: 0,
        mol: 0,
        cd: 0,
    };
    pub const METER: Self = Self {
        m: 1,
        ..Self::DIMENSIONLESS
    };
    pub const KILOGRAM: Self = Self {
        kg: 1,
        ..Self::DIMENSIONLESS
    };
    pub const SECOND: Self = Self {
        s: 1,
        ..Self::DIMENSIONLESS
    };
    pub const AMPERE: Self = Self {
        a: 1,
        ..Self::DIMENSIONLESS
    };
    pub const KELVIN: Self = Self {
        k: 1,
        ..Self::DIMENSIONLESS
    };
    pub const MOLE: Self = Self {
        mol: 1,
        ..Self::DIMENSIONLESS
    };
    pub const CANDELA: Self = Self {
        cd: 1,
        ..Self::DIMENSIONLESS
    };
    pub const HERTZ: Self = Self {
        s: -1,
        ..Self::DIMENSIONLESS
    };
    pub const VELOCITY: Self = Self {
        m: 1,
        s: -1,
        ..Self::DIMENSIONLESS
    };
    pub const ACCEL: Self = Self {
        m: 1,
        s: -2,
        ..Self::DIMENSIONLESS
    };
    pub const ANG_VEL: Self = Self {
        s: -1,
        ..Self::DIMENSIONLESS
    };
    pub const NEWTON: Self = Self {
        m: 1,
        kg: 1,
        s: -2,
        ..Self::DIMENSIONLESS
    };
    pub const PASCAL: Self = Self {
        m: -1,
        kg: 1,
        s: -2,
        ..Self::DIMENSIONLESS
    };
    pub const JOULE: Self = Self {
        m: 2,
        kg: 1,
        s: -2,
        ..Self::DIMENSIONLESS
    };
    pub const TORQUE: Self = Self::JOULE;
    pub const WATT: Self = Self {
        m: 2,
        kg: 1,
        s: -3,
        ..Self::DIMENSIONLESS
    };
    pub const VOL_FLOW: Self = Self {
        m: 3,
        s: -1,
        ..Self::DIMENSIONLESS
    };
    pub const COULOMB: Self = Self {
        s: 1,
        a: 1,
        ..Self::DIMENSIONLESS
    };
    pub const VOLT: Self = Self {
        m: 2,
        kg: 1,
        s: -3,
        a: -1,
        ..Self::DIMENSIONLESS
    };
    pub const FARAD: Self = Self {
        m: -2,
        kg: -1,
        s: 4,
        a: 2,
        ..Self::DIMENSIONLESS
    };
    pub const OHM: Self = Self {
        m: 2,
        kg: 1,
        s: -3,
        a: -2,
        ..Self::DIMENSIONLESS
    };
    pub const SIEMENS: Self = Self {
        m: -2,
        kg: -1,
        s: 3,
        a: 2,
        ..Self::DIMENSIONLESS
    };
    pub const WEBER: Self = Self {
        m: 2,
        kg: 1,
        s: -2,
        a: -1,
        ..Self::DIMENSIONLESS
    };
    pub const TESLA: Self = Self {
        kg: 1,
        s: -2,
        a: -1,
        ..Self::DIMENSIONLESS
    };
    pub const HENRY: Self = Self {
        m: 2,
        kg: 1,
        s: -2,
        a: -2,
        ..Self::DIMENSIONLESS
    };

    #[inline]
    pub fn is_dimensionless(self) -> bool {
        self == Self::DIMENSIONLESS
    }

    #[inline]
    pub fn mul_dim(self, rhs: Self) -> Self {
        Self {
            m: self.m + rhs.m,
            kg: self.kg + rhs.kg,
            s: self.s + rhs.s,
            a: self.a + rhs.a,
            k: self.k + rhs.k,
            mol: self.mol + rhs.mol,
            cd: self.cd + rhs.cd,
        }
    }

    #[inline]
    pub fn div_dim(self, rhs: Self) -> Self {
        Self {
            m: self.m - rhs.m,
            kg: self.kg - rhs.kg,
            s: self.s - rhs.s,
            a: self.a - rhs.a,
            k: self.k - rhs.k,
            mol: self.mol - rhs.mol,
            cd: self.cd - rhs.cd,
        }
    }

    #[inline]
    pub fn pow_int(self, n: i8) -> Self {
        Self {
            m: self.m.saturating_mul(n),
            kg: self.kg.saturating_mul(n),
            s: self.s.saturating_mul(n),
            a: self.a.saturating_mul(n),
            k: self.k.saturating_mul(n),
            mol: self.mol.saturating_mul(n),
            cd: self.cd.saturating_mul(n),
        }
    }

    pub fn sqrt_checked(self) -> Result<Self, String> {
        if self.m % 2 != 0
            || self.kg % 2 != 0
            || self.s % 2 != 0
            || self.a % 2 != 0
            || self.k % 2 != 0
            || self.mol % 2 != 0
            || self.cd % 2 != 0
        {
            return Err(format!(
                "sqrt() requires even SI dimension exponents, got {}",
                self.label()
            ));
        }
        Ok(Self {
            m: self.m / 2,
            kg: self.kg / 2,
            s: self.s / 2,
            a: self.a / 2,
            k: self.k / 2,
            mol: self.mol / 2,
            cd: self.cd / 2,
        })
    }

    fn parse_atom(tok: &str) -> Result<Self, String> {
        let (sym, exp) = if let Some((base, pow_s)) = tok.split_once('^') {
            let e: i8 = pow_s
                .trim()
                .parse()
                .map_err(|_| format!("invalid SI exponent '{pow_s}' in unit '{tok}'"))?;
            (base.trim(), e)
        } else {
            (tok.trim(), 1i8)
        };
        let base_dim = match sym {
            "" | "1" | "rad" | "sr" | "dimless" | "dimensionless" => Self::DIMENSIONLESS,
            "m" => Self::METER,
            "kg" => Self::KILOGRAM,
            "s" | "sec" => Self::SECOND,
            "A" | "amp" | "amps" => Self::AMPERE,
            "K" | "kelvin" => Self::KELVIN,
            "mol" => Self::MOLE,
            "cd" => Self::CANDELA,
            "Hz" => Self::HERTZ,
            "N" => Self::NEWTON,
            "Pa" => Self::PASCAL,
            "J" | "joule" => Self::JOULE,
            "W" | "watt" => Self::WATT,
            "C" | "coulomb" => Self::COULOMB,
            "V" | "volt" | "volts" => Self::VOLT,
            "F" | "farad" => Self::FARAD,
            "Ohm" | "ohm" | "Ω" => Self::OHM,
            "S" | "siemens" => Self::SIEMENS,
            "Wb" => Self::WEBER,
            "T" => Self::TESLA,
            "H" | "henry" => Self::HENRY,
            other => return Err(format!("unknown SI unit symbol '{other}'")),
        };
        Ok(base_dim.pow_int(exp))
    }

    /// Parse any compound SI unit expression supporting `*`, `/`, and integer `^exp`
    /// (e.g., `"V"`, `"m/s^2"`, `"N*m"`, `"Pa*s/m^3"`, `"kg*m^2"`, `"m^3/Pa"`, `"J/K"`).
    pub fn parse(raw: &str) -> Result<Self, String> {
        let s = raw.trim();
        if s.is_empty() || s == "1" || s == "dimless" || s == "dimensionless" {
            return Ok(Self::DIMENSIONLESS);
        }
        let mut out = Self::DIMENSIONLESS;
        let bytes = s.as_bytes();
        let mut i = 0usize;
        let mut div_mode = false;
        while i < bytes.len() {
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            if bytes[i] == b'*' {
                div_mode = false;
                i += 1;
                continue;
            }
            if bytes[i] == b'/' {
                div_mode = true;
                i += 1;
                continue;
            }
            if bytes[i] == b'(' {
                let start = i + 1;
                let mut depth = 1usize;
                i += 1;
                while i < bytes.len() && depth > 0 {
                    if bytes[i] == b'(' {
                        depth += 1;
                    } else if bytes[i] == b')' {
                        depth -= 1;
                    }
                    i += 1;
                }
                if depth != 0 {
                    return Err(format!("unclosed '(' in SI unit '{raw}'"));
                }
                let inner = Self::parse(&s[start..(i - 1)])?;
                out = if div_mode {
                    out.div_dim(inner)
                } else {
                    out.mul_dim(inner)
                };
                continue;
            }
            let start = i;
            while i < bytes.len()
                && !matches!(bytes[i], b'*' | b'/' | b'(' | b')')
                && !bytes[i].is_ascii_whitespace()
            {
                i += 1;
            }
            let atom = Self::parse_atom(&s[start..i])?;
            out = if div_mode {
                out.div_dim(atom)
            } else {
                out.mul_dim(atom)
            };
        }
        Ok(out)
    }

    pub fn label(self) -> String {
        if self == Self::DIMENSIONLESS {
            return "1".to_string();
        }
        if self == Self::VOLT {
            return "V".to_string();
        }
        if self == Self::AMPERE {
            return "A".to_string();
        }
        if self == Self::OHM {
            return "Ohm".to_string();
        }
        if self == Self::SIEMENS {
            return "S".to_string();
        }
        if self == Self::WATT {
            return "W".to_string();
        }
        if self == Self::JOULE {
            return "J".to_string();
        }
        if self == Self::SECOND {
            return "s".to_string();
        }
        if self == Self::METER {
            return "m".to_string();
        }
        if self == Self::KILOGRAM {
            return "kg".to_string();
        }
        if self == Self::KELVIN {
            return "K".to_string();
        }
        if self == Self::NEWTON {
            return "N".to_string();
        }
        if self == Self::PASCAL {
            return "Pa".to_string();
        }
        let mut parts = Vec::new();
        for (sym, exp) in [
            ("m", self.m),
            ("kg", self.kg),
            ("s", self.s),
            ("A", self.a),
            ("K", self.k),
            ("mol", self.mol),
            ("cd", self.cd),
        ] {
            if exp == 1 {
                parts.push(sym.to_string());
            } else if exp != 0 {
                parts.push(format!("{sym}^{exp}"));
            }
        }
        parts.join("*")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn celsius_kelvin_round_trip_exact() {
        let k = Kelvin::from_celsius(Celsius(25.0));
        assert!((k.0 - 298.15).abs() < 1e-9);
        let c = k.to_celsius();
        assert!((c.0 - 25.0).abs() < 1e-9);
    }

    #[test]
    fn ohms_law_and_joule_heating() {
        let v = Volt::from_ohms_law(Ampere(0.002), Ohm(1000.0));
        assert!((v.0 - 2.0).abs() < 1e-12);
        let p = Watt::joule_heating(Ampere(0.002), Ohm(1000.0));
        assert!((p.0 - 0.004).abs() < 1e-12);
    }

    #[test]
    fn tcr_matches_esm_reference_values() {
        // 02 JSON: Cu alpha = 0.0039/K; physics-engine resistanceAtTemp oracle.
        let r = Ohm::at_temperature(Ohm(0.125), 0.0039, Kelvin(1358.0), Kelvin(300.0));
        // Expected ~0.125·(1+0.0039·1058) ≈ 0.6407 Ω — must exceed 4×R0 (fusing regime).
        assert!(r.0 > 0.125 * 4.0 && r.0 < 0.125 * 6.0, "R(T) = {}", r.0);
    }

    #[test]
    fn switching_power_scales_with_v_squared_and_f() {
        let base = Watt::switching(0.35, 1.2e-13, Volt(0.8), 100e6);
        let f2 = Watt::switching(0.35, 1.2e-13, Volt(0.8), 200e6);
        let v2 = Watt::switching(0.35, 1.2e-13, Volt(1.0), 100e6);
        assert!((f2.0 / base.0 - 2.0).abs() < 1e-9, "P ∝ f");
        assert!(
            (v2.0 / base.0 - (1.0 / 0.8_f64).powi(2)).abs() < 1e-9,
            "P ∝ V²"
        );
    }
}
