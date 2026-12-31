//! TODO V2-6.1 — Acausal Multiphysics DAE Compiler:
//! - Conservation connectors (`potential` / `flow` across electrical, thermal, mechanical, hydraulic domains)
//! - Symbolic time differentiation (`der(...)`) with algebraic simplification
//! - Pantelides structural index reduction & Mattsson–Söderlind dummy derivative selection
//! - Tarjan Block Lower Triangular (BLT) SCC causalization
//! - Algebraic-loop tearing & RK4 / BDF-1 Index-1 DAE transient integration
//!
//! Zero unsafe code, zero new runtime dependencies, wasm32-compatible.

use crate::expr_device::Dual;
use crate::invention_engine::{parse_inv_expr, BinOp, InvExpr};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

// ---------------------------------------------------------------------------
// Conservation Connectors & Acausal System Specification
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorDomain {
    Electrical,
    Thermal,
    MechanicalTranslational,
    MechanicalRotational,
    Hydraulic,
    Magnetic,
    Optical,
}

/// Hybrid discrete-continuous event descriptor (`when <condition> then reinit(<state_var>, <reinit_expr>)`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HybridEventSpec {
    pub label: String,
    /// Boolean zero-crossing expression (e.g. `"y <= 0"`).
    pub condition: String,
    /// Flattened variable name to re-initialize when `condition` becomes true.
    pub state_var: String,
    /// Re-initialization expression supporting `pre(var)` references.
    pub reinit_expr: String,
}

/// Acausal DAE specification extended with hybrid `when`/`reinit` events while keeping
/// `AcausalSystemSpec` 100% backward-compatible for existing callers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HybridAcausalSystem {
    pub system: AcausalSystemSpec,
    #[serde(default)]
    pub events: Vec<HybridEventSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorTerminal {
    /// Across / effort variable (e.g. voltage `v`, temperature `T`, velocity `v`, pressure `p`).
    pub potential_var: String,
    /// Through / flux variable flowing into the component (e.g. current `i`, heat flow `q`, force `f`).
    pub flow_var: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConservationNode {
    pub name: String,
    pub domain: ConnectorDomain,
    pub terminals: Vec<ConnectorTerminal>,
    /// If `Some(v_ref)`, pins every terminal's potential to `v_ref` (reference/ground node);
    /// otherwise enforces equal potentials across terminals and zero net flow sum.
    pub reference_potential: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcausalEquationSpec {
    pub label: String,
    /// Either `"lhs = rhs"` or a single residual expression `"expr"` representing `expr = 0`.
    pub equation: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcausalSystemSpec {
    pub name: String,
    pub parameters: BTreeMap<String, f64>,
    pub variables: Vec<String>,
    pub initial_guesses: BTreeMap<String, f64>,
    pub conservation_nodes: Vec<ConservationNode>,
    pub equations: Vec<AcausalEquationSpec>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcausalIntegratorKind {
    Rk4,
    Bdf1,
    RadauIia5,
    Bdf15,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcausalSimOptions {
    pub t_end_s: f64,
    pub dt_s: f64,
    pub integrator: AcausalIntegratorKind,
    pub newton_tol: f64,
    pub max_newton_iters: usize,
}

impl Default for AcausalSimOptions {
    fn default() -> Self {
        Self {
            t_end_s: 1.0,
            dt_s: 0.01,
            integrator: AcausalIntegratorKind::Rk4,
            newton_tol: 1e-10,
            max_newton_iters: 40,
        }
    }
}

// ---------------------------------------------------------------------------
// Symbolic Differentiation, Simplification & Forward Dual AD Evaluator
// ---------------------------------------------------------------------------

fn deriv_var_name(base: &str, order: usize) -> String {
    match order {
        0 => base.to_string(),
        1 => format!("der__{base}"),
        k => format!("der{k}__{base}"),
    }
}

fn split_deriv_var_name(name: &str) -> (String, usize) {
    if let Some(rest) = name.strip_prefix("der__") {
        return (rest.to_string(), 1);
    }
    if let Some(rest) = name.strip_prefix("der") {
        if let Some((num_s, base)) = rest.split_once("__") {
            if let Ok(k) = num_s.parse::<usize>() {
                if k >= 2 {
                    return (base.to_string(), k);
                }
            }
        }
    }
    (name.to_string(), 0)
}

fn next_deriv_name(name: &str) -> String {
    let (base, ord) = split_deriv_var_name(name);
    deriv_var_name(&base, ord + 1)
}

fn is_zero_expr(e: &InvExpr) -> bool {
    matches!(e, InvExpr::Num(v) if v.abs() == 0.0)
}

fn is_one_expr(e: &InvExpr) -> bool {
    matches!(e, InvExpr::Num(v) if (*v - 1.0).abs() == 0.0)
}

fn simplify_expr(expr: InvExpr) -> InvExpr {
    match expr {
        InvExpr::Num(v) => {
            if v == 0.0 {
                InvExpr::Num(0.0)
            } else {
                InvExpr::Num(v)
            }
        }
        InvExpr::Var(s) => InvExpr::Var(s),
        InvExpr::Neg(inner) => {
            let s = simplify_expr(*inner);
            match s {
                InvExpr::Num(v) => InvExpr::Num(-v),
                InvExpr::Neg(x) => *x,
                other => InvExpr::Neg(Box::new(other)),
            }
        }
        InvExpr::BinOp(op, l, r) => {
            let a = simplify_expr(*l);
            let b = simplify_expr(*r);
            match (op, &a, &b) {
                (BinOp::Add, InvExpr::Num(x), InvExpr::Num(y)) => InvExpr::Num(x + y),
                (BinOp::Sub, InvExpr::Num(x), InvExpr::Num(y)) => InvExpr::Num(x - y),
                (BinOp::Mul, InvExpr::Num(x), InvExpr::Num(y)) => InvExpr::Num(x * y),
                (BinOp::Div, InvExpr::Num(x), InvExpr::Num(y)) if y.abs() > 0.0 => {
                    InvExpr::Num(x / y)
                }
                (BinOp::Pow, InvExpr::Num(x), InvExpr::Num(y)) => InvExpr::Num(x.powf(*y)),
                (BinOp::Add, _, _) if is_zero_expr(&a) => b,
                (BinOp::Add, _, _) if is_zero_expr(&b) => a,
                (BinOp::Sub, _, _) if is_zero_expr(&b) => a,
                (BinOp::Sub, _, _) if is_zero_expr(&a) => simplify_expr(InvExpr::Neg(Box::new(b))),
                (BinOp::Mul, _, _) if is_zero_expr(&a) || is_zero_expr(&b) => InvExpr::Num(0.0),
                (BinOp::Mul, _, _) if is_one_expr(&a) => b,
                (BinOp::Mul, _, _) if is_one_expr(&b) => a,
                (BinOp::Div, _, _) if is_zero_expr(&a) => InvExpr::Num(0.0),
                (BinOp::Div, _, _) if is_one_expr(&b) => a,
                (BinOp::Pow, _, _) if is_zero_expr(&b) => InvExpr::Num(1.0),
                (BinOp::Pow, _, _) if is_one_expr(&b) => a,
                _ => InvExpr::BinOp(op, Box::new(a), Box::new(b)),
            }
        }
        InvExpr::Call(name, args) => {
            let sargs: Vec<InvExpr> = args.into_iter().map(simplify_expr).collect();
            InvExpr::Call(name, sargs)
        }
    }
}

fn symbolic_time_deriv(expr: &InvExpr, params: &BTreeSet<String>) -> Result<InvExpr, String> {
    let raw = match expr {
        InvExpr::Num(_) => InvExpr::Num(0.0),
        InvExpr::Var(name) => {
            if name == "t" {
                InvExpr::Num(1.0)
            } else if params.contains(name) {
                InvExpr::Num(0.0)
            } else {
                InvExpr::Var(next_deriv_name(name))
            }
        }
        InvExpr::Neg(inner) => InvExpr::Neg(Box::new(symbolic_time_deriv(inner, params)?)),
        InvExpr::BinOp(op, l, r) => {
            let dl = symbolic_time_deriv(l, params)?;
            let dr = symbolic_time_deriv(r, params)?;
            match op {
                BinOp::Add => InvExpr::BinOp(BinOp::Add, Box::new(dl), Box::new(dr)),
                BinOp::Sub => InvExpr::BinOp(BinOp::Sub, Box::new(dl), Box::new(dr)),
                BinOp::Mul => {
                    let t1 = InvExpr::BinOp(BinOp::Mul, Box::new(dl), r.clone());
                    let t2 = InvExpr::BinOp(BinOp::Mul, l.clone(), Box::new(dr));
                    InvExpr::BinOp(BinOp::Add, Box::new(t1), Box::new(t2))
                }
                BinOp::Div => {
                    let num1 = InvExpr::BinOp(BinOp::Mul, Box::new(dl), r.clone());
                    let num2 = InvExpr::BinOp(BinOp::Mul, l.clone(), Box::new(dr));
                    let num = InvExpr::BinOp(BinOp::Sub, Box::new(num1), Box::new(num2));
                    let den = InvExpr::BinOp(BinOp::Mul, r.clone(), r.clone());
                    InvExpr::BinOp(BinOp::Div, Box::new(num), Box::new(den))
                }
                BinOp::Pow => match r.as_ref() {
                    InvExpr::Num(n) => {
                        let p =
                            InvExpr::BinOp(BinOp::Pow, l.clone(), Box::new(InvExpr::Num(*n - 1.0)));
                        let c = InvExpr::BinOp(BinOp::Mul, Box::new(InvExpr::Num(*n)), Box::new(p));
                        InvExpr::BinOp(BinOp::Mul, Box::new(c), Box::new(dl))
                    }
                    _ => {
                        // d(a^b)/dt = a^b * (db*ln(a) + b*da/a)
                        let ab = InvExpr::BinOp(BinOp::Pow, l.clone(), r.clone());
                        let t1 = InvExpr::BinOp(
                            BinOp::Mul,
                            Box::new(dr),
                            Box::new(InvExpr::Call("ln".into(), vec![*l.clone()])),
                        );
                        let t2 = InvExpr::BinOp(
                            BinOp::Div,
                            Box::new(InvExpr::BinOp(BinOp::Mul, r.clone(), Box::new(dl))),
                            l.clone(),
                        );
                        InvExpr::BinOp(
                            BinOp::Mul,
                            Box::new(ab),
                            Box::new(InvExpr::BinOp(BinOp::Add, Box::new(t1), Box::new(t2))),
                        )
                    }
                },
                other => {
                    return Err(format!(
                        "cannot symbolically differentiate relational/boolean op {other:?}"
                    ));
                }
            }
        }
        InvExpr::Call(name, args) => {
            if args.len() != 1 {
                return Err(format!(
                    "symbolic time derivative does not support {}-argument call '{name}'",
                    args.len()
                ));
            }
            let u = &args[0];
            let du = symbolic_time_deriv(u, params)?;
            match name.as_str() {
                "der" => {
                    let first = symbolic_time_deriv(u, params)?;
                    symbolic_time_deriv(&first, params)?
                }
                "sin" => InvExpr::BinOp(
                    BinOp::Mul,
                    Box::new(InvExpr::Call("cos".into(), vec![u.clone()])),
                    Box::new(du),
                ),
                "cos" => InvExpr::BinOp(
                    BinOp::Mul,
                    Box::new(InvExpr::Neg(Box::new(InvExpr::Call(
                        "sin".into(),
                        vec![u.clone()],
                    )))),
                    Box::new(du),
                ),
                "exp" => InvExpr::BinOp(
                    BinOp::Mul,
                    Box::new(InvExpr::Call("exp".into(), vec![u.clone()])),
                    Box::new(du),
                ),
                "ln" | "log" => InvExpr::BinOp(BinOp::Div, Box::new(du), Box::new(u.clone())),
                "sqrt" => InvExpr::BinOp(
                    BinOp::Div,
                    Box::new(du),
                    Box::new(InvExpr::BinOp(
                        BinOp::Mul,
                        Box::new(InvExpr::Num(2.0)),
                        Box::new(InvExpr::Call("sqrt".into(), vec![u.clone()])),
                    )),
                ),
                "tanh" => {
                    let th = InvExpr::Call("tanh".into(), vec![u.clone()]);
                    let sech2 = InvExpr::BinOp(
                        BinOp::Sub,
                        Box::new(InvExpr::Num(1.0)),
                        Box::new(InvExpr::BinOp(
                            BinOp::Mul,
                            Box::new(th.clone()),
                            Box::new(th),
                        )),
                    );
                    InvExpr::BinOp(BinOp::Mul, Box::new(sech2), Box::new(du))
                }
                other => {
                    return Err(format!(
                        "unsupported function '{other}' in symbolic time differentiation"
                    ));
                }
            }
        }
    };
    Ok(simplify_expr(raw))
}

fn canonicalize_der_calls(expr: &InvExpr, params: &BTreeSet<String>) -> Result<InvExpr, String> {
    let out = match expr {
        InvExpr::Num(v) => InvExpr::Num(*v),
        InvExpr::Var(s) => InvExpr::Var(s.clone()),
        InvExpr::Neg(inner) => InvExpr::Neg(Box::new(canonicalize_der_calls(inner, params)?)),
        InvExpr::BinOp(op, l, r) => InvExpr::BinOp(
            *op,
            Box::new(canonicalize_der_calls(l, params)?),
            Box::new(canonicalize_der_calls(r, params)?),
        ),
        InvExpr::Call(name, args) => {
            if name == "der" {
                if args.len() != 1 {
                    return Err("der(...) requires exactly 1 argument".into());
                }
                let inner = canonicalize_der_calls(&args[0], params)?;
                symbolic_time_deriv(&inner, params)?
            } else {
                let mut cargs = Vec::with_capacity(args.len());
                for a in args {
                    cargs.push(canonicalize_der_calls(a, params)?);
                }
                InvExpr::Call(name.clone(), cargs)
            }
        }
    };
    Ok(simplify_expr(out))
}

fn collect_expr_vars(expr: &InvExpr, params: &BTreeSet<String>, out: &mut BTreeSet<String>) {
    match expr {
        InvExpr::Num(_) => {}
        InvExpr::Var(s) => {
            if s != "t" && !params.contains(s) {
                out.insert(s.clone());
            }
        }
        InvExpr::Neg(a) => collect_expr_vars(a, params, out),
        InvExpr::BinOp(_, l, r) => {
            collect_expr_vars(l, params, out);
            collect_expr_vars(r, params, out);
        }
        InvExpr::Call(_, args) => {
            for a in args {
                collect_expr_vars(a, params, out);
            }
        }
    }
}

fn eval_acausal_dual(expr: &InvExpr, env: &BTreeMap<String, Dual>) -> Result<Dual, String> {
    let val = match expr {
        InvExpr::Num(v) => Dual::constant(*v),
        InvExpr::Var(name) => env
            .get(name)
            .copied()
            .ok_or_else(|| format!("missing variable/parameter '{name}' in DAE evaluation"))?,
        InvExpr::Neg(inner) => -eval_acausal_dual(inner, env)?,
        InvExpr::BinOp(op, l, r) => {
            let a = eval_acausal_dual(l, env)?;
            let b = eval_acausal_dual(r, env)?;
            match op {
                BinOp::Add => a + b,
                BinOp::Sub => a - b,
                BinOp::Mul => a * b,
                BinOp::Div => a.checked_div(b)?,
                BinOp::Pow => {
                    if b.deriv == 0.0 {
                        let n = b.val;
                        let v = a.val.powf(n);
                        let d = if n == 0.0 {
                            0.0
                        } else if n == 1.0 {
                            a.deriv
                        } else {
                            n * a.val.powf(n - 1.0) * a.deriv
                        };
                        Dual { val: v, deriv: d }
                    } else {
                        if a.val <= 0.0 {
                            return Err("variable-exponent power requires positive base".into());
                        }
                        let v = a.val.powf(b.val);
                        let d = v * (b.deriv * a.val.ln() + b.val * a.deriv / a.val);
                        Dual { val: v, deriv: d }
                    }
                }
                _ => return Err(format!("unsupported relational op {op:?} in acausal DAE")),
            }
        }
        InvExpr::Call(name, args) => {
            if args.len() != 1 {
                return Err(format!("unsupported function call '{name}'"));
            }
            let u = eval_acausal_dual(&args[0], env)?;
            match name.as_str() {
                "sin" => Dual {
                    val: u.val.sin(),
                    deriv: u.val.cos() * u.deriv,
                },
                "cos" => Dual {
                    val: u.val.cos(),
                    deriv: -u.val.sin() * u.deriv,
                },
                "exp" => {
                    let e = u.val.exp();
                    Dual {
                        val: e,
                        deriv: e * u.deriv,
                    }
                }
                "ln" | "log" => {
                    if u.val <= 0.0 {
                        return Err("ln() requires positive argument".into());
                    }
                    Dual {
                        val: u.val.ln(),
                        deriv: u.deriv / u.val,
                    }
                }
                "sqrt" => {
                    if u.val < 0.0 {
                        return Err("sqrt() requires non-negative argument".into());
                    }
                    let s = u.val.sqrt();
                    let d = if s > 0.0 { u.deriv / (2.0 * s) } else { 0.0 };
                    Dual { val: s, deriv: d }
                }
                "tanh" => {
                    let th = u.val.tanh();
                    Dual {
                        val: th,
                        deriv: (1.0 - th * th) * u.deriv,
                    }
                }
                other => return Err(format!("unsupported function '{other}' in DAE")),
            }
        }
    };
    if !val.val.is_finite() || !val.deriv.is_finite() {
        return Err("non-finite residual or Jacobian entry in acausal DAE".into());
    }
    Ok(val)
}

fn parse_residual_expr(src: &str, params: &BTreeSet<String>) -> Result<InvExpr, String> {
    let trimmed = src.trim();
    if trimmed.is_empty() {
        return Err("empty acausal equation".into());
    }
    // Split on single '=' (not '==', '<=', '>=', '!=')
    let bytes = trimmed.as_bytes();
    let mut eq_pos = None;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'=' {
            let prev = i.checked_sub(1).map(|p| bytes[p]);
            let next = bytes.get(i + 1).copied();
            if matches!(prev, Some(b'<') | Some(b'>') | Some(b'!') | Some(b'='))
                || next == Some(b'=')
            {
                continue;
            }
            if eq_pos.is_some() {
                return Err(format!("multiple '=' signs in equation '{trimmed}'"));
            }
            eq_pos = Some(i);
        }
    }
    let raw = if let Some(pos) = eq_pos {
        let lhs = parse_inv_expr(&trimmed[..pos])?;
        let rhs = parse_inv_expr(&trimmed[(pos + 1)..])?;
        InvExpr::BinOp(BinOp::Sub, Box::new(lhs), Box::new(rhs))
    } else {
        parse_inv_expr(trimmed)?
    };
    canonicalize_der_calls(&raw, params)
}

// ---------------------------------------------------------------------------
// Internal Compiled DAE Structures (Pantelides + Dummy Derivatives + BLT + Tearing)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct VarNode {
    name: String,
    order: usize,
    pred_var: Option<usize>,
    deriv_var: Option<usize>,
}

#[derive(Debug, Clone)]
struct EqNode {
    label: String,
    expr: InvExpr,
    diff_order: usize,
    deriv_eq: Option<usize>,
    inc_vars: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BltBlockSummary {
    pub block_index: usize,
    pub equation_labels: Vec<String>,
    pub unknown_names: Vec<String>,
    pub is_algebraic_loop: bool,
    pub tearing_vars: Vec<String>,
    pub torn_sequential_count: usize,
    pub residual_count: usize,
}

#[derive(Debug, Clone)]
struct CompiledBltBlock {
    equations: Vec<usize>,
    unknowns: Vec<usize>,
    /// Torn sequential pairs `(eq_idx, unknown_var_idx)` evaluated inside tearing loop.
    torn_steps: Vec<(usize, usize)>,
    tearing_vars: Vec<usize>,
    residual_equations: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcausalCompileReport {
    pub system_name: String,
    pub original_equation_count: usize,
    pub conservation_equations_generated: usize,
    pub pantelides_differentiations: usize,
    pub structural_index: usize,
    pub total_compiled_equations: usize,
    pub dynamic_states: Vec<String>,
    pub dummy_derivatives: Vec<String>,
    pub algebraic_unknowns: Vec<String>,
    pub blt_blocks: Vec<BltBlockSummary>,
    pub algebraic_loop_count: usize,
    pub max_blt_block_size: usize,
    pub total_tearing_vars: usize,
}

#[derive(Debug, Clone)]
pub struct CompiledAcausalDae {
    pub spec: AcausalSystemSpec,
    vars: Vec<VarNode>,
    eqs: Vec<EqNode>,
    /// Indices into `vars` that are integrated as dynamic ODE states (each has `deriv_var.is_some()`).
    dynamic_state_vars: Vec<usize>,

    blt_blocks: Vec<CompiledBltBlock>,
    pub report: AcausalCompileReport,
}

fn ensure_var_chain(
    vars: &mut Vec<VarNode>,
    name_to_id: &mut BTreeMap<String, usize>,
    name: &str,
) -> usize {
    if let Some(&id) = name_to_id.get(name) {
        return id;
    }
    let (base, ord) = split_deriv_var_name(name);
    let mut prev_id: Option<usize> = None;
    for k in 0..=ord {
        let nm = deriv_var_name(&base, k);
        let id = if let Some(&existing) = name_to_id.get(&nm) {
            existing
        } else {
            let new_id = vars.len();
            vars.push(VarNode {
                name: nm.clone(),
                order: k,
                pred_var: prev_id,
                deriv_var: None,
            });
            name_to_id.insert(nm, new_id);
            new_id
        };
        if let Some(p) = prev_id {
            vars[p].deriv_var = Some(id);
            vars[id].pred_var = Some(p);
        }
        prev_id = Some(id);
    }
    prev_id.unwrap()
}

/// Maximum cardinality bipartite matching (Kuhn's augmenting path) on `n_left` -> `n_right`.
fn max_bipartite_matching(adj: &[Vec<usize>], n_right: usize) -> (Vec<Option<usize>>, usize) {
    let n_left = adj.len();
    let mut right_match: Vec<Option<usize>> = vec![None; n_right];
    let mut left_match: Vec<Option<usize>> = vec![None; n_left];

    fn dfs(
        u: usize,
        adj: &[Vec<usize>],
        visited_r: &mut [bool],
        right_match: &mut [Option<usize>],
        left_match: &mut [Option<usize>],
    ) -> bool {
        for &v in &adj[u] {
            if visited_r[v] {
                continue;
            }
            visited_r[v] = true;
            if right_match[v].is_none()
                || dfs(
                    right_match[v].unwrap(),
                    adj,
                    visited_r,
                    right_match,
                    left_match,
                )
            {
                right_match[v] = Some(u);
                left_match[u] = Some(v);
                return true;
            }
        }
        false
    }

    let mut matched = 0usize;
    for u in 0..n_left {
        let mut visited_r = vec![false; n_right];
        if dfs(u, adj, &mut visited_r, &mut right_match, &mut left_match) {
            matched += 1;
        }
    }
    (left_match, matched)
}

/// Tarjan's Strongly Connected Components in forward causal order:
/// if `u` has edge `u -> v` ("`u` depends on `v`"), `v`'s SCC appears BEFORE `u`'s SCC.
fn tarjan_scc(adj: &[Vec<usize>]) -> Vec<Vec<usize>> {
    struct State {
        index: usize,
        indices: Vec<Option<usize>>,
        lowlink: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        sccs: Vec<Vec<usize>>,
    }

    fn strongconnect(v: usize, adj: &[Vec<usize>], st: &mut State) {
        st.indices[v] = Some(st.index);
        st.lowlink[v] = st.index;
        st.index += 1;
        st.stack.push(v);
        st.on_stack[v] = true;

        for &w in &adj[v] {
            if st.indices[w].is_none() {
                strongconnect(w, adj, st);
                st.lowlink[v] = st.lowlink[v].min(st.lowlink[w]);
            } else if st.on_stack[w] {
                st.lowlink[v] = st.lowlink[v].min(st.indices[w].unwrap());
            }
        }

        if st.lowlink[v] == st.indices[v].unwrap() {
            let mut comp = Vec::new();
            while let Some(w) = st.stack.pop() {
                st.on_stack[w] = false;
                comp.push(w);
                if w == v {
                    break;
                }
            }
            comp.sort_unstable();
            st.sccs.push(comp);
        }
    }

    let n = adj.len();
    let mut st = State {
        index: 0,
        indices: vec![None; n],
        lowlink: vec![0; n],
        on_stack: vec![false; n],
        stack: Vec::new(),
        sccs: Vec::new(),
    };
    for v in 0..n {
        if st.indices[v].is_none() {
            strongconnect(v, adj, &mut st);
        }
    }
    st.sccs
}

/// Greedy minimum-feedback-set tearing for an algebraic loop SCC (`size >= 2`).
fn tear_algebraic_loop(
    block_eqs: &[usize],
    block_unknowns: &[usize],
    eqs: &[EqNode],
) -> (Vec<usize>, Vec<(usize, usize)>, Vec<usize>) {
    let mut remaining_eqs: BTreeSet<usize> = block_eqs.iter().copied().collect();
    let mut remaining_vars: BTreeSet<usize> = block_unknowns.iter().copied().collect();
    let mut tearing_vars: Vec<usize> = Vec::new();
    let mut torn_steps: Vec<(usize, usize)> = Vec::new();

    loop {
        // 1. Peel all equations that currently contain exactly 1 unsolved block unknown
        let mut peeled = true;
        while peeled {
            peeled = false;
            let mut found: Option<(usize, usize)> = None;
            for &e in &remaining_eqs {
                let mut hits = Vec::new();
                for &v in &eqs[e].inc_vars {
                    if remaining_vars.contains(&v) {
                        hits.push(v);
                    }
                }
                if hits.len() == 1 {
                    found = Some((e, hits[0]));
                    break;
                }
            }
            if let Some((e, v)) = found {
                remaining_eqs.remove(&e);
                remaining_vars.remove(&v);
                torn_steps.push((e, v));
                peeled = true;
            }
        }

        if remaining_vars.is_empty() {
            break;
        }

        // 2. Pick the remaining unknown appearing in the most remaining equations as a tearing var
        let mut best_v = None;
        let mut best_deg = 0usize;
        for &v in &remaining_vars {
            let deg = remaining_eqs
                .iter()
                .filter(|&&e| eqs[e].inc_vars.contains(&v))
                .count();
            if deg > best_deg || best_v.is_none() {
                best_deg = deg;
                best_v = Some(v);
            }
        }
        let chosen_v = best_v.unwrap();
        remaining_vars.remove(&chosen_v);
        tearing_vars.push(chosen_v);
    }

    let residual_equations: Vec<usize> = remaining_eqs.into_iter().collect();
    (tearing_vars, torn_steps, residual_equations)
}

/// Compile an `AcausalSystemSpec`: expand conservation connectors, run Pantelides
/// structural index reduction + dummy derivative selection, Tarjan BLT sorting, and tearing.
pub fn compile_acausal_dae(spec: &AcausalSystemSpec) -> Result<CompiledAcausalDae, String> {
    if spec.variables.is_empty() {
        return Err("acausal system must declare at least 1 variable".into());
    }
    for (k, &v) in &spec.parameters {
        if !v.is_finite() {
            return Err(format!("non-finite parameter '{k}' = {v}"));
        }
    }
    let param_set: BTreeSet<String> = spec.parameters.keys().cloned().collect();

    // 1. Expand conservation connectors into Kirchhoff potential + flow equations
    let mut all_eq_specs = spec.equations.clone();
    let mut conservation_count = 0usize;
    for node in &spec.conservation_nodes {
        if node.terminals.is_empty() {
            return Err(format!(
                "conservation node '{}' has zero terminals",
                node.name
            ));
        }
        if let Some(v_ref) = node.reference_potential {
            for (idx, term) in node.terminals.iter().enumerate() {
                all_eq_specs.push(AcausalEquationSpec {
                    label: format!("node:{}:ref_pot_{idx}", node.name),
                    equation: format!("{} = {:.16}", term.potential_var, v_ref),
                });
                conservation_count += 1;
            }
        } else {
            let p0 = &node.terminals[0].potential_var;
            for (idx, term) in node.terminals.iter().enumerate().skip(1) {
                all_eq_specs.push(AcausalEquationSpec {
                    label: format!("node:{}:eq_pot_{idx}", node.name),
                    equation: format!("{} = {p0}", term.potential_var),
                });
                conservation_count += 1;
            }
            let flow_sum = node
                .terminals
                .iter()
                .map(|t| t.flow_var.as_str())
                .collect::<Vec<_>>()
                .join(" + ");
            all_eq_specs.push(AcausalEquationSpec {
                label: format!("node:{}:flow_sum", node.name),
                equation: format!("{flow_sum} = 0"),
            });
            conservation_count += 1;
        }
    }

    if all_eq_specs.len() != spec.variables.len() {
        return Err(format!(
            "acausal system '{}' is non-square: {} equations (including {} conservation) vs {} variables",
            spec.name,
            all_eq_specs.len(),
            conservation_count,
            spec.variables.len()
        ));
    }

    // 2. Build variable & equation tables
    let mut vars: Vec<VarNode> = Vec::new();
    let mut name_to_id: BTreeMap<String, usize> = BTreeMap::new();
    for v in &spec.variables {
        ensure_var_chain(&mut vars, &mut name_to_id, v);
    }

    let mut eqs: Vec<EqNode> = Vec::with_capacity(all_eq_specs.len());
    for eq_spec in &all_eq_specs {
        let expr = parse_residual_expr(&eq_spec.equation, &param_set)?;
        let mut used = BTreeSet::new();
        collect_expr_vars(&expr, &param_set, &mut used);
        let mut inc_vars = Vec::with_capacity(used.len());
        for nm in used {
            let (base, _) = split_deriv_var_name(&nm);
            if !spec.variables.contains(&base) {
                return Err(format!(
                    "equation '{}' references undeclared variable '{nm}'",
                    eq_spec.label
                ));
            }
            inc_vars.push(ensure_var_chain(&mut vars, &mut name_to_id, &nm));
        }
        inc_vars.sort_unstable();
        inc_vars.dedup();
        eqs.push(EqNode {
            label: eq_spec.label.clone(),
            expr,
            diff_order: 0,
            deriv_eq: None,
            inc_vars,
        });
    }

    let n_orig_eqs = eqs.len();

    // 3. Pantelides Structural Index Reduction
    let mut var_assign: Vec<Option<usize>> = vec![None; vars.len()];
    let mut diff_steps: Vec<Vec<usize>> = Vec::new();
    let max_pantelides_steps = 8usize;

    #[allow(clippy::too_many_arguments)]
    fn pantelides_augment(
        e: usize,
        eqs: &[EqNode],
        vars: &[VarNode],
        var_assign: &mut [Option<usize>],
        eq_colored: &mut [bool],
        var_colored: &mut [bool],
    ) -> bool {
        eq_colored[e] = true;
        // First try any unmatched highest-order variable in equation `e`
        for &v in &eqs[e].inc_vars {
            if vars[v].deriv_var.is_none() && var_assign[v].is_none() {
                var_assign[v] = Some(e);
                return true;
            }
        }
        // Otherwise recurse through matched highest-order variables
        for &v in &eqs[e].inc_vars {
            if vars[v].deriv_var.is_some() || var_colored[v] {
                continue;
            }
            var_colored[v] = true;
            if let Some(e_next) = var_assign[v] {
                if !eq_colored[e_next]
                    && pantelides_augment(e_next, eqs, vars, var_assign, eq_colored, var_colored)
                {
                    var_assign[v] = Some(e);
                    return true;
                }
            }
        }
        false
    }

    for k in 0..n_orig_eqs {
        let mut e_cur = k;
        let mut iter_for_k = 0usize;
        loop {
            let mut eq_colored = vec![false; eqs.len()];
            let mut var_colored = vec![false; vars.len()];
            if pantelides_augment(
                e_cur,
                &eqs,
                &vars,
                &mut var_assign,
                &mut eq_colored,
                &mut var_colored,
            ) {
                break;
            }
            iter_for_k += 1;
            if iter_for_k > max_pantelides_steps {
                return Err(format!(
                    "acausal system '{}' is structurally singular or exceeds index bound {}",
                    spec.name, max_pantelides_steps
                ));
            }

            let colored_vs: Vec<usize> = var_colored
                .iter()
                .enumerate()
                .filter_map(|(v, &c)| c.then_some(v))
                .collect();
            let colored_es: Vec<usize> = eq_colored
                .iter()
                .enumerate()
                .filter_map(|(e, &c)| c.then_some(e))
                .collect();

            // Create derivative variable for every colored variable
            for &v in &colored_vs {
                let next_nm = next_deriv_name(&vars[v].name);
                let v_dot = ensure_var_chain(&mut vars, &mut name_to_id, &next_nm);
                if var_assign.len() < vars.len() {
                    var_assign.resize(vars.len(), None);
                }
                let _ = v_dot;
            }

            // Symbolically differentiate every colored equation
            let mut new_eqs_batch = Vec::with_capacity(colored_es.len());
            for &e in &colored_es {
                let d_expr = symbolic_time_deriv(&eqs[e].expr, &param_set)?;
                let mut used = BTreeSet::new();
                collect_expr_vars(&d_expr, &param_set, &mut used);
                let mut inc_vars = Vec::with_capacity(used.len());
                for nm in used {
                    inc_vars.push(ensure_var_chain(&mut vars, &mut name_to_id, &nm));
                }
                if var_assign.len() < vars.len() {
                    var_assign.resize(vars.len(), None);
                }
                inc_vars.sort_unstable();
                inc_vars.dedup();
                let new_id = eqs.len();
                let new_ord = eqs[e].diff_order + 1;
                let new_label = format!("d{}({})", new_ord, eqs[e].label);
                eqs[e].deriv_eq = Some(new_id);
                eqs.push(EqNode {
                    label: new_label,
                    expr: d_expr,
                    diff_order: new_ord,
                    deriv_eq: None,
                    inc_vars,
                });
                new_eqs_batch.push(new_id);
            }
            diff_steps.push(new_eqs_batch);

            // Transfer assignments from colored vars/eqs to their new derivatives
            for &v in &colored_vs {
                if let Some(old_e) = var_assign[v].take() {
                    let v_dot = vars[v].deriv_var.unwrap();
                    let e_dot = eqs[old_e].deriv_eq.unwrap();
                    var_assign[v_dot] = Some(e_dot);
                }
            }
            e_cur = eqs[e_cur].deriv_eq.ok_or_else(|| {
                "Pantelides internal error: missing differentiated equation".to_string()
            })?;
        }
    }

    let n_added_eqs = eqs.len() - n_orig_eqs;
    let max_diff_order = eqs.iter().map(|e| e.diff_order).max().unwrap_or(0);
    let any_algebraic_orig = vars.iter().any(|v| v.order == 0 && v.deriv_var.is_none());
    let structural_index = if max_diff_order > 0 {
        1 + max_diff_order
    } else if any_algebraic_orig {
        1
    } else {
        0
    };

    // 4. Dummy Derivative Selection (Mattsson-Söderlind)
    // All variables with `deriv_var.is_some()` are candidate dynamic states.
    // Exactly `n_added_eqs` of them must be demoted to algebraic unknowns (making their derivatives dummy derivatives).
    let state_candidates: Vec<usize> = (0..vars.len())
        .filter(|&v| vars[v].deriv_var.is_some())
        .collect();
    if state_candidates.len() < n_added_eqs {
        return Err(format!(
            "acausal system '{}' has insufficient dynamic state candidates ({}) for {} index-reduction constraints",
            spec.name,
            state_candidates.len(),
            n_added_eqs
        ));
    }
    let n_dyn_target = state_candidates.len() - n_added_eqs;

    // Select `n_dyn_target` dynamic states (preferring order==0 states first, valid chain closure,
    // and verified to yield an exact M x M perfect bipartite matching on `eqs` x `unknowns`).
    let mut ordered_cands = state_candidates.clone();
    ordered_cands.sort_by(|&a, &b| vars[a].order.cmp(&vars[b].order).then(a.cmp(&b)));

    let is_valid_dyn_set = |dyn_set: &[usize]| -> Option<(Vec<usize>, Vec<Option<usize>>)> {
        // Chain closure: if v^(k) is dynamic (k > 0), then v^(k-1) must also be dynamic
        for &v in dyn_set {
            if let Some(p) = vars[v].pred_var {
                if !dyn_set.contains(&p) {
                    return None;
                }
            }
        }
        let unknowns: Vec<usize> = (0..vars.len()).filter(|v| !dyn_set.contains(v)).collect();
        if unknowns.len() != eqs.len() {
            return None;
        }
        let mut var_to_ucol: BTreeMap<usize, usize> = BTreeMap::new();
        for (col, &v) in unknowns.iter().enumerate() {
            var_to_ucol.insert(v, col);
        }
        let adj: Vec<Vec<usize>> = eqs
            .iter()
            .map(|e| {
                e.inc_vars
                    .iter()
                    .filter_map(|v| var_to_ucol.get(v).copied())
                    .collect()
            })
            .collect();
        let (matching, card) = max_bipartite_matching(&adj, unknowns.len());
        if card == eqs.len() {
            Some((unknowns, matching))
        } else {
            None
        }
    };

    type MatchingPartition = (Vec<usize>, Vec<Option<usize>>);
    type DynStatePartition = (Vec<usize>, Vec<usize>, Vec<Option<usize>>);

    // Constructive search for valid dynamic state subset (exact for small/medium systems, fast greedy fallback)
    fn search_dyn_subset(
        idx: usize,
        cands: &[usize],
        target: usize,
        chosen: &mut Vec<usize>,
        check: &dyn Fn(&[usize]) -> Option<MatchingPartition>,
        nodes_visited: &mut usize,
    ) -> Option<DynStatePartition> {
        if *nodes_visited > 2048 {
            return None;
        }
        if chosen.len() == target {
            *nodes_visited += 1;
            if let Some((unknowns, matching)) = check(chosen) {
                return Some((chosen.clone(), unknowns, matching));
            }
            return None;
        }
        if idx >= cands.len() || chosen.len() + (cands.len() - idx) < target {
            return None;
        }
        chosen.push(cands[idx]);
        if let Some(hit) = search_dyn_subset(idx + 1, cands, target, chosen, check, nodes_visited) {
            return Some(hit);
        }
        chosen.pop();
        search_dyn_subset(idx + 1, cands, target, chosen, check, nodes_visited)
    }

    let mut chosen_buf = Vec::with_capacity(n_dyn_target);
    let mut visited = 0usize;
    let Some((dynamic_state_vars, algebraic_unknown_vars, eq_to_ucol)) = search_dyn_subset(
        0,
        &ordered_cands,
        n_dyn_target,
        &mut chosen_buf,
        &is_valid_dyn_set,
        &mut visited,
    ) else {
        return Err(format!(
            "acausal system '{}' could not select a structurally nonsingular dummy-derivative state partition",
            spec.name
        ));
    };

    let mut dummy_derivatives: Vec<String> = Vec::new();
    for &v in &state_candidates {
        if !dynamic_state_vars.contains(&v) {
            if let Some(dv) = vars[v].deriv_var {
                dummy_derivatives.push(vars[dv].name.clone());
            }
        }
    }

    // 5. Tarjan BLT Causalization
    let m = eqs.len();
    let mut uvar_to_eq: BTreeMap<usize, usize> = BTreeMap::new();
    let mut eq_to_uvar: Vec<usize> = vec![0; m];
    for (e, col_opt) in eq_to_ucol.iter().enumerate() {
        let uvar = algebraic_unknown_vars[col_opt.unwrap()];
        eq_to_uvar[e] = uvar;
        uvar_to_eq.insert(uvar, e);
    }

    // Edge `e -> dep_e` means equation `e` uses the unknown assigned to `dep_e`
    let mut dep_adj: Vec<Vec<usize>> = vec![Vec::new(); m];
    for (e, eq) in eqs.iter().enumerate() {
        for &v in &eq.inc_vars {
            if let Some(&dep_e) = uvar_to_eq.get(&v) {
                if dep_e != e && !dep_adj[e].contains(&dep_e) {
                    dep_adj[e].push(dep_e);
                }
            }
        }
    }

    let sccs = tarjan_scc(&dep_adj);

    // 6. Algebraic-Loop Tearing on every SCC with size >= 2
    let mut blt_blocks = Vec::with_capacity(sccs.len());
    let mut blt_summaries = Vec::with_capacity(sccs.len());
    let mut algebraic_loop_count = 0usize;
    let mut max_blt_block_size = 0usize;
    let mut total_tearing_vars = 0usize;

    for (blk_idx, scc_eqs) in sccs.into_iter().enumerate() {
        let scc_unknowns: Vec<usize> = scc_eqs.iter().map(|&e| eq_to_uvar[e]).collect();
        let is_loop = scc_eqs.len() >= 2;
        max_blt_block_size = max_blt_block_size.max(scc_eqs.len());

        let (tearing_vars, torn_steps, residual_equations) = if is_loop {
            algebraic_loop_count += 1;
            tear_algebraic_loop(&scc_eqs, &scc_unknowns, &eqs)
        } else {
            (Vec::new(), Vec::new(), scc_eqs.clone())
        };
        total_tearing_vars += tearing_vars.len();

        blt_summaries.push(BltBlockSummary {
            block_index: blk_idx,
            equation_labels: scc_eqs.iter().map(|&e| eqs[e].label.clone()).collect(),
            unknown_names: scc_unknowns.iter().map(|&v| vars[v].name.clone()).collect(),
            is_algebraic_loop: is_loop,
            tearing_vars: tearing_vars.iter().map(|&v| vars[v].name.clone()).collect(),
            torn_sequential_count: torn_steps.len(),
            residual_count: residual_equations.len(),
        });

        blt_blocks.push(CompiledBltBlock {
            equations: scc_eqs,
            unknowns: scc_unknowns,
            torn_steps,
            tearing_vars,
            residual_equations,
        });
    }

    let report = AcausalCompileReport {
        system_name: spec.name.clone(),
        original_equation_count: n_orig_eqs,
        conservation_equations_generated: conservation_count,
        pantelides_differentiations: n_added_eqs,
        structural_index,
        total_compiled_equations: eqs.len(),
        dynamic_states: dynamic_state_vars
            .iter()
            .map(|&v| vars[v].name.clone())
            .collect(),
        dummy_derivatives,
        algebraic_unknowns: algebraic_unknown_vars
            .iter()
            .map(|&v| vars[v].name.clone())
            .collect(),
        blt_blocks: blt_summaries,
        algebraic_loop_count,
        max_blt_block_size,
        total_tearing_vars,
    };

    Ok(CompiledAcausalDae {
        spec: spec.clone(),
        vars,
        eqs,
        dynamic_state_vars,
        blt_blocks,
        report,
    })
}

// ---------------------------------------------------------------------------
// BLT + Tearing Newton-Raphson Solver & RK4 / BDF-1 Transient Integrator
// ---------------------------------------------------------------------------

fn solve_dense_linear(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Result<Vec<f64>, String> {
    let n = b.len();
    for col in 0..n {
        let mut piv = col;
        let mut max_v = a[col][col].abs();
        for (r, row) in a.iter().enumerate().skip(col + 1) {
            let v = row[col].abs();
            if v > max_v {
                max_v = v;
                piv = r;
            }
        }
        if max_v < 1e-14 || !max_v.is_finite() {
            return Err("singular Jacobian in acausal DAE Newton block".into());
        }
        if piv != col {
            a.swap(col, piv);
            b.swap(col, piv);
        }
        let diag = a[col][col];
        for r in (col + 1)..n {
            let f = a[r][col] / diag;
            if f.abs() < 1e-18 {
                continue;
            }
            for c in col..n {
                a[r][c] -= f * a[col][c];
            }
            b[r] -= f * b[col];
        }
    }
    let mut x = vec![0.0_f64; n];
    for r in (0..n).rev() {
        let mut sum = b[r];
        for c in (r + 1)..n {
            sum -= a[r][c] * x[c];
        }
        x[r] = sum / a[r][r];
        if !x[r].is_finite() {
            return Err("non-finite Newton step in acausal DAE".into());
        }
    }
    Ok(x)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcausalSimSample {
    pub t_s: f64,
    pub values: BTreeMap<String, f64>,
    pub max_residual: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcausalSimReport {
    pub compile: AcausalCompileReport,
    pub integrator: AcausalIntegratorKind,
    pub step_count: usize,
    pub max_residual_overall: f64,
    pub final_values: BTreeMap<String, f64>,
    pub samples: Vec<AcausalSimSample>,
}

impl CompiledAcausalDae {
    fn build_dual_env(
        &self,
        t_s: f64,
        vals: &[f64],
        seed_var: Option<usize>,
    ) -> BTreeMap<String, Dual> {
        let mut env = BTreeMap::new();
        env.insert("t".into(), Dual::constant(t_s));
        for (k, &v) in &self.spec.parameters {
            env.insert(k.clone(), Dual::constant(v));
        }
        for (i, vnode) in self.vars.iter().enumerate() {
            let d = if seed_var == Some(i) {
                Dual::variable(vals[i])
            } else {
                Dual::constant(vals[i])
            };
            env.insert(vnode.name.clone(), d);
        }
        env
    }

    fn solve_scalar_eq(
        &self,
        eq_id: usize,
        var_id: usize,
        t_s: f64,
        vals: &mut [f64],
        tol: f64,
        max_iters: usize,
    ) -> Result<(), String> {
        for _ in 0..max_iters {
            let env = self.build_dual_env(t_s, vals, Some(var_id));
            let res = eval_acausal_dual(&self.eqs[eq_id].expr, &env)?;
            if res.val.abs() <= tol {
                return Ok(());
            }
            if res.deriv.abs() < 1e-14 {
                return Err(format!(
                    "zero scalar derivative d({})/d({})",
                    self.eqs[eq_id].label, self.vars[var_id].name
                ));
            }
            let step = (res.val / res.deriv).clamp(-1e4, 1e4);
            vals[var_id] -= step;
            if step.abs() <= tol * (1.0 + vals[var_id].abs()) {
                let env2 = self.build_dual_env(t_s, vals, None);
                if eval_acausal_dual(&self.eqs[eq_id].expr, &env2)?.val.abs() <= tol * 10.0 {
                    return Ok(());
                }
            }
        }
        Err(format!(
            "scalar Newton failed to converge for equation '{}' solving '{}'",
            self.eqs[eq_id].label, self.vars[var_id].name
        ))
    }

    fn solve_block_dense(
        &self,
        block: &CompiledBltBlock,
        t_s: f64,
        vals: &mut [f64],
        tol: f64,
        max_iters: usize,
    ) -> Result<(), String> {
        let k = block.equations.len();
        for _ in 0..max_iters {
            let base_env = self.build_dual_env(t_s, vals, None);
            let mut f = vec![0.0_f64; k];
            let mut max_r = 0.0_f64;
            for (row, &eq_id) in block.equations.iter().enumerate() {
                let rv = eval_acausal_dual(&self.eqs[eq_id].expr, &base_env)?.val;
                f[row] = -rv;
                max_r = max_r.max(rv.abs());
            }
            if max_r <= tol {
                return Ok(());
            }
            let mut jac = vec![vec![0.0_f64; k]; k];
            for (col, &v_id) in block.unknowns.iter().enumerate() {
                let col_env = self.build_dual_env(t_s, vals, Some(v_id));
                for (row, &eq_id) in block.equations.iter().enumerate() {
                    jac[row][col] = eval_acausal_dual(&self.eqs[eq_id].expr, &col_env)?.deriv;
                }
            }
            let dx = solve_dense_linear(jac, f)?;
            let mut max_dx = 0.0_f64;
            for (col, &v_id) in block.unknowns.iter().enumerate() {
                vals[v_id] += dx[col];
                max_dx = max_dx.max(dx[col].abs());
            }
            if max_dx <= tol {
                let env_chk = self.build_dual_env(t_s, vals, None);
                let mut chk_r = 0.0_f64;
                for &eq_id in &block.equations {
                    chk_r = chk_r.max(
                        eval_acausal_dual(&self.eqs[eq_id].expr, &env_chk)?
                            .val
                            .abs(),
                    );
                }
                if chk_r <= tol * 10.0 {
                    return Ok(());
                }
            }
        }
        Err("dense block Newton failed to converge".into())
    }

    /// Solve a torn algebraic loop over its reduced `tearing_vars` space (falling back to dense block Newton if needed).
    fn solve_block_torn(
        &self,
        block: &CompiledBltBlock,
        t_s: f64,
        vals: &mut [f64],
        tol: f64,
        max_iters: usize,
    ) -> Result<(), String> {
        let nt = block.tearing_vars.len();
        if nt == 0 || block.residual_equations.len() != nt {
            return self.solve_block_dense(block, t_s, vals, tol, max_iters);
        }

        let eval_torn_residuals =
            |t_vals: &[f64], state_vals: &mut [f64]| -> Result<Vec<f64>, String> {
                for (i, &tv) in block.tearing_vars.iter().enumerate() {
                    state_vals[tv] = t_vals[i];
                }
                for &(eq_id, u_id) in &block.torn_steps {
                    self.solve_scalar_eq(eq_id, u_id, t_s, state_vals, tol * 0.1, max_iters)?;
                }
                let env = self.build_dual_env(t_s, state_vals, None);
                let mut res = Vec::with_capacity(nt);
                for &req_id in &block.residual_equations {
                    res.push(eval_acausal_dual(&self.eqs[req_id].expr, &env)?.val);
                }
                Ok(res)
            };

        let mut trial_vals = vals.to_vec();
        let mut t_vec: Vec<f64> = block.tearing_vars.iter().map(|&v| trial_vals[v]).collect();
        for _ in 0..max_iters {
            let Ok(r0) = eval_torn_residuals(&t_vec, &mut trial_vals) else {
                return self.solve_block_dense(block, t_s, vals, tol, max_iters);
            };
            let max_r = r0.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
            if max_r <= tol {
                vals.copy_from_slice(&trial_vals);
                return Ok(());
            }
            // Finite-difference reduced Jacobian of size nt x nt (nt << block size)
            let mut jac = vec![vec![0.0_f64; nt]; nt];
            for col in 0..nt {
                let h = 1e-7 * (1.0 + t_vec[col].abs());
                let mut t_pert = t_vec.clone();
                t_pert[col] += h;
                let mut tmp_vals = trial_vals.clone();
                let Ok(r1) = eval_torn_residuals(&t_pert, &mut tmp_vals) else {
                    return self.solve_block_dense(block, t_s, vals, tol, max_iters);
                };
                for row in 0..nt {
                    jac[row][col] = (r1[row] - r0[row]) / h;
                }
            }
            let rhs: Vec<f64> = r0.iter().map(|&v| -v).collect();
            let Ok(dt) = solve_dense_linear(jac, rhs) else {
                return self.solve_block_dense(block, t_s, vals, tol, max_iters);
            };
            for i in 0..nt {
                t_vec[i] += dt[i];
            }
        }
        self.solve_block_dense(block, t_s, vals, tol, max_iters)
    }

    /// Solve all BLT blocks in causal order for fixed dynamic state values at time `t_s`,
    /// returning the maximum residual across all compiled equations.
    pub fn evaluate_blt(
        &self,
        t_s: f64,
        vals: &mut [f64],
        tol: f64,
        max_iters: usize,
    ) -> Result<f64, String> {
        for blk in &self.blt_blocks {
            if blk.equations.len() == 1 {
                self.solve_scalar_eq(blk.equations[0], blk.unknowns[0], t_s, vals, tol, max_iters)?;
            } else {
                self.solve_block_torn(blk, t_s, vals, tol, max_iters)?;
            }
        }
        let env = self.build_dual_env(t_s, vals, None);
        let mut max_r = 0.0_f64;
        for eq in &self.eqs {
            max_r = max_r.max(eval_acausal_dual(&eq.expr, &env)?.val.abs());
        }
        Ok(max_r)
    }

    /// Simulate the compiled Index-1 DAE from `t = 0` to `opts.t_end_s` using RK4 or BDF-1.
    pub fn simulate(&self, opts: &AcausalSimOptions) -> Result<AcausalSimReport, String> {
        if opts.t_end_s <= 0.0
            || opts.dt_s <= 0.0
            || !opts.t_end_s.is_finite()
            || !opts.dt_s.is_finite()
        {
            return Err("AcausalSimOptions requires finite positive t_end_s and dt_s".into());
        }
        let n_steps = (opts.t_end_s / opts.dt_s).round().max(1.0) as usize;
        let dt = opts.t_end_s / (n_steps as f64);

        let mut vals = vec![0.0_f64; self.vars.len()];
        for (i, vnode) in self.vars.iter().enumerate() {
            if let Some(&g) = self.spec.initial_guesses.get(&vnode.name) {
                vals[i] = g;
            }
        }

        // Consistent initialization at t = 0
        let mut max_res_overall =
            self.evaluate_blt(0.0, &mut vals, opts.newton_tol, opts.max_newton_iters)?;

        let snapshot = |t_s: f64, vals: &[f64], max_res: f64| -> AcausalSimSample {
            let mut map = BTreeMap::new();
            for (i, vnode) in self.vars.iter().enumerate() {
                if vnode.order == 0 {
                    map.insert(vnode.name.clone(), vals[i]);
                }
            }
            AcausalSimSample {
                t_s,
                values: map,
                max_residual: max_res,
            }
        };

        let sample_stride = (n_steps / 40).max(1);
        let mut samples = vec![snapshot(0.0, &vals, max_res_overall)];
        let n_dyn = self.dynamic_state_vars.len();

        let extract_dyn_derivs = |vals: &[f64]| -> Vec<f64> {
            self.dynamic_state_vars
                .iter()
                .map(|&v| vals[self.vars[v].deriv_var.unwrap()])
                .collect()
        };

        for step in 1..=n_steps {
            let t_prev = ((step - 1) as f64) * dt;
            let t_next = (step as f64) * dt;

            if n_dyn == 0 {
                let r =
                    self.evaluate_blt(t_next, &mut vals, opts.newton_tol, opts.max_newton_iters)?;
                max_res_overall = max_res_overall.max(r);
            } else {
                match opts.integrator {
                    AcausalIntegratorKind::Rk4 => {
                        let x0: Vec<f64> =
                            self.dynamic_state_vars.iter().map(|&v| vals[v]).collect();
                        let k1 = extract_dyn_derivs(&vals);

                        let mut v2 = vals.clone();
                        for (i, &dv) in self.dynamic_state_vars.iter().enumerate() {
                            v2[dv] = x0[i] + 0.5 * dt * k1[i];
                        }
                        self.evaluate_blt(
                            t_prev + 0.5 * dt,
                            &mut v2,
                            opts.newton_tol,
                            opts.max_newton_iters,
                        )?;
                        let k2 = extract_dyn_derivs(&v2);

                        let mut v3 = v2.clone();
                        for (i, &dv) in self.dynamic_state_vars.iter().enumerate() {
                            v3[dv] = x0[i] + 0.5 * dt * k2[i];
                        }
                        self.evaluate_blt(
                            t_prev + 0.5 * dt,
                            &mut v3,
                            opts.newton_tol,
                            opts.max_newton_iters,
                        )?;
                        let k3 = extract_dyn_derivs(&v3);

                        let mut v4 = v3.clone();
                        for (i, &dv) in self.dynamic_state_vars.iter().enumerate() {
                            v4[dv] = x0[i] + dt * k3[i];
                        }
                        self.evaluate_blt(t_next, &mut v4, opts.newton_tol, opts.max_newton_iters)?;
                        let k4 = extract_dyn_derivs(&v4);

                        vals = v4;
                        for (i, &dv) in self.dynamic_state_vars.iter().enumerate() {
                            vals[dv] =
                                x0[i] + (dt / 6.0) * (k1[i] + 2.0 * k2[i] + 2.0 * k3[i] + k4[i]);
                        }
                        let r = self.evaluate_blt(
                            t_next,
                            &mut vals,
                            opts.newton_tol,
                            opts.max_newton_iters,
                        )?;
                        max_res_overall = max_res_overall.max(r);
                    }
                    AcausalIntegratorKind::Bdf1 => {
                        // Implicit Euler: G(x_next) = x_next - x_prev - dt * f(t_next, x_next) = 0
                        let x_prev: Vec<f64> =
                            self.dynamic_state_vars.iter().map(|&v| vals[v]).collect();
                        let mut x_cur = x_prev.clone();
                        let mut converged = false;
                        let mut last_res = 0.0;
                        for _ in 0..opts.max_newton_iters {
                            let mut v_cur = vals.clone();
                            for (i, &dv) in self.dynamic_state_vars.iter().enumerate() {
                                v_cur[dv] = x_cur[i];
                            }
                            last_res = self.evaluate_blt(
                                t_next,
                                &mut v_cur,
                                opts.newton_tol,
                                opts.max_newton_iters,
                            )?;
                            let f0 = extract_dyn_derivs(&v_cur);
                            let g0: Vec<f64> = (0..n_dyn)
                                .map(|i| x_cur[i] - x_prev[i] - dt * f0[i])
                                .collect();
                            let max_g = g0.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
                            if max_g <= opts.newton_tol {
                                vals = v_cur;
                                converged = true;
                                break;
                            }
                            let mut jac = vec![vec![0.0_f64; n_dyn]; n_dyn];
                            for col in 0..n_dyn {
                                let h = 1e-7 * (1.0 + x_cur[col].abs());
                                let mut v_p = v_cur.clone();
                                v_p[self.dynamic_state_vars[col]] = x_cur[col] + h;
                                self.evaluate_blt(
                                    t_next,
                                    &mut v_p,
                                    opts.newton_tol,
                                    opts.max_newton_iters,
                                )?;
                                let f1 = extract_dyn_derivs(&v_p);
                                for row in 0..n_dyn {
                                    let g1 = (if row == col {
                                        x_cur[row] + h
                                    } else {
                                        x_cur[row]
                                    }) - x_prev[row]
                                        - dt * f1[row];
                                    jac[row][col] = (g1 - g0[row]) / h;
                                }
                            }
                            let rhs: Vec<f64> = g0.iter().map(|&v| -v).collect();
                            let dx = solve_dense_linear(jac, rhs)?;
                            for i in 0..n_dyn {
                                x_cur[i] += dx[i];
                            }
                            vals = v_cur;
                        }
                        if !converged {
                            return Err(format!("BDF-1 failed to converge at step {step}"));
                        }
                        max_res_overall = max_res_overall.max(last_res);
                    }
                    AcausalIntegratorKind::RadauIia5 | AcausalIntegratorKind::Bdf15 => {
                        let method = if opts.integrator == AcausalIntegratorKind::RadauIia5 {
                            crate::dae_runtime::StiffDaeMethod::RadauIia5
                        } else {
                            crate::dae_runtime::StiffDaeMethod::Bdf15
                        };
                        let x_prev: Vec<f64> =
                            self.dynamic_state_vars.iter().map(|&v| vals[v]).collect();
                        let xd_prev = extract_dyn_derivs(&vals);
                        let res_cb = |t_c: f64, y_c: &[f64], yd_c: &[f64], out: &mut [f64]| {
                            let mut v_tmp = vals.clone();
                            for (i, &dv) in self.dynamic_state_vars.iter().enumerate() {
                                v_tmp[dv] = y_c[i];
                            }
                            if self
                                .evaluate_blt(
                                    t_c,
                                    &mut v_tmp,
                                    opts.newton_tol,
                                    opts.max_newton_iters,
                                )
                                .is_err()
                            {
                                out.fill(f64::NAN);
                                return;
                            }
                            let f = extract_dyn_derivs(&v_tmp);
                            for i in 0..n_dyn {
                                out[i] = yd_c[i] - f[i];
                            }
                        };
                        let jac_cb =
                            |t_c: f64,
                             y_c: &[f64],
                             _yd_c: &[f64],
                             jy: &mut Vec<(usize, usize, f64)>,
                             jyd: &mut Vec<(usize, usize, f64)>| {
                                let mut f0 = vec![0.0_f64; n_dyn];
                                res_cb(t_c, y_c, &vec![0.0; n_dyn], &mut f0);
                                for col in 0..n_dyn {
                                    jyd.push((col, col, 1.0));
                                    let hh = 1.0e-7 * (1.0 + y_c[col].abs());
                                    let mut yp = y_c.to_vec();
                                    yp[col] += hh;
                                    let mut f1 = vec![0.0_f64; n_dyn];
                                    res_cb(t_c, &yp, &vec![0.0; n_dyn], &mut f1);
                                    for row in 0..n_dyn {
                                        let df = (f1[row] - f0[row]) / hh;
                                        if df != 0.0 {
                                            jy.push((row, col, df));
                                        }
                                    }
                                }
                            };
                        let cfg = crate::dae_runtime::DaeRuntimeConfig {
                            method,
                            t_start: t_prev,
                            t_end: t_next,
                            h_init: dt,
                            h_min: dt * 1.0e-6,
                            h_max: dt,
                            rtol: opts.newton_tol.max(1.0e-7),
                            atol: vec![opts.newton_tol.max(1.0e-9); n_dyn],
                            max_steps: 200,
                            newton_tol: 1.0e-3,
                            output_times: vec![t_next],
                        };
                        let rep = crate::dae_runtime::solve_stiff_dae_adaptive(
                            n_dyn, &cfg, &x_prev, &xd_prev, res_cb, jac_cb,
                        )?;
                        if let Some(xf) = rep.states.last() {
                            for (i, &dv) in self.dynamic_state_vars.iter().enumerate() {
                                vals[dv] = xf[i];
                            }
                        }
                        let r = self.evaluate_blt(
                            t_next,
                            &mut vals,
                            opts.newton_tol,
                            opts.max_newton_iters,
                        )?;
                        max_res_overall = max_res_overall.max(r);
                    }
                }
            }

            if step % sample_stride == 0 || step == n_steps {
                samples.push(snapshot(t_next, &vals, max_res_overall));
            }
        }

        let final_values = samples.last().map(|s| s.values.clone()).unwrap_or_default();

        Ok(AcausalSimReport {
            compile: self.report.clone(),
            integrator: opts.integrator,
            step_count: n_steps,
            max_residual_overall: max_res_overall,
            final_values,
            samples,
        })
    }
}

// ---------------------------------------------------------------------------
// Built-In Benchmark Presets (Index-3 Pendulum, Index-2 Caps, Electro-Thermal)
// ---------------------------------------------------------------------------

pub fn build_index3_pendulum_spec() -> AcausalSystemSpec {
    let mut parameters = BTreeMap::new();
    parameters.insert("m".into(), 1.0);
    parameters.insert("g".into(), 9.81);
    parameters.insert("L".into(), 1.0);

    let theta0 = 0.5_f64;
    let mut initial_guesses = BTreeMap::new();
    initial_guesses.insert("x".into(), theta0.sin());
    initial_guesses.insert("y".into(), -theta0.cos());
    initial_guesses.insert("vx".into(), 0.0);
    initial_guesses.insert("vy".into(), 0.0);
    initial_guesses.insert("lam".into(), 9.81 * theta0.cos());

    AcausalSystemSpec {
        name: "index3_cartesian_pendulum".into(),
        parameters,
        variables: vec![
            "x".into(),
            "y".into(),
            "vx".into(),
            "vy".into(),
            "lam".into(),
        ],
        initial_guesses,
        conservation_nodes: vec![],
        equations: vec![
            AcausalEquationSpec {
                label: "kin_x".into(),
                equation: "der(x) = vx".into(),
            },
            AcausalEquationSpec {
                label: "kin_y".into(),
                equation: "der(y) = vy".into(),
            },
            AcausalEquationSpec {
                label: "newton_x".into(),
                equation: "m * der(vx) + lam * x = 0".into(),
            },
            AcausalEquationSpec {
                label: "newton_y".into(),
                equation: "m * der(vy) + lam * y + m * g = 0".into(),
            },
            AcausalEquationSpec {
                label: "rod_constraint".into(),
                equation: "x^2 + y^2 = L^2".into(),
            },
        ],
    }
}

pub fn build_index2_parallel_capacitors_spec() -> AcausalSystemSpec {
    let mut parameters = BTreeMap::new();
    parameters.insert("C1".into(), 2.0e-6);
    parameters.insert("C2".into(), 3.0e-6);
    parameters.insert("I0".into(), 5.0e-3);

    let mut initial_guesses = BTreeMap::new();
    initial_guesses.insert("v1".into(), 1.0);
    initial_guesses.insert("v2".into(), 1.0);
    initial_guesses.insert("v_src".into(), 1.0);
    initial_guesses.insert("i1".into(), 2.0e-3);
    initial_guesses.insert("i2".into(), 3.0e-3);
    initial_guesses.insert("i_src".into(), -5.0e-3);

    AcausalSystemSpec {
        name: "index2_parallel_capacitors".into(),
        parameters,
        variables: vec![
            "v1".into(),
            "v2".into(),
            "v_src".into(),
            "i1".into(),
            "i2".into(),
            "i_src".into(),
        ],
        initial_guesses,
        conservation_nodes: vec![ConservationNode {
            name: "n_top".into(),
            domain: ConnectorDomain::Electrical,
            terminals: vec![
                ConnectorTerminal {
                    potential_var: "v1".into(),
                    flow_var: "i1".into(),
                },
                ConnectorTerminal {
                    potential_var: "v2".into(),
                    flow_var: "i2".into(),
                },
                ConnectorTerminal {
                    potential_var: "v_src".into(),
                    flow_var: "i_src".into(),
                },
            ],
            reference_potential: None,
        }],
        equations: vec![
            AcausalEquationSpec {
                label: "cap1".into(),
                equation: "i1 = C1 * der(v1)".into(),
            },
            AcausalEquationSpec {
                label: "cap2".into(),
                equation: "i2 = C2 * der(v2)".into(),
            },
            AcausalEquationSpec {
                label: "current_src".into(),
                equation: "i_src = -I0".into(),
            },
        ],
    }
}

pub fn build_electro_thermal_loop_spec() -> AcausalSystemSpec {
    let mut parameters = BTreeMap::new();
    parameters.insert("Vs".into(), 5.0);
    parameters.insert("Rs".into(), 10.0);
    parameters.insert("R0".into(), 20.0);
    parameters.insert("alpha".into(), 0.004);
    parameters.insert("T0".into(), 300.0);
    parameters.insert("Cth".into(), 0.02);
    parameters.insert("Rth".into(), 50.0);

    let mut initial_guesses = BTreeMap::new();
    initial_guesses.insert("v_r".into(), 3.33);
    initial_guesses.insert("v_s".into(), 3.33);
    initial_guesses.insert("i_r".into(), 0.167);
    initial_guesses.insert("i_s".into(), -0.167);
    initial_guesses.insert("r_eff".into(), 20.0);
    initial_guesses.insert("p_joule".into(), 0.55);
    initial_guesses.insert("T_r".into(), 300.0);
    initial_guesses.insert("T_c".into(), 300.0);
    initial_guesses.insert("q_r".into(), -0.55);
    initial_guesses.insert("q_c".into(), 0.55);

    AcausalSystemSpec {
        name: "electro_thermal_self_heating_resistor".into(),
        parameters,
        variables: vec![
            "v_r".into(),
            "v_s".into(),
            "i_r".into(),
            "i_s".into(),
            "r_eff".into(),
            "p_joule".into(),
            "T_r".into(),
            "T_c".into(),
            "q_r".into(),
            "q_c".into(),
        ],
        initial_guesses,
        conservation_nodes: vec![
            ConservationNode {
                name: "elec_bus".into(),
                domain: ConnectorDomain::Electrical,
                terminals: vec![
                    ConnectorTerminal {
                        potential_var: "v_r".into(),
                        flow_var: "i_r".into(),
                    },
                    ConnectorTerminal {
                        potential_var: "v_s".into(),
                        flow_var: "i_s".into(),
                    },
                ],
                reference_potential: None,
            },
            ConservationNode {
                name: "thermal_die".into(),
                domain: ConnectorDomain::Thermal,
                terminals: vec![
                    ConnectorTerminal {
                        potential_var: "T_r".into(),
                        flow_var: "q_r".into(),
                    },
                    ConnectorTerminal {
                        potential_var: "T_c".into(),
                        flow_var: "q_c".into(),
                    },
                ],
                reference_potential: None,
            },
        ],
        equations: vec![
            AcausalEquationSpec {
                label: "thevenin_source".into(),
                equation: "v_s = Vs + Rs * i_s".into(),
            },
            AcausalEquationSpec {
                label: "resistor_temp_law".into(),
                equation: "r_eff = R0 * (1 + alpha * (T_r - T0))".into(),
            },
            AcausalEquationSpec {
                label: "ohm_law".into(),
                equation: "v_r = r_eff * i_r".into(),
            },
            AcausalEquationSpec {
                label: "joule_power".into(),
                equation: "p_joule = v_r * i_r".into(),
            },
            AcausalEquationSpec {
                label: "heat_injection".into(),
                equation: "q_r = -p_joule".into(),
            },
            AcausalEquationSpec {
                label: "thermal_capacitance".into(),
                equation: "Cth * der(T_c) + (T_c - T0) / Rth = q_c".into(),
            },
        ],
    }
}

/// Run built-in V2-6.1 acausal DAE compiler & simulation presets.
pub fn run_acausal_dae_preset(preset: &str) -> Result<AcausalSimReport, String> {
    match preset {
        "index3_pendulum" => {
            let compiled = compile_acausal_dae(&build_index3_pendulum_spec())?;
            compiled.simulate(&AcausalSimOptions {
                t_end_s: 1.0,
                dt_s: 0.01,
                integrator: AcausalIntegratorKind::Rk4,
                newton_tol: 1e-11,
                max_newton_iters: 40,
            })
        }
        "index2_parallel_capacitors" => {
            let compiled = compile_acausal_dae(&build_index2_parallel_capacitors_spec())?;
            compiled.simulate(&AcausalSimOptions {
                t_end_s: 1.0e-3,
                dt_s: 5.0e-5,
                integrator: AcausalIntegratorKind::Rk4,
                newton_tol: 1e-11,
                max_newton_iters: 40,
            })
        }
        "electro_thermal_loop_tearing" => {
            let compiled = compile_acausal_dae(&build_electro_thermal_loop_spec())?;
            compiled.simulate(&AcausalSimOptions {
                t_end_s: 2.0,
                dt_s: 0.05,
                integrator: AcausalIntegratorKind::Bdf1,
                newton_tol: 1e-10,
                max_newton_iters: 40,
            })
        }
        other => Err(format!("unsupported acausalDaeCompile preset '{other}'")),
    }
}
