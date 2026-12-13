//! Wave 5A live/WASM dispatch arms for 7-state logic algebra, unrestricted
//! user-defined alphabets/operators, and canonical ROBDD/ROMDD symbolic
//! equivalence verification.

use super::{LiveRequest, LiveResponse};
use ep_core::ProvenanceBadge;
use ep_logic::algebra7::{simulate_7state_network, Gate7Spec, Logic7};
use ep_logic::custom_algebra::{
    analyze_operator_laws, builtin_algebra_preset, compile_custom_operator, eval_custom_dag,
    CustomAlphabet, CustomDagGate, CustomOperatorSpec,
};
use ep_logic::equivalence::{check_symbolic_equivalence, SymbolicCircuit};
use std::collections::BTreeMap;

pub fn dispatch_logic_7state(
    req: &LiveRequest,
    backend: &str,
    inputs: &BTreeMap<String, Logic7>,
    gates: &[Gate7Spec],
) -> LiveResponse {
    match simulate_7state_network(inputs, gates) {
        Ok(result) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedArchitecturalModel,
            "ep-logic::algebra7",
            None,
            serde_json::to_value(&result).unwrap_or_default(),
        ),
        Err(reason) => LiveResponse::refused(
            req,
            backend,
            reason,
            ProvenanceBadge::SimulatedArchitecturalModel,
        ),
    }
}

pub fn dispatch_logic_custom_algebra(
    req: &LiveRequest,
    backend: &str,
    preset: Option<&str>,
    alphabet: Option<&CustomAlphabet>,
    operators: &[CustomOperatorSpec],
    gates: &[CustomDagGate],
    inputs: &BTreeMap<String, u8>,
) -> LiveResponse {
    let (eff_alphabet, eff_ops) = if let Some(preset_id) = preset {
        match builtin_algebra_preset(preset_id) {
            Ok((a, mut ops)) => {
                ops.extend_from_slice(operators);
                (a, ops)
            }
            Err(reason) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedArchitecturalModel,
                );
            }
        }
    } else if let Some(a) = alphabet {
        (a.clone(), operators.to_vec())
    } else {
        return LiveResponse::refused(
            req,
            backend,
            "logicCustomAlgebra requires either 'preset' or 'alphabet'".to_string(),
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    };

    if let Err(reason) = eff_alphabet.validate() {
        return LiveResponse::refused(
            req,
            backend,
            reason,
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    }

    let mut compiled = Vec::with_capacity(eff_ops.len());
    let mut laws = Vec::with_capacity(eff_ops.len());
    for spec in &eff_ops {
        match compile_custom_operator(&eff_alphabet, spec) {
            Ok(c) => match analyze_operator_laws(&eff_alphabet, &c) {
                Ok(law) => {
                    compiled.push(c);
                    laws.push(law);
                }
                Err(reason) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        reason,
                        ProvenanceBadge::SimulatedArchitecturalModel,
                    );
                }
            },
            Err(reason) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedArchitecturalModel,
                );
            }
        }
    }

    let evaluated = if gates.is_empty() {
        None
    } else {
        match eval_custom_dag(&eff_alphabet, &compiled, gates, inputs) {
            Ok(vals) => {
                let symbols: BTreeMap<String, String> = vals
                    .iter()
                    .map(|(k, &d)| (k.clone(), eff_alphabet.symbols[usize::from(d)].clone()))
                    .collect();
                Some(serde_json::json!({
                    "digits": vals,
                    "symbols": symbols,
                }))
            }
            Err(reason) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    reason,
                    ProvenanceBadge::SimulatedArchitecturalModel,
                );
            }
        }
    };

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedArchitecturalModel,
        "ep-logic::custom_algebra",
        None,
        serde_json::json!({
            "alphabet": {
                "name": eff_alphabet.name,
                "radix": eff_alphabet.radix(),
                "symbols": eff_alphabet.symbols,
                "voltagesV": eff_alphabet.resolved_voltages_v(),
            },
            "compiledOperators": compiled,
            "laws": laws,
            "evaluated": evaluated,
        }),
    )
}

pub fn dispatch_logic_equivalence(
    req: &LiveRequest,
    backend: &str,
    radix: usize,
    lhs: &SymbolicCircuit,
    rhs: &SymbolicCircuit,
    alphabet: Option<&CustomAlphabet>,
    custom_operators: &[CustomOperatorSpec],
) -> LiveResponse {
    match check_symbolic_equivalence(radix, lhs, rhs, alphabet, custom_operators) {
        Ok(report) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedArchitecturalModel,
            "ep-logic::equivalence",
            None,
            serde_json::to_value(&report).unwrap_or_default(),
        ),
        Err(reason) => LiveResponse::refused(
            req,
            backend,
            reason,
            ProvenanceBadge::SimulatedArchitecturalModel,
        ),
    }
}
