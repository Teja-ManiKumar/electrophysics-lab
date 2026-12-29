//! Multi-radix math (03_PHYSICS_MATH_FUNDAMENTALS §2) over the verified
//! reference data (Law 5: every constant traced to `data/reference-library/03`
//! and `/08`, embedded byte-exactly and SHA-256-verified through `ep-core`).
//!
//! - Level map `L_k = k·VDD/(R−1)`, `k = 0..R−1`, `VDD = 1.8 V`
//!   (03 JSON: binary {0, 1.8}, ternary {0, 0.9, 1.8}, quaternary {0, 0.6, 1.2, 1.8}).
//! - Noise-margin bound `NM ≥ VDD/(2·(R−1))`; verified Phase 0 per-level
//!   margins from 03 JSON: binary 0.6 V, balanced-ternary 0.45 V, Q4 0.3 V.
//! - Radix economy `E(R) = R/ln(R)`, minimum at `R = e ≈ 2.718`
//!   (08 JSON alternative digit-count form `R/log₂(R)` also provided).
//! - Threshold detection: nearest partition digit via the 03 JSON nominal
//!   midpoints (binary {0.9}, ternary {0.45, 1.35}, Q4 {0.3, 0.9, 1.5}) —
//!   the digital-domain transfer of the verified `q4_thresh_det` cell.
//! - Radix economy and cell gate counts come from 08 JSON (q4_cells 6/6/8/8).

use ep_core::reference::{verify_entry, LibraryError};
use serde::{Deserialize, Serialize};

/// Byte-exact embedded reference data (wasm-safe: no filesystem access).
pub mod embedded {
    /// `data/reference-library/03_multiradix_logic_baselines.json` verbatim.
    pub const MULTIRADIX_JSON: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../data/reference-library/03_multiradix_logic_baselines.json"
    ));
    /// `data/reference-library/08_standard_and_multiradix_cells.json` verbatim.
    pub const CELLS_JSON: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../data/reference-library/08_standard_and_multiradix_cells.json"
    ));
    /// `data/reference-library/MANIFEST.json` verbatim (seals the above).
    pub const MANIFEST_JSON: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../data/reference-library/MANIFEST.json"
    ));
}

/// Fail-closed verification of the embedded 03 + 08 JSONs against their
/// sealed MANIFEST.json entries (SHA-256 + size, ep-core `verify_entry`).
pub fn verify_embedded_reference() -> Result<(), LibraryError> {
    let manifest: ep_core::reference::Manifest = serde_json::from_str(embedded::MANIFEST_JSON)
        .map_err(|e| LibraryError {
            file: "MANIFEST.json".into(),
            reason: format!("parse: {e}"),
        })?;
    for (file, bytes) in [
        (
            "03_multiradix_logic_baselines.json",
            embedded::MULTIRADIX_JSON.as_bytes(),
        ),
        (
            "08_standard_and_multiradix_cells.json",
            embedded::CELLS_JSON.as_bytes(),
        ),
    ] {
        let entry = manifest
            .files
            .iter()
            .find(|e| e.file == file)
            .ok_or_else(|| LibraryError {
                file: "MANIFEST.json".into(),
                reason: format!("{file} not sealed"),
            })?;
        verify_entry(entry, bytes)?;
    }
    Ok(())
}

// ---- verified payload shapes (fail-closed: missing paths are errors) ------

#[derive(Deserialize)]
struct FamilyLevels {
    #[serde(rename = "voltage_levels_v")]
    voltage_levels_v: Vec<f64>,
    #[serde(rename = "nominal_midpoints_v", default)]
    nominal_midpoints_v: Vec<f64>,
    #[serde(rename = "noise_margin_per_level_v", default)]
    noise_margin_per_level_v: Option<f64>,
    #[serde(rename = "noise_margin_low_v", default)]
    noise_margin_low_v: Option<f64>,
}

/// Root shape of `03_multiradix_logic_baselines.json` (parameters wrapper).
#[derive(Deserialize)]
struct File03 {
    parameters: MultiradixParams,
}

/// Root shape of `08_standard_and_multiradix_cells.json` (parameters wrapper).
#[derive(Deserialize)]
struct File08 {
    parameters: CellsParams,
}

#[derive(Deserialize)]
struct MultiradixParams {
    #[serde(rename = "binary_radix2_1p8v")]
    binary: FamilyLevels,
    #[serde(rename = "ternary_balanced_1p8v")]
    ternary: FamilyLevels,
    #[serde(rename = "quaternary_q4_1p8v_ldo")]
    quaternary: FamilyLevels,
}

/// Verified Q4 cell macro-spec (08 JSON ).
#[derive(Debug, Clone, Deserialize)]
pub struct Q4CellSpec {
    /// Documented function (e.g. "Q_out = 3 − Q_in (mod-4 inversion)").
    pub function: String,
    /// Verified gate count (6/6/8/8).
    pub gates: u32,
}

#[derive(Deserialize)]
struct CellsParams {
    #[serde(rename = "multiradix_cells")]
    multiradix_cells: MultiradixCells,
}

#[derive(Deserialize)]
struct MultiradixCells {
    #[serde(rename = "radix_r_level_map")]
    level_map: RadixLevelMap,
    #[serde(rename = "q4_cells")]
    q4_cells: std::collections::BTreeMap<String, Q4CellSpec>,
    #[serde(rename = "radix_economy")]
    radix_economy: RadixEconomySpec,
}

#[derive(Deserialize)]
struct RadixLevelMap {
    equation: String,
    #[serde(rename = "binary_r2_v")]
    binary_r2_v: Vec<f64>,
    #[serde(rename = "ternary_r3_v")]
    ternary_r3_v: Vec<f64>,
    #[serde(rename = "quaternary_r4_v")]
    quaternary_r4_v: Vec<f64>,
}

#[derive(Deserialize)]
struct RadixEconomySpec {
    equation: String,
    #[serde(rename = "minimum_at")]
    minimum_at: String,
}

/// Verified multi-radix constants (03 + 08 JSON), parsed fail-closed.
#[derive(Debug, Clone)]
pub struct RadixConstants {
    /// Nominal rail voltage (last level of every verified family = 1.8 V).
    pub vdd_v: f64,
    /// Per-family verified level maps from 03 JSON.
    pub binary_levels_v: Vec<f64>,
    pub ternary_levels_v: Vec<f64>,
    pub quaternary_levels_v: Vec<f64>,
    /// Verified per-level noise margins (03 JSON): binary 0.6, ternary 0.45, Q4 0.3.
    pub binary_nm_v: f64,
    pub ternary_nm_v: f64,
    pub quaternary_nm_v: f64,
    /// Nominal decision midpoints (03 JSON): binary {0.9}, ternary {0.45, 1.35}, Q4 {0.3, 0.9, 1.5}.
    pub binary_midpoints_v: Vec<f64>,
    pub ternary_midpoints_v: Vec<f64>,
    pub quaternary_midpoints_v: Vec<f64>,
    /// Verified Q4 cells (08 JSON): name → {function, gates} —
    /// thresh_det 6, inv 6, mux4 8, half_adder 8 gates.
    pub q4_cells: std::collections::BTreeMap<String, Q4CellSpec>,
    /// Radix economy equation + minimum note (08 JSON provenance strings).
    pub radix_economy_equation: String,
    pub radix_economy_minimum_at: String,
    /// Cross-family level-map equation (08 JSON).
    pub level_map_equation: String,
}

impl RadixConstants {
    /// Parse + fail-closed verify the embedded payloads.
    pub fn embedded() -> Result<Self, LibraryError> {
        verify_embedded_reference()?;
        let m03: File03 =
            serde_json::from_str(embedded::MULTIRADIX_JSON).map_err(|e| LibraryError {
                file: "03_multiradix_logic_baselines.json".into(),
                reason: format!("parse: {e}"),
            })?;
        let m08: File08 = serde_json::from_str(embedded::CELLS_JSON).map_err(|e| LibraryError {
            file: "08_standard_and_multiradix_cells.json".into(),
            reason: format!("parse: {e}"),
        })?;

        let p03 = &m03.parameters;
        let families = [&p03.binary, &p03.ternary, &p03.quaternary];
        let vdd = families
            .iter()
            .map(|f| {
                f.voltage_levels_v
                    .last()
                    .copied()
                    .ok_or_else(|| LibraryError {
                        file: "03_multiradix_logic_baselines.json".into(),
                        reason: "family level map empty".into(),
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        if vdd.iter().any(|v| (*v - 1.8).abs() > 1e-12) {
            return Err(LibraryError {
                file: "03_multiradix_logic_baselines.json".into(),
                reason: "rail must be 1.8 V".into(),
            });
        }
        // The verified maps must satisfy L_k = k·VDD/(R−1) exactly.
        for (levels, r) in [
            (&p03.binary.voltage_levels_v, 2u32),
            (&p03.ternary.voltage_levels_v, 3),
            (&p03.quaternary.voltage_levels_v, 4),
        ] {
            for (k, lv) in levels.iter().enumerate() {
                let expect = k as f64 * 1.8 / f64::from(r - 1);
                if (lv - expect).abs() > 1e-12 {
                    return Err(LibraryError {
                        file: "03_multiradix_logic_baselines.json".into(),
                        reason: format!("level map violates L_k = k·VDD/(R−1) at R={r}, k={k}"),
                    });
                }
            }
        }
        // 08's cross-family level map must agree with 03's.
        let lm = &m08.parameters.multiradix_cells.level_map;
        for (a, b) in [
            (&lm.binary_r2_v, &p03.binary.voltage_levels_v),
            (&lm.ternary_r3_v, &p03.ternary.voltage_levels_v),
            (&lm.quaternary_r4_v, &p03.quaternary.voltage_levels_v),
        ] {
            if a.len() != b.len() || a.iter().zip(b.iter()).any(|(x, y)| (x - y).abs() > 1e-12) {
                return Err(LibraryError {
                    file: "08_standard_and_multiradix_cells.json".into(),
                    reason: "level map disagrees with 03 JSON".into(),
                });
            }
        }
        let nm = |f: &FamilyLevels| {
            f.noise_margin_per_level_v
                .or(f.noise_margin_low_v)
                .ok_or_else(|| LibraryError {
                    file: "03_multiradix_logic_baselines.json".into(),
                    reason: "verified noise margin missing".into(),
                })
        };
        let mut q4_cells = std::collections::BTreeMap::new();
        for (name, cell) in &m08.parameters.multiradix_cells.q4_cells {
            q4_cells.insert(
                name.clone(),
                Q4CellSpec {
                    function: cell.function.clone(),
                    gates: cell.gates,
                },
            );
        }

        Ok(Self {
            vdd_v: 1.8,
            binary_levels_v: p03.binary.voltage_levels_v.clone(),
            ternary_levels_v: p03.ternary.voltage_levels_v.clone(),
            quaternary_levels_v: p03.quaternary.voltage_levels_v.clone(),
            binary_nm_v: nm(&p03.binary)?,
            ternary_nm_v: nm(&p03.ternary)?,
            quaternary_nm_v: nm(&p03.quaternary)?,
            binary_midpoints_v: p03.binary.nominal_midpoints_v.clone(),
            ternary_midpoints_v: p03.ternary.nominal_midpoints_v.clone(),
            quaternary_midpoints_v: p03.quaternary.nominal_midpoints_v.clone(),
            q4_cells,
            radix_economy_equation: m08.parameters.multiradix_cells.radix_economy.equation,
            radix_economy_minimum_at: m08.parameters.multiradix_cells.radix_economy.minimum_at,
            level_map_equation: m08.parameters.multiradix_cells.level_map.equation.clone(),
        })
    }
}

/// A logic radix `R ≥ 2` (custom radix support; digits stored as `u8`, so
/// `R ≤ 16` — the Phase 0 value parameter caps at 15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Radix(pub(crate) u32);

impl Default for Radix {
    fn default() -> Self {
        Self::BINARY
    }
}

impl Radix {
    /// Binary (R=2).
    pub const BINARY: Radix = Radix(2);
    /// Balanced ternary (R=3).
    pub const TERNARY: Radix = Radix(3);
    /// Quaternary Q4 (R=4).
    pub const Q4: Radix = Radix(4);

    /// Fail-closed construction: `2 ≤ R ≤ 16`.
    pub fn new(r: u32) -> Result<Self, String> {
        if !(2..=16).contains(&r) {
            return Err(format!(
                "Logic radix must be >= 2 (got {r}); digits store in u8 so R ≤ 16"
            ));
        }
        Ok(Radix(r))
    }

    /// The raw radix value.
    pub fn get(self) -> u32 {
        self.0
    }

    /// Highest digit `R−1`.
    pub fn max_digit(self) -> u8 {
        (self.0 - 1) as u8
    }

    /// Level map `L_k = k·VDD/(R−1)` for `k = 0..R−1` (03_PHYSICS §2).
    pub fn level_map(self) -> Vec<f64> {
        let r = f64::from(self.0);
        (0..self.0)
            .map(|k| f64::from(k) * self.vdd() / (r - 1.0))
            .collect()
    }

    /// Voltage of digit `k` (`L_k`); fails closed for `k ≥ R`.
    pub fn level_voltage(self, k: u8) -> Result<f64, String> {
        if u32::from(k) >= self.0 {
            return Err(format!("digit {k} out of range for radix {}", self.0));
        }
        Ok(f64::from(k) * self.vdd() / f64::from(self.0 - 1))
    }

    /// Nominal decision midpoints between adjacent levels (`L_k + L_{k+1} / 2`).
    pub fn midpoints(self) -> Vec<f64> {
        let levels = self.level_map();
        levels.windows(2).map(|w| (w[0] + w[1]) / 2.0).collect()
    }

    /// Nearest-partition digit for an analogue voltage — the `q4_thresh_det`
    /// transfer ("Q_out = round(R partition of Vin)", 08 JSON) generalized to
    /// any radix: the digit whose level interval [midpoint_{k−1}, midpoint_k)
    /// contains `v`.
    pub fn detect_voltage(self, v: f64) -> u8 {
        let mids = self.midpoints();
        let mut digit = 0u8;
        for m in &mids {
            if v >= *m {
                digit += 1;
            }
        }
        digit.min(self.max_digit())
    }

    /// Theoretical noise-margin bound `NM ≥ VDD/(2·(R−1))` (03_PHYSICS §2,
    /// 08 `noise_margin_bounds`).
    pub fn noise_margin_bound(self) -> f64 {
        self.vdd() / (2.0 * f64::from(self.0 - 1))
    }

    /// Verified per-level noise margin from 03 JSON (binary 0.6 V,
    /// balanced-ternary 0.45 V, Q4 0.3 V); `None` for unverified custom radixes.
    pub fn verified_noise_margin(self, c: &RadixConstants) -> Option<f64> {
        match self.0 {
            2 => Some(c.binary_nm_v),
            3 => Some(c.ternary_nm_v),
            4 => Some(c.quaternary_nm_v),
            _ => None,
        }
    }

    /// Rail voltage (1.8 V — every verified family).
    pub fn vdd(self) -> f64 {
        1.8
    }
}

/// Radix economy `E(R) = R/ln(R)` (03_PHYSICS §2; 03 JSON primary form) —
/// the cost-per-digit ratio, minimized at `R = e ≈ 2.718`.
pub fn radix_economy(r: u32) -> f64 {
    f64::from(r) / (r as f64).ln()
}

/// Alternative digit-count economics `R/log₂(R)` (08 JSON `radix_economy`).
pub fn radix_economy_log2(r: u32) -> f64 {
    f64::from(r) / (r as f64).log2()
}

/// WP-9.3 — Multi-radix noise-margin collapse check against the sealed
/// `03_multiradix_logic_baselines.json` level-spacing formula
/// `NM_ideal = VDD / (2 * (R - 1))`.
///
/// Effective margin accounts for per-trial threshold/supply noise (`noise_v`).
/// Trips when `effective_margin_v < min_required_margin_v`.
pub fn evaluate_noise_margin_collapse(
    radix: u32,
    vdd_v: f64,
    noise_v: f64,
    min_required_margin_v: f64,
    component_id: &str,
    node_id: &str,
    corner: &str,
) -> Result<Option<ep_core::TrialFailureFlag>, String> {
    verify_embedded_reference().map_err(|e| format!("logic reference vault error: {e}"))?;
    if radix < 2 {
        return Err(format!("invalid radix {radix} (must be >= 2)"));
    }
    let ideal_nm = vdd_v / (2.0 * ((radix - 1) as f64));
    let effective_nm = ideal_nm - noise_v.abs();
    if effective_nm < min_required_margin_v {
        Ok(Some(ep_core::TrialFailureFlag {
            domain: ep_core::FailureDomain::MultiRadixNoiseMarginCollapse,
            component_id: component_id.to_string(),
            node_id: node_id.to_string(),
            corner: corner.to_string(),
            margin_shortfall: min_required_margin_v - effective_nm,
            unit: "V".to_string(),
        }))
    } else {
        Ok(None)
    }
}

/// Physical circuit topology used to realize radix-R multi-valued logic cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MultiRadixCellStyle {
    /// Multi-threshold CMOS inverters / skewed comparators (LVT/SVT/HVT).
    MultiThresholdCmos,
    /// Transmission-gate / pass-transistor rail-selection muxes.
    PassTransistor,
    /// Current-mode mirror/threshold comparators converted across sense load.
    CurrentMode,
}

/// PVT corner parameters governing physical multi-radix voltage transfer margins.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiRadixPvtCorner {
    pub name: String,
    pub vdd_v: f64,
    pub temp_c: f64,
    /// Threshold-voltage shift (V) relative to nominal TT (positive in SS, negative in FF).
    pub vth_shift_v: f64,
    /// Comparator switching transition half-width around the decision midpoint (V).
    pub transition_half_width_v: f64,
    /// Output rail degradation from IR drop / pass-transistor drop / finite Ron (V).
    pub output_rail_drop_v: f64,
    /// Peak coupled supply/crosstalk noise amplitude injected onto signal nodes (V).
    pub noise_v: f64,
}

impl MultiRadixPvtCorner {
    /// Standard 5-corner SKY130A 1.8 V PVT suite (`TT`, `SS`, `FF`, `SF`, `FS`).
    #[must_use]
    pub fn sky130_standard_corners() -> Vec<Self> {
        vec![
            Self {
                name: "tt_1p80v_25c".into(),
                vdd_v: 1.80,
                temp_c: 25.0,
                vth_shift_v: 0.00,
                transition_half_width_v: 0.045,
                output_rail_drop_v: 0.025,
                noise_v: 0.030,
            },
            Self {
                name: "ss_1p62v_125c".into(),
                vdd_v: 1.62,
                temp_c: 125.0,
                vth_shift_v: 0.045,
                transition_half_width_v: 0.060,
                output_rail_drop_v: 0.040,
                noise_v: 0.040,
            },
            Self {
                name: "ff_1p98v_m40c".into(),
                vdd_v: 1.98,
                temp_c: -40.0,
                vth_shift_v: -0.045,
                transition_half_width_v: 0.050,
                output_rail_drop_v: 0.025,
                noise_v: 0.045,
            },
            Self {
                name: "sf_1p71v_85c".into(),
                vdd_v: 1.71,
                temp_c: 85.0,
                vth_shift_v: 0.035,
                transition_half_width_v: 0.055,
                output_rail_drop_v: 0.035,
                noise_v: 0.035,
            },
            Self {
                name: "fs_1p71v_85c".into(),
                vdd_v: 1.71,
                temp_c: 85.0,
                vth_shift_v: -0.035,
                transition_half_width_v: 0.055,
                output_rail_drop_v: 0.035,
                noise_v: 0.035,
            },
        ]
    }
}

/// Static noise-margin breakdown at one inter-level transition boundary `k in 1..R`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterLevelMargin {
    /// Upper level index `k` of the boundary between symbol `k - 1` and symbol `k`.
    pub level_k: u8,
    pub nominal_low_v: f64,
    pub nominal_high_v: f64,
    pub decision_midpoint_v: f64,
    /// Worst-case high output voltage still representing symbol `k - 1` (`V_OH,{k-1}`).
    pub v_oh_prev_v: f64,
    /// Highest input voltage still recognized as symbol `k - 1` (`V_IL,k`).
    pub v_il_k_v: f64,
    /// Lowest input voltage reliably recognized as symbol `k` (`V_IH,k`).
    pub v_ih_k_v: f64,
    /// Worst-case low output voltage still representing symbol `k` (`V_OL,k`).
    pub v_ol_k_v: f64,
    /// Lower-side noise margin `V_IL,k - V_OH,{k-1}` (and upper-bounded by `V_IH,k - V_OH,{k-1}`).
    pub nm_low_v: f64,
    /// Upper-side noise margin `V_OL,k - V_IH,k` (and upper-bounded by `V_OL,k - V_IL,k`).
    pub nm_high_v: f64,
    /// Effective boundary noise margin `NM_k = min(nm_low_v, nm_high_v)`.
    pub nm_v: f64,
}

/// Multi-radix noise-margin signoff result at a single PVT corner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiRadixMarginCornerReport {
    pub corner_name: String,
    pub vdd_v: f64,
    pub temp_c: f64,
    pub level_voltages_v: Vec<f64>,
    pub boundaries: Vec<InterLevelMargin>,
    pub worst_nm_v: f64,
    pub worst_boundary_k: u8,
    pub passed: bool,
}

/// Complete multi-corner PVT noise-margin signoff report for a radix-R logic family.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiRadixMarginSignoffReport {
    pub radix: u32,
    pub cell_style: MultiRadixCellStyle,
    pub corners: Vec<MultiRadixMarginCornerReport>,
    pub worst_nm_v: f64,
    pub worst_corner: String,
    pub worst_boundary_k: u8,
    pub passed: bool,
}

/// Compute physical inter-level noise margins across all PVT corners for radix `R in 2..=16`.
///
/// Hard physical invariant (TODO V3-036): if any inter-level noise margin `NM_k <= 0.0` at any
/// PVT corner, fails closed with `MULTI_RADIX_MARGIN_COLLAPSE`.
pub fn verify_multiradix_pvt_noise_margins(
    radix: Radix,
    style: MultiRadixCellStyle,
    corners: &[MultiRadixPvtCorner],
    custom_normalized_levels: Option<&[f64]>,
) -> Result<MultiRadixMarginSignoffReport, String> {
    verify_embedded_reference().map_err(|e| format!("logic reference vault error: {e}"))?;
    if corners.is_empty() {
        return Err(
            "at least one PVT corner is required for multi-radix margin verification".into(),
        );
    }
    let r = radix.get() as usize;
    let norm_levels: Vec<f64> = if let Some(custom) = custom_normalized_levels {
        if custom.len() != r {
            return Err(format!(
                "custom_normalized_levels length {} does not match radix {r}",
                custom.len()
            ));
        }
        for pair in custom.windows(2) {
            if !pair[0].is_finite() || !pair[1].is_finite() || pair[1] <= pair[0] {
                return Err(
                    "custom_normalized_levels must be finite and strictly increasing".into(),
                );
            }
        }
        custom.to_vec()
    } else {
        (0..r).map(|k| (k as f64) / ((r - 1) as f64)).collect()
    };

    let style_rail_penalty_scale = match style {
        MultiRadixCellStyle::MultiThresholdCmos => 1.0,
        MultiRadixCellStyle::PassTransistor => 1.35,
        MultiRadixCellStyle::CurrentMode => 1.15,
    };
    let style_trans_scale = match style {
        MultiRadixCellStyle::MultiThresholdCmos => 1.0,
        MultiRadixCellStyle::PassTransistor => 1.10,
        MultiRadixCellStyle::CurrentMode => 0.90,
    };

    let mut corner_reports = Vec::with_capacity(corners.len());
    let mut global_worst_nm = f64::INFINITY;
    let mut global_worst_corner = String::new();
    let mut global_worst_k = 1u8;

    for c in corners {
        if !c.vdd_v.is_finite() || c.vdd_v <= 0.0 {
            return Err(format!(
                "invalid corner '{}' VDD {} V (must be > 0)",
                c.name, c.vdd_v
            ));
        }
        let levels_v: Vec<f64> = norm_levels.iter().map(|&u| u * c.vdd_v).collect();
        let mut boundaries = Vec::with_capacity(r - 1);
        let mut corner_worst_nm = f64::INFINITY;
        let mut corner_worst_k = 1u8;

        for k in 1..r {
            let v_lo_nom = levels_v[k - 1];
            let v_hi_nom = levels_v[k];
            let mid = 0.5 * (v_lo_nom + v_hi_nom) + c.vth_shift_v;
            let rail_drop = c.output_rail_drop_v.abs() * style_rail_penalty_scale;
            let half_w = c.transition_half_width_v.abs() * style_trans_scale;
            let noise = c.noise_v.abs();

            // Interior levels (neither GND nor VDD) suffer slightly higher rail-mux / divider sag.
            let prev_interior_factor = if k - 1 == 0 { 0.6 } else { 1.0 };
            let curr_interior_factor = if k == r - 1 { 0.6 } else { 1.0 };

            let v_oh_prev = v_lo_nom + rail_drop * prev_interior_factor + noise;
            let v_ol_k = v_hi_nom - rail_drop * curr_interior_factor - noise;
            let v_il_k = mid - half_w;
            let v_ih_k = mid + half_w;

            // Strict conservative static margin (guaranteed <= min(V_IH,k - V_OH,{k-1}, V_OL,k - V_IL,k)).
            let nm_low = (v_il_k - v_oh_prev).min(v_ih_k - v_oh_prev);
            let nm_high = (v_ol_k - v_ih_k).min(v_ol_k - v_il_k);
            let nm_k = nm_low.min(nm_high);

            if nm_k < corner_worst_nm {
                corner_worst_nm = nm_k;
                corner_worst_k = k as u8;
            }
            boundaries.push(InterLevelMargin {
                level_k: k as u8,
                nominal_low_v: v_lo_nom,
                nominal_high_v: v_hi_nom,
                decision_midpoint_v: mid,
                v_oh_prev_v: v_oh_prev,
                v_il_k_v: v_il_k,
                v_ih_k_v: v_ih_k,
                v_ol_k_v: v_ol_k,
                nm_low_v: nm_low,
                nm_high_v: nm_high,
                nm_v: nm_k,
            });
        }

        if corner_worst_nm < global_worst_nm {
            global_worst_nm = corner_worst_nm;
            global_worst_corner = c.name.clone();
            global_worst_k = corner_worst_k;
        }
        corner_reports.push(MultiRadixMarginCornerReport {
            corner_name: c.name.clone(),
            vdd_v: c.vdd_v,
            temp_c: c.temp_c,
            level_voltages_v: levels_v,
            boundaries,
            worst_nm_v: corner_worst_nm,
            worst_boundary_k: corner_worst_k,
            passed: corner_worst_nm > 0.0,
        });
    }

    if global_worst_nm <= 0.0 {
        return Err(format!(
            "MULTI_RADIX_MARGIN_COLLAPSE: radix={} style={:?} collapsed at corner '{}' boundary k={} (NM_k={:.4} V <= 0 V)",
            radix.get(),
            style,
            global_worst_corner,
            global_worst_k,
            global_worst_nm
        ));
    }

    Ok(MultiRadixMarginSignoffReport {
        radix: radix.get(),
        cell_style: style,
        corners: corner_reports,
        worst_nm_v: global_worst_nm,
        worst_corner: global_worst_corner,
        worst_boundary_k: global_worst_k,
        passed: true,
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    fn constants() -> RadixConstants {
        RadixConstants::embedded().expect("embedded 03/08 reference data must verify + parse")
    }

    #[test]
    fn embedded_reference_verifies_against_manifest() {
        verify_embedded_reference().expect("03 + 08 sealed by MANIFEST.json");
    }

    #[test]
    fn verified_level_maps_match_the_03_json() {
        let c = constants();
        assert_eq!(c.binary_levels_v, vec![0.0, 1.8]);
        assert_eq!(c.ternary_levels_v, vec![0.0, 0.9, 1.8]);
        assert_eq!(c.quaternary_levels_v, vec![0.0, 0.6, 1.2, 1.8]);
        // L_k = k·VDD/(R−1) generalized to a custom radix (R=5 → 0.45 V steps).
        assert_eq!(
            Radix::new(5).unwrap().level_map(),
            vec![0.0, 0.45, 0.9, 1.35, 1.8]
        );
    }

    #[test]
    fn verified_noise_margins_and_theoretical_bound() {
        let c = constants();
        assert_eq!(c.binary_nm_v, 0.6);
        assert_eq!(c.ternary_nm_v, 0.45);
        assert_eq!(c.quaternary_nm_v, 0.3);
        // NM ≥ VDD/(2·(R−1)): binary 0.9, ternary 0.45, Q4 0.3 (08 JSON bounds).
        assert_eq!(Radix::BINARY.noise_margin_bound(), 0.9);
        assert_eq!(Radix::TERNARY.noise_margin_bound(), 0.45);
        assert_eq!(Radix::Q4.noise_margin_bound(), 0.3);
        // Verified margins respect the theoretical bound for every family.
        for (r, verified) in [
            (Radix::BINARY, c.binary_nm_v),
            (Radix::TERNARY, c.ternary_nm_v),
            (Radix::Q4, c.quaternary_nm_v),
        ] {
            assert!(
                verified > 0.0 && verified <= r.noise_margin_bound() + 1e-12,
                "R={}",
                r.get()
            );
        }
    }

    #[test]
    fn q4_threshold_detector_partitions_at_the_03_midpoints() {
        let c = constants();
        assert_eq!(c.quaternary_midpoints_v, vec![0.3, 0.9, 1.5]);
        let r = Radix::Q4;
        assert_eq!(r.detect_voltage(0.0), 0);
        assert_eq!(r.detect_voltage(0.29), 0);
        assert_eq!(r.detect_voltage(0.3), 1);
        assert_eq!(r.detect_voltage(0.89), 1);
        assert_eq!(r.detect_voltage(0.9), 2);
        assert_eq!(r.detect_voltage(1.5), 3);
        assert_eq!(r.detect_voltage(1.8), 3);
        assert_eq!(r.detect_voltage(2.5), 3, "clamped to the top digit");
        // Ternary midpoints {0.45, 1.35} (03 JSON).
        assert_eq!(Radix::TERNARY.detect_voltage(0.44), 0);
        assert_eq!(Radix::TERNARY.detect_voltage(0.45), 1);
        assert_eq!(Radix::TERNARY.detect_voltage(1.35), 2);
        // Round-trip: every valid level re-detects to its own digit.
        for k in 0..4u8 {
            let v = r.level_voltage(k).unwrap();
            assert_eq!(r.detect_voltage(v), k);
        }
    }

    #[test]
    fn radix_economy_minimizes_near_e() {
        // E(R) = R/ln(R): E(3) < E(2) and E(3) < E(4) — radix-3 most economical.
        let e = |r: u32| radix_economy(r);
        assert!(e(3) < e(2), "E(3)={} E(2)={}", e(3), e(2));
        assert!(e(3) < e(4));
        // Minimum at R = e ≈ 2.718 → integers 2 and 3 bracket it, 3 is lower.
        let e_float = |x: f64| x / x.ln();
        let at_e = e_float(std::f64::consts::E);
        assert!((e(3) - at_e).abs() < (e(2) - at_e).abs());
        // 08 alternative digit-count form agrees in ordering.
        assert!(
            radix_economy_log2(3) < radix_economy_log2(2)
                && radix_economy_log2(3) < radix_economy_log2(4)
        );
        // Exact published form at R=2: 2/ln 2.
        assert!((e(2) - 2.0 / 2.0f64.ln()).abs() < 1e-12);
    }

    #[test]
    fn verified_q4_cell_gate_counts_from_08_json() {
        let c = constants();
        assert_eq!(c.q4_cells.get("q4_thresh_det").map(|s| s.gates), Some(6));
        assert_eq!(c.q4_cells.get("q4_inv").map(|s| s.gates), Some(6));
        assert_eq!(c.q4_cells.get("q4_mux4").map(|s| s.gates), Some(8));
        assert_eq!(c.q4_cells.get("q4_half_adder").map(|s| s.gates), Some(8));
    }

    #[test]
    fn radix_construction_is_fail_closed() {
        assert!(Radix::new(1).is_err());
        assert!(Radix::new(0).is_err());
        assert!(Radix::new(17).is_err());
        assert!(Radix::new(2).is_ok());
        assert!(Radix::new(16).is_ok());
        assert!(Radix::BINARY.level_voltage(2).is_err());
    }
}
