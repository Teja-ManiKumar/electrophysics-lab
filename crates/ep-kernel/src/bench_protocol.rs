//! TODO 9.1.1 — Minimum-Cost Bench Protocol Generator (`ep-kernel/bench-protocol/1`).
//!
//! Translates a `YieldReport` / `PhysicsBuildSuccessReport` into a prioritized,
//! budget-aware physical measurement plan (oscilloscope/logic-analyzer capture vectors,
//! IR thermal camera points, VNA/TDR sweeps, cryogenic IQ/thermometry checks, and
//! foundry shuttle test structures) ranked by uncertainty reduction per dollar.
//! Zero external runtime dependencies; wasm32-compatible; fail-closed SHA-256 sealed.

use ep_core::yield_report::{
    FailureDomain, LabScope, RankedFailureAttribution, ValidationTier, YieldReport,
    YIELD_REPORT_FORMAT,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt::Write as _;

pub const BENCH_PROTOCOL_VERSION: &str = "ep-kernel/bench-protocol/1";
pub const MAX_PROTOCOL_STEPS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BenchInstrumentKind {
    Oscilloscope,
    LogicAnalyzer,
    ThermalCamera,
    VectorNetworkAnalyzer,
    FoundryShuttleTestStructure,
    CryoThermometerAndReadout,
}

impl BenchInstrumentKind {
    /// Open interchange format imported by `crate::lab_importers` for this instrument class.
    pub fn recommended_importer_format(self) -> &'static str {
        match self {
            Self::Oscilloscope => "oscilloscope_csv_or_bin",
            Self::LogicAnalyzer => "sr_zip_archive",
            Self::ThermalCamera => "iv_cv_or_csv",
            Self::VectorNetworkAnalyzer => "touchstone_snp",
            Self::FoundryShuttleTestStructure => "wafer_pcm_mdm",
            Self::CryoThermometerAndReadout => "qpu_b8_iq_xeb_decay",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MeasurementStep {
    pub step_id: String,
    pub rank: usize,
    pub instrument: BenchInstrumentKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_domain: Option<FailureDomain>,
    pub target_component: String,
    pub target_node: String,
    pub target_corner: String,
    pub procedure_title: String,
    pub capture_vectors: Vec<String>,
    /// Modeled reduction in uncertainty / Wilson 95% half-width (percentage points).
    pub expected_uncertainty_reduction_pct: f64,
    pub estimated_cost_usd: f64,
    pub estimated_duration_min: f64,
    pub information_gain_per_dollar: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub addresses_uncalibrated_component: Option<String>,
    pub pass_criteria: String,
    pub citation: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchProtocolRequest {
    pub design_id: String,
    pub yield_report: YieldReport,
    #[serde(default)]
    pub budget_usd: Option<f64>,
    #[serde(default)]
    pub max_steps: Option<usize>,
    #[serde(default)]
    pub target_wilson_half_width_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BenchProtocolPlan {
    pub version: String,
    pub design_id: String,
    pub lab_scope: LabScope,
    pub current_validation_tier: ValidationTier,
    pub baseline_wilson_half_width_pct: f64,
    pub projected_wilson_half_width_pct: f64,
    pub projected_uncertainty_reduction_pct: f64,
    pub total_estimated_cost_usd: f64,
    pub total_estimated_duration_min: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget_usd: Option<f64>,
    pub selected_steps: Vec<MeasurementStep>,
    pub deferred_steps: Vec<MeasurementStep>,
    pub unmodeled_risks_targeted: Vec<String>,
    pub upgrade_path_note: String,
    pub plan_sha256: String,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

fn sanitize_design_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err("designId must be 1..=64 ASCII characters".into());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    {
        return Err(
            "designId may only contain ASCII letters, digits, '_' and '-' (no path separators)"
                .into(),
        );
    }
    Ok(trimmed.to_string())
}

fn sanitize_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "node".into()
    } else {
        out
    }
}

fn build_step_for_failure(
    idx: usize,
    f: &RankedFailureAttribution,
    base_half_width: f64,
    vdd_v: f64,
    temp_max_c: f64,
) -> MeasurementStep {
    let impact_weight = (0.35 + f.failure_rate.clamp(0.0, 1.0) * 0.65).clamp(0.25, 1.0);
    let effective_unc = base_half_width.max(2.0);

    let (instrument, title, vectors, cost_usd, dur_min, criteria) = match f.domain {
        FailureDomain::Sky130SoaOverstress => (
            BenchInstrumentKind::Oscilloscope,
            format!("Oscilloscope Gate-Oxide Peak Overshoot Capture ({})", f.component_id),
            vec![
                format!("Probe node '{}' with >=1 GHz active low-C probe (<=1 pF)", f.node_id),
                format!("Sweep VDD from {:.2} V to {:.2} V under {} corner load step", vdd_v * 0.9, vdd_v * 1.1, f.worst_corner),
                "Trigger rising edge > 1.85 V, record 100k waveforms peak-hold envelope".into(),
            ],
            120.0,
            25.0,
            "Peak pairwise |Vgs|, |Vgd|, |Vds| <= 1.95 V across 100% of captured transients".into(),
        ),
        FailureDomain::MultiRadixNoiseMarginCollapse => (
            BenchInstrumentKind::LogicAnalyzer,
            format!("Multi-Radix Threshold & Eye-Margin Sweep ({})", f.component_id),
            vec![
                format!("Attach logic analyzer + mixed-domain scope to '{}' ({})", f.component_id, f.node_id),
                "Apply exhaustive multi-level ramp + PRBS-15 vector set across logic thresholds".into(),
                format!("Capture eye height & static noise margin at T={:.1} C and nominal +/-10% VDD", temp_max_c),
            ],
            95.0,
            20.0,
            format!("Measured noise margin exceeds spec with >= {:.3} {} positive headroom", f.max_margin_shortfall.max(0.05), if f.unit.is_empty() { "V" } else { &f.unit }),
        ),
        FailureDomain::CopperFusing => (
            BenchInstrumentKind::ThermalCamera,
            format!("IR Thermography & 4-Wire Kelvin Trace Heating Test ({})", f.component_id),
            vec![
                format!("Emissivity-calibrated IR ROI centered on trace '{}' / node '{}'", f.component_id, f.node_id),
                "Step DC current in 10% increments up to worst-case surge with 60 s thermal soak".into(),
                "Record dR/R via 4-wire Kelvin sense to cross-check Cu TCR temperature rise".into(),
            ],
            140.0,
            35.0,
            "Steady-state & surge trace temperature strictly < 150 C (and << 1085 C fusing threshold)".into(),
        ),
        FailureDomain::Fr4Delamination => (
            BenchInstrumentKind::ThermalCamera,
            format!("PCB FR-4 Hotspot IR Map & Thermocouple Soak ({})", f.component_id),
            vec![
                format!("Calibrated IR thermal map across PCB zone '{}' (emissivity 0.92 matte coating)", f.component_id),
                format!("Ambient chamber soak at {:.1} C while driving full board power envelope", temp_max_c),
                "Log top/bottom board delta-T every 1 s until dT/dt < 0.1 C/min".into(),
            ],
            130.0,
            40.0,
            "Peak FR-4 laminate temperature < 120 C (below 130 C Tg and << 260 C delamination)".into(),
        ),
        FailureDomain::SiliconThermalRunaway => (
            BenchInstrumentKind::ThermalCamera,
            format!("Die Junction Temperature & Thermal-Diode Calibration ({})", f.component_id),
            vec![
                format!("Measure on-die thermal sense diode + IR microscope spot at '{}'", f.node_id),
                "Sweep power dissipation from 25% to 100% TDP; extract R_theta_JA and R_theta_JC".into(),
                "Verify thermal shutdown / leakage stability at worst-case ambient".into(),
            ],
            180.0,
            45.0,
            "Steady-state junction temperature Tj <= 125 C with negative thermal feedback margin (<< 200 C runaway)".into(),
        ),
        FailureDomain::TimingSetupViolation => (
            BenchInstrumentKind::Oscilloscope,
            format!("Clock-to-Q & Critical-Path Shmoo Capture ({})", f.component_id),
            vec![
                format!("Capture launch/capture clock skew and data arrival at '{}' ({})", f.component_id, f.node_id),
                format!("Run Vdd-vs-frequency shmoo around {:.2} V at {} corner temperature", vdd_v, f.worst_corner),
                "Measure 10,000-cycle TIE jitter histogram and worst-case setup/hold slack".into(),
            ],
            150.0,
            30.0,
            "Measured setup & hold slack > 0 ps across full voltage/temperature shmoo".into(),
        ),
        FailureDomain::CryoQuench => (
            BenchInstrumentKind::CryoThermometerAndReadout,
            format!("Mixing-Chamber RuOx Thermometry & Drive-Power Load Sweep ({})", f.component_id),
            vec![
                format!("Log calibrated RuOx thermometer at 15 mK MXC stage while sweeping '{}'", f.component_id),
                "Step RF drive attenuation / pulse duty cycle from -60 dBm to nominal readout power".into(),
                "Measure static + dynamic MXC heat load against dilution fridge cooling curve".into(),
            ],
            850.0,
            90.0,
            "MXC temperature remains <= 20 mK and total heat load stays strictly below 12 mW / fridge budget".into(),
        ),
        FailureDomain::SiliconDrcLvsViolation => (
            BenchInstrumentKind::FoundryShuttleTestStructure,
            format!("MPW Shuttle PCM Coupon & Ring-Oscillator Characterization ({})", f.component_id),
            vec![
                format!("Include isolated '{}' macro + 101-stage SKY130A ring oscillator on MPW shuttle", f.component_id),
                "Measure wafer-lot Id-Vg / Vth / Kelvin via-chain resistance across >= 5 die sites".into(),
                "Cross-check extracted post-layout RCX delay against measured ring-oscillator frequency".into(),
            ],
            1800.0,
            240.0,
            "All PCM Kelvin chains continuous; measured Vth & RO delay within calibrated corner envelope".into(),
        ),
        FailureDomain::ChipSocDvfsThermalViolation => (
            BenchInstrumentKind::ThermalCamera,
            format!("SoC Multi-Tile TDP Power-Rail & IR Thermography Profile ({})", f.component_id),
            vec![
                format!("Instrument VDD_CORE shunt + IR thermal camera over tile '{}'", f.component_id),
                "Execute sustained RV32IM + Systolic TPU GEMM workload while logging DVFS throttle events".into(),
                "Capture simultaneous tile wakeup VRM droop on 500 MHz oscilloscope".into(),
            ],
            220.0,
            45.0,
            "Package power <= budget, VRM droop <= 5%, and Tj stays below 125 C DVFS trip without runaway".into(),
        ),
        FailureDomain::PcbSiPiDrcViolation => (
            BenchInstrumentKind::VectorNetworkAnalyzer,
            format!("2-Port VNA / TDR Impedance & PDN Z(f) Sweep ({})", f.component_id),
            vec![
                format!("SOLT-calibrated 2-port VNA sweep (10 MHz - 10 GHz) on net '{}'", f.node_id),
                "Extract TDR differential impedance Z_diff, insertion loss S21, and return loss S11".into(),
                "Measure 2-port shunt-thru PDN impedance Z(f) from 10 kHz to 500 MHz".into(),
            ],
            280.0,
            50.0,
            "Z_diff within +/-10% of target, S21 passive & within eye mask, PDN Z(f) below target mask".into(),
        ),
        FailureDomain::QuantumQecLogicalThreshold => (
            BenchInstrumentKind::CryoThermometerAndReadout,
            format!("Transmon T1/T2, Single/Two-Qubit RB & IQ Readout Discrimination ({})", f.component_id),
            vec![
                format!("Run T1 inversion-recovery, T2 Echo, and 1Q/2Q randomized benchmarking on '{}'", f.component_id),
                "Collect 10,000 single-shot I/Q blobs for |0> and |1> to measure readout assignment fidelity".into(),
                "Run d=3 repetition / surface parity cycles to verify physical error rate p_phys < p_th".into(),
            ],
            950.0,
            120.0,
            "Measured 2Q gate + readout error rates fall strictly below QEC suppression threshold".into(),
        ),
        FailureDomain::QuantumFrequencyCollision => (
            BenchInstrumentKind::CryoThermometerAndReadout,
            format!("Multi-Qubit Spectroscopy & Coupled Frequency-Collision Audit ({})", f.component_id),
            vec![
                format!("Sweep qubit spectroscopy across coupled edge '{}' to measure dressed f01 and anharmonicity alpha", f.component_id),
                "Verify |f_i - f_j| and straddling |f_i - (f_j + alpha_j)| exceed collision avoidance bands".into(),
                "Measure residual static ZZ crosstalk between neighboring qubits".into(),
            ],
            650.0,
            90.0,
            "Zero Type-1/2/3 frequency collisions across all coupled edges on the cooldown".into(),
        ),
        FailureDomain::ElectromigrationWearout => (
            BenchInstrumentKind::FoundryShuttleTestStructure,
            format!("JEDEC JEP122 Accelerated Electromigration Kelvin-Sense Stress ({})", f.component_id),
            vec![
                format!("Apply accelerated DC current density on interconnect '{}' at elevated chuck temperatures", f.component_id),
                "Log 4-wire Kelvin resistance drift Delta R / R0 continuously until 10% failure criterion".into(),
                "Extract Black's law (A, n, Ea) and verify short-length Blech (J*L)_crit threshold".into(),
            ],
            420.0,
            75.0,
            "Extrapolated mission-life EM failure probability meets target FIT and resistance shift <= 10%".into(),
        ),
        FailureDomain::GateOxideTddbWearout => (
            BenchInstrumentKind::FoundryShuttleTestStructure,
            format!("Constant-Voltage Stress (CVS) Weibull Gate-Oxide TDDB Test ({})", f.component_id),
            vec![
                format!("Run multi-field CVS gate-leakage stress on capacitor test structures for '{}'", f.component_id),
                "Fit Weibull slope beta and characteristic life eta(Eox, T) with Poisson area scaling".into(),
                "Extrapolate active-gate-area F(t_mission) to nominal operating Vdd and Tj".into(),
            ],
            460.0,
            80.0,
            "Area-scaled Weibull TDDB breakdown probability at end-of-life stays below target budget".into(),
        ),
        FailureDomain::BtiHciAgingWearout => (
            BenchInstrumentKind::FoundryShuttleTestStructure,
            format!("Measure-Stress-Measure (MSM) NBTI/PBTI & HCI Drift Characterization ({})", f.component_id),
            vec![
                format!("Apply HTOL/MSM gate and drain stress cycles on '{}' with microsecond recovery readout", f.component_id),
                "Extract Delta Vth(t, T, Vov, duty) power-law exponent n, activation energy Ea, and recovery factor".into(),
                "Verify end-of-life ring-oscillator timing slack and differential-pair offset drift".into(),
            ],
            440.0,
            70.0,
            "End-of-life Delta Vth preserves positive STA setup slack and analog offset within spec".into(),
        ),
    };

    let unc_red = round4((effective_unc * 0.45 * impact_weight).max(0.25));
    let gain_per_dollar = round4(unc_red / cost_usd);

    MeasurementStep {
        step_id: format!(
            "meas_{}_{}",
            idx + 1,
            sanitize_slug(&format!("{}_{}", f.component_id, f.node_id))
        ),
        rank: 0,
        instrument,
        target_domain: Some(f.domain),
        target_component: f.component_id.clone(),
        target_node: f.node_id.clone(),
        target_corner: f.worst_corner.clone(),
        procedure_title: title,
        capture_vectors: vectors,
        expected_uncertainty_reduction_pct: unc_red,
        estimated_cost_usd: cost_usd,
        estimated_duration_min: dur_min,
        information_gain_per_dollar: gain_per_dollar,
        addresses_uncalibrated_component: None,
        pass_criteria: criteria,
        citation: f.citation.clone(),
    }
}

fn build_step_for_uncalibrated(idx: usize, comp: &str, vdd_v: f64) -> MeasurementStep {
    let cost_usd = 160.0;
    let unc_red = 12.0; // Replacing UNKNOWN with calibrated corner tolerance yields largest uncertainty collapse
    MeasurementStep {
        step_id: format!("cal_{}_{}", idx + 1, sanitize_slug(comp)),
        rank: 0,
        instrument: BenchInstrumentKind::Oscilloscope,
        target_domain: None,
        target_component: comp.to_string(),
        target_node: "terminals_all".into(),
        target_corner: "TT_FF_SS".into(),
        procedure_title: format!("Bench Corner & Tolerance Characterization for Uncalibrated '{comp}'"),
        capture_vectors: vec![
            format!("Measure DC I-V / transfer curve of '{comp}' across 0 V .. {:.2} V at 25 C and 85 C", vdd_v * 1.1),
            format!("Sample >= 5 physical parts of '{comp}' to extract mean & 3-sigma tolerance bounds"),
            "Export SHA-256-sealed CSV record for Section 9.1.2 held-out hardware ingestion".into(),
        ],
        expected_uncertainty_reduction_pct: unc_red,
        estimated_cost_usd: cost_usd,
        estimated_duration_min: 40.0,
        information_gain_per_dollar: round4(unc_red / cost_usd),
        addresses_uncalibrated_component: Some(comp.to_string()),
        pass_criteria: "Bounded 3-sigma tolerance table & residual error verified on held-out test vector".into(),
        citation: "docs/VERIFICATION_STATUS.md (Law 5: uncalibrated component requires measured tolerance data)".into(),
    }
}

fn build_baseline_steps_for_lab(
    scope: LabScope,
    base_half_width: f64,
    vdd_v: f64,
) -> Vec<MeasurementStep> {
    let unc = base_half_width.max(1.5);
    let make = |id: &str,
                inst: BenchInstrumentKind,
                comp: &str,
                node: &str,
                title: &str,
                vecs: Vec<String>,
                red_frac: f64,
                cost: f64,
                dur: f64,
                crit: &str| {
        let red = round4((unc * red_frac).max(0.2));
        MeasurementStep {
            step_id: id.into(),
            rank: 0,
            instrument: inst,
            target_domain: None,
            target_component: comp.into(),
            target_node: node.into(),
            target_corner: "TT".into(),
            procedure_title: title.into(),
            capture_vectors: vecs,
            expected_uncertainty_reduction_pct: red,
            estimated_cost_usd: cost,
            estimated_duration_min: dur,
            information_gain_per_dollar: round4(red / cost),
            addresses_uncalibrated_component: None,
            pass_criteria: crit.into(),
            citation: "docs/MASTER_PLAN.md Section 9.1.1 (Baseline Hardware Uncertainty Reduction)"
                .into(),
        }
    };

    match scope {
        LabScope::Logic => vec![
            make(
                "base_logic_la",
                BenchInstrumentKind::LogicAnalyzer,
                "logic_dut",
                "bus_io",
                "Logic Analyzer Exhaustive Truth-Table & Propagation-Delay Capture",
                vec![
                    "Drive full stimulus truth-table vectors at nominal and +/-5% VDD".into(),
                    "Capture glitch-free output transitions and worst-case propagation delay".into(),
                ],
                0.45,
                85.0,
                20.0,
                "100% truth-table match with positive timing & noise-margin headroom",
            ),
            make(
                "base_logic_scope",
                BenchInstrumentKind::Oscilloscope,
                "logic_dut",
                "vdd_rail",
                "Power-Rail Simultaneous Switching Noise (SSN) Capture",
                vec![
                    format!("AC-coupled 500 MHz scope on VDD ({:.2} V) during all-outputs toggle", vdd_v),
                ],
                0.30,
                110.0,
                20.0,
                "Peak rail bounce < 5% of nominal VDD",
            ),
        ],
        LabScope::Silicon => vec![
            make(
                "base_silicon_scope",
                BenchInstrumentKind::Oscilloscope,
                "silicon_die",
                "vdd_io",
                "Bench Oscilloscope Supply & Switching Waveform Verification",
                vec![
                    format!("Capture VDD={:.2} V ramp, static Idq, and switching edges on probe station", vdd_v),
                ],
                0.35,
                130.0,
                30.0,
                "Measured waveforms stay inside 1.95 V SOA and match simulated corner envelope",
            ),
            make(
                "base_silicon_shuttle",
                BenchInstrumentKind::FoundryShuttleTestStructure,
                "sky130a_pcm",
                "wafer_lot",
                "SKY130A MPW Shuttle Ring-Oscillator & Kelvin MOSFET Wafer Coupon",
                vec![
                    "Tape out 101-stage ring oscillator + isolated NMOS/PMOS Kelvin structures".into(),
                    "Extract wafer-lot Vth, Id_sat, and metal sheet resistance across 5 dies".into(),
                ],
                0.55,
                1800.0,
                240.0,
                "Wafer-lot PCM parameters anchor silicon model to HARDWARE_CALIBRATED tier",
            ),
        ],
        LabScope::ChipsSoc => vec![
            make(
                "base_soc_thermal",
                BenchInstrumentKind::ThermalCamera,
                "soc_package",
                "die_hotspot",
                "SoC Sustained Workload IR Thermography & Power Telemetry",
                vec![
                    "Run RV32IM + TPU benchmark workload; log IR package hotspot and VRM current".into(),
                ],
                0.45,
                175.0,
                35.0,
                "Sustained Tj < 105 C with measured power within +/-10% of ep-chip model",
            ),
            make(
                "base_soc_scope",
                BenchInstrumentKind::Oscilloscope,
                "soc_vrm",
                "vdd_core",
                "Core Rail Load-Step Transient Droop Capture",
                vec![
                    "Trigger on TPU wakeup edge; measure peak voltage droop and settling time".into(),
                ],
                0.35,
                130.0,
                25.0,
                "VRM transient droop <= 5% and zero brownout/reset events",
            ),
        ],
        LabScope::Pcb => vec![
            make(
                "base_pcb_vna",
                BenchInstrumentKind::VectorNetworkAnalyzer,
                "pcb_channel",
                "diff_pair",
                "VNA / TDR Controlled-Impedance & PDN Impedance Baseline",
                vec![
                    "Measure TDR Z0 / Z_diff and 2-port S21 insertion loss across target bandwidth".into(),
                ],
                0.50,
                260.0,
                45.0,
                "Measured Z0 within +/-10% and insertion loss within simulated SI/PI bound",
            ),
            make(
                "base_pcb_thermal",
                BenchInstrumentKind::ThermalCamera,
                "pcb_power_plane",
                "hotspot",
                "Board-Level Full-Load IR Thermal Verification",
                vec![
                    "Capture calibrated IR thermal image after 30 min full-load soak".into(),
                ],
                0.35,
                125.0,
                35.0,
                "Max board temperature < 110 C with zero solder/FR-4 hot spots",
            ),
        ],
        LabScope::Quantum => vec![
            make(
                "base_qpu_cryo",
                BenchInstrumentKind::CryoThermometerAndReadout,
                "qpu_mxc",
                "mxc_15mk",
                "Dilution Fridge MXC Base-Temp & Single-Qubit T1/T2/IQ Verification",
                vec![
                    "Record RuOx 15 mK stage temperature stability under active readout pulses".into(),
                    "Measure T1, T2 Echo, and 10k-shot I/Q assignment fidelity".into(),
                ],
                0.55,
                850.0,
                90.0,
                "MXC <= 20 mK and measured T1/T2/fidelity match ep-quantum Lindblad/Kraus priors",
            ),
        ],
        LabScope::FullSystem => vec![
            make(
                "base_sys_scope",
                BenchInstrumentKind::Oscilloscope,
                "system_rails",
                "vdd_main",
                "System Power-Rail & Signal Integrity Oscilloscope Capture",
                vec![
                    format!("Probe main supply rail ({:.2} V) and critical clock/reset lines", vdd_v),
                ],
                0.35,
                120.0,
                25.0,
                "Supply ripple and signal overshoot remain inside component SOA limits",
            ),
            make(
                "base_sys_thermal",
                BenchInstrumentKind::ThermalCamera,
                "system_enclosure",
                "hotspot",
                "Full-System Steady-State IR Thermal Profile",
                vec![
                    "Capture IR thermal map of die, regulator, and PCB power traces under full load".into(),
                ],
                0.35,
                140.0,
                35.0,
                "All components remain within rated junction and FR-4 Tg temperature limits",
            ),
            make(
                "base_sys_vna",
                BenchInstrumentKind::VectorNetworkAnalyzer,
                "system_interconnect",
                "hs_channel",
                "High-Speed Interconnect VNA / TDR Verification",
                vec![
                    "Run 2-port VNA sweep on primary high-speed channel to verify impedance & loss".into(),
                ],
                0.25,
                260.0,
                45.0,
                "Channel return/insertion loss matches simulated S-parameter bounds",
            ),
        ],
    }
}

fn compute_plan_seal(plan: &BenchProtocolPlan) -> String {
    let canonical = json!({
        "version": plan.version,
        "designId": plan.design_id,
        "labScope": plan.lab_scope,
        "currentValidationTier": plan.current_validation_tier,
        "baselineWilsonHalfWidthPct": plan.baseline_wilson_half_width_pct,
        "projectedWilsonHalfWidthPct": plan.projected_wilson_half_width_pct,
        "projectedUncertaintyReductionPct": plan.projected_uncertainty_reduction_pct,
        "totalEstimatedCostUsd": plan.total_estimated_cost_usd,
        "totalEstimatedDurationMin": plan.total_estimated_duration_min,
        "budgetUsd": plan.budget_usd,
        "selectedSteps": plan.selected_steps,
        "deferredSteps": plan.deferred_steps,
        "unmodeledRisksTargeted": plan.unmodeled_risks_targeted,
        "upgradePathNote": plan.upgrade_path_note,
    });
    sha256_hex(&serde_json::to_vec(&canonical).unwrap_or_default())
}

/// Fail-closed verification of a serialized/reloaded `BenchProtocolPlan`.
pub fn verify_bench_protocol(plan: &BenchProtocolPlan) -> Result<(), String> {
    if plan.version != BENCH_PROTOCOL_VERSION {
        return Err(format!(
            "unsupported bench protocol version '{}' (expected '{BENCH_PROTOCOL_VERSION}')",
            plan.version
        ));
    }
    sanitize_design_id(&plan.design_id)?;
    if plan.selected_steps.is_empty() && plan.deferred_steps.is_empty() {
        return Err("bench protocol plan contains zero measurement steps".into());
    }
    if let Some(budget) = plan.budget_usd {
        if !budget.is_finite() || budget <= 0.0 {
            return Err("invalid budgetUsd in bench protocol plan".into());
        }
        if plan.total_estimated_cost_usd > budget + 1e-6 {
            return Err(format!(
                "selected steps cost (${:.2}) exceeds declared budget (${:.2})",
                plan.total_estimated_cost_usd, budget
            ));
        }
    }
    let expected = compute_plan_seal(plan);
    if plan.plan_sha256 != expected {
        return Err(format!(
            "bench protocol SHA-256 mismatch (declared {}, actual {expected})",
            plan.plan_sha256
        ));
    }
    Ok(())
}

/// Generate a minimum-cost bench measurement plan to maximally reduce uncertainty
/// in `PhysicsBuildSuccessReport` under optional budget / target-uncertainty caps.
pub fn generate_bench_protocol(req: &BenchProtocolRequest) -> Result<BenchProtocolPlan, String> {
    let design_id = sanitize_design_id(&req.design_id)?;
    let yr = &req.yield_report;
    if yr.format != YIELD_REPORT_FORMAT {
        return Err(format!(
            "unsupported yieldReport format '{}' (expected '{YIELD_REPORT_FORMAT}')",
            yr.format
        ));
    }
    let pbs = &yr.physics_build_success;
    if pbs.total_trials == 0 {
        return Err("yieldReport.physicsBuildSuccess.totalTrials must be >= 1".into());
    }
    if let Some(b) = req.budget_usd {
        if !b.is_finite() || b <= 0.0 {
            return Err("budgetUsd must be finite and > 0".into());
        }
    }
    if let Some(t) = req.target_wilson_half_width_pct {
        if !t.is_finite() || t < 0.0 || t >= 50.0 {
            return Err("targetWilsonHalfWidthPct must be finite and in [0, 50)".into());
        }
    }
    let max_steps = match req.max_steps {
        Some(0) => return Err("maxSteps must be >= 1".into()),
        Some(n) if n > MAX_PROTOCOL_STEPS => {
            return Err(format!(
                "maxSteps ({n}) exceeds limit ({MAX_PROTOCOL_STEPS})"
            ));
        }
        Some(n) => n,
        None => MAX_PROTOCOL_STEPS,
    };

    let base_hw = round4(pbs.wilson_95_half_width_pct.max(0.0));
    let vdd_v = yr.conditional_simulated_yield.tested_envelope.vdd_nominal_v;
    let temp_max_c = yr.conditional_simulated_yield.tested_envelope.temp_max_c;

    let mut candidates: Vec<MeasurementStep> = Vec::new();
    let mut seen_keys: BTreeSet<String> = BTreeSet::new();

    // 1. Uncalibrated components always produce candidate bench characterization steps first.
    for (idx, comp) in yr
        .conditional_simulated_yield
        .uncalibrated_components
        .iter()
        .enumerate()
    {
        let trimmed = comp.trim();
        if trimmed.is_empty() {
            continue;
        }
        let key = format!("uncal:{trimmed}");
        if seen_keys.insert(key) {
            candidates.push(build_step_for_uncalibrated(idx, trimmed, vdd_v));
        }
    }

    // 2. Ranked physical failures across all domains.
    for (idx, f) in yr.ranked_failures.iter().enumerate() {
        if f.failing_trials == 0 {
            continue;
        }
        let key = format!("fail:{:?}:{}:{}", f.domain, f.component_id, f.node_id);
        if seen_keys.insert(key) {
            candidates.push(build_step_for_failure(idx, f, base_hw, vdd_v, temp_max_c));
        }
    }

    // 3. If no ranked failures and no uncalibrated parts, emit baseline lab-scope hardware verification steps.
    if candidates.is_empty() {
        candidates.extend(build_baseline_steps_for_lab(pbs.lab_scope, base_hw, vdd_v));
    }

    // Sort by highest information gain per dollar (minimum-cost uncertainty reduction),
    // breaking ties by lowest cost then deterministic step_id.
    candidates.sort_by(|a, b| {
        b.addresses_uncalibrated_component
            .is_some()
            .cmp(&a.addresses_uncalibrated_component.is_some())
            .then_with(|| {
                b.information_gain_per_dollar
                    .total_cmp(&a.information_gain_per_dollar)
            })
            .then_with(|| a.estimated_cost_usd.total_cmp(&b.estimated_cost_usd))
            .then_with(|| a.step_id.cmp(&b.step_id))
    });

    let mut selected_steps = Vec::new();
    let mut deferred_steps = Vec::new();
    let mut spent_usd = 0.0;
    let mut total_dur_min = 0.0;
    let mut remaining_unc = base_hw;

    for step in candidates {
        let within_count = selected_steps.len() < max_steps;
        let within_budget = req
            .budget_usd
            .map(|b| spent_usd + step.estimated_cost_usd <= b + 1e-9)
            .unwrap_or(true);
        let needs_more_reduction = req
            .target_wilson_half_width_pct
            .map(|t| remaining_unc > t + 1e-6 || step.addresses_uncalibrated_component.is_some())
            .unwrap_or(true);

        if within_count && within_budget && needs_more_reduction {
            spent_usd += step.estimated_cost_usd;
            total_dur_min += step.estimated_duration_min;
            // Diminishing-returns compounding reduction bounded strictly >= 0.05% (physical measurement floor)
            let frac =
                (step.expected_uncertainty_reduction_pct / base_hw.max(2.0)).clamp(0.05, 0.75);
            remaining_unc =
                (remaining_unc * (1.0 - frac)).max(if base_hw > 0.0 { 0.05 } else { 0.0 });
            selected_steps.push(step);
        } else {
            deferred_steps.push(step);
        }
    }

    for (i, s) in selected_steps.iter_mut().enumerate() {
        s.rank = i + 1;
    }
    for (i, s) in deferred_steps.iter_mut().enumerate() {
        s.rank = selected_steps.len() + i + 1;
    }

    let projected_hw = round4(remaining_unc.min(base_hw));
    let projected_red = round4((base_hw - projected_hw).max(0.0));

    let mut plan = BenchProtocolPlan {
        version: BENCH_PROTOCOL_VERSION.into(),
        design_id,
        lab_scope: pbs.lab_scope,
        current_validation_tier: pbs.validation_tier,
        baseline_wilson_half_width_pct: base_hw,
        projected_wilson_half_width_pct: projected_hw,
        projected_uncertainty_reduction_pct: projected_red,
        total_estimated_cost_usd: round4(spent_usd),
        total_estimated_duration_min: round4(total_dur_min),
        budget_usd: req.budget_usd,
        selected_steps,
        deferred_steps,
        unmodeled_risks_targeted: pbs.unmodeled_risk_disclosures.clone(),
        upgrade_path_note: "Execute selected bench protocol steps, seal raw lab CSV/oscilloscope/VNA/wafer-lot measurements with SHA-256, and ingest via held-out hardware calibration (Section 9.1.2) to upgrade MODEL_PREDICTED_PRE_HARDWARE -> HARDWARE_CALIBRATED.".into(),
        plan_sha256: String::new(),
    };
    plan.plan_sha256 = compute_plan_seal(&plan);
    verify_bench_protocol(&plan)?;
    Ok(plan)
}
