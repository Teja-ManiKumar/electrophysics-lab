//! 7-state digital logic algebra (`0`, `1`, `X`, `Z`, `L`, `H`, `W`) with
//! drive-strength multi-driver bus resolution and controlling-value gate
//! semantics (Wave 5A / Audit 3.5).
//!
//! Existing `LogicValue` (`Digit(u8) | Z`) remains untouched to preserve
//! bit-exact parity with Phase 0 golden fixtures. `Logic7` extends digital
//! modeling with IEEE-1164-derived strong/weak/high-Z/unknown states, plus a
//! multi-radix strength extension (`MultiRadixState`) for `R` in `2..=16`.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Maximum combinational gates admitted in a single interactive 7-state solve.
pub const MAX_7STATE_GATES: usize = 64;

/// Maximum nets admitted in a single interactive 7-state solve.
pub const MAX_7STATE_NETS: usize = 128;

/// 7-state IEEE-1164-derived logic value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Logic7 {
    /// Strong low (`0`).
    #[serde(rename = "0")]
    Zero,
    /// Strong high (`1`).
    #[serde(rename = "1")]
    One,
    /// Strong unknown / forcing bus contention (`X`).
    #[serde(rename = "X")]
    X,
    /// High-impedance / floating (`Z`).
    #[default]
    #[serde(rename = "Z")]
    Z,
    /// Weak low / pulldown (`L`).
    #[serde(rename = "L")]
    L,
    /// Weak high / pullup (`H`).
    #[serde(rename = "H")]
    H,
    /// Weak unknown / weak bus conflict (`W`).
    #[serde(rename = "W")]
    W,
}

/// Drive strength tier used for multi-driver bus resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveStrength {
    HighZ,
    Weak,
    Strong,
}

impl Logic7 {
    /// Parse a single-character 7-state symbol (`0`, `1`, `X`, `Z`, `L`, `H`, `W`).
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_uppercase().as_str() {
            "0" => Ok(Self::Zero),
            "1" => Ok(Self::One),
            "X" => Ok(Self::X),
            "Z" => Ok(Self::Z),
            "L" => Ok(Self::L),
            "H" => Ok(Self::H),
            "W" => Ok(Self::W),
            other => Err(format!(
                "invalid 7-state logic value '{other}' (expected 0|1|X|Z|L|H|W)"
            )),
        }
    }

    /// Canonical single-character label.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Zero => "0",
            Self::One => "1",
            Self::X => "X",
            Self::Z => "Z",
            Self::L => "L",
            Self::H => "H",
            Self::W => "W",
        }
    }

    /// Drive strength tier of this value.
    pub fn strength(self) -> DriveStrength {
        match self {
            Self::Z => DriveStrength::HighZ,
            Self::L | Self::H | Self::W => DriveStrength::Weak,
            Self::Zero | Self::One | Self::X => DriveStrength::Strong,
        }
    }

    /// Collapse weak/high-Z values into strong 3-valued `X01` logic (`0`, `1`, `X`).
    /// Matches IEEE-1164 `To_X01`: `0|L -> 0`, `1|H -> 1`, `X|Z|W -> X`.
    pub fn to_x01(self) -> Self {
        match self {
            Self::Zero | Self::L => Self::Zero,
            Self::One | Self::H => Self::One,
            Self::X | Self::Z | Self::W => Self::X,
        }
    }

    /// Weaken a value to weak strength (`0 -> L`, `1 -> H`, `X -> W`, `Z -> Z`).
    pub fn weaken(self) -> Self {
        match self {
            Self::Zero | Self::L => Self::L,
            Self::One | Self::H => Self::H,
            Self::X | Self::W => Self::W,
            Self::Z => Self::Z,
        }
    }

    /// Pairwise IEEE-1164 resolution function (commutative, associative, identity = `Z`).
    pub fn resolve_pair(a: Self, b: Self) -> Self {
        use Logic7 as V;
        match (a, b) {
            (V::Z, x) | (x, V::Z) => x,
            // Strong beats Weak
            (V::Zero | V::One | V::X, V::L | V::H | V::W) => a,
            (V::L | V::H | V::W, V::Zero | V::One | V::X) => b,
            // Strong vs Strong
            (V::Zero, V::Zero) => V::Zero,
            (V::One, V::One) => V::One,
            (V::Zero | V::One | V::X, V::Zero | V::One | V::X) => V::X,
            // Weak vs Weak
            (V::L, V::L) => V::L,
            (V::H, V::H) => V::H,
            (V::L | V::H | V::W, V::L | V::H | V::W) => V::W,
        }
    }
}

/// Resolution result for a multi-driver 7-state net.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BusResolution {
    pub value: Logic7,
    pub strength: DriveStrength,
    pub contention: bool,
    pub severity: String,
    pub floating: bool,
    pub driver_count: usize,
}

/// Resolve an arbitrary set of drivers connected to a single 7-state net.
pub fn resolve_bus(drivers: &[Logic7]) -> BusResolution {
    if drivers.is_empty() {
        return BusResolution {
            value: Logic7::Z,
            strength: DriveStrength::HighZ,
            contention: false,
            severity: "floating".into(),
            floating: true,
            driver_count: 0,
        };
    }

    let mut acc = Logic7::Z;
    let mut strong_zero = false;
    let mut strong_one = false;
    let mut strong_x = false;
    let mut weak_low = false;
    let mut weak_high = false;
    let mut weak_w = false;

    for &d in drivers {
        acc = Logic7::resolve_pair(acc, d);
        match d {
            Logic7::Zero => strong_zero = true,
            Logic7::One => strong_one = true,
            Logic7::X => strong_x = true,
            Logic7::L => weak_low = true,
            Logic7::H => weak_high = true,
            Logic7::W => weak_w = true,
            Logic7::Z => {}
        }
    }

    let strong_short = (strong_zero && strong_one) || strong_x;
    let weak_conflict =
        !strong_zero && !strong_one && !strong_x && ((weak_low && weak_high) || weak_w);
    let floating = acc == Logic7::Z;
    let (contention, severity) = if strong_short {
        (true, "strong_short")
    } else if weak_conflict {
        (true, "weak_conflict")
    } else if floating {
        (false, "floating")
    } else {
        (false, "clean")
    };

    BusResolution {
        value: acc,
        strength: acc.strength(),
        contention,
        severity: severity.into(),
        floating,
        driver_count: drivers.len(),
    }
}

/// Strength-extended multi-radix state (`R` in `2..=16`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MultiRadixState {
    Strong { digit: u8 },
    Weak { digit: u8 },
    StrongUnknown,
    WeakUnknown,
    HighZ,
}

/// Resolve multiple drivers on a multi-radix bus of radix `radix` (`2..=16`).
pub fn resolve_multiradix_bus(
    radix: u8,
    drivers: &[MultiRadixState],
) -> Result<(MultiRadixState, bool), String> {
    if !(2..=16).contains(&radix) {
        return Err(format!("radix {radix} out of admitted range 2..=16"));
    }
    let mut strong_digit: Option<u8> = None;
    let mut strong_conflict = false;
    let mut weak_digit: Option<u8> = None;
    let mut weak_conflict = false;

    for &d in drivers {
        match d {
            MultiRadixState::Strong { digit } => {
                if digit >= radix {
                    return Err(format!(
                        "strong digit {digit} out of range for radix {radix}"
                    ));
                }
                match strong_digit {
                    None => strong_digit = Some(digit),
                    Some(prev) if prev != digit => strong_conflict = true,
                    Some(_) => {}
                }
            }
            MultiRadixState::StrongUnknown => strong_conflict = true,
            MultiRadixState::Weak { digit } => {
                if digit >= radix {
                    return Err(format!("weak digit {digit} out of range for radix {radix}"));
                }
                match weak_digit {
                    None => weak_digit = Some(digit),
                    Some(prev) if prev != digit => weak_conflict = true,
                    Some(_) => {}
                }
            }
            MultiRadixState::WeakUnknown => weak_conflict = true,
            MultiRadixState::HighZ => {}
        }
    }

    if strong_conflict {
        Ok((MultiRadixState::StrongUnknown, true))
    } else if let Some(digit) = strong_digit {
        Ok((MultiRadixState::Strong { digit }, false))
    } else if weak_conflict {
        Ok((MultiRadixState::WeakUnknown, true))
    } else if let Some(digit) = weak_digit {
        Ok((MultiRadixState::Weak { digit }, false))
    } else {
        Ok((MultiRadixState::HighZ, false))
    }
}

/// Evaluate a 7-state gate with IEEE-1164 controlling-value semantics.
///
/// Supported ops:
/// - Unary: `NOT`, `BUF`, `WEAK_BUF`, `PULLUP`, `PULLDOWN`
/// - Binary: `AND`, `OR`, `NAND`, `NOR`, `XOR`, `XNOR`, `TRISTATE` (`inputs = [data, enable]`), `RESOLVE`
/// - Ternary: `MUX2` (`inputs = [sel, d0, d1]`)
pub fn eval_gate7(op: &str, inputs: &[Logic7]) -> Result<Logic7, String> {
    use Logic7 as V;
    let name = op.trim().to_ascii_uppercase();
    match name.as_str() {
        "NOT" => {
            let a = *inputs.first().ok_or("NOT requires 1 input")?;
            Ok(match a.to_x01() {
                V::Zero => V::One,
                V::One => V::Zero,
                _ => V::X,
            })
        }
        "BUF" => {
            let a = *inputs.first().ok_or("BUF requires 1 input")?;
            Ok(a.to_x01())
        }
        "WEAK_BUF" => {
            let a = *inputs.first().ok_or("WEAK_BUF requires 1 input")?;
            Ok(match a.to_x01() {
                V::Zero => V::L,
                V::One => V::H,
                _ => V::W,
            })
        }
        "PULLUP" => {
            let a = inputs.first().copied().unwrap_or(V::Z);
            Ok(Logic7::resolve_pair(a, V::H))
        }
        "PULLDOWN" => {
            let a = inputs.first().copied().unwrap_or(V::Z);
            Ok(Logic7::resolve_pair(a, V::L))
        }
        "AND" => {
            if inputs.len() < 2 {
                return Err("AND requires 2 inputs".into());
            }
            let a = inputs[0].to_x01();
            let b = inputs[1].to_x01();
            Ok(if a == V::Zero || b == V::Zero {
                V::Zero
            } else if a == V::One && b == V::One {
                V::One
            } else {
                V::X
            })
        }
        "NAND" => {
            let y = eval_gate7("AND", inputs)?;
            eval_gate7("NOT", &[y])
        }
        "OR" => {
            if inputs.len() < 2 {
                return Err("OR requires 2 inputs".into());
            }
            let a = inputs[0].to_x01();
            let b = inputs[1].to_x01();
            Ok(if a == V::One || b == V::One {
                V::One
            } else if a == V::Zero && b == V::Zero {
                V::Zero
            } else {
                V::X
            })
        }
        "NOR" => {
            let y = eval_gate7("OR", inputs)?;
            eval_gate7("NOT", &[y])
        }
        "XOR" => {
            if inputs.len() < 2 {
                return Err("XOR requires 2 inputs".into());
            }
            let a = inputs[0].to_x01();
            let b = inputs[1].to_x01();
            Ok(match (a, b) {
                (V::Zero, V::Zero) | (V::One, V::One) => V::Zero,
                (V::Zero, V::One) | (V::One, V::Zero) => V::One,
                _ => V::X,
            })
        }
        "XNOR" => {
            let y = eval_gate7("XOR", inputs)?;
            eval_gate7("NOT", &[y])
        }
        "TRISTATE" => {
            if inputs.len() < 2 {
                return Err("TRISTATE requires [data, enable] inputs".into());
            }
            let data = inputs[0];
            let en = inputs[1].to_x01();
            Ok(match en {
                V::Zero => V::Z,
                V::One => data.to_x01(),
                _ => V::X,
            })
        }
        "RESOLVE" => Ok(resolve_bus(inputs).value),
        "MUX2" => {
            if inputs.len() < 3 {
                return Err("MUX2 requires [sel, d0, d1] inputs".into());
            }
            let sel = inputs[0].to_x01();
            let d0 = inputs[1].to_x01();
            let d1 = inputs[2].to_x01();
            Ok(match sel {
                V::Zero => d0,
                V::One => d1,
                _ => {
                    if d0 == d1 {
                        d0
                    } else {
                        V::X
                    }
                }
            })
        }
        other => Err(format!("unsupported 7-state gate op '{other}'")),
    }
}

/// Gate descriptor in a 7-state combinational multi-driver netlist.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Gate7Spec {
    pub id: String,
    pub op: String,
    pub inputs: Vec<String>,
    pub output_net: String,
}

/// Result of simulating a 7-state multi-driver combinational network.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Network7Result {
    pub nets: BTreeMap<String, BusResolution>,
    pub contentions: Vec<String>,
    pub floating_nets: Vec<String>,
    pub iterations: usize,
}

/// Simulate a 7-state combinational network with arbitrary multi-driver buses,
/// pullup/pulldown resistors, and tristate buffers.
///
/// Fails closed if the network exceeds budgets, references an unknown op, or
/// fails to converge (combinational oscillation).
pub fn simulate_7state_network(
    primary_inputs: &BTreeMap<String, Logic7>,
    gates: &[Gate7Spec],
) -> Result<Network7Result, String> {
    if gates.len() > MAX_7STATE_GATES {
        return Err(format!(
            "7-state network exceeds {MAX_7STATE_GATES}-gate budget ({} gates)",
            gates.len()
        ));
    }

    let mut all_nets: HashSet<String> = primary_inputs.keys().cloned().collect();
    for g in gates {
        if g.id.trim().is_empty() || g.output_net.trim().is_empty() {
            return Err("7-state gate requires non-empty id and outputNet".into());
        }
        all_nets.insert(g.output_net.clone());
        for inp in &g.inputs {
            all_nets.insert(inp.clone());
        }
    }
    if all_nets.len() > MAX_7STATE_NETS {
        return Err(format!(
            "7-state network exceeds {MAX_7STATE_NETS}-net budget ({} nets)",
            all_nets.len()
        ));
    }

    let mut net_values: HashMap<String, Logic7> = HashMap::new();
    for net in &all_nets {
        let init = primary_inputs.get(net).copied().unwrap_or(Logic7::Z);
        net_values.insert(net.clone(), init);
    }

    let max_iters = gates.len().saturating_add(4).min(80);
    let mut converged = false;
    let mut iterations = 0usize;
    let mut final_resolutions: BTreeMap<String, BusResolution> = BTreeMap::new();

    for iter in 1..=max_iters {
        iterations = iter;
        let mut drivers_by_net: BTreeMap<String, Vec<Logic7>> = BTreeMap::new();
        for net in &all_nets {
            drivers_by_net.insert(net.clone(), Vec::new());
        }
        for (net, &val) in primary_inputs {
            if let Some(slot) = drivers_by_net.get_mut(net) {
                slot.push(val);
            }
        }

        for g in gates {
            let mut in_vals = Vec::with_capacity(g.inputs.len());
            for inp in &g.inputs {
                in_vals.push(*net_values.get(inp).unwrap_or(&Logic7::Z));
            }
            let y = eval_gate7(&g.op, &in_vals)?;
            if let Some(slot) = drivers_by_net.get_mut(&g.output_net) {
                slot.push(y);
            }
        }

        let mut changed = false;
        let mut next_res: BTreeMap<String, BusResolution> = BTreeMap::new();
        for (net, drivers) in &drivers_by_net {
            let res = resolve_bus(drivers);
            let prev = net_values.get(net).copied().unwrap_or(Logic7::Z);
            if res.value != prev {
                changed = true;
                net_values.insert(net.clone(), res.value);
            }
            next_res.insert(net.clone(), res);
        }

        final_resolutions = next_res;
        if !changed {
            converged = true;
            break;
        }
    }

    if !converged {
        return Err(
            "7-state network failed to converge (combinational feedback oscillation refused fail-closed)"
                .into(),
        );
    }

    let contentions = final_resolutions
        .iter()
        .filter(|(_, r)| r.contention)
        .map(|(n, _)| n.clone())
        .collect();
    let floating_nets = final_resolutions
        .iter()
        .filter(|(_, r)| r.floating)
        .map(|(n, _)| n.clone())
        .collect();

    Ok(Network7Result {
        nets: final_resolutions,
        contentions,
        floating_nets,
        iterations,
    })
}
/// One strength-tagged multi-radix driver connected to a shared radix-R bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiRadixDriver {
    /// Driven radix digit `0..radix`, or `None` for unknown (`X`) when active.
    pub digit: Option<u8>,
    pub strength: DriveStrength,
}

impl MultiRadixDriver {
    /// Convert this `(digit, strength)` driver into its canonical `MultiRadixState`.
    #[must_use]
    pub fn to_state(self) -> MultiRadixState {
        match (self.strength, self.digit) {
            (DriveStrength::HighZ, _) => MultiRadixState::HighZ,
            (DriveStrength::Strong, Some(digit)) => MultiRadixState::Strong { digit },
            (DriveStrength::Strong, None) => MultiRadixState::StrongUnknown,
            (DriveStrength::Weak, Some(digit)) => MultiRadixState::Weak { digit },
            (DriveStrength::Weak, None) => MultiRadixState::WeakUnknown,
        }
    }
}

/// Resolution result for a strength-tagged multi-radix bus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiRadixBusReport {
    pub resolved: MultiRadixState,
    pub contention: bool,
    pub active_drivers: usize,
    pub winning_strength: DriveStrength,
}

/// Resolve a shared radix-R bus with explicit `DriveStrength` dominance (`Strong > Weak > HighZ`).
/// Strong drivers override weak pull-ups/pull-downs cleanly; equal-strength conflicting digits
/// resolve to `StrongUnknown` / `WeakUnknown` with `contention = true`.
pub fn resolve_multiradix_strength_bus(
    radix: u8,
    drivers: &[MultiRadixDriver],
) -> Result<MultiRadixBusReport, String> {
    let states: Vec<MultiRadixState> = drivers.iter().map(|d| d.to_state()).collect();
    let active_drivers = states
        .iter()
        .filter(|&&s| s != MultiRadixState::HighZ)
        .count();
    let (resolved, contention) = resolve_multiradix_bus(radix, &states)?;
    let winning_strength = match resolved {
        MultiRadixState::Strong { .. } | MultiRadixState::StrongUnknown => DriveStrength::Strong,
        MultiRadixState::Weak { .. } | MultiRadixState::WeakUnknown => DriveStrength::Weak,
        MultiRadixState::HighZ => DriveStrength::HighZ,
    };
    Ok(MultiRadixBusReport {
        resolved,
        contention,
        active_drivers,
        winning_strength,
    })
}

/// Decode a physical node voltage `v_node` against verified inter-level `[V_IL,k, V_IH,k]`
/// transition windows: voltages inside an indeterminate transition window decode to
/// `StrongUnknown` / `WeakUnknown` rather than silently snapping to an invalid symbol.
#[must_use]
pub fn voltage_to_multiradix_state_with_margins(
    v_node: f64,
    boundaries: &[crate::radix::InterLevelMargin],
    strength: DriveStrength,
) -> MultiRadixState {
    let unknown = match strength {
        DriveStrength::Strong => MultiRadixState::StrongUnknown,
        DriveStrength::Weak => MultiRadixState::WeakUnknown,
        DriveStrength::HighZ => return MultiRadixState::HighZ,
    };
    if !v_node.is_finite() {
        return unknown;
    }
    let make_digit = |digit: u8| match strength {
        DriveStrength::Strong => MultiRadixState::Strong { digit },
        DriveStrength::Weak => MultiRadixState::Weak { digit },
        DriveStrength::HighZ => MultiRadixState::HighZ,
    };
    for b in boundaries {
        if v_node <= b.v_il_k_v {
            return make_digit(b.level_k - 1);
        }
        if v_node < b.v_ih_k_v {
            return unknown;
        }
    }
    make_digit(boundaries.len() as u8)
}
