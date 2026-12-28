//! TODO V3-033 — Full IEEE 1364 Verilog-2005 & Synthesizable IEEE 1800 SystemVerilog Frontend.
//!
//! Deterministic (`BTreeMap` everywhere), zero-unsafe, wasm32-clean frontend covering:
//! - Multi-file preprocessor (`define with args, `undef, `ifdef/`ifndef/`elsif/`else/`endif,
//!   `include with cycle guard, `timescale) with exact `(file, line, col)` provenance.
//! - Synthesizable IEEE 1364-2005 + IEEE 1800 SystemVerilog lexer, AST, packages, typedefs,
//!   packed structs/unions, enums, interfaces/modports, functions/tasks, and generate blocks.
//! - Exact IEEE 1800 §11.8.1 context-determined vs. self-determined bit-width and signedness
//!   propagation (`>>>` sign-extends only when signed; mixed signed/unsigned evaluates unsigned).

use crate::rtl_ir::width_mask;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Exact source coordinate `(file, line, col)` (1-based line and column).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceLoc {
    pub file: String,
    pub line: usize,
    pub col: usize,
}

impl SourceLoc {
    pub fn new(file: impl Into<String>, line: usize, col: usize) -> Self {
        Self {
            file: file.into(),
            line: line.max(1),
            col: col.max(1),
        }
    }
}

impl std::fmt::Display for SourceLoc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.col)
    }
}

/// Severity for structured SystemVerilog frontend diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SvDiagSeverity {
    Warning,
    Error,
}

/// Structured warning or error anchored at exact `(file, line, col)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SvDiagnostic {
    pub severity: SvDiagSeverity,
    pub code: String,
    pub loc: SourceLoc,
    pub message: String,
}

/// Fail-closed frontend error carrying exact `(file, line, col)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SvFrontendError {
    pub code: String,
    pub loc: SourceLoc,
    pub message: String,
}

impl SvFrontendError {
    pub fn new(code: impl Into<String>, loc: SourceLoc, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            loc,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for SvFrontendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}: {}", self.code, self.loc, self.message)
    }
}

impl std::error::Error for SvFrontendError {}

/// Multi-file HDL compilation unit (deterministic `BTreeMap` file store).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SvProject {
    pub files: BTreeMap<String, String>,
    pub root_files: Vec<String>,
    pub defines: BTreeMap<String, String>,
    pub top_module: Option<String>,
    pub strict_synthesis: bool,
}

impl SvProject {
    pub fn single_file(file: impl Into<String>, source: impl Into<String>) -> Self {
        let name = file.into();
        let mut files = BTreeMap::new();
        files.insert(name.clone(), source.into());
        Self {
            files,
            root_files: vec![name],
            defines: BTreeMap::new(),
            top_module: None,
            strict_synthesis: true,
        }
    }
}

// ============================================================================
// 1. IEEE 1364 / IEEE 1800 Preprocessor
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
struct MacroDef {
    params: Option<Vec<String>>,
    body: String,
}

/// Parsed `` `timescale <unit> / <precision> `` directive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimescaleSpec {
    pub time_unit: String,
    pub time_precision: String,
    pub loc: SourceLoc,
}

/// Single preprocessed line with its originating `(file, line)` preserved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreprocessedLine {
    pub loc: SourceLoc,
    pub text: String,
}

/// Output of multi-file SystemVerilog preprocessing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreprocessOutput {
    pub lines: Vec<PreprocessedLine>,
    pub timescale: Option<TimescaleSpec>,
    pub macros: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy)]
struct CondFrame {
    parent_active: bool,
    branch_taken: bool,
    currently_active: bool,
    seen_else: bool,
}

const MAX_INCLUDE_DEPTH: usize = 32;
const MAX_MACRO_EXPANSION_DEPTH: usize = 32;

fn strip_comments_preserve_lines(src: &str) -> String {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0;
    let mut in_str = false;
    while i < n {
        let b = bytes[i];
        if in_str {
            out.push(b as char);
            if b == b'\\' && i + 1 < n {
                i += 1;
                out.push(bytes[i] as char);
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_str = true;
            out.push('"');
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < n && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            if i + 1 < n {
                i += 2;
            }
            continue;
        }
        out.push(b as char);
        i += 1;
    }
    out
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn expand_macros_in_line(
    line: &str,
    loc: &SourceLoc,
    macros: &BTreeMap<String, MacroDef>,
    depth: usize,
) -> Result<String, SvFrontendError> {
    if depth > MAX_MACRO_EXPANSION_DEPTH {
        return Err(SvFrontendError::new(
            "SV_MACRO_RECURSION",
            loc.clone(),
            "macro expansion exceeded maximum recursion depth",
        ));
    }
    let bytes = line.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0;
    let mut in_str = false;

    while i < n {
        let b = bytes[i];
        if in_str {
            out.push(b as char);
            if b == b'\\' && i + 1 < n {
                i += 1;
                out.push(bytes[i] as char);
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_str = true;
            out.push('"');
            i += 1;
            continue;
        }
        if b == b'`' && i + 1 < n && is_ident_start(bytes[i + 1]) {
            let start_col = i + 1;
            let mut j = i + 1;
            while j < n && is_ident_cont(bytes[j]) {
                j += 1;
            }
            let name = &line[i + 1..j];
            if let Some(def) = macros.get(name) {
                if let Some(params) = &def.params {
                    let mut k = j;
                    while k < n && bytes[k].is_ascii_whitespace() {
                        k += 1;
                    }
                    if k >= n || bytes[k] != b'(' {
                        return Err(SvFrontendError::new(
                            "SV_MACRO_ARGS",
                            SourceLoc::new(&loc.file, loc.line, start_col),
                            format!("function-like macro `{name}` requires argument list `(...)`"),
                        ));
                    }
                    k += 1;
                    let mut args = Vec::new();
                    let mut arg_start = k;
                    let mut paren_depth = 1usize;
                    let mut arg_str = false;
                    while k < n && paren_depth > 0 {
                        let cb = bytes[k];
                        if arg_str {
                            if cb == b'\\' && k + 1 < n {
                                k += 2;
                                continue;
                            }
                            if cb == b'"' {
                                arg_str = false;
                            }
                        } else if cb == b'"' {
                            arg_str = true;
                        } else if cb == b'(' {
                            paren_depth += 1;
                        } else if cb == b')' {
                            paren_depth -= 1;
                            if paren_depth == 0 {
                                args.push(line[arg_start..k].trim().to_string());
                                k += 1;
                                break;
                            }
                        } else if cb == b',' && paren_depth == 1 {
                            args.push(line[arg_start..k].trim().to_string());
                            arg_start = k + 1;
                        }
                        k += 1;
                    }
                    if paren_depth != 0 {
                        return Err(SvFrontendError::new(
                            "SV_MACRO_ARGS",
                            SourceLoc::new(&loc.file, loc.line, start_col),
                            format!("unterminated argument list for macro `{name}`"),
                        ));
                    }
                    if args.len() != params.len() {
                        return Err(SvFrontendError::new(
                            "SV_MACRO_ARGS",
                            SourceLoc::new(&loc.file, loc.line, start_col),
                            format!(
                                "macro `{name}` expects {} argument(s), got {}",
                                params.len(),
                                args.len()
                            ),
                        ));
                    }
                    let mut param_map = BTreeMap::new();
                    for (p, a) in params.iter().zip(args.iter()) {
                        param_map.insert(p.as_str(), a.as_str());
                    }
                    let substituted = substitute_macro_params(&def.body, &param_map);
                    let expanded = expand_macros_in_line(&substituted, loc, macros, depth + 1)?;
                    out.push_str(&expanded);
                    i = k;
                    continue;
                } else {
                    let expanded = expand_macros_in_line(&def.body, loc, macros, depth + 1)?;
                    out.push_str(&expanded);
                    i = j;
                    continue;
                }
            } else {
                return Err(SvFrontendError::new(
                    "SV_UNDEF_MACRO",
                    SourceLoc::new(&loc.file, loc.line, start_col),
                    format!("undefined preprocessor macro `{name}`"),
                ));
            }
        }
        out.push(b as char);
        i += 1;
    }
    Ok(out)
}

fn substitute_macro_params(body: &str, params: &BTreeMap<&str, &str>) -> String {
    let bytes = body.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0;
    while i < n {
        if is_ident_start(bytes[i]) {
            let mut j = i + 1;
            while j < n && is_ident_cont(bytes[j]) {
                j += 1;
            }
            let ident = &body[i..j];
            if let Some(val) = params.get(ident) {
                out.push_str(val);
            } else {
                out.push_str(ident);
            }
            i = j;
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

fn parse_define_directive(
    rest: &str,
    loc: &SourceLoc,
) -> Result<(String, MacroDef), SvFrontendError> {
    let s = rest.trim_start();
    let bytes = s.as_bytes();
    if bytes.is_empty() || !is_ident_start(bytes[0]) {
        return Err(SvFrontendError::new(
            "SV_PREPROC_SYNTAX",
            loc.clone(),
            "expected macro identifier after `define",
        ));
    }
    let mut i = 1;
    while i < bytes.len() && is_ident_cont(bytes[i]) {
        i += 1;
    }
    let name = s[..i].to_string();
    if i < bytes.len() && bytes[i] == b'(' {
        let close = s[i + 1..].find(')').ok_or_else(|| {
            SvFrontendError::new(
                "SV_PREPROC_SYNTAX",
                loc.clone(),
                format!("unterminated parameter list in `define {name}"),
            )
        })?;
        let param_str = &s[i + 1..i + 1 + close];
        let params: Vec<String> = if param_str.trim().is_empty() {
            Vec::new()
        } else {
            param_str.split(',').map(|p| p.trim().to_string()).collect()
        };
        let body = s[i + 2 + close..].trim().to_string();
        Ok((
            name,
            MacroDef {
                params: Some(params),
                body,
            },
        ))
    } else {
        let body = s[i..].trim().to_string();
        Ok((name, MacroDef { params: None, body }))
    }
}

fn preprocess_file_recursive(
    file_name: &str,
    files: &BTreeMap<String, String>,
    include_stack: &mut Vec<String>,
    macros: &mut BTreeMap<String, MacroDef>,
    timescale: &mut Option<TimescaleSpec>,
    out_lines: &mut Vec<PreprocessedLine>,
    caller_loc: &SourceLoc,
) -> Result<(), SvFrontendError> {
    if include_stack.iter().any(|f| f == file_name) {
        let chain = include_stack.join(" -> ");
        return Err(SvFrontendError::new(
            "SV_CIRCULAR_INCLUDE",
            caller_loc.clone(),
            format!("circular `include detected: {chain} -> {file_name}"),
        ));
    }
    if include_stack.len() >= MAX_INCLUDE_DEPTH {
        return Err(SvFrontendError::new(
            "SV_INCLUDE_DEPTH",
            caller_loc.clone(),
            format!("`include nesting exceeded max depth {MAX_INCLUDE_DEPTH} at '{file_name}'"),
        ));
    }
    let src = files.get(file_name).ok_or_else(|| {
        SvFrontendError::new(
            "SV_INCLUDE_NOT_FOUND",
            caller_loc.clone(),
            format!("included file '{file_name}' not found in HDL project"),
        )
    })?;

    include_stack.push(file_name.to_string());
    let cleaned = strip_comments_preserve_lines(src);
    let raw_lines: Vec<&str> = cleaned.split('\n').collect();
    let mut cond_stack: Vec<CondFrame> = Vec::new();

    let mut idx = 0usize;
    while idx < raw_lines.len() {
        let line_no = idx + 1;
        let mut combined = raw_lines[idx].trim_end_matches('\r').to_string();
        while combined.ends_with('\\') && idx + 1 < raw_lines.len() {
            combined.pop();
            idx += 1;
            combined.push(' ');
            combined.push_str(raw_lines[idx].trim_end_matches('\r'));
        }
        idx += 1;

        let trimmed = combined.trim_start();
        let col = combined.len().saturating_sub(trimmed.len()) + 1;
        let loc = SourceLoc::new(file_name, line_no, col);
        let active = cond_stack.last().is_none_or(|f| f.currently_active);

        if let Some(rest_after_tick) = trimmed.strip_prefix('`') {
            let mut kw_end = 0;
            let rb = rest_after_tick.as_bytes();
            while kw_end < rb.len() && is_ident_cont(rb[kw_end]) {
                kw_end += 1;
            }
            let directive = &rest_after_tick[..kw_end];
            let arg_rest = &rest_after_tick[kw_end..];

            match directive {
                "ifdef" | "ifndef" => {
                    let sym = arg_rest.split_whitespace().next().ok_or_else(|| {
                        SvFrontendError::new(
                            "SV_PREPROC_SYNTAX",
                            loc.clone(),
                            format!("missing macro name after `{directive}"),
                        )
                    })?;
                    let defined = macros.contains_key(sym);
                    let cond = if directive == "ifdef" {
                        defined
                    } else {
                        !defined
                    };
                    cond_stack.push(CondFrame {
                        parent_active: active,
                        branch_taken: active && cond,
                        currently_active: active && cond,
                        seen_else: false,
                    });
                    continue;
                }
                "elsif" => {
                    let top = cond_stack.last_mut().ok_or_else(|| {
                        SvFrontendError::new(
                            "SV_PREPROC_SYNTAX",
                            loc.clone(),
                            "`elsif without matching `ifdef/`ifndef",
                        )
                    })?;
                    if top.seen_else {
                        return Err(SvFrontendError::new(
                            "SV_PREPROC_SYNTAX",
                            loc.clone(),
                            "`elsif cannot appear after `else",
                        ));
                    }
                    let sym = arg_rest.split_whitespace().next().ok_or_else(|| {
                        SvFrontendError::new(
                            "SV_PREPROC_SYNTAX",
                            loc.clone(),
                            "missing macro name after `elsif",
                        )
                    })?;
                    let cond = macros.contains_key(sym);
                    if top.parent_active && !top.branch_taken && cond {
                        top.currently_active = true;
                        top.branch_taken = true;
                    } else {
                        top.currently_active = false;
                    }
                    continue;
                }
                "else" => {
                    let top = cond_stack.last_mut().ok_or_else(|| {
                        SvFrontendError::new(
                            "SV_PREPROC_SYNTAX",
                            loc.clone(),
                            "`else without matching `ifdef/`ifndef",
                        )
                    })?;
                    if top.seen_else {
                        return Err(SvFrontendError::new(
                            "SV_PREPROC_SYNTAX",
                            loc.clone(),
                            "duplicate `else in conditional block",
                        ));
                    }
                    top.seen_else = true;
                    top.currently_active = top.parent_active && !top.branch_taken;
                    top.branch_taken = true;
                    continue;
                }
                "endif" => {
                    if cond_stack.pop().is_none() {
                        return Err(SvFrontendError::new(
                            "SV_PREPROC_SYNTAX",
                            loc.clone(),
                            "`endif without matching `ifdef/`ifndef",
                        ));
                    }
                    continue;
                }
                "define" => {
                    if active {
                        let (name, def) = parse_define_directive(arg_rest, &loc)?;
                        macros.insert(name, def);
                    }
                    continue;
                }
                "undef" => {
                    if active {
                        let sym = arg_rest.split_whitespace().next().ok_or_else(|| {
                            SvFrontendError::new(
                                "SV_PREPROC_SYNTAX",
                                loc.clone(),
                                "missing macro name after `undef",
                            )
                        })?;
                        macros.remove(sym);
                    }
                    continue;
                }
                "include" => {
                    if active {
                        let t = arg_rest.trim();
                        let inc_path = t
                            .strip_prefix('"')
                            .and_then(|s| s.strip_suffix('"'))
                            .or_else(|| t.strip_prefix('<').and_then(|s| s.strip_suffix('>')))
                            .ok_or_else(|| {
                                SvFrontendError::new(
                                    "SV_PREPROC_SYNTAX",
                                    loc.clone(),
                                    "expected quoted filename after `include",
                                )
                            })?;
                        preprocess_file_recursive(
                            inc_path,
                            files,
                            include_stack,
                            macros,
                            timescale,
                            out_lines,
                            &loc,
                        )?;
                    }
                    continue;
                }
                "timescale" => {
                    if active {
                        let parts: Vec<&str> = arg_rest.split('/').collect();
                        if parts.len() != 2
                            || parts[0].trim().is_empty()
                            || parts[1].trim().is_empty()
                        {
                            return Err(SvFrontendError::new(
                                "SV_PREPROC_SYNTAX",
                                loc.clone(),
                                "invalid `timescale directive (expected `<unit> / <precision>`)",
                            ));
                        }
                        *timescale = Some(TimescaleSpec {
                            time_unit: parts[0].trim().to_string(),
                            time_precision: parts[1].trim().to_string(),
                            loc,
                        });
                    }
                    continue;
                }
                "default_nettype" | "resetall" | "celldefine" | "endcelldefine" => {
                    continue;
                }
                _ => {
                    // Macro invocation at start of line: fall through to line macro expansion
                }
            }
        }

        if !active {
            continue;
        }
        let expanded = expand_macros_in_line(&combined, &loc, macros, 0)?;
        if !expanded.trim().is_empty() {
            out_lines.push(PreprocessedLine {
                loc: SourceLoc::new(file_name, line_no, 1),
                text: expanded,
            });
        }
    }

    if !cond_stack.is_empty() {
        return Err(SvFrontendError::new(
            "SV_PREPROC_SYNTAX",
            SourceLoc::new(file_name, raw_lines.len().max(1), 1),
            "unterminated `ifdef/`ifndef block (missing `endif)",
        ));
    }
    include_stack.pop();
    Ok(())
}

/// Preprocess a multi-file Verilog-2005 / SystemVerilog project deterministically.
pub fn preprocess_sv_project(project: &SvProject) -> Result<PreprocessOutput, SvFrontendError> {
    let mut macros = BTreeMap::new();
    for (k, v) in &project.defines {
        macros.insert(
            k.clone(),
            MacroDef {
                params: None,
                body: v.clone(),
            },
        );
    }

    let roots: Vec<String> = if project.root_files.is_empty() {
        project.files.keys().cloned().collect()
    } else {
        project.root_files.clone()
    };
    if roots.is_empty() {
        return Err(SvFrontendError::new(
            "SV_EMPTY_PROJECT",
            SourceLoc::new("<project>", 1, 1),
            "HDL project contains no source files",
        ));
    }

    let mut out_lines = Vec::new();
    let mut timescale = None;
    let mut stack = Vec::new();
    for root in &roots {
        preprocess_file_recursive(
            root,
            &project.files,
            &mut stack,
            &mut macros,
            &mut timescale,
            &mut out_lines,
            &SourceLoc::new(root, 1, 1),
        )?;
    }

    let macro_summary: BTreeMap<String, String> =
        macros.into_iter().map(|(k, v)| (k, v.body)).collect();

    Ok(PreprocessOutput {
        lines: out_lines,
        timescale,
        macros: macro_summary,
    })
}

// ============================================================================
// 2. IEEE 1364 / IEEE 1800 Lexer (with exact SourceLoc spans)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvLiteral {
    pub value: u64,
    /// Bit width (`None` for unsized integer literals -> 32-bit signed per IEEE 1800 §5.7.1).
    pub width: Option<u16>,
    pub signed: bool,
    /// Bitmask of `x`/`z`/`?` wildcard bits for `casez`/`casex` matching.
    pub dont_care_mask: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SvTokKind {
    Ident(String),
    Number(SvLiteral),
    StringLit(String),
    // Punctuation & operators
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Semi,
    Comma,
    Colon,
    DoubleColon,
    Dot,
    Hash,
    At,
    Question,
    Tick,
    Assign,      // =
    NonBlock,    // <= (contextually also LessEq)
    Eq,          // ==
    Neq,         // !=
    CaseEq,      // ===
    CaseNeq,     // !==
    Lt,          // <
    Gt,          // >
    Ge,          // >=
    Shl,         // <<
    Shr,         // >>
    AShl,        // <<<
    AShr,        // >>>
    Plus,        // +
    Minus,       // -
    Star,        // *
    Slash,       // /
    Percent,     // %
    Amp,         // &
    LogAnd,      // &&
    Pipe,        // |
    LogOr,       // ||
    Caret,       // ^
    Tilde,       // ~
    Bang,        // !
    PlusColon,   // +:
    MinusColon,  // -:
    PlusAssign,  // +=
    MinusAssign, // -=
    PlusPlus,    // ++
    MinusMinus,  // --
    Eof,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvToken {
    pub kind: SvTokKind,
    pub loc: SourceLoc,
}

fn parse_based_digits(
    radix: u32,
    digits: &str,
    loc: &SourceLoc,
) -> Result<(u64, u64), SvFrontendError> {
    let mut val = 0u64;
    let mut dc = 0u64;
    let mut count = 0usize;
    for ch in digits.chars() {
        if ch == '_' {
            continue;
        }
        count += 1;
        match radix {
            2 => {
                val <<= 1;
                dc <<= 1;
                match ch {
                    '0' => {}
                    '1' => val |= 1,
                    'x' | 'X' | 'z' | 'Z' | '?' => dc |= 1,
                    _ => {
                        return Err(SvFrontendError::new(
                            "SV_BAD_LITERAL",
                            loc.clone(),
                            format!("invalid binary digit '{ch}' in literal"),
                        ))
                    }
                }
            }
            8 => {
                val <<= 3;
                dc <<= 3;
                match ch {
                    '0'..='7' => val |= (ch as u64) - ('0' as u64),
                    'x' | 'X' | 'z' | 'Z' | '?' => dc |= 0x7,
                    _ => {
                        return Err(SvFrontendError::new(
                            "SV_BAD_LITERAL",
                            loc.clone(),
                            format!("invalid octal digit '{ch}' in literal"),
                        ))
                    }
                }
            }
            16 => {
                val <<= 4;
                dc <<= 4;
                match ch {
                    '0'..='9' => val |= (ch as u64) - ('0' as u64),
                    'a'..='f' => val |= (ch as u64) - ('a' as u64) + 10,
                    'A'..='F' => val |= (ch as u64) - ('A' as u64) + 10,
                    'x' | 'X' | 'z' | 'Z' | '?' => dc |= 0xF,
                    _ => {
                        return Err(SvFrontendError::new(
                            "SV_BAD_LITERAL",
                            loc.clone(),
                            format!("invalid hex digit '{ch}' in literal"),
                        ))
                    }
                }
            }
            10 => {
                if let Some(d) = ch.to_digit(10) {
                    val = val.wrapping_mul(10).wrapping_add(u64::from(d));
                } else {
                    return Err(SvFrontendError::new(
                        "SV_BAD_LITERAL",
                        loc.clone(),
                        format!("invalid decimal digit '{ch}' in literal"),
                    ));
                }
            }
            _ => unreachable!(),
        }
    }
    if count == 0 {
        return Err(SvFrontendError::new(
            "SV_BAD_LITERAL",
            loc.clone(),
            "empty based numeric literal",
        ));
    }
    Ok((val, dc))
}

/// Tokenize preprocessed SystemVerilog lines while preserving original `(file, line, col)` locations.
pub fn tokenize_sv(preproc: &PreprocessOutput) -> Result<Vec<SvToken>, SvFrontendError> {
    let mut tokens = Vec::new();
    let mut last_loc = SourceLoc::new("<empty>", 1, 1);

    for pline in &preproc.lines {
        let s = pline.text.as_str();
        let bytes = s.as_bytes();
        let n = bytes.len();
        let mut i = 0;

        while i < n {
            let b = bytes[i];
            if b.is_ascii_whitespace() {
                i += 1;
                continue;
            }
            let loc = SourceLoc::new(&pline.loc.file, pline.loc.line, i + 1);
            last_loc = loc.clone();

            // String literal
            if b == b'"' {
                i += 1;
                let mut lit = String::new();
                while i < n && bytes[i] != b'"' {
                    if bytes[i] == b'\\' && i + 1 < n {
                        i += 1;
                    }
                    lit.push(bytes[i] as char);
                    i += 1;
                }
                if i >= n {
                    return Err(SvFrontendError::new(
                        "SV_UNTERM_STRING",
                        loc,
                        "unterminated string literal",
                    ));
                }
                i += 1;
                tokens.push(SvToken {
                    kind: SvTokKind::StringLit(lit),
                    loc,
                });
                continue;
            }

            // Unsized SV fill literals ('0, '1, 'x, 'z) or based unsized ('d5, 'hFF, 'sb101)
            if b == b'\'' {
                if i + 1 < n {
                    let next = bytes[i + 1];
                    if matches!(next, b'0' | b'1' | b'x' | b'X' | b'z' | b'Z')
                        && (i + 2 >= n || !bytes[i + 2].is_ascii_alphanumeric())
                    {
                        let (val, dc) = match next {
                            b'0' => (0u64, 0u64),
                            b'1' => (u64::MAX, 0u64),
                            _ => (0u64, u64::MAX),
                        };
                        tokens.push(SvToken {
                            kind: SvTokKind::Number(SvLiteral {
                                value: val,
                                width: None,
                                signed: false,
                                dont_care_mask: dc,
                            }),
                            loc,
                        });
                        i += 2;
                        continue;
                    }
                    let mut p = i + 1;
                    let mut signed = false;
                    if p < n && matches!(bytes[p], b's' | b'S') {
                        signed = true;
                        p += 1;
                    }
                    if p < n
                        && matches!(
                            bytes[p],
                            b'b' | b'B' | b'o' | b'O' | b'd' | b'D' | b'h' | b'H'
                        )
                    {
                        let radix = match bytes[p] {
                            b'b' | b'B' => 2,
                            b'o' | b'O' => 8,
                            b'd' | b'D' => 10,
                            _ => 16,
                        };
                        p += 1;
                        let d_start = p;
                        while p < n
                            && (bytes[p].is_ascii_hexdigit()
                                || matches!(bytes[p], b'_' | b'x' | b'X' | b'z' | b'Z' | b'?'))
                        {
                            p += 1;
                        }
                        let (val, dc) = parse_based_digits(radix, &s[d_start..p], &loc)?;
                        tokens.push(SvToken {
                            kind: SvTokKind::Number(SvLiteral {
                                value: val,
                                width: None,
                                signed,
                                dont_care_mask: dc,
                            }),
                            loc,
                        });
                        i = p;
                        continue;
                    }
                }
                tokens.push(SvToken {
                    kind: SvTokKind::Tick,
                    loc,
                });
                i += 1;
                continue;
            }

            // Sized or unsized numeric literal
            if b.is_ascii_digit() {
                let start = i;
                while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
                let head_digits: String = s[start..i].chars().filter(|c| *c != '_').collect();
                if i < n && bytes[i] == b'\'' {
                    let width: u16 = head_digits.parse().map_err(|_| {
                        SvFrontendError::new(
                            "SV_BAD_LITERAL",
                            loc.clone(),
                            format!("invalid bit-width '{head_digits}'"),
                        )
                    })?;
                    if width == 0 || width > 64 {
                        return Err(SvFrontendError::new(
                            "SV_BAD_LITERAL",
                            loc.clone(),
                            format!("literal width {width} must be in 1..=64"),
                        ));
                    }
                    i += 1;
                    let mut signed = false;
                    if i < n && matches!(bytes[i], b's' | b'S') {
                        signed = true;
                        i += 1;
                    }
                    if i >= n {
                        return Err(SvFrontendError::new(
                            "SV_BAD_LITERAL",
                            loc,
                            "missing base specifier after `'`",
                        ));
                    }
                    let radix = match bytes[i] {
                        b'b' | b'B' => 2,
                        b'o' | b'O' => 8,
                        b'd' | b'D' => 10,
                        b'h' | b'H' => 16,
                        other => {
                            return Err(SvFrontendError::new(
                                "SV_BAD_LITERAL",
                                loc,
                                format!("unsupported numeric base '{}'", other as char),
                            ))
                        }
                    };
                    i += 1;
                    let d_start = i;
                    while i < n
                        && (bytes[i].is_ascii_hexdigit()
                            || matches!(bytes[i], b'_' | b'x' | b'X' | b'z' | b'Z' | b'?'))
                    {
                        i += 1;
                    }
                    let (raw_v, raw_dc) = parse_based_digits(radix, &s[d_start..i], &loc)?;
                    let mask = width_mask(width);
                    tokens.push(SvToken {
                        kind: SvTokKind::Number(SvLiteral {
                            value: raw_v & mask,
                            width: Some(width),
                            signed,
                            dont_care_mask: raw_dc & mask,
                        }),
                        loc,
                    });
                } else {
                    let val: u64 = head_digits.parse().map_err(|_| {
                        SvFrontendError::new(
                            "SV_BAD_LITERAL",
                            loc.clone(),
                            format!("invalid integer literal '{head_digits}'"),
                        )
                    })?;
                    tokens.push(SvToken {
                        kind: SvTokKind::Number(SvLiteral {
                            value: val,
                            width: None,
                            signed: true,
                            dont_care_mask: 0,
                        }),
                        loc,
                    });
                }
                continue;
            }

            // Identifier or system function ($signed, $unsigned, $clog2)
            if is_ident_start(b) {
                let start = i;
                i += 1;
                while i < n && is_ident_cont(bytes[i]) {
                    i += 1;
                }
                tokens.push(SvToken {
                    kind: SvTokKind::Ident(s[start..i].to_string()),
                    loc,
                });
                continue;
            }

            // 3-char operators
            if i + 2 < n {
                let tri = &s[i..i + 3];
                let kind_opt = match tri {
                    "<<<" => Some(SvTokKind::AShl),
                    ">>>" => Some(SvTokKind::AShr),
                    "===" => Some(SvTokKind::CaseEq),
                    "!==" => Some(SvTokKind::CaseNeq),
                    _ => None,
                };
                if let Some(kind) = kind_opt {
                    tokens.push(SvToken { kind, loc });
                    i += 3;
                    continue;
                }
            }

            // 2-char operators
            if i + 1 < n {
                let duo = &s[i..i + 2];
                let kind_opt = match duo {
                    "<=" => Some(SvTokKind::NonBlock),
                    ">=" => Some(SvTokKind::Ge),
                    "==" => Some(SvTokKind::Eq),
                    "!=" => Some(SvTokKind::Neq),
                    "<<" => Some(SvTokKind::Shl),
                    ">>" => Some(SvTokKind::Shr),
                    "&&" => Some(SvTokKind::LogAnd),
                    "||" => Some(SvTokKind::LogOr),
                    "::" => Some(SvTokKind::DoubleColon),
                    "+:" => Some(SvTokKind::PlusColon),
                    "-:" => Some(SvTokKind::MinusColon),
                    "+=" => Some(SvTokKind::PlusAssign),
                    "-=" => Some(SvTokKind::MinusAssign),
                    "++" => Some(SvTokKind::PlusPlus),
                    "--" => Some(SvTokKind::MinusMinus),
                    _ => None,
                };
                if let Some(kind) = kind_opt {
                    tokens.push(SvToken { kind, loc });
                    i += 2;
                    continue;
                }
            }

            // 1-char operators & punctuation
            let kind = match b {
                b'(' => SvTokKind::LParen,
                b')' => SvTokKind::RParen,
                b'[' => SvTokKind::LBracket,
                b']' => SvTokKind::RBracket,
                b'{' => SvTokKind::LBrace,
                b'}' => SvTokKind::RBrace,
                b';' => SvTokKind::Semi,
                b',' => SvTokKind::Comma,
                b':' => SvTokKind::Colon,
                b'.' => SvTokKind::Dot,
                b'#' => SvTokKind::Hash,
                b'@' => SvTokKind::At,
                b'?' => SvTokKind::Question,
                b'=' => SvTokKind::Assign,
                b'<' => SvTokKind::Lt,
                b'>' => SvTokKind::Gt,
                b'+' => SvTokKind::Plus,
                b'-' => SvTokKind::Minus,
                b'*' => SvTokKind::Star,
                b'/' => SvTokKind::Slash,
                b'%' => SvTokKind::Percent,
                b'&' => SvTokKind::Amp,
                b'|' => SvTokKind::Pipe,
                b'^' => SvTokKind::Caret,
                b'~' => SvTokKind::Tilde,
                b'!' => SvTokKind::Bang,
                other => {
                    return Err(SvFrontendError::new(
                        "SV_LEX_ERROR",
                        loc,
                        format!("unexpected character '{}'", other as char),
                    ))
                }
            };
            tokens.push(SvToken { kind, loc });
            i += 1;
        }
    }

    tokens.push(SvToken {
        kind: SvTokKind::Eof,
        loc: last_loc,
    });
    Ok(tokens)
}

// ============================================================================
// 3. IEEE 1800 §11.8.1 Expression Bit-Width & Signedness Engine + AST
// ============================================================================

/// IEEE 1800 expression bit-width & signedness descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExprType {
    pub width: u16,
    pub signed: bool,
}

/// Sized signed/unsigned constant value obeying IEEE 1800 §11.8.1 arithmetic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SvConstVal {
    pub bits: u64,
    pub width: u16,
    pub signed: bool,
}

impl SvConstVal {
    pub fn new(bits: u64, width: u16, signed: bool) -> Self {
        let w = width.clamp(1, 64);
        Self {
            bits: bits & width_mask(w),
            width: w,
            signed,
        }
    }

    /// Sign-extend or zero-extend to `target_width` according to `self.signed`.
    pub fn extend_to(self, target_width: u16) -> u64 {
        let tw = target_width.clamp(1, 64);
        let masked = self.bits & width_mask(self.width);
        if tw <= self.width {
            return masked & width_mask(tw);
        }
        if self.signed && ((masked >> (self.width - 1)) & 1) == 1 {
            let sign_bits = width_mask(tw) & !width_mask(self.width);
            masked | sign_bits
        } else {
            masked
        }
    }

    pub fn as_i64(self) -> i64 {
        self.extend_to(64) as i64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SvUnaryOp {
    Plus,
    Neg,
    BitNot,
    LogNot,
    RedAnd,
    RedOr,
    RedXor,
    SignedCast,
    UnsignedCast,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SvBinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    AShl,
    AShr,
    Eq,
    Neq,
    Lt,
    Le,
    Gt,
    Ge,
    LogAnd,
    LogOr,
}

/// IEEE 1800 SystemVerilog expression AST node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SvExpr {
    Literal {
        lit: SvLiteral,
        loc: SourceLoc,
    },
    Ident {
        name: String,
        loc: SourceLoc,
    },
    /// Hierarchical / struct-field / package-scoped reference (`pkg::SYM`, `bus.valid`, `pkt.tag`).
    Member {
        base: String,
        field: String,
        is_pkg_scope: bool,
        loc: SourceLoc,
    },
    Index {
        target: Box<SvExpr>,
        index: Box<SvExpr>,
        loc: SourceLoc,
    },
    Slice {
        target: Box<SvExpr>,
        msb: Box<SvExpr>,
        lsb: Box<SvExpr>,
        loc: SourceLoc,
    },
    Unary {
        op: SvUnaryOp,
        expr: Box<SvExpr>,
        loc: SourceLoc,
    },
    Binary {
        op: SvBinaryOp,
        lhs: Box<SvExpr>,
        rhs: Box<SvExpr>,
        loc: SourceLoc,
    },
    Ternary {
        cond: Box<SvExpr>,
        then_expr: Box<SvExpr>,
        else_expr: Box<SvExpr>,
        loc: SourceLoc,
    },
    Concat {
        parts: Vec<SvExpr>,
        loc: SourceLoc,
    },
    Replicate {
        count: Box<SvExpr>,
        parts: Vec<SvExpr>,
        loc: SourceLoc,
    },
    Call {
        name: String,
        args: Vec<SvExpr>,
        loc: SourceLoc,
    },
}

impl SvExpr {
    pub fn loc(&self) -> &SourceLoc {
        match self {
            Self::Literal { loc, .. }
            | Self::Ident { loc, .. }
            | Self::Member { loc, .. }
            | Self::Index { loc, .. }
            | Self::Slice { loc, .. }
            | Self::Unary { loc, .. }
            | Self::Binary { loc, .. }
            | Self::Ternary { loc, .. }
            | Self::Concat { loc, .. }
            | Self::Replicate { loc, .. }
            | Self::Call { loc, .. } => loc,
        }
    }
}

/// Infer self-determined IEEE 1800 §11.6 / §11.8.1 `(width, signed)` for an expression.
///
/// Key IEEE 1800 rules enforced:
/// - Mixed signed/unsigned operands evaluate as **unsigned** (`lhs.signed && rhs.signed`).
/// - Shift operators (`<<`, `>>`, `<<<`, `>>>`) take width and signedness from the **left** operand only
///   (right operand is self-determined).
/// - Concatenation `{a, b}` and replication `{N{a}}` are always **unsigned** and sum self-determined widths.
/// - Comparisons (`==`, `!=`, `<`, `<=`, `>`, `>=`), logical ops (`&&`, `||`, `!`), and reductions are 1-bit unsigned.
pub fn infer_expr_type_ieee1800(
    expr: &SvExpr,
    sig_types: &BTreeMap<String, ExprType>,
    consts: &BTreeMap<String, SvConstVal>,
) -> Result<ExprType, SvFrontendError> {
    match expr {
        SvExpr::Literal { lit, .. } => Ok(ExprType {
            width: lit.width.unwrap_or(32),
            signed: lit.signed,
        }),
        SvExpr::Ident { name, loc } => {
            if let Some(t) = sig_types.get(name) {
                Ok(*t)
            } else if let Some(c) = consts.get(name) {
                Ok(ExprType {
                    width: c.width,
                    signed: c.signed,
                })
            } else {
                Err(SvFrontendError::new(
                    "SV_UNDECLARED_IDENT",
                    loc.clone(),
                    format!("undeclared identifier '{name}'"),
                ))
            }
        }
        SvExpr::Member {
            base,
            field,
            is_pkg_scope,
            loc,
        } => {
            let key = if *is_pkg_scope {
                format!("{base}::{field}")
            } else {
                format!("{base}.{field}")
            };
            if let Some(t) = sig_types.get(&key) {
                Ok(*t)
            } else if let Some(c) = consts.get(&key) {
                Ok(ExprType {
                    width: c.width,
                    signed: c.signed,
                })
            } else {
                Err(SvFrontendError::new(
                    "SV_UNDECLARED_MEMBER",
                    loc.clone(),
                    format!("undeclared member or package symbol '{key}'"),
                ))
            }
        }
        SvExpr::Index { .. } => Ok(ExprType {
            width: 1,
            signed: false,
        }),
        SvExpr::Slice { msb, lsb, loc, .. } => {
            let hi = eval_const_expr_ieee1800(msb, consts)?.as_i64();
            let lo = eval_const_expr_ieee1800(lsb, consts)?.as_i64();
            let w = (hi - lo).unsigned_abs() + 1;
            if w == 0 || w > 64 {
                return Err(SvFrontendError::new(
                    "SV_INVALID_SLICE",
                    loc.clone(),
                    format!("invalid slice range [{hi}:{lo}]"),
                ));
            }
            Ok(ExprType {
                width: w as u16,
                signed: false,
            })
        }
        SvExpr::Unary {
            op, expr: inner, ..
        } => {
            let t = infer_expr_type_ieee1800(inner, sig_types, consts)?;
            match op {
                SvUnaryOp::LogNot | SvUnaryOp::RedAnd | SvUnaryOp::RedOr | SvUnaryOp::RedXor => {
                    Ok(ExprType {
                        width: 1,
                        signed: false,
                    })
                }
                SvUnaryOp::SignedCast => Ok(ExprType {
                    width: t.width,
                    signed: true,
                }),
                SvUnaryOp::UnsignedCast => Ok(ExprType {
                    width: t.width,
                    signed: false,
                }),
                SvUnaryOp::Plus | SvUnaryOp::Neg | SvUnaryOp::BitNot => Ok(t),
            }
        }
        SvExpr::Binary { op, lhs, rhs, .. } => {
            let lt = infer_expr_type_ieee1800(lhs, sig_types, consts)?;
            let rt = infer_expr_type_ieee1800(rhs, sig_types, consts)?;
            match op {
                SvBinaryOp::Shl | SvBinaryOp::Shr | SvBinaryOp::AShl | SvBinaryOp::AShr => Ok(lt),
                SvBinaryOp::Eq
                | SvBinaryOp::Neq
                | SvBinaryOp::Lt
                | SvBinaryOp::Le
                | SvBinaryOp::Gt
                | SvBinaryOp::Ge
                | SvBinaryOp::LogAnd
                | SvBinaryOp::LogOr => Ok(ExprType {
                    width: 1,
                    signed: false,
                }),
                SvBinaryOp::Add
                | SvBinaryOp::Sub
                | SvBinaryOp::Mul
                | SvBinaryOp::Div
                | SvBinaryOp::Rem
                | SvBinaryOp::BitAnd
                | SvBinaryOp::BitOr
                | SvBinaryOp::BitXor => Ok(ExprType {
                    width: lt.width.max(rt.width),
                    signed: lt.signed && rt.signed,
                }),
            }
        }
        SvExpr::Ternary {
            then_expr,
            else_expr,
            ..
        } => {
            let tt = infer_expr_type_ieee1800(then_expr, sig_types, consts)?;
            let et = infer_expr_type_ieee1800(else_expr, sig_types, consts)?;
            Ok(ExprType {
                width: tt.width.max(et.width),
                signed: tt.signed && et.signed,
            })
        }
        SvExpr::Concat { parts, loc } => {
            let mut sum = 0u32;
            for p in parts {
                sum += u32::from(infer_expr_type_ieee1800(p, sig_types, consts)?.width);
            }
            if sum == 0 || sum > 64 {
                return Err(SvFrontendError::new(
                    "SV_WIDTH_OVERFLOW",
                    loc.clone(),
                    format!("concatenation width {sum} exceeds supported 64-bit word limit"),
                ));
            }
            Ok(ExprType {
                width: sum as u16,
                signed: false,
            })
        }
        SvExpr::Replicate { count, parts, loc } => {
            let n = eval_const_expr_ieee1800(count, consts)?.as_i64();
            if n <= 0 {
                return Err(SvFrontendError::new(
                    "SV_BAD_REPLICATION",
                    loc.clone(),
                    format!("replication multiplier must be > 0, got {n}"),
                ));
            }
            let mut inner_w = 0u32;
            for p in parts {
                inner_w += u32::from(infer_expr_type_ieee1800(p, sig_types, consts)?.width);
            }
            let total = (n as u64).saturating_mul(u64::from(inner_w));
            if total == 0 || total > 64 {
                return Err(SvFrontendError::new(
                    "SV_WIDTH_OVERFLOW",
                    loc.clone(),
                    format!("replication width {total} exceeds supported 64-bit word limit"),
                ));
            }
            Ok(ExprType {
                width: total as u16,
                signed: false,
            })
        }
        SvExpr::Call { name, args, loc } => match name.as_str() {
            "$signed" => {
                let arg = args.first().ok_or_else(|| {
                    SvFrontendError::new("SV_CALL_ARGS", loc.clone(), "$signed expects 1 argument")
                })?;
                let t = infer_expr_type_ieee1800(arg, sig_types, consts)?;
                Ok(ExprType {
                    width: t.width,
                    signed: true,
                })
            }
            "$unsigned" => {
                let arg = args.first().ok_or_else(|| {
                    SvFrontendError::new(
                        "SV_CALL_ARGS",
                        loc.clone(),
                        "$unsigned expects 1 argument",
                    )
                })?;
                let t = infer_expr_type_ieee1800(arg, sig_types, consts)?;
                Ok(ExprType {
                    width: t.width,
                    signed: false,
                })
            }
            "$clog2" => Ok(ExprType {
                width: 32,
                signed: true,
            }),
            other => {
                if let Some(t) = sig_types.get(other) {
                    Ok(*t)
                } else {
                    Err(SvFrontendError::new(
                        "SV_UNKNOWN_CALL",
                        loc.clone(),
                        format!("unknown function or system call '{other}'"),
                    ))
                }
            }
        },
    }
}

/// Evaluate a constant expression under exact IEEE 1800 §11.8.1 context-determined rules.
pub fn eval_const_expr_ieee1800(
    expr: &SvExpr,
    consts: &BTreeMap<String, SvConstVal>,
) -> Result<SvConstVal, SvFrontendError> {
    eval_const_expr_with_context(expr, consts, None)
}

/// Evaluate a constant expression with optional parent context width/signedness (for LHS assignment
/// or binary context-determined propagation).
pub fn eval_const_expr_with_context(
    expr: &SvExpr,
    consts: &BTreeMap<String, SvConstVal>,
    context: Option<ExprType>,
) -> Result<SvConstVal, SvFrontendError> {
    match expr {
        SvExpr::Literal { lit, .. } => {
            let self_w = lit.width.unwrap_or(32);
            let w = context.map_or(self_w, |c| c.width.max(self_w));
            let base = SvConstVal::new(lit.value, self_w, lit.signed);
            let bits = if lit.width.is_none() && lit.value == u64::MAX {
                width_mask(w)
            } else {
                base.extend_to(w)
            };
            Ok(SvConstVal::new(
                bits,
                w,
                context.map_or(lit.signed, |c| c.signed && lit.signed),
            ))
        }
        SvExpr::Ident { name, loc } => {
            let val = consts.get(name).copied().ok_or_else(|| {
                SvFrontendError::new(
                    "SV_NON_CONST",
                    loc.clone(),
                    format!("identifier '{name}' is not a compile-time constant"),
                )
            })?;
            let w = context.map_or(val.width, |c| c.width.max(val.width));
            Ok(SvConstVal::new(
                val.extend_to(w),
                w,
                context.map_or(val.signed, |c| c.signed && val.signed),
            ))
        }
        SvExpr::Member {
            base,
            field,
            is_pkg_scope,
            loc,
        } => {
            let key = if *is_pkg_scope {
                format!("{base}::{field}")
            } else {
                format!("{base}.{field}")
            };
            let val = consts.get(&key).copied().ok_or_else(|| {
                SvFrontendError::new(
                    "SV_NON_CONST",
                    loc.clone(),
                    format!("member '{key}' is not a compile-time constant"),
                )
            })?;
            let w = context.map_or(val.width, |c| c.width.max(val.width));
            Ok(SvConstVal::new(
                val.extend_to(w),
                w,
                context.map_or(val.signed, |c| c.signed && val.signed),
            ))
        }
        SvExpr::Unary {
            op, expr: inner, ..
        } => match op {
            SvUnaryOp::LogNot => {
                let v = eval_const_expr_with_context(inner, consts, None)?;
                Ok(SvConstVal::new(u64::from(v.bits == 0), 1, false))
            }
            SvUnaryOp::RedAnd => {
                let v = eval_const_expr_with_context(inner, consts, None)?;
                Ok(SvConstVal::new(
                    u64::from(v.bits == width_mask(v.width)),
                    1,
                    false,
                ))
            }
            SvUnaryOp::RedOr => {
                let v = eval_const_expr_with_context(inner, consts, None)?;
                Ok(SvConstVal::new(u64::from(v.bits != 0), 1, false))
            }
            SvUnaryOp::RedXor => {
                let v = eval_const_expr_with_context(inner, consts, None)?;
                Ok(SvConstVal::new(
                    u64::from(v.bits.count_ones() % 2),
                    1,
                    false,
                ))
            }
            SvUnaryOp::SignedCast => {
                let v = eval_const_expr_with_context(inner, consts, None)?;
                Ok(SvConstVal::new(v.bits, v.width, true))
            }
            SvUnaryOp::UnsignedCast => {
                let v = eval_const_expr_with_context(inner, consts, None)?;
                Ok(SvConstVal::new(v.bits, v.width, false))
            }
            SvUnaryOp::Plus => eval_const_expr_with_context(inner, consts, context),
            SvUnaryOp::Neg => {
                let v = eval_const_expr_with_context(inner, consts, context)?;
                let w = context.map_or(v.width, |c| c.width.max(v.width));
                let neg = (0u64).wrapping_sub(v.extend_to(w));
                Ok(SvConstVal::new(neg, w, v.signed))
            }
            SvUnaryOp::BitNot => {
                let v = eval_const_expr_with_context(inner, consts, context)?;
                let w = context.map_or(v.width, |c| c.width.max(v.width));
                Ok(SvConstVal::new(!v.extend_to(w), w, v.signed))
            }
        },
        SvExpr::Binary { op, lhs, rhs, loc } => {
            match op {
                // Shifts: RHS is strictly self-determined; LHS inherits context width;
                // `>>>` sign-extends ONLY when LHS is signed (IEEE 1800 §11.4.10 / §11.8.1).
                SvBinaryOp::Shl | SvBinaryOp::Shr | SvBinaryOp::AShl | SvBinaryOp::AShr => {
                    let lv = eval_const_expr_with_context(lhs, consts, context)?;
                    let rv = eval_const_expr_with_context(rhs, consts, None)?;
                    let shift = rv.bits.min(64) as u32;
                    let w = lv.width;
                    let out = match op {
                        SvBinaryOp::Shl | SvBinaryOp::AShl => {
                            if shift >= 64 {
                                0
                            } else {
                                lv.bits.wrapping_shl(shift)
                            }
                        }
                        SvBinaryOp::Shr => {
                            if shift >= 64 {
                                0
                            } else {
                                lv.bits >> shift
                            }
                        }
                        SvBinaryOp::AShr => {
                            if lv.signed {
                                let sign_ext = lv.extend_to(64) as i64;
                                if shift >= 64 {
                                    if sign_ext < 0 {
                                        u64::MAX
                                    } else {
                                        0
                                    }
                                } else {
                                    (sign_ext >> shift) as u64
                                }
                            } else if shift >= 64 {
                                0
                            } else {
                                lv.bits >> shift
                            }
                        }
                        _ => unreachable!(),
                    };
                    Ok(SvConstVal::new(out, w, lv.signed))
                }
                SvBinaryOp::LogAnd | SvBinaryOp::LogOr => {
                    let lv = eval_const_expr_with_context(lhs, consts, None)?;
                    let rv = eval_const_expr_with_context(rhs, consts, None)?;
                    let b = match op {
                        SvBinaryOp::LogAnd => (lv.bits != 0) && (rv.bits != 0),
                        SvBinaryOp::LogOr => (lv.bits != 0) || (rv.bits != 0),
                        _ => unreachable!(),
                    };
                    Ok(SvConstVal::new(u64::from(b), 1, false))
                }
                SvBinaryOp::Eq
                | SvBinaryOp::Neq
                | SvBinaryOp::Lt
                | SvBinaryOp::Le
                | SvBinaryOp::Gt
                | SvBinaryOp::Ge => {
                    let l0 = eval_const_expr_with_context(lhs, consts, None)?;
                    let r0 = eval_const_expr_with_context(rhs, consts, None)?;
                    let common_w = l0.width.max(r0.width);
                    let common_signed = l0.signed && r0.signed;
                    let la = SvConstVal::new(l0.bits, l0.width, common_signed).extend_to(common_w);
                    let ra = SvConstVal::new(r0.bits, r0.width, common_signed).extend_to(common_w);
                    let res = if common_signed {
                        let li = SvConstVal::new(la, common_w, true).as_i64();
                        let ri = SvConstVal::new(ra, common_w, true).as_i64();
                        match op {
                            SvBinaryOp::Eq => li == ri,
                            SvBinaryOp::Neq => li != ri,
                            SvBinaryOp::Lt => li < ri,
                            SvBinaryOp::Le => li <= ri,
                            SvBinaryOp::Gt => li > ri,
                            SvBinaryOp::Ge => li >= ri,
                            _ => unreachable!(),
                        }
                    } else {
                        match op {
                            SvBinaryOp::Eq => la == ra,
                            SvBinaryOp::Neq => la != ra,
                            SvBinaryOp::Lt => la < ra,
                            SvBinaryOp::Le => la <= ra,
                            SvBinaryOp::Gt => la > ra,
                            SvBinaryOp::Ge => la >= ra,
                            _ => unreachable!(),
                        }
                    };
                    Ok(SvConstVal::new(u64::from(res), 1, false))
                }
                SvBinaryOp::Add
                | SvBinaryOp::Sub
                | SvBinaryOp::Mul
                | SvBinaryOp::Div
                | SvBinaryOp::Rem
                | SvBinaryOp::BitAnd
                | SvBinaryOp::BitOr
                | SvBinaryOp::BitXor => {
                    let l0 = eval_const_expr_with_context(lhs, consts, None)?;
                    let r0 = eval_const_expr_with_context(rhs, consts, None)?;
                    let w = context.map_or(l0.width.max(r0.width), |c| {
                        c.width.max(l0.width).max(r0.width)
                    });
                    let signed = l0.signed && r0.signed && context.is_none_or(|c| c.signed);
                    let ctx = Some(ExprType { width: w, signed });
                    let lv = eval_const_expr_with_context(lhs, consts, ctx)?;
                    let rv = eval_const_expr_with_context(rhs, consts, ctx)?;
                    let a = lv.extend_to(w);
                    let b = rv.extend_to(w);
                    let bits = match op {
                        SvBinaryOp::Add => a.wrapping_add(b),
                        SvBinaryOp::Sub => a.wrapping_sub(b),
                        SvBinaryOp::Mul => a.wrapping_mul(b),
                        SvBinaryOp::BitAnd => a & b,
                        SvBinaryOp::BitOr => a | b,
                        SvBinaryOp::BitXor => a ^ b,
                        SvBinaryOp::Div => {
                            if b == 0 {
                                return Err(SvFrontendError::new(
                                    "SV_DIV_ZERO",
                                    loc.clone(),
                                    "constant division by zero",
                                ));
                            }
                            if signed {
                                (SvConstVal::new(a, w, true).as_i64()
                                    / SvConstVal::new(b, w, true).as_i64())
                                    as u64
                            } else {
                                a / b
                            }
                        }
                        SvBinaryOp::Rem => {
                            if b == 0 {
                                return Err(SvFrontendError::new(
                                    "SV_DIV_ZERO",
                                    loc.clone(),
                                    "constant modulo by zero",
                                ));
                            }
                            if signed {
                                (SvConstVal::new(a, w, true).as_i64()
                                    % SvConstVal::new(b, w, true).as_i64())
                                    as u64
                            } else {
                                a % b
                            }
                        }
                        _ => unreachable!(),
                    };
                    Ok(SvConstVal::new(bits, w, signed))
                }
            }
        }
        SvExpr::Ternary {
            cond,
            then_expr,
            else_expr,
            ..
        } => {
            let cv = eval_const_expr_with_context(cond, consts, None)?;
            let t0 = eval_const_expr_with_context(then_expr, consts, None)?;
            let e0 = eval_const_expr_with_context(else_expr, consts, None)?;
            let w = context.map_or(t0.width.max(e0.width), |c| {
                c.width.max(t0.width).max(e0.width)
            });
            let signed = t0.signed && e0.signed && context.is_none_or(|c| c.signed);
            let chosen = if cv.bits != 0 { then_expr } else { else_expr };
            eval_const_expr_with_context(chosen, consts, Some(ExprType { width: w, signed }))
        }
        SvExpr::Concat { parts, loc } => {
            let mut acc = 0u64;
            let mut total_w = 0u16;
            for p in parts {
                let pv = eval_const_expr_with_context(p, consts, None)?;
                if u32::from(total_w) + u32::from(pv.width) > 64 {
                    return Err(SvFrontendError::new(
                        "SV_WIDTH_OVERFLOW",
                        loc.clone(),
                        "constant concatenation exceeds 64 bits",
                    ));
                }
                acc = if pv.width == 64 {
                    pv.bits
                } else {
                    (acc << pv.width) | (pv.bits & width_mask(pv.width))
                };
                total_w += pv.width;
            }
            Ok(SvConstVal::new(acc, total_w.max(1), false))
        }
        SvExpr::Replicate { count, parts, loc } => {
            let n = eval_const_expr_with_context(count, consts, None)?.as_i64();
            if n <= 0 {
                return Err(SvFrontendError::new(
                    "SV_BAD_REPLICATION",
                    loc.clone(),
                    format!("replication count must be > 0, got {n}"),
                ));
            }
            let inner = eval_const_expr_with_context(
                &SvExpr::Concat {
                    parts: parts.clone(),
                    loc: loc.clone(),
                },
                consts,
                None,
            )?;
            let total = (n as u64).saturating_mul(u64::from(inner.width));
            if total == 0 || total > 64 {
                return Err(SvFrontendError::new(
                    "SV_WIDTH_OVERFLOW",
                    loc.clone(),
                    format!("constant replication width {total} exceeds 64 bits"),
                ));
            }
            let mut acc = 0u64;
            for _ in 0..n {
                acc = if inner.width == 64 {
                    inner.bits
                } else {
                    (acc << inner.width) | (inner.bits & width_mask(inner.width))
                };
            }
            Ok(SvConstVal::new(acc, total as u16, false))
        }
        SvExpr::Call { name, args, loc } => match name.as_str() {
            "$clog2" => {
                let arg = args.first().ok_or_else(|| {
                    SvFrontendError::new("SV_CALL_ARGS", loc.clone(), "$clog2 expects 1 argument")
                })?;
                let v = eval_const_expr_with_context(arg, consts, None)?.bits;
                let res = if v <= 1 {
                    0u64
                } else {
                    u64::from(64 - (v - 1).leading_zeros())
                };
                Ok(SvConstVal::new(res, 32, true))
            }
            "$signed" => {
                let arg = args.first().ok_or_else(|| {
                    SvFrontendError::new("SV_CALL_ARGS", loc.clone(), "$signed expects 1 argument")
                })?;
                let v = eval_const_expr_with_context(arg, consts, None)?;
                Ok(SvConstVal::new(v.bits, v.width, true))
            }
            "$unsigned" => {
                let arg = args.first().ok_or_else(|| {
                    SvFrontendError::new(
                        "SV_CALL_ARGS",
                        loc.clone(),
                        "$unsigned expects 1 argument",
                    )
                })?;
                let v = eval_const_expr_with_context(arg, consts, None)?;
                Ok(SvConstVal::new(v.bits, v.width, false))
            }
            other => Err(SvFrontendError::new(
                "SV_NON_CONST",
                loc.clone(),
                format!("function call '{other}' is not a built-in constant system function"),
            )),
        },
        SvExpr::Index { target, index, loc } => {
            let tv = eval_const_expr_with_context(target, consts, None)?;
            let iv = eval_const_expr_with_context(index, consts, None)?.bits;
            if iv >= u64::from(tv.width) {
                return Err(SvFrontendError::new(
                    "SV_INDEX_OOB",
                    loc.clone(),
                    format!("bit index {iv} out of bounds for width {}", tv.width),
                ));
            }
            Ok(SvConstVal::new((tv.bits >> iv) & 1, 1, false))
        }
        SvExpr::Slice {
            target,
            msb,
            lsb,
            loc,
        } => {
            let tv = eval_const_expr_with_context(target, consts, None)?;
            let hi = eval_const_expr_with_context(msb, consts, None)?.as_i64();
            let lo = eval_const_expr_with_context(lsb, consts, None)?.as_i64();
            if lo < 0 || hi < lo || hi >= i64::from(tv.width) {
                return Err(SvFrontendError::new(
                    "SV_INVALID_SLICE",
                    loc.clone(),
                    format!("slice [{hi}:{lo}] out of bounds for width {}", tv.width),
                ));
            }
            let w = (hi - lo + 1) as u16;
            Ok(SvConstVal::new(
                (tv.bits >> (lo as u64)) & width_mask(w),
                w,
                false,
            ))
        }
    }
}

/// Emit a width-truncation hazard diagnostic whenever an assignment RHS exceeds LHS width.
pub fn check_width_truncation(
    lhs_name: &str,
    lhs_width: u16,
    rhs_width: u16,
    loc: &SourceLoc,
) -> Option<SvDiagnostic> {
    if rhs_width > lhs_width {
        Some(SvDiagnostic {
            severity: SvDiagSeverity::Warning,
            code: "SV_WIDTH_TRUNCATION".to_string(),
            loc: loc.clone(),
            message: format!(
                "assignment to '{lhs_name}' truncates {rhs_width}-bit RHS to {lhs_width}-bit LHS"
            ),
        })
    } else {
        None
    }
}

// ============================================================================
// 4. Synthesizable SystemVerilog AST Declarations (used by Pass 1B Parser & Elaborator)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedStructField {
    pub name: String,
    pub width: u16,
    pub signed: bool,
    pub lsb: u16,
    pub msb: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SvTypeDef {
    PackedVector {
        width: u16,
        signed: bool,
    },
    PackedStruct {
        total_width: u16,
        signed: bool,
        fields: Vec<PackedStructField>,
    },
    PackedUnion {
        total_width: u16,
        signed: bool,
        fields: Vec<PackedStructField>,
    },
    Enum {
        width: u16,
        signed: bool,
        variants: BTreeMap<String, u64>,
    },
}

impl SvTypeDef {
    pub fn total_width(&self) -> u16 {
        match self {
            Self::PackedVector { width, .. }
            | Self::PackedStruct {
                total_width: width, ..
            }
            | Self::PackedUnion {
                total_width: width, ..
            }
            | Self::Enum { width, .. } => *width,
        }
    }

    pub fn is_signed(&self) -> bool {
        match self {
            Self::PackedVector { signed, .. }
            | Self::PackedStruct { signed, .. }
            | Self::PackedUnion { signed, .. }
            | Self::Enum { signed, .. } => *signed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvPackage {
    pub name: String,
    pub loc: SourceLoc,
    pub params: BTreeMap<String, SvExpr>,
    pub typedefs: BTreeMap<String, SvTypeDef>,
    pub functions: BTreeMap<String, SvFunctionDecl>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvModport {
    pub name: String,
    /// `signal_name -> PortDir`
    pub directions: BTreeMap<String, crate::rtl_ir::PortDir>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvInterface {
    pub name: String,
    pub loc: SourceLoc,
    pub signals: BTreeMap<String, (u16, bool)>,
    pub modports: BTreeMap<String, SvModport>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SvProcessKind {
    AlwaysFf,
    AlwaysComb,
    AlwaysLatch,
    AlwaysLegacy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvCaseFlavor {
    Case,
    Casez,
    Casex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvCaseQualifier {
    None,
    Unique,
    Priority,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SvStmt {
    Assign {
        lhs: SvExpr,
        rhs: SvExpr,
        nonblocking: bool,
        loc: SourceLoc,
    },
    If {
        cond: SvExpr,
        then_body: Vec<SvStmt>,
        else_body: Vec<SvStmt>,
        loc: SourceLoc,
    },
    Case {
        flavor: SvCaseFlavor,
        qualifier: SvCaseQualifier,
        expr: SvExpr,
        arms: Vec<(Vec<SvExpr>, Vec<SvStmt>)>,
        default: Option<Vec<SvStmt>>,
        loc: SourceLoc,
    },
    For {
        init_var: String,
        init_expr: SvExpr,
        cond: SvExpr,
        step_expr: SvExpr,
        body: Vec<SvStmt>,
        loc: SourceLoc,
    },
    Return {
        expr: SvExpr,
        loc: SourceLoc,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvFunctionDecl {
    pub name: String,
    pub is_task: bool,
    pub return_width: u16,
    pub return_signed: bool,
    pub args: Vec<(String, crate::rtl_ir::PortDir, u16, bool)>,
    pub body: Vec<SvStmt>,
    pub loc: SourceLoc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvPortDecl {
    pub name: String,
    pub dir: crate::rtl_ir::PortDir,
    pub width_expr: Option<(SvExpr, SvExpr)>,
    pub signed: bool,
    pub type_name: Option<String>,
    pub interface_modport: Option<(String, String)>,
    pub loc: SourceLoc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvNetDecl {
    pub name: String,
    pub is_reg: bool,
    pub signed: bool,
    pub packed_dims: Vec<(SvExpr, SvExpr)>,
    pub unpacked_depth: Option<(SvExpr, SvExpr)>,
    pub type_name: Option<String>,
    pub loc: SourceLoc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvInstanceDecl {
    pub module_name: String,
    pub instance_name: String,
    pub param_overrides: Vec<(Option<String>, SvExpr)>,
    pub port_conns: Vec<(Option<String>, SvExpr)>,
    pub loc: SourceLoc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvProcessBlock {
    pub kind: SvProcessKind,
    pub sensitivity: Vec<(bool, bool, String)>, // (is_posedge, is_negedge, signal)
    pub body: Vec<SvStmt>,
    pub loc: SourceLoc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SvModuleItem {
    Param {
        name: String,
        is_local: bool,
        expr: SvExpr,
        loc: SourceLoc,
    },
    Import {
        package: String,
        symbol: Option<String>,
        loc: SourceLoc,
    },
    TypeDef {
        name: String,
        def: SvTypeDef,
        loc: SourceLoc,
    },
    Net(SvNetDecl),
    ContinuousAssign {
        lhs: SvExpr,
        rhs: SvExpr,
        loc: SourceLoc,
    },
    Process(SvProcessBlock),
    Instance(SvInstanceDecl),
    Function(SvFunctionDecl),
    GenerateFor {
        var: String,
        init: SvExpr,
        cond: SvExpr,
        step: SvExpr,
        label: Option<String>,
        items: Vec<SvModuleItem>,
        loc: SourceLoc,
    },
    GenerateIf {
        cond: SvExpr,
        then_items: Vec<SvModuleItem>,
        else_items: Vec<SvModuleItem>,
        loc: SourceLoc,
    },
    GenerateCase {
        expr: SvExpr,
        arms: Vec<(Vec<SvExpr>, Vec<SvModuleItem>)>,
        default: Vec<SvModuleItem>,
        loc: SourceLoc,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvModuleAst {
    pub name: String,
    pub loc: SourceLoc,
    pub params: Vec<(String, SvExpr)>,
    pub ports: Vec<SvPortDecl>,
    pub items: Vec<SvModuleItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SvDesignAst {
    pub packages: BTreeMap<String, SvPackage>,
    pub interfaces: BTreeMap<String, SvInterface>,
    pub modules: BTreeMap<String, SvModuleAst>,
    pub global_typedefs: BTreeMap<String, SvTypeDef>,
    pub timescale: Option<TimescaleSpec>,
    pub warnings: Vec<SvDiagnostic>,
}

/// Check that a set of `BTreeSet`s of driven signals has no multi-driver conflict.
pub fn detect_multidriver_conflicts(
    drivers: &BTreeMap<String, Vec<(String, SourceLoc)>>,
) -> Result<(), SvFrontendError> {
    for (sig, sites) in drivers {
        let mut unique_sources = BTreeSet::new();
        for (src, _) in sites {
            unique_sources.insert(src.as_str());
        }
        if unique_sources.len() > 1 {
            let loc = sites[1].1.clone();
            let list: Vec<&str> = unique_sources.into_iter().collect();
            return Err(SvFrontendError::new(
                "SV_MULTI_DRIVER",
                loc,
                format!(
                    "multiple procedural/continuous drivers on signal '{sig}': {}",
                    list.join(", ")
                ),
            ));
        }
    }
    Ok(())
}

// ============================================================================
// 5. IEEE 1364-2005 & IEEE 1800 SystemVerilog Recursive-Descent Parser
// ============================================================================

type ParsedDataTypePrefix = (Option<String>, bool, Vec<(SvExpr, SvExpr)>);

struct SvParser<'a> {
    tokens: &'a [SvToken],
    pos: usize,
    strict_synthesis: bool,
    known_types: BTreeSet<String>,
    known_interfaces: BTreeSet<String>,
    known_consts: BTreeMap<String, SvConstVal>,
}

impl<'a> SvParser<'a> {
    fn new(tokens: &'a [SvToken], strict_synthesis: bool) -> Self {
        Self {
            tokens,
            pos: 0,
            strict_synthesis,
            known_types: BTreeSet::new(),
            known_interfaces: BTreeSet::new(),
            known_consts: BTreeMap::new(),
        }
    }

    fn peek(&self) -> &'a SvToken {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn peek_at(&self, offset: usize) -> &'a SvToken {
        &self.tokens[(self.pos + offset).min(self.tokens.len() - 1)]
    }

    fn is_eof(&self) -> bool {
        matches!(self.peek().kind, SvTokKind::Eof)
    }

    fn bump(&mut self) -> &'a SvToken {
        let tok = self.peek();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn is_kw(&self, kw: &str) -> bool {
        matches!(&self.peek().kind, SvTokKind::Ident(s) if s == kw)
    }

    fn eat_kw(&mut self, kw: &str) -> bool {
        if self.is_kw(kw) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect_kw(&mut self, kw: &str) -> Result<SourceLoc, SvFrontendError> {
        let tok = self.peek();
        if matches!(&tok.kind, SvTokKind::Ident(s) if s == kw) {
            let loc = tok.loc.clone();
            self.bump();
            Ok(loc)
        } else {
            Err(SvFrontendError::new(
                "SV_PARSE_ERROR",
                tok.loc.clone(),
                format!("expected keyword '{kw}', found {:?}", tok.kind),
            ))
        }
    }

    fn eat(&mut self, kind: &SvTokKind) -> bool {
        if &self.peek().kind == kind {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &SvTokKind, what: &str) -> Result<SourceLoc, SvFrontendError> {
        let tok = self.peek();
        if &tok.kind == kind {
            let loc = tok.loc.clone();
            self.bump();
            Ok(loc)
        } else {
            Err(SvFrontendError::new(
                "SV_PARSE_ERROR",
                tok.loc.clone(),
                format!("expected {what}, found {:?}", tok.kind),
            ))
        }
    }

    fn expect_ident(&mut self, what: &str) -> Result<(String, SourceLoc), SvFrontendError> {
        let tok = self.peek();
        match &tok.kind {
            SvTokKind::Ident(s) => {
                let out = (s.clone(), tok.loc.clone());
                self.bump();
                Ok(out)
            }
            other => Err(SvFrontendError::new(
                "SV_PARSE_ERROR",
                tok.loc.clone(),
                format!("expected {what}, found {other:?}"),
            )),
        }
    }

    fn guard_delay(&self) -> Result<(), SvFrontendError> {
        if matches!(self.peek().kind, SvTokKind::Hash)
            && !matches!(self.peek_at(1).kind, SvTokKind::LParen)
            && self.strict_synthesis
        {
            return Err(SvFrontendError::new(
                "SV_NON_SYNTHESIZABLE_DELAY",
                self.peek().loc.clone(),
                "time delay `#delay` is not synthesizable in strict synthesis mode",
            ));
        }
        Ok(())
    }

    fn parse_range_opt(&mut self) -> Result<Option<(SvExpr, SvExpr)>, SvFrontendError> {
        if !self.eat(&SvTokKind::LBracket) {
            return Ok(None);
        }
        let msb = self.parse_expr()?;
        self.expect(&SvTokKind::Colon, "':' in bit range")?;
        let lsb = self.parse_expr()?;
        self.expect(&SvTokKind::RBracket, "']' closing bit range")?;
        Ok(Some((msb, lsb)))
    }

    fn eval_range_width(&self, range: Option<(SvExpr, SvExpr)>) -> Result<u16, SvFrontendError> {
        let Some((msb, lsb)) = range else {
            return Ok(1);
        };
        let hi = eval_const_expr_ieee1800(&msb, &self.known_consts)?.as_i64();
        let lo = eval_const_expr_ieee1800(&lsb, &self.known_consts)?.as_i64();
        let w = (hi - lo).unsigned_abs() + 1;
        if w == 0 || w > 64 {
            return Err(SvFrontendError::new(
                "SV_INVALID_RANGE",
                msb.loc().clone(),
                format!("invalid packed bit range [{hi}:{lo}]"),
            ));
        }
        Ok(w as u16)
    }

    fn parse_data_type_prefix(&mut self) -> Result<ParsedDataTypePrefix, SvFrontendError> {
        let mut type_name = None;
        let mut signed = false;
        let mut dims = Vec::new();

        // Optional net/var storage keywords
        while matches!(
            &self.peek().kind,
            SvTokKind::Ident(s) if matches!(s.as_str(), "wire" | "reg" | "logic" | "bit" | "var")
        ) {
            self.bump();
        }
        if self.eat_kw("integer") || self.eat_kw("int") {
            signed = true;
            let loc = self.peek().loc.clone();
            dims.push((
                SvExpr::Literal {
                    lit: SvLiteral {
                        value: 31,
                        width: None,
                        signed: true,
                        dont_care_mask: 0,
                    },
                    loc: loc.clone(),
                },
                SvExpr::Literal {
                    lit: SvLiteral {
                        value: 0,
                        width: None,
                        signed: true,
                        dont_care_mask: 0,
                    },
                    loc,
                },
            ));
        } else if self.eat_kw("byte") {
            signed = true;
            let loc = self.peek().loc.clone();
            dims.push((
                SvExpr::Literal {
                    lit: SvLiteral {
                        value: 7,
                        width: None,
                        signed: true,
                        dont_care_mask: 0,
                    },
                    loc: loc.clone(),
                },
                SvExpr::Literal {
                    lit: SvLiteral {
                        value: 0,
                        width: None,
                        signed: true,
                        dont_care_mask: 0,
                    },
                    loc,
                },
            ));
        } else if let SvTokKind::Ident(s) = &self.peek().kind {
            if matches!(self.peek_at(1).kind, SvTokKind::DoubleColon) {
                let pkg = s.clone();
                self.bump();
                self.bump();
                let (sym, _) = self.expect_ident("type name after '::'")?;
                type_name = Some(format!("{pkg}::{sym}"));
            } else if self.known_types.contains(s)
                && matches!(self.peek_at(1).kind, SvTokKind::Ident(_))
            {
                type_name = Some(s.clone());
                self.bump();
            }
        }

        if self.eat_kw("signed") {
            signed = true;
        } else if self.eat_kw("unsigned") {
            signed = false;
        }

        while let Some(r) = self.parse_range_opt()? {
            dims.push(r);
        }
        Ok((type_name, signed, dims))
    }

    fn parse_typedef(&mut self) -> Result<(String, SvTypeDef, SourceLoc), SvFrontendError> {
        let loc = self.expect_kw("typedef")?;
        if self.eat_kw("enum") {
            let mut width = 32u16;
            let mut signed = false;
            if matches!(
                &self.peek().kind,
                SvTokKind::Ident(s) if matches!(s.as_str(), "logic" | "bit" | "int" | "integer")
            ) {
                let (_, sgn, dims) = self.parse_data_type_prefix()?;
                signed = sgn;
                if let Some(first) = dims.into_iter().next() {
                    width = self.eval_range_width(Some(first))?;
                } else {
                    width = 1;
                }
            }
            self.expect(&SvTokKind::LBrace, "'{' in typedef enum")?;
            let mut variants = BTreeMap::new();
            let mut next_val = 0u64;
            while !matches!(self.peek().kind, SvTokKind::RBrace | SvTokKind::Eof) {
                let (vname, _) = self.expect_ident("enum variant name")?;
                let val = if self.eat(&SvTokKind::Assign) {
                    let e = self.parse_expr()?;
                    eval_const_expr_ieee1800(&e, &self.known_consts)?.bits
                } else {
                    next_val
                };
                let masked = val & width_mask(width);
                variants.insert(vname.clone(), masked);
                self.known_consts
                    .insert(vname, SvConstVal::new(masked, width, signed));
                next_val = val.wrapping_add(1);
                if !self.eat(&SvTokKind::Comma) {
                    break;
                }
            }
            self.expect(&SvTokKind::RBrace, "'}' closing typedef enum")?;
            let (name, _) = self.expect_ident("enum typedef name")?;
            self.expect(&SvTokKind::Semi, "';' after typedef enum")?;
            self.known_types.insert(name.clone());
            Ok((
                name,
                SvTypeDef::Enum {
                    width,
                    signed,
                    variants,
                },
                loc,
            ))
        } else if self.is_kw("struct") || self.is_kw("union") {
            let is_union = self.eat_kw("union");
            if !is_union {
                self.expect_kw("struct")?;
            }
            let _packed = self.eat_kw("packed");
            let signed = if self.eat_kw("signed") {
                true
            } else {
                let _ = self.eat_kw("unsigned");
                false
            };
            self.expect(&SvTokKind::LBrace, "'{' in typedef struct/union")?;
            let mut raw_fields: Vec<(String, u16, bool)> = Vec::new();
            while !matches!(self.peek().kind, SvTokKind::RBrace | SvTokKind::Eof) {
                let (_, fsgn, dims) = self.parse_data_type_prefix()?;
                let fw = if let Some(first) = dims.into_iter().next() {
                    self.eval_range_width(Some(first))?
                } else {
                    1
                };
                let (fname, _) = self.expect_ident("struct/union field name")?;
                self.expect(&SvTokKind::Semi, "';' after struct/union field")?;
                raw_fields.push((fname, fw, fsgn));
            }
            self.expect(&SvTokKind::RBrace, "'}' closing struct/union")?;
            let (name, _) = self.expect_ident("struct/union typedef name")?;
            self.expect(&SvTokKind::Semi, "';' after typedef struct/union")?;
            self.known_types.insert(name.clone());

            if is_union {
                let total_width = raw_fields.iter().map(|f| f.1).max().unwrap_or(1);
                let fields = raw_fields
                    .into_iter()
                    .map(|(fname, fw, fsgn)| PackedStructField {
                        name: fname,
                        width: fw,
                        signed: fsgn,
                        lsb: 0,
                        msb: fw.saturating_sub(1),
                    })
                    .collect();
                Ok((
                    name,
                    SvTypeDef::PackedUnion {
                        total_width,
                        signed,
                        fields,
                    },
                    loc,
                ))
            } else {
                // IEEE 1800 §7.2.1: first declared packed struct field is MSB, last is LSB.
                let total_width: u16 = raw_fields.iter().map(|f| f.1).sum();
                let mut cursor = total_width;
                let mut fields = Vec::with_capacity(raw_fields.len());
                for (fname, fw, fsgn) in raw_fields {
                    let msb = cursor.saturating_sub(1);
                    cursor = cursor.saturating_sub(fw);
                    fields.push(PackedStructField {
                        name: fname,
                        width: fw,
                        signed: fsgn,
                        lsb: cursor,
                        msb,
                    });
                }
                Ok((
                    name,
                    SvTypeDef::PackedStruct {
                        total_width: total_width.max(1),
                        signed,
                        fields,
                    },
                    loc,
                ))
            }
        } else {
            let (_, signed, dims) = self.parse_data_type_prefix()?;
            let width = if let Some(first) = dims.into_iter().next() {
                self.eval_range_width(Some(first))?
            } else {
                1
            };
            let (name, _) = self.expect_ident("typedef name")?;
            self.expect(&SvTokKind::Semi, "';' after typedef")?;
            self.known_types.insert(name.clone());
            Ok((name, SvTypeDef::PackedVector { width, signed }, loc))
        }
    }

    fn parse_package(&mut self) -> Result<SvPackage, SvFrontendError> {
        let loc = self.expect_kw("package")?;
        let (name, _) = self.expect_ident("package name")?;
        self.expect(&SvTokKind::Semi, "';' after package header")?;
        let mut params = BTreeMap::new();
        let mut typedefs = BTreeMap::new();
        let mut functions = BTreeMap::new();

        while !self.is_eof() && !self.is_kw("endpackage") {
            if self.is_kw("typedef") {
                let (tname, tdef, _) = self.parse_typedef()?;
                if let SvTypeDef::Enum {
                    width,
                    signed,
                    variants,
                } = &tdef
                {
                    for (v, &bits) in variants {
                        self.known_consts.insert(
                            format!("{name}::{v}"),
                            SvConstVal::new(bits, *width, *signed),
                        );
                    }
                }
                typedefs.insert(tname, tdef);
            } else if self.is_kw("parameter") || self.is_kw("localparam") {
                let items = self.parse_param_decl(true)?;
                for (pname, expr, _) in items {
                    if let Ok(cv) = eval_const_expr_ieee1800(&expr, &self.known_consts) {
                        self.known_consts.insert(format!("{name}::{pname}"), cv);
                        self.known_consts.insert(pname.clone(), cv);
                    }
                    params.insert(pname, expr);
                }
            } else if self.is_kw("function") || self.is_kw("task") {
                let f = self.parse_function_or_task()?;
                functions.insert(f.name.clone(), f);
            } else {
                return Err(SvFrontendError::new(
                    "SV_PARSE_ERROR",
                    self.peek().loc.clone(),
                    format!(
                        "unexpected token {:?} inside package '{name}'",
                        self.peek().kind
                    ),
                ));
            }
        }
        self.expect_kw("endpackage")?;
        if self.eat(&SvTokKind::Colon) {
            let _ = self.expect_ident("endpackage label")?;
        }
        Ok(SvPackage {
            name,
            loc,
            params,
            typedefs,
            functions,
        })
    }

    fn parse_interface(&mut self) -> Result<SvInterface, SvFrontendError> {
        let loc = self.expect_kw("interface")?;
        let (name, _) = self.expect_ident("interface name")?;
        // Optional port list `(input logic clk)` on interface
        if self.eat(&SvTokKind::LParen) {
            let mut depth = 1usize;
            while !self.is_eof() && depth > 0 {
                match self.bump().kind {
                    SvTokKind::LParen => depth += 1,
                    SvTokKind::RParen => depth -= 1,
                    _ => {}
                }
            }
        }
        self.expect(&SvTokKind::Semi, "';' after interface header")?;
        self.known_interfaces.insert(name.clone());

        let mut signals = BTreeMap::new();
        let mut modports = BTreeMap::new();

        while !self.is_eof() && !self.is_kw("endinterface") {
            if self.eat_kw("modport") {
                let (mp_name, _) = self.expect_ident("modport name")?;
                self.expect(&SvTokKind::LParen, "'(' in modport")?;
                let mut directions = BTreeMap::new();
                let mut cur_dir = crate::rtl_ir::PortDir::Input;
                while !matches!(self.peek().kind, SvTokKind::RParen | SvTokKind::Eof) {
                    if self.eat_kw("input") {
                        cur_dir = crate::rtl_ir::PortDir::Input;
                    } else if self.eat_kw("output") {
                        cur_dir = crate::rtl_ir::PortDir::Output;
                    } else if self.eat_kw("inout") {
                        cur_dir = crate::rtl_ir::PortDir::Inout;
                    }
                    let (sig, _) = self.expect_ident("modport signal name")?;
                    directions.insert(sig, cur_dir);
                    if !self.eat(&SvTokKind::Comma) {
                        break;
                    }
                }
                self.expect(&SvTokKind::RParen, "')' closing modport")?;
                self.expect(&SvTokKind::Semi, "';' after modport")?;
                modports.insert(
                    mp_name.clone(),
                    SvModport {
                        name: mp_name,
                        directions,
                    },
                );
            } else {
                let (_, signed, dims) = self.parse_data_type_prefix()?;
                let width = if let Some(first) = dims.into_iter().next() {
                    self.eval_range_width(Some(first))?
                } else {
                    1
                };
                loop {
                    let (sig, _) = self.expect_ident("interface signal name")?;
                    signals.insert(sig, (width, signed));
                    if !self.eat(&SvTokKind::Comma) {
                        break;
                    }
                }
                self.expect(&SvTokKind::Semi, "';' after interface signal")?;
            }
        }
        self.expect_kw("endinterface")?;
        if self.eat(&SvTokKind::Colon) {
            let _ = self.expect_ident("endinterface label")?;
        }
        Ok(SvInterface {
            name,
            loc,
            signals,
            modports,
        })
    }

    fn parse_param_decl(
        &mut self,
        expect_semi: bool,
    ) -> Result<Vec<(String, SvExpr, bool)>, SvFrontendError> {
        let is_local = self.eat_kw("localparam");
        if !is_local {
            self.expect_kw("parameter")?;
        }
        // Optional type/range before parameter name (`parameter int W = 8`, `parameter [3:0] P = 4'd1`)
        if matches!(
            &self.peek().kind,
            SvTokKind::Ident(s) if matches!(s.as_str(), "int" | "integer" | "logic" | "bit" | "signed" | "unsigned")
        ) || matches!(self.peek().kind, SvTokKind::LBracket)
        {
            let _ = self.parse_data_type_prefix()?;
        } else if let SvTokKind::Ident(s) = &self.peek().kind {
            if self.known_types.contains(s) && matches!(self.peek_at(1).kind, SvTokKind::Ident(_)) {
                self.bump();
            }
        }
        let mut out = Vec::new();
        loop {
            let (name, _) = self.expect_ident("parameter name")?;
            self.expect(&SvTokKind::Assign, "'=' in parameter declaration")?;
            let expr = self.parse_expr()?;
            if let Ok(cv) = eval_const_expr_ieee1800(&expr, &self.known_consts) {
                self.known_consts.insert(name.clone(), cv);
            }
            out.push((name, expr, is_local));
            if expect_semi {
                if !self.eat(&SvTokKind::Comma) {
                    break;
                }
            } else {
                break;
            }
        }
        if expect_semi {
            self.expect(&SvTokKind::Semi, "';' after parameter declaration")?;
        }
        Ok(out)
    }

    fn parse_function_or_task(&mut self) -> Result<SvFunctionDecl, SvFrontendError> {
        let is_task = self.eat_kw("task");
        let loc = if is_task {
            self.peek().loc.clone()
        } else {
            self.expect_kw("function")?
        };
        let _ = self.eat_kw("automatic");
        let (return_width, return_signed) = if is_task || self.eat_kw("void") {
            (1, false)
        } else if matches!(self.peek().kind, SvTokKind::LBracket)
            || matches!(
                &self.peek().kind,
                SvTokKind::Ident(s) if matches!(s.as_str(), "logic" | "bit" | "reg" | "int" | "integer" | "signed" | "unsigned")
            )
            || matches!(&self.peek().kind, SvTokKind::Ident(s) if self.known_types.contains(s))
        {
            let (_, sgn, dims) = self.parse_data_type_prefix()?;
            let w = if let Some(first) = dims.into_iter().next() {
                self.eval_range_width(Some(first))?
            } else {
                1
            };
            (w, sgn)
        } else {
            (1, false)
        };
        let (name, _) = self.expect_ident("function/task name")?;
        let mut args = Vec::new();
        if self.eat(&SvTokKind::LParen) {
            let mut cur_dir = crate::rtl_ir::PortDir::Input;
            while !matches!(self.peek().kind, SvTokKind::RParen | SvTokKind::Eof) {
                if self.eat_kw("input") {
                    cur_dir = crate::rtl_ir::PortDir::Input;
                } else if self.eat_kw("output") {
                    cur_dir = crate::rtl_ir::PortDir::Output;
                } else if self.eat_kw("inout") {
                    cur_dir = crate::rtl_ir::PortDir::Inout;
                }
                let (_, sgn, dims) = self.parse_data_type_prefix()?;
                let w = if let Some(first) = dims.into_iter().next() {
                    self.eval_range_width(Some(first))?
                } else {
                    1
                };
                let (aname, _) = self.expect_ident("function argument name")?;
                args.push((aname, cur_dir, w, sgn));
                if !self.eat(&SvTokKind::Comma) {
                    break;
                }
            }
            self.expect(&SvTokKind::RParen, "')' closing function/task args")?;
        }
        self.expect(&SvTokKind::Semi, "';' after function/task header")?;
        let end_kw = if is_task { "endtask" } else { "endfunction" };
        let mut body = Vec::new();
        while !self.is_eof() && !self.is_kw(end_kw) {
            // Allow local variable declarations inside function/task before statements
            if matches!(
                &self.peek().kind,
                SvTokKind::Ident(s) if matches!(s.as_str(), "input" | "output" | "logic" | "reg" | "int" | "integer")
            ) {
                let is_in = self.eat_kw("input");
                let is_out = !is_in && self.eat_kw("output");
                let (_, sgn, dims) = self.parse_data_type_prefix()?;
                let w = if let Some(first) = dims.into_iter().next() {
                    self.eval_range_width(Some(first))?
                } else {
                    1
                };
                loop {
                    let (aname, _) = self.expect_ident("function local/arg name")?;
                    if is_in || is_out {
                        let d = if is_out {
                            crate::rtl_ir::PortDir::Output
                        } else {
                            crate::rtl_ir::PortDir::Input
                        };
                        args.push((aname, d, w, sgn));
                    }
                    if !self.eat(&SvTokKind::Comma) {
                        break;
                    }
                }
                self.expect(&SvTokKind::Semi, "';' after function var/arg decl")?;
            } else {
                let stmts = self.parse_stmt_or_block()?;
                body.extend(stmts);
            }
        }
        self.expect_kw(end_kw)?;
        if self.eat(&SvTokKind::Colon) {
            let _ = self.expect_ident("end label")?;
        }
        Ok(SvFunctionDecl {
            name,
            is_task,
            return_width,
            return_signed,
            args,
            body,
            loc,
        })
    }

    fn parse_module(&mut self) -> Result<SvModuleAst, SvFrontendError> {
        let loc = self.expect_kw("module")?;
        let (name, _) = self.expect_ident("module name")?;
        let mut params = Vec::new();
        let mut ports = Vec::new();

        // Optional inline package imports before #(params): `module foo import pkg::*; #(..)`
        let mut items = Vec::new();
        while self.is_kw("import") {
            items.extend(self.parse_import()?);
        }

        // Optional parameter list `#(...)`
        if self.eat(&SvTokKind::Hash) {
            self.expect(&SvTokKind::LParen, "'(' starting module parameter list")?;
            while !matches!(self.peek().kind, SvTokKind::RParen | SvTokKind::Eof) {
                if self.is_kw("parameter") || self.is_kw("localparam") {
                    let list = self.parse_param_decl(false)?;
                    for (pn, pe, _) in list {
                        params.push((pn, pe));
                    }
                } else {
                    let _ = self.parse_data_type_prefix()?;
                    let (pn, _) = self.expect_ident("parameter name")?;
                    self.expect(&SvTokKind::Assign, "'=' in parameter")?;
                    let pe = self.parse_expr()?;
                    if let Ok(cv) = eval_const_expr_ieee1800(&pe, &self.known_consts) {
                        self.known_consts.insert(pn.clone(), cv);
                    }
                    params.push((pn, pe));
                }
                if !self.eat(&SvTokKind::Comma) {
                    break;
                }
            }
            self.expect(&SvTokKind::RParen, "')' closing module parameter list")?;
        }

        // Optional port list `(...)`
        if self.eat(&SvTokKind::LParen) {
            let mut cur_dir: Option<crate::rtl_ir::PortDir> = None;
            let mut cur_signed = false;
            let mut cur_range: Option<(SvExpr, SvExpr)> = None;
            let mut cur_type: Option<String> = None;

            while !matches!(self.peek().kind, SvTokKind::RParen | SvTokKind::Eof) {
                let ploc = self.peek().loc.clone();
                // Interface modport port: `bus_if.master m_bus`
                if let SvTokKind::Ident(if_name) = &self.peek().kind {
                    if matches!(self.peek_at(1).kind, SvTokKind::Dot) {
                        let ifn = if_name.clone();
                        self.bump();
                        self.bump();
                        let (mp, _) = self.expect_ident("modport name")?;
                        let (pname, _) = self.expect_ident("interface port name")?;
                        ports.push(SvPortDecl {
                            name: pname,
                            dir: crate::rtl_ir::PortDir::Inout,
                            width_expr: None,
                            signed: false,
                            type_name: None,
                            interface_modport: Some((ifn, mp)),
                            loc: ploc,
                        });
                        if !self.eat(&SvTokKind::Comma) {
                            break;
                        }
                        continue;
                    }
                }

                let mut explicit_dir = false;
                if self.eat_kw("input") {
                    cur_dir = Some(crate::rtl_ir::PortDir::Input);
                    explicit_dir = true;
                } else if self.eat_kw("output") {
                    cur_dir = Some(crate::rtl_ir::PortDir::Output);
                    explicit_dir = true;
                } else if self.eat_kw("inout") {
                    cur_dir = Some(crate::rtl_ir::PortDir::Inout);
                    explicit_dir = true;
                }

                if explicit_dir {
                    let (tn, sgn, dims) = self.parse_data_type_prefix()?;
                    cur_type = tn;
                    cur_signed = sgn;
                    cur_range = dims.into_iter().next();
                }

                let (pname, _) = self.expect_ident("port name")?;
                ports.push(SvPortDecl {
                    name: pname,
                    dir: cur_dir.unwrap_or(crate::rtl_ir::PortDir::Internal),
                    width_expr: cur_range.clone(),
                    signed: cur_signed,
                    type_name: cur_type.clone(),
                    interface_modport: None,
                    loc: ploc,
                });
                if !self.eat(&SvTokKind::Comma) {
                    break;
                }
            }
            self.expect(&SvTokKind::RParen, "')' closing module port list")?;
        }
        self.expect(&SvTokKind::Semi, "';' after module header")?;

        while !self.is_eof() && !self.is_kw("endmodule") {
            let parsed = self.parse_module_item(&mut ports)?;
            items.extend(parsed);
        }
        self.expect_kw("endmodule")?;
        if self.eat(&SvTokKind::Colon) {
            let _ = self.expect_ident("endmodule label")?;
        }

        Ok(SvModuleAst {
            name,
            loc,
            params,
            ports,
            items,
        })
    }

    fn parse_import(&mut self) -> Result<Vec<SvModuleItem>, SvFrontendError> {
        let loc = self.expect_kw("import")?;
        let mut out = Vec::new();
        loop {
            let (pkg, _) = self.expect_ident("package name in import")?;
            self.expect(&SvTokKind::DoubleColon, "'::' in import")?;
            let symbol = if self.eat(&SvTokKind::Star) {
                None
            } else {
                let (sym, _) = self.expect_ident("symbol name in import")?;
                Some(sym)
            };
            out.push(SvModuleItem::Import {
                package: pkg,
                symbol,
                loc: loc.clone(),
            });
            if !self.eat(&SvTokKind::Comma) {
                break;
            }
        }
        self.expect(&SvTokKind::Semi, "';' after import")?;
        Ok(out)
    }

    fn parse_module_item(
        &mut self,
        ports: &mut [SvPortDecl],
    ) -> Result<Vec<SvModuleItem>, SvFrontendError> {
        self.guard_delay()?;
        if self.is_kw("initial") && self.strict_synthesis {
            return Err(SvFrontendError::new(
                "SV_NON_SYNTHESIZABLE",
                self.peek().loc.clone(),
                "`initial` procedural block is not synthesizable in strict synthesis mode",
            ));
        }
        if self.is_kw("import") {
            return self.parse_import();
        }
        if self.is_kw("typedef") {
            let (name, def, loc) = self.parse_typedef()?;
            return Ok(vec![SvModuleItem::TypeDef { name, def, loc }]);
        }
        if self.is_kw("parameter") || self.is_kw("localparam") {
            let loc = self.peek().loc.clone();
            let list = self.parse_param_decl(true)?;
            return Ok(list
                .into_iter()
                .map(|(name, expr, is_local)| SvModuleItem::Param {
                    name,
                    is_local,
                    expr,
                    loc: loc.clone(),
                })
                .collect());
        }
        if self.eat_kw("genvar") {
            loop {
                let _ = self.expect_ident("genvar name")?;
                if !self.eat(&SvTokKind::Comma) {
                    break;
                }
            }
            self.expect(&SvTokKind::Semi, "';' after genvar")?;
            return Ok(Vec::new());
        }
        if self.eat_kw("generate") {
            let mut items = Vec::new();
            while !self.is_eof() && !self.is_kw("endgenerate") {
                items.extend(self.parse_module_item(ports)?);
            }
            self.expect_kw("endgenerate")?;
            return Ok(items);
        }
        if self.is_kw("for") {
            return Ok(vec![self.parse_generate_for(ports)?]);
        }
        if self.is_kw("if") {
            return Ok(vec![self.parse_generate_if(ports)?]);
        }
        if self.is_kw("case") {
            return Ok(vec![self.parse_generate_case(ports)?]);
        }
        if self.is_kw("function") || self.is_kw("task") {
            return Ok(vec![SvModuleItem::Function(self.parse_function_or_task()?)]);
        }
        if self.eat_kw("assign") {
            self.guard_delay()?;
            let lhs = self.parse_lvalue()?;
            let loc = self.expect(&SvTokKind::Assign, "'=' in continuous assign")?;
            self.guard_delay()?;
            let rhs = self.parse_expr()?;
            self.expect(&SvTokKind::Semi, "';' after continuous assign")?;
            return Ok(vec![SvModuleItem::ContinuousAssign { lhs, rhs, loc }]);
        }
        if self.is_kw("always_ff")
            || self.is_kw("always_comb")
            || self.is_kw("always_latch")
            || self.is_kw("always")
        {
            return Ok(vec![SvModuleItem::Process(self.parse_process()?)]);
        }
        // Non-ANSI port declarations inside module body (`input [7:0] a;`, `output reg y;`)
        if self.is_kw("input") || self.is_kw("output") || self.is_kw("inout") {
            let dir = if self.eat_kw("input") {
                crate::rtl_ir::PortDir::Input
            } else if self.eat_kw("output") {
                crate::rtl_ir::PortDir::Output
            } else {
                self.expect_kw("inout")?;
                crate::rtl_ir::PortDir::Inout
            };
            let (tn, sgn, dims) = self.parse_data_type_prefix()?;
            let range = dims.into_iter().next();
            loop {
                let (pname, ploc) = self.expect_ident("port name")?;
                if let Some(existing) = ports.iter_mut().find(|p| p.name == pname) {
                    existing.dir = dir;
                    existing.signed = sgn;
                    existing.width_expr = range.clone();
                    existing.type_name = tn.clone();
                } else {
                    return Err(SvFrontendError::new(
                        "SV_UNKNOWN_PORT",
                        ploc,
                        format!("port '{pname}' not declared in module header"),
                    ));
                }
                if !self.eat(&SvTokKind::Comma) {
                    break;
                }
            }
            self.expect(&SvTokKind::Semi, "';' after port declaration")?;
            return Ok(Vec::new());
        }
        // Net / variable / typed declaration (`wire`, `reg`, `logic`, `int`, `integer`, `typedef_name`)
        if matches!(
            &self.peek().kind,
            SvTokKind::Ident(s) if matches!(s.as_str(), "wire" | "reg" | "logic" | "bit" | "int" | "integer" | "byte")
        ) || matches!(&self.peek().kind, SvTokKind::Ident(s) if self.known_types.contains(s))
            || matches!(self.peek_at(1).kind, SvTokKind::DoubleColon)
        {
            let loc = self.peek().loc.clone();
            let is_reg = self.is_kw("reg") || self.is_kw("logic");
            let (type_name, signed, packed_dims) = self.parse_data_type_prefix()?;
            let mut out = Vec::new();
            loop {
                let (vname, vloc) = self.expect_ident("net/variable name")?;
                let unpacked_depth = self.parse_range_opt()?;
                let init_rhs = if self.eat(&SvTokKind::Assign) {
                    Some(self.parse_expr()?)
                } else {
                    None
                };
                out.push(SvModuleItem::Net(SvNetDecl {
                    name: vname.clone(),
                    is_reg,
                    signed,
                    packed_dims: packed_dims.clone(),
                    unpacked_depth,
                    type_name: type_name.clone(),
                    loc: vloc.clone(),
                }));
                if let Some(rhs) = init_rhs {
                    out.push(SvModuleItem::ContinuousAssign {
                        lhs: SvExpr::Ident {
                            name: vname,
                            loc: vloc,
                        },
                        rhs,
                        loc: loc.clone(),
                    });
                }
                if !self.eat(&SvTokKind::Comma) {
                    break;
                }
            }
            self.expect(&SvTokKind::Semi, "';' after net declaration")?;
            return Ok(out);
        }

        // Hierarchical module or interface instantiation: `mod_name #(...) inst (...);`
        if let SvTokKind::Ident(_) = &self.peek().kind {
            return Ok(vec![SvModuleItem::Instance(self.parse_instantiation()?)]);
        }

        Err(SvFrontendError::new(
            "SV_PARSE_ERROR",
            self.peek().loc.clone(),
            format!("unexpected token {:?} in module body", self.peek().kind),
        ))
    }

    fn parse_generate_block_items(
        &mut self,
        ports: &mut [SvPortDecl],
    ) -> Result<(Option<String>, Vec<SvModuleItem>), SvFrontendError> {
        if self.eat_kw("begin") {
            let label = if self.eat(&SvTokKind::Colon) {
                Some(self.expect_ident("generate block label")?.0)
            } else {
                None
            };
            let mut items = Vec::new();
            while !self.is_eof() && !self.is_kw("end") {
                items.extend(self.parse_module_item(ports)?);
            }
            self.expect_kw("end")?;
            Ok((label, items))
        } else {
            let items = self.parse_module_item(ports)?;
            Ok((None, items))
        }
    }

    fn parse_generate_for(
        &mut self,
        ports: &mut [SvPortDecl],
    ) -> Result<SvModuleItem, SvFrontendError> {
        let loc = self.expect_kw("for")?;
        self.expect(&SvTokKind::LParen, "'(' in generate for")?;
        let _ = self.eat_kw("genvar");
        let _ = self.eat_kw("int");
        let _ = self.eat_kw("integer");
        let (var, _) = self.expect_ident("generate loop variable")?;
        self.expect(&SvTokKind::Assign, "'=' in generate for init")?;
        let init = self.parse_expr()?;
        self.expect(&SvTokKind::Semi, "';' after generate for init")?;
        let cond = self.parse_expr()?;
        self.expect(&SvTokKind::Semi, "';' after generate for condition")?;
        let step = self.parse_for_step(&var)?;
        self.expect(&SvTokKind::RParen, "')' closing generate for")?;
        let (label, items) = self.parse_generate_block_items(ports)?;
        Ok(SvModuleItem::GenerateFor {
            var,
            init,
            cond,
            step,
            label,
            items,
            loc,
        })
    }

    fn parse_generate_if(
        &mut self,
        ports: &mut [SvPortDecl],
    ) -> Result<SvModuleItem, SvFrontendError> {
        let loc = self.expect_kw("if")?;
        self.expect(&SvTokKind::LParen, "'(' in generate if")?;
        let cond = self.parse_expr()?;
        self.expect(&SvTokKind::RParen, "')' closing generate if")?;
        let (_, then_items) = self.parse_generate_block_items(ports)?;
        let else_items = if self.eat_kw("else") {
            self.parse_generate_block_items(ports)?.1
        } else {
            Vec::new()
        };
        Ok(SvModuleItem::GenerateIf {
            cond,
            then_items,
            else_items,
            loc,
        })
    }

    fn parse_generate_case(
        &mut self,
        ports: &mut [SvPortDecl],
    ) -> Result<SvModuleItem, SvFrontendError> {
        let loc = self.expect_kw("case")?;
        self.expect(&SvTokKind::LParen, "'(' in generate case")?;
        let expr = self.parse_expr()?;
        self.expect(&SvTokKind::RParen, "')' closing generate case")?;
        let mut arms = Vec::new();
        let mut default = Vec::new();
        while !self.is_eof() && !self.is_kw("endcase") {
            if self.eat_kw("default") {
                let _ = self.eat(&SvTokKind::Colon);
                default = self.parse_generate_block_items(ports)?.1;
            } else {
                let mut labels = Vec::new();
                loop {
                    labels.push(self.parse_expr()?);
                    if !self.eat(&SvTokKind::Comma) {
                        break;
                    }
                }
                self.expect(&SvTokKind::Colon, "':' in generate case arm")?;
                let (_, items) = self.parse_generate_block_items(ports)?;
                arms.push((labels, items));
            }
        }
        self.expect_kw("endcase")?;
        Ok(SvModuleItem::GenerateCase {
            expr,
            arms,
            default,
            loc,
        })
    }

    fn parse_instantiation(&mut self) -> Result<SvInstanceDecl, SvFrontendError> {
        let (module_name, loc) = self.expect_ident("module name in instantiation")?;
        let mut param_overrides = Vec::new();
        if self.eat(&SvTokKind::Hash) {
            self.expect(&SvTokKind::LParen, "'(' in parameter override")?;
            while !matches!(self.peek().kind, SvTokKind::RParen | SvTokKind::Eof) {
                if self.eat(&SvTokKind::Dot) {
                    let (pname, _) = self.expect_ident("parameter override name")?;
                    self.expect(&SvTokKind::LParen, "'(' in named param override")?;
                    let expr = self.parse_expr()?;
                    self.expect(&SvTokKind::RParen, "')' closing named param override")?;
                    param_overrides.push((Some(pname), expr));
                } else {
                    let expr = self.parse_expr()?;
                    param_overrides.push((None, expr));
                }
                if !self.eat(&SvTokKind::Comma) {
                    break;
                }
            }
            self.expect(&SvTokKind::RParen, "')' closing parameter overrides")?;
        }
        let (instance_name, _) = self.expect_ident("instance name")?;
        let mut port_conns = Vec::new();
        if self.eat(&SvTokKind::LParen) {
            while !matches!(self.peek().kind, SvTokKind::RParen | SvTokKind::Eof) {
                if self.eat(&SvTokKind::Dot) {
                    let (pname, ploc) = self.expect_ident("port connection name")?;
                    if self.eat(&SvTokKind::LParen) {
                        if self.eat(&SvTokKind::RParen) {
                            // Unconnected `.port()`
                        } else {
                            let expr = self.parse_expr()?;
                            self.expect(&SvTokKind::RParen, "')' closing port connection")?;
                            port_conns.push((Some(pname), expr));
                        }
                    } else {
                        // SystemVerilog implicit `.name` connection
                        port_conns.push((
                            Some(pname.clone()),
                            SvExpr::Ident {
                                name: pname,
                                loc: ploc,
                            },
                        ));
                    }
                } else {
                    let expr = self.parse_expr()?;
                    port_conns.push((None, expr));
                }
                if !self.eat(&SvTokKind::Comma) {
                    break;
                }
            }
            self.expect(&SvTokKind::RParen, "')' closing port connections")?;
        }
        self.expect(&SvTokKind::Semi, "';' after instantiation")?;
        Ok(SvInstanceDecl {
            module_name,
            instance_name,
            param_overrides,
            port_conns,
            loc,
        })
    }

    fn parse_process(&mut self) -> Result<SvProcessBlock, SvFrontendError> {
        let loc = self.peek().loc.clone();
        let kind = if self.eat_kw("always_ff") {
            SvProcessKind::AlwaysFf
        } else if self.eat_kw("always_comb") {
            SvProcessKind::AlwaysComb
        } else if self.eat_kw("always_latch") {
            SvProcessKind::AlwaysLatch
        } else {
            self.expect_kw("always")?;
            SvProcessKind::AlwaysLegacy
        };

        let mut sensitivity = Vec::new();
        if self.eat(&SvTokKind::At) {
            if self.eat(&SvTokKind::Star) {
                // `always @*` -> combinational
            } else {
                self.expect(&SvTokKind::LParen, "'(' in sensitivity list")?;
                if !self.eat(&SvTokKind::Star) {
                    while !matches!(self.peek().kind, SvTokKind::RParen | SvTokKind::Eof) {
                        let is_pos = self.eat_kw("posedge");
                        let is_neg = !is_pos && self.eat_kw("negedge");
                        let (sig, _) = self.expect_ident("sensitivity signal")?;
                        sensitivity.push((is_pos, is_neg, sig));
                        if !(self.eat_kw("or") || self.eat(&SvTokKind::Comma)) {
                            break;
                        }
                    }
                }
                self.expect(&SvTokKind::RParen, "')' closing sensitivity list")?;
            }
        }
        let body = self.parse_stmt_or_block()?;
        Ok(SvProcessBlock {
            kind,
            sensitivity,
            body,
            loc,
        })
    }

    fn parse_stmt_or_block(&mut self) -> Result<Vec<SvStmt>, SvFrontendError> {
        self.guard_delay()?;
        if self.is_kw("fork") && self.strict_synthesis {
            return Err(SvFrontendError::new(
                "SV_NON_SYNTHESIZABLE",
                self.peek().loc.clone(),
                "`fork`/`join` parallel blocks are not synthesizable in strict synthesis mode",
            ));
        }
        if self.eat_kw("begin") {
            if self.eat(&SvTokKind::Colon) {
                let _ = self.expect_ident("begin block label")?;
            }
            let mut stmts = Vec::new();
            while !self.is_eof() && !self.is_kw("end") {
                stmts.extend(self.parse_stmt_or_block()?);
            }
            self.expect_kw("end")?;
            Ok(stmts)
        } else if self.eat(&SvTokKind::Semi) {
            Ok(Vec::new())
        } else {
            Ok(vec![self.parse_stmt()?])
        }
    }

    fn parse_stmt(&mut self) -> Result<SvStmt, SvFrontendError> {
        self.guard_delay()?;
        let loc = self.peek().loc.clone();

        if self.is_kw("fork") && self.strict_synthesis {
            return Err(SvFrontendError::new(
                "SV_NON_SYNTHESIZABLE",
                loc,
                "`fork`/`join` is not synthesizable in strict synthesis mode",
            ));
        }

        if self.eat_kw("if") {
            self.expect(&SvTokKind::LParen, "'(' in if condition")?;
            let cond = self.parse_expr()?;
            self.expect(&SvTokKind::RParen, "')' closing if condition")?;
            let then_body = self.parse_stmt_or_block()?;
            let else_body = if self.eat_kw("else") {
                self.parse_stmt_or_block()?
            } else {
                Vec::new()
            };
            return Ok(SvStmt::If {
                cond,
                then_body,
                else_body,
                loc,
            });
        }

        let qualifier = if self.eat_kw("unique") || self.eat_kw("unique0") {
            SvCaseQualifier::Unique
        } else if self.eat_kw("priority") {
            SvCaseQualifier::Priority
        } else {
            SvCaseQualifier::None
        };

        if self.is_kw("case") || self.is_kw("casez") || self.is_kw("casex") {
            let flavor = if self.eat_kw("casez") {
                SvCaseFlavor::Casez
            } else if self.eat_kw("casex") {
                SvCaseFlavor::Casex
            } else {
                self.expect_kw("case")?;
                SvCaseFlavor::Case
            };
            self.expect(&SvTokKind::LParen, "'(' in case header")?;
            let expr = self.parse_expr()?;
            self.expect(&SvTokKind::RParen, "')' closing case header")?;
            let mut arms = Vec::new();
            let mut default = None;
            while !self.is_eof() && !self.is_kw("endcase") {
                if self.eat_kw("default") {
                    let _ = self.eat(&SvTokKind::Colon);
                    default = Some(self.parse_stmt_or_block()?);
                } else {
                    let mut labels = Vec::new();
                    loop {
                        labels.push(self.parse_expr()?);
                        if !self.eat(&SvTokKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&SvTokKind::Colon, "':' in case arm")?;
                    let body = self.parse_stmt_or_block()?;
                    arms.push((labels, body));
                }
            }
            self.expect_kw("endcase")?;
            return Ok(SvStmt::Case {
                flavor,
                qualifier,
                expr,
                arms,
                default,
                loc,
            });
        }

        if self.eat_kw("for") {
            self.expect(&SvTokKind::LParen, "'(' in for loop")?;
            let _ = self.eat_kw("int");
            let _ = self.eat_kw("integer");
            let (init_var, _) = self.expect_ident("for loop variable")?;
            self.expect(&SvTokKind::Assign, "'=' in for init")?;
            let init_expr = self.parse_expr()?;
            self.expect(&SvTokKind::Semi, "';' after for init")?;
            let cond = self.parse_expr()?;
            self.expect(&SvTokKind::Semi, "';' after for cond")?;
            let step_expr = self.parse_for_step(&init_var)?;
            self.expect(&SvTokKind::RParen, "')' closing for header")?;
            let body = self.parse_stmt_or_block()?;
            return Ok(SvStmt::For {
                init_var,
                init_expr,
                cond,
                step_expr,
                body,
                loc,
            });
        }

        if self.eat_kw("return") {
            let expr = self.parse_expr()?;
            self.expect(&SvTokKind::Semi, "';' after return")?;
            return Ok(SvStmt::Return { expr, loc });
        }

        // Blocking `=` or non-blocking `<=` assignment (strict lvalue avoids `<=` relational ambiguity)
        let lhs = self.parse_lvalue()?;
        let nonblocking = if self.eat(&SvTokKind::NonBlock) {
            true
        } else if self.eat(&SvTokKind::Assign) {
            false
        } else {
            return Err(SvFrontendError::new(
                "SV_PARSE_ERROR",
                self.peek().loc.clone(),
                format!(
                    "expected '=' or '<=' in assignment, found {:?}",
                    self.peek().kind
                ),
            ));
        };
        self.guard_delay()?;
        let rhs = self.parse_expr()?;
        self.expect(&SvTokKind::Semi, "';' after assignment")?;
        Ok(SvStmt::Assign {
            lhs,
            rhs,
            nonblocking,
            loc,
        })
    }

    fn parse_for_step(&mut self, var: &str) -> Result<SvExpr, SvFrontendError> {
        let (v, vloc) = self.expect_ident("loop step variable")?;
        let var_expr = SvExpr::Ident {
            name: if v.is_empty() { var.to_string() } else { v },
            loc: vloc.clone(),
        };
        let one = SvExpr::Literal {
            lit: SvLiteral {
                value: 1,
                width: None,
                signed: true,
                dont_care_mask: 0,
            },
            loc: vloc.clone(),
        };
        if self.eat(&SvTokKind::PlusPlus) {
            Ok(SvExpr::Binary {
                op: SvBinaryOp::Add,
                lhs: Box::new(var_expr),
                rhs: Box::new(one),
                loc: vloc,
            })
        } else if self.eat(&SvTokKind::MinusMinus) {
            Ok(SvExpr::Binary {
                op: SvBinaryOp::Sub,
                lhs: Box::new(var_expr),
                rhs: Box::new(one),
                loc: vloc,
            })
        } else if self.eat(&SvTokKind::PlusAssign) {
            let rhs = self.parse_expr()?;
            Ok(SvExpr::Binary {
                op: SvBinaryOp::Add,
                lhs: Box::new(var_expr),
                rhs: Box::new(rhs),
                loc: vloc,
            })
        } else if self.eat(&SvTokKind::MinusAssign) {
            let rhs = self.parse_expr()?;
            Ok(SvExpr::Binary {
                op: SvBinaryOp::Sub,
                lhs: Box::new(var_expr),
                rhs: Box::new(rhs),
                loc: vloc,
            })
        } else {
            self.expect(&SvTokKind::Assign, "'=' in loop step")?;
            self.parse_expr()
        }
    }

    // ---- Expression Precedence Climbing (IEEE 1800 Table 11-2) ----

    fn parse_expr(&mut self) -> Result<SvExpr, SvFrontendError> {
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> Result<SvExpr, SvFrontendError> {
        let cond = self.parse_log_or()?;
        if self.eat(&SvTokKind::Question) {
            let loc = cond.loc().clone();
            let then_expr = self.parse_expr()?;
            self.expect(&SvTokKind::Colon, "':' in ternary expression")?;
            let else_expr = self.parse_ternary()?;
            Ok(SvExpr::Ternary {
                cond: Box::new(cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
                loc,
            })
        } else {
            Ok(cond)
        }
    }

    fn parse_log_or(&mut self) -> Result<SvExpr, SvFrontendError> {
        let mut lhs = self.parse_log_and()?;
        while self.eat(&SvTokKind::LogOr) {
            let loc = lhs.loc().clone();
            let rhs = self.parse_log_and()?;
            lhs = SvExpr::Binary {
                op: SvBinaryOp::LogOr,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                loc,
            };
        }
        Ok(lhs)
    }

    fn parse_log_and(&mut self) -> Result<SvExpr, SvFrontendError> {
        let mut lhs = self.parse_bit_or()?;
        while self.eat(&SvTokKind::LogAnd) {
            let loc = lhs.loc().clone();
            let rhs = self.parse_bit_or()?;
            lhs = SvExpr::Binary {
                op: SvBinaryOp::LogAnd,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                loc,
            };
        }
        Ok(lhs)
    }

    fn parse_bit_or(&mut self) -> Result<SvExpr, SvFrontendError> {
        let mut lhs = self.parse_bit_xor()?;
        while self.eat(&SvTokKind::Pipe) {
            let loc = lhs.loc().clone();
            let rhs = self.parse_bit_xor()?;
            lhs = SvExpr::Binary {
                op: SvBinaryOp::BitOr,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                loc,
            };
        }
        Ok(lhs)
    }

    fn parse_bit_xor(&mut self) -> Result<SvExpr, SvFrontendError> {
        let mut lhs = self.parse_bit_and()?;
        while self.eat(&SvTokKind::Caret) {
            let loc = lhs.loc().clone();
            let rhs = self.parse_bit_and()?;
            lhs = SvExpr::Binary {
                op: SvBinaryOp::BitXor,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                loc,
            };
        }
        Ok(lhs)
    }

    fn parse_bit_and(&mut self) -> Result<SvExpr, SvFrontendError> {
        let mut lhs = self.parse_eq()?;
        while self.eat(&SvTokKind::Amp) {
            let loc = lhs.loc().clone();
            let rhs = self.parse_eq()?;
            lhs = SvExpr::Binary {
                op: SvBinaryOp::BitAnd,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                loc,
            };
        }
        Ok(lhs)
    }

    fn parse_eq(&mut self) -> Result<SvExpr, SvFrontendError> {
        let mut lhs = self.parse_rel()?;
        loop {
            let op = if self.eat(&SvTokKind::Eq) || self.eat(&SvTokKind::CaseEq) {
                SvBinaryOp::Eq
            } else if self.eat(&SvTokKind::Neq) || self.eat(&SvTokKind::CaseNeq) {
                SvBinaryOp::Neq
            } else {
                break;
            };
            let loc = lhs.loc().clone();
            let rhs = self.parse_rel()?;
            lhs = SvExpr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                loc,
            };
        }
        Ok(lhs)
    }

    fn parse_rel(&mut self) -> Result<SvExpr, SvFrontendError> {
        let mut lhs = self.parse_shift()?;
        loop {
            let op = if self.eat(&SvTokKind::Lt) {
                SvBinaryOp::Lt
            } else if self.eat(&SvTokKind::NonBlock) {
                // `<=` inside expression context is relational less-or-equal
                SvBinaryOp::Le
            } else if self.eat(&SvTokKind::Gt) {
                SvBinaryOp::Gt
            } else if self.eat(&SvTokKind::Ge) {
                SvBinaryOp::Ge
            } else {
                break;
            };
            let loc = lhs.loc().clone();
            let rhs = self.parse_shift()?;
            lhs = SvExpr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                loc,
            };
        }
        Ok(lhs)
    }

    fn parse_shift(&mut self) -> Result<SvExpr, SvFrontendError> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = if self.eat(&SvTokKind::Shl) {
                SvBinaryOp::Shl
            } else if self.eat(&SvTokKind::Shr) {
                SvBinaryOp::Shr
            } else if self.eat(&SvTokKind::AShl) {
                SvBinaryOp::AShl
            } else if self.eat(&SvTokKind::AShr) {
                SvBinaryOp::AShr
            } else {
                break;
            };
            let loc = lhs.loc().clone();
            let rhs = self.parse_add()?;
            lhs = SvExpr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                loc,
            };
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> Result<SvExpr, SvFrontendError> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = if self.eat(&SvTokKind::Plus) {
                SvBinaryOp::Add
            } else if self.eat(&SvTokKind::Minus) {
                SvBinaryOp::Sub
            } else {
                break;
            };
            let loc = lhs.loc().clone();
            let rhs = self.parse_mul()?;
            lhs = SvExpr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                loc,
            };
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<SvExpr, SvFrontendError> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = if self.eat(&SvTokKind::Star) {
                SvBinaryOp::Mul
            } else if self.eat(&SvTokKind::Slash) {
                SvBinaryOp::Div
            } else if self.eat(&SvTokKind::Percent) {
                SvBinaryOp::Rem
            } else {
                break;
            };
            let loc = lhs.loc().clone();
            let rhs = self.parse_unary()?;
            lhs = SvExpr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                loc,
            };
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<SvExpr, SvFrontendError> {
        let loc = self.peek().loc.clone();
        let op_opt = match self.peek().kind {
            SvTokKind::Plus => Some(SvUnaryOp::Plus),
            SvTokKind::Minus => Some(SvUnaryOp::Neg),
            SvTokKind::Tilde => Some(SvUnaryOp::BitNot),
            SvTokKind::Bang => Some(SvUnaryOp::LogNot),
            SvTokKind::Amp => Some(SvUnaryOp::RedAnd),
            SvTokKind::Pipe => Some(SvUnaryOp::RedOr),
            SvTokKind::Caret => Some(SvUnaryOp::RedXor),
            _ => None,
        };
        if let Some(op) = op_opt {
            self.bump();
            let expr = self.parse_unary()?;
            return Ok(SvExpr::Unary {
                op,
                expr: Box::new(expr),
                loc,
            });
        }
        self.parse_postfix()
    }

    fn parse_lvalue(&mut self) -> Result<SvExpr, SvFrontendError> {
        let tok = self.peek().clone();
        if self.eat(&SvTokKind::LBrace) {
            let mut parts = Vec::new();
            loop {
                parts.push(self.parse_lvalue()?);
                if !self.eat(&SvTokKind::Comma) {
                    break;
                }
            }
            self.expect(&SvTokKind::RBrace, "'}' closing lvalue concatenation")?;
            return Ok(SvExpr::Concat {
                parts,
                loc: tok.loc,
            });
        }
        let (name, loc) = self.expect_ident("assignment target identifier")?;
        let base = SvExpr::Ident { name, loc };
        self.parse_postfix_tail(base)
    }

    fn parse_postfix(&mut self) -> Result<SvExpr, SvFrontendError> {
        let expr = self.parse_primary()?;
        self.parse_postfix_tail(expr)
    }

    fn parse_postfix_tail(&mut self, mut expr: SvExpr) -> Result<SvExpr, SvFrontendError> {
        loop {
            if self.eat(&SvTokKind::LBracket) {
                let loc = expr.loc().clone();
                let first = self.parse_expr()?;
                if self.eat(&SvTokKind::Colon) {
                    let lsb = self.parse_expr()?;
                    self.expect(&SvTokKind::RBracket, "']' closing slice")?;
                    expr = SvExpr::Slice {
                        target: Box::new(expr),
                        msb: Box::new(first),
                        lsb: Box::new(lsb),
                        loc,
                    };
                } else if self.eat(&SvTokKind::PlusColon) {
                    // Indexed part-select `[base +: width]` -> `[base + width - 1 : base]`
                    let width = self.parse_expr()?;
                    self.expect(&SvTokKind::RBracket, "']' closing '+:' slice")?;
                    let one = SvExpr::Literal {
                        lit: SvLiteral {
                            value: 1,
                            width: None,
                            signed: true,
                            dont_care_mask: 0,
                        },
                        loc: loc.clone(),
                    };
                    let msb = SvExpr::Binary {
                        op: SvBinaryOp::Sub,
                        lhs: Box::new(SvExpr::Binary {
                            op: SvBinaryOp::Add,
                            lhs: Box::new(first.clone()),
                            rhs: Box::new(width),
                            loc: loc.clone(),
                        }),
                        rhs: Box::new(one),
                        loc: loc.clone(),
                    };
                    expr = SvExpr::Slice {
                        target: Box::new(expr),
                        msb: Box::new(msb),
                        lsb: Box::new(first),
                        loc,
                    };
                } else if self.eat(&SvTokKind::MinusColon) {
                    // Indexed part-select `[base -: width]` -> `[base : base - width + 1]`
                    let width = self.parse_expr()?;
                    self.expect(&SvTokKind::RBracket, "']' closing '-:' slice")?;
                    let one = SvExpr::Literal {
                        lit: SvLiteral {
                            value: 1,
                            width: None,
                            signed: true,
                            dont_care_mask: 0,
                        },
                        loc: loc.clone(),
                    };
                    let lsb = SvExpr::Binary {
                        op: SvBinaryOp::Add,
                        lhs: Box::new(SvExpr::Binary {
                            op: SvBinaryOp::Sub,
                            lhs: Box::new(first.clone()),
                            rhs: Box::new(width),
                            loc: loc.clone(),
                        }),
                        rhs: Box::new(one),
                        loc: loc.clone(),
                    };
                    expr = SvExpr::Slice {
                        target: Box::new(expr),
                        msb: Box::new(first),
                        lsb: Box::new(lsb),
                        loc,
                    };
                } else {
                    self.expect(&SvTokKind::RBracket, "']' closing index")?;
                    expr = SvExpr::Index {
                        target: Box::new(expr),
                        index: Box::new(first),
                        loc,
                    };
                }
            } else if self.eat(&SvTokKind::Dot) {
                let (field, floc) = self.expect_ident("struct/interface member name")?;
                let base = match expr {
                    SvExpr::Ident { name, .. } => name,
                    SvExpr::Member { base, field: f, .. } => format!("{base}.{f}"),
                    other => {
                        return Err(SvFrontendError::new(
                            "SV_PARSE_ERROR",
                            floc,
                            format!("unsupported member-access target {other:?}"),
                        ))
                    }
                };
                expr = SvExpr::Member {
                    base,
                    field,
                    is_pkg_scope: false,
                    loc: floc,
                };
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<SvExpr, SvFrontendError> {
        let tok = self.peek().clone();
        match tok.kind {
            SvTokKind::Number(lit) => {
                self.bump();
                Ok(SvExpr::Literal { lit, loc: tok.loc })
            }
            SvTokKind::LParen => {
                self.bump();
                let inner = self.parse_expr()?;
                self.expect(&SvTokKind::RParen, "')' closing grouped expression")?;
                Ok(inner)
            }
            SvTokKind::LBrace => {
                self.bump();
                let first = self.parse_expr()?;
                if self.eat(&SvTokKind::LBrace) {
                    // Replication `{N{a, b}}`
                    let mut parts = Vec::new();
                    loop {
                        parts.push(self.parse_expr()?);
                        if !self.eat(&SvTokKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&SvTokKind::RBrace, "'}' closing replication inner list")?;
                    self.expect(&SvTokKind::RBrace, "'}' closing replication")?;
                    Ok(SvExpr::Replicate {
                        count: Box::new(first),
                        parts,
                        loc: tok.loc,
                    })
                } else {
                    let mut parts = vec![first];
                    while self.eat(&SvTokKind::Comma) {
                        parts.push(self.parse_expr()?);
                    }
                    self.expect(&SvTokKind::RBrace, "'}' closing concatenation")?;
                    Ok(SvExpr::Concat {
                        parts,
                        loc: tok.loc,
                    })
                }
            }
            SvTokKind::Ident(name) => {
                self.bump();
                // SystemVerilog static cast `type'(expr)` or `signed'(expr)` / `unsigned'(expr)`
                if self.eat(&SvTokKind::Tick) && self.eat(&SvTokKind::LParen) {
                    let inner = self.parse_expr()?;
                    self.expect(&SvTokKind::RParen, "')' closing cast")?;
                    return match name.as_str() {
                        "signed" => Ok(SvExpr::Unary {
                            op: SvUnaryOp::SignedCast,
                            expr: Box::new(inner),
                            loc: tok.loc,
                        }),
                        "unsigned" => Ok(SvExpr::Unary {
                            op: SvUnaryOp::UnsignedCast,
                            expr: Box::new(inner),
                            loc: tok.loc,
                        }),
                        _ => Ok(inner),
                    };
                }
                if self.eat(&SvTokKind::DoubleColon) {
                    let (field, floc) = self.expect_ident("package member name")?;
                    if self.eat(&SvTokKind::LParen) {
                        let mut args = Vec::new();
                        while !matches!(self.peek().kind, SvTokKind::RParen | SvTokKind::Eof) {
                            args.push(self.parse_expr()?);
                            if !self.eat(&SvTokKind::Comma) {
                                break;
                            }
                        }
                        self.expect(&SvTokKind::RParen, "')' closing package function call")?;
                        return Ok(SvExpr::Call {
                            name: format!("{name}::{field}"),
                            args,
                            loc: floc,
                        });
                    }
                    return Ok(SvExpr::Member {
                        base: name,
                        field,
                        is_pkg_scope: true,
                        loc: floc,
                    });
                }
                if self.eat(&SvTokKind::LParen) {
                    let mut args = Vec::new();
                    while !matches!(self.peek().kind, SvTokKind::RParen | SvTokKind::Eof) {
                        args.push(self.parse_expr()?);
                        if !self.eat(&SvTokKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&SvTokKind::RParen, "')' closing call arguments")?;
                    return Ok(SvExpr::Call {
                        name,
                        args,
                        loc: tok.loc,
                    });
                }
                Ok(SvExpr::Ident { name, loc: tok.loc })
            }
            other => Err(SvFrontendError::new(
                "SV_PARSE_ERROR",
                tok.loc,
                format!("unexpected token {other:?} in expression"),
            )),
        }
    }

    fn parse_design(&mut self) -> Result<SvDesignAst, SvFrontendError> {
        let mut design = SvDesignAst::default();
        while !self.is_eof() {
            if self.is_kw("package") {
                let pkg = self.parse_package()?;
                design.packages.insert(pkg.name.clone(), pkg);
            } else if self.is_kw("interface") {
                let intf = self.parse_interface()?;
                design.interfaces.insert(intf.name.clone(), intf);
            } else if self.is_kw("module") {
                let m = self.parse_module()?;
                design.modules.insert(m.name.clone(), m);
            } else if self.is_kw("typedef") {
                let (name, def, _) = self.parse_typedef()?;
                design.global_typedefs.insert(name, def);
            } else if self.eat(&SvTokKind::Semi) {
                continue;
            } else {
                return Err(SvFrontendError::new(
                    "SV_PARSE_ERROR",
                    self.peek().loc.clone(),
                    format!("unexpected top-level token {:?}", self.peek().kind),
                ));
            }
        }
        Ok(design)
    }
}

/// Parse tokenized IEEE 1364-2005 / IEEE 1800 SystemVerilog into a deterministic `SvDesignAst`.
pub fn parse_sv_design(
    tokens: &[SvToken],
    strict_synthesis: bool,
) -> Result<SvDesignAst, SvFrontendError> {
    let mut parser = SvParser::new(tokens, strict_synthesis);
    parser.parse_design()
}

/// Preprocess, lex, and parse a multi-file `SvProject` into an `SvDesignAst`.
pub fn parse_sv_project(project: &SvProject) -> Result<SvDesignAst, SvFrontendError> {
    let pre = preprocess_sv_project(project)?;
    let toks = tokenize_sv(&pre)?;
    let mut ast = parse_sv_design(&toks, project.strict_synthesis)?;
    ast.timescale = pre.timescale;
    Ok(ast)
}

// ============================================================================
// 6. Parameter / Generate Elaborator, Latch & Multi-Driver Analyzer & RtlModule Lowering
// ============================================================================

use crate::rtl_ir::{
    extract_fsms, infer_registers_and_memories, BinaryOp, PortDir, RtlCompileReport, RtlExpr,
    RtlModule, RtlProcess, RtlStmt, RtlWire, Sensitivity, UnaryOp,
};

const MAX_GENERATE_ITERS: usize = 1024;
const MAX_INST_DEPTH: usize = 32;

/// Elaborated SystemVerilog design lowered to `RtlModule` with full diagnostics & provenance.
#[derive(Debug, Clone, PartialEq)]
pub struct SvElaboratedDesign {
    pub top_module: String,
    pub rtl_module: RtlModule,
    pub compile_report: RtlCompileReport,
    pub opt_report: crate::rtl_opt::RtlOptPipelineReport,
    pub timescale: Option<TimescaleSpec>,
    pub diagnostics: Vec<SvDiagnostic>,
    pub elaborated_instances: Vec<String>,
}

struct ElabScope {
    prefix: String,
    consts: BTreeMap<String, SvConstVal>,
    typedefs: BTreeMap<String, SvTypeDef>,
    functions: BTreeMap<String, SvFunctionDecl>,
    /// Local wire name -> (canonical RTL name, ExprType, optional typedef name, is_memory).
    signals: BTreeMap<String, SignalMeta>,
}

#[derive(Debug, Clone)]
struct SignalMeta {
    canonical: String,
    ty: ExprType,
    type_name: Option<String>,
    is_memory: bool,
}

struct Elaborator<'a> {
    design: &'a SvDesignAst,
    rtl: RtlModule,
    diagnostics: Vec<SvDiagnostic>,
    drivers: BTreeMap<String, Vec<(String, SourceLoc)>>,
    elaborated_instances: Vec<String>,
    inst_stack: Vec<String>,
    proc_counter: usize,
    tmp_counter: usize,
}

impl<'a> Elaborator<'a> {
    fn new(design: &'a SvDesignAst, top_name: &str) -> Self {
        Self {
            design,
            rtl: RtlModule::new(top_name),
            diagnostics: design.warnings.clone(),
            drivers: BTreeMap::new(),
            elaborated_instances: Vec::new(),
            inst_stack: Vec::new(),
            proc_counter: 0,
            tmp_counter: 0,
        }
    }

    fn fresh_tmp(&mut self, prefix: &str, width: u16, signed: bool) -> String {
        let name = format!("{prefix}__sv_tmp_{}", self.tmp_counter);
        self.tmp_counter += 1;
        self.rtl.wires.insert(
            name.clone(),
            RtlWire {
                name: name.clone(),
                width: width.clamp(1, 64),
                dir: PortDir::Internal,
                signed,
                is_reg: false,
                memory_depth: None,
            },
        );
        name
    }

    fn record_driver(&mut self, canonical_sig: &str, source_tag: &str, loc: &SourceLoc) {
        self.drivers
            .entry(canonical_sig.to_string())
            .or_default()
            .push((source_tag.to_string(), loc.clone()));
    }

    fn resolve_typedef<'b>(&'b self, scope: &'b ElabScope, name: &str) -> Option<&'b SvTypeDef> {
        if let Some(td) = scope.typedefs.get(name) {
            return Some(td);
        }
        if let Some((pkg, sym)) = name.split_once("::") {
            if let Some(p) = self.design.packages.get(pkg) {
                if let Some(td) = p.typedefs.get(sym) {
                    return Some(td);
                }
            }
        }
        self.design.global_typedefs.get(name)
    }

    fn import_package(
        &self,
        scope: &mut ElabScope,
        pkg_name: &str,
        symbol: Option<&str>,
        loc: &SourceLoc,
    ) -> Result<(), SvFrontendError> {
        let pkg = self.design.packages.get(pkg_name).ok_or_else(|| {
            SvFrontendError::new(
                "SV_UNKNOWN_PACKAGE",
                loc.clone(),
                format!("unknown package '{pkg_name}'"),
            )
        })?;

        for (pname, pexpr) in &pkg.params {
            if symbol.is_none_or(|s| s == pname) {
                let cv = eval_const_expr_ieee1800(pexpr, &scope.consts)?;
                scope.consts.insert(pname.clone(), cv);
                scope.consts.insert(format!("{pkg_name}::{pname}"), cv);
            }
        }
        for (tname, tdef) in &pkg.typedefs {
            if symbol.is_none_or(|s| s == tname) {
                scope.typedefs.insert(tname.clone(), tdef.clone());
                scope
                    .typedefs
                    .insert(format!("{pkg_name}::{tname}"), tdef.clone());
                if let SvTypeDef::Enum {
                    width,
                    signed,
                    variants,
                } = tdef
                {
                    for (v, &bits) in variants {
                        let cv = SvConstVal::new(bits, *width, *signed);
                        scope.consts.insert(v.clone(), cv);
                        scope.consts.insert(format!("{pkg_name}::{v}"), cv);
                    }
                }
            }
        }
        for (fname, fdecl) in &pkg.functions {
            if symbol.is_none_or(|s| s == fname) {
                scope.functions.insert(fname.clone(), fdecl.clone());
                scope
                    .functions
                    .insert(format!("{pkg_name}::{fname}"), fdecl.clone());
            }
        }
        Ok(())
    }

    fn eval_dim_width(
        &self,
        range: Option<&(SvExpr, SvExpr)>,
        consts: &BTreeMap<String, SvConstVal>,
        loc: &SourceLoc,
    ) -> Result<u16, SvFrontendError> {
        let Some((msb, lsb)) = range else {
            return Ok(1);
        };
        let hi = eval_const_expr_ieee1800(msb, consts)?.as_i64();
        let lo = eval_const_expr_ieee1800(lsb, consts)?.as_i64();
        let w = (hi - lo).unsigned_abs() + 1;
        if w == 0 || w > 64 {
            return Err(SvFrontendError::new(
                "SV_INVALID_RANGE",
                loc.clone(),
                format!("elaborated width {w} out of range 1..=64 for [{hi}:{lo}]"),
            ));
        }
        Ok(w as u16)
    }

    fn elaborate_module(
        &mut self,
        mod_name: &str,
        prefix: &str,
        is_top: bool,
        param_overrides: &[(Option<String>, SvConstVal)],
        call_loc: &SourceLoc,
    ) -> Result<BTreeMap<String, SignalMeta>, SvFrontendError> {
        if self.inst_stack.iter().any(|m| m == mod_name) {
            let chain = self.inst_stack.join(" -> ");
            return Err(SvFrontendError::new(
                "SV_CIRCULAR_INSTANTIATION",
                call_loc.clone(),
                format!("circular module instantiation detected: {chain} -> {mod_name}"),
            ));
        }
        if self.inst_stack.len() >= MAX_INST_DEPTH {
            return Err(SvFrontendError::new(
                "SV_INST_DEPTH",
                call_loc.clone(),
                format!("module instantiation depth exceeded {MAX_INST_DEPTH} at '{mod_name}'"),
            ));
        }
        let ast = self.design.modules.get(mod_name).ok_or_else(|| {
            SvFrontendError::new(
                "SV_UNKNOWN_MODULE",
                call_loc.clone(),
                format!("unknown module '{mod_name}'"),
            )
        })?;

        self.inst_stack.push(mod_name.to_string());
        if !is_top {
            self.elaborated_instances
                .push(format!("{prefix} ({mod_name})"));
        }

        let mut scope = ElabScope {
            prefix: prefix.to_string(),
            consts: BTreeMap::new(),
            typedefs: self.design.global_typedefs.clone(),
            functions: BTreeMap::new(),
            signals: BTreeMap::new(),
        };

        // Pre-populate qualified package symbols so `pkg::SYM` always resolves even without explicit import
        for (pkg_name, pkg) in &self.design.packages {
            for (pname, pexpr) in &pkg.params {
                if let Ok(cv) = eval_const_expr_ieee1800(pexpr, &scope.consts) {
                    scope.consts.insert(format!("{pkg_name}::{pname}"), cv);
                }
            }
            for (tname, tdef) in &pkg.typedefs {
                scope
                    .typedefs
                    .insert(format!("{pkg_name}::{tname}"), tdef.clone());
                if let SvTypeDef::Enum {
                    width,
                    signed,
                    variants,
                } = tdef
                {
                    for (v, &bits) in variants {
                        scope.consts.insert(
                            format!("{pkg_name}::{v}"),
                            SvConstVal::new(bits, *width, *signed),
                        );
                    }
                }
            }
            for (fname, fdecl) in &pkg.functions {
                scope
                    .functions
                    .insert(format!("{pkg_name}::{fname}"), fdecl.clone());
            }
        }

        // First process module-level imports so package types/consts are visible to parameter defaults and ports
        for item in &ast.items {
            if let SvModuleItem::Import {
                package,
                symbol,
                loc,
            } = item
            {
                self.import_package(&mut scope, package, symbol.as_deref(), loc)?;
            }
        }

        // Evaluate module header parameters with overrides
        let mut override_by_name: BTreeMap<String, SvConstVal> = BTreeMap::new();
        let mut positional_overrides: Vec<SvConstVal> = Vec::new();
        for (opt_name, val) in param_overrides {
            if let Some(n) = opt_name {
                override_by_name.insert(n.clone(), *val);
            } else {
                positional_overrides.push(*val);
            }
        }
        for (idx, (pname, default_expr)) in ast.params.iter().enumerate() {
            let val = if let Some(ov) = override_by_name.get(pname) {
                *ov
            } else if let Some(ov) = positional_overrides.get(idx) {
                *ov
            } else {
                eval_const_expr_ieee1800(default_expr, &scope.consts)?
            };
            scope.consts.insert(pname.clone(), val);
            if is_top {
                self.rtl.params.insert(pname.clone(), (val.bits, val.width));
            }
        }

        // Also hoist top-level body parameters/localparams/typedefs before ports in case ports reference them
        for item in &ast.items {
            match item {
                SvModuleItem::TypeDef { name, def, .. } => {
                    scope.typedefs.insert(name.clone(), def.clone());
                    if let SvTypeDef::Enum {
                        width,
                        signed,
                        variants,
                    } = def
                    {
                        for (v, &bits) in variants {
                            scope
                                .consts
                                .insert(v.clone(), SvConstVal::new(bits, *width, *signed));
                        }
                    }
                }
                SvModuleItem::Param {
                    name,
                    is_local,
                    expr,
                    ..
                } => {
                    let val = if !is_local {
                        if let Some(ov) = override_by_name.get(name) {
                            *ov
                        } else {
                            eval_const_expr_ieee1800(expr, &scope.consts)?
                        }
                    } else {
                        eval_const_expr_ieee1800(expr, &scope.consts)?
                    };
                    scope.consts.insert(name.clone(), val);
                    if is_top {
                        self.rtl.params.insert(name.clone(), (val.bits, val.width));
                    }
                }
                SvModuleItem::Function(f) => {
                    scope.functions.insert(f.name.clone(), f.clone());
                }
                _ => {}
            }
        }

        // Elaborate ports (including interface.modport expansion)
        let mut port_map = BTreeMap::new();
        for p in &ast.ports {
            if let Some((if_name, mp_name)) = &p.interface_modport {
                let intf = self.design.interfaces.get(if_name).ok_or_else(|| {
                    SvFrontendError::new(
                        "SV_UNKNOWN_INTERFACE",
                        p.loc.clone(),
                        format!("unknown interface '{if_name}'"),
                    )
                })?;
                let mp = intf.modports.get(mp_name).ok_or_else(|| {
                    SvFrontendError::new(
                        "SV_UNKNOWN_MODPORT",
                        p.loc.clone(),
                        format!("unknown modport '{mp_name}' on interface '{if_name}'"),
                    )
                })?;

                for (sig_name, &(w, sgn)) in &intf.signals {
                    let dir = if is_top {
                        mp.directions
                            .get(sig_name)
                            .copied()
                            .unwrap_or(PortDir::Inout)
                    } else {
                        PortDir::Internal
                    };
                    let local_key = format!("{}.{sig_name}", p.name);
                    let canonical = format!("{prefix}{}__{sig_name}", p.name);
                    self.rtl.wires.insert(
                        canonical.clone(),
                        RtlWire {
                            name: canonical.clone(),
                            width: w,
                            dir,
                            signed: sgn,
                            is_reg: false,
                            memory_depth: None,
                        },
                    );
                    let meta = SignalMeta {
                        canonical,
                        ty: ExprType {
                            width: w,
                            signed: sgn,
                        },
                        type_name: None,
                        is_memory: false,
                    };
                    scope.signals.insert(local_key.clone(), meta.clone());
                    port_map.insert(local_key, meta);
                }
                continue;
            }

            let (w, sgn) = if let Some(tn) = &p.type_name {
                let td = self.resolve_typedef(&scope, tn).ok_or_else(|| {
                    SvFrontendError::new(
                        "SV_UNKNOWN_TYPE",
                        p.loc.clone(),
                        format!("unknown typedef '{tn}' on port '{}'", p.name),
                    )
                })?;
                (td.total_width(), p.signed || td.is_signed())
            } else {
                (
                    self.eval_dim_width(p.width_expr.as_ref(), &scope.consts, &p.loc)?,
                    p.signed,
                )
            };

            let canonical = format!("{prefix}{}", p.name);
            let dir = if is_top { p.dir } else { PortDir::Internal };
            self.rtl.wires.insert(
                canonical.clone(),
                RtlWire {
                    name: canonical.clone(),
                    width: w,
                    dir,
                    signed: sgn,
                    is_reg: false,
                    memory_depth: None,
                },
            );
            let meta = SignalMeta {
                canonical,
                ty: ExprType {
                    width: w,
                    signed: sgn,
                },
                type_name: p.type_name.clone(),
                is_memory: false,
            };
            scope.signals.insert(p.name.clone(), meta.clone());
            port_map.insert(p.name.clone(), meta);
        }

        // First pass: declare all nets and unroll generate blocks into flat module items
        let mut flat_items = Vec::new();
        self.expand_items(&ast.items, &mut scope, "", &mut flat_items)?;

        // Register all net declarations before lowering assigns/processes/instances
        for (item_prefix, item) in &flat_items {
            if let SvModuleItem::Net(net) = item {
                self.declare_net(net, item_prefix, &mut scope)?;
            }
        }

        // Second pass: elaborate continuous assigns, processes, and hierarchical instances
        for (item_prefix, item) in &flat_items {
            match item {
                SvModuleItem::ContinuousAssign { lhs, rhs, loc } => {
                    self.elaborate_continuous_assign(lhs, rhs, loc, item_prefix, &scope)?;
                }
                SvModuleItem::Process(proc_blk) => {
                    self.elaborate_process(proc_blk, item_prefix, &scope)?;
                }
                SvModuleItem::Instance(inst) => {
                    self.elaborate_instance(inst, item_prefix, &scope)?;
                }
                _ => {}
            }
        }

        self.inst_stack.pop();
        Ok(port_map)
    }

    fn expand_items(
        &mut self,
        items: &[SvModuleItem],
        scope: &mut ElabScope,
        gen_prefix: &str,
        out: &mut Vec<(String, SvModuleItem)>,
    ) -> Result<(), SvFrontendError> {
        for item in items {
            match item {
                SvModuleItem::GenerateFor {
                    var,
                    init,
                    cond,
                    step,
                    label,
                    items: body,
                    loc,
                } => {
                    let saved = scope.consts.get(var).copied();
                    let mut val = eval_const_expr_ieee1800(init, &scope.consts)?;
                    let mut iter_count = 0usize;
                    loop {
                        scope.consts.insert(var.clone(), val);
                        let c = eval_const_expr_ieee1800(cond, &scope.consts)?;
                        if c.bits == 0 {
                            break;
                        }
                        if iter_count >= MAX_GENERATE_ITERS {
                            return Err(SvFrontendError::new(
                                "SV_GEN_LOOP_LIMIT",
                                loc.clone(),
                                format!(
                                    "generate for loop exceeded {MAX_GENERATE_ITERS} iterations"
                                ),
                            ));
                        }
                        let tag = label.as_deref().unwrap_or("gen");
                        let sub_prefix = format!("{gen_prefix}{tag}_{}__", val.as_i64());
                        self.expand_items(body, scope, &sub_prefix, out)?;
                        val = eval_const_expr_ieee1800(step, &scope.consts)?;
                        iter_count += 1;
                    }
                    if let Some(prev) = saved {
                        scope.consts.insert(var.clone(), prev);
                    } else {
                        scope.consts.remove(var);
                    }
                }
                SvModuleItem::GenerateIf {
                    cond,
                    then_items,
                    else_items,
                    ..
                } => {
                    let c = eval_const_expr_ieee1800(cond, &scope.consts)?;
                    if c.bits != 0 {
                        self.expand_items(then_items, scope, gen_prefix, out)?;
                    } else {
                        self.expand_items(else_items, scope, gen_prefix, out)?;
                    }
                }
                SvModuleItem::GenerateCase {
                    expr,
                    arms,
                    default,
                    ..
                } => {
                    let sel = eval_const_expr_ieee1800(expr, &scope.consts)?.bits;
                    let mut matched = false;
                    for (labels, body) in arms {
                        for l in labels {
                            if eval_const_expr_ieee1800(l, &scope.consts)?.bits == sel {
                                self.expand_items(body, scope, gen_prefix, out)?;
                                matched = true;
                                break;
                            }
                        }
                        if matched {
                            break;
                        }
                    }
                    if !matched {
                        self.expand_items(default, scope, gen_prefix, out)?;
                    }
                }
                SvModuleItem::Param { name, expr, .. } => {
                    let val = eval_const_expr_ieee1800(expr, &scope.consts)?;
                    scope.consts.insert(name.clone(), val);
                }
                SvModuleItem::Import { .. }
                | SvModuleItem::TypeDef { .. }
                | SvModuleItem::Function(_) => {}
                other => {
                    out.push((gen_prefix.to_string(), other.clone()));
                }
            }
        }
        Ok(())
    }

    fn declare_net(
        &mut self,
        net: &SvNetDecl,
        item_prefix: &str,
        scope: &mut ElabScope,
    ) -> Result<(), SvFrontendError> {
        let (base_w, base_sgn) = if let Some(tn) = &net.type_name {
            let td = self.resolve_typedef(scope, tn).ok_or_else(|| {
                SvFrontendError::new(
                    "SV_UNKNOWN_TYPE",
                    net.loc.clone(),
                    format!("unknown typedef '{tn}' for net '{}'", net.name),
                )
            })?;
            (td.total_width(), net.signed || td.is_signed())
        } else {
            let mut total_w = 1u32;
            for dim in &net.packed_dims {
                let dw = u32::from(self.eval_dim_width(Some(dim), &scope.consts, &net.loc)?);
                total_w = total_w.saturating_mul(dw);
            }
            if total_w == 0 || total_w > 64 {
                return Err(SvFrontendError::new(
                    "SV_WIDTH_OVERFLOW",
                    net.loc.clone(),
                    format!(
                        "packed net '{}' width {total_w} exceeds 64-bit word limit",
                        net.name
                    ),
                ));
            }
            (total_w as u16, net.signed)
        };

        let mem_depth = if let Some((hi_e, lo_e)) = &net.unpacked_depth {
            let hi = eval_const_expr_ieee1800(hi_e, &scope.consts)?.as_i64();
            let lo = eval_const_expr_ieee1800(lo_e, &scope.consts)?.as_i64();
            Some(((hi - lo).unsigned_abs() + 1) as usize)
        } else {
            None
        };

        let local_key = if item_prefix.is_empty() {
            net.name.clone()
        } else {
            format!("{item_prefix}{}", net.name)
        };
        let canonical = format!("{}{}", scope.prefix, local_key);
        self.rtl.wires.insert(
            canonical.clone(),
            RtlWire {
                name: canonical.clone(),
                width: base_w,
                dir: PortDir::Internal,
                signed: base_sgn,
                is_reg: net.is_reg,
                memory_depth: mem_depth,
            },
        );
        let meta = SignalMeta {
            canonical,
            ty: ExprType {
                width: base_w,
                signed: base_sgn,
            },
            type_name: net.type_name.clone(),
            is_memory: mem_depth.is_some(),
        };
        scope.signals.insert(local_key, meta.clone());
        if !item_prefix.is_empty() && !scope.signals.contains_key(&net.name) {
            scope.signals.insert(net.name.clone(), meta);
        }
        Ok(())
    }

    fn resolve_signal<'b>(
        &self,
        scope: &'b ElabScope,
        item_prefix: &str,
        name: &str,
    ) -> Option<&'b SignalMeta> {
        if !item_prefix.is_empty() {
            let scoped = format!("{item_prefix}{name}");
            if let Some(m) = scope.signals.get(&scoped) {
                return Some(m);
            }
        }
        scope.signals.get(name)
    }

    fn resolve_struct_field(
        &self,
        scope: &ElabScope,
        item_prefix: &str,
        base: &str,
        field: &str,
        loc: &SourceLoc,
    ) -> Result<(String, PackedStructField, ExprType), SvFrontendError> {
        let sig = self
            .resolve_signal(scope, item_prefix, base)
            .ok_or_else(|| {
                SvFrontendError::new(
                    "SV_UNDECLARED_IDENT",
                    loc.clone(),
                    format!("undeclared struct/interface signal '{base}'"),
                )
            })?;
        let tn = sig.type_name.as_deref().ok_or_else(|| {
            SvFrontendError::new(
                "SV_NOT_A_STRUCT",
                loc.clone(),
                format!("signal '{base}' is not a packed struct/union"),
            )
        })?;
        let td = self.resolve_typedef(scope, tn).ok_or_else(|| {
            SvFrontendError::new(
                "SV_UNKNOWN_TYPE",
                loc.clone(),
                format!("unknown typedef '{tn}'"),
            )
        })?;
        let fields = match td {
            SvTypeDef::PackedStruct { fields, .. } | SvTypeDef::PackedUnion { fields, .. } => {
                fields
            }
            _ => {
                return Err(SvFrontendError::new(
                    "SV_NOT_A_STRUCT",
                    loc.clone(),
                    format!("typedef '{tn}' has no named fields"),
                ))
            }
        };
        let f = fields
            .iter()
            .find(|f| f.name == field)
            .cloned()
            .ok_or_else(|| {
                SvFrontendError::new(
                    "SV_UNKNOWN_FIELD",
                    loc.clone(),
                    format!("struct/union '{tn}' has no field '{field}'"),
                )
            })?;
        Ok((sig.canonical.clone(), f, sig.ty))
    }

    fn lower_expr(
        &mut self,
        expr: &SvExpr,
        scope: &ElabScope,
        item_prefix: &str,
        ssa_env: &BTreeMap<String, RtlExpr>,
        local_consts: &BTreeMap<String, SvConstVal>,
    ) -> Result<(RtlExpr, ExprType), SvFrontendError> {
        // Fast path: compile-time constant folding for pure constant expressions
        if !matches!(expr, SvExpr::Ident { name, .. } if self.resolve_signal(scope, item_prefix, name).is_some())
        {
            if let Ok(cv) = eval_const_expr_ieee1800(expr, local_consts) {
                return Ok((
                    RtlExpr::Const {
                        value: cv.bits,
                        width: cv.width,
                    },
                    ExprType {
                        width: cv.width,
                        signed: cv.signed,
                    },
                ));
            }
        }

        match expr {
            SvExpr::Literal { lit, .. } => {
                let w = lit.width.unwrap_or(32);
                Ok((
                    RtlExpr::Const {
                        value: lit.value & width_mask(w),
                        width: w,
                    },
                    ExprType {
                        width: w,
                        signed: lit.signed,
                    },
                ))
            }
            SvExpr::Ident { name, loc } => {
                if let Some(cv) = local_consts.get(name) {
                    return Ok((
                        RtlExpr::Const {
                            value: cv.bits,
                            width: cv.width,
                        },
                        ExprType {
                            width: cv.width,
                            signed: cv.signed,
                        },
                    ));
                }
                let sig = self
                    .resolve_signal(scope, item_prefix, name)
                    .ok_or_else(|| {
                        SvFrontendError::new(
                            "SV_UNDECLARED_IDENT",
                            loc.clone(),
                            format!("undeclared signal '{name}'"),
                        )
                    })?;
                if let Some(bound) = ssa_env.get(&sig.canonical) {
                    Ok((bound.clone(), sig.ty))
                } else {
                    Ok((RtlExpr::Ident(sig.canonical.clone()), sig.ty))
                }
            }
            SvExpr::Member {
                base,
                field,
                is_pkg_scope,
                loc,
            } => {
                if *is_pkg_scope {
                    let key = format!("{base}::{field}");
                    let cv = local_consts.get(&key).ok_or_else(|| {
                        SvFrontendError::new(
                            "SV_UNDECLARED_MEMBER",
                            loc.clone(),
                            format!("unknown package symbol '{key}'"),
                        )
                    })?;
                    return Ok((
                        RtlExpr::Const {
                            value: cv.bits,
                            width: cv.width,
                        },
                        ExprType {
                            width: cv.width,
                            signed: cv.signed,
                        },
                    ));
                }
                // Check flattened interface port first (`in_bus.data`)
                let if_key = format!("{base}.{field}");
                if let Some(sig) = scope.signals.get(&if_key) {
                    let expr_out = ssa_env
                        .get(&sig.canonical)
                        .cloned()
                        .unwrap_or_else(|| RtlExpr::Ident(sig.canonical.clone()));
                    return Ok((expr_out, sig.ty));
                }
                // Otherwise packed struct/union field slice
                let (canon, f, _) =
                    self.resolve_struct_field(scope, item_prefix, base, field, loc)?;
                let sliced = if let Some(bound) = ssa_env.get(&canon) {
                    // Shift & mask bound expression
                    let shifted = if f.lsb > 0 {
                        RtlExpr::Binary {
                            op: BinaryOp::Shr,
                            lhs: Box::new(bound.clone()),
                            rhs: Box::new(RtlExpr::Const {
                                value: u64::from(f.lsb),
                                width: 16,
                            }),
                        }
                    } else {
                        bound.clone()
                    };
                    RtlExpr::Binary {
                        op: BinaryOp::And,
                        lhs: Box::new(shifted),
                        rhs: Box::new(RtlExpr::Const {
                            value: width_mask(f.width),
                            width: f.width,
                        }),
                    }
                } else {
                    RtlExpr::Slice {
                        name: canon,
                        hi: f.msb,
                        lo: f.lsb,
                    }
                };
                Ok((
                    sliced,
                    ExprType {
                        width: f.width,
                        signed: f.signed,
                    },
                ))
            }
            SvExpr::Index { target, index, loc } => {
                if let SvExpr::Ident { name, .. } = target.as_ref() {
                    if let Some(sig) = self.resolve_signal(scope, item_prefix, name) {
                        if sig.is_memory {
                            let (idx_r, _) =
                                self.lower_expr(index, scope, item_prefix, ssa_env, local_consts)?;
                            return Ok((
                                RtlExpr::Index {
                                    name: sig.canonical.clone(),
                                    idx: Box::new(idx_r),
                                },
                                sig.ty,
                            ));
                        }
                        if let Ok(iv) = eval_const_expr_ieee1800(index, local_consts) {
                            let bit = iv.bits as u16;
                            return Ok((
                                RtlExpr::Slice {
                                    name: sig.canonical.clone(),
                                    hi: bit,
                                    lo: bit,
                                },
                                ExprType {
                                    width: 1,
                                    signed: false,
                                },
                            ));
                        }
                    }
                }
                let (t_r, _) =
                    self.lower_expr(target, scope, item_prefix, ssa_env, local_consts)?;
                let (i_r, _) = self.lower_expr(index, scope, item_prefix, ssa_env, local_consts)?;
                let _ = loc;
                Ok((
                    RtlExpr::Binary {
                        op: BinaryOp::And,
                        lhs: Box::new(RtlExpr::Binary {
                            op: BinaryOp::Shr,
                            lhs: Box::new(t_r),
                            rhs: Box::new(i_r),
                        }),
                        rhs: Box::new(RtlExpr::Const { value: 1, width: 1 }),
                    },
                    ExprType {
                        width: 1,
                        signed: false,
                    },
                ))
            }
            SvExpr::Slice {
                target,
                msb,
                lsb,
                loc,
            } => {
                let hi = eval_const_expr_ieee1800(msb, local_consts)?.as_i64();
                let lo = eval_const_expr_ieee1800(lsb, local_consts)?.as_i64();
                if lo < 0 || hi < lo {
                    return Err(SvFrontendError::new(
                        "SV_INVALID_SLICE",
                        loc.clone(),
                        format!("invalid slice range [{hi}:{lo}]"),
                    ));
                }
                let w = (hi - lo + 1) as u16;
                if let SvExpr::Ident { name, .. } = target.as_ref() {
                    if let Some(sig) = self.resolve_signal(scope, item_prefix, name) {
                        if !ssa_env.contains_key(&sig.canonical) {
                            return Ok((
                                RtlExpr::Slice {
                                    name: sig.canonical.clone(),
                                    hi: hi as u16,
                                    lo: lo as u16,
                                },
                                ExprType {
                                    width: w,
                                    signed: false,
                                },
                            ));
                        }
                    }
                }
                let (t_r, _) =
                    self.lower_expr(target, scope, item_prefix, ssa_env, local_consts)?;
                let shifted = if lo > 0 {
                    RtlExpr::Binary {
                        op: BinaryOp::Shr,
                        lhs: Box::new(t_r),
                        rhs: Box::new(RtlExpr::Const {
                            value: lo as u64,
                            width: 16,
                        }),
                    }
                } else {
                    t_r
                };
                Ok((
                    RtlExpr::Binary {
                        op: BinaryOp::And,
                        lhs: Box::new(shifted),
                        rhs: Box::new(RtlExpr::Const {
                            value: width_mask(w),
                            width: w,
                        }),
                    },
                    ExprType {
                        width: w,
                        signed: false,
                    },
                ))
            }
            SvExpr::Unary {
                op, expr: inner, ..
            } => {
                let (ir, it) = self.lower_expr(inner, scope, item_prefix, ssa_env, local_consts)?;
                match op {
                    SvUnaryOp::Plus => Ok((ir, it)),
                    SvUnaryOp::SignedCast => Ok((
                        ir,
                        ExprType {
                            width: it.width,
                            signed: true,
                        },
                    )),
                    SvUnaryOp::UnsignedCast => Ok((
                        ir,
                        ExprType {
                            width: it.width,
                            signed: false,
                        },
                    )),
                    SvUnaryOp::BitNot => Ok((
                        RtlExpr::Unary {
                            op: UnaryOp::BitNot,
                            expr: Box::new(ir),
                        },
                        it,
                    )),
                    SvUnaryOp::LogNot => Ok((
                        RtlExpr::Unary {
                            op: UnaryOp::LogNot,
                            expr: Box::new(ir),
                        },
                        ExprType {
                            width: 1,
                            signed: false,
                        },
                    )),
                    SvUnaryOp::Neg => Ok((
                        RtlExpr::Unary {
                            op: UnaryOp::Neg,
                            expr: Box::new(ir),
                        },
                        it,
                    )),
                    SvUnaryOp::RedAnd => Ok((
                        RtlExpr::Binary {
                            op: BinaryOp::Eq,
                            lhs: Box::new(ir),
                            rhs: Box::new(RtlExpr::Const {
                                value: width_mask(it.width),
                                width: it.width,
                            }),
                        },
                        ExprType {
                            width: 1,
                            signed: false,
                        },
                    )),
                    SvUnaryOp::RedOr => Ok((
                        RtlExpr::Binary {
                            op: BinaryOp::Neq,
                            lhs: Box::new(ir),
                            rhs: Box::new(RtlExpr::Const {
                                value: 0,
                                width: it.width,
                            }),
                        },
                        ExprType {
                            width: 1,
                            signed: false,
                        },
                    )),
                    SvUnaryOp::RedXor => {
                        let mut acc = RtlExpr::Binary {
                            op: BinaryOp::And,
                            lhs: Box::new(ir.clone()),
                            rhs: Box::new(RtlExpr::Const { value: 1, width: 1 }),
                        };
                        for b in 1..it.width {
                            let bit = RtlExpr::Binary {
                                op: BinaryOp::And,
                                lhs: Box::new(RtlExpr::Binary {
                                    op: BinaryOp::Shr,
                                    lhs: Box::new(ir.clone()),
                                    rhs: Box::new(RtlExpr::Const {
                                        value: u64::from(b),
                                        width: 16,
                                    }),
                                }),
                                rhs: Box::new(RtlExpr::Const { value: 1, width: 1 }),
                            };
                            acc = RtlExpr::Binary {
                                op: BinaryOp::Xor,
                                lhs: Box::new(acc),
                                rhs: Box::new(bit),
                            };
                        }
                        Ok((
                            acc,
                            ExprType {
                                width: 1,
                                signed: false,
                            },
                        ))
                    }
                }
            }
            SvExpr::Binary { op, lhs, rhs, loc } => {
                let (lr, lt) = self.lower_expr(lhs, scope, item_prefix, ssa_env, local_consts)?;
                let (rr, rt) = self.lower_expr(rhs, scope, item_prefix, ssa_env, local_consts)?;
                let common_w = lt.width.max(rt.width);
                let common_signed = lt.signed && rt.signed;

                match op {
                    SvBinaryOp::AShr => {
                        // IEEE 1800 §11.4.10 / §11.8.1: `>>>` sign-extends ONLY when LHS is signed!
                        if !lt.signed {
                            return Ok((
                                RtlExpr::Binary {
                                    op: BinaryOp::Shr,
                                    lhs: Box::new(lr),
                                    rhs: Box::new(rr),
                                },
                                lt,
                            ));
                        }
                        let w = lt.width;
                        let sign_bit = RtlExpr::Binary {
                            op: BinaryOp::And,
                            lhs: Box::new(RtlExpr::Binary {
                                op: BinaryOp::Shr,
                                lhs: Box::new(lr.clone()),
                                rhs: Box::new(RtlExpr::Const {
                                    value: u64::from(w.saturating_sub(1)),
                                    width: 16,
                                }),
                            }),
                            rhs: Box::new(RtlExpr::Const { value: 1, width: 1 }),
                        };
                        let lshr = RtlExpr::Binary {
                            op: BinaryOp::Shr,
                            lhs: Box::new(lr),
                            rhs: Box::new(rr.clone()),
                        };
                        let inv_shift = RtlExpr::Binary {
                            op: BinaryOp::Sub,
                            lhs: Box::new(RtlExpr::Const {
                                value: u64::from(w),
                                width: 16,
                            }),
                            rhs: Box::new(rr),
                        };
                        let sign_fill = RtlExpr::Binary {
                            op: BinaryOp::Shl,
                            lhs: Box::new(RtlExpr::Const {
                                value: width_mask(w),
                                width: w,
                            }),
                            rhs: Box::new(inv_shift),
                        };
                        let ashr_neg = RtlExpr::Binary {
                            op: BinaryOp::Or,
                            lhs: Box::new(lshr.clone()),
                            rhs: Box::new(sign_fill),
                        };
                        Ok((
                            RtlExpr::Ternary {
                                cond: Box::new(sign_bit),
                                then_expr: Box::new(ashr_neg),
                                else_expr: Box::new(lshr),
                            },
                            lt,
                        ))
                    }
                    SvBinaryOp::Shl | SvBinaryOp::AShl => Ok((
                        RtlExpr::Binary {
                            op: BinaryOp::Shl,
                            lhs: Box::new(lr),
                            rhs: Box::new(rr),
                        },
                        lt,
                    )),
                    SvBinaryOp::Shr => Ok((
                        RtlExpr::Binary {
                            op: BinaryOp::Shr,
                            lhs: Box::new(lr),
                            rhs: Box::new(rr),
                        },
                        lt,
                    )),
                    SvBinaryOp::Lt | SvBinaryOp::Le | SvBinaryOp::Gt | SvBinaryOp::Ge => {
                        let bop = match op {
                            SvBinaryOp::Lt => BinaryOp::Lt,
                            SvBinaryOp::Le => BinaryOp::Le,
                            SvBinaryOp::Gt => BinaryOp::Gt,
                            SvBinaryOp::Ge => BinaryOp::Ge,
                            _ => unreachable!(),
                        };
                        let (la, ra) = if common_signed {
                            let sbit = RtlExpr::Const {
                                value: 1u64 << common_w.saturating_sub(1),
                                width: common_w,
                            };
                            (
                                RtlExpr::Binary {
                                    op: BinaryOp::Xor,
                                    lhs: Box::new(lr),
                                    rhs: Box::new(sbit.clone()),
                                },
                                RtlExpr::Binary {
                                    op: BinaryOp::Xor,
                                    lhs: Box::new(rr),
                                    rhs: Box::new(sbit),
                                },
                            )
                        } else {
                            (lr, rr)
                        };
                        Ok((
                            RtlExpr::Binary {
                                op: bop,
                                lhs: Box::new(la),
                                rhs: Box::new(ra),
                            },
                            ExprType {
                                width: 1,
                                signed: false,
                            },
                        ))
                    }
                    SvBinaryOp::Div | SvBinaryOp::Rem => {
                        if let Ok(rv) = eval_const_expr_ieee1800(rhs, local_consts) {
                            if rv.bits > 0 && rv.bits.is_power_of_two() && !common_signed {
                                let shift = rv.bits.trailing_zeros();
                                let res = if matches!(op, SvBinaryOp::Div) {
                                    RtlExpr::Binary {
                                        op: BinaryOp::Shr,
                                        lhs: Box::new(lr),
                                        rhs: Box::new(RtlExpr::Const {
                                            value: u64::from(shift),
                                            width: 16,
                                        }),
                                    }
                                } else {
                                    RtlExpr::Binary {
                                        op: BinaryOp::And,
                                        lhs: Box::new(lr),
                                        rhs: Box::new(RtlExpr::Const {
                                            value: rv.bits - 1,
                                            width: common_w,
                                        }),
                                    }
                                };
                                return Ok((
                                    res,
                                    ExprType {
                                        width: common_w,
                                        signed: false,
                                    },
                                ));
                            }
                        }
                        Err(SvFrontendError::new(
                            "SV_UNSUPPORTED_OP",
                            loc.clone(),
                            "non-power-of-two variable division/modulo is not directly synthesizable",
                        ))
                    }
                    other => {
                        let bop = match other {
                            SvBinaryOp::Add => BinaryOp::Add,
                            SvBinaryOp::Sub => BinaryOp::Sub,
                            SvBinaryOp::Mul => BinaryOp::Mul,
                            SvBinaryOp::BitAnd => BinaryOp::And,
                            SvBinaryOp::BitOr => BinaryOp::Or,
                            SvBinaryOp::BitXor => BinaryOp::Xor,
                            SvBinaryOp::Eq => BinaryOp::Eq,
                            SvBinaryOp::Neq => BinaryOp::Neq,
                            SvBinaryOp::LogAnd => BinaryOp::LogAnd,
                            SvBinaryOp::LogOr => BinaryOp::LogOr,
                            _ => unreachable!(),
                        };
                        let res_ty = if bop.is_comparison() {
                            ExprType {
                                width: 1,
                                signed: false,
                            }
                        } else {
                            ExprType {
                                width: common_w,
                                signed: common_signed,
                            }
                        };
                        Ok((
                            RtlExpr::Binary {
                                op: bop,
                                lhs: Box::new(lr),
                                rhs: Box::new(rr),
                            },
                            res_ty,
                        ))
                    }
                }
            }
            SvExpr::Ternary {
                cond,
                then_expr,
                else_expr,
                ..
            } => {
                let (cr, _) = self.lower_expr(cond, scope, item_prefix, ssa_env, local_consts)?;
                let (tr, tt) =
                    self.lower_expr(then_expr, scope, item_prefix, ssa_env, local_consts)?;
                let (er, et) =
                    self.lower_expr(else_expr, scope, item_prefix, ssa_env, local_consts)?;
                Ok((
                    RtlExpr::Ternary {
                        cond: Box::new(cr),
                        then_expr: Box::new(tr),
                        else_expr: Box::new(er),
                    },
                    ExprType {
                        width: tt.width.max(et.width),
                        signed: tt.signed && et.signed,
                    },
                ))
            }
            SvExpr::Concat { parts, .. } => {
                let mut lowered = Vec::with_capacity(parts.len());
                let mut sum_w = 0u16;
                for p in parts {
                    let (pr, pt) = self.lower_expr(p, scope, item_prefix, ssa_env, local_consts)?;
                    lowered.push(pr);
                    sum_w = sum_w.saturating_add(pt.width);
                }
                Ok((
                    RtlExpr::Concat(lowered),
                    ExprType {
                        width: sum_w.clamp(1, 64),
                        signed: false,
                    },
                ))
            }
            SvExpr::Replicate { count, parts, loc } => {
                let n = eval_const_expr_ieee1800(count, local_consts)?.as_i64();
                if n <= 0 {
                    return Err(SvFrontendError::new(
                        "SV_BAD_REPLICATION",
                        loc.clone(),
                        format!("replication count must be > 0, got {n}"),
                    ));
                }
                let mut base_parts = Vec::with_capacity(parts.len());
                let mut inner_w = 0u16;
                for p in parts {
                    let (pr, pt) = self.lower_expr(p, scope, item_prefix, ssa_env, local_consts)?;
                    base_parts.push(pr);
                    inner_w = inner_w.saturating_add(pt.width);
                }
                let mut rep_parts = Vec::with_capacity((n as usize) * base_parts.len());
                for _ in 0..n {
                    rep_parts.extend(base_parts.iter().cloned());
                }
                let total_w = ((n as u64) * u64::from(inner_w)).clamp(1, 64) as u16;
                Ok((
                    RtlExpr::Concat(rep_parts),
                    ExprType {
                        width: total_w,
                        signed: false,
                    },
                ))
            }
            SvExpr::Call { name, args, loc } => match name.as_str() {
                "$signed" => {
                    let arg = args.first().ok_or_else(|| {
                        SvFrontendError::new("SV_CALL_ARGS", loc.clone(), "$signed expects 1 arg")
                    })?;
                    let (r, t) = self.lower_expr(arg, scope, item_prefix, ssa_env, local_consts)?;
                    Ok((
                        r,
                        ExprType {
                            width: t.width,
                            signed: true,
                        },
                    ))
                }
                "$unsigned" => {
                    let arg = args.first().ok_or_else(|| {
                        SvFrontendError::new("SV_CALL_ARGS", loc.clone(), "$unsigned expects 1 arg")
                    })?;
                    let (r, t) = self.lower_expr(arg, scope, item_prefix, ssa_env, local_consts)?;
                    Ok((
                        r,
                        ExprType {
                            width: t.width,
                            signed: false,
                        },
                    ))
                }
                "$clog2" => {
                    let cv = eval_const_expr_ieee1800(expr, local_consts)?;
                    Ok((
                        RtlExpr::Const {
                            value: cv.bits,
                            width: 32,
                        },
                        ExprType {
                            width: 32,
                            signed: true,
                        },
                    ))
                }
                other => {
                    let fdecl = scope.functions.get(other).cloned().ok_or_else(|| {
                        SvFrontendError::new(
                            "SV_UNKNOWN_CALL",
                            loc.clone(),
                            format!("unknown function '{other}'"),
                        )
                    })?;
                    self.inline_function_call(
                        &fdecl,
                        args,
                        scope,
                        item_prefix,
                        ssa_env,
                        local_consts,
                        loc,
                    )
                }
            },
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn inline_function_call(
        &mut self,
        fdecl: &SvFunctionDecl,
        args: &[SvExpr],
        scope: &ElabScope,
        item_prefix: &str,
        outer_ssa: &BTreeMap<String, RtlExpr>,
        local_consts: &BTreeMap<String, SvConstVal>,
        loc: &SourceLoc,
    ) -> Result<(RtlExpr, ExprType), SvFrontendError> {
        if args.len() != fdecl.args.len() {
            return Err(SvFrontendError::new(
                "SV_CALL_ARGS",
                loc.clone(),
                format!(
                    "function '{}' expects {} argument(s), got {}",
                    fdecl.name,
                    fdecl.args.len(),
                    args.len()
                ),
            ));
        }
        let mut fn_scope = ElabScope {
            prefix: scope.prefix.clone(),
            consts: local_consts.clone(),
            typedefs: scope.typedefs.clone(),
            functions: scope.functions.clone(),
            signals: scope.signals.clone(),
        };
        let mut fn_ssa = outer_ssa.clone();
        for ((arg_name, _, aw, asgn), arg_expr) in fdecl.args.iter().zip(args.iter()) {
            let (lowered_arg, _) =
                self.lower_expr(arg_expr, scope, item_prefix, outer_ssa, local_consts)?;
            let key = format!("__fn_arg_{arg_name}");
            fn_scope.signals.insert(
                arg_name.clone(),
                SignalMeta {
                    canonical: key.clone(),
                    ty: ExprType {
                        width: *aw,
                        signed: *asgn,
                    },
                    type_name: None,
                    is_memory: false,
                },
            );
            fn_ssa.insert(key, lowered_arg);
        }
        let ret_key = format!("__fn_ret_{}", fdecl.name);
        fn_scope.signals.insert(
            fdecl.name.clone(),
            SignalMeta {
                canonical: ret_key.clone(),
                ty: ExprType {
                    width: fdecl.return_width,
                    signed: fdecl.return_signed,
                },
                type_name: None,
                is_memory: false,
            },
        );
        fn_ssa.insert(
            ret_key.clone(),
            RtlExpr::Const {
                value: 0,
                width: fdecl.return_width,
            },
        );

        let ret_expr = self.eval_function_stmts(
            &fdecl.body,
            &ret_key,
            &fn_scope,
            item_prefix,
            &mut fn_ssa,
            local_consts,
        )?;
        Ok((
            ret_expr,
            ExprType {
                width: fdecl.return_width,
                signed: fdecl.return_signed,
            },
        ))
    }

    fn eval_function_stmts(
        &mut self,
        stmts: &[SvStmt],
        ret_key: &str,
        fn_scope: &ElabScope,
        item_prefix: &str,
        fn_ssa: &mut BTreeMap<String, RtlExpr>,
        local_consts: &BTreeMap<String, SvConstVal>,
    ) -> Result<RtlExpr, SvFrontendError> {
        for st in stmts {
            match st {
                SvStmt::Return { expr, .. } => {
                    let (r, _) =
                        self.lower_expr(expr, fn_scope, item_prefix, fn_ssa, local_consts)?;
                    fn_ssa.insert(ret_key.to_string(), r);
                }
                SvStmt::Assign { lhs, rhs, .. } => {
                    if let SvExpr::Ident { name, .. } = lhs {
                        if let Some(meta) = fn_scope.signals.get(name) {
                            let (r, _) =
                                self.lower_expr(rhs, fn_scope, item_prefix, fn_ssa, local_consts)?;
                            fn_ssa.insert(meta.canonical.clone(), r);
                        }
                    }
                }
                SvStmt::If {
                    cond,
                    then_body,
                    else_body,
                    ..
                } => {
                    let (cr, _) =
                        self.lower_expr(cond, fn_scope, item_prefix, fn_ssa, local_consts)?;
                    let mut then_ssa = fn_ssa.clone();
                    let mut else_ssa = fn_ssa.clone();
                    let t_ret = self.eval_function_stmts(
                        then_body,
                        ret_key,
                        fn_scope,
                        item_prefix,
                        &mut then_ssa,
                        local_consts,
                    )?;
                    let e_ret = self.eval_function_stmts(
                        else_body,
                        ret_key,
                        fn_scope,
                        item_prefix,
                        &mut else_ssa,
                        local_consts,
                    )?;
                    fn_ssa.insert(
                        ret_key.to_string(),
                        RtlExpr::Ternary {
                            cond: Box::new(cr),
                            then_expr: Box::new(t_ret),
                            else_expr: Box::new(e_ret),
                        },
                    );
                }
                SvStmt::Case {
                    expr,
                    arms,
                    default,
                    ..
                } => {
                    let (sr, _) =
                        self.lower_expr(expr, fn_scope, item_prefix, fn_ssa, local_consts)?;
                    let mut acc = if let Some(def_body) = default {
                        let mut d_ssa = fn_ssa.clone();
                        self.eval_function_stmts(
                            def_body,
                            ret_key,
                            fn_scope,
                            item_prefix,
                            &mut d_ssa,
                            local_consts,
                        )?
                    } else {
                        fn_ssa
                            .get(ret_key)
                            .cloned()
                            .unwrap_or(RtlExpr::Const { value: 0, width: 1 })
                    };
                    for (labels, body) in arms.iter().rev() {
                        let mut b_ssa = fn_ssa.clone();
                        let arm_val = self.eval_function_stmts(
                            body,
                            ret_key,
                            fn_scope,
                            item_prefix,
                            &mut b_ssa,
                            local_consts,
                        )?;
                        let mut cond_opt: Option<RtlExpr> = None;
                        for lbl in labels {
                            let (lr, _) =
                                self.lower_expr(lbl, fn_scope, item_prefix, fn_ssa, local_consts)?;
                            let eq = RtlExpr::Binary {
                                op: BinaryOp::Eq,
                                lhs: Box::new(sr.clone()),
                                rhs: Box::new(lr),
                            };
                            cond_opt = Some(match cond_opt {
                                Some(prev) => RtlExpr::Binary {
                                    op: BinaryOp::LogOr,
                                    lhs: Box::new(prev),
                                    rhs: Box::new(eq),
                                },
                                None => eq,
                            });
                        }
                        if let Some(cond) = cond_opt {
                            acc = RtlExpr::Ternary {
                                cond: Box::new(cond),
                                then_expr: Box::new(arm_val),
                                else_expr: Box::new(acc),
                            };
                        }
                    }
                    fn_ssa.insert(ret_key.to_string(), acc);
                }
                SvStmt::For { .. } => {}
            }
        }
        Ok(fn_ssa
            .get(ret_key)
            .cloned()
            .unwrap_or(RtlExpr::Const { value: 0, width: 1 }))
    }

    fn effective_width_for_truncation(
        &self,
        expr: &SvExpr,
        inferred_w: u16,
        scope: &ElabScope,
        item_prefix: &str,
        local_consts: &BTreeMap<String, SvConstVal>,
    ) -> u16 {
        let min_unsized_bits = |val: u64| -> u16 {
            if val == 0 || val == u64::MAX {
                1
            } else if (val >> 31) == 0 {
                (64 - val.leading_zeros()).max(1) as u16
            } else {
                32
            }
        };
        match expr {
            SvExpr::Literal { lit, .. } => match lit.width {
                Some(w) => w,
                None => min_unsized_bits(lit.value),
            },
            SvExpr::Ident { name, .. } => {
                if let Some(sig) = self.resolve_signal(scope, item_prefix, name) {
                    sig.ty.width
                } else if let Some(cv) = local_consts.get(name) {
                    if cv.width == 32 && cv.signed {
                        min_unsized_bits(cv.bits)
                    } else {
                        cv.width
                    }
                } else {
                    inferred_w
                }
            }
            SvExpr::Member {
                base,
                field,
                is_pkg_scope,
                ..
            } => {
                if *is_pkg_scope {
                    let key = format!("{base}::{field}");
                    if let Some(cv) = local_consts.get(&key) {
                        if cv.width == 32 && cv.signed {
                            return min_unsized_bits(cv.bits);
                        }
                        return cv.width;
                    }
                }
                inferred_w
            }
            SvExpr::Unary {
                op, expr: inner, ..
            } => match op {
                SvUnaryOp::LogNot | SvUnaryOp::RedAnd | SvUnaryOp::RedOr | SvUnaryOp::RedXor => 1,
                _ => self.effective_width_for_truncation(
                    inner,
                    inferred_w,
                    scope,
                    item_prefix,
                    local_consts,
                ),
            },
            SvExpr::Binary { op, lhs, rhs, .. } => match op {
                SvBinaryOp::Eq
                | SvBinaryOp::Neq
                | SvBinaryOp::Lt
                | SvBinaryOp::Le
                | SvBinaryOp::Gt
                | SvBinaryOp::Ge
                | SvBinaryOp::LogAnd
                | SvBinaryOp::LogOr => 1,
                SvBinaryOp::Shl | SvBinaryOp::Shr | SvBinaryOp::AShl | SvBinaryOp::AShr => self
                    .effective_width_for_truncation(
                        lhs,
                        inferred_w,
                        scope,
                        item_prefix,
                        local_consts,
                    ),
                _ => {
                    let lw = self.effective_width_for_truncation(
                        lhs,
                        inferred_w,
                        scope,
                        item_prefix,
                        local_consts,
                    );
                    let rw = self.effective_width_for_truncation(
                        rhs,
                        inferred_w,
                        scope,
                        item_prefix,
                        local_consts,
                    );
                    lw.max(rw)
                }
            },
            SvExpr::Ternary {
                then_expr,
                else_expr,
                ..
            } => {
                let tw = self.effective_width_for_truncation(
                    then_expr,
                    inferred_w,
                    scope,
                    item_prefix,
                    local_consts,
                );
                let ew = self.effective_width_for_truncation(
                    else_expr,
                    inferred_w,
                    scope,
                    item_prefix,
                    local_consts,
                );
                tw.max(ew)
            }
            _ => inferred_w,
        }
    }
    fn elaborate_continuous_assign(
        &mut self,
        lhs: &SvExpr,
        rhs: &SvExpr,
        loc: &SourceLoc,
        item_prefix: &str,
        scope: &ElabScope,
    ) -> Result<(), SvFrontendError> {
        let empty_ssa = BTreeMap::new();
        let (rhs_rtl, rhs_ty) =
            self.lower_expr(rhs, scope, item_prefix, &empty_ssa, &scope.consts)?;
        let eff_rhs_w = self.effective_width_for_truncation(
            rhs,
            rhs_ty.width,
            scope,
            item_prefix,
            &scope.consts,
        );
        let drv_tag = format!("assign@{}", loc);

        match lhs {
            SvExpr::Ident { name, loc: lloc } => {
                let sig = self
                    .resolve_signal(scope, item_prefix, name)
                    .ok_or_else(|| {
                        SvFrontendError::new(
                            "SV_UNDECLARED_IDENT",
                            lloc.clone(),
                            format!("undeclared continuous assign target '{name}'"),
                        )
                    })?;
                if let Some(diag) =
                    check_width_truncation(&sig.canonical, sig.ty.width, eff_rhs_w, loc)
                {
                    self.diagnostics.push(diag);
                }
                self.record_driver(&sig.canonical, &drv_tag, loc);
                let pname = format!("{}__assign_{}", scope.prefix, self.proc_counter);
                self.proc_counter += 1;
                self.rtl.processes.push(RtlProcess {
                    name: pname,
                    sensitivity: Sensitivity::Comb,
                    body: vec![RtlStmt::Assign {
                        lhs: sig.canonical.clone(),
                        rhs: rhs_rtl,
                        nonblocking: false,
                    }],
                });
            }
            SvExpr::Member { base, field, .. } => {
                let if_key = format!("{base}.{field}");
                if let Some(sig) = scope.signals.get(&if_key) {
                    if let Some(diag) =
                        check_width_truncation(&sig.canonical, sig.ty.width, eff_rhs_w, loc)
                    {
                        self.diagnostics.push(diag);
                    }
                    self.record_driver(&sig.canonical, &drv_tag, loc);
                    let pname = format!("{}__assign_{}", scope.prefix, self.proc_counter);
                    self.proc_counter += 1;
                    self.rtl.processes.push(RtlProcess {
                        name: pname,
                        sensitivity: Sensitivity::Comb,
                        body: vec![RtlStmt::Assign {
                            lhs: sig.canonical.clone(),
                            rhs: rhs_rtl,
                            nonblocking: false,
                        }],
                    });
                } else {
                    return Err(SvFrontendError::new(
                        "SV_UNSUPPORTED_LVALUE",
                        loc.clone(),
                        format!("cannot continuously assign packed field '{base}.{field}'; assign whole struct or use always_comb"),
                    ));
                }
            }
            SvExpr::Concat { parts, .. } => {
                // Split `{a, b} = rhs` using a canonical temporary wire
                let mut targets = Vec::new();
                let mut total_w = 0u16;
                for p in parts {
                    let SvExpr::Ident { name, loc: ploc } = p else {
                        return Err(SvFrontendError::new(
                            "SV_UNSUPPORTED_LVALUE",
                            p.loc().clone(),
                            "concatenation assignment targets must be simple signals",
                        ));
                    };
                    let sig = self
                        .resolve_signal(scope, item_prefix, name)
                        .ok_or_else(|| {
                            SvFrontendError::new(
                                "SV_UNDECLARED_IDENT",
                                ploc.clone(),
                                format!("undeclared concat target '{name}'"),
                            )
                        })?;
                    total_w = total_w.saturating_add(sig.ty.width);
                    targets.push((sig.canonical.clone(), sig.ty.width));
                }
                if let Some(diag) = check_width_truncation("{concat}", total_w, eff_rhs_w, loc) {
                    self.diagnostics.push(diag);
                }
                let tmp = self.fresh_tmp(&scope.prefix, total_w, false);
                let mut stmts = vec![RtlStmt::Assign {
                    lhs: tmp.clone(),
                    rhs: rhs_rtl,
                    nonblocking: false,
                }];
                let mut cursor = total_w;
                for (canon, w) in targets {
                    let hi = cursor.saturating_sub(1);
                    cursor = cursor.saturating_sub(w);
                    self.record_driver(&canon, &drv_tag, loc);
                    stmts.push(RtlStmt::Assign {
                        lhs: canon,
                        rhs: RtlExpr::Slice {
                            name: tmp.clone(),
                            hi,
                            lo: cursor,
                        },
                        nonblocking: false,
                    });
                }
                let pname = format!("{}__assign_{}", scope.prefix, self.proc_counter);
                self.proc_counter += 1;
                self.rtl.processes.push(RtlProcess {
                    name: pname,
                    sensitivity: Sensitivity::Comb,
                    body: stmts,
                });
            }
            other => {
                return Err(SvFrontendError::new(
                    "SV_UNSUPPORTED_LVALUE",
                    other.loc().clone(),
                    format!("unsupported continuous assignment LHS {other:?}"),
                ));
            }
        }
        Ok(())
    }

    fn elaborate_process(
        &mut self,
        proc_blk: &SvProcessBlock,
        item_prefix: &str,
        scope: &ElabScope,
    ) -> Result<(), SvFrontendError> {
        // 1. Check unintentional latches in `always_comb`
        if proc_blk.kind == SvProcessKind::AlwaysComb {
            let mut may_assigned = BTreeMap::new();
            collect_assigned_targets(&proc_blk.body, &mut may_assigned);
            let must_assigned = compute_must_assigned(&proc_blk.body);
            for (target, loc) in &may_assigned {
                if !must_assigned.contains(target) {
                    return Err(SvFrontendError::new(
                        "SV_INFERRED_LATCH",
                        loc.clone(),
                        format!(
                            "unintentional latch inferred for '{target}' in always_comb (not assigned on all control paths)"
                        ),
                    ));
                }
            }
        }

        // 2. Determine sensitivity
        let is_comb = match proc_blk.kind {
            SvProcessKind::AlwaysComb | SvProcessKind::AlwaysLatch => true,
            SvProcessKind::AlwaysFf => false,
            SvProcessKind::AlwaysLegacy => proc_blk
                .sensitivity
                .iter()
                .all(|(pos, neg, _)| !*pos && !*neg),
        };

        let sensitivity = if is_comb {
            Sensitivity::Comb
        } else {
            let first = proc_blk.sensitivity.first().ok_or_else(|| {
                SvFrontendError::new(
                    "SV_EMPTY_SENSITIVITY",
                    proc_blk.loc.clone(),
                    "sequential always_ff/always block requires edge sensitivity list",
                )
            })?;
            let clk_canon = self
                .resolve_signal(scope, item_prefix, &first.2)
                .map(|m| m.canonical.clone())
                .unwrap_or_else(|| format!("{}{}", scope.prefix, first.2));
            let async_rst = proc_blk.sensitivity.get(1).map(|(pos, _neg, rsig)| {
                let r_canon = self
                    .resolve_signal(scope, item_prefix, rsig)
                    .map(|m| m.canonical.clone())
                    .unwrap_or_else(|| format!("{}{}", scope.prefix, rsig));
                (r_canon, *pos)
            });
            Sensitivity::Edge {
                clk: clk_canon,
                posedge: first.0 || !first.1,
                async_rst,
            }
        };

        let pname = format!("{}__proc_{}", scope.prefix, self.proc_counter);
        self.proc_counter += 1;
        let drv_tag = format!("{}@{}", pname, proc_blk.loc);

        let mut ssa_env = BTreeMap::new();
        let mut nb_pending = BTreeMap::new();
        let mut local_consts = scope.consts.clone();
        let mut driven_in_proc = BTreeMap::new();

        let body = self.lower_stmts(
            &proc_blk.body,
            scope,
            item_prefix,
            is_comb,
            &mut ssa_env,
            &mut nb_pending,
            &mut local_consts,
            &mut driven_in_proc,
        )?;

        for (canon, loc) in driven_in_proc {
            self.record_driver(&canon, &drv_tag, &loc);
            if !is_comb {
                if let Some(w) = self.rtl.wires.get_mut(&canon) {
                    w.is_reg = true;
                }
            }
        }

        self.rtl.processes.push(RtlProcess {
            name: if proc_blk.kind == SvProcessKind::AlwaysLatch {
                format!("always_latch_{pname}")
            } else {
                pname
            },
            sensitivity,
            body,
        });
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_stmts(
        &mut self,
        stmts: &[SvStmt],
        scope: &ElabScope,
        item_prefix: &str,
        is_comb: bool,
        ssa_env: &mut BTreeMap<String, RtlExpr>,
        nb_pending: &mut BTreeMap<String, RtlExpr>,
        local_consts: &mut BTreeMap<String, SvConstVal>,
        driven: &mut BTreeMap<String, SourceLoc>,
    ) -> Result<Vec<RtlStmt>, SvFrontendError> {
        let mut out = Vec::new();
        for st in stmts {
            match st {
                SvStmt::Assign {
                    lhs,
                    rhs,
                    nonblocking,
                    loc,
                } => {
                    let (rhs_rtl, rhs_ty) =
                        self.lower_expr(rhs, scope, item_prefix, ssa_env, local_consts)?;
                    let eff_rhs_w = self.effective_width_for_truncation(
                        rhs,
                        rhs_ty.width,
                        scope,
                        item_prefix,
                        local_consts,
                    );
                    match lhs {
                        SvExpr::Ident { name, loc: lloc } => {
                            let sig =
                                self.resolve_signal(scope, item_prefix, name)
                                    .ok_or_else(|| {
                                        SvFrontendError::new(
                                            "SV_UNDECLARED_IDENT",
                                            lloc.clone(),
                                            format!("undeclared assignment target '{name}'"),
                                        )
                                    })?;
                            if let Some(diag) =
                                check_width_truncation(&sig.canonical, sig.ty.width, eff_rhs_w, loc)
                            {
                                self.diagnostics.push(diag);
                            }
                            driven
                                .entry(sig.canonical.clone())
                                .or_insert_with(|| loc.clone());
                            if is_comb && !nonblocking {
                                ssa_env.insert(sig.canonical.clone(), rhs_rtl.clone());
                            } else if *nonblocking {
                                nb_pending.insert(sig.canonical.clone(), rhs_rtl.clone());
                            }
                            out.push(RtlStmt::Assign {
                                lhs: sig.canonical.clone(),
                                rhs: rhs_rtl,
                                nonblocking: *nonblocking,
                            });
                        }
                        SvExpr::Member { base, field, .. } => {
                            let if_key = format!("{base}.{field}");
                            if let Some(sig) = scope.signals.get(&if_key) {
                                if let Some(diag) = check_width_truncation(
                                    &sig.canonical,
                                    sig.ty.width,
                                    eff_rhs_w,
                                    loc,
                                ) {
                                    self.diagnostics.push(diag);
                                }
                                driven
                                    .entry(sig.canonical.clone())
                                    .or_insert_with(|| loc.clone());
                                if is_comb && !nonblocking {
                                    ssa_env.insert(sig.canonical.clone(), rhs_rtl.clone());
                                }
                                out.push(RtlStmt::Assign {
                                    lhs: sig.canonical.clone(),
                                    rhs: rhs_rtl,
                                    nonblocking: *nonblocking,
                                });
                            } else {
                                // Packed struct field write: bit-splice into parent word
                                let (canon, f, full_ty) = self.resolve_struct_field(
                                    scope,
                                    item_prefix,
                                    base,
                                    field,
                                    loc,
                                )?;
                                let prev = if *nonblocking {
                                    nb_pending.get(&canon).cloned()
                                } else {
                                    ssa_env.get(&canon).cloned()
                                }
                                .unwrap_or_else(|| RtlExpr::Ident(canon.clone()));
                                let fmask = width_mask(f.width) << f.lsb;
                                let clear_mask = width_mask(full_ty.width) & !fmask;
                                let cleared = RtlExpr::Binary {
                                    op: BinaryOp::And,
                                    lhs: Box::new(prev),
                                    rhs: Box::new(RtlExpr::Const {
                                        value: clear_mask,
                                        width: full_ty.width,
                                    }),
                                };
                                let masked_rhs = RtlExpr::Binary {
                                    op: BinaryOp::And,
                                    lhs: Box::new(rhs_rtl),
                                    rhs: Box::new(RtlExpr::Const {
                                        value: width_mask(f.width),
                                        width: full_ty.width,
                                    }),
                                };
                                let placed = if f.lsb > 0 {
                                    RtlExpr::Binary {
                                        op: BinaryOp::Shl,
                                        lhs: Box::new(masked_rhs),
                                        rhs: Box::new(RtlExpr::Const {
                                            value: u64::from(f.lsb),
                                            width: 16,
                                        }),
                                    }
                                } else {
                                    masked_rhs
                                };
                                let spliced = RtlExpr::Binary {
                                    op: BinaryOp::Or,
                                    lhs: Box::new(cleared),
                                    rhs: Box::new(placed),
                                };
                                driven.entry(canon.clone()).or_insert_with(|| loc.clone());
                                if is_comb && !nonblocking {
                                    ssa_env.insert(canon.clone(), spliced.clone());
                                } else if *nonblocking {
                                    nb_pending.insert(canon.clone(), spliced.clone());
                                }
                                out.push(RtlStmt::Assign {
                                    lhs: canon,
                                    rhs: spliced,
                                    nonblocking: *nonblocking,
                                });
                            }
                        }
                        SvExpr::Index { target, index, .. } => {
                            let SvExpr::Ident { name, loc: tloc } = target.as_ref() else {
                                return Err(SvFrontendError::new(
                                    "SV_UNSUPPORTED_LVALUE",
                                    loc.clone(),
                                    "indexed assignment target must be a named memory or vector",
                                ));
                            };
                            let sig =
                                self.resolve_signal(scope, item_prefix, name)
                                    .ok_or_else(|| {
                                        SvFrontendError::new(
                                            "SV_UNDECLARED_IDENT",
                                            tloc.clone(),
                                            format!("undeclared indexed target '{name}'"),
                                        )
                                    })?;
                            let (addr_rtl, _) =
                                self.lower_expr(index, scope, item_prefix, ssa_env, local_consts)?;
                            if sig.is_memory {
                                driven
                                    .entry(sig.canonical.clone())
                                    .or_insert_with(|| loc.clone());
                                out.push(RtlStmt::MemAssign {
                                    mem: sig.canonical.clone(),
                                    addr: addr_rtl,
                                    rhs: rhs_rtl,
                                    nonblocking: *nonblocking,
                                });
                            } else {
                                // Bit-indexed write `vec[idx] = bit` -> bit-splice
                                let prev = if *nonblocking {
                                    nb_pending.get(&sig.canonical).cloned()
                                } else {
                                    ssa_env.get(&sig.canonical).cloned()
                                }
                                .unwrap_or_else(|| RtlExpr::Ident(sig.canonical.clone()));
                                let bit_mask = RtlExpr::Binary {
                                    op: BinaryOp::Shl,
                                    lhs: Box::new(RtlExpr::Const {
                                        value: 1,
                                        width: sig.ty.width,
                                    }),
                                    rhs: Box::new(addr_rtl.clone()),
                                };
                                let cleared = RtlExpr::Binary {
                                    op: BinaryOp::And,
                                    lhs: Box::new(prev),
                                    rhs: Box::new(RtlExpr::Unary {
                                        op: UnaryOp::BitNot,
                                        expr: Box::new(bit_mask),
                                    }),
                                };
                                let placed = RtlExpr::Binary {
                                    op: BinaryOp::Shl,
                                    lhs: Box::new(RtlExpr::Binary {
                                        op: BinaryOp::And,
                                        lhs: Box::new(rhs_rtl),
                                        rhs: Box::new(RtlExpr::Const { value: 1, width: 1 }),
                                    }),
                                    rhs: Box::new(addr_rtl),
                                };
                                let spliced = RtlExpr::Binary {
                                    op: BinaryOp::Or,
                                    lhs: Box::new(cleared),
                                    rhs: Box::new(placed),
                                };
                                driven
                                    .entry(sig.canonical.clone())
                                    .or_insert_with(|| loc.clone());
                                if is_comb && !nonblocking {
                                    ssa_env.insert(sig.canonical.clone(), spliced.clone());
                                } else if *nonblocking {
                                    nb_pending.insert(sig.canonical.clone(), spliced.clone());
                                }
                                out.push(RtlStmt::Assign {
                                    lhs: sig.canonical.clone(),
                                    rhs: spliced,
                                    nonblocking: *nonblocking,
                                });
                            }
                        }
                        other => {
                            return Err(SvFrontendError::new(
                                "SV_UNSUPPORTED_LVALUE",
                                other.loc().clone(),
                                format!("unsupported procedural assignment target {other:?}"),
                            ));
                        }
                    }
                }
                SvStmt::If {
                    cond,
                    then_body,
                    else_body,
                    ..
                } => {
                    let (cr, _) =
                        self.lower_expr(cond, scope, item_prefix, ssa_env, local_consts)?;
                    let mut then_ssa = ssa_env.clone();
                    let mut else_ssa = ssa_env.clone();
                    let mut then_nb = nb_pending.clone();
                    let mut else_nb = nb_pending.clone();
                    let t_stmts = self.lower_stmts(
                        then_body,
                        scope,
                        item_prefix,
                        is_comb,
                        &mut then_ssa,
                        &mut then_nb,
                        local_consts,
                        driven,
                    )?;
                    let e_stmts = self.lower_stmts(
                        else_body,
                        scope,
                        item_prefix,
                        is_comb,
                        &mut else_ssa,
                        &mut else_nb,
                        local_consts,
                        driven,
                    )?;
                    if is_comb {
                        // Merge SSA environments with ternary muxes
                        let mut keys = BTreeSet::new();
                        for k in then_ssa.keys().chain(else_ssa.keys()) {
                            keys.insert(k.clone());
                        }
                        for k in keys {
                            let tv = then_ssa.get(&k);
                            let ev = else_ssa.get(&k);
                            if tv != ev {
                                let te = tv.cloned().unwrap_or_else(|| RtlExpr::Ident(k.clone()));
                                let ee = ev.cloned().unwrap_or_else(|| RtlExpr::Ident(k.clone()));
                                ssa_env.insert(
                                    k,
                                    RtlExpr::Ternary {
                                        cond: Box::new(cr.clone()),
                                        then_expr: Box::new(te),
                                        else_expr: Box::new(ee),
                                    },
                                );
                            }
                        }
                    }
                    out.push(RtlStmt::If {
                        cond: cr,
                        then_body: t_stmts,
                        else_body: e_stmts,
                    });
                }
                SvStmt::Case {
                    flavor,
                    expr,
                    arms,
                    default,
                    ..
                } => {
                    let (sr, _) =
                        self.lower_expr(expr, scope, item_prefix, ssa_env, local_consts)?;
                    let has_wildcards = !matches!(flavor, SvCaseFlavor::Case)
                        && arms.iter().any(|(lbls, _)| {
                            lbls.iter().any(|e| {
                                matches!(e, SvExpr::Literal { lit, .. } if lit.dont_care_mask != 0)
                            })
                        });
                    if has_wildcards {
                        // Lower `casez`/`casex` with `?`/`z`/`x` wildcards to an exact priority `if`-chain
                        let mut else_chain = if let Some(def_body) = default {
                            let mut d_ssa = ssa_env.clone();
                            let mut d_nb = nb_pending.clone();
                            self.lower_stmts(
                                def_body,
                                scope,
                                item_prefix,
                                is_comb,
                                &mut d_ssa,
                                &mut d_nb,
                                local_consts,
                                driven,
                            )?
                        } else {
                            Vec::new()
                        };
                        for (labels, body) in arms.iter().rev() {
                            let mut a_ssa = ssa_env.clone();
                            let mut a_nb = nb_pending.clone();
                            let b_stmts = self.lower_stmts(
                                body,
                                scope,
                                item_prefix,
                                is_comb,
                                &mut a_ssa,
                                &mut a_nb,
                                local_consts,
                                driven,
                            )?;
                            let mut cond_opt: Option<RtlExpr> = None;
                            for lbl in labels {
                                let eq = if let SvExpr::Literal { lit, .. } = lbl {
                                    let w = lit.width.unwrap_or(32);
                                    let care = width_mask(w) & !lit.dont_care_mask;
                                    let lhs_m = RtlExpr::Binary {
                                        op: BinaryOp::And,
                                        lhs: Box::new(sr.clone()),
                                        rhs: Box::new(RtlExpr::Const {
                                            value: care,
                                            width: w,
                                        }),
                                    };
                                    RtlExpr::Binary {
                                        op: BinaryOp::Eq,
                                        lhs: Box::new(lhs_m),
                                        rhs: Box::new(RtlExpr::Const {
                                            value: lit.value & care,
                                            width: w,
                                        }),
                                    }
                                } else {
                                    let (lr, _) = self.lower_expr(
                                        lbl,
                                        scope,
                                        item_prefix,
                                        ssa_env,
                                        local_consts,
                                    )?;
                                    RtlExpr::Binary {
                                        op: BinaryOp::Eq,
                                        lhs: Box::new(sr.clone()),
                                        rhs: Box::new(lr),
                                    }
                                };
                                cond_opt = Some(match cond_opt {
                                    Some(prev) => RtlExpr::Binary {
                                        op: BinaryOp::LogOr,
                                        lhs: Box::new(prev),
                                        rhs: Box::new(eq),
                                    },
                                    None => eq,
                                });
                            }
                            if let Some(cond) = cond_opt {
                                else_chain = vec![RtlStmt::If {
                                    cond,
                                    then_body: b_stmts,
                                    else_body: else_chain,
                                }];
                            }
                        }
                        out.extend(else_chain);
                    } else {
                        let mut rtl_arms = Vec::with_capacity(arms.len());
                        for (labels, body) in arms {
                            let mut rtl_lbls = Vec::with_capacity(labels.len());
                            for lbl in labels {
                                let (lr, _) = self.lower_expr(
                                    lbl,
                                    scope,
                                    item_prefix,
                                    ssa_env,
                                    local_consts,
                                )?;
                                rtl_lbls.push(lr);
                            }
                            let mut a_ssa = ssa_env.clone();
                            let mut a_nb = nb_pending.clone();
                            let b_stmts = self.lower_stmts(
                                body,
                                scope,
                                item_prefix,
                                is_comb,
                                &mut a_ssa,
                                &mut a_nb,
                                local_consts,
                                driven,
                            )?;
                            rtl_arms.push((rtl_lbls, b_stmts));
                        }
                        let rtl_default = if let Some(def_body) = default {
                            let mut d_ssa = ssa_env.clone();
                            let mut d_nb = nb_pending.clone();
                            self.lower_stmts(
                                def_body,
                                scope,
                                item_prefix,
                                is_comb,
                                &mut d_ssa,
                                &mut d_nb,
                                local_consts,
                                driven,
                            )?
                        } else {
                            Vec::new()
                        };
                        out.push(RtlStmt::Case {
                            expr: sr,
                            arms: rtl_arms,
                            default: rtl_default,
                        });
                    }
                }
                SvStmt::For {
                    init_var,
                    init_expr,
                    cond,
                    step_expr,
                    body,
                    loc,
                } => {
                    let saved = local_consts.get(init_var).copied();
                    let mut v = eval_const_expr_ieee1800(init_expr, local_consts)?;
                    let mut count = 0usize;
                    loop {
                        local_consts.insert(init_var.clone(), v);
                        if eval_const_expr_ieee1800(cond, local_consts)?.bits == 0 {
                            break;
                        }
                        if count >= MAX_GENERATE_ITERS {
                            return Err(SvFrontendError::new(
                                "SV_FOR_LOOP_LIMIT",
                                loc.clone(),
                                format!(
                                    "procedural for loop exceeded {MAX_GENERATE_ITERS} iterations"
                                ),
                            ));
                        }
                        let sub = self.lower_stmts(
                            body,
                            scope,
                            item_prefix,
                            is_comb,
                            ssa_env,
                            nb_pending,
                            local_consts,
                            driven,
                        )?;
                        out.extend(sub);
                        v = eval_const_expr_ieee1800(step_expr, local_consts)?;
                        count += 1;
                    }
                    if let Some(prev) = saved {
                        local_consts.insert(init_var.clone(), prev);
                    } else {
                        local_consts.remove(init_var);
                    }
                }
                SvStmt::Return { loc, .. } => {
                    return Err(SvFrontendError::new(
                        "SV_BAD_RETURN",
                        loc.clone(),
                        "`return` is only valid inside a function or task",
                    ));
                }
            }
        }
        Ok(out)
    }

    fn elaborate_instance(
        &mut self,
        inst: &SvInstanceDecl,
        item_prefix: &str,
        scope: &ElabScope,
    ) -> Result<(), SvFrontendError> {
        let mut overrides = Vec::with_capacity(inst.param_overrides.len());
        for (opt_name, expr) in &inst.param_overrides {
            let cv = eval_const_expr_ieee1800(expr, &scope.consts)?;
            overrides.push((opt_name.clone(), cv));
        }

        let child_ast = self.design.modules.get(&inst.module_name).ok_or_else(|| {
            SvFrontendError::new(
                "SV_UNKNOWN_MODULE",
                inst.loc.clone(),
                format!("unknown instantiated module '{}'", inst.module_name),
            )
        })?;
        let child_ports = child_ast.ports.clone();

        let child_prefix = format!("{}{}{}__", scope.prefix, item_prefix, inst.instance_name);
        let child_port_map = self.elaborate_module(
            &inst.module_name,
            &child_prefix,
            false,
            &overrides,
            &inst.loc,
        )?;

        let empty_ssa = BTreeMap::new();
        let drv_tag = format!("inst_{}@{}", inst.instance_name, inst.loc);

        for (idx, (opt_pname, conn_expr)) in inst.port_conns.iter().enumerate() {
            let port_decl = if let Some(pn) = opt_pname {
                child_ports.iter().find(|p| &p.name == pn).ok_or_else(|| {
                    SvFrontendError::new(
                        "SV_UNKNOWN_PORT",
                        inst.loc.clone(),
                        format!("module '{}' has no port '{pn}'", inst.module_name),
                    )
                })?
            } else {
                child_ports.get(idx).ok_or_else(|| {
                    SvFrontendError::new(
                        "SV_PORT_ARITY",
                        inst.loc.clone(),
                        format!(
                            "too many positional port connections on instance '{}'",
                            inst.instance_name
                        ),
                    )
                })?
            };

            if let Some((if_name, mp_name)) = &port_decl.interface_modport {
                let SvExpr::Ident {
                    name: parent_if, ..
                } = conn_expr
                else {
                    return Err(SvFrontendError::new(
                        "SV_BAD_INTERFACE_CONN",
                        conn_expr.loc().clone(),
                        "interface port connection must name an interface instance/port",
                    ));
                };
                let intf = &self.design.interfaces[if_name];
                let mp = &intf.modports[mp_name];
                for sig_name in intf.signals.keys() {
                    let parent_key = format!("{parent_if}.{sig_name}");
                    let child_key = format!("{}.{sig_name}", port_decl.name);
                    let parent_meta = scope.signals.get(&parent_key).ok_or_else(|| {
                        SvFrontendError::new(
                            "SV_UNDECLARED_IDENT",
                            inst.loc.clone(),
                            format!("undeclared interface signal '{parent_key}'"),
                        )
                    })?;
                    let child_meta = &child_port_map[&child_key];
                    let dir = mp
                        .directions
                        .get(sig_name)
                        .copied()
                        .unwrap_or(PortDir::Input);
                    let (lhs, rhs) = match dir {
                        PortDir::Output => (
                            parent_meta.canonical.clone(),
                            RtlExpr::Ident(child_meta.canonical.clone()),
                        ),
                        _ => (
                            child_meta.canonical.clone(),
                            RtlExpr::Ident(parent_meta.canonical.clone()),
                        ),
                    };
                    self.record_driver(&lhs, &drv_tag, &inst.loc);
                    let pname = format!("{}__port_{}", child_prefix, self.proc_counter);
                    self.proc_counter += 1;
                    self.rtl.processes.push(RtlProcess {
                        name: pname,
                        sensitivity: Sensitivity::Comb,
                        body: vec![RtlStmt::Assign {
                            lhs,
                            rhs,
                            nonblocking: false,
                        }],
                    });
                }
                continue;
            }

            let child_meta = &child_port_map[&port_decl.name];
            match port_decl.dir {
                PortDir::Output => {
                    let SvExpr::Ident {
                        name: target_name,
                        loc: tloc,
                    } = conn_expr
                    else {
                        return Err(SvFrontendError::new(
                            "SV_BAD_OUTPUT_CONN",
                            conn_expr.loc().clone(),
                            "output port connection must be a target signal identifier",
                        ));
                    };
                    let parent_meta = self
                        .resolve_signal(scope, item_prefix, target_name)
                        .ok_or_else(|| {
                            SvFrontendError::new(
                                "SV_UNDECLARED_IDENT",
                                tloc.clone(),
                                format!("undeclared signal '{target_name}' on output port"),
                            )
                        })?;
                    if let Some(diag) = check_width_truncation(
                        &parent_meta.canonical,
                        parent_meta.ty.width,
                        child_meta.ty.width,
                        &inst.loc,
                    ) {
                        self.diagnostics.push(diag);
                    }
                    self.record_driver(&parent_meta.canonical, &drv_tag, &inst.loc);
                    let pname = format!("{}__port_{}", child_prefix, self.proc_counter);
                    self.proc_counter += 1;
                    self.rtl.processes.push(RtlProcess {
                        name: pname,
                        sensitivity: Sensitivity::Comb,
                        body: vec![RtlStmt::Assign {
                            lhs: parent_meta.canonical.clone(),
                            rhs: RtlExpr::Ident(child_meta.canonical.clone()),
                            nonblocking: false,
                        }],
                    });
                }
                PortDir::Input | PortDir::Inout | PortDir::Internal => {
                    let (rhs_rtl, rhs_ty) =
                        self.lower_expr(conn_expr, scope, item_prefix, &empty_ssa, &scope.consts)?;
                    if let Some(diag) = check_width_truncation(
                        &child_meta.canonical,
                        child_meta.ty.width,
                        self.effective_width_for_truncation(
                            conn_expr,
                            rhs_ty.width,
                            scope,
                            item_prefix,
                            &scope.consts,
                        ),
                        &inst.loc,
                    ) {
                        self.diagnostics.push(diag);
                    }
                    self.record_driver(&child_meta.canonical, &drv_tag, &inst.loc);
                    let pname = format!("{}__port_{}", child_prefix, self.proc_counter);
                    self.proc_counter += 1;
                    self.rtl.processes.push(RtlProcess {
                        name: pname,
                        sensitivity: Sensitivity::Comb,
                        body: vec![RtlStmt::Assign {
                            lhs: child_meta.canonical.clone(),
                            rhs: rhs_rtl,
                            nonblocking: false,
                        }],
                    });
                }
            }
        }
        Ok(())
    }
}

fn lvalue_root_name(lhs: &SvExpr) -> Option<String> {
    match lhs {
        SvExpr::Ident { name, .. } => Some(name.clone()),
        SvExpr::Member { base, field, .. } => Some(format!("{base}.{field}")),
        SvExpr::Index { target, .. } | SvExpr::Slice { target, .. } => lvalue_root_name(target),
        _ => None,
    }
}

fn collect_assigned_targets(stmts: &[SvStmt], out: &mut BTreeMap<String, SourceLoc>) {
    for st in stmts {
        match st {
            SvStmt::Assign { lhs, loc, .. } => {
                if let Some(name) = lvalue_root_name(lhs) {
                    out.entry(name).or_insert_with(|| loc.clone());
                }
            }
            SvStmt::If {
                then_body,
                else_body,
                ..
            } => {
                collect_assigned_targets(then_body, out);
                collect_assigned_targets(else_body, out);
            }
            SvStmt::Case { arms, default, .. } => {
                for (_, b) in arms {
                    collect_assigned_targets(b, out);
                }
                if let Some(d) = default {
                    collect_assigned_targets(d, out);
                }
            }
            SvStmt::For { body, .. } => collect_assigned_targets(body, out),
            SvStmt::Return { .. } => {}
        }
    }
}

fn compute_must_assigned(stmts: &[SvStmt]) -> BTreeSet<String> {
    let mut must = BTreeSet::new();
    for st in stmts {
        match st {
            SvStmt::Assign { lhs, .. } => {
                if let Some(name) = lvalue_root_name(lhs) {
                    must.insert(name);
                }
            }
            SvStmt::If {
                then_body,
                else_body,
                ..
            } => {
                if !else_body.is_empty() {
                    let t = compute_must_assigned(then_body);
                    let e = compute_must_assigned(else_body);
                    for s in t.intersection(&e) {
                        must.insert(s.clone());
                    }
                }
            }
            SvStmt::Case {
                qualifier,
                arms,
                default,
                ..
            } => {
                let mut branch_sets = Vec::new();
                for (_, b) in arms {
                    branch_sets.push(compute_must_assigned(b));
                }
                let exhaustive = default.is_some()
                    || matches!(
                        qualifier,
                        SvCaseQualifier::Unique | SvCaseQualifier::Priority
                    );
                if let Some(def_body) = default {
                    branch_sets.push(compute_must_assigned(def_body));
                }
                if exhaustive && !branch_sets.is_empty() {
                    let mut inter = branch_sets[0].clone();
                    for bs in &branch_sets[1..] {
                        inter = inter.intersection(bs).cloned().collect();
                    }
                    must.extend(inter);
                }
            }
            SvStmt::For { .. } | SvStmt::Return { .. } => {}
        }
    }
    must
}

/// Preprocess, parse, elaborate, check latches & multi-drivers, and lower a multi-file
/// IEEE 1364-2005 / IEEE 1800 SystemVerilog project into a verified, optimized `RtlModule`.
pub fn elaborate_sv_project(project: &SvProject) -> Result<SvElaboratedDesign, SvFrontendError> {
    elaborate_sv_project_with_opt(project, &crate::rtl_opt::RtlOptPipelineConfig::default())
}

/// Preprocess, parse, elaborate, check latches & multi-drivers, run the V3-034 word-level RTL
/// optimization pipeline with custom options, and return the verified `SvElaboratedDesign`.
pub fn elaborate_sv_project_with_opt(
    project: &SvProject,
    opt_cfg: &crate::rtl_opt::RtlOptPipelineConfig,
) -> Result<SvElaboratedDesign, SvFrontendError> {
    let ast = parse_sv_project(project)?;
    let top_name = if let Some(top) = &project.top_module {
        if !ast.modules.contains_key(top) {
            return Err(SvFrontendError::new(
                "SV_UNKNOWN_TOP",
                SourceLoc::new("<project>", 1, 1),
                format!("specified top module '{top}' not found in HDL project"),
            ));
        }
        top.clone()
    } else {
        let mut instantiated = BTreeSet::new();
        for m in ast.modules.values() {
            collect_instantiated_modules(&m.items, &mut instantiated);
        }
        ast.modules
            .keys()
            .find(|name| !instantiated.contains(*name))
            .or_else(|| ast.modules.keys().next())
            .cloned()
            .ok_or_else(|| {
                SvFrontendError::new(
                    "SV_NO_MODULES",
                    SourceLoc::new("<project>", 1, 1),
                    "HDL project contains no module declarations",
                )
            })?
    };

    let top_loc = ast.modules[&top_name].loc.clone();
    let mut elab = Elaborator::new(&ast, &top_name);
    elab.elaborate_module(&top_name, "", true, &[], &top_loc)?;
    detect_multidriver_conflicts(&elab.drivers)?;

    for d in &elab.diagnostics {
        elab.rtl
            .warnings
            .push(format!("[{}] {}: {}", d.code, d.loc, d.message));
    }

    let mut module = elab.rtl;
    let opt_report = crate::rtl_opt::run_rtl_opt_pipeline(&mut module, opt_cfg)
        .map_err(|e| SvFrontendError::new(e.code, top_loc.clone(), e.message))?;
    let extracted_fsms = extract_fsms(&module);
    let (inferred_registers, inferred_memories) = infer_registers_and_memories(&module);
    let compile_report = RtlCompileReport {
        module_name: module.name.clone(),
        wire_count: module.wires.len(),
        opt_stats: opt_report.legacy_stats.clone(),
        extracted_fsms,
        inferred_registers,
        inferred_memories,
        warnings: module.warnings.clone(),
    };

    Ok(SvElaboratedDesign {
        top_module: top_name,
        rtl_module: module,
        compile_report,
        opt_report,
        timescale: ast.timescale.clone(),
        diagnostics: elab.diagnostics,
        elaborated_instances: elab.elaborated_instances,
    })
}
fn collect_instantiated_modules(items: &[SvModuleItem], out: &mut BTreeSet<String>) {
    for it in items {
        match it {
            SvModuleItem::Instance(inst) => {
                out.insert(inst.module_name.clone());
            }
            SvModuleItem::GenerateFor { items: sub, .. } => {
                collect_instantiated_modules(sub, out);
            }
            SvModuleItem::GenerateIf {
                then_items,
                else_items,
                ..
            } => {
                collect_instantiated_modules(then_items, out);
                collect_instantiated_modules(else_items, out);
            }
            SvModuleItem::GenerateCase { arms, default, .. } => {
                for (_, b) in arms {
                    collect_instantiated_modules(b, out);
                }
                collect_instantiated_modules(default, out);
            }
            _ => {}
        }
    }
}

/// Convenience entrypoint compiling a single-file SystemVerilog / Verilog-2005 source string.
pub fn compile_sv_to_rtl_ir(
    source: &str,
    top_module: Option<&str>,
) -> Result<SvElaboratedDesign, SvFrontendError> {
    let mut proj = SvProject::single_file("top.sv", source);
    proj.top_module = top_module.map(str::to_string);
    elaborate_sv_project(&proj)
}
