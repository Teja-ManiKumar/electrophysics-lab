//! Clean-room Conflict-Driven Clause Learning (CDCL) SAT Solver, DRAT Proof Verifier,
//! and Tseitin CNF Encoder (`TODO V3-039`).
//!
//! Architecture:
//! - Two-watched-literals (2WL) Boolean Constraint Propagation (BCP) with blocker literals
//! - First-UIP conflict clause learning with recursive Sorensson-Biere clause minimization
//! - Binary-heap EVSIDS variable branching with phase saving
//! - Luby restart schedule and LBD (Literal Block Distance) learned-clause database reduction
//! - Incremental solving with assumptions (`solve_with_assumptions`)
//! - Optional DRAT proof logging and internal fail-closed RUP/RAT DRAT proof verification
//! - Strict fail-closed budget enforcement (`CdclSatResult::UnknownBudgetExhausted`)

use serde::{Deserialize, Serialize};

/// Compact SAT literal encoding: `(var << 1) | (is_negated as u32)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Lit(pub u32);

impl Lit {
    #[inline]
    #[must_use]
    pub const fn new(var: u32, negated: bool) -> Self {
        Self((var << 1) | (negated as u32))
    }

    #[inline]
    #[must_use]
    pub const fn pos(var: u32) -> Self {
        Self(var << 1)
    }

    #[inline]
    #[must_use]
    pub const fn neg(var: u32) -> Self {
        Self((var << 1) | 1)
    }

    #[inline]
    #[must_use]
    pub const fn var(self) -> usize {
        (self.0 >> 1) as usize
    }

    #[inline]
    #[must_use]
    pub const fn var_u32(self) -> u32 {
        self.0 >> 1
    }

    #[inline]
    #[must_use]
    pub const fn is_neg(self) -> bool {
        (self.0 & 1) != 0
    }

    #[inline]
    #[must_use]
    pub const fn invert(self) -> Self {
        Self(self.0 ^ 1)
    }

    /// Convert to 1-based signed DIMACS literal (`+v` or `-v`).
    #[inline]
    #[must_use]
    pub const fn to_dimacs(self) -> i32 {
        let v = (self.0 >> 1) as i32 + 1;
        if self.is_neg() {
            -v
        } else {
            v
        }
    }

    /// Construct from a non-zero 1-based signed DIMACS literal.
    #[inline]
    #[must_use]
    pub const fn from_dimacs(d: i32) -> Self {
        let neg = d < 0;
        let v = d.unsigned_abs().saturating_sub(1);
        Self::new(v, neg)
    }
}

/// Configuration for the CDCL SAT solver.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CdclConfig {
    /// Hard conflict budget (`0` = fail immediately on first conflict).
    pub max_conflicts: u64,
    /// Hard decision budget.
    pub max_decisions: u64,
    /// Base restart unit for Luby schedule (in conflicts).
    pub luby_unit: u64,
    /// EVSIDS variable decay factor in `(0.5, 1.0)`.
    pub var_decay: f64,
    /// Enable DRAT proof-trace logging (valid for assumption-free solves).
    pub record_drat: bool,
    /// Maximum learned clauses before LBD database reduction triggers.
    pub max_learnt_clauses: usize,
}

impl Default for CdclConfig {
    fn default() -> Self {
        Self {
            max_conflicts: 250_000,
            max_decisions: 2_000_000,
            luby_unit: 64,
            var_decay: 0.95,
            record_drat: false,
            max_learnt_clauses: 16_384,
        }
    }
}

/// Runtime telemetry reported by every CDCL SAT call.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CdclStats {
    pub num_vars: usize,
    pub original_clauses: usize,
    pub learned_clauses: u64,
    pub deleted_clauses: u64,
    pub decisions: u64,
    pub propagations: u64,
    pub conflicts: u64,
    pub restarts: u64,
}

/// One step in a DRAT (Deletion Resolution Asymmetric Tautology) UNSAT proof trace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DratStep {
    Add(Vec<Lit>),
    Delete(Vec<Lit>),
}

/// Recorded DRAT proof trace plus DIMACS-compatible text formatter.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DratProof {
    pub steps: Vec<DratStep>,
}

impl DratProof {
    /// Serialize into standard ASCII DRAT proof format (`d ... 0` for deletions, `... 0` for additions).
    #[must_use]
    pub fn to_drat_text(&self) -> String {
        let mut out = String::new();
        for step in &self.steps {
            match step {
                DratStep::Add(lits) => {
                    for l in lits {
                        out.push_str(&format!("{} ", l.to_dimacs()));
                    }
                    out.push_str("0\n");
                }
                DratStep::Delete(lits) => {
                    out.push_str("d ");
                    for l in lits {
                        out.push_str(&format!("{} ", l.to_dimacs()));
                    }
                    out.push_str("0\n");
                }
            }
        }
        out
    }
}

/// Outcome of a CDCL SAT solve.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CdclSatResult {
    /// Satisfiable with complete Boolean model (`model[v]` for variable `v`).
    Sat { model: Vec<bool>, stats: CdclStats },
    /// Unsatisfiable with optional DRAT proof trace.
    Unsat {
        stats: CdclStats,
        drat_proof: Option<DratProof>,
    },
    /// Fail-closed budget exhaustion: never falsely reports UNSAT/PROVEN.
    UnknownBudgetExhausted { reason: String, stats: CdclStats },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Val {
    Unassigned,
    True,
    False,
}

#[derive(Debug, Clone)]
struct Clause {
    lits: Vec<Lit>,
    learnt: bool,
    lbd: u32,
    deleted: bool,
}

#[derive(Debug, Clone, Copy)]
struct WatchEntry {
    blocker: Lit,
    clause_idx: usize,
}

/// Binary max-heap keyed by EVSIDS `activity[var]` with O(1) membership / index lookup.
#[derive(Debug, Clone)]
struct VarHeap {
    heap: Vec<usize>,
    pos: Vec<usize>,
}

const NOT_IN_HEAP: usize = usize::MAX;

impl VarHeap {
    fn new() -> Self {
        Self {
            heap: Vec::new(),
            pos: Vec::new(),
        }
    }

    fn ensure_var(&mut self, var: usize, activity: &[f64]) {
        if var >= self.pos.len() {
            self.pos.resize(var + 1, NOT_IN_HEAP);
        }
        if self.pos[var] == NOT_IN_HEAP {
            let idx = self.heap.len();
            self.heap.push(var);
            self.pos[var] = idx;
            self.sift_up(idx, activity);
        }
    }

    fn insert(&mut self, var: usize, activity: &[f64]) {
        if var < self.pos.len() && self.pos[var] != NOT_IN_HEAP {
            return;
        }
        self.ensure_var(var, activity);
    }

    fn increase_key(&mut self, var: usize, activity: &[f64]) {
        if var < self.pos.len() && self.pos[var] != NOT_IN_HEAP {
            self.sift_up(self.pos[var], activity);
        }
    }

    fn pop_max(&mut self, activity: &[f64]) -> Option<usize> {
        let top = *self.heap.first()?;
        let last = self.heap.pop().expect("heap non-empty");
        self.pos[top] = NOT_IN_HEAP;
        if !self.heap.is_empty() {
            self.heap[0] = last;
            self.pos[last] = 0;
            self.sift_down(0, activity);
        }
        Some(top)
    }

    fn sift_up(&mut self, mut idx: usize, activity: &[f64]) {
        let v = self.heap[idx];
        let act = activity[v];
        while idx > 0 {
            let parent = (idx - 1) >> 1;
            let pv = self.heap[parent];
            if activity[pv] >= act {
                break;
            }
            self.heap[idx] = pv;
            self.pos[pv] = idx;
            idx = parent;
        }
        self.heap[idx] = v;
        self.pos[v] = idx;
    }

    fn sift_down(&mut self, mut idx: usize, activity: &[f64]) {
        let n = self.heap.len();
        let v = self.heap[idx];
        let act = activity[v];
        loop {
            let left = (idx << 1) + 1;
            if left >= n {
                break;
            }
            let right = left + 1;
            let mut best = left;
            if right < n && activity[self.heap[right]] > activity[self.heap[left]] {
                best = right;
            }
            let bv = self.heap[best];
            if activity[bv] <= act {
                break;
            }
            self.heap[idx] = bv;
            self.pos[bv] = idx;
            idx = best;
        }
        self.heap[idx] = v;
        self.pos[v] = idx;
    }
}

/// Exact Luby sequence `luby(i)` for 1-based restart index `i >= 1`: 1, 1, 2, 1, 1, 2, 4, ...
#[must_use]
pub fn luby(mut i: u64) -> u64 {
    let mut size = 1u64;
    let mut seq = 0u32;
    while size < i + 1 {
        seq += 1;
        size = 2 * size + 1;
    }
    while size - 1 != i {
        size = (size - 1) >> 1;
        seq -= 1;
        i %= size;
    }
    1u64 << seq
}

/// Clean-room incremental CDCL SAT solver.
#[derive(Debug, Clone)]
pub struct CdclSolver {
    config: CdclConfig,
    num_vars: usize,
    clauses: Vec<Clause>,
    watches: Vec<Vec<WatchEntry>>,
    assigns: Vec<Val>,
    level: Vec<u32>,
    reason: Vec<Option<usize>>,
    saved_phase: Vec<bool>,
    activity: Vec<f64>,
    var_inc: f64,
    heap: VarHeap,
    trail: Vec<Lit>,
    trail_lim: Vec<usize>,
    qhead: usize,
    seen: Vec<bool>,
    lbd_mark: Vec<u32>,
    lbd_stamp: u32,
    ok: bool,
    learnt_active: usize,
    stats: CdclStats,
    drat: DratProof,
}

impl CdclSolver {
    #[must_use]
    pub fn new(config: CdclConfig) -> Self {
        Self {
            config,
            num_vars: 0,
            clauses: Vec::new(),
            watches: Vec::new(),
            assigns: Vec::new(),
            level: Vec::new(),
            reason: Vec::new(),
            saved_phase: Vec::new(),
            activity: Vec::new(),
            var_inc: 1.0,
            heap: VarHeap::new(),
            trail: Vec::new(),
            trail_lim: Vec::new(),
            qhead: 0,
            seen: Vec::new(),
            lbd_mark: Vec::new(),
            lbd_stamp: 0,
            ok: true,
            learnt_active: 0,
            stats: CdclStats::default(),
            drat: DratProof::default(),
        }
    }

    /// Allocate a fresh Boolean variable and return its 0-based index.
    pub fn new_var(&mut self) -> u32 {
        let v = self.num_vars;
        self.num_vars += 1;
        self.watches.push(Vec::new());
        self.watches.push(Vec::new());
        self.assigns.push(Val::Unassigned);
        self.level.push(0);
        self.reason.push(None);
        self.saved_phase.push(false);
        self.activity.push(0.0);
        self.seen.push(false);
        self.lbd_mark.push(0);
        self.heap.ensure_var(v, &self.activity);
        self.stats.num_vars = self.num_vars;
        v as u32
    }

    /// Ensure variables `0..=max_var` exist.
    pub fn ensure_vars(&mut self, count: usize) {
        while self.num_vars < count {
            self.new_var();
        }
    }

    #[inline]
    #[must_use]
    pub fn num_vars(&self) -> usize {
        self.num_vars
    }

    #[inline]
    #[must_use]
    pub fn is_trivially_unsat(&self) -> bool {
        !self.ok
    }

    #[inline]
    fn decision_level(&self) -> u32 {
        self.trail_lim.len() as u32
    }

    #[inline]
    fn lit_val(&self, lit: Lit) -> Val {
        match self.assigns[lit.var()] {
            Val::Unassigned => Val::Unassigned,
            Val::True => {
                if lit.is_neg() {
                    Val::False
                } else {
                    Val::True
                }
            }
            Val::False => {
                if lit.is_neg() {
                    Val::True
                } else {
                    Val::False
                }
            }
        }
    }

    /// Add an original CNF clause (deduplicates literals and discards tautologies).
    /// Returns `false` if the clause immediately renders the formula UNSAT at level 0.
    pub fn add_clause(&mut self, raw_lits: &[Lit]) -> bool {
        if !self.ok {
            return false;
        }
        if self.decision_level() > 0 {
            self.backtrack(0);
        }
        let max_v = raw_lits.iter().map(|l| l.var() + 1).max().unwrap_or(0);
        self.ensure_vars(max_v);

        let mut lits = raw_lits.to_vec();
        lits.sort_unstable();
        let mut dedup: Vec<Lit> = Vec::with_capacity(lits.len());
        let mut prev: Option<Lit> = None;
        for l in lits {
            if let Some(p) = prev {
                if p == l {
                    continue;
                }
                if p == l.invert() {
                    // Tautology (x | !x): always satisfied
                    return true;
                }
            }
            prev = Some(l);
            match self.lit_val(l) {
                Val::True => return true,
                Val::False => continue,
                Val::Unassigned => dedup.push(l),
            }
        }

        self.stats.original_clauses += 1;

        match dedup.len() {
            0 => {
                self.ok = false;
                if self.config.record_drat {
                    self.drat.steps.push(DratStep::Add(Vec::new()));
                }
                false
            }
            1 => {
                let unit = dedup[0];
                if !self.enqueue(unit, None) {
                    self.ok = false;
                    if self.config.record_drat {
                        self.drat.steps.push(DratStep::Add(Vec::new()));
                    }
                    return false;
                }
                if self.propagate().is_some() {
                    self.ok = false;
                    if self.config.record_drat {
                        self.drat.steps.push(DratStep::Add(Vec::new()));
                    }
                    return false;
                }
                true
            }
            _ => {
                let cidx = self.clauses.len();
                let l0 = dedup[0];
                let l1 = dedup[1];
                self.clauses.push(Clause {
                    lits: dedup,
                    learnt: false,
                    lbd: 0,
                    deleted: false,
                });
                self.watches[l0.0 as usize].push(WatchEntry {
                    blocker: l1,
                    clause_idx: cidx,
                });
                self.watches[l1.0 as usize].push(WatchEntry {
                    blocker: l0,
                    clause_idx: cidx,
                });
                true
            }
        }
    }

    #[inline]
    fn enqueue(&mut self, lit: Lit, reason: Option<usize>) -> bool {
        match self.lit_val(lit) {
            Val::True => true,
            Val::False => false,
            Val::Unassigned => {
                let v = lit.var();
                self.assigns[v] = if lit.is_neg() { Val::False } else { Val::True };
                self.level[v] = self.decision_level();
                self.reason[v] = reason;
                self.trail.push(lit);
                true
            }
        }
    }

    #[inline]
    fn new_decision_level(&mut self) {
        self.trail_lim.push(self.trail.len());
    }

    fn backtrack(&mut self, target_level: u32) {
        let tgt = target_level as usize;
        if self.trail_lim.len() <= tgt {
            return;
        }
        let lim = self.trail_lim[tgt];
        while self.trail.len() > lim {
            let lit = self.trail.pop().expect("trail above lim");
            let v = lit.var();
            self.saved_phase[v] = !lit.is_neg();
            self.assigns[v] = Val::Unassigned;
            self.reason[v] = None;
            self.level[v] = 0;
            self.heap.insert(v, &self.activity);
        }
        self.trail_lim.truncate(tgt);
        self.qhead = lim;
    }

    /// Two-watched-literals BCP unit propagation. Returns `Some(conflict_clause_idx)` on conflict.
    fn propagate(&mut self) -> Option<usize> {
        let mut conflict: Option<usize> = None;
        while self.qhead < self.trail.len() {
            let p = self.trail[self.qhead];
            self.qhead += 1;
            self.stats.propagations += 1;

            let false_lit = p.invert();
            let widx = false_lit.0 as usize;
            let mut ws = std::mem::take(&mut self.watches[widx]);
            let mut i = 0usize;
            let mut j = 0usize;

            while i < ws.len() {
                let entry = ws[i];
                i += 1;

                // Fast path: blocker literal is already true
                if self.lit_val(entry.blocker) == Val::True {
                    ws[j] = entry;
                    j += 1;
                    continue;
                }

                let cidx = entry.clause_idx;
                if self.clauses[cidx].deleted {
                    continue;
                }

                // Ensure `false_lit` sits at `lits[1]`
                if self.clauses[cidx].lits[0] == false_lit {
                    self.clauses[cidx].lits.swap(0, 1);
                }
                let first = self.clauses[cidx].lits[0];
                if first != entry.blocker && self.lit_val(first) == Val::True {
                    ws[j] = WatchEntry {
                        blocker: first,
                        clause_idx: cidx,
                    };
                    j += 1;
                    continue;
                }

                // Scan `lits[2..]` for a non-false replacement watch
                let mut found_replacement = None;
                let clen = self.clauses[cidx].lits.len();
                for k in 2..clen {
                    let cand = self.clauses[cidx].lits[k];
                    if self.lit_val(cand) != Val::False {
                        found_replacement = Some((k, cand));
                        break;
                    }
                }

                if let Some((k, cand)) = found_replacement {
                    self.clauses[cidx].lits.swap(1, k);
                    self.watches[cand.0 as usize].push(WatchEntry {
                        blocker: first,
                        clause_idx: cidx,
                    });
                    continue;
                }

                // No replacement found: keep watch on `false_lit`
                ws[j] = WatchEntry {
                    blocker: first,
                    clause_idx: cidx,
                };
                j += 1;

                if self.lit_val(first) == Val::False {
                    // Conflict! Preserve remaining unchecked watches and abort BCP
                    conflict = Some(cidx);
                    while i < ws.len() {
                        ws[j] = ws[i];
                        j += 1;
                        i += 1;
                    }
                    self.qhead = self.trail.len();
                    break;
                } else {
                    // Unit propagation of `first`
                    let _ = self.enqueue(first, Some(cidx));
                }
            }

            ws.truncate(j);
            self.watches[widx] = ws;
        }
        conflict
    }

    fn bump_var_activity(&mut self, var: usize) {
        self.activity[var] += self.var_inc;
        if self.activity[var] > 1e100 {
            for a in &mut self.activity {
                *a *= 1e-100;
            }
            self.var_inc *= 1e-100;
        }
        self.heap.increase_key(var, &self.activity);
    }

    fn decay_var_activity(&mut self) {
        let decay = self.config.var_decay.clamp(0.5, 0.999);
        self.var_inc /= decay;
    }

    fn compute_lbd(&mut self, lits: &[Lit]) -> u32 {
        self.lbd_stamp = self.lbd_stamp.wrapping_add(1);
        if self.lbd_stamp == 0 {
            self.lbd_mark.fill(0);
            self.lbd_stamp = 1;
        }
        let stamp = self.lbd_stamp;
        let mut lbd = 0u32;
        for &l in lits {
            let lv = self.level[l.var()] as usize;
            if lv == 0 {
                continue;
            }
            if lv < self.lbd_mark.len() && self.lbd_mark[lv] != stamp {
                self.lbd_mark[lv] = stamp;
                lbd += 1;
            }
        }
        lbd.max(1)
    }

    /// Recursive Sorensson-Biere conflict clause minimization check for literal `lit`.
    fn lit_redundant(&self, lit: Lit, abstract_levels: u64, memo: &mut Vec<usize>) -> bool {
        let mut stack = vec![lit.var()];
        let top_mark = memo.len();
        while let Some(v) = stack.pop() {
            let Some(r_cidx) = self.reason[v] else {
                // Decision literal: cannot be eliminated
                memo.truncate(top_mark);
                return false;
            };
            let cl = &self.clauses[r_cidx];
            for &q in cl.lits.iter().skip(1) {
                let qv = q.var();
                let qlv = self.level[qv];
                if qlv == 0 || self.seen[qv] || memo.contains(&qv) {
                    continue;
                }
                let bit = 1u64 << (qlv & 63);
                if self.reason[qv].is_some() && (abstract_levels & bit) != 0 {
                    memo.push(qv);
                    stack.push(qv);
                } else {
                    memo.truncate(top_mark);
                    return false;
                }
            }
        }
        true
    }

    /// First-UIP conflict analysis with recursive clause minimization.
    /// Returns `(learnt_clause, backtrack_level, lbd)`.
    fn analyze_conflict(&mut self, mut confl: usize) -> (Vec<Lit>, u32, u32) {
        let dl = self.decision_level();
        let mut learnt: Vec<Lit> = vec![Lit(0)];
        let mut path_c = 0usize;
        let mut p_lit: Option<Lit> = None;
        let mut index = self.trail.len();
        let mut to_clear: Vec<usize> = Vec::new();

        loop {
            let cl_lits = self.clauses[confl].lits.clone();
            for &q in &cl_lits {
                if p_lit == Some(q) {
                    continue;
                }
                let v = q.var();
                if !self.seen[v] && self.level[v] > 0 {
                    self.seen[v] = true;
                    to_clear.push(v);
                    self.bump_var_activity(v);
                    if self.level[v] == dl {
                        path_c += 1;
                    } else {
                        learnt.push(q);
                    }
                }
            }

            // Walk backward on trail to find next seen literal at current decision level
            loop {
                index -= 1;
                if self.seen[self.trail[index].var()] {
                    break;
                }
            }
            let p = self.trail[index];
            self.seen[p.var()] = false;
            path_c -= 1;

            if path_c == 0 {
                learnt[0] = p.invert();
                break;
            }
            confl = self.reason[p.var()].expect("non-UIP literal at current level has reason");
            p_lit = Some(p);
        }

        // Recursive clause minimization over learnt[1..]
        let mut abstract_levels = 0u64;
        for &l in learnt.iter().skip(1) {
            abstract_levels |= 1u64 << (self.level[l.var()] & 63);
        }
        let mut minimized = Vec::with_capacity(learnt.len());
        minimized.push(learnt[0]);
        let mut memo = Vec::new();
        for &l in learnt.iter().skip(1) {
            memo.clear();
            if self.reason[l.var()].is_none() || !self.lit_redundant(l, abstract_levels, &mut memo)
            {
                minimized.push(l);
            }
        }
        learnt = minimized;

        for v in to_clear {
            self.seen[v] = false;
        }

        // Determine backtrack level and place highest-level literal at `learnt[1]`
        let bt_level = if learnt.len() == 1 {
            0
        } else {
            let mut max_i = 1usize;
            let mut max_lv = self.level[learnt[1].var()];
            for i in 2..learnt.len() {
                let lv = self.level[learnt[i].var()];
                if lv > max_lv {
                    max_lv = lv;
                    max_i = i;
                }
            }
            learnt.swap(1, max_i);
            max_lv
        };

        let lbd = self.compute_lbd(&learnt);
        (learnt, bt_level, lbd)
    }

    /// Reduce learned clause database by deleting high-LBD unlocked clauses.
    fn reduce_clause_db(&mut self) {
        let mut locked = vec![false; self.clauses.len()];
        for &r in &self.reason {
            if let Some(cidx) = r {
                if cidx < locked.len() {
                    locked[cidx] = true;
                }
            }
        }
        let mut candidates: Vec<(u32, usize, usize)> = Vec::new();
        for (idx, c) in self.clauses.iter().enumerate() {
            if c.learnt && !c.deleted && !locked[idx] && c.lbd > 2 {
                candidates.push((c.lbd, c.lits.len(), idx));
            }
        }
        // Delete worst half (highest LBD, longest length)
        candidates.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        let remove_count = candidates.len() / 2;
        for &(_, _, idx) in candidates.iter().take(remove_count) {
            self.clauses[idx].deleted = true;
            self.learnt_active = self.learnt_active.saturating_sub(1);
            self.stats.deleted_clauses += 1;
            if self.config.record_drat {
                self.drat
                    .steps
                    .push(DratStep::Delete(self.clauses[idx].lits.clone()));
            }
        }
    }

    fn pick_branch_lit(&mut self) -> Option<Lit> {
        while let Some(v) = self.heap.pop_max(&self.activity) {
            if self.assigns[v] == Val::Unassigned {
                let phase = self.saved_phase[v];
                return Some(Lit::new(v as u32, !phase));
            }
        }
        None
    }

    /// Solve the current clause database with no assumptions.
    pub fn solve(&mut self) -> CdclSatResult {
        self.solve_with_assumptions(&[])
    }

    /// Solve the current clause database under temporary unit `assumptions`.
    /// Leaves the solver backtracked to level 0 for incremental reuse.
    pub fn solve_with_assumptions(&mut self, assumptions: &[Lit]) -> CdclSatResult {
        if !self.ok {
            return CdclSatResult::Unsat {
                stats: self.stats.clone(),
                drat_proof: self.config.record_drat.then(|| self.drat.clone()),
            };
        }

        let max_v = assumptions.iter().map(|l| l.var() + 1).max().unwrap_or(0);
        self.ensure_vars(max_v);
        if self.decision_level() > 0 {
            self.backtrack(0);
        }

        let mut restart_idx = 1u64;
        let mut next_restart = self
            .stats
            .conflicts
            .saturating_add(luby(restart_idx).saturating_mul(self.config.luby_unit.max(1)));
        let start_conflicts = self.stats.conflicts;
        let start_decisions = self.stats.decisions;
        let use_drat = self.config.record_drat && assumptions.is_empty();

        loop {
            if let Some(confl) = self.propagate() {
                self.stats.conflicts += 1;

                if self.decision_level() == 0 {
                    self.ok = false;
                    if use_drat {
                        self.drat.steps.push(DratStep::Add(Vec::new()));
                    }
                    return CdclSatResult::Unsat {
                        stats: self.stats.clone(),
                        drat_proof: use_drat.then(|| self.drat.clone()),
                    };
                }

                if self.stats.conflicts.saturating_sub(start_conflicts) > self.config.max_conflicts
                {
                    self.backtrack(0);
                    return CdclSatResult::UnknownBudgetExhausted {
                        reason: format!(
                            "conflict budget exhausted ({} > max {})",
                            self.stats.conflicts.saturating_sub(start_conflicts),
                            self.config.max_conflicts
                        ),
                        stats: self.stats.clone(),
                    };
                }

                let (learnt, bt_level, lbd) = self.analyze_conflict(confl);
                if use_drat {
                    self.drat.steps.push(DratStep::Add(learnt.clone()));
                }
                self.backtrack(bt_level);

                if learnt.len() == 1 {
                    let u = learnt[0];
                    if !self.enqueue(u, None) {
                        self.ok = false;
                        if use_drat {
                            self.drat.steps.push(DratStep::Add(Vec::new()));
                        }
                        return CdclSatResult::Unsat {
                            stats: self.stats.clone(),
                            drat_proof: use_drat.then(|| self.drat.clone()),
                        };
                    }
                } else {
                    let cidx = self.clauses.len();
                    let l0 = learnt[0];
                    let l1 = learnt[1];
                    self.clauses.push(Clause {
                        lits: learnt,
                        learnt: true,
                        lbd,
                        deleted: false,
                    });
                    self.watches[l0.0 as usize].push(WatchEntry {
                        blocker: l1,
                        clause_idx: cidx,
                    });
                    self.watches[l1.0 as usize].push(WatchEntry {
                        blocker: l0,
                        clause_idx: cidx,
                    });
                    self.learnt_active += 1;
                    self.stats.learned_clauses += 1;
                    let _ = self.enqueue(l0, Some(cidx));
                }
                self.decay_var_activity();
            } else {
                // No conflict: check restart and clause-DB reduction
                if self.stats.conflicts >= next_restart && self.decision_level() > 0 {
                    self.backtrack(0);
                    self.stats.restarts += 1;
                    restart_idx += 1;
                    next_restart = self.stats.conflicts.saturating_add(
                        luby(restart_idx).saturating_mul(self.config.luby_unit.max(1)),
                    );
                }

                if self.learnt_active > self.config.max_learnt_clauses {
                    self.reduce_clause_db();
                }

                // First enforce incremental assumptions at levels 1..=assumptions.len()
                let mut assumption_conflict = false;
                while (self.decision_level() as usize) < assumptions.len() {
                    let a = assumptions[self.decision_level() as usize];
                    match self.lit_val(a) {
                        Val::True => {
                            self.new_decision_level();
                        }
                        Val::False => {
                            assumption_conflict = true;
                            break;
                        }
                        Val::Unassigned => {
                            self.new_decision_level();
                            let _ = self.enqueue(a, None);
                            break;
                        }
                    }
                }
                if assumption_conflict {
                    self.backtrack(0);
                    return CdclSatResult::Unsat {
                        stats: self.stats.clone(),
                        drat_proof: None,
                    };
                }
                if self.qhead < self.trail.len() {
                    continue;
                }

                // Standard EVSIDS decision
                if self.stats.decisions.saturating_sub(start_decisions) >= self.config.max_decisions
                {
                    self.backtrack(0);
                    return CdclSatResult::UnknownBudgetExhausted {
                        reason: format!(
                            "decision budget exhausted ({} >= max {})",
                            self.stats.decisions.saturating_sub(start_decisions),
                            self.config.max_decisions
                        ),
                        stats: self.stats.clone(),
                    };
                }

                match self.pick_branch_lit() {
                    Some(lit) => {
                        self.stats.decisions += 1;
                        self.new_decision_level();
                        let _ = self.enqueue(lit, None);
                    }
                    None => {
                        // All variables assigned without conflict -> SAT!
                        let model: Vec<bool> =
                            self.assigns.iter().map(|&v| v == Val::True).collect();
                        self.backtrack(0);
                        return CdclSatResult::Sat {
                            model,
                            stats: self.stats.clone(),
                        };
                    }
                }
            }
        }
    }
}

/// Verify a candidate SAT model satisfies every clause in `clauses`.
#[must_use]
pub fn verify_cnf_model(clauses: &[Vec<Lit>], model: &[bool]) -> bool {
    clauses.iter().all(|cl| {
        cl.iter().any(|&l| {
            let v = l.var();
            let b = model.get(v).copied().unwrap_or(false);
            b ^ l.is_neg()
        })
    })
}

/// Internal fail-closed DRAT (RUP + RAT) proof verifier for UNSAT proofs.
///
/// Validates every `DratStep::Add` via Reverse Unit Propagation (RUP) or Resolution
/// Asymmetric Tautology (RAT) against the active clause set, applies `DratStep::Delete`,
/// and requires the empty clause `[]` to be derived legitimately.
pub fn verify_drat_proof(original_clauses: &[Vec<Lit>], proof: &DratProof) -> Result<(), String> {
    let mut active: Vec<Vec<Lit>> = original_clauses.to_vec();
    let mut max_var = original_clauses
        .iter()
        .flat_map(|c| c.iter())
        .map(|l| l.var())
        .max()
        .unwrap_or(0);
    for step in &proof.steps {
        let lits = match step {
            DratStep::Add(l) | DratStep::Delete(l) => l,
        };
        for l in lits {
            max_var = max_var.max(l.var());
        }
    }
    let nvars = max_var + 1;

    // Check RUP: assuming `!l` for all `l in clause`, does unit propagation over `active` derive conflict?
    let check_rup = |clauses: &[Vec<Lit>], clause: &[Lit]| -> bool {
        let mut assign = vec![0i8; nvars]; // 0 = unassigned, +1 = true, -1 = false
        let eval_lit = |assign: &[i8], l: Lit| -> i8 {
            let v = assign[l.var()];
            if l.is_neg() {
                -v
            } else {
                v
            }
        };

        // Negate every literal in `clause`
        for &l in clause {
            let neg_l = l.invert();
            let cur = eval_lit(&assign, neg_l);
            if cur == -1 {
                // Tautology in clause -> trivially RUP
                return true;
            }
            assign[neg_l.var()] = if neg_l.is_neg() { -1 } else { 1 };
        }

        // Fixed-point unit propagation
        loop {
            let mut propagated = false;
            for cl in clauses {
                let mut sat = false;
                let mut unassigned_cnt = 0usize;
                let mut last_unassigned = Lit(0);
                for &l in cl {
                    match eval_lit(&assign, l) {
                        1 => {
                            sat = true;
                            break;
                        }
                        0 => {
                            unassigned_cnt += 1;
                            last_unassigned = l;
                        }
                        _ => {}
                    }
                }
                if sat {
                    continue;
                }
                if unassigned_cnt == 0 {
                    return true; // Conflict derived -> RUP verified!
                }
                if unassigned_cnt == 1 {
                    assign[last_unassigned.var()] = if last_unassigned.is_neg() { -1 } else { 1 };
                    propagated = true;
                }
            }
            if !propagated {
                return false;
            }
        }
    };

    let mut derived_empty = false;
    for (step_idx, step) in proof.steps.iter().enumerate() {
        match step {
            DratStep::Add(cl) => {
                if !check_rup(&active, cl) {
                    // Fallback to RAT check on pivot `cl[0]` if non-empty
                    let mut rat_ok = false;
                    if let Some(&pivot) = cl.first() {
                        let neg_pivot = pivot.invert();
                        rat_ok = true;
                        for other in &active {
                            if !other.contains(&neg_pivot) {
                                continue;
                            }
                            let mut resolvent: Vec<Lit> = cl.clone();
                            for &ol in other {
                                if ol != neg_pivot {
                                    resolvent.push(ol);
                                }
                            }
                            // Check tautology or RUP
                            let is_taut = resolvent.iter().any(|l| resolvent.contains(&l.invert()));
                            if !is_taut && !check_rup(&active, &resolvent) {
                                rat_ok = false;
                                break;
                            }
                        }
                    }
                    if !rat_ok {
                        return Err(format!(
                            "DRAT verification failed at step {step_idx}: clause {:?} is neither RUP nor RAT",
                            cl
                        ));
                    }
                }
                if cl.is_empty() {
                    derived_empty = true;
                    break;
                }
                active.push(cl.clone());
            }
            DratStep::Delete(cl) => {
                let mut target = cl.clone();
                target.sort_unstable();
                if let Some(pos) = active.iter().position(|c| {
                    if c.len() != target.len() {
                        return false;
                    }
                    let mut s = c.clone();
                    s.sort_unstable();
                    s == target
                }) {
                    active.swap_remove(pos);
                }
            }
        }
    }

    if !derived_empty {
        return Err("DRAT proof did not derive the empty clause".into());
    }
    Ok(())
}

/// Tseitin CNF builder wrapping `CdclSolver` with standard Boolean gate encodings
/// and optional original-clause retention for DRAT proof verification.
#[derive(Debug, Clone)]
pub struct TseitinEncoder {
    pub solver: CdclSolver,
    pub original_clauses: Vec<Vec<Lit>>,
    retain_clauses: bool,
}

impl TseitinEncoder {
    #[must_use]
    pub fn new(config: CdclConfig) -> Self {
        let retain = config.record_drat;
        Self {
            solver: CdclSolver::new(config),
            original_clauses: Vec::new(),
            retain_clauses: retain,
        }
    }

    pub fn new_lit(&mut self) -> Lit {
        Lit::pos(self.solver.new_var())
    }

    pub fn add_clause(&mut self, lits: &[Lit]) -> bool {
        if self.retain_clauses {
            self.original_clauses.push(lits.to_vec());
        }
        self.solver.add_clause(lits)
    }

    /// Encode `y <-> (a & b)` via 3 Tseitin clauses.
    pub fn encode_and(&mut self, a: Lit, b: Lit) -> Lit {
        let y = self.new_lit();
        self.add_clause(&[a.invert(), b.invert(), y]);
        self.add_clause(&[a, y.invert()]);
        self.add_clause(&[b, y.invert()]);
        y
    }

    /// Encode `y <-> (a | b)` via 3 Tseitin clauses.
    pub fn encode_or(&mut self, a: Lit, b: Lit) -> Lit {
        let y = self.new_lit();
        self.add_clause(&[a, b, y.invert()]);
        self.add_clause(&[a.invert(), y]);
        self.add_clause(&[b.invert(), y]);
        y
    }

    /// Encode `y <-> (a ^ b)` via 4 Tseitin clauses.
    pub fn encode_xor(&mut self, a: Lit, b: Lit) -> Lit {
        let y = self.new_lit();
        self.add_clause(&[a.invert(), b.invert(), y.invert()]);
        self.add_clause(&[a, b, y.invert()]);
        self.add_clause(&[a.invert(), b, y]);
        self.add_clause(&[a, b.invert(), y]);
        y
    }

    /// Encode `y <-> (sel ? t_val : f_val)` via 4 Tseitin clauses.
    pub fn encode_mux(&mut self, sel: Lit, t_val: Lit, f_val: Lit) -> Lit {
        let y = self.new_lit();
        self.add_clause(&[sel.invert(), t_val.invert(), y]);
        self.add_clause(&[sel.invert(), t_val, y.invert()]);
        self.add_clause(&[sel, f_val.invert(), y]);
        self.add_clause(&[sel, f_val, y.invert()]);
        y
    }

    /// Assert `a <-> b`.
    pub fn assert_equiv(&mut self, a: Lit, b: Lit) {
        self.add_clause(&[a.invert(), b]);
        self.add_clause(&[a, b.invert()]);
    }

    /// Encode a constant literal (`true` or `false`).
    pub fn const_lit(&mut self, val: bool) -> Lit {
        let y = self.new_lit();
        self.add_clause(&[if val { y } else { y.invert() }]);
        y
    }
}

/// Convenience helper: solve an arbitrary CNF formula and optionally validate the DRAT proof
/// on UNSAT or the model on SAT.
pub fn solve_cnf(
    num_vars: usize,
    clauses: &[Vec<Lit>],
    config: CdclConfig,
) -> Result<CdclSatResult, String> {
    let verify_drat = config.record_drat;
    let mut solver = CdclSolver::new(config);
    solver.ensure_vars(num_vars);
    for cl in clauses {
        solver.add_clause(cl);
    }
    let res = solver.solve();
    match &res {
        CdclSatResult::Sat { model, .. } => {
            if !verify_cnf_model(clauses, model) {
                return Err(
                    "internal error: CDCL SAT model failed independent verification".into(),
                );
            }
        }
        CdclSatResult::Unsat {
            drat_proof: Some(proof),
            ..
        } if verify_drat => {
            verify_drat_proof(clauses, proof)?;
        }
        _ => {}
    }
    Ok(res)
}

// ============================================================================
// TODO V3-039 — CDCL AIG Miter Combinational Equivalence Checking (CEC)
// ============================================================================

/// Independently verified distinguishing input vector for a non-equivalent AIG pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CdclCecCounterexample {
    pub failing_output: String,
    pub failing_bit: u16,
    pub spec_bit: bool,
    pub impl_bit: bool,
    pub inputs: std::collections::BTreeMap<String, bool>,
    pub verified_by_resimulation: bool,
    pub caught_by_random_sim: bool,
}

/// Outcome of CDCL AIG Miter Combinational Equivalence Checking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CdclCecVerdict {
    ProvenEquivalent { drat_verified: bool },
    NonEquivalent(CdclCecCounterexample),
    UnknownBudgetExhausted { reason: String },
}

/// Full report from `cdcl_cec_aigs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CdclCecReport {
    pub spec_module: String,
    pub impl_module: String,
    pub outputs_checked: usize,
    pub random_patterns_simulated: usize,
    pub verdict: CdclCecVerdict,
    pub stats: CdclStats,
}

fn eval_aig_scalar(
    aig: &crate::aig_mapper::AigGraph,
    input_vals: &std::collections::BTreeMap<String, bool>,
) -> Vec<bool> {
    let mut vals = vec![false; aig.nodes.len()];
    for (idx, node) in aig.nodes.iter().enumerate() {
        vals[idx] = match node {
            crate::aig_mapper::AigNode::Const0 => false,
            crate::aig_mapper::AigNode::Pi { name, bit }
            | crate::aig_mapper::AigNode::DffOut { name, bit } => {
                let key = format!("{name}[{bit}]");
                input_vals.get(&key).copied().unwrap_or(false)
            }
            crate::aig_mapper::AigNode::And { a, b } => {
                let va = vals[a.node() as usize] ^ a.is_inv();
                let vb = vals[b.node() as usize] ^ b.is_inv();
                va && vb
            }
        };
    }
    vals
}

fn eval_aig_word64(
    aig: &crate::aig_mapper::AigGraph,
    input_words: &std::collections::HashMap<String, u64>,
) -> Vec<u64> {
    let mut vals = vec![0u64; aig.nodes.len()];
    for (idx, node) in aig.nodes.iter().enumerate() {
        vals[idx] = match node {
            crate::aig_mapper::AigNode::Const0 => 0u64,
            crate::aig_mapper::AigNode::Pi { name, bit }
            | crate::aig_mapper::AigNode::DffOut { name, bit } => {
                let key = format!("{name}[{bit}]");
                input_words.get(&key).copied().unwrap_or(0u64)
            }
            crate::aig_mapper::AigNode::And { a, b } => {
                let va = if a.is_inv() {
                    !vals[a.node() as usize]
                } else {
                    vals[a.node() as usize]
                };
                let vb = if b.is_inv() {
                    !vals[b.node() as usize]
                } else {
                    vals[b.node() as usize]
                };
                va & vb
            }
        };
    }
    vals
}

/// Combinational Equivalence Checking (`CEC`) between two `AigGraph`s using:
/// 1. 64-bit bit-parallel random simulation filtering (1,024 deterministic patterns).
/// 2. Structurally hashed miter construction (`spec_out XOR impl_out`) encoded into `CdclSolver`.
/// 3. Independent scalar re-simulation of every counterexample on both original AIGs.
/// 4. Optional DRAT UNSAT proof verification when `config.record_drat` is enabled.
pub fn cdcl_cec_aigs(
    spec: &crate::aig_mapper::AigGraph,
    impl_aig: &crate::aig_mapper::AigGraph,
    config: CdclConfig,
) -> Result<CdclCecReport, String> {
    // Collect unified PI + DffOut key set
    let mut all_in_keys: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for g in [spec, impl_aig] {
        for node in &g.nodes {
            if let crate::aig_mapper::AigNode::Pi { name, bit }
            | crate::aig_mapper::AigNode::DffOut { name, bit } = node
            {
                all_in_keys.insert(format!("{name}[{bit}]"));
            }
        }
    }

    // Match primary outputs by `(name, bit)`
    let mut impl_po_map: std::collections::BTreeMap<(String, u16), crate::aig_mapper::AigLit> =
        std::collections::BTreeMap::new();
    for (name, bit, lit) in &impl_aig.primary_outputs {
        impl_po_map.insert((name.clone(), *bit), *lit);
    }
    let mut matched_outputs: Vec<(
        String,
        u16,
        crate::aig_mapper::AigLit,
        crate::aig_mapper::AigLit,
    )> = Vec::new();
    for (name, bit, slit) in &spec.primary_outputs {
        let Some(&ilit) = impl_po_map.get(&(name.clone(), *bit)) else {
            return Err(format!(
                "CEC output mismatch: spec output '{name}[{bit}]' missing in implementation"
            ));
        };
        matched_outputs.push((name.clone(), *bit, *slit, ilit));
    }
    if matched_outputs.is_empty() {
        return Err("CEC requires at least one matched primary output".into());
    }

    // 1. 64-bit parallel random simulation pre-filtering (16 batches x 64 = 1,024 patterns)
    let mut rng_state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next_u64 = || -> u64 {
        rng_state = rng_state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = rng_state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };

    let sim_batches = 16usize;
    let mut patterns_run = 0usize;
    for batch in 0..sim_batches {
        let mut words: std::collections::HashMap<String, u64> =
            std::collections::HashMap::with_capacity(all_in_keys.len());
        for (idx, key) in all_in_keys.iter().enumerate() {
            let w = if batch == 0 && idx < 6 {
                // Exhaustive 6-var truth pattern in batch 0
                let mut pat = 0u64;
                for lane in 0..64usize {
                    if ((lane >> idx) & 1) != 0 {
                        pat |= 1u64 << lane;
                    }
                }
                pat
            } else {
                next_u64()
            };
            words.insert(key.clone(), w);
        }
        patterns_run += 64;

        let s_vals = eval_aig_word64(spec, &words);
        let i_vals = eval_aig_word64(impl_aig, &words);

        for (oname, obit, slit, ilit) in &matched_outputs {
            let sw = if slit.is_inv() {
                !s_vals[slit.node() as usize]
            } else {
                s_vals[slit.node() as usize]
            };
            let iw = if ilit.is_inv() {
                !i_vals[ilit.node() as usize]
            } else {
                i_vals[ilit.node() as usize]
            };
            let diff = sw ^ iw;
            if diff != 0 {
                let lane = diff.trailing_zeros() as usize;
                let mut cex_in = std::collections::BTreeMap::new();
                for (k, &w) in &words {
                    cex_in.insert(k.clone(), ((w >> lane) & 1) != 0);
                }
                // Independent scalar re-simulation check
                let sc_s = eval_aig_scalar(spec, &cex_in);
                let sc_i = eval_aig_scalar(impl_aig, &cex_in);
                let sb = sc_s[slit.node() as usize] ^ slit.is_inv();
                let ib = sc_i[ilit.node() as usize] ^ ilit.is_inv();
                if sb == ib {
                    return Err(
                        "internal error: random sim counterexample failed scalar re-sim".into(),
                    );
                }
                return Ok(CdclCecReport {
                    spec_module: spec.module_name.clone(),
                    impl_module: impl_aig.module_name.clone(),
                    outputs_checked: matched_outputs.len(),
                    random_patterns_simulated: patterns_run,
                    verdict: CdclCecVerdict::NonEquivalent(CdclCecCounterexample {
                        failing_output: oname.clone(),
                        failing_bit: *obit,
                        spec_bit: sb,
                        impl_bit: ib,
                        inputs: cex_in,
                        verified_by_resimulation: true,
                        caught_by_random_sim: true,
                    }),
                    stats: CdclStats::default(),
                });
            }
        }
    }

    // 2. Build structurally hashed miter CNF in TseitinEncoder
    let verify_drat = config.record_drat;
    let mut enc = TseitinEncoder::new(config);
    let c0 = enc.const_lit(false);
    let mut in_lits: std::collections::BTreeMap<String, Lit> = std::collections::BTreeMap::new();
    for key in &all_in_keys {
        in_lits.insert(key.clone(), enc.new_lit());
    }

    let mut strash: std::collections::HashMap<(Lit, Lit), Lit> = std::collections::HashMap::new();
    let mut encode_aig =
        |aig: &crate::aig_mapper::AigGraph, enc: &mut TseitinEncoder| -> Vec<Lit> {
            let mut node_lits = vec![c0; aig.nodes.len()];
            for (idx, node) in aig.nodes.iter().enumerate() {
                node_lits[idx] = match node {
                    crate::aig_mapper::AigNode::Const0 => c0,
                    crate::aig_mapper::AigNode::Pi { name, bit }
                    | crate::aig_mapper::AigNode::DffOut { name, bit } => {
                        in_lits[&format!("{name}[{bit}]")]
                    }
                    crate::aig_mapper::AigNode::And { a, b } => {
                        let la = if a.is_inv() {
                            node_lits[a.node() as usize].invert()
                        } else {
                            node_lits[a.node() as usize]
                        };
                        let lb = if b.is_inv() {
                            node_lits[b.node() as usize].invert()
                        } else {
                            node_lits[b.node() as usize]
                        };
                        if la == c0 || lb == c0 || la == lb.invert() {
                            c0
                        } else if la == c0.invert() {
                            lb
                        } else if lb == c0.invert() || la == lb {
                            la
                        } else {
                            let key = if la <= lb { (la, lb) } else { (lb, la) };
                            if let Some(&cached) = strash.get(&key) {
                                cached
                            } else {
                                let y = enc.encode_and(key.0, key.1);
                                strash.insert(key, y);
                                y
                            }
                        }
                    }
                };
            }
            node_lits
        };

    let spec_lits = encode_aig(spec, &mut enc);
    let impl_lits = encode_aig(impl_aig, &mut enc);

    // Miter disjunction: at least one output bit differs
    let mut miter_lits = Vec::with_capacity(matched_outputs.len());
    for (_, _, slit, ilit) in &matched_outputs {
        let sl = if slit.is_inv() {
            spec_lits[slit.node() as usize].invert()
        } else {
            spec_lits[slit.node() as usize]
        };
        let il = if ilit.is_inv() {
            impl_lits[ilit.node() as usize].invert()
        } else {
            impl_lits[ilit.node() as usize]
        };
        if sl != il {
            let x = enc.encode_xor(sl, il);
            miter_lits.push(x);
        }
    }

    if miter_lits.is_empty() {
        return Ok(CdclCecReport {
            spec_module: spec.module_name.clone(),
            impl_module: impl_aig.module_name.clone(),
            outputs_checked: matched_outputs.len(),
            random_patterns_simulated: patterns_run,
            verdict: CdclCecVerdict::ProvenEquivalent {
                drat_verified: verify_drat,
            },
            stats: CdclStats::default(),
        });
    }

    enc.add_clause(&miter_lits);

    match enc.solver.solve() {
        CdclSatResult::Unsat { stats, drat_proof } => {
            let drat_verified = if let Some(ref proof) = drat_proof {
                verify_drat_proof(&enc.original_clauses, proof)?;
                true
            } else {
                false
            };
            Ok(CdclCecReport {
                spec_module: spec.module_name.clone(),
                impl_module: impl_aig.module_name.clone(),
                outputs_checked: matched_outputs.len(),
                random_patterns_simulated: patterns_run,
                verdict: CdclCecVerdict::ProvenEquivalent { drat_verified },
                stats,
            })
        }
        CdclSatResult::Sat { model, stats } => {
            let mut cex_in = std::collections::BTreeMap::new();
            for (k, &lit) in &in_lits {
                let b = model.get(lit.var()).copied().unwrap_or(false) ^ lit.is_neg();
                cex_in.insert(k.clone(), b);
            }
            // Hard Invariant: independently re-simulate on both original AIGs
            let sc_s = eval_aig_scalar(spec, &cex_in);
            let sc_i = eval_aig_scalar(impl_aig, &cex_in);
            for (oname, obit, slit, ilit) in &matched_outputs {
                let sb = sc_s[slit.node() as usize] ^ slit.is_inv();
                let ib = sc_i[ilit.node() as usize] ^ ilit.is_inv();
                if sb != ib {
                    return Ok(CdclCecReport {
                        spec_module: spec.module_name.clone(),
                        impl_module: impl_aig.module_name.clone(),
                        outputs_checked: matched_outputs.len(),
                        random_patterns_simulated: patterns_run,
                        verdict: CdclCecVerdict::NonEquivalent(CdclCecCounterexample {
                            failing_output: oname.clone(),
                            failing_bit: *obit,
                            spec_bit: sb,
                            impl_bit: ib,
                            inputs: cex_in,
                            verified_by_resimulation: true,
                            caught_by_random_sim: false,
                        }),
                        stats,
                    });
                }
            }
            Err("internal error: CDCL CEC SAT model did not distinguish any AIG output on re-simulation".into())
        }
        CdclSatResult::UnknownBudgetExhausted { reason, stats } => Ok(CdclCecReport {
            spec_module: spec.module_name.clone(),
            impl_module: impl_aig.module_name.clone(),
            outputs_checked: matched_outputs.len(),
            random_patterns_simulated: patterns_run,
            verdict: CdclCecVerdict::UnknownBudgetExhausted { reason },
            stats,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cdcl_pigeonhole_php43_unsat_with_verified_drat_proof() {
        // Pigeonhole principle PHP(4, 3): 4 pigeons into 3 holes -> UNSAT
        let pigeons = 4usize;
        let holes = 3usize;
        let var = |p: usize, h: usize| -> u32 { (p * holes + h) as u32 };
        let mut clauses: Vec<Vec<Lit>> = Vec::new();
        for p in 0..pigeons {
            clauses.push((0..holes).map(|h| Lit::pos(var(p, h))).collect());
        }
        for h in 0..holes {
            for p1 in 0..pigeons {
                for p2 in (p1 + 1)..pigeons {
                    clauses.push(vec![Lit::neg(var(p1, h)), Lit::neg(var(p2, h))]);
                }
            }
        }
        let cfg = CdclConfig {
            record_drat: true,
            ..CdclConfig::default()
        };
        let res = solve_cnf(pigeons * holes, &clauses, cfg).expect("solve + DRAT verify must pass");
        match res {
            CdclSatResult::Unsat {
                drat_proof: Some(proof),
                stats,
            } => {
                assert!(!proof.steps.is_empty());
                assert!(stats.conflicts > 0);
                assert!(verify_drat_proof(&clauses, &proof).is_ok());
            }
            other => panic!("expected UNSAT with DRAT proof, got {:?}", other),
        }
    }

    #[test]
    fn cdcl_incremental_assumptions_and_budget_exhaustion() {
        let mut enc = TseitinEncoder::new(CdclConfig::default());
        let a = enc.new_lit();
        let b = enc.new_lit();
        let c = enc.encode_xor(a, b);

        // Under a=1, b=1 -> c must be 0 (so assuming c=1 is UNSAT, c=0 is SAT)
        assert!(matches!(
            enc.solver.solve_with_assumptions(&[a, b, c]),
            CdclSatResult::Unsat { .. }
        ));
        match enc.solver.solve_with_assumptions(&[a, b, c.invert()]) {
            CdclSatResult::Sat { model, .. } => {
                assert!(model[a.var()]);
                assert!(model[b.var()]);
                assert!(!model[c.var()]);
            }
            other => panic!("expected SAT under consistent assumptions, got {:?}", other),
        }

        // Fail-closed budget exhaustion on PHP(6, 5) with max_conflicts = 2
        let mut php_clauses = Vec::new();
        for p in 0..6usize {
            php_clauses.push((0..5usize).map(|h| Lit::pos((p * 5 + h) as u32)).collect());
        }
        for h in 0..5usize {
            for p1 in 0..6usize {
                for p2 in (p1 + 1)..6usize {
                    php_clauses.push(vec![
                        Lit::neg((p1 * 5 + h) as u32),
                        Lit::neg((p2 * 5 + h) as u32),
                    ]);
                }
            }
        }
        let tight = CdclConfig {
            max_conflicts: 2,
            ..CdclConfig::default()
        };
        let res = solve_cnf(30, &php_clauses, tight).unwrap();
        assert!(
            matches!(res, CdclSatResult::UnknownBudgetExhausted { .. }),
            "tight conflict budget must fail closed with UnknownBudgetExhausted: {:?}",
            res
        );
    }
}
