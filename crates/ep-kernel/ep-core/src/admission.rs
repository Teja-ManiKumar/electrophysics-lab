//! Fail-closed admission controller (docs/master-plan/02 §2.3, Law 4, TODO V3-002).
//!
//! Workloads outside budget are REFUSED with an honest machine-readable
//! reason — never silently clamped, never crashed. Supports tiered
//! `ExecutionProfile` budgets (`BrowserInteractive`, `NativeDesktop`,
//! `NativeSignoff`) with checked overflow-safe memory estimation.

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Legacy BrowserInteractive Constants (WP-1.2 / Lean-4 Conformance Preserved)
// ---------------------------------------------------------------------------

pub const QUANTUM_INTERACTIVE_MAX_QUBITS: usize = 6;
pub const QUANTUM_STATEVECTOR_BROWSER_MAX_QUBITS: usize = 16;
pub const MNA_MAX_NODES: usize = 64;
pub const MNA_MAX_VOLTAGE_SOURCES: usize = 32;
/// Wave 10B (#183): Explicit batch sparse-LU SPICE budget (keeps default
/// interactive 60 FPS cap strictly at 64 nodes / 32 V-sources for Lean-4 parity).
pub const MNA_BATCH_MAX_NODES: usize = 4_096;
pub const MNA_BATCH_MAX_VOLTAGE_SOURCES: usize = 512;
pub const THERMAL_MAX_COLS: usize = 128;
pub const THERMAL_MAX_ROWS: usize = 128;
pub const ARENA_MAX_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB (Law 4: browser/app interactive)
pub const MONTE_CARLO_MAX_TRIALS: usize = 50_000;

// ---------------------------------------------------------------------------
// Tiered Native Desktop & Native Signoff Constants (TODO V3-002)
// ---------------------------------------------------------------------------

pub const NATIVE_DESKTOP_QUANTUM_DM_MAX_QUBITS: usize = 12;
pub const NATIVE_DESKTOP_QUANTUM_SV_MAX_QUBITS: usize = 26;
pub const NATIVE_DESKTOP_MNA_MAX_NODES: usize = 100_000;
pub const NATIVE_DESKTOP_MNA_MAX_VOLTAGE_SOURCES: usize = 16_384;
pub const NATIVE_DESKTOP_THERMAL_MAX_COLS: usize = 2_048;
pub const NATIVE_DESKTOP_THERMAL_MAX_ROWS: usize = 2_048;
pub const NATIVE_DESKTOP_ARENA_MAX_BYTES: u64 = 8 * 1024 * 1024 * 1024; // 8 GiB
pub const NATIVE_DESKTOP_MONTE_CARLO_MAX_TRIALS: usize = 1_000_000;

pub const NATIVE_SIGNOFF_QUANTUM_DM_MAX_QUBITS: usize = 16;
pub const NATIVE_SIGNOFF_QUANTUM_SV_MAX_QUBITS: usize = 32;
pub const NATIVE_SIGNOFF_MNA_MAX_NODES: usize = 10_000_000;
pub const NATIVE_SIGNOFF_MNA_MAX_VOLTAGE_SOURCES: usize = 1_000_000;
pub const NATIVE_SIGNOFF_THERMAL_MAX_COLS: usize = 16_384;
pub const NATIVE_SIGNOFF_THERMAL_MAX_ROWS: usize = 16_384;
pub const NATIVE_SIGNOFF_ARENA_MAX_BYTES: u64 = 64 * 1024 * 1024 * 1024; // 64 GiB default
pub const NATIVE_SIGNOFF_MONTE_CARLO_MAX_TRIALS: usize = 100_000_000;

/// Safety margin alpha = 0.85 applied to peak estimated memory vs. arena budget.
pub const MEMORY_SAFETY_NUMERATOR: u64 = 85;
pub const MEMORY_SAFETY_DENOMINATOR: u64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionProfile {
    #[default]
    BrowserInteractive,
    NativeDesktop,
    NativeSignoff,
}

impl ExecutionProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BrowserInteractive => "browser_interactive",
            Self::NativeDesktop => "native_desktop",
            Self::NativeSignoff => "native_signoff",
        }
    }

    pub fn parse_cli(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "browser" | "browser_interactive" | "browser-interactive" => {
                Ok(Self::BrowserInteractive)
            }
            "desktop" | "native_desktop" | "native-desktop" => Ok(Self::NativeDesktop),
            "signoff" | "native_signoff" | "native-signoff" => Ok(Self::NativeSignoff),
            other => Err(format!(
                "unknown execution profile '{other}' (expected browser, desktop, or signoff)"
            )),
        }
    }
}

// ---------------------------------------------------------------------------
// Overflow-Safe Peak Workspace Memory Estimators (TODO V3-002)
// ---------------------------------------------------------------------------

/// Dense quantum statevector working set: `16 * 2^n` bytes (`Complex<f64>`).
/// Returns `None` on `u64` overflow (e.g., `n_qubits >= 60`).
pub fn estimate_quantum_statevector_bytes(n_qubits: usize) -> Option<u64> {
    if n_qubits >= 60 {
        return None;
    }
    let amplitudes = 1u64.checked_shl(n_qubits as u32)?;
    amplitudes.checked_mul(16)
}

/// Dense quantum density-matrix working set: `16 * 4^n` bytes (`Complex<f64>`).
/// Returns `None` on `u64` overflow (e.g., `n_qubits >= 30`).
pub fn estimate_quantum_density_matrix_bytes(n_qubits: usize) -> Option<u64> {
    if n_qubits >= 30 {
        return None;
    }
    let shift = (n_qubits as u32).checked_mul(2)?;
    let entries = 1u64.checked_shl(shift)?;
    entries.checked_mul(16)
}

/// Sparse MNA LU workspace estimate: `16 * (nnz * fill_factor + 4 * N)` bytes,
/// where `N = nodes + voltage_sources` and `nnz = N * avg_degree`.
pub fn estimate_mna_sparse_bytes(
    nodes: usize,
    voltage_sources: usize,
    avg_degree: usize,
    fill_factor: usize,
) -> Option<u64> {
    let n = (nodes as u64).checked_add(voltage_sources as u64)?;
    let nnz = n.checked_mul(avg_degree as u64)?;
    let fill_entries = nnz.checked_mul(fill_factor as u64)?;
    let vec_entries = n.checked_mul(4)?;
    fill_entries.checked_add(vec_entries)?.checked_mul(16)
}

/// 2D/3D PDE/FEM workspace estimate: `64 * dofs * avg_stencil_degree` bytes.
pub fn estimate_pde_mesh_bytes(dofs: usize, avg_stencil_degree: usize) -> Option<u64> {
    (dofs as u64)
        .checked_mul(avg_stencil_degree as u64)?
        .checked_mul(64)
}

/// Exact overflow-free 85% safety cap on `arena_max_bytes`.
pub fn safe_memory_budget_bytes(arena_max_bytes: u64) -> u64 {
    let q = arena_max_bytes / MEMORY_SAFETY_DENOMINATOR;
    let r = arena_max_bytes % MEMORY_SAFETY_DENOMINATOR;
    q.saturating_mul(MEMORY_SAFETY_NUMERATOR)
        .saturating_add((r * MEMORY_SAFETY_NUMERATOR) / MEMORY_SAFETY_DENOMINATOR)
}

// ---------------------------------------------------------------------------
// Admission Budgets & Requests
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdmissionBudgets {
    #[serde(default)]
    pub profile: ExecutionProfile,
    #[serde(rename = "quantumInteractiveMaxQubits")]
    pub quantum_interactive_max_qubits: usize,
    #[serde(
        rename = "quantumStatevectorMaxQubits",
        default = "default_quantum_sv_max_qubits"
    )]
    pub quantum_statevector_max_qubits: usize,
    #[serde(rename = "mnaMaxNodes")]
    pub mna_max_nodes: usize,
    #[serde(rename = "mnaMaxVoltageSources")]
    pub mna_max_voltage_sources: usize,
    #[serde(rename = "thermalMaxCols")]
    pub thermal_max_cols: usize,
    #[serde(rename = "thermalMaxRows")]
    pub thermal_max_rows: usize,
    #[serde(rename = "arenaMaxBytes")]
    pub arena_max_bytes: u64,
    #[serde(
        rename = "monteCarloMaxTrials",
        default = "default_monte_carlo_max_trials"
    )]
    pub monte_carlo_max_trials: usize,
}

fn default_monte_carlo_max_trials() -> usize {
    MONTE_CARLO_MAX_TRIALS
}

fn default_quantum_sv_max_qubits() -> usize {
    QUANTUM_STATEVECTOR_BROWSER_MAX_QUBITS
}

impl Default for AdmissionBudgets {
    fn default() -> Self {
        Self::for_profile(ExecutionProfile::BrowserInteractive)
    }
}

impl AdmissionBudgets {
    /// Construct canonical monotonic budgets for the given `ExecutionProfile`.
    pub fn for_profile(profile: ExecutionProfile) -> Self {
        match profile {
            ExecutionProfile::BrowserInteractive => Self {
                profile,
                quantum_interactive_max_qubits: QUANTUM_INTERACTIVE_MAX_QUBITS,
                quantum_statevector_max_qubits: QUANTUM_STATEVECTOR_BROWSER_MAX_QUBITS,
                mna_max_nodes: MNA_MAX_NODES,
                mna_max_voltage_sources: MNA_MAX_VOLTAGE_SOURCES,
                thermal_max_cols: THERMAL_MAX_COLS,
                thermal_max_rows: THERMAL_MAX_ROWS,
                arena_max_bytes: ARENA_MAX_BYTES,
                monte_carlo_max_trials: MONTE_CARLO_MAX_TRIALS,
            },
            ExecutionProfile::NativeDesktop => Self {
                profile,
                quantum_interactive_max_qubits: NATIVE_DESKTOP_QUANTUM_DM_MAX_QUBITS,
                quantum_statevector_max_qubits: NATIVE_DESKTOP_QUANTUM_SV_MAX_QUBITS,
                mna_max_nodes: NATIVE_DESKTOP_MNA_MAX_NODES,
                mna_max_voltage_sources: NATIVE_DESKTOP_MNA_MAX_VOLTAGE_SOURCES,
                thermal_max_cols: NATIVE_DESKTOP_THERMAL_MAX_COLS,
                thermal_max_rows: NATIVE_DESKTOP_THERMAL_MAX_ROWS,
                arena_max_bytes: NATIVE_DESKTOP_ARENA_MAX_BYTES,
                monte_carlo_max_trials: NATIVE_DESKTOP_MONTE_CARLO_MAX_TRIALS,
            },
            ExecutionProfile::NativeSignoff => Self {
                profile,
                quantum_interactive_max_qubits: NATIVE_SIGNOFF_QUANTUM_DM_MAX_QUBITS,
                quantum_statevector_max_qubits: NATIVE_SIGNOFF_QUANTUM_SV_MAX_QUBITS,
                mna_max_nodes: NATIVE_SIGNOFF_MNA_MAX_NODES,
                mna_max_voltage_sources: NATIVE_SIGNOFF_MNA_MAX_VOLTAGE_SOURCES,
                thermal_max_cols: NATIVE_SIGNOFF_THERMAL_MAX_COLS,
                thermal_max_rows: NATIVE_SIGNOFF_THERMAL_MAX_ROWS,
                arena_max_bytes: NATIVE_SIGNOFF_ARENA_MAX_BYTES,
                monte_carlo_max_trials: NATIVE_SIGNOFF_MONTE_CARLO_MAX_TRIALS,
            },
        }
    }

    /// Construct profile budgets scaled to a known host RAM size in bytes.
    /// - `BrowserInteractive`: keeps the 512 MiB browser cap (or smaller if host RAM is lower).
    /// - `NativeDesktop`: sizes arena to `min(8 GiB, 50% host RAM)` (never below 512 MiB if host RAM >= 1 GiB).
    /// - `NativeSignoff`: uncapped node/grid budgets bounded by host physical RAM (`host_ram_bytes`).
    pub fn for_profile_with_host_ram(
        profile: ExecutionProfile,
        host_ram_bytes: u64,
    ) -> Result<Self, String> {
        if host_ram_bytes == 0 {
            return Err("host_ram_bytes must be > 0".into());
        }
        let mut b = Self::for_profile(profile);
        match profile {
            ExecutionProfile::BrowserInteractive => {
                b.arena_max_bytes = b.arena_max_bytes.min(host_ram_bytes);
            }
            ExecutionProfile::NativeDesktop => {
                let half_ram = (host_ram_bytes / 2).max(1);
                b.arena_max_bytes = half_ram.min(NATIVE_DESKTOP_ARENA_MAX_BYTES);
            }
            ExecutionProfile::NativeSignoff => {
                b.arena_max_bytes = host_ram_bytes;
            }
        }
        b.validate()?;
        Ok(b)
    }

    /// Explicit batch sparse-LU SPICE budget for 1,000+ node circuits.
    pub fn batch_spice() -> Self {
        Self {
            mna_max_nodes: MNA_BATCH_MAX_NODES,
            mna_max_voltage_sources: MNA_BATCH_MAX_VOLTAGE_SOURCES,
            ..Self::default()
        }
    }

    /// Fail-closed validation: rejects zero budgets on any dimension.
    pub fn validate(&self) -> Result<(), String> {
        if self.quantum_interactive_max_qubits == 0 {
            return Err("invalid budget: quantumInteractiveMaxQubits must be >= 1".into());
        }
        if self.quantum_statevector_max_qubits == 0 {
            return Err("invalid budget: quantumStatevectorMaxQubits must be >= 1".into());
        }
        if self.mna_max_nodes == 0 {
            return Err("invalid budget: mnaMaxNodes must be >= 1".into());
        }
        if self.mna_max_voltage_sources == 0 {
            return Err("invalid budget: mnaMaxVoltageSources must be >= 1".into());
        }
        if self.thermal_max_cols == 0 || self.thermal_max_rows == 0 {
            return Err("invalid budget: thermalMaxCols and thermalMaxRows must be >= 1".into());
        }
        if self.arena_max_bytes == 0 {
            return Err("invalid budget: arenaMaxBytes must be > 0".into());
        }
        if self.monte_carlo_max_trials == 0 {
            return Err("invalid budget: monteCarloMaxTrials must be >= 1".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum AdmissionRequest {
    /// Interactive density-matrix simulation.
    #[serde(rename = "quantum_interactive")]
    QuantumInteractive {
        #[serde(rename = "nQubits")]
        n_qubits: usize,
    },
    /// Pure-state / trajectory statevector simulation (TODO V3-002).
    #[serde(rename = "quantum_statevector")]
    QuantumStatevector {
        #[serde(rename = "nQubits")]
        n_qubits: usize,
    },
    /// MNA DC/transient solve.
    #[serde(rename = "mna")]
    Mna {
        nodes: usize,
        #[serde(rename = "voltageSources")]
        voltage_sources: usize,
    },
    /// 2D/3D Fourier thermal grid.
    #[serde(rename = "thermal_grid")]
    ThermalGrid { cols: usize, rows: usize },
    /// General 2D/3D PDE or FEM unstructured mesh (TODO V3-002).
    #[serde(rename = "pde_mesh")]
    PdeMesh {
        dofs: usize,
        #[serde(rename = "avgStencilDegree")]
        avg_stencil_degree: usize,
    },
    /// Kernel arena allocation.
    #[serde(rename = "arena")]
    Arena { bytes: u64 },
    /// Bounded Monte Carlo variation sweep (WP-9.2).
    #[serde(rename = "monte_carlo")]
    MonteCarlo {
        trials: usize,
        nodes: usize,
        #[serde(rename = "voltageSources")]
        voltage_sources: usize,
        #[serde(rename = "arenaBytes")]
        arena_bytes: u64,
    },
}

/// Honest machine-readable admission decision — exactly the shape surfaced to
/// the UI/status surfaces: `{ "admitted": bool, "reason": "..." }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdmissionDecision {
    pub admitted: bool,
    pub reason: String,
}

impl AdmissionDecision {
    fn ok() -> Self {
        Self {
            admitted: true,
            reason: "within budget".into(),
        }
    }
    fn refuse(reason: String) -> Self {
        Self {
            admitted: false,
            reason,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct AdmissionController {
    pub budgets: AdmissionBudgets,
}

impl AdmissionController {
    pub fn new() -> Self {
        Self::default()
    }

    /// Construct a validated controller from explicit budgets (fail-closed on zero limits).
    pub fn try_new(budgets: AdmissionBudgets) -> Result<Self, String> {
        budgets.validate()?;
        Ok(Self { budgets })
    }

    /// Construct a target-aware controller for an `ExecutionProfile`.
    /// Refuses `NativeSignoff` fail-closed on `wasm32-unknown-unknown`.
    pub fn for_profile(profile: ExecutionProfile) -> Result<Self, String> {
        Self::for_profile_on_target(profile, cfg!(target_arch = "wasm32"), None)
    }

    /// Construct a target-aware controller scaled to explicit host RAM.
    pub fn for_profile_with_host_ram(
        profile: ExecutionProfile,
        host_ram_bytes: u64,
    ) -> Result<Self, String> {
        Self::for_profile_on_target(profile, cfg!(target_arch = "wasm32"), Some(host_ram_bytes))
    }

    /// Explicit target-flag constructor enabling deterministic cross-target testing.
    pub fn for_profile_on_target(
        profile: ExecutionProfile,
        is_wasm32: bool,
        host_ram_bytes: Option<u64>,
    ) -> Result<Self, String> {
        if is_wasm32 && profile == ExecutionProfile::NativeSignoff {
            return Err(
                "PROFILE_UNAVAILABLE_ON_WASM32: native_signoff requires native desktop/CLI execution"
                    .into(),
            );
        }
        let budgets = match host_ram_bytes {
            Some(ram) => AdmissionBudgets::for_profile_with_host_ram(profile, ram)?,
            None => {
                let b = AdmissionBudgets::for_profile(profile);
                b.validate()?;
                b
            }
        };
        Ok(Self { budgets })
    }

    /// Explicit batch sparse-LU SPICE admission controller (up to 4,096 nodes / 512 V-sources).
    pub fn batch_spice() -> Self {
        Self {
            budgets: AdmissionBudgets::batch_spice(),
        }
    }

    /// Active execution profile of this controller.
    pub fn profile(&self) -> ExecutionProfile {
        self.budgets.profile
    }

    /// Fail-closed admission: any out-of-budget or overflowed request is refused
    /// with a specific, user-displayable reason.
    pub fn admit(&self, request: &AdmissionRequest) -> AdmissionDecision {
        let safe_arena = safe_memory_budget_bytes(self.budgets.arena_max_bytes);
        match request {
            AdmissionRequest::QuantumInteractive { n_qubits } => {
                if *n_qubits == 0 {
                    return AdmissionDecision::refuse(
                        "quantum interactive: nQubits must be ≥ 1".into(),
                    );
                }
                if *n_qubits >= 60 {
                    return AdmissionDecision::refuse(format!(
                        "OVERFLOW_MEMORY_ESTIMATE: quantum density-matrix estimate overflowed u64 for {} qubits",
                        n_qubits
                    ));
                }
                if *n_qubits > self.budgets.quantum_interactive_max_qubits {
                    return AdmissionDecision::refuse(format!(
                        "quantum interactive cap: {} qubits > {} (use the MPS offline path for larger frames)",
                        n_qubits, self.budgets.quantum_interactive_max_qubits
                    ));
                }
                let Some(est) = estimate_quantum_density_matrix_bytes(*n_qubits) else {
                    return AdmissionDecision::refuse(format!(
                        "OVERFLOW_MEMORY_ESTIMATE: quantum density-matrix estimate overflowed u64 for {} qubits",
                        n_qubits
                    ));
                };
                if est > safe_arena {
                    return AdmissionDecision::refuse(format!(
                        "quantum density-matrix RAM cap: estimated {} bytes > {} safe arena bytes ({} profile)",
                        est,
                        safe_arena,
                        self.budgets.profile.as_str()
                    ));
                }
                AdmissionDecision::ok()
            }
            AdmissionRequest::QuantumStatevector { n_qubits } => {
                if *n_qubits == 0 {
                    return AdmissionDecision::refuse(
                        "quantum statevector: nQubits must be >= 1".into(),
                    );
                }
                let Some(est) = estimate_quantum_statevector_bytes(*n_qubits) else {
                    return AdmissionDecision::refuse(format!(
                        "OVERFLOW_MEMORY_ESTIMATE: quantum statevector estimate overflowed u64 for {} qubits",
                        n_qubits
                    ));
                };
                if *n_qubits > self.budgets.quantum_statevector_max_qubits {
                    return AdmissionDecision::refuse(format!(
                        "quantum statevector cap: {} qubits > {} ({} profile)",
                        n_qubits,
                        self.budgets.quantum_statevector_max_qubits,
                        self.budgets.profile.as_str()
                    ));
                }
                if est > safe_arena {
                    return AdmissionDecision::refuse(format!(
                        "quantum statevector RAM cap: estimated {} bytes > {} safe arena bytes ({} profile)",
                        est,
                        safe_arena,
                        self.budgets.profile.as_str()
                    ));
                }
                AdmissionDecision::ok()
            }
            AdmissionRequest::Mna {
                nodes,
                voltage_sources,
            } => {
                if *nodes == 0 {
                    return AdmissionDecision::refuse(
                        "MNA: at least one non-ground node required".into(),
                    );
                }
                let Some(est) = estimate_mna_sparse_bytes(*nodes, *voltage_sources, 6, 4) else {
                    return AdmissionDecision::refuse(format!(
                        "OVERFLOW_MEMORY_ESTIMATE: MNA memory estimate overflowed u64 for {} nodes + {} sources",
                        nodes, voltage_sources
                    ));
                };
                if *nodes > self.budgets.mna_max_nodes {
                    return AdmissionDecision::refuse(format!(
                        "MNA node cap: {} nodes > {} (split the netlist or raise the budget explicitly)",
                        nodes, self.budgets.mna_max_nodes
                    ));
                }
                if *voltage_sources > self.budgets.mna_max_voltage_sources {
                    return AdmissionDecision::refuse(format!(
                        "MNA voltage-source cap: {} sources > {}",
                        voltage_sources, self.budgets.mna_max_voltage_sources
                    ));
                }
                if est > safe_arena {
                    return AdmissionDecision::refuse(format!(
                        "MNA RAM cap: estimated {} bytes > {} safe arena bytes ({} profile)",
                        est,
                        safe_arena,
                        self.budgets.profile.as_str()
                    ));
                }
                AdmissionDecision::ok()
            }
            AdmissionRequest::ThermalGrid { cols, rows } => {
                if *cols == 0 || *rows == 0 {
                    return AdmissionDecision::refuse(
                        "thermal grid: cols and rows must be ≥ 1".into(),
                    );
                }
                let Some(dofs) = cols.checked_mul(*rows) else {
                    return AdmissionDecision::refuse(format!(
                        "OVERFLOW_MEMORY_ESTIMATE: thermal grid cell count overflowed for {}×{}",
                        cols, rows
                    ));
                };
                let Some(est) = estimate_pde_mesh_bytes(dofs, 5) else {
                    return AdmissionDecision::refuse(format!(
                        "OVERFLOW_MEMORY_ESTIMATE: thermal grid memory estimate overflowed u64 for {}×{}",
                        cols, rows
                    ));
                };
                if *cols > self.budgets.thermal_max_cols || *rows > self.budgets.thermal_max_rows {
                    return AdmissionDecision::refuse(format!(
                        "thermal grid cap: {}×{} > {}×{} (coarsen the mesh or run the offline batch path)",
                        cols, rows, self.budgets.thermal_max_cols, self.budgets.thermal_max_rows
                    ));
                }
                if est > safe_arena {
                    return AdmissionDecision::refuse(format!(
                        "thermal grid RAM cap: estimated {} bytes > {} safe arena bytes ({} profile)",
                        est,
                        safe_arena,
                        self.budgets.profile.as_str()
                    ));
                }
                AdmissionDecision::ok()
            }
            AdmissionRequest::PdeMesh {
                dofs,
                avg_stencil_degree,
            } => {
                if *dofs == 0 || *avg_stencil_degree == 0 {
                    return AdmissionDecision::refuse(
                        "PDE mesh: dofs and avgStencilDegree must be >= 1".into(),
                    );
                }
                let Some(est) = estimate_pde_mesh_bytes(*dofs, *avg_stencil_degree) else {
                    return AdmissionDecision::refuse(format!(
                        "OVERFLOW_MEMORY_ESTIMATE: PDE mesh estimate overflowed u64 for {} DOFs (degree {})",
                        dofs, avg_stencil_degree
                    ));
                };
                if est > safe_arena {
                    return AdmissionDecision::refuse(format!(
                        "PDE mesh RAM cap: estimated {} bytes > {} safe arena bytes ({} profile)",
                        est,
                        safe_arena,
                        self.budgets.profile.as_str()
                    ));
                }
                AdmissionDecision::ok()
            }
            AdmissionRequest::Arena { bytes } => {
                if *bytes == 0 {
                    return AdmissionDecision::refuse("arena: allocation must be > 0 bytes".into());
                }
                if *bytes > self.budgets.arena_max_bytes {
                    return AdmissionDecision::refuse(format!(
                        "arena cap: {} bytes > {} bytes (app RAM budget ≤ 2 GB, Law 4)",
                        bytes, self.budgets.arena_max_bytes
                    ));
                }
                AdmissionDecision::ok()
            }
            AdmissionRequest::MonteCarlo {
                trials,
                nodes,
                voltage_sources,
                arena_bytes,
            } => {
                if *trials == 0 {
                    return AdmissionDecision::refuse("Monte Carlo: trials must be >= 1".into());
                }
                if *trials > self.budgets.monte_carlo_max_trials {
                    return AdmissionDecision::refuse(format!(
                        "Monte Carlo trial cap: {} trials > {} (reduce trial count or run chunked offline batches)",
                        trials, self.budgets.monte_carlo_max_trials
                    ));
                }
                if *nodes == 0 {
                    return AdmissionDecision::refuse(
                        "Monte Carlo MNA: at least one non-ground node required".into(),
                    );
                }
                if *nodes > self.budgets.mna_max_nodes {
                    return AdmissionDecision::refuse(format!(
                        "Monte Carlo node cap: {} nodes > {}",
                        nodes, self.budgets.mna_max_nodes
                    ));
                }
                if *voltage_sources > self.budgets.mna_max_voltage_sources {
                    return AdmissionDecision::refuse(format!(
                        "Monte Carlo voltage-source cap: {} sources > {}",
                        voltage_sources, self.budgets.mna_max_voltage_sources
                    ));
                }
                if *arena_bytes == 0 {
                    return AdmissionDecision::refuse(
                        "Monte Carlo arena: allocation must be > 0 bytes".into(),
                    );
                }
                if *arena_bytes > self.budgets.arena_max_bytes {
                    return AdmissionDecision::refuse(format!(
                        "Monte Carlo arena cap: {} bytes > {} bytes (app RAM budget <= 2 GB, Law 4)",
                        arena_bytes, self.budgets.arena_max_bytes
                    ));
                }
                AdmissionDecision::ok()
            }
        }
    }

    /// JSON shape: `{ "admitted": false, "reason": "..." }` — the exact
    /// machine-readable refusal contract surfaced to the UI.
    pub fn admit_json(&self, request: &AdmissionRequest) -> String {
        serde_json::to_string(&self.admit(request)).expect("AdmissionDecision serializes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantum_interactive_cap_is_six_qubits() {
        let c = AdmissionController::new();
        assert!(
            c.admit(&AdmissionRequest::QuantumInteractive { n_qubits: 6 })
                .admitted
        );
        let d = c.admit(&AdmissionRequest::QuantumInteractive { n_qubits: 7 });
        assert!(!d.admitted);
        assert!(d.reason.contains("7 qubits > 6"), "{}", d.reason);
        assert!(d.reason.to_lowercase().contains("mps offline path"));
    }

    #[test]
    fn quantum_zero_qubits_refused() {
        let c = AdmissionController::new();
        assert!(
            !c.admit(&AdmissionRequest::QuantumInteractive { n_qubits: 0 })
                .admitted
        );
    }

    #[test]
    fn mna_node_and_source_caps_refuse_closed() {
        let c = AdmissionController::new();
        assert!(
            c.admit(&AdmissionRequest::Mna {
                nodes: 64,
                voltage_sources: 32
            })
            .admitted
        );
        let d1 = c.admit(&AdmissionRequest::Mna {
            nodes: 65,
            voltage_sources: 1,
        });
        assert!(
            !d1.admitted && d1.reason.contains("65 nodes > 64"),
            "{}",
            d1.reason
        );
        let d2 = c.admit(&AdmissionRequest::Mna {
            nodes: 2,
            voltage_sources: 33,
        });
        assert!(
            !d2.admitted && d2.reason.contains("33 sources > 32"),
            "{}",
            d2.reason
        );
        let d3 = c.admit(&AdmissionRequest::Mna {
            nodes: 0,
            voltage_sources: 0,
        });
        assert!(!d3.admitted && d3.reason.contains("at least one non-ground node"));
    }

    #[test]
    fn thermal_grid_cap_refuses_129_and_accepts_128() {
        let c = AdmissionController::new();
        assert!(
            c.admit(&AdmissionRequest::ThermalGrid {
                cols: 128,
                rows: 128
            })
            .admitted
        );
        let d = c.admit(&AdmissionRequest::ThermalGrid {
            cols: 129,
            rows: 128,
        });
        assert!(
            !d.admitted && d.reason.contains("129×128 > 128×128"),
            "{}",
            d.reason
        );
        let d2 = c.admit(&AdmissionRequest::ThermalGrid { cols: 0, rows: 10 });
        assert!(!d2.admitted && d2.reason.contains("must be ≥ 1"));
    }

    #[test]
    fn arena_cap_refuses_above_512mb() {
        let c = AdmissionController::new();
        assert!(
            c.admit(&AdmissionRequest::Arena {
                bytes: 512 * 1024 * 1024
            })
            .admitted
        );
        let d = c.admit(&AdmissionRequest::Arena {
            bytes: 512 * 1024 * 1024 + 1,
        });
        assert!(
            !d.admitted && d.reason.contains("arena cap"),
            "{}",
            d.reason
        );
        assert!(!c.admit(&AdmissionRequest::Arena { bytes: 0 }).admitted);
    }

    #[test]
    fn refusal_json_shape_is_exact() {
        let c = AdmissionController::new();
        let json = c.admit_json(&AdmissionRequest::QuantumInteractive { n_qubits: 9 });
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["admitted"], serde_json::Value::Bool(false));
        assert!(v["reason"].as_str().unwrap().contains("9 qubits > 6"));
        let obj = v.as_object().unwrap();
        assert_eq!(obj.len(), 2);
        assert!(obj.contains_key("admitted") && obj.contains_key("reason"));
    }

    #[test]
    fn monte_carlo_caps_refuse_closed() {
        let c = AdmissionController::new();
        assert!(
            c.admit(&AdmissionRequest::MonteCarlo {
                trials: 1_000,
                nodes: 4,
                voltage_sources: 2,
                arena_bytes: 128 * 1024,
            })
            .admitted
        );
        let d_trials = c.admit(&AdmissionRequest::MonteCarlo {
            trials: MONTE_CARLO_MAX_TRIALS + 1,
            nodes: 4,
            voltage_sources: 2,
            arena_bytes: 128 * 1024,
        });
        assert!(!d_trials.admitted && d_trials.reason.contains("trial cap"));

        let d_zero = c.admit(&AdmissionRequest::MonteCarlo {
            trials: 0,
            nodes: 4,
            voltage_sources: 2,
            arena_bytes: 1024,
        });
        assert!(!d_zero.admitted && d_zero.reason.contains("trials must be >= 1"));

        let d_nodes = c.admit(&AdmissionRequest::MonteCarlo {
            trials: 1_000,
            nodes: MNA_MAX_NODES + 1,
            voltage_sources: 2,
            arena_bytes: 128 * 1024,
        });
        assert!(!d_nodes.admitted && d_nodes.reason.contains("node cap"));

        let d_mem = c.admit(&AdmissionRequest::MonteCarlo {
            trials: 1_000,
            nodes: 4,
            voltage_sources: 2,
            arena_bytes: ARENA_MAX_BYTES + 1,
        });
        assert!(!d_mem.admitted && d_mem.reason.contains("arena cap"));
    }

    // -----------------------------------------------------------------------
    // TODO V3-002 Tests: Monotonic Profiles, Desktop Scale & Overflow Guards
    // -----------------------------------------------------------------------

    #[test]
    fn v3_002_profiles_are_strictly_monotonic_across_all_dimensions() {
        let b = AdmissionBudgets::for_profile(ExecutionProfile::BrowserInteractive);
        let d = AdmissionBudgets::for_profile(ExecutionProfile::NativeDesktop);
        let s = AdmissionBudgets::for_profile(ExecutionProfile::NativeSignoff);

        assert!(b.quantum_interactive_max_qubits <= d.quantum_interactive_max_qubits);
        assert!(d.quantum_interactive_max_qubits <= s.quantum_interactive_max_qubits);
        assert!(b.quantum_statevector_max_qubits <= d.quantum_statevector_max_qubits);
        assert!(d.quantum_statevector_max_qubits <= s.quantum_statevector_max_qubits);
        assert!(b.mna_max_nodes <= d.mna_max_nodes);
        assert!(d.mna_max_nodes <= s.mna_max_nodes);
        assert!(b.mna_max_voltage_sources <= d.mna_max_voltage_sources);
        assert!(d.mna_max_voltage_sources <= s.mna_max_voltage_sources);
        assert!(b.thermal_max_cols <= d.thermal_max_cols);
        assert!(d.thermal_max_cols <= s.thermal_max_cols);
        assert!(b.thermal_max_rows <= d.thermal_max_rows);
        assert!(d.thermal_max_rows <= s.thermal_max_rows);
        assert!(b.arena_max_bytes <= d.arena_max_bytes);
        assert!(d.arena_max_bytes <= s.arena_max_bytes);
        assert!(b.monte_carlo_max_trials <= d.monte_carlo_max_trials);
        assert!(d.monte_carlo_max_trials <= s.monte_carlo_max_trials);
    }

    #[test]
    fn v3_002_native_desktop_admits_large_workloads_refused_in_browser() {
        let browser = AdmissionController::for_profile(ExecutionProfile::BrowserInteractive)
            .expect("browser profile");
        let desktop = AdmissionController::for_profile(ExecutionProfile::NativeDesktop)
            .expect("desktop profile");
        let signoff = AdmissionController::for_profile_on_target(
            ExecutionProfile::NativeSignoff,
            false,
            None,
        )
        .expect("signoff profile on native");

        // 20,000-node MNA
        let mna_20k = AdmissionRequest::Mna {
            nodes: 20_000,
            voltage_sources: 512,
        };
        assert!(!browser.admit(&mna_20k).admitted);
        assert!(desktop.admit(&mna_20k).admitted);
        assert!(signoff.admit(&mna_20k).admitted);

        // 512x512 thermal grid
        let th_512 = AdmissionRequest::ThermalGrid {
            cols: 512,
            rows: 512,
        };
        assert!(!browser.admit(&th_512).admitted);
        assert!(desktop.admit(&th_512).admitted);
        assert!(signoff.admit(&th_512).admitted);

        // 20-qubit statevector (16 MiB)
        let sv_20 = AdmissionRequest::QuantumStatevector { n_qubits: 20 };
        assert!(!browser.admit(&sv_20).admitted);
        assert!(desktop.admit(&sv_20).admitted);
        assert!(signoff.admit(&sv_20).admitted);

        // 200,000-node signoff MNA & 2M-DOF PDE mesh
        let mna_200k = AdmissionRequest::Mna {
            nodes: 200_000,
            voltage_sources: 4_096,
        };
        assert!(!desktop.admit(&mna_200k).admitted);
        assert!(signoff.admit(&mna_200k).admitted);

        let pde_2m = AdmissionRequest::PdeMesh {
            dofs: 2_000_000,
            avg_stencil_degree: 7,
        };
        assert!(!browser.admit(&pde_2m).admitted);
        assert!(desktop.admit(&pde_2m).admitted);
    }

    #[test]
    fn v3_002_fail_closed_on_overflow_zero_budget_and_wasm32_signoff() {
        let desktop = AdmissionController::for_profile(ExecutionProfile::NativeDesktop).unwrap();

        // Overflow on 100 qubits must return OVERFLOW_MEMORY_ESTIMATE (never wrap around)
        let d_dm = desktop.admit(&AdmissionRequest::QuantumInteractive { n_qubits: 100 });
        assert!(
            !d_dm.admitted && d_dm.reason.contains("OVERFLOW_MEMORY_ESTIMATE"),
            "{}",
            d_dm.reason
        );
        let d_sv = desktop.admit(&AdmissionRequest::QuantumStatevector { n_qubits: 100 });
        assert!(
            !d_sv.admitted && d_sv.reason.contains("OVERFLOW_MEMORY_ESTIMATE"),
            "{}",
            d_sv.reason
        );
        let d_pde = desktop.admit(&AdmissionRequest::PdeMesh {
            dofs: usize::MAX,
            avg_stencil_degree: 16,
        });
        assert!(
            !d_pde.admitted && d_pde.reason.contains("OVERFLOW_MEMORY_ESTIMATE"),
            "{}",
            d_pde.reason
        );

        // Zero budget fields rejected on construction
        let bad = AdmissionBudgets {
            mna_max_nodes: 0,
            ..Default::default()
        };
        assert!(AdmissionController::try_new(bad).is_err());

        assert!(
            AdmissionBudgets::for_profile_with_host_ram(ExecutionProfile::NativeDesktop, 0)
                .is_err()
        );

        // NativeSignoff refused fail-closed on wasm32
        let wasm_err =
            AdmissionController::for_profile_on_target(ExecutionProfile::NativeSignoff, true, None)
                .unwrap_err();
        assert!(
            wasm_err.contains("PROFILE_UNAVAILABLE_ON_WASM32"),
            "{wasm_err}"
        );
    }
}
