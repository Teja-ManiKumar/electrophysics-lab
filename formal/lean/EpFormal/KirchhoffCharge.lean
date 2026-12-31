/-
  EpFormal/KirchhoffCharge.lean
  Machine-checked proofs of:
  1. Kirchhoff Current Law (KCL) global current conservation across arbitrary
     finite two-terminal MNA branch lists.
  2. Ward–Dutton charge-conservation identity: if terminal charges satisfy
     `∑_k Q_k(V) = 0` identically, every capacitance matrix column sum vanishes;
     if terminal charges are shift-invariant (`Q_k(V + c·1) = Q_k(V)`), every
     capacitance matrix row sum vanishes.
-/

namespace EpFormal.KirchhoffCharge

/-- Two-terminal MNA branch from node `u` to node `v` carrying current `current`. -/
structure Branch where
  u : Nat
  v : Nat
  current : Int
  deriving DecidableEq, Repr

/-- Current injection contributed by a single branch `b` at node `n`:
    `+I` at `u`, `-I` at `v` (cancelling to `0` if `u = v`), `0` elsewhere. -/
def branchInjection (b : Branch) (n : Nat) : Int :=
  (if n = b.u then b.current else 0) - (if n = b.v then b.current else 0)

/-- Total KCL current injection at node `n` summed over all branches `bs`. -/
def totalInjection (bs : List Branch) (n : Nat) : Int :=
  match bs with
  | [] => 0
  | b :: rest => branchInjection b n + totalInjection rest n

/-- Sum of an integer-valued function over a list of node indices. -/
def sumOver (nodes : List Nat) (f : Nat → Int) : Int :=
  match nodes with
  | [] => 0
  | n :: rest => f n + sumOver rest f

private theorem sumOver_indicator (nodes : List Nat) (target : Nat) (val : Int)
    (hnodup : nodes.Nodup) (hmem : target ∈ nodes) :
    sumOver nodes (fun n => if n = target then val else 0) = val := by
  induction nodes with
  | nil => cases hmem
  | cons x xs ih =>
    simp only [List.nodup_cons] at hnodup
    simp only [sumOver]
    cases hmem with
    | head =>
      have hzero : sumOver xs (fun n => if n = target then val else 0) = 0 := by
        clear ih
        induction xs with
        | nil => rfl
        | cons y ys ihy =>
          have hyne : y ≠ target := by
            intro heq
            exact hnodup.1 (heq ▸ List.mem_cons_self _ _)
          have hnotmem : target ∉ ys := by
            intro hm
            exact hnodup.1 (List.mem_cons_of_mem _ hm)
          simp only [sumOver, if_neg hyne, Int.zero_add]
          exact ihy ⟨hnotmem, (List.nodup_cons.mp hnodup.2).2⟩
      simp [hzero]
    | tail _ htail =>
      have hxne : x ≠ target := by
        intro heq
        exact hnodup.1 (heq ▸ htail)
      simp only [if_neg hxne, Int.zero_add]
      exact ih hnodup.2 htail

private theorem sumOver_sub (nodes : List Nat) (f g : Nat → Int) :
    sumOver nodes (fun n => f n - g n) = sumOver nodes f - sumOver nodes g := by
  induction nodes with
  | nil => rfl
  | cons _ _ ih =>
    simp only [sumOver, ih]
    omega

private theorem sumOver_add (nodes : List Nat) (f g : Nat → Int) :
    sumOver nodes (fun n => f n + g n) = sumOver nodes f + sumOver nodes g := by
  induction nodes with
  | nil => rfl
  | cons _ _ ih =>
    simp only [sumOver, ih]
    omega

private theorem sumOver_zero (nodes : List Nat) :
    sumOver nodes (fun _ => (0 : Int)) = 0 := by
  induction nodes with
  | nil => rfl
  | cons _ _ ih =>
    simp only [sumOver, ih]
    omega

/-- A single two-terminal branch injects identically zero net current across all nodes. -/
theorem kcl_single_branch_zero (nodes : List Nat) (b : Branch)
    (hnodup : nodes.Nodup) (hu : b.u ∈ nodes) (hv : b.v ∈ nodes) :
    sumOver nodes (branchInjection b) = 0 := by
  unfold branchInjection
  rw [sumOver_sub]
  rw [sumOver_indicator nodes b.u b.current hnodup hu]
  rw [sumOver_indicator nodes b.v b.current hnodup hv]
  omega

/-- Kirchhoff Current Law (KCL): for any finite two-terminal branch list whose
    endpoints lie in `nodes`, the sum of net injections across all nodes is `0`. -/
theorem kcl_global_current_conservation (nodes : List Nat) (bs : List Branch)
    (hnodup : nodes.Nodup)
    (hend : ∀ b, b ∈ bs → b.u ∈ nodes ∧ b.v ∈ nodes) :
    sumOver nodes (totalInjection bs) = 0 := by
  induction bs with
  | nil =>
    exact sumOver_zero nodes
  | cons b rest ih =>
    have hb : b.u ∈ nodes ∧ b.v ∈ nodes := hend b (List.mem_cons_self _ _)
    have hrest : ∀ b', b' ∈ rest → b'.u ∈ nodes ∧ b'.v ∈ nodes :=
      fun b' hb' => hend b' (List.mem_cons_of_mem _ hb')
    change sumOver nodes (fun n => branchInjection b n + totalInjection rest n) = 0
    rw [sumOver_add, kcl_single_branch_zero nodes b hnodup hb.1 hb.2, ih hrest]
    omega

/-- Terminal charge model indexed by terminal `i` and node-voltage vector `v`. -/
abbrev ChargeModel := Nat → (Nat → Int) → Int

/-- Differential / finite-difference terminal capacitance entry `C_{ij}`
    for perturbation `step` on terminal `j` around bias state `v`. -/
def capEntry (Q : ChargeModel) (v : Nat → Int) (step : Int) (i j : Nat) : Int :=
  Q i (fun k => v k + if k = j then step else 0) - Q i v

/-- Exact local Jacobian predicate stating `dQ_i = ∑_j C_{ij} · δ_j`. -/
def IsChargeJacobianAt (terms : List Nat) (Q : ChargeModel)
    (v : Nat → Int) (C : Nat → Nat → Int) : Prop :=
  ∀ (i : Nat) (δ : Nat → Int),
    Q i (fun k => v k + δ k) - Q i v = sumOver terms (fun j => C i j * δ j)

/-- Ward–Dutton column-sum conservation: if total terminal charge sums to zero
    at every bias state (`∑_i Q_i(V) = 0`), then every capacitance matrix
    column sum `∑_i C_{ij}` is identically zero. -/
theorem ward_dutton_column_sum_zero (terms : List Nat) (Q : ChargeModel)
    (v : Nat → Int) (step : Int) (j : Nat)
    (hcons : ∀ w : Nat → Int, sumOver terms (fun i => Q i w) = 0) :
    sumOver terms (fun i => capEntry Q v step i j) = 0 := by
  unfold capEntry
  rw [sumOver_sub]
  rw [hcons (fun k => v k + if k = j then step else 0)]
  rw [hcons v]
  omega

/-- Ward–Dutton row-sum conservation: if terminal charge `Q_i` is invariant under
    uniform voltage shifts `V ↦ V + c·1`, then every capacitance matrix row sum
    `∑_j C_{ij}` is identically zero. -/
theorem ward_dutton_row_sum_zero (terms : List Nat) (Q : ChargeModel)
    (v : Nat → Int) (C : Nat → Nat → Int) (i : Nat)
    (hjac : IsChargeJacobianAt terms Q v C)
    (hshift : ∀ c : Int, Q i (fun k => v k + c) = Q i v) :
    sumOver terms (fun j => C i j) = 0 := by
  have h1 := hjac i (fun _ => (1 : Int))
  have hs := hshift 1
  have heq : sumOver terms (fun j => C i j * 1) = sumOver terms (fun j => C i j) := by
    clear h1 hs hjac hshift
    induction terms with
    | nil => rfl
    | cons _ _ ih =>
      simp only [sumOver, ih]
      omega
  rw [heq] at h1
  omega

/-- Combined Ward–Dutton charge conservation theorem: total-charge neutrality
    forces zero column sums (`∑_i C_{ij} = 0`) and gauge/shift invariance forces
    zero row sums (`∑_j C_{ij} = 0`) for all terminals. -/
theorem ward_dutton_row_and_col_sum_zero (terms : List Nat) (Q : ChargeModel)
    (v : Nat → Int) (C : Nat → Nat → Int) (step : Int)
    (hcons : ∀ w : Nat → Int, sumOver terms (fun i => Q i w) = 0)
    (hjac : IsChargeJacobianAt terms Q v C)
    (hshift : ∀ (i : Nat) (c : Int), Q i (fun k => v k + c) = Q i v) :
    (∀ j, sumOver terms (fun i => capEntry Q v step i j) = 0) ∧
    (∀ i, sumOver terms (fun j => C i j) = 0) :=
  ⟨fun j => ward_dutton_column_sum_zero terms Q v step j hcons,
   fun i => ward_dutton_row_sum_zero terms Q v C i hjac (hshift i)⟩

end EpFormal.KirchhoffCharge
