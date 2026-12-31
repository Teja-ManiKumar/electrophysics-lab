/-
  EpFormal/Admission.lean
  Mirrors `crates/ep-kernel/ep-core/src/admission.rs` and
  `crates/ep-kernel/ep-quantum/src/admission.rs` (Law 4 fail-closed budgets).
-/

namespace EpFormal.Admission

def QUANTUM_INTERACTIVE_MAX_QUBITS : Nat := 6
def MNA_MAX_NODES : Nat := 64
def MNA_MAX_VOLTAGE_SOURCES : Nat := 32
def THERMAL_MAX_COLS : Nat := 128
def THERMAL_MAX_ROWS : Nat := 128
def ARENA_MAX_BYTES : Nat := 512 * 1024 * 1024
def MONTE_CARLO_MAX_TRIALS : Nat := 50000

/-- Exact dense working set: `6 * (2^n)^2 * 8 = 48 * 2^n * 2^n` bytes. -/
def denseWorkingSetBytes (n : Nat) : Nat :=
  (2 ^ n) * (2 ^ n) * 48

def admitQuantumInteractive (n : Nat) : Bool :=
  decide (1 ≤ n ∧ n ≤ QUANTUM_INTERACTIVE_MAX_QUBITS)

def admitOffline (n : Nat) : Bool :=
  decide (1 ≤ n ∧ denseWorkingSetBytes n ≤ ARENA_MAX_BYTES)

def admitMna (nodes voltageSources : Nat) : Bool :=
  decide (1 ≤ nodes ∧ nodes ≤ MNA_MAX_NODES ∧ voltageSources ≤ MNA_MAX_VOLTAGE_SOURCES)

def admitThermalGrid (cols rows : Nat) : Bool :=
  decide (cols ≤ THERMAL_MAX_COLS ∧ rows ≤ THERMAL_MAX_ROWS)

def admitMonteCarlo (trials nodes voltageSources arenaBytes : Nat) : Bool :=
  decide (
    trials ≤ MONTE_CARLO_MAX_TRIALS ∧
    nodes ≤ MNA_MAX_NODES ∧
    voltageSources ≤ MNA_MAX_VOLTAGE_SOURCES ∧
    arenaBytes ≤ ARENA_MAX_BYTES
  )

theorem pow2_mono {a b : Nat} (h : a ≤ b) : 2 ^ a ≤ 2 ^ b := by
  induction h with
  | refl => exact Nat.le_refl _
  | @step m _ ih =>
    rw [Nat.pow_succ]
    omega

theorem denseWorkingSetBytes_mono {a b : Nat} (h : a ≤ b) :
    denseWorkingSetBytes a ≤ denseWorkingSetBytes b := by
  unfold denseWorkingSetBytes
  have hpow : 2 ^ a ≤ 2 ^ b := pow2_mono h
  have hsq : 2 ^ a * 2 ^ a ≤ 2 ^ b * 2 ^ b := Nat.mul_le_mul hpow hpow
  exact Nat.mul_le_mul_right 48 hsq

theorem denseWorkingSetBytes_11_le :
    denseWorkingSetBytes 11 ≤ ARENA_MAX_BYTES := by decide

theorem denseWorkingSetBytes_12_gt :
    denseWorkingSetBytes 12 > ARENA_MAX_BYTES := by decide

theorem offline_fits_up_to_11 (n : Nat) (h : n ≤ 11) :
    denseWorkingSetBytes n ≤ ARENA_MAX_BYTES := by
  have hmono : denseWorkingSetBytes n ≤ denseWorkingSetBytes 11 := denseWorkingSetBytes_mono h
  have h11 : denseWorkingSetBytes 11 ≤ ARENA_MAX_BYTES := denseWorkingSetBytes_11_le
  omega

theorem offline_refused_above_11 (n : Nat) (h : 12 ≤ n) :
    denseWorkingSetBytes n > ARENA_MAX_BYTES := by
  have hmono : denseWorkingSetBytes 12 ≤ denseWorkingSetBytes n := denseWorkingSetBytes_mono h
  have h12 : denseWorkingSetBytes 12 > ARENA_MAX_BYTES := denseWorkingSetBytes_12_gt
  omega

theorem admitQuantumInteractive_iff (n : Nat) :
    admitQuantumInteractive n = true ↔ 1 ≤ n ∧ n ≤ 6 := by
  simp [admitQuantumInteractive, QUANTUM_INTERACTIVE_MAX_QUBITS]

theorem admitOffline_iff (n : Nat) :
    admitOffline n = true ↔ 1 ≤ n ∧ n ≤ 11 := by
  simp only [admitOffline, decide_eq_true_eq]
  constructor
  · intro ⟨h1, hmem⟩
    refine ⟨h1, ?_⟩
    if hle : n ≤ 11 then
      exact hle
    else
      have h12 : 12 ≤ n := by omega
      have hgt : denseWorkingSetBytes n > ARENA_MAX_BYTES := offline_refused_above_11 n h12
      omega
  · intro ⟨h1, h11⟩
    exact ⟨h1, offline_fits_up_to_11 n h11⟩

theorem admitMna_fail_closed (nodes voltageSources : Nat)
    (h : nodes = 0 ∨ nodes > MNA_MAX_NODES ∨ voltageSources > MNA_MAX_VOLTAGE_SOURCES) :
    admitMna nodes voltageSources = false := by
  simp only [admitMna, decide_eq_false_iff_not]
  omega

theorem admitThermalGrid_fail_closed (cols rows : Nat)
    (h : cols > THERMAL_MAX_COLS ∨ rows > THERMAL_MAX_ROWS) :
    admitThermalGrid cols rows = false := by
  simp only [admitThermalGrid, decide_eq_false_iff_not]
  omega

theorem admitMonteCarlo_fail_closed (trials nodes voltageSources arenaBytes : Nat)
    (h : trials > MONTE_CARLO_MAX_TRIALS ∨ nodes > MNA_MAX_NODES ∨
         voltageSources > MNA_MAX_VOLTAGE_SOURCES ∨ arenaBytes > ARENA_MAX_BYTES) :
    admitMonteCarlo trials nodes voltageSources arenaBytes = false := by
  simp only [admitMonteCarlo, decide_eq_false_iff_not]
  omega

-- ---------------------------------------------------------------------------
-- TODO V3-002 / V3-095: Tiered ExecutionProfile Monotonicity & Overflow Safety
-- ---------------------------------------------------------------------------

def QUANTUM_STATEVECTOR_BROWSER_MAX_QUBITS : Nat := 16

def NATIVE_DESKTOP_QUANTUM_DM_MAX_QUBITS : Nat := 12
def NATIVE_DESKTOP_QUANTUM_SV_MAX_QUBITS : Nat := 26
def NATIVE_DESKTOP_MNA_MAX_NODES : Nat := 100000
def NATIVE_DESKTOP_MNA_MAX_VOLTAGE_SOURCES : Nat := 16384
def NATIVE_DESKTOP_THERMAL_MAX_COLS : Nat := 2048
def NATIVE_DESKTOP_THERMAL_MAX_ROWS : Nat := 2048
def NATIVE_DESKTOP_ARENA_MAX_BYTES : Nat := 8 * 1024 * 1024 * 1024
def NATIVE_DESKTOP_MONTE_CARLO_MAX_TRIALS : Nat := 1000000

def NATIVE_SIGNOFF_QUANTUM_DM_MAX_QUBITS : Nat := 16
def NATIVE_SIGNOFF_QUANTUM_SV_MAX_QUBITS : Nat := 32
def NATIVE_SIGNOFF_MNA_MAX_NODES : Nat := 10000000
def NATIVE_SIGNOFF_MNA_MAX_VOLTAGE_SOURCES : Nat := 1000000
def NATIVE_SIGNOFF_THERMAL_MAX_COLS : Nat := 16384
def NATIVE_SIGNOFF_THERMAL_MAX_ROWS : Nat := 16384
def NATIVE_SIGNOFF_ARENA_MAX_BYTES : Nat := 64 * 1024 * 1024 * 1024
def NATIVE_SIGNOFF_MONTE_CARLO_MAX_TRIALS : Nat := 100000000

def MEMORY_SAFETY_NUMERATOR : Nat := 85
def MEMORY_SAFETY_DENOMINATOR : Nat := 100

/-- Mirrors `ExecutionProfile` in `ep-core/src/admission.rs`. -/
inductive ExecutionProfile where
  | browserInteractive
  | nativeDesktop
  | nativeSignoff
  deriving DecidableEq, Repr

def profileRank : ExecutionProfile → Nat
  | .browserInteractive => 0
  | .nativeDesktop => 1
  | .nativeSignoff => 2

/-- Mirrors `AdmissionBudgets` in `ep-core/src/admission.rs`. -/
structure ProfileBudgets where
  quantumDmMaxQubits : Nat
  quantumSvMaxQubits : Nat
  mnaMaxNodes : Nat
  mnaMaxVoltageSources : Nat
  thermalMaxCols : Nat
  thermalMaxRows : Nat
  arenaMaxBytes : Nat
  monteCarloMaxTrials : Nat
  deriving DecidableEq, Repr

def budgetsForProfile : ExecutionProfile → ProfileBudgets
  | .browserInteractive =>
    { quantumDmMaxQubits := QUANTUM_INTERACTIVE_MAX_QUBITS
      quantumSvMaxQubits := QUANTUM_STATEVECTOR_BROWSER_MAX_QUBITS
      mnaMaxNodes := MNA_MAX_NODES
      mnaMaxVoltageSources := MNA_MAX_VOLTAGE_SOURCES
      thermalMaxCols := THERMAL_MAX_COLS
      thermalMaxRows := THERMAL_MAX_ROWS
      arenaMaxBytes := ARENA_MAX_BYTES
      monteCarloMaxTrials := MONTE_CARLO_MAX_TRIALS }
  | .nativeDesktop =>
    { quantumDmMaxQubits := NATIVE_DESKTOP_QUANTUM_DM_MAX_QUBITS
      quantumSvMaxQubits := NATIVE_DESKTOP_QUANTUM_SV_MAX_QUBITS
      mnaMaxNodes := NATIVE_DESKTOP_MNA_MAX_NODES
      mnaMaxVoltageSources := NATIVE_DESKTOP_MNA_MAX_VOLTAGE_SOURCES
      thermalMaxCols := NATIVE_DESKTOP_THERMAL_MAX_COLS
      thermalMaxRows := NATIVE_DESKTOP_THERMAL_MAX_ROWS
      arenaMaxBytes := NATIVE_DESKTOP_ARENA_MAX_BYTES
      monteCarloMaxTrials := NATIVE_DESKTOP_MONTE_CARLO_MAX_TRIALS }
  | .nativeSignoff =>
    { quantumDmMaxQubits := NATIVE_SIGNOFF_QUANTUM_DM_MAX_QUBITS
      quantumSvMaxQubits := NATIVE_SIGNOFF_QUANTUM_SV_MAX_QUBITS
      mnaMaxNodes := NATIVE_SIGNOFF_MNA_MAX_NODES
      mnaMaxVoltageSources := NATIVE_SIGNOFF_MNA_MAX_VOLTAGE_SOURCES
      thermalMaxCols := NATIVE_SIGNOFF_THERMAL_MAX_COLS
      thermalMaxRows := NATIVE_SIGNOFF_THERMAL_MAX_ROWS
      arenaMaxBytes := NATIVE_SIGNOFF_ARENA_MAX_BYTES
      monteCarloMaxTrials := NATIVE_SIGNOFF_MONTE_CARLO_MAX_TRIALS }

/-- Exact overflow-free 85% arena safety budget (`safe_memory_budget_bytes`). -/
def safeMemoryBudgetBytes (arenaMaxBytes : Nat) : Nat :=
  (arenaMaxBytes / MEMORY_SAFETY_DENOMINATOR) * MEMORY_SAFETY_NUMERATOR +
  ((arenaMaxBytes % MEMORY_SAFETY_DENOMINATOR) * MEMORY_SAFETY_NUMERATOR) / MEMORY_SAFETY_DENOMINATOR

/-- Mirrors `estimate_quantum_statevector_bytes` (`16 * 2^n`, failing closed at `n >= 60`). -/
def checkedStatevectorBytes (n : Nat) : Option Nat :=
  if n < 60 then some (16 * 2 ^ n) else none

/-- Checked statevector admission guard mirroring `AdmissionController::admit`. -/
def admitStatevectorChecked (b : ProfileBudgets) (n : Nat) : Bool :=
  match checkedStatevectorBytes n with
  | none => false
  | some bytes =>
    decide (1 ≤ n ∧ n ≤ b.quantumSvMaxQubits ∧ bytes ≤ safeMemoryBudgetBytes b.arenaMaxBytes)

/-- Workload dimensions covered by tiered `ExecutionProfile` admission monotonicity. -/
structure WorkloadRequest where
  quantumDmQubits : Nat
  quantumSvQubits : Nat
  mnaNodes : Nat
  mnaVoltageSources : Nat
  thermalCols : Nat
  thermalRows : Nat
  arenaBytes : Nat
  monteCarloTrials : Nat
  deriving DecidableEq, Repr

def admitProfile (p : ExecutionProfile) (r : WorkloadRequest) : Bool :=
  let b := budgetsForProfile p
  admitStatevectorChecked b r.quantumSvQubits &&
  decide (
    1 ≤ r.quantumDmQubits ∧ r.quantumDmQubits ≤ b.quantumDmMaxQubits ∧
    1 ≤ r.mnaNodes ∧ r.mnaNodes ≤ b.mnaMaxNodes ∧
    r.mnaVoltageSources ≤ b.mnaMaxVoltageSources ∧
    1 ≤ r.thermalCols ∧ r.thermalCols ≤ b.thermalMaxCols ∧
    1 ≤ r.thermalRows ∧ r.thermalRows ≤ b.thermalMaxRows ∧
    1 ≤ r.arenaBytes ∧ r.arenaBytes ≤ b.arenaMaxBytes ∧
    1 ≤ r.monteCarloTrials ∧ r.monteCarloTrials ≤ b.monteCarloMaxTrials
  )

/-- Every budget dimension grows monotonically along
    `BrowserInteractive ≤ NativeDesktop ≤ NativeSignoff`. -/
theorem profileBudgets_monotonic (p1 p2 : ExecutionProfile)
    (h : profileRank p1 ≤ profileRank p2) :
    let b1 := budgetsForProfile p1
    let b2 := budgetsForProfile p2
    b1.quantumDmMaxQubits ≤ b2.quantumDmMaxQubits ∧
    b1.quantumSvMaxQubits ≤ b2.quantumSvMaxQubits ∧
    b1.mnaMaxNodes ≤ b2.mnaMaxNodes ∧
    b1.mnaMaxVoltageSources ≤ b2.mnaMaxVoltageSources ∧
    b1.thermalMaxCols ≤ b2.thermalMaxCols ∧
    b1.thermalMaxRows ≤ b2.thermalMaxRows ∧
    b1.arenaMaxBytes ≤ b2.arenaMaxBytes ∧
    b1.monteCarloMaxTrials ≤ b2.monteCarloMaxTrials := by
  cases p1 <;> cases p2 <;> simp [profileRank] at h <;> decide

private theorem safeMemoryBudgetBytes_mono {a b : Nat} (h : a ≤ b) :
    safeMemoryBudgetBytes a ≤ safeMemoryBudgetBytes b := by
  unfold safeMemoryBudgetBytes MEMORY_SAFETY_NUMERATOR MEMORY_SAFETY_DENOMINATOR
  omega

/-- Admission monotonicity: any workload admitted under a stricter execution
    profile is admitted under every higher-tier execution profile. -/
theorem admitProfile_mono (p1 p2 : ExecutionProfile) (r : WorkloadRequest)
    (h : profileRank p1 ≤ profileRank p2)
    (hadm : admitProfile p1 r = true) :
    admitProfile p2 r = true := by
  have hbud := profileBudgets_monotonic p1 p2 h
  rcases hbud with ⟨hdm, hsv, hmna, hvsrc, hcols, hrows, harena, hmc⟩
  have hsafe : safeMemoryBudgetBytes (budgetsForProfile p1).arenaMaxBytes ≤
               safeMemoryBudgetBytes (budgetsForProfile p2).arenaMaxBytes :=
    safeMemoryBudgetBytes_mono harena
  simp only [admitProfile, Bool.and_eq_true, decide_eq_true_eq] at hadm ⊢
  refine ⟨?_, ?_⟩
  · have hsv1 := hadm.1
    unfold admitStatevectorChecked at hsv1 ⊢
    cases hck : checkedStatevectorBytes r.quantumSvQubits with
    | none => simp [hck] at hsv1
    | some bytes =>
      simp only [hck, decide_eq_true_eq] at hsv1 ⊢
      exact ⟨hsv1.1, Nat.le_trans hsv1.2.1 hsv, Nat.le_trans hsv1.2.2 hsafe⟩
  · rcases hadm.2 with ⟨hd1, hd2, hn1, hn2, hvs, hc1, hc2, hr1, hr2, ha1, ha2, hm1, hm2⟩
    exact ⟨hd1, Nat.le_trans hd2 hdm, hn1, Nat.le_trans hn2 hmna, Nat.le_trans hvs hvsrc,
           hc1, Nat.le_trans hc2 hcols, hr1, Nat.le_trans hr2 hrows,
           ha1, Nat.le_trans ha2 harena, hm1, Nat.le_trans hm2 hmc⟩

/-- Explicit monotonicity chain `BrowserInteractive → NativeDesktop → NativeSignoff`. -/
theorem admitProfile_browser_to_desktop_to_signoff (r : WorkloadRequest)
    (h : admitProfile .browserInteractive r = true) :
    admitProfile .nativeDesktop r = true ∧ admitProfile .nativeSignoff r = true :=
  ⟨admitProfile_mono .browserInteractive .nativeDesktop r (by decide) h,
   admitProfile_mono .browserInteractive .nativeSignoff r (by decide) h⟩

/-- Overflow guard fails closed (`none`) iff `n ≥ 60`. -/
theorem checkedStatevectorBytes_none_iff (n : Nat) :
    checkedStatevectorBytes n = none ↔ 60 ≤ n := by
  unfold checkedStatevectorBytes
  split <;> simp <;> omega

/-- Every admitted byte estimate equals `16 * 2^n` and strictly fits in `u64` (`< 2^64`). -/
theorem checkedStatevectorBytes_some_lt_u64 (n bytes : Nat)
    (h : checkedStatevectorBytes n = some bytes) :
    bytes = 16 * 2 ^ n ∧ bytes < 2 ^ 64 := by
  unfold checkedStatevectorBytes at h
  split at h
  · next hlt =>
    injection h with heq
    subst heq
    refine ⟨rfl, ?_⟩
    have hp : 2 ^ n < 2 ^ 60 := by
      have : 2 ^ n ≤ 2 ^ 59 := pow2_mono (by omega)
      have h59 : 2 ^ 59 < 2 ^ 60 := by decide
      omega
    have h64 : 16 * 2 ^ 60 = 2 ^ 64 := by decide
    omega
  · cases h

/-- Combined overflow-free memory soundness: passing `admitStatevectorChecked`
    guarantees positive qubits, profile ceiling compliance, safe 85% arena bound,
    and strict non-wrapping `u64` fit (`< 2^64`). -/
theorem checkedStatevectorBytes_admit_sound (b : ProfileBudgets) (n : Nat)
    (h : admitStatevectorChecked b n = true) :
    1 ≤ n ∧ n ≤ b.quantumSvMaxQubits ∧
    16 * 2 ^ n ≤ safeMemoryBudgetBytes b.arenaMaxBytes ∧
    16 * 2 ^ n < 2 ^ 64 := by
  unfold admitStatevectorChecked at h
  cases hck : checkedStatevectorBytes n with
  | none => simp [hck] at h
  | some bytes =>
    simp only [hck, decide_eq_true_eq] at h
    have ⟨heq, hlt⟩ := checkedStatevectorBytes_some_lt_u64 n bytes hck
    subst heq
    exact ⟨h.1, h.2.1, h.2.2, hlt⟩

end EpFormal.Admission