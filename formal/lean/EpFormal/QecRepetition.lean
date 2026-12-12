/-
  EpFormal/QecRepetition.lean
  Mirrors `ep-quantum` distance-3 and distance-5 repetition code decoding.
  Proves exact error-correction thresholds over GF(2) for all codewords and error patterns.
-/

namespace EpFormal.QecRepetition

def bitWeight (b : Bool) : Nat :=
  if b then 1 else 0

def weight3 (e0 e1 e2 : Bool) : Nat :=
  bitWeight e0 + bitWeight e1 + bitWeight e2

def weight5 (e0 e1 e2 e3 e4 : Bool) : Nat :=
  bitWeight e0 + bitWeight e1 + bitWeight e2 + bitWeight e3 + bitWeight e4

/-- Distance-3 parity-check syndrome decoder: `s0 = b0 ⊕ b1`, `s1 = b1 ⊕ b2`. -/
def syndromeDecode3 (b0 b1 b2 : Bool) : Bool :=
  let s0 := xor b0 b1
  let s1 := xor b1 b2
  match s0, s1 with
  | false, false => b0
  | true,  false => !b0
  | true,  true  => b0
  | false, true  => b0

def majority3 (b0 b1 b2 : Bool) : Bool :=
  (b0 && b1) || (b0 && b2) || (b1 && b2)

/-- Distance-5 minimum-weight (majority) decoder. -/
def decode5 (b0 b1 b2 b3 b4 : Bool) : Bool :=
  decide (weight5 b0 b1 b2 b3 b4 ≥ 3)

theorem syndromeDecode3_eq_majority3 (b0 b1 b2 : Bool) :
    syndromeDecode3 b0 b1 b2 = majority3 b0 b1 b2 := by
  cases b0 <;> cases b1 <;> cases b2 <;> rfl

theorem decode3_corrects_all_weight_le_1 (m e0 e1 e2 : Bool)
    (hw : weight3 e0 e1 e2 ≤ 1) :
    syndromeDecode3 (xor m e0) (xor m e1) (xor m e2) = m := by
  cases m <;> cases e0 <;> cases e1 <;> cases e2 <;> simp [weight3, bitWeight] at hw <;> rfl

theorem decode3_fails_all_weight_ge_2 (m e0 e1 e2 : Bool)
    (hw : weight3 e0 e1 e2 ≥ 2) :
    syndromeDecode3 (xor m e0) (xor m e1) (xor m e2) ≠ m := by
  cases m <;> cases e0 <;> cases e1 <;> cases e2 <;> simp [weight3, bitWeight] at hw <;> decide

theorem decode5_corrects_all_weight_le_2 (m e0 e1 e2 e3 e4 : Bool)
    (hw : weight5 e0 e1 e2 e3 e4 ≤ 2) :
    decode5 (xor m e0) (xor m e1) (xor m e2) (xor m e3) (xor m e4) = m := by
  cases m <;> cases e0 <;> cases e1 <;> cases e2 <;> cases e3 <;> cases e4 <;>
    simp [weight5, bitWeight] at hw <;> rfl

theorem decode5_fails_all_weight_ge_3 (m e0 e1 e2 e3 e4 : Bool)
    (hw : weight5 e0 e1 e2 e3 e4 ≥ 3) :
    decode5 (xor m e0) (xor m e1) (xor m e2) (xor m e3) (xor m e4) ≠ m := by
  cases m <;> cases e0 <;> cases e1 <;> cases e2 <;> cases e3 <;> cases e4 <;>
    simp [weight5, bitWeight] at hw <;> decide

end EpFormal.QecRepetition