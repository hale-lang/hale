import HaleCore.Semantics

namespace HaleCore.Execution

/-- A sender can outlive its activation in a pending message. -/
def Visible (c : Config) (fr : Frame) : Prop :=
  fr ∈ c.running ∨ ∃ wire, (fr, wire) ∈ c.queue

/-- A property of the frame alone holds for every pending sender if
it holds whenever the frame runs. The sender may have finished. In
particular, the property cannot depend on the current heap or queue. -/
theorem visible_of_running {P : Prog} {Q : Frame → Prop}
    (active : ∀ c, Exec P c → ∀ fr ∈ c.running, Q fr) :
    ∀ c, Exec P c → ∀ fr, Visible c fr → Q fr := by
  intro c run
  have pending : ∀ msg ∈ c.queue, Q msg.1 := by
    induction run with
    | init => simp
    | step prev step ih =>
      cases step with
      | publish fr _ here _ =>
        intro msg h
        rcases List.mem_cons.mp h with rfl | old
        · exact active _ prev fr here
        · exact ih _ old
      | drop _ _ _ => exact fun _ h => ih _ (List.mem_of_mem_erase h)
      | _ => exact ih
  intro fr seen
  rcases seen with here | ⟨wire, msg⟩
  · exact active c run fr here
  · exact pending (fr, wire) msg

theorem visible_wf {P : Prog} {c : Config} {fr : Frame}
    (run : Exec P c) (seen : Visible c fr) : WF P fr := by
  rcases seen with active | ⟨wire, sent⟩
  · exact (exec_wf run).1 _ active
  · exact ((exec_wf run).2 (fr, wire) sent).1

/-- Executions use the edges derived from lower rows. A library call may
also have an interior path in the detailed view. Keep both alternatives
when proving an exclusion. In particular, an avoided interior must not
silently remove the corresponding contracted delivery. -/
def combined (base detail : Model) : Model :=
  { detail with edges := base.edges ++ detail.edges }

/-- A concrete selected prefix reaches a visible frame. Any selected
suffix in the projected detail, including the empty path, is covered by
the combined relation. No correspondence between the internal evaluation
of a library call and its projected vertices is assumed by this lemma. -/
theorem visible_reach {P : Prog} {base detail : Model} {v : Via} {av : List Fn}
    {s : Group} {d : Option Phase} {a b : Fn} {c : Config} {fr : Frame}
    (hd : derivationOk P.lower base = true) (same : base.roots s d = detail.roots s d)
    (run : Exec P c) (seen : Visible c fr)
    (root : a ∈ base.roots s d) (scope : InScope v av a fr)
    (suffix : Reach detail v av fr.fn b) :
    a ∈ (combined base detail).reachRoots s d av ∧ Reach (combined base detail) v av a b := by
  obtain ⟨start, path⟩ := inScope_reach hd (visible_wf run seen) root scope
  refine ⟨?_, ?_⟩
  · change a ∈ detail.reachRoots s d av
    simpa only [Model.reachRoots, same] using start
  · have left : Reach (combined base detail) v av a fr.fn := by
      suffices ∀ x, Reach base v av a x → Reach (combined base detail) v av a x from this _ path
      intro x walk
      induction walk with
      | refl => exact .refl _
      | step _ hop ih =>
        obtain ⟨e, member, rest⟩ := hop
        exact .step ih ⟨e, List.mem_append_left _ member, rest⟩
    induction suffix with
    | refl => exact left
    | step _ hop ih =>
      obtain ⟨e, member, rest⟩ := hop
      exact .step ih ⟨e, List.mem_append_right _ member, rest⟩

theorem group_runs {P : Prog} {base detail : Model} {v : Via} {av : List Fn}
    {s dest : Group} {d : Option Phase}
    (hd : derivationOk P.lower base = true) (same : base.roots s d = detail.roots s d)
    (law : (Claim.forbidReaches s dest v av d).holds (combined base detail)) :
    ∀ c, Exec P c → ∀ fr, Visible c fr → ∀ a ∈ base.roots s d, InScope v av a fr →
      ∀ b, Reach detail v av fr.fn b → b ∉ detail.groupFns dest := by
  intro c run fr seen a ha scope b suffix bad
  obtain ⟨start, path⟩ := visible_reach hd same run seen ha scope suffix
  exact law a start b bad path

theorem effects_runs {P : Prog} {base detail : Model} {v : Via} {av : List Fn}
    {s : Group} {atoms : List Atom} {d : Option Phase}
    (hd : derivationOk P.lower base = true) (same : base.roots s d = detail.roots s d)
    (law : (Claim.forbidReachesEffects s atoms v av d).holds (combined base detail)) :
    ∀ c, Exec P c → ∀ fr, Visible c fr → ∀ a ∈ base.roots s d, InScope v av a fr →
      ∀ b, Reach detail v av fr.fn b → detail.carriesAny b atoms = false := by
  intro c run fr seen a ha scope b suffix
  obtain ⟨start, path⟩ := visible_reach hd same run seen ha scope suffix
  cases hit : detail.carriesAny b atoms with
  | false => rfl
  | true => exact (law a start b hit path).elim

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

/-- The observations used by the two frame-history claim families.
A boundary crossing witnesses at least one topic interpretation and
every possible interpretation needs permission. For a cause the root
can publish directly or through a selected call and delivery chain. -/
def Observes (P : Prog) (m : Model) : Claim → Prop
  | .onlyEdges s d grants =>
    ∀ {c fr}, Exec P c → Visible c fr →
      ∀ {x : Hop}, x ∈ history fr → x.src ∈ m.groupFns s → x.dst ∈ m.groupFns d →
        (∃ t, (⟨x.kind, x.src, x.dst, t⟩ : Edge) ∈ m.edges) ∧
        ∀ t, (⟨x.kind, x.src, x.dst, t⟩ : Edge) ∈ m.edges → (⟨x.kind, t⟩ : Grant) ∈ grants
  | .causes root allowed =>
    ∀ {c sender subj h i}, Exec P c → Visible c (.deliver sender subj h i) →
      (sender.fn = root ∨ Carries ⟨true, true⟩ [] root sender) →
      ∀ a ∈ m.effectsOf h, a ∈ allowed
  | _ => False

end HaleCore.Execution
