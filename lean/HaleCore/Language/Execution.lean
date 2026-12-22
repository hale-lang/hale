import HaleCore.Semantics
import HaleCore.Check

namespace HaleCore.Execution

/-! Consequences of a checked graph for the call and delivery history of
a running frame or a queued sender. Only the observations carried by
`Frame` are considered. In particular a concrete subject is not a topic ID. -/

/-- A sender can outlive its activation in a pending message. -/
def Visible (c : Config) (fr : Frame) : Prop :=
  fr ∈ c.running ∨ ∃ wire, (fr, wire) ∈ c.queue

theorem visible_wf {P : Prog} {c : Config} {fr : Frame}
    (run : Exec P c) (seen : Visible c fr) : WF P fr := by
  rcases seen with active | ⟨wire, sent⟩
  · exact (exec_wf run).1 _ active
  · exact ((exec_wf run).2 (fr, wire) sent).1

structure Hop where
  kind : EdgeKind
  src : Fn
  dst : Fn
deriving DecidableEq

/-- Newest first. A failure retains the child's history without inserting
a spurious call or delivery to its supervisor. -/
def history : Frame → List Hop
  | .root .. => []
  | .call p f _ => ⟨.calls, p.fn, f⟩ :: history p
  | .deliver p _ h _ => ⟨.bus, p.fn, h⟩ :: history p
  | .failure child _ _ => history child

/-- Every observed hop has a model edge. The concrete delivery may have
more than one possible topic label. -/
theorem history_edges {P : Prog} {m : Model} {c : Config} {fr : Frame}
    (hd : derivationOk P.lower m = true) (run : Exec P c) (seen : Visible c fr) :
    ∀ x ∈ history fr, ∃ t, (⟨x.kind, x.src, x.dst, t⟩ : Edge) ∈ m.edges := by
  have wf := visible_wf run seen
  clear seen
  induction wf with
  | root => simp [history]
  | failure _ _ _ _ _ _ _ _ _ _ ih => exact ih
  | call parent f i _ site _ ih =>
    intro x hx
    rcases List.mem_cons.mp hx with rfl | old
    · exact ⟨none, (derivationOk_edges hd _).mp (call_edge_derived site)⟩
    · exact ih x old
  | deliver sender subj h i _ pub take _ ih =>
    intro x hx
    rcases List.mem_cons.mp hx with rfl | old
    · obtain ⟨t, edge⟩ := bus_edge_derived (derivationOk_wf hd) pub take
      exact ⟨t, (derivationOk_edges hd _).mp edge⟩
    · exact ih x old

/-- Every matching observed boundary crossing has a grant. Every possible
model label for that crossing must be granted. -/
theorem onlyEdges_semantics {P : Prog} {m : Model} {c : Config} {fr : Frame}
    {s d : Group} {grants : List Grant}
    (hd : derivationOk P.lower m = true) (law : Claim.holds m (.onlyEdges s d grants))
    (run : Exec P c) (seen : Visible c fr) {x : Hop} (hx : x ∈ history fr)
    (src : x.src ∈ m.groupFns s) (dst : x.dst ∈ m.groupFns d) :
    (∃ t, (⟨x.kind, x.src, x.dst, t⟩ : Edge) ∈ m.edges) ∧
    ∀ t, (⟨x.kind, x.src, x.dst, t⟩ : Edge) ∈ m.edges → (⟨x.kind, t⟩ : Grant) ∈ grants :=
  ⟨history_edges hd run seen x hx, fun _ edge => law _ edge src dst⟩

/-- Effects are the handler's known labels. The publisher may itself be
the root. A supervision step cannot be used to complete a causal chain. -/
theorem causes_semantics {P : Prog} {m : Model} {c : Config} {root h : Fn}
    {allowed : List Atom} {sender : Frame} {subj : List String} {i : Option (Instance × Locus)}
    (hd : derivationOk P.lower m = true) (law : Claim.holds m (.causes root allowed))
    (run : Exec P c) (seen : Visible c (.deliver sender subj h i))
    (origin : sender.fn = root ∨ Carries ⟨true, true⟩ [] root sender) :
    ∀ a ∈ m.effectsOf h, a ∈ allowed := by
  cases visible_wf run seen with
  | deliver _ _ _ _ wf pub take _ =>
    obtain ⟨t, edge⟩ := bus_edge_derived (derivationOk_wf hd) pub take
    refine law h ⟨sender.fn, ?_, _, (derivationOk_edges hd _).mp edge, rfl, rfl, rfl⟩
    rcases origin with eq | chain
    · rw [eq]; exact .refl _
    · obtain ⟨b, step, rest⟩ := carries_reach hd (derivationOk_wf hd) wf chain
      suffices ∀ dst, Reach m ⟨true, true⟩ [] b dst → Reach m ⟨true, true⟩ [] root dst from this _ rest
      intro dst path
      induction path with
      | refl => exact .step (.refl _) step
      | step _ next ih => exact .step ih next

/- A call can still be observed after its callee finished. -/
private def sender : Frame := .call (.root 0 none) 1 none
private def prog : Prog := {
  hooks := [(none, 0)]
  lower := { callSites := [⟨0, 1⟩], subjects := [(0, ⟨["q"], false, false⟩)],
             sends := [⟨1, 0, none, false⟩] } }

example : ∃ c, Exec prog c ∧ sender ∉ c.running ∧ Visible c sender ∧
    (⟨.calls, 0, 1⟩ : Hop) ∈ history sender := by
  refine ⟨_, Exec.step (Exec.step (Exec.step (Exec.step .init
    (Trans.main 0 (by decide)))
    (Trans.call (.root 0 none) 1 none (by simp) (by decide) ?_))
    (Trans.publish sender ["q"] (by simp [sender]) ?_))
    (Trans.finish sender (by simp [sender])), ?_, ?_, by decide⟩
  · simp [Prog.onReceiver, prog, Lower.locusOf]
  · exact Or.inl ⟨⟨1, 0, none, false⟩, by decide, rfl, by decide⟩
  · simp [sender]
  · exact Or.inr ⟨["q"], by simp⟩

-- A call-only grant cannot account for a bus hop between the same functions.
private def twoKinds : Model := {
  edges := [⟨.calls, 0, 1, none⟩, ⟨.bus, 0, 1, some 3⟩]
  groups := [⟨0, [0], []⟩, ⟨1, [1], []⟩]
  effects := [⟨1, [9]⟩] }

example : Claim.holds twoKinds (.onlyEdges 0 1 [⟨.calls, none⟩, ⟨.bus, some 3⟩]) :=
  check_sound _ _ .none (by decide +kernel)

example : Claim.holds twoKinds (.causes 0 [9]) :=
  check_sound _ _ (.closure [1]) (by decide +kernel)

example : ¬ Claim.holds twoKinds (.onlyEdges 0 1 [⟨.calls, none⟩]) := by
  intro law
  have bad : (⟨.bus, some 3⟩ : Grant) ∈ [⟨.calls, none⟩] :=
    law ⟨.bus, 0, 1, some 3⟩ (by decide) (by decide) (by decide)
  exact absurd bad (by decide)

example : ¬ Claim.holds twoKinds (.causes 0 []) := by
  intro law
  have bad : 9 ∈ ([] : List Atom) := law 1
    ⟨0, .refl _, ⟨.bus, 0, 1, some 3⟩, by decide, rfl, rfl, rfl⟩ 9 (by decide)
  exact absurd bad (by decide)

example : history (.failure sender 2 none) = [⟨.calls, 0, 1⟩] := rfl

end HaleCore.Execution
