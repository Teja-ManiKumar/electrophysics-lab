//! TODO V2-6.2 — FMI 2.0 Co-Simulation Bridge (`modelDescription.xml` export/import,
//! fail-closed FMI 2.0 slave lifecycle backed by `ep_circuit::acausal_dae`, and coupled
//! multi-FMU co-simulation).
//!
//! Zero unsafe code, zero new runtime dependencies, wasm32-compatible.

use ep_circuit::acausal_dae::{
    build_electro_thermal_loop_spec, build_index2_parallel_capacitors_spec,
    build_index3_pendulum_spec, compile_acausal_dae, AcausalEquationSpec, AcausalIntegratorKind,
    AcausalSimOptions, AcausalSystemSpec, CompiledAcausalDae,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

pub const FMI_VERSION_2_0: &str = "2.0";
pub const FMI_BRIDGE_MANIFEST_VERSION: &str = "ep-kernel/fmi2-cosim-bundle/1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FmiCausality {
    Parameter,
    Input,
    Output,
    Local,
    Independent,
}

impl FmiCausality {
    pub fn as_xml_str(self) -> &'static str {
        match self {
            Self::Parameter => "parameter",
            Self::Input => "input",
            Self::Output => "output",
            Self::Local => "local",
            Self::Independent => "independent",
        }
    }

    pub fn from_xml_str(s: &str) -> Result<Self, String> {
        match s {
            "parameter" => Ok(Self::Parameter),
            "input" => Ok(Self::Input),
            "output" => Ok(Self::Output),
            "local" => Ok(Self::Local),
            "independent" => Ok(Self::Independent),
            other => Err(format!("unsupported FMI 2.0 causality '{other}'")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FmiVariability {
    Constant,
    Fixed,
    Tunable,
    Discrete,
    Continuous,
}

impl FmiVariability {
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
            other => Err(format!("unsupported FMI 2.0 variability '{other}'")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FmiScalarVariable {
    pub name: String,
    pub value_reference: u32,
    pub causality: FmiCausality,
    pub variability: FmiVariability,
    pub description: String,
    pub start: Option<f64>,
    pub unit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FmiCoSimCapabilities {
    pub model_identifier: String,
    pub can_handle_variable_communication_step_size: bool,
    pub can_interpolate_inputs: bool,
    pub max_output_derivative_order: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FmiDefaultExperiment {
    pub start_time: f64,
    pub stop_time: f64,
    pub step_size: f64,
    pub tolerance: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FmiModelDescription {
    pub fmi_version: String,
    pub model_name: String,
    pub guid: String,
    pub description: String,
    pub generation_tool: String,
    pub co_simulation: FmiCoSimCapabilities,
    pub default_experiment: FmiDefaultExperiment,
    pub variables: Vec<FmiScalarVariable>,
    /// 1-based indices into `variables` for `<ModelStructure><Outputs>`.
    pub output_indices: Vec<usize>,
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

fn deterministic_guid(seed_text: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(seed_text.as_bytes()));
    format!(
        "{{{}-{}-{}-{}-{}}}",
        &digest[0..8],
        &digest[8..12],
        &digest[12..16],
        &digest[16..20],
        &digest[20..32]
    )
}

fn sanitize_c_ident(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for (i, ch) in name.chars().enumerate() {
        let ok = ch.is_ascii_alphanumeric() || ch == '_';
        if i == 0 && ch.is_ascii_digit() {
            out.push('_');
        }
        out.push(if ok { ch } else { '_' });
    }
    if out.is_empty() {
        "ep_fmu".into()
    } else {
        out
    }
}

/// Derive a standard FMI 2.0 `FmiModelDescription` from an `AcausalSystemSpec`.
pub fn fmi2_model_description_from_acausal(
    spec: &AcausalSystemSpec,
    input_params: &[&str],
    default_stop_time: f64,
    default_step_size: f64,
) -> Result<FmiModelDescription, String> {
    let compiled = compile_acausal_dae(spec)?;
    let model_id = sanitize_c_ident(&spec.name);
    let mut variables = Vec::new();
    let mut output_indices = Vec::new();
    let mut next_vr = 0u32;

    // Independent variable `time` (VR 0)
    variables.push(FmiScalarVariable {
        name: "time".into(),
        value_reference: next_vr,
        causality: FmiCausality::Independent,
        variability: FmiVariability::Continuous,
        description: "Simulation time".into(),
        start: None,
        unit: Some("s".into()),
    });
    next_vr += 1;

    // Parameters & designated continuous inputs
    for (pname, &pval) in &spec.parameters {
        let is_input = input_params.contains(&pname.as_str());
        variables.push(FmiScalarVariable {
            name: pname.clone(),
            value_reference: next_vr,
            causality: if is_input {
                FmiCausality::Input
            } else {
                FmiCausality::Parameter
            },
            variability: if is_input {
                FmiVariability::Continuous
            } else {
                FmiVariability::Fixed
            },
            description: if is_input {
                format!("FMI 2.0 continuous input '{pname}'")
            } else {
                format!("Physical parameter '{pname}'")
            },
            start: Some(pval),
            unit: None,
        });
        next_vr += 1;
    }

    // State and algebraic variables exposed as continuous outputs
    for vname in &spec.variables {
        let start = spec.initial_guesses.get(vname).copied();
        let is_dyn = compiled.report.dynamic_states.contains(vname);
        variables.push(FmiScalarVariable {
            name: vname.clone(),
            value_reference: next_vr,
            causality: FmiCausality::Output,
            variability: FmiVariability::Continuous,
            description: if is_dyn {
                format!("Compiled dynamic state '{vname}'")
            } else {
                format!("Compiled algebraic variable '{vname}'")
            },
            start,
            unit: None,
        });
        output_indices.push(variables.len()); // 1-based FMI index
        next_vr += 1;
    }

    let guid_seed = format!(
        "fmi2:{}:{}:{}:{}",
        spec.name,
        compiled.report.structural_index,
        variables.len(),
        spec.equations.len()
    );

    Ok(FmiModelDescription {
        fmi_version: FMI_VERSION_2_0.into(),
        model_name: spec.name.clone(),
        guid: deterministic_guid(&guid_seed),
        description: format!(
            "Acausal Index-{} DAE compiled by Electrophysics Lab ({} dynamic states, {} BLT blocks)",
            compiled.report.structural_index,
            compiled.report.dynamic_states.len(),
            compiled.report.blt_blocks.len()
        ),
        generation_tool: "Electrophysics Lab ep-kernel".into(),
        co_simulation: FmiCoSimCapabilities {
            model_identifier: model_id,
            can_handle_variable_communication_step_size: true,
            can_interpolate_inputs: false,
            max_output_derivative_order: 0,
        },
        default_experiment: FmiDefaultExperiment {
            start_time: 0.0,
            stop_time: default_stop_time,
            step_size: default_step_size,
            tolerance: 1e-9,
        },
        variables,
        output_indices,
    })
}

/// Serialize an `FmiModelDescription` into standards-compliant FMI 2.0 `modelDescription.xml`.
pub fn export_fmi2_model_description_xml(md: &FmiModelDescription) -> Result<String, String> {
    if md.fmi_version != FMI_VERSION_2_0 {
        return Err(format!(
            "unsupported FMI version '{}' (expected '2.0')",
            md.fmi_version
        ));
    }
    if md.model_name.trim().is_empty() || md.guid.trim().is_empty() {
        return Err("FmiModelDescription requires non-empty modelName and guid".into());
    }
    let mut xml = String::new();
    let _ = writeln!(xml, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(
        xml,
        r#"<fmiModelDescription fmiVersion="{}" modelName="{}" guid="{}" description="{}" generationTool="{}" variableNamingConvention="structured">"#,
        xml_escape(&md.fmi_version),
        xml_escape(&md.model_name),
        xml_escape(&md.guid),
        xml_escape(&md.description),
        xml_escape(&md.generation_tool)
    );
    let _ = writeln!(
        xml,
        r#"  <CoSimulation modelIdentifier="{}" canHandleVariableCommunicationStepSize="{}" canInterpolateInputs="{}" maxOutputDerivativeOrder="{}"/>"#,
        xml_escape(&md.co_simulation.model_identifier),
        md.co_simulation.can_handle_variable_communication_step_size,
        md.co_simulation.can_interpolate_inputs,
        md.co_simulation.max_output_derivative_order
    );
    let _ = writeln!(
        xml,
        r#"  <DefaultExperiment startTime="{:.12}" stopTime="{:.12}" stepSize="{:.12}" tolerance="{:.12}"/>"#,
        md.default_experiment.start_time,
        md.default_experiment.stop_time,
        md.default_experiment.step_size,
        md.default_experiment.tolerance
    );
    let _ = writeln!(xml, "  <ModelVariables>");
    for v in &md.variables {
        let _ = writeln!(
            xml,
            r#"    <ScalarVariable name="{}" valueReference="{}" causality="{}" variability="{}" description="{}">"#,
            xml_escape(&v.name),
            v.value_reference,
            v.causality.as_xml_str(),
            v.variability.as_xml_str(),
            xml_escape(&v.description)
        );
        let mut real_attrs = String::new();
        if let Some(st) = v.start {
            let _ = write!(real_attrs, r#" start="{st:.16}""#);
        }
        if let Some(ref unit) = v.unit {
            let _ = write!(real_attrs, r#" unit="{}""#, xml_escape(unit));
        }
        let _ = writeln!(xml, "      <Real{real_attrs}/>");
        let _ = writeln!(xml, "    </ScalarVariable>");
    }
    let _ = writeln!(xml, "  </ModelVariables>");
    let _ = writeln!(xml, "  <ModelStructure>");
    if !md.output_indices.is_empty() {
        let _ = writeln!(xml, "    <Outputs>");
        for &idx in &md.output_indices {
            let _ = writeln!(xml, r#"      <Unknown index="{idx}"/>"#);
        }
        let _ = writeln!(xml, "    </Outputs>");
    }
    let _ = writeln!(xml, "  </ModelStructure>");
    let _ = writeln!(xml, "</fmiModelDescription>");
    Ok(xml)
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
            return Err(format!("expected '=' after XML attribute '{key}'"));
        }
        i += 1;
        while i < n && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= n || (bytes[i] != b'"' && bytes[i] != b'\'') {
            return Err(format!("expected quoted value for XML attribute '{key}'"));
        }
        let quote = bytes[i];
        i += 1;
        let v_start = i;
        while i < n && bytes[i] != quote {
            i += 1;
        }
        if i >= n {
            return Err(format!("unterminated XML attribute '{key}'"));
        }
        let val = xml_unescape(&tag_body[v_start..i]);
        i += 1;
        attrs.insert(key, val);
    }
    Ok(attrs)
}

/// Fail-closed parser for standard FMI 2.0 Co-Simulation `modelDescription.xml`.
pub fn parse_fmi2_model_description_xml(xml: &str) -> Result<FmiModelDescription, String> {
    let mut fmi_version = None;
    let mut model_name = None;
    let mut guid = None;
    let mut description = String::new();
    let mut generation_tool = String::new();
    let mut co_sim: Option<FmiCoSimCapabilities> = None;
    let mut default_exp = FmiDefaultExperiment {
        start_time: 0.0,
        stop_time: 1.0,
        step_size: 0.01,
        tolerance: 1e-6,
    };
    let mut variables: Vec<FmiScalarVariable> = Vec::new();
    let mut seen_vrs: BTreeSet<u32> = BTreeSet::new();
    let mut output_indices: Vec<usize> = Vec::new();
    let mut in_outputs = false;

    // Extract every `<...>` tag in order (ignoring XML comments and processing instructions)
    let bytes = xml.as_bytes();
    let mut i = 0usize;
    let n = bytes.len();
    while i < n {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if xml[i..].starts_with("<!--") {
            let end = xml[i + 4..]
                .find("-->")
                .ok_or_else(|| "unterminated XML comment".to_string())?;
            i += 4 + end + 3;
            continue;
        }
        if xml[i..].starts_with("<?") {
            let end = xml[i + 2..]
                .find("?>")
                .ok_or_else(|| "unterminated XML declaration".to_string())?;
            i += 2 + end + 2;
            continue;
        }
        let end_rel = xml[i + 1..]
            .find('>')
            .ok_or_else(|| "unterminated XML tag".to_string())?;
        let raw_tag = xml[(i + 1)..(i + 1 + end_rel)].trim();
        i += end_rel + 2;

        if let Some(close_name) = raw_tag.strip_prefix('/') {
            if close_name.trim() == "Outputs" {
                in_outputs = false;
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
                guid = attrs.get("guid").cloned();
                description = attrs.get("description").cloned().unwrap_or_default();
                generation_tool = attrs.get("generationTool").cloned().unwrap_or_default();
            }
            "CoSimulation" => {
                let model_identifier = attrs
                    .get("modelIdentifier")
                    .cloned()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "CoSimulation tag missing modelIdentifier".to_string())?;
                let var_step = attrs
                    .get("canHandleVariableCommunicationStepSize")
                    .map(|s| s == "true")
                    .unwrap_or(false);
                let interp = attrs
                    .get("canInterpolateInputs")
                    .map(|s| s == "true")
                    .unwrap_or(false);
                let max_der = attrs
                    .get("maxOutputDerivativeOrder")
                    .map(|s| s.parse::<u32>())
                    .transpose()
                    .map_err(|_| "invalid maxOutputDerivativeOrder".to_string())?
                    .unwrap_or(0);
                co_sim = Some(FmiCoSimCapabilities {
                    model_identifier,
                    can_handle_variable_communication_step_size: var_step,
                    can_interpolate_inputs: interp,
                    max_output_derivative_order: max_der,
                });
            }
            "DefaultExperiment" => {
                if let Some(v) = attrs.get("startTime") {
                    default_exp.start_time = v
                        .parse::<f64>()
                        .map_err(|_| format!("invalid startTime '{v}'"))?;
                }
                if let Some(v) = attrs.get("stopTime") {
                    default_exp.stop_time = v
                        .parse::<f64>()
                        .map_err(|_| format!("invalid stopTime '{v}'"))?;
                }
                if let Some(v) = attrs.get("stepSize") {
                    default_exp.step_size = v
                        .parse::<f64>()
                        .map_err(|_| format!("invalid stepSize '{v}'"))?;
                }
                if let Some(v) = attrs.get("tolerance") {
                    default_exp.tolerance = v
                        .parse::<f64>()
                        .map_err(|_| format!("invalid tolerance '{v}'"))?;
                }
            }
            "ScalarVariable" => {
                let name = attrs
                    .get("name")
                    .cloned()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "ScalarVariable missing name".to_string())?;
                let vr = attrs
                    .get("valueReference")
                    .ok_or_else(|| format!("ScalarVariable '{name}' missing valueReference"))?
                    .parse::<u32>()
                    .map_err(|_| format!("invalid valueReference for '{name}'"))?;
                if !seen_vrs.insert(vr) {
                    return Err(format!("duplicate FMI 2.0 valueReference {vr}"));
                }
                let causality = attrs
                    .get("causality")
                    .map(|s| FmiCausality::from_xml_str(s))
                    .transpose()?
                    .unwrap_or(FmiCausality::Local);
                let variability = attrs
                    .get("variability")
                    .map(|s| FmiVariability::from_xml_str(s))
                    .transpose()?
                    .unwrap_or(FmiVariability::Continuous);
                let desc = attrs.get("description").cloned().unwrap_or_default();
                variables.push(FmiScalarVariable {
                    name,
                    value_reference: vr,
                    causality,
                    variability,
                    description: desc,
                    start: None,
                    unit: None,
                });
            }
            "Real" => {
                if let Some(last) = variables.last_mut() {
                    if let Some(st) = attrs.get("start") {
                        let parsed = st
                            .parse::<f64>()
                            .map_err(|_| format!("invalid Real start value '{st}'"))?;
                        if !parsed.is_finite() {
                            return Err(format!("non-finite Real start value '{st}'"));
                        }
                        last.start = Some(parsed);
                    }
                    if let Some(u) = attrs.get("unit") {
                        last.unit = Some(u.clone());
                    }
                }
            }
            "Outputs" => {
                in_outputs = true;
            }
            "Unknown" if in_outputs => {
                let idx = attrs
                    .get("index")
                    .ok_or_else(|| "Outputs/Unknown missing index".to_string())?
                    .parse::<usize>()
                    .map_err(|_| "invalid Outputs/Unknown index".to_string())?;
                output_indices.push(idx);
            }
            _ => {}
        }
    }

    let ver = fmi_version.ok_or_else(|| "missing <fmiModelDescription fmiVersion>".to_string())?;
    if ver != FMI_VERSION_2_0 {
        return Err(format!(
            "unsupported fmiVersion '{ver}' (only FMI 2.0 is supported)"
        ));
    }
    let mname = model_name
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing modelName in <fmiModelDescription>".to_string())?;
    let mguid = guid
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing guid in <fmiModelDescription>".to_string())?;
    let cosim = co_sim.ok_or_else(|| "missing <CoSimulation> capability element".to_string())?;

    for &idx in &output_indices {
        if idx == 0 || idx > variables.len() {
            return Err(format!(
                "ModelStructure output index {idx} out of bounds for {} variables",
                variables.len()
            ));
        }
    }

    Ok(FmiModelDescription {
        fmi_version: ver,
        model_name: mname,
        guid: mguid,
        description,
        generation_tool,
        co_simulation: cosim,
        default_experiment: default_exp,
        variables,
        output_indices,
    })
}

// ---------------------------------------------------------------------------
// FMI 2.0 Co-Simulation Slave Runtime (Backed by CompiledAcausalDae)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fmi2InterfaceKind {
    CoSimulation,
    ModelExchange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fmi2SlaveState {
    Instantiated,
    InitializationMode,
    EventMode,
    ContinuousTimeMode,
    StepComplete,
    Terminated,
    Freed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fmi2SlaveSnapshot {
    pub state: Fmi2SlaveState,
    pub current_time: f64,
    pub stop_time: Option<f64>,
    pub current_values: BTreeMap<String, f64>,
    pub dae_parameters: BTreeMap<String, f64>,
    pub dae_initial_guesses: BTreeMap<String, f64>,
    pub max_residual_seen: f64,
}

#[derive(Debug, Clone)]
pub struct Fmi2AcausalSlave {
    pub model_description: FmiModelDescription,
    dae: CompiledAcausalDae,
    interface_kind: Fmi2InterfaceKind,
    state: Fmi2SlaveState,
    current_time: f64,
    stop_time: Option<f64>,
    integrator: AcausalIntegratorKind,
    substeps_per_comm: usize,
    vr_to_name: BTreeMap<u32, String>,
    current_values: BTreeMap<String, f64>,
    max_residual_seen: f64,
}

impl Fmi2AcausalSlave {
    pub fn fmi2_instantiate(
        spec: &AcausalSystemSpec,
        input_params: &[&str],
        integrator: AcausalIntegratorKind,
    ) -> Result<Self, String> {
        Self::fmi2_instantiate_with_kind(
            spec,
            input_params,
            integrator,
            Fmi2InterfaceKind::CoSimulation,
        )
    }

    pub fn fmi2_instantiate_model_exchange(
        spec: &AcausalSystemSpec,
        input_params: &[&str],
        integrator: AcausalIntegratorKind,
    ) -> Result<Self, String> {
        Self::fmi2_instantiate_with_kind(
            spec,
            input_params,
            integrator,
            Fmi2InterfaceKind::ModelExchange,
        )
    }

    fn fmi2_instantiate_with_kind(
        spec: &AcausalSystemSpec,
        input_params: &[&str],
        integrator: AcausalIntegratorKind,
        interface_kind: Fmi2InterfaceKind,
    ) -> Result<Self, String> {
        let md = fmi2_model_description_from_acausal(spec, input_params, 1.0, 0.05)?;
        let dae = compile_acausal_dae(spec)?;
        let mut vr_to_name = BTreeMap::new();
        for v in &md.variables {
            vr_to_name.insert(v.value_reference, v.name.clone());
        }
        let mut current_values = spec.initial_guesses.clone();
        for v in &spec.variables {
            current_values.entry(v.clone()).or_insert(0.0);
        }
        Ok(Self {
            model_description: md,
            dae,
            interface_kind,
            state: Fmi2SlaveState::Instantiated,
            current_time: 0.0,
            stop_time: None,
            integrator,
            substeps_per_comm: 4,
            vr_to_name,
            current_values,
            max_residual_seen: 0.0,
        })
    }

    pub fn state(&self) -> Fmi2SlaveState {
        self.state
    }

    pub fn interface_kind(&self) -> Fmi2InterfaceKind {
        self.interface_kind
    }

    pub fn fmi2_get_fmu_state(&self) -> Result<Fmi2SlaveSnapshot, String> {
        if matches!(
            self.state,
            Fmi2SlaveState::Instantiated | Fmi2SlaveState::Freed
        ) {
            return Err(format!(
                "fmi2GetFMUstate disallowed in state {:?}",
                self.state
            ));
        }
        Ok(Fmi2SlaveSnapshot {
            state: self.state,
            current_time: self.current_time,
            stop_time: self.stop_time,
            current_values: self.current_values.clone(),
            dae_parameters: self.dae.spec.parameters.clone(),
            dae_initial_guesses: self.dae.spec.initial_guesses.clone(),
            max_residual_seen: self.max_residual_seen,
        })
    }

    pub fn fmi2_set_fmu_state(&mut self, snapshot: &Fmi2SlaveSnapshot) -> Result<(), String> {
        if self.state == Fmi2SlaveState::Freed {
            return Err("fmi2SetFMUstate disallowed after fmi2FreeInstance".into());
        }
        if snapshot.state == Fmi2SlaveState::Freed {
            return Err("fmi2SetFMUstate cannot restore Freed snapshot".into());
        }
        self.state = snapshot.state;
        self.current_time = snapshot.current_time;
        self.stop_time = snapshot.stop_time;
        self.current_values = snapshot.current_values.clone();
        self.dae.spec.parameters = snapshot.dae_parameters.clone();
        self.dae.spec.initial_guesses = snapshot.dae_initial_guesses.clone();
        self.max_residual_seen = snapshot.max_residual_seen;
        Ok(())
    }

    pub fn value_reference_of(&self, name: &str) -> Result<u32, String> {
        self.model_description
            .variables
            .iter()
            .find(|v| v.name == name)
            .map(|v| v.value_reference)
            .ok_or_else(|| format!("unknown FMI variable '{name}'"))
    }

    pub fn fmi2_setup_experiment(
        &mut self,
        start_time: f64,
        stop_time: Option<f64>,
    ) -> Result<(), String> {
        if self.state != Fmi2SlaveState::Instantiated {
            return Err("fmi2SetupExperiment only allowed in Instantiated state".into());
        }
        if !start_time.is_finite() {
            return Err("non-finite FMI start_time".into());
        }
        self.current_time = start_time;
        self.stop_time = stop_time;
        Ok(())
    }

    pub fn fmi2_enter_initialization_mode(&mut self) -> Result<(), String> {
        if self.state != Fmi2SlaveState::Instantiated {
            return Err("fmi2EnterInitializationMode requires Instantiated state".into());
        }
        self.state = Fmi2SlaveState::InitializationMode;
        Ok(())
    }

    pub fn fmi2_exit_initialization_mode(&mut self) -> Result<(), String> {
        if self.state != Fmi2SlaveState::InitializationMode {
            return Err("fmi2ExitInitializationMode requires InitializationMode state".into());
        }
        // Solve consistent t=0 algebraic initialization via short tiny probe
        let init_rep = self.dae.simulate(&AcausalSimOptions {
            t_end_s: 1e-12,
            dt_s: 1e-12,
            integrator: self.integrator,
            newton_tol: 1e-10,
            max_newton_iters: 40,
        })?;
        if let Some(s0) = init_rep.samples.first() {
            self.current_values = s0.values.clone();
            self.max_residual_seen = self.max_residual_seen.max(s0.max_residual);
        }
        self.state = match self.interface_kind {
            Fmi2InterfaceKind::CoSimulation => Fmi2SlaveState::StepComplete,
            Fmi2InterfaceKind::ModelExchange => Fmi2SlaveState::EventMode,
        };
        Ok(())
    }

    pub fn fmi2_enter_continuous_time_mode(&mut self) -> Result<(), String> {
        if self.interface_kind != Fmi2InterfaceKind::ModelExchange {
            return Err("fmi2EnterContinuousTimeMode requires ModelExchange interface".into());
        }
        if self.state != Fmi2SlaveState::EventMode {
            return Err(format!(
                "fmi2EnterContinuousTimeMode requires EventMode, got {:?}",
                self.state
            ));
        }
        self.state = Fmi2SlaveState::ContinuousTimeMode;
        Ok(())
    }

    pub fn fmi2_enter_event_mode(&mut self) -> Result<(), String> {
        if self.interface_kind != Fmi2InterfaceKind::ModelExchange {
            return Err("fmi2EnterEventMode requires ModelExchange interface".into());
        }
        if self.state != Fmi2SlaveState::ContinuousTimeMode {
            return Err(format!(
                "fmi2EnterEventMode requires ContinuousTimeMode, got {:?}",
                self.state
            ));
        }
        self.state = Fmi2SlaveState::EventMode;
        Ok(())
    }

    pub fn fmi2_new_discrete_states(&mut self) -> Result<bool, String> {
        if self.interface_kind != Fmi2InterfaceKind::ModelExchange {
            return Err("fmi2NewDiscreteStates requires ModelExchange interface".into());
        }
        if self.state != Fmi2SlaveState::EventMode {
            return Err(format!(
                "fmi2NewDiscreteStates requires EventMode, got {:?}",
                self.state
            ));
        }
        Ok(false)
    }

    pub fn fmi2_set_time(&mut self, time: f64) -> Result<(), String> {
        if self.interface_kind != Fmi2InterfaceKind::ModelExchange {
            return Err("fmi2SetTime requires ModelExchange interface".into());
        }
        if !matches!(
            self.state,
            Fmi2SlaveState::EventMode | Fmi2SlaveState::ContinuousTimeMode
        ) {
            return Err(format!("fmi2SetTime disallowed in state {:?}", self.state));
        }
        if !time.is_finite() || time < self.current_time - 1e-12 {
            return Err(format!("fmi2SetTime invalid time {time}"));
        }
        self.current_time = time;
        Ok(())
    }

    pub fn fmi2_get_derivatives(&self) -> Result<Vec<f64>, String> {
        if self.interface_kind != Fmi2InterfaceKind::ModelExchange {
            return Err("fmi2GetDerivatives requires ModelExchange interface".into());
        }
        if self.state != Fmi2SlaveState::ContinuousTimeMode {
            return Err(format!(
                "fmi2GetDerivatives requires ContinuousTimeMode, got {:?}",
                self.state
            ));
        }
        let mut probe_dae = self.dae.clone();
        probe_dae.spec.initial_guesses = self.current_values.clone();
        let h = 1e-7_f64;
        let rep = probe_dae.simulate(&AcausalSimOptions {
            t_end_s: h,
            dt_s: h,
            integrator: self.integrator,
            newton_tol: 1e-11,
            max_newton_iters: 40,
        })?;
        let mut derivs = Vec::with_capacity(self.dae.report.dynamic_states.len());
        for state_name in &self.dae.report.dynamic_states {
            let v0 = self.current_values.get(state_name).copied().unwrap_or(0.0);
            let v1 = rep.final_values.get(state_name).copied().unwrap_or(v0);
            derivs.push((v1 - v0) / h);
        }
        Ok(derivs)
    }

    pub fn fmi2_set_real(&mut self, vrs: &[u32], values: &[f64]) -> Result<(), String> {
        if matches!(
            self.state,
            Fmi2SlaveState::Terminated | Fmi2SlaveState::Freed
        ) {
            return Err(format!("cannot call fmi2SetReal in state {:?}", self.state));
        }
        if vrs.len() != values.len() {
            return Err("fmi2SetReal vrs/values length mismatch".into());
        }
        for (&vr, &val) in vrs.iter().zip(values.iter()) {
            if !val.is_finite() {
                return Err(format!("fmi2SetReal non-finite value for VR {vr}"));
            }
            let var_meta = self
                .model_description
                .variables
                .iter()
                .find(|v| v.value_reference == vr)
                .ok_or_else(|| format!("unknown FMI valueReference {vr}"))?;
            if var_meta.causality == FmiCausality::Parameter
                && var_meta.variability == FmiVariability::Fixed
                && !matches!(
                    self.state,
                    Fmi2SlaveState::Instantiated | Fmi2SlaveState::InitializationMode
                )
            {
                return Err(format!(
                    "cannot set fixed parameter '{}' in state {:?}",
                    var_meta.name, self.state
                ));
            }
            let name = self
                .vr_to_name
                .get(&vr)
                .ok_or_else(|| format!("unknown FMI valueReference {vr}"))?;
            if let Some(p) = self.dae.spec.parameters.get_mut(name) {
                *p = val;
            } else if self.current_values.contains_key(name) {
                self.current_values.insert(name.clone(), val);
                self.dae.spec.initial_guesses.insert(name.clone(), val);
            } else {
                return Err(format!("FMI variable '{name}' (VR {vr}) is read-only"));
            }
        }
        Ok(())
    }

    pub fn fmi2_get_real(&self, vrs: &[u32]) -> Result<Vec<f64>, String> {
        if matches!(
            self.state,
            Fmi2SlaveState::Instantiated | Fmi2SlaveState::Freed
        ) {
            return Err(format!("fmi2GetReal disallowed in state {:?}", self.state));
        }
        let mut out = Vec::with_capacity(vrs.len());
        for &vr in vrs {
            let name = self
                .vr_to_name
                .get(&vr)
                .ok_or_else(|| format!("unknown FMI valueReference {vr}"))?;
            if name == "time" {
                out.push(self.current_time);
            } else if let Some(&v) = self.current_values.get(name) {
                out.push(v);
            } else if let Some(&p) = self.dae.spec.parameters.get(name) {
                out.push(p);
            } else {
                return Err(format!("missing runtime value for FMI variable '{name}'"));
            }
        }
        Ok(out)
    }

    pub fn fmi2_do_step(
        &mut self,
        current_communication_point: f64,
        communication_step_size: f64,
    ) -> Result<(), String> {
        if self.interface_kind != Fmi2InterfaceKind::CoSimulation {
            return Err("fmi2DoStep requires CoSimulation interface".into());
        }
        if self.state != Fmi2SlaveState::StepComplete {
            return Err(format!(
                "fmi2DoStep requires StepComplete state, got {:?}",
                self.state
            ));
        }
        if !communication_step_size.is_finite() || communication_step_size <= 0.0 {
            return Err(format!(
                "fmi2DoStep requires positive finite step size, got {communication_step_size}"
            ));
        }
        if (current_communication_point - self.current_time).abs() > 1e-9 {
            return Err(format!(
                "fmi2DoStep time mismatch: expected {}, got {}",
                self.current_time, current_communication_point
            ));
        }
        if let Some(stop) = self.stop_time {
            if current_communication_point + communication_step_size > stop + 1e-9 {
                return Err("fmi2DoStep exceeds configured stop_time".into());
            }
        }
        self.dae.spec.initial_guesses = self.current_values.clone();
        let dt = communication_step_size / (self.substeps_per_comm as f64);
        let rep = self.dae.simulate(&AcausalSimOptions {
            t_end_s: communication_step_size,
            dt_s: dt,
            integrator: self.integrator,
            newton_tol: 1e-10,
            max_newton_iters: 40,
        })?;
        self.current_values = rep.final_values;
        self.current_time += communication_step_size;
        self.max_residual_seen = self.max_residual_seen.max(rep.max_residual_overall);
        Ok(())
    }

    pub fn fmi2_terminate(&mut self) -> Result<(), String> {
        if matches!(
            self.state,
            Fmi2SlaveState::Instantiated | Fmi2SlaveState::Terminated | Fmi2SlaveState::Freed
        ) {
            return Err(format!(
                "fmi2Terminate disallowed in state {:?}",
                self.state
            ));
        }
        self.state = Fmi2SlaveState::Terminated;
        Ok(())
    }

    pub fn fmi2_free_instance(&mut self) -> Result<(), String> {
        if self.state != Fmi2SlaveState::Terminated {
            return Err(format!(
                "fmi2FreeInstance requires Terminated state, got {:?}",
                self.state
            ));
        }
        self.state = Fmi2SlaveState::Freed;
        Ok(())
    }

    pub fn max_residual_seen(&self) -> f64 {
        self.max_residual_seen
    }
}

// ---------------------------------------------------------------------------
// FMI 2.0 Bundle Manifest & Coupled Multi-FMU Co-Simulation Presets
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fmi2BundleExport {
    pub version: String,
    pub preset: String,
    pub model_description: FmiModelDescription,
    pub model_description_xml: String,
    pub model_description_sha256: String,
    pub manifest_json: String,
    pub manifest_sha256_file: String,
}

pub fn acausal_spec_for_fmi_preset(preset: &str) -> Result<(AcausalSystemSpec, f64, f64), String> {
    match preset {
        "electro_thermal_loop_tearing" => Ok((build_electro_thermal_loop_spec(), 2.0, 0.05)),
        "index3_pendulum" => Ok((build_index3_pendulum_spec(), 1.0, 0.02)),
        "index2_parallel_capacitors" => {
            Ok((build_index2_parallel_capacitors_spec(), 1.0e-3, 1.0e-4))
        }
        other => Err(format!("unsupported FMI 2.0 export preset '{other}'")),
    }
}

pub fn build_fmi2_bundle(preset: &str) -> Result<Fmi2BundleExport, String> {
    let (spec, stop_t, step_t) = acausal_spec_for_fmi_preset(preset)?;
    let md = fmi2_model_description_from_acausal(&spec, &[], stop_t, step_t)?;
    let xml = export_fmi2_model_description_xml(&md)?;
    let xml_sha = format!("{:x}", Sha256::digest(xml.as_bytes()));
    let manifest_val = serde_json::json!({
        "version": FMI_BRIDGE_MANIFEST_VERSION,
        "fmiVersion": FMI_VERSION_2_0,
        "preset": preset,
        "modelName": md.model_name,
        "guid": md.guid,
        "modelIdentifier": md.co_simulation.model_identifier,
        "variableCount": md.variables.len(),
        "outputCount": md.output_indices.len(),
        "modelDescriptionSha256": xml_sha,
    });
    let manifest_json = serde_json::to_string_pretty(&manifest_val)
        .map_err(|e| format!("failed to serialize FMI bundle manifest: {e}"))?;
    let man_sha = format!("{:x}", Sha256::digest(manifest_json.as_bytes()));
    let manifest_sha256_file =
        format!("{xml_sha}  modelDescription.xml\n{man_sha}  fmi2_bridge_manifest.json\n");
    Ok(Fmi2BundleExport {
        version: FMI_BRIDGE_MANIFEST_VERSION.into(),
        preset: preset.into(),
        model_description: md,
        model_description_xml: xml,
        model_description_sha256: xml_sha,
        manifest_json,
        manifest_sha256_file,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoupledFmi2CoSimReport {
    pub slave_a_model: String,
    pub slave_b_model: String,
    pub communication_step_s: f64,
    pub steps_executed: usize,
    pub final_time_s: f64,
    pub final_power_w: f64,
    pub final_temperature_k: f64,
    pub analytic_equilibrium_k: f64,
    pub equilibrium_error_k: f64,
    pub max_dae_residual: f64,
}

/// Run a Gauss-Seidel FMI 2.0 Co-Simulation coupling an electrical PTC power-driver FMU
/// to a compiled acausal thermal-die FMU.
pub fn run_fmi2_coupled_cosim() -> Result<CoupledFmi2CoSimReport, String> {
    // Slave A: Electrical PTC power driver: P_elec = V_reg^2 / (R0 * (1 + alpha * (T_load - T0)))
    let mut params_a = BTreeMap::new();
    params_a.insert("V_reg".into(), 5.0);
    params_a.insert("R0".into(), 25.0);
    params_a.insert("alpha".into(), 0.004);
    params_a.insert("T0".into(), 300.0);
    params_a.insert("T_load".into(), 300.0);
    let mut init_a = BTreeMap::new();
    init_a.insert("P_elec".into(), 1.0);
    let spec_a = AcausalSystemSpec {
        name: "ptc_power_driver_fmu".into(),
        parameters: params_a,
        variables: vec!["P_elec".into()],
        initial_guesses: init_a,
        conservation_nodes: vec![],
        equations: vec![AcausalEquationSpec {
            label: "ptc_power".into(),
            equation: "P_elec * R0 * (1 + alpha * (T_load - T0)) = V_reg^2".into(),
        }],
    };

    // Slave B: Thermal die capacitance: Cth * der(T_die) + (T_die - T0) / Rth = P_in
    let mut params_b = BTreeMap::new();
    params_b.insert("Cth".into(), 0.02);
    params_b.insert("Rth".into(), 40.0);
    params_b.insert("T0".into(), 300.0);
    params_b.insert("P_in".into(), 1.0);
    let mut init_b = BTreeMap::new();
    init_b.insert("T_die".into(), 300.0);
    let spec_b = AcausalSystemSpec {
        name: "thermal_die_load_fmu".into(),
        parameters: params_b,
        variables: vec!["T_die".into()],
        initial_guesses: init_b,
        conservation_nodes: vec![],
        equations: vec![AcausalEquationSpec {
            label: "heat_balance".into(),
            equation: "Cth * der(T_die) + (T_die - T0) / Rth = P_in".into(),
        }],
    };

    let mut slave_a =
        Fmi2AcausalSlave::fmi2_instantiate(&spec_a, &["T_load"], AcausalIntegratorKind::Bdf1)?;
    let mut slave_b =
        Fmi2AcausalSlave::fmi2_instantiate(&spec_b, &["P_in"], AcausalIntegratorKind::Rk4)?;

    let vr_a_tload = slave_a.value_reference_of("T_load")?;
    let vr_a_pelec = slave_a.value_reference_of("P_elec")?;
    let vr_b_pin = slave_b.value_reference_of("P_in")?;
    let vr_b_tdie = slave_b.value_reference_of("T_die")?;

    let stop_t = 5.0_f64;
    let h = 0.05_f64;
    let n_steps = (stop_t / h).round() as usize;

    slave_a.fmi2_setup_experiment(0.0, Some(stop_t))?;
    slave_b.fmi2_setup_experiment(0.0, Some(stop_t))?;
    slave_a.fmi2_enter_initialization_mode()?;
    slave_b.fmi2_enter_initialization_mode()?;
    slave_a.fmi2_exit_initialization_mode()?;
    slave_b.fmi2_exit_initialization_mode()?;

    let mut p_elec = slave_a.fmi2_get_real(&[vr_a_pelec])?[0];
    let mut t_die = slave_b.fmi2_get_real(&[vr_b_tdie])?[0];

    for step in 0..n_steps {
        let t_cur = (step as f64) * h;
        slave_a.fmi2_set_real(&[vr_a_tload], &[t_die])?;
        slave_a.fmi2_do_step(t_cur, h)?;
        p_elec = slave_a.fmi2_get_real(&[vr_a_pelec])?[0];

        slave_b.fmi2_set_real(&[vr_b_pin], &[p_elec])?;
        slave_b.fmi2_do_step(t_cur, h)?;
        t_die = slave_b.fmi2_get_real(&[vr_b_tdie])?[0];
    }

    slave_a.fmi2_terminate()?;
    slave_b.fmi2_terminate()?;

    // Exact analytic steady-state: 0.004 * dT^2 + dT - 40 = 0
    let analytic_dt = (-1.0 + (1.0_f64 + 4.0 * 0.004 * 40.0).sqrt()) / (2.0 * 0.004);
    let analytic_eq_k = 300.0 + analytic_dt;

    let max_dae_residual = slave_a.max_residual_seen().max(slave_b.max_residual_seen());
    Ok(CoupledFmi2CoSimReport {
        slave_a_model: slave_a.model_description.model_name,
        slave_b_model: slave_b.model_description.model_name,
        communication_step_s: h,
        steps_executed: n_steps,
        final_time_s: stop_t,
        final_power_w: p_elec,
        final_temperature_k: t_die,
        analytic_equilibrium_k: analytic_eq_k,
        equilibrium_error_k: (t_die - analytic_eq_k).abs(),
        max_dae_residual,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "presetKind", rename_all = "snake_case")]
pub enum FmiCoSimPresetReport {
    AcausalRoundtrip {
        preset: String,
        fmi_version: String,
        model_name: String,
        guid: String,
        variable_count: usize,
        output_count: usize,
        xml_bytes: usize,
        xml_sha256: String,
        roundtrip_exact: bool,
        final_temperature_k: f64,
        max_dae_residual: f64,
    },
    CoupledCoSim {
        preset: String,
        report: CoupledFmi2CoSimReport,
    },
    SidecarSealCheck {
        preset: String,
        manifest_sha256: String,
        valid_seal_verified: bool,
        tampered_seal_refused: bool,
    },
}

/// Execute built-in V2-6.2 FMI 2.0 & sidecar seal verification presets (works on both native & wasm32).
pub fn run_fmi_cosim_preset(preset: &str) -> Result<FmiCoSimPresetReport, String> {
    match preset {
        "fmi2_acausal_roundtrip" => {
            let bundle = build_fmi2_bundle("electro_thermal_loop_tearing")?;
            let parsed = parse_fmi2_model_description_xml(&bundle.model_description_xml)?;
            let roundtrip_exact = parsed == bundle.model_description;

            let (spec, _, _) = acausal_spec_for_fmi_preset("electro_thermal_loop_tearing")?;
            let mut slave =
                Fmi2AcausalSlave::fmi2_instantiate(&spec, &[], AcausalIntegratorKind::Bdf1)?;
            let vr_tc = slave.value_reference_of("T_c")?;
            slave.fmi2_setup_experiment(0.0, Some(2.0))?;
            slave.fmi2_enter_initialization_mode()?;
            slave.fmi2_exit_initialization_mode()?;
            for k in 0..20 {
                slave.fmi2_do_step((k as f64) * 0.1, 0.1)?;
            }
            let tc = slave.fmi2_get_real(&[vr_tc])?[0];
            slave.fmi2_terminate()?;

            Ok(FmiCoSimPresetReport::AcausalRoundtrip {
                preset: preset.into(),
                fmi_version: parsed.fmi_version,
                model_name: parsed.model_name,
                guid: parsed.guid,
                variable_count: parsed.variables.len(),
                output_count: parsed.output_indices.len(),
                xml_bytes: bundle.model_description_xml.len(),
                xml_sha256: bundle.model_description_sha256,
                roundtrip_exact,
                final_temperature_k: tc,
                max_dae_residual: slave.max_residual_seen(),
            })
        }
        "fmi2_coupled_electro_thermal" => {
            let report = run_fmi2_coupled_cosim()?;
            Ok(FmiCoSimPresetReport::CoupledCoSim {
                preset: preset.into(),
                report,
            })
        }
        "sidecar_seal_verify" => {
            let entry = crate::sidecar_gate::SidecarSealEntry {
                tool_id: "open_spice_verifier".into(),
                tool_kind: crate::sidecar_gate::SidecarToolKind::SpiceSolver,
                executable_path: "/usr/bin/open-spice-solver".into(),
                expected_sha256: "a".repeat(64),
                allowed_args_prefix: vec!["-b".into()],
                max_runtime_ms: 10_000,
                description: "SHA-256-sealed open circuit verification sidecar".into(),
            };
            let manifest = crate::sidecar_gate::seal_sidecar_manifest("ep-kernel-v2", vec![entry])?;
            let valid_ok = crate::sidecar_gate::verify_sidecar_manifest(&manifest).is_ok();
            let mut tampered = manifest.clone();
            tampered.entries[0].expected_sha256 = "b".repeat(64);
            let tampered_refused = crate::sidecar_gate::verify_sidecar_manifest(&tampered).is_err();

            Ok(FmiCoSimPresetReport::SidecarSealCheck {
                preset: preset.into(),
                manifest_sha256: manifest.manifest_sha256,
                valid_seal_verified: valid_ok,
                tampered_seal_refused: tampered_refused,
            })
        }
        other => Err(format!("unsupported fmiCoSim preset '{other}'")),
    }
}
