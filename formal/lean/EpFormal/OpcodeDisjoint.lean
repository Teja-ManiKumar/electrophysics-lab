/-
  EpFormal/OpcodeDisjoint.lean
  Mirrors ATmega328P instruction decode patterns in `crates/ep-kernel/ep-avr/src/cpu.rs`.
  Proves all 44 core opcode families are canonical (satisfiable) and mutually disjoint
  across all 65,536 `BitVec 16` instruction words.
-/

namespace EpFormal.OpcodeDisjoint

structure OpcodeRule where
  name : String
  mask : BitVec 16
  pattern : BitVec 16
  deriving DecidableEq, Repr

def matchesRule (r : OpcodeRule) (w : BitVec 16) : Bool :=
  (w &&& r.mask) == r.pattern

def ruleCanonical (r : OpcodeRule) : Bool :=
  (r.pattern &&& r.mask) == r.pattern

def rulesDisjointCheck (r1 r2 : OpcodeRule) : Bool :=
  (r1.pattern &&& r2.mask) != (r2.pattern &&& r1.mask)

def allDisjointFrom (r : OpcodeRule) : List OpcodeRule → Bool
  | [] => true
  | x :: xs => rulesDisjointCheck r x && allDisjointFrom r xs

def pairwiseDisjoint : List OpcodeRule → Bool
  | [] => true
  | r :: rs => allDisjointFrom r rs && pairwiseDisjoint rs

def allCanonical : List OpcodeRule → Bool
  | [] => true
  | r :: rs => ruleCanonical r && allCanonical rs

theorem matchesRule_disjoint_of_check (r1 r2 : OpcodeRule)
    (h : rulesDisjointCheck r1 r2 = true) (w : BitVec 16) :
    ¬ (matchesRule r1 w = true ∧ matchesRule r2 w = true) := by
  intro ⟨h1, h2⟩
  simp only [matchesRule, beq_iff_eq] at h1 h2
  simp only [rulesDisjointCheck, bne_iff_ne] at h
  apply h
  calc
    r1.pattern &&& r2.mask = (w &&& r1.mask) &&& r2.mask := by rw [h1]
    _ = w &&& (r1.mask &&& r2.mask) := by rw [BitVec.and_assoc]
    _ = w &&& (r2.mask &&& r1.mask) := by rw [BitVec.and_comm r1.mask r2.mask]
    _ = (w &&& r2.mask) &&& r1.mask := by rw [← BitVec.and_assoc]
    _ = r2.pattern &&& r1.mask := by rw [h2]

theorem allDisjointFrom_sound (r : OpcodeRule) (xs : List OpcodeRule)
    (h : allDisjointFrom r xs = true) :
    ∀ x, x ∈ xs → rulesDisjointCheck r x = true := by
  induction xs with
  | nil => intro _ hx; cases hx
  | cons y ys ih =>
    simp only [allDisjointFrom, Bool.and_eq_true] at h
    intro x hx
    cases hx with
    | head => exact h.1
    | tail _ hmem => exact ih h.2 x hmem

theorem pairwiseDisjoint_sound (rs : List OpcodeRule)
    (h : pairwiseDisjoint rs = true) :
    rs.Pairwise (fun r1 r2 =>
      ∀ w : BitVec 16, ¬ (matchesRule r1 w = true ∧ matchesRule r2 w = true)) := by
  induction rs with
  | nil => exact List.Pairwise.nil
  | cons r xs ih =>
    simp only [pairwiseDisjoint, Bool.and_eq_true] at h
    refine List.Pairwise.cons ?_ (ih h.2)
    intro x hx w
    exact matchesRule_disjoint_of_check r x (allDisjointFrom_sound r xs h.1 x hx) w

theorem allCanonical_sound (rs : List OpcodeRule)
    (h : allCanonical rs = true) :
    ∀ r, r ∈ rs → matchesRule r r.pattern = true := by
  induction rs with
  | nil => intro _ hr; cases hr
  | cons x xs ih =>
    simp only [allCanonical, Bool.and_eq_true] at h
    intro r hr
    cases hr with
    | head => exact h.1
    | tail _ hmem => exact ih h.2 r hmem

/-- 44 core ATmega328P instruction decode patterns from `ep-avr/src/cpu.rs`. -/
def avrCoreRules : List OpcodeRule := [
  -- Exact 16-bit control/system opcodes (0xFFFF)
  { name := "NOP",       mask := BitVec.ofNat 16 0xFFFF, pattern := BitVec.ofNat 16 0x0000 },
  { name := "SLEEP",     mask := BitVec.ofNat 16 0xFFFF, pattern := BitVec.ofNat 16 0x9588 },
  { name := "BREAK",     mask := BitVec.ofNat 16 0xFFFF, pattern := BitVec.ofNat 16 0x9598 },
  { name := "WDR",       mask := BitVec.ofNat 16 0xFFFF, pattern := BitVec.ofNat 16 0x95A8 },
  { name := "RET",       mask := BitVec.ofNat 16 0xFFFF, pattern := BitVec.ofNat 16 0x9508 },
  { name := "RETI",      mask := BitVec.ofNat 16 0xFFFF, pattern := BitVec.ofNat 16 0x9518 },
  { name := "IJMP",      mask := BitVec.ofNat 16 0xFFFF, pattern := BitVec.ofNat 16 0x9409 },
  { name := "ICALL",     mask := BitVec.ofNat 16 0xFFFF, pattern := BitVec.ofNat 16 0x9509 },
  { name := "LPM_Z0",    mask := BitVec.ofNat 16 0xFFFF, pattern := BitVec.ofNat 16 0x95C8 },
  -- 6-bit ALU & multiply opcodes (0xFC00)
  { name := "CPC",       mask := BitVec.ofNat 16 0xFC00, pattern := BitVec.ofNat 16 0x0400 },
  { name := "SBC",       mask := BitVec.ofNat 16 0xFC00, pattern := BitVec.ofNat 16 0x0800 },
  { name := "ADD",       mask := BitVec.ofNat 16 0xFC00, pattern := BitVec.ofNat 16 0x0C00 },
  { name := "CPSE",      mask := BitVec.ofNat 16 0xFC00, pattern := BitVec.ofNat 16 0x1000 },
  { name := "CP",        mask := BitVec.ofNat 16 0xFC00, pattern := BitVec.ofNat 16 0x1400 },
  { name := "SUB",       mask := BitVec.ofNat 16 0xFC00, pattern := BitVec.ofNat 16 0x1800 },
  { name := "ADC",       mask := BitVec.ofNat 16 0xFC00, pattern := BitVec.ofNat 16 0x1C00 },
  { name := "AND",       mask := BitVec.ofNat 16 0xFC00, pattern := BitVec.ofNat 16 0x2000 },
  { name := "EOR",       mask := BitVec.ofNat 16 0xFC00, pattern := BitVec.ofNat 16 0x2400 },
  { name := "OR",        mask := BitVec.ofNat 16 0xFC00, pattern := BitVec.ofNat 16 0x2800 },
  { name := "MOV",       mask := BitVec.ofNat 16 0xFC00, pattern := BitVec.ofNat 16 0x2C00 },
  { name := "MUL",       mask := BitVec.ofNat 16 0xFC00, pattern := BitVec.ofNat 16 0x9C00 },
  -- 4-bit immediate & relative-jump opcodes (0xF000)
  { name := "CPI",       mask := BitVec.ofNat 16 0xF000, pattern := BitVec.ofNat 16 0x3000 },
  { name := "SBCI",      mask := BitVec.ofNat 16 0xF000, pattern := BitVec.ofNat 16 0x4000 },
  { name := "SUBI",      mask := BitVec.ofNat 16 0xF000, pattern := BitVec.ofNat 16 0x5000 },
  { name := "ORI",       mask := BitVec.ofNat 16 0xF000, pattern := BitVec.ofNat 16 0x6000 },
  { name := "ANDI",      mask := BitVec.ofNat 16 0xF000, pattern := BitVec.ofNat 16 0x7000 },
  { name := "RJMP",      mask := BitVec.ofNat 16 0xF000, pattern := BitVec.ofNat 16 0xC000 },
  { name := "RCALL",     mask := BitVec.ofNat 16 0xF000, pattern := BitVec.ofNat 16 0xD000 },
  { name := "LDI",       mask := BitVec.ofNat 16 0xF000, pattern := BitVec.ofNat 16 0xE000 },
  -- 8-bit I/O bit opcodes (0xFF00)
  { name := "CBI",       mask := BitVec.ofNat 16 0xFF00, pattern := BitVec.ofNat 16 0x9800 },
  { name := "SBIC",      mask := BitVec.ofNat 16 0xFF00, pattern := BitVec.ofNat 16 0x9900 },
  { name := "SBI",       mask := BitVec.ofNat 16 0xFF00, pattern := BitVec.ofNat 16 0x9A00 },
  { name := "SBIS",      mask := BitVec.ofNat 16 0xFF00, pattern := BitVec.ofNat 16 0x9B00 },
  -- 11-bit load/store/stack opcodes (0xFE0F)
  { name := "LDS",       mask := BitVec.ofNat 16 0xFE0F, pattern := BitVec.ofNat 16 0x9000 },
  { name := "STS",       mask := BitVec.ofNat 16 0xFE0F, pattern := BitVec.ofNat 16 0x9200 },
  { name := "POP",       mask := BitVec.ofNat 16 0xFE0F, pattern := BitVec.ofNat 16 0x900F },
  { name := "PUSH",      mask := BitVec.ofNat 16 0xFE0F, pattern := BitVec.ofNat 16 0x920F },
  { name := "LD_X",      mask := BitVec.ofNat 16 0xFE0F, pattern := BitVec.ofNat 16 0x900C },
  { name := "LD_X_POST", mask := BitVec.ofNat 16 0xFE0F, pattern := BitVec.ofNat 16 0x900D },
  { name := "LD_X_PRE",  mask := BitVec.ofNat 16 0xFE0F, pattern := BitVec.ofNat 16 0x900E },
  { name := "ST_X",      mask := BitVec.ofNat 16 0xFE0F, pattern := BitVec.ofNat 16 0x920C },
  { name := "ST_X_POST", mask := BitVec.ofNat 16 0xFE0F, pattern := BitVec.ofNat 16 0x920D },
  { name := "ST_X_PRE",  mask := BitVec.ofNat 16 0xFE0F, pattern := BitVec.ofNat 16 0x920E },
  { name := "LD_Z_POST", mask := BitVec.ofNat 16 0xFE0F, pattern := BitVec.ofNat 16 0x9001 }
]

theorem avrCoreRules_count : avrCoreRules.length = 44 := by decide

theorem avrCoreRules_all_canonical :
    ∀ r, r ∈ avrCoreRules → matchesRule r r.pattern = true :=
  allCanonical_sound avrCoreRules (by decide)

theorem avrCoreRules_pairwise_disjoint :
    avrCoreRules.Pairwise (fun r1 r2 =>
      ∀ w : BitVec 16, ¬ (matchesRule r1 w = true ∧ matchesRule r2 w = true)) :=
  pairwiseDisjoint_sound avrCoreRules (by decide)

end EpFormal.OpcodeDisjoint