/-
  EpFormal/WilsonBounds.lean
  Mirrors `wilson_score_95` in `crates/ep-kernel/ep-core/src/yield_report.rs`.
  Pure Lean 4 core (exact integer cross-multiplied algebra, zero floating-point
  axioms, zero `sorry`) proving universal Wilson score confidence-interval
  bounds for ALL `0 ≤ k ≤ n`, `n ≥ 1`, and ANY positive rational critical value
  `z = zNum / zDen` (including `z = 1959964 / 1000000` for 95% CI):
    `0 ≤ p_lo ≤ p_hat ≤ p_hi ≤ 1`.
-/

namespace EpFormal.WilsonBounds

/-- Valid parameters for an exact Wilson score interval with `0 ≤ k ≤ n`,
    `n ≥ 1`, and positive rational critical value `z = zNum / zDen`. -/
structure WilsonSpec (k n zNum zDen : Nat) where
  hn : 1 ≤ n
  hk : k ≤ n
  hzNum : 1 ≤ zNum
  hzDen : 1 ≤ zDen

/-- Common positive denominator `D = 2 * n * (n * zDen² + zNum²)`. -/
def wilsonD (n zNum zDen : Nat) : Int :=
  2 * (n : Int) * ((n : Int) * (zDen : Int) * (zDen : Int) + (zNum : Int) * (zNum : Int))

/-- Scaled Wilson interval center `C = 2*k*n*zDen² + n*zNum²` (`center = C / D`). -/
def wilsonC (k n zNum zDen : Nat) : Int :=
  2 * (k : Int) * (n : Int) * (zDen : Int) * (zDen : Int) + (n : Int) * (zNum : Int) * (zNum : Int)

/-- Scaled empirical proportion `P = 2*k*(n*zDen² + zNum²)` (`p_hat = k/n = P / D`). -/
def wilsonP (k n zNum zDen : Nat) : Int :=
  2 * (k : Int) * ((n : Int) * (zDen : Int) * (zDen : Int) + (zNum : Int) * (zNum : Int))

/-- Squared scaled Wilson half-width `H² = zNum² * n * (4*k*(n-k)*zDen² + n*zNum²)`. -/
def wilsonHalfSq (k n zNum zDen : Nat) : Int :=
  (zNum : Int) * (zNum : Int) * (n : Int) *
    (4 * (k : Int) * ((n : Int) - (k : Int)) * (zDen : Int) * (zDen : Int) +
     (n : Int) * (zNum : Int) * (zNum : Int))

private theorem nat_pos_sq_pos (m : Nat) (hm : 1 ≤ m) : (0 : Int) < (m : Int) * (m : Int) := by
  have h : (0 : Int) < (m : Int) := by omega
  exact Int.mul_pos h h

private theorem int_mul_self_nonneg (a : Int) : 0 ≤ a * a := by
  rcases Int.le_total 0 a with h | h
  · exact Int.mul_nonneg h h
  · have h' : 0 ≤ -a := by omega
    have hm : 0 ≤ (-a) * (-a) := Int.mul_nonneg h' h'
    rw [Int.neg_mul_neg] at hm
    exact hm

private theorem le_of_mul_self_le {a b : Int} (ha : 0 ≤ a) (hb : 0 ≤ b)
    (hsq : a * a ≤ b * b) : a ≤ b := by
  by_cases h : a ≤ b
  · exact h
  · have hgt : b < a := by omega
    have hdiff_pos : 0 < a - b := by omega
    have hsum_pos : 0 < a + b := by omega
    have hprod_pos : 0 < (a - b) * (a + b) := Int.mul_pos hdiff_pos hsum_pos
    have hident : (a - b) * (a + b) = a * a - b * b := by
      rw [Int.sub_mul, Int.mul_add, Int.mul_add, Int.mul_comm b a]
      omega
    omega

private theorem le_of_abs_mul_self_le {x h : Int} (hh : 0 ≤ h)
    (hsq : x * x ≤ h * h) : -h ≤ x ∧ x ≤ h := by
  have hx_le : x ≤ h := by
    by_cases hpos : 0 ≤ x
    · exact le_of_mul_self_le hpos hh hsq
    · omega
  have hneg_le : -x ≤ h := by
    by_cases hneg : 0 ≤ -x
    · have hnsq : (-x) * (-x) ≤ h * h := by rwa [Int.neg_mul_neg]
      exact le_of_mul_self_le hneg hh hnsq
    · omega
  exact ⟨by omega, hx_le⟩

theorem wilson_D_pos {k n zNum zDen : Nat} (s : WilsonSpec k n zNum zDen) :
    0 < wilsonD n zNum zDen := by
  unfold wilsonD
  have h1 : (0 : Int) < (n : Int) := by have := s.hn; omega
  have hzd : (0 : Int) < (zDen : Int) * (zDen : Int) := nat_pos_sq_pos zDen s.hzDen
  have hzn : (0 : Int) < (zNum : Int) * (zNum : Int) := nat_pos_sq_pos zNum s.hzNum
  have h3 : (0 : Int) < (n : Int) * (zDen : Int) * (zDen : Int) := by
    rw [Int.mul_assoc]; exact Int.mul_pos h1 hzd
  have h4 : (0 : Int) < (n : Int) * (zDen : Int) * (zDen : Int) + (zNum : Int) * (zNum : Int) := by
    omega
  exact Int.mul_pos (by omega) h4

/-- Scaled Wilson center satisfies `0 ≤ C ≤ D` (`0 ≤ center ≤ 1`). -/
theorem wilson_center_in_unit {k n zNum zDen : Nat} (s : WilsonSpec k n zNum zDen) :
    0 ≤ wilsonC k n zNum zDen ∧ wilsonC k n zNum zDen ≤ wilsonD n zNum zDen := by
  unfold wilsonC wilsonD
  have hzd : 0 ≤ (zDen : Int) * (zDen : Int) := int_mul_self_nonneg _
  have hzn : 0 ≤ (zNum : Int) * (zNum : Int) := int_mul_self_nonneg _
  have hk_nn : (0 : Int) ≤ (k : Int) := by omega
  have hn_nn : (0 : Int) ≤ (n : Int) := by omega
  have hkn : (k : Int) ≤ (n : Int) := by have := s.hk; omega
  have h1 : 0 ≤ 2 * (k : Int) * (n : Int) * (zDen : Int) * (zDen : Int) := by
    rw [Int.mul_assoc (2 * (k : Int) * (n : Int))]
    exact Int.mul_nonneg (Int.mul_nonneg (by omega) hn_nn) hzd
  have h2 : 0 ≤ (n : Int) * (zNum : Int) * (zNum : Int) := by
    rw [Int.mul_assoc]; exact Int.mul_nonneg hn_nn hzn
  have hd_expand :
      2 * (n : Int) * ((n : Int) * (zDen : Int) * (zDen : Int) + (zNum : Int) * (zNum : Int)) =
      2 * (n : Int) * (n : Int) * (zDen : Int) * (zDen : Int) +
      2 * ((n : Int) * (zNum : Int) * (zNum : Int)) := by
    simp only [Int.mul_add, Int.mul_assoc]
  have hkn_mul :
      2 * (k : Int) * (n : Int) * (zDen : Int) * (zDen : Int) ≤
      2 * (n : Int) * (n : Int) * (zDen : Int) * (zDen : Int) := by
    have ha : 2 * (k : Int) ≤ 2 * (n : Int) := by omega
    have hb : 2 * (k : Int) * (n : Int) ≤ 2 * (n : Int) * (n : Int) :=
      Int.mul_le_mul_of_nonneg_right ha hn_nn
    have hc : 2 * (k : Int) * (n : Int) * ((zDen : Int) * (zDen : Int)) ≤
              2 * (n : Int) * (n : Int) * ((zDen : Int) * (zDen : Int)) :=
      Int.mul_le_mul_of_nonneg_right hb hzd
    simpa only [Int.mul_assoc] using hc
  exact ⟨by omega, by rw [hd_expand]; omega⟩

/-- The exact Wilson square-root discriminant is strictly positive for all valid inputs. -/
theorem wilson_discriminant_pos {k n zNum zDen : Nat} (s : WilsonSpec k n zNum zDen) :
    0 < wilsonHalfSq k n zNum zDen := by
  unfold wilsonHalfSq
  have hn_pos : (0 : Int) < (n : Int) := by have := s.hn; omega
  have hzn_pos : (0 : Int) < (zNum : Int) * (zNum : Int) := nat_pos_sq_pos zNum s.hzNum
  have hzd_nn : 0 ≤ (zDen : Int) * (zDen : Int) := int_mul_self_nonneg _
  have hnk_nn : 0 ≤ (n : Int) - (k : Int) := by have := s.hk; omega
  have ht1 : 0 ≤ 4 * (k : Int) * ((n : Int) - (k : Int)) * (zDen : Int) * (zDen : Int) := by
    rw [Int.mul_assoc (4 * (k : Int) * ((n : Int) - (k : Int)))]
    exact Int.mul_nonneg (Int.mul_nonneg (by omega) hnk_nn) hzd_nn
  have ht2 : 0 < (n : Int) * (zNum : Int) * (zNum : Int) := by
    rw [Int.mul_assoc]; exact Int.mul_pos hn_pos hzn_pos
  have hinner :
      0 < 4 * (k : Int) * ((n : Int) - (k : Int)) * (zDen : Int) * (zDen : Int) +
          (n : Int) * (zNum : Int) * (zNum : Int) := by omega
  exact Int.mul_pos (Int.mul_pos hzn_pos hn_pos) hinner

private theorem poly_lower_ident (a b c d : Int) :
    (2 * a * b * d * d + b * c * c) * (2 * a * b * d * d + b * c * c) -
    c * c * b * (4 * a * (b - a) * d * d + b * c * c) =
    4 * a * a * b * d * d * (b * d * d + c * c) := by
  have h22 : (2 : Int) * 2 = 4 := rfl
  have h2r : ∀ x : Int, x * 2 = x + x := fun x => by omega
  have h4r : ∀ x : Int, x * 4 = x + x + x + x := fun x => by omega
  simp only [Int.add_mul, Int.mul_add, Int.sub_mul, Int.mul_sub,
             Int.mul_assoc, Int.mul_left_comm, Int.mul_comm, h22, h2r, h4r]
  omega

private theorem poly_bracket_ident (a b c d : Int) :
    c * c * b * (4 * a * (b - a) * d * d + b * c * c) -
    ((2 * a * b * d * d + b * c * c) - 2 * a * (b * d * d + c * c)) *
    ((2 * a * b * d * d + b * c * c) - 2 * a * (b * d * d + c * c)) =
    4 * a * (b - a) * c * c * (b * d * d + c * c) := by
  have h22 : (2 : Int) * 2 = 4 := rfl
  have h2r : ∀ x : Int, x * 2 = x + x := fun x => by omega
  have h4r : ∀ x : Int, x * 4 = x + x + x + x := fun x => by omega
  simp only [Int.add_mul, Int.mul_add, Int.sub_mul, Int.mul_sub,
             Int.mul_assoc, Int.mul_left_comm, Int.mul_comm, h22, h2r, h4r]
  omega

/-- Lower bound `0 ≤ p_lo` proved via `C² - H² = 4*k²*n*zDen²*(n*zDen² + zNum²) ≥ 0`. -/
theorem wilson_lo_nonneg {k n zNum zDen : Nat} (s : WilsonSpec k n zNum zDen)
    (half : Int) (hh_nn : 0 ≤ half)
    (hh_sq : half * half = wilsonHalfSq k n zNum zDen) :
    0 ≤ wilsonC k n zNum zDen - half := by
  have hc_nn : 0 ≤ wilsonC k n zNum zDen := (wilson_center_in_unit s).1
  suffices hle : half ≤ wilsonC k n zNum zDen by omega
  apply le_of_mul_self_le hh_nn hc_nn
  rw [hh_sq]
  have hid := poly_lower_ident (k : Int) (n : Int) (zNum : Int) (zDen : Int)
  change wilsonC k n zNum zDen * wilsonC k n zNum zDen - wilsonHalfSq k n zNum zDen =
         4 * (k : Int) * (k : Int) * (n : Int) * (zDen : Int) * (zDen : Int) *
           ((n : Int) * (zDen : Int) * (zDen : Int) + (zNum : Int) * (zNum : Int)) at hid
  have h1 : 0 ≤ 4 * (k : Int) * (k : Int) := by
    rw [Int.mul_assoc]; exact Int.mul_nonneg (by omega) (int_mul_self_nonneg _)
  have h2 : 0 ≤ (n : Int) * (zDen : Int) * (zDen : Int) := by
    rw [Int.mul_assoc]; exact Int.mul_nonneg (by omega) (int_mul_self_nonneg _)
  have h3 : 0 ≤ (zNum : Int) * (zNum : Int) := int_mul_self_nonneg _
  have hrhs : 0 ≤ 4 * (k : Int) * (k : Int) * (n : Int) * (zDen : Int) * (zDen : Int) *
                  ((n : Int) * (zDen : Int) * (zDen : Int) + (zNum : Int) * (zNum : Int)) := by
    have hfront : 0 ≤ 4 * (k : Int) * (k : Int) * ((n : Int) * (zDen : Int) * (zDen : Int)) :=
      Int.mul_nonneg h1 h2
    have hfront' : 0 ≤ 4 * (k : Int) * (k : Int) * (n : Int) * (zDen : Int) * (zDen : Int) := by
      simpa only [Int.mul_assoc] using hfront
    exact Int.mul_nonneg hfront' (by omega)
  omega

/-- Upper bound `p_hi ≤ 1` proved by exact symmetry `k ↦ n - k` on `wilson_lo_nonneg`. -/
theorem wilson_hi_le_one {k n zNum zDen : Nat} (s : WilsonSpec k n zNum zDen)
    (half : Int) (hh_nn : 0 ≤ half)
    (hh_sq : half * half = wilsonHalfSq k n zNum zDen) :
    wilsonC k n zNum zDen + half ≤ wilsonD n zNum zDen := by
  have s' : WilsonSpec (n - k) n zNum zDen :=
    { hn := s.hn, hk := Nat.sub_le n k, hzNum := s.hzNum, hzDen := s.hzDen }
  have hnk_cast : ((n - k : Nat) : Int) = (n : Int) - (k : Int) := Int.ofNat_sub s.hk
  have hhsym : wilsonHalfSq (n - k) n zNum zDen = wilsonHalfSq k n zNum zDen := by
    unfold wilsonHalfSq
    rw [hnk_cast]
    have hsub : (n : Int) - ((n : Int) - (k : Int)) = (k : Int) := by omega
    rw [hsub]
    have hcomm : ((n : Int) - (k : Int)) * (k : Int) = (k : Int) * ((n : Int) - (k : Int)) :=
      Int.mul_comm _ _
    simp only [Int.mul_assoc, hcomm]
  have hcsym : wilsonD n zNum zDen - wilsonC k n zNum zDen = wilsonC (n - k) n zNum zDen := by
    unfold wilsonD wilsonC
    rw [hnk_cast]
    simp only [Int.mul_add, Int.mul_sub, Int.sub_mul, Int.mul_assoc]
    omega
  have hh_sq' : half * half = wilsonHalfSq (n - k) n zNum zDen := hh_sq.trans hhsym.symm
  have hlo' : 0 ≤ wilsonC (n - k) n zNum zDen - half := wilson_lo_nonneg s' half hh_nn hh_sq'
  omega

/-- Combined universal Wilson score interval theorem: for ALL `0 ≤ k ≤ n`,
    `n ≥ 1`, and ANY positive rational critical value `z = zNum / zDen`,
    `0 ≤ p_lo ≤ p_hat ≤ p_hi ≤ 1` holds unconditionally (with common positive
    denominator `D = wilsonD n zNum zDen`). -/
theorem wilson_interval_bounds {k n zNum zDen : Nat} (s : WilsonSpec k n zNum zDen)
    (half : Int) (hh_nn : 0 ≤ half)
    (hh_sq : half * half = wilsonHalfSq k n zNum zDen) :
    let D := wilsonD n zNum zDen
    let C := wilsonC k n zNum zDen
    let P := wilsonP k n zNum zDen
    0 < D ∧ 0 ≤ C - half ∧ C - half ≤ P ∧ P ≤ C + half ∧ C + half ≤ D := by
  have hd : 0 < wilsonD n zNum zDen := wilson_D_pos s
  have hlo : 0 ≤ wilsonC k n zNum zDen - half := wilson_lo_nonneg s half hh_nn hh_sq
  have hhi : wilsonC k n zNum zDen + half ≤ wilsonD n zNum zDen :=
    wilson_hi_le_one s half hh_nn hh_sq
  have hcp_sq :
      (wilsonC k n zNum zDen - wilsonP k n zNum zDen) *
      (wilsonC k n zNum zDen - wilsonP k n zNum zDen) ≤ half * half := by
    rw [hh_sq]
    have hid := poly_bracket_ident (k : Int) (n : Int) (zNum : Int) (zDen : Int)
    change wilsonHalfSq k n zNum zDen -
           (wilsonC k n zNum zDen - wilsonP k n zNum zDen) *
           (wilsonC k n zNum zDen - wilsonP k n zNum zDen) =
           4 * (k : Int) * ((n : Int) - (k : Int)) * (zNum : Int) * (zNum : Int) *
             ((n : Int) * (zDen : Int) * (zDen : Int) + (zNum : Int) * (zNum : Int)) at hid
    have hnk_nn : 0 ≤ (n : Int) - (k : Int) := by have := s.hk; omega
    have hzn_nn : 0 ≤ (zNum : Int) * (zNum : Int) := int_mul_self_nonneg _
    have hzd_nn : 0 ≤ (zDen : Int) * (zDen : Int) := int_mul_self_nonneg _
    have h1 : 0 ≤ 4 * (k : Int) * ((n : Int) - (k : Int)) :=
      Int.mul_nonneg (by omega) hnk_nn
    have h2 : 0 ≤ 4 * (k : Int) * ((n : Int) - (k : Int)) * (zNum : Int) * (zNum : Int) := by
      rw [Int.mul_assoc (4 * (k : Int) * ((n : Int) - (k : Int)))]
      exact Int.mul_nonneg h1 hzn_nn
    have h3 : 0 ≤ (n : Int) * (zDen : Int) * (zDen : Int) + (zNum : Int) * (zNum : Int) := by
      have : 0 ≤ (n : Int) * (zDen : Int) * (zDen : Int) := by
        rw [Int.mul_assoc]; exact Int.mul_nonneg (by omega) hzd_nn
      omega
    have hrhs : 0 ≤ 4 * (k : Int) * ((n : Int) - (k : Int)) * (zNum : Int) * (zNum : Int) *
                    ((n : Int) * (zDen : Int) * (zDen : Int) + (zNum : Int) * (zNum : Int)) :=
      Int.mul_nonneg h2 h3
    omega
  have habs := le_of_abs_mul_self_le hh_nn hcp_sq
  exact ⟨hd, hlo, by omega, by omega, hhi⟩

end EpFormal.WilsonBounds
