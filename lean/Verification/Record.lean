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
supply: the receiver's pointers and the record words in scope share no
byte, and the routines the method calls change none of them. Neither
is proved here.

A state word is eight bytes on every target. A pointer is not: it is
eight bytes where addresses are, and four where they are 32 bits. The
width is a parameter of everything below. -/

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

/-- How wide the receiver's pointers are. A record's address is the
    pointer's bytes read as an unsigned number. -/
inductive Pointer where
  | eight
  | four
  deriving DecidableEq, Repr

def Pointer.bytes : Pointer → Nat
  | .eight => 8
  | .four => 4

/-- The pointer at an address: the low bytes of the word there. -/
def Mem.pointer (m : Mem) (p : Pointer) (a : W) : W := m.word a &&& mask p.bytes

/-- An eight-byte pointer is the word. -/
theorem Mem.pointer_eight (m : Mem) (a : W) : m.pointer .eight a = m.word a := by
  have hm : mask 8 = BitVec.allOnes 64 := by decide
  rw [Mem.pointer, Pointer.bytes, hm, BitVec.and_allOnes]

/-- Two eight-byte words that share no byte. -/
def apartW (a b : W) : Prop := 8 ≤ b - a ∧ 8 ≤ a - b

/-- An eight-byte word at `a` and a pointer at `q` that share no byte. -/
def apartP (p : Pointer) (a q : W) : Prop := 8 ≤ q - a ∧ BitVec.ofNat 64 p.bytes ≤ a - q

instance (p : Pointer) (a q : W) : Decidable (apartP p a q) := by unfold apartP; infer_instance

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

/-- The low four bytes of the word at an address are its first four bytes. -/
theorem Mem.word_low4 (m : Mem) (a : W) :
    m.word a &&& mask 4 = BitVec.ofNat 64 ((m a).toNat + (m (a+1)).toNat * 256^1 +
      (m (a+2)).toNat * 256^2 + (m (a+3)).toNat * 256^3) := by
  apply BitVec.eq_of_toNat_eq
  have h0 := (m a).isLt
  have h1 := (m (a+1)).isLt
  have h2 := (m (a+2)).isLt
  have h3 := (m (a+3)).isLt
  have h4 := (m (a+4)).isLt
  have h5 := (m (a+5)).isLt
  have h6 := (m (a+6)).isLt
  have h7 := (m (a+7)).isLt
  have hm : (mask 4).toNat = 2^32 - 1 := by decide
  rw [BitVec.toNat_and, hm, Nat.and_two_pow_sub_one_eq_mod]
  simp only [Mem.word, BitVec.toNat_ofNat]
  omega

/-- A store to a word leaves a pointer that shares no byte with it. -/
theorem Mem.pointer_write_apart (m : Mem) (p : Pointer) {a q : W} (v : W) (h : apartP p a q) :
    (m.write a 8 v).pointer p q = m.pointer p q := by
  cases p with
  | eight => exact congrArg (· &&& mask 8) (Mem.word_write_apart m v h)
  | four =>
    have hk : ∀ k : W, k < 4 → (m.write a 8 v) (q + k) = m (q + k) := by
      intro k hk
      have : ¬ ((q + k - a).toNat < 8) := by
        obtain ⟨h1, h2⟩ := h
        simp only [Pointer.bytes] at h2
        bv_omega
      simp only [Mem.write, this, ↓reduceIte]
    have h0 : (m.write a 8 v) q = m q := by simpa using hk 0 (by decide)
    simp only [Mem.pointer, Pointer.bytes, Mem.word_low4, h0, hk 1 (by decide), hk 2 (by decide),
      hk 3 (by decide)]

/-! A slot is the low bytes of a word, as a pointer is: the caller's
place for a result a method writes through an argument. A store of a
slot's width writes exactly those bytes. -/

/-- A store of a slot's width reads back as the low bytes of the value. -/
theorem Mem.pointer_write (m : Mem) (p : Pointer) (q v : W) :
    (m.write q p.bytes v).pointer p q = v &&& mask p.bytes := by
  cases p with
  | eight => exact congrArg (· &&& mask 8) (Mem.word_write m q v)
  | four =>
    have h : ∀ k : W, k < 4 → (m.write q 4 v) (q + k) = byteOf v k.toNat := by
      intro k hk
      have e : q + k - q = k := by bv_omega
      have hk' : k.toNat < 4 := by bv_omega
      simp only [Mem.write, e, hk', ↓reduceIte]
    have h0 : (m.write q 4 v) q = byteOf v 0 := by simpa using h 0 (by decide)
    simp only [Mem.pointer, Pointer.bytes, Mem.word_low4, h0, h 1 (by decide), h 2 (by decide),
      h 3 (by decide)]
    apply BitVec.eq_of_toNat_eq
    have hv := v.isLt
    have hm : (mask 4).toNat = 2^32 - 1 := by decide
    rw [BitVec.toNat_and, hm, Nat.and_two_pow_sub_one_eq_mod]
    simp [byteOf]
    omega

/-- A store to a slot leaves a word that shares no byte with it. -/
theorem Mem.word_write_slot_apart (m : Mem) (p : Pointer) {a q : W} (v : W)
    (h : apartP p a q) : (m.write q p.bytes v).word a = m.word a := by
  have hk : ∀ k : W, k < 8 → (m.write q p.bytes v) (a + k) = m (a + k) := by
    intro k hk
    have : ¬ ((a + k - q).toNat < p.bytes) := by
      obtain ⟨h1, h2⟩ := h
      cases p <;> simp only [Pointer.bytes] at h2 ⊢ <;> bv_omega
    simp only [Mem.write, this, ↓reduceIte]
  have h0 : (m.write q p.bytes v) a = m a := by simpa using hk 0 (by decide)
  simp only [Mem.word, h0, hk 1 (by decide), hk 2 (by decide), hk 3 (by decide), hk 4 (by decide),
    hk 5 (by decide), hk 6 (by decide), hk 7 (by decide)]

/-- Two slots that share no byte: `p` bytes at `a` and `p'` bytes at
    `b`. Two words are the case of two eight-byte slots, and a word
    and a pointer the case of one. -/
def apartQ (p : Pointer) (a : W) (p' : Pointer) (b : W) : Prop :=
  BitVec.ofNat 64 p.bytes ≤ b - a ∧ BitVec.ofNat 64 p'.bytes ≤ a - b

instance (p : Pointer) (a : W) (p' : Pointer) (b : W) : Decidable (apartQ p a p' b) := by
  unfold apartQ; infer_instance

theorem apartQ_symm {p p' : Pointer} {a b : W} (h : apartQ p a p' b) : apartQ p' b p a :=
  ⟨h.2, h.1⟩

theorem apartQ_words {a b : W} : apartQ .eight a .eight b ↔ apartW a b := Iff.rfl

theorem apartQ_pointer {p : Pointer} {a q : W} : apartQ .eight a p q ↔ apartP p a q := Iff.rfl

/-- The low bytes of a slot's word are its first bytes: each byte of a
    slot is a byte of memory at its address. Two memories that agree
    on a slot's bytes agree on the slot. -/
theorem Mem.pointer_congr (m m' : Mem) (p : Pointer) (q : W)
    (h : ∀ k : W, k.toNat < p.bytes → m' (q + k) = m (q + k)) :
    m'.pointer p q = m.pointer p q := by
  have h0 : m' q = m q := by simpa using h 0 (by cases p <;> decide)
  cases p with
  | eight =>
    have hk : ∀ k : W, k < 8 → m' (q + k) = m (q + k) := fun k hk => h k (by
      simp only [Pointer.bytes]; bv_omega)
    simp only [Mem.pointer, Mem.word, h0, hk 1 (by decide), hk 2 (by decide), hk 3 (by decide),
      hk 4 (by decide), hk 5 (by decide), hk 6 (by decide), hk 7 (by decide)]
  | four =>
    have hk : ∀ k : W, k < 4 → m' (q + k) = m (q + k) := fun k hk => h k (by
      simp only [Pointer.bytes]; bv_omega)
    simp only [Mem.pointer, Pointer.bytes, Mem.word_low4, h0, hk 1 (by decide), hk 2 (by decide),
      hk 3 (by decide)]

/-- A store to one slot leaves another that shares no byte with it. -/
theorem Mem.pointer_write_apartQ (m : Mem) {p p' : Pointer} {a b : W} (v : W)
    (h : apartQ p a p' b) : (m.write a p.bytes v).pointer p' b = m.pointer p' b := by
  refine Mem.pointer_congr m _ p' b fun k hk => ?_
  have : ¬ ((b + k - a).toNat < p.bytes) := by
    obtain ⟨h1, h2⟩ := h
    cases p <;> cases p' <;> simp only [Pointer.bytes] at h1 h2 hk ⊢ <;> bv_omega
  simp only [Mem.write, this, ↓reduceIte]

/-- A state word: the receiver's own word at `off`, or the word at
    `inner` in the record that the receiver's pointer at `field`
    refers to. -/
inductive Cell where
  | direct (off : Int)
  | behind (field inner : Int)
  deriving DecidableEq, Repr

/-- The receiver's pointer a cell is reached through, if it has one. -/
def Cell.through : Cell → Option Int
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
  | given (r : Nat) (d : Int)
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

/-- What a load of `bytes` bytes is, when the analysis follows it: all
    eight bytes of a state word in scope, or the whole of one of the
    receiver's pointers to a record that has a state word in scope. -/
def Heap.meaning (h : Heap) (p : Pointer) (self : Nat) (scope : List Cell) (a : Term)
    (bytes : Nat) : Option Meaning :=
  match h.cellAt self a with
  | some c =>
    if scope.contains c then (if bytes == 8 then some (.value (h.read c)) else none)
    else match c with
      | .direct f =>
        if bytes == p.bytes && scope.any (fun d => d.through == some f) then some (.pointer f)
        else none
      | .behind _ _ => none
  | none => none

/-- Two outcomes that leave every state word in scope with one value. -/
def agreed (scope : List Cell) (y n : List (Cell × Val)) : Option (List (Cell × Val)) :=
  if scope.all (fun k => (y.lookup k).getD (.cell k) == (n.lookup k).getD (.cell k)) then
    some (scope.map fun k => (k, (y.lookup k).getD (.cell k)))
  else none

/-- The value each record word in scope holds when the method returns.
    `p` is the width of the receiver's pointers, `self` the register
    the receiver arrives in and `calls` the routines the method may
    call.

    A load that is neither a record pointer nor a record word in scope
    is not followed: its value has no meaning, and a test or a store
    that uses it is refused. Every store has to be a whole word, of a
    followed value, to a record word in scope. A test either compares
    two followed values as whole words, or is one whose two outcomes
    leave every state word with the same value, so that it does not
    matter what it compared. -/
def update (p : Pointer) (self : Nat) (calls : List Int) (scope : List Cell) :
    Tree → Heap → Option (List (Cell × Val))
  | .ret _, h => some (scope.map fun c => (c, h.read c))
  | .halt, _ => none
  | .stuck _, _ => none
  | .branch c yes no, h =>
    match update p self calls scope yes h, update p self calls scope no h with
    | some y, some n =>
      match (if c.bytes == 8 then h.val c.a else none), h.val c.b with
      | some a, some b =>
        some (scope.map fun k =>
          let yv := (y.lookup k).getD (.cell k)
          let nv := (n.lookup k).getD (.cell k)
          (k, if yv == nv then yv else .pick c.rel a b yv nv))
      | _, _ => agreed scope y n
    | _, _ => none
  | .step e rest, h =>
    let next := {h with site := h.site+1}
    match e with
    | .load a bytes =>
      match h.meaning p self scope a bytes with
      | some x => update p self calls scope rest {next with meanings := (h.site, x) :: h.meanings}
      | none => update p self calls scope rest next
    | .store a bytes v =>
      match h.cellAt self a, h.val v with
      | some c, some x =>
        if bytes == 8 && scope.contains c then
          update p self calls scope rest {next with cells := (c, x) :: h.cells}
        else none
      | _, _ => none
    | .call target _ _ =>
      if calls.contains target then update p self calls scope rest next else none

/-! ### What that means on a run with a memory -/

/-- The address of a state word, with the pointers as memory `m` holds them. -/
def Cell.addr (p : Pointer) (self : W) (m : Mem) : Cell → W
  | .direct o => self + BitVec.ofInt 64 o
  | .behind f i => m.pointer p (self + BitVec.ofInt 64 f) + BitVec.ofInt 64 i

def Rel.holds : Rel → W → W → Bool
  | .eq, a, b => a == b
  | .lt, a, b => a.slt b
  | .le, a, b => a.sle b

/-- A value, with the record words as memory `m` holds them. -/
def Val.eval (p : Pointer) (e : Env) (self : W) (m : Mem) : Val → W
  | .cell c => m.word (c.addr p self m)
  | .arg r => e.reg r
  | .lit n => BitVec.ofNat 64 n
  | .off v d => v.eval p e self m + BitVec.ofInt 64 d
  | .add a b => a.eval p e self m + b.eval p e self m
  | .sub a b => a.eval p e self m - b.eval p e self m
  | .pick rel a b t f =>
    if rel.holds (a.eval p e self m) (b.eval p e self m) then t.eval p e self m
    else f.eval p e self m
  | .given r d => m.word (e.reg r + BitVec.ofInt 64 d)

/-- Separation. The state words in scope share no byte with each
    other or with the receiver's pointers to the records among them. -/
structure Sep (p : Pointer) (rcv : W) (m : Mem) (scope : List Cell) : Prop where
  cells : ∀ c ∈ scope, ∀ d ∈ scope, c ≠ d → apartW (c.addr p rcv m) (d.addr p rcv m)
  fields : ∀ c ∈ scope, ∀ d ∈ scope, ∀ f, d.through = some f →
    apartP p (c.addr p rcv m) (rcv + BitVec.ofInt 64 f)

/-- What a called routine has to leave alone: the state words in scope
    and the receiver's pointers to the records among them. -/
def Keeps (p : Pointer) (self : W) (m0 : Mem) (scope : List Cell) (m m' : Mem) : Prop :=
  ∀ c ∈ scope,
    (∀ f, c.through = some f →
      m'.pointer p (self + BitVec.ofInt 64 f) = m.pointer p (self + BitVec.ofInt 64 f)) ∧
    m'.word (c.addr p self m0) = m.word (c.addr p self m0)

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
structure Track (p : Pointer) (rcv : W) (scope : List Cell) (e : Env) (m0 m : Mem) (h : Heap)
    (w : Nat → Nat) : Prop where
  early : ∀ s x, h.meanings.lookup s = some x → s < h.site
  pointer : ∀ s f, h.meanings.lookup s = some (.pointer f) →
    w s = p.bytes ∧ e.oracle s &&& mask p.bytes = m0.pointer p (rcv + BitVec.ofInt 64 f)
  value : ∀ s v, h.meanings.lookup s = some (.value v) →
    w s = 8 ∧ e.oracle s = v.eval p e rcv m0
  cells : ∀ c ∈ scope, m.word (c.addr p rcv m0) = (h.read c).eval p e rcv m0
  fields : ∀ c ∈ scope, ∀ f, c.through = some f →
    m.pointer p (rcv + BitVec.ofInt 64 f) = m0.pointer p (rcv + BitVec.ofInt 64 f)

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

theorem val_eval {p : Pointer} {self : Nat} {scope : List Cell} {sp : Nat} {e : Env}
    {m0 m : Mem} {h : Heap} {w : Nat → Nat} (tr : Track p (e.reg self) scope e m0 m h w) :
    ∀ {t : Term} {v : Val}, h.val t = some v → t.eval sp w e = v.eval p e (e.reg self) m0 := by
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

theorem cell_addr {p : Pointer} {self : Nat} {scope : List Cell} {sp : Nat} {e : Env}
    {m0 m : Mem} {h : Heap} {w : Nat → Nat} (tr : Track p (e.reg self) scope e m0 m h w) :
    ∀ {t : Term} {c : Cell}, h.cellAt self t = some c →
      t.eval sp w e = c.addr p (e.reg self) m0 := by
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
        simp [Term.eval, Cell.addr, hw, ho]
      · cases hc
    | plus b d =>
      cases b with
      | read s =>
        simp only at hc
        split at hc
        · rename_i f hf
          cases hc
          obtain ⟨hw, ho⟩ := tr.pointer s _ hf
          simp [Term.eval, Cell.addr, hw, ho]
        · cases hc
      | _ => simp at hc
    | _ => simp at hc

/-- One more event that the analysis does not follow. -/
theorem Track.next {p : Pointer} {self : W} {scope : List Cell} {e : Env} {m0 m : Mem}
    {h : Heap} {w : Nat → Nat} (tr : Track p self scope e m0 m h w) (k : Nat) :
    Track p self scope e m0 m {h with site := h.site+1}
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
theorem Track.memory {p : Pointer} {self : W} {scope : List Cell} {e : Env} {m0 m m' : Mem}
    {h : Heap} {w : Nat → Nat} (tr : Track p self scope e m0 m h w)
    (hc : ∀ c ∈ scope, m'.word (c.addr p self m0) = m.word (c.addr p self m0))
    (hf : ∀ c ∈ scope, ∀ f, c.through = some f →
      m'.pointer p (self + BitVec.ofInt 64 f) = m.pointer p (self + BitVec.ofInt 64 f)) :
    Track p self scope e m0 m' h w :=
  ⟨tr.early, tr.pointer, tr.value, fun c hin => (hc c hin).trans (tr.cells c hin),
    fun c hin f hp => (hf c hin f hp).trans (tr.fields c hin f hp)⟩

/-- A load of `k` bytes that the analysis follows. -/
theorem Track.learn {p : Pointer} {self : W} {scope : List Cell} {e : Env} {m0 m : Mem}
    {h : Heap} {w : Nat → Nat} (tr : Track p self scope e m0 m h w) (x : Meaning) (k : Nat)
    (hp : ∀ f, x = .pointer f → k = p.bytes ∧
      e.oracle h.site &&& mask p.bytes = m0.pointer p (self + BitVec.ofInt 64 f))
    (hv : ∀ v, x = .value v → k = 8 ∧ e.oracle h.site = v.eval p e self m0) :
    Track p self scope e m0 m {h with site := h.site+1, meanings := (h.site, x) :: h.meanings}
      (fun s => if s = h.site then k else w s) := by
  have base := tr.next k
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
      exact ⟨by simp [(hp f rfl).1], (hp f rfl).2⟩
    · exact base.pointer s f hs
  · intro s v hs
    simp only [List.lookup] at hs
    split at hs
    · rename_i heq
      have : s = h.site := by simpa using heq
      subst this
      cases hs
      exact ⟨by simp [(hv v rfl).1], (hv v rfl).2⟩
    · exact base.value s v hs

theorem rel_holds {sp : Nat} {w : Nat → Nat} {e : Env} {c : Test} (hb : c.bytes = 8) :
    c.holds sp w e = c.rel.holds (c.a.eval sp w e) (c.b.eval sp w e) := by
  rw [Test.holds, hb, test_eight]

theorem join_eval (p : Pointer) (e : Env) (rcv : W) (m : Mem) (rel : Rel) (a b yv nv : Val) :
    (if yv == nv then yv else Val.pick rel a b yv nv).eval p e rcv m =
      if rel.holds (a.eval p e rcv m) (b.eval p e rcv m) then yv.eval p e rcv m
      else nv.eval p e rcv m := by
  by_cases heq : (yv == nv) = true
  · have := eq_of_beq heq
    subst this
    simp
  · have hf : (yv == nv) = false := by simpa using heq
    rw [hf]
    simp only [Bool.false_eq_true, ↓reduceIte, Val.eval]

/-- A method the analysis accepts returns on every run. -/
theorem update_returns (p : Pointer) (self : Nat) (calls : List Int) (scope : List Cell)
    (sp : Nat) (e : Env) :
    ∀ (t : Tree) (h : Heap) (out : List (Cell × Val)) (site : Nat) (w : Nat → Nat),
      update p self calls scope t h = some out → (t.run sp e site w).2 = .ret := by
  intro t
  induction t with
  | ret _ => intros; rfl
  | halt => intro h out site w hu; simp [update] at hu
  | stuck pc => intro h out site w hu; simp [update] at hu
  | branch c yes no ihy ihn =>
    intro h out site w hu
    cases hy : update p self calls scope yes h with
    | none => simp [update, hy] at hu
    | some y =>
      cases hn : update p self calls scope no h with
      | none => simp [update, hy, hn] at hu
      | some n =>
        simp only [Tree.run]
        by_cases hh : c.holds sp w e = true
        · simp only [hh, ↓reduceIte]
          exact ihy h _ site w hy
        · simp only [hh]
          exact ihn h _ site w hn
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
theorem update_sound (p : Pointer) (self : Nat) (calls : List Int) (scope : List Cell)
    (sp : Nat) (e : Env) (m0 : Mem) (sep : Sep p (e.reg self) m0 scope) :
    ∀ (t : Tree) (h : Heap) (out : List (Cell × Val)) (m : Mem) (w : Nat → Nat),
      update p self calls scope t h = some out → Track p (e.reg self) scope e m0 m h w →
      ∀ m', Replay (Keeps p (e.reg self) m0 scope) m (t.run sp e h.site w).1 m' →
        ∀ c ∈ scope, m'.word (c.addr p (e.reg self) m0) =
          ((out.lookup c).getD (.cell c)).eval p e (e.reg self) m0 := by
  intro t
  induction t with
  | halt => intro h out m w hu; simp [update] at hu
  | stuck pc => intro h out m w hu; simp [update] at hu
  | ret _ =>
    intro h out m w hu tr m' rep c hin
    simp only [update, Option.some.injEq] at hu
    subst hu
    cases rep
    rw [lookup_map_self _ scope c hin]
    exact tr.cells c hin
  | branch t yes no ihy ihn =>
    intro h out m w hu tr m' rep c hin
    cases hy : update p self calls scope yes h with
    | none => simp [update, hy] at hu
    | some y =>
      cases hn : update p self calls scope no h with
      | none => simp [update, hy, hn] at hu
      | some n =>
        simp only [update, hy, hn] at hu
        simp only [Tree.run] at rep
        split at hu
        · rename_i a b ha hb
          have hbytes : t.bytes = 8 := by
            by_cases h8 : t.bytes = 8
            · exact h8
            · simp [h8] at ha
          have ha : h.val t.a = some a := by simpa [hbytes] using ha
          simp only [Option.some.injEq] at hu
          subst hu
          rw [lookup_map_self _ scope c hin]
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
        · -- The test is not followed, and it does not matter: both
          -- outcomes leave this word with the same value.
          unfold agreed at hu
          split at hu
          · rename_i hall
            simp only [Option.some.injEq] at hu
            subst hu
            rw [lookup_map_self _ scope c hin]
            simp only [Option.getD_some]
            have same : (y.lookup c).getD (.cell c) = (n.lookup c).getD (.cell c) :=
              eq_of_beq (List.all_eq_true.mp hall c hin)
            by_cases hh : t.holds sp w e = true
            · simp only [hh, ↓reduceIte] at rep
              exact ihy h y m w hy tr m' rep c hin
            · have hf : t.holds sp w e = false := by simpa using hh
              simp only [hf, Bool.false_eq_true, ↓reduceIte] at rep
              rw [same]
              exact ihn h n m w hn tr m' rep c hin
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
          refine ih _ out m _ hu (tr.learn x bytes ?_ ?_) m' hrest c hin
          · intro f hf
            subst hf
            simp only [Heap.meaning] at hx
            split at hx
            · rename_i k hk
              split at hx
              · split at hx <;> cases hx
              · split at hx
                · split at hx
                  · rename_i hcond
                    cases hx
                    simp only [Bool.and_eq_true, beq_iff_eq] at hcond
                    obtain ⟨hb, hany⟩ := hcond
                    subst hb
                    obtain ⟨d, hd, hdf⟩ := List.any_eq_true.mp hany
                    have hdf : d.through = some f := by simpa using hdf
                    refine ⟨rfl, ?_⟩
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
                split at hx
                · rename_i hb
                  have hb : bytes = 8 := by simpa using hb
                  subst hb
                  cases hx
                  have hkin : k ∈ scope := by simpa using hcon
                  rw [mask_eight, mask_eight] at hval
                  refine ⟨rfl, ?_⟩
                  rw [hval, cell_addr tr hk]
                  exact tr.cells k hkin
                · cases hx
              · split at hx
                · split at hx <;> cases hx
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
              rw [Mem.pointer_write_apart _ _ _ (sep.fields k hkin d hd f hf)]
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
theorem update_runs {p : Pointer} {self : Nat} {calls : List Int} {scope : List Cell} {t : Tree}
    {out : List (Cell × Val)} (hu : update p self calls scope t {} = some out) (sp : Nat)
    (e : Env) (m0 m' : Mem) (sep : Sep p (e.reg self) m0 scope)
    (rep : Replay (Keeps p (e.reg self) m0 scope) m0 (t.run sp e 0 fun _ => 8).1 m') :
    (t.run sp e 0 fun _ => 8).2 = .ret ∧
    ∀ c ∈ scope, m'.word (c.addr p (e.reg self) m0) =
      ((out.lookup c).getD (.cell c)).eval p e (e.reg self) m0 := by
  refine ⟨update_returns p self calls scope sp e t {} out 0 _ hu, ?_⟩
  refine update_sound p self calls scope sp e m0 sep t {} out m0 _ hu ?_ m' rep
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
  | .given _ _ => none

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
def program (p : Pointer) (self : Nat) (calls : List Int) (scope : List Cell) (regs : List Nat)
    (t : Tree) : Option (List Pos) :=
  match update p self calls scope t {} with
  | some out => collect (scope.map fun c => ((out.lookup c).getD (.cell c)).pos scope regs)
  | none => none

/-- A program applied to `d` state words followed by the arguments. -/
def run (d : Nat) (code : Option (List Pos)) (all : List W) : Option (List W) :=
  code.map fun ps => ps.map fun p => p.eval (all.take d) (all.drop d)

/-- The state words of memory `m`, at the addresses memory `m0` gives them. -/
def state (p : Pointer) (rcv : W) (m0 m : Mem) (scope : List Cell) : List W :=
  scope.map fun c => m.word (c.addr p rcv m0)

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

theorem pos_eval {q : Pointer} {scope : List Cell} {regs : List Nat} {e : Env} {rcv : W}
    {m : Mem} :
    ∀ {v : Val} {p : Pos}, v.pos scope regs = some p →
      p.eval (scope.map fun c => m.word (c.addr q rcv m)) (regs.map e.reg) =
        v.eval q e rcv m := by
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
  | given r d => intro p h; simp only [Val.pos] at h; cases h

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
theorem program_runs {p : Pointer} {self : Nat} {calls : List Int} {scope : List Cell}
    {regs : List Nat} {t : Tree} {ys : List W} (sp : Nat) (e : Env) (m0 m' : Mem)
    (sep : Sep p (e.reg self) m0 scope)
    (rep : Replay (Keeps p (e.reg self) m0 scope) m0 (t.run sp e 0 fun _ => 8).1 m')
    (h : run scope.length (program p self calls scope regs t)
      (state p (e.reg self) m0 m0 scope ++ regs.map e.reg) = some ys) :
    (t.run sp e 0 fun _ => 8).2 = .ret ∧ state p (e.reg self) m0 m' scope = ys := by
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
      have hlen : (state p (e.reg self) m0 m0 scope).length = scope.length := by simp [state]
      have htake : (state p (e.reg self) m0 m0 scope ++ regs.map e.reg).take scope.length =
          state p (e.reg self) m0 m0 scope := by
        rw [← hlen]; exact List.take_left
      have hdrop : (state p (e.reg self) m0 m0 scope ++ regs.map e.reg).drop scope.length =
          regs.map e.reg := by
        rw [← hlen]; exact List.drop_left
      rw [htake, hdrop]
      have hm := collect_map (fun c => ((out.lookup c).getD (.cell c)).pos scope regs)
        (fun q => q.eval (state p (e.reg self) m0 m0 scope) (regs.map e.reg))
        (fun c => ((out.lookup c).getD (.cell c)).eval p e (e.reg self) m0)
        (fun c q hq => pos_eval hq) scope ps hc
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
of it: `p` says how wide the receiver's pointers are, `scope` where
each state word is and `regs` where each argument arrives. `program` is one way to meet the obligation, and
`realizes_of_program` is the step from one to the other. -/

/-- On every run replayed on the memory it started with, under
    separation and the called routines' contract, the method returns
    and leaves the state words as `f` gives them. -/
def Realizes (p : Pointer) (self sp : Nat) (scope : List Cell) (regs : List Nat) (t : Tree)
    (f : List W → List W) : Prop :=
  ∀ (e : Env) (m0 m' : Mem), Sep p (e.reg self) m0 scope →
    Replay (Keeps p (e.reg self) m0 scope) m0 (t.run sp e 0 fun _ => 8).1 m' →
    (t.run sp e 0 fun _ => 8).2 = .ret ∧
    state p (e.reg self) m0 m' scope = f (state p (e.reg self) m0 m0 scope ++ regs.map e.reg)

theorem realizes_of_program {p : Pointer} {self : Nat} {calls : List Int} {scope : List Cell}
    {regs : List Nat} {t : Tree} {f : List W → List W} (sp : Nat)
    (h : ∀ (e : Env) (m0 : Mem),
      run scope.length (program p self calls scope regs t)
          (state p (e.reg self) m0 m0 scope ++ regs.map e.reg) =
        some (f (state p (e.reg self) m0 m0 scope ++ regs.map e.reg))) :
    Realizes p self sp scope regs t f :=
  fun e m0 m' sep rep => program_runs sp e m0 m' sep rep (h e m0)

end HaleTrace

namespace HaleTrace

/-! ### A method of a child locus, in its parent's words

A parent holds a pointer to a child locus, and the child's signed
words are state of the parent too. A method of the child runs with the
child as its receiver and knows nothing of the parent. `update_frame`
is what makes its proof usable there: a run the analysis accepts
stores only to its own state words, so a word that shares no byte with
them, and that the called routines keep, is as it was. -/

/-- A run of an accepted method leaves alone every word that shares no
    byte with its state words and that its calls keep. -/
theorem update_frame (p : Pointer) (self : Nat) (calls : List Int) (scope : List Cell)
    (sp : Nat) (e : Env) (m0 : Mem) (sep : Sep p (e.reg self) m0 scope)
    (keep : Mem → Mem → Prop) (b : W)
    (away : ∀ c ∈ scope, apartW (c.addr p (e.reg self) m0) b)
    (kept : ∀ m₁ m₂, keep m₁ m₂ → Keeps p (e.reg self) m0 scope m₁ m₂ ∧ m₂.word b = m₁.word b) :
    ∀ (t : Tree) (h : Heap) (out : List (Cell × Val)) (m : Mem) (w : Nat → Nat),
      update p self calls scope t h = some out → Track p (e.reg self) scope e m0 m h w →
      ∀ m', Replay keep m (t.run sp e h.site w).1 m' → m'.word b = m.word b := by
  intro t
  induction t with
  | halt => intro h out m w hu; simp [update] at hu
  | stuck pc => intro h out m w hu; simp [update] at hu
  | ret _ =>
    intro h out m w _ _ m' rep
    cases rep
    rfl
  | branch t yes no ihy ihn =>
    intro h out m w hu tr m' rep
    cases hy : update p self calls scope yes h with
    | none => simp [update, hy] at hu
    | some y =>
      cases hn : update p self calls scope no h with
      | none => simp [update, hy, hn] at hu
      | some n =>
        simp only [Tree.run] at rep
        by_cases hh : t.holds sp w e = true
        · simp only [hh, ↓reduceIte] at rep
          exact ihy h y m w hy tr m' rep
        · have hf : t.holds sp w e = false := by simpa using hh
          simp only [hf, Bool.false_eq_true, ↓reduceIte] at rep
          exact ihn h n m w hn tr m' rep
  | step ev rest ih =>
    intro h out m w hu tr m' rep
    cases ev with
    | load a bytes =>
      simp only [Tree.run, Event.did, Event.width] at rep
      cases rep with
      | load hval hrest =>
        simp only [update] at hu
        split at hu
        · rename_i x hx
          refine ih _ out m _ hu (tr.learn x bytes ?_ ?_) m' hrest
          · intro f hf
            subst hf
            simp only [Heap.meaning] at hx
            split at hx
            · rename_i k hk
              split at hx
              · split at hx <;> cases hx
              · split at hx
                · split at hx
                  · rename_i hcond
                    cases hx
                    simp only [Bool.and_eq_true, beq_iff_eq] at hcond
                    obtain ⟨hb, hany⟩ := hcond
                    subst hb
                    obtain ⟨d, hd, hdf⟩ := List.any_eq_true.mp hany
                    have hdf : d.through = some f := by simpa using hdf
                    refine ⟨rfl, ?_⟩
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
                split at hx
                · rename_i hb
                  have hb : bytes = 8 := by simpa using hb
                  subst hb
                  cases hx
                  have hkin : k ∈ scope := by simpa using hcon
                  rw [mask_eight, mask_eight] at hval
                  refine ⟨rfl, ?_⟩
                  rw [hval, cell_addr tr hk]
                  exact tr.cells k hkin
                · cases hx
              · split at hx
                · split at hx <;> cases hx
                · cases hx
            · cases hx
        · exact ih _ out m _ hu (tr.next bytes) m' hrest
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
            have tr' : Track p (e.reg self) scope e m0
                (m.write (k.addr p (e.reg self) m0) 8 (x.eval p e (e.reg self) m0))
                {h with site := h.site+1, cells := (k, x) :: h.cells}
                (fun s => if s = h.site then 8 else w s) := by
              refine ⟨base.early, base.pointer, base.value, ?_, ?_⟩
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
                rw [Mem.pointer_write_apart _ _ _ (sep.fields k hkin d hd f hf)]
                exact tr.fields d hd f hf
            rw [ih _ out _ _ hu tr' m' hrest, Mem.word_write_apart _ _ (away k hkin)]
          · cases hu
        · cases hu
    | call target args passed =>
      simp only [Tree.run, Event.did, Event.width] at rep
      cases rep with
      | call hkeep hrest =>
        simp only [update] at hu
        split at hu
        · have both := kept _ _ hkeep
          have step := ih _ out _ _ hu
            ((tr.next 8).memory (fun d hd => (both.1 d hd).2) (fun d hd f hf => (both.1 d hd).1 f hf))
            m' hrest
          rw [step, both.2]
        · cases hu

/-- A replay under one contract is a replay under any contract it implies. -/
theorem Replay.mono {keep keep' : Mem → Mem → Prop} (weaker : ∀ m m₁, keep m m₁ → keep' m m₁) :
    ∀ {m m' : Mem} {ds : List Did}, Replay keep m ds m' → Replay keep' m ds m' := by
  intro m m' ds rep
  induction rep with
  | done => exact .done _
  | load v _ ih => exact .load v ih
  | store _ ih => exact .store ih
  | call k _ ih => exact .call (weaker _ _ k) ih

/-- A child's own words as its parent sees them: the words at the same
    offsets behind the parent's pointer to the child. A child's method
    is read with the child as its receiver and its scope as words of
    its own, `direct`. -/
def scalar (scope : List Cell) : Prop := ∀ c ∈ scope, ∃ g, c = .direct g

/-- The same as a decision on the scope. -/
def direct (scope : List Cell) : Bool :=
  scope.all fun c => match c with
    | .direct _ => true
    | .behind _ _ => false

theorem scalar_of_direct {scope : List Cell} (h : direct scope = true) : scalar scope := by
  intro c hc
  have one := List.all_eq_true.mp h c hc
  cases c with
  | direct g => exact ⟨g, rfl⟩
  | behind f i => simp at one

/-- A method of a child locus, in its parent's words. The parent at `P`
    points to the child at `field`, and the child arrives in `self`.
    The parent's state `S` holds the child's words `C` behind that
    pointer, and whatever else it has. Under the parent's separation,
    and with calls that keep the parent's state, a run the analysis
    accepts for the child returns, leaves the child's words as the
    analysis gives them, and leaves the rest of the parent's state as
    it was. -/
theorem under_runs {p : Pointer} {self : Nat} {calls : List Int} {S C : List Cell} {t : Tree}
    {out : List (Cell × Val)} {field : Int}
    (hu : update p self calls C t {} = some out) (own : scalar C)
    (inside : ∀ g, .direct g ∈ C → .behind field g ∈ S)
    (sp : Nat) (e : Env) (P : W) (m0 m' : Mem)
    (child : e.reg self = m0.pointer p (P + BitVec.ofInt 64 field))
    (sep : Sep p P m0 S)
    (rep : Replay (Keeps p P m0 S) m0 (t.run sp e 0 fun _ => 8).1 m') :
    (t.run sp e 0 fun _ => 8).2 = .ret ∧
    (∀ g, .direct g ∈ C → m'.word ((Cell.behind field g).addr p P m0) =
      ((out.lookup (.direct g)).getD (.cell (.direct g))).eval p e (e.reg self) m0) ∧
    (∀ d ∈ S, (∀ g, .direct g ∈ C → d ≠ .behind field g) →
      m'.word (d.addr p P m0) = m0.word (d.addr p P m0)) := by
  -- A child's word is where the parent's cell for it is.
  have place : ∀ g, (Cell.direct g).addr p (e.reg self) m0 = (Cell.behind field g).addr p P m0 := by
    intro g
    simp only [Cell.addr, child]
  have csep : Sep p (e.reg self) m0 C := by
    refine ⟨?_, ?_⟩
    · intro c hc d hd ne
      obtain ⟨g, rfl⟩ := own c hc
      obtain ⟨g', rfl⟩ := own d hd
      rw [place, place]
      exact sep.cells _ (inside g hc) _ (inside g' hd) (by
        intro same
        apply ne
        cases same
        rfl)
    · intro c _ d hd f hf
      obtain ⟨g', rfl⟩ := own d hd
      simp [Cell.through] at hf
  have ckeeps : ∀ m m₁, Keeps p P m0 S m m₁ → Keeps p (e.reg self) m0 C m m₁ := by
    intro m m₁ k c hc
    obtain ⟨g, rfl⟩ := own c hc
    refine ⟨?_, ?_⟩
    · intro f hf
      simp [Cell.through] at hf
    · rw [place]
      exact (k _ (inside g hc)).2
  obtain ⟨hret, hcells⟩ := update_runs hu sp e m0 m' csep (rep.mono ckeeps)
  refine ⟨hret, ?_, ?_⟩
  · intro g hg
    rw [← place]
    exact hcells _ hg
  · intro d hd other
    refine update_frame p self calls C sp e m0 csep (Keeps p P m0 S) (d.addr p P m0) ?_ ?_
      t {} out m0 _ hu ?_ m' rep
    · intro c hc
      obtain ⟨g, rfl⟩ := own c hc
      rw [place]
      exact sep.cells _ (inside g hc) d hd (Ne.symm (other g hc))
    · intro m₁ m₂ k
      exact ⟨ckeeps _ _ k, (k d hd).2⟩
    · refine ⟨?_, ?_, ?_, ?_, ?_⟩
      · intro s x hs; simp [List.lookup] at hs
      · intro s f hs; simp [List.lookup] at hs
      · intro s v hs; simp [List.lookup] at hs
      · intro c _; rfl
      · intro c _ f _; rfl

/-! ### The same, by position

A claim over the parent states what a method does to the parent's
state words in field order. `under` puts a child's program in that
form: the child's word `i` is the parent's word `at_[i]`, and the
parent's other words stay. `realizes_under_of_program` carries
`under_runs` over to it. -/

/-- A value over a child's words, over its parent's. -/
def Pos.under (at_ : List Nat) : Pos → Pos
  | .state i => match at_[i]? with
    | some j => .state j
    | none => .lit 0
  | .arg i => .arg i
  | .lit n => .lit n
  | .off v d => .off (v.under at_) d
  | .add a b => .add (a.under at_) (b.under at_)
  | .sub a b => .sub (a.under at_) (b.under at_)
  | .pick rel a b t f => .pick rel (a.under at_) (b.under at_) (t.under at_) (f.under at_)

theorem Pos.under_eval (at_ : List Nat) (xs args : List W) :
    ∀ q : Pos, (q.under at_).eval xs args = q.eval (at_.map fun j => xs.getD j 0) args := by
  intro q
  induction q with
  | state i =>
    simp only [Pos.under]
    cases h : at_[i]? with
    | none => simp [Pos.eval, List.getD, h]
    | some j => simp [Pos.eval, List.getD, h]
  | arg i => rfl
  | lit n => rfl
  | off v d ih => simp only [Pos.under, Pos.eval, ih]
  | add a b iha ihb => simp only [Pos.under, Pos.eval, iha, ihb]
  | sub a b iha ihb => simp only [Pos.under, Pos.eval, iha, ihb]
  | pick rel a b t f iha ihb iht ihf => simp only [Pos.under, Pos.eval, iha, ihb, iht, ihf]

/-- A child's program as a program over its parent's `d` words. -/
def under (d : Nat) (at_ : List Nat) (code : Option (List Pos)) : Option (List Pos) :=
  code.map fun ps => (List.range d).map fun j =>
    if at_.contains j then (ps.getD (place j at_) (.lit 0)).under at_ else .state j

/-- What a method of a child locus owes its parent. The parent at `P`
    points to the child at `field`, and the child arrives in `self`.
    On every run replayed on the memory it started with, under the
    parent's separation and with calls that keep the parent's state,
    the method returns and leaves the parent's state words as `F` gives
    them. It names no instruction, like `Realizes`. -/
def RealizesUnder (p : Pointer) (field : Int) (S : List Cell) (self sp : Nat) (regs : List Nat)
    (t : Tree) (F : List W → List W) : Prop :=
  ∀ (e : Env) (P : W) (m0 m' : Mem), e.reg self = m0.pointer p (P + BitVec.ofInt 64 field) →
    Sep p P m0 S → Replay (Keeps p P m0 S) m0 (t.run sp e 0 fun _ => 8).1 m' →
    (t.run sp e 0 fun _ => 8).2 = .ret ∧
    state p P m0 m' S = F (state p P m0 m0 S ++ regs.map e.reg)

theorem place_lt {α : Type} [DecidableEq α] (a : α) :
    ∀ (l : List α), a ∈ l → place a l < l.length := by
  intro l
  induction l with
  | nil => intro h; cases h
  | cons x xs ih =>
    intro h
    by_cases hx : x = a
    · simp [place, hx]
    · have hin : a ∈ xs := by
        cases h with
        | head => exact absurd rfl hx
        | tail _ h => exact h
      simp only [place, hx, ↓reduceIte, List.length_cons]
      exact Nat.succ_lt_succ (ih hin)

theorem place_get {α : Type} [DecidableEq α] (a : α) :
    ∀ (l : List α), a ∈ l → l[place a l]? = some a := by
  intro l
  induction l with
  | nil => intro h; cases h
  | cons x xs ih =>
    intro h
    by_cases hx : x = a
    · simp [place, hx]
    · have hin : a ∈ xs := by
        cases h with
        | head => exact absurd rfl hx
        | tail _ h => exact h
      simp only [place, hx, ↓reduceIte, List.getElem?_cons_succ]
      exact ih hin

theorem collect_get {α : Type} :
    ∀ (l : List (Option α)) (bs : List α), collect l = some bs →
      ∀ (i : Nat) (a : α), l[i]? = some (some a) → bs[i]? = some a := by
  intro l
  induction l with
  | nil => intro bs _ i a h; simp at h
  | cons x xs ih =>
    intro bs h i a hi
    cases x with
    | none => simp [collect] at h
    | some v =>
      cases hc : collect xs with
      | none => simp [collect, hc] at h
      | some rest =>
        simp only [collect, hc, Option.some.injEq] at h
        subst h
        cases i with
        | zero =>
          simp only [List.getElem?_cons_zero, Option.some.injEq] at hi
          subst hi
          simp
        | succ k =>
          simp only [List.getElem?_cons_succ] at hi ⊢
          exact ih rest hc k a hi

theorem collect_all {α : Type} :
    ∀ (l : List (Option α)) (bs : List α), collect l = some bs →
      ∀ (i : Nat) (x : Option α), l[i]? = some x → x.isSome = true := by
  intro l
  induction l with
  | nil => intro bs _ i x h; simp at h
  | cons y ys ih =>
    intro bs h i x hi
    cases y with
    | none => simp [collect] at h
    | some v =>
      cases hc : collect ys with
      | none => simp [collect, hc] at h
      | some rest =>
        cases i with
        | zero =>
          simp only [List.getElem?_cons_zero, Option.some.injEq] at hi
          subst hi
          rfl
        | succ k =>
          simp only [List.getElem?_cons_succ] at hi
          exact ih rest hc k x hi

/-- The parent's cell for a word of the child behind its pointer at `field`. -/
def Cell.lifted (field : Int) : Cell → Option Cell
  | .direct g => some (.behind field g)
  | .behind _ _ => none

theorem nodup_get {α : Type} : ∀ (l : List α), l.Nodup →
    ∀ (i j : Nat) (a : α), l[i]? = some a → l[j]? = some a → i = j := by
  intro l
  induction l with
  | nil => intro _ i j a h; simp at h
  | cons x xs ih =>
    intro nd i j a hi hj
    rw [List.nodup_cons] at nd
    cases i with
    | zero =>
      cases j with
      | zero => rfl
      | succ k =>
        simp only [List.getElem?_cons_zero, Option.some.injEq] at hi
        simp only [List.getElem?_cons_succ] at hj
        exact absurd (hi ▸ List.mem_of_getElem? hj) nd.1
    | succ k =>
      cases j with
      | zero =>
        simp only [List.getElem?_cons_zero, Option.some.injEq] at hj
        simp only [List.getElem?_cons_succ] at hi
        exact absurd (hj ▸ List.mem_of_getElem? hi) nd.1
      | succ k' =>
        simp only [List.getElem?_cons_succ] at hi hj
        rw [ih nd.2 k k' a hi hj]

/-- A child's method that has a program, lifted to its parent's words,
    meets the parent's obligation. `at_` gives the parent's position of
    each of the child's words, which `fits` checks against the two
    scopes, and the parent names each of its words once. -/
theorem realizes_under_of_program {p : Pointer} {self : Nat} {calls : List Int} {S C : List Cell}
    {regs : List Nat} {t : Tree} {field : Int} {at_ : List Nat} {F : List W → List W} (sp : Nat)
    (own : scalar C)
    (fits : C.map (Cell.lifted field) = at_.map fun j => S[j]?)
    (once : S.Nodup)
    (h : ∀ (e : Env) (P : W) (m0 : Mem),
      run S.length (under S.length at_ (program p self calls C regs t))
          (state p P m0 m0 S ++ regs.map e.reg) =
        some (F (state p P m0 m0 S ++ regs.map e.reg))) :
    RealizesUnder p field S self sp regs t F := by
  intro e P m0 m' child sep rep
  have hrun := h e P m0
  -- The child's word `k` and the parent's word it is.
  have pair : ∀ (k : Nat) (c : Cell), C[k]? = some c →
      ∃ g j, c = .direct g ∧ at_[k]? = some j ∧ S[j]? = some (.behind field g) := by
    intro k c hc
    have at_k := congrArg (fun l => l[k]?) fits
    simp only [List.getElem?_map, hc, Option.map_some] at at_k
    obtain ⟨g, rfl⟩ := own c (List.mem_of_getElem? hc)
    cases hj : at_[k]? with
    | none => simp [hj] at at_k
    | some j =>
      simp only [hj, Option.map_some, Option.some.injEq, Cell.lifted] at at_k
      exact ⟨g, j, rfl, rfl, at_k.symm⟩
  have inside : ∀ g, .direct g ∈ C → .behind field g ∈ S := by
    intro g hg
    obtain ⟨k, hk⟩ := List.getElem?_of_mem hg
    obtain ⟨g', j, eq, _, hs⟩ := pair k _ hk
    cases eq
    exact List.mem_of_getElem? hs
  cases hprog : program p self calls C regs t with
  | none => simp [hprog, under, run] at hrun
  | some ps =>
    have hcode := hprog
    simp only [program] at hcode
    split at hcode
    · rename_i out hu
      obtain ⟨hret, mine, rest⟩ := under_runs hu own inside sp e P m0 m' child sep rep
      refine ⟨hret, ?_⟩
      have place' : ∀ g, (Cell.direct g).addr p (e.reg self) m0 =
          (Cell.behind field g).addr p P m0 := by
        intro g
        simp only [Cell.addr, child]
      have hlen : (state p P m0 m0 S).length = S.length := by simp [state]
      have htake : (state p P m0 m0 S ++ regs.map e.reg).take S.length =
          state p P m0 m0 S := by
        rw [← hlen]; exact List.take_left
      have hdrop : (state p P m0 m0 S ++ regs.map e.reg).drop S.length =
          regs.map e.reg := by
        rw [← hlen]; exact List.drop_left
      -- The child's state at entry is the parent's words at `at_`.
      have childState :
          (at_.map fun j => ((S.map fun c => m0.word (c.addr p P m0))[j]?).getD 0) =
          C.map fun c => m0.word (c.addr p (e.reg self) m0) := by
        have lens : at_.length = C.length := by
          have := congrArg List.length fits
          simpa using this.symm
        apply List.ext_getElem?
        intro k
        cases hc : C[k]? with
        | none =>
          have : at_[k]? = none := by
            rw [List.getElem?_eq_none_iff] at hc ⊢
            omega
          simp [hc, this]
        | some c =>
          obtain ⟨g, j, rfl, hj, hs⟩ := pair k c hc
          simp [hc, hj, hs, place']
      simp only [hprog, under, run, Option.map_some, Option.some.injEq, htake, hdrop] at hrun
      rw [← hrun]
      apply List.ext_getElem?
      intro j
      cases hs : S[j]? with
      | none =>
        have big : S.length ≤ j := List.getElem?_eq_none_iff.mp hs
        simp [state, hs, List.getElem?_eq_none_iff, big]
      | some d =>
        have small : j < S.length := (List.getElem?_eq_some_iff.mp hs).1
        simp only [state, List.getElem?_map, hs, Option.map_some, List.getElem?_range small]
        by_cases hin : at_.contains j = true
        · have jin : j ∈ at_ := by simpa using hin
          have hget := place_get j at_ jin
          have hlt := place_lt j at_ jin
          have lens : at_.length = C.length := by
            have := congrArg List.length fits
            simpa using this.symm
          have hck : (place j at_) < C.length := lens ▸ hlt
          obtain ⟨g, j', eq, hj', hs'⟩ := pair (place j at_) C[place j at_]
            (List.getElem?_eq_getElem hck)
          have same : j' = j := by
            rw [hget] at hj'
            exact (Option.some.inj hj').symm
          subst same
          have hd : d = .behind field g := by
            rw [hs] at hs'
            exact Option.some.inj hs'
          subst hd
          have gin : Cell.direct g ∈ C := eq ▸ List.getElem_mem hck
          rw [mine g gin]
          -- The program's entry for this word.
          have entry : (C.map fun c => ((out.lookup c).getD (.cell c)).pos C regs)[place j' at_]? =
              some (((out.lookup (.direct g)).getD (.cell (.direct g))).pos C regs) := by
            simp [List.getElem?_map, List.getElem?_eq_getElem hck, eq]
          have some' := collect_all _ ps hcode _ _ entry
          cases hq : ((out.lookup (.direct g)).getD (.cell (.direct g))).pos C regs with
          | none => simp [hq] at some'
          | some q =>
            have got := collect_get _ ps hcode _ q (hq ▸ entry)
            simp only [hin, ↓reduceIte, List.getD, got, Option.getD_some, Pos.under_eval]
            rw [childState]
            exact congrArg some (pos_eval hq).symm
        · have hout : at_.contains j = false := by simpa using hin
          have other : ∀ g, Cell.direct g ∈ C → d ≠ .behind field g := by
            intro g hg eq
            subst eq
            obtain ⟨k, hk⟩ := List.getElem?_of_mem hg
            obtain ⟨g', j', eq', hj', hs'⟩ := pair k _ hk
            cases eq'
            have same := nodup_get S once j' j _ hs' hs
            subst same
            have : j' ∈ at_ := List.mem_of_getElem? hj'
            simp [this] at hout
          rw [rest d (List.mem_of_getElem? hs) other]
          simp only [hin, Bool.false_eq_true, ↓reduceIte, Pos.eval, List.getD, List.getElem?_map, hs,
            Option.map_some, Option.getD_some]
    · cases hcode

end HaleTrace
