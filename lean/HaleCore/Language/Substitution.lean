import Language.Composition
import Language.Observation

/-! Construct a standard closure certificate from other checked closures.
A selected step can use a component's own closure or enter another
component at an unmasked root. The latter case includes a reachable
hole, a newly bound route, and a callback to a previous component. -/
namespace HaleCore.Composition

/-- Use the model actually named by the local checker, including any
slice. Qualification translates local function indices to the joined
table. Coverage is checked in the joined table even when names alias. -/
structure Part where
  model : Model
  claim : Claim
  cert : Cert
  qualify : Fn → Fn := id

private def supported : Claim → Bool
  | .forbidReaches .. | .forbidReachesEffects .. => true
  | _ => false

private def starts (m : Model) : Claim → List Fn
  | .forbidReaches g _ _ av d | .forbidReachesEffects g _ _ av d => m.reachRoots g d av
  | _ => []

private def targets (m : Model) : Claim → Fn → List Fn
  | .forbidReaches _ _ v av _ | .forbidReachesEffects _ _ v av _ => stepTargets m v av
  | _ => fun _ => []

private def forbidden (m : Model) : Claim → Fn → Bool
  | .forbidReaches _ d _ _ _ => (m.groupFns d).contains
  | .forbidReachesEffects _ atoms _ _ _ => fun x => m.carriesAny x atoms
  | _ => fun _ => true

/-- The existing checker stores the targets of positive-length walks.
The roots themselves are also protected, even at length zero. -/
private def Safe (m : Model) (c : Claim) (body : List Fn) : Prop :=
  (∀ a ∈ starts m c ++ body, ∀ b ∈ targets m c a, b ∈ body) ∧
  ∀ a ∈ starts m c ++ body, forbidden m c a = false

private theorem closed_iff {m : Model} {v : Via} {av roots body : List Fn} :
    closedFrom m v av roots body = true ↔
    ∀ a ∈ roots ++ body, ∀ b ∈ stepTargets m v av a, b ∈ body := by
  simp only [closedFrom, Bool.and_eq_true, List.all_eq_true, List.contains_iff_mem,
    List.mem_append]
  exact ⟨fun h a ha => ha.elim (h.1 a) (h.2 a),
    fun h => ⟨fun a ha => h a (.inl ha), fun a ha => h a (.inr ha)⟩⟩

private theorem accepted {m : Model} {c : Claim} {body : List Fn} (kind : supported c = true) :
    check c m (.closure body) = true ↔ Safe m c body := by
  cases c <;> simp only [supported] at kind <;> try contradiction
  · simp only [check, Safe, starts, targets, forbidden, Bool.and_eq_true, closed_iff,
      List.all_eq_true, Bool.not_eq_true', Bool.eq_false_iff, List.mem_append]
    grind
  · simp only [check, Safe, starts, targets, forbidden, Bool.and_eq_true, closed_iff,
      List.all_eq_true, Bool.not_eq_true']

private def Part.body (p : Part) := match p.cert with
  | .closure xs => xs
  | _ => []

private def Part.valid (p : Part) : Bool :=
  supported p.claim && (p.cert matches .closure _) && check p.claim p.model p.cert

private def Part.region (p : Part) := starts p.model p.claim ++ p.body

private theorem Part.safe {p : Part} (ok : p.valid = true) : Safe p.model p.claim p.body := by
  rcases p with ⟨m, c, k, q⟩
  cases k <;> simp [valid, body] at ok ⊢
  exact (accepted ok.1).mp ok.2

private def entries (parts : List Part) :=
  parts.flatMap fun p => (starts p.model p.claim).map p.qualify

private def region (parts : List Part) :=
  parts.flatMap fun p => p.region.map p.qualify

private theorem entry_mem {parts : List Part} {x : Fn} (start : x ∈ entries parts) :
    x ∈ region parts := by
  obtain ⟨p, member, y, hy, rfl⟩ := by simpa [entries] using start
  exact List.mem_flatMap.mpr ⟨p, member, List.mem_map.mpr
    ⟨y, List.mem_append_left _ hy, rfl⟩⟩

private def Part.internal (p : Part) (a b : Fn) : Bool :=
  p.region.any fun x => p.qualify x == a &&
    (targets p.model p.claim x).any fun y => p.qualify y == b

/-- Only selected edges leaving a covered source need evidence. An
entry may be supplied by any checked part, including the same part.
A new observation on a protected vertex must reflect a forbidden
observation in the supplying part. -/
private def compatible (parts : List Part) (m : Model) (c : Claim) : Bool :=
  supported c && parts.all Part.valid &&
  (starts m c).all (entries parts).contains &&
  (region parts).all (fun a => (targets m c a).all fun b =>
    (entries parts).contains b || parts.any fun p => p.internal a b) &&
  parts.all fun p => p.region.all fun x =>
    !forbidden m c (p.qualify x) || forbidden p.model p.claim x

/-- A refusal supplies no verdict. A successful result is an ordinary
`Cert`, suitable for reuse as another part or with `check_sound`. -/
def compose? (parts : List Part) (m : Model) (c : Claim) : Option Cert :=
  if compatible parts m c then some (.closure (region parts)) else none

theorem compose_checked {parts : List Part} {m : Model} {c : Claim} {k : Cert}
    (ok : compose? parts m c = some k) : check c m k = true := by
  unfold compose? at ok
  split at ok <;> try contradiction
  next valid =>
    cases ok
    simp only [compatible, Bool.and_eq_true, List.all_eq_true, List.contains_iff_mem,
      Bool.or_eq_true, Bool.not_eq_true', List.any_eq_true] at valid
    obtain ⟨⟨⟨⟨kind, localOk⟩, roots⟩, edges⟩, obs⟩ := valid
    have inside : ∀ a ∈ starts m c ++ region parts, a ∈ region parts := by
      intro a ha
      exact (List.mem_append.mp ha).elim (fun h => entry_mem (roots a h)) id
    apply (accepted kind).mpr
    constructor
    · intro a ha b step
      rcases edges a (inside a ha) b step with start | ⟨p, member, hop⟩
      · exact entry_mem start
      simp only [Part.internal, List.any_eq_true, Bool.and_eq_true, beq_iff_eq] at hop
      obtain ⟨x, hx, _, y, hy, rfl⟩ := hop
      have reached := (Part.safe (localOk _ member)).1 x hx y hy
      exact List.mem_flatMap.mpr ⟨p, member, List.mem_map.mpr
        ⟨y, List.mem_append_right _ reached, rfl⟩⟩
    · intro a ha
      obtain ⟨p, member, image⟩ := List.mem_flatMap.mp (inside a ha)
      obtain ⟨x, hx, rfl⟩ := List.mem_map.mp image
      exact (obs p member x hx).resolve_right (by simp [(Part.safe (localOk _ member)).2 x hx])

theorem compose_sound {parts : List Part} {m : Model} {c : Claim} {k : Cert}
    (ok : compose? parts m c = some k) : c.holds m :=
  check_sound _ _ _ (compose_checked ok)

open Execution

/-- Apply the combined check to active frames, queued senders and every
selected suffix of their detailed projections. The operational premises
are exactly those of `group_runs` and `effects_runs`. -/
theorem compose_group_runs {parts : List Part} {P : Prog} {base detail : Model}
    {s d : Group} {v : Via} {av : List Fn} {phase : Option Phase} {k : Cert}
    (hd : derivationOk P.lower base = true) (same : base.roots s phase = detail.roots s phase)
    (ok : compose? parts (combined base detail) (.forbidReaches s d v av phase) = some k) :
    ∀ c, Exec P c → ∀ fr, Visible c fr → ∀ a ∈ base.roots s phase, InScope v av a fr →
      ∀ b, Reach detail v av fr.fn b → b ∉ detail.groupFns d :=
  group_runs hd same (compose_sound ok)

theorem compose_effects_runs {parts : List Part} {P : Prog} {base detail : Model}
    {s : Group} {atoms : List Atom} {v : Via} {av : List Fn} {phase : Option Phase} {k : Cert}
    (hd : derivationOk P.lower base = true) (same : base.roots s phase = detail.roots s phase)
    (ok : compose? parts (combined base detail)
      (.forbidReachesEffects s atoms v av phase) = some k) :
    ∀ c, Exec P c → ∀ fr, Visible c fr → ∀ a ∈ base.roots s phase, InScope v av a fr →
      ∀ b, Reach detail v av fr.fn b → detail.carriesAny b atoms = false :=
  effects_runs hd same (compose_sound ok)

namespace Fleet

/-- For the same deployed identity, evidence can establish a previously
possible hit or rule it out. It may never erase a hit or reintroduce
an excluded possibility. -/
private def refines (a b : End) : Bool :=
  a.id == b.id && (!a.known || b.known) && (!possible b || possible a)

/-- Both tables describe the same population, possibly in different
orders. Check the two directions to exclude both losses and additions. -/
def narrows (old new : List End) : Bool :=
  decide (old.map End.id).Nodup && decide (new.map End.id).Nodup &&
  old.all (fun a => new.any (refines a)) && new.all fun b => old.any fun a => refines a b

theorem prior_completion {old new : List End} {actual : Instance → Bool}
    (better : narrows old new = true) (done : Completion new actual) : Completion old actual := by
  simp only [narrows, Bool.and_eq_true, List.all_eq_true, List.any_eq_true] at better
  intro a ha
  obtain ⟨b, hb, step⟩ := better.1.2 a ha
  obtain ⟨hit, exactRow⟩ := done b hb
  simp only [refines, Bool.and_eq_true, beq_iff_eq] at step
  rw [step.1.1]
  unfold possible at step
  grind

private theorem count_le {old new : List End} {p q : End → Bool}
    (unique : (old.map End.id).Nodup)
    (kept : ∀ a ∈ old, p a = true → ∃ b ∈ new, q b = true ∧ b.id = a.id) :
    count old p ≤ count new q := by
  have subset : (old.filter p).map End.id ⊆ (new.filter q).map End.id := by
    intro i hi
    obtain ⟨a, member, rfl⟩ := List.mem_map.mp hi
    obtain ⟨ha, hit⟩ := List.mem_filter.mp member
    obtain ⟨b, hb, yes, eq⟩ := kept a ha hit
    exact List.mem_map.mpr ⟨b, List.mem_filter.mpr ⟨hb, yes⟩, eq⟩
  have nodup := unique.sublist ((List.filter_sublist (p := p)).map End.id)
  simpa only [count, List.length_map] using nodup.length_le_of_subset subset

/-- Every decided comparison, including a refutation, survives this
refinement. An open comparison may become decided. -/
theorem count_stable {old new : List End} {cmp : Cmp} {n : Nat} {b : Bool}
    (better : narrows old new = true)
    (prior : judge cmp n (count old End.known) (count old possible) = some b) :
    judge cmp n (count new End.known) (count new possible) = some b := by
  simp only [narrows, refines, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true,
    List.any_eq_true, beq_iff_eq] at better
  obtain ⟨⟨⟨oldIds, newIds⟩, forward⟩, backward⟩ := better
  have lo : count old End.known ≤ count new End.known := by
    apply count_le oldIds
    intro x hx hit
    obtain ⟨y, hy, ⟨eq, yes⟩, _⟩ := forward x hx
    exact ⟨y, hy, by simpa [hit] using yes, eq.symm⟩
  have hi : count new possible ≤ count old possible := by
    apply count_le newIds
    intro y hy hit
    obtain ⟨x, hx, ⟨eq, _⟩, yes⟩ := backward y hy
    exact ⟨x, hx, by simpa [hit] using yes, eq⟩
  have valid : count new End.known ≤ count new possible :=
    count_le newIds (fun y hy hit => ⟨y, hy, by simp [possible, hit], rfl⟩)
  cases cmp <;> cases b <;> simp only [judge] at prior ⊢ <;> grind

end Fleet

end HaleCore.Composition
