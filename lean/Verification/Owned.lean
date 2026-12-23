/- The record representation used by a linked method. Allocation names
   are logical. Give the receiver name 0 and a record the successor of
   its pointer slot. Multiple fields of one record share that name. -/
namespace HaleTrace
open HaleCore HaleCore.Ownership

def Cell.pointer (r : Arena) (c : Cell) : Slot := ⟨⟨r, 0⟩, c.field.toNat / 8⟩
def Cell.member (r : Arena) (c : Cell) : Slot :=
  ⟨⟨r, (c.pointer r).index + 1⟩, c.inner.toNat / 8⟩

/-- The allocator supplies the byte map. The layout supplies the two
offsets. Both addresses are computed in the linked reader's memory. -/
structure Layout (cfg : Config) (r : Arena) (heap : Bytes) (receiver : W) (m : Mem)
    (scope : List Cell) : Prop where
  live : Live cfg r
  field : ∀ c ∈ scope, c.field = 8 * ((c.pointer r).index : Int)
  inner : ∀ c ∈ scope, c.inner = 8 * ((c.member r).index : Int)
  pointers : ∀ c ∈ scope, WordAt heap (receiver + BitVec.ofInt 64 c.field) (c.pointer r)
  members : ∀ c ∈ scope, WordAt heap (c.addr receiver m) (c.member r)

variable {cfg : Config} {r : Arena} {heap : Bytes} {receiver : W} {m0 m m' : Mem}
    {scope : List Cell}

theorem Layout.separated (l : Layout cfg r heap receiver m0 scope) : Sep receiver m0 scope where
  cells := by
    intro c hc d hd ne
    apply (l.members c hc).apart (l.members d hd)
    intro eq
    have fi := congrArg (fun s : Slot => s.allocation.id) eq
    have ii := congrArg Slot.index eq
    change (c.pointer r).index + 1 = (d.pointer r).index + 1 at fi
    have f := (l.field c hc).trans ((congrArg (fun n : Nat => 8 * (n : Int))
      (Nat.succ.inj fi)).trans (l.field d hd).symm)
    have i := (l.inner c hc).trans ((congrArg (fun n : Nat => 8 * (n : Int))
      ii).trans (l.inner d hd).symm)
    exact ne (by cases c; cases d; simp only [Cell.mk.injEq]; exact ⟨f,i⟩)
  fields := by
    intro c hc d hd
    apply (l.members c hc).apart (l.pointers d hd)
    intro eq
    exact Nat.succ_ne_zero _ (congrArg (fun s : Slot => s.allocation.id) eq)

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

theorem Layout.keeps (l : Layout cfg r heap receiver m0 scope) (b : Frame r heap scope m m') :
    Keeps receiver m0 scope m m' := by
  obtain ⟨_, bound, excludes⟩ := b
  intro c hc
  exact ⟨Mem.agree (bound.protect (l.pointers c hc) (excludes c hc).1),
    Mem.agree (bound.protect (l.members c hc) (excludes c hc).2)⟩

theorem Layout.calls (l : Layout cfg r heap receiver m0 scope) {ds : List Did}
    (run : Replay (Frame r heap scope) m ds m') :
    Replay (Keeps receiver m0 scope) m ds m' := by
  induction run with
  | done => exact .done _
  | load v _ ih => exact .load v ih
  | store _ ih => exact .store ih
  | call b _ ih => exact .call (l.keeps b) ih

/-- A second way to discharge the call premise. Calls confined to a
different holder cannot change any private allocation of the receiver. -/
theorem Layout.foreign (l : Layout cfg r heap receiver m0 scope)
    {P : Prog} {loans : Loans} {i : Instance} (different : i ≠ r.inst)
    (closed : ∀ c ∈ scope, Private loans (c.pointer r).allocation ∧
      Private loans (c.member r).allocation)
    (bound : Writes (Reaches P cfg heap loans i) m m') : Keeps receiver m0 scope m m' := by
  intro c hc
  exact ⟨Mem.agree (bound.frame (l.pointers c hc) (closed c hc).1 different),
    Mem.agree (bound.frame (l.members c hc) (closed c hc).2 different)⟩

def Owned (receiver sp : Nat) (scope : List Cell) (regs : List Nat) (t : Tree)
    (f : List W → List W) : Prop :=
  ∀ (e : Env) (m0 m' : Mem) (cfg : Config) (r : Arena) (heap : Bytes),
    Layout cfg r heap (e.reg receiver) m0 scope →
    Replay (Frame r heap scope) m0 (t.run sp e 0 fun _ => 8).1 m' →
    (t.run sp e 0 fun _ => 8).2 = .ret ∧
    state (e.reg receiver) m0 m' scope = f (state (e.reg receiver) m0 m0 scope ++ regs.map e.reg)

theorem Realizes.owned {receiver sp : Nat} {regs : List Nat} {t : Tree} {f : List W → List W}
    (proof : Realizes receiver sp scope regs t f) : Owned receiver sp scope regs t f :=
  fun e m0 m' _ _ _ layout run => proof e m0 m' layout.separated (layout.calls run)

end HaleTrace
