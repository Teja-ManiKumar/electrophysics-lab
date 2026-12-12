/-
  EpFormal/CliffordSymplectic.lean
  Mirrors `crates/ep-kernel/ep-quantum/src/qec.rs` (`PauliFrame` H, S, CNOT, CZ).
  Proves involutions, `CZ = H_t · CNOT · H_t`, symmetry, and GF(2) symplectic
  inner-product preservation across all Boolean Pauli frames.
-/

namespace EpFormal.CliffordSymplectic

structure Pauli1 where
  x : Bool
  z : Bool
  deriving DecidableEq, Repr

structure Pauli2 where
  x0 : Bool
  z0 : Bool
  x1 : Bool
  z1 : Bool
  deriving DecidableEq, Repr

def hadamard1 (p : Pauli1) : Pauli1 :=
  { x := p.z, z := p.x }

def phase1 (p : Pauli1) : Pauli1 :=
  { x := p.x, z := xor p.z p.x }

def hadamardTarget (p : Pauli2) : Pauli2 :=
  { x0 := p.x0, z0 := p.z0, x1 := p.z1, z1 := p.x1 }

def cnot01 (p : Pauli2) : Pauli2 :=
  { x0 := p.x0, z0 := xor p.z0 p.z1, x1 := xor p.x1 p.x0, z1 := p.z1 }

def cz01 (p : Pauli2) : Pauli2 :=
  { x0 := p.x0, z0 := xor p.z0 p.x1, x1 := p.x1, z1 := xor p.z1 p.x0 }

def swap01 (p : Pauli2) : Pauli2 :=
  { x0 := p.x1, z0 := p.z1, x1 := p.x0, z1 := p.z0 }

/-- Single-qubit GF(2) symplectic product: `(x1·z2 ⊕ z1·x2)`. -/
def symp1 (p q : Pauli1) : Bool :=
  xor (p.x && q.z) (p.z && q.x)

/-- Two-qubit GF(2) symplectic product. -/
def symp2 (p q : Pauli2) : Bool :=
  xor (xor (p.x0 && q.z0) (p.z0 && q.x0))
      (xor (p.x1 && q.z1) (p.z1 && q.x1))

theorem hadamard1_involutive (p : Pauli1) :
    hadamard1 (hadamard1 p) = p := by
  cases p with
  | mk x z => cases x <;> cases z <;> rfl

theorem phase1_involutive_unsigned_frame (p : Pauli1) :
    phase1 (phase1 p) = p := by
  cases p with
  | mk x z => cases x <;> cases z <;> rfl

theorem cnot01_involutive (p : Pauli2) :
    cnot01 (cnot01 p) = p := by
  cases p with
  | mk x0 z0 x1 z1 => cases x0 <;> cases z0 <;> cases x1 <;> cases z1 <;> rfl

theorem cz01_involutive (p : Pauli2) :
    cz01 (cz01 p) = p := by
  cases p with
  | mk x0 z0 x1 z1 => cases x0 <;> cases z0 <;> cases x1 <;> cases z1 <;> rfl

/-- Directly proves the `qec.rs` contract: `CZ(c, t) = H(t); CNOT(c, t); H(t)`. -/
theorem cz01_eq_h_cnot_h (p : Pauli2) :
    cz01 p = hadamardTarget (cnot01 (hadamardTarget p)) := by
  cases p with
  | mk x0 z0 x1 z1 => cases x0 <;> cases z0 <;> cases x1 <;> cases z1 <;> rfl

theorem cz01_symmetric (p : Pauli2) :
    cz01 (swap01 p) = swap01 (cz01 p) := by
  cases p with
  | mk x0 z0 x1 z1 => cases x0 <;> cases z0 <;> cases x1 <;> cases z1 <;> rfl

theorem hadamard1_preserves_symp1 (p q : Pauli1) :
    symp1 (hadamard1 p) (hadamard1 q) = symp1 p q := by
  cases p with
  | mk px pz =>
    cases q with
    | mk qx qz => cases px <;> cases pz <;> cases qx <;> cases qz <;> rfl

theorem phase1_preserves_symp1 (p q : Pauli1) :
    symp1 (phase1 p) (phase1 q) = symp1 p q := by
  cases p with
  | mk px pz =>
    cases q with
    | mk qx qz => cases px <;> cases pz <;> cases qx <;> cases qz <;> rfl

theorem cnot01_preserves_symp2 (p q : Pauli2) :
    symp2 (cnot01 p) (cnot01 q) = symp2 p q := by
  cases p with
  | mk px0 pz0 px1 pz1 =>
    cases q with
    | mk qx0 qz0 qx1 qz1 =>
      cases px0 <;> cases pz0 <;> cases px1 <;> cases pz1 <;>
      cases qx0 <;> cases qz0 <;> cases qx1 <;> cases qz1 <;> rfl

theorem cz01_preserves_symp2 (p q : Pauli2) :
    symp2 (cz01 p) (cz01 q) = symp2 p q := by
  cases p with
  | mk px0 pz0 px1 pz1 =>
    cases q with
    | mk qx0 qz0 qx1 qz1 =>
      cases px0 <;> cases pz0 <;> cases px1 <;> cases pz1 <;>
      cases qx0 <;> cases qz0 <;> cases qx1 <;> cases qz1 <;> rfl

end EpFormal.CliffordSymplectic