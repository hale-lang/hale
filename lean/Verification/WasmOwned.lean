namespace HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)
open HaleCore HaleCore.Ownership

-- In Wasm32 two pointers may occupy one eight-byte word. Name each
-- record by the byte offset of its pointer plus one. Allocation zero
-- belongs to the receiver.
private def member (r : Arena) : Cell → HaleCore.Ownership.Slot
  | .direct off => ⟨⟨r,0⟩,off.toNat / 8⟩
  | .behind field off => ⟨⟨r,field.toNat + 1⟩,off.toNat / 8⟩

-- Logical separation is decided on the projected layout, before the
-- allocator has chosen a single address.
private def indices : Cell → Nat × Nat
  | .direct off => (0,off.toNat / 8)
  | .behind field off => (field.toNat + 1,off.toNat / 8)

def clear (scope : List Cell) : Bool :=
  scope.all fun c => scope.all fun d =>
    (c == d || indices c != indices d) &&
    match d.through with
    | none => true
    | some f => decide ((indices c).1 ≠ 0 ∨ 8*(indices c).2+8 ≤ f.toNat ∨
        f.toNat+4 ≤ 8*(indices c).2)

structure Mapped (cfg : Config) (r : Arena) (heap : HaleCore.Ownership.Bytes)
    (receiver : W) (m : Mem) (scope : List Cell) : Prop where
  live : Live cfg r
  fields : ∀ c ∈ scope, WordAt heap (c.addr .four receiver m) (member r c)
  links : ∀ d ∈ scope, ∀ f, d.through = some f → ∀ k : W, k < 4 →
    heap (receiver + BitVec.ofInt 64 f + k) = some (⟨r,0⟩,f.toNat + k.toNat)

variable {cfg : Config} {r : Arena} {heap : HaleCore.Ownership.Bytes}
    {receiver : W} {m m' m0 : Mem} {scope : List Cell}

private theorem slot_index (r : Arena) (c : Cell) :
    ((member r c).allocation.id,(member r c).index) = indices c := by cases c <;> rfl

theorem Mapped.separated (layout : Mapped cfg r heap receiver m scope) (ok : clear scope) :
    Sep .four receiver m scope where
  cells := by
    intro c hc d hd ne
    apply (layout.fields c hc).apart (layout.fields d hd)
    intro eq
    have same := slot_index r c
    rw [eq,slot_index] at same
    have diff := List.all_eq_true.mp (List.all_eq_true.mp ok c hc) d hd
    simp [ne,same] at diff
  fields := by
    intro c hc d hd f through
    let a := c.addr .four receiver m
    let b := receiver + BitVec.ofInt 64 f
    have distinct (i j : W) (hi : i < 8) (hj : j < 4) : a+i ≠ b+j := by
      intro eq
      have field : heap (a+i) = _ := layout.fields c hc i hi
      have link : heap (b+j) = _ := layout.links d hd f through j hj
      rw [eq,link] at field
      obtain ⟨id,ix⟩ := Prod.mk.inj (Option.some.inj field)
      have different := List.all_eq_true.mp (List.all_eq_true.mp ok c hc) d hd
      simp only [through,Bool.and_eq_true,decide_eq_true_eq,← slot_index r,id.symm] at different
      have bound : i.toNat < 8 ∧ j.toNat < 4 := by bv_omega
      simp at different
      omega
    change 8 ≤ b - a ∧ (4 : W) ≤ a - b
    constructor
    · apply Classical.byContradiction
      intro h
      exact distinct (b-a) 0 (by bv_omega) (by decide) (by bv_omega)
    · apply Classical.byContradiction
      intro h
      exact distinct 0 (a-b) (by decide) (by bv_omega) (by bv_omega)

def CallsOutside (r : Arena) (heap : HaleCore.Ownership.Bytes) (scope : List Cell) (m n : Mem) : Prop :=
  ∃ allows, Writes (Within heap allows) m n ∧ ¬ allows ⟨r,0⟩ ∧
    ∀ c ∈ scope, ¬ allows (member r c).allocation

theorem Mapped.keeps (layout : Mapped cfg r heap receiver m0 scope)
    (call : CallsOutside r heap scope m m') : Keeps .four receiver m0 scope m m' := by
  obtain ⟨allows,bound,self,excl⟩ := call
  intro c hc
  refine ⟨?_,Mem.agree (bound.protect (layout.fields c hc) (excl c hc))⟩
  intro f through
  let p := receiver + BitVec.ofInt 64 f
  have same (k : W) (hk : k < 4) : m' (p+k) = m (p+k) := by
    apply Classical.byContradiction
    intro h
    obtain ⟨alloc,i,hit,ok⟩ := bound _ h
    rw [show heap (p+k) = _ from layout.links c hc f through k hk] at hit
    cases (Prod.mk.inj (Option.some.inj hit)).1
    exact self ok
  have first : m' p = m p := by simpa using same 0 (by decide)
  change m'.word p &&& mask 4 = m.word p &&& mask 4
  simp only [Mem.word_low4,first,same 1 (by decide),same 2 (by decide),same 3 (by decide)]

def Owned (scope : List Cell) (regs : List Nat) (t : Tree) (f : List W → List W) : Prop :=
  ∀ (e : Env) (m0 m' : Mem) (cfg : Config) (r : Arena) (heap : HaleCore.Ownership.Bytes),
    Mapped cfg r heap (e.reg 0) m0 scope →
    Replay (CallsOutside r heap scope) m0 (t.run 128 e 0 fun _ => 8).1 m' →
    (t.run 128 e 0 fun _ => 8).2 = .ret ∧
    state .four (e.reg 0) m0 m' scope =
      f (state .four (e.reg 0) m0 m0 scope ++ regs.map e.reg)

theorem Mapped.calls (l : Mapped cfg r heap receiver m0 scope) {ds : List Did}
    (run : Replay (CallsOutside r heap scope) m ds m') :
    Replay (Keeps .four receiver m0 scope) m ds m' := by
  induction run with
  | done => exact .done _
  | load h _ ih => exact .load h ih
  | store _ ih => exact .store ih
  | call h _ ih => exact .call (l.keeps h) ih

theorem owned {regs : List Nat} {t : Tree} {f : List W → List W}
    (proof : Realizes .four 0 128 scope regs t f) (ok : clear scope) :
    Owned scope regs t f := by
  intro e m0 n cfg r heap l run
  exact proof e m0 n (l.separated ok) (l.calls run)

/-- The method can also be entered directly on an owned child. The
    link identifies that receiver and the allocation map still covers
    the parent's other words and all four bytes of every link. -/
def OwnedUnder (field : Int) (scope : List Cell) (regs : List Nat)
    (t : Tree) (f : List W → List W) : Prop :=
  ∀ (e : Env) (parent : W) (m0 m' : Mem) (cfg : Config) (r : Arena) (heap : HaleCore.Ownership.Bytes),
    e.reg 0 = m0.pointer .four (parent + BitVec.ofInt 64 field) →
    Mapped cfg r heap parent m0 scope →
    Replay (CallsOutside r heap scope) m0 (t.run 128 e 0 fun _ => 8).1 m' →
    (t.run 128 e 0 fun _ => 8).2 = .ret ∧
    state .four parent m0 m' scope =
      f (state .four parent m0 m0 scope ++ regs.map e.reg)

theorem ownedUnder {field : Int} {regs : List Nat} {t : Tree} {f : List W → List W}
    (proof : RealizesUnder .four field scope 0 128 regs t f) (ok : clear scope) :
    OwnedUnder field scope regs t f := by
  intro e parent m0 n cfg r heap child l run
  exact proof e parent m0 n child (l.separated ok) (l.calls run)

end HaleWasm.Trace
