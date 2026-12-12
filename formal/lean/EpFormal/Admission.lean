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

end EpFormal.Admission