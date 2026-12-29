//! Unrestricted user-defined logic alphabets and operators (Wave 5A / Audit Sec. 4).
//!
//! Enables users to invent arbitrary multi-valued logics (e.g., Kleene K3,
//! Lukasiewicz L3, Belnap 4-valued FDE, GF(4), balanced ternary, or custom
//! 2..=16-symbol algebras) via either explicit Cayley/truth tables or a safe,
//! deterministic, bounded expression language — with automatic verification of
//! algebraic laws (commutativity, associativity, idempotence, identity,
//! annihilator, monotonicity, involution, Latin-square quasigroup).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const MIN_ALPHABET_SIZE: usize = 2;
pub const MAX_ALPHABET_SIZE: usize = 16;
pub const MAX_CUSTOM_EXPR_LEN: usize = 512;
pub const MAX_CUSTOM_EXPR_DEPTH: usize = 32;
pub const MAX_CUSTOM_DAG_GATES: usize = 64;

/// A user-defined finite logic alphabet with 2..=16 distinct symbols.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAlphabet {
    pub name: String,
    pub symbols: Vec<String>,
    #[serde(default)]
    pub voltages_v: Option<Vec<f64>>,
    /// Optional explicit rank per symbol (defaults to `0..R`) for monotonicity checks.
    #[serde(default)]
    pub order: Option<Vec<usize>>,
}

impl CustomAlphabet {
    /// Validate alphabet invariants fail-closed.
    pub fn validate(&self) -> Result<(), String> {
        let r = self.symbols.len();
        if !(MIN_ALPHABET_SIZE..=MAX_ALPHABET_SIZE).contains(&r) {
            return Err(format!(
                "alphabet '{}' size {r} outside admitted range {MIN_ALPHABET_SIZE}..={MAX_ALPHABET_SIZE}",
                self.name
            ));
        }
        let mut seen = HashSet::new();
        for sym in &self.symbols {
            let trimmed = sym.trim();
            if trimmed.is_empty() || trimmed.len() > 16 {
                return Err(format!("invalid alphabet symbol '{sym}'"));
            }
            if !seen.insert(trimmed.to_string()) {
                return Err(format!(
                    "duplicate symbol '{trimmed}' in alphabet '{}'",
                    self.name
                ));
            }
        }
        if let Some(vs) = &self.voltages_v {
            if vs.len() != r {
                return Err(format!(
                    "voltagesV length {} does not match alphabet size {r}",
                    vs.len()
                ));
            }
            if vs.iter().any(|v| !v.is_finite()) {
                return Err("voltagesV must contain only finite numbers".into());
            }
        }
        if let Some(ord) = &self.order {
            if ord.len() != r {
                return Err(format!(
                    "order length {} does not match alphabet size {r}",
                    ord.len()
                ));
            }
        }
        Ok(())
    }

    pub fn radix(&self) -> usize {
        self.symbols.len()
    }

    /// Resolve voltage levels (explicit or uniform `k * 1.8 / (R - 1)`).
    pub fn resolved_voltages_v(&self) -> Vec<f64> {
        if let Some(vs) = &self.voltages_v {
            return vs.clone();
        }
        let r = self.symbols.len();
        (0..r)
            .map(|k| ((k as f64) * 1.8 / ((r - 1) as f64) * 10_000.0).round() / 10_000.0)
            .collect()
    }

    /// Resolve a symbol name or integer digit string into a canonical index `0..R`.
    pub fn index_of(&self, sym: &str) -> Result<u8, String> {
        if let Some(pos) = self.symbols.iter().position(|s| s == sym) {
            return Ok(pos as u8);
        }
        if let Ok(d) = sym.parse::<usize>() {
            if d < self.symbols.len() {
                return Ok(d as u8);
            }
        }
        Err(format!(
            "unknown symbol '{sym}' for alphabet '{}'",
            self.name
        ))
    }

    pub fn symbol_of(&self, idx: u8) -> Result<&str, String> {
        self.symbols
            .get(usize::from(idx))
            .map(String::as_str)
            .ok_or_else(|| format!("digit {idx} out of range for alphabet '{}'", self.name))
    }
}

/// How a user-defined operator is specified.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum OperatorDef {
    /// Flat row-major truth/Cayley table of length `R^arity`.
    Table { outputs: Vec<u8> },
    /// Safe bounded integer/logic expression over `a`, `b`, `c`, `r`, `max_d`.
    Expr { source: String },
}

/// User-defined operator over a `CustomAlphabet`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomOperatorSpec {
    pub name: String,
    pub arity: usize,
    pub definition: OperatorDef,
}

/// Compiled, validated flat truth table for a custom operator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompiledOperator {
    pub name: String,
    pub arity: usize,
    pub radix: usize,
    pub table: Vec<u8>,
}

impl CompiledOperator {
    pub fn eval(&self, args: &[u8]) -> Result<u8, String> {
        if args.len() != self.arity {
            return Err(format!(
                "operator '{}' expects {} arg(s), got {}",
                self.name,
                self.arity,
                args.len()
            ));
        }
        let mut idx = 0usize;
        for &a in args {
            if usize::from(a) >= self.radix {
                return Err(format!(
                    "operand {a} out of range for radix-{} operator '{}'",
                    self.radix, self.name
                ));
            }
            idx = idx * self.radix + usize::from(a);
        }
        Ok(self.table[idx])
    }
}

/// Compile and validate a `CustomOperatorSpec` against an alphabet fail-closed.
pub fn compile_custom_operator(
    alphabet: &CustomAlphabet,
    spec: &CustomOperatorSpec,
) -> Result<CompiledOperator, String> {
    alphabet.validate()?;
    let r = alphabet.radix();
    if spec.name.trim().is_empty() {
        return Err("custom operator name cannot be empty".into());
    }
    if !(1..=3).contains(&spec.arity) {
        return Err(format!(
            "operator '{}' arity {} outside admitted range 1..=3",
            spec.name, spec.arity
        ));
    }
    let expected_len = r
        .checked_pow(spec.arity as u32)
        .ok_or("operator table size overflow")?;

    let table = match &spec.definition {
        OperatorDef::Table { outputs } => {
            if outputs.len() != expected_len {
                return Err(format!(
                    "operator '{}' table length {} != R^arity ({expected_len})",
                    spec.name,
                    outputs.len()
                ));
            }
            for (i, &val) in outputs.iter().enumerate() {
                if usize::from(val) >= r {
                    return Err(format!(
                        "operator '{}' table[{i}] = {val} out of range 0..{r}",
                        spec.name
                    ));
                }
            }
            outputs.clone()
        }
        OperatorDef::Expr { source } => {
            if source.len() > MAX_CUSTOM_EXPR_LEN {
                return Err(format!(
                    "operator '{}' expression exceeds {MAX_CUSTOM_EXPR_LEN} chars",
                    spec.name
                ));
            }
            let ast = parse_expr(source)?;
            let mut out = Vec::with_capacity(expected_len);
            for flat in 0..expected_len {
                let mut rem = flat;
                let mut digits = [0i64; 3];
                for pos in (0..spec.arity).rev() {
                    digits[pos] = (rem % r) as i64;
                    rem /= r;
                }
                let val = eval_expr(&ast, digits[0], digits[1], digits[2], r as i64)?;
                if val < 0 || val >= r as i64 {
                    return Err(format!(
                        "operator '{}' expr produced out-of-range value {val} (expected 0..{r}) at inputs {:?}",
                        spec.name,
                        &digits[..spec.arity]
                    ));
                }
                out.push(val as u8);
            }
            out
        }
    };

    Ok(CompiledOperator {
        name: spec.name.clone(),
        arity: spec.arity,
        radix: r,
        table,
    })
}

/// Automated algebraic law report for a compiled custom operator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorLaws {
    pub name: String,
    pub arity: usize,
    pub commutative: Option<bool>,
    pub commutative_counterexample: Option<Vec<String>>,
    pub associative: Option<bool>,
    pub associative_counterexample: Option<Vec<String>>,
    pub idempotent: Option<bool>,
    pub identity_element: Option<String>,
    pub annihilator_element: Option<String>,
    pub monotone: Option<bool>,
    pub latin_square: Option<bool>,
    pub involution: Option<bool>,
    pub bijective: Option<bool>,
    pub fixed_points: Vec<String>,
}

/// Exhaustively verify fundamental algebraic laws for a unary or binary operator.
pub fn analyze_operator_laws(
    alphabet: &CustomAlphabet,
    op: &CompiledOperator,
) -> Result<OperatorLaws, String> {
    alphabet.validate()?;
    let r = alphabet.radix();
    let ranks: Vec<usize> = alphabet.order.clone().unwrap_or_else(|| (0..r).collect());
    let sym = |d: usize| alphabet.symbols[d].clone();

    if op.arity == 1 {
        let mut involution = true;
        let mut seen = HashSet::new();
        let mut fixed_points = Vec::new();
        let mut monotone = true;
        for a in 0..r {
            let fa = usize::from(op.table[a]);
            seen.insert(fa);
            if fa == a {
                fixed_points.push(sym(a));
            }
            if usize::from(op.table[fa]) != a {
                involution = false;
            }
            for b in 0..r {
                if ranks[a] <= ranks[b] && ranks[fa] > ranks[usize::from(op.table[b])] {
                    monotone = false;
                }
            }
        }
        return Ok(OperatorLaws {
            name: op.name.clone(),
            arity: 1,
            commutative: None,
            commutative_counterexample: None,
            associative: None,
            associative_counterexample: None,
            idempotent: None,
            identity_element: None,
            annihilator_element: None,
            monotone: Some(monotone),
            latin_square: None,
            involution: Some(involution),
            bijective: Some(seen.len() == r),
            fixed_points,
        });
    }

    if op.arity == 2 {
        let f = |a: usize, b: usize| usize::from(op.table[a * r + b]);

        let mut comm_ce = None;
        'comm: for a in 0..r {
            for b in (a + 1)..r {
                if f(a, b) != f(b, a) {
                    comm_ce = Some(vec![sym(a), sym(b)]);
                    break 'comm;
                }
            }
        }

        let mut assoc_ce = None;
        'assoc: for a in 0..r {
            for b in 0..r {
                for c in 0..r {
                    if f(f(a, b), c) != f(a, f(b, c)) {
                        assoc_ce = Some(vec![sym(a), sym(b), sym(c)]);
                        break 'assoc;
                    }
                }
            }
        }

        let idempotent = (0..r).all(|a| f(a, a) == a);
        let identity_element = (0..r)
            .find(|&e| (0..r).all(|a| f(e, a) == a && f(a, e) == a))
            .map(sym);
        let annihilator_element = (0..r)
            .find(|&z| (0..r).all(|a| f(z, a) == z && f(a, z) == z))
            .map(sym);

        let mut monotone = true;
        'mono: for a1 in 0..r {
            for a2 in 0..r {
                if ranks[a1] > ranks[a2] {
                    continue;
                }
                for b1 in 0..r {
                    for b2 in 0..r {
                        if ranks[b1] <= ranks[b2] && ranks[f(a1, b1)] > ranks[f(a2, b2)] {
                            monotone = false;
                            break 'mono;
                        }
                    }
                }
            }
        }

        let latin_square = (0..r).all(|a| {
            let row: HashSet<usize> = (0..r).map(|b| f(a, b)).collect();
            let col: HashSet<usize> = (0..r).map(|b| f(b, a)).collect();
            row.len() == r && col.len() == r
        });

        return Ok(OperatorLaws {
            name: op.name.clone(),
            arity: 2,
            commutative: Some(comm_ce.is_none()),
            commutative_counterexample: comm_ce,
            associative: Some(assoc_ce.is_none()),
            associative_counterexample: assoc_ce,
            idempotent: Some(idempotent),
            identity_element,
            annihilator_element,
            monotone: Some(monotone),
            latin_square: Some(latin_square),
            involution: None,
            bijective: None,
            fixed_points: Vec::new(),
        });
    }

    Ok(OperatorLaws {
        name: op.name.clone(),
        arity: op.arity,
        commutative: None,
        commutative_counterexample: None,
        associative: None,
        associative_counterexample: None,
        idempotent: None,
        identity_element: None,
        annihilator_element: None,
        monotone: None,
        latin_square: None,
        involution: None,
        bijective: None,
        fixed_points: Vec::new(),
    })
}

/// Gate node in a user-defined custom-algebra combinational DAG.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomDagGate {
    pub id: String,
    pub op: String,
    pub inputs: Vec<String>,
}

/// Evaluates an acyclic DAG over user-defined operators and an arbitrary alphabet.
pub fn eval_custom_dag(
    alphabet: &CustomAlphabet,
    operators: &[CompiledOperator],
    gates: &[CustomDagGate],
    primary_inputs: &BTreeMap<String, u8>,
) -> Result<BTreeMap<String, u8>, String> {
    alphabet.validate()?;
    if gates.len() > MAX_CUSTOM_DAG_GATES {
        return Err(format!(
            "custom DAG exceeds {MAX_CUSTOM_DAG_GATES}-gate budget ({} gates)",
            gates.len()
        ));
    }
    let r = alphabet.radix();
    let mut op_map: HashMap<&str, &CompiledOperator> = HashMap::new();
    for op in operators {
        op_map.insert(op.name.as_str(), op);
    }

    let mut values: BTreeMap<String, u8> = BTreeMap::new();
    for (k, &v) in primary_inputs {
        if usize::from(v) >= r {
            return Err(format!("input '{k}' = {v} out of range 0..{r}"));
        }
        values.insert(k.clone(), v);
    }

    let mut resolved = 0usize;
    for _ in 0..=gates.len() {
        let mut progressed = false;
        for g in gates {
            if values.contains_key(&g.id) {
                continue;
            }
            let op = op_map
                .get(g.op.as_str())
                .copied()
                .ok_or_else(|| format!("unknown custom operator '{}' on gate '{}'", g.op, g.id))?;
            if g.inputs.len() != op.arity {
                return Err(format!(
                    "gate '{}' calls '{}' with {} args (expected {})",
                    g.id,
                    g.op,
                    g.inputs.len(),
                    op.arity
                ));
            }
            if g.inputs.iter().all(|src| values.contains_key(src)) {
                let args: Vec<u8> = g.inputs.iter().map(|s| values[s]).collect();
                let y = op.eval(&args)?;
                values.insert(g.id.clone(), y);
                resolved += 1;
                progressed = true;
            }
        }
        if resolved == gates.len() {
            return Ok(values);
        }
        if !progressed {
            break;
        }
    }

    Err("custom DAG has a combinational cycle or unresolved input (refused fail-closed)".into())
}

// ---------------------------------------------------------------------------
// Built-in Showcase Algebras (Kleene K3, Lukasiewicz L3, Belnap FDE, GF(4))
// ---------------------------------------------------------------------------

/// Return a curated starting preset (users can edit or replace every symbol/table freely).
pub fn builtin_algebra_preset(
    preset_id: &str,
) -> Result<(CustomAlphabet, Vec<CustomOperatorSpec>), String> {
    match preset_id.trim().to_ascii_lowercase().as_str() {
        "kleene_k3" => Ok((
            CustomAlphabet {
                name: "Kleene Strong 3-Valued (K3)".into(),
                symbols: vec!["F".into(), "U".into(), "T".into()],
                voltages_v: Some(vec![0.0, 0.9, 1.8]),
                order: Some(vec![0, 1, 2]),
            },
            vec![
                CustomOperatorSpec {
                    name: "K3_NOT".into(),
                    arity: 1,
                    definition: OperatorDef::Expr {
                        source: "2 - a".into(),
                    },
                },
                CustomOperatorSpec {
                    name: "K3_AND".into(),
                    arity: 2,
                    definition: OperatorDef::Expr {
                        source: "min(a, b)".into(),
                    },
                },
                CustomOperatorSpec {
                    name: "K3_OR".into(),
                    arity: 2,
                    definition: OperatorDef::Expr {
                        source: "max(a, b)".into(),
                    },
                },
                CustomOperatorSpec {
                    name: "K3_IMP".into(),
                    arity: 2,
                    definition: OperatorDef::Expr {
                        source: "max(2 - a, b)".into(),
                    },
                },
            ],
        )),
        "lukasiewicz_l3" => Ok((
            CustomAlphabet {
                name: "Lukasiewicz 3-Valued (L3)".into(),
                symbols: vec!["0".into(), "1/2".into(), "1".into()],
                voltages_v: Some(vec![0.0, 0.9, 1.8]),
                order: Some(vec![0, 1, 2]),
            },
            vec![
                CustomOperatorSpec {
                    name: "L3_NOT".into(),
                    arity: 1,
                    definition: OperatorDef::Expr {
                        source: "2 - a".into(),
                    },
                },
                CustomOperatorSpec {
                    name: "L3_IMP".into(),
                    arity: 2,
                    definition: OperatorDef::Expr {
                        source: "min(2, 2 - a + b)".into(),
                    },
                },
                CustomOperatorSpec {
                    name: "L3_STRONG_AND".into(),
                    arity: 2,
                    definition: OperatorDef::Expr {
                        source: "max(0, a + b - 2)".into(),
                    },
                },
                CustomOperatorSpec {
                    name: "L3_STRONG_OR".into(),
                    arity: 2,
                    definition: OperatorDef::Expr {
                        source: "min(2, a + b)".into(),
                    },
                },
            ],
        )),
        "belnap_fde" => Ok((
            CustomAlphabet {
                name: "Belnap 4-Valued Paraconsistent (FDE)".into(),
                // 0 = N (Neither), 1 = F (False), 2 = T (True), 3 = B (Both)
                symbols: vec!["N".into(), "F".into(), "T".into(), "B".into()],
                voltages_v: Some(vec![0.0, 0.6, 1.2, 1.8]),
                order: Some(vec![1, 0, 2, 1]),
            },
            vec![
                CustomOperatorSpec {
                    name: "FDE_NOT".into(),
                    arity: 1,
                    definition: OperatorDef::Table {
                        // NOT(N)=N, NOT(F)=T, NOT(T)=F, NOT(B)=B
                        outputs: vec![0, 2, 1, 3],
                    },
                },
                CustomOperatorSpec {
                    name: "FDE_AND".into(),
                    arity: 2,
                    // Truth-order meet: F <= {N, B} <= T, N /\ B = F
                    definition: OperatorDef::Table {
                        outputs: vec![
                            0, 1, 0, 1, // N /\ {N,F,T,B}
                            1, 1, 1, 1, // F /\ {N,F,T,B}
                            0, 1, 2, 3, // T /\ {N,F,T,B}
                            1, 1, 3, 3, // B /\ {N,F,T,B}
                        ],
                    },
                },
                CustomOperatorSpec {
                    name: "FDE_OR".into(),
                    arity: 2,
                    // Truth-order join: N \/ B = T
                    definition: OperatorDef::Table {
                        outputs: vec![
                            0, 0, 2, 2, // N \/ {N,F,T,B}
                            0, 1, 2, 3, // F \/ {N,F,T,B}
                            2, 2, 2, 2, // T \/ {N,F,T,B}
                            2, 3, 2, 3, // B \/ {N,F,T,B}
                        ],
                    },
                },
                CustomOperatorSpec {
                    name: "FDE_CONSENSUS".into(),
                    arity: 2,
                    // Knowledge-order meet: N <= {F, T} <= B, F /\k T = N
                    definition: OperatorDef::Table {
                        outputs: vec![
                            0, 0, 0, 0, // N
                            0, 1, 0, 1, // F
                            0, 0, 2, 2, // T
                            0, 1, 2, 3, // B
                        ],
                    },
                },
            ],
        )),
        "balanced_ternary" => Ok((
            CustomAlphabet {
                name: "Balanced Ternary (-1, 0, +1)".into(),
                symbols: vec!["-1".into(), "0".into(), "+1".into()],
                voltages_v: Some(vec![0.0, 0.9, 1.8]),
                order: Some(vec![0, 1, 2]),
            },
            vec![
                CustomOperatorSpec {
                    name: "BT_NEG".into(),
                    arity: 1,
                    definition: OperatorDef::Expr {
                        source: "2 - a".into(),
                    },
                },
                CustomOperatorSpec {
                    name: "BT_MIN".into(),
                    arity: 2,
                    definition: OperatorDef::Expr {
                        source: "min(a, b)".into(),
                    },
                },
                CustomOperatorSpec {
                    name: "BT_MAX".into(),
                    arity: 2,
                    definition: OperatorDef::Expr {
                        source: "max(a, b)".into(),
                    },
                },
                CustomOperatorSpec {
                    name: "BT_SUM".into(),
                    arity: 2,
                    definition: OperatorDef::Table {
                        outputs: vec![2, 0, 1, 0, 1, 2, 1, 2, 0],
                    },
                },
                CustomOperatorSpec {
                    name: "BT_CARRY".into(),
                    arity: 2,
                    definition: OperatorDef::Table {
                        outputs: vec![0, 1, 1, 1, 1, 1, 1, 1, 2],
                    },
                },
                CustomOperatorSpec {
                    name: "BT_MUL".into(),
                    arity: 2,
                    definition: OperatorDef::Table {
                        outputs: vec![2, 1, 0, 1, 1, 1, 0, 1, 2],
                    },
                },
            ],
        )),
        "unbalanced_ternary" => Ok((
            CustomAlphabet {
                name: "Unbalanced Ternary (0, 1, 2)".into(),
                symbols: vec!["0".into(), "1".into(), "2".into()],
                voltages_v: Some(vec![0.0, 0.9, 1.8]),
                order: Some(vec![0, 1, 2]),
            },
            vec![
                CustomOperatorSpec {
                    name: "T_NOT".into(),
                    arity: 1,
                    definition: OperatorDef::Expr {
                        source: "2 - a".into(),
                    },
                },
                CustomOperatorSpec {
                    name: "T_MIN".into(),
                    arity: 2,
                    definition: OperatorDef::Expr {
                        source: "min(a, b)".into(),
                    },
                },
                CustomOperatorSpec {
                    name: "T_MAX".into(),
                    arity: 2,
                    definition: OperatorDef::Expr {
                        source: "max(a, b)".into(),
                    },
                },
                CustomOperatorSpec {
                    name: "T_SUM".into(),
                    arity: 2,
                    definition: OperatorDef::Table {
                        outputs: vec![0, 1, 2, 1, 2, 0, 2, 0, 1],
                    },
                },
                CustomOperatorSpec {
                    name: "T_CARRY".into(),
                    arity: 2,
                    definition: OperatorDef::Table {
                        outputs: vec![0, 0, 0, 0, 0, 1, 0, 1, 1],
                    },
                },
            ],
        )),
        "quaternary_q4" => Ok((
            CustomAlphabet {
                name: "Quaternary Q4 (0, 1, 2, 3)".into(),
                symbols: vec!["0".into(), "1".into(), "2".into(), "3".into()],
                voltages_v: Some(vec![0.0, 0.6, 1.2, 1.8]),
                order: Some(vec![0, 1, 2, 3]),
            },
            vec![
                CustomOperatorSpec {
                    name: "Q4_NOT".into(),
                    arity: 1,
                    definition: OperatorDef::Expr {
                        source: "3 - a".into(),
                    },
                },
                CustomOperatorSpec {
                    name: "Q4_MIN".into(),
                    arity: 2,
                    definition: OperatorDef::Expr {
                        source: "min(a, b)".into(),
                    },
                },
                CustomOperatorSpec {
                    name: "Q4_MAX".into(),
                    arity: 2,
                    definition: OperatorDef::Expr {
                        source: "max(a, b)".into(),
                    },
                },
                CustomOperatorSpec {
                    name: "Q4_SUM".into(),
                    arity: 2,
                    definition: OperatorDef::Table {
                        outputs: vec![0, 1, 2, 3, 1, 2, 3, 0, 2, 3, 0, 1, 3, 0, 1, 2],
                    },
                },
                CustomOperatorSpec {
                    name: "Q4_CARRY".into(),
                    arity: 2,
                    definition: OperatorDef::Table {
                        outputs: vec![0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 1, 0, 1, 1, 1],
                    },
                },
            ],
        )),        "gf4" => Ok((
            CustomAlphabet {
                name: "Galois Field GF(4)".into(),
                symbols: vec!["0".into(), "1".into(), "a".into(), "a2".into()],
                voltages_v: Some(vec![0.0, 0.6, 1.2, 1.8]),
                order: None,
            },
            vec![
                CustomOperatorSpec {
                    name: "GF4_ADD".into(),
                    arity: 2,
                    definition: OperatorDef::Expr {
                        source: "a ^ b".into(),
                    },
                },
                CustomOperatorSpec {
                    name: "GF4_MUL".into(),
                    arity: 2,
                    definition: OperatorDef::Expr {
                        source: "gf4_mul(a, b)".into(),
                    },
                },
            ],
        )),
        other => Err(format!(
            "unknown algebra preset '{other}' (expected kleene_k3|lukasiewicz_l3|belnap_fde|balanced_ternary|unbalanced_ternary|quaternary_q4|gf4)"
        )),
    }
}

// ---------------------------------------------------------------------------
// Safe Bounded Expression Parser & Evaluator (No eval / No panics)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Expr {
    Num(i64),
    Var(char),
    Radix,
    MaxDigit,
    Unary(UnaryOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}

#[derive(Debug, Clone, Copy)]
enum UnaryOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Num(i64),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Amp,
    Pipe,
    Caret,
    Bang,
    EqEq,
    BangEq,
    Lt,
    Le,
    Gt,
    Ge,
    Question,
    Colon,
    LParen,
    RParen,
    Comma,
}

fn tokenize(src: &str) -> Result<Vec<Token>, String> {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut out = Vec::new();
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let num = src[start..i]
                .parse::<i64>()
                .map_err(|_| format!("invalid integer literal '{}'", &src[start..i]))?;
            out.push(Token::Num(num));
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            out.push(Token::Ident(src[start..i].to_ascii_lowercase()));
            continue;
        }
        let next = bytes.get(i + 1).copied();
        match (c, next) {
            (b'=', Some(b'=')) => {
                out.push(Token::EqEq);
                i += 2;
            }
            (b'!', Some(b'=')) => {
                out.push(Token::BangEq);
                i += 2;
            }
            (b'<', Some(b'=')) => {
                out.push(Token::Le);
                i += 2;
            }
            (b'>', Some(b'=')) => {
                out.push(Token::Ge);
                i += 2;
            }
            (b'+', _) => {
                out.push(Token::Plus);
                i += 1;
            }
            (b'-', _) => {
                out.push(Token::Minus);
                i += 1;
            }
            (b'*', _) => {
                out.push(Token::Star);
                i += 1;
            }
            (b'/', _) => {
                out.push(Token::Slash);
                i += 1;
            }
            (b'%', _) => {
                out.push(Token::Percent);
                i += 1;
            }
            (b'&', _) => {
                out.push(Token::Amp);
                i += 1;
            }
            (b'|', _) => {
                out.push(Token::Pipe);
                i += 1;
            }
            (b'^', _) => {
                out.push(Token::Caret);
                i += 1;
            }
            (b'!', _) => {
                out.push(Token::Bang);
                i += 1;
            }
            (b'<', _) => {
                out.push(Token::Lt);
                i += 1;
            }
            (b'>', _) => {
                out.push(Token::Gt);
                i += 1;
            }
            (b'?', _) => {
                out.push(Token::Question);
                i += 1;
            }
            (b':', _) => {
                out.push(Token::Colon);
                i += 1;
            }
            (b'(', _) => {
                out.push(Token::LParen);
                i += 1;
            }
            (b')', _) => {
                out.push(Token::RParen);
                i += 1;
            }
            (b',', _) => {
                out.push(Token::Comma);
                i += 1;
            }
            _ => {
                return Err(format!(
                    "unexpected character '{}' in expression",
                    c as char
                ))
            }
        }
    }
    Ok(out)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let tok = self.tokens.get(self.pos).cloned();
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    fn parse_ternary(&mut self, depth: usize) -> Result<Expr, String> {
        if depth > MAX_CUSTOM_EXPR_DEPTH {
            return Err("expression nesting exceeds depth limit".into());
        }
        let cond = self.parse_bitor(depth + 1)?;
        if self.peek() == Some(&Token::Question) {
            self.next();
            let t_branch = self.parse_ternary(depth + 1)?;
            if self.next() != Some(Token::Colon) {
                return Err("expected ':' in ternary expression".into());
            }
            let f_branch = self.parse_ternary(depth + 1)?;
            return Ok(Expr::Ternary(
                Box::new(cond),
                Box::new(t_branch),
                Box::new(f_branch),
            ));
        }
        Ok(cond)
    }

    fn parse_bitor(&mut self, depth: usize) -> Result<Expr, String> {
        let mut lhs = self.parse_bitxor(depth + 1)?;
        while self.peek() == Some(&Token::Pipe) {
            self.next();
            let rhs = self.parse_bitxor(depth + 1)?;
            lhs = Expr::Binary(BinOp::BitOr, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_bitxor(&mut self, depth: usize) -> Result<Expr, String> {
        let mut lhs = self.parse_bitand(depth + 1)?;
        while self.peek() == Some(&Token::Caret) {
            self.next();
            let rhs = self.parse_bitand(depth + 1)?;
            lhs = Expr::Binary(BinOp::BitXor, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_bitand(&mut self, depth: usize) -> Result<Expr, String> {
        let mut lhs = self.parse_cmp(depth + 1)?;
        while self.peek() == Some(&Token::Amp) {
            self.next();
            let rhs = self.parse_cmp(depth + 1)?;
            lhs = Expr::Binary(BinOp::BitAnd, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_cmp(&mut self, depth: usize) -> Result<Expr, String> {
        let mut lhs = self.parse_add(depth + 1)?;
        loop {
            let op = match self.peek() {
                Some(Token::EqEq) => BinOp::Eq,
                Some(Token::BangEq) => BinOp::Ne,
                Some(Token::Lt) => BinOp::Lt,
                Some(Token::Le) => BinOp::Le,
                Some(Token::Gt) => BinOp::Gt,
                Some(Token::Ge) => BinOp::Ge,
                _ => break,
            };
            self.next();
            let rhs = self.parse_add(depth + 1)?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_add(&mut self, depth: usize) -> Result<Expr, String> {
        let mut lhs = self.parse_mul(depth + 1)?;
        loop {
            let op = match self.peek() {
                Some(Token::Plus) => BinOp::Add,
                Some(Token::Minus) => BinOp::Sub,
                _ => break,
            };
            self.next();
            let rhs = self.parse_mul(depth + 1)?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self, depth: usize) -> Result<Expr, String> {
        let mut lhs = self.parse_unary(depth + 1)?;
        loop {
            let op = match self.peek() {
                Some(Token::Star) => BinOp::Mul,
                Some(Token::Slash) => BinOp::Div,
                Some(Token::Percent) => BinOp::Rem,
                _ => break,
            };
            self.next();
            let rhs = self.parse_unary(depth + 1)?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self, depth: usize) -> Result<Expr, String> {
        if depth > MAX_CUSTOM_EXPR_DEPTH {
            return Err("expression nesting exceeds depth limit".into());
        }
        match self.peek() {
            Some(Token::Minus) => {
                self.next();
                Ok(Expr::Unary(
                    UnaryOp::Neg,
                    Box::new(self.parse_unary(depth + 1)?),
                ))
            }
            Some(Token::Bang) => {
                self.next();
                Ok(Expr::Unary(
                    UnaryOp::Not,
                    Box::new(self.parse_unary(depth + 1)?),
                ))
            }
            _ => self.parse_primary(depth + 1),
        }
    }

    fn parse_primary(&mut self, depth: usize) -> Result<Expr, String> {
        match self.next() {
            Some(Token::Num(n)) => Ok(Expr::Num(n)),
            Some(Token::Ident(name)) => {
                if self.peek() == Some(&Token::LParen) {
                    self.next();
                    let mut args = Vec::new();
                    if self.peek() != Some(&Token::RParen) {
                        loop {
                            args.push(self.parse_ternary(depth + 1)?);
                            if self.peek() == Some(&Token::Comma) {
                                self.next();
                            } else {
                                break;
                            }
                        }
                    }
                    if self.next() != Some(Token::RParen) {
                        return Err(format!("missing ')' after call to '{name}'"));
                    }
                    Ok(Expr::Call(name, args))
                } else {
                    match name.as_str() {
                        "a" => Ok(Expr::Var('a')),
                        "b" => Ok(Expr::Var('b')),
                        "c" => Ok(Expr::Var('c')),
                        "r" | "radix" => Ok(Expr::Radix),
                        "max_d" | "top" => Ok(Expr::MaxDigit),
                        _ => Err(format!(
                            "unknown identifier '{name}' in custom operator expression"
                        )),
                    }
                }
            }
            Some(Token::LParen) => {
                let inner = self.parse_ternary(depth + 1)?;
                if self.next() != Some(Token::RParen) {
                    return Err("unclosed '(' in custom operator expression".into());
                }
                Ok(inner)
            }
            other => Err(format!(
                "unexpected token {other:?} in custom operator expression"
            )),
        }
    }
}

fn parse_expr(src: &str) -> Result<Expr, String> {
    let tokens = tokenize(src)?;
    if tokens.is_empty() {
        return Err("empty custom operator expression".into());
    }
    let mut parser = Parser { tokens, pos: 0 };
    let ast = parser.parse_ternary(0)?;
    if parser.pos != parser.tokens.len() {
        return Err(format!(
            "unexpected trailing token {:?}",
            parser.tokens[parser.pos]
        ));
    }
    Ok(ast)
}

fn eval_expr(expr: &Expr, a: i64, b: i64, c: i64, r: i64) -> Result<i64, String> {
    match expr {
        Expr::Num(n) => Ok(*n),
        Expr::Var('a') => Ok(a),
        Expr::Var('b') => Ok(b),
        Expr::Var('c') => Ok(c),
        Expr::Var(v) => Err(format!("unknown variable '{v}'")),
        Expr::Radix => Ok(r),
        Expr::MaxDigit => Ok(r - 1),
        Expr::Unary(UnaryOp::Neg, e) => eval_expr(e, a, b, c, r)?
            .checked_neg()
            .ok_or_else(|| "integer overflow".into()),
        Expr::Unary(UnaryOp::Not, e) => Ok(if eval_expr(e, a, b, c, r)? == 0 { 1 } else { 0 }),
        Expr::Ternary(cond, t, f) => {
            if eval_expr(cond, a, b, c, r)? != 0 {
                eval_expr(t, a, b, c, r)
            } else {
                eval_expr(f, a, b, c, r)
            }
        }
        Expr::Binary(op, l, rhs) => {
            let x = eval_expr(l, a, b, c, r)?;
            let y = eval_expr(rhs, a, b, c, r)?;
            match op {
                BinOp::Add => x.checked_add(y).ok_or_else(|| "integer overflow".into()),
                BinOp::Sub => x.checked_sub(y).ok_or_else(|| "integer overflow".into()),
                BinOp::Mul => x.checked_mul(y).ok_or_else(|| "integer overflow".into()),
                BinOp::Div => {
                    if y == 0 {
                        return Err("division by zero in custom operator".into());
                    }
                    Ok(x.div_euclid(y))
                }
                BinOp::Rem => {
                    if y == 0 {
                        return Err("modulo by zero in custom operator".into());
                    }
                    Ok(x.rem_euclid(y))
                }
                BinOp::BitAnd => Ok(x & y),
                BinOp::BitOr => Ok(x | y),
                BinOp::BitXor => Ok(x ^ y),
                BinOp::Eq => Ok(i64::from(x == y)),
                BinOp::Ne => Ok(i64::from(x != y)),
                BinOp::Lt => Ok(i64::from(x < y)),
                BinOp::Le => Ok(i64::from(x <= y)),
                BinOp::Gt => Ok(i64::from(x > y)),
                BinOp::Ge => Ok(i64::from(x >= y)),
            }
        }
        Expr::Call(name, args) => {
            let vals: Vec<i64> = args
                .iter()
                .map(|arg| eval_expr(arg, a, b, c, r))
                .collect::<Result<_, _>>()?;
            match (name.as_str(), vals.as_slice()) {
                ("min", [x, y]) => Ok((*x).min(*y)),
                ("max", [x, y]) => Ok((*x).max(*y)),
                ("abs", [x]) => Ok(x.abs()),
                ("clamp", [x, lo, hi]) => Ok((*x).clamp(*lo, *hi)),
                ("mod", [x, m]) => {
                    if *m == 0 {
                        return Err("mod(_, 0) division by zero".into());
                    }
                    Ok(x.rem_euclid(*m))
                }
                ("gf4_mul", [x, y]) => {
                    // GF(2^2) multiplication modulo x^2 + x + 1
                    const GF4_MUL: [[i64; 4]; 4] =
                        [[0, 0, 0, 0], [0, 1, 2, 3], [0, 2, 3, 1], [0, 3, 1, 2]];
                    if !(0..=3).contains(x) || !(0..=3).contains(y) {
                        return Err(format!("gf4_mul({x}, {y}) requires operands in 0..=3"));
                    }
                    Ok(GF4_MUL[*x as usize][*y as usize])
                }
                _ => Err(format!(
                    "unsupported function '{name}' with {} argument(s)",
                    vals.len()
                )),
            }
        }
    }
}
