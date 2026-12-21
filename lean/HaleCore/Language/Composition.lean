import HaleCore

/-! Reuse of application-model facts after a hole is filled or components
are joined. Identities in different artifacts must first be qualified
and renamed into a common table. None of these lemmas establishes that
an artifact was extracted completely or that two wire subjects agree. -/
namespace HaleCore.Composition

/-- Every selected step from the old reachable region is still covered
by the old graph. No restriction is placed on unrelated bodies. -/
def Covered (old new : Model) (v : Via) (av : List Fn) (root : Fn) : Prop :=
  ∀ a b, Reach old v av root a → Step new v av a b → Step old v av a b

theorem covered_reach {old new : Model} {v : Via} {av : List Fn} {root dst : Fn}
    (cover : Covered old new v av root) (path : Reach new v av root dst) :
    Reach old v av root dst := by
  induction path with
  | refl => exact .refl _
  | step _ hop ih => exact .step ih (cover _ _ ih hop)

/-- A hole may change edges only at its listed sources. The premise
must cover every affected source, including callbacks and deliveries. -/
theorem fill {old new : Model} {v : Via} {av : List Fn} {root : Fn}
    (holes : List Fn)
    (outside : ∀ a ∈ holes, ¬ Reach old v av root a)
    (changed : ∀ e ∈ new.edges, e ∈ old.edges ∨ e.src ∈ holes) :
    Covered old new v av root := by
  rintro a b seen ⟨e, he, kind, rfl, rfl, free⟩
  rcases changed e he with prior | fresh
  · exact ⟨e, prior, kind, rfl, rfl, free⟩
  · exact (outside _ fresh seen).elim

/-- Zero or more selected steps. The caller supplies the resolved,
phase-selected and unmasked roots and the forbidden observation.
The latter can be group membership or a direct effect. -/
theorem preserve_exclusion {old new : Model} {v : Via} {av : List Fn}
    {roots roots' : List Fn} {bad bad' : Fn → Prop}
    (prior : ∀ a ∈ roots, ∀ b, bad b → ¬ Reach old v av a b)
    (sources : ∀ a ∈ roots', a ∈ roots)
    (covered : ∀ a ∈ roots', Covered old new v av a)
    (obs : ∀ a ∈ roots', ∀ b, Reach old v av a b → bad' b → bad b) :
    ∀ a ∈ roots', ∀ b, bad' b → ¬ Reach new v av a b := by
  intro a ha b hb path
  have seen := covered_reach (covered a ha) path
  exact prior a (sources a ha) b (obs a ha b seen hb) seen

/-- Join any number of component graphs. Each may contribute arbitrarily
many internal edges, including cycles. A common region is closed under
the internal edges of each component and the new routes separately. -/
theorem join_exclusion {joined : Model} {v : Via} {av : List Fn}
    (parts : List Model) (routes : List Edge) (region : Fn → Prop)
    (accounted : ∀ e ∈ joined.edges, (∃ m ∈ parts, e ∈ m.edges) ∨ e ∈ routes)
    (internal : ∀ m ∈ parts, ∀ a b, region a → Step m v av a b → region b)
    (boundary : ∀ e ∈ routes, region e.src → v.selects e.kind = true → e.dst ∉ av → region e.dst)
    {a b : Fn} (start : region a) (stop : ¬ region b) : ¬ Reach joined v av a b := by
  intro path
  apply stop
  clear stop
  induction path with
  | refl => exact start
  | step _ hop ih =>
    obtain ⟨e, he, kind, rfl, rfl, free⟩ := hop
    rcases accounted e he with ⟨m, hm, hm'⟩ | route
    · exact internal m hm _ _ ih ⟨e, hm', kind, rfl, rfl, free⟩
    · exact boundary e route ih kind free

/-- The only new obligations for an edge whitelist are the edges
crossing that boundary which no old proof covers. Each part may have
its own group rows, provided they include the relevant endpoints. -/
theorem join_onlyEdges {joined : Model} {s d : Group} {grants : List Grant}
    (parts : List Model)
    (prior : ∀ m ∈ parts, Claim.holds m (.onlyEdges s d grants))
    (origin : ∀ e ∈ joined.edges, e.src ∈ joined.groupFns s → e.dst ∈ joined.groupFns d →
      (∃ m ∈ parts, e ∈ m.edges ∧ e.src ∈ m.groupFns s ∧ e.dst ∈ m.groupFns d) ∨
      (⟨e.kind, e.topic⟩ : Grant) ∈ grants) :
    Claim.holds joined (.onlyEdges s d grants) := by
  intro e he hs hd
  rcases origin e he hs hd with ⟨m, hm, edge, src, dst⟩ | granted
  · exact prior m hm e edge src dst
  · exact granted

/-- A positive application endpoint witness survives added rows.
A fleet additionally needs a matching route with a nonempty opposite end. -/
theorem endpoint {old new : Model} {pub : Bool} {g : Group} {t : Topic}
    (prior : Claim.holds old (.requireEndpoint pub g t))
    (members : ∀ l ∈ old.groupLoci g, l ∈ new.groupLoci g)
    (kept : ∀ l ∈ old.endpointLoci pub t, l ∈ new.endpointLoci pub t) :
    Claim.holds new (.requireEndpoint pub g t) := by
  obtain ⟨l, member, exposes⟩ := prior
  exact ⟨l, members _ member, kept _ exposes⟩

/-- A join can change other topics freely. The registrations for this
topic have to be compared before group filtering because of fallback. -/
theorem coverKeys {old new : Model} {t : Topic} {g : Group} {lo hi : Nat}
    (prior : Claim.holds old (.coverKeys t lo hi g))
    (members : new.groupLoci g = old.groupLoci g)
    (same : new.registrations.filter (fun r => r.topic == t) =
            old.registrations.filter (fun r => r.topic == t)) :
    Claim.holds new (.coverKeys t lo hi g) := by
  intro k hk
  have eq : new.recipients t g k = old.recipients t g k := by
    unfold Model.recipients
    rw [same, members]
  rw [eq]
  exact prior k hk

namespace Fleet

/-- One row per deployed instance, for one resolved subject and direction
(fleet.rs, count_claim). An incomplete instance can add at most one hit,
and only when it has no known hit. -/
structure End where
  id : Instance
  known : Bool
  complete : Bool

def possible (r : End) : Bool := r.known || !r.complete

def count (rows : List End) (p : End → Bool) : Nat := (rows.filter p).length

/-- The actual endpoints extend known facts, agreeing on every complete
instance. A publisher and subscriber use different completeness flags. -/
def Completion (rows : List End) (actual : Instance → Bool) : Prop :=
  ∀ r ∈ rows, (r.known = true → actual r.id = true) ∧
    (r.complete = true → actual r.id = r.known)

theorem interval {rows : List End} {actual : Instance → Bool}
    (h : Completion rows actual) :
    count rows End.known ≤ count rows (fun r => actual r.id) ∧
    count rows (fun r => actual r.id) ≤ count rows possible := by
  induction rows with
  | nil => exact ⟨Nat.le_refl _, Nat.le_refl _⟩
  | cons r rs ih =>
    have ⟨hit, exactRow⟩ := h r (by simp)
    have ⟨lo, hi⟩ := ih (fun x hx => h x (by simp [hx]))
    unfold count at *
    cases known : r.known <;> cases complete : r.complete <;> cases truth : actual r.id <;>
      simp [possible, known, complete, truth] at hit exactRow ⊢ <;> omega

/-- The bounds used by a fleet claim. An undecided bound supplies
neither a proof nor a counterexample. -/
def judge (cmp : Cmp) (n lo hi : Nat) : Option Bool :=
  match cmp with
  | .eq => if lo > n || hi < n then some false
           else if lo == n && hi == n then some true else none
  | .le => if lo > n then some false else if hi ≤ n then some true else none
  | .ge => if lo ≥ n then some true else if hi < n then some false else none

theorem count_sound {rows : List End} {actual : Instance → Bool} {cmp : Cmp} {n : Nat} {b : Bool}
    (unique : (rows.map End.id).Nodup) (h : Completion rows actual)
    (decision : judge cmp n (count rows End.known) (count rows possible) = some b) :
    ((rows.filter (fun r => actual r.id)).map End.id).Nodup ∧
    (cmp.holds (count rows (fun r => actual r.id)) n ↔ b = true) := by
  refine ⟨unique.sublist (List.filter_sublist.map End.id), ?_⟩
  obtain ⟨lo, hi⟩ := interval h
  cases cmp <;> cases b <;> simp [judge, Cmp.holds] at decision ⊢ <;>
    grind

/-- Route ends use deployed instance identities. The route list here
has already been restricted to the resolved subject and oriented with
the claimed direction first. -/
structure RouteEnds where
  side : List Instance
  opposite : List Instance

def Connected (group : List Instance) (actual : Instance → Bool) (routes : List RouteEnds) : Prop :=
  ∃ i ∈ group, actual i = true ∧ ∃ r ∈ routes, i ∈ r.side ∧ r.opposite ≠ []

/-- A known routed endpoint remains a witness after filling any number
of incomplete artifacts, provided the route and membership are retained. -/
theorem connected {rows : List End} {actual : Instance → Bool}
    {group : List Instance} {routes : List RouteEnds} (h : Completion rows actual)
    {row : End} (known : row ∈ rows) (hit : row.known = true) (member : row.id ∈ group)
    {r : RouteEnds} (route : r ∈ routes) (here : row.id ∈ r.side) (there : r.opposite ≠ []) :
    Connected group actual routes :=
  ⟨row.id, member, (h row known).1 hit, r, route, here, there⟩

example : ¬ Connected [1] (fun _ => true) [⟨[1], []⟩] := by simp [Connected]

end Fleet

/-! Controls: a route that bridges two individually safe components
creates a path. A second possible replica opens equality but leaves a
lower bound intact. -/
private def left : Model := { edges := [⟨.calls,0,1,none⟩] }
private def right : Model := { edges := [⟨.calls,2,3,none⟩] }
private def link : Edge := ⟨.bus,1,2,some 7⟩
private def joined : Model := { edges := left.edges ++ [link] ++ right.edges }

example : Reach joined ⟨true,true⟩ [] 0 3 := by
  have a : Step joined ⟨true,true⟩ [] 0 1 :=
    ⟨⟨.calls,0,1,none⟩, by decide, rfl, rfl, rfl, by decide⟩
  have b : Step joined ⟨true,true⟩ [] 1 2 := ⟨link, by decide, rfl, rfl, rfl, by decide⟩
  have c : Step joined ⟨true,true⟩ [] 2 3 :=
    ⟨⟨.calls,2,3,none⟩, by decide, rfl, rfl, rfl, by decide⟩
  exact .step (.step (.step (.refl _) a) b) c

example : ¬ Reach joined ⟨true,true⟩ [2] 0 3 := by
  apply join_exclusion [left, right] [link] (fun f => f < 2) _ _ _ (by decide) (by decide)
  · simp [joined]
    grind
  · rintro m hm a b ha ⟨e, he, _, rfl, rfl, _⟩
    simp at hm
    rcases hm with rfl | rfl <;> simp [left, right] at he <;> subst e <;> simp at *
  · simp [link]

-- A fallback loses its only key to a new registration outside its group.
private def beforeJoin : Model := {
  groups := [⟨0,[],[0]⟩]
  registrations := [⟨7,0,0,.fallback⟩] }
private def afterJoin : Model := { beforeJoin with
  registrations := ⟨7,1,1,.keys [3]⟩ :: beforeJoin.registrations }

example : Claim.holds beforeJoin (.coverKeys 7 3 3 0) :=
  check_sound _ _ .none (by decide +kernel)
example : ¬ Claim.holds afterJoin (.coverKeys 7 3 3 0) := by
  intro covered
  have bad : (afterJoin.recipients 7 0 3).length ≠ 1 := by decide +kernel
  exact bad (covered 3 (by decide +kernel))

example : Fleet.judge .eq 1 1 2 = none ∧ Fleet.judge .ge 1 1 2 = some true ∧
    Fleet.judge .le 1 2 2 = some false := by decide

end HaleCore.Composition
