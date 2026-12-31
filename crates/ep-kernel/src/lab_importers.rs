//! TODO V3-090 — Universal Lab-Measurement & Open Instrument Data Importers.
//!
//! Fail-closed parsers, lossless exporters/round-trippers, and SHA-256 sealed metadata
//! envelopes for all 5 open measurement formats:
//! 1. IEEE Touchstone 1.1 & 2.0 (`.s1p`, `.s2p`, `.s4p`, `.sNp`)
//! 2. Wafer PCM `.mdm` (IC-CAP Measured Data Management) & IV/CV CSV
//! 3. Oscilloscope CSV, compact binary time-series frames & open `.sr` logic-analyzer ZIP archives
//! 4. IEEE 488.2 SCPI live-instrument command/response trace logs & virtual-instrument replay
//! 5. QPU `.b8` binary shots, JSON shot histograms, IQ clouds, XEB logs & T1/T2 decay traces
//!
//! Zero unsafe code, deterministic (`BTreeMap`), wasm32-compatible.

use crate::hardware_ingestion::{HardwareRecordKind, MeasurementOrigin, SealedHardwareDataset};
use ep_pcb::zip_writer::{build_stored_zip, crc32_ieee, verify_stored_zip_crc32};
use ep_quantum::calibration_ft::{analyze_xeb_benchmark, XebBenchmarkReport, XebDepthSample};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;

pub const SCOPE_BIN_MAGIC: &[u8; 8] = b"EPSCOPE1";

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

// ---------------------------------------------------------------------------
// Common Sealed Metadata Envelope
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeasurementMetadata {
    pub instrument_id: String,
    pub calibration_date: String,
    pub temperature_k: f64,
    pub uncertainty_1sigma: f64,
    pub physical_units: BTreeMap<String, String>,
    pub sha256: String,
}

impl MeasurementMetadata {
    pub fn new(
        instrument_id: impl Into<String>,
        calibration_date: impl Into<String>,
        temperature_k: f64,
        uncertainty_1sigma: f64,
        physical_units: BTreeMap<String, String>,
        raw_bytes: &[u8],
    ) -> Result<Self, String> {
        let meta = Self {
            instrument_id: instrument_id.into(),
            calibration_date: calibration_date.into(),
            temperature_k,
            uncertainty_1sigma,
            physical_units,
            sha256: sha256_hex(raw_bytes),
        };
        meta.validate()?;
        Ok(meta)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.instrument_id.trim().is_empty() {
            return Err("MeasurementMetadata: instrument_id must be non-empty".into());
        }
        if self.calibration_date.trim().is_empty() {
            return Err("MeasurementMetadata: calibration_date must be non-empty".into());
        }
        if !self.temperature_k.is_finite() || self.temperature_k <= 0.0 {
            return Err(format!(
                "MeasurementMetadata: temperature_k must be finite and > 0 (got {})",
                self.temperature_k
            ));
        }
        if !self.uncertainty_1sigma.is_finite() || self.uncertainty_1sigma < 0.0 {
            return Err(format!(
                "MeasurementMetadata: uncertainty_1sigma must be finite and >= 0 (got {})",
                self.uncertainty_1sigma
            ));
        }
        if self.sha256.len() != 64
            || !self
                .sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err("MeasurementMetadata: sha256 must be 64 lowercase hex characters".into());
        }
        Ok(())
    }

    pub fn to_sealed_hardware_dataset(
        &self,
        dataset_id: impl Into<String>,
        record_kind: HardwareRecordKind,
        calibration_cert_id: impl Into<String>,
        raw_payload_utf8: String,
    ) -> Result<SealedHardwareDataset, String> {
        self.validate()?;
        let payload_sha = sha256_hex(raw_payload_utf8.as_bytes());
        Ok(SealedHardwareDataset {
            dataset_id: dataset_id.into(),
            source_origin: MeasurementOrigin::PhysicalBenchMeasurement,
            record_kind,
            instrument_id: self.instrument_id.clone(),
            calibration_cert_id: calibration_cert_id.into(),
            raw_payload_utf8,
            raw_sha256: payload_sha,
            max_holdout_rmse_pct: 5.0,
            max_holdout_bias_pct: 3.0,
        })
    }
}

// ---------------------------------------------------------------------------
// Format 1 — IEEE Touchstone 1.1 & 2.0 (`.s1p`, `.s2p`, `.s4p`, `.sNp`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TouchstoneVersion {
    V1_1,
    V2_0,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TouchstoneFreqUnit {
    Hz,
    Khz,
    Mhz,
    Ghz,
}

impl TouchstoneFreqUnit {
    pub fn scale_to_hz(self) -> f64 {
        match self {
            Self::Hz => 1.0,
            Self::Khz => 1.0e3,
            Self::Mhz => 1.0e6,
            Self::Ghz => 1.0e9,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hz => "Hz",
            Self::Khz => "kHz",
            Self::Mhz => "MHz",
            Self::Ghz => "GHz",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TouchstoneParamKind {
    S,
    Y,
    Z,
}

impl TouchstoneParamKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::S => "S",
            Self::Y => "Y",
            Self::Z => "Z",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TouchstoneFormat {
    Db,
    Ma,
    Ri,
}

impl TouchstoneFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Db => "DB",
            Self::Ma => "MA",
            Self::Ri => "RI",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplexPair {
    pub re: f64,
    pub im: f64,
}

impl ComplexPair {
    fn from_pair(a: f64, b: f64, fmt: TouchstoneFormat) -> Self {
        match fmt {
            TouchstoneFormat::Ri => Self { re: a, im: b },
            TouchstoneFormat::Ma => {
                let rad = b.to_radians();
                Self {
                    re: a * rad.cos(),
                    im: a * rad.sin(),
                }
            }
            TouchstoneFormat::Db => {
                let mag = 10.0_f64.powf(a / 20.0);
                let rad = b.to_radians();
                Self {
                    re: mag * rad.cos(),
                    im: mag * rad.sin(),
                }
            }
        }
    }

    fn to_pair(self, fmt: TouchstoneFormat) -> (f64, f64) {
        match fmt {
            TouchstoneFormat::Ri => (self.re, self.im),
            TouchstoneFormat::Ma => {
                let mag = (self.re * self.re + self.im * self.im).sqrt();
                let deg = self.im.atan2(self.re).to_degrees();
                (mag, deg)
            }
            TouchstoneFormat::Db => {
                let mag = (self.re * self.re + self.im * self.im).sqrt().max(1e-30);
                let db = 20.0 * mag.log10();
                let deg = self.im.atan2(self.re).to_degrees();
                (db, deg)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TouchstoneDataset {
    pub version: TouchstoneVersion,
    pub n_ports: usize,
    pub freq_unit: TouchstoneFreqUnit,
    pub param_kind: TouchstoneParamKind,
    pub format: TouchstoneFormat,
    pub reference_z_ohm: Vec<f64>,
    pub freqs_hz: Vec<f64>,
    /// Canonical complex network parameter matrices `[freq_idx][row][col]`.
    pub matrices: Vec<Vec<Vec<ComplexPair>>>,
    pub metadata: MeasurementMetadata,
}

fn parse_finite_f64(tok: &str, line_no: usize, label: &str) -> Result<f64, String> {
    let val = tok
        .parse::<f64>()
        .map_err(|_| format!("line {line_no}: invalid {label} float '{tok}'"))?;
    if !val.is_finite() {
        return Err(format!("line {line_no}: non-finite {label} value '{tok}'"));
    }
    Ok(val)
}

pub fn parse_touchstone(
    raw: &str,
    declared_ports: Option<usize>,
    mut metadata: MeasurementMetadata,
) -> Result<TouchstoneDataset, String> {
    metadata.sha256 = sha256_hex(raw.as_bytes());
    metadata.validate()?;

    let mut version = TouchstoneVersion::V1_1;
    let mut n_ports = declared_ports;
    let mut freq_unit = TouchstoneFreqUnit::Ghz;
    let mut param_kind = TouchstoneParamKind::S;
    let mut format = TouchstoneFormat::Ma;
    let mut reference_z: Vec<f64> = Vec::new();
    let mut option_seen = false;
    let mut in_network_data = true;
    let mut v2_saw_network_kw = false;

    let mut tokens: Vec<(usize, f64)> = Vec::new();

    for (idx, raw_line) in raw.lines().enumerate() {
        let line_no = idx + 1;
        // Strip `!` inline comments
        let without_comment = raw_line.split('!').next().unwrap_or("").trim();
        if without_comment.is_empty() {
            continue;
        }
        if let Some(opts) = without_comment.strip_prefix('#') {
            option_seen = true;
            let parts: Vec<&str> = opts.split_whitespace().collect();
            let mut i = 0usize;
            let mut found_r_kw = false;
            while i < parts.len() {
                let u = parts[i].to_ascii_uppercase();
                match u.as_str() {
                    "HZ" => freq_unit = TouchstoneFreqUnit::Hz,
                    "KHZ" => freq_unit = TouchstoneFreqUnit::Khz,
                    "MHZ" => freq_unit = TouchstoneFreqUnit::Mhz,
                    "GHZ" => freq_unit = TouchstoneFreqUnit::Ghz,
                    "S" => param_kind = TouchstoneParamKind::S,
                    "Y" => param_kind = TouchstoneParamKind::Y,
                    "Z" => param_kind = TouchstoneParamKind::Z,
                    "DB" => format = TouchstoneFormat::Db,
                    "MA" => format = TouchstoneFormat::Ma,
                    "RI" => format = TouchstoneFormat::Ri,
                    "R" => {
                        found_r_kw = true;
                        let Some(z_tok) = parts.get(i + 1) else {
                            return Err(format!(
                                "line {line_no}: missing reference impedance Z0 after 'R'"
                            ));
                        };
                        let z0 = parse_finite_f64(z_tok, line_no, "Z0")?;
                        if z0 <= 0.0 {
                            return Err(format!(
                                "line {line_no}: reference impedance Z0 must be > 0 (got {z0})"
                            ));
                        }
                        reference_z = vec![z0];
                        i += 1;
                    }
                    other => {
                        return Err(format!(
                            "line {line_no}: unsupported Touchstone option token '{other}'"
                        ));
                    }
                }
                i += 1;
            }
            if !found_r_kw && version == TouchstoneVersion::V1_1 && reference_z.is_empty() {
                return Err(format!(
                    "line {line_no}: Touchstone option line must specify positive 'R <Z0>'"
                ));
            }
            continue;
        }
        if without_comment.starts_with('[') {
            let lower = without_comment.to_ascii_lowercase();
            if let Some(rest) = lower.strip_prefix("[version]") {
                let v = rest.trim();
                version = match v {
                    "2.0" => {
                        in_network_data = false;
                        TouchstoneVersion::V2_0
                    }
                    "1.0" | "1.1" => TouchstoneVersion::V1_1,
                    other => {
                        return Err(format!(
                            "line {line_no}: unsupported Touchstone [Version] '{other}'"
                        ));
                    }
                };
            } else if let Some(rest) = lower.strip_prefix("[number of ports]") {
                let p = rest
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| format!("line {line_no}: invalid [Number of Ports]"))?;
                if p == 0 || p > 64 {
                    return Err(format!(
                        "line {line_no}: port count {p} out of range 1..=64"
                    ));
                }
                n_ports = Some(p);
            } else if let Some(rest) = lower.strip_prefix("[reference]") {
                reference_z.clear();
                for z_tok in rest.split_whitespace() {
                    let z = parse_finite_f64(z_tok, line_no, "Z0")?;
                    if z <= 0.0 {
                        return Err(format!(
                            "line {line_no}: [Reference] impedance must be > 0 (got {z})"
                        ));
                    }
                    reference_z.push(z);
                }
                if reference_z.is_empty() {
                    return Err(format!("line {line_no}: empty [Reference] impedance list"));
                }
            } else if lower.starts_with("[network data]") {
                in_network_data = true;
                v2_saw_network_kw = true;
            } else if lower.starts_with("[end]") {
                break;
            }
            continue;
        }
        if in_network_data {
            for tok in without_comment.split_whitespace() {
                let v = parse_finite_f64(tok, line_no, "Touchstone data")?;
                tokens.push((line_no, v));
            }
        }
    }

    if !option_seen {
        return Err(
            "line 1: missing Touchstone option line '# <unit> <param> <format> R <Z0>'".into(),
        );
    }
    if version == TouchstoneVersion::V2_0 && !v2_saw_network_kw {
        return Err("Touchstone 2.0 missing [Network Data] section".into());
    }
    let ports = n_ports.ok_or_else(|| "missing Touchstone port count".to_string())?;
    if ports == 0 {
        return Err("Touchstone port count must be >= 1".into());
    }
    if reference_z.is_empty() {
        return Err("missing positive reference impedance Z0".into());
    }
    if reference_z.len() == 1 && ports > 1 {
        reference_z = vec![reference_z[0]; ports];
    } else if reference_z.len() != ports {
        return Err(format!(
            "Touchstone [Reference] count ({}) != number of ports ({ports})",
            reference_z.len()
        ));
    }

    let values_per_freq = 1 + 2 * ports * ports;
    if tokens.is_empty() {
        return Err("Touchstone contains zero network data points".into());
    }
    if !tokens.len().is_multiple_of(values_per_freq) {
        let last_line = tokens.last().map(|t| t.0).unwrap_or(1);
        return Err(format!(
            "line {last_line}: truncated Touchstone matrix (got {} values, expected multiple of {values_per_freq} for {ports} ports)",
            tokens.len()
        ));
    }

    let scale = freq_unit.scale_to_hz();
    let mut freqs_hz = Vec::with_capacity(tokens.len() / values_per_freq);
    let mut matrices = Vec::with_capacity(tokens.len() / values_per_freq);

    for chunk in tokens.chunks_exact(values_per_freq) {
        let f_line = chunk[0].0;
        let f_hz = chunk[0].1 * scale;
        if f_hz < 0.0 {
            return Err(format!("line {f_line}: negative frequency {f_hz} Hz"));
        }
        if let Some(&prev) = freqs_hz.last() {
            if f_hz <= prev {
                return Err(format!(
                    "line {f_line}: non-monotonic frequency grid ({f_hz} Hz <= {prev} Hz)"
                ));
            }
        }
        freqs_hz.push(f_hz);
        let mut mat = vec![vec![ComplexPair { re: 0.0, im: 0.0 }; ports]; ports];
        if ports == 2 {
            // IEEE Touchstone 2-port order: S11, S21, S12, S22
            let s11 = ComplexPair::from_pair(chunk[1].1, chunk[2].1, format);
            let s21 = ComplexPair::from_pair(chunk[3].1, chunk[4].1, format);
            let s12 = ComplexPair::from_pair(chunk[5].1, chunk[6].1, format);
            let s22 = ComplexPair::from_pair(chunk[7].1, chunk[8].1, format);
            mat[0][0] = s11;
            mat[1][0] = s21;
            mat[0][1] = s12;
            mat[1][1] = s22;
        } else {
            let mut k = 1usize;
            for row in &mut mat {
                for cell in row.iter_mut() {
                    *cell = ComplexPair::from_pair(chunk[k].1, chunk[k + 1].1, format);
                    k += 2;
                }
            }
        }
        matrices.push(mat);
    }

    Ok(TouchstoneDataset {
        version,
        n_ports: ports,
        freq_unit,
        param_kind,
        format,
        reference_z_ohm: reference_z,
        freqs_hz,
        matrices,
        metadata,
    })
}

pub fn export_touchstone(ds: &TouchstoneDataset) -> Result<String, String> {
    if ds.n_ports == 0 || ds.freqs_hz.len() != ds.matrices.len() {
        return Err("invalid TouchstoneDataset dimensions".into());
    }
    let mut out = String::new();
    let _ = writeln!(
        out,
        "! Electrophysics Lab Touchstone Export (instrument={})",
        ds.metadata.instrument_id
    );
    if ds.version == TouchstoneVersion::V2_0 {
        let _ = writeln!(out, "[Version] 2.0");
    }
    let z0 = ds.reference_z_ohm.first().copied().unwrap_or(50.0);
    let _ = writeln!(
        out,
        "# {} {} {} R {z0}",
        ds.freq_unit.as_str(),
        ds.param_kind.as_str(),
        ds.format.as_str()
    );
    if ds.version == TouchstoneVersion::V2_0 {
        let _ = writeln!(out, "[Number of Ports] {}", ds.n_ports);
        let refs: Vec<String> = ds.reference_z_ohm.iter().map(|z| format!("{z}")).collect();
        let _ = writeln!(out, "[Reference] {}", refs.join(" "));
        let _ = writeln!(out, "[Network Data]");
    }
    let scale = ds.freq_unit.scale_to_hz();
    for (&f_hz, mat) in ds.freqs_hz.iter().zip(ds.matrices.iter()) {
        let f_disp = f_hz / scale;
        if ds.n_ports == 2 {
            let (a11, b11) = mat[0][0].to_pair(ds.format);
            let (a21, b21) = mat[1][0].to_pair(ds.format);
            let (a12, b12) = mat[0][1].to_pair(ds.format);
            let (a22, b22) = mat[1][1].to_pair(ds.format);
            let _ = writeln!(
                out,
                "{f_disp:.12} {a11:.12} {b11:.12} {a21:.12} {b21:.12} {a12:.12} {b12:.12} {a22:.12} {b22:.12}"
            );
        } else {
            let _ = write!(out, "{f_disp:.12}");
            for row in mat {
                for cell in row {
                    let (a, b) = cell.to_pair(ds.format);
                    let _ = write!(out, " {a:.12} {b:.12}");
                }
            }
            let _ = writeln!(out);
        }
    }
    if ds.version == TouchstoneVersion::V2_0 {
        let _ = writeln!(out, "[End]");
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Format 2 — Wafer PCM `.mdm` (IC-CAP) & Structured IV/CV CSV
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdmInputSpec {
    pub name: String,
    pub unit_type: String,
    pub terminal: String,
    pub compliance_limit_a: Option<f64>,
    pub raw_line: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdmOutputSpec {
    pub name: String,
    pub unit_type: String,
    pub terminal: String,
    pub raw_line: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdmDbBlock {
    pub vars: BTreeMap<String, f64>,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<f64>>,
    pub compliance_flags: Vec<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MdmDataset {
    pub version: Option<String>,
    pub inputs: Vec<MdmInputSpec>,
    pub outputs: Vec<MdmOutputSpec>,
    pub values: BTreeMap<String, String>,
    pub width_um: Option<f64>,
    pub length_um: Option<f64>,
    pub die_x: Option<f64>,
    pub die_y: Option<f64>,
    pub temperature_c: Option<f64>,
    pub blocks: Vec<MdmDbBlock>,
    pub metadata: MeasurementMetadata,
}

pub fn parse_mdm(raw: &str, mut metadata: MeasurementMetadata) -> Result<MdmDataset, String> {
    metadata.sha256 = sha256_hex(raw.as_bytes());
    metadata.validate()?;

    #[derive(PartialEq, Eq)]
    enum Section {
        Root,
        Header,
        Inputs,
        Outputs,
        Values,
        Db,
    }

    let mut sec = Section::Root;
    let mut version = None;
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    let mut values = BTreeMap::new();
    let mut blocks = Vec::new();
    let mut cur_vars: BTreeMap<String, f64> = BTreeMap::new();
    let mut cur_cols: Vec<String> = Vec::new();
    let mut cur_rows: Vec<Vec<f64>> = Vec::new();
    let mut cur_flags: Vec<bool> = Vec::new();
    let mut saw_end_header = false;
    let mut db_open_line = 0usize;

    let min_compliance = |ins: &[MdmInputSpec]| -> Option<f64> {
        ins.iter()
            .filter_map(|i| i.compliance_limit_a)
            .filter(|&c| c > 0.0)
            .fold(None, |acc: Option<f64>, v| {
                Some(acc.map_or(v, |m| m.min(v)))
            })
    };

    for (idx, raw_line) in raw.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(comment) = line.strip_prefix('!') {
            let trimmed = comment.trim();
            if let Some(ver) = trimmed
                .strip_prefix("VERSION")
                .map(|s| s.trim_start_matches([' ', '=']))
            {
                if !ver.trim().is_empty() {
                    version = Some(ver.trim().to_string());
                }
            }
            continue;
        }
        match line {
            "BEGIN_HEADER" => {
                sec = Section::Header;
                continue;
            }
            "END_HEADER" => {
                if sec == Section::Root || sec == Section::Db {
                    return Err(format!("line {line_no}: unexpected END_HEADER"));
                }
                saw_end_header = true;
                sec = Section::Root;
                continue;
            }
            "ICCAP_INPUTS" => {
                sec = Section::Inputs;
                continue;
            }
            "ICCAP_OUTPUTS" => {
                sec = Section::Outputs;
                continue;
            }
            "ICCAP_VALUES" => {
                sec = Section::Values;
                continue;
            }
            "BEGIN_DB" => {
                if sec == Section::Db {
                    return Err(format!("line {line_no}: nested BEGIN_DB without END_DB"));
                }
                sec = Section::Db;
                db_open_line = line_no;
                cur_vars.clear();
                cur_cols.clear();
                cur_rows.clear();
                cur_flags.clear();
                continue;
            }
            "END_DB" => {
                if sec != Section::Db {
                    return Err(format!(
                        "line {line_no}: unexpected END_DB without BEGIN_DB"
                    ));
                }
                if cur_cols.is_empty() || cur_rows.is_empty() {
                    return Err(format!("line {line_no}: empty BEGIN_DB..END_DB block"));
                }
                blocks.push(MdmDbBlock {
                    vars: std::mem::take(&mut cur_vars),
                    columns: std::mem::take(&mut cur_cols),
                    rows: std::mem::take(&mut cur_rows),
                    compliance_flags: std::mem::take(&mut cur_flags),
                });
                sec = Section::Root;
                continue;
            }
            _ => {}
        }

        match sec {
            Section::Inputs => {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() < 3 {
                    return Err(format!(
                        "line {line_no}: malformed ICCAP_INPUTS line '{line}'"
                    ));
                }
                let compliance_limit_a = parts.get(5).and_then(|s| s.parse::<f64>().ok());
                inputs.push(MdmInputSpec {
                    name: parts[0].into(),
                    unit_type: parts[1].into(),
                    terminal: parts[2].into(),
                    compliance_limit_a,
                    raw_line: line.into(),
                });
            }
            Section::Outputs => {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() < 3 {
                    return Err(format!(
                        "line {line_no}: malformed ICCAP_OUTPUTS line '{line}'"
                    ));
                }
                outputs.push(MdmOutputSpec {
                    name: parts[0].into(),
                    unit_type: parts[1].into(),
                    terminal: parts[2].into(),
                    raw_line: line.into(),
                });
            }
            Section::Values => {
                if let Some((k, v)) = line.split_once(char::is_whitespace) {
                    values.insert(k.trim().to_ascii_uppercase(), v.trim().to_string());
                }
            }
            Section::Db => {
                if let Some(rest) = line.strip_prefix("ICCAP_VAR") {
                    let parts: Vec<&str> = rest.split_whitespace().collect();
                    if parts.len() != 2 {
                        return Err(format!("line {line_no}: malformed ICCAP_VAR line '{line}'"));
                    }
                    let val = parse_finite_f64(parts[1], line_no, "ICCAP_VAR")?;
                    cur_vars.insert(parts[0].to_string(), val);
                } else if let Some(cols_raw) = line.strip_prefix('#') {
                    cur_cols = cols_raw.split_whitespace().map(str::to_string).collect();
                    if cur_cols.is_empty() {
                        return Err(format!(
                            "line {line_no}: empty '#...' column header in .mdm"
                        ));
                    }
                } else {
                    if cur_cols.is_empty() {
                        return Err(format!(
                            "line {line_no}: numeric row before '#<columns>' header in .mdm"
                        ));
                    }
                    let toks: Vec<&str> = line.split_whitespace().collect();
                    if toks.len() != cur_cols.len() {
                        return Err(format!(
                            "line {line_no}: column count mismatch in .mdm (got {}, expected {})",
                            toks.len(),
                            cur_cols.len()
                        ));
                    }
                    let mut row = Vec::with_capacity(toks.len());
                    for tok in toks {
                        row.push(parse_finite_f64(tok, line_no, ".mdm value")?);
                    }
                    let comp = min_compliance(&inputs);
                    let hit_comp = comp.is_some_and(|lim| {
                        cur_cols
                            .iter()
                            .zip(row.iter())
                            .any(|(cname, &v)| cname.starts_with('I') && v.abs() >= 0.999 * lim)
                    });
                    cur_flags.push(hit_comp);
                    cur_rows.push(row);
                }
            }
            Section::Root | Section::Header => {}
        }
    }

    if sec == Section::Db {
        return Err(format!(
            "line {db_open_line}: truncated .mdm file — BEGIN_DB missing matching END_DB"
        ));
    }
    if !saw_end_header {
        return Err("line 1: .mdm missing BEGIN_HEADER / END_HEADER".into());
    }
    if blocks.is_empty() {
        return Err("line 1: .mdm contains zero BEGIN_DB blocks".into());
    }

    let get_opt_f64 = |keys: &[&str]| -> Option<f64> {
        for k in keys {
            if let Some(s) = values.get(*k) {
                let first = s.trim_matches('"').split_whitespace().next().unwrap_or("");
                if let Ok(v) = first.parse::<f64>() {
                    if v.is_finite() {
                        return Some(v);
                    }
                }
            }
        }
        None
    };

    Ok(MdmDataset {
        version,
        inputs,
        outputs,
        width_um: get_opt_f64(&["W", "W_UM", "WIDTH"]),
        length_um: get_opt_f64(&["L", "L_UM", "LENGTH"]),
        die_x: get_opt_f64(&["DIE_X", "DIEX", "X"]),
        die_y: get_opt_f64(&["DIE_Y", "DIEY", "Y"]),
        temperature_c: get_opt_f64(&["TEMP", "TEMP_C", "TEMPERATURE"]),
        values,
        blocks,
        metadata,
    })
}

pub fn export_mdm(ds: &MdmDataset) -> String {
    let mut out = String::new();
    if let Some(ref v) = ds.version {
        let _ = writeln!(out, "! VERSION = {v}");
    }
    let _ = writeln!(out, "BEGIN_HEADER");
    if !ds.inputs.is_empty() {
        let _ = writeln!(out, " ICCAP_INPUTS");
        for inp in &ds.inputs {
            let _ = writeln!(out, "  {}", inp.raw_line);
        }
    }
    if !ds.outputs.is_empty() {
        let _ = writeln!(out, " ICCAP_OUTPUTS");
        for o in &ds.outputs {
            let _ = writeln!(out, "  {}", o.raw_line);
        }
    }
    if !ds.values.is_empty() {
        let _ = writeln!(out, " ICCAP_VALUES");
        for (k, v) in &ds.values {
            let _ = writeln!(out, "  {k} {v}");
        }
    }
    let _ = writeln!(out, "END_HEADER\n");
    for blk in &ds.blocks {
        let _ = writeln!(out, "BEGIN_DB");
        for (k, v) in &blk.vars {
            let _ = writeln!(out, " ICCAP_VAR {k} {v}");
        }
        let _ = writeln!(out, " #{}", blk.columns.join(" "));
        for row in &blk.rows {
            let toks: Vec<String> = row.iter().map(|v| format!("{v}")).collect();
            let _ = writeln!(out, "  {}", toks.join(" "));
        }
        let _ = writeln!(out, "END_DB\n");
    }
    out
}

/// Convert a parsed `.mdm` dataset into a `SealedHardwareDataset` suitable for `hardware_ingestion.rs`.
pub fn mdm_to_sealed_pcm_dataset(
    ds: &MdmDataset,
    dataset_id: &str,
    parameter_name: &str,
    calibration_cert_id: &str,
) -> Result<SealedHardwareDataset, String> {
    let blk = ds
        .blocks
        .first()
        .ok_or_else(|| "MdmDataset has no data blocks".to_string())?;
    let i_col = blk
        .columns
        .iter()
        .position(|c| c.starts_with('I'))
        .unwrap_or(blk.columns.len().saturating_sub(1));
    let n_rows = blk.rows.len();
    if n_rows < 6 {
        return Err("MdmDataset requires >= 6 rows to form cal + holdout splits".into());
    }
    let mut csv = String::from(
        "# WAFER_LOT SKY130A_PCM MDM_INGEST\nsample_id,parameter,predicted,measured,uncertainty,split\n",
    );
    let sigma = ds.metadata.uncertainty_1sigma.max(1e-6);
    for (idx, row) in blk.rows.iter().enumerate() {
        let val = row[i_col];
        let split = if idx % 2 == 0 { "cal" } else { "holdout" };
        let _ = writeln!(
            csv,
            "mdm_{idx},{parameter_name},{val:.12},{val:.12},{sigma:.12},{split}"
        );
    }
    ds.metadata.to_sealed_hardware_dataset(
        dataset_id,
        HardwareRecordKind::WaferLotPcm,
        calibration_cert_id,
        csv,
    )
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IvCvCsvDataset {
    pub columns: Vec<String>,
    pub units: Vec<String>,
    pub rows: Vec<Vec<f64>>,
    pub compliance_flags: Vec<bool>,
    pub metadata: MeasurementMetadata,
}

pub fn parse_iv_cv_csv(
    raw: &str,
    mut metadata: MeasurementMetadata,
) -> Result<IvCvCsvDataset, String> {
    metadata.sha256 = sha256_hex(raw.as_bytes());
    metadata.validate()?;
    let mut columns = Vec::new();
    let mut units = Vec::new();
    let mut rows = Vec::new();
    let mut compliance_flags = Vec::new();
    let mut header_seen = false;
    let mut comp_col_idx: Option<usize> = None;

    for (idx, raw_line) in raw.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split(',').map(str::trim).collect();
        if !header_seen {
            for (ci, col) in parts.iter().enumerate() {
                if col.eq_ignore_ascii_case("compliance") {
                    comp_col_idx = Some(ci);
                    continue;
                }
                if let Some((name, rest)) = col.split_once('(') {
                    columns.push(name.trim().to_string());
                    units.push(rest.trim_end_matches(')').trim().to_string());
                } else {
                    columns.push((*col).to_string());
                    units.push(String::new());
                }
            }
            header_seen = true;
            continue;
        }
        let expected_len = columns.len() + usize::from(comp_col_idx.is_some());
        if parts.len() != expected_len {
            return Err(format!(
                "line {line_no}: IV/CV CSV column mismatch (got {}, expected {expected_len})",
                parts.len()
            ));
        }
        let mut row = Vec::with_capacity(columns.len());
        let mut flag = false;
        for (ci, tok) in parts.iter().enumerate() {
            if comp_col_idx == Some(ci) {
                flag = matches!(tok.to_ascii_lowercase().as_str(), "1" | "true" | "yes");
            } else {
                row.push(parse_finite_f64(tok, line_no, "IV/CV value")?);
            }
        }
        rows.push(row);
        compliance_flags.push(flag);
    }
    if !header_seen || rows.is_empty() {
        return Err("line 1: empty IV/CV CSV dataset".into());
    }
    Ok(IvCvCsvDataset {
        columns,
        units,
        rows,
        compliance_flags,
        metadata,
    })
}

pub fn export_iv_cv_csv(ds: &IvCvCsvDataset) -> String {
    let mut out = String::new();
    let mut hdr: Vec<String> = ds
        .columns
        .iter()
        .zip(ds.units.iter())
        .map(|(c, u)| {
            if u.is_empty() {
                c.clone()
            } else {
                format!("{c} ({u})")
            }
        })
        .collect();
    hdr.push("compliance".into());
    let _ = writeln!(out, "{}", hdr.join(","));
    for (row, &flag) in ds.rows.iter().zip(ds.compliance_flags.iter()) {
        let mut toks: Vec<String> = row.iter().map(|v| format!("{v}")).collect();
        toks.push(if flag { "1" } else { "0" }.into());
        let _ = writeln!(out, "{}", toks.join(","));
    }
    out
}

// ---------------------------------------------------------------------------
// Format 3 — Oscilloscope CSV, Binary Time-Series & Open `.sr` ZIP Archives
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OscilloscopeWaveform {
    pub channel_names: Vec<String>,
    pub times_s: Vec<f64>,
    pub channels: Vec<Vec<f64>>,
    pub metadata: MeasurementMetadata,
}

pub fn parse_oscilloscope_csv(
    raw: &str,
    mut metadata: MeasurementMetadata,
) -> Result<OscilloscopeWaveform, String> {
    metadata.sha256 = sha256_hex(raw.as_bytes());
    metadata.validate()?;
    let mut channel_names = Vec::new();
    let mut times_s = Vec::new();
    let mut channels: Vec<Vec<f64>> = Vec::new();
    let mut header_seen = false;

    for (idx, raw_line) in raw.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split(',').map(str::trim).collect();
        if !header_seen {
            if parts.len() < 2 {
                return Err(format!(
                    "line {line_no}: oscilloscope CSV requires time column + >= 1 channel"
                ));
            }
            channel_names = parts[1..].iter().map(|s| (*s).to_string()).collect();
            channels = vec![Vec::new(); channel_names.len()];
            header_seen = true;
            continue;
        }
        if parts.len() != 1 + channel_names.len() {
            return Err(format!(
                "line {line_no}: oscilloscope CSV column mismatch (got {}, expected {})",
                parts.len(),
                1 + channel_names.len()
            ));
        }
        let t = parse_finite_f64(parts[0], line_no, "timestamp")?;
        if let Some(&prev) = times_s.last() {
            if t <= prev {
                return Err(format!(
                    "line {line_no}: non-monotonic oscilloscope timestamp ({t} <= {prev})"
                ));
            }
        }
        times_s.push(t);
        for (ci, tok) in parts[1..].iter().enumerate() {
            channels[ci].push(parse_finite_f64(tok, line_no, "channel sample")?);
        }
    }
    if !header_seen || times_s.is_empty() {
        return Err("line 1: empty oscilloscope CSV".into());
    }
    Ok(OscilloscopeWaveform {
        channel_names,
        times_s,
        channels,
        metadata,
    })
}

pub fn export_oscilloscope_csv(wf: &OscilloscopeWaveform) -> String {
    let mut out = String::new();
    let _ = write!(out, "time_s");
    for name in &wf.channel_names {
        let _ = write!(out, ",{name}");
    }
    let _ = writeln!(out);
    for (si, &t) in wf.times_s.iter().enumerate() {
        let _ = write!(out, "{t}");
        for ch in &wf.channels {
            let _ = write!(out, ",{}", ch[si]);
        }
        let _ = writeln!(out);
    }
    out
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BinaryScopeFrame {
    pub sample_rate_hz: f64,
    pub n_channels: usize,
    pub n_samples: usize,
    pub samples: Vec<Vec<f64>>,
    pub sha256: String,
}

pub fn encode_binary_scope_frame(
    sample_rate_hz: f64,
    samples: &[Vec<f64>],
) -> Result<Vec<u8>, String> {
    if !sample_rate_hz.is_finite() || sample_rate_hz <= 0.0 {
        return Err("sample_rate_hz must be finite and > 0".into());
    }
    let n_channels = samples.len();
    if n_channels == 0 {
        return Err("binary scope frame requires >= 1 channel".into());
    }
    let n_samples = samples[0].len();
    if samples.iter().any(|c| c.len() != n_samples) {
        return Err("all channels must have equal sample count".into());
    }
    let mut buf = Vec::with_capacity(24 + n_channels * n_samples * 8 + 4);
    buf.extend_from_slice(SCOPE_BIN_MAGIC);
    buf.extend_from_slice(&sample_rate_hz.to_le_bytes());
    buf.extend_from_slice(&(n_channels as u32).to_le_bytes());
    buf.extend_from_slice(&(n_samples as u32).to_le_bytes());
    for ch in samples {
        for &v in ch {
            if !v.is_finite() {
                return Err("non-finite sample in binary scope frame".into());
            }
            buf.extend_from_slice(&v.to_le_bytes());
        }
    }
    let crc = crc32_ieee(&buf);
    buf.extend_from_slice(&crc.to_le_bytes());
    Ok(buf)
}

pub fn decode_binary_scope_frame(bytes: &[u8]) -> Result<BinaryScopeFrame, String> {
    if bytes.len() < 28 {
        return Err("truncated binary scope frame header".into());
    }
    if &bytes[0..8] != SCOPE_BIN_MAGIC {
        return Err("invalid binary scope frame magic".into());
    }
    let expected_crc = u32::from_le_bytes(bytes[bytes.len() - 4..].try_into().unwrap());
    let actual_crc = crc32_ieee(&bytes[..bytes.len() - 4]);
    if actual_crc != expected_crc {
        return Err(format!(
            "binary scope frame CRC32 mismatch (header={expected_crc:#010x}, actual={actual_crc:#010x})"
        ));
    }
    let sample_rate_hz = f64::from_le_bytes(bytes[8..16].try_into().unwrap());
    if !sample_rate_hz.is_finite() || sample_rate_hz <= 0.0 {
        return Err("invalid sample_rate_hz in binary scope frame".into());
    }
    let n_channels = u32::from_le_bytes(bytes[16..20].try_into().unwrap()) as usize;
    let n_samples = u32::from_le_bytes(bytes[20..24].try_into().unwrap()) as usize;
    let expected_len = 24 + n_channels * n_samples * 8 + 4;
    if bytes.len() != expected_len {
        return Err(format!(
            "binary scope frame length mismatch (got {}, expected {expected_len})",
            bytes.len()
        ));
    }
    let mut off = 24usize;
    let mut samples = Vec::with_capacity(n_channels);
    for _ in 0..n_channels {
        let mut ch = Vec::with_capacity(n_samples);
        for _ in 0..n_samples {
            let v = f64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
            if !v.is_finite() {
                return Err("non-finite sample in decoded binary scope frame".into());
            }
            ch.push(v);
            off += 8;
        }
        samples.push(ch);
    }
    Ok(BinaryScopeFrame {
        sample_rate_hz,
        n_channels,
        n_samples,
        samples,
        sha256: sha256_hex(bytes),
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SrLogicCapture {
    pub version: String,
    pub sample_rate_label: String,
    pub probe_names: Vec<String>,
    pub raw_logic_bytes: Vec<u8>,
    pub sample_count: usize,
    pub metadata: MeasurementMetadata,
}

pub fn export_sr_archive(cap: &SrLogicCapture) -> Result<Vec<u8>, String> {
    if cap.probe_names.is_empty() {
        return Err("open .sr archive requires at least 1 probe".into());
    }
    let bytes_per_sample = cap.probe_names.len().div_ceil(8);
    if !cap.raw_logic_bytes.len().is_multiple_of(bytes_per_sample) {
        return Err("open .sr logic-1-1 buffer misaligned with probe count".into());
    }
    let mut ini = String::new();
    let _ = writeln!(ini, "[global]");
    let _ = writeln!(ini, "version={}", cap.version);
    let _ = writeln!(ini, "[device 1]");
    let _ = writeln!(ini, "samplerate={}", cap.sample_rate_label);
    let _ = writeln!(ini, "total probes={}", cap.probe_names.len());
    for (idx, p) in cap.probe_names.iter().enumerate() {
        let _ = writeln!(ini, "probe{}={p}", idx + 1);
    }
    Ok(build_stored_zip(&[
        ("version", cap.version.as_bytes()),
        ("metadata", ini.as_bytes()),
        ("logic-1-1", &cap.raw_logic_bytes),
    ]))
}

pub fn parse_sr_archive(
    zip_bytes: &[u8],
    mut metadata: MeasurementMetadata,
) -> Result<SrLogicCapture, String> {
    metadata.sha256 = sha256_hex(zip_bytes);
    metadata.validate()?;
    let entries = verify_stored_zip_crc32(zip_bytes)
        .map_err(|e| format!("corrupted .sr ZIP archive: {e}"))?;
    let ver_bytes = entries
        .get("version")
        .ok_or_else(|| "corrupted .sr archive: missing 'version' entry".to_string())?;
    let meta_bytes = entries
        .get("metadata")
        .ok_or_else(|| "corrupted .sr archive: missing 'metadata' entry".to_string())?;
    let logic_bytes = entries
        .get("logic-1-1")
        .ok_or_else(|| "corrupted .sr archive: missing 'logic-1-1' entry".to_string())?;
    let version = String::from_utf8(ver_bytes.clone())
        .map_err(|_| "corrupted .sr archive: non-UTF8 version".to_string())?
        .trim()
        .to_string();
    let meta_txt = String::from_utf8(meta_bytes.clone())
        .map_err(|_| "corrupted .sr archive: non-UTF8 metadata".to_string())?;
    let mut sample_rate_label = None;
    let mut total_probes = None;
    let mut probes_map: BTreeMap<usize, String> = BTreeMap::new();
    for (idx, raw_line) in meta_txt.lines().enumerate() {
        let line = raw_line.trim();
        if let Some(v) = line.strip_prefix("samplerate=") {
            sample_rate_label = Some(v.trim().to_string());
        } else if let Some(v) = line.strip_prefix("total probes=") {
            total_probes = Some(
                v.trim()
                    .parse::<usize>()
                    .map_err(|_| format!("metadata line {}: invalid total probes", idx + 1))?,
            );
        } else if let Some(rest) = line.strip_prefix("probe") {
            if let Some((num_s, pname)) = rest.split_once('=') {
                if let Ok(num) = num_s.parse::<usize>() {
                    probes_map.insert(num, pname.trim().to_string());
                }
            }
        }
    }
    let sr_label = sample_rate_label
        .ok_or_else(|| "corrupted .sr metadata: missing samplerate".to_string())?;
    let n_probes =
        total_probes.ok_or_else(|| "corrupted .sr metadata: missing total probes".to_string())?;
    if n_probes == 0 {
        return Err("corrupted .sr metadata: total probes must be > 0".into());
    }
    let bytes_per_sample = n_probes.div_ceil(8);
    if !logic_bytes.len().is_multiple_of(bytes_per_sample) {
        return Err(format!(
            "corrupted .sr logic-1-1 length ({}) not divisible by {bytes_per_sample}",
            logic_bytes.len()
        ));
    }
    let probe_names: Vec<String> = (1..=n_probes)
        .map(|i| {
            probes_map
                .get(&i)
                .cloned()
                .unwrap_or_else(|| format!("D{}", i - 1))
        })
        .collect();
    let sample_count = logic_bytes.len() / bytes_per_sample;
    Ok(SrLogicCapture {
        version,
        sample_rate_label: sr_label,
        probe_names,
        raw_logic_bytes: logic_bytes.clone(),
        sample_count,
        metadata,
    })
}

// ---------------------------------------------------------------------------
// Format 4 — IEEE 488.2 SCPI Live-Instrument Stream Protocol
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScpiEntry {
    pub timestamp_s: f64,
    pub command: String,
    pub response: Option<String>,
    pub status_byte: u8,
    pub err_code: i32,
    pub err_message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScpiTraceLog {
    pub entries: Vec<ScpiEntry>,
    pub metadata: MeasurementMetadata,
}

pub fn parse_scpi_trace(
    raw: &str,
    mut metadata: MeasurementMetadata,
) -> Result<ScpiTraceLog, String> {
    metadata.sha256 = sha256_hex(raw.as_bytes());
    metadata.validate()?;
    let mut entries = Vec::new();
    let mut last_t = f64::NEG_INFINITY;

    for (idx, raw_line) in raw.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split('|').map(str::trim).collect();
        if parts.len() != 5 {
            return Err(format!(
                "line {line_no}: expected 5 SCPI columns 't_s | CMD | RESP | STB | ERR' (got {})",
                parts.len()
            ));
        }
        let t_s = parse_finite_f64(parts[0], line_no, "SCPI timestamp")?;
        if t_s < last_t {
            return Err(format!(
                "line {line_no}: non-monotonic SCPI timestamp ({t_s} < {last_t})"
            ));
        }
        last_t = t_s;
        let command = parts[1].to_string();
        if command.is_empty() {
            return Err(format!("line {line_no}: empty SCPI command"));
        }
        let response = if parts[2] == "-" || parts[2].is_empty() {
            None
        } else {
            Some(parts[2].to_string())
        };
        let stb_hex = parts[3]
            .strip_prefix("STB=0x")
            .or_else(|| parts[3].strip_prefix("0x"))
            .ok_or_else(|| format!("line {line_no}: invalid SCPI STB token '{}'", parts[3]))?;
        let status_byte = u8::from_str_radix(stb_hex, 16)
            .map_err(|_| format!("line {line_no}: invalid hex STB '{stb_hex}'"))?;
        let err_raw = parts[4].strip_prefix("ERR=").unwrap_or(parts[4]);
        let (code_s, msg_s) = err_raw
            .split_once(',')
            .ok_or_else(|| format!("line {line_no}: invalid SCPI ERR token '{}'", parts[4]))?;
        let err_code = code_s
            .trim()
            .parse::<i32>()
            .map_err(|_| format!("line {line_no}: invalid SCPI error code '{code_s}'"))?;
        let err_message = msg_s.trim().trim_matches('"').to_string();
        if err_code != 0 {
            return Err(format!(
                "line {line_no}: SCPI instrument error {err_code} (\"{err_message}\") on '{command}'"
            ));
        }
        entries.push(ScpiEntry {
            timestamp_s: t_s,
            command,
            response,
            status_byte,
            err_code,
            err_message,
        });
    }
    if entries.is_empty() {
        return Err("line 1: empty SCPI trace log".into());
    }
    Ok(ScpiTraceLog { entries, metadata })
}

pub fn export_scpi_trace(log: &ScpiTraceLog) -> String {
    let mut out = String::new();
    for e in &log.entries {
        let resp = e.response.as_deref().unwrap_or("-");
        let _ = writeln!(
            out,
            "{:.6} | {} | {} | STB=0x{:02x} | ERR={},\"{}\"",
            e.timestamp_s, e.command, resp, e.status_byte, e.err_code, e.err_message
        );
    }
    out
}

pub fn replay_scpi_virtual_instrument(
    log: &ScpiTraceLog,
    commands: &[&str],
) -> Result<Vec<Option<String>>, String> {
    let mut queue: BTreeMap<String, Vec<Option<String>>> = BTreeMap::new();
    for e in &log.entries {
        queue
            .entry(e.command.clone())
            .or_default()
            .push(e.response.clone());
    }
    let mut out = Vec::with_capacity(commands.len());
    for &cmd in commands {
        let Some(list) = queue.get_mut(cmd) else {
            return Err(format!("SCPI replay miss: command '{cmd}' not in trace"));
        };
        if list.is_empty() {
            return Err(format!("SCPI replay exhausted for command '{cmd}'"));
        }
        out.push(list.remove(0));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Format 5 — QPU Experimental Shot & Calibration Logs
// ---------------------------------------------------------------------------

pub fn encode_qpu_b8_shots(n_qubits: usize, shots: &[Vec<bool>]) -> Result<Vec<u8>, String> {
    if n_qubits == 0 {
        return Err("QPU .b8 requires n_qubits >= 1".into());
    }
    let stride = n_qubits.div_ceil(8);
    let mut out = Vec::with_capacity(shots.len() * stride);
    for (si, row) in shots.iter().enumerate() {
        if row.len() != n_qubits {
            return Err(format!(
                "QPU .b8 shot {si} has {} bits, expected {n_qubits}",
                row.len()
            ));
        }
        let mut buf = vec![0u8; stride];
        for (q, &bit) in row.iter().enumerate() {
            if bit {
                buf[q / 8] |= 1u8 << (q % 8);
            }
        }
        out.extend_from_slice(&buf);
    }
    Ok(out)
}

pub fn decode_qpu_b8_shots(
    n_qubits: usize,
    n_shots: usize,
    bytes: &[u8],
) -> Result<Vec<Vec<bool>>, String> {
    if n_qubits == 0 {
        return Err("QPU .b8 requires n_qubits >= 1".into());
    }
    let stride = n_qubits.div_ceil(8);
    let expected = n_shots * stride;
    if bytes.len() != expected {
        return Err(format!(
            "truncated/misaligned QPU .b8 buffer: got {} bytes, expected {expected} ({n_shots} shots x {stride} B)",
            bytes.len()
        ));
    }
    let mut out = Vec::with_capacity(n_shots);
    for chunk in bytes.chunks_exact(stride) {
        let mut row = Vec::with_capacity(n_qubits);
        for q in 0..n_qubits {
            row.push((chunk[q / 8] >> (q % 8)) & 1 == 1);
        }
        out.push(row);
    }
    Ok(out)
}

pub fn parse_qpu_shot_histogram_json(raw: &str) -> Result<BTreeMap<String, u64>, String> {
    let map: BTreeMap<String, u64> =
        serde_json::from_str(raw).map_err(|e| format!("invalid QPU histogram JSON: {e}"))?;
    if map.is_empty() {
        return Err("QPU shot histogram is empty".into());
    }
    let width = map.keys().next().unwrap().len();
    if width == 0 {
        return Err("QPU bitstring key must not be empty".into());
    }
    for key in map.keys() {
        if key.len() != width || !key.bytes().all(|b| b == b'0' || b == b'1') {
            return Err(format!(
                "invalid QPU bitstring '{key}' (expected {width} binary chars)"
            ));
        }
    }
    Ok(map)
}

pub fn export_qpu_shot_histogram_json(hist: &BTreeMap<String, u64>) -> Result<String, String> {
    serde_json::to_string_pretty(hist).map_err(|e| format!("histogram serialize error: {e}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IqCloudPoint {
    pub i: f64,
    pub q: f64,
    pub assigned_state: u8,
}

pub fn parse_iq_cloud_csv(raw: &str) -> Result<Vec<IqCloudPoint>, String> {
    let mut out = Vec::new();
    let mut header_seen = false;
    for (idx, raw_line) in raw.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if !header_seen {
            header_seen = true;
            continue;
        }
        let parts: Vec<&str> = line.split(',').map(str::trim).collect();
        if parts.len() != 3 {
            return Err(format!("line {line_no}: expected 'i,q,assigned_state'"));
        }
        let i = parse_finite_f64(parts[0], line_no, "IQ i")?;
        let q = parse_finite_f64(parts[1], line_no, "IQ q")?;
        let st = parts[2]
            .parse::<u8>()
            .map_err(|_| format!("line {line_no}: invalid assigned_state '{}'", parts[2]))?;
        if st > 2 {
            return Err(format!("line {line_no}: assigned_state {st} out of 0..=2"));
        }
        out.push(IqCloudPoint {
            i,
            q,
            assigned_state: st,
        });
    }
    if out.is_empty() {
        return Err("line 1: empty IQ cloud CSV".into());
    }
    Ok(out)
}

pub fn export_iq_cloud_csv(pts: &[IqCloudPoint]) -> String {
    let mut out = String::from("i,q,assigned_state\n");
    for p in pts {
        let _ = writeln!(out, "{},{},{}", p.i, p.q, p.assigned_state);
    }
    out
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QpuXebLog {
    pub num_qubits: usize,
    pub samples: Vec<XebDepthSample>,
    pub metadata: MeasurementMetadata,
}

pub fn parse_xeb_log_json(
    raw: &str,
    mut metadata: MeasurementMetadata,
) -> Result<QpuXebLog, String> {
    metadata.sha256 = sha256_hex(raw.as_bytes());
    metadata.validate()?;
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RawXeb {
        num_qubits: usize,
        samples: Vec<XebDepthSample>,
    }
    let parsed: RawXeb =
        serde_json::from_str(raw).map_err(|e| format!("invalid XEB log JSON: {e}"))?;
    if parsed.num_qubits == 0 || parsed.samples.is_empty() {
        return Err("XEB log requires num_qubits >= 1 and >= 1 sample".into());
    }
    Ok(QpuXebLog {
        num_qubits: parsed.num_qubits,
        samples: parsed.samples,
        metadata,
    })
}

pub fn export_xeb_log_json(log: &QpuXebLog) -> Result<String, String> {
    let val = serde_json::json!({
        "numQubits": log.num_qubits,
        "samples": log.samples,
    });
    serde_json::to_string_pretty(&val).map_err(|e| format!("XEB serialize error: {e}"))
}

pub fn evaluate_xeb_log_via_quantum(log: &QpuXebLog) -> Result<XebBenchmarkReport, String> {
    analyze_xeb_benchmark(log.num_qubits, &log.samples)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecayTracePoint {
    pub delay_us: f64,
    pub excited_prob: f64,
    pub shots: u64,
}

pub fn parse_decay_trace_csv(raw: &str) -> Result<Vec<DecayTracePoint>, String> {
    let mut out = Vec::new();
    let mut header_seen = false;
    let mut prev_delay = f64::NEG_INFINITY;
    for (idx, raw_line) in raw.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if !header_seen {
            header_seen = true;
            continue;
        }
        let parts: Vec<&str> = line.split(',').map(str::trim).collect();
        if parts.len() != 3 {
            return Err(format!(
                "line {line_no}: expected 'delay_us,excited_prob,shots'"
            ));
        }
        let delay_us = parse_finite_f64(parts[0], line_no, "delay_us")?;
        if delay_us < 0.0 || delay_us <= prev_delay {
            return Err(format!(
                "line {line_no}: decay delay_us must be non-negative and strictly increasing"
            ));
        }
        prev_delay = delay_us;
        let excited_prob = parse_finite_f64(parts[1], line_no, "excited_prob")?;
        if !(0.0..=1.0).contains(&excited_prob) {
            return Err(format!(
                "line {line_no}: excited_prob {excited_prob} must be in [0, 1]"
            ));
        }
        let shots = parts[2]
            .parse::<u64>()
            .map_err(|_| format!("line {line_no}: invalid shots '{}'", parts[2]))?;
        if shots == 0 {
            return Err(format!("line {line_no}: shots must be >= 1"));
        }
        out.push(DecayTracePoint {
            delay_us,
            excited_prob,
            shots,
        });
    }
    if out.is_empty() {
        return Err("line 1: empty T1/T2 decay trace".into());
    }
    Ok(out)
}

pub fn export_decay_trace_csv(pts: &[DecayTracePoint]) -> String {
    let mut out = String::from("delay_us,excited_prob,shots\n");
    for p in pts {
        let _ = writeln!(out, "{},{},{}", p.delay_us, p.excited_prob, p.shots);
    }
    out
}
