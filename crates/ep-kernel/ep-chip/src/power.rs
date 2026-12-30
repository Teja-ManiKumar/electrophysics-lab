//! Dynamic power accounting — `P_dyn = α·C·V²·f`
//! (`03_PHYSICS_MATH_FUNDAMENTALS.md` §3, first bullet).
//!
//! This is a declared architectural model, tagged
//! `SIMULATED_ARCHITECTURAL_MODEL` by construction: the per-instruction-class
//! switching capacitances below are model parameters of textbook order, NOT
//! silicon measurements, and §3 requires (and the tests assert) only the
//! physical scaling laws `P ∝ f` and `P ∝ V²` — the same laws the Phase 0
//! chip-engine tests verify for its α·C·V²·f MAC power.
//!
//! The anchor for the whole-core envelope is the offline reference vault
//! (`data/reference-library/05_chip_architecture_benchmarks.json`,
//! `riscv_rv32im`): typical 130 nm educational core at 100 MHz dissipating
//! ~15 mW — the model's output must stay in that envelope's order of
//! magnitude for the declared default parameters, which the tests assert as
//! a bounded sanity range (Law 5: no invented precision beyond the model).

use ep_core::{ProvenanceBadge, Volt, Watt};
use serde::{Deserialize, Serialize};

/// Capacitance unit (Farad) — newtype in the `ep-core` SI-unit style.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Serialize, Deserialize, Default)]
pub struct Farad(pub f64);

impl Farad {
    /// SI symbol.
    pub const SYMBOL: &'static str = "F";
    /// Wrap a value.
    #[must_use]
    pub const fn new(v: f64) -> Self {
        Self(v)
    }
    /// Underlying value.
    #[must_use]
    pub const fn value(&self) -> f64 {
        self.0
    }
}

impl std::fmt::Display for Farad {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:.6e} {}", self.0, Self::SYMBOL)
    }
}

/// Frequency unit (Hertz) — newtype in the `ep-core` SI-unit style.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Serialize, Deserialize, Default)]
pub struct Hertz(pub f64);

impl Hertz {
    /// SI symbol.
    pub const SYMBOL: &'static str = "Hz";
    /// Wrap a value.
    #[must_use]
    pub const fn new(v: f64) -> Self {
        Self(v)
    }
    /// Underlying value.
    #[must_use]
    pub const fn value(&self) -> f64 {
        self.0
    }
    /// Megahertz convenience constructor.
    #[must_use]
    pub fn from_megahertz(mhz: f64) -> Self {
        Self(mhz * 1e6)
    }
}

impl std::fmt::Display for Hertz {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:.6e} {}", self.0, Self::SYMBOL)
    }
}

/// Power-model parameter errors — fail-closed on non-physical inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PowerError {
    /// A negative or non-finite α, C, V or f was supplied.
    NonPhysicalInput(String),
}

impl std::fmt::Display for PowerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NonPhysicalInput(what) => {
                write!(f, "non-physical dynamic-power input: {what}")
            }
        }
    }
}

impl std::error::Error for PowerError {}

/// Instruction classes of the RV32IM twin's declared cycle model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct InstructionMix {
    /// ALU / OP-IMM / LUI / JAL / JALR / untaken branches (1 CPI class).
    pub alu: u64,
    /// Loads and stores (2-cycle class).
    pub memory: u64,
    /// Taken branches (+1 flush cycle class).
    pub branch_taken: u64,
    /// M-extension multiply/divide.
    pub mul_div: u64,
}

impl InstructionMix {
    /// Declared per-class effective switching capacitance (femtofarads).
    ///
    /// MODEL PARAMETERS — declared, not measured. This model covers ONLY the
    /// arithmetic datapath's per-instruction switching events; clock tree,
    /// leakage, memory arrays and I/O power are out of scope, so the whole-
    /// core envelope below is an upper bound for the model's output, not a
    /// reproduction target. The verified physics is the scaling (∝V², ∝f).
    pub const CAP_ALU_FF: f64 = 12.0;
    /// Load/store class capacitance (fF) — heavier (bit-line + word-line toggling).
    pub const CAP_MEMORY_FF: f64 = 24.0;
    /// Taken-branch class capacitance (fF).
    pub const CAP_BRANCH_FF: f64 = 9.0;
    /// Multiply/divide class capacitance (fF) — 1.5× the ALU class.
    pub const CAP_MUL_DIV_FF: f64 = 18.0;
    /// Declared nominal operating voltage of the anchor point (model
    /// parameter; the offline vault does not cite a voltage for the RV32IM
    /// reference, so the anchor normalization declares this value).
    pub const ANCHOR_VOLT_NOMINAL: f64 = 1.2;

    /// Total switching capacitance of the mix (Farads).
    #[must_use]
    pub fn total_capacitance(&self) -> Farad {
        Farad::new(
            (self.alu as f64 * Self::CAP_ALU_FF
                + self.memory as f64 * Self::CAP_MEMORY_FF
                + self.branch_taken as f64 * Self::CAP_BRANCH_FF
                + self.mul_div as f64 * Self::CAP_MUL_DIV_FF)
                * 1e-15,
        )
    }

    /// Declared default activity factor α (clock-gated average toggle rate).
    pub const DEFAULT_ACTIVITY: f64 = 0.15;

    /// Whole-core envelope anchor cited from the offline vault:
    /// `05_chip_architecture_benchmarks.json → riscv_rv32im →
    /// power_mw_at_100mhz_130nm = 15`. The datapath-only model output must
    /// stay strictly inside this envelope (it excludes clock tree, leakage,
    /// memory arrays and I/O — see the capacitance note above).
    pub const ANCHOR_POWER_MW_AT_100MHZ: f64 = 15.0;
}

/// Dynamic power computer over instruction-class mixes.
#[derive(Debug, Clone, Copy)]
pub struct DynamicPowerModel {
    activity: f64,
}

impl DynamicPowerModel {
    /// Model with the declared default activity factor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            activity: InstructionMix::DEFAULT_ACTIVITY,
        }
    }

    /// Model with an explicit activity factor.
    #[must_use]
    pub const fn with_activity(activity: f64) -> Self {
        Self { activity }
    }

    /// `P_dyn = α·C·V²·f` for one switching-capacitance load.
    ///
    /// # Errors
    /// [`PowerError::NonPhysicalInput`] for negative or non-finite inputs
    /// (fail-closed; no silent clamping).
    pub fn dynamic_power(
        activity: f64,
        cap: Farad,
        volt: Volt,
        freq: Hertz,
    ) -> Result<Watt, PowerError> {
        for (name, v) in [
            ("activity", activity),
            ("capacitance", cap.value()),
            ("voltage", volt.value()),
            ("frequency", freq.value()),
        ] {
            if !v.is_finite() || v < 0.0 {
                return Err(PowerError::NonPhysicalInput(format!("{name} = {v}")));
            }
        }
        // C·V²·f = (Joule) × (1/s) → Watt; α is dimensionless.
        Ok(Watt::new(
            activity * cap.value() * volt.value() * volt.value() * freq.value(),
        ))
    }

    /// Average dynamic power for a retired-instruction mix at `volt`/`freq`.
    ///
    /// The mix's switching capacitance toggles once per instruction event at
    /// the retired rate `f_retired = freq / CPI` (declared model: events are
    /// spread over the clock at the average cycles-per-instruction).
    ///
    /// # Errors
    /// [`PowerError::NonPhysicalInput`] for non-physical inputs.
    pub fn mix_power(
        &self,
        mix: &InstructionMix,
        volt: Volt,
        freq: Hertz,
    ) -> Result<Watt, PowerError> {
        let cap = mix.total_capacitance();
        Self::dynamic_power(self.activity, cap, volt, freq)
    }

    /// Provenance of every number this model can emit.
    #[must_use]
    pub const fn provenance() -> ProvenanceBadge {
        ProvenanceBadge::SimulatedArchitecturalModel
    }
}

impl Default for DynamicPowerModel {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// TODO V3-042 — Per-Instance PDN Current Taps, Dynamic Profiles & STA/EM Links
// ============================================================================

/// Per-instance static leakage and dynamic switching current tap attached to `Met1` PDN rails.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstancePowerTap {
    pub instance_name: String,
    pub x_nm: i64,
    pub y_nm: i64,
    /// Static subthreshold + gate leakage current (`A`, `>= 0`).
    pub leakage_current_a: f64,
    /// Average dynamic switching current (`A`, `>= 0`), e.g. `P_dyn / V_dd`.
    pub avg_switching_current_a: f64,
    /// Peak transient switching current (`A`, `>= avg_switching_current_a`) during clock-edge surge.
    pub peak_switching_current_a: f64,
    /// Switching surge center time (`ps`) within the clock cycle.
    pub peak_time_ps: f64,
    /// Gaussian switching pulse width sigma (`ps`, `> 0`).
    pub pulse_sigma_ps: f64,
}

impl InstancePowerTap {
    /// Total static average current (`I_leak + I_dyn_avg`) in Amperes.
    #[must_use]
    pub fn static_current_a(&self) -> f64 {
        self.leakage_current_a + self.avg_switching_current_a
    }

    /// Instantaneous dynamic current `i_cell(t)` in Amperes at time `t_ps` within a clock cycle.
    #[must_use]
    pub fn dynamic_current_at_ps(&self, t_ps: f64) -> f64 {
        let sigma = self.pulse_sigma_ps.max(1.0);
        let dt = (t_ps - self.peak_time_ps) / sigma;
        let pulse = (-0.5 * dt * dt).exp();
        self.leakage_current_a + self.peak_switching_current_a * pulse
    }

    /// Validate physical bounds (fail-closed on negative/NaN currents).
    pub fn validate(&self) -> Result<(), PowerError> {
        for (label, val) in [
            ("leakage_current_a", self.leakage_current_a),
            ("avg_switching_current_a", self.avg_switching_current_a),
            ("peak_switching_current_a", self.peak_switching_current_a),
            ("peak_time_ps", self.peak_time_ps),
        ] {
            if !val.is_finite() || val < 0.0 {
                return Err(PowerError::NonPhysicalInput(format!(
                    "{}.{label} = {val}",
                    self.instance_name
                )));
            }
        }
        if !self.pulse_sigma_ps.is_finite() || self.pulse_sigma_ps <= 0.0 {
            return Err(PowerError::NonPhysicalInput(format!(
                "{}.pulse_sigma_ps = {}",
                self.instance_name, self.pulse_sigma_ps
            )));
        }
        Ok(())
    }
}

/// Sakurai-Newton alpha-power STA delay derating factor induced by worst-case PDN IR-drop.
///
/// For nominal `(Vdd, Vth, alpha)` and rail drop `dv_ir = Vdd - v_vdd + v_vss`:
/// `delay_derate_factor = ((Vdd - Vth) / (Vdd_eff - Vth))^alpha >= 1.0`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IrStaDerating {
    pub vdd_nominal_v: f64,
    pub worst_ir_drop_v: f64,
    pub vdd_effective_v: f64,
    pub vth_v: f64,
    pub alpha: f64,
    /// Multiplicative cell/path delay derating factor fed directly into Track 4 STA (`>= 1.0`).
    pub delay_derate_factor: f64,
    /// Percentage timing slowdown `(delay_derate_factor - 1.0) * 100.0`.
    pub slowdown_pct: f64,
}

impl IrStaDerating {
    /// Compute fail-closed alpha-power STA derating (`alpha = 1.3`, SKY130A `Vth = 0.45 V`).
    pub fn from_ir_drop(
        vdd_nominal_v: f64,
        worst_ir_drop_v: f64,
        vth_v: f64,
        alpha: f64,
    ) -> Result<Self, PowerError> {
        if !vdd_nominal_v.is_finite()
            || vdd_nominal_v <= vth_v
            || !worst_ir_drop_v.is_finite()
            || worst_ir_drop_v < 0.0
            || !vth_v.is_finite()
            || vth_v <= 0.0
            || !alpha.is_finite()
            || alpha <= 0.0
        {
            return Err(PowerError::NonPhysicalInput(format!(
                "invalid STA IR derating inputs: vdd={vdd_nominal_v}, dv_ir={worst_ir_drop_v}, vth={vth_v}, alpha={alpha}"
            )));
        }
        let v_eff = vdd_nominal_v - worst_ir_drop_v;
        if v_eff <= vth_v + 0.05 {
            return Err(PowerError::NonPhysicalInput(format!(
                "catastrophic IR collapse: vdd_eff={v_eff:.4} V <= Vth+50mV ({:.4} V)",
                vth_v + 0.05
            )));
        }
        let ratio = (vdd_nominal_v - vth_v) / (v_eff - vth_v);
        let factor = ratio.powf(alpha);
        Ok(Self {
            vdd_nominal_v,
            worst_ir_drop_v,
            vdd_effective_v: v_eff,
            vth_v,
            alpha,
            delay_derate_factor: factor,
            slowdown_pct: (factor - 1.0) * 100.0,
        })
    }
}

// ============================================================================
// TODO V3-057 — Workload-Driven Per-Tile Power, Exponential Leakage & f_max(V, T)
// ============================================================================

/// Physical power + mobility parameters for a single SoC tile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TilePowerParams {
    pub tile_id: String,
    /// Effective switched capacitance per cycle (`F`, `> 0`).
    pub c_eff_f: f64,
    /// Reference leakage current at `(v_ref_v, t_ref_c)` (`A`, `>= 0`).
    pub i_leak_ref_a: f64,
    /// Reference supply voltage (`V`, `> vth_ref_v`).
    pub v_ref_v: f64,
    /// Reference junction temperature (`°C`).
    pub t_ref_c: f64,
    /// Characteristic subthreshold leakage temperature scale `T_0` (`K`, `> 0`).
    pub leak_t0_k: f64,
    /// Drain-induced barrier lowering (DIBL) voltage exponent (`>= 0`).
    pub leak_gamma_v: f64,
    /// Nominal maximum clock frequency at `(v_ref_v, t_ref_c)` (`MHz`, `> 0`).
    pub f_ref_mhz: f64,
    /// Threshold voltage at `t_ref_c` (`V`, `> 0`).
    pub vth_ref_v: f64,
    /// Threshold voltage temperature coefficient `dVth/dT`magnitude (`V/K`, `>= 0`).
    pub k_vth_v_per_k: f64,
    /// Sakurai-Newton velocity saturation exponent (`alpha_p > 0`).
    pub alpha_power: f64,
}

impl TilePowerParams {
    /// Validate physical bounds fail-closed.
    pub fn validate(&self) -> Result<(), PowerError> {
        if !self.c_eff_f.is_finite() || self.c_eff_f <= 0.0 {
            return Err(PowerError::NonPhysicalInput(format!(
                "{}.c_eff_f = {}",
                self.tile_id, self.c_eff_f
            )));
        }
        if !self.i_leak_ref_a.is_finite() || self.i_leak_ref_a < 0.0 {
            return Err(PowerError::NonPhysicalInput(format!(
                "{}.i_leak_ref_a = {}",
                self.tile_id, self.i_leak_ref_a
            )));
        }
        if !self.v_ref_v.is_finite()
            || !self.vth_ref_v.is_finite()
            || self.vth_ref_v <= 0.0
            || self.v_ref_v <= self.vth_ref_v
        {
            return Err(PowerError::NonPhysicalInput(format!(
                "{}: invalid v_ref_v={} / vth_ref_v={}",
                self.tile_id, self.v_ref_v, self.vth_ref_v
            )));
        }
        if !self.leak_t0_k.is_finite() || self.leak_t0_k <= 0.0 {
            return Err(PowerError::NonPhysicalInput(format!(
                "{}.leak_t0_k = {}",
                self.tile_id, self.leak_t0_k
            )));
        }
        if !self.leak_gamma_v.is_finite() || self.leak_gamma_v < 0.0 {
            return Err(PowerError::NonPhysicalInput(format!(
                "{}.leak_gamma_v = {}",
                self.tile_id, self.leak_gamma_v
            )));
        }
        if !self.f_ref_mhz.is_finite() || self.f_ref_mhz <= 0.0 {
            return Err(PowerError::NonPhysicalInput(format!(
                "{}.f_ref_mhz = {}",
                self.tile_id, self.f_ref_mhz
            )));
        }
        if !self.alpha_power.is_finite() || self.alpha_power <= 0.0 {
            return Err(PowerError::NonPhysicalInput(format!(
                "{}.alpha_power = {}",
                self.tile_id, self.alpha_power
            )));
        }
        if !self.t_ref_c.is_finite() || self.t_ref_c <= -273.15 {
            return Err(PowerError::NonPhysicalInput(format!(
                "{}.t_ref_c = {}",
                self.tile_id, self.t_ref_c
            )));
        }
        if !self.k_vth_v_per_k.is_finite() || self.k_vth_v_per_k < 0.0 {
            return Err(PowerError::NonPhysicalInput(format!(
                "{}.k_vth_v_per_k = {}",
                self.tile_id, self.k_vth_v_per_k
            )));
        }
        Ok(())
    }
}

/// Instantaneous power & derated frequency breakdown for one SoC tile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TilePowerReport {
    pub dynamic_w: f64,
    pub leakage_w: f64,
    pub total_w: f64,
    pub i_leak_a: f64,
    pub f_max_mhz: f64,
}

/// Carrier-mobility + threshold-voltage derated maximum clock frequency `f_max(V_dd, T)`.
pub fn fmax_derated_mhz(
    params: &TilePowerParams,
    vdd_v: f64,
    temp_c: f64,
) -> Result<f64, PowerError> {
    params.validate()?;
    let t_k = temp_c + 273.15;
    let t_ref_k = params.t_ref_c + 273.15;
    if !vdd_v.is_finite() || vdd_v <= 0.0 || !t_k.is_finite() || t_k <= 0.0 {
        return Err(PowerError::NonPhysicalInput(format!(
            "non-physical (vdd_v={vdd_v}, temp_c={temp_c}) for {}",
            params.tile_id
        )));
    }
    let vth_t = (params.vth_ref_v - params.k_vth_v_per_k * (t_k - t_ref_k)).max(0.05);
    if vdd_v <= vth_t {
        return Err(PowerError::NonPhysicalInput(format!(
            "vdd_v={vdd_v:.4} <= Vth(T)={vth_t:.4} on {}",
            params.tile_id
        )));
    }
    let mu_ratio = ep_core::det_powf(t_ref_k / t_k, 1.5);
    let drive_ratio = ep_core::det_powf(
        (vdd_v - vth_t) / (params.v_ref_v - params.vth_ref_v),
        params.alpha_power,
    );
    Ok((params.f_ref_mhz * mu_ratio * drive_ratio).max(1.0))
}

/// Evaluate `P_i(t) = alpha * C_eff * V_dd^2 * f + I_leak(V_dd, T_i) * V_dd` with
/// exponential subthreshold leakage scaling and `f_max(V_dd, T_i)` ceiling.
pub fn compute_tile_power(
    params: &TilePowerParams,
    activity_alpha: f64,
    vdd_v: f64,
    freq_mhz: f64,
    temp_c: f64,
) -> Result<TilePowerReport, PowerError> {
    params.validate()?;
    if !activity_alpha.is_finite() || !(0.0..=1.0).contains(&activity_alpha) {
        return Err(PowerError::NonPhysicalInput(format!(
            "{}.activity_alpha = {activity_alpha} (must be in [0, 1])",
            params.tile_id
        )));
    }
    if !freq_mhz.is_finite() || freq_mhz < 0.0 {
        return Err(PowerError::NonPhysicalInput(format!(
            "{}.freq_mhz = {freq_mhz}",
            params.tile_id
        )));
    }
    let f_max_mhz = fmax_derated_mhz(params, vdd_v, temp_c)?;
    let f_hz = freq_mhz * 1e6;
    let dynamic_w = activity_alpha * params.c_eff_f * vdd_v * vdd_v * f_hz;
    let v_scale = ep_core::det_powf(vdd_v / params.v_ref_v, params.leak_gamma_v);
    let exp_arg = ((temp_c - params.t_ref_c) / params.leak_t0_k).clamp(-20.0, 20.0);
    let i_leak_a = params.i_leak_ref_a * v_scale * ep_core::det_exp(exp_arg);
    let leakage_w = i_leak_a * vdd_v;
    Ok(TilePowerReport {
        dynamic_w,
        leakage_w,
        total_w: dynamic_w + leakage_w,
        i_leak_a,
        f_max_mhz,
    })
}
