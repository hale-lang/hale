/- The record representation used by a linked method. Allocation names
   are logical. Give the receiver name 0 and a record the successor of
   its pointer slot. Multiple fields of one record share that name. A
   state word of the receiver itself is a slot of the receiver. -/
namespace HaleTrace
open HaleCore HaleCore.Ownership

/-- The receiver's word a cell is reached through: the word itself, or
    the pointer to its record. -/
def Cell.field : Cell → Int
  | .direct off => off
  | .behind field _ => field

def Cell.pointer (r : Arena) (c : Cell) : Slot := ⟨⟨r, 0⟩, c.field.toNat / 8⟩
def Cell.member (r : Arena) : Cell → Slot
  | .direct off => ⟨⟨r, 0⟩, off.toNat / 8⟩
  | .behind field inner => ⟨⟨r, field.toNat / 8 + 1⟩, inner.toNat / 8⟩

/-- No state word of the receiver is also one of its pointers to a
    record in scope. This is a property of the scope alone, so a
    package decides it. -/
def clear (scope : List Cell) : Bool :=
  scope.all fun c => match c with
    | .direct off => scope.all fun d => d.through != some off
    | .behind _ _ => true

/-- The allocator supplies the byte map. The layout supplies the
offsets. The addresses are computed in the linked reader's memory. A
pointer has a whole slot of the receiver to itself at either width. -/
structure Layout (cfg : Config) (r : Arena) (heap : Bytes) (p : Pointer) (receiver : W)
    (m : Mem) (scope : List Cell) : Prop where
  live : Live cfg r
  field : ∀ c ∈ scope, c.field = 8 * ((c.pointer r).index : Int)
  inner : ∀ c ∈ scope, ∀ f i, c = .behind f i → i = 8 * ((c.member r).index : Int)
  pointers : ∀ c ∈ scope, WordAt heap (receiver + BitVec.ofInt 64 c.field) (c.pointer r)
  members : ∀ c ∈ scope, WordAt heap (c.addr p receiver m) (c.member r)

variable {cfg : Config} {r : Arena} {heap : Bytes} {p : Pointer} {receiver : W} {m0 m m' : Mem}
    {scope : List Cell}

/-- Words that are eight bytes apart both ways are apart at either
    pointer width. -/
theorem apartP_of_apart (p : Pointer) {a q : W} (h : 8 ≤ q - a ∧ 8 ≤ a - q) : apartP p a q := by
  cases p with
  | eight => exact h
  | four =>
    refine ⟨h.1, ?_⟩
    have far := h.2
    simp only [Pointer.bytes]
    bv_omega

theorem Layout.separated (l : Layout cfg r heap p receiver m0 scope) (ok : clear scope = true) :
    Sep p receiver m0 scope where
  cells := by
    intro c hc d hd ne
    apply (l.members c hc).apart (l.members d hd)
    intro eq
    apply ne
    have fc := l.field c hc
    have fd := l.field d hd
    cases c with
    | direct o =>
      cases d with
      | direct o' =>
        have ix := congrArg Slot.index eq
        simp only [Cell.member, Cell.field, Cell.pointer] at ix fc fd
        have same : o = o' := by omega
        rw [same]
      | behind f i =>
        have id := congrArg (fun s : Slot => s.allocation.id) eq
        simp [Cell.member] at id
    | behind f i =>
      cases d with
      | direct o =>
        have id := congrArg (fun s : Slot => s.allocation.id) eq
        simp [Cell.member] at id
      | behind f' i' =>
        have id := congrArg (fun s : Slot => s.allocation.id) eq
        have ix := congrArg Slot.index eq
        have ic := l.inner _ hc f i rfl
        have jd := l.inner _ hd f' i' rfl
        simp only [Cell.member, Cell.field, Cell.pointer] at id ix fc fd ic jd
        have sf : f = f' := by omega
        have si : i = i' := by omega
        rw [sf, si]
  fields := by
    intro c hc d hd f hf
    cases d with
    | direct o => simp [Cell.through] at hf
    | behind g j =>
      simp only [Cell.through, Option.some.injEq] at hf
      subst hf
      apply apartP_of_apart
      apply (l.members c hc).apart (l.pointers _ hd)
      intro eq
      have fd := l.field _ hd
      cases c with
      | direct o =>
        have fc := l.field _ hc
        have ix := congrArg Slot.index eq
        simp only [Cell.member, Cell.field, Cell.pointer] at ix fc fd
        have same : g = o := by omega
        have row := List.all_eq_true.mp ok _ hc
        have col := List.all_eq_true.mp row _ hd
        simp [Cell.through, same] at col
      | behind f i =>
        have id := congrArg (fun s : Slot => s.allocation.id) eq
        simp [Cell.member, Cell.pointer] at id

theorem Mem.agree {a : W} (same : ∀ k : W, k < 8 → m' (a+k) = m (a+k)) :
    m'.word a = m.word a := by
  have first : m' a = m a := by simpa using same 0 (by decide)
  simp only [Mem.word, first, same 1 (by decide), same 2 (by decide), same 3 (by decide),
    same 4 (by decide), same 5 (by decide), same 6 (by decide), same 7 (by decide)]

/-- Every changed byte of a call must be inside its permitted allocations.
No record or receiver allocation in scope is on that list. -/
def Frame (r : Arena) (heap : Bytes) (scope : List Cell) (m m' : Mem) : Prop :=
  ∃ allows, Writes (Within heap allows) m m' ∧
    ∀ c ∈ scope, ¬ allows (c.pointer r).allocation ∧ ¬ allows (c.member r).allocation

theorem Layout.keeps (l : Layout cfg r heap p receiver m0 scope) (b : Frame r heap scope m m') :
    Keeps p receiver m0 scope m m' := by
  obtain ⟨_, bound, excludes⟩ := b
  intro c hc
  refine ⟨?_, Mem.agree (bound.protect (l.members c hc) (excludes c hc).2)⟩
  intro f hf
  have word := l.pointers c hc
  cases c with
  | direct o => simp [Cell.through] at hf
  | behind g j =>
    simp only [Cell.through, Option.some.injEq] at hf
    subst hf
    exact congrArg (· &&& mask p.bytes) (Mem.agree (bound.protect word (excludes _ hc).1))

theorem Layout.calls (l : Layout cfg r heap p receiver m0 scope) {ds : List Did}
    (run : Replay (Frame r heap scope) m ds m') :
    Replay (Keeps p receiver m0 scope) m ds m' := by
  induction run with
  | done => exact .done _
  | load v _ ih => exact .load v ih
  | store _ ih => exact .store ih
  | call b _ ih => exact .call (l.keeps b) ih

/-- A second way to discharge the call premise. Calls confined to a
different holder cannot change any private allocation of the receiver. -/
theorem Layout.foreign (l : Layout cfg r heap p receiver m0 scope)
    {P : Prog} {loans : Loans} {i : Instance} (different : i ≠ r.inst)
    (closed : ∀ c ∈ scope, Private loans (c.pointer r).allocation ∧
      Private loans (c.member r).allocation)
    (bound : Writes (Reaches P cfg heap loans i) m m') : Keeps p receiver m0 scope m m' := by
  intro c hc
  have inst : (c.member r).allocation.arena.inst = r.inst := by cases c <;> rfl
  refine ⟨?_, Mem.agree (bound.frame (l.members c hc) (closed c hc).2 (inst ▸ different))⟩
  intro f hf
  have word := l.pointers c hc
  cases c with
  | direct o => simp [Cell.through] at hf
  | behind g j =>
    simp only [Cell.through, Option.some.injEq] at hf
    subst hf
    exact congrArg (· &&& mask p.bytes) (Mem.agree (bound.frame word (closed _ hc).1 different))

def Owned (p : Pointer) (receiver sp : Nat) (scope : List Cell) (regs : List Nat) (t : Tree)
    (f : List W → List W) : Prop :=
  ∀ (e : Env) (m0 m' : Mem) (cfg : Config) (r : Arena) (heap : Bytes),
    Layout cfg r heap p (e.reg receiver) m0 scope →
    Replay (Frame r heap scope) m0 (t.run sp e 0 fun _ => 8).1 m' →
    (t.run sp e 0 fun _ => 8).2 = .ret ∧
    state p (e.reg receiver) m0 m' scope =
      f (state p (e.reg receiver) m0 m0 scope ++ regs.map e.reg)

/-- `ok` is decided on the scope: see `clear`. -/
theorem Realizes.owned {receiver sp : Nat} {regs : List Nat} {t : Tree} {f : List W → List W}
    (proof : Realizes p receiver sp scope regs t f) (ok : clear scope = true) :
    Owned p receiver sp scope regs t f :=
  fun e m0 m' _ _ _ layout run => proof e m0 m' (layout.separated ok) (layout.calls run)

end HaleTrace
