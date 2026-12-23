import Language.Observation

namespace HaleCore.Execution

/-- Subjects handed to handlers along the call and publication chain.
Supervision starts a separate chain. -/
def incoming : Frame → List (List String)
  | .root .. | .failure .. => []
  | .call parent .. => incoming parent
  | .deliver sender wire .. => wire :: incoming sender

def allows (L : Lower) (declared : List Subject) (wire : List String) : Prop :=
  ∃ s ∈ declared, (L.pattern s).matches wire = true

def Ingress (P : Prog) : Claim → Prop
  | .depends l declared => ∀ {c fr}, Exec P c → Visible c fr →
      (fr.fn, l) ∈ P.lower.memberOf →
      ∀ wire ∈ incoming fr, allows P.lower declared wire
  | _ => False

/-- Check a reverse closure on functions, including free functions and
all carried calls. Each potential receiver needs an allowed subject.
A literal adapter takes its wire by exact segment equality. -/
def inClosed (L : Lower) (m : Model) (l : Locus) (declared : List Subject)
    (fs : List Fn) : Bool :=
  L.memberOf.all (fun r => r.2 != l || fs.contains r.1) &&
  m.edges.all (fun e => !(fs.contains e.dst) || fs.contains e.src) &&
  L.subs.all (fun q => !(fs.contains q.handler) || declared.contains q.subject) &&
  L.bindings.all (fun b => !(fs.contains b.send) || b.wire.wild ||
    declared.any (fun s => (L.pattern s).matches b.wire.segs))

theorem depends_semantics {P : Prog} {m : Model} {l : Locus} {declared : List Subject}
    (fs : List Fn) (hd : derivationOk P.lower m = true)
    (checked : inClosed P.lower m l declared fs = true) :
    Ingress P (.depends l declared) := by
  simp only [inClosed, Bool.and_eq_true, List.all_eq_true] at checked
  obtain ⟨⟨⟨root,edges⟩,sites⟩,bindings⟩ := checked
  have prev : ∀ e ∈ m.edges, e.dst ∈ fs → e.src ∈ fs := by
    intro e he dst
    simpa [dst] using edges e he
  intro c fr run seen here
  have start : fr.fn ∈ fs := by simpa using root _ here
  have wf := visible_wf run seen
  clear run seen here
  induction wf with
  | root => simp [incoming]
  | failure => simp [incoming]
  | call parent g i _ site _ ih =>
    have edge := (derivationOk_edges hd _).mp (call_edge_derived site)
    exact ih (prev _ edge start)
  | deliver sender wire h i _ pub take _ ih =>
    obtain ⟨_,edge⟩ := bus_edge_derived (derivationOk_wf hd) pub take
    change h ∈ fs at start
    intro w hw
    rcases List.mem_cons.mp hw with rfl | old
    · rcases take with ⟨q,member,eq,matched⟩ | ⟨b,member,eq,literal,wireEq⟩
      · exact ⟨q.subject,by simpa [eq,start] using sites q member,matched⟩
      · rw [← wireEq]
        apply List.any_eq_true.mp
        simpa [eq,start,literal] using bindings b member
    · exact ih (prev _ ((derivationOk_edges hd _).mp edge) start) w old

end HaleCore.Execution
