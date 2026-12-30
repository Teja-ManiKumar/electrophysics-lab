//! WP-9.3 — Multi-domain failure aggregator and Wilson 95% confidence yield report.
//!
//! Combines all physics failure domains — 1.95 V SKY130 core SOA overstress,
//! multi-radix noise-margin collapse, 1085 C copper fusing, 260 C FR-4
//! delamination, 200 C silicon thermal runaway, timing/setup violation, and
//! 12 mW cryogenic quench — without double-counting trials.
//!
//! Law 5 honesty guarantees:
//! - Returns `YieldStatus::Unknown` fail-closed whenever any component in the
//!   user design lacks calibrated tolerance data (no fabricated percentages).
//! - Separates **Conditional Simulated Build Success %** (with Wilson 95% CI
//!   and exact tested operating envelope) from **Physical Hardware
//!   Qualification**, which remains `UNQUALIFIED_NO_GO` unless authenticated
//!   physical measurements are supplied.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Standard normal 95% two-sided quantile (z_{0.975}).
pub const WILSON_Z_95: f64 = 1.959_963_984_540_054;

/// Versioned report format tag.
pub const YIELD_REPORT_FORMAT: &str = "invention-lab/yield-report/1";

/// All physics failure domains aggregated by WP-9.3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureDomain {
    Sky130SoaOverstress,
    MultiRadixNoiseMarginCollapse,
    CopperFusing,
    Fr4Delamination,
    SiliconThermalRunaway,
    TimingSetupViolation,
    CryoQuench,
    SiliconDrcLvsViolation,
    ChipSocDvfsThermalViolation,
    PcbSiPiDrcViolation,
    QuantumQecLogicalThreshold,
    QuantumFrequencyCollision,
    ElectromigrationWearout,
    GateOxideTddbWearout,
    BtiHciAgingWearout,
}

impl FailureDomain {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Sky130SoaOverstress => "SKY130 1.95 V Core SOA Overstress",
            Self::MultiRadixNoiseMarginCollapse => "Multi-Radix Noise-Margin Collapse",
            Self::CopperFusing => "Copper Trace Fusing (>= 1085 C)",
            Self::Fr4Delamination => "FR-4 PCB Delamination (>= 260 C)",
            Self::SiliconThermalRunaway => "Silicon Thermal Runaway (>= 200 C)",
            Self::TimingSetupViolation => "Timing / Setup Violation",
            Self::CryoQuench => "Cryogenic Mixing-Chamber Quench (> 12 mW)",
            Self::SiliconDrcLvsViolation => "Silicon Physical DRC / LVS Violation",
            Self::ChipSocDvfsThermalViolation => "Processor / SoC Power & DVFS Envelope Exceeded",
            Self::PcbSiPiDrcViolation => "PCB Clearance / SI-PI Impedance Violation",
            Self::QuantumQecLogicalThreshold => "Quantum QEC Physical Error Above Threshold",
            Self::QuantumFrequencyCollision => "QPU Josephson-Junction Frequency Collision",
            Self::ElectromigrationWearout => "Interconnect Electromigration Wear-Out (Black/Blech)",
            Self::GateOxideTddbWearout => "Gate-Oxide TDDB Weibull Breakdown Wear-Out",
            Self::BtiHciAgingWearout => "MOSFET NBTI/PBTI/HCI End-of-Life Drift",
        }
    }

    pub fn citation(&self) -> &'static str {
        match self {
            Self::Sky130SoaOverstress => "02_semiconductor_pdk_silicon.json & 06_failure_physics_thresholds.json (SKY130 core Vgs <= 1.95 V)",
            Self::MultiRadixNoiseMarginCollapse => "03_multiradix_logic_baselines.json & 08_standard_and_multiradix_cells.json (NM >= VDD/(2*(R-1)))",
            Self::CopperFusing => "06_failure_physics_thresholds.json (Cu melting 1085 C)",
            Self::Fr4Delamination => "06_failure_physics_thresholds.json (FR-4 delamination 260 C)",
            Self::SiliconThermalRunaway => "06_failure_physics_thresholds.json (Si thermal runaway 200 C)",
            Self::TimingSetupViolation => "02_semiconductor_pdk_silicon.json (BSIM multi-corner propagation delay)",
            Self::CryoQuench => "06_failure_physics_thresholds.json (15 mK mixing-chamber cooling budget 12 mW)",
            Self::SiliconDrcLvsViolation => "ep-chip DRC/LVS physical geometry and netlist equivalence rules",
            Self::ChipSocDvfsThermalViolation => "ep-chip SoC thermal-DVFS and power budget envelope",
            Self::PcbSiPiDrcViolation => "ep-pcb copper clearance, differential impedance, and PDN SI-PI rules",
            Self::QuantumQecLogicalThreshold => "ep-quantum DEM QEC threshold (p_phys < p_th required for suppression)",
            Self::QuantumFrequencyCollision => "ep-quantum Ambegaokar-Baratoff JJ spread & frequency-collision avoidance rules",
            Self::ElectromigrationWearout => "JEDEC JEP122 Black's law + Blech critical (J*L) interconnect wear-out (MODEL_PREDICTED_PRE_HARDWARE unless HTOL/EM-calibrated)",
            Self::GateOxideTddbWearout => "JEDEC JEP122 field-driven area-scaled Weibull gate-oxide TDDB wear-out (MODEL_PREDICTED_PRE_HARDWARE unless TDDB-calibrated)",
            Self::BtiHciAgingWearout => "JEDEC JEP122 mission-profile NBTI/PBTI/HCI Delta Vth timing & analog-offset wear-out (MODEL_PREDICTED_PRE_HARDWARE unless HTOL-calibrated)",
        }
    }
}

/// Hardware laboratory scope covered by a unified `PhysicsBuildSuccessReport`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabScope {
    Logic,
    Silicon,
    ChipsSoc,
    Pcb,
    Quantum,
    FullSystem,
}

impl LabScope {
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "logic" | "digital" | "multiradix" => Self::Logic,
            "silicon" | "circuit" | "transistor" | "transistors" => Self::Silicon,
            "chip" | "chips" | "soc" | "chips_soc" | "processor" | "accelerator" | "mcu" => {
                Self::ChipsSoc
            }
            "pcb" | "board" | "package" | "packager" => Self::Pcb,
            "quantum" | "qpu" | "cryo" => Self::Quantum,
            _ => Self::FullSystem,
        }
    }

    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::Logic => "Digital Logic Lab",
            Self::Silicon => "Silicon & Circuit Lab",
            Self::ChipsSoc => "Processors, Accelerators & SoC Lab",
            Self::Pcb => "Packaging & PCB Lab",
            Self::Quantum => "Quantum Hardware Lab",
            Self::FullSystem => "Full-Stack 5-Lab System",
        }
    }

    /// Explicit physical factors not yet anchored to measured bench/fab datasets.
    #[must_use]
    pub fn default_unmodeled_risk_disclosures(&self) -> Vec<String> {
        match self {
            Self::Logic => vec![
                "Unmodeled interconnect crosstalk from unrouted downstream physical layout".into(),
                "Physical threshold drift across non-ideal power-rail bounce on real silicon"
                    .into(),
            ],
            Self::Silicon => vec![
                "Random wafer defect density (D0), cosmic SEU, and lithographic edge-placement variation".into(),
                "Die-to-package bondwire / bump stray inductance, mechanical shock, and assembly solder voids".into(),
            ],
            Self::ChipsSoc => vec![
                "Silicon wafer-lot leakage spread and package thermal-interface aging".into(),
                "Board-level VRM transient droop during simultaneous multi-tile wakeups".into(),
            ],
            Self::Pcb => vec![
                "Assembly solder voids, fiberglass weave skew, and mechanical shock fatigue".into(),
                "Enclosure airflow turbulence, cosmic SEU, and real connector contact resistance".into(),
            ],
            Self::Quantum => vec![
                "Time-varying two-level-system (TLS) defects and quasiparticle bursts".into(),
                "Real cryostat infrared radiation leaks and coaxial thermalization variance".into(),
            ],
            Self::FullSystem => vec![
                "Wafer random defect density (D0), cosmic SEU, and unmeasured lot-to-lot process skew".into(),
                "Assembly solder voids, mechanical shock, and stray package/connector parasitics".into(),
                "Environmental drift (airflow, EMI ambient, cryogenic TLS fluctuations)".into(),
            ],
        }
    }
}

/// Explicit honesty tier separating physics-predicted survival from hardware-calibrated evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ValidationTier {
    ModelPredictedPreHardware,
    HardwareCalibrated,
    PhysicallyQualified,
}

/// End-of-life silicon & interconnect wear-out reliability summary propagated into
/// `PhysicsBuildSuccessReport` (TODO V3-031).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EndOfLifeReliabilitySummary {
    pub mission_hours: f64,
    /// Explicitly `MODEL_PREDICTED_PRE_HARDWARE` unless backed by authenticated foundry HTOL/EM/TDDB qualification data.
    pub parameter_provenance: ValidationTier,
    pub uncalibrated_models: Vec<String>,
    pub em_survival_prob: f64,
    pub tddb_survival_prob: f64,
    pub bti_hci_survival_prob: f64,
    pub combined_wearout_survival_prob: f64,
    pub max_delta_vth_mv: f64,
    pub sta_delay_degradation_pct: f64,
    pub analog_offset_drift_mv: f64,
    pub eol_predicted_build_success_pct: f64,
    pub eol_wilson_95_lower_pct: f64,
    pub eol_wilson_95_upper_pct: f64,
}

/// Per-qubit frequency-collision attribution metric for 3D QPU Studio (TODO V3-074).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerQubitCollisionMetric {
    pub qubit_id: String,
    pub x_mm: f64,
    pub y_mm: f64,
    pub nominal_freq_ghz: f64,
    pub collision_rate: f64,
    pub dominant_neighbor: Option<String>,
}

/// Coupled cryogenic QPU yield attribution summary attached to `PhysicsBuildSuccessReport`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuantumYieldAttribution {
    pub logical_survival_pct: f64,
    pub collision_free_yield_pct: f64,
    pub p_phys: f64,
    pub p_th: f64,
    pub mxc_quenched: bool,
    pub qualification_status: String,
    pub per_qubit_collisions: Vec<PerQubitCollisionMetric>,
}

/// Unified 5-lab physics-calculated real-world build success report (MASTER_PLAN Section 1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhysicsBuildSuccessReport {
    pub lab_scope: LabScope,
    pub validation_tier: ValidationTier,
    pub predicted_build_success_pct: f64,
    pub wilson_95_lower_pct: f64,
    pub wilson_95_upper_pct: f64,
    pub wilson_95_half_width_pct: f64,
    pub passed_trials: usize,
    pub failed_trials: usize,
    pub total_trials: usize,
    pub dominant_failure_modes: Vec<RankedFailureAttribution>,
    pub unmodeled_risk_disclosures: Vec<String>,
    /// Optional end-of-life wear-out reliability degradation attached by TODO V3-031.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_of_life_reliability: Option<EndOfLifeReliabilitySummary>,
    /// Optional coupled cryogenic QPU yield & per-qubit collision attribution (TODO V3-074).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantum_yield_attribution: Option<QuantumYieldAttribution>,
}

/// Summary of IPC-2152 trace ampacity & Onderdonk fusing current signoff attached to
/// `PhysicsBuildSuccessReport` (TODO V3-060).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PcbTraceAmpacitySummary {
    pub trace_id: String,
    pub net: String,
    pub rms_current_a: f64,
    pub delta_t_c: f64,
    pub max_temp_rise_c: f64,
    pub fusing_current_a: Option<f64>,
    pub ampacity_pass: bool,
    pub fusing_pass: bool,
}

impl PhysicsBuildSuccessReport {
    /// Attribute IPC-2152 trace thermal rise and Onderdonk fusing violations directly into
    /// `dominant_failure_modes` and honest predicted build success.
    pub fn apply_pcb_trace_ampacity_check(
        &mut self,
        checks: &[PcbTraceAmpacitySummary],
    ) -> Result<(), String> {
        let mut any_fusing_fail = false;
        let mut any_thermal_fail = false;
        for c in checks {
            if !c.rms_current_a.is_finite()
                || !c.delta_t_c.is_finite()
                || !c.max_temp_rise_c.is_finite()
                || c.rms_current_a < 0.0
                || c.max_temp_rise_c <= 0.0
            {
                return Err(format!(
                    "invalid IPC-2152 ampacity check values on trace '{}'",
                    c.trace_id
                ));
            }
            if !c.fusing_pass {
                any_fusing_fail = true;
                let rank = self.dominant_failure_modes.len() + 1;
                let shortfall = c
                    .fusing_current_a
                    .map(|ifuse| (c.rms_current_a - ifuse).max(0.0))
                    .unwrap_or(0.0);
                self.dominant_failure_modes.push(RankedFailureAttribution {
                    rank,
                    domain: FailureDomain::CopperFusing,
                    label: FailureDomain::CopperFusing.label().into(),
                    component_id: c.trace_id.clone(),
                    node_id: c.net.clone(),
                    failing_trials: self.total_trials.max(1),
                    failure_rate: 1.0,
                    worst_corner: "MAX_CURRENT".into(),
                    max_margin_shortfall: shortfall,
                    unit: "A".into(),
                    citation: "Onderdonk fusing equation (Cu T_melt = 1085 C)".into(),
                });
            } else if !c.ampacity_pass {
                any_thermal_fail = true;
                let rank = self.dominant_failure_modes.len() + 1;
                self.dominant_failure_modes.push(RankedFailureAttribution {
                    rank,
                    domain: FailureDomain::Fr4Delamination,
                    label: FailureDomain::Fr4Delamination.label().into(),
                    component_id: c.trace_id.clone(),
                    node_id: c.net.clone(),
                    failing_trials: self.total_trials.max(1),
                    failure_rate: 1.0,
                    worst_corner: "MAX_CURRENT".into(),
                    max_margin_shortfall: (c.delta_t_c - c.max_temp_rise_c).max(0.0),
                    unit: "C".into(),
                    citation: "IPC-2152 trace current-capacity / temperature-rise limit".into(),
                });
            }
        }
        if any_fusing_fail || any_thermal_fail {
            let reason = if any_fusing_fail {
                "PCB trace exceeds Onderdonk copper fusing limit (deterministic failure)"
            } else {
                "PCB trace exceeds IPC-2152 allowable temperature rise (deterministic failure)"
            };
            self.predicted_build_success_pct = 0.0;
            self.passed_trials = 0;
            self.failed_trials = self.total_trials.max(1);
            let msg = format!("MODEL_PREDICTED_PRE_HARDWARE: {reason}");
            if !self.unmodeled_risk_disclosures.contains(&msg) {
                self.unmodeled_risk_disclosures.insert(0, msg);
            }
        }
        Ok(())
    }
    /// Propagate silicon & interconnect end-of-life wear-out survival, timing degradation, and
    /// analog offset drift into this `PhysicsBuildSuccessReport` (TODO V3-031).
    ///
    /// Guarantees:
    /// - End-of-life survival never exceeds `t = 0` predicted build success (`eol <= t0`).
    /// - Any uncalibrated wear-out constant enforces `ValidationTier::ModelPredictedPreHardware`
    ///   and appends an explicit `MODEL_PREDICTED_PRE_HARDWARE` disclosure.
    pub fn apply_end_of_life_reliability(
        &mut self,
        mut summary: EndOfLifeReliabilitySummary,
    ) -> Result<(), String> {
        for (name, val) in [
            ("mission_hours", summary.mission_hours),
            ("em_survival_prob", summary.em_survival_prob),
            ("tddb_survival_prob", summary.tddb_survival_prob),
            ("bti_hci_survival_prob", summary.bti_hci_survival_prob),
            ("max_delta_vth_mv", summary.max_delta_vth_mv),
            (
                "sta_delay_degradation_pct",
                summary.sta_delay_degradation_pct,
            ),
            ("analog_offset_drift_mv", summary.analog_offset_drift_mv),
        ] {
            if !val.is_finite() || val < 0.0 {
                return Err(format!(
                    "invalid negative or non-finite reliability field '{name}': {val}"
                ));
            }
        }
        if summary.em_survival_prob > 1.0
            || summary.tddb_survival_prob > 1.0
            || summary.bti_hci_survival_prob > 1.0
        {
            return Err("wear-out survival probabilities must lie in [0, 1]".into());
        }

        let combined =
            (summary.em_survival_prob * summary.tddb_survival_prob * summary.bti_hci_survival_prob)
                .clamp(0.0, 1.0);
        summary.combined_wearout_survival_prob = combined;

        // End-of-life yield cannot exceed t=0 survival
        summary.eol_predicted_build_success_pct = (self.predicted_build_success_pct * combined)
            .clamp(0.0, self.predicted_build_success_pct);
        summary.eol_wilson_95_lower_pct =
            (self.wilson_95_lower_pct * combined).clamp(0.0, self.wilson_95_lower_pct);
        summary.eol_wilson_95_upper_pct =
            (self.wilson_95_upper_pct * combined).clamp(0.0, self.wilson_95_upper_pct);

        if !summary.uncalibrated_models.is_empty() {
            summary.parameter_provenance = ValidationTier::ModelPredictedPreHardware;
            self.validation_tier = ValidationTier::ModelPredictedPreHardware;
            let disclosure = format!(
                "MODEL_PREDICTED_PRE_HARDWARE wear-out constants ({}) are uncalibrated generic JEDEC JEP122 estimates pending foundry HTOL/EM/TDDB qualification",
                summary.uncalibrated_models.join(", ")
            );
            if !self.unmodeled_risk_disclosures.contains(&disclosure) {
                self.unmodeled_risk_disclosures.insert(0, disclosure);
            }
        }
        self.end_of_life_reliability = Some(summary);
        Ok(())
    }
}

/// One failure flag emitted during a single Monte Carlo trial.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrialFailureFlag {
    pub domain: FailureDomain,
    pub component_id: String,
    pub node_id: String,
    pub corner: String,
    /// Positive shortfall beyond the sealed limit (e.g. Vgs - 1.95 V, T - 260 C).
    pub margin_shortfall: f64,
    pub unit: String,
}

/// Aggregated per-trial record fed into the multi-domain aggregator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrialDomainRecord {
    pub trial_index: usize,
    pub flags: Vec<TrialFailureFlag>,
    /// Explicit per-domain execution receipts for this trial (optional for legacy callers,
    /// mandatory when using `aggregate_yield_report_with_required_domains`).
    #[serde(default)]
    pub evaluated_domains: Vec<FailureDomain>,
}

/// Exact Wilson score 95% confidence interval for binomial proportion k / n.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WilsonInterval {
    pub successes: usize,
    pub trials: usize,
    pub point_estimate: f64,
    pub lower_95: f64,
    pub upper_95: f64,
    pub z: f64,
}

/// Compute exact Wilson score 95% confidence bounds for `successes` out of `trials`.
/// Fails closed if `trials == 0` or `successes > trials`.
pub fn wilson_score_95(successes: usize, trials: usize) -> Result<WilsonInterval, String> {
    if trials == 0 {
        return Err("Wilson CI requires trials >= 1".into());
    }
    if successes > trials {
        return Err(format!(
            "mismatched trial denominator: successes ({successes}) > trials ({trials})"
        ));
    }
    let n = trials as f64;
    let p_hat = (successes as f64) / n;
    let z = WILSON_Z_95;
    let z2 = z * z;
    let denom = 1.0 + z2 / n;
    let center = (p_hat + z2 / (2.0 * n)) / denom;
    let half = (z / denom) * ((p_hat * (1.0 - p_hat) / n) + (z2 / (4.0 * n * n))).sqrt();
    let lower = if successes == 0 {
        0.0
    } else {
        (center - half).clamp(0.0, 1.0)
    };
    let upper = if successes == trials {
        1.0
    } else {
        (center + half).clamp(0.0, 1.0)
    };
    Ok(WilsonInterval {
        successes,
        trials,
        point_estimate: p_hat,
        lower_95: lower,
        upper_95: upper,
        z,
    })
}

/// Operating envelope tested by the yield sweep.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestedEnvelope {
    pub pdk: String,
    pub corners: Vec<String>,
    pub temp_min_c: f64,
    pub temp_max_c: f64,
    pub vdd_nominal_v: f64,
    pub supply_ripple_pct: f64,
    pub seed: u64,
}

/// Ranked root-cause failure attribution entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RankedFailureAttribution {
    pub rank: usize,
    pub domain: FailureDomain,
    pub label: String,
    pub component_id: String,
    pub node_id: String,
    pub failing_trials: usize,
    pub failure_rate: f64,
    pub worst_corner: String,
    pub max_margin_shortfall: f64,
    pub unit: String,
    pub citation: String,
}

/// Status of the conditional simulated build-success estimate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum YieldStatus {
    Calibrated,
    Unknown,
}

/// Physical hardware qualification status — always `UNQUALIFIED_NO_GO` unless
/// authenticated physical measurements are provided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum HardwareQualificationStatus {
    UnqualifiedNoGo,
    AuthenticatedPhysicalPass,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConditionalSimulatedYield {
    pub status: YieldStatus,
    pub build_success_pct: Option<f64>,
    pub wilson_95_lower_pct: Option<f64>,
    pub wilson_95_upper_pct: Option<f64>,
    pub passed_trials: usize,
    pub failed_trials: usize,
    pub total_trials: usize,
    pub unknown_reason: Option<String>,
    pub uncalibrated_components: Vec<String>,
    pub tested_envelope: TestedEnvelope,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhysicalHardwareQualification {
    pub status: HardwareQualificationStatus,
    pub note: String,
    pub authenticated_measurement_sha256: Option<String>,
}

/// Versioned WP-9.3 multi-domain yield report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YieldReport {
    pub format: String,
    pub conditional_simulated_yield: ConditionalSimulatedYield,
    pub physics_build_success: PhysicsBuildSuccessReport,
    pub ranked_failures: Vec<RankedFailureAttribution>,
    pub domain_failure_counts: BTreeMap<FailureDomain, usize>,
    pub physical_hardware_qualification: PhysicalHardwareQualification,
}

impl YieldReport {
    /// Propagate end-of-life wear-out reliability degradation into `self.physics_build_success`.
    pub fn apply_end_of_life_reliability(
        &mut self,
        summary: EndOfLifeReliabilitySummary,
    ) -> Result<(), String> {
        self.physics_build_success
            .apply_end_of_life_reliability(summary)
    }
}

/// Aggregate per-trial multi-domain failure records into a versioned WP-9.3
/// `YieldReport` without double-counting trials.
///
/// - If `uncalibrated_components` is non-empty, returns `YieldStatus::Unknown`
///   with `build_success_pct = None` (fail-closed Law 5).
/// - Rejects mismatched trial counts or duplicate trial indices.
/// - Always sets `physical_hardware_qualification` to `UNQUALIFIED_NO_GO`.
pub fn aggregate_yield_report(
    total_trials: usize,
    records: &[TrialDomainRecord],
    uncalibrated_components: &[String],
    tested_envelope: TestedEnvelope,
) -> Result<YieldReport, String> {
    aggregate_yield_report_with_required_domains(
        total_trials,
        records,
        &[],
        uncalibrated_components,
        tested_envelope,
    )
}

/// Strict multi-domain aggregator that also requires every trial record to carry
/// explicit execution receipts (`evaluated_domains`) for every domain in `required_domains`.
pub fn aggregate_yield_report_with_required_domains(
    total_trials: usize,
    records: &[TrialDomainRecord],
    required_domains: &[FailureDomain],
    uncalibrated_components: &[String],
    tested_envelope: TestedEnvelope,
) -> Result<YieldReport, String> {
    aggregate_yield_report_for_lab(
        total_trials,
        records,
        required_domains,
        uncalibrated_components,
        tested_envelope,
        LabScope::FullSystem,
    )
}

/// Unified 5-lab yield aggregator computing both the legacy WP-9.3 fail-closed
/// conditional yield block and the unified `PhysicsBuildSuccessReport` with
/// Wilson 95% confidence bounds, validation tier, and unmodeled risk disclosures.
pub fn aggregate_yield_report_for_lab(
    total_trials: usize,
    records: &[TrialDomainRecord],
    required_domains: &[FailureDomain],
    uncalibrated_components: &[String],
    tested_envelope: TestedEnvelope,
    lab_scope: LabScope,
) -> Result<YieldReport, String> {
    if total_trials == 0 {
        return Err("yield aggregator: total_trials must be >= 1".into());
    }
    if records.len() != total_trials {
        return Err(format!(
            "mismatched trial denominator: expected {total_trials} trial records, received {}",
            records.len()
        ));
    }

    let mut seen_indices = BTreeSet::new();
    let mut passed_trials = 0usize;
    let mut failed_trials = 0usize;
    let mut domain_failure_counts: BTreeMap<FailureDomain, usize> = BTreeMap::new();

    // Key: (domain, component_id, node_id) -> (unique failing trial count, worst corner, max shortfall, unit)
    type AttrKey = (FailureDomain, String, String);
    let mut attr_map: BTreeMap<AttrKey, (usize, String, f64, String)> = BTreeMap::new();

    for rec in records {
        if rec.trial_index >= total_trials {
            return Err(format!(
                "out-of-range trial index {} (expected 0..{total_trials})",
                rec.trial_index
            ));
        }
        if !seen_indices.insert(rec.trial_index) {
            return Err(format!(
                "duplicate trial index {} in yield aggregator input",
                rec.trial_index
            ));
        }
        if !required_domains.is_empty() {
            for req in required_domains {
                if !rec.evaluated_domains.contains(req) {
                    return Err(format!(
                        "missing execution receipt for required domain '{}' on trial {}",
                        req.label(),
                        rec.trial_index
                    ));
                }
            }
        }
        if rec.flags.is_empty() {
            passed_trials += 1;
            continue;
        }
        failed_trials += 1;

        // Deduplicate per-trial domain and (domain, component, node) counts
        // so a single trial is never double-counted.
        let mut trial_domains = BTreeSet::new();
        let mut trial_keys: BTreeMap<AttrKey, (&str, f64, &str)> = BTreeMap::new();

        for flag in &rec.flags {
            if !flag.margin_shortfall.is_finite() {
                return Err(format!(
                    "non-finite margin_shortfall on trial {} ({}/{})",
                    rec.trial_index, flag.component_id, flag.node_id
                ));
            }
            trial_domains.insert(flag.domain);
            let key = (flag.domain, flag.component_id.clone(), flag.node_id.clone());
            trial_keys
                .entry(key)
                .and_modify(|e| {
                    if flag.margin_shortfall > e.1 {
                        *e = (
                            flag.corner.as_str(),
                            flag.margin_shortfall,
                            flag.unit.as_str(),
                        );
                    }
                })
                .or_insert((
                    flag.corner.as_str(),
                    flag.margin_shortfall,
                    flag.unit.as_str(),
                ));
        }

        for d in trial_domains {
            *domain_failure_counts.entry(d).or_insert(0) += 1;
        }
        for (key, (corner, shortfall, unit)) in trial_keys {
            attr_map
                .entry(key)
                .and_modify(|entry| {
                    entry.0 += 1;
                    if shortfall > entry.2 {
                        entry.1 = corner.to_string();
                        entry.2 = shortfall;
                        entry.3 = unit.to_string();
                    }
                })
                .or_insert((1, corner.to_string(), shortfall, unit.to_string()));
        }
    }

    debug_assert_eq!(passed_trials + failed_trials, total_trials);

    let mut ranked: Vec<RankedFailureAttribution> = attr_map
        .into_iter()
        .map(
            |((domain, component_id, node_id), (count, worst_corner, max_shortfall, unit))| {
                RankedFailureAttribution {
                    rank: 0,
                    domain,
                    label: domain.label().to_string(),
                    component_id,
                    node_id,
                    failing_trials: count,
                    failure_rate: (count as f64) / (total_trials as f64),
                    worst_corner,
                    max_margin_shortfall: max_shortfall,
                    unit,
                    citation: domain.citation().to_string(),
                }
            },
        )
        .collect();

    ranked.sort_by(|a, b| {
        b.failing_trials
            .cmp(&a.failing_trials)
            .then_with(|| b.max_margin_shortfall.total_cmp(&a.max_margin_shortfall))
            .then_with(|| a.domain.cmp(&b.domain))
            .then_with(|| a.component_id.cmp(&b.component_id))
    });
    for (i, item) in ranked.iter_mut().enumerate() {
        item.rank = i + 1;
    }

    let physical_hardware_qualification = PhysicalHardwareQualification {
        status: HardwareQualificationStatus::UnqualifiedNoGo,
        note: "Simulated Monte Carlo yield is conditional on offline PDK/material models; physical hardware remains UNQUALIFIED_NO_GO without authenticated physical bench measurements.".into(),
        authenticated_measurement_sha256: None,
    };

    let ci = wilson_score_95(passed_trials, total_trials)?;
    let mut disclosures = lab_scope.default_unmodeled_risk_disclosures();
    if !uncalibrated_components.is_empty() {
        disclosures.insert(
            0,
            format!(
                "Uncalibrated component tolerances assumed nominal/unverified ({})",
                uncalibrated_components.join(", ")
            ),
        );
    }
    let physics_build_success = PhysicsBuildSuccessReport {
        lab_scope,
        validation_tier: ValidationTier::ModelPredictedPreHardware,
        predicted_build_success_pct: ci.point_estimate * 100.0,
        wilson_95_lower_pct: ci.lower_95 * 100.0,
        wilson_95_upper_pct: ci.upper_95 * 100.0,
        wilson_95_half_width_pct: ((ci.upper_95 - ci.lower_95) * 0.5) * 100.0,
        passed_trials,
        failed_trials,
        total_trials,
        dominant_failure_modes: ranked.clone(),
        unmodeled_risk_disclosures: disclosures,
        end_of_life_reliability: None,
        quantum_yield_attribution: None,
    };

    if !uncalibrated_components.is_empty() {
        return Ok(YieldReport {
            format: YIELD_REPORT_FORMAT.into(),
            conditional_simulated_yield: ConditionalSimulatedYield {
                status: YieldStatus::Unknown,
                build_success_pct: None,
                wilson_95_lower_pct: None,
                wilson_95_upper_pct: None,
                passed_trials: 0,
                failed_trials: 0,
                total_trials,
                unknown_reason: Some(format!(
                    "INSUFFICIENT_MODEL_DATA: uncalibrated components lack tolerance data ({})",
                    uncalibrated_components.join(", ")
                )),
                uncalibrated_components: uncalibrated_components.to_vec(),
                tested_envelope,
            },
            physics_build_success,
            ranked_failures: ranked,
            domain_failure_counts,
            physical_hardware_qualification,
        });
    }

    Ok(YieldReport {
        format: YIELD_REPORT_FORMAT.into(),
        conditional_simulated_yield: ConditionalSimulatedYield {
            status: YieldStatus::Calibrated,
            build_success_pct: Some(ci.point_estimate * 100.0),
            wilson_95_lower_pct: Some(ci.lower_95 * 100.0),
            wilson_95_upper_pct: Some(ci.upper_95 * 100.0),
            passed_trials,
            failed_trials,
            total_trials,
            unknown_reason: None,
            uncalibrated_components: Vec::new(),
            tested_envelope,
        },
        physics_build_success,
        ranked_failures: ranked,
        domain_failure_counts,
        physical_hardware_qualification,
    })
}

/// User-placed active device evaluated during a multi-domain stress campaign (TODO V3-013).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveDesignDevice {
    pub component_id: String,
    pub net_id: String,
    #[serde(default = "default_active_device_kind")]
    pub kind: String,
    /// Optional explicit nominal gate/drain stress voltage (V); defaults to campaign `nominalVddV`.
    #[serde(default)]
    pub v_stress_v: Option<f64>,
    /// Optional explicit SOA breakdown limit (V); defaults to PDK core SOA (e.g. 1.95 V for SKY130A).
    #[serde(default)]
    pub soa_limit_v: Option<f64>,
    /// Whether calibrated corner tolerance models exist for this device; `false` triggers fail-closed UNKNOWN.
    #[serde(default = "default_true_bool")]
    pub calibrated: bool,
    /// Optional 3D scene coordinates `[x, y, z]` for direct camera focus & fault beacon placement.
    #[serde(default)]
    pub position_3d: Option<[f64; 3]>,
}

fn default_active_device_kind() -> String {
    "nmos".into()
}

fn default_true_bool() -> bool {
    true
}

/// User-routed copper trace evaluated against IPC-2221 ampacity & thermal limits (TODO V3-013).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveDesignTrace {
    pub trace_id: String,
    pub net_id: String,
    /// Nominal DC/RMS current carried by the trace (A).
    pub current_a: f64,
    /// Trace copper width (mm).
    #[serde(default = "default_trace_width_mm")]
    pub width_mm: f64,
    /// Copper plating thickness (um, default 35 um = 1 oz/ft^2).
    #[serde(default = "default_trace_thickness_um")]
    pub thickness_um: f64,
    /// Optional explicit ampacity cap (A); when omitted, computed via IPC-2221 external-layer formula.
    #[serde(default)]
    pub ampacity_limit_a: Option<f64>,
    /// Optional 3D scene coordinates `[x, y, z]` for direct camera focus & fault beacon placement.
    #[serde(default)]
    pub position_3d: Option<[f64; 3]>,
}

fn default_trace_width_mm() -> f64 {
    0.25
}

fn default_trace_thickness_um() -> f64 {
    35.0
}

/// Active arbitrary user design snapshot fed directly into live stress campaigns (TODO V3-013).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveDesignSpec {
    #[serde(default)]
    pub design_id: Option<String>,
    #[serde(default)]
    pub devices: Vec<ActiveDesignDevice>,
    #[serde(default)]
    pub traces: Vec<ActiveDesignTrace>,
}

/// IPC-2221 external copper trace ampacity in Amperes:
/// `I = 0.048 * (delta_T_C ^ 0.44) * (Area_mil2 ^ 0.725)`.
#[must_use]
pub fn ipc2221_copper_ampacity_a(width_mm: f64, thickness_um: f64, delta_t_c: f64) -> f64 {
    if !width_mm.is_finite()
        || !thickness_um.is_finite()
        || !delta_t_c.is_finite()
        || width_mm <= 0.0
        || thickness_um <= 0.0
        || delta_t_c <= 0.0
    {
        return 0.0;
    }
    let width_mil = width_mm * 39.370_078_74;
    let thickness_mil = thickness_um * 0.039_370_078_74;
    let area_mil2 = width_mil * thickness_mil;
    0.048 * delta_t_c.powf(0.44) * area_mil2.powf(0.725)
}

/// Strictly enforce `ValidationTier::ModelPredictedPreHardware` unless backed by a
/// well-formed 64-hex SHA-256 physical calibration manifest digest.
#[must_use]
pub fn resolve_validation_tier(verified_calibration_sha256: Option<&str>) -> ValidationTier {
    if let Some(hex) = verified_calibration_sha256 {
        let s = hex.trim();
        if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return ValidationTier::HardwareCalibrated;
        }
    }
    ValidationTier::ModelPredictedPreHardware
}

/// Construct a fail-closed `YieldReport` with `YieldStatus::Unknown` (`INSUFFICIENT_MODEL_DATA`)
/// when `n == 0` trials or model data is insufficient (never fabricates `100%`).
#[must_use]
pub fn unknown_insufficient_data_report(
    tested_envelope: TestedEnvelope,
    lab_scope: LabScope,
    reason: impl Into<String>,
    uncalibrated_components: Vec<String>,
) -> YieldReport {
    let reason_str = reason.into();
    let full_reason = if reason_str.contains("INSUFFICIENT_MODEL_DATA") {
        reason_str
    } else {
        format!("INSUFFICIENT_MODEL_DATA: {reason_str}")
    };
    let mut disclosures = lab_scope.default_unmodeled_risk_disclosures();
    disclosures.insert(0, full_reason.clone());
    YieldReport {
        format: YIELD_REPORT_FORMAT.into(),
        conditional_simulated_yield: ConditionalSimulatedYield {
            status: YieldStatus::Unknown,
            build_success_pct: None,
            wilson_95_lower_pct: None,
            wilson_95_upper_pct: None,
            passed_trials: 0,
            failed_trials: 0,
            total_trials: 0,
            unknown_reason: Some(full_reason),
            uncalibrated_components,
            tested_envelope,
        },
        physics_build_success: PhysicsBuildSuccessReport {
            lab_scope,
            validation_tier: ValidationTier::ModelPredictedPreHardware,
            predicted_build_success_pct: 0.0,
            wilson_95_lower_pct: 0.0,
            wilson_95_upper_pct: 0.0,
            wilson_95_half_width_pct: 0.0,
            passed_trials: 0,
            failed_trials: 0,
            total_trials: 0,
            dominant_failure_modes: Vec::new(),
            unmodeled_risk_disclosures: disclosures,
            end_of_life_reliability: None,
            quantum_yield_attribution: None,
        },
        ranked_failures: Vec::new(),
        domain_failure_counts: BTreeMap::new(),
        physical_hardware_qualification: PhysicalHardwareQualification {
            status: HardwareQualificationStatus::UnqualifiedNoGo,
            note: "Simulated Monte Carlo yield is UNKNOWN due to insufficient model/trial data; physical hardware remains UNQUALIFIED_NO_GO.".into(),
            authenticated_measurement_sha256: None,
        },
    }
}

// ============================================================================
// TODO V3-049 — Weighted Importance-Sampling Tail CI & Campaign Summary
// ============================================================================

/// Weighted 95% confidence interval for Importance Sampling rare-event estimates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeightedConfidenceInterval {
    pub p_hat: f64,
    pub std_error: f64,
    pub lower_95: f64,
    pub upper_95: f64,
    pub effective_sample_size: f64,
    pub z: f64,
}

/// Compute exact Horvitz-Thompson weighted probability estimate, effective sample size (ESS),
/// and 95% confidence bounds for Importance Sampling `(indicator_fail, likelihood_weight)` pairs.
pub fn weighted_importance_ci_95(
    samples: &[(bool, f64)],
) -> Result<WeightedConfidenceInterval, String> {
    if samples.is_empty() {
        return Err("weighted IS CI requires at least 1 sample".into());
    }
    let n = samples.len() as f64;
    let mut sum_y = 0.0;
    let mut sum_y2 = 0.0;
    let mut sum_w_all = 0.0;
    let mut sum_w2_all = 0.0;
    for &(fail, w) in samples {
        if !w.is_finite() || w < 0.0 {
            return Err(format!("invalid likelihood ratio weight {w}"));
        }
        sum_w_all += w;
        sum_w2_all += w * w;
        let y = if fail { w } else { 0.0 };
        sum_y += y;
        sum_y2 += y * y;
    }
    if sum_w2_all <= 0.0 {
        return Err("weighted IS CI degenerate zero-weight sum".into());
    }
    let p_hat = (sum_y / n).clamp(0.0, 1.0);
    let var_y = ((sum_y2 / n) - p_hat * p_hat).max(0.0);
    let std_error = (var_y / n).sqrt();
    // Estimator ESS (Kish) over failure-region importance weights (standard rare-event IS definition).
    let ess = if sum_y2 > 0.0 {
        (sum_y * sum_y) / sum_y2
    } else {
        (sum_w_all * sum_w_all) / sum_w2_all
    };
    let z = WILSON_Z_95;
    Ok(WeightedConfidenceInterval {
        p_hat,
        std_error,
        lower_95: (p_hat - z * std_error).clamp(0.0, 1.0),
        upper_95: (p_hat + z * std_error).clamp(0.0, 1.0),
        effective_sample_size: ess,
        z,
    })
}

/// Statistical PDK campaign summary carrying explicit `MODEL_PREDICTED_PRE_HARDWARE` provenance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatisticalCampaignSummary {
    pub campaign_id: String,
    pub validation_tier: ValidationTier,
    pub total_trials: usize,
    pub passed_trials: usize,
    pub failed_trials: usize,
    pub wilson_95: WilsonInterval,
    pub failure_attribution: BTreeMap<String, usize>,
    pub attribution_note: String,
}

impl StatisticalCampaignSummary {
    /// Construct a fail-closed statistical campaign summary enforcing `ModelPredictedPreHardware`
    /// whenever hardware silicon bench calibration is absent.
    pub fn build_pre_hardware(
        campaign_id: impl Into<String>,
        passed: usize,
        total: usize,
        failure_attribution: BTreeMap<String, usize>,
    ) -> Result<Self, String> {
        let wilson_95 = wilson_score_95(passed, total)?;
        let failed = total - passed;
        Ok(Self {
            campaign_id: campaign_id.into(),
            validation_tier: ValidationTier::ModelPredictedPreHardware,
            total_trials: total,
            passed_trials: passed,
            failed_trials: failed,
            wilson_95,
            failure_attribution,
            attribution_note: "MODEL_PREDICTED_PRE_HARDWARE: foundry PDK covariance and Pelgrom mismatch simulation (not measured wafer silicon yield)".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wilson_95_matches_exact_textbook_values() {
        // 50 / 100 -> p_hat = 0.5, Wilson 95% = [0.40383, 0.59617]
        let ci = wilson_score_95(50, 100).unwrap();
        assert!((ci.point_estimate - 0.5).abs() < 1e-12);
        assert!(
            (ci.lower_95 - 0.4038315).abs() < 1e-5,
            "lower={}",
            ci.lower_95
        );
        assert!(
            (ci.upper_95 - 0.5961685).abs() < 1e-5,
            "upper={}",
            ci.upper_95
        );

        // 1000 / 1000 -> upper == 1.0, lower ~ 0.99617
        let ci_full = wilson_score_95(1000, 1000).unwrap();
        assert!((ci_full.upper_95 - 1.0).abs() < 1e-12);
        assert!(ci_full.lower_95 > 0.995 && ci_full.lower_95 < 1.0);

        // 0 / 1000 -> lower == 0.0, upper > 0
        let ci_zero = wilson_score_95(0, 1000).unwrap();
        assert_eq!(ci_zero.lower_95, 0.0);
        assert!(ci_zero.upper_95 > 0.0 && ci_zero.upper_95 < 0.005);

        // Fail-closed on invalid denominators
        assert!(wilson_score_95(0, 0).is_err());
        assert!(wilson_score_95(11, 10).is_err());
    }
}

#[cfg(test)]
mod wave1b_yield_report_fail_closed_tests {
    use super::*;

    fn env() -> TestedEnvelope {
        TestedEnvelope {
            pdk: "sky130".into(),
            vdd_nominal_v: 1.8,
            supply_ripple_pct: 5.0,
            temp_min_c: -40.0,
            temp_max_c: 125.0,
            corners: vec!["SS".into(), "TT".into(), "FF".into()],
            seed: 42,
        }
    }

    #[test]
    fn rejects_out_of_range_trial_index() {
        let recs = vec![
            TrialDomainRecord {
                trial_index: 0,
                flags: vec![],
                evaluated_domains: vec![],
            },
            TrialDomainRecord {
                trial_index: 5,
                flags: vec![],
                evaluated_domains: vec![],
            },
        ];
        assert!(aggregate_yield_report(2, &recs, &[], env()).is_err());
    }

    #[test]
    fn rejects_missing_required_domain_receipt_on_empty_flags() {
        let recs = vec![TrialDomainRecord {
            trial_index: 0,
            flags: vec![],
            evaluated_domains: vec![FailureDomain::Sky130SoaOverstress],
        }];
        let err = aggregate_yield_report_with_required_domains(
            1,
            &recs,
            &[
                FailureDomain::Sky130SoaOverstress,
                FailureDomain::CopperFusing,
            ],
            &[],
            env(),
        )
        .unwrap_err();
        assert!(err.contains("missing execution receipt"));
    }

    #[test]
    fn updates_unit_when_worst_shortfall_increases() {
        let recs = vec![
            TrialDomainRecord {
                trial_index: 0,
                flags: vec![TrialFailureFlag {
                    domain: FailureDomain::CopperFusing,
                    component_id: "R1".into(),
                    node_id: "n1".into(),
                    corner: "TT".into(),
                    margin_shortfall: 10.0,
                    unit: "mC".into(),
                }],
                evaluated_domains: vec![FailureDomain::CopperFusing],
            },
            TrialDomainRecord {
                trial_index: 1,
                flags: vec![TrialFailureFlag {
                    domain: FailureDomain::CopperFusing,
                    component_id: "R1".into(),
                    node_id: "n1".into(),
                    corner: "FF".into(),
                    margin_shortfall: 25.0,
                    unit: "C".into(),
                }],
                evaluated_domains: vec![FailureDomain::CopperFusing],
            },
        ];
        let rep = aggregate_yield_report_with_required_domains(
            2,
            &recs,
            &[FailureDomain::CopperFusing],
            &[],
            env(),
        )
        .unwrap();
        assert_eq!(rep.ranked_failures[0].unit, "C");
        assert_eq!(rep.ranked_failures[0].max_margin_shortfall, 25.0);
    }
}
