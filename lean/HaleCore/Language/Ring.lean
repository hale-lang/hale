import Language.Ownership

/-!
# The cross-thread ring (GH #2555)

`Language.Ownership` proves that a byte whose accesses form a `History`
is never raced on, and leaves the history as a premise. This supplies
it for one piece of the runtime: the cells of the bounded ring that
carries messages to a pool or a pinned thread.

The ring is the one in `lotus_arena.c` (`lotus_mpsc_ring`): any number
of producers, one consumer, and beside each cell a sequence number.
A producer reads a slot's sequence, and where it finds the slot free
for the position it aims at it takes that position with a
compare-and-swap on the producers' cursor, writes the cell and stores
the sequence to publish it. The consumer reads the sequence of the
slot at its own cursor, and where the cell is published it reads the
cell and stores the sequence to free the slot for the next lap.

The model is an interleaving of those steps. A step of a thread is an
event of its domain. What is assumed of the machine is one thing, and
it is the `sync` premise of the two reads below: a load of a sequence
number synchronizes with the store whose value it takes. That is what
a release store and an acquire load give. The cursors need only be
atomic. Assumed and not proved: that the compiled routines take these
steps and no others on a cell, that a cell is the bytes of one slot,
and that the ring has at least two slots, which the proof needs and
the runtime's floor of 64 supplies. The ring's creation and teardown
are not modelled, nor the bytes a cell points at. The spill queue
behind a full ring and main's queue are under a mutex and are not
modelled here either.
-/

namespace HaleCore.Ring
open HaleCore HaleCore.Ownership

/-- A function changed at one point. -/
def set {α : Type} (f : Nat → α) (i : Nat) (v : α) : Nat → α :=
  fun j => if j = i then v else f j

@[simp] theorem set_same {α : Type} (f : Nat → α) (i : Nat) (v : α) : set f i v i = v := by
  simp [set]

theorem set_other {α : Type} (f : Nat → α) {i j : Nat} (v : α) (h : j ≠ i) :
    set f i v j = f j := by
  simp [set, h]

/-- What a thread is doing with the ring. -/
inductive Local where
  | idle
  /-- A producer read the sequence of the slot for `pos` as `pos`. -/
  | looked (pos : Nat) (seen : Event)
  /-- It then won the cursor at `pos`. -/
  | claimed (pos : Nat) (seen : Event) (actor : Instance)
  /-- The consumer read the sequence of the slot for `pos` as `pos + 1`. -/
  | saw (pos : Nat) (seen : Event) (actor : Instance)
deriving DecidableEq

/-- Who holds a slot's cell. This is ghost state: no step reads it. -/
inductive Phase where
  | free
  | held (d : Domain)
  | full
  | taking
deriving DecidableEq

structure State where
  /-- The producers' cursor and the consumer's. -/
  enq : Nat
  deq : Nat
  /-- The sequence number beside each cell. -/
  seq : Nat → Nat
  /-- The event of the last store to each sequence number. -/
  stored : Nat → Option Event
  /-- The accesses to each cell: those of finished holds, in order,
      and those of the hold in progress. -/
  closed : Nat → List Access
  opened : Nat → List Access
  clock : Domain → Nat
  thread : Domain → Local
  /-- Ghost: the position each slot is at, and who holds its cell. -/
  lap : Nat → Nat
  phase : Nat → Phase

def start : State where
  enq := 0
  deq := 0
  seq := fun i => i
  stored := fun _ => none
  closed := fun _ => []
  opened := fun _ => []
  clock := fun _ => 0
  thread := fun _ => .idle
  lap := fun i => i
  phase := fun _ => .free

def now (s : State) (d : Domain) : Event := ⟨d, s.clock d⟩
def tick (s : State) (d : Domain) : Domain → Nat := set s.clock d (s.clock d + 1)

/-- One step of one thread. `cap` is the number of slots, `rows` the
    placements, `sync` the synchronization the machine provides and
    `cd` the consumer's domain. -/
inductive Step (cap : Nat) (rows : List Placement) (sync : Sync) (cd : Domain) :
    State → State → Prop
  /-- A producer loads a slot's sequence and finds the slot free for
      `pos`. The load synchronizes with the store it reads. -/
  | look {s : State} (d : Domain) (pos : Nat) :
      s.thread d = .idle → s.seq (pos % cap) = pos →
      (∀ e, s.stored (pos % cap) = some e → sync e (now s d)) →
      Step cap rows sync cd s
        { s with thread := set s.thread d (.looked pos (now s d)), clock := tick s d }
  /-- It gives up: its compare-and-swap failed, or it starts over. -/
  | lose {s : State} (d : Domain) (pos : Nat) (seen : Event) :
      s.thread d = .looked pos seen →
      Step cap rows sync cd s { s with thread := set s.thread d .idle }
  /-- Its compare-and-swap on the cursor wins `pos`. -/
  | claim {s : State} (d : Domain) (pos : Nat) (seen : Event) (a : Instance) :
      s.thread d = .looked pos seen → s.enq = pos → (∃ l, (⟨a, l, d⟩ : Placement) ∈ rows) →
      Step cap rows sync cd s
        { s with enq := pos + 1, thread := set s.thread d (.claimed pos seen a),
                 clock := tick s d, phase := set s.phase (pos % cap) (.held d) }
  /-- It writes the cell. -/
  | write {s : State} (d : Domain) (pos : Nat) (seen : Event) (a : Instance) :
      s.thread d = .claimed pos seen a →
      Step cap rows sync cd s
        { s with opened := set s.opened (pos % cap)
                   (s.opened (pos % cap) ++ [⟨now s d, a, pos % cap, true⟩]),
                 clock := tick s d }
  /-- It publishes the cell: a store of `pos + 1` to the sequence. -/
  | publish {s : State} (d : Domain) (pos : Nat) (seen : Event) (a : Instance) :
      s.thread d = .claimed pos seen a →
      Step cap rows sync cd s
        { s with seq := set s.seq (pos % cap) (pos + 1),
                 stored := set s.stored (pos % cap) (some (now s d)),
                 closed := set s.closed (pos % cap)
                   (s.closed (pos % cap) ++ s.opened (pos % cap)),
                 opened := set s.opened (pos % cap) [],
                 thread := set s.thread d .idle, clock := tick s d,
                 phase := set s.phase (pos % cap) .full }
  /-- The consumer loads the sequence of the slot at its cursor and
      finds the cell published. -/
  | take {s : State} (pos : Nat) (a : Instance) :
      s.thread cd = .idle → s.deq = pos → s.seq (pos % cap) = pos + 1 →
      (∃ l, (⟨a, l, cd⟩ : Placement) ∈ rows) →
      (∀ e, s.stored (pos % cap) = some e → sync e (now s cd)) →
      Step cap rows sync cd s
        { s with thread := set s.thread cd (.saw pos (now s cd) a), clock := tick s cd,
                 phase := set s.phase (pos % cap) .taking }
  /-- It reads the cell. -/
  | read {s : State} (pos : Nat) (seen : Event) (a : Instance) :
      s.thread cd = .saw pos seen a →
      Step cap rows sync cd s
        { s with opened := set s.opened (pos % cap)
                   (s.opened (pos % cap) ++ [⟨now s cd, a, pos % cap, false⟩]),
                 clock := tick s cd }
  /-- It frees the slot for the next lap and moves its cursor. -/
  | release {s : State} (pos : Nat) (seen : Event) (a : Instance) :
      s.thread cd = .saw pos seen a →
      Step cap rows sync cd s
        { s with deq := pos + 1,
                 seq := set s.seq (pos % cap) (pos + cap),
                 stored := set s.stored (pos % cap) (some (now s cd)),
                 closed := set s.closed (pos % cap)
                   (s.closed (pos % cap) ++ s.opened (pos % cap)),
                 opened := set s.opened (pos % cap) [],
                 thread := set s.thread cd .idle, clock := tick s cd,
                 lap := set s.lap (pos % cap) (pos + cap),
                 phase := set s.phase (pos % cap) .free }

inductive Reach (cap : Nat) (rows : List Placement) (sync : Sync) (cd : Domain) : State → Prop
  | init : Reach cap rows sync cd start
  | step {s t : State} : Reach cap rows sync cd s → Step cap rows sync cd s t →
      Reach cap rows sync cd t

/-! ## The invariant -/

/-- Two positions of one slot inside one window of `cap` positions are the same position. -/
theorem same_slot {cap a b lo : Nat} (h : a % cap = b % cap) (la : lo ≤ a) (ha : a < lo + cap)
    (lb : lo ≤ b) (hb : b < lo + cap) : a = b := by
  rcases Nat.le_total a b with le | le
  · have z : (b - a) % cap = 0 := Nat.sub_mod_eq_zero_of_mod_eq h.symm
    rw [Nat.mod_eq_of_lt (by omega)] at z
    omega
  · have z : (a - b) % cap = 0 := Nat.sub_mod_eq_zero_of_mod_eq h
    rw [Nat.mod_eq_of_lt (by omega)] at z
    omega

/-- The hold in progress on cell `i`, by actor `a` on domain `d` since
    the load `seen`: every access so far is its own, after `seen`. -/
structure Open (rows : List Placement) (sync : Sync) (s : State) (i : Nat) (d : Domain)
    (a : Instance) (seen : Event) : Prop where
  home : seen.domain = d
  past : seen.tick < s.clock d
  placed : ∃ l, (⟨a, l, d⟩ : Placement) ∈ rows
  link : ∀ e, s.stored i = some e → Before sync e seen
  each : ∀ x ∈ s.opened i, x.event.domain = d ∧ seen.tick < x.event.tick ∧
    x.event.tick < s.clock d ∧ x.actor = a ∧ Placed rows x

/-- The finished holds on cell `i` form a history that ends at the
    last store to the slot's sequence. -/
def Closed (rows : List Placement) (sync : Sync) (s : State) (i : Nat) : Prop :=
  match s.stored i with
  | none => s.closed i = []
  | some last => History rows sync last (s.closed i)

structure SlotOK (cap : Nat) (rows : List Placement) (sync : Sync) (cd : Domain) (s : State)
    (i : Nat) : Prop where
  res : s.lap i % cap = i
  lo : s.deq ≤ s.lap i
  hi : s.lap i < s.deq + cap
  closed : Closed rows sync s i
  free : s.phase i = .free → s.seq i = s.lap i ∧ s.enq ≤ s.lap i ∧ s.opened i = []
  held : ∀ d, s.phase i = .held d → s.seq i = s.lap i ∧ s.lap i < s.enq ∧
    ∃ seen a, s.thread d = .claimed (s.lap i) seen a ∧ Open rows sync s i d a seen
  full : s.phase i = .full → s.seq i = s.lap i + 1 ∧ s.lap i < s.enq ∧ s.opened i = []
  taking : s.phase i = .taking → s.seq i = s.lap i + 1 ∧ s.lap i < s.enq ∧ s.lap i = s.deq ∧
    ∃ seen a, s.thread cd = .saw (s.lap i) seen a ∧ Open rows sync s i cd a seen

structure ThreadOK (cap : Nat) (sync : Sync) (cd : Domain) (s : State) (d : Domain) : Prop where
  looked : ∀ pos seen, s.thread d = .looked pos seen →
    seen.domain = d ∧ seen.tick < s.clock d ∧ pos ≤ s.seq (pos % cap) ∧
    (s.phase (pos % cap) = .free → s.lap (pos % cap) = pos →
      ∀ e, s.stored (pos % cap) = some e → sync e seen)
  claimed : ∀ pos seen a, s.thread d = .claimed pos seen a →
    s.phase (pos % cap) = .held d ∧ s.lap (pos % cap) = pos
  saw : ∀ pos seen a, s.thread d = .saw pos seen a →
    d = cd ∧ s.phase (pos % cap) = .taking ∧ s.lap (pos % cap) = pos

structure Inv (cap : Nat) (rows : List Placement) (sync : Sync) (cd : Domain) (s : State) :
    Prop where
  order : s.deq ≤ s.enq
  room : s.enq ≤ s.deq + cap
  slot : ∀ i, i < cap → SlotOK cap rows sync cd s i
  thread : ∀ d, ThreadOK cap sync cd s d

theorem inv_start (cap : Nat) (rows : List Placement) (sync : Sync) (cd : Domain) :
    Inv cap rows sync cd start := by
  refine ⟨Nat.le_refl _, Nat.le_add_left _ _, ?_, ?_⟩
  · intro i hi
    refine ⟨Nat.mod_eq_of_lt hi, Nat.zero_le _, ?_, rfl, ?_, ?_, ?_, ?_⟩
    · show i < 0 + cap
      omega
    · intro _; exact ⟨rfl, Nat.zero_le _, rfl⟩
    · intro d h; cases h
    · intro h; cases h
    · intro h; cases h
  · intro d
    refine ⟨?_, ?_, ?_⟩ <;> intros <;> rename_i h <;> cases h

variable {cap : Nat} {rows : List Placement} {sync : Sync} {cd : Domain}

theorem Open.frame {s t : State} {i : Nat} {d : Domain} {a : Instance} {seen : Event}
    (o : Open rows sync s i d a seen) (hst : t.stored i = s.stored i)
    (hop : t.opened i = s.opened i) (clock : s.clock d ≤ t.clock d) :
    Open rows sync t i d a seen := by
  refine ⟨o.home, Nat.lt_of_lt_of_le o.past clock, o.placed, ?_, ?_⟩
  · intro e he
    rw [hst] at he
    exact o.link e he
  · intro x hx
    rw [hop] at hx
    obtain ⟨h1, h2, h3, h4, h5⟩ := o.each x hx
    exact ⟨h1, h2, Nat.lt_of_lt_of_le h3 clock, h4, h5⟩

/-- A slot that a step leaves alone. -/
theorem SlotOK.frame {s t : State} {j : Nat} (ok : SlotOK cap rows sync cd s j)
    (hlap : t.lap j = s.lap j) (hseq : t.seq j = s.seq j) (hst : t.stored j = s.stored j)
    (hcl : t.closed j = s.closed j) (hop : t.opened j = s.opened j)
    (hph : t.phase j = s.phase j)
    (lo : t.deq ≤ s.lap j) (hi : s.lap j < t.deq + cap)
    (enq : s.enq ≤ t.enq) (free : s.phase j = .free → t.enq ≤ s.lap j)
    (clock : ∀ d, s.clock d ≤ t.clock d)
    (held : ∀ d seen a, s.phase j = .held d → s.thread d = .claimed (s.lap j) seen a →
      t.thread d = .claimed (s.lap j) seen a)
    (taking : ∀ seen a, s.phase j = .taking → s.thread cd = .saw (s.lap j) seen a →
      t.thread cd = .saw (s.lap j) seen a ∧ t.deq = s.deq) :
    SlotOK cap rows sync cd t j := by
  refine ⟨by rw [hlap]; exact ok.res, by rw [hlap]; exact lo, by rw [hlap]; exact hi, ?_, ?_, ?_,
    ?_, ?_⟩
  · have c := ok.closed
    unfold Closed at c ⊢
    rw [hst, hcl]
    exact c
  · intro h
    rw [hph] at h
    obtain ⟨h1, _, h3⟩ := ok.free h
    exact ⟨by rw [hseq, hlap]; exact h1, by rw [hlap]; exact free h, by rw [hop]; exact h3⟩
  · intro d h
    rw [hph] at h
    obtain ⟨h1, h2, seen, a, h3, o⟩ := ok.held d h
    refine ⟨by rw [hseq, hlap]; exact h1, by rw [hlap]; exact Nat.lt_of_lt_of_le h2 enq, seen, a,
      by rw [hlap]; exact held d seen a h h3, o.frame hst hop (clock d)⟩
  · intro h
    rw [hph] at h
    obtain ⟨h1, h2, h3⟩ := ok.full h
    exact ⟨by rw [hseq, hlap]; exact h1, by rw [hlap]; exact Nat.lt_of_lt_of_le h2 enq,
      by rw [hop]; exact h3⟩
  · intro h
    rw [hph] at h
    obtain ⟨h1, h2, h3, seen, a, h4, o⟩ := ok.taking h
    obtain ⟨k1, k2⟩ := taking seen a h h4
    exact ⟨by rw [hseq, hlap]; exact h1, by rw [hlap]; exact Nat.lt_of_lt_of_le h2 enq,
      by rw [hlap, k2]; exact h3, seen, a, by rw [hlap]; exact k1, o.frame hst hop (clock cd)⟩

/-- A thread that a step leaves alone. The three side conditions say
    what the step may not have done to the slot the thread is at. -/
theorem ThreadOK.frame {s t : State} {d : Domain} (ok : ThreadOK cap sync cd s d)
    (same : t.thread d = s.thread d) (clock : s.clock d ≤ t.clock d)
    (seq : ∀ i, s.seq i ≤ t.seq i)
    (looked : ∀ pos seen, s.thread d = .looked pos seen → t.phase (pos % cap) = .free →
      t.lap (pos % cap) = pos →
      s.phase (pos % cap) = .free ∧ s.lap (pos % cap) = pos ∧
        t.stored (pos % cap) = s.stored (pos % cap))
    (claimed : ∀ pos seen a, s.thread d = .claimed pos seen a →
      t.phase (pos % cap) = s.phase (pos % cap) ∧ t.lap (pos % cap) = s.lap (pos % cap))
    (saw : ∀ pos seen a, s.thread d = .saw pos seen a →
      t.phase (pos % cap) = s.phase (pos % cap) ∧ t.lap (pos % cap) = s.lap (pos % cap)) :
    ThreadOK cap sync cd t d := by
  refine ⟨?_, ?_, ?_⟩
  · intro pos seen h
    rw [same] at h
    obtain ⟨h1, h2, h3, h4⟩ := ok.looked pos seen h
    refine ⟨h1, Nat.lt_of_lt_of_le h2 clock, Nat.le_trans h3 (seq _), ?_⟩
    intro hf hl e he
    obtain ⟨k1, k2, k3⟩ := looked pos seen h hf hl
    rw [k3] at he
    exact h4 k1 k2 e he
  · intro pos seen a h
    rw [same] at h
    obtain ⟨k1, k2⟩ := claimed pos seen a h
    obtain ⟨h1, h2⟩ := ok.claimed pos seen a h
    exact ⟨by rw [k1]; exact h1, by rw [k2]; exact h2⟩
  · intro pos seen a h
    rw [same] at h
    obtain ⟨k1, k2⟩ := saw pos seen a h
    obtain ⟨h1, h2, h3⟩ := ok.saw pos seen a h
    exact ⟨h1, by rw [k1]; exact h2, by rw [k2]; exact h3⟩

theorem tick_le (s : State) (d e : Domain) : s.clock e ≤ tick s d e := by
  unfold tick set
  split <;> rename_i h
  · subst h; omega
  · exact Nat.le_refl _

theorem tick_same (s : State) (d : Domain) : tick s d d = s.clock d + 1 := by simp [tick]

/-! ## Each step keeps the invariant -/

theorem inv_look {s : State} (inv : Inv cap rows sync cd s) (d : Domain) (pos : Nat)
    (idle : s.thread d = .idle) (free : s.seq (pos % cap) = pos)
    (reads : ∀ e, s.stored (pos % cap) = some e → sync e (now s d)) :
    Inv cap rows sync cd
      { s with thread := set s.thread d (.looked pos (now s d)), clock := tick s d } := by
  refine ⟨inv.order, inv.room, ?_, ?_⟩
  · intro j hj
    have ok := inv.slot j hj
    refine ok.frame rfl rfl rfl rfl rfl rfl ok.lo ok.hi (Nat.le_refl _) (fun h => (ok.free h).2.1)
      (tick_le s d) ?_ ?_
    · intro d' seen a _ h
      by_cases e : d' = d
      · subst e; rw [idle] at h; cases h
      · show set s.thread d _ d' = _
        rw [set_other _ _ e]; exact h
    · intro seen a _ h
      by_cases e : cd = d
      · subst e; rw [idle] at h; cases h
      · refine ⟨?_, rfl⟩
        show set s.thread d _ cd = _
        rw [set_other _ _ e]; exact h
  · intro d'
    by_cases e : d' = d
    · subst e
      refine ⟨?_, ?_, ?_⟩
      · intro pos' seen h
        have h : set s.thread d' (Local.looked pos (now s d')) d' = .looked pos' seen := h
        rw [set_same] at h
        cases h
        refine ⟨rfl, ?_, ?_, ?_⟩
        · show s.clock d' < tick s d' d'
          rw [tick_same]; omega
        · show pos ≤ s.seq (pos % cap)
          omega
        · intro _ _ ev hev
          exact reads ev hev
      · intro pos' seen a h
        have h : set s.thread d' (Local.looked pos (now s d')) d' = .claimed pos' seen a := h
        rw [set_same] at h
        cases h
      · intro pos' seen a h
        have h : set s.thread d' (Local.looked pos (now s d')) d' = .saw pos' seen a := h
        rw [set_same] at h
        cases h
    · refine (inv.thread d').frame ?_ (tick_le s d d') (fun _ => Nat.le_refl _) ?_ ?_ ?_
      · show set s.thread d _ d' = _
        rw [set_other _ _ e]
      · intro _ _ _ hf hl; exact ⟨hf, hl, rfl⟩
      · intro _ _ _ _; exact ⟨rfl, rfl⟩
      · intro _ _ _ _; exact ⟨rfl, rfl⟩

theorem inv_lose {s : State} (inv : Inv cap rows sync cd s) (d : Domain) (pos : Nat)
    (seen : Event) (at_ : s.thread d = .looked pos seen) :
    Inv cap rows sync cd { s with thread := set s.thread d .idle } := by
  refine ⟨inv.order, inv.room, ?_, ?_⟩
  · intro j hj
    have ok := inv.slot j hj
    refine ok.frame rfl rfl rfl rfl rfl rfl ok.lo ok.hi (Nat.le_refl _) (fun h => (ok.free h).2.1)
      (fun _ => Nat.le_refl _) ?_ ?_
    · intro d' seen' a _ h
      by_cases e : d' = d
      · subst e; rw [at_] at h; cases h
      · show set s.thread d _ d' = _
        rw [set_other _ _ e]; exact h
    · intro seen' a _ h
      by_cases e : cd = d
      · subst e; rw [at_] at h; cases h
      · refine ⟨?_, rfl⟩
        show set s.thread d _ cd = _
        rw [set_other _ _ e]; exact h
  · intro d'
    by_cases e : d' = d
    · subst e
      refine ⟨?_, ?_, ?_⟩ <;> intros <;> rename_i h <;>
        (have h' : set s.thread d' Local.idle d' = _ := h) <;> rw [set_same] at h' <;> cases h'
    · refine (inv.thread d').frame ?_ (Nat.le_refl _) (fun _ => Nat.le_refl _) ?_ ?_ ?_
      · show set s.thread d _ d' = _
        rw [set_other _ _ e]
      · intro _ _ _ hf hl; exact ⟨hf, hl, rfl⟩
      · intro _ _ _ _; exact ⟨rfl, rfl⟩
      · intro _ _ _ _; exact ⟨rfl, rfl⟩

/-- A producer that looked at a slot and then finds the cursor still at
    its position has the slot free at that position. This is where two
    slots are needed: with one, a published cell and a free slot carry
    the same sequence number. -/
theorem free_at_claim {s : State} (two : 2 ≤ cap) (inv : Inv cap rows sync cd s) {d : Domain}
    {pos : Nat} {seen : Event} (at_ : s.thread d = .looked pos seen) (cur : s.enq = pos) :
    s.phase (pos % cap) = .free ∧ s.lap (pos % cap) = pos := by
  have hi : pos % cap < cap := Nat.mod_lt _ (by omega)
  have ok := inv.slot _ hi
  obtain ⟨_, _, le, _⟩ := (inv.thread d).looked pos seen at_
  have order := inv.order
  have lo := ok.lo
  have up := ok.hi
  have res := ok.res
  cases ph : s.phase (pos % cap) with
  | free =>
    obtain ⟨_, h2, _⟩ := ok.free ph
    exact ⟨rfl, same_slot res (by omega) (by omega) (Nat.le_refl _) (by omega)⟩
  | held d' =>
    obtain ⟨h1, h2, _⟩ := ok.held d' ph
    omega
  | full =>
    obtain ⟨h1, h2, _⟩ := ok.full ph
    have e : pos = s.lap (pos % cap) + 1 := by omega
    have r : s.lap (pos % cap) % cap = (s.lap (pos % cap) + 1) % cap := by rw [res, ← e]
    have := same_slot (lo := s.lap (pos % cap)) r (Nat.le_refl _) (by omega) (by omega) (by omega)
    omega
  | taking =>
    obtain ⟨h1, h2, _⟩ := ok.taking ph
    have e : pos = s.lap (pos % cap) + 1 := by omega
    have r : s.lap (pos % cap) % cap = (s.lap (pos % cap) + 1) % cap := by rw [res, ← e]
    have := same_slot (lo := s.lap (pos % cap)) r (Nat.le_refl _) (by omega) (by omega) (by omega)
    omega

theorem inv_claim {s : State} (two : 2 ≤ cap) (inv : Inv cap rows sync cd s) (d : Domain)
    (pos : Nat) (seen : Event) (a : Instance) (at_ : s.thread d = .looked pos seen)
    (cur : s.enq = pos) (placed : ∃ l, (⟨a, l, d⟩ : Placement) ∈ rows) :
    Inv cap rows sync cd
      { s with enq := pos + 1, thread := set s.thread d (.claimed pos seen a),
               clock := tick s d, phase := set s.phase (pos % cap) (.held d) } := by
  have hi : pos % cap < cap := Nat.mod_lt _ (by omega)
  have oki := inv.slot _ hi
  obtain ⟨hfree, hlap⟩ := free_at_claim two inv at_ cur
  obtain ⟨home, past, _, linkc⟩ := (inv.thread d).looked pos seen at_
  obtain ⟨fseq, fenq, fop⟩ := oki.free hfree
  have order := inv.order
  have up := oki.hi
  refine ⟨?_, ?_, ?_, ?_⟩
  · show s.deq ≤ pos + 1
    omega
  · show pos + 1 ≤ s.deq + cap
    omega
  · intro j hj
    have ok := inv.slot j hj
    by_cases e : j = pos % cap
    · subst e
      refine ⟨oki.res, oki.lo, oki.hi, oki.closed, ?_, ?_, ?_, ?_⟩
      · intro h
        have h : set s.phase (pos % cap) (Phase.held d) (pos % cap) = .free := h
        rw [set_same] at h; cases h
      · intro d' h
        have h : set s.phase (pos % cap) (Phase.held d) (pos % cap) = .held d' := h
        rw [set_same] at h
        cases h
        refine ⟨fseq, ?_, seen, a, ?_, ?_⟩
        · show s.lap (pos % cap) < pos + 1
          omega
        · show set s.thread d (Local.claimed pos seen a) d = _
          rw [set_same, hlap]
        · refine ⟨home, ?_, placed, ?_, ?_⟩
          · show seen.tick < tick s d d
            rw [tick_same]; omega
          · intro ev hev
            exact .synchronize (linkc hfree hlap ev hev)
          · intro x hx
            have hx : x ∈ s.opened (pos % cap) := hx
            rw [fop] at hx; cases hx
      · intro h
        have h : set s.phase (pos % cap) (Phase.held d) (pos % cap) = .full := h
        rw [set_same] at h; cases h
      · intro h
        have h : set s.phase (pos % cap) (Phase.held d) (pos % cap) = .taking := h
        rw [set_same] at h; cases h
    · refine ok.frame rfl rfl rfl rfl rfl ?_ ok.lo ok.hi ?_ ?_ (tick_le s d) ?_ ?_
      · show set s.phase (pos % cap) _ j = _
        rw [set_other _ _ e]
      · show s.enq ≤ pos + 1
        omega
      · intro h
        show pos + 1 ≤ s.lap j
        obtain ⟨_, h2, _⟩ := ok.free h
        have ne : s.lap j ≠ pos := by
          intro eq
          apply e
          rw [← ok.res, eq]
        omega
      · intro d' seen' a' _ h
        by_cases e' : d' = d
        · subst e'; rw [at_] at h; cases h
        · show set s.thread d _ d' = _
          rw [set_other _ _ e']; exact h
      · intro seen' a' _ h
        by_cases e' : cd = d
        · subst e'; rw [at_] at h; cases h
        · refine ⟨?_, rfl⟩
          show set s.thread d _ cd = _
          rw [set_other _ _ e']; exact h
  · intro d'
    by_cases e : d' = d
    · subst e
      refine ⟨?_, ?_, ?_⟩
      · intro pos' seen' h
        have h : set s.thread d' (Local.claimed pos seen a) d' = .looked pos' seen' := h
        rw [set_same] at h; cases h
      · intro pos' seen' a' h
        have h : set s.thread d' (Local.claimed pos seen a) d' = .claimed pos' seen' a' := h
        rw [set_same] at h
        cases h
        refine ⟨?_, hlap⟩
        show set s.phase (pos % cap) (Phase.held d') (pos % cap) = _
        rw [set_same]
      · intro pos' seen' a' h
        have h : set s.thread d' (Local.claimed pos seen a) d' = .saw pos' seen' a' := h
        rw [set_same] at h; cases h
    · refine (inv.thread d').frame ?_ (tick_le s d d') (fun _ => Nat.le_refl _) ?_ ?_ ?_
      · show set s.thread d _ d' = _
        rw [set_other _ _ e]
      · intro pos' seen' _ hf hl
        have hf : set s.phase (pos % cap) (Phase.held d) (pos' % cap) = .free := hf
        by_cases k : pos' % cap = pos % cap
        · rw [k, set_same] at hf; cases hf
        · rw [set_other _ _ k] at hf
          exact ⟨hf, hl, rfl⟩
      · intro pos' seen' a' h
        refine ⟨?_, rfl⟩
        show set s.phase (pos % cap) (Phase.held d) (pos' % cap) = _
        by_cases k : pos' % cap = pos % cap
        · have := ((inv.thread d').claimed pos' seen' a' h).1
          rw [k, hfree] at this; cases this
        · rw [set_other _ _ k]
      · intro pos' seen' a' h
        refine ⟨?_, rfl⟩
        show set s.phase (pos % cap) (Phase.held d) (pos' % cap) = _
        by_cases k : pos' % cap = pos % cap
        · have := ((inv.thread d').saw pos' seen' a' h).2.1
          rw [k, hfree] at this; cases this
        · rw [set_other _ _ k]

/-- Ending a hold: its accesses become one more interval of the cell's history. -/
theorem close {s : State} {i : Nat} {d : Domain} {a : Instance} {seen : Event}
    (o : Open rows sync s i d a seen) (c : Closed rows sync s i) :
    History rows sync (now s d) (s.closed i ++ s.opened i) := by
  have valid : Interval.valid ⟨seen, now s d, some a, s.opened i⟩ rows sync := by
    refine ⟨.localOrder o.home o.past, ?_⟩
    intro x hx
    obtain ⟨h1, h2, h3, h4, h5⟩ := o.each x hx
    exact ⟨.localOrder (o.home.trans h1.symm) h2, .localOrder h1 h3, h5, h4⟩
  unfold Closed at c
  cases st : s.stored i with
  | none =>
    rw [st] at c
    rw [c, List.nil_append]
    exact History.start valid
  | some last =>
    rw [st] at c
    exact History.handoff c (o.link last st) valid

/-- The hold a claimed producer has on its slot. -/
theorem hold_of_claimed {s : State} (inv : Inv cap rows sync cd s) (pos_cap : 0 < cap)
    {d : Domain} {pos : Nat} {seen : Event} {a : Instance}
    (at_ : s.thread d = .claimed pos seen a) :
    s.phase (pos % cap) = .held d ∧ s.lap (pos % cap) = pos ∧ s.seq (pos % cap) = pos ∧
      pos < s.enq ∧ Open rows sync s (pos % cap) d a seen := by
  obtain ⟨ph, lap⟩ := (inv.thread d).claimed pos seen a at_
  obtain ⟨h1, h2, seen', a', h3, o⟩ := (inv.slot _ (Nat.mod_lt _ pos_cap)).held d ph
  rw [lap, at_] at h3
  cases h3
  exact ⟨ph, lap, by rw [h1, lap], by rw [← lap]; exact h2, o⟩

/-- The hold the consumer has on the slot at its cursor. -/
theorem hold_of_saw {s : State} (inv : Inv cap rows sync cd s) (pos_cap : 0 < cap)
    {pos : Nat} {seen : Event} {a : Instance} (at_ : s.thread cd = .saw pos seen a) :
    s.phase (pos % cap) = .taking ∧ s.lap (pos % cap) = pos ∧ s.seq (pos % cap) = pos + 1 ∧
      pos < s.enq ∧ s.deq = pos ∧ Open rows sync s (pos % cap) cd a seen := by
  obtain ⟨_, ph, lap⟩ := (inv.thread cd).saw pos seen a at_
  obtain ⟨h1, h2, h3, seen', a', h4, o⟩ := (inv.slot _ (Nat.mod_lt _ pos_cap)).taking ph
  rw [lap, at_] at h4
  cases h4
  exact ⟨ph, lap, by rw [h1, lap], by rw [← lap]; exact h2, by rw [← h3, lap], o⟩

/-- One more access by the holder stays inside its hold. -/
theorem Open.touch {s : State} {i : Nat} {d : Domain} {a : Instance} {seen : Event}
    (o : Open rows sync s i d a seen) (w : Bool) :
    Open rows sync
      { s with opened := set s.opened i (s.opened i ++ [⟨now s d, a, i, w⟩]), clock := tick s d }
      i d a seen := by
  have past := o.past
  refine ⟨o.home, ?_, o.placed, o.link, ?_⟩
  · show seen.tick < tick s d d
    rw [tick_same]; omega
  · intro x hx
    have hx : x ∈ set s.opened i (s.opened i ++ [⟨now s d, a, i, w⟩]) i := hx
    rw [set_same] at hx
    show _ ∧ _ ∧ x.event.tick < tick s d d ∧ _ ∧ _
    rw [tick_same]
    rcases List.mem_append.mp hx with old | new
    · obtain ⟨h1, h2, h3, h4, h5⟩ := o.each x old
      exact ⟨h1, h2, by omega, h4, h5⟩
    · have e : x = ⟨now s d, a, i, w⟩ := by simpa using new
      subst e
      exact ⟨rfl, past, Nat.lt_succ_self _, rfl, o.placed⟩

/-- An access to cell `i` by the thread that holds it. -/
theorem inv_touch {s : State} (inv : Inv cap rows sync cd s) {i : Nat} (hi : i < cap)
    (d : Domain) (a : Instance) (seen : Event) (w : Bool)
    (hold : (s.phase i = .held d ∧ s.thread d = .claimed (s.lap i) seen a) ∨
      (s.phase i = .taking ∧ d = cd ∧ s.thread cd = .saw (s.lap i) seen a)) :
    Inv cap rows sync cd
      { s with opened := set s.opened i (s.opened i ++ [⟨now s d, a, i, w⟩]),
               clock := tick s d } := by
  have oki := inv.slot i hi
  refine ⟨inv.order, inv.room, ?_, ?_⟩
  · intro j hj
    have ok := inv.slot j hj
    by_cases e : j = i
    · subst e
      refine ⟨ok.res, ok.lo, ok.hi, ok.closed, ?_, ?_, ?_, ?_⟩
      · intro h
        have h : s.phase j = .free := h
        rcases hold with ⟨p, _⟩ | ⟨p, _⟩ <;> rw [p] at h <;> cases h
      · intro d' h
        have h : s.phase j = .held d' := h
        obtain ⟨h1, h2, seen', a', h3, o⟩ := ok.held d' h
        rcases hold with ⟨p, thr⟩ | ⟨p, _⟩
        · rw [p] at h
          cases h
          rw [thr] at h3
          cases h3
          exact ⟨h1, h2, seen, a, thr, o.touch w⟩
        · rw [p] at h; cases h
      · intro h
        have h : s.phase j = .full := h
        rcases hold with ⟨p, _⟩ | ⟨p, _⟩ <;> rw [p] at h <;> cases h
      · intro h
        have h : s.phase j = .taking := h
        obtain ⟨h1, h2, h3, seen', a', h4, o⟩ := ok.taking h
        rcases hold with ⟨p, _⟩ | ⟨_, dcd, thr⟩
        · rw [p] at h; cases h
        · subst dcd
          rw [thr] at h4
          cases h4
          exact ⟨h1, h2, h3, seen, a, thr, o.touch w⟩
    · refine ok.frame rfl rfl rfl rfl ?_ rfl ok.lo ok.hi (Nat.le_refl _)
        (fun h => (ok.free h).2.1) (tick_le s d) (fun _ _ _ _ h => h) (fun _ _ _ h => ⟨h, rfl⟩)
      show set s.opened i _ j = _
      rw [set_other _ _ e]
  · intro d'
    exact (inv.thread d').frame rfl (tick_le s d d') (fun _ => Nat.le_refl _)
      (fun _ _ _ hf hl => ⟨hf, hl, rfl⟩) (fun _ _ _ _ => ⟨rfl, rfl⟩) (fun _ _ _ _ => ⟨rfl, rfl⟩)

theorem inv_write {s : State} (inv : Inv cap rows sync cd s) (pos_cap : 0 < cap) (d : Domain)
    (pos : Nat) (seen : Event) (a : Instance) (at_ : s.thread d = .claimed pos seen a) :
    Inv cap rows sync cd
      { s with opened := set s.opened (pos % cap)
                 (s.opened (pos % cap) ++ [⟨now s d, a, pos % cap, true⟩]),
               clock := tick s d } := by
  obtain ⟨ph, lap, _⟩ := hold_of_claimed inv pos_cap at_
  exact inv_touch inv (Nat.mod_lt _ pos_cap) d a seen true (.inl ⟨ph, by rw [lap]; exact at_⟩)

theorem inv_read {s : State} (inv : Inv cap rows sync cd s) (pos_cap : 0 < cap) (pos : Nat)
    (seen : Event) (a : Instance) (at_ : s.thread cd = .saw pos seen a) :
    Inv cap rows sync cd
      { s with opened := set s.opened (pos % cap)
                 (s.opened (pos % cap) ++ [⟨now s cd, a, pos % cap, false⟩]),
               clock := tick s cd } := by
  obtain ⟨ph, lap, _⟩ := hold_of_saw inv pos_cap at_
  exact inv_touch inv (Nat.mod_lt _ pos_cap) cd a seen false
    (.inr ⟨ph, rfl, by rw [lap]; exact at_⟩)

theorem inv_publish {s : State} (inv : Inv cap rows sync cd s) (pos_cap : 0 < cap) (d : Domain)
    (pos : Nat) (seen : Event) (a : Instance) (at_ : s.thread d = .claimed pos seen a) :
    Inv cap rows sync cd
      { s with seq := set s.seq (pos % cap) (pos + 1),
               stored := set s.stored (pos % cap) (some (now s d)),
               closed := set s.closed (pos % cap)
                 (s.closed (pos % cap) ++ s.opened (pos % cap)),
               opened := set s.opened (pos % cap) [],
               thread := set s.thread d .idle, clock := tick s d,
               phase := set s.phase (pos % cap) .full } := by
  have hi : pos % cap < cap := Nat.mod_lt _ pos_cap
  have oki := inv.slot _ hi
  obtain ⟨ph, lap, seq, below, o⟩ := hold_of_claimed inv pos_cap at_
  have hist := close o oki.closed
  refine ⟨inv.order, inv.room, ?_, ?_⟩
  · intro j hj
    have ok := inv.slot j hj
    by_cases e : j = pos % cap
    · subst e
      refine ⟨oki.res, oki.lo, oki.hi, ?_, ?_, ?_, ?_, ?_⟩
      · show Closed rows sync _ (pos % cap)
        unfold Closed
        show match set s.stored (pos % cap) (some (now s d)) (pos % cap) with
          | none => set s.closed (pos % cap) _ (pos % cap) = []
          | some last => History rows sync last (set s.closed (pos % cap) _ (pos % cap))
        rw [set_same, set_same]
        exact hist
      · intro h
        have h : set s.phase (pos % cap) Phase.full (pos % cap) = .free := h
        rw [set_same] at h; cases h
      · intro d' h
        have h : set s.phase (pos % cap) Phase.full (pos % cap) = .held d' := h
        rw [set_same] at h; cases h
      · intro _
        refine ⟨?_, ?_, ?_⟩
        · show set s.seq (pos % cap) (pos + 1) (pos % cap) = s.lap (pos % cap) + 1
          rw [set_same, lap]
        · show s.lap (pos % cap) < s.enq
          rw [lap]; exact below
        · show set s.opened (pos % cap) [] (pos % cap) = []
          rw [set_same]
      · intro h
        have h : set s.phase (pos % cap) Phase.full (pos % cap) = .taking := h
        rw [set_same] at h; cases h
    · refine ok.frame rfl ?_ ?_ ?_ ?_ ?_ ok.lo ok.hi (Nat.le_refl _) (fun h => (ok.free h).2.1)
        (tick_le s d) ?_ ?_
      · show set s.seq (pos % cap) _ j = _
        rw [set_other _ _ e]
      · show set s.stored (pos % cap) _ j = _
        rw [set_other _ _ e]
      · show set s.closed (pos % cap) _ j = _
        rw [set_other _ _ e]
      · show set s.opened (pos % cap) _ j = _
        rw [set_other _ _ e]
      · show set s.phase (pos % cap) _ j = _
        rw [set_other _ _ e]
      · intro d' seen' a' hph h
        by_cases e' : d' = d
        · subst e'
          rw [at_] at h
          cases h
          exact absurd (ok.res.symm) e
        · show set s.thread d _ d' = _
          rw [set_other _ _ e']; exact h
      · intro seen' a' _ h
        by_cases e' : cd = d
        · subst e'; rw [at_] at h; cases h
        · refine ⟨?_, rfl⟩
          show set s.thread d _ cd = _
          rw [set_other _ _ e']; exact h
  · intro d'
    by_cases e : d' = d
    · subst e
      refine ⟨?_, ?_, ?_⟩ <;> intros <;> rename_i h <;>
        (have h' : set s.thread d' Local.idle d' = _ := h) <;> rw [set_same] at h' <;> cases h'
    · refine (inv.thread d').frame ?_ (tick_le s d d') ?_ ?_ ?_ ?_
      · show set s.thread d _ d' = _
        rw [set_other _ _ e]
      · intro k
        show s.seq k ≤ set s.seq (pos % cap) (pos + 1) k
        by_cases ek : k = pos % cap
        · subst ek; rw [set_same, seq]; omega
        · rw [set_other _ _ ek]; exact Nat.le_refl _
      · intro pos' seen' _ hf hl
        have hf : set s.phase (pos % cap) Phase.full (pos' % cap) = .free := hf
        by_cases k : pos' % cap = pos % cap
        · rw [k, set_same] at hf; cases hf
        · rw [set_other _ _ k] at hf
          refine ⟨hf, hl, ?_⟩
          show set s.stored (pos % cap) _ (pos' % cap) = _
          rw [set_other _ _ k]
      · intro pos' seen' a' h
        refine ⟨?_, rfl⟩
        show set s.phase (pos % cap) Phase.full (pos' % cap) = _
        by_cases k : pos' % cap = pos % cap
        · have := ((inv.thread d').claimed pos' seen' a' h).1
          rw [k, ph] at this
          cases this
          exact absurd rfl e
        · rw [set_other _ _ k]
      · intro pos' seen' a' h
        refine ⟨?_, rfl⟩
        show set s.phase (pos % cap) Phase.full (pos' % cap) = _
        by_cases k : pos' % cap = pos % cap
        · have := ((inv.thread d').saw pos' seen' a' h).2.1
          rw [k, ph] at this; cases this
        · rw [set_other _ _ k]

/-- A consumer that finds the sequence at its cursor one past the
    cursor has a published cell there, and no one holds it. -/
theorem full_at_take {s : State} (inv : Inv cap rows sync cd s) (pos_cap : 0 < cap) {pos : Nat}
    (idle : s.thread cd = .idle) (cur : s.deq = pos) (pub : s.seq (pos % cap) = pos + 1) :
    s.phase (pos % cap) = .full ∧ s.lap (pos % cap) = pos := by
  have ok := inv.slot _ (Nat.mod_lt pos pos_cap)
  have lo := ok.lo
  have up := ok.hi
  have lap : s.lap (pos % cap) = pos :=
    same_slot ok.res lo up (by omega) (by omega)
  refine ⟨?_, lap⟩
  cases ph : s.phase (pos % cap) with
  | free =>
    obtain ⟨h1, _⟩ := ok.free ph
    omega
  | held d' =>
    obtain ⟨h1, _⟩ := ok.held d' ph
    omega
  | full => rfl
  | taking =>
    obtain ⟨_, _, _, seen, a, h, _⟩ := ok.taking ph
    rw [idle] at h; cases h

theorem inv_take {s : State} (inv : Inv cap rows sync cd s) (pos_cap : 0 < cap) (pos : Nat)
    (a : Instance) (idle : s.thread cd = .idle) (cur : s.deq = pos)
    (pub : s.seq (pos % cap) = pos + 1) (placed : ∃ l, (⟨a, l, cd⟩ : Placement) ∈ rows)
    (reads : ∀ e, s.stored (pos % cap) = some e → sync e (now s cd)) :
    Inv cap rows sync cd
      { s with thread := set s.thread cd (.saw pos (now s cd) a), clock := tick s cd,
               phase := set s.phase (pos % cap) .taking } := by
  have hi : pos % cap < cap := Nat.mod_lt _ pos_cap
  have oki := inv.slot _ hi
  obtain ⟨ph, lap⟩ := full_at_take inv pos_cap idle cur pub
  obtain ⟨_, below, empty⟩ := oki.full ph
  refine ⟨inv.order, inv.room, ?_, ?_⟩
  · intro j hj
    have ok := inv.slot j hj
    by_cases e : j = pos % cap
    · subst e
      refine ⟨oki.res, oki.lo, oki.hi, oki.closed, ?_, ?_, ?_, ?_⟩
      · intro h
        have h : set s.phase (pos % cap) Phase.taking (pos % cap) = .free := h
        rw [set_same] at h; cases h
      · intro d' h
        have h : set s.phase (pos % cap) Phase.taking (pos % cap) = .held d' := h
        rw [set_same] at h; cases h
      · intro h
        have h : set s.phase (pos % cap) Phase.taking (pos % cap) = .full := h
        rw [set_same] at h; cases h
      · intro _
        refine ⟨?_, below, ?_, now s cd, a, ?_, ?_⟩
        · show s.seq (pos % cap) = s.lap (pos % cap) + 1
          rw [pub, lap]
        · show s.lap (pos % cap) = s.deq
          rw [lap, cur]
        · show set s.thread cd (Local.saw pos (now s cd) a) cd = _
          rw [set_same, lap]
        · refine ⟨rfl, ?_, placed, ?_, ?_⟩
          · show s.clock cd < tick s cd cd
            rw [tick_same]; omega
          · intro ev hev
            exact .synchronize (reads ev hev)
          · intro x hx
            have hx : x ∈ s.opened (pos % cap) := hx
            rw [empty] at hx; cases hx
    · refine ok.frame rfl rfl rfl rfl rfl ?_ ok.lo ok.hi (Nat.le_refl _)
        (fun h => (ok.free h).2.1) (tick_le s cd) ?_ ?_
      · show set s.phase (pos % cap) _ j = _
        rw [set_other _ _ e]
      · intro d' seen' a' _ h
        by_cases e' : d' = cd
        · subst e'; rw [idle] at h; cases h
        · show set s.thread cd _ d' = _
          rw [set_other _ _ e']; exact h
      · intro seen' a' _ h
        rw [idle] at h; cases h
  · intro d'
    by_cases e : d' = cd
    · subst e
      refine ⟨?_, ?_, ?_⟩
      · intro pos' seen' h
        have h : set s.thread d' (Local.saw pos (now s d') a) d' = .looked pos' seen' := h
        rw [set_same] at h; cases h
      · intro pos' seen' a' h
        have h : set s.thread d' (Local.saw pos (now s d') a) d' = .claimed pos' seen' a' := h
        rw [set_same] at h; cases h
      · intro pos' seen' a' h
        have h : set s.thread d' (Local.saw pos (now s d') a) d' = .saw pos' seen' a' := h
        rw [set_same] at h
        cases h
        refine ⟨rfl, ?_, lap⟩
        show set s.phase (pos % cap) Phase.taking (pos % cap) = _
        rw [set_same]
    · refine (inv.thread d').frame ?_ (tick_le s cd d') (fun _ => Nat.le_refl _) ?_ ?_ ?_
      · show set s.thread cd _ d' = _
        rw [set_other _ _ e]
      · intro pos' seen' _ hf hl
        have hf : set s.phase (pos % cap) Phase.taking (pos' % cap) = .free := hf
        by_cases k : pos' % cap = pos % cap
        · rw [k, set_same] at hf; cases hf
        · rw [set_other _ _ k] at hf
          exact ⟨hf, hl, rfl⟩
      · intro pos' seen' a' h
        refine ⟨?_, rfl⟩
        show set s.phase (pos % cap) Phase.taking (pos' % cap) = _
        by_cases k : pos' % cap = pos % cap
        · have := ((inv.thread d').claimed pos' seen' a' h).1
          rw [k, ph] at this; cases this
        · rw [set_other _ _ k]
      · intro pos' seen' a' h
        exact absurd ((inv.thread d').saw pos' seen' a' h).1 e

theorem inv_release {s : State} (two : 2 ≤ cap) (inv : Inv cap rows sync cd s) (pos : Nat)
    (seen : Event) (a : Instance) (at_ : s.thread cd = .saw pos seen a) :
    Inv cap rows sync cd
      { s with deq := pos + 1,
               seq := set s.seq (pos % cap) (pos + cap),
               stored := set s.stored (pos % cap) (some (now s cd)),
               closed := set s.closed (pos % cap)
                 (s.closed (pos % cap) ++ s.opened (pos % cap)),
               opened := set s.opened (pos % cap) [],
               thread := set s.thread cd .idle, clock := tick s cd,
               lap := set s.lap (pos % cap) (pos + cap),
               phase := set s.phase (pos % cap) .free } := by
  have pos_cap : 0 < cap := by omega
  have hi : pos % cap < cap := Nat.mod_lt _ pos_cap
  have oki := inv.slot _ hi
  obtain ⟨ph, lap, seq, below, cur, o⟩ := hold_of_saw inv pos_cap at_
  have hist := close o oki.closed
  have room := inv.room
  refine ⟨?_, ?_, ?_, ?_⟩
  · show pos + 1 ≤ s.enq
    omega
  · show s.enq ≤ pos + 1 + cap
    omega
  · intro j hj
    have ok := inv.slot j hj
    by_cases e : j = pos % cap
    · subst e
      refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
      · show set s.lap (pos % cap) (pos + cap) (pos % cap) % cap = pos % cap
        rw [set_same, Nat.add_mod_right]
      · show pos + 1 ≤ set s.lap (pos % cap) (pos + cap) (pos % cap)
        rw [set_same]; omega
      · show set s.lap (pos % cap) (pos + cap) (pos % cap) < pos + 1 + cap
        rw [set_same]; omega
      · show Closed rows sync _ (pos % cap)
        unfold Closed
        show match set s.stored (pos % cap) (some (now s cd)) (pos % cap) with
          | none => set s.closed (pos % cap) _ (pos % cap) = []
          | some last => History rows sync last (set s.closed (pos % cap) _ (pos % cap))
        rw [set_same, set_same]
        exact hist
      · intro _
        refine ⟨?_, ?_, ?_⟩
        · show set s.seq (pos % cap) (pos + cap) (pos % cap) =
            set s.lap (pos % cap) (pos + cap) (pos % cap)
          rw [set_same, set_same]
        · show s.enq ≤ set s.lap (pos % cap) (pos + cap) (pos % cap)
          rw [set_same]; omega
        · show set s.opened (pos % cap) [] (pos % cap) = []
          rw [set_same]
      · intro d' h
        have h : set s.phase (pos % cap) Phase.free (pos % cap) = .held d' := h
        rw [set_same] at h; cases h
      · intro h
        have h : set s.phase (pos % cap) Phase.free (pos % cap) = .full := h
        rw [set_same] at h; cases h
      · intro h
        have h : set s.phase (pos % cap) Phase.free (pos % cap) = .taking := h
        rw [set_same] at h; cases h
    · have ne : s.lap j ≠ pos := by
        intro eq
        apply e
        rw [← ok.res, eq]
      have lo := ok.lo
      have up := ok.hi
      refine ok.frame ?_ ?_ ?_ ?_ ?_ ?_ ?_ ?_ (Nat.le_refl _) (fun h => (ok.free h).2.1)
        (tick_le s cd) ?_ ?_
      · show set s.lap (pos % cap) _ j = _
        rw [set_other _ _ e]
      · show set s.seq (pos % cap) _ j = _
        rw [set_other _ _ e]
      · show set s.stored (pos % cap) _ j = _
        rw [set_other _ _ e]
      · show set s.closed (pos % cap) _ j = _
        rw [set_other _ _ e]
      · show set s.opened (pos % cap) _ j = _
        rw [set_other _ _ e]
      · show set s.phase (pos % cap) _ j = _
        rw [set_other _ _ e]
      · show pos + 1 ≤ s.lap j
        omega
      · show s.lap j < pos + 1 + cap
        omega
      · intro d' seen' a' _ h
        by_cases e' : d' = cd
        · subst e'; rw [at_] at h; cases h
        · show set s.thread cd _ d' = _
          rw [set_other _ _ e']; exact h
      · intro seen' a' hph _
        obtain ⟨_, _, h3, _⟩ := ok.taking hph
        omega
  · intro d'
    by_cases e : d' = cd
    · subst e
      refine ⟨?_, ?_, ?_⟩ <;> intros <;> rename_i h <;>
        (have h' : set s.thread d' Local.idle d' = _ := h) <;> rw [set_same] at h' <;> cases h'
    · refine (inv.thread d').frame ?_ (tick_le s cd d') ?_ ?_ ?_ ?_
      · show set s.thread cd _ d' = _
        rw [set_other _ _ e]
      · intro k
        show s.seq k ≤ set s.seq (pos % cap) (pos + cap) k
        by_cases ek : k = pos % cap
        · subst ek; rw [set_same, seq]; omega
        · rw [set_other _ _ ek]; exact Nat.le_refl _
      · intro pos' seen' h hf hl
        by_cases k : pos' % cap = pos % cap
        · have hl : set s.lap (pos % cap) (pos + cap) (pos' % cap) = pos' := hl
          rw [k, set_same] at hl
          obtain ⟨_, _, le, _⟩ := (inv.thread d').looked pos' seen' h
          rw [k, seq] at le
          omega
        · have hf : set s.phase (pos % cap) Phase.free (pos' % cap) = .free := hf
          have hl : set s.lap (pos % cap) (pos + cap) (pos' % cap) = pos' := hl
          rw [set_other _ _ k] at hf hl
          refine ⟨hf, hl, ?_⟩
          show set s.stored (pos % cap) _ (pos' % cap) = _
          rw [set_other _ _ k]
      · intro pos' seen' a' h
        by_cases k : pos' % cap = pos % cap
        · have := ((inv.thread d').claimed pos' seen' a' h).1
          rw [k, ph] at this; cases this
        · refine ⟨?_, ?_⟩
          · show set s.phase (pos % cap) Phase.free (pos' % cap) = _
            rw [set_other _ _ k]
          · show set s.lap (pos % cap) (pos + cap) (pos' % cap) = _
            rw [set_other _ _ k]
      · intro pos' seen' a' h
        exact absurd ((inv.thread d').saw pos' seen' a' h).1 e

theorem Inv.step (two : 2 ≤ cap) {s t : State} (inv : Inv cap rows sync cd s)
    (st : Step cap rows sync cd s t) : Inv cap rows sync cd t := by
  have pos_cap : 0 < cap := by omega
  cases st with
  | look d pos idle free reads => exact inv_look inv d pos idle free reads
  | lose d pos seen at_ => exact inv_lose inv d pos seen at_
  | claim d pos seen a at_ cur placed => exact inv_claim two inv d pos seen a at_ cur placed
  | write d pos seen a at_ => exact inv_write inv pos_cap d pos seen a at_
  | publish d pos seen a at_ => exact inv_publish inv pos_cap d pos seen a at_
  | take pos a idle cur pub placed reads =>
    exact inv_take inv pos_cap pos a idle cur pub placed reads
  | read pos seen a at_ => exact inv_read inv pos_cap pos seen a at_
  | release pos seen a at_ => exact inv_release two inv pos seen a at_

theorem reach_inv (two : 2 ≤ cap) {s : State} (r : Reach cap rows sync cd s) :
    Inv cap rows sync cd s := by
  induction r with
  | init => exact inv_start cap rows sync cd
  | step _ st ih => exact ih.step two st

/-! ## What the invariant gives -/

/-- Every access to a cell so far, in order. -/
def State.accesses (s : State) (i : Nat) : List Access := s.closed i ++ s.opened i

/-- In every reachable state of a ring with at least two slots, the
    accesses to a cell form a history in the sense of
    `Language.Ownership`, or there are none yet: a chain of holds, each
    by one actor on one domain, each handed to the next through a
    store of the slot's sequence number and the load that reads it.
    A hold still in progress is closed at its holder's next instant. -/
theorem cell_history (two : 2 ≤ cap) {s : State} (r : Reach cap rows sync cd s) {i : Nat}
    (hi : i < cap) : s.accesses i = [] ∨ ∃ last, History rows sync last (s.accesses i) := by
  have ok := (reach_inv two r).slot i hi
  have quiet : s.opened i = [] → s.accesses i = [] ∨ ∃ last, History rows sync last (s.accesses i) := by
    intro empty
    have c := ok.closed
    unfold Closed at c
    unfold State.accesses
    rw [empty, List.append_nil]
    cases st : s.stored i with
    | none => rw [st] at c; exact .inl c
    | some last => rw [st] at c; exact .inr ⟨last, c⟩
  cases ph : s.phase i with
  | free => exact quiet (ok.free ph).2.2
  | full => exact quiet (ok.full ph).2.2
  | held d =>
    obtain ⟨_, _, seen, a, _, o⟩ := ok.held d ph
    exact .inr ⟨now s d, close o ok.closed⟩
  | taking =>
    obtain ⟨_, _, _, seen, a, _, o⟩ := ok.taking ph
    exact .inr ⟨now s cd, close o ok.closed⟩

/-- No two accesses to one cell of the ring race, whatever the
    interleaving: two producers never write one cell without the
    consumer between them, and the consumer never reads a cell a
    producer is still writing. The premises are the placement rows'
    (`SingleDomain`: an instance runs on one domain) and the two in
    the steps: a load of a sequence number synchronizes with the store
    it reads, and each actor is placed on the domain it runs on. -/
theorem cell_race_free (two : 2 ≤ cap) (single : SingleDomain rows) {s : State}
    (r : Reach cap rows sync cd s) {i : Nat} (hi : i < cap) :
    ∀ x ∈ s.accesses i, ∀ y ∈ s.accesses i, ¬ Race sync x y := by
  rcases cell_history two r hi with none | ⟨last, h⟩
  · intro x hx
    rw [none] at hx; cases hx
  · exact (h.safe single).2

/-! ## Controls -/

section Controls

/-- With one slot the proof's premise fails where it is used. A cell
    is published and not yet taken, a second producer reads the slot's
    sequence as free for the next position, and the cursor is at that
    position: its compare-and-swap would win a cell that is full.
    `free_at_claim` rules this out from two slots up. -/
example (rows : List Placement) (h : (⟨7, 0, 1⟩ : Placement) ∈ rows) :
    ∃ s seen, Reach 1 rows (fun _ _ => True) 9 s ∧ s.thread 2 = .looked 1 seen ∧ s.enq = 1 ∧
      s.phase 0 = .full := by
  have r0 : Reach 1 rows (fun _ _ => True) 9 start := .init
  have r1 := r0.step (.look 1 0 rfl rfl (fun _ _ => trivial))
  have r2 := r1.step (.claim 1 0 _ 7 rfl rfl ⟨0, h⟩)
  have r3 := r2.step (.publish 1 0 _ 7 rfl)
  have r4 := r3.step (.look 2 1 rfl rfl (fun _ _ => trivial))
  exact ⟨_, _, r4, rfl, rfl, rfl⟩

/-- A message through a ring of two slots: a producer on domain 1
    writes cell 0 and publishes it, and the consumer on domain 9 reads
    it and frees the slot. The steps are enabled, and the cell's two
    accesses are the write and the read. -/
example (rows : List Placement) (hp : (⟨7, 0, 1⟩ : Placement) ∈ rows)
    (hc : (⟨8, 0, 9⟩ : Placement) ∈ rows) :
    ∃ s, Reach 2 rows (fun _ _ => True) 9 s ∧ (s.accesses 0).map (·.writes) = [true, false] ∧
      s.deq = 1 ∧ s.lap 0 = 2 := by
  have r0 : Reach 2 rows (fun _ _ => True) 9 start := .init
  have r1 := r0.step (.look 1 0 rfl rfl (fun _ _ => trivial))
  have r2 := r1.step (.claim 1 0 _ 7 rfl rfl ⟨0, hp⟩)
  have r3 := r2.step (.write 1 0 _ 7 rfl)
  have r4 := r3.step (.publish 1 0 _ 7 rfl)
  have r5 := r4.step (.take 0 8 rfl rfl rfl ⟨0, hc⟩ (fun _ _ => trivial))
  have r6 := r5.step (.read 0 _ 8 rfl)
  have r7 := r6.step (.release 0 _ 8 rfl)
  exact ⟨_, r7, rfl, rfl, rfl⟩

end Controls

end HaleCore.Ring
