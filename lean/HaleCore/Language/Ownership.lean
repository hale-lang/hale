import HaleCore.Semantics

/-! # Arena lifetimes and data races (GH #2555)

These are conditional language laws over HaleCore's transition and
placement rows. Neither law adds a new verdict to a generated package.
The extraction and runtime obligations are in spec/verification.md.
-/

namespace HaleCore.Ownership

/-! ## Live arena references

The graph semantics permits a frame (or a queued message) to outlive
its receiver. An access requires a live handle. Count
births to distinguish incarnations of the same arranged instance. -/

structure Arena where
  inst : Instance
  generation : Nat
deriving DecidableEq

def current (c : Config) (i : Instance) : Arena := ⟨i, c.used.count i⟩

def Live (c : Config) (r : Arena) : Prop :=
  c.alive r.inst ∧ current c r.inst = r

variable {P : Prog} {c d : Config} {i j : Instance} {r : Arena}

/-- Historical ownership alone is insufficient. At each loan the
issuing owner and the receiving child must both be present. -/
inductive Chain (P : Prog) (c : Config) : Instance → Instance → Prop
  | self {i : Instance} : c.alive i → Chain P c i i
  | child {i j k : Instance} : Chain P c i k → Config.owns P c i j → c.alive j → Chain P c j k

theorem Chain.holder (path : Chain P c i j) : c.alive i := by
  cases path with
  | self a | child _ _ a => exact a

theorem Chain.source (path : Chain P c i j) : c.alive j := by
  induction path with
  | self a => exact a
  | child _ _ _ ih => exact ih

theorem used_of_alive (run : Exec P c) : ∀ i, c.alive i → i ∈ c.used := by
  induction run with
  | init => simp [Config.alive]
  | step _ t ih =>
    rintro i ⟨l, h⟩
    cases t with
    | birth _ _ _ _ _ | spawn _ _ _ _ _ _ =>
      simp only [List.mem_cons] at h ⊢
      rcases h with h | h
      · cases h; exact Or.inl rfl
      · exact Or.inr (ih _ ⟨_, h⟩)
    | teardown _ _ _ _ => exact ih _ ⟨_, List.mem_of_mem_erase h⟩
    | _ => exact ih _ ⟨_, h⟩

/-- Other births cannot change the generation of a live instance. -/
theorem current_step (run : Exec P c) (t : Trans P c d) (a : c.alive i) :
    current d i = current c i := by
  cases t with
  | birth k _ _ fresh _ =>
    have ne : k ≠ i := fun h => fresh (h.symm ▸ a)
    simp [current, ne]
  | spawn _ k _ _ fresh _ =>
    have ne : k ≠ i := fun h => fresh (h.symm ▸ used_of_alive run i a)
    simp [current, ne]
  | _ => rfl

theorem owns_step (t : Trans P c d) (own : Config.owns P c i j) :
    Config.owns P d i j := by
  cases t with
  | spawn _ _ _ _ _ _ =>
    exact own.imp_right (fun h => List.mem_append_right _ h)
  | _ => exact own

/-- The only transition that could remove a live owner is teardown,
and its immediate child is still alive before that step. -/
theorem owner_survives (t : Trans P c d) (own : Config.owns P c i j)
    (a : c.alive i) (b : c.alive j) : d.alive i := by
  obtain ⟨l, hl⟩ := a
  cases t with
  | birth _ _ _ _ _ | spawn _ _ _ _ _ _ => exact ⟨l, List.mem_cons_of_mem _ hl⟩
  | teardown k x _ drained =>
    have ne : (i, l) ≠ (k, x) := by
      rintro h
      cases h
      exact drained _ own b
    exact ⟨l, (List.mem_erase_of_ne ne).mpr hl⟩
  | _ => exact ⟨l, hl⟩

theorem Chain.step (t : Trans P c d) (path : Chain P c i j) (stay : d.alive i) :
    Chain P d i j := by
  induction path with
  | self _ => exact .self stay
  | child p own a ih =>
    exact .child (ih (owner_survives t own p.holder a)) (owns_step t own) stay

/-- `Held P c i r` describes how a reference to arena `r` got to
holder `i`. A fresh allocation or deep copy starts in the holder's
current arena. A raw loan travels down one ownership edge. Retaining
either across a step requires only the holder to survive that step. -/
inductive Held (P : Prog) : Config → Instance → Arena → Prop
  | fresh {c : Config} {i : Instance} : Exec P c → c.alive i → Held P c i (current c i)
  | lend {c : Config} {i j : Instance} {r : Arena} : Held P c i r → Config.owns P c i j → c.alive j → Held P c j r
  | keep {c d : Config} {i : Instance} {r : Arena} : Held P c i r → Trans P c d → d.alive i → Held P d i r

theorem Held.invariant (ref : Held P c i r) :
    Exec P c ∧ Chain P c i r.inst ∧ Live c r := by
  induction ref with
  | fresh run a => exact ⟨run, .self a, a, rfl⟩
  | lend _ own a ih =>
    exact ⟨ih.1, .child ih.2.1 own a, ih.2.2⟩
  | keep _ t stay ih =>
    obtain ⟨run, path, a, eq⟩ := ih
    have next := path.step t stay
    exact ⟨run.step t, next, next.source, (current_step run t a).trans eq⟩

/-- In any execution prefix, dereferencing a handle obtained under
these rules accesses the same live arena generation. -/
theorem arena_lifetime (ref : Held P c i r) : Live c r := ref.invariant.2.2

/-- Copy-on-delivery. The receiver has a current arena for a fresh
copy even if the sender has been torn down since publication. The bus
has to own its queued bytes and actually copy the payload. -/
theorem delivery_copy {fr : Frame} {s : List String} {f : Fn} {l : Locus}
    (run : Exec P c) (queued : (fr, s) ∈ c.queue) (takes : P.takes c s f (some (i, l))) :
    Held P { c with running := .deliver fr s f (some (i, l)) :: c.running } i (current c i) := by
  refine Held.fresh (run.step (Trans.deliver fr s f _ queued takes)) ?_
  rcases takes with ⟨_, _, _, _, _, _, h, alive, _⟩ | ⟨_, _, _, _, _, recv⟩
  · cases h; exact ⟨_, alive⟩
  · unfold Prog.onReceiver at recv
    split at recv
    · obtain ⟨_, h, alive⟩ := recv
      cases h
      exact ⟨_, alive⟩
    · cases recv

/-! ## Reclamation and reuse -/

private theorem unique_live (run : Exec P c) : (c.born.map Prod.fst).Nodup := by
  induction run with
  | init => simp
  | @step c _ h t ih =>
    cases t with
    | birth i _ _ fresh _ =>
      exact List.nodup_cons.mpr ⟨by simpa [Config.alive] using fresh, ih⟩
    | spawn _ i _ _ fresh _ =>
      have dead : ¬ c.alive i := fun alive => fresh (used_of_alive h _ alive)
      exact List.nodup_cons.mpr ⟨by simpa [Config.alive] using dead, ih⟩
    | teardown _ _ _ _ => exact ih.sublist (List.erase_sublist.map Prod.fst)
    | _ => exact ih

private theorem erase_dead {xs : List (Instance × Locus)} {l : Locus}
    (unique : (xs.map Prod.fst).Nodup) (here : (i, l) ∈ xs) :
    i ∉ (xs.erase (i, l)).map Prod.fst := by
  induction xs with
  | nil => cases here
  | cons x xs ih =>
    obtain ⟨fresh, rest⟩ := List.nodup_cons.mp unique
    by_cases eq : x = (i, l)
    · subst x; simpa using fresh
    · have tail := (List.mem_cons.mp here).resolve_left (Ne.symm eq)
      have ne : x.fst ≠ i := fun h => fresh (List.mem_map.mpr ⟨(i, l), tail, h.symm⟩)
      rw [List.erase_cons_tail (by simpa using eq), List.map_cons]
      exact fun h => (List.mem_cons.mp h).elim ne.symm (ih rest tail)

/-- Either a newer incarnation exists already or the old one is dead
and no new birth has occurred yet. -/
def Retired (c : Config) (r : Arena) :=
  r.generation < (current c r.inst).generation ∨
    (r.generation = (current c r.inst).generation ∧ ¬ c.alive r.inst)

theorem teardown_retires {l : Locus} (run : Exec P c) (here : (i, l) ∈ c.born) :
    Retired { c with born := c.born.erase (i, l) } (current c i) := by
  refine Or.inr ⟨rfl, ?_⟩
  rintro ⟨k, h⟩
  exact erase_dead (unique_live run) here (List.mem_map.mpr ⟨(i, k), h, rfl⟩)

theorem Retired.step (old : Retired c r) (t : Trans P c d) : Retired d r := by
  cases t with
  | birth i _ _ _ _ | spawn _ i _ _ _ _ =>
    by_cases eq : i = r.inst
    · subst i
      apply Or.inl
      have le := old.elim Nat.le_of_lt (fun p => Nat.le_of_eq p.1)
      simpa [current] using Nat.lt_succ_of_le le
    · simpa [Retired, current, Config.alive, eq, Ne.symm eq] using old
  | teardown _ _ _ _ =>
    exact old.imp_right (fun p => ⟨p.1, fun ⟨_, h⟩ => p.2 ⟨_, List.mem_of_mem_erase h⟩⟩)
  | _ => exact old

theorem Retired.no_handle (old : Retired c r) : ¬ Held P c i r := by
  intro ref
  obtain ⟨alive, eq⟩ := arena_lifetime ref
  rcases old with lt | ⟨_, dead⟩
  · rw [eq] at lt
    exact Nat.lt_irrefl _ lt
  · exact dead alive

/-! ## Mutable state and messages

An event has a unique position on its execution domain. Happens-before
is generated only by the order within a domain and actual synchronization
edges. A physical byte can change hands arbitrarily often. Between
handoffs it belongs to one instance or it is frozen for readers. -/

structure Event where
  domain : Domain
  tick : Nat
deriving DecidableEq

abbrev Sync := Event → Event → Prop

inductive Before (sync : Sync) : Event → Event → Prop
  | localOrder {a b : Event} : a.domain = b.domain → a.tick < b.tick → Before sync a b
  | synchronize {a b : Event} : sync a b → Before sync a b
  | trans {a b c : Event} : Before sync a b → Before sync b c → Before sync a c

structure Access where
  event : Event
  actor : Instance
  byte : Nat
  writes : Bool

def Race (sync : Sync) (x y : Access) : Prop :=
  x.byte = y.byte ∧ x.event ≠ y.event ∧ (x.writes = true ∨ y.writes = true) ∧
    ¬ Before sync x.event y.event ∧ ¬ Before sync y.event x.event

/-- The rows may include spawned instances with their runtime placements.
A missing row supplies no domain for an access. -/
def SingleDomain (rows : List Placement) : Prop :=
  ∀ p ∈ rows, ∀ q ∈ rows, p.inst = q.inst → p.domain = q.domain

def Placed (rows : List Placement) (a : Access) : Prop :=
  ∃ l, (⟨a.actor, l, a.event.domain⟩ : Placement) ∈ rows

/-- An exclusive interval or a frozen message between publication and
reclamation. The boundaries may be on different domains. -/
structure Interval where
  acquire : Event
  release : Event
  owner : Option Instance
  accesses : List Access

def Interval.valid (s : Interval) (rows : List Placement) (sync : Sync) : Prop :=
  Before sync s.acquire s.release ∧
  ∀ x ∈ s.accesses, Before sync s.acquire x.event ∧ Before sync x.event s.release ∧
    Placed rows x ∧
    match s.owner with
    | some i => x.actor = i
    | none => x.writes = false

/-- One byte's history in ownership order, with synchronization
between successive intervals. A deep copy occupies a separate byte
with its own history. The order within a frozen interval is immaterial. -/
inductive History (rows : List Placement) (sync : Sync) : Event → List Access → Prop
  | start {s : Interval} : s.valid rows sync → History rows sync s.release s.accesses
  | handoff {last : Event} {xs : List Access} {s : Interval} :
      History rows sync last xs → Before sync last s.acquire → s.valid rows sync →
      History rows sync s.release (xs ++ s.accesses)

variable {rows : List Placement} {sync : Sync} {s : Interval} {x y : Access}

theorem Interval.excludes (single : SingleDomain rows) (ok : s.valid rows sync)
    (hx : x ∈ s.accesses) (hy : y ∈ s.accesses) : ¬ Race sync x y := by
  rintro ⟨_, distinct, write, xy, yx⟩
  obtain ⟨_, _, ⟨lx, px⟩, rightX⟩ := ok.2 x hx
  obtain ⟨_, _, ⟨ly, py⟩, rightY⟩ := ok.2 y hy
  cases owner : s.owner with
  | none => simp [owner] at rightX rightY; simp [rightX, rightY] at write
  | some i =>
    simp [owner] at rightX rightY
    have domain : x.event.domain = y.event.domain :=
      single _ px _ py (rightX.trans rightY.symm)
    rcases Nat.lt_trichotomy x.event.tick y.event.tick with lt | eq | gt
    · exact xy (.localOrder domain lt)
    · exact distinct (show Event.mk x.event.domain x.event.tick =
        Event.mk y.event.domain y.event.tick by rw [domain, eq])
    · exact yx (.localOrder domain.symm gt)

theorem History.safe {last : Event} {xs : List Access}
    (single : SingleDomain rows) (h : History rows sync last xs) :
    (∀ a ∈ xs, Before sync a.event last) ∧
    (∀ a ∈ xs, ∀ b ∈ xs, ¬ Race sync a b) := by
  induction h with
  | start ok => exact ⟨fun a ha => (ok.2 a ha).2.1, fun _ ha _ hb => Interval.excludes single ok ha hb⟩
  | handoff _ edge ok ih =>
    constructor
    · intro a ha
      rcases List.mem_append.mp ha with h | h
      · exact ((ih.1 a h).trans edge).trans ok.1
      · exact (ok.2 a h).2.1
    · intro a ha b hb
      rcases List.mem_append.mp ha with ha | ha <;> rcases List.mem_append.mp hb with hb | hb
      · exact ih.2 a ha b hb
      · exact fun race => race.2.2.2.1 (((ih.1 a ha).trans edge).trans (ok.2 b hb).1)
      · exact fun race => race.2.2.2.2 (((ih.1 b hb).trans edge).trans (ok.2 a ha).1)
      · exact Interval.excludes single ok ha hb

/-- Every byte accessed must be covered, including writes that initialize
a message and reads that copy it out. A later reuse of an address belongs
to that same byte's history. -/
theorem race_free (m : Model) (spawned : List Placement) (trace : List Access)
    (single : SingleDomain (m.placements ++ spawned))
    (cover : ∀ a ∈ trace, ∃ last, History (m.placements ++ spawned) sync last
        (trace.filter fun b => b.byte == a.byte)) :
    ∀ a ∈ trace, ∀ b ∈ trace, ¬ Race sync a b := by
  intro a ha b hb race
  obtain ⟨_, h⟩ := cover a ha
  exact (h.safe single).2 a (by simp [ha]) b (by simp [hb, race.1]) race

/-! ## Controls -/

namespace Controls

-- A loan from the parent survives teardown of the borrower's sibling.
private def tower : Prog :=
  { lower := {}, instances := [(0, 0), (1, 1), (2, 1)], owns := [(0, 1), (0, 2)] }

private def c0 : Config := { born := [(0, 0), (2, 1), (1, 1)], used := [0, 2, 1] }
private def c1 : Config := { c0 with born := [(0, 0), (1, 1)] }

private theorem built : Exec tower c0 := by
  refine Exec.step (Exec.step (Exec.step .init
    (Trans.birth 1 1 (by decide) (by simp [Config.alive]) (by simp [tower])))
    (Trans.birth 2 1 (by decide) (by simp [Config.alive]) (by simp [tower])))
    (Trans.birth 0 0 (by decide) (by simp [Config.alive]) ?_)
  simp [tower, Config.alive]

private theorem release : Trans tower c0 c1 :=
  Trans.teardown 2 1 (by decide) (by simp [Config.owns, tower, c0])

example : Held tower c1 1 (current c0 0) :=
  .keep (.lend (.fresh built ⟨0, by decide⟩) (.inl (by decide)) ⟨1, by decide⟩)
    release ⟨1, by decide⟩

-- Rebirth at the same arranged index does not revive an old reference,
-- even when an owner or a sibling still exists.
private def c2 : Config := { c1 with born := (2, 1) :: c1.born, used := 2 :: c1.used }
private theorem rebirth : Trans tower c1 c2 :=
  Trans.birth 2 1 (by decide) (by simp [Config.alive, c1]) (by simp [tower])

example : Held tower c2 2 (current c2 2) :=
  .fresh ((built.step release).step rebirth) ⟨1, by decide⟩

example (holder : Instance) : ¬ Held tower c2 holder (current c0 2) := by
  have retired : Retired c1 (current c0 2) :=
    teardown_retires (l := 1) built (by decide)
  exact (retired.step rebirth).no_handle

-- Reuse the broadcast program from HaleCore.Semantics. A queued
-- message and a running frame survive the sender. The delivery may
-- use a receiver copy, but cannot retain a loan into the sender.
private def publisher := Frame.root 0 (some (0, 0))
private def queued : Config :=
  { born := [(1, 1)], used := [0, 1], running := [publisher], queue := [(publisher, ["p"])] }
private def delivered : Config :=
  { queued with running := .deliver publisher ["p"] 1 (some (1, 1)) :: queued.running }

example : Held demo2 delivered 1 (current queued 1) ∧
    publisher ∈ delivered.running ∧ ¬ Held demo2 delivered 1 (current queued 0) := by
  have run : Exec demo2 queued :=
    .step (.step (.step (.step .init
      (Trans.birth 1 1 (by decide) (by simp [Config.alive]) (by simp [demo2, demo])))
      (Trans.birth 0 0 (by decide) (by simp [Config.alive]) (by simp [demo2, demo])))
      (Trans.publish publisher ["p"] (by decide) (.inl ⟨⟨0, 0, none, false⟩, by decide, rfl, by decide⟩)))
      (Trans.teardown 0 0 (by decide) (by simp [Config.owns, demo2, demo]))
  refine ⟨delivery_copy (fr := publisher) (s := ["p"]) (f := 1) (l := 1) run (by decide)
    (.inl ⟨⟨1, 0, none, false⟩, by decide, rfl, by decide, 1, 1, rfl, by decide, by decide⟩),
    by decide, ?_⟩
  intro ref
  have dead : ¬ delivered.alive 0 := by simp [Config.alive, delivered, queued]
  exact dead (arena_lifetime ref).1

-- The two readers can read the published byte in either order.
private def sender : Access := ⟨⟨0, 1⟩, 1, 8, true⟩
private def remote : Access := ⟨⟨1, 1⟩, 2, 8, false⟩
private def nearby : Access := ⟨⟨0, 4⟩, 1, 8, false⟩
private def placed : Model := { placements := [⟨1, 1, 0⟩, ⟨2, 1, 1⟩] }
private def send : Interval := ⟨⟨0, 0⟩, ⟨0, 2⟩, some 1, [sender]⟩
private def read : Interval := ⟨⟨0, 3⟩, ⟨0, 5⟩, none, [remote, nearby]⟩

private def bus : Sync := fun a b =>
  (a = read.acquire ∧ b = remote.event) ∨ (a = remote.event ∧ b = read.release)

private theorem one : SingleDomain placed.placements := by
  intro p hp q hq
  simp [placed] at hp hq
  rcases hp with rfl | rfl <;> rcases hq with rfl | rfl <;> decide

private theorem writable : send.valid placed.placements bus := by
  refine ⟨.localOrder rfl (by decide), ?_⟩
  intro a ha
  obtain rfl : a = sender := by simpa [send] using ha
  exact ⟨.localOrder rfl (by decide), .localOrder rfl (by decide), ⟨1, by decide⟩, rfl⟩

private theorem readable : read.valid placed.placements bus := by
  refine ⟨.localOrder rfl (by decide), ?_⟩
  intro a ha
  simp [read] at ha
  rcases ha with rfl | rfl
  · exact ⟨.synchronize (.inl ⟨rfl, rfl⟩), .synchronize (.inr ⟨rfl, rfl⟩), ⟨1, by decide⟩, rfl⟩
  · exact ⟨.localOrder rfl (by decide), .localOrder rfl (by decide), ⟨1, by decide⟩, rfl⟩

example : ∀ a ∈ [sender, remote, nearby], ∀ b ∈ [sender, remote, nearby], ¬ Race bus a b := by
  refine race_free placed [] _ (by simpa using one) ?_
  intro a ha
  have same : a.byte = 8 := by
    simp at ha
    rcases ha with rfl | rfl | rfl <;> rfl
  rw [same, List.append_nil]
  exact ⟨_, History.handoff (.start writable) (.localOrder rfl (by decide)) readable⟩

-- A writer has no authority during the broadcast.
example : ¬ ({ read with accesses := [{ remote with writes := true }, nearby] } : Interval).valid
    placed.placements bus := by
  intro ok
  have bad : true = false := (ok.2 { remote with writes := true } (by simp)).2.2.2
  contradiction

-- A second domain for the same instance invalidates the placement premise.
example : ¬ SingleDomain (placed.placements ++ [⟨1, 1, 2⟩]) := by
  intro single
  have bad : (0 : Domain) = 2 :=
    single ⟨1, 1, 0⟩ (by decide) ⟨1, 1, 2⟩ (by decide) rfl
  contradiction

-- Without publication synchronization, even a single writer and a
-- single reader in different domains can race at the same address.
private theorem local_only {a b : Event} (h : Before (fun _ _ => False) a b) :
    a.domain = b.domain := by
  induction h with
  | localOrder eq _ => exact eq
  | synchronize h => contradiction
  | trans _ _ first second => exact first.trans second

example : Race (fun _ _ => False) sender remote :=
  ⟨rfl, by decide, .inl rfl, fun h => (by decide : sender.event.domain ≠ remote.event.domain) (local_only h),
    fun h => (by decide : remote.event.domain ≠ sender.event.domain) (local_only h)⟩

end Controls

end HaleCore.Ownership
