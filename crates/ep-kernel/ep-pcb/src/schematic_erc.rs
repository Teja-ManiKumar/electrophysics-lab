//! v10.0 Track 3 — Pure-Rust Schematic Electrical Rules Check (ERC).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchematicComponent {
    pub id: String,
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub value_ohm: Option<f64>,
    pub net_a: String,
    pub net_b: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SchematicErcSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchematicErcIssue {
    pub code: String,
    pub severity: SchematicErcSeverity,
    pub component_id: Option<String>,
    pub net: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchematicErcReport {
    pub clean: bool,
    pub error_count: usize,
    pub warning_count: usize,
    pub net_count: usize,
    pub component_count: usize,
    pub issues: Vec<SchematicErcIssue>,
}

fn is_gnd(net: &str) -> bool {
    matches!(
        net.trim().to_ascii_lowercase().as_str(),
        "gnd" | "0" | "vss" | "top-" | "bot-"
    )
}

fn is_power(net: &str) -> bool {
    matches!(
        net.trim().to_ascii_lowercase().as_str(),
        "vdd" | "vcc" | "5v" | "+5v" | "3v3" | "+3v3" | "vin" | "top+" | "bot+"
    )
}

fn is_unconnected(net: &str) -> bool {
    let t = net.trim().to_ascii_lowercase();
    t.is_empty() || t == "nc" || t == "unconnected"
}

/// Run deterministic Electrical Rules Check (ERC) on a schematic netlist.
pub fn run_schematic_erc(components: &[SchematicComponent], supply_v: f64) -> SchematicErcReport {
    let mut issues: Vec<SchematicErcIssue> = Vec::new();
    let mut seen_labels: HashSet<String> = HashSet::new();
    let mut net_pin_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut has_gnd = false;

    if !supply_v.is_finite() || supply_v <= 0.0 || supply_v > 60.0 {
        issues.push(SchematicErcIssue {
            code: "ERC_SUPPLY_RANGE".into(),
            severity: SchematicErcSeverity::Error,
            component_id: None,
            net: Some("VDD".into()),
            message: format!("Supply voltage {supply_v}V is outside valid bench range (0..60V)"),
        });
    }

    for c in components {
        let lbl_key = c.label.trim().to_ascii_uppercase();
        if !lbl_key.is_empty() && !seen_labels.insert(lbl_key.clone()) {
            issues.push(SchematicErcIssue {
                code: "ERC_DUP_REFDES".into(),
                severity: SchematicErcSeverity::Error,
                component_id: Some(c.id.clone()),
                net: None,
                message: format!("Duplicate reference designator '{}'", c.label),
            });
        }

        let na = c.net_a.trim();
        let nb = c.net_b.trim();

        if is_unconnected(na) {
            issues.push(SchematicErcIssue {
                code: "ERC_FLOATING_PIN".into(),
                severity: SchematicErcSeverity::Error,
                component_id: Some(c.id.clone()),
                net: None,
                message: format!("{} pin A is unconnected (NC)", c.label),
            });
        } else {
            if is_gnd(na) {
                has_gnd = true;
            }
            *net_pin_counts.entry(na.to_string()).or_insert(0) += 1;
        }

        if is_unconnected(nb) {
            issues.push(SchematicErcIssue {
                code: "ERC_FLOATING_PIN".into(),
                severity: SchematicErcSeverity::Error,
                component_id: Some(c.id.clone()),
                net: None,
                message: format!("{} pin B is unconnected (NC)", c.label),
            });
        } else {
            if is_gnd(nb) {
                has_gnd = true;
            }
            *net_pin_counts.entry(nb.to_string()).or_insert(0) += 1;
        }

        if !is_unconnected(na) && !is_unconnected(nb) && na.eq_ignore_ascii_case(nb) {
            issues.push(SchematicErcIssue {
                code: "ERC_SHORTED_PART".into(),
                severity: SchematicErcSeverity::Error,
                component_id: Some(c.id.clone()),
                net: Some(na.to_string()),
                message: format!("{} terminals A & B are shorted on net '{}'", c.label, na),
            });
        }

        let is_zero_ohm = c.kind.eq_ignore_ascii_case("wire")
            || c.kind.eq_ignore_ascii_case("jumper")
            || c.value_ohm.map(|r| r <= 0.01).unwrap_or(false);
        if is_zero_ohm && ((is_power(na) && is_gnd(nb)) || (is_gnd(na) && is_power(nb))) {
            issues.push(SchematicErcIssue {
                code: "ERC_POWER_SHORT".into(),
                severity: SchematicErcSeverity::Error,
                component_id: Some(c.id.clone()),
                net: Some(na.to_string()),
                message: format!(
                    "Direct power-to-ground short across {} ({} <-> {})",
                    c.label, na, nb
                ),
            });
        }
    }

    if !components.is_empty() && !has_gnd {
        issues.push(SchematicErcIssue {
            code: "ERC_NO_GROUND".into(),
            severity: SchematicErcSeverity::Error,
            component_id: None,
            net: Some("GND".into()),
            message: "Schematic has no ground (GND / 0) reference net".into(),
        });
    }

    for (net, count) in &net_pin_counts {
        if *count == 1 && !is_power(net) && !is_gnd(net) {
            issues.push(SchematicErcIssue {
                code: "ERC_SINGLE_PIN_NET".into(),
                severity: SchematicErcSeverity::Warning,
                component_id: None,
                net: Some(net.clone()),
                message: format!("Net '{net}' connects to only 1 pin (dangling net)"),
            });
        }
    }

    let error_count = issues
        .iter()
        .filter(|i| i.severity == SchematicErcSeverity::Error)
        .count();
    let warning_count = issues
        .iter()
        .filter(|i| i.severity == SchematicErcSeverity::Warning)
        .count();

    SchematicErcReport {
        clean: error_count == 0,
        error_count,
        warning_count,
        net_count: net_pin_counts.len(),
        component_count: components.len(),
        issues,
    }
}
