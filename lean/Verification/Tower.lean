import HaleCore

/-! Architectural laws of a closed, direct-call Hale tower.

The inputs are the complete lower call sites, group memberships, seals
and direct effect labels. The source replay must establish those rows,
including the entry points and all generated helper methods. It checks
the local premises below. No premise assumes a reachability result. -/

namespace HaleTower
open HaleCore

/-- Only direct calls and method memberships are present. In particular
there is no carried dispatch, stdlib interior, bus or missing send. -/
def lower (sites : List CallSite) (members : List (Fn × Locus)) : Lower :=
  { callSites := sites, memberOf := members }

/-- The complete projection read by the tower's laws. Membership rows
affect receiver selection, but do not change the direct edges. -/
def full (sites : List CallSite) (groups : List GroupRow)
    (seals : List Locus) (labels : List LabelRow) : Model :=
  { edges := (lower sites []).canonEdges, groups := groups,
    sealed := seals, directEffects := labels }

variable {sites : List CallSite} {members : List (Fn × Locus)}
  {groups : List GroupRow} {seals : List Locus} {labels : List LabelRow}
  {src dst : Group} {rank : Fn → Nat} {k : Nat} {atom : Atom} {avoid : List Fn}

local notation "M" => full sites groups seals labels

/-- The same reference derivation as the ordinary whole-model package.
The edge list is canonical by construction, for any number of sites. -/
theorem derivation_checked : derivationOk (lower sites members) M = true := by
  have eq : ((lower sites members).canonEdges == (M).edges) = true :=
    beq_iff_eq.mpr rfl
  simp only [derivationOk, eq]
  rfl

/-- Every edge comes from a site, and every site contributes its edge.
This includes repeated calls, self calls and calls across chunk boundaries. -/
theorem edge_iff (e : Edge) :
    e ∈ (M).edges ↔ ∃ c ∈ sites, (⟨.calls, c.owner, c.callee, none⟩ : Edge) = e := by
  change e ∈ (lower sites []).canonEdges ↔ _
  rw [Lower.mem_canonEdges]
  simp [Lower.derivedEdges, Lower.derivedCalls, Lower.derivedBus, lower]

/-- Every per-row premise below can be discharged chunk by chunk. The
flattened list must cover the actual rows, in order, with no omissions. -/
theorem per_chunk {α : Type} {chunks : List (List α)} {p : α → Prop}
    (h : ∀ chunk ∈ chunks, ∀ x ∈ chunk, p x) : ∀ x ∈ chunks.flatten, p x := by
  intro x hx
  obtain ⟨chunk, member, inside⟩ := List.mem_flatten.mp hx
  exact h chunk member x inside

/-- The verifier separately requires a resolved, nonempty locus group. -/
theorem theories_are_sealed {g : Group} (m : Model)
    (h : ∀ l ∈ m.groupLoci g, l ∈ m.sealed) :
    Claim.holds m (.requireSealed g) := h

/-- Rank every method by its owner's layer. Free entry points may use
one rank above the highest layer. No bound on path length is involved. -/
theorem rank_reach {a b : Fn} {v : Via}
    (localRank : ∀ c ∈ sites, rank c.callee ≤ rank c.owner)
    (path : Reach M v avoid a b) : rank b ≤ rank a := by
  induction path with
  | refl => exact Nat.le_refl _
  | step _ step ih =>
    obtain ⟨e, he, _, rfl, rfl, _⟩ := step
    obtain ⟨c, hc, rfl⟩ := (edge_iff e).mp he
    exact Nat.le_trans (localRank c hc) ih

theorem layer_no_upward
    (localRank : ∀ c ∈ sites, rank c.callee ≤ rank c.owner)
    (layer : ∀ f ∈ (M).groupFns src, rank f = k)
    (upper : ∀ f ∈ (M).groupFns dst, k < rank f) :
    Claim.holds M (.forbidReaches src dst ⟨true, true⟩ [] none) := by
  intro a ha b hb path
  have fromLayer := layer a (List.mem_filter.mp ha).1
  have bound := rank_reach localRank path
  rw [fromLayer] at bound
  exact Nat.not_lt_of_ge bound (upper b hb)

/-- For quarantine, each carrier is itself masked. For an unmasked
exclusion the same premise requires absence on every direct row. -/
theorem guarded_effect
    (guarded : ∀ r ∈ labels, atom ∈ r.atoms → r.fn ∈ avoid) :
    Claim.holds M (.forbidReachesEffects src [atom] ⟨true, true⟩ avoid none) := by
  intro a ha b hit path
  obtain ⟨r, hr, bad⟩ := List.any_eq_true.mp hit
  obtain ⟨same, atoms⟩ := (Bool.and_eq_true _ _).mp bad
  obtain ⟨x, hx, found⟩ := List.any_eq_true.mp atoms
  have masked : b ∈ avoid := by
    rw [← beq_iff_eq.mp same]
    exact guarded r hr (by simpa [show x = atom by simpa using found] using hx)
  cases path with
  | refl =>
    have free := (List.mem_filter.mp ha).2
    simp [masked] at free
  | step _ step =>
    obtain ⟨_, _, _, _, _, free⟩ := step
    exact free masked

/-- Apply once per forbidden atom (sorry, custom axiom, native decision,
unsafe declaration and hole). Other atoms such as allocation may occur. -/
theorem no_effect (absent : ∀ r ∈ labels, atom ∉ r.atoms) :
    Claim.holds M (.forbidReachesEffects src [atom] ⟨true, true⟩ [] none) :=
  guarded_effect fun r hr hit => (absent r hr hit).elim

theorem horizon_is_quarantined {horizon : Group}
    (masked : ∀ r ∈ labels, atom ∈ r.atoms → r.fn ∈ (M).groupFns horizon) :
    Claim.holds M (.forbidReachesEffects src [atom] ⟨true, true⟩ ((M).groupFns horizon) none) :=
  guarded_effect masked

/- The executions quantify over all arrangements, instances and hooks
with these lower rows, including the actual assembly of the tower. -/
variable {P : Prog} {c : Config}

theorem layer_runs (link : P.lower = lower sites members)
    (law : Claim.holds M (.forbidReaches src dst ⟨true, true⟩ [] none))
    (exec : Exec P c) :
    ∀ fr ∈ c.running, fr.fn ∈ (M).groupFns dst →
      ∀ a ∈ (M).roots src none, ¬ InScope ⟨true, true⟩ [] a fr :=
  forbidReaches_semantics (by rw [link]; exact derivation_checked) law exec

theorem effect_runs (link : P.lower = lower sites members)
    (law : Claim.holds M (.forbidReachesEffects src [atom] ⟨true, true⟩ avoid none))
    (exec : Exec P c) :
    ∀ fr ∈ c.running, ∀ a ∈ (M).roots src none, InScope ⟨true, true⟩ avoid a fr →
      (M).carriesAny fr.fn [atom] = false := by
  have hd : derivationOk P.lower M = true := by rw [link]; exact derivation_checked
  intro fr hf a ha hs
  obtain ⟨root, path⟩ := inScope_reach hd ((exec_wf exec).1 fr hf) ha hs
  cases hit : (M).carriesAny fr.fn [atom] with
  | false => rfl
  | true => exact (law a root fr.fn hit path).elim

end HaleTower
