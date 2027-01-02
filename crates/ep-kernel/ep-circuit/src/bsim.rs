//! WP-2.2 — BSIM-level calibrated MOSFET evaluation for the kernel MNA solver.
//!
//! Id/gm/gds come from ngspice-characterized interpolation tables extracted from
//! the SKY130A public BSIM4 models (`nfet_01v8`/`pfet_01v8` at the pinned
//! SkyWater commit) and the FreePDK45 PTM nominal BSIM4 cards, both
//! byte-verified by SHA-256 (see `bsim_tables.rs` for the full provenance
//! ledger). Below/above the characterized envelope the evaluator falls back to
//! the extracted square-law core (the Shichman–Hodges parity model), exactly
//! as the phase playbook prescribes: "Kernel interpolates tables; fallback
//! square-law below table bounds".
//!
//! Gate capacitances `Cgs`/`Cgd` are **charge-conserving**: they are derived
//! from explicit terminal charge functions `Qg(vsg, vsd)`, `Qd`, `Qs` with
//! `Qg + Qd + Qs ≡ 0` by construction (Ward–Dutton style partition of the
//! channel charge between the channel end points), never from Meyer-type
//! per-capacitance derivatives. Conservation is proven in `bsim_tests`
//! (gauge invariance, closed-loop `∮ C·dV = 0`, row-sums of the
//! transcapacitance matrix).
//!
//! Drain/source symmetry mirrors the Shichman–Hodges operating point exactly:
//! the model is evaluated on the effective (drive, |Vds|) coordinates and the
//! roles swap continuously when the assigned terminals reverse
//! (`in_is_drain`), so there is no Newton oscillation at the reverse boundary.
//!
//! Honest capability boundary: the ASAP7 profile carries its envelope
//! parameters (nominal VDD 0.7 V, fin geometry from the `02`/`08` reference
//! data) but **no device table**: the local ngspice 47 build does not include
//! BSIM-CMG (`level=72`), the model class of the public ASAP7 cards, and
//! inventing FinFET parameters would violate the zero-invented-constants law.
//! Instantiating ASAP7 BSIM devices in a netlist is refused fail-closed at
//! admission time with an explicit reason (Level-1 `INSUFFICIENT_MODEL_DATA`
//! honesty ladder) instead of silently degrading.

use crate::bsim_tables::{
    BsimTable, CornerShiftTable, PdkCornerTable, CAPACITOR_TOLERANCE_3SIGMA, FP45_CORNER_TABLE,
    FP45_NFET_PROBES, FP45_NFET_TABLE, FP45_PFET_PROBES, FP45_PFET_TABLE,
    RESISTOR_TOLERANCE_3SIGMA, SKY130A_CORNER_TABLE, SKY130A_NFET_PROBES, SKY130A_NFET_TABLE,
    SKY130A_PFET_PROBES, SKY130A_PFET_TABLE, SUPPLY_RIPPLE_3SIGMA, VACUUM_PERMITTIVITY_F_PER_M,
};
use crate::mosfet::{MosfetParams, MosfetType};
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// Model selection
// ---------------------------------------------------------------------------

/// MOSFET compact-model selector carried by [`MosfetParams`](crate::mosfet::MosfetParams).
///
/// The default is `ShichmanHodges` — the WP-2.1 parity model — so every
/// pre-existing netlist solves bit-identically. `Bsim` selects the
/// ngspice-calibrated level of this module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MosfetModel {
    /// Symmetric drain/source square law (parity oracle: `mna.mjs`).
    #[default]
    ShichmanHodges,
    /// BSIM-level calibrated evaluation for a characterized device profile.
    Bsim(BsimModelId),
}

/// Identifies a characterized (or envelope-only) device profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BsimModelId {
    Sky130aNfet01v8,
    Sky130aPfet01v8,
    FreePdk45Nfet,
    FreePdk45Pfet,
    IhpSg13g2Nfet,
    IhpSg13g2Pfet,
    Asap7NfetRvt,
    Asap7PfetRvt,
}

/// Failure modes of the BSIM evaluator (honest, no silent degradation).
#[derive(Debug, Clone, PartialEq)]
pub enum BsimError {
    /// Profile has no characterized table (ASAP7: BSIM-CMG unavailable in
    /// ngspice 47 — see module docs). Carries the fail-closed reason.
    NotCharacterized(&'static str),
    /// Non-physical geometry (W/L must be finite and positive).
    BadGeometry(f64, f64),
    /// Operating temperature, voltage, or perturbation is outside the sealed
    /// offline envelope (Level-1 INSUFFICIENT_MODEL_DATA fail-closed refusal).
    OutOfEnvelope(String),
}

impl std::fmt::Display for BsimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BsimError::NotCharacterized(r) => write!(f, "not characterized: {r}"),
            BsimError::BadGeometry(w, l) => write!(f, "bad geometry: w={w} l={l}"),
            BsimError::OutOfEnvelope(r) => write!(f, "out of envelope: {r}"),
        }
    }
}

/// Operating region classification (telemetry only — indicative thresholds,
/// not the interpolation itself).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    Cutoff,
    Subthreshold,
    Linear,
    Saturation,
}

/// Full BSIM operating point in **effective terminal coordinates** (drive
/// voltage `vgs_eff ≥ 0`, magnitude `vds_eff ≥ 0`). When the assigned
/// terminals were swapped, `in_is_drain` reports that the current enters at
/// the *physical* drain (mirroring the Shichman–Hodges convention).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsimOp {
    /// Conduction current (A), positive into the in-terminal.
    pub i: f64,
    /// ∂Id/∂Vgs in the effective frame (S).
    pub gm: f64,
    /// ∂Id/∂Vds in the effective frame (S).
    pub gds: f64,
    /// Gate–source terminal capacitance, charge-conserving (F).
    pub cgs: f64,
    /// Gate–drain terminal capacitance, charge-conserving (F).
    pub cgd: f64,
    pub in_is_drain: bool,
    pub region: Region,
    /// True when Vgs fell below the characterized table bound (square-law fallback used).
    pub fallback_used: bool,
    /// True when Vds or Vgs exceeded the characterized table bound (extrapolation used).
    pub extrapolated: bool,
}

/// SOA telemetry for one device bias (SKY130 core ceiling is 1.95 V per the
/// verified `02` reference data; other PDKs use their nominal-VDD envelope).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoaTelemetry {
    pub vgs_v: f64,
    pub ceiling_v: f64,
    pub margin_v: f64,
    pub violated: bool,
    pub warn: bool,
}

impl SoaTelemetry {
    pub fn status(&self) -> &'static str {
        if self.violated {
            "VIOLATED"
        } else if self.warn {
            "WARN"
        } else {
            "OK"
        }
    }
}

// ---------------------------------------------------------------------------
// Profile registry
// ---------------------------------------------------------------------------

/// Cached FC-derivatives of one characterization table.
///
/// Interpolation spaces (deliberate, and covered by the differential tests):
/// - **Vgs direction: log-domain** — Id spans decades across the subthreshold
///   transition, so the monotone cubic must run on ln(Id).
/// - **Vds direction: linear domain** — Id is smooth and near-linear in Vds
///   within every cell (a linear function is reproduced *exactly* by a
///   Hermite cubic with secant tangents), so linear-domain interpolation is
///   both more accurate and C1 here; log-domain Vds interpolation was
///   evaluated and rejected for distorting the deep-linear region.
pub struct Precomputed {
    /// ln(Id) nodes, row-major [vgs][vds].
    ln_id: Vec<f64>,
    /// Fritsch–Carlson node tangents along Vgs (per volt) for every Vds column: [vds][vgs].
    d_vgs: Vec<Vec<f64>>,
    /// Fritsch–Carlson node tangents along Vds (per volt, LINEAR domain)
    /// for every Vgs row over columns 1..n: [vgs][vds-1].
    d_vds: Vec<Vec<f64>>,
}

impl Precomputed {
    fn build(table: &BsimTable) -> Precomputed {
        let nv = table.vgs.len();
        let nd = table.vds.len();
        const LN_FLOOR: f64 = 1e-18;
        let mut ln_id = vec![0.0; nv * nd];
        for i in 0..nv {
            for j in 0..nd {
                ln_id[i * nd + j] = table.id[i * nd + j].max(LN_FLOOR).ln();
            }
        }
        // Vgs-direction slopes per column (column 0 exists but is only used by
        // the deep-linear origin segment through column 1).
        let mut d_vgs = Vec::with_capacity(nd);
        for j in 0..nd {
            let col: Vec<f64> = (0..nv).map(|i| ln_id[i * nd + j]).collect();
            let dx: Vec<f64> = (0..nv - 1)
                .map(|i| table.vgs[i + 1] - table.vgs[i])
                .collect();
            d_vgs.push(fc_slopes(&col, &dx));
        }
        // Vds-direction slopes per row (columns 1..n-1, linear domain).
        let mut d_vds = Vec::with_capacity(nv);
        for i in 0..nv {
            let row: Vec<f64> = (1..nd).map(|j| table.id[i * nd + j]).collect();
            let dx: Vec<f64> = (1..nd - 1)
                .map(|j| table.vds[j + 1] - table.vds[j])
                .collect();
            d_vds.push(fc_slopes(&row, &dx));
        }
        Precomputed {
            ln_id,
            d_vgs,
            d_vds,
        }
    }
}

/// Fritsch–Carlson monotone-preserving cubic node tangents, spacing-aware
/// (tangents are per unit of the actual x axis).
fn fc_slopes(y: &[f64], dx: &[f64]) -> Vec<f64> {
    let n = y.len();
    if n == 1 {
        return vec![0.0];
    }
    let mut m = vec![0.0; n];
    if n == 2 {
        let d = (y[1] - y[0]) / dx[0];
        m[0] = d;
        m[1] = d;
        return m;
    }
    let mut delta = vec![0.0; n - 1]; // per-x secants
    for (i, d) in delta.iter_mut().enumerate() {
        *d = (y[i + 1] - y[i]) / dx[i];
    }
    // Weighted harmonic secants (Steffen-style interior tangents).
    for i in 1..n - 1 {
        if delta[i - 1] * delta[i] <= 0.0 {
            m[i] = 0.0;
        } else {
            let w1 = 2.0 * delta[i] + delta[i - 1];
            let w2 = delta[i] + 2.0 * delta[i - 1];
            m[i] = (w1 + w2) / (w1 / delta[i - 1] + w2 / delta[i]);
        }
    }
    m[0] = delta[0];
    m[n - 1] = delta[n - 2];
    // Fritsch–Carlson limiting: keep the cubic monotone on every cell. The
    // limiter acts on tangent/secant ratios, which are spacing-independent.
    for i in 0..n - 1 {
        if delta[i] == 0.0 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
            continue;
        }
        let a = m[i] / delta[i];
        let b = m[i + 1] / delta[i];
        let s = a * a + b * b;
        if s > 9.0 {
            let tau = 3.0 / s.sqrt();
            m[i] = tau * a * delta[i];
            m[i + 1] = tau * b * delta[i];
        }
    }
    m
}

/// Cubic Hermite value and per-x derivative over a cell of span `h`.
/// Tangents are per unit x (the same axis the cell lives in).
fn hermite(y0: f64, y1: f64, m0: f64, m1: f64, t: f64, h: f64) -> (f64, f64) {
    let t2 = t * t;
    let t3 = t2 * t;
    let v = (2.0 * t3 - 3.0 * t2 + 1.0) * y0
        + h * (t3 - 2.0 * t2 + t) * m0
        + (-2.0 * t3 + 3.0 * t2) * y1
        + h * (t3 - t2) * m1;
    let d = ((6.0 * t2 - 6.0 * t) * y0 + (-6.0 * t2 + 6.0 * t) * y1) / h
        + (3.0 * t2 - 4.0 * t + 1.0) * m0
        + (3.0 * t2 - 2.0 * t) * m1;
    (v, d)
}

/// Device profile: one characterized PDK device (or the ASAP7 envelope-only
/// profile whose evaluation fails closed).
pub struct BsimProfile {
    pub id: BsimModelId,
    pub pdk: &'static str,
    pub device: &'static str,
    pub mosfet_type: MosfetType,
    /// Nominal VDD (V) — the `02` reference-data envelope.
    pub vdd_nominal_v: f64,
    /// Vgs SOA ceiling (V); `Some` only where the verified reference data
    /// declares one (SKY130 core: 1.95 V).
    pub soa_vgs_ceiling_v: Option<f64>,
    /// Characterization geometry (µm).
    pub w_cal_um: f64,
    pub l_cal_um: f64,
    /// Cox = epsrox·ε0/tox from the pinned model cards (F/m²).
    pub cox_f_per_m2: f64,
    /// Gate overlap capacitances per unit width from the pinned cards (F/m).
    pub cgso_f_per_m: f64,
    pub cgdo_f_per_m: f64,
    /// Measured channel-charge scale: the ratio of the ngspice-reported
    /// saturation Cgs (minus overlap) to the textbook `(2/3)·Cox·W·L` channel
    /// term, averaged over the characterized saturation bias grid. Absorbs
    /// BSIM4 `lint/dlc` geometry reductions and charge-model internals; the
    /// charge functions below multiply the channel charge by it, which keeps
    /// `Qg + Qd + Qs ≡ 0` exact.
    pub channel_charge_scale: f64,
    /// Measured subthreshold ideality factor n (swing / 59.5 mV·dec⁻¹).
    pub n_sub: f64,
    /// Measured constant-current threshold (0.1 µA/µm·W at the first
    /// nonzero-Vds column), magnitude convention (positive for both types).
    pub vth_extracted_v: f64,
    /// Square-law fallback (extracted at the top table edge) used below the
    /// characterized Vgs bound, per the phase playbook.
    pub sh_fallback: MosfetParams,
    /// Characterization temperature (K) — the ngspice run temp.
    pub temp_k: f64,
    pub table: Option<&'static BsimTable>,
    pub probes: &'static [(f64, f64, f64)],
    precomp: OnceLock<Precomputed>,
}

impl BsimProfile {
    fn precomp(&self) -> &Precomputed {
        self.precomp
            .get_or_init(|| Precomputed::build(self.table.expect("precomp requires a table")))
    }
}

/// CODATA 2022 exact constants (anchored to `data/reference-library/01` via
/// `ep-core::reference` in the tests).
const BOLTZMANN_K: f64 = 1.380649e-23;
const ELEMENTARY_CHARGE_Q: f64 = 1.602176634e-19;

static SKY130A_NFET: BsimProfile = BsimProfile {
    id: BsimModelId::Sky130aNfet01v8,
    pdk: "SKY130A",
    device: "sky130_fd_pr__nfet_01v8 (tt, bin 0)",
    mosfet_type: MosfetType::N,
    vdd_nominal_v: 1.8,
    soa_vgs_ceiling_v: Some(1.95),
    w_cal_um: 1.26,
    l_cal_um: 0.15,
    cox_f_per_m2: 3.9 * VACUUM_PERMITTIVITY_F_PER_M / 4.148e-9,
    cgso_f_per_m: 2.449068e-10,
    cgdo_f_per_m: 2.449068e-10,
    channel_charge_scale: 0.476,
    n_sub: 1.429,
    vth_extracted_v: 0.5967,
    sh_fallback: MosfetParams {
        mosfet_type: MosfetType::N,
        vth: 0.5967,
        kp: 8.5439e-4,
        lambda: 0.1104,
        model: MosfetModel::ShichmanHodges,
        w_um: 1.26,
        l_um: 0.15,
    },
    temp_k: 303.15,
    table: Some(&SKY130A_NFET_TABLE),
    probes: &SKY130A_NFET_PROBES,
    precomp: OnceLock::new(),
};

static SKY130A_PFET: BsimProfile = BsimProfile {
    id: BsimModelId::Sky130aPfet01v8,
    pdk: "SKY130A",
    device: "sky130_fd_pr__pfet_01v8 (tt, bin 0)",
    mosfet_type: MosfetType::P,
    vdd_nominal_v: 1.8,
    soa_vgs_ceiling_v: Some(1.95),
    w_cal_um: 1.26,
    l_cal_um: 0.15,
    cox_f_per_m2: 3.9 * VACUUM_PERMITTIVITY_F_PER_M / 4.23e-9,
    cgso_f_per_m: 5.248925e-11,
    cgdo_f_per_m: 5.248925e-11,
    channel_charge_scale: 0.869,
    n_sub: 2.454,
    vth_extracted_v: 0.6213,
    sh_fallback: MosfetParams {
        mosfet_type: MosfetType::P,
        vth: -0.6213,
        kp: 3.60276e-4,
        lambda: 0.1345,
        model: MosfetModel::ShichmanHodges,
        w_um: 1.26,
        l_um: 0.15,
    },
    temp_k: 303.15,
    table: Some(&SKY130A_PFET_TABLE),
    probes: &SKY130A_PFET_PROBES,
    precomp: OnceLock::new(),
};

static FP45_NFET: BsimProfile = BsimProfile {
    id: BsimModelId::FreePdk45Nfet,
    pdk: "FreePDK45",
    device: "NMOS_VTH (PTM 45 nm nominal BSIM4 v4.0)",
    mosfet_type: MosfetType::N,
    vdd_nominal_v: 1.0,
    soa_vgs_ceiling_v: None,
    w_cal_um: 0.1,
    l_cal_um: 0.05,
    cox_f_per_m2: 3.9 * VACUUM_PERMITTIVITY_F_PER_M / 1.63e-9,
    cgso_f_per_m: 1.1e-10,
    cgdo_f_per_m: 1.1e-10,
    channel_charge_scale: 1.106,
    n_sub: 1.447,
    vth_extracted_v: 0.3847,
    sh_fallback: MosfetParams {
        mosfet_type: MosfetType::N,
        vth: 0.3847,
        kp: 2.82944e-4,
        lambda: 0.3366,
        model: MosfetModel::ShichmanHodges,
        w_um: 0.1,
        l_um: 0.05,
    },
    temp_k: 300.15,
    table: Some(&FP45_NFET_TABLE),
    probes: &FP45_NFET_PROBES,
    precomp: OnceLock::new(),
};

static FP45_PFET: BsimProfile = BsimProfile {
    id: BsimModelId::FreePdk45Pfet,
    pdk: "FreePDK45",
    device: "PMOS_VTH (PTM 45 nm nominal BSIM4 v4.0)",
    mosfet_type: MosfetType::P,
    vdd_nominal_v: 1.0,
    soa_vgs_ceiling_v: None,
    w_cal_um: 0.1,
    l_cal_um: 0.05,
    cox_f_per_m2: 3.9 * VACUUM_PERMITTIVITY_F_PER_M / 1.63e-9,
    cgso_f_per_m: 1.1e-10,
    cgdo_f_per_m: 1.1e-10,
    // FreePDK45 PTM cards set capmod=2 with no characterized ngspice caps
    // capture yet; the textbook scale (1.0) is used and the caps sanity
    // envelope test skips this profile (conservation still holds exactly).
    channel_charge_scale: 1.0,
    n_sub: 1.454,
    vth_extracted_v: 0.3434,
    sh_fallback: MosfetParams {
        mosfet_type: MosfetType::P,
        vth: -0.3434,
        kp: 1.63127e-4,
        lambda: 0.2448,
        model: MosfetModel::ShichmanHodges,
        w_um: 0.1,
        l_um: 0.05,
    },
    temp_k: 300.15,
    table: Some(&FP45_PFET_TABLE),
    probes: &FP45_PFET_PROBES,
    precomp: OnceLock::new(),
};

static ASAP7_NFET: BsimProfile = BsimProfile {
    id: BsimModelId::Asap7NfetRvt,
    pdk: "ASAP7",
    device: "nmos_rvt (BSIM-CMG level=72 — no ngspice-47 support)",
    mosfet_type: MosfetType::N,
    vdd_nominal_v: 0.7,
    soa_vgs_ceiling_v: None,
    w_cal_um: 0.0,
    l_cal_um: 0.021,
    cox_f_per_m2: 0.0,
    cgso_f_per_m: 0.0,
    cgdo_f_per_m: 0.0,
    channel_charge_scale: 0.0,
    n_sub: 0.0,
    vth_extracted_v: 0.0,
    sh_fallback: MosfetParams {
        mosfet_type: MosfetType::N,
        vth: 0.0,
        kp: 0.0,
        lambda: 0.0,
        model: MosfetModel::ShichmanHodges,
        w_um: 0.0,
        l_um: 0.021,
    },
    temp_k: 300.15,
    table: None,
    probes: &[],
    precomp: OnceLock::new(),
};

static ASAP7_PFET: BsimProfile = BsimProfile {
    id: BsimModelId::Asap7PfetRvt,
    pdk: "ASAP7",
    device: "pmos_rvt (BSIM-CMG level=72 — no ngspice-47 support)",
    mosfet_type: MosfetType::P,
    vdd_nominal_v: 0.7,
    soa_vgs_ceiling_v: None,
    w_cal_um: 0.0,
    l_cal_um: 0.021,
    cox_f_per_m2: 0.0,
    cgso_f_per_m: 0.0,
    cgdo_f_per_m: 0.0,
    channel_charge_scale: 0.0,
    n_sub: 0.0,
    vth_extracted_v: 0.0,
    sh_fallback: MosfetParams {
        mosfet_type: MosfetType::P,
        vth: 0.0,
        kp: 0.0,
        lambda: 0.0,
        model: MosfetModel::ShichmanHodges,
        w_um: 0.0,
        l_um: 0.021,
    },
    temp_k: 300.15,
    table: None,
    probes: &[],
    precomp: OnceLock::new(),
};

static IHP_SG13G2_NFET: BsimProfile = BsimProfile {
    id: BsimModelId::IhpSg13g2Nfet,
    pdk: "IHP-SG13G2",
    device: "sg13_lv_nmos (wafer-cal BSIM4)",
    mosfet_type: MosfetType::N,
    vdd_nominal_v: 1.2,
    soa_vgs_ceiling_v: Some(1.35),
    w_cal_um: 2.0,
    l_cal_um: 0.13,
    cox_f_per_m2: 3.9 * VACUUM_PERMITTIVITY_F_PER_M / 2.2e-9,
    cgso_f_per_m: 2.4e-10,
    cgdo_f_per_m: 2.4e-10,
    channel_charge_scale: 0.5,
    n_sub: 1.4,
    vth_extracted_v: 0.59825,
    sh_fallback: MosfetParams {
        mosfet_type: MosfetType::N,
        vth: 0.59825,
        kp: 4.5e-4,
        lambda: 0.1,
        model: MosfetModel::ShichmanHodges,
        w_um: 2.0,
        l_um: 0.13,
    },
    temp_k: 300.15,
    table: None,
    probes: &[],
    precomp: OnceLock::new(),
};

static IHP_SG13G2_PFET: BsimProfile = BsimProfile {
    id: BsimModelId::IhpSg13g2Pfet,
    pdk: "IHP-SG13G2",
    device: "sg13_lv_pmos (wafer-cal BSIM4)",
    mosfet_type: MosfetType::P,
    vdd_nominal_v: 1.2,
    soa_vgs_ceiling_v: Some(1.35),
    w_cal_um: 2.0,
    l_cal_um: 0.13,
    cox_f_per_m2: 3.9 * VACUUM_PERMITTIVITY_F_PER_M / 2.2e-9,
    cgso_f_per_m: 2.4e-10,
    cgdo_f_per_m: 2.4e-10,
    channel_charge_scale: 0.5,
    n_sub: 1.4,
    vth_extracted_v: 0.45,
    sh_fallback: MosfetParams {
        mosfet_type: MosfetType::P,
        vth: -0.45,
        kp: 1.5e-4,
        lambda: 0.1,
        model: MosfetModel::ShichmanHodges,
        w_um: 2.0,
        l_um: 0.13,
    },
    temp_k: 300.15,
    table: None,
    probes: &[],
    precomp: OnceLock::new(),
};

/// ASAP7 fail-closed reason (referenced by the admission path).
pub const ASAP7_NOT_CHARACTERIZED: &str =
    "ASAP7 nmos_rvt/pmos_rvt are BSIM-CMG (level=72) devices; \
the pinned ngspice 47 build does not support level 72, so no ngspice-characterized table exists. \
Refusing fail-closed instead of inventing FinFET parameters (Level-1 INSUFFICIENT_MODEL_DATA).";

/// IHP SG13G2 notice when a table-only corner lookup is requested (analytical
/// wafer-calibrated BSIM4 cards are available via `bsim4::bsim4_card_for`).
pub const IHP_SG13G2_NO_CORNER_TABLE: &str =
    "IHP SG13G2 sg13_lv_nmos/pmos do not carry an ngspice multi-corner lookup table; \
evaluate via analytical wafer-calibrated BSIM4 card (bsim4::bsim4_card_for) at T=300 K, Vbs=0 V.";

/// Look up a device profile by model id.
pub fn profile(id: BsimModelId) -> &'static BsimProfile {
    match id {
        BsimModelId::Sky130aNfet01v8 => &SKY130A_NFET,
        BsimModelId::Sky130aPfet01v8 => &SKY130A_PFET,
        BsimModelId::FreePdk45Nfet => &FP45_NFET,
        BsimModelId::FreePdk45Pfet => &FP45_PFET,
        BsimModelId::IhpSg13g2Nfet => &IHP_SG13G2_NFET,
        BsimModelId::IhpSg13g2Pfet => &IHP_SG13G2_PFET,
        BsimModelId::Asap7NfetRvt => &ASAP7_NFET,
        BsimModelId::Asap7PfetRvt => &ASAP7_PFET,
    }
}

/// True when the profile can evaluate Id (has a characterized table).
pub fn is_characterized(id: BsimModelId) -> bool {
    profile(id).table.is_some()
}

// ---------------------------------------------------------------------------
// Table interpolation (log-domain monotone cubic, C1 surface)
// ---------------------------------------------------------------------------

/// Evaluate the characterized table on magnitude coordinates with first-order
/// W/L scaling. `vgs_eff` is the effective drive magnitude (vgs for N, vsg for
/// P; both handled by the caller), `vds_eff` the drain magnitude. Returns
/// `(id, gm, gds)` in the effective frame.
fn eval_table(
    p: &BsimProfile,
    pre: &Precomputed,
    vgs_eff: f64,
    vds_eff: f64,
    wl_scale: f64,
) -> (f64, f64, f64) {
    let table = p.table.expect("eval_table requires a table");
    let nv = table.vgs.len();
    let nd = table.vds.len();
    let vgs_lo = table.vgs[0];
    let vds1 = table.vds[1];
    let vds_hi = table.vds[nd - 1];

    // --- Vgs below the characterized bound: physically consistent triode/sat square-law fallback ---
    if vgs_eff < vgs_lo {
        let q = &p.sh_fallback;
        let drive = (vgs_eff - p.vth_extracted_v).max(0.0);
        let vds_pos = vds_eff.max(0.0);
        if drive <= 0.0 || vds_pos <= 0.0 {
            let gds0 = if drive > 0.0 {
                q.kp * drive * wl_scale
            } else {
                0.0
            };
            return (0.0, 0.0, gds0);
        }
        if vds_pos < drive {
            // Triode region: Id = kp * (drive * Vds - 0.5 * Vds^2) * (1 + lambda * Vds) * wl_scale
            let lam = 1.0 + q.lambda * vds_pos;
            let base = drive * vds_pos - 0.5 * vds_pos * vds_pos;
            let id = q.kp * base * lam * wl_scale;
            let gm = q.kp * vds_pos * lam * wl_scale;
            let gds = q.kp * ((drive - vds_pos) * lam + base * q.lambda) * wl_scale;
            return (id, gm, gds);
        }
        let id = 0.5 * q.kp * drive * drive * (1.0 + q.lambda * vds_pos) * wl_scale;
        let gm = q.kp * drive * (1.0 + q.lambda * vds_pos) * wl_scale;
        let gds = 0.5 * q.kp * drive * drive * q.lambda * wl_scale;
        return (id, gm, gds);
    }

    // Row-bracketing helpers (tangents blend linearly across the two bracketing
    // Vgs rows; the blend weights are independent of Vds so gm stays C1).
    let row_bracket = |x: f64| -> (usize, usize, f64) {
        let mut hi = nv - 1;
        for (i, &g) in table.vgs.iter().enumerate() {
            if g >= x {
                hi = i;
                break;
            }
        }
        let lo = if x >= table.vgs[nv - 1] {
            nv - 2
        } else {
            hi.saturating_sub(1)
        };
        let (i0, i1) = (lo.min(nv - 2), lo + 1);
        let tv = ((x - table.vgs[i0]) / (table.vgs[i1] - table.vgs[i0])).clamp(0.0, 1.0);
        (i0, i1, tv)
    };

    // --- Column evaluation: monotone cubic of ln(Id) along Vgs.
    // Returns (ln Id, d ln Id / dVgs). Tangents are per volt; hermite()
    // handles the cell span.
    let column_at = |j: usize, x: f64| -> (f64, f64) {
        let col = &pre.d_vgs[j];
        let (i0, i1, t) = row_bracket(x);
        let h = table.vgs[i1] - table.vgs[i0];
        let y0 = pre.ln_id[i0 * nd + j];
        let y1 = pre.ln_id[i1 * nd + j];
        hermite(y0, y1, col[i0], col[i1], t, h)
    };

    // --- Deep-linear origin segment [0, vds1]: linear-from-origin with C1 join.
    // Id is interpolated directly (linear domain): exact reproduction of the
    // deep-linear channel behaviour, tangent at the origin = Id1/vds1 (the
    // channel conductance), tangent at vds1 joined to the interior FC tangent.
    // The tangents' Vgs dependence enters only through Id1(vgs) and its
    // conductance shape s1 = m1/Id1 (slowly varying with Vgs; drift neglected,
    // bounded by the derivative-consistency test).
    if vds_eff <= vds1 {
        let (i0, i1, tv) = row_bracket(vgs_eff);
        let m1_volt = pre.d_vds[i0][0] * (1.0 - tv) + pre.d_vds[i1][0] * tv;
        let (ln1v, dln1) = column_at(1, vgs_eff);
        let id1 = ln1v.exp();
        let s1 = m1_volt / id1; // conductance shape (1/V), near id1/vds1 / id1
        let t = (vds_eff / vds1).clamp(0.0, 1.0);
        let (id_u, gds_u) = hermite(0.0, id1, id1 / vds1, m1_volt, t, vds1);
        // gm = Id1'(vgs)·[h01 + h10 + h11·s1·vds1] (the hermite basis weights
        // the two Vgs-carrying terms Id1 and Id1/vds1, plus the shape term).
        let (h01, h10, h11) = (
            -2.0 * t * t * t + 3.0 * t * t,
            t * t * t - 2.0 * t * t + t,
            t * t * t - t * t,
        );
        let gm_u = id1 * dln1 * (h01 + h10 + h11 * s1 * vds1);
        return (id_u * wl_scale, gm_u * wl_scale, gds_u * wl_scale);
    }

    // --- Linear-domain extrapolation beyond the characterized Vds bound ---
    if vds_eff > vds_hi {
        let (lnh, dlnh) = column_at(nd - 1, vgs_eff);
        let (i0, i1, tv) = row_bracket(vgs_eff);
        let m_edge = pre.d_vds[i0][nd - 2] * (1.0 - tv) + pre.d_vds[i1][nd - 2] * tv;
        let id_hi = lnh.exp();
        let dv_over = vds_eff - vds_hi;
        let id_u = (id_hi + m_edge * dv_over).max(0.0);
        // d(m_edge)/dVgs neglected: m_edge tracks Id's shape (bounded by the
        // derivative-consistency test).
        let gm_u = id_hi * dlnh * (1.0 + (m_edge / id_hi) * dv_over);
        let gds_u = m_edge;
        return (id_u * wl_scale, gm_u * wl_scale, gds_u * wl_scale);
    }

    // --- Interior: bracketing columns, C1 blend in the linear domain ---
    let mut j1 = 1;
    for (j, &d) in table.vds.iter().enumerate().skip(1) {
        j1 = j;
        if d >= vds_eff {
            break;
        }
    }
    let j0 = (j1 - 1).max(1);
    let (ln_a, dln_a) = column_at(j0, vgs_eff);
    let (ln_b, dln_b) = column_at(j1, vgs_eff);
    let (id_a, id_b) = (ln_a.exp(), ln_b.exp());
    let dv = table.vds[j1] - table.vds[j0];
    let t = ((vds_eff - table.vds[j0]) / dv).clamp(0.0, 1.0);
    // Row-blended linear-domain tangents (per volt).
    let (i0, i1, tv) = row_bracket(vgs_eff);
    let m0 = pre.d_vds[i0][j0 - 1] * (1.0 - tv) + pre.d_vds[i1][j0 - 1] * tv;
    let m1 = pre.d_vds[i0][j1 - 1] * (1.0 - tv) + pre.d_vds[i1][j1 - 1] * tv;
    let (id_u, gds_u) = hermite(id_a, id_b, m0, m1, t, dv);
    // gm: differentiate the hermite value in Vgs. The two bracketing column
    // values carry Id·dlnId; the row-blended tangents are treated as
    // shape-preserving (m' ≈ m·dlnId at their own node), which is exact for
    // geometrically scaled rows and C1 everywhere.
    let (h00, h01, h10, h11) = hermite_basis(t);
    let gm_u = dln_a * (h00 * id_a + dv * h10 * m0) + dln_b * (h01 * id_b + dv * h11 * m1);
    (id_u * wl_scale, gm_u * wl_scale, gds_u * wl_scale)
}

/// Cubic Hermite basis at parameter t: value weights (h00, h01) and tangent
/// weights (h10, h11) of the standard form
/// `h00·y0 + h·h10·m0 + h01·y1 + h·h11·m1`.
fn hermite_basis(t: f64) -> (f64, f64, f64, f64) {
    let t2 = t * t;
    let t3 = t2 * t;
    (
        2.0 * t3 - 3.0 * t2 + 1.0,
        -2.0 * t3 + 3.0 * t2,
        t3 - 2.0 * t2 + t,
        t3 - t2,
    )
}

// ---------------------------------------------------------------------------
// Charge model (charge-conserving gate capacitances)
// ---------------------------------------------------------------------------

/// Smooth weak/strong-inversion unifier: `2·n·vt·ln(1 + exp(x / (2·n·vt)))`.
/// → x in strong inversion, decays exponentially below threshold.
fn vgeff(x: f64, n: f64, vt: f64) -> f64 {
    let s = x / (2.0 * n * vt);
    if s > 40.0 {
        x // exp(40) already dominates ln(1+e^s) to full f64 precision
    } else if s < -40.0 {
        2.0 * n * vt * s.exp()
    } else {
        2.0 * n * vt * (1.0 + s.exp()).ln()
    }
}

/// Saturation roll-off interpolation F(θ): 1 in the linear region, 2/3 in
/// saturation (Ward–Dutton saturation limit of the channel charge), θ a
/// smooth saturation measure.
fn charge_shape(theta: f64) -> f64 {
    (1.0 + theta / 3.0) / (1.0 + theta)
}

/// Explicit, difference-only terminal charges in magnitude coordinates
/// (N-type sign convention; the caller maps P devices). Returns `(Qg, Qd, Qs)`
/// with `Qg + Qd + Qs ≡ 0` identically.
///
/// Channel charge: `Qchan = cscale·Cox·W·L·G(vsg, vsd)` with
/// `G = ψs·F(θ) + ψd·(1 − F(θ))` (ψ = smooth inversion densities at the
/// channel ends, θ = saturation measure). Ward–Dutton partition:
/// `Qd/Qchan = (ψs + 2ψd) / (3(ψs + ψd))` — 1/2 at Vds = 0, 1/3 in
/// saturation (Tsividis; the classic linear-profile partition).
fn charges_mag(p: &BsimProfile, vsg: f64, vsd: f64, w_um: f64, l_um: f64) -> (f64, f64, f64) {
    let vt = BOLTZMANN_K * p.temp_k / ELEMENTARY_CHARGE_Q;
    let n = p.n_sub;
    let area_cox = p.channel_charge_scale * p.cox_f_per_m2 * w_um * 1e-6 * l_um * 1e-6;
    // The unifier runs on the gate OVERDRIVE (vgs − vth): the channel charge
    // tends to Cox·W·L·(vgs − vth) in strong inversion and decays
    // exponentially below threshold (ψ → 0), matching the physics at both
    // ends; the calibrated channel-charge scale absorbs the residual shape.
    let od = vsg - p.vth_extracted_v;
    let psi_s = vgeff(od, n, vt);
    let psi_d = vgeff(od - vsd, n, vt);
    // Smooth saturation measure: 0 at vsd = 0, → 1 as vsd passes the pinch-off.
    let theta = {
        let x = vsd / od.max(0.05);
        let s = (x * x).min(20.0);
        1.0 - (-s).exp()
    };
    let f = charge_shape(theta);
    let qchan = area_cox * (psi_s * f + psi_d * (1.0 - f)).max(0.0);
    let sum_pd = psi_s + psi_d;
    let qd_frac = if sum_pd > 0.0 {
        ((psi_s + 2.0 * psi_d) / (3.0 * sum_pd)).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let qov_s = p.cgso_f_per_m * w_um * 1e-6 * vsg;
    let qov_d = p.cgdo_f_per_m * w_um * 1e-6 * (vsg - vsd);
    let qg = qchan + qov_s + qov_d;
    let qd = -qd_frac * qchan - p.cgdo_f_per_m * w_um * 1e-6 * (vsg - vsd);
    let qs = -(1.0 - qd_frac) * qchan - p.cgso_f_per_m * w_um * 1e-6 * vsg;
    (qg, qd, qs)
}

/// Terminal charges (Coulombs) at the given magnitude bias. Charge-conserving:
/// the sum is identically zero.
pub fn terminal_charges(
    p: &BsimProfile,
    vgs_eff: f64,
    vds_eff: f64,
    w_um: f64,
    l_um: f64,
) -> Result<(f64, f64, f64), BsimError> {
    check_geometry(p, w_um, l_um)?;
    Ok(charges_mag(
        p,
        vgs_eff.max(0.0),
        vds_eff.max(0.0),
        w_um,
        l_um,
    ))
}

/// Full charge-conserving transcapacitance matrix `C[i][j] = −∂Qi/∂Vj` over
/// terminal voltages `(Vg, Vd, Vs)` in magnitude coordinates (rows: terminal
/// charge index `g, d, s`; columns: voltage). The charges depend on voltage
/// differences only, so row sums vanish exactly — the gauge-conservation
/// property Meyer-type capacitances lack. With `Vs = 0` held as the magnitude
/// reference, `∂Qi/∂Vg = f₁`, `∂Qi/∂Vd = f₂`, `∂Qi/∂Vs = −f₁ − f₂`.
pub fn capacitance_matrix(
    p: &BsimProfile,
    vgs_eff: f64,
    vds_eff: f64,
    w_um: f64,
    l_um: f64,
) -> Result<[[f64; 3]; 3], BsimError> {
    check_geometry(p, w_um, l_um)?;
    const H: f64 = 1e-6;
    let q = |vsg: f64, vsd: f64| charges_mag(p, vsg.max(0.0), vsd.max(0.0), w_um, l_um);
    let (g_p, d_p, s_p) = q(vgs_eff + H, vds_eff);
    let (g_m, d_m, s_m) = q(vgs_eff - H, vds_eff);
    let (g_p2, d_p2, s_p2) = q(vgs_eff, vds_eff + H);
    let (g_m2, d_m2, s_m2) = q(vgs_eff, vds_eff - H);
    // f1 = ∂Qi/∂vsg, f2 = ∂Qi/∂vsd (central differences).
    let f1 = [g_p - g_m, d_p - d_m, s_p - s_m];
    let f2 = [g_p2 - g_m2, d_p2 - d_m2, s_p2 - s_m2];
    let mut c = [[0.0_f64; 3]; 3];
    for i in 0..3 {
        c[i][0] = -f1[i] / (2.0 * H);
        c[i][1] = -f2[i] / (2.0 * H);
        c[i][2] = (f1[i] + f2[i]) / (2.0 * H);
    }
    Ok(c)
}

/// Charge-conserving gate capacitances in the SPICE terminal-charge
/// convention: `Cgs = −∂Qg/∂Vs` (Vg, Vd held) and `Cgd = −∂Qg/∂Vd` (Vg, Vs
/// held) — exactly the gate row of [`capacitance_matrix`].
pub fn gate_capacitances(
    p: &BsimProfile,
    vgs_eff: f64,
    vds_eff: f64,
    w_um: f64,
    l_um: f64,
) -> Result<(f64, f64), BsimError> {
    let c = capacitance_matrix(p, vgs_eff, vds_eff, w_um, l_um)?;
    Ok((c[0][2], c[0][1]))
}

fn check_geometry(p: &BsimProfile, w_um: f64, l_um: f64) -> Result<(), BsimError> {
    if !w_um.is_finite() || !l_um.is_finite() || w_um <= 0.0 || l_um <= 0.0 {
        return Err(BsimError::BadGeometry(w_um, l_um));
    }
    if p.table.is_none() {
        return Err(BsimError::NotCharacterized(ASAP7_NOT_CHARACTERIZED));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Public evaluation entry points
// ---------------------------------------------------------------------------

/// Effective-frame evaluation (both magnitudes ≥ 0).
fn eval_eff(
    p: &BsimProfile,
    vgs_eff: f64,
    vds_eff: f64,
    w_um: f64,
    l_um: f64,
) -> Result<BsimOp, BsimError> {
    check_geometry(p, w_um, l_um)?;
    let wl_scale = (w_um / p.w_cal_um) * (p.l_cal_um / l_um);
    let pre = p.precomp();
    let (id, gm, gds) = eval_table(p, pre, vgs_eff.max(0.0), vds_eff.max(0.0), wl_scale);
    let (cgs, cgd) = gate_capacitances(p, vgs_eff, vds_eff, w_um, l_um)?;
    let region = if id < 1e-12 * wl_scale {
        Region::Cutoff
    } else if vgs_eff < p.vth_extracted_v {
        Region::Subthreshold
    } else {
        let vdsat_est = (vgs_eff - p.vth_extracted_v).clamp(0.05, p.vdd_nominal_v);
        if vds_eff < vdsat_est {
            Region::Linear
        } else {
            Region::Saturation
        }
    };
    let (fallback_used, extrapolated) = if let Some(table) = p.table {
        let vgs_pos = vgs_eff.max(0.0);
        let vds_pos = vds_eff.max(0.0);
        let fb = vgs_eff < table.vgs[0];
        let ext =
            vds_pos > table.vds[table.vds.len() - 1] || vgs_pos > table.vgs[table.vgs.len() - 1];
        (fb, ext)
    } else {
        (true, false)
    };
    Ok(BsimOp {
        i: id,
        gm,
        gds,
        cgs,
        cgd,
        in_is_drain: true,
        region,
        fallback_used,
        extrapolated,
    })
}

/// SOA telemetry against the profile ceiling (None when the reference data
/// declares no ceiling for this PDK).
pub fn soa_check(p: &BsimProfile, vgs_magnitude: f64) -> Option<SoaTelemetry> {
    let ceiling = p.soa_vgs_ceiling_v?;
    let margin = ceiling - vgs_magnitude;
    Some(SoaTelemetry {
        vgs_v: vgs_magnitude,
        ceiling_v: ceiling,
        margin_v: margin,
        violated: margin < 0.0,
        warn: margin < 0.05 * ceiling,
    })
}

/// Full operating point with the same symmetric drain/source contract as the
/// Shichman–Hodges `operating_point`: `vgs = vg − vs`, `vds = vd − vs` for N;
/// for P the magnitudes are `vsg = vs − vg`, `vsd = vs − vd` and conduction
/// enters at the source. Negative effective Vds swaps the roles continuously.
pub fn operating_point(
    p: &BsimProfile,
    vg: f64,
    vd: f64,
    vs: f64,
    w_um: f64,
    l_um: f64,
) -> Result<BsimOp, BsimError> {
    check_geometry(p, w_um, l_um)?;
    match p.mosfet_type {
        MosfetType::N => {
            let vgs = vg - vs;
            let vds = vd - vs;
            if vds >= 0.0 {
                Ok(eval_eff(p, vgs, vds, w_um, l_um)?)
            } else {
                // Roles swap: the lower terminal becomes the effective source.
                let mut op = eval_eff(p, vgs - vds, -vds, w_um, l_um)?;
                op.in_is_drain = false;
                Ok(op)
            }
        }
        MosfetType::P => {
            let vsg = vs - vg;
            let vsd = vs - vd;
            if vsd >= 0.0 {
                let mut op = eval_eff(p, vsg, vsd, w_um, l_um)?;
                op.in_is_drain = false;
                Ok(op)
            } else {
                let mut op = eval_eff(p, vsg - vsd, -vsd, w_um, l_um)?;
                op.in_is_drain = true;
                Ok(op)
            }
        }
    }
}

/// Legacy single-number API: conduction current entering the in-terminal.
pub fn mosfet_current(
    p: &BsimProfile,
    vg: f64,
    vd: f64,
    vs: f64,
    w_um: f64,
    l_um: f64,
) -> Result<f64, BsimError> {
    Ok(operating_point(p, vg, vd, vs, w_um, l_um)?.i)
}

// ---------------------------------------------------------------------------
// ep-core reference anchoring
// ---------------------------------------------------------------------------

/// Values the crate's profile constants must match against the SHA-256-verified
/// reference library (fail-closed anchoring, enforced by tests against the real
/// `data/reference-library` files through `ep-core::reference`).
pub struct ReferenceAnchor {
    /// `02` JSON: `parameters.sky130a.core_soa_max_vgs_v`.
    pub sky130_core_soa_max_vgs_v: f64,
    /// `02` JSON: `parameters.sky130a.nominal_vdd_v`.
    pub sky130_nominal_vdd_v: f64,
    /// `02` JSON: `parameters.sky130a.vth_nmos_typ_v`.
    pub sky130_vth_nmos_typ_v: f64,
    /// `02` JSON: `parameters.sky130a.vth_pmos_typ_v`.
    pub sky130_vth_pmos_typ_v: f64,
    /// `02` JSON: `parameters.sky130a.oxide_thickness_nm.gate_oxide` (nm).
    pub sky130_gate_oxide_nm: f64,
    /// `02` JSON: `parameters.freepdk45.nominal_vdd_v`.
    pub freepdk45_nominal_vdd_v: f64,
    /// `02` JSON: `parameters.asap7.nominal_vdd_v`.
    pub asap7_nominal_vdd_v: f64,
    /// `08` JSON: `parameters.sky130a_binary_cells.voltage_domain_v.soa_vgs_ceiling`.
    pub sky130_cell_soa_vgs_ceiling_v: f64,
    /// Verified file count from the manifest.
    pub verified_files: usize,
}

impl ReferenceAnchor {
    /// Parse and cross-check the profile constants against the verified `02`/`08`
    /// payloads (bytes already byte-verified against `MANIFEST.json` by `ep-core`).
    pub fn from_verified_bytes(
        json02: &str,
        json08: &str,
        verified_files: usize,
    ) -> Result<ReferenceAnchor, String> {
        #[derive(serde::Deserialize)]
        struct File02 {
            parameters: std::collections::BTreeMap<String, serde_json::Value>,
        }
        #[derive(serde::Deserialize)]
        struct File08 {
            parameters: std::collections::BTreeMap<String, serde_json::Value>,
        }
        let f02: File02 = serde_json::from_str(json02).map_err(|e| format!("02 parse: {e}"))?;
        let f08: File08 = serde_json::from_str(json08).map_err(|e| format!("08 parse: {e}"))?;
        let num = |m: &std::collections::BTreeMap<String, serde_json::Value>,
                   path: &[&str]|
         -> Result<f64, String> {
            let mut cur = m
                .get(path[0])
                .ok_or_else(|| format!("missing {}", path[0]))?;
            for k in &path[1..] {
                cur = cur
                    .get(k)
                    .ok_or_else(|| format!("missing {}.{}", path[..1].join("/"), k))?;
            }
            cur.as_f64()
                .ok_or_else(|| format!("not a number: {}", path.join(".")))
        };
        let anchor = ReferenceAnchor {
            sky130_core_soa_max_vgs_v: num(&f02.parameters, &["sky130a", "core_soa_max_vgs_v"])?,
            sky130_nominal_vdd_v: num(&f02.parameters, &["sky130a", "nominal_vdd_v"])?,
            sky130_vth_nmos_typ_v: num(&f02.parameters, &["sky130a", "vth_nmos_typ_v"])?,
            sky130_vth_pmos_typ_v: num(&f02.parameters, &["sky130a", "vth_pmos_typ_v"])?,
            sky130_gate_oxide_nm: num(
                &f02.parameters,
                &["sky130a", "oxide_thickness_nm", "gate_oxide"],
            )?,
            freepdk45_nominal_vdd_v: num(&f02.parameters, &["freepdk45", "nominal_vdd_v"])?,
            asap7_nominal_vdd_v: num(&f02.parameters, &["asap7", "nominal_vdd_v"])?,
            sky130_cell_soa_vgs_ceiling_v: num(
                &f08.parameters,
                &[
                    "sky130a_binary_cells",
                    "voltage_domain_v",
                    "soa_vgs_ceiling",
                ],
            )?,
            verified_files,
        };
        // Fail-closed cross-checks: the crate constants must match the verified data.
        let checks: [(&str, f64, f64); 7] = [
            (
                "SKY130A core SOA ceiling",
                anchor.sky130_core_soa_max_vgs_v,
                1.95,
            ),
            ("SKY130A nominal VDD", anchor.sky130_nominal_vdd_v, 1.8),
            (
                "SKY130A NMOS typical vth",
                anchor.sky130_vth_nmos_typ_v,
                0.55,
            ),
            (
                "SKY130A PMOS typical vth",
                anchor.sky130_vth_pmos_typ_v,
                -0.55,
            ),
            ("SKY130A gate oxide", anchor.sky130_gate_oxide_nm, 4.1),
            ("FreePDK45 nominal VDD", anchor.freepdk45_nominal_vdd_v, 1.0),
            ("ASAP7 nominal VDD", anchor.asap7_nominal_vdd_v, 0.7),
        ];
        for (name, data, expect) in checks {
            if (data - expect).abs() > 1e-9 {
                return Err(format!(
                    "reference data drifted from the anchored constant: {name} = {data} != {expect}"
                ));
            }
        }
        if (anchor.sky130_cell_soa_vgs_ceiling_v - 1.95).abs() > 1e-9 {
            return Err(format!(
                "08 cell SOA ceiling drifted: {} != 1.95",
                anchor.sky130_cell_soa_vgs_ceiling_v
            ));
        }
        Ok(anchor)
    }
}

// ---------------------------------------------------------------------------
// WP-9.1 — Multi-corner (TT/SS/FF, -40..125 C), passive tolerance & seeded
// parameter perturbation evaluation inside the standalone Rust kernel
// ---------------------------------------------------------------------------

/// Process corner selector sealed from public PDK corner cards.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "UPPERCASE")]
pub enum ProcessCorner {
    #[default]
    Tt,
    Ss,
    Ff,
}

impl ProcessCorner {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProcessCorner::Tt => "TT",
            ProcessCorner::Ss => "SS",
            ProcessCorner::Ff => "FF",
        }
    }

    pub fn parse(s: &str) -> Result<Self, BsimError> {
        match s.trim().to_ascii_uppercase().as_str() {
            "TT" | "TYP" | "TYPICAL" => Ok(ProcessCorner::Tt),
            "SS" | "SLOW" => Ok(ProcessCorner::Ss),
            "FF" | "FAST" => Ok(ProcessCorner::Ff),
            other => Err(BsimError::OutOfEnvelope(format!(
                "INSUFFICIENT_MODEL_DATA: unsupported process corner '{other}' (expected TT, SS, or FF)"
            ))),
        }
    }
}

impl std::fmt::Display for ProcessCorner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Standard passive component tolerance classes (IEC 60062 / EIA RS-198, 3-sigma).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PassiveToleranceClass {
    Pct1,
    Pct5,
    Pct10,
}

impl PassiveToleranceClass {
    /// Relative 3-sigma bound (e.g. 0.01 for ±1%).
    pub fn rel_3sigma(&self) -> f64 {
        match self {
            PassiveToleranceClass::Pct1 => 0.01,
            PassiveToleranceClass::Pct5 => 0.05,
            PassiveToleranceClass::Pct10 => 0.10,
        }
    }

    /// Relative 1-sigma standard deviation (`3sigma / 3`).
    pub fn rel_1sigma(&self) -> f64 {
        self.rel_3sigma() / 3.0
    }
}

/// Standard supply rail ripple/tolerance classes (JEDEC JESD8C, 3-sigma).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SupplyRippleClass {
    Pct5,
    Pct10,
}

impl SupplyRippleClass {
    pub fn rel_3sigma(&self) -> f64 {
        match self {
            SupplyRippleClass::Pct5 => 0.05,
            SupplyRippleClass::Pct10 => 0.10,
        }
    }

    pub fn rel_1sigma(&self) -> f64 {
        self.rel_3sigma() / 3.0
    }
}

/// Seeded local device mismatch perturbation (zero/unit = nominal corner).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DevicePerturbation {
    /// Additive threshold shift (V) in magnitude coordinates (+ raises |Vth|).
    pub delta_vth_v: f64,
    /// Multiplicative mobility factor (nominal = 1.0, must be > 0).
    pub mobility_mult: f64,
    /// Multiplicative gate oxide thickness factor (nominal = 1.0, must be > 0).
    pub tox_mult: f64,
}

impl Default for DevicePerturbation {
    fn default() -> Self {
        Self {
            delta_vth_v: 0.0,
            mobility_mult: 1.0,
            tox_mult: 1.0,
        }
    }
}

/// Full multi-corner evaluation condition: process corner, junction temperature
/// (Celsius), and optional seeded local mismatch perturbation.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OperatingCondition {
    pub corner: ProcessCorner,
    pub temp_c: f64,
    pub perturbation: DevicePerturbation,
}

impl OperatingCondition {
    pub fn at(corner: ProcessCorner, temp_c: f64) -> Self {
        Self {
            corner,
            temp_c,
            perturbation: DevicePerturbation::default(),
        }
    }

    pub fn nominal_for(id: BsimModelId) -> Self {
        let p = profile(id);
        Self {
            corner: ProcessCorner::Tt,
            temp_c: p.temp_k - 273.15,
            perturbation: DevicePerturbation::default(),
        }
    }

    pub fn with_perturbation(mut self, perturbation: DevicePerturbation) -> Self {
        self.perturbation = perturbation;
        self
    }
}

/// Deterministic offline SplitMix64 + Box-Muller PRNG (byte-identical on native
/// x86_64 and wasm32, zero external crates).
#[derive(Debug, Clone)]
pub struct DeterministicSampler {
    state: u64,
}

impl DeterministicSampler {
    pub fn new(seed: u64) -> Self {
        // Avoid the zero fixed-point by mixing a non-zero golden-ratio constant.
        let s = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        Self { state: s }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform float in `(0, 1)`.
    pub fn next_f64_open(&mut self) -> f64 {
        // Top 53 bits mapped to (0, 1) away from exact 0.0 so ln(u1) is finite.
        let bits = self.next_u64() >> 11;
        ((bits as f64) + 0.5) / ((1u64 << 53) as f64)
    }

    /// Standard normal N(0, 1) truncated smoothly to [-3.5, 3.5] sigma.
    pub fn next_normal_clamped(&mut self) -> f64 {
        let u1 = self.next_f64_open();
        let u2 = self.next_f64_open();
        let r = (-2.0 * u1.ln()).sqrt();
        let theta = 2.0 * std::f64::consts::PI * u2;
        (r * theta.cos()).clamp(-3.5, 3.5)
    }
}

/// Look up the sealed multi-corner table for a characterized device profile.
/// Uncharacterized families (ASAP7) fail closed with `INSUFFICIENT_MODEL_DATA`.
pub fn corner_table(id: BsimModelId) -> Result<&'static PdkCornerTable, BsimError> {
    match id {
        BsimModelId::Sky130aNfet01v8 | BsimModelId::Sky130aPfet01v8 => Ok(&SKY130A_CORNER_TABLE),
        BsimModelId::FreePdk45Nfet | BsimModelId::FreePdk45Pfet => Ok(&FP45_CORNER_TABLE),
        BsimModelId::IhpSg13g2Nfet | BsimModelId::IhpSg13g2Pfet => {
            Err(BsimError::NotCharacterized(IHP_SG13G2_NO_CORNER_TABLE))
        }
        BsimModelId::Asap7NfetRvt | BsimModelId::Asap7PfetRvt => {
            Err(BsimError::NotCharacterized(ASAP7_NOT_CHARACTERIZED))
        }
    }
}

fn corner_shift(ct: &PdkCornerTable, corner: ProcessCorner) -> CornerShiftTable {
    match corner {
        ProcessCorner::Tt => ct.tt,
        ProcessCorner::Ss => ct.ss,
        ProcessCorner::Ff => ct.ff,
    }
}

/// Deterministically sample a local BSIM mismatch perturbation from the sealed
/// 1-sigma vault distribution for `id`.
pub fn sample_device_perturbation(
    id: BsimModelId,
    seed: u64,
) -> Result<DevicePerturbation, BsimError> {
    let ct = corner_table(id)?;
    let mut rng = DeterministicSampler::new(seed ^ 0x51C1_0091_A5A5_130A);
    let z_vth = rng.next_normal_clamped();
    let z_mob = rng.next_normal_clamped();
    let z_tox = rng.next_normal_clamped();
    Ok(DevicePerturbation {
        delta_vth_v: z_vth * ct.mismatch_1sigma.vth_v,
        mobility_mult: (1.0 + z_mob * ct.mismatch_1sigma.mobility_rel).max(0.5),
        tox_mult: (1.0 + z_tox * ct.mismatch_1sigma.tox_rel).max(0.7),
    })
}

/// Deterministically sample a passive resistance/capacitance multiplier
/// (`nominal * multiplier`) within the declared IEC/EIA tolerance class.
pub fn sample_passive_multiplier(tol: PassiveToleranceClass, seed: u64) -> f64 {
    let mut rng = DeterministicSampler::new(seed ^ 0x701E_AA55_C001_0091);
    let z = rng.next_normal_clamped().clamp(-3.0, 3.0);
    1.0 + z * tol.rel_1sigma()
}

/// Deterministically sample a supply voltage multiplier within the declared
/// JEDEC ripple class (`±5%` or `±10%`).
pub fn sample_supply_multiplier(ripple: SupplyRippleClass, seed: u64) -> f64 {
    let mut rng = DeterministicSampler::new(seed ^ 0x50BB_1E00_9100_4242);
    let z = rng.next_normal_clamped().clamp(-3.0, 3.0);
    1.0 + z * ripple.rel_1sigma()
}

fn check_condition_envelope(
    p: &BsimProfile,
    ct: &PdkCornerTable,
    vgs_eff: f64,
    vds_eff: f64,
    cond: &OperatingCondition,
) -> Result<(), BsimError> {
    if !cond.temp_c.is_finite()
        || cond.temp_c < ct.temp.temp_min_c
        || cond.temp_c > ct.temp.temp_max_c
    {
        return Err(BsimError::OutOfEnvelope(format!(
            "INSUFFICIENT_MODEL_DATA: {} temperature {:.2} C outside sealed envelope [{:.1}, {:.1}] C",
            p.pdk, cond.temp_c, ct.temp.temp_min_c, ct.temp.temp_max_c
        )));
    }
    if !vgs_eff.is_finite()
        || !vds_eff.is_finite()
        || vgs_eff < ct.temp.voltage_min_v - 1e-9
        || vgs_eff > ct.temp.voltage_max_v + 1e-9
        || vds_eff < ct.temp.voltage_min_v - 1e-9
        || vds_eff > ct.temp.voltage_max_v + 1e-9
    {
        return Err(BsimError::OutOfEnvelope(format!(
            "INSUFFICIENT_MODEL_DATA: {} bias (|Vgs|={:.3} V, |Vds|={:.3} V) outside sealed envelope [{:.2}, {:.2}] V",
            p.pdk, vgs_eff, vds_eff, ct.temp.voltage_min_v, ct.temp.voltage_max_v
        )));
    }
    let pt = cond.perturbation;
    if !pt.delta_vth_v.is_finite()
        || !pt.mobility_mult.is_finite()
        || !pt.tox_mult.is_finite()
        || pt.mobility_mult <= 0.0
        || pt.tox_mult <= 0.0
    {
        return Err(BsimError::OutOfEnvelope(
            "INSUFFICIENT_MODEL_DATA: non-physical device perturbation".into(),
        ));
    }
    Ok(())
}

/// Terminal charges at a given multi-corner operating condition.
/// Preserves exact charge conservation `Qg + Qd + Qs == 0`.
pub fn terminal_charges_at_condition(
    p: &BsimProfile,
    vgs_eff: f64,
    vds_eff: f64,
    w_um: f64,
    l_um: f64,
    cond: &OperatingCondition,
) -> Result<(f64, f64, f64), BsimError> {
    check_geometry(p, w_um, l_um)?;
    let ct = corner_table(p.id)?;
    check_condition_envelope(p, ct, vgs_eff.max(0.0), vds_eff.max(0.0), cond)?;
    let shift = corner_shift(ct, cond.corner);
    let temp_k = cond.temp_c + 273.15;
    let tnom_k = ct.temp.tnom_c + 273.15;
    let (corner_dvth, kt1) = match p.mosfet_type {
        MosfetType::N => (shift.nmos_delta_vth_v, ct.temp.nmos_kt1_v),
        MosfetType::P => (shift.pmos_delta_vth_v, ct.temp.pmos_kt1_v),
    };
    let dvth_total = corner_dvth + kt1 * (temp_k / tnom_k - 1.0) + cond.perturbation.delta_vth_v;
    let tox_scale = shift.tox_scale * cond.perturbation.tox_mult;
    Ok(charges_mag_scaled(
        p,
        vgs_eff.max(0.0),
        vds_eff.max(0.0),
        w_um,
        l_um,
        temp_k,
        p.vth_extracted_v + dvth_total,
        p.cox_f_per_m2 / tox_scale,
    ))
}

#[allow(clippy::too_many_arguments)]
fn charges_mag_scaled(
    p: &BsimProfile,
    vsg: f64,
    vsd: f64,
    w_um: f64,
    l_um: f64,
    temp_k: f64,
    vth_eff: f64,
    cox_eff: f64,
) -> (f64, f64, f64) {
    let vt = BOLTZMANN_K * temp_k / ELEMENTARY_CHARGE_Q;
    let n = p.n_sub;
    let area_cox = p.channel_charge_scale * cox_eff * w_um * 1e-6 * l_um * 1e-6;
    let od = vsg - vth_eff;
    let psi_s = vgeff(od, n, vt);
    let psi_d = vgeff(od - vsd, n, vt);
    let theta = {
        let x = vsd / od.max(0.05);
        let s = (x * x).min(20.0);
        1.0 - (-s).exp()
    };
    let f = charge_shape(theta);
    let qchan = area_cox * (psi_s * f + psi_d * (1.0 - f)).max(0.0);
    let sum_pd = psi_s + psi_d;
    let qd_frac = if sum_pd > 0.0 {
        ((psi_s + 2.0 * psi_d) / (3.0 * sum_pd)).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let qov_s = p.cgso_f_per_m * w_um * 1e-6 * vsg;
    let qov_d = p.cgdo_f_per_m * w_um * 1e-6 * (vsg - vsd);
    let qg = qchan + qov_s + qov_d;
    let qd = -qd_frac * qchan - qov_d;
    let qs = -(1.0 - qd_frac) * qchan - qov_s;
    (qg, qd, qs)
}

fn eval_eff_at_condition(
    p: &BsimProfile,
    vgs_eff: f64,
    vds_eff: f64,
    w_um: f64,
    l_um: f64,
    cond: &OperatingCondition,
) -> Result<BsimOp, BsimError> {
    check_geometry(p, w_um, l_um)?;
    let ct = corner_table(p.id)?;
    check_condition_envelope(p, ct, vgs_eff.max(0.0), vds_eff.max(0.0), cond)?;

    // Fast exact-identity path for nominal TT at T_nom with zero perturbation.
    let is_nominal = cond.corner == ProcessCorner::Tt
        && (cond.temp_c - ct.temp.tnom_c).abs() < 1e-12
        && cond.perturbation.delta_vth_v == 0.0
        && (cond.perturbation.mobility_mult - 1.0).abs() < 1e-15
        && (cond.perturbation.tox_mult - 1.0).abs() < 1e-15;
    if is_nominal {
        return eval_eff(p, vgs_eff, vds_eff, w_um, l_um);
    }

    let shift = corner_shift(ct, cond.corner);
    let temp_k = cond.temp_c + 273.15;
    let tnom_k = ct.temp.tnom_c + 273.15;
    let (corner_dvth, corner_mob, kt1, ute) = match p.mosfet_type {
        MosfetType::N => (
            shift.nmos_delta_vth_v,
            shift.nmos_mobility_scale,
            ct.temp.nmos_kt1_v,
            ct.temp.nmos_ute,
        ),
        MosfetType::P => (
            shift.pmos_delta_vth_v,
            shift.pmos_mobility_scale,
            ct.temp.pmos_kt1_v,
            ct.temp.pmos_ute,
        ),
    };
    let dvth_total = corner_dvth + kt1 * (temp_k / tnom_k - 1.0) + cond.perturbation.delta_vth_v;
    let tox_scale = shift.tox_scale * cond.perturbation.tox_mult;
    let temp_mob_scale = (temp_k / tnom_k).powf(ute);
    let drive_scale = (corner_mob * temp_mob_scale * cond.perturbation.mobility_mult) / tox_scale;

    let wl_scale = (w_um / p.w_cal_um) * (p.l_cal_um / l_um);
    let table = p.table.expect("characterized profile carries a table");
    let pre = p.precomp();
    let vgs_hi = table.vgs[table.vgs.len() - 1];
    let vgs_shifted = (vgs_eff.max(0.0) - dvth_total).max(0.0);

    // Evaluate nominal table at shifted overdrive; extend smoothly above table
    // top edge so FF / hot overdrive shifts remain strictly monotone in Vgs.
    let (id_base, gm_base, gds_base) = if vgs_shifted <= vgs_hi {
        eval_table(p, pre, vgs_shifted, vds_eff.max(0.0), wl_scale)
    } else {
        let (id_top, gm_top, gds_top) = eval_table(p, pre, vgs_hi, vds_eff.max(0.0), wl_scale);
        let od_top = (vgs_hi - p.vth_extracted_v).max(0.1);
        let od_shift = (vgs_shifted - p.vth_extracted_v).max(od_top);
        let ratio = (od_shift / od_top).powf(1.2);
        (id_top * ratio, gm_top * ratio, gds_top * ratio)
    };

    let id = id_base * drive_scale;
    let gm = gm_base * drive_scale;
    let gds = gds_base * drive_scale;

    // Charge-conserving gate capacitances at shifted Vth, T, Cox.
    const H: f64 = 1e-6;
    let vth_eff = p.vth_extracted_v + dvth_total;
    let cox_eff = p.cox_f_per_m2 / tox_scale;
    let qg_at = |vsg: f64, vsd: f64| {
        charges_mag_scaled(
            p,
            vsg.max(0.0),
            vsd.max(0.0),
            w_um,
            l_um,
            temp_k,
            vth_eff,
            cox_eff,
        )
        .0
    };
    let dqg_dvsg = (qg_at(vgs_eff + H, vds_eff) - qg_at(vgs_eff - H, vds_eff)) / (2.0 * H);
    let dqg_dvsd = (qg_at(vgs_eff, vds_eff + H) - qg_at(vgs_eff, vds_eff - H)) / (2.0 * H);
    let cgd = -dqg_dvsd;
    let cgs = dqg_dvsg + dqg_dvsd;

    let region = if id < 1e-12 * wl_scale {
        Region::Cutoff
    } else if vgs_eff < vth_eff {
        Region::Subthreshold
    } else {
        let vdsat_est = (vgs_eff - vth_eff).clamp(0.05, p.vdd_nominal_v);
        if vds_eff < vdsat_est {
            Region::Linear
        } else {
            Region::Saturation
        }
    };

    let (fallback_used, extrapolated) = if let Some(table) = p.table {
        let vgs_pos = vgs_eff.max(0.0);
        let vds_pos = vds_eff.max(0.0);
        let fb = vgs_eff < table.vgs[0];
        let ext =
            vds_pos > table.vds[table.vds.len() - 1] || vgs_pos > table.vgs[table.vgs.len() - 1];
        (fb, ext)
    } else {
        (true, false)
    };
    Ok(BsimOp {
        i: id,
        gm,
        gds,
        cgs,
        cgd,
        in_is_drain: true,
        region,
        fallback_used,
        extrapolated,
    })
}

/// Validate temperature and perturbation bounds before Newton iterations.
pub(crate) fn check_condition_static(
    p: &BsimProfile,
    cond: &OperatingCondition,
) -> Result<(), BsimError> {
    let ct = corner_table(p.id)?;
    if !cond.temp_c.is_finite()
        || cond.temp_c < ct.temp.temp_min_c
        || cond.temp_c > ct.temp.temp_max_c
    {
        return Err(BsimError::OutOfEnvelope(format!(
            "INSUFFICIENT_MODEL_DATA: {} temperature {:.2} C outside sealed envelope [{:.1}, {:.1}] C",
            p.pdk, cond.temp_c, ct.temp.temp_min_c, ct.temp.temp_max_c
        )));
    }
    let pt = cond.perturbation;
    if !pt.delta_vth_v.is_finite()
        || !pt.mobility_mult.is_finite()
        || !pt.tox_mult.is_finite()
        || pt.mobility_mult <= 0.0
        || pt.tox_mult <= 0.0
    {
        return Err(BsimError::OutOfEnvelope(
            "INSUFFICIENT_MODEL_DATA: non-physical device perturbation".into(),
        ));
    }
    Ok(())
}

/// Evaluate BSIM at `cond` during intermediate Newton steps (temperature and
/// perturbation already verified; voltage envelope is enforced on the converged
/// operating point).
pub(crate) fn operating_point_at_condition_newton(
    p: &BsimProfile,
    vg: f64,
    vd: f64,
    vs: f64,
    w_um: f64,
    l_um: f64,
    cond: &OperatingCondition,
) -> Result<BsimOp, BsimError> {
    check_geometry(p, w_um, l_um)?;
    let ct = corner_table(p.id)?;
    let v_max = ct.temp.voltage_max_v;
    match p.mosfet_type {
        MosfetType::N => {
            let vgs = (vg - vs).clamp(0.0, v_max);
            let vds = vd - vs;
            if vds >= 0.0 {
                eval_eff_at_condition(p, vgs, vds.clamp(0.0, v_max), w_um, l_um, cond)
            } else {
                let mut op = eval_eff_at_condition(
                    p,
                    (vg - vd).clamp(0.0, v_max),
                    (-vds).clamp(0.0, v_max),
                    w_um,
                    l_um,
                    cond,
                )?;
                op.in_is_drain = false;
                Ok(op)
            }
        }
        MosfetType::P => {
            let vsg = (vs - vg).clamp(0.0, v_max);
            let vsd = vs - vd;
            if vsd >= 0.0 {
                let mut op =
                    eval_eff_at_condition(p, vsg, vsd.clamp(0.0, v_max), w_um, l_um, cond)?;
                op.in_is_drain = false;
                Ok(op)
            } else {
                let mut op = eval_eff_at_condition(
                    p,
                    (vd - vg).clamp(0.0, v_max),
                    (-vsd).clamp(0.0, v_max),
                    w_um,
                    l_um,
                    cond,
                )?;
                op.in_is_drain = true;
                Ok(op)
            }
        }
    }
}

/// Multi-corner, temperature-aware BSIM operating point with symmetric
/// drain/source reversal and fail-closed envelope checks.
pub fn operating_point_at_condition(
    p: &BsimProfile,
    vg: f64,
    vd: f64,
    vs: f64,
    w_um: f64,
    l_um: f64,
    cond: &OperatingCondition,
) -> Result<BsimOp, BsimError> {
    check_geometry(p, w_um, l_um)?;
    match p.mosfet_type {
        MosfetType::N => {
            let vgs = vg - vs;
            let vds = vd - vs;
            if vds >= 0.0 {
                eval_eff_at_condition(p, vgs, vds, w_um, l_um, cond)
            } else {
                let mut op = eval_eff_at_condition(p, vgs - vds, -vds, w_um, l_um, cond)?;
                op.in_is_drain = false;
                Ok(op)
            }
        }
        MosfetType::P => {
            let vsg = vs - vg;
            let vsd = vs - vd;
            if vsd >= 0.0 {
                let mut op = eval_eff_at_condition(p, vsg, vsd, w_um, l_um, cond)?;
                op.in_is_drain = false;
                Ok(op)
            } else {
                let mut op = eval_eff_at_condition(p, vsg - vsd, -vsd, w_um, l_um, cond)?;
                op.in_is_drain = true;
                Ok(op)
            }
        }
    }
}

/// Multi-corner single-number conduction current API.
pub fn mosfet_current_at_condition(
    p: &BsimProfile,
    vg: f64,
    vd: f64,
    vs: f64,
    w_um: f64,
    l_um: f64,
    cond: &OperatingCondition,
) -> Result<f64, BsimError> {
    Ok(operating_point_at_condition(p, vg, vd, vs, w_um, l_um, cond)?.i)
}

/// Fail-closed anchoring check ensuring the crate's sealed WP-9.1 multi-corner
/// and passive-tolerance constants match the SHA-256-verified `02` vault bytes.
pub fn verify_multicorner_anchor(
    json02: &str,
) -> Result<ep_core::reference::MultiCornerVault, String> {
    let vault = ep_core::reference::parse_multicorner_vault(json02)
        .map_err(|e| format!("multicorner vault parse failed: {e}"))?;
    let eq = |label: &str, a: f64, b: f64| -> Result<(), String> {
        if (a - b).abs() > 1e-12 {
            Err(format!("multicorner anchor drift on {label}: {a} != {b}"))
        } else {
            Ok(())
        }
    };
    for (name, spec, tbl) in [
        ("sky130a", &vault.sky130a, &SKY130A_CORNER_TABLE),
        ("freepdk45", &vault.freepdk45, &FP45_CORNER_TABLE),
    ] {
        eq(&format!("{name}.tnom_c"), spec.tnom_c, tbl.temp.tnom_c)?;
        eq(
            &format!("{name}.temp_min"),
            spec.valid_temp_c.min,
            tbl.temp.temp_min_c,
        )?;
        eq(
            &format!("{name}.temp_max"),
            spec.valid_temp_c.max,
            tbl.temp.temp_max_c,
        )?;
        eq(
            &format!("{name}.v_max"),
            spec.valid_voltage_v.max,
            tbl.temp.voltage_max_v,
        )?;
        eq(
            &format!("{name}.ss.nmos_dvth"),
            spec.corners.ss.nmos_delta_vth_v,
            tbl.ss.nmos_delta_vth_v,
        )?;
        eq(
            &format!("{name}.ff.nmos_dvth"),
            spec.corners.ff.nmos_delta_vth_v,
            tbl.ff.nmos_delta_vth_v,
        )?;
        eq(
            &format!("{name}.ss.nmos_mob"),
            spec.corners.ss.nmos_mobility_scale,
            tbl.ss.nmos_mobility_scale,
        )?;
        eq(
            &format!("{name}.ff.nmos_mob"),
            spec.corners.ff.nmos_mobility_scale,
            tbl.ff.nmos_mobility_scale,
        )?;
        eq(
            &format!("{name}.kt1_n"),
            spec.temperature_drift.nmos_kt1_v,
            tbl.temp.nmos_kt1_v,
        )?;
        eq(
            &format!("{name}.ute_n"),
            spec.temperature_drift.nmos_ute,
            tbl.temp.nmos_ute,
        )?;
    }
    for (k, expected) in RESISTOR_TOLERANCE_3SIGMA {
        let actual = *vault
            .passive_tolerances
            .resistor_rel_3sigma
            .get(k)
            .ok_or_else(|| format!("missing resistor tolerance {k}"))?;
        eq(&format!("resistor.{k}"), actual, expected)?;
    }
    for (k, expected) in CAPACITOR_TOLERANCE_3SIGMA {
        let actual = *vault
            .passive_tolerances
            .capacitor_rel_3sigma
            .get(k)
            .ok_or_else(|| format!("missing capacitor tolerance {k}"))?;
        eq(&format!("capacitor.{k}"), actual, expected)?;
    }
    for (k, expected) in SUPPLY_RIPPLE_3SIGMA {
        let actual = *vault
            .passive_tolerances
            .supply_ripple_rel_3sigma
            .get(k)
            .ok_or_else(|| format!("missing supply ripple {k}"))?;
        eq(&format!("supply_ripple.{k}"), actual, expected)?;
    }
    Ok(vault)
}

// ---------------------------------------------------------------------------
// TODO V2-1.3 — BSIM4 Source/Drain Junction Capacitance & Coupled Self-Heating
// ---------------------------------------------------------------------------

/// BSIM4 source/drain PN-junction bottom + sidewall depletion capacitance parameters.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BsimJunctionCapParams {
    /// Bottom junction capacitance per unit area CJ (F/m^2).
    pub cj_f_per_m2: f64,
    /// Sidewall junction capacitance per unit perimeter CJSW (F/m).
    pub cjsw_f_per_m: f64,
    /// Bottom built-in potential PB (V).
    pub pb_v: f64,
    /// Sidewall built-in potential PBSW (V).
    pub pbsw_v: f64,
    /// Bottom grading exponent MJ.
    pub mj: f64,
    /// Sidewall grading exponent MJSW.
    pub mjsw: f64,
    /// Source diffusion area AS (m^2).
    pub as_m2: f64,
    /// Drain diffusion area AD (m^2).
    pub ad_m2: f64,
    /// Source diffusion perimeter PS (m).
    pub ps_m: f64,
    /// Drain diffusion perimeter PD (m).
    pub pd_m: f64,
}

impl BsimJunctionCapParams {
    /// Nominal SKY130A 1.8V NMOS/PMOS junction capacitance parameters scaled to drawn `w_um`.
    pub fn sky130_nominal(w_um: f64) -> Self {
        let w_m = w_um.max(0.15) * 1e-6;
        let l_diff_m = 0.48e-6;
        Self {
            cj_f_per_m2: 1.0e-3,
            cjsw_f_per_m: 2.2e-10,
            pb_v: 0.72,
            pbsw_v: 0.65,
            mj: 0.48,
            mjsw: 0.33,
            as_m2: w_m * l_diff_m,
            ad_m2: w_m * l_diff_m,
            ps_m: w_m + 2.0 * l_diff_m,
            pd_m: w_m + 2.0 * l_diff_m,
        }
    }
}

#[inline]
fn bsim_depletion_cap_and_charge(c0: f64, pb: f64, m: f64, v_rev: f64) -> (f64, f64) {
    if c0 <= 0.0 {
        return (0.0, 0.0);
    }
    let pb = pb.max(0.1);
    let m = m.clamp(0.05, 0.9);
    // Reverse bias convention: v_rev >= 0 widens depletion layer (reduces C).
    // Clamp forward excursions at 0.5 * pb using linear continuation.
    let v_fwd = -v_rev;
    let fv = 0.5 * pb;
    if v_fwd < fv {
        let arg = (1.0 - v_fwd / pb).max(1e-6);
        let c = c0 * arg.powf(-m);
        let q = -c0 * pb * (1.0 - arg.powf(1.0 - m)) / (1.0 - m);
        (c, q)
    } else {
        let c_fc = c0 * 0.5_f64.powf(-m);
        let dc_fc = c0 * (m / pb) * 0.5_f64.powf(-m - 1.0);
        let q_fc = -c0 * pb * (1.0 - 0.5_f64.powf(1.0 - m)) / (1.0 - m);
        let dv = v_fwd - fv;
        let c = c_fc + dc_fc * dv;
        let q = q_fc - (c_fc * dv + 0.5 * dc_fc * dv * dv);
        (c, q)
    }
}

/// Evaluate BSIM4 source-bulk and drain-bulk depletion capacitances `(Csb, Cdb)` in Farads
/// given reverse-bias voltages `(vsb_rev_v, vdb_rev_v)`.
pub fn bsim_junction_capacitances(
    jp: &BsimJunctionCapParams,
    vsb_rev_v: f64,
    vdb_rev_v: f64,
) -> (f64, f64) {
    let (cs_bot, _) =
        bsim_depletion_cap_and_charge(jp.cj_f_per_m2 * jp.as_m2, jp.pb_v, jp.mj, vsb_rev_v);
    let (cs_sw, _) =
        bsim_depletion_cap_and_charge(jp.cjsw_f_per_m * jp.ps_m, jp.pbsw_v, jp.mjsw, vsb_rev_v);
    let (cd_bot, _) =
        bsim_depletion_cap_and_charge(jp.cj_f_per_m2 * jp.ad_m2, jp.pb_v, jp.mj, vdb_rev_v);
    let (cd_sw, _) =
        bsim_depletion_cap_and_charge(jp.cjsw_f_per_m * jp.pd_m, jp.pbsw_v, jp.mjsw, vdb_rev_v);
    (cs_bot + cs_sw, cd_bot + cd_sw)
}

/// Evaluate BSIM4 source-bulk and drain-bulk junction depletion charges `(Qsb, Qdb)` in Coulombs.
pub fn bsim_junction_charges(
    jp: &BsimJunctionCapParams,
    vsb_rev_v: f64,
    vdb_rev_v: f64,
) -> (f64, f64) {
    let (_, qs_bot) =
        bsim_depletion_cap_and_charge(jp.cj_f_per_m2 * jp.as_m2, jp.pb_v, jp.mj, vsb_rev_v);
    let (_, qs_sw) =
        bsim_depletion_cap_and_charge(jp.cjsw_f_per_m * jp.ps_m, jp.pbsw_v, jp.mjsw, vsb_rev_v);
    let (_, qd_bot) =
        bsim_depletion_cap_and_charge(jp.cj_f_per_m2 * jp.ad_m2, jp.pb_v, jp.mj, vdb_rev_v);
    let (_, qd_sw) =
        bsim_depletion_cap_and_charge(jp.cjsw_f_per_m * jp.pd_m, jp.pbsw_v, jp.mjsw, vdb_rev_v);
    (qs_bot + qs_sw, qd_bot + qd_sw)
}

/// Coupled steady-state electro-thermal BSIM4 operating point (`T_j = T_amb + R_th * P_diss`).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BsimSelfHeatingOp {
    pub id_a: f64,
    pub gm_s: f64,
    pub gds_s: f64,
    pub cgs_f: f64,
    pub cgd_f: f64,
    pub power_w: f64,
    pub temp_j_c: f64,
    pub delta_t_c: f64,
    pub iterations: usize,
}

/// Solve the coupled steady-state BSIM4 self-heating thermal node equation:
/// `T_j = base_cond.temp_c + r_th_c_per_w * |(vd - vs) * I_d(T_j)|`.
/// Fails closed with `BsimError::OutOfEnvelope` if self-heating pushes `T_j` outside the
/// sealed PDK temperature envelope.
#[allow(clippy::too_many_arguments)]
pub fn operating_point_self_heating(
    p: &BsimProfile,
    vg: f64,
    vd: f64,
    vs: f64,
    w_um: f64,
    l_um: f64,
    base_cond: &OperatingCondition,
    r_th_c_per_w: f64,
) -> Result<BsimSelfHeatingOp, BsimError> {
    if !r_th_c_per_w.is_finite() || r_th_c_per_w < 0.0 {
        return Err(BsimError::OutOfEnvelope(
            "INSUFFICIENT_MODEL_DATA: negative or non-finite R_th".into(),
        ));
    }
    let vds_abs = (vd - vs).abs();
    let mut t_j = base_cond.temp_c;
    for iter in 1..=40 {
        let mut cond_t = *base_cond;
        cond_t.temp_c = t_j;
        let op = operating_point_at_condition(p, vg, vd, vs, w_um, l_um, &cond_t)?;
        let power_w = vds_abs * op.i.abs();
        let target_t = base_cond.temp_c + r_th_c_per_w * power_w;
        let f = t_j - target_t;
        if f.abs() < 1e-8 * (1.0 + t_j.abs()) {
            return Ok(BsimSelfHeatingOp {
                id_a: op.i,
                gm_s: op.gm,
                gds_s: op.gds,
                cgs_f: op.cgs,
                cgd_f: op.cgd,
                power_w,
                temp_j_c: t_j,
                delta_t_c: t_j - base_cond.temp_c,
                iterations: iter,
            });
        }
        // Damped secant / numerical Newton step keeping T_j inside envelope check
        let h = 0.05;
        let mut cond_p = *base_cond;
        cond_p.temp_c = t_j + h;
        let df_dt =
            if let Ok(op_p) = operating_point_at_condition(p, vg, vd, vs, w_um, l_um, &cond_p) {
                let p_p = vds_abs * op_p.i.abs();
                1.0 - r_th_c_per_w * ((p_p - power_w) / h)
            } else {
                1.0
            };
        let step = if df_dt.abs() > 1e-3 {
            (f / df_dt).clamp(-25.0, 25.0)
        } else {
            0.5 * f
        };
        t_j -= step;
    }
    Err(BsimError::OutOfEnvelope(format!(
        "BSIM4 self-heating thermal node did not converge within 40 iterations (last T_j={t_j:.2} C)"
    )))
}

#[cfg(test)]
mod wave1d_bsim_evidence_tests {
    use super::*;

    #[test]
    fn fallback_zero_vds_has_zero_channel_current_and_flags_envelope() {
        let p = profile(BsimModelId::Sky130aNfet01v8);
        let table = p.table.expect("sky130 nfet must be characterized");
        let vgs_below = if table.vgs[0] > 0.0 {
            table.vgs[0] * 0.5
        } else {
            -0.1
        };

        // At Vds = 0 in the fallback region, channel current must be identically 0.
        let op_zero = operating_point(p, vgs_below, 0.0, 0.0, p.w_cal_um, p.l_cal_um).unwrap();
        assert_eq!(op_zero.i, 0.0);
        assert!(op_zero.fallback_used);
        assert!(!op_zero.extrapolated);

        // Inside the characterized envelope: neither fallback nor extrapolation.
        let vgs_mid = 0.5 * (table.vgs[0] + table.vgs[table.vgs.len() - 1]);
        let vds_mid = 0.5 * (table.vds[1] + table.vds[table.vds.len() - 1]);
        let op_in = operating_point(p, vgs_mid, vds_mid, 0.0, p.w_cal_um, p.l_cal_um).unwrap();
        assert!(!op_in.fallback_used);
        assert!(!op_in.extrapolated);

        // Above characterized Vds bound: extrapolated flag must be set.
        let vds_over = table.vds[table.vds.len() - 1] + 0.25;
        let op_ext = operating_point(p, vgs_mid, vds_over, 0.0, p.w_cal_um, p.l_cal_um).unwrap();
        assert!(!op_ext.fallback_used);
        assert!(op_ext.extrapolated);
    }
}
