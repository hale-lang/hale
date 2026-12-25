/- What a method leaves in its state and what it returns. A method
   returns a word, or a record it has just made: it asks an arena
   routine for memory, stores the record's words through the pointer
   it gets and returns that pointer. `answer` reads the method's tree
   for both the state it leaves and its reply. `Answers` is the
   obligation, on runs replayed on a memory in which an allocation
   returns memory that nothing else occupies. That last is the
   allocator's contract and is not proved here. -/
namespace HaleTrace

/-- What a method returns: a word, the address of a fresh record with
    these words, or a word nothing is said about. -/
inductive Reply (α : Type) where
  | word (v : α)
  | record (ws : List α)
  | other
  deriving DecidableEq, Repr

/-- The reply where a test's two outcomes reply `y` and `n`. The same
    reply is that reply. Two different words are a choice by the test,
    where the test is followed. Anything else says nothing. -/
def Reply.join (test : Option (Rel × Val × Val)) (y n : Reply Val) : Reply Val :=
  if y = n then y else
    match test, y, n with
    | some (rel, a, b), .word yv, .word nv => .word (.pick rel a b yv nv)
    | _, _, _ => .other

/-- A word of a fresh object: the call that returned the object, by
    event number, and the word's offset in it. -/
structure Spot where
  site : Nat
  off : Int
  deriving DecidableEq, Repr

/-- What the analysis knows of a path's fresh objects: the size in
    bytes of each, by the event number of the call that returned it,
    and what has been stored in them. -/
structure Fresh where
  sizes : List (Nat × Nat) := []
  words : List (Spot × Val) := []
  sent : List (Nat × Val) := []

/-- Whether `off` is a whole word inside an object of `n` bytes. -/
def within (n : Nat) (off : Int) : Bool := 0 ≤ off && off % 8 == 0 && off + 8 ≤ (n : Int)

/-- The fresh word an address names: a call's result, or that plus an
    offset, where the call returned an object the word lies inside. -/
def Fresh.spot (f : Fresh) : Term → Option Spot
  | .result s => match f.sizes.lookup s with
    | some n => if within n 0 then some ⟨s, 0⟩ else none
    | none => none
  | .plus (.result s) d => match f.sizes.lookup s with
    | some n => if within n d then some ⟨s, d⟩ else none
    | none => none
  | _ => none

/-- The words of the object the call at `s` returned, in order, where
    every one of them has been stored. -/
def Fresh.record (f : Fresh) (s : Nat) : Option (List Val) :=
  match f.sizes.lookup s with
  | some n => collect ((List.range (n / 8)).map fun i => f.words.lookup ⟨s, 8 * (i : Int)⟩)
  | none => none

/-- The allocation whose fresh object a term is the address of. -/
def Fresh.object (f : Fresh) : Term → Option Nat
  | .result s => if (f.sizes.lookup s).isSome then some s else none
  | _ => none

/-- What returning `v` replies. The address of a fresh object is a
    record, and every word of that object has to have been stored. A
    followed value is that word. -/
def Fresh.reply (f : Fresh) (h : Heap) (v : Term) : Option (Reply Val) :=
  match f.object v with
  | some s => (f.record s).map .record
  | none => some (match h.val v with | some x => .word x | none => .other)

/-- The word a caller hands the method by pointer that an address
    names: the register the pointer arrives in, and the offset. -/
def givenOf : Term → Option (Nat × Int)
  | .arg r => some (r, 0)
  | .plus (.arg r) d => some (r, d)
  | _ => none

/-- A load the analysis takes as a given word: all eight bytes of one
    of the listed words. -/
def taken (givens : List (Nat × Int)) (a : Term) (bytes : Nat) : Option (Nat × Int) :=
  match givenOf a with
  | some g => if bytes == 8 && givens.contains g then some g else none
  | none => none

/-- The slot a store writes a result through: the store's address is
    exactly a register that a slot of the store's width is listed for. -/
def sentTo (outs : List (Nat × Pointer)) (a : Term) (bytes : Nat) : Option (Nat × Pointer) :=
  match a with
  | .arg r => outs.find? fun o => o.1 == r && o.2.bytes == bytes
  | _ => none

/-- What a slot holds on a path: what was last stored through it, or
    what it held at entry. -/
def Fresh.slot (f : Fresh) (r : Nat) : Val := (f.sent.lookup r).getD (.given r 0)

/-- A slot's value where a followed test chooses between two paths. -/
def pickSlot (rel : Rel) (a b : Val) (y n : List (Nat × Val)) (r : Nat) : Val :=
  if (y.lookup r).getD (.given r 0) == (n.lookup r).getD (.given r 0) then
    (y.lookup r).getD (.given r 0)
  else .pick rel a b ((y.lookup r).getD (.given r 0)) ((n.lookup r).getD (.given r 0))

/-- The slots' values where a test's two outcomes agree on every one. -/
def agreedSlots (outs : List (Nat × Pointer)) (y n : List (Nat × Val)) :
    Option (List (Nat × Val)) :=
  if outs.all (fun o => (y.lookup o.1).getD (.given o.1 0) == (n.lookup o.1).getD (.given o.1 0))
  then some (outs.map fun o => (o.1, (y.lookup o.1).getD (.given o.1 0)))
  else none

/-- What a method leaves in its state words and what it returns.
    `calls` are routines that change neither, `allocs` the routines
    that return a fresh object, whose size is their second argument.
    `givens` are the words the caller hands the method by pointer, as
    a request record's are: a load of one is its word at entry, and
    the method stores to none of them. `outs` are slots of the
    caller's that the method writes a result through, each the
    register its address arrives in and a width: a store of that width
    at exactly that address is recorded, and the third result gives
    what each slot holds at return.

    A load from a fresh object is the word stored there, and a load
    from one with nothing stored is refused. A store to a fresh object
    is a whole word of a followed value. A method that returns the
    pointer one of its allocations gave it has to have stored every
    word of that object. -/
def answer (p : Pointer) (self : Nat) (calls allocs : List Int) (scope : List Cell)
    (givens : List (Nat × Int)) (outs : List (Nat × Pointer)) :
    Tree → Heap → Fresh → Option (List (Cell × Val) × Reply Val × List (Nat × Val))
  | .ret v, h, f =>
    (f.reply h v).map fun r =>
      (scope.map fun c => (c, h.read c), r, outs.map fun o => (o.1, f.slot o.1))
  | .halt, _, _ => none
  | .stuck _, _, _ => none
  | .branch c yes no, h, f =>
    match answer p self calls allocs scope givens outs yes h f, answer p self calls allocs scope givens outs no h f with
    | some (y, ry, ys), some (n, rn, ns) =>
      match (if c.bytes == 8 then h.val c.a else none), h.val c.b with
      | some a, some b =>
        some (scope.map fun k =>
          let yv := (y.lookup k).getD (.cell k)
          let nv := (n.lookup k).getD (.cell k)
          (k, if yv == nv then yv else .pick c.rel a b yv nv),
          Reply.join (some (c.rel, a, b)) ry rn,
          outs.map fun o => (o.1, pickSlot c.rel a b ys ns o.1))
      | _, _ =>
        match agreed scope y n, agreedSlots outs ys ns with
        | some out, some slots => some (out, Reply.join none ry rn, slots)
        | _, _ => none
    | _, _ => none
  | .step ev rest, h, f =>
    let next := {h with site := h.site+1}
    match ev with
    | .load a bytes =>
      match f.spot a with
      | some x =>
        match (if bytes == 8 then f.words.lookup x else none) with
        | some v =>
          answer p self calls allocs scope givens outs rest
            {next with meanings := (h.site, .value v) :: h.meanings} f
        | none => none
      | none =>
        match taken givens a bytes with
        | some g =>
          answer p self calls allocs scope givens outs rest
            {next with meanings := (h.site, .value (.given g.1 g.2)) :: h.meanings} f
        | none =>
          match h.meaning p self scope a bytes with
          | some x =>
            answer p self calls allocs scope givens outs rest
              {next with meanings := (h.site, x) :: h.meanings} f
          | none => answer p self calls allocs scope givens outs rest next f
    | .store a bytes v =>
      match f.spot a with
      | some x =>
        match h.val v with
        | some val =>
          if bytes == 8 then
            answer p self calls allocs scope givens outs rest next {f with words := (x, val) :: f.words}
          else none
        | none => none
      | none =>
        match sentTo outs a bytes with
        | some o =>
          match h.val v with
          | some x =>
            answer p self calls allocs scope givens outs rest next
              {f with sent := (o.1, x) :: f.sent}
          | none => none
        | none =>
          match h.cellAt self a, h.val v with
          | some c, some x =>
            if bytes == 8 && scope.contains c then
              answer p self calls allocs scope givens outs rest
                {next with cells := (c, x) :: h.cells} f
            else none
          | _, _ => none
    | .call target args _ =>
      if allocs.contains target then
        match args with
        | _ :: .lit n :: _ =>
          if n < 2^32 then
            answer p self calls allocs scope givens outs rest next {f with sizes := (h.site, n) :: f.sizes}
          else none
        | _ => none
      else if calls.contains target then answer p self calls allocs scope givens outs rest next f
      else none

/-! ### What that means on a run

`Lives` replays a run on a memory, as `Replay` does, with one more kind
of call: an allocation. `P` is the set of words of the fresh objects
made so far. Every call keeps the state, as `Keeps` says, and every
word in `P`. An allocation also returns `n` bytes of which no word
shares a byte with the state, with the receiver's pointers or with a
word in `P`, and those words join `P`. That an allocator behaves so is
its contract. `slots` are places of the caller's that the method may
write a result through, each a width and an address: a call keeps the
bytes of each, and an allocation shares no byte with one. -/

/-- The address of word `k` of the object at `r`. -/
def wordAt (r : W) (k : Nat) : W := r + BitVec.ofNat 64 (8 * k)

/-- The words of an object of `n` bytes at `r`. -/
def inObject (r : W) (n : Nat) (b : W) : Prop := ∃ k, 8 * k + 8 ≤ n ∧ b = wordAt r k

/-- A run that returned `value` and left memory `m` delivered this
    reply: the word itself, or the address of an object that holds
    the record's words in order. Every reply says the run returned. -/
def Reply.delivered (m : Mem) (value : Option W) : Reply W → Prop
  | .word v => value = some v
  | .record ws => ∃ r, value = some r ∧ ∀ (i : Nat) (v : W), ws[i]? = some v → m.word (wordAt r i) = v
  | .other => ∃ r, value = some r

/-- The same for a reply the analysis gives, whose words are values
    over the state at entry and the arguments. -/
def Reply.holds (p : Pointer) (e : Env) (rcv : W) (m0 m : Mem) (value : Option W) :
    Reply Val → Prop
  | .word v => value = some (v.eval p e rcv m0)
  | .record ws => ∃ r, value = some r ∧
      ∀ (i : Nat) (v : Val), ws[i]? = some v → m.word (wordAt r i) = v.eval p e rcv m0
  | .other => ∃ r, value = some r

theorem Reply.holds_some {p : Pointer} {e : Env} {rcv : W} {m0 m : Mem} {value : Option W}
    {r : Reply Val} (h : r.holds p e rcv m0 m value) : ∃ x, value = some x := by
  cases r with
  | word v => exact ⟨_, h⟩
  | record ws => obtain ⟨x, hx, _⟩ := h; exact ⟨x, hx⟩
  | other => exact h

/-- The joined reply holds on a run that took the test's first outcome. -/
theorem Reply.join_yes {p : Pointer} {e : Env} {rcv : W} {m0 m : Mem} {value : Option W}
    {test : Option (Rel × Val × Val)} {y n : Reply Val}
    (taken : ∀ rel a b, test = some (rel, a, b) →
      rel.holds (a.eval p e rcv m0) (b.eval p e rcv m0) = true)
    (h : y.holds p e rcv m0 m value) : (Reply.join test y n).holds p e rcv m0 m value := by
  unfold Reply.join
  split
  · exact h
  · cases test with
    | none => cases y <;> cases n <;> exact Reply.holds_some h
    | some t =>
      obtain ⟨rel, a, b⟩ := t
      cases y with
      | word yv =>
        cases n with
        | word nv =>
          show value = some (Val.eval p e rcv m0 (.pick rel a b yv nv))
          simp only [Val.eval, taken rel a b rfl, ↓reduceIte]
          exact h
        | record ws => exact Reply.holds_some h
        | other => exact Reply.holds_some h
      | record ws => cases n <;> exact Reply.holds_some h
      | other => cases n <;> exact Reply.holds_some h

/-- The joined reply holds on a run that took the test's second outcome. -/
theorem Reply.join_no {p : Pointer} {e : Env} {rcv : W} {m0 m : Mem} {value : Option W}
    {test : Option (Rel × Val × Val)} {y n : Reply Val}
    (taken : ∀ rel a b, test = some (rel, a, b) →
      rel.holds (a.eval p e rcv m0) (b.eval p e rcv m0) = false)
    (h : n.holds p e rcv m0 m value) : (Reply.join test y n).holds p e rcv m0 m value := by
  unfold Reply.join
  split
  · rename_i same
    rw [same]
    exact h
  · cases test with
    | none => cases y <;> cases n <;> exact Reply.holds_some h
    | some t =>
      obtain ⟨rel, a, b⟩ := t
      cases y with
      | word yv =>
        cases n with
        | word nv =>
          show value = some (Val.eval p e rcv m0 (.pick rel a b yv nv))
          simp only [Val.eval, taken rel a b rfl, Bool.false_eq_true, ↓reduceIte]
          exact h
        | record ws => exact Reply.holds_some h
        | other => exact Reply.holds_some h
      | record ws => cases n <;> exact Reply.holds_some h
      | other => cases n <;> exact Reply.holds_some h

inductive Lives (p : Pointer) (rcv : W) (m0 : Mem) (scope : List Cell) (allocs : List Int)
    (slots : List (Pointer × W)) : (W → Prop) → Mem → List Did → Mem → Prop
  | done (P : W → Prop) (m : Mem) : Lives p rcv m0 scope allocs slots P m [] m
  | load {P : W → Prop} {m m' : Mem} {a : W} {b : Nat} {v : W} {ds : List Did} :
      v = m.word a &&& mask b → Lives p rcv m0 scope allocs slots P m ds m' →
      Lives p rcv m0 scope allocs slots P m (.load a b v :: ds) m'
  | store {P : W → Prop} {m m' : Mem} {a : W} {b : Nat} {v : W} {ds : List Did} :
      Lives p rcv m0 scope allocs slots P (m.write a b v) ds m' →
      Lives p rcv m0 scope allocs slots P m (.store a b v :: ds) m'
  | call {P : W → Prop} {m m₁ m' : Mem} {t : Int} {args : List W}
      {passed : List (W × Nat × W)} {r : W} {ds : List Did} :
      allocs.contains t = false → Keeps p rcv m0 scope m m₁ →
      (∀ b, P b → m₁.word b = m.word b) →
      (∀ o ∈ slots, m₁.pointer o.1 o.2 = m.pointer o.1 o.2) →
      Lives p rcv m0 scope allocs slots P m₁ ds m' →
      Lives p rcv m0 scope allocs slots P m (.call t args passed r :: ds) m'
  | fresh {P : W → Prop} {m m₁ m' : Mem} {t : Int} {args : List W}
      {passed : List (W × Nat × W)} {r : W} {n : Nat} {ds : List Did} :
      allocs.contains t = true → args[1]? = some (BitVec.ofNat 64 n) → n < 2^32 →
      Keeps p rcv m0 scope m m₁ → (∀ b, P b → m₁.word b = m.word b) →
      (∀ o ∈ slots, m₁.pointer o.1 o.2 = m.pointer o.1 o.2) →
      (∀ b, inObject r n b →
        (∀ c ∈ scope, apartW (c.addr p rcv m0) b) ∧
        (∀ c ∈ scope, ∀ f, c.through = some f → apartP p b (rcv + BitVec.ofInt 64 f)) ∧
        (∀ b', P b' → apartW b' b) ∧
        (∀ o ∈ slots, apartP o.1 b o.2)) →
      Lives p rcv m0 scope allocs slots (fun b => P b ∨ inObject r n b) m₁ ds m' →
      Lives p rcv m0 scope allocs slots P m (.call t args passed r :: ds) m'

/-- Two words of one object share no byte. -/
theorem wordAt_apart (r : W) {j k : Nat} (hj : 8 * j + 8 ≤ 2^32) (hk : 8 * k + 8 ≤ 2^32)
    (ne : j ≠ k) : apartW (wordAt r j) (wordAt r k) := by
  unfold apartW wordAt
  constructor <;> bv_omega

theorem apartW_symm {a b : W} (h : apartW a b) : apartW b a := ⟨h.2, h.1⟩

/-- Where a fresh word is. -/
def Spot.addr (e : Env) (x : Spot) : W := e.oracle x.site + BitVec.ofInt 64 x.off

/-- A word inside an object is one of its words, by number. -/
theorem within_word {n : Nat} {off : Int} (h : within n off = true) :
    ∃ k, 8 * k + 8 ≤ n ∧ off = ((8 * k : Nat) : Int) := by
  simp only [within, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq] at h
  obtain ⟨⟨h0, h8⟩, hn⟩ := h
  refine ⟨off.toNat / 8, ?_, ?_⟩ <;> omega

theorem spot_word {n : Nat} {x : Spot} (e : Env) (h : within n x.off = true) :
    ∃ k, 8 * k + 8 ≤ n ∧ x.addr e = wordAt (e.oracle x.site) k := by
  obtain ⟨k, hk, hoff⟩ := within_word h
  refine ⟨k, hk, ?_⟩
  simp only [Spot.addr, wordAt, hoff]
  congr 1

/-- The fresh word an address names is where the address points. -/
theorem spot_addr {f : Fresh} {sp : Nat} {w : Nat → Nat} {e : Env} :
    ∀ {a : Term} {x : Spot}, f.spot a = some x →
      a.eval sp w e = x.addr e ∧ ∃ n, f.sizes.lookup x.site = some n ∧ within n x.off = true := by
  intro a x h
  cases a with
  | result s =>
    simp only [Fresh.spot] at h
    cases hs : f.sizes.lookup s with
    | none => simp [hs] at h
    | some n =>
      simp only [hs] at h
      split at h
      · rename_i hin
        cases h
        exact ⟨by simp [Term.eval, Spot.addr], n, hs, hin⟩
      · cases h
  | plus b d =>
    cases b with
    | result s =>
      simp only [Fresh.spot] at h
      cases hs : f.sizes.lookup s with
      | none => simp [hs] at h
      | some n =>
        simp only [hs] at h
        split at h
        · rename_i hin
          cases h
          exact ⟨by simp [Term.eval, Spot.addr], n, hs, hin⟩
        · cases h
    | _ => simp [Fresh.spot] at h
  | _ => simp [Fresh.spot] at h

/-- How the analysis's record of fresh objects lines up with a run so
    far. `P` is the set of their words. -/
structure Alive (p : Pointer) (rcv : W) (scope : List Cell) (e : Env) (m0 m : Mem) (h : Heap)
    (f : Fresh) (P : W → Prop) : Prop where
  early : ∀ s n, f.sizes.lookup s = some n → s < h.site
  known : ∀ x v, f.words.lookup x = some v → ∃ n, f.sizes.lookup x.site = some n
  words : ∀ x v n, f.words.lookup x = some v → f.sizes.lookup x.site = some n →
    within n x.off = true → m.word (x.addr e) = v.eval p e rcv m0
  small : ∀ s n, f.sizes.lookup s = some n → n < 2^32
  inP : ∀ s n, f.sizes.lookup s = some n → ∀ b, inObject (e.oracle s) n b → P b
  cells : ∀ b, P b → ∀ c ∈ scope, apartW (c.addr p rcv m0) b
  fields : ∀ b, P b → ∀ c ∈ scope, ∀ fl, c.through = some fl →
    apartP p b (rcv + BitVec.ofInt 64 fl)
  each : ∀ s n s' n', f.sizes.lookup s = some n → f.sizes.lookup s' = some n' → s ≠ s' →
    ∀ b b', inObject (e.oracle s) n b → inObject (e.oracle s') n' b' → apartW b b'

/-- One more event that touches no fresh object and no size. -/
theorem Alive.next {p : Pointer} {rcv : W} {scope : List Cell} {e : Env} {m0 m : Mem} {h : Heap}
    {f : Fresh} {P : W → Prop} (al : Alive p rcv scope e m0 m h f P)
    (h' : Heap) (later : h.site ≤ h'.site) : Alive p rcv scope e m0 m h' f P :=
  ⟨fun s n hs => Nat.lt_of_lt_of_le (al.early s n hs) later, al.known, al.words, al.small, al.inP,
    al.cells, al.fields, al.each⟩

/-- A different memory that agrees on every fresh word. -/
theorem Alive.memory {p : Pointer} {rcv : W} {scope : List Cell} {e : Env} {m0 m m' : Mem}
    {h : Heap} {f : Fresh} {P : W → Prop} (al : Alive p rcv scope e m0 m h f P)
    (same : ∀ b, P b → m'.word b = m.word b) : Alive p rcv scope e m0 m' h f P := by
  refine ⟨al.early, al.known, ?_, al.small, al.inP, al.cells, al.fields, al.each⟩
  intro x v n hx hn hin
  obtain ⟨k, hk, haddr⟩ := spot_word e hin
  rw [same _ (al.inP _ _ hn _ ⟨k, hk, haddr⟩)]
  exact al.words x v n hx hn hin

/-- A fresh word is one of the protected words. -/
theorem Alive.protected {p : Pointer} {rcv : W} {scope : List Cell} {e : Env} {m0 m : Mem}
    {h : Heap} {f : Fresh} {P : W → Prop} (al : Alive p rcv scope e m0 m h f P)
    {x : Spot} {n : Nat} (hn : f.sizes.lookup x.site = some n) (hin : within n x.off = true) :
    P (x.addr e) := by
  obtain ⟨k, hk, haddr⟩ := spot_word e hin
  exact al.inP _ _ hn _ ⟨k, hk, haddr⟩

/-- Two different fresh words share no byte. -/
theorem Alive.distinct {p : Pointer} {rcv : W} {scope : List Cell} {e : Env} {m0 m : Mem}
    {h : Heap} {f : Fresh} {P : W → Prop} (al : Alive p rcv scope e m0 m h f P)
    {x y : Spot} {n n' : Nat} (hx : f.sizes.lookup x.site = some n) (ix : within n x.off = true)
    (hy : f.sizes.lookup y.site = some n') (iy : within n' y.off = true) (ne : x ≠ y) :
    apartW (x.addr e) (y.addr e) := by
  obtain ⟨k, hk, ox⟩ := within_word ix
  obtain ⟨k', hk', oy⟩ := within_word iy
  have ax : x.addr e = wordAt (e.oracle x.site) k := by
    simp only [Spot.addr, wordAt, ox]
    congr 1
  have ay : y.addr e = wordAt (e.oracle y.site) k' := by
    simp only [Spot.addr, wordAt, oy]
    congr 1
  by_cases same : x.site = y.site
  · have nn : n = n' := by
      rw [same] at hx
      exact Option.some.inj (hx.symm.trans hy)
    subst nn
    have sn := al.small _ _ hx
    have kk : k ≠ k' := by
      intro eq
      apply ne
      cases x
      cases y
      simp only [Spot.mk.injEq]
      simp only at same ox oy
      exact ⟨same, by rw [ox, oy, eq]⟩
    rw [ax, ay, same]
    exact wordAt_apart _ (by omega) (by omega) kk
  · rw [ax, ay]
    exact al.each _ _ _ _ hx hy same _ _ ⟨k, hk, rfl⟩ ⟨k', hk', rfl⟩

/-- The address of a given word. -/
def givenAt (e : Env) (g : Nat × Int) : W := e.reg g.1 + BitVec.ofInt 64 g.2

theorem taken_addr {givens : List (Nat × Int)} {a : Term} {bytes : Nat} {g : Nat × Int}
    {sp : Nat} {w : Nat → Nat} {e : Env} (h : taken givens a bytes = some g) :
    bytes = 8 ∧ g ∈ givens ∧ a.eval sp w e = givenAt e g := by
  unfold taken at h
  cases hg : givenOf a with
  | none => simp [hg] at h
  | some g' =>
    simp only [hg] at h
    split at h
    · rename_i cond
      cases h
      simp only [Bool.and_eq_true, beq_iff_eq] at cond
      refine ⟨cond.1, by simpa using cond.2, ?_⟩
      unfold givenOf at hg
      split at hg
      · cases hg; simp [Term.eval, givenAt]
      · cases hg; simp [Term.eval, givenAt]
      · cases hg
    · cases h

/-- The given words on a run so far: they are protected words, they
    hold what they held at entry, and no fresh object shares a byte
    with one. -/
structure Held (e : Env) (m0 m : Mem) (givens : List (Nat × Int)) (f : Fresh)
    (P : W → Prop) : Prop where
  inP : ∀ g ∈ givens, P (givenAt e g)
  same : ∀ g ∈ givens, m.word (givenAt e g) = m0.word (givenAt e g)
  apart : ∀ g ∈ givens, ∀ s n, f.sizes.lookup s = some n →
    ∀ b, inObject (e.oracle s) n b → apartW b (givenAt e g)

/-- A different memory that agrees on every protected word. -/
theorem Held.memory {e : Env} {m0 m m' : Mem} {givens : List (Nat × Int)} {f : Fresh}
    {P : W → Prop} (held : Held e m0 m givens f P) (same : ∀ b, P b → m'.word b = m.word b) :
    Held e m0 m' givens f P :=
  ⟨held.inP, fun g hg => (same _ (held.inP g hg)).trans (held.same g hg), held.apart⟩

/-- What the caller owes for the words it hands over: none shares a
    byte with a state word or with one of the receiver's pointers. -/
structure Apart (p : Pointer) (rcv : W) (m0 : Mem) (scope : List Cell) (e : Env)
    (givens : List (Nat × Int)) : Prop where
  cells : ∀ g ∈ givens, ∀ c ∈ scope, apartW (c.addr p rcv m0) (givenAt e g)
  fields : ∀ g ∈ givens, ∀ c ∈ scope, ∀ fl, c.through = some fl →
    apartP p (givenAt e g) (rcv + BitVec.ofInt 64 fl)

/-- The slots as a run sees them: a width and an address each. -/
def slotsOf (e : Env) (outs : List (Nat × Pointer)) : List (Pointer × W) :=
  outs.map fun o => (o.2, e.reg o.1)

theorem sentTo_addr {outs : List (Nat × Pointer)} {a : Term} {bytes : Nat} {o : Nat × Pointer}
    {sp : Nat} {w : Nat → Nat} {e : Env} (h : sentTo outs a bytes = some o) :
    o ∈ outs ∧ bytes = o.2.bytes ∧ a.eval sp w e = e.reg o.1 := by
  unfold sentTo at h
  split at h
  · rename_i r
    have hin := List.mem_of_find?_eq_some h
    have hp := List.find?_some h
    simp only [Bool.and_eq_true, beq_iff_eq] at hp
    exact ⟨hin, hp.2.symm, by rw [hp.1]; rfl⟩
  · cases h

theorem lookup_map_fst (g : Nat → Val) (outs : List (Nat × Pointer)) (o : Nat × Pointer)
    (ho : o ∈ outs) : (outs.map fun o => (o.1, g o.1)).lookup o.1 = some (g o.1) := by
  induction outs with
  | nil => cases ho
  | cons x xs ih =>
    simp only [List.map, List.lookup]
    by_cases hx : o.1 = x.1
    · simp [hx]
    · have ne : (o.1 == x.1) = false := by simpa using hx
      simp only [ne]
      rcases List.mem_cons.mp ho with rfl | hin
      · exact absurd rfl hx
      · exact ih hin

/-- What the caller owes for its result slots: each shares no byte
    with a state word, with one of the receiver's pointers, with a
    given word or with another slot, and a register names one slot. -/
structure Clear (p : Pointer) (rcv : W) (m0 : Mem) (scope : List Cell) (e : Env)
    (givens : List (Nat × Int)) (outs : List (Nat × Pointer)) : Prop where
  cells : ∀ o ∈ outs, ∀ c ∈ scope, apartP o.2 (c.addr p rcv m0) (e.reg o.1)
  fields : ∀ o ∈ outs, ∀ c ∈ scope, ∀ fl, c.through = some fl →
    apartQ o.2 (e.reg o.1) p (rcv + BitVec.ofInt 64 fl)
  givens : ∀ o ∈ outs, ∀ g ∈ givens, apartP o.2 (givenAt e g) (e.reg o.1)
  each : ∀ o ∈ outs, ∀ o' ∈ outs, o.1 ≠ o'.1 → apartQ o.2 (e.reg o.1) o'.2 (e.reg o'.1)
  named : ∀ o ∈ outs, ∀ o' ∈ outs, o.1 = o'.1 → o = o'

/-- The result slots on a run so far: each holds the low bytes of what
    the analysis says, and no protected word shares a byte with one. -/
structure Sent (p : Pointer) (rcv : W) (scope : List Cell) (e : Env) (m0 m : Mem)
    (outs : List (Nat × Pointer)) (f : Fresh) (P : W → Prop) : Prop where
  holds : ∀ o ∈ outs, m.pointer o.2 (e.reg o.1) =
    (f.slot o.1).eval p e rcv m0 &&& mask o.2.bytes
  cells : ∀ o ∈ outs, ∀ c ∈ scope, apartP o.2 (c.addr p rcv m0) (e.reg o.1)
  fields : ∀ o ∈ outs, ∀ c ∈ scope, ∀ fl, c.through = some fl →
    apartQ o.2 (e.reg o.1) p (rcv + BitVec.ofInt 64 fl)
  words : ∀ o ∈ outs, ∀ b, P b → apartP o.2 b (e.reg o.1)
  each : ∀ o ∈ outs, ∀ o' ∈ outs, o.1 ≠ o'.1 → apartQ o.2 (e.reg o.1) o'.2 (e.reg o'.1)
  named : ∀ o ∈ outs, ∀ o' ∈ outs, o.1 = o'.1 → o = o'

/-- A different memory that agrees on every slot, and a record of the
    path that says the same of each. -/
theorem Sent.memory {p : Pointer} {rcv : W} {scope : List Cell} {e : Env} {m0 m m' : Mem}
    {outs : List (Nat × Pointer)} {f f' : Fresh} {P : W → Prop}
    (snt : Sent p rcv scope e m0 m outs f P) (same : f'.sent = f.sent)
    (kept : ∀ o ∈ outs, m'.pointer o.2 (e.reg o.1) = m.pointer o.2 (e.reg o.1)) :
    Sent p rcv scope e m0 m' outs f' P := by
  refine ⟨?_, snt.cells, snt.fields, snt.words, snt.each, snt.named⟩
  intro o ho
  rw [kept o ho, Fresh.slot, same]
  exact snt.holds o ho

/-- The entry of a collected list. -/
theorem collect_range {α : Type} (g : Nat → Option α) :
    ∀ (k : Nat) (ws : List α), collect ((List.range k).map g) = some ws →
      ∀ (i : Nat) (v : α), ws[i]? = some v → i < k ∧ g i = some v := by
  intro k ws hc i v hv
  have len : ws.length = k := by
    have := collect_map (fun j => g j) (fun _ => ()) (fun _ => ()) (fun _ _ _ => rfl)
      (List.range k) ws hc
    have l := congrArg List.length this
    simpa using l
  have ik : i < k := by
    have := (List.getElem?_eq_some_iff.mp hv).1
    omega
  refine ⟨ik, ?_⟩
  have entry : ((List.range k).map g)[i]? = some (g i) := by
    simp [List.getElem?_map, List.getElem?_range ik]
  have some' := collect_all _ ws hc i _ entry
  cases hg : g i with
  | none => simp [hg] at some'
  | some u =>
    have got := collect_get _ ws hc i u (hg ▸ entry)
    rw [got] at hv
    exact congrArg some (Option.some.inj hv)

theorem Fresh.object_result {f : Fresh} {v : Term} {s : Nat} (h : f.object v = some s) :
    v = .result s ∧ ∃ n, f.sizes.lookup s = some n := by
  cases v <;> simp only [Fresh.object] at h <;> try cases h
  rename_i s'
  split at h
  · rename_i known
    cases h
    cases hl : f.sizes.lookup s with
    | none => simp [hl] at known
    | some n => exact ⟨rfl, n, rfl⟩
  · cases h

/-- What returning a term replies holds of the word the run returns. -/
theorem reply_holds {p : Pointer} {self : Nat} {scope : List Cell} {sp : Nat} {e : Env}
    {m0 m : Mem} {h : Heap} {f : Fresh} {w : Nat → Nat} {P : W → Prop} {v : Term}
    {r : Reply Val} (tr : Track p (e.reg self) scope e m0 m h w)
    (al : Alive p (e.reg self) scope e m0 m h f P) (hr : f.reply h v = some r) :
    r.holds p e (e.reg self) m0 m (some (v.eval sp w e)) := by
  unfold Fresh.reply at hr
  cases ho : f.object v with
  | some s =>
    simp only [ho] at hr
    obtain ⟨rfl, n, hn⟩ := Fresh.object_result ho
    cases hrec : f.record s with
    | none => simp [hrec] at hr
    | some ws =>
      simp only [hrec, Option.map_some, Option.some.injEq] at hr
      subst hr
      refine ⟨e.oracle s, by simp [Term.eval], ?_⟩
      intro i u hu
      simp only [Fresh.record, hn] at hrec
      obtain ⟨ik, hw⟩ := collect_range _ _ _ hrec i u hu
      have hin : within n (8 * (i : Int)) = true := by
        simp only [within, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq]
        omega
      have := al.words ⟨s, 8 * (i : Int)⟩ u n hw hn hin
      rw [← this]
      simp only [Spot.addr, wordAt]
      congr 2 <;> simp
  | none =>
    simp only [ho, Option.some.injEq] at hr
    subst hr
    cases hv : h.val v with
    | some x => exact congrArg some (val_eval tr hv)
    | none => exact ⟨_, rfl⟩

/-- If the analysis accepts a method, every run of it replayed on a
    memory with fresh allocations leaves each state word with the
    value the analysis gives, and returns the reply the analysis
    gives. -/
theorem answer_sound (p : Pointer) (self : Nat) (calls allocs : List Int) (scope : List Cell)
    (givens : List (Nat × Int)) (outs : List (Nat × Pointer)) (sp : Nat) (e : Env) (m0 : Mem)
    (sep : Sep p (e.reg self) m0 scope) :
    ∀ (t : Tree) (h : Heap) (f : Fresh) (out : List (Cell × Val)) (reply : Reply Val)
      (fin : List (Nat × Val)) (m : Mem) (w : Nat → Nat) (P : W → Prop),
      answer p self calls allocs scope givens outs t h f = some (out, reply, fin) →
      Track p (e.reg self) scope e m0 m h w → Alive p (e.reg self) scope e m0 m h f P →
      Held e m0 m givens f P → Sent p (e.reg self) scope e m0 m outs f P →
      ∀ m', Lives p (e.reg self) m0 scope allocs (slotsOf e outs) P m
          (t.run sp e h.site w).1 m' →
        (∀ c ∈ scope, m'.word (c.addr p (e.reg self) m0) =
          ((out.lookup c).getD (.cell c)).eval p e (e.reg self) m0) ∧
        (∀ c ∈ scope, ∀ fl, c.through = some fl →
          m'.pointer p (e.reg self + BitVec.ofInt 64 fl) =
            m0.pointer p (e.reg self + BitVec.ofInt 64 fl)) ∧
        reply.holds p e (e.reg self) m0 m' (t.value sp e h.site w) ∧
        ∀ o ∈ outs, m'.pointer o.2 (e.reg o.1) =
          ((fin.lookup o.1).getD (.given o.1 0)).eval p e (e.reg self) m0 &&& mask o.2.bytes := by
  intro t
  induction t with
  | halt => intro h f out reply fin m w P ha; simp [answer] at ha
  | stuck pc => intro h f out reply fin m w P ha; simp [answer] at ha
  | ret v =>
    intro h f out reply fin m w P ha tr al held snt m' run
    cases run
    simp only [answer] at ha
    cases hr : f.reply h v with
    | none => simp [hr] at ha
    | some r =>
      simp only [hr, Option.map_some, Option.some.injEq, Prod.mk.injEq] at ha
      obtain ⟨rfl, rfl, rfl⟩ := ha
      refine ⟨?_, tr.fields, reply_holds tr al hr, ?_⟩
      · intro c hin
        rw [lookup_map_self _ scope c hin]
        exact tr.cells c hin
      · intro o ho
        rw [lookup_map_fst f.slot outs o ho]
        exact snt.holds o ho
  | branch c yes no ihy ihn =>
    intro h f out reply fin m w P ha tr al held snt m' run
    cases hy : answer p self calls allocs scope givens outs yes h f with
    | none => simp [answer, hy] at ha
    | some yr =>
      cases hn : answer p self calls allocs scope givens outs no h f with
      | none => simp [answer, hy, hn] at ha
      | some nr =>
        obtain ⟨y, ry, ys⟩ := yr
        obtain ⟨n, rn, ns⟩ := nr
        simp only [answer, hy, hn] at ha
        simp only [Tree.run] at run
        simp only [Tree.value]
        split at ha
        · rename_i a b ha' hb
          have hbytes : c.bytes = 8 := by
            by_cases h8 : c.bytes = 8
            · exact h8
            · simp [h8] at ha'
          have ha' : h.val c.a = some a := by simpa [hbytes] using ha'
          simp only [Option.some.injEq, Prod.mk.injEq] at ha
          obtain ⟨rfl, rfl, rfl⟩ := ha
          have hrel := rel_holds (sp := sp) (w := w) (e := e) hbytes
          rw [val_eval tr ha', val_eval tr hb] at hrel
          by_cases hh : c.holds sp w e = true
          · simp only [hh, ↓reduceIte] at run ⊢
            obtain ⟨st, ptr, rp, sl⟩ := ihy h f y ry ys m w P hy tr al held snt m' run
            refine ⟨?_, ptr, Reply.join_yes ?_ rp, ?_⟩
            · intro k hin
              rw [lookup_map_self _ scope k hin]
              simp only [Option.getD_some]
              rw [join_eval, ← hrel]
              simp only [hh, ↓reduceIte]
              exact st k hin
            · intro rel a' b' eq
              simp only [Option.some.injEq, Prod.mk.injEq] at eq
              obtain ⟨rfl, rfl, rfl⟩ := eq
              rw [← hrel]; exact hh
            · intro o ho
              rw [lookup_map_fst (pickSlot c.rel a b ys ns) outs o ho]
              simp only [Option.getD_some, pickSlot]
              rw [join_eval, ← hrel]
              simp only [hh, ↓reduceIte]
              exact sl o ho
          · have hf : c.holds sp w e = false := by simpa using hh
            simp only [hf, Bool.false_eq_true, ↓reduceIte] at run ⊢
            obtain ⟨st, ptr, rp, sl⟩ := ihn h f n rn ns m w P hn tr al held snt m' run
            refine ⟨?_, ptr, Reply.join_no ?_ rp, ?_⟩
            · intro k hin
              rw [lookup_map_self _ scope k hin]
              simp only [Option.getD_some]
              rw [join_eval, ← hrel]
              simp only [hf, Bool.false_eq_true, ↓reduceIte]
              exact st k hin
            · intro rel a' b' eq
              simp only [Option.some.injEq, Prod.mk.injEq] at eq
              obtain ⟨rfl, rfl, rfl⟩ := eq
              rw [← hrel]; exact hf
            · intro o ho
              rw [lookup_map_fst (pickSlot c.rel a b ys ns) outs o ho]
              simp only [Option.getD_some, pickSlot]
              rw [join_eval, ← hrel]
              simp only [hf, Bool.false_eq_true, ↓reduceIte]
              exact sl o ho
        · cases hag : agreed scope y n with
          | none => simp [hag] at ha
          | some o =>
            cases hsl : agreedSlots outs ys ns with
            | none => simp [hag, hsl] at ha
            | some sls =>
              simp only [hag, hsl, Option.some.injEq, Prod.mk.injEq] at ha
              obtain ⟨rfl, rfl, rfl⟩ := ha
              unfold agreed at hag
              unfold agreedSlots at hsl
              split at hag
              · rename_i hall
                simp only [Option.some.injEq] at hag
                subst hag
                split at hsl
                · rename_i sall
                  simp only [Option.some.injEq] at hsl
                  subst hsl
                  by_cases hh : c.holds sp w e = true
                  · simp only [hh, ↓reduceIte] at run ⊢
                    obtain ⟨st, ptr, rp, sl⟩ := ihy h f y ry ys m w P hy tr al held snt m' run
                    refine ⟨?_, ptr, Reply.join_yes (by intro _ _ _ eq; cases eq) rp, ?_⟩
                    · intro k hin
                      rw [lookup_map_self _ scope k hin]
                      simp only [Option.getD_some]
                      exact st k hin
                    · intro o ho
                      rw [lookup_map_fst (fun r => (ys.lookup r).getD (.given r 0)) outs o ho]
                      exact sl o ho
                  · have hf : c.holds sp w e = false := by simpa using hh
                    simp only [hf, Bool.false_eq_true, ↓reduceIte] at run ⊢
                    obtain ⟨st, ptr, rp, sl⟩ := ihn h f n rn ns m w P hn tr al held snt m' run
                    refine ⟨?_, ptr, Reply.join_no (by intro _ _ _ eq; cases eq) rp, ?_⟩
                    · intro k hin
                      rw [lookup_map_self _ scope k hin]
                      simp only [Option.getD_some]
                      have eqv : (y.lookup k).getD (.cell k) = (n.lookup k).getD (.cell k) :=
                        eq_of_beq (List.all_eq_true.mp hall k hin)
                      rw [eqv]
                      exact st k hin
                    · intro o ho
                      rw [lookup_map_fst (fun r => (ys.lookup r).getD (.given r 0)) outs o ho]
                      have eqv : (ys.lookup o.1).getD (.given o.1 0) =
                          (ns.lookup o.1).getD (.given o.1 0) :=
                        eq_of_beq (List.all_eq_true.mp sall o ho)
                      simp only [Option.getD_some]
                      rw [eqv]
                      exact sl o ho
                · cases hsl
              · cases hag
  | step ev rest ih =>
    intro h f out reply fin m w P ha tr al held snt m' run
    cases ev with
    | load a bytes =>
      simp only [Tree.run, Event.did, Event.width] at run
      simp only [Tree.value]
      cases run with
      | load hval hrest =>
        simp only [answer] at ha
        cases hsp : f.spot a with
        | some x =>
          simp only [hsp] at ha
          split at ha
          · rename_i v hv
            have hb : bytes = 8 := by
              by_cases h8 : bytes = 8
              · exact h8
              · simp [h8] at hv
            subst hb
            have hv : f.words.lookup x = some v := by simpa using hv
            obtain ⟨haddr, n, hn, hin⟩ := spot_addr (sp := sp) (w := w) (e := e) hsp
            rw [mask_eight, mask_eight, haddr] at hval
            have val : e.oracle h.site = v.eval p e (e.reg self) m0 :=
              hval.trans (al.words x v n hv hn hin)
            exact ih _ f out reply fin m _ P ha
              (tr.learn (.value v) 8 (by intro fl hfl; cases hfl)
                (by intro v' hv'; cases hv'; exact ⟨rfl, val⟩))
              (al.next _ (Nat.le_succ _)) held snt m' hrest
          · cases ha
        | none =>
          simp only [hsp] at ha
          cases hg : taken givens a bytes with
          | some g =>
            simp only [hg] at ha
            obtain ⟨hb, gin, haddr⟩ := taken_addr (sp := sp) (w := w) (e := e) hg
            subst hb
            rw [mask_eight, mask_eight, haddr] at hval
            have val : e.oracle h.site = (Val.given g.1 g.2).eval p e (e.reg self) m0 :=
              hval.trans (held.same g gin)
            exact ih _ f out reply fin m _ P ha
              (tr.learn (.value (.given g.1 g.2)) 8 (by intro fl hfl; cases hfl)
                (by intro v' hv'; cases hv'; exact ⟨rfl, val⟩))
              (al.next _ (Nat.le_succ _)) held snt m' hrest
          | none =>
            simp only [hg] at ha
            split at ha
            · rename_i x hx
              refine ih _ f out reply fin m _ P ha (tr.learn x bytes ?_ ?_)
                (al.next _ (Nat.le_succ _)) held snt m' hrest
              · intro fl hfl
                subst hfl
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
                        have hdf : d.through = some fl := by simpa using hdf
                        refine ⟨rfl, ?_⟩
                        rw [hval, cell_addr tr hk]
                        exact tr.fields d hd fl hdf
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
            · exact ih _ f out reply fin m _ P ha (tr.next bytes) (al.next _ (Nat.le_succ _)) held snt m' hrest
    | store a bytes v =>
      simp only [Tree.run, Event.did, Event.width] at run
      simp only [Tree.value]
      cases run with
      | store hrest =>
        simp only [answer] at ha
        cases hsp : f.spot a with
        | some x =>
          simp only [hsp] at ha
          cases hvl : h.val v with
          | none => simp [hvl] at ha
          | some val =>
            simp only [hvl] at ha
            split at ha
            · rename_i hb
              have hb : bytes = 8 := by simpa using hb
              subst hb
              obtain ⟨haddr, n, hn, hin⟩ := spot_addr (sp := sp) (w := w) (e := e) hsp
              rw [mask_eight, haddr, val_eval tr hvl] at hrest
              have px := al.protected hn hin
              have base := tr.next 8
              have tr' : Track p (e.reg self) scope e m0
                  (m.write (x.addr e) 8 (val.eval p e (e.reg self) m0))
                  {h with site := h.site+1} (fun s => if s = h.site then 8 else w s) := by
                refine ⟨base.early, base.pointer, base.value, ?_, ?_⟩
                · intro d hd
                  rw [Mem.word_write_apart _ _ (apartW_symm (al.cells _ px d hd))]
                  exact tr.cells d hd
                · intro d hd fl hfl
                  rw [Mem.pointer_write_apart _ _ _ (al.fields _ px d hd fl hfl)]
                  exact tr.fields d hd fl hfl
              have al' : Alive p (e.reg self) scope e m0
                  (m.write (x.addr e) 8 (val.eval p e (e.reg self) m0))
                  {h with site := h.site+1} {f with words := (x, val) :: f.words} P := by
                refine ⟨fun s n hs => Nat.lt_succ_of_lt (al.early s n hs), ?_, ?_, al.small,
                  al.inP, al.cells, al.fields, al.each⟩
                · intro y u hy
                  simp only [List.lookup] at hy
                  split at hy
                  · rename_i heq
                    have : y = x := by simpa using heq
                    subst this
                    exact ⟨n, hn⟩
                  · exact al.known y u hy
                · intro y u n' hy hn' hin'
                  simp only [List.lookup] at hy
                  split at hy
                  · rename_i heq
                    have : y = x := by simpa using heq
                    subst this
                    cases hy
                    rw [Mem.word_write]
                  · rename_i hne
                    have ne : x ≠ y := by
                      intro eq
                      subst eq
                      simp at hne
                    rw [Mem.word_write_apart _ _ (al.distinct hn hin hn' hin' ne)]
                    exact al.words y u n' hy hn' hin'
              have held' : Held e m0 (m.write (x.addr e) 8 (val.eval p e (e.reg self) m0)) givens
                  {f with words := (x, val) :: f.words} P := by
                obtain ⟨k, hk, hwa⟩ := spot_word e hin
                refine ⟨held.inP, ?_, held.apart⟩
                intro g hg
                rw [Mem.word_write_apart _ _ (held.apart g hg _ n hn _ ⟨k, hk, hwa⟩)]
                exact held.same g hg
              exact ih _ _ out reply fin _ _ P ha tr' al' held'
                (snt.memory rfl fun o ho => Mem.pointer_write_apart _ _ _ (snt.words o ho _ px))
                m' hrest
            · cases ha
        | none =>
          simp only [hsp] at ha
          cases hto : sentTo outs a bytes with
          | some o =>
            simp only [hto] at ha
            cases hvl : h.val v with
            | none => simp [hvl] at ha
            | some x =>
              simp only [hvl] at ha
              obtain ⟨ho, hbytes, haddr⟩ := sentTo_addr (sp := sp) (w := w) (e := e) hto
              subst hbytes
              rw [haddr, val_eval tr hvl] at hrest
              have base := tr.next 8
              have tr' : Track p (e.reg self) scope e m0
                  (m.write (e.reg o.1) o.2.bytes (x.eval p e (e.reg self) m0 &&& mask o.2.bytes))
                  {h with site := h.site+1} (fun s => if s = h.site then 8 else w s) := by
                refine ⟨base.early, base.pointer, base.value, ?_, ?_⟩
                · intro d hd
                  rw [Mem.word_write_slot_apart _ _ _ (snt.cells o ho d hd)]
                  exact tr.cells d hd
                · intro d hd fl hfl
                  rw [Mem.pointer_write_apartQ _ _ (snt.fields o ho d hd fl hfl)]
                  exact tr.fields d hd fl hfl
              have same : ∀ b, P b →
                  (m.write (e.reg o.1) o.2.bytes
                    (x.eval p e (e.reg self) m0 &&& mask o.2.bytes)).word b = m.word b :=
                fun b pb => Mem.word_write_slot_apart _ _ _ (snt.words o ho b pb)
              have al0 := (al.next {h with site := h.site+1} (Nat.le_succ _)).memory same
              have al' : Alive p (e.reg self) scope e m0 _ {h with site := h.site+1}
                  {f with sent := (o.1, x) :: f.sent} P :=
                ⟨al0.early, al0.known, al0.words, al0.small, al0.inP, al0.cells, al0.fields,
                  al0.each⟩
              have held0 := held.memory same
              have held' : Held e m0 _ givens {f with sent := (o.1, x) :: f.sent} P :=
                ⟨held0.inP, held0.same, held0.apart⟩
              have snt' : Sent p (e.reg self) scope e m0
                  (m.write (e.reg o.1) o.2.bytes (x.eval p e (e.reg self) m0 &&& mask o.2.bytes))
                  outs {f with sent := (o.1, x) :: f.sent} P := by
                refine ⟨?_, snt.cells, snt.fields, snt.words, snt.each, snt.named⟩
                intro o' ho'
                by_cases eq : o'.1 = o.1
                · have := snt.named o' ho' o ho eq
                  subst this
                  simp only [Fresh.slot, List.lookup, beq_self_eq_true, Option.getD_some]
                  rw [Mem.pointer_write, BitVec.and_assoc, BitVec.and_self]
                · have ne : (o'.1 == o.1) = false := by simpa using eq
                  simp only [Fresh.slot, List.lookup, ne]
                  rw [Mem.pointer_write_apartQ _ _ (snt.each o ho o' ho' (Ne.symm eq))]
                  exact snt.holds o' ho'
              exact ih _ _ out reply fin _ _ P ha tr' al' held' snt' m' hrest
          | none =>
            simp only [hto] at ha
            split at ha
            · rename_i k xv hk hx
              split at ha
              · rename_i hcond
                simp only [Bool.and_eq_true, beq_iff_eq] at hcond
                obtain ⟨hb, hcon⟩ := hcond
                subst hb
                have hkin : k ∈ scope := by simpa using hcon
                rw [mask_eight, cell_addr tr hk, val_eval tr hx] at hrest
                have base := tr.next 8
                have tr' : Track p (e.reg self) scope e m0
                    (m.write (k.addr p (e.reg self) m0) 8 (xv.eval p e (e.reg self) m0))
                    {h with site := h.site+1, cells := (k, xv) :: h.cells}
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
                  · intro d hd fl hfl
                    rw [Mem.pointer_write_apart _ _ _ (sep.fields k hkin d hd fl hfl)]
                    exact tr.fields d hd fl hfl
                have al' := (al.next {h with site := h.site+1, cells := (k, xv) :: h.cells}
                  (Nat.le_succ _)).memory (m' := m.write (k.addr p (e.reg self) m0) 8
                    (xv.eval p e (e.reg self) m0))
                  (fun b pb => Mem.word_write_apart _ _ (al.cells b pb k hkin))
                have held' := held.memory (m' := m.write (k.addr p (e.reg self) m0) 8
                    (xv.eval p e (e.reg self) m0))
                  (fun b pb => Mem.word_write_apart _ _ (al.cells b pb k hkin))
                exact ih _ f out reply fin _ _ P ha tr' al' held'
                  (snt.memory rfl fun o ho => Mem.pointer_write_apart _ _ _ (snt.cells o ho k hkin))
                  m' hrest
              · cases ha
            · cases ha
    | call target args passed =>
      simp only [Tree.run, Event.did, Event.width] at run
      simp only [Tree.value]
      simp only [answer] at ha
      by_cases hal : allocs.contains target = true
      · simp only [hal, ↓reduceIte] at ha
        cases args with
        | nil => simp at ha
        | cons a0 rest0 =>
          cases rest0 with
          | nil => simp at ha
          | cons a1 rest1 =>
            cases a1 with
            | lit n =>
              simp only at ha
              split at ha
              · rename_i hsmall
                cases run with
                | call hno _ _ _ _ => rw [hal] at hno; cases hno
                | fresh hyes hsize hlt hkeep hP hQ hfresh hrest =>
                  rename_i m₁ n'
                  have nn : n' = n := by
                    simp only [List.map, List.getElem?_cons_succ, List.getElem?_cons_zero,
                      Term.eval, Option.some.injEq] at hsize
                    have := congrArg BitVec.toNat hsize
                    simp only [BitVec.toNat_ofNat] at this
                    omega
                  subst nn
                  have tr' := (tr.next 8).memory (fun d hd => (hkeep d hd).2)
                    (fun d hd fl hfl => (hkeep d hd).1 fl hfl)
                  have al0 := (al.next {h with site := h.site+1} (Nat.le_succ _)).memory hP
                  have old : ∀ s n0, f.sizes.lookup s = some n0 → s ≠ h.site := by
                    intro s n0 hs eq
                    have := al.early s n0 hs
                    omega
                  have keepLookup : ∀ s, s ≠ h.site →
                      ((h.site, n') :: f.sizes).lookup s = f.sizes.lookup s := by
                    intro s ne
                    have : (s == h.site) = false := by simpa using ne
                    simp only [List.lookup, this]
                  have al' : Alive p (e.reg self) scope e m0 m₁ {h with site := h.site+1}
                      {f with sizes := (h.site, n') :: f.sizes}
                      (fun b => P b ∨ inObject (e.oracle h.site) n' b) := by
                    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
                    · intro s n0 hs
                      by_cases eq : s = h.site
                      · subst eq
                        exact Nat.lt_succ_self _
                      · rw [keepLookup s eq] at hs
                        exact Nat.lt_succ_of_lt (al.early s n0 hs)
                    · intro x v hx
                      obtain ⟨n0, hn0⟩ := al.known x v hx
                      exact ⟨n0, by rw [keepLookup _ (old _ _ hn0)]; exact hn0⟩
                    · intro x v n0 hx hn0 hin0
                      obtain ⟨n1, hn1⟩ := al.known x v hx
                      rw [keepLookup _ (old _ _ hn1)] at hn0
                      exact al0.words x v n0 hx hn0 hin0
                    · intro s n0 hs
                      by_cases eq : s = h.site
                      · subst eq
                        simp only [List.lookup, beq_self_eq_true, Option.some.injEq] at hs
                        subst hs
                        exact hlt
                      · rw [keepLookup s eq] at hs
                        exact al.small s n0 hs
                    · intro s n0 hs b hb
                      by_cases eq : s = h.site
                      · subst eq
                        simp only [List.lookup, beq_self_eq_true, Option.some.injEq] at hs
                        subst hs
                        exact Or.inr hb
                      · rw [keepLookup s eq] at hs
                        exact Or.inl (al.inP s n0 hs b hb)
                    · intro b pb c hc
                      rcases pb with pb | pb
                      · exact al.cells b pb c hc
                      · exact (hfresh b pb).1 c hc
                    · intro b pb c hc fl hfl
                      rcases pb with pb | pb
                      · exact al.fields b pb c hc fl hfl
                      · exact (hfresh b pb).2.1 c hc fl hfl
                    · intro s n0 s' n1 hs hs' ne b b' hb hb'
                      by_cases eq : s = h.site
                      · subst eq
                        simp only [List.lookup, beq_self_eq_true, Option.some.injEq] at hs
                        subst hs
                        have ne' : s' ≠ h.site := fun q => ne q.symm
                        rw [keepLookup s' ne'] at hs'
                        exact apartW_symm ((hfresh b hb).2.2.1 b' (al.inP s' n1 hs' b' hb'))
                      · rw [keepLookup s eq] at hs
                        by_cases eq' : s' = h.site
                        · subst eq'
                          simp only [List.lookup, beq_self_eq_true, Option.some.injEq] at hs'
                          subst hs'
                          exact (hfresh b' hb').2.2.1 b (al.inP s n0 hs b hb)
                        · rw [keepLookup s' eq'] at hs'
                          exact al.each s n0 s' n1 hs hs' ne b b' hb hb'
                  have held' : Held e m0 m₁ givens {f with sizes := (h.site, n') :: f.sizes}
                      (fun b => P b ∨ inObject (e.oracle h.site) n' b) := by
                    refine ⟨fun g hg => Or.inl (held.inP g hg),
                      fun g hg => (hP _ (held.inP g hg)).trans (held.same g hg), ?_⟩
                    intro g hg s n0 hs b hb
                    by_cases eq : s = h.site
                    · subst eq
                      simp only [List.lookup, beq_self_eq_true, Option.some.injEq] at hs
                      subst hs
                      exact apartW_symm ((hfresh b hb).2.2.1 _ (held.inP g hg))
                    · rw [keepLookup s eq] at hs
                      exact held.apart g hg s n0 hs b hb
                  have snt' : Sent p (e.reg self) scope e m0 m₁ outs
                      {f with sizes := (h.site, n') :: f.sizes}
                      (fun b => P b ∨ inObject (e.oracle h.site) n' b) := by
                    refine ⟨?_, snt.cells, snt.fields, ?_, snt.each, snt.named⟩
                    · intro o ho
                      rw [hQ (o.2, e.reg o.1) (List.mem_map.mpr ⟨o, ho, rfl⟩)]
                      exact snt.holds o ho
                    · intro o ho b pb
                      rcases pb with pb | pb
                      · exact snt.words o ho b pb
                      · exact (hfresh b pb).2.2.2 (o.2, e.reg o.1) (List.mem_map.mpr ⟨o, ho, rfl⟩)
                  exact ih _ _ out reply fin _ _ _ ha tr' al' held' snt' m' hrest
              · cases ha
            | _ => simp at ha
      · have hno : allocs.contains target = false := by simpa using hal
        simp only [hno, Bool.false_eq_true, ↓reduceIte] at ha
        split at ha
        · cases run with
          | call _ hkeep hP hQ hrest =>
            exact ih _ f out reply fin _ _ P ha
              ((tr.next 8).memory (fun d hd => (hkeep d hd).2)
                (fun d hd fl hfl => (hkeep d hd).1 fl hfl))
              ((al.next {h with site := h.site+1} (Nat.le_succ _)).memory hP) (held.memory hP)
              (snt.memory rfl fun o ho => hQ (o.2, e.reg o.1) (List.mem_map.mpr ⟨o, ho, rfl⟩))
              m' hrest
          | fresh hyes _ _ _ _ _ _ _ => rw [hno] at hyes; cases hyes
        · cases ha

/-- Every run of an accepted method, replayed on the memory it started
    with, leaves each state word with the value the analysis gives and
    returns the reply the analysis gives: whatever the registers at
    entry and whatever each untracked load and each call returns. The
    premises are separation of the state, that the called routines
    keep it, that the given words share no byte with it and are kept
    by the calls, and that an allocation returns memory that shares no
    byte with the state, the receiver's pointers, a given word or an
    earlier allocation, and that later calls keep. The protected words
    at entry are the given ones. -/
theorem answer_runs {p : Pointer} {self : Nat} {calls allocs : List Int} {scope : List Cell}
    {givens : List (Nat × Int)} {outs : List (Nat × Pointer)} {t : Tree}
    {out : List (Cell × Val)} {reply : Reply Val} {fin : List (Nat × Val)}
    (ha : answer p self calls allocs scope givens outs t {} {} = some (out, reply, fin))
    (sp : Nat) (e : Env) (m0 m' : Mem) (sep : Sep p (e.reg self) m0 scope)
    (apart : Apart p (e.reg self) m0 scope e givens)
    (clear : Clear p (e.reg self) m0 scope e givens outs)
    (run : Lives p (e.reg self) m0 scope allocs (slotsOf e outs)
      (fun b => ∃ g ∈ givens, b = givenAt e g) m0 (t.run sp e 0 fun _ => 8).1 m') :
    (∀ c ∈ scope, m'.word (c.addr p (e.reg self) m0) =
      ((out.lookup c).getD (.cell c)).eval p e (e.reg self) m0) ∧
    (∀ c ∈ scope, ∀ fl, c.through = some fl →
      m'.pointer p (e.reg self + BitVec.ofInt 64 fl) =
        m0.pointer p (e.reg self + BitVec.ofInt 64 fl)) ∧
    reply.holds p e (e.reg self) m0 m' (t.value sp e 0 fun _ => 8) ∧
    ∀ o ∈ outs, m'.pointer o.2 (e.reg o.1) =
      ((fin.lookup o.1).getD (.given o.1 0)).eval p e (e.reg self) m0 &&& mask o.2.bytes := by
  refine answer_sound p self calls allocs scope givens outs sp e m0 sep t {} {} out reply fin
    m0 _ (fun b => ∃ g ∈ givens, b = givenAt e g) ha ?_ ?_ ?_ ?_ m' run
  · refine ⟨?_, ?_, ?_, ?_, ?_⟩
    · intro s x hs; simp [List.lookup] at hs
    · intro s f hs; simp [List.lookup] at hs
    · intro s v hs; simp [List.lookup] at hs
    · intro c _; rfl
    · intro c _ f _; rfl
  · refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · intro s n hs; simp [List.lookup] at hs
    · intro x v hx; simp [List.lookup] at hx
    · intro x v n hx; simp [List.lookup] at hx
    · intro s n hs; simp [List.lookup] at hs
    · intro s n hs; simp [List.lookup] at hs
    · rintro b ⟨g, hg, rfl⟩ c hc; exact apart.cells g hg c hc
    · rintro b ⟨g, hg, rfl⟩ c hc fl hfl; exact apart.fields g hg c hc fl hfl
    · intro s n s' n' hs; simp [List.lookup] at hs
  · exact ⟨fun g hg => ⟨g, hg, rfl⟩, fun _ _ => rfl,
      by intro g hg s n hs; simp [List.lookup] at hs⟩
  · refine ⟨?_, clear.cells, clear.fields, ?_, clear.each, clear.named⟩
    · intro o _
      simp [Mem.pointer, Fresh.slot, Val.eval, List.lookup]
    · rintro o ho b ⟨g, hg, rfl⟩
      exact clear.givens o ho g hg

/-! ### The same by position, and the obligation

`respond` gives the analysis's result by position: a program for each
state word and one for each word of the reply, over the state words at
entry and the method's inputs. `Answers` is what a method owes, and it
names no instruction. -/

/-- A reply with each of its words put through `g`. -/
def Reply.map {α β : Type} (g : α → β) : Reply α → Reply β
  | .word v => .word (g v)
  | .record ws => .record (ws.map g)
  | .other => .other

/-- The same where `g` can fail on a word. A reply with a word `g`
    fails on says nothing. -/
def Reply.place {α β : Type} (g : α → Option β) : Reply α → Reply β
  | .word v => match g v with
    | some x => .word x
    | none => .other
  | .record ws => match collect (ws.map g) with
    | some xs => .record xs
    | none => .other
  | .other => .other

/-- A model's optional result word as a reply. -/
def Reply.ofOption {α : Type} : Option α → Reply α
  | some v => .word v
  | none => .other

/-- A model's optional result word as a record of that one word. -/
def Reply.ofRecord {α : Type} : Option α → Reply α
  | some v => .record [v]
  | none => .other

/-- A method's inputs after the state words: the words its argument
    registers hold, then the words handed to it by pointer, as memory
    `m` holds them. -/
def inputs (e : Env) (m : Mem) (regs : List Nat) (givens : List (Nat × Int)) : List W :=
  regs.map e.reg ++ givens.map fun g => m.word (givenAt e g)

/-- A value by position: a state word, or an input. A given word's
    position comes after the argument registers'. -/
def Val.locate (scope : List Cell) (regs : List Nat) (givens : List (Nat × Int)) :
    Val → Option Pos
  | .cell c => if scope.contains c then some (.state (place c scope)) else none
  | .arg r => if regs.contains r then some (.arg (place r regs)) else none
  | .given r d =>
    if givens.contains (r, d) then some (.arg (regs.length + place (r, d) givens)) else none
  | .lit n => some (.lit n)
  | .off v d => match v.locate scope regs givens with
    | some v => some (.off v d)
    | none => none
  | .add a b => match a.locate scope regs givens, b.locate scope regs givens with
    | some a, some b => some (.add a b)
    | _, _ => none
  | .sub a b => match a.locate scope regs givens, b.locate scope regs givens with
    | some a, some b => some (.sub a b)
    | _, _ => none
  | .pick rel a b t f =>
    match a.locate scope regs givens, b.locate scope regs givens, t.locate scope regs givens,
        f.locate scope regs givens with
    | some a, some b, some t, some f => some (.pick rel a b t f)
    | _, _, _, _ => none

theorem locate_eval {q : Pointer} {scope : List Cell} {regs : List Nat}
    {givens : List (Nat × Int)} {e : Env} {rcv : W} {m : Mem} :
    ∀ {v : Val} {p : Pos}, v.locate scope regs givens = some p →
      p.eval (scope.map fun c => m.word (c.addr q rcv m)) (inputs e m regs givens) =
        v.eval q e rcv m := by
  intro v
  induction v with
  | cell c =>
    intro p h
    simp only [Val.locate] at h
    split at h
    · rename_i hc
      cases h
      have hin : c ∈ scope := by simpa using hc
      simp only [Pos.eval, Val.eval]
      exact getD_map_place _ _ scope c hin
    · cases h
  | arg r =>
    intro p h
    simp only [Val.locate] at h
    split at h
    · rename_i hc
      cases h
      have hin : r ∈ regs := by simpa using hc
      have lt : place r regs < (regs.map e.reg).length := by
        simpa using place_lt r regs hin
      simp only [Pos.eval, Val.eval, inputs, List.getD_eq_getElem?_getD,
        List.getElem?_append_left lt]
      have := getD_map_place e.reg 0 regs r hin
      simpa [List.getD_eq_getElem?_getD] using this
    · cases h
  | given r d =>
    intro p h
    simp only [Val.locate] at h
    split at h
    · rename_i hc
      cases h
      have hin : (r, d) ∈ givens := by simpa using hc
      have le : (regs.map e.reg).length ≤ regs.length + place (r, d) givens := by simp
      simp only [Pos.eval, Val.eval, inputs, List.getD_eq_getElem?_getD,
        List.getElem?_append_right le, List.length_map, Nat.add_sub_cancel_left]
      have := getD_map_place (fun g : Nat × Int => m.word (givenAt e g)) 0 givens (r, d) hin
      simpa [List.getD_eq_getElem?_getD, givenAt] using this
    · cases h
  | lit n =>
    intro p h
    simp only [Val.locate, Option.some.injEq] at h
    subst h
    rfl
  | off v d ih =>
    intro p h
    simp only [Val.locate] at h
    split at h
    · rename_i pv hv
      cases h
      simp only [Pos.eval, Val.eval, ih hv]
    · cases h
  | add a b iha ihb =>
    intro p h
    simp only [Val.locate] at h
    split at h
    · rename_i pa pb ha hb
      cases h
      simp only [Pos.eval, Val.eval, iha ha, ihb hb]
    · cases h
  | sub a b iha ihb =>
    intro p h
    simp only [Val.locate] at h
    split at h
    · rename_i pa pb ha hb
      cases h
      simp only [Pos.eval, Val.eval, iha ha, ihb hb]
    · cases h
  | pick rel a b t f iha ihb iht ihf =>
    intro p h
    simp only [Val.locate] at h
    split at h
    · rename_i pa pb pt pf ha hb ht hf
      cases h
      simp only [Pos.eval, Val.eval, iha ha, ihb hb, iht ht, ihf hf]
    · cases h

/-- What a method leaves in each state word, and its reply, by position. -/
def respond (p : Pointer) (self : Nat) (calls allocs : List Int) (scope : List Cell)
    (regs : List Nat) (givens : List (Nat × Int)) (t : Tree) : Option (List Pos × Reply Pos) :=
  match answer p self calls allocs scope givens [] t {} {} with
  | some (out, reply, _) =>
    (collect (scope.map fun c =>
        ((out.lookup c).getD (.cell c)).locate scope regs givens)).map fun st =>
      (st, reply.place fun v => v.locate scope regs givens)
  | none => none

/-- The programs applied to `d` state words followed by the inputs. -/
def reply (d : Nat) (code : Option (List Pos × Reply Pos)) (all : List W) :
    Option (List W × Reply W) :=
  code.map fun ps =>
    (ps.1.map fun q => q.eval (all.take d) (all.drop d),
     ps.2.map fun q => q.eval (all.take d) (all.drop d))

/-- On every run replayed on the memory it started with, under
    separation of the state, with given words that share no byte with
    it and with allocations that return memory nothing else occupies,
    the method leaves the state words as `F` gives them, leaves the
    receiver's pointers to them as they were, and delivers the reply
    `G` gives. `F` and `G` are over the state words at entry followed
    by the method's inputs. -/
def Answers (p : Pointer) (self sp : Nat) (allocs : List Int) (scope : List Cell)
    (regs : List Nat) (givens : List (Nat × Int)) (t : Tree) (F : List W → List W)
    (G : List W → Reply W) : Prop :=
  ∀ (e : Env) (m0 m' : Mem), Sep p (e.reg self) m0 scope →
    Apart p (e.reg self) m0 scope e givens →
    Lives p (e.reg self) m0 scope allocs [] (fun b => ∃ g ∈ givens, b = givenAt e g) m0
      (t.run sp e 0 fun _ => 8).1 m' →
    state p (e.reg self) m0 m' scope =
      F (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs givens) ∧
    (∀ c ∈ scope, ∀ fl, c.through = some fl →
      m'.pointer p (e.reg self + BitVec.ofInt 64 fl) =
        m0.pointer p (e.reg self + BitVec.ofInt 64 fl)) ∧
    (G (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs givens)).delivered m'
      (t.value sp e 0 fun _ => 8)

/-- Every reply says at least that the run returned a word. -/
theorem Reply.delivered_other {m : Mem} {value : Option W} {r : Reply W}
    (h : r.delivered m value) : (Reply.other : Reply W).delivered m value := by
  cases r with
  | word v => exact ⟨_, h⟩
  | record ws => obtain ⟨x, hx, _⟩ := h; exact ⟨x, hx⟩
  | other => exact h

/-- A reply the analysis gives, by position, is delivered where it holds. -/
theorem Reply.delivered_of_holds {q : Pointer} {scope : List Cell} {regs : List Nat}
    {givens : List (Nat × Int)} {e : Env} {rcv : W} {m0 m' : Mem} {value : Option W}
    {r : Reply Val} (h : r.holds q e rcv m0 m' value) :
    ((r.place fun v => v.locate scope regs givens).map fun x =>
      x.eval (state q rcv m0 m0 scope) (inputs e m0 regs givens)).delivered m' value := by
  cases r with
  | other => exact h
  | word v =>
    simp only [Reply.place]
    cases hq : v.locate scope regs givens with
    | none => exact Reply.holds_some h
    | some x =>
      show value = some (x.eval (state q rcv m0 m0 scope) (inputs e m0 regs givens))
      have := locate_eval (q := q) (e := e) (rcv := rcv) (m := m0) hq
      simp only [state]
      rw [this]
      exact h
  | record ws =>
    simp only [Reply.place]
    cases hc : collect (ws.map fun v => v.locate scope regs givens) with
    | none => exact Reply.holds_some h
    | some xs =>
      obtain ⟨r, hr, words⟩ := h
      refine ⟨r, hr, ?_⟩
      intro i v hv
      simp only [List.getElem?_map] at hv
      cases hx : xs[i]? with
      | none => simp [hx] at hv
      | some x =>
        simp only [hx, Option.map_some, Option.some.injEq] at hv
        subst hv
        have total := collect_map (fun u : Val => u.locate scope regs givens)
          (fun x => x.eval (state q rcv m0 m0 scope) (inputs e m0 regs givens))
          (fun u => u.eval q e rcv m0)
          (fun u x hx => locate_eval hx) ws xs hc
        have at_i := congrArg (fun l => l[i]?) total
        simp only [List.getElem?_map, hx, Option.map_some] at at_i
        cases hu : ws[i]? with
        | none => simp [hu] at at_i
        | some u =>
          simp only [hu, Option.map_some, Option.some.injEq] at at_i
          rw [words i u hu, at_i]

/-- What the analysis gives, by position, is what every run does. -/
theorem answers_of_respond {p : Pointer} {self : Nat} {calls allocs : List Int}
    {scope : List Cell} {regs : List Nat} {givens : List (Nat × Int)} {t : Tree}
    {st : List Pos} {rp : Reply Pos} (sp : Nat)
    (h : respond p self calls allocs scope regs givens t = some (st, rp)) :
    Answers p self sp allocs scope regs givens t
      (fun all => st.map fun q => q.eval (all.take scope.length) (all.drop scope.length))
      (fun all => rp.map fun q => q.eval (all.take scope.length) (all.drop scope.length)) := by
  intro e m0 m' sep apart run
  simp only [respond] at h
  cases ha : answer p self calls allocs scope givens [] t {} {} with
  | none => simp [ha] at h
  | some pair =>
    obtain ⟨out, rep, fin⟩ := pair
    simp only [ha] at h
    cases hst : collect (scope.map fun c =>
        ((out.lookup c).getD (.cell c)).locate scope regs givens) with
    | none => simp [hst] at h
    | some st' =>
      simp only [hst, Option.map_some, Option.some.injEq, Prod.mk.injEq] at h
      obtain ⟨rfl, rfl⟩ := h
      have clear : Clear p (e.reg self) m0 scope e givens [] := by
        constructor <;> (intro o ho; cases ho)
      obtain ⟨cells, kept, holds, _⟩ := answer_runs ha sp e m0 m' sep apart clear run
      have hlen : (state p (e.reg self) m0 m0 scope).length = scope.length := by simp [state]
      have htake : (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs givens).take
          scope.length = state p (e.reg self) m0 m0 scope := by
        rw [← hlen]; exact List.take_left
      have hdrop : (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs givens).drop
          scope.length = inputs e m0 regs givens := by
        rw [← hlen]; exact List.drop_left
      simp only [htake, hdrop]
      refine ⟨?_, kept, Reply.delivered_of_holds holds⟩
      have hm := collect_map
        (fun c => ((out.lookup c).getD (.cell c)).locate scope regs givens)
        (fun q => q.eval (state p (e.reg self) m0 m0 scope) (inputs e m0 regs givens))
        (fun c => ((out.lookup c).getD (.cell c)).eval p e (e.reg self) m0)
        (fun c q hq => locate_eval hq) scope st' hst
      rw [hm]
      exact List.map_congr_left fun c hin => cells c hin

/-- A method whose analysis agrees with `F` and `G` on every state and
    every input owes them. -/
theorem answers_of_program {p : Pointer} {self : Nat} {calls allocs : List Int}
    {scope : List Cell} {regs : List Nat} {givens : List (Nat × Int)} {t : Tree}
    {F : List W → List W} {G : List W → Reply W} (sp : Nat)
    (h : ∀ (e : Env) (m0 : Mem),
      reply scope.length (respond p self calls allocs scope regs givens t)
          (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs givens) =
        some (F (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs givens),
              G (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs givens))) :
    Answers p self sp allocs scope regs givens t F G := by
  intro e m0 m' sep apart run
  have hrun := h e m0
  cases hr : respond p self calls allocs scope regs givens t with
  | none => simp [reply, hr] at hrun
  | some pair =>
    obtain ⟨st, rp⟩ := pair
    simp only [reply, hr, Option.map_some, Option.some.injEq, Prod.mk.injEq] at hrun
    obtain ⟨hF, hG⟩ := hrun
    have := answers_of_respond sp hr e m0 m' sep apart run
    simp only [hF, hG] at this
    exact this

/-- The same for the state alone: nothing is said of the reply but
    that the run returned. -/
theorem answers_state_of_program {p : Pointer} {self : Nat} {calls allocs : List Int}
    {scope : List Cell} {regs : List Nat} {givens : List (Nat × Int)} {t : Tree}
    {F : List W → List W} (sp : Nat)
    (h : ∀ (e : Env) (m0 : Mem),
      (reply scope.length (respond p self calls allocs scope regs givens t)
          (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs givens)).map Prod.fst =
        some (F (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs givens))) :
    Answers p self sp allocs scope regs givens t F fun _ => .other := by
  intro e m0 m' sep apart run
  have hrun := h e m0
  cases hr : respond p self calls allocs scope regs givens t with
  | none => simp [reply, hr] at hrun
  | some pair =>
    obtain ⟨st, rp⟩ := pair
    simp only [reply, hr, Option.map_some, Option.some.injEq] at hrun
    obtain ⟨hst, kept, hrp⟩ := answers_of_respond sp hr e m0 m' sep apart run
    simp only [hrun] at hst
    exact ⟨hst, kept, Reply.delivered_other hrp⟩

/-- A method that owes a reply owes the state alone as well. -/
theorem Answers.forget {p : Pointer} {self sp : Nat} {allocs : List Int} {scope : List Cell}
    {regs : List Nat} {givens : List (Nat × Int)} {t : Tree} {F : List W → List W}
    {G : List W → Reply W} (h : Answers p self sp allocs scope regs givens t F G) :
    Answers p self sp allocs scope regs givens t F fun _ => .other := by
  intro e m0 m' sep apart run
  obtain ⟨st, kept, rp⟩ := h e m0 m' sep apart run
  exact ⟨st, kept, Reply.delivered_other rp⟩

/-! ### The same request twice

A method whose model step is idempotent leaves the state alone when
it is run again at once with the same request. `Repeats` says that of
the linked method, and `Answers.repeats` carries the model's law over
to it. A run leaves the receiver's pointers to its state as they were,
so the second run finds the state words where the first left them. -/

/-- Two runs in a row on the same receiver with the same inputs, the
    second starting on the memory the first left: the second leaves
    every state word as the first left it. The two runs may differ in
    everything else: the other registers, where the given words are,
    and what each untracked load and each call returns. -/
def Repeats (p : Pointer) (self sp : Nat) (allocs : List Int) (scope : List Cell)
    (regs : List Nat) (givens : List (Nat × Int)) (t : Tree) : Prop :=
  ∀ (e e' : Env) (m0 m1 m2 : Mem), e'.reg self = e.reg self →
    inputs e' m1 regs givens = inputs e m0 regs givens → Sep p (e.reg self) m0 scope →
    Apart p (e.reg self) m0 scope e givens → Apart p (e.reg self) m1 scope e' givens →
    Lives p (e.reg self) m0 scope allocs [] (fun b => ∃ g ∈ givens, b = givenAt e g) m0
      (t.run sp e 0 fun _ => 8).1 m1 →
    Lives p (e.reg self) m1 scope allocs [] (fun b => ∃ g ∈ givens, b = givenAt e' g) m1
      (t.run sp e' 0 fun _ => 8).1 m2 →
    state p (e.reg self) m1 m2 scope = state p (e.reg self) m1 m1 scope

/-- A linked method that owes a step whose state function repeats,
    repeats: the law is the model's, and the method inherits it. -/
theorem Answers.repeats {p : Pointer} {self sp : Nat} {allocs : List Int} {scope : List Cell}
    {regs : List Nat} {givens : List (Nat × Int)} {t : Tree} {F : List W → List W}
    {G : List W → Reply W} (h : Answers p self sp allocs scope regs givens t F G)
    (idem : ∀ s a : List W, s.length = scope.length → a.length = regs.length + givens.length →
      F (F (s ++ a) ++ a) = F (s ++ a)) :
    Repeats p self sp allocs scope regs givens t := by
  intro e e' m0 m1 m2 same args sep apart apart' run1 run2
  obtain ⟨first, kept, _⟩ := h e m0 m1 sep apart run1
  -- The first run left the pointers, so each state word is where it was.
  have addr : ∀ c ∈ scope, c.addr p (e.reg self) m1 = c.addr p (e.reg self) m0 := by
    intro c hc
    cases c with
    | direct o => rfl
    | behind f i =>
      simp only [Cell.addr]
      rw [kept _ hc f rfl]
  have sep1 : Sep p (e.reg self) m1 scope := by
    refine ⟨?_, ?_⟩
    · intro c hc d hd ne
      rw [addr c hc, addr d hd]
      exact sep.cells c hc d hd ne
    · intro c hc d hd f hf
      rw [addr c hc]
      exact sep.fields c hc d hd f hf
  have moved : ∀ m, HaleTrace.state p (e.reg self) m1 m scope =
      HaleTrace.state p (e.reg self) m0 m scope := by
    intro m
    simp only [HaleTrace.state]
    exact List.map_congr_left fun c hc => by rw [addr c hc]
  rw [← same] at run2 apart'
  obtain ⟨second, _, _⟩ := h e' m1 m2 (same ▸ sep1) apart' run2
  rw [same, args] at second
  rw [second, moved m1, first]
  refine idem _ _ ?_ ?_
  · simp [HaleTrace.state]
  · simp [inputs]

/-! ## A claim about one invocation

The model proves a claim about one invocation of a method from the
method's step: the state after it and its reply stand in the claim's
relation to the state before it and the request. A linked method that
owes that step is held to the same relation on the words of its own
run. -/

/-- Every run of a linked method stands in relation `P`: between the
    state words at entry followed by the inputs, the state words the
    run leaves, and a reply the run delivers. A claim about one
    invocation is such a relation, and this is that claim on the
    linked body. The premises are those of `Answers`. The statement
    names no instruction. -/
def Upholds (p : Pointer) (self sp : Nat) (allocs : List Int) (scope : List Cell)
    (regs : List Nat) (givens : List (Nat × Int)) (t : Tree)
    (P : List W → List W → Reply W → Prop) : Prop :=
  ∀ (e : Env) (m0 m' : Mem), Sep p (e.reg self) m0 scope →
    Apart p (e.reg self) m0 scope e givens →
    Lives p (e.reg self) m0 scope allocs [] (fun b => ∃ g ∈ givens, b = givenAt e g) m0
      (t.run sp e 0 fun _ => 8).1 m' →
    ∃ r : Reply W, r.delivered m' (t.value sp e 0 fun _ => 8) ∧
      P (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs givens)
        (state p (e.reg self) m0 m' scope) r

/-- A linked method that owes a step upholds every relation the step
    satisfies: the relation is proved of the model's step alone, and
    the method inherits it. -/
theorem Answers.upholds {p : Pointer} {self sp : Nat} {allocs : List Int} {scope : List Cell}
    {regs : List Nat} {givens : List (Nat × Int)} {t : Tree} {F : List W → List W}
    {G : List W → Reply W} {P : List W → List W → Reply W → Prop}
    (h : Answers p self sp allocs scope regs givens t F G)
    (law : ∀ s a : List W, s.length = scope.length → a.length = regs.length + givens.length →
      P (s ++ a) (F (s ++ a)) (G (s ++ a))) :
    Upholds p self sp allocs scope regs givens t P := by
  intro e m0 m' sep apart run
  obtain ⟨step, _, delivered⟩ := h e m0 m' sep apart run
  refine ⟨_, delivered, ?_⟩
  rw [step]
  exact law _ _ (by simp [HaleTrace.state]) (by simp [inputs])

/-! ### Results written through slots

A method that can fail does not return its result. It writes it
through pointers the caller hands it, the reply through one and the
error's number through another, and returns whether it failed.
`Sends` is `Answers` with those slots: besides the state and the word
returned, it says what each slot holds at return. What the slots mean
is in the functions it is stated with, which come from the model. -/

/-- The given words with each slot's word at entry after them: a slot
    the method leaves alone holds at return what it held at entry. -/
def withSlots (givens : List (Nat × Int)) (outs : List (Nat × Pointer)) : List (Nat × Int) :=
  givens ++ outs.map fun o => (o.1, 0)

/-- What a method leaves in each state word, its reply, and what each
    slot holds at return, by position. -/
def dispatch (p : Pointer) (self : Nat) (calls allocs : List Int) (scope : List Cell)
    (regs : List Nat) (givens : List (Nat × Int)) (outs : List (Nat × Pointer)) (t : Tree) :
    Option (List Pos × Reply Pos × List Pos) :=
  match answer p self calls allocs scope givens outs t {} {} with
  | some (out, reply, fin) =>
    match collect (scope.map fun c =>
        ((out.lookup c).getD (.cell c)).locate scope regs (withSlots givens outs)),
      collect (outs.map fun o =>
        ((fin.lookup o.1).getD (.given o.1 0)).locate scope regs (withSlots givens outs)) with
    | some st, some sl =>
      some (st, reply.place fun v => v.locate scope regs (withSlots givens outs), sl)
    | _, _ => none
  | none => none

/-- The programs applied to `d` state words followed by the inputs. -/
def settle (d : Nat) (code : Option (List Pos × Reply Pos × List Pos)) (all : List W) :
    Option (List W × Reply W × List W) :=
  code.map fun ps =>
    (ps.1.map fun q => q.eval (all.take d) (all.drop d),
     ps.2.1.map fun q => q.eval (all.take d) (all.drop d),
     ps.2.2.map fun q => q.eval (all.take d) (all.drop d))

/-- On every run replayed on the memory it started with, under the
    premises of `Answers` and with result slots that share no byte
    with anything else the proof speaks of, the method leaves the state
    words as `F` gives them, leaves the receiver's pointers to them as
    they were, delivers the reply `G` gives, and leaves in each slot
    the low bytes of the word `H` gives for it. `F`, `G` and `H` are
    over the state words at entry followed by the method's inputs and
    then each slot's word at entry. -/
def Sends (p : Pointer) (self sp : Nat) (allocs : List Int) (scope : List Cell)
    (regs : List Nat) (givens : List (Nat × Int)) (outs : List (Nat × Pointer)) (t : Tree)
    (F : List W → List W) (G : List W → Reply W) (H : List W → List W) : Prop :=
  ∀ (e : Env) (m0 m' : Mem), Sep p (e.reg self) m0 scope →
    Apart p (e.reg self) m0 scope e givens → Clear p (e.reg self) m0 scope e givens outs →
    Lives p (e.reg self) m0 scope allocs (slotsOf e outs)
      (fun b => ∃ g ∈ givens, b = givenAt e g) m0 (t.run sp e 0 fun _ => 8).1 m' →
    state p (e.reg self) m0 m' scope =
      F (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs (withSlots givens outs)) ∧
    (∀ c ∈ scope, ∀ fl, c.through = some fl →
      m'.pointer p (e.reg self + BitVec.ofInt 64 fl) =
        m0.pointer p (e.reg self + BitVec.ofInt 64 fl)) ∧
    (G (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs (withSlots givens outs))).delivered
      m' (t.value sp e 0 fun _ => 8) ∧
    ∀ (i : Nat) (o : Nat × Pointer), outs[i]? = some o →
      m'.pointer o.2 (e.reg o.1) =
        (H (state p (e.reg self) m0 m0 scope ++
          inputs e m0 regs (withSlots givens outs))).getD i 0 &&& mask o.2.bytes

/-- What the analysis gives, by position, is what every run does. -/
theorem sends_of_dispatch {p : Pointer} {self : Nat} {calls allocs : List Int}
    {scope : List Cell} {regs : List Nat} {givens : List (Nat × Int)}
    {outs : List (Nat × Pointer)} {t : Tree} {st : List Pos} {rp : Reply Pos} {sl : List Pos}
    (sp : Nat) (h : dispatch p self calls allocs scope regs givens outs t = some (st, rp, sl)) :
    Sends p self sp allocs scope regs givens outs t
      (fun all => st.map fun q => q.eval (all.take scope.length) (all.drop scope.length))
      (fun all => rp.map fun q => q.eval (all.take scope.length) (all.drop scope.length))
      (fun all => sl.map fun q => q.eval (all.take scope.length) (all.drop scope.length)) := by
  intro e m0 m' sep apart clear run
  simp only [dispatch] at h
  cases ha : answer p self calls allocs scope givens outs t {} {} with
  | none => simp [ha] at h
  | some triple =>
    obtain ⟨out, rep, fin⟩ := triple
    simp only [ha] at h
    cases hst : collect (scope.map fun c =>
        ((out.lookup c).getD (.cell c)).locate scope regs (withSlots givens outs)) with
    | none => simp [hst] at h
    | some st' =>
      cases hsl : collect (outs.map fun o =>
          ((fin.lookup o.1).getD (.given o.1 0)).locate scope regs (withSlots givens outs)) with
      | none => simp [hst, hsl] at h
      | some sl' =>
        simp only [hst, hsl, Option.some.injEq, Prod.mk.injEq] at h
        obtain ⟨rfl, rfl, rfl⟩ := h
        obtain ⟨cells, kept, holds, slots⟩ := answer_runs ha sp e m0 m' sep apart clear run
        have hlen : (state p (e.reg self) m0 m0 scope).length = scope.length := by simp [state]
        have htake : (state p (e.reg self) m0 m0 scope ++
            inputs e m0 regs (withSlots givens outs)).take scope.length =
            state p (e.reg self) m0 m0 scope := by
          rw [← hlen]; exact List.take_left
        have hdrop : (state p (e.reg self) m0 m0 scope ++
            inputs e m0 regs (withSlots givens outs)).drop scope.length =
            inputs e m0 regs (withSlots givens outs) := by
          rw [← hlen]; exact List.drop_left
        simp only [htake, hdrop]
        refine ⟨?_, kept, Reply.delivered_of_holds holds, ?_⟩
        · have hm := collect_map
            (fun c => ((out.lookup c).getD (.cell c)).locate scope regs (withSlots givens outs))
            (fun q => q.eval (state p (e.reg self) m0 m0 scope)
              (inputs e m0 regs (withSlots givens outs)))
            (fun c => ((out.lookup c).getD (.cell c)).eval p e (e.reg self) m0)
            (fun c q hq => locate_eval hq) scope st' hst
          rw [hm]
          exact List.map_congr_left fun c hin => cells c hin
        · intro i o hi
          have hin : o ∈ outs := List.mem_of_getElem? hi
          have hm := collect_map
            (fun o : Nat × Pointer =>
              ((fin.lookup o.1).getD (.given o.1 0)).locate scope regs (withSlots givens outs))
            (fun q => q.eval (state p (e.reg self) m0 m0 scope)
              (inputs e m0 regs (withSlots givens outs)))
            (fun o => ((fin.lookup o.1).getD (.given o.1 0)).eval p e (e.reg self) m0)
            (fun o q hq => locate_eval hq) outs sl' hsl
          rw [hm, slots o hin]
          simp [List.getD_eq_getElem?_getD, List.getElem?_map, hi]

/-- A method whose analysis agrees with `F`, `G` and `H` on every state
    and every input owes them. -/
theorem sends_of_program {p : Pointer} {self : Nat} {calls allocs : List Int}
    {scope : List Cell} {regs : List Nat} {givens : List (Nat × Int)}
    {outs : List (Nat × Pointer)} {t : Tree} {F : List W → List W} {G : List W → Reply W}
    {H : List W → List W} (sp : Nat)
    (h : ∀ (e : Env) (m0 : Mem),
      settle scope.length (dispatch p self calls allocs scope regs givens outs t)
          (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs (withSlots givens outs)) =
        some (F (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs (withSlots givens outs)),
              G (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs (withSlots givens outs)),
              H (state p (e.reg self) m0 m0 scope ++
                inputs e m0 regs (withSlots givens outs)))) :
    Sends p self sp allocs scope regs givens outs t F G H := by
  intro e m0 m' sep apart clear run
  have hrun := h e m0
  cases hr : dispatch p self calls allocs scope regs givens outs t with
  | none => simp [settle, hr] at hrun
  | some triple =>
    obtain ⟨st, rp, sl⟩ := triple
    simp only [settle, hr, Option.map_some, Option.some.injEq, Prod.mk.injEq] at hrun
    obtain ⟨hF, hG, hH⟩ := hrun
    have := sends_of_dispatch sp hr e m0 m' sep apart clear run
    simp only [hF, hG, hH] at this
    exact this

/-! ### The low byte of a returned word

On x86-64 a function returns a flag in a byte register, and the rest of
the word it returns is what the register held before. Its caller reads
the byte. `Tree.low8` is a tree with every returned word cut to its low
byte, which is the tree such a function is held to. -/

theorem ofNat_low8 (n : Nat) : BitVec.ofNat 64 n &&& 255 = BitVec.ofNat 64 (n % 256) := by
  apply BitVec.eq_of_toNat_eq
  have a : n % 2^64 % 2^8 = n % 2^8 := Nat.mod_mod_of_dvd n (by decide)
  have b : n % 256 % 2^64 = n % 256 := Nat.mod_eq_of_lt (by omega)
  have c : (255 : BitVec 64).toNat = 2^8 - 1 := by decide
  rw [BitVec.toNat_and, BitVec.toNat_ofNat, BitVec.toNat_ofNat, c,
    Nat.and_two_pow_sub_one_eq_mod, a, b]

/-- A word's low byte as a term. A literal and a mask by a literal are
    cut, a word joined to one with no low byte is dropped, and a choice
    is the choice of the two low bytes. Any other word is masked. -/
def Term.low8 : Term → Term
  | .lit n => .lit (n % 256)
  | .band t (.lit m) =>
    if m % 256 == 255 then t.low8
    else if m % 256 == 0 then .lit 0
    else .band t.low8 (.lit (m % 256))
  | .bor a b =>
    if a.low8 = .lit 0 then b.low8 else if b.low8 = .lit 0 then a.low8
    else .bor a.low8 b.low8
  | .pick bytes rel a b t f => .pick bytes rel a b t.low8 f.low8
  | t => .band t (.lit 255)

theorem Term.low8_eval (sp : Nat) (w : Nat → Nat) (e : Env) :
    ∀ t : Term, t.low8.eval sp w e = t.eval sp w e &&& 255 := by
  intro t
  induction t with
  | lit n =>
    simp only [Term.low8, Term.eval]
    exact (ofNat_low8 n).symm
  | band a b iha _ =>
    cases b with
    | lit m =>
      have cut : BitVec.ofNat 64 m &&& 255 = BitVec.ofNat 64 (m % 256) := ofNat_low8 m
      simp only [Term.low8]
      split
      · rename_i all
        have : m % 256 = 255 := by simpa using all
        rw [iha]
        simp only [Term.eval]
        rw [BitVec.and_assoc, cut, this]
        rfl
      · split
        · rename_i none_
          have : m % 256 = 0 := by simpa using none_
          simp only [Term.eval]
          rw [BitVec.and_assoc, cut, this]
          simp
        · simp only [Term.eval]
          rw [iha, BitVec.and_assoc, BitVec.and_assoc, cut]
          congr 1
          rw [BitVec.and_comm, ofNat_low8, Nat.mod_mod]
    | _ => simp [Term.low8, Term.eval]
  | bor a b iha ihb =>
    have both : (a.eval sp w e ||| b.eval sp w e) &&& 255 =
        a.low8.eval sp w e ||| b.low8.eval sp w e := by
      rw [iha, ihb]
      apply BitVec.eq_of_getLsbD_eq
      intro i _
      simp only [BitVec.getLsbD_and, BitVec.getLsbD_or]
      cases (a.eval sp w e).getLsbD i <;> cases (b.eval sp w e).getLsbD i <;> simp
    simp only [Term.low8, Term.eval]
    rw [both]
    split
    · rename_i h
      rw [h]
      simp [Term.eval]
    · split
      · rename_i h
        rw [h]
        simp [Term.eval]
      · rfl
  | pick bytes rel a b t f _ _ iht ihf =>
    simp only [Term.low8, Term.eval]
    by_cases h : rel.test bytes (a.eval sp w e) (b.eval sp w e) = true <;> simp [h, iht, ihf]
  | _ => simp [Term.low8, Term.eval]

/-- A tree with every returned word cut to its low byte. -/
def Tree.low8 : Tree → Tree
  | .ret v => .ret v.low8
  | .step ev rest => .step ev rest.low8
  | .branch c yes no => .branch c yes.low8 no.low8
  | .halt => .halt
  | .stuck pc => .stuck pc

/-- It makes the same events and ends the same way. -/
theorem Tree.low8_run (sp : Nat) (e : Env) :
    ∀ (t : Tree) (site : Nat) (w : Nat → Nat), t.low8.run sp e site w = t.run sp e site w := by
  intro t
  induction t with
  | ret v => intros; rfl
  | step ev rest ih => intro site w; simp [Tree.low8, Tree.run, ih]
  | branch c yes no ihy ihn => intro site w; simp [Tree.low8, Tree.run, ihy, ihn]
  | halt => intros; rfl
  | stuck pc => intros; rfl

/-- What it returns is the low byte of what the tree returns. -/
theorem Tree.low8_value (sp : Nat) (e : Env) :
    ∀ (t : Tree) (site : Nat) (w : Nat → Nat),
      t.low8.value sp e site w = (t.value sp e site w).map (· &&& 255) := by
  intro t
  induction t with
  | ret v => intro site w; simp [Tree.low8, Tree.value, Term.low8_eval]
  | step ev rest ih => intro site w; simp [Tree.low8, Tree.value, ih]
  | branch c yes no ihy ihn =>
    intro site w
    simp only [Tree.low8, Tree.value, ihy, ihn]
    split <;> rfl
  | halt => intros; rfl
  | stuck pc => intros; rfl

end HaleTrace
