namespace HaleTrace

/-! ### What a method does to its receiver's records

A receiver's state is in its own words and in the records it owns,
to each of which it holds a pointer. A method reads and writes its own
words directly and the records' words through the pointers. `update`
reads a method's tree and gives, for each state word in scope, the
value the method leaves there in terms of the words at entry and the
method's arguments. `update_runs` proves that on every run whose loads
and stores are replayed on a memory.

What it takes as given is separation, which is what ownership has to
supply: the receiver's pointer words and the record words in scope
share no byte, and the routines the method calls change none of them.
Neither is proved here. -/

/-- Memory, a byte at each address. -/
abbrev Mem := W → BitVec 8

def byteOf (v : W) (i : Nat) : BitVec 8 := BitVec.ofNat 8 (v.toNat / 256^i)

/-- The eight bytes at an address as a little-endian word. -/
def Mem.word (m : Mem) (a : W) : W :=
  BitVec.ofNat 64 ((m a).toNat + (m (a+1)).toNat * 256^1 + (m (a+2)).toNat * 256^2 +
    (m (a+3)).toNat * 256^3 + (m (a+4)).toNat * 256^4 + (m (a+5)).toNat * 256^5 +
    (m (a+6)).toNat * 256^6 + (m (a+7)).toNat * 256^7)

/-- Memory after a store of the low `bytes` bytes of `v`. -/
def Mem.write (m : Mem) (a : W) (bytes : Nat) (v : W) : Mem := fun x =>
  if (x - a).toNat < bytes then byteOf v (x - a).toNat else m x

theorem Mem.word_write (m : Mem) (a v : W) : (m.write a 8 v).word a = v := by
  have h : ∀ k : W, k < 8 → (m.write a 8 v) (a + k) = byteOf v k.toNat := by
    intro k hk
    have e : a + k - a = k := by bv_omega
    have hk' : k.toNat < 8 := by bv_omega
    simp only [Mem.write, e, hk', ↓reduceIte]
  have h0 : (m.write a 8 v) a = byteOf v 0 := by simpa using h 0 (by decide)
  simp only [Mem.word, h0, h 1 (by decide), h 2 (by decide), h 3 (by decide), h 4 (by decide),
    h 5 (by decide), h 6 (by decide), h 7 (by decide)]
  apply BitVec.eq_of_toNat_eq
  have hv := v.isLt
  simp [byteOf]
  omega

/-- Two eight-byte words that share no byte. -/
def apartW (a b : W) : Prop := 8 ≤ b - a ∧ 8 ≤ a - b

instance (a b : W) : Decidable (apartW a b) := by unfold apartW; infer_instance

theorem Mem.word_write_apart (m : Mem) {a b : W} (v : W) (h : apartW a b) :
    (m.write a 8 v).word b = m.word b := by
  have hk : ∀ k : W, k < 8 → (m.write a 8 v) (b + k) = m (b + k) := by
    intro k hk
    have : ¬ ((b + k - a).toNat < 8) := by
      obtain ⟨h1, h2⟩ := h
      bv_omega
    simp only [Mem.write, this, ↓reduceIte]
  have h0 : (m.write a 8 v) b = m b := by simpa using hk 0 (by decide)
  simp only [Mem.word, h0, hk 1 (by decide), hk 2 (by decide), hk 3 (by decide), hk 4 (by decide),
    hk 5 (by decide), hk 6 (by decide), hk 7 (by decide)]

/-- A state word: the receiver's own word at `off`, or the word at
    `inner` in the record that the receiver's pointer at `field`
    refers to. -/
inductive Cell where
  | direct (off : Int)
  | behind (field inner : Int)
  deriving DecidableEq, Repr

/-- The receiver's pointer a cell is reached through, if it has one. -/
def Cell.pointer : Cell → Option Int
  | .direct _ => none
  | .behind f _ => some f

/-- The receiver's word an address names, as an offset. -/
def fieldOf (self : Nat) : Term → Option Int
  | .arg r => if r == self then some 0 else none
  | .plus (.arg r) f => if r == self then some f else none
  | _ => none

/-- A value over the record words at entry and the arguments. -/
inductive Val where
  | cell (c : Cell)
  | arg (r : Nat)
  | lit (n : Nat)
  | off (v : Val) (d : Int)
  | add (a b : Val)
  | sub (a b : Val)
  | pick (rel : Rel) (a b t e : Val)
  deriving DecidableEq, Repr

/-- What the word loaded at an event is: a record's address, or a value. -/
inductive Meaning where
  | pointer (field : Int)
  | value (v : Val)
  deriving DecidableEq, Repr

structure Heap where
  site : Nat := 0
  meanings : List (Nat × Meaning) := []
  cells : List (Cell × Val) := []

def Heap.read (h : Heap) (c : Cell) : Val := (h.cells.lookup c).getD (.cell c)

/-- The word an address names: a word of the receiver, or a word of
    a record whose address was loaded from the receiver. -/
def Heap.cellAt (h : Heap) (self : Nat) (a : Term) : Option Cell :=
  match fieldOf self a with
  | some o => some (.direct o)
  | none =>
    match a with
    | .read s => match h.meanings.lookup s with
      | some (.pointer f) => some (.behind f 0)
      | _ => none
    | .plus (.read s) d => match h.meanings.lookup s with
      | some (.pointer f) => some (.behind f d)
      | _ => none
    | _ => none

def Heap.val (h : Heap) : Term → Option Val
  | .arg r => some (.arg r)
  | .lit n => some (.lit n)
  | .read s => match h.meanings.lookup s with
    | some (.value v) => some v
    | _ => none
  | .plus b d => match h.val b with
    | some v => some (.off v d)
    | none => none
  | .add a b => match h.val a, h.val b with
    | some x, some y => some (.add x y)
    | _, _ => none
  | .sub a b => match h.val a, h.val b with
    | some x, some y => some (.sub x y)
    | _, _ => none
  | .pick bytes rel a b t f =>
    -- Only a choice by a whole-word comparison is followed.
    if bytes == 8 then
      match h.val a, h.val b, h.val t, h.val f with
      | some a, some b, some t, some f => some (.pick rel a b t f)
      | _, _, _, _ => none
    else none
  | _ => none

/-- What an eight-byte load is, when the analysis follows it: a state
    word in scope, or one of the receiver's pointers to a record that
    has a state word in scope. -/
def Heap.meaning (h : Heap) (self : Nat) (scope : List Cell) (a : Term) : Option Meaning :=
  match h.cellAt self a with
  | some c =>
    if scope.contains c then some (.value (h.read c))
    else match c with
      | .direct f => if scope.any (fun d => d.pointer == some f) then some (.pointer f) else none
      | .behind _ _ => none
  | none => none

/-- The value each record word in scope holds when the method returns.
    `self` is the register the receiver arrives in and `calls` the
    routines the method may call.

    A load that is neither a record pointer nor a record word in scope
    is not followed: its value has no meaning, and a test or a store
    that uses it is refused. Every store has to be a whole word, of a
    followed value, to a record word in scope. Every test has to
    compare two followed values as whole words. -/
def update (self : Nat) (calls : List Int) (scope : List Cell) :
    Tree → Heap → Option (List (Cell × Val))
  | .ret, h => some (scope.map fun c => (c, h.read c))
  | .halt, _ => none
  | .stuck _, _ => none
  | .branch c yes no, h =>
    match h.val c.a, h.val c.b, update self calls scope yes h, update self calls scope no h with
    | some a, some b, some y, some n =>
      if c.bytes == 8 then
        some (scope.map fun k =>
          let yv := (y.lookup k).getD (.cell k)
          let nv := (n.lookup k).getD (.cell k)
          (k, if yv == nv then yv else .pick c.rel a b yv nv))
      else none
    | _, _, _, _ => none
  | .step e rest, h =>
    let next := {h with site := h.site+1}
    match e with
    | .load a bytes =>
      match (if bytes == 8 then h.meaning self scope a else none) with
      | some x => update self calls scope rest {next with meanings := (h.site, x) :: h.meanings}
      | none => update self calls scope rest next
    | .store a bytes v =>
      match h.cellAt self a, h.val v with
      | some c, some x =>
        if bytes == 8 && scope.contains c then
          update self calls scope rest {next with cells := (c, x) :: h.cells}
        else none
      | _, _ => none
    | .call target _ _ =>
      if calls.contains target then update self calls scope rest next else none

/-! ### What that means on a run with a memory -/

/-- The address of a state word, with the pointers as memory `m` holds them. -/
def Cell.addr (self : W) (m : Mem) : Cell → W
  | .direct o => self + BitVec.ofInt 64 o
  | .behind f i => m.word (self + BitVec.ofInt 64 f) + BitVec.ofInt 64 i

def Rel.holds : Rel → W → W → Bool
  | .eq, a, b => a == b
  | .lt, a, b => a.slt b
  | .le, a, b => a.sle b

/-- A value, with the record words as memory `m` holds them. -/
def Val.eval (e : Env) (self : W) (m : Mem) : Val → W
  | .cell c => m.word (c.addr self m)
  | .arg r => e.reg r
  | .lit n => BitVec.ofNat 64 n
  | .off v d => v.eval e self m + BitVec.ofInt 64 d
  | .add a b => a.eval e self m + b.eval e self m
  | .sub a b => a.eval e self m - b.eval e self m
  | .pick rel a b t f =>
    if rel.holds (a.eval e self m) (b.eval e self m) then t.eval e self m else f.eval e self m

/-- Separation. The state words in scope share no byte with each
    other or with the receiver's pointers to the records among them. -/
structure Sep (rcv : W) (m : Mem) (scope : List Cell) : Prop where
  cells : ∀ c ∈ scope, ∀ d ∈ scope, c ≠ d → apartW (c.addr rcv m) (d.addr rcv m)
  fields : ∀ c ∈ scope, ∀ d ∈ scope, ∀ f, d.pointer = some f →
    apartW (c.addr rcv m) (rcv + BitVec.ofInt 64 f)

/-- What a called routine has to leave alone: the state words in scope
    and the receiver's pointers to the records among them. -/
def Keeps (self : W) (m0 : Mem) (scope : List Cell) (m m' : Mem) : Prop :=
  ∀ c ∈ scope,
    (∀ f, c.pointer = some f →
      m'.word (self + BitVec.ofInt 64 f) = m.word (self + BitVec.ofInt 64 f)) ∧
    m'.word (c.addr self m0) = m.word (c.addr self m0)

/-- A run's events replayed on a memory. A load returns what the memory
    holds. A store changes it. A call may change it in any way that
    `keep` allows. -/
inductive Replay (keep : Mem → Mem → Prop) : Mem → List Did → Mem → Prop
  | done (m : Mem) : Replay keep m [] m
  | load {m m' : Mem} {a : W} {b : Nat} {v : W} {ds : List Did} :
      v = m.word a &&& mask b → Replay keep m ds m' → Replay keep m (.load a b v :: ds) m'
  | store {m m' : Mem} {a : W} {b : Nat} {v : W} {ds : List Did} :
      Replay keep (m.write a b v) ds m' → Replay keep m (.store a b v :: ds) m'
  | call {m m₁ m' : Mem} {t : Int} {args : List W} {passed : List (W × Nat × W)} {r : W}
      {ds : List Did} :
      keep m m₁ → Replay keep m₁ ds m' → Replay keep m (.call t args passed r :: ds) m'

/-- How the analysis's record of a path lines up with a run so far:
    `m0` is the memory at entry and `m` the memory now. -/
structure Track (rcv : W) (scope : List Cell) (e : Env) (m0 m : Mem) (h : Heap)
    (w : Nat → Nat) : Prop where
  early : ∀ s x, h.meanings.lookup s = some x → s < h.site
  pointer : ∀ s f, h.meanings.lookup s = some (.pointer f) →
    w s = 8 ∧ e.oracle s = m0.word (rcv + BitVec.ofInt 64 f)
  value : ∀ s v, h.meanings.lookup s = some (.value v) → w s = 8 ∧ e.oracle s = v.eval e rcv m0
  cells : ∀ c ∈ scope, m.word (c.addr rcv m0) = (h.read c).eval e rcv m0
  fields : ∀ c ∈ scope, ∀ f, c.pointer = some f →
    m.word (rcv + BitVec.ofInt 64 f) = m0.word (rcv + BitVec.ofInt 64 f)

theorem mask_eight (x : W) : x &&& mask 8 = x := by
  have hm : mask 8 = BitVec.allOnes 64 := by decide
  rw [hm, BitVec.and_allOnes]

theorem lookup_map_self {β : Type} (f : Cell → β) :
    ∀ (l : List Cell) (c : Cell), c ∈ l → (l.map fun k => (k, f k)).lookup c = some (f c) := by
  intro l
  induction l with
  | nil => intro c hc; cases hc
  | cons x xs ih =>
    intro c hc
    by_cases hx : c = x
    · subst hx
      simp [List.lookup]
    · have hin : c ∈ xs := by
        cases hc with
        | head => exact absurd rfl hx
        | tail _ h => exact h
      have hb : (c == x) = false := by simpa using hx
      simp only [List.map, List.lookup, hb]
      exact ih c hin

theorem test_eight (rel : Rel) (x y : W) : rel.test 8 x y = rel.holds x y := by
  cases rel <;> simp [Rel.test, Rel.holds, mask_eight]

theorem val_eval {self : Nat} {scope : List Cell} {sp : Nat} {e : Env} {m0 m : Mem} {h : Heap}
    {w : Nat → Nat} (tr : Track (e.reg self) scope e m0 m h w) :
    ∀ {t : Term} {v : Val}, h.val t = some v → t.eval sp w e = v.eval e (e.reg self) m0 := by
  intro t
  induction t with
  | arg r => intro v hv; simp only [Heap.val, Option.some.injEq] at hv; subst hv; rfl
  | lit n => intro v hv; simp only [Heap.val, Option.some.injEq] at hv; subst hv; rfl
  | read s =>
    intro v hv
    simp only [Heap.val] at hv
    split at hv
    · rename_i x hx
      cases hv
      obtain ⟨hw, ho⟩ := tr.value s _ hx
      simp only [Term.eval, hw, mask_eight, ho]
    · cases hv
  | plus b d ih =>
    intro v hv
    simp only [Heap.val] at hv
    split at hv
    · rename_i x hx
      cases hv
      simp only [Term.eval, Val.eval, ih hx]
    · cases hv
  | add a b iha ihb =>
    intro v hv
    simp only [Heap.val] at hv
    split at hv
    · rename_i x y hx hy
      cases hv
      simp only [Term.eval, Val.eval, iha hx, ihb hy]
    · cases hv
  | sub a b iha ihb =>
    intro v hv
    simp only [Heap.val] at hv
    split at hv
    · rename_i x y hx hy
      cases hv
      simp only [Term.eval, Val.eval, iha hx, ihb hy]
    · cases hv
  | pick bytes rel a b t f iha ihb iht ihf =>
    intro v hv
    simp only [Heap.val] at hv
    split at hv
    · rename_i hb
      have hb : bytes = 8 := by simpa using hb
      subst hb
      split at hv
      · rename_i xa xb xt xf ha hb ht hf
        cases hv
        simp only [Term.eval, Val.eval, iha ha, ihb hb, iht ht, ihf hf, test_eight]
      · cases hv
    · cases hv
  | _ => intro v hv; simp [Heap.val] at hv

theorem field_addr {self : Nat} {sp : Nat} {e : Env} {w : Nat → Nat} :
    ∀ {t : Term} {f : Int}, fieldOf self t = some f →
      t.eval sp w e = e.reg self + BitVec.ofInt 64 f := by
  intro t f hf
  cases t with
  | arg r =>
    simp only [fieldOf] at hf
    split at hf
    · rename_i hr
      cases hf
      have : r = self := by simpa using hr
      subst this
      simp [Term.eval]
    · cases hf
  | plus b d =>
    cases b with
    | arg r =>
      simp only [fieldOf] at hf
      split at hf
      · rename_i hr
        cases hf
        have : r = self := by simpa using hr
        subst this
        rfl
      · cases hf
    | _ => simp [fieldOf] at hf
  | _ => simp [fieldOf] at hf

theorem cell_addr {self : Nat} {scope : List Cell} {sp : Nat} {e : Env} {m0 m : Mem} {h : Heap}
    {w : Nat → Nat} (tr : Track (e.reg self) scope e m0 m h w) :
    ∀ {t : Term} {c : Cell}, h.cellAt self t = some c →
      t.eval sp w e = c.addr (e.reg self) m0 := by
  intro t c hc
  unfold Heap.cellAt at hc
  split at hc
  · rename_i o ho
    cases hc
    exact field_addr ho
  · cases t with
    | read s =>
      simp only at hc
      split at hc
      · rename_i f hf
        cases hc
        obtain ⟨hw, ho⟩ := tr.pointer s _ hf
        simp [Term.eval, Cell.addr, hw, mask_eight, ho]
      · cases hc
    | plus b d =>
      cases b with
      | read s =>
        simp only at hc
        split at hc
        · rename_i f hf
          cases hc
          obtain ⟨hw, ho⟩ := tr.pointer s _ hf
          simp [Term.eval, Cell.addr, hw, mask_eight, ho]
        · cases hc
      | _ => simp at hc
    | _ => simp at hc

/-- One more event that the analysis does not follow. -/
theorem Track.next {self : W} {scope : List Cell} {e : Env} {m0 m : Mem} {h : Heap}
    {w : Nat → Nat} (tr : Track self scope e m0 m h w) (k : Nat) :
    Track self scope e m0 m {h with site := h.site+1}
      (fun s => if s = h.site then k else w s) := by
  refine ⟨?_, ?_, ?_, tr.cells, tr.fields⟩
  · intro s x hs
    exact Nat.lt_succ_of_lt (tr.early s x hs)
  · intro s f hs
    have lt := tr.early s _ hs
    obtain ⟨hw, ho⟩ := tr.pointer s f hs
    exact ⟨by simp [Nat.ne_of_lt lt, hw], ho⟩
  · intro s v hs
    have lt := tr.early s _ hs
    obtain ⟨hw, ho⟩ := tr.value s v hs
    exact ⟨by simp [Nat.ne_of_lt lt, hw], ho⟩

/-- A different memory that agrees on everything in scope. -/
theorem Track.memory {self : W} {scope : List Cell} {e : Env} {m0 m m' : Mem} {h : Heap}
    {w : Nat → Nat} (tr : Track self scope e m0 m h w)
    (hc : ∀ c ∈ scope, m'.word (c.addr self m0) = m.word (c.addr self m0))
    (hf : ∀ c ∈ scope, ∀ f, c.pointer = some f →
      m'.word (self + BitVec.ofInt 64 f) = m.word (self + BitVec.ofInt 64 f)) :
    Track self scope e m0 m' h w :=
  ⟨tr.early, tr.pointer, tr.value, fun c hin => (hc c hin).trans (tr.cells c hin),
    fun c hin f hp => (hf c hin f hp).trans (tr.fields c hin f hp)⟩

/-- An eight-byte load the analysis follows. -/
theorem Track.learn {self : W} {scope : List Cell} {e : Env} {m0 m : Mem} {h : Heap}
    {w : Nat → Nat} (tr : Track self scope e m0 m h w) (x : Meaning)
    (hp : ∀ f, x = .pointer f → e.oracle h.site = m0.word (self + BitVec.ofInt 64 f))
    (hv : ∀ v, x = .value v → e.oracle h.site = v.eval e self m0) :
    Track self scope e m0 m {h with site := h.site+1, meanings := (h.site, x) :: h.meanings}
      (fun s => if s = h.site then 8 else w s) := by
  have base := tr.next 8
  refine ⟨?_, ?_, ?_, tr.cells, tr.fields⟩
  · intro s y hs
    simp only [List.lookup] at hs
    split at hs
    · rename_i heq
      have : s = h.site := by simpa using heq
      subst this
      exact Nat.lt_succ_self _
    · exact base.early s y hs
  · intro s f hs
    simp only [List.lookup] at hs
    split at hs
    · rename_i heq
      have : s = h.site := by simpa using heq
      subst this
      cases hs
      exact ⟨by simp, hp f rfl⟩
    · exact base.pointer s f hs
  · intro s v hs
    simp only [List.lookup] at hs
    split at hs
    · rename_i heq
      have : s = h.site := by simpa using heq
      subst this
      cases hs
      exact ⟨by simp, hv v rfl⟩
    · exact base.value s v hs

theorem rel_holds {sp : Nat} {w : Nat → Nat} {e : Env} {c : Test} (hb : c.bytes = 8) :
    c.holds sp w e = c.rel.holds (c.a.eval sp w e) (c.b.eval sp w e) := by
  rw [Test.holds, hb, test_eight]

theorem join_eval (e : Env) (rcv : W) (m : Mem) (rel : Rel) (a b yv nv : Val) :
    (if yv == nv then yv else Val.pick rel a b yv nv).eval e rcv m =
      if rel.holds (a.eval e rcv m) (b.eval e rcv m) then yv.eval e rcv m else nv.eval e rcv m := by
  by_cases heq : (yv == nv) = true
  · have := eq_of_beq heq
    subst this
    simp
  · have hf : (yv == nv) = false := by simpa using heq
    rw [hf]
    simp only [Bool.false_eq_true, ↓reduceIte, Val.eval]

/-- A method the analysis accepts returns on every run. -/
theorem update_returns (self : Nat) (calls : List Int) (scope : List Cell) (sp : Nat) (e : Env) :
    ∀ (t : Tree) (h : Heap) (out : List (Cell × Val)) (site : Nat) (w : Nat → Nat),
      update self calls scope t h = some out → (t.run sp e site w).2 = .ret := by
  intro t
  induction t with
  | ret => intros; rfl
  | halt => intro h out site w hu; simp [update] at hu
  | stuck pc => intro h out site w hu; simp [update] at hu
  | branch c yes no ihy ihn =>
    intro h out site w hu
    simp only [update] at hu
    split at hu
    · rename_i hy hn
      simp only [Tree.run]
      by_cases hh : c.holds sp w e = true
      · simp only [hh, ↓reduceIte]
        exact ihy h _ site w hy
      · simp only [hh]
        exact ihn h _ site w hn
    · cases hu
  | step ev rest ih =>
    intro h out site w hu
    simp only [Tree.run]
    cases ev with
    | load a bytes =>
      simp only [update] at hu
      split at hu <;> exact ih _ _ _ _ hu
    | store a bytes v =>
      simp only [update] at hu
      split at hu
      · split at hu
        · exact ih _ _ _ _ hu
        · cases hu
      · cases hu
    | call target args passed =>
      simp only [update] at hu
      split at hu
      · exact ih _ _ _ _ hu
      · cases hu

/-- If the analysis accepts a method, every run of it replayed on a
    memory leaves each record word in scope with the value the
    analysis gives. -/
theorem update_sound (self : Nat) (calls : List Int) (scope : List Cell) (sp : Nat) (e : Env)
    (m0 : Mem) (sep : Sep (e.reg self) m0 scope) :
    ∀ (t : Tree) (h : Heap) (out : List (Cell × Val)) (m : Mem) (w : Nat → Nat),
      update self calls scope t h = some out → Track (e.reg self) scope e m0 m h w →
      ∀ m', Replay (Keeps (e.reg self) m0 scope) m (t.run sp e h.site w).1 m' →
        ∀ c ∈ scope, m'.word (c.addr (e.reg self) m0) =
          ((out.lookup c).getD (.cell c)).eval e (e.reg self) m0 := by
  intro t
  induction t with
  | halt => intro h out m w hu; simp [update] at hu
  | stuck pc => intro h out m w hu; simp [update] at hu
  | ret =>
    intro h out m w hu tr m' rep c hin
    simp only [update, Option.some.injEq] at hu
    subst hu
    cases rep
    rw [lookup_map_self _ scope c hin]
    exact tr.cells c hin
  | branch t yes no ihy ihn =>
    intro h out m w hu tr m' rep c hin
    simp only [update] at hu
    split at hu
    · rename_i a b y n ha hb hy hn
      split at hu
      · rename_i hbytes
        have hbytes : t.bytes = 8 := by simpa using hbytes
        simp only [Option.some.injEq] at hu
        subst hu
        rw [lookup_map_self _ scope c hin]
        simp only [Tree.run] at rep
        have hrel := rel_holds (sp := sp) (w := w) (e := e) hbytes
        rw [val_eval tr ha, val_eval tr hb] at hrel
        simp only [Option.getD_some]
        rw [join_eval, ← hrel]
        by_cases hh : t.holds sp w e = true
        · simp only [hh, ↓reduceIte] at rep ⊢
          exact ihy h y m w hy tr m' rep c hin
        · have hf : t.holds sp w e = false := by simpa using hh
          simp only [hf, Bool.false_eq_true, ↓reduceIte] at rep ⊢
          exact ihn h n m w hn tr m' rep c hin
      · cases hu
    · cases hu
  | step ev rest ih =>
    intro h out m w hu tr m' rep c hin
    cases ev with
    | load a bytes =>
      simp only [Tree.run, Event.did, Event.width] at rep
      cases rep with
      | load hval hrest =>
        simp only [update] at hu
        split at hu
        · rename_i x hx
          split at hx
          · rename_i hb
            have hb : bytes = 8 := by simpa using hb
            subst hb
            rw [mask_eight, mask_eight] at hval
            refine ih _ out m _ hu (tr.learn x ?_ ?_) m' hrest c hin
            · intro f hf
              subst hf
              simp only [Heap.meaning] at hx
              split at hx
              · rename_i k hk
                split at hx
                · cases hx
                · split at hx
                  · split at hx
                    · rename_i hany
                      cases hx
                      obtain ⟨d, hd, hdf⟩ := List.any_eq_true.mp hany
                      have hdf : d.pointer = some f := by simpa using hdf
                      rw [hval, cell_addr tr hk]
                      exact tr.fields d hd f hdf
                    · cases hx
                  · cases hx
              · cases hx
            · intro v hv
              subst hv
              simp only [Heap.meaning] at hx
              split at hx
              · rename_i k hk
                split at hx
                · rename_i hcon
                  cases hx
                  have hkin : k ∈ scope := by simpa using hcon
                  rw [hval, cell_addr tr hk]
                  exact tr.cells k hkin
                · split at hx
                  · split at hx <;> cases hx
                  · cases hx
              · cases hx
          · cases hx
        · exact ih _ out m _ hu (tr.next bytes) m' hrest c hin
    | store a bytes v =>
      simp only [Tree.run, Event.did, Event.width] at rep
      cases rep with
      | store hrest =>
        simp only [update] at hu
        split at hu
        · rename_i k x hk hx
          split at hu
          · rename_i hcond
            simp only [Bool.and_eq_true, beq_iff_eq] at hcond
            obtain ⟨hb, hcon⟩ := hcond
            subst hb
            have hkin : k ∈ scope := by simpa using hcon
            rw [mask_eight, cell_addr tr hk, val_eval tr hx] at hrest
            have base := tr.next 8
            refine ih _ out _ _ hu ⟨base.early, base.pointer, base.value, ?_, ?_⟩ m' hrest c hin
            · intro d hd
              by_cases hdk : d = k
              · subst hdk
                rw [Mem.word_write]
                simp [Heap.read, List.lookup]
              · rw [Mem.word_write_apart _ _ (sep.cells k hkin d hd (Ne.symm hdk))]
                have hbeq : (d == k) = false := by simpa using hdk
                simp only [Heap.read, List.lookup, hbeq]
                exact tr.cells d hd
            · intro d hd f hf
              rw [Mem.word_write_apart _ _ (sep.fields k hkin d hd f hf)]
              exact tr.fields d hd f hf
          · cases hu
        · cases hu
    | call target args passed =>
      simp only [Tree.run, Event.did, Event.width] at rep
      cases rep with
      | call hkeep hrest =>
        simp only [update] at hu
        split at hu
        · exact ih _ out _ _ hu
            ((tr.next 8).memory (fun d hd => (hkeep d hd).2) (fun d hd f hf => (hkeep d hd).1 f hf))
            m' hrest c hin
        · cases hu

/-- Every run of an accepted method, replayed on the memory it started
    with, returns and leaves each record word in scope with the value
    the analysis gives: whatever the registers at entry, whatever each
    load outside the records and each call returns. The premises are
    separation and that the called routines keep the records. `sp`
    names the stack pointer register. -/
theorem update_runs {self : Nat} {calls : List Int} {scope : List Cell} {t : Tree}
    {out : List (Cell × Val)} (hu : update self calls scope t {} = some out) (sp : Nat) (e : Env)
    (m0 m' : Mem) (sep : Sep (e.reg self) m0 scope)
    (rep : Replay (Keeps (e.reg self) m0 scope) m0 (t.run sp e 0 fun _ => 8).1 m') :
    (t.run sp e 0 fun _ => 8).2 = .ret ∧
    ∀ c ∈ scope, m'.word (c.addr (e.reg self) m0) =
      ((out.lookup c).getD (.cell c)).eval e (e.reg self) m0 := by
  refine ⟨update_returns self calls scope sp e t {} out 0 _ hu, ?_⟩
  refine update_sound self calls scope sp e m0 sep t {} out m0 _ hu ?_ m' rep
  refine ⟨?_, ?_, ?_, ?_, ?_⟩
  · intro s x hs; simp [List.lookup] at hs
  · intro s f hs; simp [List.lookup] at hs
  · intro s v hs; simp [List.lookup] at hs
  · intro c _; rfl
  · intro c _ f _; rfl

/-! ### The same values by position

A claim states a method's effect on the state as a list of words in
field order. `program` gives the analysis's result in that form, and
`program_runs` carries `update_runs` over to it. -/

/-- A value over the state words and the method's arguments, by position. -/
inductive Pos where
  | state (i : Nat)
  | arg (i : Nat)
  | lit (n : Nat)
  | off (v : Pos) (d : Int)
  | add (a b : Pos)
  | sub (a b : Pos)
  | pick (rel : Rel) (a b t f : Pos)
  deriving DecidableEq, Repr

def place {α : Type} [DecidableEq α] (a : α) : List α → Nat
  | [] => 0
  | x :: xs => if x = a then 0 else place a xs + 1

/-- `regs` are the registers the method's arguments arrive in. -/
def Val.pos (scope : List Cell) (regs : List Nat) : Val → Option Pos
  | .cell c => if scope.contains c then some (.state (place c scope)) else none
  | .arg r => if regs.contains r then some (.arg (place r regs)) else none
  | .lit n => some (.lit n)
  | .off v d => match v.pos scope regs with
    | some v => some (.off v d)
    | none => none
  | .add a b => match a.pos scope regs, b.pos scope regs with
    | some a, some b => some (.add a b)
    | _, _ => none
  | .sub a b => match a.pos scope regs, b.pos scope regs with
    | some a, some b => some (.sub a b)
    | _, _ => none
  | .pick rel a b t f =>
    match a.pos scope regs, b.pos scope regs, t.pos scope regs, f.pos scope regs with
    | some a, some b, some t, some f => some (.pick rel a b t f)
    | _, _, _, _ => none

def Pos.eval (xs args : List W) : Pos → W
  | .state i => xs.getD i 0
  | .arg i => args.getD i 0
  | .lit n => BitVec.ofNat 64 n
  | .off v d => v.eval xs args + BitVec.ofInt 64 d
  | .add a b => a.eval xs args + b.eval xs args
  | .sub a b => a.eval xs args - b.eval xs args
  | .pick rel a b t f =>
    if rel.holds (a.eval xs args) (b.eval xs args) then t.eval xs args else f.eval xs args

def collect {α : Type} : List (Option α) → Option (List α)
  | [] => some []
  | x :: xs =>
    match x, collect xs with
    | some a, some rest => some (a :: rest)
    | _, _ => none

/-- What a method leaves in each state word, in the order of `scope`. -/
def program (self : Nat) (calls : List Int) (scope : List Cell) (regs : List Nat) (t : Tree) :
    Option (List Pos) :=
  match update self calls scope t {} with
  | some out => collect (scope.map fun c => ((out.lookup c).getD (.cell c)).pos scope regs)
  | none => none

/-- A program applied to `d` state words followed by the arguments. -/
def run (d : Nat) (code : Option (List Pos)) (all : List W) : Option (List W) :=
  code.map fun ps => ps.map fun p => p.eval (all.take d) (all.drop d)

/-- The state words of memory `m`, at the addresses memory `m0` gives them. -/
def state (rcv : W) (m0 m : Mem) (scope : List Cell) : List W :=
  scope.map fun c => m.word (c.addr rcv m0)

theorem getD_map_place {α β : Type} [DecidableEq α] (f : α → β) (d : β) :
    ∀ (l : List α) (a : α), a ∈ l → (l.map f).getD (place a l) d = f a := by
  intro l
  induction l with
  | nil => intro a h; cases h
  | cons x xs ih =>
    intro a h
    by_cases hx : x = a
    · subst hx
      simp [place]
    · have hin : a ∈ xs := by
        cases h with
        | head => exact absurd rfl hx
        | tail _ h => exact h
      simp only [place, hx, ↓reduceIte, List.map, List.getD_cons_succ]
      exact ih a hin

theorem pos_eval {scope : List Cell} {regs : List Nat} {e : Env} {rcv : W} {m : Mem} :
    ∀ {v : Val} {p : Pos}, v.pos scope regs = some p →
      p.eval (scope.map fun c => m.word (c.addr rcv m)) (regs.map e.reg) = v.eval e rcv m := by
  intro v
  induction v with
  | cell c =>
    intro p h
    simp only [Val.pos] at h
    split at h
    · rename_i hc
      cases h
      have hin : c ∈ scope := by simpa using hc
      simp only [Pos.eval, Val.eval]
      exact getD_map_place _ _ scope c hin
    · cases h
  | arg r =>
    intro p h
    simp only [Val.pos] at h
    split at h
    · rename_i hc
      cases h
      have hin : r ∈ regs := by simpa using hc
      simp only [Pos.eval, Val.eval]
      exact getD_map_place _ _ regs r hin
    · cases h
  | lit n =>
    intro p h
    simp only [Val.pos, Option.some.injEq] at h
    subst h
    rfl
  | off v d ih =>
    intro p h
    simp only [Val.pos] at h
    split at h
    · rename_i pv hv
      cases h
      simp only [Pos.eval, Val.eval, ih hv]
    · cases h
  | add a b iha ihb =>
    intro p h
    simp only [Val.pos] at h
    split at h
    · rename_i pa pb ha hb
      cases h
      simp only [Pos.eval, Val.eval, iha ha, ihb hb]
    · cases h
  | sub a b iha ihb =>
    intro p h
    simp only [Val.pos] at h
    split at h
    · rename_i pa pb ha hb
      cases h
      simp only [Pos.eval, Val.eval, iha ha, ihb hb]
    · cases h
  | pick rel a b t f iha ihb iht ihf =>
    intro p h
    simp only [Val.pos] at h
    split at h
    · rename_i pa pb pt pf ha hb ht hf
      cases h
      simp only [Pos.eval, Val.eval, iha ha, ihb hb, iht ht, ihf hf]
    · cases h

theorem collect_map {α β γ : Type} (f : α → Option β) (g : β → γ) (k : α → γ)
    (hyp : ∀ a b, f a = some b → g b = k a) :
    ∀ (l : List α) (bs : List β), collect (l.map f) = some bs → bs.map g = l.map k := by
  intro l
  induction l with
  | nil =>
    intro bs h
    simp only [List.map, collect, Option.some.injEq] at h
    subst h
    rfl
  | cons x xs ih =>
    intro bs h
    simp only [List.map, collect] at h
    split at h
    · rename_i b rest hb hrest
      cases h
      simp only [List.map, hyp x b hb, ih rest hrest]
    · cases h

/-- Every run of a method that has a program, replayed on the memory
    it started with, returns and leaves the state words as the program
    gives them from the state words at entry and the arguments. The
    premises are those of `update_runs`. -/
theorem program_runs {self : Nat} {calls : List Int} {scope : List Cell} {regs : List Nat}
    {t : Tree} {ys : List W} (sp : Nat) (e : Env) (m0 m' : Mem)
    (sep : Sep (e.reg self) m0 scope)
    (rep : Replay (Keeps (e.reg self) m0 scope) m0 (t.run sp e 0 fun _ => 8).1 m')
    (h : run scope.length (program self calls scope regs t)
      (state (e.reg self) m0 m0 scope ++ regs.map e.reg) = some ys) :
    (t.run sp e 0 fun _ => 8).2 = .ret ∧ state (e.reg self) m0 m' scope = ys := by
  simp only [run, program] at h
  split at h
  · rename_i out hu
    obtain ⟨hret, hcells⟩ := update_runs hu sp e m0 m' sep rep
    refine ⟨hret, ?_⟩
    cases hc : collect (scope.map fun c => ((out.lookup c).getD (.cell c)).pos scope regs) with
    | none => rw [hc] at h; cases h
    | some ps =>
      rw [hc] at h
      simp only [Option.map_some, Option.some.injEq] at h
      subst h
      have hlen : (state (e.reg self) m0 m0 scope).length = scope.length := by simp [state]
      have htake : (state (e.reg self) m0 m0 scope ++ regs.map e.reg).take scope.length =
          state (e.reg self) m0 m0 scope := by
        rw [← hlen]; exact List.take_left
      have hdrop : (state (e.reg self) m0 m0 scope ++ regs.map e.reg).drop scope.length =
          regs.map e.reg := by
        rw [← hlen]; exact List.drop_left
      rw [htake, hdrop]
      have hm := collect_map (fun c => ((out.lookup c).getD (.cell c)).pos scope regs)
        (fun p => p.eval (state (e.reg self) m0 m0 scope) (regs.map e.reg))
        (fun c => ((out.lookup c).getD (.cell c)).eval e (e.reg self) m0)
        (fun c p hp => pos_eval hp) scope ps hc
      rw [hm]
      exact List.map_congr_left fun c hin => hcells c hin
  · cases h

/-! ### The obligation

`Realizes` is what a linked method has to meet. It names no
instruction, no analysis and no target: a method that branches and one
that selects, one that adds in place and one that loads, adds and
stores, a build for another processor, each realizes the same `f` or
does not. `f` is the transition the source projects, a function of the
state words at entry followed by the arguments, and it is the same for
every artifact built from that source.

What the statement does depend on is the representation, which is part
of it: `scope` says where each state word is and `regs` where each
argument arrives. `program` is one way to meet the obligation, and
`realizes_of_program` is the step from one to the other. -/

/-- On every run replayed on the memory it started with, under
    separation and the called routines' contract, the method returns
    and leaves the state words as `f` gives them. -/
def Realizes (self sp : Nat) (scope : List Cell) (regs : List Nat) (t : Tree)
    (f : List W → List W) : Prop :=
  ∀ (e : Env) (m0 m' : Mem), Sep (e.reg self) m0 scope →
    Replay (Keeps (e.reg self) m0 scope) m0 (t.run sp e 0 fun _ => 8).1 m' →
    (t.run sp e 0 fun _ => 8).2 = .ret ∧
    state (e.reg self) m0 m' scope = f (state (e.reg self) m0 m0 scope ++ regs.map e.reg)

theorem realizes_of_program {self : Nat} {calls : List Int} {scope : List Cell}
    {regs : List Nat} {t : Tree} {f : List W → List W} (sp : Nat)
    (h : ∀ (e : Env) (m0 : Mem),
      run scope.length (program self calls scope regs t)
          (state (e.reg self) m0 m0 scope ++ regs.map e.reg) =
        some (f (state (e.reg self) m0 m0 scope ++ regs.map e.reg))) :
    Realizes self sp scope regs t f :=
  fun e m0 m' sep rep => program_runs sp e m0 m' sep rep (h e m0)

end HaleTrace
