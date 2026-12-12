/-
  EpFormal/SymplecticEnergy.lean
  Mirrors `crates/ep-kernel/ep-mech/src/motor.rs` (`step_dc_motor_midpoint`).
  Proves exact discrete electromechanical energy conservation for every step size `dt`:
    Δ(1/2 L i^2 + 1/2 J ω^2) + dt · (R i_m^2 + B ω_m^2 + τ_load ω_m) = dt · V i_m
  (scaled by 4 in `Int` to remain exact and axiom-free without external libraries).
-/

namespace EpFormal.SymplecticEnergy

theorem diff_mul_sum (a b : Int) :
    (b - a) * (a + b) = b * b - a * a := by
  rw [Int.sub_mul, Int.mul_add, Int.mul_add, Int.mul_comm a b]
  omega

/-- Universal discrete energy balance for the implicit-midpoint brushed DC motor step. -/
theorem motor_midpoint_energy_conservation
    (L J R B K V tauLoad dt i0 i1 w0 w1 : Int)
    (h_elec : 2 * L * (i1 - i0) = dt * (2 * V - R * (i0 + i1) - K * (w0 + w1)))
    (h_mech : 2 * J * (w1 - w0) = dt * (K * (i0 + i1) - B * (w0 + w1) - 2 * tauLoad)) :
    2 * (L * (i1 * i1 - i0 * i0) + J * (w1 * w1 - w0 * w0)) +
      dt * (R * (i0 + i1) * (i0 + i1) + B * (w0 + w1) * (w0 + w1) + 2 * tauLoad * (w0 + w1)) =
    dt * (2 * V * (i0 + i1)) := by
  have he_raw : 2 * L * (i1 - i0) * (i0 + i1) =
      dt * (2 * V - R * (i0 + i1) - K * (w0 + w1)) * (i0 + i1) :=
    congrArg (· * (i0 + i1)) h_elec
  have hm_raw : 2 * J * (w1 - w0) * (w0 + w1) =
      dt * (K * (i0 + i1) - B * (w0 + w1) - 2 * tauLoad) * (w0 + w1) :=
    congrArg (· * (w0 + w1)) h_mech
  have h_el_lhs : 2 * L * (i1 - i0) * (i0 + i1) = 2 * (L * (i1 * i1 - i0 * i0)) := by
    calc
      2 * L * (i1 - i0) * (i0 + i1) = 2 * L * ((i1 - i0) * (i0 + i1)) := by
        rw [Int.mul_assoc]
      _ = 2 * L * (i1 * i1 - i0 * i0) := by
        rw [diff_mul_sum i0 i1]
      _ = 2 * (L * (i1 * i1 - i0 * i0)) := by
        rw [Int.mul_assoc]
  have h_me_lhs : 2 * J * (w1 - w0) * (w0 + w1) = 2 * (J * (w1 * w1 - w0 * w0)) := by
    calc
      2 * J * (w1 - w0) * (w0 + w1) = 2 * J * ((w1 - w0) * (w0 + w1)) := by
        rw [Int.mul_assoc]
      _ = 2 * J * (w1 * w1 - w0 * w0) := by
        rw [diff_mul_sum w0 w1]
      _ = 2 * (J * (w1 * w1 - w0 * w0)) := by
        rw [Int.mul_assoc]
  have hcross : K * (w0 + w1) * (i0 + i1) = K * (i0 + i1) * (w0 + w1) := by
    calc
      K * (w0 + w1) * (i0 + i1) = K * ((w0 + w1) * (i0 + i1)) := Int.mul_assoc K (w0 + w1) (i0 + i1)
      _ = K * ((i0 + i1) * (w0 + w1)) := by rw [Int.mul_comm (w0 + w1) (i0 + i1)]
      _ = K * (i0 + i1) * (w0 + w1) := (Int.mul_assoc K (i0 + i1) (w0 + w1)).symm
  have h_el_rhs :
      dt * (2 * V - R * (i0 + i1) - K * (w0 + w1)) * (i0 + i1) =
      dt * (2 * V * (i0 + i1)) - dt * (R * (i0 + i1) * (i0 + i1)) -
        dt * (K * (i0 + i1) * (w0 + w1)) := by
    rw [Int.mul_assoc, Int.sub_mul, Int.sub_mul, Int.mul_sub, Int.mul_sub, hcross]
  have h_me_rhs :
      dt * (K * (i0 + i1) - B * (w0 + w1) - 2 * tauLoad) * (w0 + w1) =
      dt * (K * (i0 + i1) * (w0 + w1)) - dt * (B * (w0 + w1) * (w0 + w1)) -
        dt * (2 * tauLoad * (w0 + w1)) := by
    rw [Int.mul_assoc, Int.sub_mul, Int.sub_mul, Int.mul_sub, Int.mul_sub]
  rw [h_el_lhs, h_el_rhs] at he_raw
  rw [h_me_lhs, h_me_rhs] at hm_raw
  rw [Int.mul_add, Int.mul_add, Int.mul_add]
  omega

/-- Locked-rotor specialization (`ω0 = ω1 = 0`, matching `motor.rs` locked-rotor branch). -/
theorem locked_rotor_rl_energy_conservation
    (L R V dt i0 i1 : Int)
    (h_rl : 2 * L * (i1 - i0) = dt * (2 * V - R * (i0 + i1))) :
    2 * (L * (i1 * i1 - i0 * i0)) + dt * (R * (i0 + i1) * (i0 + i1)) =
    dt * (2 * V * (i0 + i1)) := by
  have h_elec : 2 * L * (i1 - i0) = dt * (2 * V - R * (i0 + i1) - 0 * (0 + 0)) := by
    simpa using h_rl
  have h_mech : 2 * 0 * (0 - 0) = dt * (0 * (i0 + i1) - 0 * (0 + 0) - 2 * 0) := by
    simp
  have h := motor_midpoint_energy_conservation L 0 R 0 0 V 0 dt i0 i1 0 0 h_elec h_mech
  simpa using h

end EpFormal.SymplecticEnergy