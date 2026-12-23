import HaleCore.Lower

namespace HaleCore

/-! # The reference derivation (F.69, LN5)

From the lower rows (`HaleCore.Lower`), the relations the certified
families read, derived once more and compared with what the package
states. The comparison is of sets: each side is sorted and its adjacent
duplicates dropped, and the two lists must then be equal, so the kernel
checks a relation of `n` rows in `n log n` comparisons rather than `n²`
membership tests. `derivationOk_edges` and its siblings say what a passing
check means: every derived row is stated and every stated row is derived. -/

/-- Adjacent duplicates dropped. -/
def dedupAdj [BEq α] : List α → List α
  | [] => []
  | [x] => [x]
  | x :: y :: xs => if x == y then dedupAdj (y :: xs) else x :: dedupAdj (y :: xs)

theorem mem_dedupAdj [BEq α] [LawfulBEq α] {l : List α} {x : α} : x ∈ dedupAdj l ↔ x ∈ l := by
  induction l using dedupAdj.induct with
  | case1 => simp [dedupAdj]
  | case2 y => simp [dedupAdj]
  | case3 a b xs hab ih =>
    simp only [dedupAdj, hab, ite_true]
    rw [ih]
    have : a = b := eq_of_beq hab
    subst this
    simp
  | case4 a b xs hab ih =>
    simp only [dedupAdj, hab, Bool.false_eq_true, ite_false, List.mem_cons]
    rw [ih]
    simp

/-- Merge two lists by `le`, by structural recursion on a fuel the caller
sets to their lengths' sum (a definition by recursion on both lists is
compiled through well-founded recursion, which the kernel's `decide`
cannot unfold). -/
def merge (le : α → α → Bool) : Nat → List α → List α → List α
  | 0, xs, ys => xs ++ ys
  | _ + 1, [], ys => ys
  | _ + 1, xs, [] => xs
  | n + 1, x :: xs, y :: ys => if le x y then x :: merge le n xs (y :: ys) else y :: merge le n (x :: xs) ys

theorem mem_merge {le : α → α → Bool} {n : Nat} {xs ys : List α} {a : α} :
    a ∈ merge le n xs ys ↔ a ∈ xs ∨ a ∈ ys := by
  induction n generalizing xs ys with
  | zero => simp [merge]
  | succ n ih =>
    match xs, ys with
    | [], ys => simp [merge]
    | x :: xs, [] => simp [merge]
    | x :: xs, y :: ys =>
      simp only [merge]
      split
      · simp only [List.mem_cons, ih]
        constructor
        · rintro (h | h | h) <;> simp [h]
        · rintro ((h | h) | h) <;> simp [h]
      · simp only [List.mem_cons, ih]
        constructor
        · rintro (h | h | h) <;> simp [h]
        · rintro ((h | h) | h | h) <;> simp [h]

/-- Every other element, from the first; and from the second. -/
def evens : List α → List α
  | [] => []
  | [x] => [x]
  | x :: _ :: xs => x :: evens xs

def odds : List α → List α
  | [] => []
  | [_] => []
  | _ :: y :: xs => y :: odds xs

theorem mem_evens_or_odds {l : List α} {a : α} : a ∈ l ↔ a ∈ evens l ∨ a ∈ odds l := by
  induction l using evens.induct with
  | case1 => simp [evens, odds]
  | case2 x => simp [evens, odds]
  | case3 x y xs ih =>
    simp only [evens, odds, List.mem_cons]
    rw [ih]
    constructor
    · rintro (h | h | h | h) <;> simp [h]
    · rintro ((h | h) | h | h) <;> simp [h]

/-- Merge sort by `le`, by structural recursion on a fuel the caller sets
to the list's length: the kernel unfolds it (`List.mergeSort` is defined by
well-founded recursion, which `decide` cannot reduce). -/
def msort (le : α → α → Bool) : Nat → List α → List α
  | 0, l => l
  | n + 1, l => match l with
    | [] => []
    | [x] => [x]
    | l => merge le l.length (msort le n (evens l)) (msort le n (odds l))

theorem mem_msort {le : α → α → Bool} {n : Nat} {l : List α} {a : α} : a ∈ msort le n l ↔ a ∈ l := by
  induction n generalizing l with
  | zero => simp [msort]
  | succ n ih =>
    match l with
    | [] => simp [msort]
    | [x] => simp [msort]
    | x :: y :: xs =>
      show a ∈ merge le _ (msort le n (evens (x :: y :: xs))) (msort le n (odds (x :: y :: xs))) ↔ a ∈ x :: y :: xs
      rw [mem_merge, ih, ih, ← mem_evens_or_odds]

/-- A list sorted by `le`, in `n log n` comparisons. -/
def sortBy (le : α → α → Bool) (l : List α) : List α := msort le l.length l

theorem mem_sortBy {le : α → α → Bool} {l : List α} {a : α} : a ∈ sortBy le l ↔ a ∈ l := mem_msort

/-- Two lists have the same members: sorted and deduplicated, they are
equal. `le` is a total order on the rows, so each side has one canonical
form. -/
def setEq [BEq α] (le : α → α → Bool) (xs ys : List α) : Bool :=
  dedupAdj (sortBy le xs) == dedupAdj (sortBy le ys)

theorem setEq_mem [BEq α] [LawfulBEq α] {le : α → α → Bool} {xs ys : List α}
    (h : setEq le xs ys = true) : ∀ x, x ∈ xs ↔ x ∈ ys := by
  intro x
  have heq : dedupAdj (sortBy le xs) = dedupAdj (sortBy le ys) := eq_of_beq h
  have hx : x ∈ dedupAdj (sortBy le xs) ↔ x ∈ xs := by rw [mem_dedupAdj, mem_sortBy]
  have hy : x ∈ dedupAdj (sortBy le ys) ↔ x ∈ ys := by rw [mem_dedupAdj, mem_sortBy]
  rw [← hx, ← hy, heq]

/-- Lexicographic order on an optional topic: `none` first. -/
def optLe : Option Nat → Option Nat → Bool
  | none, _ => true
  | some _, none => false
  | some a, some b => a ≤ b

def EdgeKind.rank : EdgeKind → Nat
  | .calls => 0
  | .bus => 1

/-- The order the compiler states edges in: kind, source, target, topic. -/
def Edge.le (a b : Edge) : Bool :=
  a.kind.rank < b.kind.rank || (a.kind.rank == b.kind.rank &&
    (a.src < b.src || (a.src == b.src &&
      (a.dst < b.dst || (a.dst == b.dst && optLe a.topic b.topic)))))

def FnPublish.le (a b : FnPublish) : Bool :=
  a.fn < b.fn || (a.fn == b.fn && a.topic ≤ b.topic)

def EndpointRow.le (a b : EndpointRow) : Bool :=
  a.topic < b.topic || (a.topic == b.topic && a.locus ≤ b.locus)

def LocusSubject.le (a b : LocusSubject) : Bool :=
  a.locus < b.locus || (a.locus == b.locus && a.subject ≤ b.subject)

def natLe (a b : Nat) : Bool := a ≤ b

/-- A list of functions, sorted and deduplicated, as a route states it. -/
def canon (xs : List Fn) : List Fn := dedupAdj (sortBy natLe xs)

namespace Lower

/-- The call edges: every direct typed call site and every carried call,
at set grain. -/
def derivedCalls (L : Lower) : List Edge :=
  (L.callSites ++ L.carried).map (fun c => ⟨.calls, c.owner, c.callee, none⟩)

/-- The bus hops: from each send to each subscription whose wire overlaps
its own, carrying the wire's topic; from each absorbed send to each
subscription its wire overlaps, carrying its declared topic (LN5b: the
judgment walks these, `subs_for`, and the semantics delivers them); from
each send, and each absorbed send, to the `send` of every adapter bound
to a wire that takes it; and
for a computed publish in an absorbed body, bounded by its patterns, from
the entering function to every subscription a pattern overlaps and every
adapter bound to a wire a pattern admits (spec/verification.md § The
projection, `edges`). -/
def derivedBus (L : Lower) : List Edge :=
  L.sends.flatMap (fun s => L.subs.filterMap (fun q =>
      if (L.pattern s.subject).overlaps (L.pattern q.subject)
      then some ⟨.bus, s.owner, q.handler, s.topic⟩ else none))
  ++ L.absorbedSends.flatMap (fun a => L.subs.filterMap (fun q =>
      if a.wire.overlaps (L.pattern q.subject)
      then some ⟨.bus, a.src, q.handler, a.topic⟩ else none))
  ++ L.bindings.flatMap (fun b =>
      L.sends.filterMap (fun s =>
        if b.takes (L.pattern s.subject) then some ⟨.bus, s.owner, b.send, s.topic⟩ else none)
      ++ L.absorbedSends.filterMap (fun a =>
        if b.takes a.wire then some ⟨.bus, a.src, b.send, a.topic⟩ else none))
  ++ L.absorbedHoles.flatMap (fun h => h.patterns.flatMap (fun pat =>
      L.subs.filterMap (fun q =>
        if (L.pattern q.subject).overlaps pat then some ⟨.bus, h.src, q.handler, none⟩ else none)
      ++ L.bindings.filterMap (fun b =>
        if b.takes pat then some ⟨.bus, h.src, b.send, none⟩ else none)))

/-- The reachability graph: the call edges and the bus hops. -/
def derivedEdges (L : Lower) : List Edge := L.derivedCalls ++ L.derivedBus

/-- Merge two lists by `le`, with fuel enough for both. -/
def mergeAll (le : α → α → Bool) (xs ys : List α) : List α := merge le (xs.length + ys.length) xs ys

theorem mem_mergeAll {le : α → α → Bool} {xs ys : List α} {a : α} :
    a ∈ mergeAll le xs ys ↔ a ∈ xs ∨ a ∈ ys := mem_merge

/-- The derived edges in the order the compiler states edges, each once:
the call sites and the carried calls are each stated sorted, so the call
edges are merged in linear time and only the bus hops, few beside them,
are sorted. (A derivation stated unsorted compares unequal; nothing is
proved from it, and `mem_canonEdges` holds whatever the order.) -/
def canonEdges (L : Lower) : List Edge :=
  dedupAdj (mergeAll Edge.le
    (mergeAll Edge.le
      (L.callSites.map (fun c => ⟨.calls, c.owner, c.callee, none⟩))
      (L.carried.map (fun c => ⟨.calls, c.owner, c.callee, none⟩)))
    (sortBy Edge.le L.derivedBus))

theorem mem_canonEdges {L : Lower} {e : Edge} : e ∈ L.canonEdges ↔ e ∈ L.derivedEdges := by
  simp only [canonEdges, derivedEdges, derivedCalls, mem_dedupAdj, mem_mergeAll, mem_sortBy,
    List.mem_append, List.map_append]

/-- A function publishes a topic: a send site whose wire has one. -/
def derivedFnPublishes (L : Lower) : List FnPublish :=
  L.sends.filterMap (fun s => (L.topicOf s.topic s.subject).map (fun t => ⟨s.owner, t⟩))

/-- A named subscription, through its handler's locus. -/
def derivedSubscribersAt (L : Lower) : List EndpointRow :=
  L.subs.filterMap (fun q => match q.topic, L.locusOf q.handler with
    | some t, some l => some ⟨t, l⟩
    | _, _ => none)

/-- A literal endpoint may take the same route without naming the topic. -/
def derivedLiteralSubscribers (L : Lower) : List EndpointRow :=
  L.subs.filterMap (fun q => match q.topic, L.topicOf none q.subject, L.locusOf q.handler with
    | none, some t, some l => some ⟨t, l⟩
    | _, _, _ => none)

/-- The wire subjects a locus's functions subscribe, a bound adapter's
`send` as a subscription of its locus. -/
def derivedLocusSubjects (L : Lower) : List LocusSubject :=
  L.subs.filterMap (fun q => (L.locusOf q.handler).map (fun l => ⟨l, q.subject⟩))
  ++ L.bindings.filterMap (fun b => match b.subject, L.locusOf b.send with
    | some s, some l => some ⟨l, s⟩
    | _, _ => none)

/-- Each topic's loss account: whether it swallows, the subscribers on its
wire that shed, the sends on its wire that may discard
(`route_loss::judge`). -/
def derivedRoutes (L : Lower) : List Route :=
  L.topics.map (fun t =>
    { topic := t.topic
      swallow := t.swallow
      shedding := canon ((L.subs.filter (fun q =>
          (L.pattern q.subject).overlaps (L.pattern t.subject) && q.shed)).map (·.handler))
      discarding := canon ((L.sends.filter (fun s => s.subject == t.subject && s.discard)).map (·.owner)) })

end Lower

/-- The stated patterns are well formed, and the stated relations are the
derived ones, each as a set — the edges
compared in the compiler's order, the small tables sorted on both sides —
and the routes row for row (one per topic, in topic order, its lists
canonical). -/
def derivationOk (L : Lower) (m : Model) : Bool :=
  L.wf
  && L.canonEdges == m.edges
  && setEq FnPublish.le L.derivedFnPublishes m.fnPublishes
  && (setEq EndpointRow.le L.derivedSubscribersAt m.subscribersAt
      && setEq EndpointRow.le L.derivedLiteralSubscribers m.literalSubscribers)
  && setEq LocusSubject.le L.derivedLocusSubjects m.locusSubjects
  && L.derivedRoutes == m.routes

/-- A passing check: every stated pattern is well formed. -/
theorem derivationOk_wf {L : Lower} {m : Model} (h : derivationOk L m = true) : L.wf = true := by
  simp only [derivationOk, Bool.and_eq_true] at h
  exact h.1.1.1.1.1

/-- A passing check: the stated edges are exactly the derived ones. -/
theorem derivationOk_edges {L : Lower} {m : Model} (h : derivationOk L m = true) :
    ∀ e, e ∈ L.derivedEdges ↔ e ∈ m.edges := by
  simp only [derivationOk, Bool.and_eq_true] at h
  intro e
  rw [← Lower.mem_canonEdges, eq_of_beq h.1.1.1.1.2]

theorem derivationOk_fnPublishes {L : Lower} {m : Model} (h : derivationOk L m = true) :
    ∀ r, r ∈ L.derivedFnPublishes ↔ r ∈ m.fnPublishes := by
  simp only [derivationOk, Bool.and_eq_true] at h
  exact setEq_mem h.1.1.1.2

theorem derivationOk_subscribersAt {L : Lower} {m : Model} (h : derivationOk L m = true) :
    ∀ r, r ∈ L.derivedSubscribersAt ↔ r ∈ m.subscribersAt := by
  simp only [derivationOk, Bool.and_eq_true] at h
  exact setEq_mem h.1.1.2.1

theorem derivationOk_literalSubscribers {L : Lower} {m : Model} (h : derivationOk L m = true) :
    ∀ r, r ∈ L.derivedLiteralSubscribers ↔ r ∈ m.literalSubscribers := by
  simp only [derivationOk, Bool.and_eq_true] at h
  exact setEq_mem h.1.1.2.2

theorem derivationOk_locusSubjects {L : Lower} {m : Model} (h : derivationOk L m = true) :
    ∀ r, r ∈ L.derivedLocusSubjects ↔ r ∈ m.locusSubjects := by
  simp only [derivationOk, Bool.and_eq_true] at h
  exact setEq_mem h.1.2

theorem derivationOk_routes {L : Lower} {m : Model} (h : derivationOk L m = true) :
    m.routes = L.derivedRoutes := by
  simp only [derivationOk, Bool.and_eq_true] at h
  exact (eq_of_beq h.2).symm

end HaleCore
