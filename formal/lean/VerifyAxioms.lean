import EpFormal

-- Admission (11 theorems: 5 base + 6 tiered monotonicity / overflow soundness)
#print axioms EpFormal.Admission.admitQuantumInteractive_iff
#print axioms EpFormal.Admission.admitOffline_iff
#print axioms EpFormal.Admission.admitMna_fail_closed
#print axioms EpFormal.Admission.admitThermalGrid_fail_closed
#print axioms EpFormal.Admission.admitMonteCarlo_fail_closed
#print axioms EpFormal.Admission.profileBudgets_monotonic
#print axioms EpFormal.Admission.admitProfile_mono
#print axioms EpFormal.Admission.admitProfile_browser_to_desktop_to_signoff
#print axioms EpFormal.Admission.checkedStatevectorBytes_none_iff
#print axioms EpFormal.Admission.checkedStatevectorBytes_some_lt_u64
#print axioms EpFormal.Admission.checkedStatevectorBytes_admit_sound

-- Clifford Symplectic Algebra (10 theorems)
#print axioms EpFormal.CliffordSymplectic.hadamard1_involutive
#print axioms EpFormal.CliffordSymplectic.phase1_involutive_unsigned_frame
#print axioms EpFormal.CliffordSymplectic.cnot01_involutive
#print axioms EpFormal.CliffordSymplectic.cz01_involutive
#print axioms EpFormal.CliffordSymplectic.cz01_eq_h_cnot_h
#print axioms EpFormal.CliffordSymplectic.cz01_symmetric
#print axioms EpFormal.CliffordSymplectic.hadamard1_preserves_symp1
#print axioms EpFormal.CliffordSymplectic.phase1_preserves_symp1
#print axioms EpFormal.CliffordSymplectic.cnot01_preserves_symp2
#print axioms EpFormal.CliffordSymplectic.cz01_preserves_symp2

-- QEC Repetition Codes (5 theorems)
#print axioms EpFormal.QecRepetition.syndromeDecode3_eq_majority3
#print axioms EpFormal.QecRepetition.decode3_corrects_all_weight_le_1
#print axioms EpFormal.QecRepetition.decode3_fails_all_weight_ge_2
#print axioms EpFormal.QecRepetition.decode5_corrects_all_weight_le_2
#print axioms EpFormal.QecRepetition.decode5_fails_all_weight_ge_3

-- AVR 16-bit Opcode Disjointness (3 theorems)
#print axioms EpFormal.OpcodeDisjoint.avrCoreRules_count
#print axioms EpFormal.OpcodeDisjoint.avrCoreRules_all_canonical
#print axioms EpFormal.OpcodeDisjoint.avrCoreRules_pairwise_disjoint

-- MNA Kirchhoff Current & Ward-Dutton Charge Conservation (5 theorems)
#print axioms EpFormal.KirchhoffCharge.kcl_single_branch_zero
#print axioms EpFormal.KirchhoffCharge.kcl_global_current_conservation
#print axioms EpFormal.KirchhoffCharge.ward_dutton_column_sum_zero
#print axioms EpFormal.KirchhoffCharge.ward_dutton_row_sum_zero
#print axioms EpFormal.KirchhoffCharge.ward_dutton_row_and_col_sum_zero

-- Multi-Radix Noise-Margin Positivity Soundness (4 theorems)
#print axioms EpFormal.MultiRadixMargin.perturbed_output_stays_in_input_band
#print axioms EpFormal.MultiRadixMargin.separated_bands_input_disjoint
#print axioms EpFormal.MultiRadixMargin.multi_radix_gap_positive
#print axioms EpFormal.MultiRadixMargin.multi_radix_no_symbol_aliasing

-- Pantelides / BLT Alias Elimination Structural Rank Conservation (5 theorems)
#print axioms EpFormal.DaeAliasRank.alias_elim_preserves_counts
#print axioms EpFormal.DaeAliasRank.alias_elim_preserves_squareness
#print axioms EpFormal.DaeAliasRank.alias_elim_matching_rank_drop_one
#print axioms EpFormal.DaeAliasRank.alias_elim_lift_matching
#print axioms EpFormal.DaeAliasRank.alias_elim_preserves_nonsingularity

-- Exact Wilson Score Confidence-Interval Bounds (6 theorems)
#print axioms EpFormal.WilsonBounds.wilson_D_pos
#print axioms EpFormal.WilsonBounds.wilson_center_in_unit
#print axioms EpFormal.WilsonBounds.wilson_discriminant_pos
#print axioms EpFormal.WilsonBounds.wilson_lo_nonneg
#print axioms EpFormal.WilsonBounds.wilson_hi_le_one
#print axioms EpFormal.WilsonBounds.wilson_interval_bounds
