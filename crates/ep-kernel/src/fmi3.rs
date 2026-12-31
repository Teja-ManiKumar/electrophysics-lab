//! TODO V3-087 — Full FMI 3.0 XML Schema, Strict State Machine (ModelExchange + CoSimulation),
//! Clocks/Events, Directional Derivatives, SHA-256 Sealed Bundle Manifest, and Coupled Multi-FMU
//! Master (Jacobi, Gauss–Seidel, and Jacobian-Assisted Implicit Waveform Relaxation with
//! `get_fmu_state` / `set_fmu_state` rollback & adaptive step-size rejection).
//!
//! Zero unsafe code, deterministic (`BTreeMap`/`BTreeSet`), wasm32-compatible.

use crate::fmi_cosim::FmiDefaultExperiment;
use ep_circuit::dae_runtime::{solve_stiff_dae_adaptive, DaeRuntimeConfig, StiffDaeMethod};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;

pub const FMI_VERSION_3_0: &str = "3.0";
pub const FMI3_MANIFEST_VERSION: &str = "ep-kernel/fmi3-bundle/1";

// ---------------------------------------------------------------------------
// 1. FMI 3.0 ModelDescription Schema Types & XML Serialization / Parsing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Fmi3Causality {
    Parameter,
    CalculatedParameter,
    Input,
    Output,
    Local,
    Independent,
    StructuralParameter,
}

impl Fmi3Causality {
    pub fn as_xml_str(self) -> &'static str {
        match self {
            Self::Parameter => "parameter",
            Self::CalculatedParameter => "calculatedParameter",
            Self::Input => "input",
            Self::Output => "output",
            Self::Local => "local",
            Self::Independent => "independent",
            Self::StructuralParameter => "structuralParameter",
        }
    }

    pub fn from_xml_str(s: &str) -> Result<Self, String> {
        match s {
            "parameter" => Ok(Self::Parameter),
            "calculatedParameter" => Ok(Self::CalculatedParameter),
            "input" => Ok(Self::Input),
            "output" => Ok(Self::Output),
            "local" => Ok(Self::Local),
            "independent" => Ok(Self::Independent),
            "structuralParameter" => Ok(Self::StructuralParameter),
            other => Err(format!("unsupported FMI 3.0 causality '{other}'")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Fmi3Variability {
    Constant,
    Fixed,
    Tunable,
    Discrete,
    Continuous,
}

impl Fmi3Variability {
    pub fn as_xml_str(self) -> &'static str {
        match self {
            Self::Constant => "constant",
            Self::Fixed => "fixed",
            Self::Tunable => "tunable",
            Self::Discrete => "discrete",
            Self::Continuous => "continuous",
        }
    }

    pub fn from_xml_str(s: &str) -> Result<Self, String> {
        match s {
            "constant" => Ok(Self::Constant),
            "fixed" => Ok(Self::Fixed),
            "tunable" => Ok(Self::Tunable),
            "discrete" => Ok(Self::Discrete),
            "continuous" => Ok(Self::Continuous),
            other => Err(format!("unsupported FMI 3.0 variability '{other}'")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Fmi3Initial {
    Exact,
    Approx,
    Calculated,
}

impl Fmi3Initial {
    pub fn as_xml_str(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Approx => "approx",
            Self::Calculated => "calculated",
        }
    }

    pub fn from_xml_str(s: &str) -> Result<Self, String> {
        match s {
            "exact" => Ok(Self::Exact),
            "approx" => Ok(Self::Approx),
            "calculated" => Ok(Self::Calculated),
            other => Err(format!("unsupported FMI 3.0 initial '{other}'")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Fmi3IntervalVariability {
    Constant,
    Fixed,
    Tunable,
    Changing,
    Countdown,
    Triggered,
}

impl Fmi3IntervalVariability {
    pub fn as_xml_str(self) -> &'static str {
        match self {
            Self::Constant => "constant",
            Self::Fixed => "fixed",
            Self::Tunable => "tunable",
            Self::Changing => "changing",
            Self::Countdown => "countdown",
            Self::Triggered => "triggered",
        }
    }

    pub fn from_xml_str(s: &str) -> Result<Self, String> {
        match s {
            "constant" => Ok(Self::Constant),
            "fixed" => Ok(Self::Fixed),
            "tunable" => Ok(Self::Tunable),
            "changing" => Ok(Self::Changing),
            "countdown" => Ok(Self::Countdown),
            "triggered" => Ok(Self::Triggered),
            other => Err(format!("unsupported FMI 3.0 intervalVariability '{other}'")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Fmi3VariableType {
    Float64 {
        start: Option<f64>,
        unit: Option<String>,
        derivative: Option<u32>,
        reinit: Option<bool>,
    },
    Int32 {
        start: Option<i32>,
    },
    Boolean {
        start: Option<bool>,
    },
    Clock {
        can_be_deactivated: Option<bool>,
        priority: Option<u32>,
        interval_variability: Fmi3IntervalVariability,
        interval_decimal: Option<f64>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fmi3Variable {
    pub name: String,
    pub value_reference: u32,
    pub causality: Fmi3Causality,
    pub variability: Fmi3Variability,
    pub initial: Option<Fmi3Initial>,
    pub description: String,
    pub clocks: Vec<u32>,
    pub var_type: Fmi3VariableType,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fmi3ModelExchangeCapabilities {
    pub model_identifier: String,
    pub can_get_and_set_fmu_state: bool,
    pub can_serialize_fmu_state: bool,
    pub provides_directional_derivatives: bool,
    pub provides_adjoint_derivatives: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fmi3CoSimulationCapabilities {
    pub model_identifier: String,
    pub can_handle_variable_communication_step_size: bool,
    pub max_output_derivative_order: u32,
    pub has_event_mode: bool,
    pub can_return_early_after_intermediate_update: bool,
    pub can_get_and_set_fmu_state: bool,
    pub can_serialize_fmu_state: bool,
    pub provides_directional_derivatives: bool,
    pub provides_adjoint_derivatives: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fmi3StructureEntry {
    pub value_reference: u32,
    pub dependencies: Vec<u32>,
    pub dependencies_kind: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fmi3ModelStructure {
    pub outputs: Vec<Fmi3StructureEntry>,
    pub continuous_state_derivatives: Vec<Fmi3StructureEntry>,
    pub clocked_states: Vec<Fmi3StructureEntry>,
    pub initial_unknowns: Vec<Fmi3StructureEntry>,
    pub event_indicators: Vec<Fmi3StructureEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fmi3ModelDescription {
    pub fmi_version: String,
    pub model_name: String,
    pub instantiation_token: String,
    pub description: String,
    pub generation_tool: String,
    pub model_exchange: Option<Fmi3ModelExchangeCapabilities>,
    pub co_simulation: Option<Fmi3CoSimulationCapabilities>,
    pub default_experiment: Option<FmiDefaultExperiment>,
    pub variables: Vec<Fmi3Variable>,
    pub model_structure: Fmi3ModelStructure,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fmi3SealedBundle {
    pub manifest_version: String,
    pub fmi_version: String,
    pub model_name: String,
    pub instantiation_token: String,
    pub xml: String,
    pub xml_sha256: String,
    pub manifest_sha256: String,
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn xml_unescape(s: &str) -> String {
    s.replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&amp;", "&")
}

fn parse_xml_attrs(tag_body: &str) -> Result<BTreeMap<String, String>, String> {
    let mut attrs = BTreeMap::new();
    let bytes = tag_body.as_bytes();
    let mut i = 0usize;
    let n = bytes.len();
    while i < n {
        while i < n && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= n {
            break;
        }
        let k_start = i;
        while i < n && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let key = tag_body[k_start..i].to_string();
        while i < n && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= n || bytes[i] != b'=' {
            return Err(format!("expected '=' after FMI 3.0 XML attribute '{key}'"));
        }
        i += 1;
        while i < n && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= n || (bytes[i] != b'"' && bytes[i] != b'\'') {
            return Err(format!(
                "expected quoted value for FMI 3.0 XML attribute '{key}'"
            ));
        }
        let quote = bytes[i];
        i += 1;
        let v_start = i;
        while i < n && bytes[i] != quote {
            i += 1;
        }
        if i >= n {
            return Err(format!("unterminated FMI 3.0 XML attribute '{key}'"));
        }
        let val = xml_unescape(&tag_body[v_start..i]);
        i += 1;
        attrs.insert(key, val);
    }
    Ok(attrs)
}

fn parse_u32_list(raw: &str, label: &str) -> Result<Vec<u32>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    trimmed
        .split_whitespace()
        .map(|tok| {
            tok.parse::<u32>()
                .map_err(|_| format!("invalid integer '{tok}' in FMI 3.0 '{label}'"))
        })
        .collect()
}

fn format_u32_list(vals: &[u32]) -> String {
    vals.iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(" ")
}

fn write_structure_entries(xml: &mut String, tag: &str, entries: &[Fmi3StructureEntry]) {
    for e in entries {
        let mut attrs = format!(r#"valueReference="{}""#, e.value_reference);
        if !e.dependencies.is_empty() {
            let _ = write!(
                attrs,
                r#" dependencies="{}""#,
                format_u32_list(&e.dependencies)
            );
        }
        if !e.dependencies_kind.is_empty() {
            let _ = write!(
                attrs,
                r#" dependenciesKind="{}""#,
                xml_escape(&e.dependencies_kind.join(" "))
            );
        }
        let _ = writeln!(xml, "    <{tag} {attrs}/>");
    }
}

fn validate_fmi3_model_description(md: &Fmi3ModelDescription) -> Result<(), String> {
    if md.fmi_version != FMI_VERSION_3_0 {
        return Err(format!(
            "unsupported FMI version '{}' (expected '3.0')",
            md.fmi_version
        ));
    }
    if md.model_name.trim().is_empty() {
        return Err("FMI 3.0 modelName must not be empty".into());
    }
    if md.instantiation_token.trim().is_empty() {
        return Err("FMI 3.0 instantiationToken must not be empty".into());
    }
    if md.model_exchange.is_none() && md.co_simulation.is_none() {
        return Err("FMI 3.0 model must declare ModelExchange and/or CoSimulation".into());
    }
    let mut vr_map: BTreeMap<u32, &Fmi3Variable> = BTreeMap::new();
    for v in &md.variables {
        if v.name.trim().is_empty() {
            return Err(format!(
                "FMI 3.0 variable VR {} has empty name",
                v.value_reference
            ));
        }
        if vr_map.insert(v.value_reference, v).is_some() {
            return Err(format!(
                "duplicate FMI 3.0 valueReference {}",
                v.value_reference
            ));
        }
        if let Fmi3VariableType::Float64 { start: Some(s), .. } = v.var_type {
            if !s.is_finite() {
                return Err(format!("non-finite Float64 start value for '{}'", v.name));
            }
        }
        if let Fmi3VariableType::Clock {
            interval_decimal: Some(d),
            ..
        } = v.var_type
        {
            if !d.is_finite() || d <= 0.0 {
                return Err(format!(
                    "invalid Clock intervalDecimal {d} for '{}'",
                    v.name
                ));
            }
        }
    }
    for v in &md.variables {
        for &clk_vr in &v.clocks {
            match vr_map.get(&clk_vr) {
                Some(clk_var) if matches!(clk_var.var_type, Fmi3VariableType::Clock { .. }) => {}
                _ => {
                    return Err(format!(
                        "variable '{}' references non-Clock VR {clk_vr}",
                        v.name
                    ));
                }
            }
        }
        if let Fmi3VariableType::Float64 {
            derivative: Some(base_vr),
            ..
        } = v.var_type
        {
            if !vr_map.contains_key(&base_vr) {
                return Err(format!(
                    "variable '{}' derivative attribute references unknown VR {base_vr}",
                    v.name
                ));
            }
        }
    }
    let check_entries = |kind: &str, entries: &[Fmi3StructureEntry]| -> Result<(), String> {
        for e in entries {
            if !vr_map.contains_key(&e.value_reference) {
                return Err(format!(
                    "ModelStructure <{kind}> references unknown valueReference {}",
                    e.value_reference
                ));
            }
            for &dep in &e.dependencies {
                if !vr_map.contains_key(&dep) {
                    return Err(format!(
                        "ModelStructure <{kind}> dependency references unknown VR {dep}"
                    ));
                }
            }
            if !e.dependencies_kind.is_empty() && e.dependencies_kind.len() != e.dependencies.len()
            {
                return Err(format!(
                    "ModelStructure <{kind}> dependenciesKind length mismatch for VR {}",
                    e.value_reference
                ));
            }
        }
        Ok(())
    };
    check_entries("Output", &md.model_structure.outputs)?;
    check_entries(
        "ContinuousStateDerivative",
        &md.model_structure.continuous_state_derivatives,
    )?;
    check_entries("ClockedState", &md.model_structure.clocked_states)?;
    check_entries("InitialUnknown", &md.model_structure.initial_unknowns)?;
    check_entries("EventIndicator", &md.model_structure.event_indicators)?;
    Ok(())
}

/// Export a validated FMI 3.0 `modelDescription.xml` with lossless IEEE-754 float formatting.
pub fn export_fmi3_xml(md: &Fmi3ModelDescription) -> Result<String, String> {
    validate_fmi3_model_description(md)?;
    let mut xml = String::new();
    let _ = writeln!(xml, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(
        xml,
        r#"<fmiModelDescription fmiVersion="{}" modelName="{}" instantiationToken="{}" description="{}" generationTool="{}" variableNamingConvention="structured">"#,
        xml_escape(&md.fmi_version),
        xml_escape(&md.model_name),
        xml_escape(&md.instantiation_token),
        xml_escape(&md.description),
        xml_escape(&md.generation_tool),
    );
    if let Some(ref me) = md.model_exchange {
        let _ = writeln!(
            xml,
            r#"  <ModelExchange modelIdentifier="{}" canGetAndSetFMUState="{}" canSerializeFMUState="{}" providesDirectionalDerivatives="{}" providesAdjointDerivatives="{}"/>"#,
            xml_escape(&me.model_identifier),
            me.can_get_and_set_fmu_state,
            me.can_serialize_fmu_state,
            me.provides_directional_derivatives,
            me.provides_adjoint_derivatives,
        );
    }
    if let Some(ref cs) = md.co_simulation {
        let _ = writeln!(
            xml,
            r#"  <CoSimulation modelIdentifier="{}" canHandleVariableCommunicationStepSize="{}" maxOutputDerivativeOrder="{}" hasEventMode="{}" canReturnEarlyAfterIntermediateUpdate="{}" canGetAndSetFMUState="{}" canSerializeFMUState="{}" providesDirectionalDerivatives="{}" providesAdjointDerivatives="{}"/>"#,
            xml_escape(&cs.model_identifier),
            cs.can_handle_variable_communication_step_size,
            cs.max_output_derivative_order,
            cs.has_event_mode,
            cs.can_return_early_after_intermediate_update,
            cs.can_get_and_set_fmu_state,
            cs.can_serialize_fmu_state,
            cs.provides_directional_derivatives,
            cs.provides_adjoint_derivatives,
        );
    }
    if let Some(ref exp) = md.default_experiment {
        let _ = writeln!(
            xml,
            r#"  <DefaultExperiment startTime="{}" stopTime="{}" stepSize="{}" tolerance="{}"/>"#,
            exp.start_time, exp.stop_time, exp.step_size, exp.tolerance
        );
    }
    let _ = writeln!(xml, "  <ModelVariables>");
    for v in &md.variables {
        let tag = match v.var_type {
            Fmi3VariableType::Float64 { .. } => "Float64",
            Fmi3VariableType::Int32 { .. } => "Int32",
            Fmi3VariableType::Boolean { .. } => "Boolean",
            Fmi3VariableType::Clock { .. } => "Clock",
        };
        let mut attrs = format!(
            r#"name="{}" valueReference="{}" causality="{}" variability="{}" description="{}""#,
            xml_escape(&v.name),
            v.value_reference,
            v.causality.as_xml_str(),
            v.variability.as_xml_str(),
            xml_escape(&v.description),
        );
        if let Some(init) = v.initial {
            let _ = write!(attrs, r#" initial="{}""#, init.as_xml_str());
        }
        if !v.clocks.is_empty() {
            let _ = write!(attrs, r#" clocks="{}""#, format_u32_list(&v.clocks));
        }
        match &v.var_type {
            Fmi3VariableType::Float64 {
                start,
                unit,
                derivative,
                reinit,
            } => {
                if let Some(s) = start {
                    let _ = write!(attrs, r#" start="{s}""#);
                }
                if let Some(u) = unit {
                    let _ = write!(attrs, r#" unit="{}""#, xml_escape(u));
                }
                if let Some(d) = derivative {
                    let _ = write!(attrs, r#" derivative="{d}""#);
                }
                if let Some(r) = reinit {
                    let _ = write!(attrs, r#" reinit="{r}""#);
                }
            }
            Fmi3VariableType::Int32 { start } => {
                if let Some(s) = start {
                    let _ = write!(attrs, r#" start="{s}""#);
                }
            }
            Fmi3VariableType::Boolean { start } => {
                if let Some(s) = start {
                    let _ = write!(attrs, r#" start="{s}""#);
                }
            }
            Fmi3VariableType::Clock {
                can_be_deactivated,
                priority,
                interval_variability,
                interval_decimal,
            } => {
                let _ = write!(
                    attrs,
                    r#" intervalVariability="{}""#,
                    interval_variability.as_xml_str()
                );
                if let Some(cbd) = can_be_deactivated {
                    let _ = write!(attrs, r#" canBeDeactivated="{cbd}""#);
                }
                if let Some(p) = priority {
                    let _ = write!(attrs, r#" priority="{p}""#);
                }
                if let Some(d) = interval_decimal {
                    let _ = write!(attrs, r#" intervalDecimal="{d}""#);
                }
            }
        }
        let _ = writeln!(xml, "    <{tag} {attrs}/>");
    }
    let _ = writeln!(xml, "  </ModelVariables>");
    let _ = writeln!(xml, "  <ModelStructure>");
    write_structure_entries(&mut xml, "Output", &md.model_structure.outputs);
    write_structure_entries(
        &mut xml,
        "ContinuousStateDerivative",
        &md.model_structure.continuous_state_derivatives,
    );
    write_structure_entries(&mut xml, "ClockedState", &md.model_structure.clocked_states);
    write_structure_entries(
        &mut xml,
        "InitialUnknown",
        &md.model_structure.initial_unknowns,
    );
    write_structure_entries(
        &mut xml,
        "EventIndicator",
        &md.model_structure.event_indicators,
    );
    let _ = writeln!(xml, "  </ModelStructure>");
    let _ = writeln!(xml, "</fmiModelDescription>");
    Ok(xml)
}

fn parse_bool_attr(attrs: &BTreeMap<String, String>, key: &str) -> Result<Option<bool>, String> {
    match attrs.get(key) {
        None => Ok(None),
        Some(s) if s == "true" => Ok(Some(true)),
        Some(s) if s == "false" => Ok(Some(false)),
        Some(other) => Err(format!("invalid boolean '{other}' for FMI 3.0 '{key}'")),
    }
}

fn parse_structure_entry(
    attrs: &BTreeMap<String, String>,
    tag: &str,
) -> Result<Fmi3StructureEntry, String> {
    let vr = attrs
        .get("valueReference")
        .ok_or_else(|| format!("ModelStructure <{tag}> missing valueReference"))?
        .parse::<u32>()
        .map_err(|_| format!("invalid valueReference in <{tag}>"))?;
    let dependencies = match attrs.get("dependencies") {
        Some(s) => parse_u32_list(s, "dependencies")?,
        None => Vec::new(),
    };
    let dependencies_kind = match attrs.get("dependenciesKind") {
        Some(s) => s.split_whitespace().map(str::to_string).collect(),
        None => Vec::new(),
    };
    Ok(Fmi3StructureEntry {
        value_reference: vr,
        dependencies,
        dependencies_kind,
    })
}

/// Fail-closed parser for FMI 3.0 `modelDescription.xml`.
pub fn parse_fmi3_xml(xml: &str) -> Result<Fmi3ModelDescription, String> {
    let mut fmi_version = None;
    let mut model_name = None;
    let mut instantiation_token = None;
    let mut description = String::new();
    let mut generation_tool = String::new();
    let mut model_exchange = None;
    let mut co_simulation = None;
    let mut default_experiment = None;
    let mut variables = Vec::new();
    let mut model_structure = Fmi3ModelStructure::default();

    let bytes = xml.as_bytes();
    let mut i = 0usize;
    let n = bytes.len();
    let mut in_model_vars = false;
    let mut in_model_structure = false;
    let mut saw_root_close = false;

    while i < n {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if xml[i..].starts_with("<!--") {
            let end = xml[i + 4..]
                .find("-->")
                .ok_or_else(|| "unterminated FMI 3.0 XML comment".to_string())?;
            i += 4 + end + 3;
            continue;
        }
        if xml[i..].starts_with("<?") {
            let end = xml[i + 2..]
                .find("?>")
                .ok_or_else(|| "unterminated FMI 3.0 XML declaration".to_string())?;
            i += 2 + end + 2;
            continue;
        }
        let end_rel = xml[i + 1..]
            .find('>')
            .ok_or_else(|| "unterminated FMI 3.0 XML tag".to_string())?;
        let raw_tag = xml[(i + 1)..(i + 1 + end_rel)].trim();
        i += end_rel + 2;

        if let Some(close_name) = raw_tag.strip_prefix('/') {
            match close_name.trim() {
                "ModelVariables" => in_model_vars = false,
                "ModelStructure" => in_model_structure = false,
                "fmiModelDescription" => saw_root_close = true,
                _ => {}
            }
            continue;
        }

        let name_end = raw_tag
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(raw_tag.len());
        let tag_name = &raw_tag[..name_end];
        let attr_str = raw_tag[name_end..].trim_end_matches('/').trim();
        let attrs = parse_xml_attrs(attr_str)?;

        match tag_name {
            "fmiModelDescription" => {
                fmi_version = attrs.get("fmiVersion").cloned();
                model_name = attrs.get("modelName").cloned();
                instantiation_token = attrs.get("instantiationToken").cloned();
                description = attrs.get("description").cloned().unwrap_or_default();
                generation_tool = attrs.get("generationTool").cloned().unwrap_or_default();
            }
            "ModelExchange" => {
                let model_identifier = attrs
                    .get("modelIdentifier")
                    .cloned()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "ModelExchange missing modelIdentifier".to_string())?;
                model_exchange = Some(Fmi3ModelExchangeCapabilities {
                    model_identifier,
                    can_get_and_set_fmu_state: parse_bool_attr(&attrs, "canGetAndSetFMUState")?
                        .unwrap_or(false),
                    can_serialize_fmu_state: parse_bool_attr(&attrs, "canSerializeFMUState")?
                        .unwrap_or(false),
                    provides_directional_derivatives: parse_bool_attr(
                        &attrs,
                        "providesDirectionalDerivatives",
                    )?
                    .unwrap_or(false),
                    provides_adjoint_derivatives: parse_bool_attr(
                        &attrs,
                        "providesAdjointDerivatives",
                    )?
                    .unwrap_or(false),
                });
            }
            "CoSimulation" => {
                let model_identifier = attrs
                    .get("modelIdentifier")
                    .cloned()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "CoSimulation missing modelIdentifier".to_string())?;
                let max_output_derivative_order = attrs
                    .get("maxOutputDerivativeOrder")
                    .map(|s| s.parse::<u32>())
                    .transpose()
                    .map_err(|_| "invalid maxOutputDerivativeOrder".to_string())?
                    .unwrap_or(0);
                co_simulation = Some(Fmi3CoSimulationCapabilities {
                    model_identifier,
                    can_handle_variable_communication_step_size: parse_bool_attr(
                        &attrs,
                        "canHandleVariableCommunicationStepSize",
                    )?
                    .unwrap_or(false),
                    max_output_derivative_order,
                    has_event_mode: parse_bool_attr(&attrs, "hasEventMode")?.unwrap_or(false),
                    can_return_early_after_intermediate_update: parse_bool_attr(
                        &attrs,
                        "canReturnEarlyAfterIntermediateUpdate",
                    )?
                    .unwrap_or(false),
                    can_get_and_set_fmu_state: parse_bool_attr(&attrs, "canGetAndSetFMUState")?
                        .unwrap_or(false),
                    can_serialize_fmu_state: parse_bool_attr(&attrs, "canSerializeFMUState")?
                        .unwrap_or(false),
                    provides_directional_derivatives: parse_bool_attr(
                        &attrs,
                        "providesDirectionalDerivatives",
                    )?
                    .unwrap_or(false),
                    provides_adjoint_derivatives: parse_bool_attr(
                        &attrs,
                        "providesAdjointDerivatives",
                    )?
                    .unwrap_or(false),
                });
            }
            "DefaultExperiment" => {
                let start_time = attrs
                    .get("startTime")
                    .map(|s| s.parse::<f64>())
                    .transpose()
                    .map_err(|_| "invalid startTime".to_string())?
                    .unwrap_or(0.0);
                let stop_time = attrs
                    .get("stopTime")
                    .map(|s| s.parse::<f64>())
                    .transpose()
                    .map_err(|_| "invalid stopTime".to_string())?
                    .unwrap_or(1.0);
                let step_size = attrs
                    .get("stepSize")
                    .map(|s| s.parse::<f64>())
                    .transpose()
                    .map_err(|_| "invalid stepSize".to_string())?
                    .unwrap_or(0.01);
                let tolerance = attrs
                    .get("tolerance")
                    .map(|s| s.parse::<f64>())
                    .transpose()
                    .map_err(|_| "invalid tolerance".to_string())?
                    .unwrap_or(1e-6);
                default_experiment = Some(FmiDefaultExperiment {
                    start_time,
                    stop_time,
                    step_size,
                    tolerance,
                });
            }
            "ModelVariables" => in_model_vars = true,
            "ModelStructure" => in_model_structure = true,
            "Float64" | "Int32" | "Boolean" | "Clock" if in_model_vars => {
                let name = attrs
                    .get("name")
                    .cloned()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| format!("FMI 3.0 <{tag_name}> missing name"))?;
                let value_reference = attrs
                    .get("valueReference")
                    .ok_or_else(|| {
                        format!("FMI 3.0 <{tag_name} name='{name}'> missing valueReference")
                    })?
                    .parse::<u32>()
                    .map_err(|_| format!("invalid valueReference for '{name}'"))?;
                let causality = attrs
                    .get("causality")
                    .map(|s| Fmi3Causality::from_xml_str(s))
                    .transpose()?
                    .unwrap_or(Fmi3Causality::Local);
                let variability = attrs
                    .get("variability")
                    .map(|s| Fmi3Variability::from_xml_str(s))
                    .transpose()?
                    .unwrap_or(Fmi3Variability::Continuous);
                let initial = attrs
                    .get("initial")
                    .map(|s| Fmi3Initial::from_xml_str(s))
                    .transpose()?;
                let desc = attrs.get("description").cloned().unwrap_or_default();
                let clocks = match attrs.get("clocks") {
                    Some(s) => parse_u32_list(s, "clocks")?,
                    None => Vec::new(),
                };
                let var_type = match tag_name {
                    "Float64" => Fmi3VariableType::Float64 {
                        start: attrs
                            .get("start")
                            .map(|s| s.parse::<f64>())
                            .transpose()
                            .map_err(|_| format!("invalid Float64 start for '{name}'"))?,
                        unit: attrs.get("unit").cloned(),
                        derivative: attrs
                            .get("derivative")
                            .map(|s| s.parse::<u32>())
                            .transpose()
                            .map_err(|_| format!("invalid derivative VR for '{name}'"))?,
                        reinit: parse_bool_attr(&attrs, "reinit")?,
                    },
                    "Int32" => Fmi3VariableType::Int32 {
                        start: attrs
                            .get("start")
                            .map(|s| s.parse::<i32>())
                            .transpose()
                            .map_err(|_| format!("invalid Int32 start for '{name}'"))?,
                    },
                    "Boolean" => Fmi3VariableType::Boolean {
                        start: parse_bool_attr(&attrs, "start")?,
                    },
                    "Clock" => Fmi3VariableType::Clock {
                        can_be_deactivated: parse_bool_attr(&attrs, "canBeDeactivated")?,
                        priority: attrs
                            .get("priority")
                            .map(|s| s.parse::<u32>())
                            .transpose()
                            .map_err(|_| format!("invalid priority for Clock '{name}'"))?,
                        interval_variability: attrs
                            .get("intervalVariability")
                            .map(|s| Fmi3IntervalVariability::from_xml_str(s))
                            .transpose()?
                            .ok_or_else(|| {
                                format!("Clock '{name}' missing required intervalVariability")
                            })?,
                        interval_decimal: attrs
                            .get("intervalDecimal")
                            .map(|s| s.parse::<f64>())
                            .transpose()
                            .map_err(|_| format!("invalid intervalDecimal for Clock '{name}'"))?,
                    },
                    _ => unreachable!(),
                };
                variables.push(Fmi3Variable {
                    name,
                    value_reference,
                    causality,
                    variability,
                    initial,
                    description: desc,
                    clocks,
                    var_type,
                });
            }
            "Output" if in_model_structure => {
                model_structure
                    .outputs
                    .push(parse_structure_entry(&attrs, tag_name)?);
            }
            "ContinuousStateDerivative" if in_model_structure => {
                model_structure
                    .continuous_state_derivatives
                    .push(parse_structure_entry(&attrs, tag_name)?);
            }
            "ClockedState" if in_model_structure => {
                model_structure
                    .clocked_states
                    .push(parse_structure_entry(&attrs, tag_name)?);
            }
            "InitialUnknown" if in_model_structure => {
                model_structure
                    .initial_unknowns
                    .push(parse_structure_entry(&attrs, tag_name)?);
            }
            "EventIndicator" if in_model_structure => {
                model_structure
                    .event_indicators
                    .push(parse_structure_entry(&attrs, tag_name)?);
            }
            _ => {}
        }
    }

    if !saw_root_close {
        return Err("missing closing </fmiModelDescription> tag".into());
    }

    let md = Fmi3ModelDescription {
        fmi_version: fmi_version
            .ok_or_else(|| "missing <fmiModelDescription fmiVersion>".to_string())?,
        model_name: model_name.ok_or_else(|| "missing modelName".to_string())?,
        instantiation_token: instantiation_token
            .ok_or_else(|| "missing instantiationToken".to_string())?,
        description,
        generation_tool,
        model_exchange,
        co_simulation,
        default_experiment,
        variables,
        model_structure,
    };
    validate_fmi3_model_description(&md)?;
    Ok(md)
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn canonical_fmi3_manifest_digest(
    manifest_version: &str,
    fmi_version: &str,
    model_name: &str,
    instantiation_token: &str,
    xml_sha256: &str,
) -> String {
    let payload = format!(
        "{manifest_version}\n{fmi_version}\n{model_name}\n{instantiation_token}\n{xml_sha256}"
    );
    sha256_hex(payload.as_bytes())
}

pub fn seal_fmi3_bundle(md: &Fmi3ModelDescription) -> Result<Fmi3SealedBundle, String> {
    let xml = export_fmi3_xml(md)?;
    let xml_sha256 = sha256_hex(xml.as_bytes());
    let manifest_sha256 = canonical_fmi3_manifest_digest(
        FMI3_MANIFEST_VERSION,
        &md.fmi_version,
        &md.model_name,
        &md.instantiation_token,
        &xml_sha256,
    );
    Ok(Fmi3SealedBundle {
        manifest_version: FMI3_MANIFEST_VERSION.into(),
        fmi_version: md.fmi_version.clone(),
        model_name: md.model_name.clone(),
        instantiation_token: md.instantiation_token.clone(),
        xml,
        xml_sha256,
        manifest_sha256,
    })
}

pub fn verify_fmi3_bundle(bundle: &Fmi3SealedBundle) -> Result<Fmi3ModelDescription, String> {
    if bundle.manifest_version != FMI3_MANIFEST_VERSION {
        return Err(format!(
            "unsupported FMI 3.0 manifest version '{}'",
            bundle.manifest_version
        ));
    }
    let actual_xml_sha = sha256_hex(bundle.xml.as_bytes());
    if actual_xml_sha != bundle.xml_sha256 {
        return Err(format!(
            "FMI3_XML_SHA256_MISMATCH: expected {}, got {actual_xml_sha}",
            bundle.xml_sha256
        ));
    }
    let expected_manifest_sha = canonical_fmi3_manifest_digest(
        &bundle.manifest_version,
        &bundle.fmi_version,
        &bundle.model_name,
        &bundle.instantiation_token,
        &bundle.xml_sha256,
    );
    if expected_manifest_sha != bundle.manifest_sha256 {
        return Err(format!(
            "FMI3_MANIFEST_SEAL_MISMATCH: expected {expected_manifest_sha}, got {}",
            bundle.manifest_sha256
        ));
    }
    let md = parse_fmi3_xml(&bundle.xml)?;
    if md.model_name != bundle.model_name || md.instantiation_token != bundle.instantiation_token {
        return Err("FMI3_MANIFEST_METADATA_MISMATCH: XML identity differs from manifest".into());
    }
    Ok(md)
}

// ---------------------------------------------------------------------------
// 2. Strict FMI 3.0 State Machine & Runtime Trait
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fmi3InterfaceMode {
    ModelExchange,
    CoSimulation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fmi3State {
    Instantiated,
    InitializationMode,
    EventMode,
    ContinuousTimeMode,
    StepMode,
    Terminated,
    Freed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fmi3StateSnapshot {
    pub model_name: String,
    pub state: Fmi3State,
    pub time_s: f64,
    pub stop_time_s: Option<f64>,
    pub float_values: BTreeMap<u32, f64>,
    pub int_values: BTreeMap<u32, i32>,
    pub bool_values: BTreeMap<u32, bool>,
    pub clock_values: BTreeMap<u32, bool>,
    pub sensitivities: BTreeMap<(u32, u32), f64>,
    pub input_start: BTreeMap<u32, f64>,
    pub input_end: BTreeMap<u32, f64>,
    pub continuous_states: Vec<f64>,
    pub next_clock_time_s: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fmi3DoStepResult {
    pub event_handling_needed: bool,
    pub terminate_simulation: bool,
    pub early_return: bool,
    pub last_successful_time: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fmi3EventUpdateInfo {
    pub discrete_states_need_update: bool,
    pub terminate_simulation: bool,
    pub nominals_of_continuous_states_changed: bool,
    pub values_of_continuous_states_changed: bool,
    pub next_event_time: Option<f64>,
}

pub trait Fmi3Instance {
    fn model_description(&self) -> &Fmi3ModelDescription;
    fn state(&self) -> Fmi3State;
    fn interface_mode(&self) -> Fmi3InterfaceMode;

    fn enter_initialization_mode(
        &mut self,
        tolerance: Option<f64>,
        start_time: f64,
        stop_time: Option<f64>,
    ) -> Result<(), String>;
    fn exit_initialization_mode(&mut self) -> Result<(), String>;

    fn get_float64(&self, vrs: &[u32]) -> Result<Vec<f64>, String>;
    fn set_float64(&mut self, vrs: &[u32], vals: &[f64]) -> Result<(), String>;
    /// Optional FMI 3.0 endpoint-interpolated input (`u(tau) = u_start + tau/H * (u_end - u_start)`).
    fn set_float64_interval(
        &mut self,
        vrs: &[u32],
        u_start: &[f64],
        u_end: &[f64],
    ) -> Result<(), String> {
        let _ = u_start;
        self.set_float64(vrs, u_end)
    }

    fn get_int32(&self, vrs: &[u32]) -> Result<Vec<i32>, String>;
    fn set_int32(&mut self, vrs: &[u32], vals: &[i32]) -> Result<(), String>;
    fn get_boolean(&self, vrs: &[u32]) -> Result<Vec<bool>, String>;
    fn set_boolean(&mut self, vrs: &[u32], vals: &[bool]) -> Result<(), String>;
    fn get_clock(&self, vrs: &[u32]) -> Result<Vec<bool>, String>;
    fn set_clock(&mut self, vrs: &[u32], vals: &[bool]) -> Result<(), String>;

    fn get_directional_derivative(
        &self,
        unknown_vrs: &[u32],
        known_vrs: &[u32],
        seed: &[f64],
    ) -> Result<Vec<f64>, String>;

    fn get_fmu_state(&self) -> Result<Fmi3StateSnapshot, String>;
    fn set_fmu_state(&mut self, snap: &Fmi3StateSnapshot) -> Result<(), String>;

    // Model Exchange operations (fail-closed on CoSimulation-only instances)
    fn set_time(&mut self, time_s: f64) -> Result<(), String>;
    fn set_continuous_states(&mut self, states: &[f64]) -> Result<(), String>;
    fn get_continuous_states(&self) -> Result<Vec<f64>, String>;
    fn get_continuous_state_derivatives(&self) -> Result<Vec<f64>, String>;
    fn get_event_indicators(&self) -> Result<Vec<f64>, String>;
    fn enter_event_mode(&mut self) -> Result<(), String>;
    fn enter_continuous_time_mode(&mut self) -> Result<(), String>;
    fn update_discrete_states(&mut self) -> Result<Fmi3EventUpdateInfo, String>;

    // Co-Simulation operations (fail-closed on ModelExchange-only instances)
    fn enter_step_mode(&mut self) -> Result<(), String>;
    fn do_step(
        &mut self,
        current_comm_point: f64,
        comm_step_size: f64,
        no_set_fmu_state_prior: bool,
    ) -> Result<Fmi3DoStepResult, String>;

    fn terminate(&mut self) -> Result<(), String>;
    fn free_instance(&mut self) -> Result<(), String>;
}

/// Centralized strict FMI 3.0 state-transition guard (fail closed on every illegal transition).
fn require_state(
    model: &str,
    op: &str,
    actual: Fmi3State,
    allowed: &[Fmi3State],
) -> Result<(), String> {
    if allowed.contains(&actual) {
        Ok(())
    } else {
        Err(format!(
            "FMI3_ILLEGAL_TRANSITION[{model}]: '{op}' disallowed in state {actual:?} (allowed: {allowed:?})"
        ))
    }
}

fn require_mode(
    model: &str,
    op: &str,
    actual: Fmi3InterfaceMode,
    expected: Fmi3InterfaceMode,
) -> Result<(), String> {
    if actual == expected {
        Ok(())
    } else {
        Err(format!(
            "FMI3_MODE_VIOLATION[{model}]: '{op}' requires {expected:?} interface, instance is {actual:?}"
        ))
    }
}

// ---------------------------------------------------------------------------
// 3. Coupled 3-FMU Electro-Thermal-Mechanical System (Motor + Winding + Rotor)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MotorCoupledParams {
    pub v_supply_v: f64,
    pub r0_ohm: f64,
    pub alpha_per_k: f64,
    pub t0_k: f64,
    pub t_amb_k: f64,
    pub k_e_vs_per_rad: f64,
    pub k_t_nm_per_a: f64,
    pub inertia_kg_m2: f64,
    pub damping_nms_per_rad: f64,
    pub load_torque_nm: f64,
    pub c_th_j_per_k: f64,
    pub r_th_k_per_w: f64,
    pub overcurrent_limit_a: f64,
    pub clock_period_s: f64,
}

impl Default for MotorCoupledParams {
    /// Physically realistic stiff electro-thermal-mechanical coupling:
    /// electromagnetic-mechanical eigenvalue lambda_em = (B + K_e*K_t/R0)/J = 111.25 s^-1
    /// (tau_em ~ 9 ms), so explicit Jacobi with H = 20 ms violates |1 - lambda*H| < 1 and diverges!
    fn default() -> Self {
        Self {
            v_supply_v: 24.0,
            r0_ohm: 1.0,
            alpha_per_k: 0.004,
            t0_k: 300.0,
            t_amb_k: 300.0,
            k_e_vs_per_rad: 0.45,
            k_t_nm_per_a: 0.45,
            inertia_kg_m2: 0.002,
            damping_nms_per_rad: 0.02,
            load_torque_nm: 1.5,
            c_th_j_per_k: 2.5,
            r_th_k_per_w: 1.2,
            overcurrent_limit_a: 15.0,
            clock_period_s: 0.01,
        }
    }
}

pub const VR_ELEC_TIME: u32 = 0;
pub const VR_ELEC_T_IN: u32 = 1;
pub const VR_ELEC_OMEGA_IN: u32 = 2;
pub const VR_ELEC_I_OUT: u32 = 3;
pub const VR_ELEC_R0_PARAM: u32 = 4;
pub const VR_ELEC_CLOCK: u32 = 10;
pub const VR_ELEC_TICK_COUNT: u32 = 11;
pub const VR_ELEC_OVERCURRENT: u32 = 12;

pub const VR_TH_TIME: u32 = 0;
pub const VR_TH_I_IN: u32 = 1;
pub const VR_TH_T_OUT: u32 = 2;
pub const VR_TH_DT_OUT: u32 = 3;

pub const VR_MECH_TIME: u32 = 0;
pub const VR_MECH_I_IN: u32 = 1;
pub const VR_MECH_OMEGA_OUT: u32 = 2;
pub const VR_MECH_DOMEGA_OUT: u32 = 3;

fn r_of_t(params: &MotorCoupledParams, temp_k: f64) -> f64 {
    params.r0_ohm * (1.0 + params.alpha_per_k * (temp_k - params.t0_k))
}

pub fn build_electrical_fmu3_md(
    params: &MotorCoupledParams,
    include_me: bool,
    include_cs: bool,
) -> Fmi3ModelDescription {
    Fmi3ModelDescription {
        fmi_version: FMI_VERSION_3_0.into(),
        model_name: "ElectricalArmatureFmu".into(),
        instantiation_token: "ep-fmi3-elec-armature-v1".into(),
        description: "Temperature-dependent motor armature with back-EMF and clocked monitor"
            .into(),
        generation_tool: "Electrophysics Lab ep-kernel".into(),
        model_exchange: include_me.then(|| Fmi3ModelExchangeCapabilities {
            model_identifier: "electrical_armature_fmu".into(),
            can_get_and_set_fmu_state: true,
            can_serialize_fmu_state: true,
            provides_directional_derivatives: true,
            provides_adjoint_derivatives: false,
        }),
        co_simulation: include_cs.then(|| Fmi3CoSimulationCapabilities {
            model_identifier: "electrical_armature_fmu".into(),
            can_handle_variable_communication_step_size: true,
            max_output_derivative_order: 1,
            has_event_mode: true,
            can_return_early_after_intermediate_update: true,
            can_get_and_set_fmu_state: true,
            can_serialize_fmu_state: true,
            provides_directional_derivatives: true,
            provides_adjoint_derivatives: false,
        }),
        default_experiment: Some(FmiDefaultExperiment {
            start_time: 0.0,
            stop_time: 0.5,
            step_size: 0.01,
            tolerance: 1e-8,
        }),
        variables: vec![
            Fmi3Variable {
                name: "time".into(),
                value_reference: VR_ELEC_TIME,
                causality: Fmi3Causality::Independent,
                variability: Fmi3Variability::Continuous,
                initial: None,
                description: "Simulation time".into(),
                clocks: vec![],
                var_type: Fmi3VariableType::Float64 {
                    start: None,
                    unit: Some("s".into()),
                    derivative: None,
                    reinit: None,
                },
            },
            Fmi3Variable {
                name: "T_in".into(),
                value_reference: VR_ELEC_T_IN,
                causality: Fmi3Causality::Input,
                variability: Fmi3Variability::Continuous,
                initial: None,
                description: "Winding temperature input".into(),
                clocks: vec![],
                var_type: Fmi3VariableType::Float64 {
                    start: Some(params.t0_k),
                    unit: Some("K".into()),
                    derivative: None,
                    reinit: None,
                },
            },
            Fmi3Variable {
                name: "omega_in".into(),
                value_reference: VR_ELEC_OMEGA_IN,
                causality: Fmi3Causality::Input,
                variability: Fmi3Variability::Continuous,
                initial: None,
                description: "Rotor angular speed input".into(),
                clocks: vec![],
                var_type: Fmi3VariableType::Float64 {
                    start: Some(0.0),
                    unit: Some("rad/s".into()),
                    derivative: None,
                    reinit: None,
                },
            },
            Fmi3Variable {
                name: "i_out".into(),
                value_reference: VR_ELEC_I_OUT,
                causality: Fmi3Causality::Output,
                variability: Fmi3Variability::Continuous,
                initial: Some(Fmi3Initial::Calculated),
                description: "Armature current output".into(),
                clocks: vec![],
                var_type: Fmi3VariableType::Float64 {
                    start: None,
                    unit: Some("A".into()),
                    derivative: None,
                    reinit: None,
                },
            },
            Fmi3Variable {
                name: "R0".into(),
                value_reference: VR_ELEC_R0_PARAM,
                causality: Fmi3Causality::Parameter,
                variability: Fmi3Variability::Fixed,
                initial: Some(Fmi3Initial::Exact),
                description: "Reference winding resistance at T0".into(),
                clocks: vec![],
                var_type: Fmi3VariableType::Float64 {
                    start: Some(params.r0_ohm),
                    unit: Some("Ohm".into()),
                    derivative: None,
                    reinit: None,
                },
            },
            Fmi3Variable {
                name: "ctrl_clock".into(),
                value_reference: VR_ELEC_CLOCK,
                causality: Fmi3Causality::Output,
                variability: Fmi3Variability::Discrete,
                initial: Some(Fmi3Initial::Calculated),
                description: "Periodic discrete monitor clock".into(),
                clocks: vec![],
                var_type: Fmi3VariableType::Clock {
                    can_be_deactivated: Some(false),
                    priority: Some(1),
                    interval_variability: Fmi3IntervalVariability::Fixed,
                    interval_decimal: Some(params.clock_period_s),
                },
            },
            Fmi3Variable {
                name: "tick_count".into(),
                value_reference: VR_ELEC_TICK_COUNT,
                causality: Fmi3Causality::Output,
                variability: Fmi3Variability::Discrete,
                initial: Some(Fmi3Initial::Exact),
                description: "Clocked sample counter".into(),
                clocks: vec![VR_ELEC_CLOCK],
                var_type: Fmi3VariableType::Int32 { start: Some(0) },
            },
            Fmi3Variable {
                name: "overcurrent_latch".into(),
                value_reference: VR_ELEC_OVERCURRENT,
                causality: Fmi3Causality::Output,
                variability: Fmi3Variability::Discrete,
                initial: Some(Fmi3Initial::Exact),
                description: "Clocked overcurrent latch".into(),
                clocks: vec![VR_ELEC_CLOCK],
                var_type: Fmi3VariableType::Boolean { start: Some(false) },
            },
        ],
        model_structure: Fmi3ModelStructure {
            outputs: vec![Fmi3StructureEntry {
                value_reference: VR_ELEC_I_OUT,
                dependencies: vec![VR_ELEC_T_IN, VR_ELEC_OMEGA_IN],
                dependencies_kind: vec!["dependent".into(), "dependent".into()],
            }],
            continuous_state_derivatives: vec![],
            clocked_states: vec![
                Fmi3StructureEntry {
                    value_reference: VR_ELEC_TICK_COUNT,
                    dependencies: vec![VR_ELEC_CLOCK],
                    dependencies_kind: vec!["dependent".into()],
                },
                Fmi3StructureEntry {
                    value_reference: VR_ELEC_OVERCURRENT,
                    dependencies: vec![VR_ELEC_CLOCK, VR_ELEC_I_OUT],
                    dependencies_kind: vec!["dependent".into(), "dependent".into()],
                },
            ],
            initial_unknowns: vec![Fmi3StructureEntry {
                value_reference: VR_ELEC_I_OUT,
                dependencies: vec![VR_ELEC_T_IN, VR_ELEC_OMEGA_IN, VR_ELEC_R0_PARAM],
                dependencies_kind: vec!["dependent".into(), "dependent".into(), "dependent".into()],
            }],
            event_indicators: vec![Fmi3StructureEntry {
                value_reference: VR_ELEC_I_OUT,
                dependencies: vec![VR_ELEC_T_IN, VR_ELEC_OMEGA_IN],
                dependencies_kind: vec!["dependent".into(), "dependent".into()],
            }],
        },
    }
}

pub fn build_thermal_fmu3_md(params: &MotorCoupledParams) -> Fmi3ModelDescription {
    Fmi3ModelDescription {
        fmi_version: FMI_VERSION_3_0.into(),
        model_name: "ThermalWindingFmu".into(),
        instantiation_token: "ep-fmi3-thermal-winding-v1".into(),
        description: "Self-heated winding thermal capacitance FMU".into(),
        generation_tool: "Electrophysics Lab ep-kernel".into(),
        model_exchange: Some(Fmi3ModelExchangeCapabilities {
            model_identifier: "thermal_winding_fmu".into(),
            can_get_and_set_fmu_state: true,
            can_serialize_fmu_state: true,
            provides_directional_derivatives: true,
            provides_adjoint_derivatives: false,
        }),
        co_simulation: Some(Fmi3CoSimulationCapabilities {
            model_identifier: "thermal_winding_fmu".into(),
            can_handle_variable_communication_step_size: true,
            max_output_derivative_order: 1,
            has_event_mode: false,
            can_return_early_after_intermediate_update: true,
            can_get_and_set_fmu_state: true,
            can_serialize_fmu_state: true,
            provides_directional_derivatives: true,
            provides_adjoint_derivatives: false,
        }),
        default_experiment: Some(FmiDefaultExperiment {
            start_time: 0.0,
            stop_time: 0.5,
            step_size: 0.01,
            tolerance: 1e-8,
        }),
        variables: vec![
            Fmi3Variable {
                name: "time".into(),
                value_reference: VR_TH_TIME,
                causality: Fmi3Causality::Independent,
                variability: Fmi3Variability::Continuous,
                initial: None,
                description: "Simulation time".into(),
                clocks: vec![],
                var_type: Fmi3VariableType::Float64 {
                    start: None,
                    unit: Some("s".into()),
                    derivative: None,
                    reinit: None,
                },
            },
            Fmi3Variable {
                name: "i_in".into(),
                value_reference: VR_TH_I_IN,
                causality: Fmi3Causality::Input,
                variability: Fmi3Variability::Continuous,
                initial: None,
                description: "Armature current input".into(),
                clocks: vec![],
                var_type: Fmi3VariableType::Float64 {
                    start: Some(0.0),
                    unit: Some("A".into()),
                    derivative: None,
                    reinit: None,
                },
            },
            Fmi3Variable {
                name: "T_out".into(),
                value_reference: VR_TH_T_OUT,
                causality: Fmi3Causality::Output,
                variability: Fmi3Variability::Continuous,
                initial: Some(Fmi3Initial::Exact),
                description: "Winding temperature".into(),
                clocks: vec![],
                var_type: Fmi3VariableType::Float64 {
                    start: Some(params.t0_k),
                    unit: Some("K".into()),
                    derivative: None,
                    reinit: None,
                },
            },
            Fmi3Variable {
                name: "der_T".into(),
                value_reference: VR_TH_DT_OUT,
                causality: Fmi3Causality::Local,
                variability: Fmi3Variability::Continuous,
                initial: Some(Fmi3Initial::Calculated),
                description: "Time derivative of winding temperature".into(),
                clocks: vec![],
                var_type: Fmi3VariableType::Float64 {
                    start: None,
                    unit: Some("K/s".into()),
                    derivative: Some(VR_TH_T_OUT),
                    reinit: None,
                },
            },
        ],
        model_structure: Fmi3ModelStructure {
            outputs: vec![Fmi3StructureEntry {
                value_reference: VR_TH_T_OUT,
                dependencies: vec![],
                dependencies_kind: vec![],
            }],
            continuous_state_derivatives: vec![Fmi3StructureEntry {
                value_reference: VR_TH_DT_OUT,
                dependencies: vec![VR_TH_T_OUT, VR_TH_I_IN],
                dependencies_kind: vec!["dependent".into(), "dependent".into()],
            }],
            ..Fmi3ModelStructure::default()
        },
    }
}

pub fn build_mechanical_fmu3_md(params: &MotorCoupledParams) -> Fmi3ModelDescription {
    let _ = params;
    Fmi3ModelDescription {
        fmi_version: FMI_VERSION_3_0.into(),
        model_name: "MechanicalRotorFmu".into(),
        instantiation_token: "ep-fmi3-mech-rotor-v1".into(),
        description: "Inertial motor rotor with viscous damping and load torque".into(),
        generation_tool: "Electrophysics Lab ep-kernel".into(),
        model_exchange: Some(Fmi3ModelExchangeCapabilities {
            model_identifier: "mechanical_rotor_fmu".into(),
            can_get_and_set_fmu_state: true,
            can_serialize_fmu_state: true,
            provides_directional_derivatives: true,
            provides_adjoint_derivatives: false,
        }),
        co_simulation: Some(Fmi3CoSimulationCapabilities {
            model_identifier: "mechanical_rotor_fmu".into(),
            can_handle_variable_communication_step_size: true,
            max_output_derivative_order: 1,
            has_event_mode: false,
            can_return_early_after_intermediate_update: true,
            can_get_and_set_fmu_state: true,
            can_serialize_fmu_state: true,
            provides_directional_derivatives: true,
            provides_adjoint_derivatives: false,
        }),
        default_experiment: Some(FmiDefaultExperiment {
            start_time: 0.0,
            stop_time: 0.5,
            step_size: 0.01,
            tolerance: 1e-8,
        }),
        variables: vec![
            Fmi3Variable {
                name: "time".into(),
                value_reference: VR_MECH_TIME,
                causality: Fmi3Causality::Independent,
                variability: Fmi3Variability::Continuous,
                initial: None,
                description: "Simulation time".into(),
                clocks: vec![],
                var_type: Fmi3VariableType::Float64 {
                    start: None,
                    unit: Some("s".into()),
                    derivative: None,
                    reinit: None,
                },
            },
            Fmi3Variable {
                name: "i_in".into(),
                value_reference: VR_MECH_I_IN,
                causality: Fmi3Causality::Input,
                variability: Fmi3Variability::Continuous,
                initial: None,
                description: "Armature current input".into(),
                clocks: vec![],
                var_type: Fmi3VariableType::Float64 {
                    start: Some(0.0),
                    unit: Some("A".into()),
                    derivative: None,
                    reinit: None,
                },
            },
            Fmi3Variable {
                name: "omega_out".into(),
                value_reference: VR_MECH_OMEGA_OUT,
                causality: Fmi3Causality::Output,
                variability: Fmi3Variability::Continuous,
                initial: Some(Fmi3Initial::Exact),
                description: "Rotor angular velocity".into(),
                clocks: vec![],
                var_type: Fmi3VariableType::Float64 {
                    start: Some(0.0),
                    unit: Some("rad/s".into()),
                    derivative: None,
                    reinit: None,
                },
            },
            Fmi3Variable {
                name: "der_omega".into(),
                value_reference: VR_MECH_DOMEGA_OUT,
                causality: Fmi3Causality::Local,
                variability: Fmi3Variability::Continuous,
                initial: Some(Fmi3Initial::Calculated),
                description: "Rotor angular acceleration".into(),
                clocks: vec![],
                var_type: Fmi3VariableType::Float64 {
                    start: None,
                    unit: Some("rad/s^2".into()),
                    derivative: Some(VR_MECH_OMEGA_OUT),
                    reinit: None,
                },
            },
        ],
        model_structure: Fmi3ModelStructure {
            outputs: vec![Fmi3StructureEntry {
                value_reference: VR_MECH_OMEGA_OUT,
                dependencies: vec![],
                dependencies_kind: vec![],
            }],
            continuous_state_derivatives: vec![Fmi3StructureEntry {
                value_reference: VR_MECH_DOMEGA_OUT,
                dependencies: vec![VR_MECH_OMEGA_OUT, VR_MECH_I_IN],
                dependencies_kind: vec!["dependent".into(), "dependent".into()],
            }],
            ..Fmi3ModelStructure::default()
        },
    }
}

#[derive(Debug, Clone)]
enum MotorFmuKind {
    Electrical,
    Thermal,
    Mechanical,
}

/// Concrete FMI 3.0 instance supporting BOTH `ModelExchange` and `CoSimulation`,
/// exact forward directional derivatives, clocks/events, and bit-exact state rollback.
#[derive(Debug, Clone)]
pub struct MotorDomainFmu3 {
    kind: MotorFmuKind,
    md: Fmi3ModelDescription,
    params: MotorCoupledParams,
    mode: Fmi3InterfaceMode,
    state: Fmi3State,
    time_s: f64,
    stop_time_s: Option<f64>,
    float_values: BTreeMap<u32, f64>,
    int_values: BTreeMap<u32, i32>,
    bool_values: BTreeMap<u32, bool>,
    clock_values: BTreeMap<u32, bool>,
    sensitivities: BTreeMap<(u32, u32), f64>,
    input_start: BTreeMap<u32, f64>,
    input_end: BTreeMap<u32, f64>,
    next_clock_time_s: f64,
    substeps: usize,
    use_interval_interp: bool,
    reject_step_once_above: Option<f64>,
}

impl MotorDomainFmu3 {
    pub fn electrical(params: MotorCoupledParams, mode: Fmi3InterfaceMode) -> Self {
        let include_me = mode == Fmi3InterfaceMode::ModelExchange;
        let include_cs = mode == Fmi3InterfaceMode::CoSimulation;
        let md = build_electrical_fmu3_md(&params, include_me, include_cs);
        let mut float_values = BTreeMap::new();
        float_values.insert(VR_ELEC_T_IN, params.t0_k);
        float_values.insert(VR_ELEC_OMEGA_IN, 0.0);
        float_values.insert(VR_ELEC_R0_PARAM, params.r0_ohm);
        float_values.insert(
            VR_ELEC_I_OUT,
            params.v_supply_v / r_of_t(&params, params.t0_k),
        );
        let mut int_values = BTreeMap::new();
        int_values.insert(VR_ELEC_TICK_COUNT, 0);
        let mut bool_values = BTreeMap::new();
        bool_values.insert(VR_ELEC_OVERCURRENT, false);
        let mut clock_values = BTreeMap::new();
        clock_values.insert(VR_ELEC_CLOCK, false);
        Self {
            kind: MotorFmuKind::Electrical,
            md,
            params,
            mode,
            state: Fmi3State::Instantiated,
            time_s: 0.0,
            stop_time_s: None,
            float_values,
            int_values,
            bool_values,
            clock_values,
            sensitivities: BTreeMap::new(),
            input_start: BTreeMap::from([(VR_ELEC_T_IN, params.t0_k), (VR_ELEC_OMEGA_IN, 0.0)]),
            input_end: BTreeMap::from([(VR_ELEC_T_IN, params.t0_k), (VR_ELEC_OMEGA_IN, 0.0)]),
            next_clock_time_s: params.clock_period_s,
            substeps: 8,
            use_interval_interp: false,
            reject_step_once_above: None,
        }
    }

    pub fn thermal(params: MotorCoupledParams, mode: Fmi3InterfaceMode) -> Self {
        let md = build_thermal_fmu3_md(&params);
        let mut float_values = BTreeMap::new();
        let i0 = params.v_supply_v / r_of_t(&params, params.t0_k);
        float_values.insert(VR_TH_I_IN, i0);
        float_values.insert(VR_TH_T_OUT, params.t0_k);
        float_values.insert(
            VR_TH_DT_OUT,
            (i0 * i0 * r_of_t(&params, params.t0_k)) / params.c_th_j_per_k,
        );
        Self {
            kind: MotorFmuKind::Thermal,
            md,
            params,
            mode,
            state: Fmi3State::Instantiated,
            time_s: 0.0,
            stop_time_s: None,
            float_values,
            int_values: BTreeMap::new(),
            bool_values: BTreeMap::new(),
            clock_values: BTreeMap::new(),
            sensitivities: BTreeMap::new(),
            input_start: BTreeMap::from([(VR_TH_I_IN, i0)]),
            input_end: BTreeMap::from([(VR_TH_I_IN, i0)]),
            next_clock_time_s: f64::INFINITY,
            substeps: 8,
            use_interval_interp: false,
            reject_step_once_above: None,
        }
    }

    pub fn mechanical(params: MotorCoupledParams, mode: Fmi3InterfaceMode) -> Self {
        let md = build_mechanical_fmu3_md(&params);
        let mut float_values = BTreeMap::new();
        let i0 = params.v_supply_v / r_of_t(&params, params.t0_k);
        float_values.insert(VR_MECH_I_IN, i0);
        float_values.insert(VR_MECH_OMEGA_OUT, 0.0);
        float_values.insert(
            VR_MECH_DOMEGA_OUT,
            (params.k_t_nm_per_a * i0 - params.load_torque_nm) / params.inertia_kg_m2,
        );
        Self {
            kind: MotorFmuKind::Mechanical,
            md,
            params,
            mode,
            state: Fmi3State::Instantiated,
            time_s: 0.0,
            stop_time_s: None,
            float_values,
            int_values: BTreeMap::new(),
            bool_values: BTreeMap::new(),
            clock_values: BTreeMap::new(),
            sensitivities: BTreeMap::new(),
            input_start: BTreeMap::from([(VR_MECH_I_IN, i0)]),
            input_end: BTreeMap::from([(VR_MECH_I_IN, i0)]),
            next_clock_time_s: f64::INFINITY,
            substeps: 8,
            use_interval_interp: false,
            reject_step_once_above: None,
        }
    }

    pub fn with_forced_step_rejection_above(mut self, max_h: f64) -> Self {
        self.reject_step_once_above = Some(max_h);
        self
    }

    fn refresh_outputs_and_sensitivities(&mut self) {
        match self.kind {
            MotorFmuKind::Electrical => {
                let t = *self
                    .float_values
                    .get(&VR_ELEC_T_IN)
                    .unwrap_or(&self.params.t0_k);
                let w = *self.float_values.get(&VR_ELEC_OMEGA_IN).unwrap_or(&0.0);
                let r = r_of_t(&self.params, t);
                let i = (self.params.v_supply_v - self.params.k_e_vs_per_rad * w) / r;
                self.float_values.insert(VR_ELEC_I_OUT, i);
                self.sensitivities.insert(
                    (VR_ELEC_I_OUT, VR_ELEC_T_IN),
                    -i * self.params.r0_ohm * self.params.alpha_per_k / r,
                );
                self.sensitivities.insert(
                    (VR_ELEC_I_OUT, VR_ELEC_OMEGA_IN),
                    -self.params.k_e_vs_per_rad / r,
                );
            }
            MotorFmuKind::Thermal => {
                let i = *self.float_values.get(&VR_TH_I_IN).unwrap_or(&0.0);
                let t = *self
                    .float_values
                    .get(&VR_TH_T_OUT)
                    .unwrap_or(&self.params.t0_k);
                let r = r_of_t(&self.params, t);
                let dt = (i * i * r - (t - self.params.t_amb_k) / self.params.r_th_k_per_w)
                    / self.params.c_th_j_per_k;
                self.float_values.insert(VR_TH_DT_OUT, dt);
            }
            MotorFmuKind::Mechanical => {
                let i = *self.float_values.get(&VR_MECH_I_IN).unwrap_or(&0.0);
                let w = *self.float_values.get(&VR_MECH_OMEGA_OUT).unwrap_or(&0.0);
                let dw = (self.params.k_t_nm_per_a * i
                    - self.params.damping_nms_per_rad * w
                    - self.params.load_torque_nm)
                    / self.params.inertia_kg_m2;
                self.float_values.insert(VR_MECH_DOMEGA_OUT, dw);
            }
        }
    }

    fn var_meta(&self, vr: u32) -> Result<&Fmi3Variable, String> {
        self.md
            .variables
            .iter()
            .find(|v| v.value_reference == vr)
            .ok_or_else(|| {
                format!(
                    "unknown FMI 3.0 valueReference {vr} in '{}'",
                    self.md.model_name
                )
            })
    }

    fn integrate_thermal_rk4(&self, t_start: f64, h: f64, i0: f64, i1: f64) -> (f64, f64) {
        let m = self.substeps.max(4);
        let ds = h / (m as f64);
        let mut temp = t_start;
        let mut sens = 0.0_f64;
        let p = &self.params;
        let rhs = |theta: f64, t_val: f64, s_val: f64| -> (f64, f64) {
            let cur = i0 + theta * (i1 - i0);
            let r = r_of_t(p, t_val);
            let dt = (cur * cur * r - (t_val - p.t_amb_k) / p.r_th_k_per_w) / p.c_th_j_per_k;
            let ds_dt = (2.0 * cur * r * theta
                + (cur * cur * p.r0_ohm * p.alpha_per_k - 1.0 / p.r_th_k_per_w) * s_val)
                / p.c_th_j_per_k;
            (dt, ds_dt)
        };
        for step in 0..m {
            let th0 = (step as f64) / (m as f64);
            let thm = ((step as f64) + 0.5) / (m as f64);
            let th1 = ((step + 1) as f64) / (m as f64);
            let (k1t, k1s) = rhs(th0, temp, sens);
            let (k2t, k2s) = rhs(thm, temp + 0.5 * ds * k1t, sens + 0.5 * ds * k1s);
            let (k3t, k3s) = rhs(thm, temp + 0.5 * ds * k2t, sens + 0.5 * ds * k2s);
            let (k4t, k4s) = rhs(th1, temp + ds * k3t, sens + ds * k3s);
            temp += (ds / 6.0) * (k1t + 2.0 * k2t + 2.0 * k3t + k4t);
            sens += (ds / 6.0) * (k1s + 2.0 * k2s + 2.0 * k3s + k4s);
        }
        (temp, sens)
    }

    fn integrate_mech_rk4(&self, w_start: f64, h: f64, i0: f64, i1: f64) -> (f64, f64) {
        let m = self.substeps.max(4);
        let ds = h / (m as f64);
        let mut w = w_start;
        let mut sens = 0.0_f64;
        let p = &self.params;
        let rhs = |theta: f64, w_val: f64, s_val: f64| -> (f64, f64) {
            let cur = i0 + theta * (i1 - i0);
            let dw = (p.k_t_nm_per_a * cur - p.damping_nms_per_rad * w_val - p.load_torque_nm)
                / p.inertia_kg_m2;
            let ds_dt = (p.k_t_nm_per_a * theta - p.damping_nms_per_rad * s_val) / p.inertia_kg_m2;
            (dw, ds_dt)
        };
        for step in 0..m {
            let th0 = (step as f64) / (m as f64);
            let thm = ((step as f64) + 0.5) / (m as f64);
            let th1 = ((step + 1) as f64) / (m as f64);
            let (k1w, k1s) = rhs(th0, w, sens);
            let (k2w, k2s) = rhs(thm, w + 0.5 * ds * k1w, sens + 0.5 * ds * k1s);
            let (k3w, k3s) = rhs(thm, w + 0.5 * ds * k2w, sens + 0.5 * ds * k2s);
            let (k4w, k4s) = rhs(th1, w + ds * k3w, sens + ds * k3s);
            w += (ds / 6.0) * (k1w + 2.0 * k2w + 2.0 * k3w + k4w);
            sens += (ds / 6.0) * (k1s + 2.0 * k2s + 2.0 * k3s + k4s);
        }
        (w, sens)
    }
}

impl Fmi3Instance for MotorDomainFmu3 {
    fn model_description(&self) -> &Fmi3ModelDescription {
        &self.md
    }

    fn state(&self) -> Fmi3State {
        self.state
    }

    fn interface_mode(&self) -> Fmi3InterfaceMode {
        self.mode
    }

    fn enter_initialization_mode(
        &mut self,
        _tolerance: Option<f64>,
        start_time: f64,
        stop_time: Option<f64>,
    ) -> Result<(), String> {
        require_state(
            &self.md.model_name,
            "enterInitializationMode",
            self.state,
            &[Fmi3State::Instantiated],
        )?;
        if !start_time.is_finite() {
            return Err("non-finite start_time in enterInitializationMode".into());
        }
        self.time_s = start_time;
        self.stop_time_s = stop_time;
        self.next_clock_time_s = start_time + self.params.clock_period_s;
        self.state = Fmi3State::InitializationMode;
        Ok(())
    }

    fn exit_initialization_mode(&mut self) -> Result<(), String> {
        require_state(
            &self.md.model_name,
            "exitInitializationMode",
            self.state,
            &[Fmi3State::InitializationMode],
        )?;
        self.refresh_outputs_and_sensitivities();
        self.state = match self.mode {
            Fmi3InterfaceMode::ModelExchange => Fmi3State::EventMode,
            Fmi3InterfaceMode::CoSimulation => Fmi3State::StepMode,
        };
        Ok(())
    }

    fn get_float64(&self, vrs: &[u32]) -> Result<Vec<f64>, String> {
        require_state(
            &self.md.model_name,
            "getFloat64",
            self.state,
            &[
                Fmi3State::InitializationMode,
                Fmi3State::EventMode,
                Fmi3State::ContinuousTimeMode,
                Fmi3State::StepMode,
                Fmi3State::Terminated,
            ],
        )?;
        let mut out = Vec::with_capacity(vrs.len());
        for &vr in vrs {
            let meta = self.var_meta(vr)?;
            if meta.causality == Fmi3Causality::Independent {
                out.push(self.time_s);
            } else if let Some(&v) = self.float_values.get(&vr) {
                out.push(v);
            } else {
                return Err(format!("VR {vr} ('{}') is not Float64", meta.name));
            }
        }
        Ok(out)
    }

    fn set_float64(&mut self, vrs: &[u32], vals: &[f64]) -> Result<(), String> {
        require_state(
            &self.md.model_name,
            "setFloat64",
            self.state,
            &[
                Fmi3State::Instantiated,
                Fmi3State::InitializationMode,
                Fmi3State::EventMode,
                Fmi3State::ContinuousTimeMode,
                Fmi3State::StepMode,
            ],
        )?;
        if vrs.len() != vals.len() {
            return Err("setFloat64 vrs/vals length mismatch".into());
        }
        for (&vr, &val) in vrs.iter().zip(vals.iter()) {
            if !val.is_finite() {
                return Err(format!("non-finite Float64 value for VR {vr}"));
            }
            let meta = self.var_meta(vr)?;
            if !matches!(meta.var_type, Fmi3VariableType::Float64 { .. }) {
                return Err(format!("VR {vr} ('{}') is not Float64", meta.name));
            }
            if meta.causality == Fmi3Causality::Parameter
                && meta.variability == Fmi3Variability::Fixed
                && !matches!(
                    self.state,
                    Fmi3State::Instantiated | Fmi3State::InitializationMode
                )
            {
                return Err(format!(
                    "FMI3_ILLEGAL_WRITE[{}]: cannot modify fixed parameter '{}' in state {:?}",
                    self.md.model_name, meta.name, self.state
                ));
            }
            if meta.causality == Fmi3Causality::Output
                || meta.causality == Fmi3Causality::Independent
            {
                return Err(format!(
                    "FMI3_ILLEGAL_WRITE[{}]: variable '{}' is read-only",
                    self.md.model_name, meta.name
                ));
            }
            let is_input = meta.causality == Fmi3Causality::Input;
            self.float_values.insert(vr, val);
            if is_input {
                self.input_start.insert(vr, val);
                self.input_end.insert(vr, val);
            }
            if matches!(self.kind, MotorFmuKind::Electrical) && vr == VR_ELEC_R0_PARAM {
                self.params.r0_ohm = val;
            }
        }
        self.use_interval_interp = false;
        self.refresh_outputs_and_sensitivities();
        Ok(())
    }

    fn set_float64_interval(
        &mut self,
        vrs: &[u32],
        u_start: &[f64],
        u_end: &[f64],
    ) -> Result<(), String> {
        if vrs.len() != u_start.len() || vrs.len() != u_end.len() {
            return Err("set_float64_interval length mismatch".into());
        }
        self.set_float64(vrs, u_end)?;
        for (&vr, &us) in vrs.iter().zip(u_start.iter()) {
            if !us.is_finite() {
                return Err(format!("non-finite u_start for VR {vr}"));
            }
            self.input_start.insert(vr, us);
        }
        self.use_interval_interp = true;
        Ok(())
    }

    fn get_int32(&self, vrs: &[u32]) -> Result<Vec<i32>, String> {
        require_state(
            &self.md.model_name,
            "getInt32",
            self.state,
            &[
                Fmi3State::InitializationMode,
                Fmi3State::EventMode,
                Fmi3State::ContinuousTimeMode,
                Fmi3State::StepMode,
                Fmi3State::Terminated,
            ],
        )?;
        let mut out = Vec::with_capacity(vrs.len());
        for &vr in vrs {
            let v = self
                .int_values
                .get(&vr)
                .copied()
                .ok_or_else(|| format!("VR {vr} is not Int32"))?;
            out.push(v);
        }
        Ok(out)
    }

    fn set_int32(&mut self, vrs: &[u32], vals: &[i32]) -> Result<(), String> {
        require_state(
            &self.md.model_name,
            "setInt32",
            self.state,
            &[
                Fmi3State::Instantiated,
                Fmi3State::InitializationMode,
                Fmi3State::EventMode,
            ],
        )?;
        if vrs.len() != vals.len() {
            return Err("setInt32 length mismatch".into());
        }
        for (&vr, &val) in vrs.iter().zip(vals.iter()) {
            let meta = self.var_meta(vr)?;
            if !matches!(meta.var_type, Fmi3VariableType::Int32 { .. }) {
                return Err(format!("VR {vr} is not Int32"));
            }
            self.int_values.insert(vr, val);
        }
        Ok(())
    }

    fn get_boolean(&self, vrs: &[u32]) -> Result<Vec<bool>, String> {
        require_state(
            &self.md.model_name,
            "getBoolean",
            self.state,
            &[
                Fmi3State::InitializationMode,
                Fmi3State::EventMode,
                Fmi3State::ContinuousTimeMode,
                Fmi3State::StepMode,
                Fmi3State::Terminated,
            ],
        )?;
        let mut out = Vec::with_capacity(vrs.len());
        for &vr in vrs {
            let v = self
                .bool_values
                .get(&vr)
                .copied()
                .ok_or_else(|| format!("VR {vr} is not Boolean"))?;
            out.push(v);
        }
        Ok(out)
    }

    fn set_boolean(&mut self, vrs: &[u32], vals: &[bool]) -> Result<(), String> {
        require_state(
            &self.md.model_name,
            "setBoolean",
            self.state,
            &[
                Fmi3State::Instantiated,
                Fmi3State::InitializationMode,
                Fmi3State::EventMode,
            ],
        )?;
        if vrs.len() != vals.len() {
            return Err("setBoolean length mismatch".into());
        }
        for (&vr, &val) in vrs.iter().zip(vals.iter()) {
            let meta = self.var_meta(vr)?;
            if !matches!(meta.var_type, Fmi3VariableType::Boolean { .. }) {
                return Err(format!("VR {vr} is not Boolean"));
            }
            self.bool_values.insert(vr, val);
        }
        Ok(())
    }

    fn get_clock(&self, vrs: &[u32]) -> Result<Vec<bool>, String> {
        require_state(
            &self.md.model_name,
            "getClock",
            self.state,
            &[Fmi3State::EventMode, Fmi3State::StepMode],
        )?;
        let mut out = Vec::with_capacity(vrs.len());
        for &vr in vrs {
            let v = self
                .clock_values
                .get(&vr)
                .copied()
                .ok_or_else(|| format!("VR {vr} is not a Clock"))?;
            out.push(v);
        }
        Ok(out)
    }

    fn set_clock(&mut self, vrs: &[u32], vals: &[bool]) -> Result<(), String> {
        require_state(
            &self.md.model_name,
            "setClock",
            self.state,
            &[Fmi3State::EventMode, Fmi3State::StepMode],
        )?;
        if vrs.len() != vals.len() {
            return Err("setClock length mismatch".into());
        }
        for (&vr, &val) in vrs.iter().zip(vals.iter()) {
            let meta = self.var_meta(vr)?;
            if !matches!(meta.var_type, Fmi3VariableType::Clock { .. }) {
                return Err(format!("VR {vr} is not a Clock"));
            }
            self.clock_values.insert(vr, val);
        }
        Ok(())
    }

    fn get_directional_derivative(
        &self,
        unknown_vrs: &[u32],
        known_vrs: &[u32],
        seed: &[f64],
    ) -> Result<Vec<f64>, String> {
        require_state(
            &self.md.model_name,
            "getDirectionalDerivative",
            self.state,
            &[
                Fmi3State::InitializationMode,
                Fmi3State::EventMode,
                Fmi3State::ContinuousTimeMode,
                Fmi3State::StepMode,
            ],
        )?;
        if known_vrs.len() != seed.len() {
            return Err("getDirectionalDerivative known_vrs/seed length mismatch".into());
        }
        let mut out = Vec::with_capacity(unknown_vrs.len());
        for &u in unknown_vrs {
            let mut sum = 0.0_f64;
            for (&k, &s) in known_vrs.iter().zip(seed.iter()) {
                let d = self.sensitivities.get(&(u, k)).copied().unwrap_or(0.0);
                sum += d * s;
            }
            out.push(sum);
        }
        Ok(out)
    }

    fn get_fmu_state(&self) -> Result<Fmi3StateSnapshot, String> {
        require_state(
            &self.md.model_name,
            "getFMUState",
            self.state,
            &[
                Fmi3State::InitializationMode,
                Fmi3State::EventMode,
                Fmi3State::ContinuousTimeMode,
                Fmi3State::StepMode,
                Fmi3State::Terminated,
            ],
        )?;
        let continuous_states = match self.kind {
            MotorFmuKind::Electrical => vec![],
            MotorFmuKind::Thermal => vec![*self.float_values.get(&VR_TH_T_OUT).unwrap_or(&0.0)],
            MotorFmuKind::Mechanical => {
                vec![*self.float_values.get(&VR_MECH_OMEGA_OUT).unwrap_or(&0.0)]
            }
        };
        Ok(Fmi3StateSnapshot {
            model_name: self.md.model_name.clone(),
            state: self.state,
            time_s: self.time_s,
            stop_time_s: self.stop_time_s,
            float_values: self.float_values.clone(),
            int_values: self.int_values.clone(),
            bool_values: self.bool_values.clone(),
            clock_values: self.clock_values.clone(),
            sensitivities: self.sensitivities.clone(),
            input_start: self.input_start.clone(),
            input_end: self.input_end.clone(),
            continuous_states,
            next_clock_time_s: self.next_clock_time_s,
        })
    }

    fn set_fmu_state(&mut self, snap: &Fmi3StateSnapshot) -> Result<(), String> {
        require_state(
            &self.md.model_name,
            "setFMUState",
            self.state,
            &[
                Fmi3State::InitializationMode,
                Fmi3State::EventMode,
                Fmi3State::ContinuousTimeMode,
                Fmi3State::StepMode,
                Fmi3State::Terminated,
            ],
        )?;
        if snap.model_name != self.md.model_name {
            return Err(format!(
                "FMI3_SNAPSHOT_MISMATCH: expected '{}', got '{}'",
                self.md.model_name, snap.model_name
            ));
        }
        self.state = snap.state;
        self.time_s = snap.time_s;
        self.stop_time_s = snap.stop_time_s;
        self.float_values = snap.float_values.clone();
        self.int_values = snap.int_values.clone();
        self.bool_values = snap.bool_values.clone();
        self.clock_values = snap.clock_values.clone();
        self.sensitivities = snap.sensitivities.clone();
        self.input_start = snap.input_start.clone();
        self.input_end = snap.input_end.clone();
        self.next_clock_time_s = snap.next_clock_time_s;
        Ok(())
    }

    fn set_time(&mut self, time_s: f64) -> Result<(), String> {
        require_mode(
            &self.md.model_name,
            "setTime",
            self.mode,
            Fmi3InterfaceMode::ModelExchange,
        )?;
        require_state(
            &self.md.model_name,
            "setTime",
            self.state,
            &[Fmi3State::EventMode, Fmi3State::ContinuousTimeMode],
        )?;
        if !time_s.is_finite() {
            return Err("non-finite time in setTime".into());
        }
        self.time_s = time_s;
        Ok(())
    }

    fn set_continuous_states(&mut self, states: &[f64]) -> Result<(), String> {
        require_mode(
            &self.md.model_name,
            "setContinuousStates",
            self.mode,
            Fmi3InterfaceMode::ModelExchange,
        )?;
        require_state(
            &self.md.model_name,
            "setContinuousStates",
            self.state,
            &[Fmi3State::ContinuousTimeMode],
        )?;
        match self.kind {
            MotorFmuKind::Electrical => {
                if !states.is_empty() {
                    return Err("ElectricalArmatureFmu has 0 continuous states".into());
                }
            }
            MotorFmuKind::Thermal => {
                if states.len() != 1 || !states[0].is_finite() {
                    return Err("ThermalWindingFmu expects 1 finite continuous state".into());
                }
                self.float_values.insert(VR_TH_T_OUT, states[0]);
            }
            MotorFmuKind::Mechanical => {
                if states.len() != 1 || !states[0].is_finite() {
                    return Err("MechanicalRotorFmu expects 1 finite continuous state".into());
                }
                self.float_values.insert(VR_MECH_OMEGA_OUT, states[0]);
            }
        }
        self.refresh_outputs_and_sensitivities();
        Ok(())
    }

    fn get_continuous_states(&self) -> Result<Vec<f64>, String> {
        require_mode(
            &self.md.model_name,
            "getContinuousStates",
            self.mode,
            Fmi3InterfaceMode::ModelExchange,
        )?;
        require_state(
            &self.md.model_name,
            "getContinuousStates",
            self.state,
            &[Fmi3State::EventMode, Fmi3State::ContinuousTimeMode],
        )?;
        Ok(match self.kind {
            MotorFmuKind::Electrical => vec![],
            MotorFmuKind::Thermal => vec![*self.float_values.get(&VR_TH_T_OUT).unwrap_or(&0.0)],
            MotorFmuKind::Mechanical => {
                vec![*self.float_values.get(&VR_MECH_OMEGA_OUT).unwrap_or(&0.0)]
            }
        })
    }

    fn get_continuous_state_derivatives(&self) -> Result<Vec<f64>, String> {
        require_mode(
            &self.md.model_name,
            "getContinuousStateDerivatives",
            self.mode,
            Fmi3InterfaceMode::ModelExchange,
        )?;
        require_state(
            &self.md.model_name,
            "getContinuousStateDerivatives",
            self.state,
            &[Fmi3State::ContinuousTimeMode],
        )?;
        Ok(match self.kind {
            MotorFmuKind::Electrical => vec![],
            MotorFmuKind::Thermal => vec![*self.float_values.get(&VR_TH_DT_OUT).unwrap_or(&0.0)],
            MotorFmuKind::Mechanical => {
                vec![*self.float_values.get(&VR_MECH_DOMEGA_OUT).unwrap_or(&0.0)]
            }
        })
    }

    fn get_event_indicators(&self) -> Result<Vec<f64>, String> {
        require_mode(
            &self.md.model_name,
            "getEventIndicators",
            self.mode,
            Fmi3InterfaceMode::ModelExchange,
        )?;
        require_state(
            &self.md.model_name,
            "getEventIndicators",
            self.state,
            &[Fmi3State::ContinuousTimeMode],
        )?;
        Ok(match self.kind {
            MotorFmuKind::Electrical => {
                let i = *self.float_values.get(&VR_ELEC_I_OUT).unwrap_or(&0.0);
                vec![i.abs() - self.params.overcurrent_limit_a]
            }
            _ => vec![],
        })
    }

    fn enter_event_mode(&mut self) -> Result<(), String> {
        require_state(
            &self.md.model_name,
            "enterEventMode",
            self.state,
            &[Fmi3State::ContinuousTimeMode, Fmi3State::StepMode],
        )?;
        self.state = Fmi3State::EventMode;
        Ok(())
    }

    fn enter_continuous_time_mode(&mut self) -> Result<(), String> {
        require_mode(
            &self.md.model_name,
            "enterContinuousTimeMode",
            self.mode,
            Fmi3InterfaceMode::ModelExchange,
        )?;
        require_state(
            &self.md.model_name,
            "enterContinuousTimeMode",
            self.state,
            &[Fmi3State::EventMode],
        )?;
        self.state = Fmi3State::ContinuousTimeMode;
        Ok(())
    }

    fn update_discrete_states(&mut self) -> Result<Fmi3EventUpdateInfo, String> {
        require_state(
            &self.md.model_name,
            "updateDiscreteStates",
            self.state,
            &[Fmi3State::EventMode],
        )?;
        if matches!(self.kind, MotorFmuKind::Electrical) {
            if self.time_s + 1e-12 >= self.next_clock_time_s {
                self.clock_values.insert(VR_ELEC_CLOCK, true);
                let cnt = self
                    .int_values
                    .get(&VR_ELEC_TICK_COUNT)
                    .copied()
                    .unwrap_or(0)
                    + 1;
                self.int_values.insert(VR_ELEC_TICK_COUNT, cnt);
                let i = self
                    .float_values
                    .get(&VR_ELEC_I_OUT)
                    .copied()
                    .unwrap_or(0.0);
                if i.abs() > self.params.overcurrent_limit_a {
                    self.bool_values.insert(VR_ELEC_OVERCURRENT, true);
                }
                self.next_clock_time_s += self.params.clock_period_s;
            } else {
                self.clock_values.insert(VR_ELEC_CLOCK, false);
            }
            return Ok(Fmi3EventUpdateInfo {
                discrete_states_need_update: false,
                terminate_simulation: false,
                nominals_of_continuous_states_changed: false,
                values_of_continuous_states_changed: false,
                next_event_time: Some(self.next_clock_time_s),
            });
        }
        Ok(Fmi3EventUpdateInfo {
            discrete_states_need_update: false,
            terminate_simulation: false,
            nominals_of_continuous_states_changed: false,
            values_of_continuous_states_changed: false,
            next_event_time: None,
        })
    }

    fn enter_step_mode(&mut self) -> Result<(), String> {
        require_mode(
            &self.md.model_name,
            "enterStepMode",
            self.mode,
            Fmi3InterfaceMode::CoSimulation,
        )?;
        require_state(
            &self.md.model_name,
            "enterStepMode",
            self.state,
            &[Fmi3State::EventMode],
        )?;
        self.state = Fmi3State::StepMode;
        Ok(())
    }

    fn do_step(
        &mut self,
        current_comm_point: f64,
        comm_step_size: f64,
        _no_set_fmu_state_prior: bool,
    ) -> Result<Fmi3DoStepResult, String> {
        require_mode(
            &self.md.model_name,
            "doStep",
            self.mode,
            Fmi3InterfaceMode::CoSimulation,
        )?;
        require_state(
            &self.md.model_name,
            "doStep",
            self.state,
            &[Fmi3State::StepMode],
        )?;
        if !comm_step_size.is_finite() || comm_step_size <= 0.0 {
            return Err(format!("invalid comm_step_size {comm_step_size}"));
        }
        if (current_comm_point - self.time_s).abs() > 1e-9 {
            return Err(format!(
                "doStep time mismatch in '{}': expected {}, got {current_comm_point}",
                self.md.model_name, self.time_s
            ));
        }
        if let Some(max_h) = self.reject_step_once_above {
            if comm_step_size > max_h {
                return Ok(Fmi3DoStepResult {
                    event_handling_needed: false,
                    terminate_simulation: false,
                    early_return: true,
                    last_successful_time: self.time_s,
                });
            }
        }
        match self.kind {
            MotorFmuKind::Electrical => {
                self.refresh_outputs_and_sensitivities();
                self.time_s += comm_step_size;
                let mut event_needed = false;
                if self.time_s + 1e-12 >= self.next_clock_time_s {
                    event_needed = true;
                }
                Ok(Fmi3DoStepResult {
                    event_handling_needed: event_needed,
                    terminate_simulation: false,
                    early_return: false,
                    last_successful_time: self.time_s,
                })
            }
            MotorFmuKind::Thermal => {
                let t0 = *self
                    .float_values
                    .get(&VR_TH_T_OUT)
                    .unwrap_or(&self.params.t0_k);
                let i1 = *self.float_values.get(&VR_TH_I_IN).unwrap_or(&0.0);
                let i0 = if self.use_interval_interp {
                    *self.input_start.get(&VR_TH_I_IN).unwrap_or(&i1)
                } else {
                    i1
                };
                let (t1, sens) = self.integrate_thermal_rk4(t0, comm_step_size, i0, i1);
                if !t1.is_finite() {
                    return Ok(Fmi3DoStepResult {
                        event_handling_needed: false,
                        terminate_simulation: false,
                        early_return: true,
                        last_successful_time: self.time_s,
                    });
                }
                self.float_values.insert(VR_TH_T_OUT, t1);
                self.sensitivities.insert((VR_TH_T_OUT, VR_TH_I_IN), sens);
                self.time_s += comm_step_size;
                self.refresh_outputs_and_sensitivities();
                Ok(Fmi3DoStepResult {
                    event_handling_needed: false,
                    terminate_simulation: false,
                    early_return: false,
                    last_successful_time: self.time_s,
                })
            }
            MotorFmuKind::Mechanical => {
                let w0 = *self.float_values.get(&VR_MECH_OMEGA_OUT).unwrap_or(&0.0);
                let i1 = *self.float_values.get(&VR_MECH_I_IN).unwrap_or(&0.0);
                let i0 = if self.use_interval_interp {
                    *self.input_start.get(&VR_MECH_I_IN).unwrap_or(&i1)
                } else {
                    i1
                };
                let (w1, sens) = self.integrate_mech_rk4(w0, comm_step_size, i0, i1);
                if !w1.is_finite() {
                    return Ok(Fmi3DoStepResult {
                        event_handling_needed: false,
                        terminate_simulation: false,
                        early_return: true,
                        last_successful_time: self.time_s,
                    });
                }
                self.float_values.insert(VR_MECH_OMEGA_OUT, w1);
                self.sensitivities
                    .insert((VR_MECH_OMEGA_OUT, VR_MECH_I_IN), sens);
                self.time_s += comm_step_size;
                self.refresh_outputs_and_sensitivities();
                Ok(Fmi3DoStepResult {
                    event_handling_needed: false,
                    terminate_simulation: false,
                    early_return: false,
                    last_successful_time: self.time_s,
                })
            }
        }
    }

    fn terminate(&mut self) -> Result<(), String> {
        require_state(
            &self.md.model_name,
            "terminate",
            self.state,
            &[
                Fmi3State::EventMode,
                Fmi3State::ContinuousTimeMode,
                Fmi3State::StepMode,
            ],
        )?;
        self.state = Fmi3State::Terminated;
        Ok(())
    }

    fn free_instance(&mut self) -> Result<(), String> {
        require_state(
            &self.md.model_name,
            "freeInstance",
            self.state,
            &[Fmi3State::Terminated],
        )?;
        self.state = Fmi3State::Freed;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 4. General Coupled Multi-FMU Co-Simulation Master
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fmi3CouplingScheme {
    Jacobi,
    GaussSeidel,
    ImplicitWaveformRelaxation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fmi3PortLink {
    pub src_fmu: usize,
    pub src_vr: u32,
    pub dst_fmu: usize,
    pub dst_vr: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fmi3MasterConfig {
    pub scheme: Fmi3CouplingScheme,
    pub t_start: f64,
    pub t_end: f64,
    pub h_init: f64,
    pub h_min: f64,
    pub h_max: f64,
    pub newton_tol: f64,
    pub max_newton_iters: usize,
    /// If `Some(tol)`, enables step-doubling adaptive error control using `get_fmu_state` / `set_fmu_state` rollback.
    pub adaptive_tol: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fmi3MasterSample {
    pub time_s: f64,
    pub link_values: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fmi3MasterReport {
    pub scheme: Fmi3CouplingScheme,
    pub steps_accepted: usize,
    pub steps_rejected: usize,
    pub rollbacks: usize,
    pub newton_iterations: usize,
    pub directional_derivative_evals: usize,
    pub max_interface_residual: f64,
    pub samples: Vec<Fmi3MasterSample>,
}

fn solve_dense_linear(a: &[Vec<f64>], b: &[f64]) -> Result<Vec<f64>, String> {
    let n = b.len();
    let mut mat = a.to_vec();
    let mut rhs = b.to_vec();
    for col in 0..n {
        let mut pivot = col;
        let mut best = mat[col][col].abs();
        for (r, row) in mat.iter().enumerate().skip(col + 1) {
            if row[col].abs() > best {
                best = row[col].abs();
                pivot = r;
            }
        }
        if !best.is_finite() || best < 1e-15 {
            return Err("singular coupling Jacobian in FMI 3.0 master".into());
        }
        if pivot != col {
            mat.swap(col, pivot);
            rhs.swap(col, pivot);
        }
        let diag = mat[col][col];
        for r in (col + 1)..n {
            let fac = mat[r][col] / diag;
            mat[r][col] = 0.0;
            for c in (col + 1)..n {
                mat[r][c] -= fac * mat[col][c];
            }
            rhs[r] -= fac * rhs[col];
        }
    }
    let mut x = vec![0.0_f64; n];
    for r in (0..n).rev() {
        let mut sum = rhs[r];
        for c in (r + 1)..n {
            sum -= mat[r][c] * x[c];
        }
        x[r] = sum / mat[r][r];
        if !x[r].is_finite() {
            return Err("non-finite Newton update in FMI 3.0 master".into());
        }
    }
    Ok(x)
}

struct ImplicitStepOutcome {
    y_final: Vec<f64>,
    newton_iters: usize,
    dir_evals: usize,
    residual: f64,
}

#[derive(Default)]
struct IntervalInputBatch {
    vrs: Vec<u32>,
    u_start: Vec<f64>,
    u_end: Vec<f64>,
}

pub struct CoupledFmiMaster {
    fmus: Vec<Box<dyn Fmi3Instance>>,
    links: Vec<Fmi3PortLink>,
}

impl CoupledFmiMaster {
    pub fn new(fmus: Vec<Box<dyn Fmi3Instance>>, links: Vec<Fmi3PortLink>) -> Result<Self, String> {
        if fmus.is_empty() {
            return Err("CoupledFmiMaster requires at least 1 FMU".into());
        }
        for l in &links {
            if l.src_fmu >= fmus.len() || l.dst_fmu >= fmus.len() {
                return Err("Fmi3PortLink FMU index out of bounds".into());
            }
        }
        Ok(Self { fmus, links })
    }

    fn read_link_outputs(&self) -> Result<Vec<f64>, String> {
        let mut out = Vec::with_capacity(self.links.len());
        for l in &self.links {
            out.push(self.fmus[l.src_fmu].get_float64(&[l.src_vr])?[0]);
        }
        Ok(out)
    }

    fn write_link_inputs_interval(&mut self, u0: &[f64], u1: &[f64]) -> Result<(), String> {
        let mut per_fmu: BTreeMap<usize, IntervalInputBatch> = BTreeMap::new();
        for (idx, l) in self.links.iter().enumerate() {
            let entry = per_fmu.entry(l.dst_fmu).or_default();
            entry.vrs.push(l.dst_vr);
            entry.u_start.push(u0[idx]);
            entry.u_end.push(u1[idx]);
        }
        for (fmu_idx, batch) in per_fmu {
            self.fmus[fmu_idx].set_float64_interval(&batch.vrs, &batch.u_start, &batch.u_end)?;
        }
        Ok(())
    }

    fn write_link_inputs_zoh(&mut self, u: &[f64]) -> Result<(), String> {
        let mut per_fmu: BTreeMap<usize, (Vec<u32>, Vec<f64>)> = BTreeMap::new();
        for (idx, l) in self.links.iter().enumerate() {
            let entry = per_fmu.entry(l.dst_fmu).or_default();
            entry.0.push(l.dst_vr);
            entry.1.push(u[idx]);
        }
        for (fmu_idx, (vrs, vals)) in per_fmu {
            self.fmus[fmu_idx].set_float64(&vrs, &vals)?;
        }
        Ok(())
    }

    fn snapshot_all(&self) -> Result<Vec<Fmi3StateSnapshot>, String> {
        self.fmus.iter().map(|f| f.get_fmu_state()).collect()
    }

    fn restore_all(&mut self, snaps: &[Fmi3StateSnapshot]) -> Result<(), String> {
        for (f, s) in self.fmus.iter_mut().zip(snaps.iter()) {
            f.set_fmu_state(s)?;
        }
        Ok(())
    }

    /// Perform one Jacobian-assisted implicit waveform-relaxation step of length `h` starting
    /// from the current state (which is rolled back automatically if Newton fails or any FMU
    /// signals `early_return`).
    fn try_implicit_step(
        &mut self,
        t_cur: f64,
        h: f64,
        u0: &[f64],
        cfg: &Fmi3MasterConfig,
        snaps: &[Fmi3StateSnapshot],
        rollbacks: &mut usize,
    ) -> Result<Option<ImplicitStepOutcome>, String> {
        let p = self.links.len();
        let mut u1 = u0.to_vec();
        let mut dir_evals = 0usize;

        for iter in 0..cfg.max_newton_iters {
            let newton_iters = iter + 1;
            if iter > 0 {
                self.restore_all(snaps)?;
                *rollbacks += 1;
            }
            self.write_link_inputs_interval(u0, &u1)?;
            let mut early = false;
            for f in &mut self.fmus {
                let res = f.do_step(t_cur, h, false)?;
                if res.early_return || res.terminate_simulation {
                    early = true;
                    break;
                }
            }
            if early {
                self.restore_all(snaps)?;
                *rollbacks += 1;
                return Ok(None);
            }

            let y1 = self.read_link_outputs()?;
            let mut residual = vec![0.0_f64; p];
            let mut res_norm = 0.0_f64;
            for k in 0..p {
                residual[k] = u1[k] - y1[k];
                if !residual[k].is_finite() {
                    self.restore_all(snaps)?;
                    *rollbacks += 1;
                    return Ok(None);
                }
                res_norm = res_norm.max(residual[k].abs());
            }
            let last_res = res_norm;

            // Assemble exact coupling Jacobian J_R = I - C * (dY / dU_1) via FMI 3.0 directional derivatives
            let mut jac = vec![vec![0.0_f64; p]; p];
            for (r, row) in jac.iter_mut().enumerate() {
                row[r] = 1.0;
            }
            for col in 0..p {
                let dst_fmu = self.links[col].dst_fmu;
                let dst_vr = self.links[col].dst_vr;
                for (row, l_row) in self.links.iter().enumerate() {
                    if l_row.src_fmu == dst_fmu {
                        let d = self.fmus[dst_fmu].get_directional_derivative(
                            &[l_row.src_vr],
                            &[dst_vr],
                            &[1.0],
                        )?;
                        dir_evals += 1;
                        jac[row][col] -= d[0];
                    }
                }
            }

            let neg_r: Vec<f64> = residual.iter().map(|v| -v).collect();
            let du = match solve_dense_linear(&jac, &neg_r) {
                Ok(d) => d,
                Err(_) => {
                    self.restore_all(snaps)?;
                    *rollbacks += 1;
                    return Ok(None);
                }
            };
            let mut du_norm = 0.0_f64;
            for k in 0..p {
                u1[k] += du[k];
                du_norm = du_norm.max(du[k].abs() / (1.0 + u1[k].abs()));
            }
            if res_norm <= cfg.newton_tol && du_norm <= cfg.newton_tol * 10.0 {
                // Re-apply converged endpoint input so outputs match u1 strictly to machine precision
                self.restore_all(snaps)?;
                *rollbacks += 1;
                self.write_link_inputs_interval(u0, &u1)?;
                for f in &mut self.fmus {
                    let res = f.do_step(t_cur, h, false)?;
                    if res.early_return {
                        self.restore_all(snaps)?;
                        *rollbacks += 1;
                        return Ok(None);
                    }
                }
                let y_final = self.read_link_outputs()?;
                let final_r = (0..p)
                    .map(|k| (u1[k] - y_final[k]).abs())
                    .fold(0.0_f64, f64::max);
                return Ok(Some(ImplicitStepOutcome {
                    y_final,
                    newton_iters,
                    dir_evals,
                    residual: final_r.min(last_res),
                }));
            }
        }
        self.restore_all(snaps)?;
        *rollbacks += 1;
        Ok(None)
    }

    pub fn run(&mut self, cfg: &Fmi3MasterConfig) -> Result<Fmi3MasterReport, String> {
        if !cfg.t_end.is_finite()
            || !cfg.t_start.is_finite()
            || cfg.t_end <= cfg.t_start
            || cfg.h_init <= 0.0
            || cfg.h_min <= 0.0
        {
            return Err("invalid Fmi3MasterConfig".into());
        }
        for f in &mut self.fmus {
            f.enter_initialization_mode(Some(cfg.newton_tol), cfg.t_start, Some(cfg.t_end))?;
        }
        // Converge consistent t = t_start algebraic links before exiting initialization
        for _ in 0..16 {
            let u = self.read_link_outputs()?;
            self.write_link_inputs_zoh(&u)?;
            let y = self.read_link_outputs()?;
            let err = u
                .iter()
                .zip(y.iter())
                .map(|(a, b)| (a - b).abs())
                .fold(0.0_f64, f64::max);
            if err <= 1e-12 {
                break;
            }
        }
        for f in &mut self.fmus {
            f.exit_initialization_mode()?;
        }

        let mut t = cfg.t_start;
        let mut h = cfg.h_init.min(cfg.h_max).min(cfg.t_end - cfg.t_start);
        let mut steps_accepted = 0usize;
        let mut steps_rejected = 0usize;
        let mut rollbacks = 0usize;
        let mut newton_iterations = 0usize;
        let mut directional_derivative_evals = 0usize;
        let mut max_interface_residual = 0.0_f64;
        let mut samples = vec![Fmi3MasterSample {
            time_s: t,
            link_values: self.read_link_outputs()?,
        }];

        while t < cfg.t_end - 1e-13 {
            let h_try = h.min(cfg.t_end - t);
            match cfg.scheme {
                Fmi3CouplingScheme::Jacobi => {
                    let u = self.read_link_outputs()?;
                    self.write_link_inputs_zoh(&u)?;
                    for f in &mut self.fmus {
                        let _ = f.do_step(t, h_try, false)?;
                    }
                    let y = self.read_link_outputs()?;
                    let err = u
                        .iter()
                        .zip(y.iter())
                        .map(|(a, b)| (a - b).abs())
                        .fold(0.0_f64, f64::max);
                    max_interface_residual = max_interface_residual.max(err);
                    t += h_try;
                    steps_accepted += 1;
                    samples.push(Fmi3MasterSample {
                        time_s: t,
                        link_values: y,
                    });
                }
                Fmi3CouplingScheme::GaussSeidel => {
                    let mut u = self.read_link_outputs()?;
                    for f_idx in 0..self.fmus.len() {
                        let mut vrs = Vec::new();
                        let mut vals = Vec::new();
                        for (k, l) in self.links.iter().enumerate() {
                            if l.dst_fmu == f_idx {
                                vrs.push(l.dst_vr);
                                vals.push(u[k]);
                            }
                        }
                        if !vrs.is_empty() {
                            self.fmus[f_idx].set_float64(&vrs, &vals)?;
                        }
                        let _ = self.fmus[f_idx].do_step(t, h_try, false)?;
                        for (k, l) in self.links.iter().enumerate() {
                            if l.src_fmu == f_idx {
                                u[k] = self.fmus[f_idx].get_float64(&[l.src_vr])?[0];
                            }
                        }
                    }
                    let y = self.read_link_outputs()?;
                    t += h_try;
                    steps_accepted += 1;
                    samples.push(Fmi3MasterSample {
                        time_s: t,
                        link_values: y,
                    });
                }
                Fmi3CouplingScheme::ImplicitWaveformRelaxation => {
                    let snaps = self.snapshot_all()?;
                    let u0 = self.read_link_outputs()?;
                    let full =
                        self.try_implicit_step(t, h_try, &u0, cfg, &snaps, &mut rollbacks)?;
                    let Some(full_out) = full else {
                        steps_rejected += 1;
                        h = (0.5 * h_try).max(cfg.h_min);
                        if h_try <= cfg.h_min * 1.01 {
                            return Err(format!(
                                "ImplicitWaveformRelaxation failed at t={t:.4e} with h_min={:.4e}",
                                cfg.h_min
                            ));
                        }
                        continue;
                    };
                    let (y_full, res_f) = (full_out.y_final, full_out.residual);
                    newton_iterations += full_out.newton_iters;
                    directional_derivative_evals += full_out.dir_evals;

                    if let Some(atol) = cfg.adaptive_tol {
                        self.restore_all(&snaps)?;
                        rollbacks += 1;
                        let h_half = 0.5 * h_try;
                        let half1 =
                            self.try_implicit_step(t, h_half, &u0, cfg, &snaps, &mut rollbacks)?;
                        let Some(mid_out) = half1 else {
                            steps_rejected += 1;
                            h = h_half.max(cfg.h_min);
                            continue;
                        };
                        let (y_mid, res_1) = (mid_out.y_final, mid_out.residual);
                        newton_iterations += mid_out.newton_iters;
                        directional_derivative_evals += mid_out.dir_evals;

                        let snaps_mid = self.snapshot_all()?;
                        let half2 = self.try_implicit_step(
                            t + h_half,
                            h_half,
                            &y_mid,
                            cfg,
                            &snaps_mid,
                            &mut rollbacks,
                        )?;
                        let Some(two_out) = half2 else {
                            self.restore_all(&snaps)?;
                            steps_rejected += 1;
                            rollbacks += 1;
                            h = h_half.max(cfg.h_min);
                            continue;
                        };
                        let (y_two, res_2) = (two_out.y_final, two_out.residual);
                        newton_iterations += two_out.newton_iters;
                        directional_derivative_evals += two_out.dir_evals;

                        // Richardson-scaled local truncation error estimate for 2nd-order trapezoidal coupling
                        let mut err_norm = 0.0_f64;
                        for k in 0..y_full.len() {
                            let sc = atol * (1.0 + y_two[k].abs());
                            let e = ((y_two[k] - y_full[k]).abs() / 3.0) / sc.max(1e-30);
                            err_norm = err_norm.max(e);
                        }
                        if err_norm <= 1.0 || h_try <= cfg.h_min * 1.05 {
                            t += h_try;
                            steps_accepted += 1;
                            max_interface_residual =
                                max_interface_residual.max(res_f.max(res_1).max(res_2));
                            samples.push(Fmi3MasterSample {
                                time_s: t,
                                link_values: y_two,
                            });
                            let fac = (0.85 * (1.0 / err_norm.max(1e-12)).powf(1.0 / 3.0))
                                .clamp(0.3, 2.5);
                            h = (h_try * fac).clamp(cfg.h_min, cfg.h_max);
                        } else {
                            self.restore_all(&snaps)?;
                            rollbacks += 1;
                            steps_rejected += 1;
                            let fac = (0.8 * (1.0 / err_norm).powf(1.0 / 3.0)).clamp(0.15, 0.5);
                            h = (h_try * fac).max(cfg.h_min);
                        }
                    } else {
                        t += h_try;
                        steps_accepted += 1;
                        max_interface_residual = max_interface_residual.max(res_f);
                        samples.push(Fmi3MasterSample {
                            time_s: t,
                            link_values: y_full,
                        });
                    }
                }
            }
        }

        for f in &mut self.fmus {
            f.terminate()?;
            f.free_instance()?;
        }

        Ok(Fmi3MasterReport {
            scheme: cfg.scheme,
            steps_accepted,
            steps_rejected,
            rollbacks,
            newton_iterations,
            directional_derivative_evals,
            max_interface_residual,
            samples,
        })
    }
}

// ---------------------------------------------------------------------------
// 5. Monolithic Reference DAE (`RadauIia5`) & High-Level Verification Helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Coupled3FmuComparisonReport {
    pub implicit_report: Fmi3MasterReport,
    pub jacobi_final_current_a: f64,
    pub jacobi_max_err_vs_dae: f64,
    pub gauss_seidel_max_err_vs_dae: f64,
    pub implicit_max_rel_or_abs_err_i: f64,
    pub implicit_max_rel_or_abs_err_t: f64,
    pub implicit_max_rel_or_abs_err_omega: f64,
    pub implicit_max_err_overall: f64,
    pub monolithic_dae_steps: usize,
    pub monolithic_dae_residual: f64,
}

pub fn build_motor_3fmu_links() -> Vec<Fmi3PortLink> {
    // link 0: FMU0.i_out -> FMU1.i_in
    // link 1: FMU0.i_out -> FMU2.i_in
    // link 2: FMU1.T_out -> FMU0.T_in
    // link 3: FMU2.omega_out -> FMU0.omega_in
    vec![
        Fmi3PortLink {
            src_fmu: 0,
            src_vr: VR_ELEC_I_OUT,
            dst_fmu: 1,
            dst_vr: VR_TH_I_IN,
        },
        Fmi3PortLink {
            src_fmu: 0,
            src_vr: VR_ELEC_I_OUT,
            dst_fmu: 2,
            dst_vr: VR_MECH_I_IN,
        },
        Fmi3PortLink {
            src_fmu: 1,
            src_vr: VR_TH_T_OUT,
            dst_fmu: 0,
            dst_vr: VR_ELEC_T_IN,
        },
        Fmi3PortLink {
            src_fmu: 2,
            src_vr: VR_MECH_OMEGA_OUT,
            dst_fmu: 0,
            dst_vr: VR_ELEC_OMEGA_IN,
        },
    ]
}

pub fn run_motor_monolithic_dae_reference(
    params: &MotorCoupledParams,
    output_times: &[f64],
) -> Result<ep_circuit::dae_runtime::DaeRuntimeReport, String> {
    let p = *params;
    let i0 = p.v_supply_v / r_of_t(&p, p.t0_k);
    let y0 = [i0, p.t0_k, 0.0];
    let yd0 = [
        0.0,
        (i0 * i0 * r_of_t(&p, p.t0_k) - (p.t0_k - p.t_amb_k) / p.r_th_k_per_w) / p.c_th_j_per_k,
        (p.k_t_nm_per_a * i0 - p.load_torque_nm) / p.inertia_kg_m2,
    ];
    let cfg = DaeRuntimeConfig {
        method: StiffDaeMethod::RadauIia5,
        t_start: 0.0,
        t_end: *output_times.last().unwrap_or(&0.4),
        h_init: 1e-4,
        h_min: 1e-10,
        h_max: 0.02,
        rtol: 1e-9,
        atol: vec![1e-10, 1e-10, 1e-10],
        max_steps: 20_000,
        newton_tol: 1e-2,
        output_times: output_times.to_vec(),
    };
    solve_stiff_dae_adaptive(
        3,
        &cfg,
        &y0,
        &yd0,
        move |_t, y, yd, out| {
            let i = y[0];
            let temp = y[1];
            let w = y[2];
            let r = r_of_t(&p, temp);
            out[0] = i * r - (p.v_supply_v - p.k_e_vs_per_rad * w);
            out[1] = p.c_th_j_per_k * yd[1] - i * i * r + (temp - p.t_amb_k) / p.r_th_k_per_w;
            out[2] = p.inertia_kg_m2 * yd[2]
                - (p.k_t_nm_per_a * i - p.damping_nms_per_rad * w - p.load_torque_nm);
        },
        move |_t, y, _yd, jy, jyd| {
            let i = y[0];
            let temp = y[1];
            let r = r_of_t(&p, temp);
            let dr_dt = p.r0_ohm * p.alpha_per_k;
            jy.push((0, 0, r));
            jy.push((0, 1, i * dr_dt));
            jy.push((0, 2, p.k_e_vs_per_rad));
            jy.push((1, 0, -2.0 * i * r));
            jy.push((1, 1, -i * i * dr_dt + 1.0 / p.r_th_k_per_w));
            jy.push((2, 0, -p.k_t_nm_per_a));
            jy.push((2, 2, p.damping_nms_per_rad));
            jyd.push((1, 1, p.c_th_j_per_k));
            jyd.push((2, 2, p.inertia_kg_m2));
        },
    )
}

fn rel_or_abs_err(got: f64, expected: f64) -> f64 {
    let diff = (got - expected).abs();
    diff / (1.0 + expected.abs())
}

pub fn run_coupled_3fmu_vs_monolithic_dae() -> Result<Coupled3FmuComparisonReport, String> {
    let params = MotorCoupledParams::default();
    let t_end = 0.4_f64;
    let links = build_motor_3fmu_links();

    // 1. Implicit Waveform Relaxation (exact directional derivatives + rollback + adaptive step doubling)
    let fmus_imp: Vec<Box<dyn Fmi3Instance>> = vec![
        Box::new(MotorDomainFmu3::electrical(
            params,
            Fmi3InterfaceMode::CoSimulation,
        )),
        Box::new(MotorDomainFmu3::thermal(
            params,
            Fmi3InterfaceMode::CoSimulation,
        )),
        Box::new(MotorDomainFmu3::mechanical(
            params,
            Fmi3InterfaceMode::CoSimulation,
        )),
    ];
    let mut master_imp = CoupledFmiMaster::new(fmus_imp, links.clone())?;
    let imp_rep = master_imp.run(&Fmi3MasterConfig {
        scheme: Fmi3CouplingScheme::ImplicitWaveformRelaxation,
        t_start: 0.0,
        t_end,
        h_init: 0.02,
        h_min: 1e-6,
        h_max: 0.02,
        newton_tol: 1e-11,
        max_newton_iters: 25,
        adaptive_tol: Some(1e-7),
    })?;

    let imp_times: Vec<f64> = imp_rep.samples.iter().skip(1).map(|s| s.time_s).collect();
    let dae_rep = run_motor_monolithic_dae_reference(&params, &imp_times)?;

    let mut max_ei = 0.0_f64;
    let mut max_et = 0.0_f64;
    let mut max_ew = 0.0_f64;
    for (s, y_ref) in imp_rep.samples.iter().zip(dae_rep.states.iter()) {
        max_ei = max_ei.max(rel_or_abs_err(s.link_values[0], y_ref[0]));
        max_et = max_et.max(rel_or_abs_err(s.link_values[2], y_ref[1]));
        max_ew = max_ew.max(rel_or_abs_err(s.link_values[3], y_ref[2]));
    }

    // 2. Explicit Jacobi at H = 0.02 s (violates stiffness stability boundary |1 - lambda*H| > 1!)
    let fmus_jac: Vec<Box<dyn Fmi3Instance>> = vec![
        Box::new(MotorDomainFmu3::electrical(
            params,
            Fmi3InterfaceMode::CoSimulation,
        )),
        Box::new(MotorDomainFmu3::thermal(
            params,
            Fmi3InterfaceMode::CoSimulation,
        )),
        Box::new(MotorDomainFmu3::mechanical(
            params,
            Fmi3InterfaceMode::CoSimulation,
        )),
    ];
    let mut master_jac = CoupledFmiMaster::new(fmus_jac, links.clone())?;
    let jac_rep = master_jac.run(&Fmi3MasterConfig {
        scheme: Fmi3CouplingScheme::Jacobi,
        t_start: 0.0,
        t_end,
        h_init: 0.02,
        h_min: 0.02,
        h_max: 0.02,
        newton_tol: 1e-10,
        max_newton_iters: 1,
        adaptive_tol: None,
    })?;
    let jac_times: Vec<f64> = jac_rep.samples.iter().skip(1).map(|s| s.time_s).collect();
    let dae_jac = run_motor_monolithic_dae_reference(&params, &jac_times)?;
    let jacobi_max_err_vs_dae = jac_rep
        .samples
        .iter()
        .zip(dae_jac.states.iter())
        .map(|(s, y)| rel_or_abs_err(s.link_values[0], y[0]))
        .fold(0.0_f64, f64::max);

    // 3. Explicit Gauss-Seidel at H = 0.02 s
    let fmus_gs: Vec<Box<dyn Fmi3Instance>> = vec![
        Box::new(MotorDomainFmu3::electrical(
            params,
            Fmi3InterfaceMode::CoSimulation,
        )),
        Box::new(MotorDomainFmu3::thermal(
            params,
            Fmi3InterfaceMode::CoSimulation,
        )),
        Box::new(MotorDomainFmu3::mechanical(
            params,
            Fmi3InterfaceMode::CoSimulation,
        )),
    ];
    let mut master_gs = CoupledFmiMaster::new(fmus_gs, links)?;
    let gs_rep = master_gs.run(&Fmi3MasterConfig {
        scheme: Fmi3CouplingScheme::GaussSeidel,
        t_start: 0.0,
        t_end,
        h_init: 0.02,
        h_min: 0.02,
        h_max: 0.02,
        newton_tol: 1e-10,
        max_newton_iters: 1,
        adaptive_tol: None,
    })?;
    let gs_max_err_vs_dae = gs_rep
        .samples
        .iter()
        .zip(dae_jac.states.iter())
        .map(|(s, y)| rel_or_abs_err(s.link_values[0], y[0]))
        .fold(0.0_f64, f64::max);

    let overall = max_ei.max(max_et).max(max_ew);
    let jacobi_final_current_a = jac_rep
        .samples
        .last()
        .map(|s| s.link_values[0])
        .unwrap_or(f64::NAN);

    Ok(Coupled3FmuComparisonReport {
        implicit_report: imp_rep,
        jacobi_final_current_a,
        jacobi_max_err_vs_dae,
        gauss_seidel_max_err_vs_dae: gs_max_err_vs_dae,
        implicit_max_rel_or_abs_err_i: max_ei,
        implicit_max_rel_or_abs_err_t: max_et,
        implicit_max_rel_or_abs_err_omega: max_ew,
        implicit_max_err_overall: overall,
        monolithic_dae_steps: dae_rep.steps_accepted,
        monolithic_dae_residual: dae_rep.max_residual,
    })
}

pub fn run_fmi3_cli_summary() -> Result<serde_json::Value, String> {
    let params = MotorCoupledParams::default();
    let md = build_electrical_fmu3_md(&params, true, true);
    let bundle = seal_fmi3_bundle(&md)?;
    let parsed = verify_fmi3_bundle(&bundle)?;
    let cmp = run_coupled_3fmu_vs_monolithic_dae()?;
    Ok(serde_json::json!({
        "fmiVersion": FMI_VERSION_3_0,
        "manifestVersion": FMI3_MANIFEST_VERSION,
        "xmlRoundTripExact": parsed == md,
        "xmlSha256": bundle.xml_sha256,
        "manifestSha256": bundle.manifest_sha256,
        "variableCount": parsed.variables.len(),
        "implicitMaxErrVsDae": cmp.implicit_max_err_overall,
        "jacobiMaxErrVsDae": cmp.jacobi_max_err_vs_dae,
        "gaussSeidelMaxErrVsDae": cmp.gauss_seidel_max_err_vs_dae,
        "stepsAccepted": cmp.implicit_report.steps_accepted,
        "stepsRejected": cmp.implicit_report.steps_rejected,
        "rollbacks": cmp.implicit_report.rollbacks,
        "directionalDerivativeEvals": cmp.implicit_report.directional_derivative_evals,
    }))
}
