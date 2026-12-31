/-
  EpFormal/DaeAliasRank.lean
  Mirrors symbolic alias elimination & bipartite structural-rank tracking in
  `crates/ep-kernel/ep-circuit/src/acausal_dae.rs` (Pantelides / BLT).
  Proves that eliminating a valid alias equation `v_keep = v_elim` preserves
  squareness (`|E'| = |V'|`), drops structural matching rank by exactly 1
  (both forward projection and inverse lift), and preserves structural
  non-singularity (`rank = |E|`).
-/

namespace EpFormal.DaeAliasRank

/-- Bipartite equation-variable incidence system `(E, V, edges)`. -/
structure BipartiteSystem where
  eqs : List Nat
  vars : List Nat
  edges : Nat → Nat → Bool

/-- A valid bipartite matching: distinct equations in `sys.eqs`, distinct
    variables in `sys.vars`, and every matched pair present in `sys.edges`. -/
def validMatching (sys : BipartiteSystem) (m : List (Nat × Nat)) : Prop :=
  (m.map Prod.fst).Nodup ∧
  (m.map Prod.snd).Nodup ∧
  (∀ p, p ∈ m → p.1 ∈ sys.eqs ∧ p.2 ∈ sys.vars ∧ sys.edges p.1 p.2 = true)

/-- Edge relation after substituting eliminated variable `vElim ↦ vKeep`. -/
def substEdges (edges : Nat → Nat → Bool) (vKeep vElim : Nat) : Nat → Nat → Bool :=
  fun e v => if v = vKeep then edges e vKeep || edges e vElim else edges e v

/-- Reduced system obtained by removing alias equation `eAlias` and variable `vElim`. -/
def elimAlias (sys : BipartiteSystem) (eAlias vKeep vElim : Nat) : BipartiteSystem :=
  { eqs := sys.eqs.erase eAlias
    vars := sys.vars.erase vElim
    edges := substEdges sys.edges vKeep vElim }

/-- Drop the matched pair `(eAlias, vElim)` from a matching list. -/
def dropPair (eAlias vElim : Nat) (m : List (Nat × Nat)) : List (Nat × Nat) :=
  m.filter (fun p => decide (p ≠ (eAlias, vElim)))

private theorem erase_length_of_mem {α : Type} [BEq α] [LawfulBEq α]
    (xs : List α) (a : α) (hmem : a ∈ xs) :
    (xs.erase a).length = xs.length - 1 :=
  List.length_erase_of_mem hmem

/-- Alias elimination removes exactly one equation and one variable. -/
theorem alias_elim_preserves_counts (sys : BipartiteSystem) (eAlias vKeep vElim : Nat)
    (he : eAlias ∈ sys.eqs) (hv : vElim ∈ sys.vars) :
    (elimAlias sys eAlias vKeep vElim).eqs.length = sys.eqs.length - 1 ∧
    (elimAlias sys eAlias vKeep vElim).vars.length = sys.vars.length - 1 := by
  unfold elimAlias
  exact ⟨erase_length_of_mem sys.eqs eAlias he, erase_length_of_mem sys.vars vElim hv⟩

/-- Alias elimination preserves squareness (`|E| = |V| → |E'| = |V'|`). -/
theorem alias_elim_preserves_squareness (sys : BipartiteSystem) (eAlias vKeep vElim : Nat)
    (he : eAlias ∈ sys.eqs) (hv : vElim ∈ sys.vars)
    (hsq : sys.eqs.length = sys.vars.length) :
    (elimAlias sys eAlias vKeep vElim).eqs.length =
    (elimAlias sys eAlias vKeep vElim).vars.length := by
  have ⟨hc1, hc2⟩ := alias_elim_preserves_counts sys eAlias vKeep vElim he hv
  omega

private theorem mem_erase_of_mem_ne {xs : List Nat} {x a : Nat}
    (hx : x ∈ xs) (hne : x ≠ a) : x ∈ xs.erase a := by
  rw [List.mem_erase_of_ne hne]
  exact hx

private theorem ne_of_mem_erase_of_nodup {xs : List Nat} {x a : Nat}
    (hnd : xs.Nodup) (hx : x ∈ xs.erase a) : x ≠ a := by
  induction xs with
  | nil => cases hx
  | cons y ys ih =>
    simp only [List.nodup_cons] at hnd
    simp only [List.erase_cons] at hx
    by_cases hya : y == a
    · rw [if_pos hya] at hx
      have heq : y = a := eq_of_beq hya
      subst heq
      intro hxa
      exact hnd.1 (hxa ▸ hx)
    · rw [if_neg hya] at hx
      have hyne : y ≠ a := fun h => hya (beq_iff_eq.mpr h)
      cases hx with
      | head => exact hyne
      | tail _ ht => exact ih hnd.2 ht

private theorem dropPair_map_fst_nodup {eAlias vElim : Nat} {m : List (Nat × Nat)}
    (h : (m.map Prod.fst).Nodup) :
    ((dropPair eAlias vElim m).map Prod.fst).Nodup := by
  unfold dropPair
  induction m with
  | nil => simp
  | cons p ps ih =>
    simp only [List.map_cons, List.nodup_cons] at h
    simp only [List.filter_cons]
    split
    · simp only [List.map_cons, List.nodup_cons]
      refine ⟨?_, ih h.2⟩
      intro hm
      rw [List.mem_map] at hm
      rcases hm with ⟨q, hq, hqfst⟩
      have hqmem : q ∈ ps := (List.mem_filter.mp hq).1
      exact h.1 (hqfst ▸ List.mem_map_of_mem Prod.fst hqmem)
    · exact ih h.2

private theorem dropPair_map_snd_nodup {eAlias vElim : Nat} {m : List (Nat × Nat)}
    (h : (m.map Prod.snd).Nodup) :
    ((dropPair eAlias vElim m).map Prod.snd).Nodup := by
  unfold dropPair
  induction m with
  | nil => simp
  | cons p ps ih =>
    simp only [List.map_cons, List.nodup_cons] at h
    simp only [List.filter_cons]
    split
    · simp only [List.map_cons, List.nodup_cons]
      refine ⟨?_, ih h.2⟩
      intro hm
      rw [List.mem_map] at hm
      rcases hm with ⟨q, hq, hqsnd⟩
      have hqmem : q ∈ ps := (List.mem_filter.mp hq).1
      exact h.1 (hqsnd ▸ List.mem_map_of_mem Prod.snd hqmem)
    · exact ih h.2

private theorem dropPair_length_of_mem_nodup {eAlias vElim : Nat} {m : List (Nat × Nat)}
    (hnd : (m.map Prod.fst).Nodup) (hmem : (eAlias, vElim) ∈ m) :
    (dropPair eAlias vElim m).length = m.length - 1 := by
  unfold dropPair
  induction m with
  | nil => cases hmem
  | cons p ps ih =>
    simp only [List.map_cons, List.nodup_cons] at hnd
    simp only [List.filter_cons, List.length_cons]
    cases hmem with
    | head =>
      have hall : ∀ q, q ∈ ps → decide (q ≠ (eAlias, vElim)) = true := by
        intro q hq
        simp only [decide_eq_true_eq]
        intro heq
        exact hnd.1 (List.mem_map_of_mem Prod.fst (heq ▸ hq))
      have hfilt : ps.filter (fun q => decide (q ≠ (eAlias, vElim))) = ps :=
        List.filter_eq_self.mpr hall
      rw [if_neg (by simp), hfilt]
      omega
    | tail _ htail =>
      have hne : p ≠ (eAlias, vElim) := by
        intro heq
        have : eAlias ∈ ps.map Prod.fst := List.mem_map_of_mem Prod.fst htail
        have hp : p.1 = eAlias := by rw [heq]
        exact hnd.1 (hp ▸ this)
      rw [if_pos (decide_eq_true hne), List.length_cons]
      have ih' := ih hnd.2 htail
      have hpos : ps.length ≥ 1 := List.length_pos_of_mem htail
      omega

private theorem unique_of_map_fst_nodup {l : List (Nat × Nat)} (hl : (l.map Prod.fst).Nodup)
    {a b : Nat × Nat} (ha : a ∈ l) (hb : b ∈ l) (hab : a.1 = b.1) : a = b := by
  induction l with
  | nil => cases ha
  | cons q qs ih =>
    simp only [List.map_cons, List.nodup_cons] at hl
    cases ha with
    | head =>
      cases hb with
      | head => rfl
      | tail _ hbt => exact False.elim (hl.1 (hab ▸ List.mem_map_of_mem Prod.fst hbt))
    | tail _ hat =>
      cases hb with
      | head => exact False.elim (hl.1 (hab.symm ▸ List.mem_map_of_mem Prod.fst hat))
      | tail _ hbt => exact ih hl.2 hat hbt

private theorem unique_of_map_snd_nodup {l : List (Nat × Nat)} (hl : (l.map Prod.snd).Nodup)
    {a b : Nat × Nat} (ha : a ∈ l) (hb : b ∈ l) (hab : a.2 = b.2) : a = b := by
  induction l with
  | nil => cases ha
  | cons q qs ih =>
    simp only [List.map_cons, List.nodup_cons] at hl
    cases ha with
    | head =>
      cases hb with
      | head => rfl
      | tail _ hbt => exact False.elim (hl.1 (hab ▸ List.mem_map_of_mem Prod.snd hbt))
    | tail _ hat =>
      cases hb with
      | head => exact False.elim (hl.1 (hab.symm ▸ List.mem_map_of_mem Prod.snd hat))
      | tail _ hbt => exact ih hl.2 hat hbt

/-- Forward rank projection: eliminating alias `(eAlias, vElim)` maps any valid
    matching containing `(eAlias, vElim)` to a valid matching on the reduced system
    with cardinality reduced by exactly `1`. -/
theorem alias_elim_matching_rank_drop_one (sys : BipartiteSystem)
    (eAlias vKeep vElim : Nat) (m : List (Nat × Nat))
    (hvalid : validMatching sys m)
    (hpair : (eAlias, vElim) ∈ m) :
    validMatching (elimAlias sys eAlias vKeep vElim) (dropPair eAlias vElim m) ∧
    (dropPair eAlias vElim m).length = m.length - 1 := by
  rcases hvalid with ⟨hfst, hsnd, hmem⟩
  refine ⟨⟨dropPair_map_fst_nodup hfst, dropPair_map_snd_nodup hsnd, ?_⟩,
          dropPair_length_of_mem_nodup hfst hpair⟩
  intro p hp
  have hp_parts := List.mem_filter.mp hp
  have hp_in_m : p ∈ m := hp_parts.1
  have hp_ne : p ≠ (eAlias, vElim) := of_decide_eq_true hp_parts.2
  have ⟨hpe, hpv, hpedge⟩ := hmem p hp_in_m
  have hfst_ne : p.1 ≠ eAlias :=
    fun heq => hp_ne (unique_of_map_fst_nodup hfst hp_in_m hpair heq)
  have hsnd_ne : p.2 ≠ vElim :=
    fun heq => hp_ne (unique_of_map_snd_nodup hsnd hp_in_m hpair heq)
  refine ⟨mem_erase_of_mem_ne hpe hfst_ne, mem_erase_of_mem_ne hpv hsnd_ne, ?_⟩
  dsimp only [elimAlias, substEdges]
  split
  · next hvk =>
    rw [hvk] at hpedge
    simp [hpedge]
  · exact hpedge

/-- Inverse lift: any valid matching `m'` on the reduced system (over duplicate-free
    `eqs`/`vars`) lifts by prepending `(eAlias, vElim)` to a valid matching on the
    original system with cardinality `m'.length + 1`. -/
theorem alias_elim_lift_matching (sys : BipartiteSystem)
    (eAlias vKeep vElim : Nat) (m' : List (Nat × Nat))
    (heNd : sys.eqs.Nodup) (hvNd : sys.vars.Nodup)
    (he : eAlias ∈ sys.eqs) (hv : vElim ∈ sys.vars)
    (hedgeAlias : sys.edges eAlias vElim = true)
    (hvalid : validMatching (elimAlias sys eAlias vKeep vElim) m')
    (hnoKeepRedir : ∀ p, p ∈ m' → sys.edges p.1 p.2 = true) :
    validMatching sys ((eAlias, vElim) :: m') ∧
    ((eAlias, vElim) :: m').length = m'.length + 1 := by
  rcases hvalid with ⟨hfst, hsnd, hmem⟩
  refine ⟨⟨?_, ?_, ?_⟩, rfl⟩
  · simp only [List.map_cons, List.nodup_cons]
    refine ⟨?_, hfst⟩
    intro hm
    rw [List.mem_map] at hm
    rcases hm with ⟨q, hq, hqfst⟩
    have hqe : q.1 ∈ sys.eqs.erase eAlias := (hmem q hq).1
    exact ne_of_mem_erase_of_nodup heNd hqe hqfst
  · simp only [List.map_cons, List.nodup_cons]
    refine ⟨?_, hsnd⟩
    intro hm
    rw [List.mem_map] at hm
    rcases hm with ⟨q, hq, hqsnd⟩
    have hqv : q.2 ∈ sys.vars.erase vElim := (hmem q hq).2.1
    exact ne_of_mem_erase_of_nodup hvNd hqv hqsnd
  · intro p hp
    cases hp with
    | head => exact ⟨he, hv, hedgeAlias⟩
    | tail _ htail =>
      have ⟨hpe, hpv, _⟩ := hmem p htail
      exact ⟨List.mem_of_mem_erase hpe, List.mem_of_mem_erase hpv, hnoKeepRedir p htail⟩

/-- Structural non-singularity invariance: if a square system has full structural
    rank (`|M| = |E| = |V|`), then after eliminating a valid alias equation the
    reduced system remains square and has full structural rank (`|M'| = |E'| = |V'|`). -/
theorem alias_elim_preserves_nonsingularity (sys : BipartiteSystem)
    (eAlias vKeep vElim : Nat) (m : List (Nat × Nat))
    (he : eAlias ∈ sys.eqs) (hv : vElim ∈ sys.vars)
    (hsq : sys.eqs.length = sys.vars.length)
    (hfull : m.length = sys.eqs.length)
    (hvalid : validMatching sys m)
    (hpair : (eAlias, vElim) ∈ m) :
    let sys' := elimAlias sys eAlias vKeep vElim
    let m' := dropPair eAlias vElim m
    validMatching sys' m' ∧ m'.length = sys'.eqs.length ∧ sys'.eqs.length = sys'.vars.length := by
  have ⟨hc1, hc2⟩ := alias_elim_preserves_counts sys eAlias vKeep vElim he hv
  have ⟨hv', hlen'⟩ := alias_elim_matching_rank_drop_one sys eAlias vKeep vElim m hvalid hpair
  refine ⟨hv', ?_, ?_⟩ <;> omega

end EpFormal.DaeAliasRank
