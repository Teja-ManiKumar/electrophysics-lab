/-
  EpFormal/MultiRadixMargin.lean
  Mirrors `crates/ep-kernel/ep-logic/src/algebra7.rs` and `radix.rs`.
  Proves noise-margin positivity soundness for arbitrary R-ary logic families:
  positive low/high noise margins keep bounded-noise outputs strictly inside
  their intended input band and disjoint from every other symbol interval.
-/

namespace EpFormal.MultiRadixMargin

/-- Exact scaled voltage specification (e.g., nanovolts or microvolts as `Int`)
    for one logic symbol band in an R-ary logic family. -/
structure LogicBand where
  vIL : Int
  vOL : Int
  vOH : Int
  vIH : Int
  deriving DecidableEq, Repr

/-- Low-side static noise margin `NM_low = V_OL - V_IL`. -/
def nmLow (b : LogicBand) : Int := b.vOL - b.vIL

/-- High-side static noise margin `NM_high = V_IH - V_OH`. -/
def nmHigh (b : LogicBand) : Int := b.vIH - b.vOH

/-- Guaranteed symmetric margin `min(NM_low, NM_high)`. -/
def nmMin (b : LogicBand) : Int :=
  if nmLow b ≤ nmHigh b then nmLow b else nmHigh b

/-- Output lies within driven symbol band `[V_OL, V_OH]`. -/
def inOutputBand (b : LogicBand) (v : Int) : Prop :=
  b.vOL ≤ v ∧ v ≤ b.vOH

/-- Input lies strictly within valid acceptance window `(V_IL, V_IH)`. -/
def inStrictInputBand (b : LogicBand) (v : Int) : Prop :=
  b.vIL < v ∧ v < b.vIH

/-- Input lies within closed acceptance window `[V_IL, V_IH]`. -/
def inInputBand (b : LogicBand) (v : Int) : Prop :=
  b.vIL ≤ v ∧ v ≤ b.vIH

/-- Ordered chain of symbol bands with strictly positive inter-level separation
    `V_IH(k) < V_IL(k + 1)`. -/
def strictlySeparated : List LogicBand → Prop
  | [] => True
  | [_] => True
  | b1 :: b2 :: rest => b1.vIH < b2.vIL ∧ strictlySeparated (b2 :: rest)

/-- All bands satisfy ordered thresholds `V_IL ≤ V_OL ≤ V_OH ≤ V_IH`. -/
def bandsOrdered (bands : List LogicBand) : Prop :=
  ∀ b, b ∈ bands → b.vIL ≤ b.vOL ∧ b.vOL ≤ b.vOH ∧ b.vOH ≤ b.vIH

private theorem head_lt_of_separated (b : LogicBand) (rest : List LogicBand)
    (hord : bandsOrdered (b :: rest))
    (hsep : strictlySeparated (b :: rest)) :
    ∀ b', b' ∈ rest → b.vIH < b'.vIL := by
  induction rest generalizing b with
  | nil => intro _ hm; cases hm
  | cons c cs ih =>
    intro b' hb'
    have hbc : b.vIH < c.vIL := hsep.1
    cases hb' with
    | head => exact hbc
    | tail _ htail =>
      have hcOrd : c.vIL ≤ c.vOL ∧ c.vOL ≤ c.vOH ∧ c.vOH ≤ c.vIH :=
        hord c (List.mem_cons_of_mem _ (List.mem_cons_self _ _))
      have hord' : bandsOrdered (c :: cs) :=
        fun x hx => hord x (List.mem_cons_of_mem _ hx)
      have hcLt : c.vIH < b'.vIL := ih c hord' hsep.2 b' htail
      omega

/-- Any valid output voltage perturbed by noise `|eta| < NM_min` remains
    strictly inside the symbol's input acceptance interval `(V_IL, V_IH)`. -/
theorem perturbed_output_stays_in_input_band (b : LogicBand) (vOut eta : Int)
    (hout : inOutputBand b vOut)
    (hlowPos : 0 < nmLow b)
    (hhighPos : 0 < nmHigh b)
    (hnoiseLo : -nmMin b < eta)
    (hnoiseHi : eta < nmMin b) :
    inStrictInputBand b (vOut + eta) := by
  have hminPos : 0 < nmMin b := by
    unfold nmMin
    split <;> omega
  have hminLeLow : nmMin b ≤ nmLow b := by
    unfold nmMin
    split <;> omega
  have hminLeHigh : nmMin b ≤ nmHigh b := by
    unfold nmMin
    split <;> omega
  unfold inOutputBand at hout
  unfold inStrictInputBand nmLow nmHigh at *
  omega

/-- Strictly separated R-ary input acceptance intervals are pairwise disjoint. -/
theorem separated_bands_input_disjoint (bands : List LogicBand)
    (hord : bandsOrdered bands)
    (hsep : strictlySeparated bands) :
    bands.Pairwise (fun b1 b2 => ∀ v : Int, ¬ (inInputBand b1 v ∧ inInputBand b2 v)) := by
  induction bands with
  | nil => exact List.Pairwise.nil
  | cons b rest ih =>
    refine List.Pairwise.cons ?_ (ih (fun x hx => hord x (List.mem_cons_of_mem _ hx)) ?_)
    · intro b' hb' v ⟨h1, h2⟩
      have hlt : b.vIH < b'.vIL := head_lt_of_separated b rest hord hsep b' hb'
      unfold inInputBand at h1 h2
      omega
    · cases rest with
      | nil => trivial
      | cons _ _ => exact hsep.2

/-- Inter-level guard gap width `V_IL(k+1) - V_IH(k)` is strictly positive for
    every adjacent pair in a strictly separated multi-radix family. -/
theorem multi_radix_gap_positive (b1 b2 : LogicBand) (rest : List LogicBand)
    (hsep : strictlySeparated (b1 :: b2 :: rest)) :
    0 < b2.vIL - b1.vIH := by
  have hlt : b1.vIH < b2.vIL := hsep.1
  omega

/-- Combined multi-radix noise-margin soundness: if all bands have positive
    noise margins and strictly separated thresholds, then any perturbed output
    of symbol `i` with `|eta| < NM_min(i)` maps strictly into input band `i`
    and never overlaps any distinct symbol interval `j ≠ i`. -/
theorem multi_radix_no_symbol_aliasing (bands : List LogicBand)
    (i j : Fin bands.length) (hne : i ≠ j)
    (vOut eta : Int)
    (hord : bandsOrdered bands)
    (hsep : strictlySeparated bands)
    (hout : inOutputBand bands[i] vOut)
    (hlowPos : 0 < nmLow bands[i])
    (hhighPos : 0 < nmHigh bands[i])
    (hnoiseLo : -nmMin bands[i] < eta)
    (hnoiseHi : eta < nmMin bands[i]) :
    inStrictInputBand bands[i] (vOut + eta) ∧ ¬ inInputBand bands[j] (vOut + eta) := by
  have hstrict : inStrictInputBand bands[i] (vOut + eta) :=
    perturbed_output_stays_in_input_band bands[i] vOut eta hout hlowPos hhighPos hnoiseLo hnoiseHi
  have hinI : inInputBand bands[i] (vOut + eta) := by
    unfold inStrictInputBand at hstrict
    unfold inInputBand
    omega
  have hpw := separated_bands_input_disjoint bands hord hsep
  have hnotJ : ¬ inInputBand bands[j] (vOut + eta) := by
    intro hinJ
    rcases Nat.lt_or_gt_of_ne (fun h => hne (Fin.ext h)) with hij | hji
    · have hrel := List.pairwise_iff_getElem.mp hpw i.val j.val i.isLt j.isLt hij
      exact hrel (vOut + eta) ⟨hinI, hinJ⟩
    · have hrel := List.pairwise_iff_getElem.mp hpw j.val i.val j.isLt i.isLt hji
      exact hrel (vOut + eta) ⟨hinJ, hinI⟩
  exact ⟨hstrict, hnotJ⟩

end EpFormal.MultiRadixMargin
