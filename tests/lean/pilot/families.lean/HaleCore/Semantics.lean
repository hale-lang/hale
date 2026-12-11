import HaleCore.Derive
import HaleCore.Slice

namespace HaleCore

/-! # The operational semantics of the locus graph (F.69, LN5b)

A program, as the semantics runs it, is its lower rows (`HaleCore.Lower`:
the typed call sites, the send and subscription sites, the bindings, the
absorbed publishes) with its arranged instances and their tower, the hooks
of each locus and the supervision edges. A configuration is the instances
born and not torn down, the frames running, and the messages published
and not yet delivered. A step is a birth (every instance it owns born
first: the tower's order, children before parents), `fn main`, a call
(a site of the running frame's function), a publish (a concrete subject
under a send site's wire, or under an absorbed publish charged to the
function), a delivery (to a subscription whose pattern the subject lies
under, on a born instance of the handler's locus, or to the adapter whose
bound wire the subject is), a frame finishing, a failure handed to the
supervising locus's handler, or a teardown (owner after owned). Payload
values, keys, queue order and time are abstracted away; the lowering to
LLVM and the C runtime are outside.

The abstraction theorem, `forbidReaches_semantics`: when the model's
edges are the lower rows' derivation (`derivationOk`), a certified
`forbid reaches(SRC, DST)` means that in no reachable configuration does
a running frame of a function of DST carry a chain of calls and
deliveries (`Carries`: one or more hops of the selected kinds, none
entering an avoided function) from a frame of a root of SRC. The chain is
causal: a frame's cause is the frame whose site called it or whose publish
it handles; a hook the runtime starts and a failure handler are roots of
chains, not links, as the model's `calls` and bus edges state no edge
into them. -/

/-- The program as the semantics runs it. -/
structure Prog where
  lower : Lower
  instances : List (Instance × Locus) := []
  owns : List (Instance × Instance) := []
  hooks : List (Option Locus × Fn) := []
  supervises : List (Locus × Locus × Fn) := []

/-- A frame: a function entered on an instance — the instance with the
locus it was born as, kept by the frame whatever later occupies the index
(none for `fn main` or a free function) — with its cause. -/
inductive Frame where
  | root (f : Fn) (i : Option (Instance × Locus))
  | call (parent : Frame) (f : Fn) (i : Option (Instance × Locus))
  | deliver (sender : Frame) (subject : List String) (h : Fn) (i : Option (Instance × Locus))
  | failure (child : Frame) (h : Fn) (i : Option (Instance × Locus))
deriving DecidableEq

def Frame.fn : Frame → Fn
  | .root f _ => f
  | .call _ f _ => f
  | .deliver _ _ h _ => h
  | .failure _ h _ => h

def Frame.inst : Frame → Option (Instance × Locus)
  | .root _ i => i
  | .call _ _ i => i
  | .deliver _ _ _ i => i
  | .failure _ _ i => i

/-- A configuration: the instances alive — each with its locus; an arranged
instance by its own index, a spawned one (built outside the static tower,
by a body or a default) by a fresh index — the frames running, and the
messages published and not yet dropped. -/
structure Config where
  born : List (Instance × Locus) := []
  running : List Frame := []
  queue : List (Frame × List String) := []

/-- A frame publishes a concrete subject: a send site of its function
whose wire the subject lies under, or an absorbed publish charged to it. -/
def Prog.publishes (P : Prog) (fr : Frame) (subj : List String) : Prop :=
  (∃ s ∈ P.lower.sends, s.owner = fr.fn ∧ (P.lower.pattern s.subject).matches subj = true)
  ∨ (∃ a ∈ P.lower.absorbedSends, a.src = fr.fn ∧ a.wire.matches subj = true)
  ∨ (∃ h ∈ P.lower.absorbedHoles, h.src = fr.fn ∧ ∃ pat ∈ h.patterns, pat.matches subj = true)

/-- A frame of `f` runs on an instance born as `f`'s own locus — the method's,
the handler's, the adapter's — and a free function (or `fn main`) on none:
what every step that starts a frame holds its receiver to, so a frame is
never tagged with a sibling's instance. -/
def Prog.onLocus (P : Prog) (f : Fn) (i : Option (Instance × Locus)) : Prop :=
  match P.lower.locusOf f with
  | some l => ∃ j, i = some (j, l)
  | none => i = none

/-- Whom a subject is handed to: a subscription whose pattern it lies
under, on an alive instance of the handler's locus (arranged or spawned);
or the `send` of an adapter whose bound wire it is (the runtime compares
them exactly). -/
def Prog.takes (P : Prog) (c : Config) (subj : List String) (h : Fn) (i : Option (Instance × Locus)) : Prop :=
  (∃ q ∈ P.lower.subs, q.handler = h ∧ (P.lower.pattern q.subject).matches subj = true
      ∧ ∃ j l, i = some (j, l) ∧ (j, l) ∈ c.born ∧ P.lower.locusOf h = some l)
  ∨ (∃ b ∈ P.lower.bindings, b.send = h ∧ b.wire.wild = false ∧ b.wire.segs = subj ∧ P.onLocus h i)

/-- An instance index is alive. -/
def Config.alive (c : Config) (i : Instance) : Prop := ∃ l, (i, l) ∈ c.born

/-- An index the static tower arranges. -/
def Prog.arranged (P : Prog) (i : Instance) : Prop := ∃ l, (i, l) ∈ P.instances

/-- The frames a birth starts: each hook of the locus, on the instance. -/
def Prog.hookFrames (P : Prog) (l : Locus) (i : Instance) : List Frame :=
  P.hooks.filterMap (fun h => if h.1 == some l then some (Frame.root h.2 (some (i, l))) else none)

theorem Prog.mem_hookFrames {P : Prog} {l : Locus} {i : Instance} {fr : Frame} (h : fr ∈ P.hookFrames l i) :
    ∃ f, fr = Frame.root f (some (i, l)) := by
  simp only [Prog.hookFrames, List.mem_filterMap] at h
  obtain ⟨x, _, hx⟩ := h
  split at hx
  · cases hx; exact ⟨_, rfl⟩
  · cases hx

inductive Trans (P : Prog) : Config → Config → Prop
  /-- An arranged instance is born once every instance it owns is (the
  static tower's order, children before parents), and its hooks start. -/
  | birth {c : Config} (i : Instance) (l : Locus) :
      (i, l) ∈ P.instances → ¬ c.alive i → (∀ j, (i, j) ∈ P.owns → c.alive j) →
      Trans P c { c with born := (i, l) :: c.born, running := P.hookFrames l i ++ c.running }
  /-- A locus built outside the static tower — by a body (`let listener =
  Listener { }` in a `run`), by a default — is born under a fresh index no
  arranged instance holds, any number of times, and its hooks start. -/
  | spawn {c : Config} (i : Instance) (l : Locus) :
      ¬ c.alive i → ¬ P.arranged i → Trans P c { c with born := (i, l) :: c.born, running := P.hookFrames l i ++ c.running }
  | main {c : Config} (f : Fn) : (none, f) ∈ P.hooks → Trans P c { c with running := .root f none :: c.running }
  /-- A running frame calls a site of its function; the callee runs on an
  instance of its own locus (a method on its receiver, a free function on
  none). -/
  | call {c : Config} (fr : Frame) (g : Fn) (i : Option (Instance × Locus)) :
      fr ∈ c.running → (⟨fr.fn, g⟩ : CallSite) ∈ P.lower.callSites ++ P.lower.carried → P.onLocus g i →
      Trans P c { c with running := .call fr g i :: c.running }
  | publish {c : Config} (fr : Frame) (subj : List String) :
      fr ∈ c.running → P.publishes fr subj → Trans P c { c with queue := (fr, subj) :: c.queue }
  /-- A published message is handed to a recipient; it stays published,
  so every recipient receives its copy (a broadcast reaches each alive
  subscriber of its wire), until it is dropped. -/
  | deliver {c : Config} (fr : Frame) (subj : List String) (h : Fn) (i : Option (Instance × Locus)) :
      (fr, subj) ∈ c.queue → P.takes c subj h i →
      Trans P c { c with running := .deliver fr subj h i :: c.running }
  /-- A published message is dropped: delivered to everyone it will reach. -/
  | drop {c : Config} (fr : Frame) (subj : List String) :
      (fr, subj) ∈ c.queue → Trans P c { c with queue := c.queue.erase (fr, subj) }
  | finish {c : Config} (fr : Frame) : fr ∈ c.running → Trans P c { c with running := c.running.erase fr }
  /-- A frame on an instance of a supervised locus fails; the handler the
  supervising locus declares for that child's locus — the locus the frame's
  instance was born as, whatever now holds its index — runs. -/
  | fail {c : Config} (fr : Frame) (j : Instance) (l pl : Locus) (h : Fn) (pi : Option (Instance × Locus)) :
      fr ∈ c.running → fr.inst = some (j, l) → (pl, l, h) ∈ P.supervises → P.onLocus h pi →
      Trans P c { c with running := .failure fr h pi :: c.running }
  /-- An instance is torn down once nothing it owns is alive. -/
  | teardown {c : Config} (i : Instance) (l : Locus) : (i, l) ∈ c.born → (∀ j, (i, j) ∈ P.owns → ¬ c.alive j) →
      Trans P c { c with born := c.born.erase (i, l) }

inductive Exec (P : Prog) : Config → Prop
  | init : Exec P {}
  | step {c c' : Config} : Exec P c → Trans P c c' → Exec P c'

/-- A frame carries a chain of calls and deliveries from a frame of
function `a`: one or more hops, each of a selected kind, none entering an
avoided function. -/
inductive Carries (v : Via) (avoid : List Fn) : Fn → Frame → Prop
  | call_from (parent : Frame) (g : Fn) (i : Option (Instance × Locus)) :
      v.calls = true → g ∉ avoid → Carries v avoid parent.fn (.call parent g i)
  | deliver_from (sender : Frame) (s : List String) (h : Fn) (i : Option (Instance × Locus)) :
      v.bus = true → h ∉ avoid → Carries v avoid sender.fn (.deliver sender s h i)
  | call_step {a : Fn} (parent : Frame) (g : Fn) (i : Option (Instance × Locus)) :
      Carries v avoid a parent → v.calls = true → g ∉ avoid → Carries v avoid a (.call parent g i)
  | deliver_step {a : Fn} (sender : Frame) (s : List String) (h : Fn) (i : Option (Instance × Locus)) :
      Carries v avoid a sender → v.bus = true → h ∉ avoid → Carries v avoid a (.deliver sender s h i)

/-- Well-formed frames: every link is a site of the program. -/
inductive WF (P : Prog) : Frame → Prop
  | root (f : Fn) (i : Option (Instance × Locus)) : WF P (.root f i)
  | call (parent : Frame) (g : Fn) (i : Option (Instance × Locus)) :
      WF P parent → (⟨parent.fn, g⟩ : CallSite) ∈ P.lower.callSites ++ P.lower.carried → P.onLocus g i →
      WF P (.call parent g i)
  | deliver (sender : Frame) (subj : List String) (h : Fn) (i : Option (Instance × Locus)) :
      WF P sender → P.publishes sender subj →
      ((∃ q ∈ P.lower.subs, q.handler = h ∧ (P.lower.pattern q.subject).matches subj = true)
        ∨ (∃ b ∈ P.lower.bindings, b.send = h ∧ b.wire.wild = false ∧ b.wire.segs = subj)) →
      P.onLocus h i → WF P (.deliver sender subj h i)
  | failure (child : Frame) (h : Fn) (i : Option (Instance × Locus)) (j : Instance) (l pl : Locus) :
      WF P child → child.inst = some (j, l) → (pl, l, h) ∈ P.supervises → P.onLocus h i → WF P (.failure child h i)

/-- Every frame running or queued in a reachable configuration is well formed. -/
theorem exec_wf {P : Prog} {c : Config} (h : Exec P c) :
    (∀ fr ∈ c.running, WF P fr) ∧ (∀ x ∈ c.queue, WF P x.1 ∧ P.publishes x.1 x.2) := by
  induction h with
  | init => simp
  | step _ st ih =>
    obtain ⟨hr, hq⟩ := ih
    cases st with
    | birth i l hi hni hch =>
      refine ⟨?_, hq⟩
      intro fr hfr
      simp only [List.mem_append] at hfr
      rcases hfr with hfr | hfr
      · obtain ⟨f, rfl⟩ := Prog.mem_hookFrames hfr
        exact WF.root _ _
      · exact hr fr hfr
    | spawn i l hni _ =>
      refine ⟨?_, hq⟩
      intro fr hfr
      simp only [List.mem_append] at hfr
      rcases hfr with hfr | hfr
      · obtain ⟨f, rfl⟩ := Prog.mem_hookFrames hfr
        exact WF.root _ _
      · exact hr fr hfr
    | main f hf =>
      refine ⟨?_, hq⟩
      intro fr hfr
      simp only [List.mem_cons] at hfr
      rcases hfr with rfl | hfr
      · exact WF.root _ _
      · exact hr fr hfr
    | call fr g i hfr hsite honl =>
      refine ⟨?_, hq⟩
      intro x hx
      simp only [List.mem_cons] at hx
      rcases hx with rfl | hx
      · exact WF.call _ _ _ (hr fr hfr) hsite honl
      · exact hr x hx
    | publish fr subj hfr hpub =>
      refine ⟨hr, ?_⟩
      intro x hx
      simp only [List.mem_cons] at hx
      rcases hx with rfl | hx
      · exact ⟨hr fr hfr, hpub⟩
      · exact hq x hx
    | deliver fr subj h i hin htakes =>
      refine ⟨?_, ?_⟩
      · intro x hx
        simp only [List.mem_cons] at hx
        rcases hx with rfl | hx
        · obtain ⟨hwf, hpub⟩ := hq _ hin
          rcases htakes with ⟨q, hq', hh, hm, j, l, hi, _, hloc⟩ | ⟨b, hb, hs, hw, he, honl⟩
          · refine WF.deliver _ _ _ _ hwf hpub (Or.inl ⟨q, hq', hh, hm⟩) ?_
            unfold Prog.onLocus
            rw [hloc]
            exact ⟨j, hi⟩
          · exact WF.deliver _ _ _ _ hwf hpub (Or.inr ⟨b, hb, hs, hw, he⟩) honl
        · exact hr x hx
      · exact hq
    | drop fr subj _ =>
      exact ⟨hr, fun x hx => hq x (List.mem_of_mem_erase hx)⟩
    | finish fr hfr =>
      exact ⟨fun x hx => hr x (List.mem_of_mem_erase hx), hq⟩
    | fail fr j l pl h pi hfr hinst hsup honl =>
      refine ⟨?_, hq⟩
      intro x hx
      simp only [List.mem_cons] at hx
      rcases hx with rfl | hx
      · exact WF.failure _ _ _ j l pl (hr fr hfr) hinst hsup honl
      · exact hr x hx
    | teardown i l _ _ => exact ⟨hr, hq⟩

/-- A literal binding whose wire a subject is takes every well-formed
pattern the subject lies under. -/
theorem Binding.takes_of_matches {b : Binding} {p : Pattern} {subj : List String}
    (hwf : p.wf = true) (hbwf : b.wire.wf = true) (hp : p.matches subj = true) (hb : b.wire.wild = false) (hs : b.wire.segs = subj) :
    b.takes p = true := by
  unfold Binding.takes
  have hbr : b.wire.rest = false := by
    unfold Pattern.wf at hbwf
    cases h : b.wire.rest <;> simp_all
  by_cases hrest : p.rest = true
  · have hw : p.wild = true := by unfold Pattern.wf at hwf; simpa [hrest] using hwf
    simp only [hw, hb, Bool.true_and, Bool.not_false, Bool.or_eq_true]
    right
    unfold Pattern.overlaps
    simp only [hbr, hrest]
    rw [hs]; exact hp
  · have hrest' : p.rest = false := by simpa using hrest
    unfold Pattern.matches at hp
    simp only [hrest', Bool.false_eq_true, ite_false] at hp
    have hseg : p.segs = subj := eq_of_beq hp
    by_cases hw : p.wild = true
    · simp only [hw, hb, Bool.true_and, Bool.not_false, Bool.or_eq_true]
      right
      unfold Pattern.overlaps
      simp [hbr, hrest', hs, hseg]
    · have hw' : p.wild = false := by simpa using hw
      have : b.wire = p := by
        cases b with | mk wire subject send =>
        cases wire with | mk ws wr ww =>
        cases p with | mk ps pr pw =>
        simp only at hs hb hbr hseg hrest' hw'
        subst hs hb hbr hseg hrest' hw'
        rfl
      simp [this]

theorem ReachPos.step' {m : Model} {v : Via} {avoid : List Fn} {a b c : Fn}
    (h : ReachPos m v avoid a b) (hs : Step m v avoid b c) : ReachPos m v avoid a c := by
  obtain ⟨d, hd, hr⟩ := h
  exact ⟨d, hd, Reach.step hr hs⟩

theorem step_of_edge {m : Model} {v : Via} {avoid : List Fn} {e : Edge}
    (he : e ∈ m.edges) (hv : v.selects e.kind = true) (hav : e.dst ∉ avoid) : Step m v avoid e.src e.dst :=
  ⟨e, he, hv, rfl, rfl, hav⟩

theorem call_edge_derived {L : Lower} {p g : Fn} (h : (⟨p, g⟩ : CallSite) ∈ L.callSites ++ L.carried) :
    (⟨.calls, p, g, none⟩ : Edge) ∈ L.derivedEdges := by
  simp only [Lower.derivedEdges, Lower.derivedCalls, List.mem_append, List.mem_map]
  exact Or.inl ⟨⟨p, g⟩, by simpa using h, rfl⟩

/-- A delivery the semantics makes is a bus hop the derivation states. -/
theorem bus_edge_derived {P : Prog} {sender : Frame} {subj : List String} {h : Fn}
    (hwf : P.lower.wf = true) (hpub : P.publishes sender subj)
    (htake : (∃ q ∈ P.lower.subs, q.handler = h ∧ (P.lower.pattern q.subject).matches subj = true)
        ∨ (∃ b ∈ P.lower.bindings, b.send = h ∧ b.wire.wild = false ∧ b.wire.segs = subj)) :
    ∃ t, (⟨.bus, sender.fn, h, t⟩ : Edge) ∈ P.lower.derivedEdges := by
  simp only [Lower.wf, Bool.and_eq_true, List.all_eq_true] at hwf
  obtain ⟨⟨⟨hws, hwb⟩, hwa⟩, hwh⟩ := hwf
  have pwf : ∀ s, (P.lower.pattern s).wf = true := by
    intro s
    unfold Lower.pattern
    split
    · rename_i r hr; exact hws r (List.mem_of_find?_eq_some hr)
    · rfl
  simp only [Lower.derivedEdges, Lower.derivedBus, List.mem_append, List.mem_flatMap, List.mem_filterMap]
  rcases hpub with ⟨s, hs, hown, hm⟩ | ⟨a, ha, hsrc, hm⟩ | ⟨hh, hhm, hsrc, pat, hpat, hm⟩
  · rcases htake with ⟨q, hq, hqh, hqm⟩ | ⟨b, hb, hbs, hbw, hbe⟩
    · refine ⟨P.lower.topicOf s.topic s.subject, Or.inr (Or.inl (Or.inl (Or.inl ⟨s, hs, q, hq, ?_⟩)))⟩
      rw [Pattern.overlaps_of_matches hm hqm]
      simp [hown, hqh]
    · refine ⟨P.lower.topicOf s.topic s.subject, Or.inr (Or.inl (Or.inr ⟨b, hb, Or.inl ⟨s, hs, ?_⟩⟩))⟩
      rw [Binding.takes_of_matches (pwf _) (hwb b hb) hm hbw hbe]
      simp [hown, hbs]
  · rcases htake with ⟨q, hq, hqh, hqm⟩ | ⟨b, hb, hbs, hbw, hbe⟩
    · refine ⟨a.topic, Or.inr (Or.inl (Or.inl (Or.inr ⟨a, ha, q, hq, ?_⟩)))⟩
      rw [Pattern.overlaps_of_matches hm hqm]
      show some _ = some _
      rw [hsrc, hqh]
    · refine ⟨a.topic, Or.inr (Or.inl (Or.inr ⟨b, hb, Or.inr ⟨a, ha, ?_⟩⟩))⟩
      rw [Binding.takes_of_matches (hwa a ha) (hwb b hb) hm hbw hbe]
      show some _ = some _
      rw [hsrc, hbs]
  · rcases htake with ⟨q, hq, hqh, hqm⟩ | ⟨b, hb, hbs, hbw, hbe⟩
    · refine ⟨none, Or.inr (Or.inr ⟨hh, hhm, pat, hpat, Or.inl ⟨q, hq, ?_⟩⟩)⟩
      rw [Pattern.overlaps_of_matches hqm hm]
      show some _ = some _
      rw [hsrc, hqh]
    · have hpw : pat.wf = true := hwh hh hhm pat hpat
      refine ⟨none, Or.inr (Or.inr ⟨hh, hhm, pat, hpat, Or.inr ⟨b, hb, ?_⟩⟩)⟩
      rw [Binding.takes_of_matches hpw (hwb b hb) hm hbw hbe]
      show some _ = some _
      rw [hsrc, hbs]

/-- The abstraction theorem: a chain of calls and deliveries a well-formed
frame carries from a function is a path of the model's edges, when the
model's edges are the lower rows' derivation. -/
theorem carries_reach {P : Prog} {m : Model} (hd : derivationOk P.lower m = true) (hwf : P.lower.wf = true)
    {v : Via} {avoid : List Fn} {a : Fn} {fr : Frame} (hfr : WF P fr) (hc : Carries v avoid a fr) :
    ReachPos m v avoid a fr.fn := by
  have edge : ∀ e, e ∈ P.lower.derivedEdges → e ∈ m.edges := fun e => (derivationOk_edges hd e).mp
  induction hc with
  | call_from parent g i hv hav =>
    cases hfr with | call _ _ _ _ hsite _ =>
    exact ⟨g, step_of_edge (edge _ (call_edge_derived hsite)) hv hav, Reach.refl _⟩
  | deliver_from sender s h i hv hav =>
    cases hfr with | deliver _ _ _ _ _ hpub htake _ =>
    obtain ⟨t, ht⟩ := bus_edge_derived hwf hpub htake
    exact ⟨h, step_of_edge (edge _ ht) hv hav, Reach.refl _⟩
  | call_step parent g i _ hv hav ih =>
    cases hfr with | call _ _ _ hp hsite _ =>
    exact (ih hp).step' (step_of_edge (edge _ (call_edge_derived hsite)) hv hav)
  | deliver_step sender s h i _ hv hav ih =>
    cases hfr with | deliver _ _ _ _ hp hpub htake _ =>
    obtain ⟨t, ht⟩ := bus_edge_derived hwf hpub htake
    exact (ih hp).step' (step_of_edge (edge _ ht) hv hav)

/-- A theorem's slice `s` against the whole model `m`, for `forbid reaches`
over roots `roots` with certificate closure `S`: every edge of `s` is one
of `m`; every edge of `m` from a root or a member of `S` is in `s`; and
every selected, non-avoided edge of `m` from a root or a member of `S`
lands in a root or `S`. A package proves it by `decide +kernel` for each
`forbid reaches` theorem it states over the executions, so the slice's
fidelity to the whole model stops being the trusted base's to carry. -/
def sliceOk (s m : Model) (v : Via) (avoid roots S : List Fn) : Bool :=
  s.edges.all (fun e => m.edges.contains e)
  && m.edges.all (fun e => !(roots.contains e.src || S.contains e.src) || s.edges.contains e)
  && m.edges.all (fun e =>
      !((roots.contains e.src || S.contains e.src) && v.selects e.kind && !avoid.contains e.dst)
      || (roots.contains e.dst || S.contains e.dst))

/-- `forbid reaches` on a slice `sliceOk` vouches for holds on the whole. -/
theorem holds_full_of_slice {s m : Model} {src dst : Group} {v : Via} {avoid : List Fn} {during : Option Phase}
    {S : List Fn}
    (hg : s.groups = m.groups) (hp : s.phaseOf = m.phaseOf) (hl : s.labels = m.labels) (he : s.effects = m.effects)
    (hok : sliceOk s m v avoid (m.roots src during) S = true)
    (hs : Claim.holds s (.forbidReaches src dst v avoid during)) :
    Claim.holds m (.forbidReaches src dst v avoid during) := by
  simp only [sliceOk, Bool.and_eq_true, List.all_eq_true] at hok
  obtain ⟨⟨hsub, hkept⟩, hclosed⟩ := hok
  let keep : Fn → Prop := fun a => a ∈ m.roots src during ∨ a ∈ S
  have slice : EdgeSlice s m keep := {
    sub := fun e he => by simpa using hsub e he
    kept := fun e he hk => by
      have := hkept e he
      rcases hk with hk | hk <;> simp [hk] at this <;> exact this
    groups := hg
    phaseOf := hp
    labels := hl
    effects := he }
  refine holds_of_slice_forbidReaches slice (fun a ha => Or.inl ha) ?_ hs
  intro a b hk ⟨e, he, hsel, hsrc, hdst, hav⟩
  have hh := hclosed e he
  subst hsrc hdst
  have hsrc' : (List.contains (m.roots src during) e.src || S.contains e.src) = true := by
    rcases hk with hk | hk <;> simp [hk]
  have hav' : avoid.contains e.dst = false := by simpa using hav
  simp only [hsrc', hsel, hav', Bool.not_false, Bool.and_true, Bool.not_true, Bool.false_or, Bool.or_eq_true] at hh
  rcases hh with h | h
  · exact Or.inl (by simpa using h)
  · exact Or.inr (by simpa using h)

/-- What a `forbid reaches` verdict means: in no reachable configuration
does a running frame of a function of `d` carry a chain of calls and
deliveries from a root of `s`. -/
theorem forbidReaches_semantics {P : Prog} {m : Model} (hd : derivationOk P.lower m = true) (hwf : P.lower.wf = true)
    {s d : Group} {v : Via} {av : List Fn} {during : Option Phase}
    (hc : (Claim.forbidReaches s d v av during).holds m) {c : Config} (he : Exec P c) :
    ∀ fr ∈ c.running, fr.fn ∈ m.groupFns d → ∀ a ∈ m.roots s during, ¬ Carries v av a fr := by
  intro fr hfr hd' a ha hcar
  have hwfr := (exec_wf he).1 fr hfr
  exact hc a ha fr.fn hd' (carries_reach hd hwf hwfr hcar)

/-! ## Two executions the semantics must admit (regressions from the review
of #2385)

A subscriber built in a `run()` body hears a message: `App` is the one
arranged instance, `Listener` is spawned, the publish is delivered to it.
And one publish reaches two arranged instances of one locus: a delivery
leaves the message published for the other. -/

/-- `App::run` (fn 0) publishes `p`; `Listener::hear` (fn 1) subscribes it;
`App` (locus 0, instance 0) is arranged, `Listener` (locus 1) is not. -/
def demo : Prog :=
  { lower := { subjects := [(0, ⟨["p"], false, false⟩)], sends := [⟨0, 0, none, false⟩],
               subs := [⟨1, 0, none, false⟩], memberOf := [(0, 0), (1, 1)] },
    instances := [(0, 0)], hooks := [(some 0, 0)] }

example : ∃ c, Exec demo c ∧ ∃ i, (Frame.deliver (.root 0 (some (0, 0))) ["p"] 1 (some (i, 1))) ∈ c.running := by
  refine ⟨_, Exec.step (Exec.step (Exec.step (Exec.step .init
      (Trans.birth 0 0 (by decide) (by simp [Config.alive]) (by simp [demo]))) (Trans.spawn 7 1 (by simp [Config.alive]) (by simp [Prog.arranged, demo])))
      (Trans.publish (.root 0 (some (0, 0))) ["p"] (by simp [Prog.hookFrames, demo]) (Or.inl ⟨⟨0, 0, none, false⟩, by simp [demo], rfl, by decide⟩)))
      (Trans.deliver (.root 0 (some (0, 0))) ["p"] 1 (some (7, 1)) (by simp) (Or.inl ⟨⟨1, 0, none, false⟩, by simp [demo], rfl, by decide, 7, 1, rfl, by simp, by decide⟩)), 7, ?_⟩
  simp

/-- Two arranged `Listener`s (instances 1 and 2) beside `App`. -/
def demo2 : Prog := { demo with instances := [(0, 0), (1, 1), (2, 1)] }

example : ∃ c, Exec demo2 c
    ∧ (Frame.deliver (.root 0 (some (0, 0))) ["p"] 1 (some (1, 1))) ∈ c.running
    ∧ (Frame.deliver (.root 0 (some (0, 0))) ["p"] 1 (some (2, 1))) ∈ c.running := by
  refine ⟨_, Exec.step (Exec.step (Exec.step (Exec.step (Exec.step (Exec.step .init
      (Trans.birth 1 1 (by decide) (by simp [Config.alive]) (by simp [demo2, demo])))
      (Trans.birth 2 1 (by decide) (by simp [Config.alive]) (by simp [demo2, demo])))
      (Trans.birth 0 0 (by decide) (by simp [Config.alive]) (by simp [demo2, demo])))
      (Trans.publish (.root 0 (some (0, 0))) ["p"] (by simp [Prog.hookFrames, demo2, demo]) (Or.inl ⟨⟨0, 0, none, false⟩, by simp [demo2, demo], rfl, by decide⟩)))
      (Trans.deliver (.root 0 (some (0, 0))) ["p"] 1 (some (1, 1)) (by simp) (Or.inl ⟨⟨1, 0, none, false⟩, by simp [demo2, demo], rfl, by decide, 1, 1, rfl, by simp, by decide⟩)))
      (Trans.deliver (.root 0 (some (0, 0))) ["p"] 1 (some (2, 1)) (by simp) (Or.inl ⟨⟨1, 0, none, false⟩, by simp [demo2, demo], rfl, by decide, 2, 1, rfl, by simp, by decide⟩)), ?_, ?_⟩
  · simp
  · simp

/-! ## A failure reaches its own child's handler (regression from the review
of #2385)

`Parent` (locus 2, instance 0) arranges `Alpha` (locus 0, instance 1) and
`Beta` (locus 1, instance 2); `Alpha::birth` is fn 0, `Beta::birth` fn 1,
`Parent::on_failure(Alpha, …)` fn 2 and `Parent::on_failure(Beta, …)` fn 3.
A frame keeps the locus its instance was born as, so an `Alpha` frame on a
torn-down index that a `Beta` later reuses still fails to Alpha's handler:
the frame carrying it into Beta's is not well formed, and no reachable
configuration runs it (`exec_wf`). A spawn never takes an arranged index. -/
def demo3 : Prog :=
  { lower := { memberOf := [(0, 0), (1, 1), (2, 2), (3, 2)] },
    instances := [(0, 2), (1, 0), (2, 1)], owns := [(0, 1), (0, 2)],
    hooks := [(some 0, 0), (some 1, 1)], supervises := [(2, 0, 2), (2, 1, 3)] }

example : ¬ WF demo3 (.failure (.root 0 (some (7, 0))) 3 (some (0, 2))) := by
  intro h
  cases h with
  | failure _ _ _ j l pl _ hinst hsup _ =>
    simp only [Frame.inst, Option.some.injEq, Prod.mk.injEq] at hinst
    obtain ⟨rfl, rfl⟩ := hinst
    simp [demo3] at hsup

example : ¬ Trans demo3 {} { born := [(0, 1)], running := demo3.hookFrames 1 0 } := by
  intro h
  cases h with
  | spawn i l _ hna => exact hna ⟨2, by simp [demo3]⟩
  | birth i l hi _ _ => simp [demo3] at hi
  | _ => simp_all

/-! ## A method runs on its own locus's instance (regression from the review
of #2385)

`Alpha::birth` (fn 0) calls `Alpha::touch` (fn 1), both of locus 0; `Beta`
is locus 1; `Parent` (locus 2) declares `on_failure` for each (fns 2 and
3). The legal call — `touch` on Alpha's own instance — is a step; a frame of
`touch` tagged with Beta's instance is not well formed, so no reachable
configuration runs it (`exec_wf`), and its failure cannot enter Beta's
handler; nor may a handler frame or an adapter's `send` be tagged with an
instance of another locus. -/
def demo4 : Prog :=
  { lower := { callSites := [⟨0, 1⟩], memberOf := [(0, 0), (1, 0), (2, 2), (3, 2)] },
    instances := [(0, 2), (1, 0), (2, 1)], owns := [(0, 1), (0, 2)],
    hooks := [(some 0, 0)], supervises := [(2, 0, 2), (2, 1, 3)] }

example : Trans demo4 { born := [(1, 0)], running := [.root 0 (some (1, 0))] }
    { born := [(1, 0)], running := [.call (.root 0 (some (1, 0))) 1 (some (1, 0)), .root 0 (some (1, 0))] } :=
  Trans.call (.root 0 (some (1, 0))) 1 (some (1, 0)) (by simp) (by simp [demo4, Frame.fn]) (by simp [Prog.onLocus, Lower.locusOf, demo4])

example : ¬ WF demo4 (.failure (.call (.root 0 (some (1, 0))) 1 (some (2, 1))) 3 (some (0, 2))) := by
  intro h
  cases h with
  | failure _ _ _ _ _ _ hchild _ _ _ =>
    cases hchild with
    | call _ _ _ _ _ honl => simp [Prog.onLocus, Lower.locusOf, demo4] at honl

example : ¬ WF demo4 (.failure (.root 0 (some (1, 0))) 2 (some (2, 1))) := by
  intro h
  cases h with
  | failure _ _ _ _ _ _ _ _ _ honl => simp [Prog.onLocus, Lower.locusOf, demo4] at honl

end HaleCore
