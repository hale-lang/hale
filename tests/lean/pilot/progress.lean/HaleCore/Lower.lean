import HaleCore.Model

namespace HaleCore

/-! # The lower artifact (F.69, LN5)

The relations the certified claim families read — the reachability
graph's `edges`, `fnPublishes`, `subscribersAt`, `locusSubjects`, the
`routes` — are derived by the compiler. LN5 states what they are derived
*from* and re-derives them here: the typed call sites (`expression_typing`'s
`flow_calls` rows: each call as the checker resolved it, one row per
callee it can reach), the send and subscription sites at site grain (each
with the wire subject it names), the adapters a main binds, the publishes
inside the standard-library bodies the walk absorbs, and the subject and
topic tables they index. `HaleCore.Derive` derives the relations from
these rows and `derivationOk` compares them with what the package states;
a generated package proves `derivation_checked : derivationOk lower full =
true`, so a relation the compiler computed differently from its own lower
rows is refused by the kernel, never trusted.

Nothing here is computed from source. The compiler states the rows; the
derivation is the reference the stated relations are held to. -/

/-- A wire subject as a pattern: its dot-separated segments, whether it
ends in `**` (`log.**`, or `**` alone: every subject under the root), and
whether its text holds a `*` at all (what a binding reads as "a pattern",
`hale_model::BoundSend::takes`). A text that is not of the `root.**` form
is a literal, its text's segments and no rest, as `hale_model::wildcard_match`
reads it. -/
structure Pattern where
  segs : List String
  rest : Bool
  wild : Bool
deriving DecidableEq, Repr

/-- A pattern whose flags agree with its text: a `root.**` pattern holds a
`*`. The emitter states every pattern from its text, so every stated
pattern is well formed, and `Lower.wf` checks it; the semantics reads a
literal binding's wire by its segments and needs the flag to agree. -/
def Pattern.wf (p : Pattern) : Bool := !p.rest || p.wild

/-- A concrete subject lies under a pattern (`hale_model::wildcard_match`):
under `**` always; under `root.**` when it is the root itself, or its text
begins `root.` with at least one character after — in segments, the root's
are a prefix of its own and what follows is not the lone empty segment a
trailing dot leaves (`"log."` is `["log", ""]`, and lies under no
`log.**`); under a literal when equal. -/
def Pattern.matches (p : Pattern) (s : List String) : Bool :=
  if p.rest then
    p.segs.isEmpty || (p.segs.isPrefixOf s && s.drop p.segs.length != [""])
  else p.segs == s

/-- A `**` pattern whose root text is empty: `**` (no segment) or `.**`
(the one empty segment its dot leaves). `subjects_can_overlap` reads either
as covering every other `**` pattern; against a concrete subject the two
differ (`**` takes every subject, `.**` those beginning with a dot), which
is why the spelling is kept and only this comparison folds it. -/
def Pattern.rootEmpty (p : Pattern) : Bool := p.segs.isEmpty || p.segs == [""]

/-- Some subject lies under both patterns (`hale_model::subjects_can_overlap`):
two `**` patterns when either root is empty or one is a prefix of the
other on a segment boundary, a `**` pattern and a literal when the literal
lies under it, two literals when equal. -/
def Pattern.overlaps (p q : Pattern) : Bool :=
  match p.rest, q.rest with
  | true, true => p.rootEmpty || q.rootEmpty || p.segs.isPrefixOf q.segs || q.segs.isPrefixOf p.segs
  | true, false => p.matches q.segs
  | false, true => q.matches p.segs
  | false, false => p.segs == q.segs

example : Pattern.matches ⟨["log"], true, true⟩ ["log", ""] = false := by decide
example : Pattern.matches ⟨["log"], true, true⟩ ["log"] = true := by decide
example : Pattern.matches ⟨["log"], true, true⟩ ["log", "", "x"] = true := by decide
example : Pattern.matches ⟨[], true, true⟩ [""] = true := by decide
example : Pattern.matches ⟨[], true, true⟩ ["orders", "entry"] = true := by decide
example : Pattern.matches ⟨[""], true, true⟩ ["orders", "entry"] = false := by decide
example : Pattern.matches ⟨[""], true, true⟩ ["", "x"] = true := by decide
example : Pattern.matches ⟨[""], true, true⟩ [""] = true := by decide
example : Pattern.overlaps ⟨[""], true, true⟩ ⟨["log"], true, true⟩ = true := by decide
example : Pattern.overlaps ⟨[""], true, true⟩ ⟨["orders", "entry"], false, false⟩ = false := by decide

/-- Two patterns a subject lies under overlap: a publish the runtime hands a
subscription is a hop the derivation states. -/
theorem Pattern.overlaps_of_matches {p q : Pattern} {s : List String}
    (hp : p.matches s = true) (hq : q.matches s = true) : p.overlaps q = true := by
  unfold Pattern.overlaps
  cases hpr : p.rest <;> cases hqr : q.rest <;> simp only
  · unfold Pattern.matches at hp hq
    simp only [hpr, hqr, Bool.false_eq_true, ite_false] at hp hq
    rw [eq_of_beq hp, eq_of_beq hq]; simp
  · unfold Pattern.matches at hp
    simp only [hpr, Bool.false_eq_true, ite_false] at hp
    rw [eq_of_beq hp]; exact hq
  · unfold Pattern.matches at hq
    simp only [hqr, Bool.false_eq_true, ite_false] at hq
    rw [eq_of_beq hq]; exact hp
  · unfold Pattern.matches at hp hq
    simp only [hpr, hqr, ite_true, Bool.or_eq_true, Bool.and_eq_true] at hp hq
    rcases hp with hp | ⟨hp, _⟩
    · simp [List.isEmpty_iff.mp hp]
    rcases hq with hq | ⟨hq, _⟩
    · simp [List.isEmpty_iff.mp hq]
    rw [List.isPrefixOf_iff_prefix] at hp hq
    rw [Bool.or_eq_true, Bool.or_eq_true, Bool.or_eq_true, List.isPrefixOf_iff_prefix, List.isPrefixOf_iff_prefix]
    rcases List.prefix_or_prefix_of_prefix hp hq with h | h
    · exact Or.inl (Or.inr h)
    · exact Or.inr h

/-- A call site as the checker typed it (F.69, LN5: a `flow_calls` row whose
owner and callee are functions of the program): a call through an
interface is one row per method that can serve it. -/
structure CallSite where
  owner : Fn
  callee : Fn
deriving DecidableEq, Repr

/-- A send site: the function whose body makes it, the wire subject it
names (by the subject table), the topic it names (`none` for a literal
wire), and whether its disposition may discard the message. -/
structure SendSite where
  owner : Fn
  subject : Subject
  topic : Option Topic
  discard : Bool
deriving DecidableEq, Repr

/-- A subscription site: its handler, the wire subject it names, the topic
it names, and whether it sheds under load. -/
structure SubSite where
  handler : Fn
  subject : Subject
  topic : Option Topic
  shed : Bool
deriving DecidableEq, Repr

/-- An adapter a main binds to a wire (GH #2256): the wire, its row in the
subject table when a site names it (what `locusSubjects` reads), and the
adapter's `send`, which takes every publish on the wire. -/
structure Binding where
  wire : Pattern
  subject : Option Subject
  send : Fn
deriving DecidableEq, Repr

/-- A publish inside an absorbed standard-library body, charged to the
program function that entered the body: the wire it publishes on (its
declared topic's subject, or its literal subject) and the topic it
declares. -/
structure AbsorbedSend where
  src : Fn
  wire : Pattern
  topic : Option Topic
deriving DecidableEq, Repr

/-- A computed publish inside an absorbed standard-library body, bounded
by the patterns its locus declares, charged to the entering function. -/
structure AbsorbedHole where
  src : Fn
  patterns : List Pattern
deriving DecidableEq, Repr

/-- A topic's row: its wire subject and whether a keyed topic swallows an
unmatched key (`on_unmatched: swallow`). -/
structure TopicRow where
  topic : Topic
  subject : Subject
  swallow : Bool
deriving DecidableEq, Repr

/-- The lower rows a package states beside its model. -/
structure Lower where
  /-- The subject table: every wire subject's pattern. -/
  subjects : List (Subject × Pattern) := []
  /-- The topic table, in topic order. -/
  topics : List TopicRow := []
  /-- The direct call sites as the checker typed them: a site resolved to
  one callee. -/
  callSites : List CallSite := []
  /-- The call edges the compiler states and this derivation carries, not
  re-derives: a dispatch through an interface — the checker fans a site
  out to the conformers its structural check finds, the compiler narrows
  by what the slot stores (GH #540) and widens to conformance by name and
  arity — and a call a standard-library body makes or receives, whose
  sites the data-dependence walk does not enter (a member of a
  standard-library locus is a callee outside the program to it). The
  manifest counts them; re-deriving them is the next slice of this
  derivation. -/
  carried : List CallSite := []
  sends : List SendSite := []
  subs : List SubSite := []
  bindings : List Binding := []
  absorbedSends : List AbsorbedSend := []
  absorbedHoles : List AbsorbedHole := []
  /-- Each function's declaring locus (`member_of`). -/
  memberOf : List (Fn × Locus) := []
deriving Repr

namespace Lower

/-- A subject's pattern; a subject the table lacks is an empty literal,
which lies under nothing but itself. -/
def pattern (L : Lower) (s : Subject) : Pattern :=
  match L.subjects.find? (fun r => r.1 == s) with
  | some r => r.2
  | none => ⟨[], false, false⟩

/-- A wire's declared topic: the one a site names, else the first topic
declared on the wire (the projection's `topic_of`). -/
def topicOf (L : Lower) (declared : Option Topic) (s : Subject) : Option Topic :=
  match declared with
  | some t => some t
  | none => (L.topics.find? (fun r => r.subject == s)).map (·.topic)

/-- A function's declaring locus. -/
def locusOf (L : Lower) (f : Fn) : Option Locus :=
  (L.memberOf.find? (fun r => r.1 == f)).map (·.2)

/-- Whether a publish on `wire` is handed to a bound adapter
(`hale_model::BoundSend::takes`): the runtime hands it a publish whose
subject is the bound subject, so a concrete wire takes it when equal, and
a pattern bounding a computed subject when the bound subject (itself no
pattern) lies under it. -/
def _root_.HaleCore.Binding.takes (b : Binding) (wire : Pattern) : Bool :=
  b.wire == wire || (wire.wild && !b.wire.wild && b.wire.overlaps wire)

/-- Every stated pattern is well formed. -/
def wf (L : Lower) : Bool :=
  L.subjects.all (fun r => r.2.wf) && L.bindings.all (fun b => b.wire.wf)
  && L.absorbedSends.all (fun a => a.wire.wf) && L.absorbedHoles.all (fun h => h.patterns.all Pattern.wf)

end Lower

end HaleCore
