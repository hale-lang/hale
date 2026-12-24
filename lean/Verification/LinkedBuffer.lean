/- A linked entry that reads and writes the caller's arrays, held to the
   ordered routine of its source.

   `Tree.Meets` is what holds of every run of the tree of an entry on a
   byte memory: a load gives the bytes there now, a store replaces them,
   and a call to one of the `quiet` routines gives any word and may
   change any byte outside the declared arrays. Every load and store of
   the entry has to lie inside them. `Carries` says that each such run
   returns the word of the source routine and leaves the arrays as it
   does, for every memory, every argument and every placement of the
   arrays, overlapping ones included.

   `carries` is the check. It executes the source and the tree on terms
   and keeps the stores in order. Two accesses are taken to be apart
   only where they are a constant distance of at least a word from each
   other, so nothing is assumed of two different arrays. A read is named
   by its address and by the stores before it that could have changed
   it. What the terms alone do not settle is left as a list of
   conditions on words, which are proved separately. -/
namespace HaleTrace.Arrays

abbrev Heap := W → BitVec 8

/-- The `n` bytes at `a`, little-endian. Addresses wrap. -/
def Heap.load (m : Heap) (a : W) (n : Nat) : W :=
  BitVec.ofNat 64 (HaleMemory.readLE (fun i => m (a + BitVec.ofNat 64 i)) 0 n)

def Heap.store (m : Heap) (a : W) (n : Nat) (v : W) : Heap :=
  fun p => if (p - a).toNat < n then HaleMemory.octets v.toNat (p - a).toNat else m p

def _root_.HaleTrace.Env.answer (e : Env) (site : Nat) (x : W) : Env :=
  {e with oracle := fun s => if s = site then x else e.oracle s}

/-- Two memories with the same bytes at the addresses of `A`. -/
def Agree (A : W → Prop) (m₁ m₂ : Heap) : Prop := ∀ a, A a → m₁ a = m₂ a

/-- The `n` bytes at `a` lie in `A`. -/
def Covers (A : W → Prop) (a : W) (n : Nat) : Prop := ∀ i < n, A (a + BitVec.ofNat 64 i)

/-- Every run on a memory ends, with a word and a memory of which `post`
    holds, and touches nothing outside `A` on the way. A call to a
    `quiet` routine gives any word and changes no byte of `A`. A run that
    halts, leaves the reader's fragment or calls another routine meets
    nothing. -/
def _root_.HaleTrace.Tree.Meets (A : W → Prop) (quiet : List Int) (sp : Nat) (post : W → Heap → Prop) :
    Tree → Env → Nat → (Nat → Nat) → Heap → Prop
  | .ret v, e, _, w, m => post (v.eval sp w e) m
  | .halt, _, _, _, _ => False
  | .stuck _, _, _, _, _ => False
  | .branch c y n, e, site, w, m =>
    if c.holds sp w e then y.Meets A quiet sp post e site w m
    else n.Meets A quiet sp post e site w m
  | .step (.load a n) rest, e, site, w, m =>
    Covers A (a.eval sp w e) n ∧
    rest.Meets A quiet sp post (e.answer site (m.load (a.eval sp w e) n)) (site+1)
      (fun s => if s = site then n else w s) m
  | .step (.store a n v) rest, e, site, w, m =>
    Covers A (a.eval sp w e) n ∧
    rest.Meets A quiet sp post e (site+1) (fun s => if s = site then 8 else w s)
      (m.store (a.eval sp w e) n (v.eval sp w e))
  | .step (.call t _ _) rest, e, site, w, m =>
    t ∈ quiet ∧ ∀ x m', Agree A m' m →
      rest.Meets A quiet sp post (e.answer site x) (site+1) (fun s => if s = site then 8 else w s) m'

theorem _root_.HaleTrace.Tree.Meets.mono {A : W → Prop} {quiet : List Int} {sp : Nat} {p q : W → Heap → Prop}
    (h : ∀ x m, p x m → q x m) : ∀ {t : Tree} {e : Env} {site : Nat} {w : Nat → Nat} {m : Heap},
      t.Meets A quiet sp p e site w m → t.Meets A quiet sp q e site w m := by
  intro t
  induction t with
  | ret v => intro _ _ _ _ got; exact h _ _ got
  | halt | stuck => intro _ _ _ _ got; exact got
  | branch c y n ihy ihn =>
    intro e site w m got
    simp only [Tree.Meets] at got ⊢
    split at got <;> rename_i eq <;> simp only [eq, ite_true, ite_false, Bool.false_eq_true]
    · exact ihy got
    · exact ihn got
  | step ev rest ih =>
    intro e site w m got
    cases ev with
    | load a n => exact ⟨got.1, ih got.2⟩
    | store a n v => exact ⟨got.1, ih got.2⟩
    | call t args passed => exact ⟨got.1, fun x m' same => ih (got.2 x m' same)⟩

/-! ### Words as terms -/

/-- A term over the registers at entry and the numbered reads. -/
def _root_.HaleTrace.Term.word (reg c : Nat → W) (t : Term) : W := t.eval 0 (fun _ => 8) ⟨reg, c, fun _ => 0⟩

theorem mask_eight (x : W) : x &&& mask 8 = x := by
  rw [show mask 8 = BitVec.allOnes 64 by decide, BitVec.and_allOnes]

abbrev Lin := W × List (Term × W)

def Lin.scale (k : W) (x : Lin) : Lin := (k * x.1, x.2.map fun p => (p.1, k * p.2))
def Lin.add (x y : Lin) : Lin := (x.1 + y.1, x.2 ++ y.2)

/-- A term as a constant and multiples of what is not a sum. -/
def _root_.HaleTrace.Term.lin : Term → Lin
  | .lit n => (BitVec.ofNat 64 n, [])
  | .plus b d => b.lin.add (BitVec.ofInt 64 d, [])
  | .add a b => a.lin.add b.lin
  | .sub a b => a.lin.add (b.lin.scale (-1))
  | .shl a n => a.lin.scale (BitVec.ofNat 64 1 <<< n)
  | .mul a b =>
    if a.lin.2.isEmpty then b.lin.scale a.lin.1
    else if b.lin.2.isEmpty then a.lin.scale b.lin.1
    else (0, [(.mul a b, 1)])
  | t => (0, [(t, 1)])

def sum (reg c : Nat → W) : List (Term × W) → W
  | [] => 0
  | (t,k) :: xs => k * t.word reg c + sum reg c xs

def Lin.word (reg c : Nat → W) (x : Lin) : W := x.1 + sum reg c x.2

variable {reg c : Nat → W}

theorem sum_append (x y : List (Term × W)) :
    sum reg c (x ++ y) = sum reg c x + sum reg c y := by
  induction x with
  | nil => simp [sum]
  | cons p x ih => simp only [List.cons_append, sum, ih, BitVec.add_assoc]

theorem sum_scale (k : W) (x : List (Term × W)) :
    sum reg c (x.map fun p => (p.1, k * p.2)) = k * sum reg c x := by
  induction x with
  | nil => simp [sum]
  | cons p x ih => simp only [List.map_cons, sum, ih, BitVec.mul_add, BitVec.mul_assoc]

theorem Lin.word_add (x y : Lin) : (x.add y).word reg c = x.word reg c + y.word reg c := by
  simp only [Lin.add, Lin.word, sum_append]
  ac_rfl

theorem Lin.word_scale (k : W) (x : Lin) : (x.scale k).word reg c = k * x.word reg c := by
  simp only [Lin.scale, Lin.word, sum_scale, BitVec.mul_add]

theorem minus (x : W) : (-1) * x = -x := by grind

theorem _root_.HaleTrace.Term.word_lin (t : Term) : t.lin.word reg c = t.word reg c := by
  induction t with
  | lit n => simp [Term.lin, Lin.word, sum, Term.word, Term.eval]
  | plus b d ih =>
    rw [Term.lin, Lin.word_add, ih]
    simp [Lin.word, sum, Term.word, Term.eval]
  | add a b iha ihb => rw [Term.lin, Lin.word_add, iha, ihb]; rfl
  | sub a b iha ihb =>
    rw [Term.lin, Lin.word_add, Lin.word_scale, iha, ihb]
    rw [minus, ← BitVec.sub_eq_add_neg]
    rfl
  | shl a n ih =>
    rw [Term.lin, Lin.word_scale, ih]
    simp only [Term.word, Term.eval]
    rw [BitVec.mul_comm]
    exact (BitVec.shiftLeft_eq_mul_twoPow _ _).symm
  | mul a b iha ihb =>
    rw [Term.lin]
    split
    · rename_i h
      have flat : a.lin.2 = [] := by simpa using h
      rw [Lin.word_scale, ihb]
      have : a.word reg c = a.lin.1 := by rw [← iha]; simp [Lin.word, flat, sum]
      rw [← this]; rfl
    · split
      · rename_i h
        have flat : b.lin.2 = [] := by simpa using h
        rw [Lin.word_scale, iha]
        have : b.word reg c = b.lin.1 := by rw [← ihb]; simp [Lin.word, flat, sum]
        rw [← this, BitVec.mul_comm]; rfl
      · simp [Lin.word, sum]
  | _ => simp [Term.lin, Lin.word, sum]

/-- Multiples that add up to nothing, where `eq` finds equal terms. -/
def cancels (eq : Term → Term → Bool) : Nat → List (Term × W) → Bool
  | _, [] => true
  | 0, _ => false
  | n+1, (t,k) :: xs =>
    let like := xs.filter fun p => eq t p.1
    (like.foldl (fun s p => s + p.2) k == 0) && cancels eq n (xs.filter fun p => !eq t p.1)

theorem gathered {eq : Term → Term → Bool}
    (sound : ∀ a b, eq a b = true → a.word reg c = b.word reg c) (t : Term)
    (xs : List (Term × W)) (k : W) :
    k * t.word reg c + sum reg c xs =
      (xs.filter fun p => eq t p.1).foldl (fun s p => s + p.2) k * t.word reg c +
        sum reg c (xs.filter fun p => !eq t p.1) := by
  induction xs generalizing k with
  | nil => simp [sum]
  | cons p xs ih =>
    cases h : eq t p.1 with
    | true =>
      simp only [List.filter_cons, h, ite_true, Bool.not_true, Bool.false_eq_true, ite_false,
        List.foldl_cons, sum]
      rw [← ih, ← sound _ _ h, BitVec.add_mul, BitVec.add_assoc]
    | false =>
      simp only [List.filter_cons, h, Bool.not_false, ite_true, Bool.false_eq_true, ite_false, sum]
      have := ih k
      calc k * t.word reg c + (p.2 * p.1.word reg c + sum reg c xs)
          = p.2 * p.1.word reg c + (k * t.word reg c + sum reg c xs) := by ac_rfl
        _ = _ := by rw [this]; ac_rfl

theorem cancels_zero {eq : Term → Term → Bool}
    (sound : ∀ a b, eq a b = true → a.word reg c = b.word reg c) :
    ∀ n xs, cancels eq n xs = true → sum reg c xs = 0 := by
  intro n
  induction n with
  | zero => intro xs h; cases xs <;> simp_all [cancels, sum]
  | succ n ih =>
    intro xs h
    cases xs with
    | nil => rfl
    | cons p xs =>
      obtain ⟨t, k⟩ := p
      simp only [cancels, Bool.and_eq_true, beq_iff_eq] at h
      rw [sum, gathered sound, h.1, ih _ h.2]
      simp

/-- The constant by which two terms differ, where they differ by one. -/
def apart (eq : Term → Term → Bool) (a b : Term) : Option W :=
  let d := a.lin.add (b.lin.scale (-1))
  if cancels eq d.2.length d.2 then some d.1 else none

theorem apart_word {eq : Term → Term → Bool}
    (sound : ∀ a b, eq a b = true → a.word reg c = b.word reg c) {a b : Term} {d : W}
    (h : apart eq a b = some d) : a.word reg c = b.word reg c + d := by
  simp only [apart] at h
  split at h
  · rename_i ok
    have zero := cancels_zero sound _ _ ok
    injection h with h
    have total : (a.lin.add (b.lin.scale (-1))).word reg c = d := by
      rw [Lin.word, zero, h]; simp
    rw [Lin.word_add, Lin.word_scale, Term.word_lin, Term.word_lin] at total
    rw [minus, ← BitVec.sub_eq_add_neg] at total
    rw [← total, BitVec.add_comm, BitVec.sub_add_cancel]
  · cases h

/-- Two terms that are the same word whatever the registers and reads.
    `false` says nothing. -/
def same : Nat → Term → Term → Bool := same.alike
where
  atom : Nat → Term → Term → Bool
  | 0, a, b => a == b
  | n+1, a, b => a == b || match a, b with
    | .band a b, .band c d | .bor a b, .bor c d | .bxor a b, .bxor c d | .mul a b, .mul c d =>
      (alike n a c && alike n b d) || (alike n a d && alike n b c)
    | .shr a j, .shr c k => j == k && alike n a c
    | .pick n₁ r₁ a₁ b₁ t₁ f₁, .pick n₂ r₂ a₂ b₂ t₂ f₂ =>
      n₁ == n₂ && r₁ == r₂ && alike n a₁ a₂ && alike n b₁ b₂ && alike n t₁ t₂ && alike n f₁ f₂
    | _, _ => false
  alike : Nat → Term → Term → Bool
  | 0, a, b => a == b
  | n+1, a, b => a == b || apart (atom n) a b == some 0

theorem same_word (n : Nat) :
    (∀ a b, same.atom n a b = true → a.word reg c = b.word reg c) ∧
    (∀ a b, same.alike n a b = true → a.word reg c = b.word reg c) := by
  induction n with
  | zero => constructor <;> · intro a b h; simp only [same.atom, same.alike, beq_iff_eq] at h; rw [h]
  | succ n ih =>
    constructor
    · intro a b h
      simp only [same.atom, Bool.or_eq_true, beq_iff_eq] at h
      rcases h with h | h
      · rw [h]
      · split at h
        all_goals try simp only [Bool.or_eq_true, Bool.and_eq_true, beq_iff_eq] at h
        any_goals
          rcases h with ⟨x, y⟩ | ⟨x, y⟩ <;> have x := ih.2 _ _ x <;> have y := ih.2 _ _ y <;>
          simp only [Term.word, Term.eval] at x y ⊢ <;> rw [x, y] <;>
          first | rfl | exact BitVec.and_comm _ _ | exact BitVec.or_comm _ _
                | exact BitVec.xor_comm _ _ | exact BitVec.mul_comm _ _
        · obtain ⟨j, x⟩ := h
          have x := ih.2 _ _ x
          simp only [Term.word, Term.eval] at x ⊢
          rw [j, x]
        · obtain ⟨⟨⟨⟨⟨n, r⟩, a⟩, b⟩, t⟩, f⟩ := h
          have a := ih.2 _ _ a
          have b := ih.2 _ _ b
          have t := ih.2 _ _ t
          have f := ih.2 _ _ f
          simp only [Term.word, Term.eval] at a b t f ⊢
          rw [n, r, a, b, t, f]
    · intro a b h
      simp only [same.alike, Bool.or_eq_true, beq_iff_eq] at h
      rcases h with h | h
      · rw [h]
      · simpa using apart_word ih.1 h

/-- How far terms are opened to compare them. -/
def depth : Nat := 12
def alike (a b : Term) : Bool := same.alike depth a b
def distance (a b : Term) : Option W := apart (same.atom depth) a b

theorem alike_word {a b : Term} (h : alike a b = true) : a.word reg c = b.word reg c :=
  (same_word depth).2 a b h

theorem distance_word {a b : Term} {d : W} (h : distance a b = some d) :
    a.word reg c = b.word reg c + d := apart_word (same_word depth).1 h

/-! ### Words that need fewer bits

A compiler computes in 32 bits where the source masks the result, and
sign-extends a product's operands where they are known to be small. -/

theorem flipped_top (r : Nat) (h : r < 2^32) : r ^^^ 2^31 = (r + 2^31) % 2^32 := by
  have q := Nat.xor_div_two_pow (a := r) (b := 2^31) (n := 31)
  have m := Nat.xor_mod_two_pow (a := r) (b := 2^31) (n := 31)
  rw [show 2^31 / 2^31 = 1 from rfl] at q
  rw [show 2^31 % 2^31 = 0 from rfl, Nat.xor_zero] at m
  have : r / 2^31 = 0 ∨ r / 2^31 = 1 := by omega
  rcases this with z | z <;> rw [z] at q <;> simp only [Nat.zero_xor, Nat.xor_self] at q <;> omega

theorem _root_.HaleTrace.Term.wide_word (t : Term) :
    t.wide.word reg c = ((t.word reg c).setWidth 32).signExtend 64 := by
  have : ∀ x : W, ((x &&& BitVec.ofNat 64 (2^32 - 1)) ^^^ BitVec.ofNat 64 (2^31)) +
      BitVec.ofInt 64 (-(2^31)) = (x.setWidth 32).signExtend 64 := by
    intro x
    apply BitVec.eq_of_toNat_eq
    have low : (x &&& BitVec.ofNat 64 (2^32 - 1)).toNat = x.toNat % 2^32 := by
      rw [BitVec.toNat_and]; exact Nat.and_two_pow_sub_one_eq_mod _ 32
    have flip : ((x &&& BitVec.ofNat 64 (2^32 - 1)) ^^^ BitVec.ofNat 64 (2^31)).toNat =
        (x.toNat % 2^32 + 2^31) % 2^32 := by
      rw [BitVec.toNat_xor, low, show (BitVec.ofNat 64 (2^31)).toNat = 2^31 from rfl]
      exact flipped_top _ (Nat.mod_lt _ (by decide))
    rw [BitVec.toNat_add, flip, BitVec.toNat_signExtend, BitVec.msb_eq_decide]
    simp only [BitVec.toNat_setWidth]
    have : (BitVec.ofInt 64 (-(2^31))).toNat = 2^64 - 2^31 := by decide
    rw [this]
    split <;> rename_i h <;> simp only [decide_eq_true_eq] at h <;> omega
  exact this _

/-- `t` without what cannot change its low `k` bits. -/
def _root_.HaleTrace.Term.strip (k : Nat) : Term → Term
  | .band a (.lit m) =>
    if m % 2^k = 2^k - 1 then a.strip k else .band (a.strip k) (.lit m)
  | .add a b => .add (a.strip k) (b.strip k)
  | .sub a b => .sub (a.strip k) (b.strip k)
  | .mul a b => .mul (a.strip k) (b.strip k)
  | .plus a d => .plus (a.strip k) d
  | t => t

theorem _root_.HaleTrace.Term.strip_word {k : Nat} (le : k ≤ 64) (t : Term) :
    ((t.strip k).word reg c).setWidth k = (t.word reg c).setWidth k := by
  induction t using Term.strip.induct (k := k) with
  | case1 a m h ih =>
    rw [Term.strip, ite_eq_left h, ih]
    apply BitVec.eq_of_toNat_eq
    simp only [Term.word, Term.eval, BitVec.toNat_setWidth, BitVec.toNat_and, BitVec.toNat_ofNat]
    generalize (Term.eval _ _ _ a).toNat = x
    have dvd : 2^k ∣ 2^64 := Nat.pow_dvd_pow 2 le
    rw [Nat.and_mod_two_pow, Nat.mod_mod_of_dvd _ dvd, h, Nat.and_two_pow_sub_one_eq_mod,
      Nat.mod_mod]
  | case2 a m h ih =>
    rw [Term.strip, ite_eq_right h]
    simp only [Term.word, Term.eval, BitVec.setWidth_and] at ih ⊢
    rw [ih]
  | case3 a b iha ihb =>
    simp only [Term.strip, Term.word, Term.eval, BitVec.setWidth_add _ _ le] at iha ihb ⊢
    rw [iha, ihb]
  | case4 a b iha ihb =>
    simp only [Term.strip, Term.word, Term.eval, BitVec.sub_eq_add_neg, BitVec.setWidth_add _ _ le,
      BitVec.setWidth_neg_of_le le] at iha ihb ⊢
    rw [iha, ihb]
  | case5 a b iha ihb =>
    simp only [Term.strip, Term.word, Term.eval, BitVec.setWidth_mul _ _ le] at iha ihb ⊢
    rw [iha, ihb]
  | case6 a d ih =>
    simp only [Term.strip, Term.word, Term.eval, BitVec.setWidth_add _ _ le] at ih ⊢
    rw [ih]
  | case7 t => rw [Term.strip]; all_goals assumption

/-- Bounds of a word read as a signed number, where the term shows them. -/
def _root_.HaleTrace.Term.range : Term → Option (Int × Int)
  | .lit n => if n < 2^63 then some (n, n) else none
  | .band _ (.lit m) => if m < 2^63 then some (0, m) else none
  | .plus a d => do
    let (lo, hi) ← a.range
    if -(2^63) ≤ lo + d ∧ hi + d < 2^63 then some (lo + d, hi + d) else none
  | .add a b => do
    let (lo, hi) ← a.range
    let (lo', hi') ← b.range
    if -(2^63) ≤ lo + lo' ∧ hi + hi' < 2^63 then some (lo + lo', hi + hi') else none
  | .sub a b => do
    let (lo, hi) ← a.range
    let (lo', hi') ← b.range
    if -(2^63) ≤ lo - hi' ∧ hi - lo' < 2^63 then some (lo - hi', hi - lo') else none
  | _ => none

theorem small_add {x y : W} (lo : -(2^63) ≤ x.toInt + y.toInt) (hi : x.toInt + y.toInt < 2^63) :
    (x + y).toInt = x.toInt + y.toInt := by
  rw [BitVec.toInt_add]; exact Int.bmod_eq_of_le (by omega) (by omega)

theorem small_sub {x y : W} (lo : -(2^63) ≤ x.toInt - y.toInt) (hi : x.toInt - y.toInt < 2^63) :
    (x - y).toInt = x.toInt - y.toInt := by
  rw [BitVec.toInt_sub]; exact Int.bmod_eq_of_le (by omega) (by omega)

theorem small_nat {n : Nat} (h : n < 2^63) : (BitVec.ofNat 64 n).toInt = n := by
  rw [BitVec.toInt_eq_toNat_cond, BitVec.toNat_ofNat]; omega

theorem _root_.HaleTrace.Term.range_word : ∀ {t : Term} {r : Int × Int}, t.range = some r →
    r.1 ≤ (t.word reg c).toInt ∧ (t.word reg c).toInt ≤ r.2 := by
  intro t
  induction t using Term.range.induct with
  | case1 n h =>
    intro r eq
    simp only [Term.range, h, ite_true, Option.some.injEq] at eq
    subst eq
    simp only [Term.word, Term.eval, small_nat h]
    omega
  | case3 a m h =>
    intro r eq
    simp only [Term.range, h, ite_true, Option.some.injEq] at eq
    subst eq
    have : (Term.word reg c (.band a (.lit m))).toNat ≤ m := by
      simp only [Term.word, Term.eval, BitVec.toNat_and, BitVec.toNat_ofNat]
      exact Nat.le_trans Nat.and_le_right (Nat.mod_le _ _)
    rw [BitVec.toInt_eq_toNat_cond]
    simp only
    omega
  | case5 a d ih =>
    intro r eq
    cases ha : a.range with
    | none => simp [Term.range, ha] at eq
    | some p =>
    simp only [Term.range, ha, Option.bind_eq_bind, Option.bind_some] at eq
    split at eq <;> cases eq
    rename_i ok
    have := ih ha
    simp only [Term.word, Term.eval] at this ⊢
    rw [BitVec.toInt_add, BitVec.toInt_ofInt, Int.add_bmod_bmod,
      Int.bmod_eq_of_le (by omega) (by omega)]
    omega
  | case6 a b iha ihb =>
    intro r eq
    cases ha : a.range with
    | none => simp [Term.range, ha] at eq
    | some p =>
    cases hb : b.range with
    | none => simp [Term.range, ha, hb] at eq
    | some q =>
    simp only [Term.range, ha, hb, Option.bind_eq_bind, Option.bind_some] at eq
    split at eq <;> cases eq
    rename_i ok
    have x := iha ha
    have y := ihb hb
    simp only [Term.word, Term.eval] at x y ⊢
    rw [small_add (by omega) (by omega)]
    omega
  | case7 a b iha ihb =>
    intro r eq
    cases ha : a.range with
    | none => simp [Term.range, ha] at eq
    | some p =>
    cases hb : b.range with
    | none => simp [Term.range, ha, hb] at eq
    | some q =>
    simp only [Term.range, ha, hb, Option.bind_eq_bind, Option.bind_some] at eq
    split at eq <;> cases eq
    rename_i ok
    have x := iha ha
    have y := ihb hb
    simp only [Term.word, Term.eval] at x y ⊢
    rw [small_sub (by omega) (by omega)]
    omega
  | case2 n h => intro r eq; simp [Term.range, h] at eq
  | case4 a m h => intro r eq; simp [Term.range, h] at eq
  | _ => intro r eq; simp_all [Term.range]

/-- `a` under a mask, without the mask where `a` fits and without what
    the mask hides where it keeps a run of low bits. -/
def _root_.HaleTrace.Term.masked (a : Term) (m : Nat) : Term :=
  let k := Nat.log2 (m + 1)
  if m + 1 = 2^k ∧ k ≤ 63 then
    match a.range with
    | some (lo, hi) => if 0 ≤ lo ∧ hi ≤ m then a else .band (a.strip k) (.lit m)
    | none => .band (a.strip k) (.lit m)
  else .band a (.lit m)

theorem mask_low {x y : W} {k : Nat} (h : x.setWidth k = y.setWidth k) (le : k ≤ 63) :
    x &&& BitVec.ofNat 64 (2^k - 1) = y &&& BitVec.ofNat 64 (2^k - 1) := by
  have := congrArg BitVec.toNat h
  simp only [BitVec.toNat_setWidth] at this
  have pow : 2^k ≤ 2^63 := Nat.pow_le_pow_right (by omega) le
  apply BitVec.eq_of_toNat_eq
  rw [BitVec.toNat_and, BitVec.toNat_and, BitVec.toNat_ofNat, Nat.mod_eq_of_lt (by omega),
    Nat.and_two_pow_sub_one_eq_mod, Nat.and_two_pow_sub_one_eq_mod, this]

theorem _root_.HaleTrace.Term.masked_word (a : Term) (m : Nat) :
    (a.masked m).word reg c = a.word reg c &&& BitVec.ofNat 64 m := by
  unfold Term.masked
  simp only
  split
  · rename_i run
    generalize Nat.log2 (m + 1) = k at run
    obtain ⟨eq, le⟩ := run
    have eq : m = 2^k - 1 := by omega
    have cut : (Term.band (a.strip k) (.lit m)).word reg c = a.word reg c &&& BitVec.ofNat 64 m := by
      subst eq
      exact mask_low (Term.strip_word (by omega) a) le
    split
    · rename_i lo hi bounds
      split
      · rename_i fits
        have := Term.range_word (reg := reg) (c := c) bounds
        have pow : 2^k ≤ 2^63 := Nat.pow_le_pow_right (by omega) le
        have pos := Nat.two_pow_pos k
        apply BitVec.eq_of_toNat_eq
        have small : (a.word reg c).toNat ≤ m := by
          have := BitVec.toInt_eq_toNat_cond (a.word reg c)
          simp only at *
          split at this <;> omega
        rw [BitVec.toNat_and, BitVec.toNat_ofNat, Nat.mod_eq_of_lt (by omega), eq,
          Nat.and_two_pow_sub_one_eq_mod, Nat.mod_eq_of_lt (by omega)]
      · exact cut
    · exact cut
  · rfl

/-- `t` sign-extended from 32 bits, or `t` where it fits. -/
def _root_.HaleTrace.Term.widened (t : Term) : Term :=
  match t.range with
  | some (lo, hi) => if -(2^31) ≤ lo ∧ hi < 2^31 then t else t.wide
  | none => t.wide

theorem _root_.HaleTrace.Term.widened_word (t : Term) : t.widened.word reg c = t.wide.word reg c := by
  unfold Term.widened
  split
  · rename_i lo hi bounds
    split
    · rename_i fits
      have := Term.range_word (reg := reg) (c := c) bounds
      simp only at this
      rw [Term.wide_word]
      apply BitVec.eq_of_toInt_eq
      rw [BitVec.toInt_signExtend_of_le (by omega), BitVec.toInt_setWidth]
      have at_ := BitVec.toInt_eq_toNat_cond (t.word reg c)
      have lt := (t.word reg c).isLt
      simp only [Int.bmod]
      split at at_ <;> split <;> omega
    · rfl
  · rfl

/-- The same word, with masks and sign extensions that do nothing removed. -/
def _root_.HaleTrace.Term.tidy : Term → Term
  | .plus (.bxor (.band t (.lit m)) (.lit n)) d =>
    if m = 2^32 - 1 ∧ n = 2^31 ∧ d = -(2^31) then t.tidy.widened
    else .plus (.bxor (t.tidy.masked m) (.lit n)) d
  | .band a (.lit m) => a.tidy.masked m
  | .band (.lit m) b => b.tidy.masked m
  | .band a b => .band a.tidy b.tidy
  | .plus a d => .plus a.tidy d
  | .add a b => .add a.tidy b.tidy
  | .sub a b => .sub a.tidy b.tidy
  | .mul a b => .mul a.tidy b.tidy
  | .bor a b => .bor a.tidy b.tidy
  | .bxor a b => .bxor a.tidy b.tidy
  | .shl a n => .shl a.tidy n
  | .shr a n => .shr a.tidy n
  | .pick n r a b t f => .pick n r a.tidy b.tidy t.tidy f.tidy
  | t => t

theorem _root_.HaleTrace.Term.tidy_word (t : Term) : t.tidy.word reg c = t.word reg c := by
  induction t using Term.tidy.induct with
  | case1 t m n d h ih =>
    rw [Term.tidy, ite_eq_left h, Term.widened_word]
    obtain ⟨rfl, rfl, rfl⟩ := h
    simp only [Term.wide_word, ih]
    exact (Term.wide_word t).symm
  | case2 t m n d h ih =>
    rw [Term.tidy, ite_eq_right h]
    have := Term.masked_word (reg := reg) (c := c) t.tidy m
    rw [ih] at this
    simp only [Term.word, Term.eval] at this ⊢
    rw [this]
  | case3 a m ih => rw [Term.tidy, Term.masked_word, ih]; rfl
  | case4 m b other ih =>
    have eq : Term.tidy (.band (.lit m) b) = b.tidy.masked m := by rw [Term.tidy]; exact other
    rw [eq, Term.masked_word, ih, BitVec.and_comm]
    rfl
  | _ =>
    simp only [Term.tidy, Term.word, Term.eval] at *
    try simp_all

/-! ### Memory -/

theorem read_narrow (m : HaleMemory.Bytes) (p n k : Nat) :
    HaleMemory.readLE m p n = HaleMemory.readLE m p (n+k) % 256^n := by
  induction n generalizing p with
  | zero => simp [HaleMemory.readLE, Nat.mod_one]
  | succ n ih =>
    have lt : (m p).toNat < 256 := (m p).isLt
    rw [show n+1+k = (n+k)+1 by omega, HaleMemory.readLE, HaleMemory.readLE, ih (p+1), Nat.pow_succ',
      Nat.mod_mul, Nat.add_mul_mod_self_left, Nat.mod_eq_of_lt lt,
      Nat.add_mul_div_left _ _ (by omega), Nat.div_eq_of_lt lt, Nat.zero_add]

theorem read_lt (m : HaleMemory.Bytes) (p n : Nat) : HaleMemory.readLE m p n < 256^n := by
  induction n generalizing p with
  | zero => simp [HaleMemory.readLE]
  | succ n ih =>
    have := ih (p+1)
    have lt : (m p).toNat < 256 := (m p).isLt
    rw [HaleMemory.readLE, Nat.pow_succ']
    omega

theorem load_narrow (m : Heap) (a : W) {n : Nat} (h : n < 8) :
    m.load a n = m.load a 8 &&& BitVec.ofNat 64 (2^(8*n) - 1) := by
  apply BitVec.eq_of_toNat_eq
  have small := read_lt (fun i => m (a + BitVec.ofNat 64 i)) 0 8
  have part := read_lt (fun i => m (a + BitVec.ofNat 64 i)) 0 n
  have pow : 256^n = 2^(8*n) := by rw [Nat.pow_mul]
  have le : 2^(8*n) ≤ 2^56 := Nat.pow_le_pow_right (by omega) (by omega)
  simp only [Heap.load, BitVec.toNat_and, BitVec.toNat_ofNat]
  rw [Nat.mod_eq_of_lt (a := HaleMemory.readLE _ 0 8) (by simpa using small),
    Nat.mod_eq_of_lt (a := 2^(8*n) - 1) (by omega), Nat.and_two_pow_sub_one_eq_mod,
    Nat.mod_eq_of_lt (by omega), ← pow]
  have := read_narrow (fun i => m (a + BitVec.ofNat 64 i)) 0 n (8-n)
  rwa [show n + (8-n) = 8 by omega] at this

theorem load_ext {m₁ m₂ : Heap} {a : W} {n : Nat}
    (h : ∀ i < n, m₁ (a + BitVec.ofNat 64 i) = m₂ (a + BitVec.ofNat 64 i)) :
    m₁.load a n = m₂.load a n := by
  suffices ∀ k p, p + k ≤ n → HaleMemory.readLE (fun i => m₁ (a + BitVec.ofNat 64 i)) p k =
      HaleMemory.readLE (fun i => m₂ (a + BitVec.ofNat 64 i)) p k from
    congrArg _ (this n 0 (by omega))
  intro k
  induction k with
  | zero => intro _ _; rfl
  | succ k ih =>
    intro p le
    simp only [HaleMemory.readLE, ih (p+1) (by omega), h p (by omega)]

theorem Agree.load {A : W → Prop} {m₁ m₂ : Heap} (h : Agree A m₁ m₂) {a : W} {n : Nat}
    (inside : Covers A a n) : m₁.load a n = m₂.load a n :=
  load_ext fun i lt => h _ (inside i lt)

theorem Agree.store {A : W → Prop} {m₁ m₂ : Heap} (h : Agree A m₁ m₂) (a v : W) (n : Nat) :
    Agree A (m₁.store a n v) (m₂.store a n v) := by
  intro p hp
  unfold Heap.store
  split
  · rfl
  · exact h p hp

/-- Two words at least a word apart, both ways round the address space. -/
def Clear (a b : W) : Prop := 8 ≤ (a - b).toNat ∧ (a - b).toNat ≤ 2^64 - 8

theorem Clear.symm {a b : W} (h : Clear a b) : Clear b a := by
  unfold Clear at *
  bv_omega

theorem load_store (m : Heap) (a v : W) : (m.store a 8 v).load a 8 = v := by
  have : HaleMemory.readLE (fun i => (m.store a 8 v) (a + BitVec.ofNat 64 i)) 0 8 =
      v.toNat % 256^8 := by
    apply HaleMemory.readBytes
    intro i hi
    have off : (a + BitVec.ofNat 64 (0+i) - a).toNat = i := by bv_omega
    simp only [Heap.store, off, hi, ite_true]
  rw [Heap.load, this, Nat.mod_eq_of_lt (show v.toNat < 256^8 from v.isLt)]
  simp

theorem load_clear {a b : W} (h : Clear a b) (m : Heap) (v : W) :
    (m.store b 8 v).load a 8 = m.load a 8 := by
  apply load_ext
  intro i hi
  have : ¬ (a + BitVec.ofNat 64 i - b).toNat < 8 := by unfold Clear at h; bv_omega
  simp only [Heap.store, this, ite_false]

theorem store_twice (m : Heap) (a v w : W) : (m.store a 8 v).store a 8 w = m.store a 8 w := by
  funext p
  simp only [Heap.store]
  split <;> rfl

theorem store_comm {a b : W} (h : Clear a b) (m : Heap) (v w : W) :
    (m.store b 8 w).store a 8 v = (m.store a 8 v).store b 8 w := by
  funext p
  have : ¬ ((p - a).toNat < 8 ∧ (p - b).toNat < 8) := by unfold Clear at h; bv_omega
  simp only [Heap.store]
  split <;> split <;> first | rfl | exact absurd ⟨‹_›, ‹_›⟩ this

theorem octets_read (f : Nat → BitVec 8) : ∀ n p i, i < n →
    HaleMemory.octets (HaleMemory.readLE f p n) i = f (p+i) := by
  intro n
  induction n with
  | zero => intro p i h; omega
  | succ n ih =>
    intro p i h
    have lt := (f p).isLt
    cases i with
    | zero =>
      apply BitVec.eq_of_toNat_eq
      simp only [HaleMemory.octets, HaleMemory.readLE, BitVec.toNat_ofNat, Nat.add_zero]
      omega
    | succ i =>
      rw [HaleMemory.octets, HaleMemory.readLE, show ((f p).toNat + 256 * HaleMemory.readLE f (p+1) n) / 256 =
        HaleMemory.readLE f (p+1) n by omega, ih (p+1) i (by omega), show p + 1 + i = p + (i + 1) by omega]

/-- Storing the word that is there changes nothing. -/
theorem store_load (m : Heap) (a : W) : m.store a 8 (m.load a 8) = m := by
  funext p
  unfold Heap.store
  split
  · rename_i lt
    have small := read_lt (fun i => m (a + BitVec.ofNat 64 i)) 0 8
    rw [Heap.load, BitVec.toNat_ofNat, Nat.mod_eq_of_lt (by simpa using small), octets_read _ _ _ _ lt]
    congr 1
    simp only [Nat.zero_add, BitVec.ofNat_toNat, BitVec.setWidth_eq]
    rw [BitVec.add_comm, BitVec.sub_add_cancel]
  · rfl

/-! ### Reads and stores on terms -/

/-- A stored word: where, and what. The newest store comes first. -/
abbrev Cell := Term × Term

def commit (reg c : Nat → W) (m : Heap) : List Cell → Heap
  | [] => m
  | p :: xs => (commit reg c m xs).store (p.1.word reg c) 8 (p.2.word reg c)

def clear (a : Term) (p : Cell) : Bool :=
  match distance a p.1 with
  | some d => 8 ≤ d.toNat && d.toNat ≤ 2^64 - 8
  | none => false

def exactly (a : Term) (p : Cell) : Bool := distance a p.1 == some 0

theorem clear_word {a : Term} {p : Cell} (h : clear a p = true) :
    Clear (a.word reg c) (p.1.word reg c) := by
  unfold clear at h
  split at h
  · rename_i d eq
    have := distance_word (reg := reg) (c := c) eq
    simp only [Bool.and_eq_true, decide_eq_true_eq] at h
    unfold Clear
    rw [this, BitVec.add_comm, BitVec.add_sub_cancel]
    exact h
  · cases h

theorem exactly_word {a : Term} {p : Cell} (h : exactly a p = true) :
    a.word reg c = p.1.word reg c := by
  have := distance_word (reg := reg) (c := c) (by simpa [exactly] using h)
  simpa using this

/-- What a read at `a` finds after these stores: the word one of them
    left, or the stores that may still have changed it. -/
def seek (a : Term) : List Cell → Term ⊕ List Cell
  | [] => .inr []
  | p :: xs => if exactly a p then .inl p.2 else if clear a p then seek a xs else .inr (p :: xs)

theorem seek_word (a : Term) (m : Heap) : ∀ xs,
    (commit reg c m xs).load (a.word reg c) 8 =
      match seek a xs with
      | .inl v => v.word reg c
      | .inr ys => (commit reg c m ys).load (a.word reg c) 8 := by
  intro xs
  induction xs with
  | nil => rfl
  | cons p xs ih =>
    cases at_ : exactly a p with
    | true =>
      simp only [seek, at_, ite_true, commit]
      rw [exactly_word at_, load_store]
    | false =>
      cases free : clear a p with
      | true =>
        simp only [seek, at_, free, Bool.false_eq_true, ite_false, ite_true, commit]
        rw [load_clear (clear_word free), ih]
      | false => simp only [seek, at_, free, Bool.false_eq_true, ite_false]

/-- The store at `a` and the others, where it commutes with all newer ones. -/
def take (a : Term) : List Cell → Option (Term × List Cell)
  | [] => none
  | p :: xs =>
    if exactly a p then some (p.2, xs)
    else if clear a p then (take a xs).map fun r => (r.1, p :: r.2)
    else none

theorem take_word {a v : Term} (m : Heap) : ∀ {xs rest}, take a xs = some (v, rest) →
    commit reg c m xs = (commit reg c m rest).store (a.word reg c) 8 (v.word reg c) := by
  intro xs
  induction xs with
  | nil => intro _ h; cases h
  | cons p xs ih =>
    intro rest h
    unfold take at h
    split at h
    · rename_i eq
      cases h
      simp only [commit, exactly_word eq]
    · split at h
      · rename_i free
        cases found : take a xs with
        | none => simp [found] at h
        | some r =>
          simp only [found, Option.map_some, Option.some.injEq, Prod.mk.injEq] at h
          obtain ⟨rfl, rfl⟩ := h
          simp only [commit, ih found]
          exact (store_comm (clear_word free) _ _ _).symm
      · cases h

/-- One more store. An older one at the same place is forgotten. -/
def push (a v : Term) (xs : List Cell) : List Cell :=
  match take a xs with
  | some (_, rest) => (a, v) :: rest
  | none => (a, v) :: xs

theorem push_word (a v : Term) (m : Heap) (xs : List Cell) :
    commit reg c m (push a v xs) =
      (commit reg c m xs).store (a.word reg c) 8 (v.word reg c) := by
  unfold push
  split
  · rename_i h
    rw [take_word m h, store_twice]
    rfl
  · rfl

/-- A read of the memory at entry after some stores. The table numbers
    them, the newest first, and a read mentions only older ones. -/
abbrev Read := Term × List Cell

def oracle (reg : Nat → W) (m : Heap) : List Read → Nat → W
  | [] => fun _ => 0
  | r :: rs => fun k =>
    if k = rs.length then (commit reg (oracle reg m rs) m r.2).load (r.1.word reg (oracle reg m rs)) 8
    else oracle reg m rs k

/-- Every read a term mentions is one of the first `n`. -/
def _root_.HaleTrace.Term.within (n : Nat) : Term → Bool
  | .read k => k < n
  | .plus b _ => b.within n
  | .add a b | .sub a b | .mul a b | .band a b | .bor a b | .bxor a b => a.within n && b.within n
  | .shl a _ | .shr a _ => a.within n
  | .result _ => false
  | .pick _ _ a b t f => a.within n && b.within n && t.within n && f.within n
  | _ => true

theorem word_agree {c d : Nat → W} {n : Nat} (h : ∀ k < n, c k = d k) :
    ∀ {t : Term}, t.within n = true → t.word reg c = t.word reg d := by
  intro t
  induction t with
  | read k =>
    intro ok
    simp only [Term.within, decide_eq_true_eq] at ok
    simp only [Term.word, Term.eval, h k ok]
  | plus b k ih => intro ok; have := ih ok; simp only [Term.word, Term.eval] at this ⊢; rw [this]
  | add a b iha ihb | sub a b iha ihb | mul a b iha ihb | band a b iha ihb | bor a b iha ihb
  | bxor a b iha ihb =>
    intro ok
    simp only [Term.within, Bool.and_eq_true] at ok
    have x := iha ok.1
    have y := ihb ok.2
    simp only [Term.word, Term.eval] at x y ⊢
    rw [x, y]
  | shl a k ih | shr a k ih =>
    intro ok; have := ih ok; simp only [Term.word, Term.eval] at this ⊢; rw [this]
  | pick n r a b t f iha ihb iht ihf =>
    intro ok
    simp only [Term.within, Bool.and_eq_true] at ok
    have x := iha ok.1.1.1
    have y := ihb ok.1.1.2
    have z := iht ok.1.2
    have u := ihf ok.2
    simp only [Term.word, Term.eval] at x y z u ⊢
    rw [x, y, z, u]
  | result k => intro ok; cases ok
  | _ => intro _; rfl

def within (n : Nat) (xs : List Cell) : Bool := xs.all fun p => p.1.within n && p.2.within n

theorem commit_agree {c d : Nat → W} {n : Nat} (h : ∀ k < n, c k = d k) (m : Heap) :
    ∀ {xs : List Cell}, within n xs = true → commit reg c m xs = commit reg d m xs := by
  intro xs
  induction xs with
  | nil => intro _; rfl
  | cons p xs ih =>
    intro ok
    simp only [within, List.all_cons, Bool.and_eq_true] at ok
    simp only [commit, word_agree h ok.1.1, word_agree h ok.1.2, ih ok.2]

theorem within_mono {n k : Nat} (le : n ≤ k) : ∀ {t : Term}, t.within n = true → t.within k = true := by
  intro t
  induction t with
  | read s => intro ok; simp only [Term.within, decide_eq_true_eq] at *; omega
  | _ => simp_all [Term.within]

/-- `U` is `T` with later reads in front. -/
def Extends (T U : List Read) : Prop := ∃ new, U = new ++ T

theorem Extends.refl (T : List Read) : Extends T T := ⟨[], rfl⟩
theorem Extends.trans {T U V : List Read} (a : Extends T U) (b : Extends U V) : Extends T V := by
  obtain ⟨x, rfl⟩ := a
  obtain ⟨y, rfl⟩ := b
  exact ⟨y ++ x, by simp⟩
theorem Extends.length {T U : List Read} (h : Extends T U) : T.length ≤ U.length := by
  obtain ⟨x, rfl⟩ := h
  simp

theorem oracle_agree {T U : List Read} (h : Extends T U) (m : Heap) :
    ∀ k < T.length, oracle reg m T k = oracle reg m U k := by
  obtain ⟨new, rfl⟩ := h
  induction new with
  | nil => intro _ _; rfl
  | cons r new ih =>
    intro k lt
    rw [ih k lt]
    have : k ≠ (new ++ T).length := by simp; omega
    simp only [List.cons_append, oracle, this, ite_false]

/-- What holds of a path so far: the reads, the stores, the tests it
    took with their outcomes, and the words the source has shown to lie
    in the declared arrays. -/
structure Path where
  reads : List Read
  cells : List Cell
  tests : List (Test × Bool)
  places : List Term

/-- The path with one more word known to be inside. -/
def Path.visit (s : Path) (a : Term) : Path := {s with places := a :: s.places}

/-- `a` is one of the words known to be inside. -/
def Path.inside (s : Path) (a : Term) : Bool := s.places.any fun p => distance a p == some 0

def _root_.HaleTrace.Test.word (reg c : Nat → W) (t : Test) : Bool :=
  t.rel.test t.bytes (t.a.word reg c) (t.b.word reg c)

/-- The same read as one already in the table, by number. -/
def known (a : Term) (after : List Cell) : List Read → Option Nat
  | [] => none
  | r :: rs =>
    if alike a r.1 && matching after r.2 then some rs.length else known a after rs
where
  matching : List Cell → List Cell → Bool
    | [], [] => true
    | p :: xs, q :: ys => alike p.1 q.1 && alike p.2 q.2 && matching xs ys
    | _, _ => false

theorem matching_word (m : Heap) : ∀ {xs ys : List Cell}, known.matching xs ys = true →
    commit reg c m xs = commit reg c m ys := by
  intro xs
  induction xs with
  | nil => intro ys h; cases ys <;> simp_all [known.matching]
  | cons p xs ih =>
    intro ys h
    cases ys with
    | nil => simp [known.matching] at h
    | cons q ys =>
      simp only [known.matching, Bool.and_eq_true] at h
      simp only [commit, alike_word h.1.1, alike_word h.1.2, ih h.2]

/-- A table in which every read mentions only older ones. -/
def Ordered : List Read → Prop
  | [] => True
  | r :: rs => r.1.within rs.length = true ∧ within rs.length r.2 = true ∧ Ordered rs

theorem known_word {a : Term} {after : List Cell} (m : Heap) : ∀ {T : List Read} {k : Nat},
    Ordered T → known a after T = some k → k < T.length ∧
      (commit reg (oracle reg m T) m after).load (a.word reg (oracle reg m T)) 8 =
        oracle reg m T k := by
  suffices ∀ (U T : List Read) (k : Nat), Extends T U → Ordered T → known a after T = some k →
      k < T.length ∧ (commit reg (oracle reg m U) m after).load (a.word reg (oracle reg m U)) 8 =
        oracle reg m T k from fun {T k} o h => this T T k (.refl _) o h
  intro U T
  induction T with
  | nil => intro k _ _ h; cases h
  | cons r rs ih =>
    intro k ext ord h
    have older : Extends rs U := Extends.trans ⟨[r], rfl⟩ ext
    unfold known at h
    split at h
    · rename_i eq
      cases h
      simp only [Bool.and_eq_true] at eq
      refine ⟨by simp, ?_⟩
      have agree := oracle_agree (reg := reg) older m
      rw [alike_word eq.1, matching_word m eq.2, ← word_agree agree ord.1,
        ← commit_agree agree m ord.2.1]
      simp [oracle]
    · obtain ⟨lt, eq⟩ := ih k older ord.2.2 h
      refine ⟨by simp; omega, ?_⟩
      rw [eq]
      exact oracle_agree ⟨[r], rfl⟩ m k lt

/-- The word at `a` as a term, with the table it is a term over. -/
def Path.read (s : Path) (a : Term) : Term × Path :=
  match seek a s.cells with
  | .inl v => (v, s)
  | .inr after =>
    match known a after s.reads with
    | some k => (.read k, s)
    | none => (.read s.reads.length, {s with reads := (a, after) :: s.reads})

/-- The reads are ordered and the stores mention only them. -/
structure Path.Good (s : Path) : Prop where
  ordered : Ordered s.reads
  cells : within s.reads.length s.cells = true

def Path.word (s : Path) (reg : Nat → W) (m : Heap) (t : Term) : W := t.word reg (oracle reg m s.reads)
def Path.heap (s : Path) (reg : Nat → W) (m : Heap) : Heap :=
  commit reg (oracle reg m s.reads) m s.cells

theorem Path.word_keep {s u : Path} (h : Extends s.reads u.reads) (m : Heap) {t : Term}
    (ok : t.within s.reads.length = true) : u.word reg m t = s.word reg m t :=
  (word_agree (oracle_agree h m) ok).symm

theorem Path.heap_keep {s u : Path} (h : Extends s.reads u.reads) (same : u.cells = s.cells)
    (m : Heap) (ok : s.Good) : u.heap reg m = s.heap reg m := by
  unfold Path.heap
  rw [same]
  exact (commit_agree (oracle_agree h m) m ok.cells).symm

theorem within_cells {n k : Nat} (le : n ≤ k) {xs : List Cell} (ok : within n xs = true) :
    within k xs = true := by
  simp only [within, List.all_eq_true, Bool.and_eq_true] at *
  exact fun p hp => ⟨within_mono le (ok p hp).1, within_mono le (ok p hp).2⟩

theorem seek_below {a : Term} {n : Nat} : ∀ {xs : List Cell}, within n xs = true →
    match seek a xs with
    | .inl v => v.within n = true
    | .inr ys => within n ys = true := by
  intro xs
  induction xs with
  | nil => intro _; rfl
  | cons p xs ih =>
    intro ok
    have parts := ok
    simp only [within, List.all_cons, Bool.and_eq_true] at parts
    cases at_ : exactly a p with
    | true => simp only [seek, at_, ite_true]; exact parts.1.2
    | false =>
      cases free : clear a p with
      | true =>
        simp only [seek, at_, free, Bool.false_eq_true, ite_false, ite_true]
        exact ih parts.2
      | false => simpa only [seek, at_, free, Bool.false_eq_true, ite_false] using ok

/-- A read on terms gives the word that is there, and disturbs nothing. -/
theorem Path.read_word {s : Path} (ok : s.Good) (m : Heap) {a : Term}
    (small : a.within s.reads.length = true) :
    (s.read a).2.Good ∧ Extends s.reads (s.read a).2.reads ∧ (s.read a).2.cells = s.cells ∧
    (s.read a).2.tests = s.tests ∧ (s.read a).1.within (s.read a).2.reads.length = true ∧
    (s.read a).2.word reg m (s.read a).1 = (s.heap reg m).load (s.word reg m a) 8 := by
  have found := seek_word (reg := reg) (c := oracle reg m s.reads) a m s.cells
  have bounds := seek_below (a := a) ok.cells
  unfold Path.read
  split
  · rename_i v eq
    simp only [eq] at found bounds
    exact ⟨ok, .refl _, rfl, rfl, bounds, found.symm⟩
  · rename_i after eq
    simp only [eq] at found bounds
    split
    · rename_i k hit
      obtain ⟨lt, value⟩ := known_word (reg := reg) m ok.ordered hit
      refine ⟨ok, .refl _, rfl, rfl, by simpa [Term.within] using lt, ?_⟩
      refine Eq.trans ?_ (found.trans value).symm
      simp [Path.word, Term.word, Term.eval, mask_eight]
    · have next : Extends s.reads ((a, after) :: s.reads) := ⟨[(a, after)], rfl⟩
      refine ⟨⟨⟨small, bounds, ok.ordered⟩, within_cells next.length ok.cells⟩, next, rfl, rfl,
        by simp [Term.within], ?_⟩
      refine Eq.trans ?_ found.symm
      simp [Path.word, Term.word, Term.eval, mask_eight, oracle]

theorem take_below {a : Term} {n : Nat} : ∀ {xs rest : List Cell} {v : Term},
    within n xs = true → take a xs = some (v, rest) →
      v.within n = true ∧ within n rest = true := by
  intro xs
  induction xs with
  | nil => intro _ _ _ h; cases h
  | cons p xs ih =>
    intro rest v ok h
    simp only [within, List.all_cons, Bool.and_eq_true] at ok
    unfold take at h
    split at h
    · cases h; exact ⟨ok.1.2, ok.2⟩
    · split at h
      · cases found : take a xs with
        | none => simp [found] at h
        | some r =>
          simp only [found, Option.map_some, Option.some.injEq, Prod.mk.injEq] at h
          obtain ⟨rfl, rfl⟩ := h
          have := ih ok.2 found
          refine ⟨this.1, ?_⟩
          simp only [within, List.all_cons, Bool.and_eq_true]
          exact ⟨ok.1, this.2⟩
      · cases h

/-- `v` is the word that is at `a` already. -/
def Path.keeps (s : Path) (a v : Term) : Bool :=
  match seek a s.cells with
  | .inl w => alike v w
  | .inr after =>
    match known a after s.reads with
    | some k => alike v (.read k)
    | none => false

theorem Path.keeps_word {s : Path} (ok : s.Good) (m : Heap) {a v : Term} (h : s.keeps a v = true) :
    s.word reg m v = (s.heap reg m).load (s.word reg m a) 8 := by
  have found := seek_word (reg := reg) (c := oracle reg m s.reads) a m s.cells
  unfold Path.keeps at h
  split at h
  · rename_i w eq
    simp only [eq] at found
    exact (alike_word h).trans found.symm
  · rename_i after eq
    simp only [eq] at found
    split at h
    · rename_i k hit
      refine (alike_word h).trans (Eq.trans ?_ (found.trans (known_word m ok.ordered hit).2).symm)
      simp [Term.word, Term.eval, mask_eight]
    · cases h

/-- A write. One of the word that is there already is none, and compilers
    leave it out. -/
def Path.write (s : Path) (a v : Term) : Path :=
  {s with cells := if s.keeps a v then s.cells else push a v s.cells}

theorem Path.write_word {s : Path} (ok : s.Good) (m : Heap) {a v : Term}
    (ha : a.within s.reads.length = true) (hv : v.within s.reads.length = true) :
    (s.write a v).Good ∧
    (s.write a v).heap reg m = (s.heap reg m).store (s.word reg m a) 8 (s.word reg m v) := by
  cases same : s.keeps a v with
  | true =>
    have eq : s.write a v = s := by simp [Path.write, same]
    rw [eq]
    exact ⟨ok, by rw [Path.keeps_word ok m same, store_load]⟩
  | false =>
  have eq : s.write a v = {s with cells := push a v s.cells} := by simp [Path.write, same]
  rw [eq]
  refine ⟨⟨ok.ordered, ?_⟩, push_word a v m s.cells⟩
  simp only [push]
  split
  · rename_i h
    have := take_below ok.cells h
    simp only [within, List.all_cons, Bool.and_eq_true]
    exact ⟨⟨ha, hv⟩, this.2⟩
  · simp only [within, List.all_cons, Bool.and_eq_true]
    exact ⟨⟨ha, hv⟩, ok.cells⟩

/-! ### Conditions the terms leave open -/

inductive Goal where
  | equal (a b : Term)
  | inside (index : Term) (size : Nat)
  | never

/-- A statement about words alone: under the tests of a path, the goal. -/
structure Condition where
  tests : List (Test × Bool)
  goal : Goal

def Goal.holds (reg c : Nat → W) : Goal → Prop
  | .equal a b => a.word reg c = b.word reg c
  | .inside i n => 0 ≤ (i.word reg c).toInt ∧ (i.word reg c).toInt < n
  | .never => False

def Taken (reg c : Nat → W) : List (Test × Bool) → Prop
  | [] => True
  | p :: ps => p.1.word reg c = p.2 ∧ Taken reg c ps

def Condition.holds (x : Condition) : Prop :=
  ∀ reg c : Nat → W, Taken reg c x.tests → x.goal.holds reg c

def Holds : List Condition → Prop
  | [] => True
  | x :: xs => x.holds ∧ Holds xs

theorem Holds.append {xs ys : List Condition} (h : Holds (xs ++ ys)) : Holds xs ∧ Holds ys := by
  induction xs with
  | nil => exact ⟨trivial, h⟩
  | cons x xs ih => exact ⟨⟨h.1, (ih h.2).1⟩, (ih h.2).2⟩

/-! ### What the tests of a path leave possible

A comparison of `x + c` with a literal holds for the words of one arc of
the circle of 2^64 words, and fails for those of another. Some word is
in every arc of a list only if the start of one of them is. -/

/-- The bit that turns the signed order into the unsigned one. -/
def top : W := 0x8000000000000000#64

theorem top_nat (x : W) : (x + top).toNat = (x.toNat + 9223372036854775808) % 18446744073709551616 := by
  rw [BitVec.toNat_add]; rfl

theorem int_nat (x : W) : x.toInt = if 2 * x.toNat < 18446744073709551616 then (x.toNat : Int) else (x.toNat : Int) - 18446744073709551616 :=
  BitVec.toInt_eq_toNat_cond x

theorem nat_lt (x : W) : x.toNat < 18446744073709551616 := x.isLt

theorem slt_top (x y : W) : x.slt y = decide ((x + top).toNat < (y + top).toNat) := by
  rw [BitVec.slt_eq_decide, top_nat, top_nat, int_nat, int_nat]
  have := nat_lt x; have := nat_lt y
  apply decide_eq_decide.mpr
  generalize x.toNat = a at *; generalize y.toNat = b at *
  split <;> split <;> omega

theorem sle_top (x y : W) : x.sle y = decide ((x + top).toNat < (y + top).toNat + 1) := by
  rw [BitVec.sle_eq_decide, top_nat, top_nat, int_nat, int_nat]
  have := nat_lt x; have := nat_lt y
  apply decide_eq_decide.mpr
  generalize x.toNat = a at *; generalize y.toNat = b at *
  split <;> split <;> omega

theorem flipped_sign (r : Nat) (h : r < 2^64) : r ^^^ 2^63 = (r + 2^63) % 2^64 := by
  have q := Nat.xor_div_two_pow (a := r) (b := 2^63) (n := 63)
  have m := Nat.xor_mod_two_pow (a := r) (b := 2^63) (n := 63)
  rw [show 2^63 / 2^63 = 1 from rfl] at q
  rw [show 2^63 % 2^63 = 0 from rfl, Nat.xor_zero] at m
  have : r / 2^63 = 0 ∨ r / 2^63 = 1 := by omega
  rcases this with z | z <;> rw [z] at q <;> simp only [Nat.zero_xor, Nat.xor_self] at q <;> omega

theorem flip_top (x : W) : x ^^^ top = x + top := by
  apply BitVec.eq_of_toNat_eq
  rw [top_nat, BitVec.toNat_xor]
  exact flipped_sign x.toNat x.isLt

/-- The words `x` with `x + shift` below `size`. -/
structure Arc where
  shift : W
  size : Nat

def Arc.has (a : Arc) (x : W) : Prop := (x + a.shift).toNat < a.size

/-- The words outside the arc. -/
def Arc.other (a : Arc) : Arc := ⟨a.shift - BitVec.ofNat 64 a.size, 18446744073709551616 - a.size⟩

def vacant (xs : List Arc) : Bool :=
  !xs.isEmpty && xs.all fun a => xs.any fun b => !decide ((b.shift - a.shift).toNat < b.size)

theorem Arc.other_has {a : Arc} {x : W} (le : a.size ≤ 18446744073709551616) (h : ¬ a.has x) : a.other.has x := by
  unfold Arc.has Arc.other at *
  simp only
  have : x + (a.shift - BitVec.ofNat 64 a.size) = (x + a.shift) - BitVec.ofNat 64 a.size := by grind
  rw [this]
  have := (x + a.shift).isLt
  rw [BitVec.toNat_sub, BitVec.toNat_ofNat]
  omega

theorem nearest {x : W} : ∀ {xs : List Arc}, xs ≠ [] →
    ∃ a ∈ xs, ∀ b ∈ xs, (x + a.shift).toNat ≤ (x + b.shift).toNat := by
  intro xs
  induction xs with
  | nil => intro h; exact (h rfl).elim
  | cons p xs ih =>
    intro _
    by_cases none : xs = []
    · subst none; exact ⟨p, by simp, by simp⟩
    obtain ⟨a, ha, least⟩ := ih none
    by_cases le : (x + p.shift).toNat ≤ (x + a.shift).toNat
    · refine ⟨p, by simp, fun b hb => ?_⟩
      rcases List.mem_cons.mp hb with rfl | hb
      · exact Nat.le_refl _
      · exact Nat.le_trans le (least b hb)
    · refine ⟨a, by simp [ha], fun b hb => ?_⟩
      rcases List.mem_cons.mp hb with rfl | hb
      · omega
      · exact least b hb

theorem vacant_none {xs : List Arc} (h : vacant xs = true) (x : W) : ¬ ∀ a ∈ xs, a.has x := by
  intro all
  simp only [vacant, Bool.and_eq_true, Bool.not_eq_true', List.isEmpty_eq_false_iff] at h
  obtain ⟨a, ha, least⟩ := nearest (x := x) h.1
  obtain ⟨b, hb, out⟩ := List.any_eq_true.mp (List.all_eq_true.mp h.2 a ha)
  have out : ¬ (b.shift - a.shift).toNat < b.size := by simpa using out
  apply out
  have : b.shift - a.shift = (x + b.shift) - (x + a.shift) := by grind
  have le := least b hb
  have lt := all b hb
  unfold Arc.has at lt
  rw [this, BitVec.toNat_sub_of_le (BitVec.le_def.mpr le)]
  omega

/-- A term as what is not a sum with a literal, and the literal. No term
    is left where the word is a literal. -/
def _root_.HaleTrace.Term.peel : Term → Option Term × W
  | .lit n => (none, BitVec.ofNat 64 n)
  | .plus a d => (a.peel.1, a.peel.2 + BitVec.ofInt 64 d)
  | .add a b =>
    match a.peel, b.peel with
    | (x, k), (none, d) => (x, k + d)
    | (none, k), (x, d) => (x, k + d)
    | _, _ => (some (.add a b), 0)
  | .sub a b =>
    match a.peel, b.peel with
    | (x, k), (none, d) => (x, k - d)
    | (none, k), (some y, d) => (some (.sub (.lit 0) y), k - d)
    | _, _ => (some (.sub a b), 0)
  | .bxor a (.lit n) =>
    if n = 9223372036854775808 then (a.peel.1, a.peel.2 + top) else (some (.bxor a (.lit n)), 0)
  | .mul a b => literal (.mul a b)
  | .shl a n => literal (.shl a n)
  | t => (some t, 0)
where
  literal (t : Term) : Option Term × W := if t.lin.2.isEmpty then (none, t.lin.1) else (some t, 0)

def base (reg c : Nat → W) : Option Term → W
  | none => 0
  | some t => t.word reg c

theorem base_none (k : W) : base reg c none + k = k := by simp [base]

theorem literal_word (t : Term) :
    t.word reg c = base reg c (Term.peel.literal t).1 + (Term.peel.literal t).2 := by
  unfold Term.peel.literal
  split
  · rename_i flat
    rw [← Term.word_lin, Lin.word, List.isEmpty_iff.mp flat]; simp [sum, base]
  · simp [base]

theorem _root_.HaleTrace.Term.peel_word (t : Term) : t.word reg c = base reg c t.peel.1 + t.peel.2 := by
  induction t with
  | lit n => simp [Term.peel, base, Term.word, Term.eval]
  | plus a d ih =>
    simp only [Term.peel, ← BitVec.add_assoc, ← ih]; rfl
  | add a b iha ihb =>
    have e : (Term.add a b).word reg c = a.word reg c + b.word reg c := rfl
    simp only [Term.peel]
    split
    · rename_i x k d ha hb
      rw [e, iha, ihb, ha, hb]; simp only [base]; grind
    · rename_i k x d ha hb
      rw [e, iha, ihb, ha, hb]; simp only [base]; grind
    · simp [base]
  | sub a b iha ihb =>
    have e : (Term.sub a b).word reg c = a.word reg c - b.word reg c := rfl
    simp only [Term.peel]
    split
    · rename_i x k d ha hb
      rw [e, iha, ihb, ha, hb]; simp only [base]; grind
    · rename_i k y d ha hb
      have z : (Term.sub (.lit 0) y).word reg c = 0 - y.word reg c := by simp [Term.word, Term.eval]
      rw [e, iha, ihb, ha, hb]; simp only [base, z]; grind
    · simp [base]
  | bxor a b iha ihb =>
    cases b with
    | lit n =>
      simp only [Term.peel]
      split
      · rename_i eq
        subst eq
        rw [← BitVec.add_assoc, ← iha]
        exact flip_top _
      · simp [base]
    | _ => simp [Term.peel, base]
  | mul a b => exact literal_word _
  | shl a n => exact literal_word _
  | _ => simp [Term.peel, base]

/-- The arc where `x + c` compares so with `k`. -/
def _root_.HaleTrace.Rel.right (c k : W) : Rel → Arc
  | .eq => ⟨c - k, 1⟩
  | .lt => ⟨c + top, (k + top).toNat⟩
  | .le => ⟨c + top, (k + top).toNat + 1⟩

/-- The arc where `k` does not compare so with `x + c`. -/
def _root_.HaleTrace.Rel.left (c k : W) : Rel → Arc
  | .eq => Arc.other ⟨c - k, 1⟩
  | .lt => ⟨c + top, (k + top).toNat + 1⟩
  | .le => ⟨c + top, (k + top).toNat⟩

def Arc.turn (yes : Bool) (a : Arc) : Arc := if yes then a else a.other

/-- What the outcome of a test says of one word: the arc it is in. -/
def _root_.HaleTrace.Test.arc (t : Test) (v : Bool) : Option (Term × Arc) :=
  if t.bytes = 8 then
    match t.a.peel, t.b.peel with
    | (some x, c), (none, k) => some (x, (t.rel.right c k).turn v)
    | (none, k), (some x, c) => some (x, (t.rel.left c k).turn !v)
    | _, _ => none
  else none

theorem equal_arc (x c k : W) : (x + c = k) ↔ (Arc.mk (c - k) 1).has x := by
  unfold Arc.has
  have : x + (c - k) = (x + c) - k := by grind
  simp only [this]
  constructor
  · intro h; simp [h]
  · intro h
    have : (x + c) - k = 0 := BitVec.eq_of_toNat_eq (by simpa using h)
    grind

theorem Arc.turn_has {a : Arc} {x : W} {v : Bool} (le : a.size ≤ 18446744073709551616)
    (h : a.has x ↔ v = true) : (a.turn v).has x := by
  cases v with
  | true => exact h.mpr rfl
  | false => exact Arc.other_has le fun g => by simpa using h.mp g

theorem _root_.HaleTrace.Rel.right_size (c k : W) (r : Rel) : (r.right c k).size ≤ 18446744073709551616 := by
  have := nat_lt (k + top)
  cases r <;> simp only [Rel.right] <;> omega

theorem _root_.HaleTrace.Rel.left_size (c k : W) (r : Rel) : (r.left c k).size ≤ 18446744073709551616 := by
  have := nat_lt (k + top)
  cases r <;> simp only [Rel.left, Arc.other] <;> omega

theorem _root_.HaleTrace.Rel.right_has (x c k : W) (r : Rel) : (r.right c k).has x ↔ r.test 8 (x + c) k = true := by
  cases r with
  | eq => rw [Rel.right, ← equal_arc]; simp only [Rel.test, mask_eight, beq_iff_eq]
  | lt => simp only [Rel.right, Rel.test, slt_top, decide_eq_true_eq, Arc.has, BitVec.add_assoc]
  | le => simp only [Rel.right, Rel.test, sle_top, decide_eq_true_eq, Arc.has, BitVec.add_assoc]

theorem Arc.other_not {a : Arc} {x : W} (pos : 0 < a.size) (le : a.size ≤ 18446744073709551616)
    (h : a.other.has x) : ¬ a.has x := by
  unfold Arc.has Arc.other at *
  simp only at *
  have e : x + (a.shift - BitVec.ofNat 64 a.size) = (x + a.shift) - BitVec.ofNat 64 a.size := by grind
  rw [e, BitVec.toNat_sub, BitVec.toNat_ofNat] at h
  have := nat_lt (x + a.shift)
  omega

theorem _root_.HaleTrace.Rel.left_has (x c k : W) (r : Rel) : (r.left c k).has x ↔ (!r.test 8 k (x + c)) = true := by
  cases r with
  | eq =>
    simp only [Rel.left, Rel.test, mask_eight, Bool.not_eq_true', beq_eq_false_iff_ne]
    constructor
    · intro h e
      exact Arc.other_not (by simp) (by simp) h ((equal_arc x c k).mp e.symm)
    · intro h
      exact Arc.other_has (by simp) fun g => h ((equal_arc x c k).mpr g).symm
  | lt =>
    simp only [Rel.left, Rel.test, slt_top, Arc.has, BitVec.add_assoc, Bool.not_eq_true',
      decide_eq_false_iff_not]
    omega
  | le =>
    simp only [Rel.left, Rel.test, sle_top, Arc.has, BitVec.add_assoc, Bool.not_eq_true',
      decide_eq_false_iff_not]
    omega

theorem _root_.HaleTrace.Test.arc_has {t : Test} {v : Bool} {x : Term} {a : Arc} (h : t.arc v = some (x, a))
    (is : t.word reg c = v) : a.has (x.word reg c) := by
  have pa := Term.peel_word (reg := reg) (c := c) t.a
  have pb := Term.peel_word (reg := reg) (c := c) t.b
  unfold Test.arc at h
  unfold Test.word at is
  split at h
  · rename_i wide
    rw [pa, pb, wide] at is
    split at h
    · rename_i x' o k ha hb
      rw [ha, hb, base_none] at is
      obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj h)
      exact Arc.turn_has (Rel.right_size ..) (by rw [Rel.right_has, ← is]; rfl)
    · rename_i k x' o ha hb
      rw [ha, hb, base_none] at is
      obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj h)
      exact Arc.turn_has (Rel.left_size ..) (by rw [Rel.left_has, ← is]; rfl)
    · cases h
  · cases h

/-- What a mask says of its word, whatever the tests. -/
def _root_.HaleTrace.Term.arc : Term → List Arc
  | .band _ (.lit m) => if m < 18446744073709551616 then [⟨0, m + 1⟩] else []
  | _ => []

theorem masked_has (x : W) (m : Nat) (h : m < 18446744073709551616) :
    (Arc.mk 0 (m + 1)).has (x &&& BitVec.ofNat 64 m) := by
  have e : (x &&& BitVec.ofNat 64 m) + (0 : W) = x &&& BitVec.ofNat 64 m := by simp
  unfold Arc.has
  simp only [e, BitVec.toNat_and, BitVec.toNat_ofNat]
  have : m % 2^64 = m := Nat.mod_eq_of_lt h
  rw [this]
  exact Nat.lt_succ_of_le Nat.and_le_right

theorem _root_.HaleTrace.Term.arc_has {t : Term} {a : Arc} (h : a ∈ t.arc) : a.has (t.word reg c) := by
  unfold Term.arc at h
  split at h
  · split at h
    · rename_i lt
      rw [List.mem_singleton.mp h]
      exact masked_has _ _ lt
    · cases h
  · cases h

/-- What the tests of a path say of one word by name. -/
def tested (x : Term) : List (Test × Bool) → List Arc
  | [] => x.arc
  | (t, v) :: ts =>
    match t.arc v with
    | some (y, a) => if alike x y then a :: tested x ts else tested x ts
    | none => tested x ts

theorem tested_has {x : Term} {a : Arc} : ∀ {ts : List (Test × Bool)}, Taken reg c ts →
    a ∈ tested x ts → a.has (x.word reg c) := by
  intro ts
  induction ts with
  | nil => intro _ h; exact Term.arc_has h
  | cons p ts ih =>
    intro took h
    obtain ⟨t, v⟩ := p
    simp only [tested] at h
    split at h
    · rename_i y b hb
      split at h
      · rename_i same
        rcases List.mem_cons.mp h with rfl | h
        · rw [alike_word same]; exact Test.arc_has hb took.1
        · exact ih took.2 h
      · exact ih took.2 h
    · exact ih took.2 h

/-- The arc of `-x` where `a` is the arc of `x`. -/
def Arc.mirror (a : Arc) : Arc := ⟨BitVec.ofNat 64 a.size - 1 - a.shift, a.size⟩

theorem Arc.mirror_has {a : Arc} {x : W} (h : a.has x) : a.mirror.has (0 - x) := by
  unfold Arc.has Arc.mirror at *
  simp only
  have e : (0 - x) + (BitVec.ofNat 64 a.size - 1 - a.shift) = BitVec.ofNat 64 (a.size - 1) - (x + a.shift) := by
    have : BitVec.ofNat 64 a.size = BitVec.ofNat 64 (a.size - 1) + 1 := by
      rw [show (1 : W) = BitVec.ofNat 64 1 from rfl, ← BitVec.ofNat_add]
      congr 1; omega
    rw [this]; grind
  rw [e]
  by_cases big : 18446744073709551616 < a.size
  · exact Nat.lt_trans (nat_lt _) big
  · have := nat_lt (x + a.shift)
    rw [BitVec.toNat_sub, BitVec.toNat_ofNat]
    omega

/-- Everything the tests of a path say of one word. -/
def arcs (x : Term) (ts : List (Test × Bool)) : List Arc :=
  match x with
  | .sub (.lit 0) y => (tested y ts).map Arc.mirror ++ tested x ts
  | _ => tested x ts

theorem arcs_has {x : Term} {a : Arc} {ts : List (Test × Bool)} (took : Taken reg c ts)
    (h : a ∈ arcs x ts) : a.has (x.word reg c) := by
  unfold arcs at h
  split at h
  · rename_i y
    rcases List.mem_append.mp h with h | h
    · obtain ⟨b, hb, rfl⟩ := List.mem_map.mp h
      have z : (Term.sub (.lit 0) y).word reg c = 0 - y.word reg c := by simp [Term.word, Term.eval]
      rw [z]
      exact Arc.mirror_has (tested_has took hb)
    · exact tested_has took h
  · exact tested_has took h

/-! Two words that are compared with each other are in one of three
orders, and each test of the two leaves some of them. -/

def order (x y : W) : Ordering := if x.slt y then .lt else if x = y then .eq else .gt

def _root_.HaleTrace.Rel.on : Rel → Ordering → Bool
  | .eq, o => o == .eq
  | .lt, o => o == .lt
  | .le, o => o != .gt

theorem _root_.HaleTrace.Rel.on_order (r : Rel) (x y : W) : r.on (order x y) = r.test 8 x y := by
  have le : x.sle y = (x.slt y || decide (x = y)) := by
    rw [BitVec.sle_eq_decide, BitVec.slt_eq_decide, ← Bool.decide_or]
    apply decide_eq_decide.mpr
    rw [← BitVec.toInt_inj]; omega
  have irr : ∀ x : W, x.slt x = false := fun x => by simp [BitVec.slt_eq_decide]
  unfold order
  cases r <;> simp only [Rel.on, Rel.test, mask_eight, le]
  all_goals
    by_cases h : x = y
    · subst h; simp [irr]
    · cases x.slt y <;> simp [h]

theorem order_swap (x y : W) : (order x y).swap = order y x := by
  unfold order
  rw [BitVec.slt_eq_decide, BitVec.slt_eq_decide]
  by_cases h : x = y
  · subst h; simp
  · have : x.toInt ≠ y.toInt := fun e => h (BitVec.toInt_inj.mp e)
    have h' : ¬ y = x := fun e => h e.symm
    by_cases l : x.toInt < y.toInt
    · have : ¬ y.toInt < x.toInt := by omega
      simp [l, this, h']
    · have : y.toInt < x.toInt := by omega
      simp [l, this, h]

/-- Whether a test and its outcome leave the two words in the order `o`. -/
def _root_.HaleTrace.Test.leaves (x y : Term) (o : Ordering) (p : Test × Bool) : Bool :=
  if p.1.bytes != 8 then true
  else if alike p.1.a x && alike p.1.b y then p.1.rel.on o == p.2
  else if alike p.1.a y && alike p.1.b x then p.1.rel.on o.swap == p.2
  else true

/-- The orders of two words that all the tests leave. -/
def orders (x y : Term) (ts : List (Test × Bool)) : List Ordering :=
  [.lt, .eq, .gt].filter fun o => ts.all (Test.leaves x y o)

theorem orders_has {x y : Term} : ∀ {ts : List (Test × Bool)}, Taken reg c ts →
    order (x.word reg c) (y.word reg c) ∈ orders x y ts := by
  intro ts took
  refine List.mem_filter.mpr ⟨by cases order (x.word reg c) (y.word reg c) <;> simp, ?_⟩
  induction ts with
  | nil => rfl
  | cons p ts ih =>
    refine Bool.and_eq_true_iff.mpr ⟨?_, ih took.2⟩
    have here := took.1
    unfold Test.word at here
    unfold Test.leaves
    split
    · rfl
    rename_i wide
    have wide : p.1.bytes = 8 := by simpa using wide
    rw [wide] at here
    split
    · rename_i h
      rw [Bool.and_eq_true] at h
      rw [← alike_word h.1, ← alike_word h.2, Rel.on_order, here]; exact beq_self_eq_true _
    split
    · rename_i h
      rw [Bool.and_eq_true] at h
      rw [order_swap, ← alike_word h.1, ← alike_word h.2, Rel.on_order, here]; exact beq_self_eq_true _
    · rfl

/-- A test of two literals that does not come out so. -/
def _root_.HaleTrace.Test.absurd (t : Test) (v : Bool) : Bool :=
  match t.a.peel, t.b.peel with
  | (none, a), (none, b) => t.rel.test t.bytes a b != v
  | _, _ => false

theorem _root_.HaleTrace.Test.absurd_word {t : Test} {v : Bool} (h : t.absurd v = true) : t.word reg c ≠ v := by
  have pa := Term.peel_word (reg := reg) (c := c) t.a
  have pb := Term.peel_word (reg := reg) (c := c) t.b
  unfold Test.absurd at h
  split at h
  · rename_i ha hb
    simp only [ha, hb, base, BitVec.zero_add] at pa pb
    unfold Test.word
    rw [pa, pb]
    simpa using h
  · cases h

theorem Taken.each {ts : List (Test × Bool)} (took : Taken reg c ts) :
    ∀ p ∈ ts, p.1.word reg c = p.2 := by
  induction ts with
  | nil => intro p hp; cases hp
  | cons q ts ih =>
    intro p hp
    rcases List.mem_cons.mp hp with rfl | hp
    · exact took.1
    · exact ih took.2 p hp

/-- No word passes the tests. Each word tested is tried, a test of two
    literals by itself, and the two words that each other test compares. -/
def refuted (ts : List (Test × Bool)) : Bool :=
  ts.any fun p => match p.1.arc p.2 with
    | some (x, _) => vacant (arcs x ts)
    | none => p.1.absurd p.2 || (orders p.1.a p.1.b ts).isEmpty

theorem refuted_none {ts : List (Test × Bool)} (h : refuted ts = true) : ¬ Taken reg c ts := by
  intro took
  obtain ⟨p, mem, hp⟩ := List.any_eq_true.mp h
  split at hp
  · exact vacant_none hp _ fun a ha => arcs_has took ha
  · rcases Bool.or_eq_true_iff.mp hp with hp | hp
    · exact Test.absurd_word hp (took.each p mem)
    · have := orders_has (x := p.1.a) (y := p.1.b) took
      rw [List.isEmpty_iff.mp hp] at this
      cases this

/-- The tests leave one value of a word, or one order of two words, and
    that makes the two the same. -/
def forced (ts : List (Test × Bool)) (a b : Term) : Bool :=
  (match a.peel, b.peel with
    | (some x, o), (none, k) | (none, k), (some x, o) => vacant ((Arc.mk (o - k) 1).other :: arcs x ts)
    | _, _ => false) || (orders a b ts).all (· == .eq)

theorem forced_word {ts : List (Test × Bool)} {a b : Term} (h : forced ts a b = true)
    (took : Taken reg c ts) : a.word reg c = b.word reg c := by
  have one : ∀ {x : Term} {o k : W}, vacant ((Arc.mk (o - k) 1).other :: arcs x ts) = true →
      x.word reg c + o = k := by
    intro x o k h
    refine Decidable.byContradiction fun out => vacant_none h (x.word reg c) fun a ha => ?_
    rcases List.mem_cons.mp ha with rfl | ha
    · exact Arc.other_has (by simp) fun g => out ((equal_arc _ _ _).mpr g)
    · exact arcs_has took ha
  have pa := Term.peel_word (reg := reg) (c := c) a
  have pb := Term.peel_word (reg := reg) (c := c) b
  rcases Bool.or_eq_true_iff.mp h with h | h
  · split at h <;> try cases h
    all_goals
      rename_i ha hb
      simp only [ha, hb, base, BitVec.zero_add] at pa pb
      have := one h
      grind
  · have := beq_iff_eq.mp (List.all_eq_true.mp h _ (orders_has (x := a) (y := b) took))
    unfold order at this
    split at this
    · cases this
    split at this
    · assumption
    · cases this

/-- What the tests of a path say of one more test, where they decide it. -/
def decided (ts : List (Test × Bool)) (t : Test) : Option Bool :=
  if refuted ((t, false) :: ts) then some true
  else if refuted ((t, true) :: ts) then some false
  else none

theorem decided_word {ts : List (Test × Bool)} {t : Test} {v : Bool} (h : decided ts t = some v)
    (took : Taken reg c ts) : t.word reg c = v := by
  unfold decided at h
  split at h
  · rename_i no
    cases h
    cases hv : t.word reg c with
    | true => rfl
    | false => exact (refuted_none no ⟨hv, took⟩).elim
  split at h
  · rename_i no
    cases h
    cases hv : t.word reg c with
    | false => rfl
    | true => exact (refuted_none no ⟨hv, took⟩).elim
  · cases h

/-- An operation on the bits of two terms, done where both are literals. -/
def _root_.HaleTrace.Term.bits (op : W → W → W) (term : Term → Term → Term) : Term → Term → Term
  | .lit a, .lit b => .lit (op (BitVec.ofNat 64 a) (BitVec.ofNat 64 b)).toNat
  | a, b => term a b

theorem _root_.HaleTrace.Term.bits_word {op : W → W → W} {term : Term → Term → Term}
    (is : ∀ a b, (term a b).word reg c = op (a.word reg c) (b.word reg c)) (a b : Term) :
    (Term.bits op term a b).word reg c = op (a.word reg c) (b.word reg c) := by
  unfold Term.bits
  split
  · simp [Term.word, Term.eval]
  · exact is _ _

/-- A term with each conditional move replaced by what it moves on the
    path, where the tests decide that. -/
def _root_.HaleTrace.Term.chosen (ts : List (Test × Bool)) : Term → Term
  | .pick n r a b t f =>
    match decided ts ⟨n, a, b, r⟩ with
    | some true => t.chosen ts
    | some false => f.chosen ts
    | none => .pick n r a b (t.chosen ts) (f.chosen ts)
  | .plus a d => .plus (a.chosen ts) d
  | .add a b => .add (a.chosen ts) (b.chosen ts)
  | .sub a b => .sub (a.chosen ts) (b.chosen ts)
  | .mul a b => .mul (a.chosen ts) (b.chosen ts)
  | .band a b => Term.bits (· &&& ·) .band (a.chosen ts) (b.chosen ts)
  | .bor a b => Term.bits (· ||| ·) .bor (a.chosen ts) (b.chosen ts)
  | .bxor a b => Term.bits (· ^^^ ·) .bxor (a.chosen ts) (b.chosen ts)
  | .shl a n => .shl (a.chosen ts) n
  | .shr a n => .shr (a.chosen ts) n
  | t => t

theorem _root_.HaleTrace.Term.chosen_word {ts : List (Test × Bool)} (took : Taken reg c ts) (t : Term) :
    (t.chosen ts).word reg c = t.word reg c := by
  induction t with
  | pick n r a b t f _ _ iht ihf =>
    have key : (Term.pick n r a b t f).word reg c =
        if r.test n (a.word reg c) (b.word reg c) then t.word reg c else f.word reg c := rfl
    rw [key]
    unfold Term.chosen
    split
    · rename_i h
      have := decided_word h took
      simp only [Test.word] at this
      rw [this, iht]; rfl
    · rename_i h
      have := decided_word h took
      simp only [Test.word] at this
      rw [this, ihf]; rfl
    · show (if r.test n (a.word reg c) (b.word reg c) then (t.chosen ts).word reg c
        else (f.chosen ts).word reg c) = _
      rw [iht, ihf]
  | band a b iha ihb | bor a b iha ihb | bxor a b iha ihb =>
    rw [Term.chosen, Term.bits_word fun _ _ => rfl, iha, ihb]; rfl
  | _ => simp_all [Term.chosen, Term.word, Term.eval]

/-- What is left to show under tests that may rule each other out. -/
def possible (ts : List (Test × Bool)) (x : Option (List Condition)) : Option (List Condition) :=
  if refuted ts then some [] else x

theorem possible_some {ts : List (Test × Bool)} {x : Option (List Condition)} {cs : List Condition}
    (h : possible ts x = some cs) (took : Taken reg c ts) : x = some cs := by
  unfold possible at h
  split at h
  · rename_i no; exact (refuted_none no took).elim
  · exact h

/-- The tests put the word of `i` below `n`. -/
def confined (ts : List (Test × Bool)) (i : Term) (n : Nat) : Bool :=
  match i.peel with
  | (some x, o) => decide (n < 9223372036854775808) && vacant ((Arc.mk o n).other :: arcs x ts)
  | (none, o) => decide (n < 9223372036854775808) && decide (o.toNat < n)

theorem small_inside {x : W} {n : Nat} (small : n < 9223372036854775808) (h : x.toNat < n) :
    0 ≤ x.toInt ∧ x.toInt < n := by
  rw [BitVec.toInt_eq_toNat_cond]
  split <;> omega

theorem confined_inside {ts : List (Test × Bool)} {i : Term} {n : Nat} (h : confined ts i n = true)
    (took : Taken reg c ts) : 0 ≤ (i.word reg c).toInt ∧ (i.word reg c).toInt < n := by
  have p := Term.peel_word (reg := reg) (c := c) i
  unfold confined at h
  split at h <;> rename_i x o hi <;> simp only [hi, base, Bool.and_eq_true, decide_eq_true_eq] at h p
  · refine small_inside h.1 (Decidable.byContradiction fun out => ?_)
    refine vacant_none h.2 (x.word reg c) fun a ha => ?_
    rcases List.mem_cons.mp ha with rfl | ha
    · refine Arc.other_has (by simp only; omega) ?_
      unfold Arc.has
      rw [← p]; exact out
    · exact arcs_has took ha
  · refine small_inside h.1 ?_
    rw [p]; simpa using h.2

def _root_.HaleTrace.Test.within (n : Nat) (t : Test) : Bool := t.a.within n && t.b.within n

/-- A path that some run has taken, from registers `reg` and memory `m`. -/
structure Path.On (A : W → Prop) (s : Path) (reg : Nat → W) (m : Heap) : Prop where
  good : s.Good
  tests : ∀ p ∈ s.tests, p.1.within s.reads.length = true
  taken : Taken reg (oracle reg m s.reads) s.tests
  places : ∀ p ∈ s.places, p.within s.reads.length = true ∧ Covers A (s.word reg m p) 8

theorem Path.On.visit {A : W → Prop} {s : Path} {m : Heap} (on : s.On A reg m) {a : Term}
    (small : a.within s.reads.length = true) (there : Covers A (s.word reg m a) 8) :
    (s.visit a).On A reg m := by
  refine ⟨⟨on.good.ordered, on.good.cells⟩, on.tests, on.taken, ?_⟩
  intro p hp
  rcases List.mem_cons.mp hp with rfl | hp
  · exact ⟨small, there⟩
  · exact on.places p hp

theorem Path.On.inside {A : W → Prop} {s : Path} {m : Heap} (on : s.On A reg m) {a : Term}
    (h : s.inside a = true) : Covers A (s.word reg m a) 8 := by
  obtain ⟨p, hp, eq⟩ := List.any_eq_true.mp h
  have := distance_word (reg := reg) (c := oracle reg m s.reads) (beq_iff_eq.mp eq)
  rw [show (0 : W) = 0#64 from rfl, BitVec.add_zero] at this
  unfold Path.word
  rw [this]
  exact (on.places p hp).2

theorem Covers.fewer {A : W → Prop} {a : W} {n k : Nat} (h : Covers A a k) (le : n ≤ k) :
    Covers A a n := fun i lt => h i (by omega)

theorem taken_agree {c d : Nat → W} {n : Nat} (h : ∀ k < n, c k = d k) :
    ∀ {ts : List (Test × Bool)}, (∀ p ∈ ts, p.1.within n = true) → Taken reg c ts → Taken reg d ts := by
  intro ts
  induction ts with
  | nil => intro _ _; trivial
  | cons p ts ih =>
    intro ok took
    have here := ok p (by simp)
    simp only [Test.within, Bool.and_eq_true] at here
    refine ⟨?_, ih (fun q hq => ok q (by simp [hq])) took.2⟩
    have := took.1
    unfold Test.word at this ⊢
    rwa [← word_agree h here.1, ← word_agree h here.2]

theorem Path.On.read {A : W → Prop} {s : Path} {m : Heap} (on : s.On A reg m) {a : Term}
    (small : a.within s.reads.length = true) :
    (s.read a).2.On A reg m ∧ Extends s.reads (s.read a).2.reads ∧
    (s.read a).1.within (s.read a).2.reads.length = true ∧
    (s.read a).2.heap reg m = s.heap reg m ∧
    (s.read a).2.word reg m (s.read a).1 = (s.heap reg m).load (s.word reg m a) 8 := by
  obtain ⟨good, ext, cells, tests, small', value⟩ := Path.read_word on.good m small
  refine ⟨⟨good, ?_, ?_, ?_⟩, ext, small', Path.heap_keep ext cells m on.good, value⟩
  · rw [tests]
    intro p hp
    have := on.tests p hp
    simp only [Test.within, Bool.and_eq_true] at this ⊢
    exact ⟨within_mono ext.length this.1, within_mono ext.length this.2⟩
  · rw [tests]
    exact taken_agree (oracle_agree ext m) on.tests on.taken
  · have same : (s.read a).2.places = s.places := by
      unfold Path.read; split
      · rfl
      · split <;> rfl
    rw [same]
    intro p hp
    obtain ⟨le, there⟩ := on.places p hp
    exact ⟨within_mono ext.length le, by rw [Path.word_keep ext m le]; exact there⟩

theorem Path.On.write {A : W → Prop} {s : Path} {m : Heap} (on : s.On A reg m) {a v : Term}
    (ha : a.within s.reads.length = true) (hv : v.within s.reads.length = true) :
    (s.write a v).On A reg m ∧
    (s.write a v).heap reg m = (s.heap reg m).store (s.word reg m a) 8 (s.word reg m v) := by
  obtain ⟨good, heap⟩ := Path.write_word on.good m ha hv
  exact ⟨⟨good, on.tests, on.taken, on.places⟩, heap⟩

/-- What the rest of a check is given, and what it has to answer. -/
abbrev Rest := Term → Path → Option (List Condition)

/-- A run that ended with word `y` and memory `after`, as a path and a
    term on which the rest of the check goes on and holds. -/
def Ended (A : W → Prop) (reg : Nat → W) (m : Heap) (s : Path) (k : Rest) (y : W) (after : Heap) : Prop :=
  ∃ u t cs, k t u = some cs ∧ Holds cs ∧ u.On A reg m ∧ Extends s.reads u.reads ∧
    t.within u.reads.length = true ∧ u.word reg m t = y ∧ u.heap reg m = after

theorem Ended.earlier {A : W → Prop} {m : Heap} {s u : Path} {k : Rest} {y : W} {after : Heap}
    (ext : Extends s.reads u.reads) (h : Ended A reg m u k y after) : Ended A reg m s k y after := by
  obtain ⟨v, t, cs, a, b, c, d, e⟩ := h
  exact ⟨v, t, cs, a, b, c, ext.trans d, e⟩

/-! ### The tree on terms -/

/-- A word of the tree over the registers and the table, where `σ` gives
    the reads made so far. A word a call returned has none. -/
def _root_.HaleTrace.Term.over (σ : Nat → Option Term) : Term → Option Term
  | .arg r => some (.arg r)
  | .lit n => some (.lit n)
  | .read s => σ s
  | .plus b d => (b.over σ).map (.plus · d)
  | .add a b => do return .add (← a.over σ) (← b.over σ)
  | .sub a b => do return .sub (← a.over σ) (← b.over σ)
  | .mul a b => do return .mul (← a.over σ) (← b.over σ)
  | .band a b => do return .band (← a.over σ) (← b.over σ)
  | .bor a b => do return .bor (← a.over σ) (← b.over σ)
  | .bxor a b => do return .bxor (← a.over σ) (← b.over σ)
  | .shl a n => (a.over σ).map (.shl · n)
  | .shr a n => (a.over σ).map (.shr · n)
  | .pick n r a b t f => do
    return .pick n r (← a.over σ) (← b.over σ) (← t.over σ) (← f.over σ)
  | _ => none

theorem _root_.HaleTrace.Term.over_word {σ : Nat → Option Term} {sp : Nat} {w : Nat → Nat} {e : Env} {c : Nat → W}
    {n : Nat}
    (h : ∀ s u, σ s = some u → u.within n = true ∧ u.word e.reg c = e.oracle s &&& mask (w s)) :
    ∀ {t u : Term}, t.over σ = some u → u.within n = true ∧ u.word e.reg c = t.eval sp w e := by
  intro t
  induction t with
  | read s => intro u eq; exact h s u eq
  | arg r => intro u eq; cases eq; exact ⟨rfl, rfl⟩
  | lit n => intro u eq; cases eq; exact ⟨rfl, rfl⟩
  | frame | image | result | fresh => intro u eq; cases eq
  | plus b d ih | shl b d ih | shr b d ih =>
    intro u eq
    cases hb : b.over σ with
    | none => simp [Term.over, hb] at eq
    | some x =>
      simp only [Term.over, hb, Option.map_some, Option.some.injEq] at eq
      subst eq
      obtain ⟨p, q⟩ := ih hb
      refine ⟨p, ?_⟩
      simp only [Term.word, Term.eval] at q ⊢
      rw [q]
  | add a b iha ihb | sub a b iha ihb | mul a b iha ihb | band a b iha ihb | bor a b iha ihb
  | bxor a b iha ihb =>
    intro u eq
    cases ha : a.over σ with
    | none => simp [Term.over, ha] at eq
    | some x =>
      cases hb : b.over σ with
      | none => simp [Term.over, ha, hb] at eq
      | some y =>
        simp [Term.over, ha, hb] at eq
        subst eq
        obtain ⟨p, q⟩ := iha ha
        obtain ⟨p', q'⟩ := ihb hb
        refine ⟨by simp [Term.within, p, p'], ?_⟩
        simp only [Term.word, Term.eval] at q q' ⊢
        rw [q, q']
  | pick bytes rel a b t f iha ihb iht ihf =>
    intro u eq
    cases ha : a.over σ with
    | none => simp [Term.over, ha] at eq
    | some x =>
      cases hb : b.over σ with
      | none => simp [Term.over, ha, hb] at eq
      | some y =>
        cases ht : t.over σ with
        | none => simp [Term.over, ha, hb, ht] at eq
        | some z =>
          cases hf : f.over σ with
          | none => simp [Term.over, ha, hb, ht, hf] at eq
          | some z' =>
            simp [Term.over, ha, hb, ht, hf] at eq
            subst eq
            obtain ⟨p₁, q₁⟩ := iha ha
            obtain ⟨p₂, q₂⟩ := ihb hb
            obtain ⟨p₃, q₃⟩ := iht ht
            obtain ⟨p₄, q₄⟩ := ihf hf
            refine ⟨by simp [Term.within, p₁, p₂, p₃, p₄], ?_⟩
            simp only [Term.word, Term.eval] at q₁ q₂ q₃ q₄ ⊢
            rw [q₁, q₂, q₃, q₄]

def note (σ : Nat → Option Term) (site : Nat) (u : Option Term) : Nat → Option Term :=
  fun s => if s = site then u else σ s

/-- What a load of `n` bytes keeps of the word there. -/
def _root_.HaleTrace.Term.low (n : Nat) (t : Term) : Term := if n = 8 then t else .band t (.lit (2^(8*n) - 1))

/-- `m ^ x` as `m - x` where the tests put `x` at most at `m`, a mask of
    low bits. Compilers write the last index of an array this way. -/
def _root_.HaleTrace.Term.under (ts : List (Test × Bool)) : Term → Term
  | .bxor x (.lit m) =>
    if (List.range 63).any (fun k => 2^k - 1 == m) && confined ts x (m + 1) then .sub (.lit m) x
    else .bxor x (.lit m)
  | .plus a d => .plus (a.under ts) d
  | .add a b => .add (a.under ts) (b.under ts)
  | .sub a b => .sub (a.under ts) (b.under ts)
  | .shl a n => .shl (a.under ts) n
  | t => t

theorem complement {x k : Nat} (h : x < 2^k) : x ^^^ (2^k - 1) = 2^k - 1 - x := by
  have e : 2^k - 1 - x = 2^k - (x + 1) := by omega
  rw [e]
  apply Nat.eq_of_testBit_eq
  intro i
  rw [Nat.testBit_xor, Nat.testBit_two_pow_sub_one, Nat.testBit_two_pow_sub_succ h]
  by_cases lt : i < k
  · simp [lt]
  · have : x < 2^i := Nat.lt_of_lt_of_le h (Nat.pow_le_pow_right (by decide) (by omega))
    simp [lt, Nat.testBit_lt_two_pow this]

theorem _root_.HaleTrace.Term.under_word {ts : List (Test × Bool)} (took : Taken reg c ts) {n : Nat} (t : Term) :
    (t.under ts).word reg c = t.word reg c ∧ (t.within n = true → (t.under ts).within n = true) := by
  induction t with
  | bxor x m ihx ihm =>
    cases m with
    | lit m =>
      simp only [Term.under]
      split
      · rename_i ok
        simp only [Bool.and_eq_true] at ok
        obtain ⟨k, hk, eq⟩ := List.any_eq_true.mp ok.1
        have hk : k < 63 := by simpa using hk
        have eq : 2^k - 1 = m := by simpa using eq
        obtain ⟨lo, hi⟩ := confined_inside ok.2 took
        refine ⟨?_, fun h => by simpa [Term.within] using h⟩
        change BitVec.ofNat 64 m - x.word reg c = x.word reg c ^^^ BitVec.ofNat 64 m
        have pos : 0 < 2^k := Nat.two_pow_pos k
        have big : 2^k ≤ 2^62 := Nat.pow_le_pow_right (by decide) (by omega)
        have lt : (x.word reg c).toNat < 2^k := by
          rw [BitVec.toInt_eq_toNat_cond] at lo hi
          split at lo <;> omega
        apply BitVec.eq_of_toNat_eq
        have small : m % 2^64 = m := Nat.mod_eq_of_lt (by omega)
        rw [BitVec.toNat_xor, BitVec.toNat_sub, BitVec.toNat_ofNat, small, ← eq, complement lt]
        have := (x.word reg c).isLt
        omega
      · exact ⟨rfl, id⟩
    | _ => exact ⟨rfl, id⟩
  | plus a d ih =>
    refine ⟨?_, ih.2⟩
    change (a.under ts).word reg c + _ = a.word reg c + _
    rw [ih.1]
  | add a b iha ihb =>
    refine ⟨?_, fun h => ?_⟩
    · change (a.under ts).word reg c + (b.under ts).word reg c = a.word reg c + b.word reg c
      rw [iha.1, ihb.1]
    · simp only [Term.within, Bool.and_eq_true] at h
      simp only [Term.under, Term.within, Bool.and_eq_true]
      exact ⟨iha.2 h.1, ihb.2 h.2⟩
  | sub a b iha ihb =>
    refine ⟨?_, fun h => ?_⟩
    · change (a.under ts).word reg c - (b.under ts).word reg c = a.word reg c - b.word reg c
      rw [iha.1, ihb.1]
    · simp only [Term.within, Bool.and_eq_true] at h
      simp only [Term.under, Term.within, Bool.and_eq_true]
      exact ⟨iha.2 h.1, ihb.2 h.2⟩
  | shl a k ih =>
    refine ⟨?_, ih.2⟩
    change (a.under ts).word reg c <<< k = a.word reg c <<< k
    rw [ih.1]
  | _ => exact ⟨rfl, id⟩

/-- An address, as the tests of the path let it be written. -/
def _root_.HaleTrace.Term.place (ts : List (Test × Bool)) (σ : Nat → Option Term) (t : Term) : Option Term :=
  (t.over σ).map (·.under ts)

theorem _root_.HaleTrace.Term.place_word {σ : Nat → Option Term} {sp : Nat} {w : Nat → Nat} {e : Env} {c : Nat → W}
    {n : Nat} {ts : List (Test × Bool)} (took : Taken e.reg c ts)
    (h : ∀ s u, σ s = some u → u.within n = true ∧ u.word e.reg c = e.oracle s &&& mask (w s))
    {t u : Term} (eq : t.place ts σ = some u) : u.within n = true ∧ u.word e.reg c = t.eval sp w e := by
  obtain ⟨v, hv, rfl⟩ := Option.map_eq_some_iff.mp eq
  obtain ⟨small, value⟩ := Term.over_word (sp := sp) h hv
  obtain ⟨word, keep⟩ := Term.under_word took (n := n) v
  exact ⟨keep small, word.trans value⟩

/-! ### Evaluated state

The kernel evaluates a definition's arguments where they are used, and
again at each use. The check hands its terms and its path on through
these, which build them first. They change nothing. -/

def _root_.HaleTrace.Term.force {α : Type} : Term → (Term → α) → α
  | .arg r, k => k (.arg r)
  | .lit n, k => k (.lit n)
  | .plus a d, k => a.force fun a => k (.plus a d)
  | .read i, k => k (.read i)
  | .add a b, k => a.force fun a => b.force fun b => k (.add a b)
  | .sub a b, k => a.force fun a => b.force fun b => k (.sub a b)
  | .mul a b, k => a.force fun a => b.force fun b => k (.mul a b)
  | .band a b, k => a.force fun a => b.force fun b => k (.band a b)
  | .bor a b, k => a.force fun a => b.force fun b => k (.bor a b)
  | .bxor a b, k => a.force fun a => b.force fun b => k (.bxor a b)
  | .shl a n, k => a.force fun a => k (.shl a n)
  | .shr a n, k => a.force fun a => k (.shr a n)
  | .pick n r a b t f, k => a.force fun a => b.force fun b => t.force fun t => f.force fun f =>
      k (.pick n r a b t f)
  | t, k => k t

theorem _root_.HaleTrace.Term.force_eq {α : Type} (t : Term) : ∀ k : Term → α, t.force k = k t := by
  induction t <;> intro k <;> simp_all [Term.force]

def forceCells {α : Type} : List Cell → (List Cell → α) → α
  | [], k => k []
  | (a, v) :: xs, k => a.force fun a => v.force fun v => forceCells xs fun xs => k ((a, v) :: xs)

theorem forceCells_eq {α : Type} (xs : List Cell) : ∀ k : List Cell → α, forceCells xs k = k xs := by
  induction xs with
  | nil => intro k; rfl
  | cons p xs ih => intro k; simp [forceCells, Term.force_eq, ih]

def forceReads {α : Type} : List Read → (List Read → α) → α
  | [], k => k []
  | (a, c) :: xs, k => a.force fun a => forceCells c fun c => forceReads xs fun xs => k ((a, c) :: xs)

theorem forceReads_eq {α : Type} (xs : List Read) : ∀ k : List Read → α, forceReads xs k = k xs := by
  induction xs with
  | nil => intro k; rfl
  | cons p xs ih => intro k; simp [forceReads, Term.force_eq, forceCells_eq, ih]

def forceTerms {α : Type} : List Term → (List Term → α) → α
  | [], k => k []
  | a :: xs, k => a.force fun a => forceTerms xs fun xs => k (a :: xs)

theorem forceTerms_eq {α : Type} (xs : List Term) : ∀ k : List Term → α, forceTerms xs k = k xs := by
  induction xs with
  | nil => intro k; rfl
  | cons p xs ih => intro k; simp [forceTerms, Term.force_eq, ih]

/-- The tests are added evaluated, one at a branch. -/
def Path.force {α : Type} (s : Path) (k : Path → α) : α :=
  forceReads s.reads fun reads => forceCells s.cells fun cells => forceTerms s.places fun places =>
    k {reads, cells, tests := s.tests, places}

theorem Path.force_eq {α : Type} (s : Path) (k : Path → α) : s.force k = k s := by
  simp [Path.force, forceReads_eq, forceCells_eq, forceTerms_eq]

def _root_.HaleTrace.Tree.check (quiet : List Int) :
    Tree → (Nat → Option Term) → Nat → Path → Rest → Option (List Condition)
  | .ret v, σ, _, s, k => do k (← v.over σ) s
  | .halt, _, _, s, _ => some [⟨s.tests, .never⟩]
  | .stuck _, _, _, s, _ => some [⟨s.tests, .never⟩]
  | .branch t yes no, σ, site, s, k => do
    let a ← t.a.over σ
    let b ← t.b.over σ
    a.force fun a => b.force fun b =>
    let t := {t with a, b}
    return (← possible ((t,true) :: s.tests)
        (yes.check quiet σ site {s with tests := (t,true) :: s.tests} k)) ++
      (← possible ((t,false) :: s.tests)
        (no.check quiet σ site {s with tests := (t,false) :: s.tests} k))
  | .step (.load a n) rest, σ, site, s, k =>
    if n ≤ 8 then do
      let a ← a.place s.tests σ
      a.force fun a =>
      let r := s.read a
      if s.inside a then
      r.1.force fun v => r.2.force fun u =>
      rest.check quiet (note σ site (some (v.low n))) (site+1) u k
      else none
    else none
  | .step (.store a n v) rest, σ, site, s, k =>
    if n = 8 then do
      let a ← a.place s.tests σ
      let v ← v.over σ
      a.force fun a => v.force fun v =>
      if s.inside a then (s.write a v).force fun u => rest.check quiet (note σ site none) (site+1) u k else none
    else none
  | .step (.call t _ _) rest, σ, site, s, k =>
    if t ∈ quiet then rest.check quiet (note σ site none) (site+1) s k else none

theorem mask_narrow {n : Nat} (h : n < 8) : mask n = BitVec.ofNat 64 (2^(8*n) - 1) := by
  unfold mask
  rw [ite_eq_right (by omega)]

theorem _root_.HaleTrace.Tree.check_meets (A : W → Prop) (quiet : List Int) (sp : Nat) (m : Heap) (k : Rest) :
    ∀ (t : Tree) (σ : Nat → Option Term) (site : Nat) (s : Path) (e : Env) (w : Nat → Nat)
      (now : Heap) (cs : List Condition), t.check quiet σ site s k = some cs → Holds cs → s.On A e.reg m → Agree A now (s.heap e.reg m) →
      (∀ i u, σ i = some u → u.within s.reads.length = true ∧
        s.word e.reg m u = e.oracle i &&& mask (w i)) →
      t.Meets A quiet sp (fun y last => ∃ after, Agree A last after ∧ Ended A e.reg m s k y after)
        e site w now := by
  intro t
  induction t with
  | ret v =>
    intro σ site s e w now cs h ok on near known
    cases hv : v.over σ with
    | none => simp [Tree.check, Term.force_eq, Path.force_eq, hv] at h
    | some u =>
      simp only [Tree.check, Term.force_eq, Path.force_eq, hv, Option.bind_eq_bind, Option.bind_some] at h
      obtain ⟨small, value⟩ := Term.over_word (sp := sp) known hv
      exact ⟨_, near, s, u, cs, h, ok, on, .refl _, small, value, rfl⟩
  | halt | stuck pc =>
    intro σ site s e w now cs h ok on near known
    simp only [Tree.check, Term.force_eq, Path.force_eq, Option.some.injEq] at h
    subst h
    exact (ok.1 e.reg _ on.taken).elim
  | branch t yes no ihy ihn =>
    intro σ site s e w now cs h ok on near known
    cases ha : t.a.over σ with
    | none => simp [Tree.check, Term.force_eq, Path.force_eq, ha] at h
    | some a =>
    cases hb : t.b.over σ with
    | none => simp [Tree.check, Term.force_eq, Path.force_eq, ha, hb] at h
    | some b =>
    simp only [Tree.check, Term.force_eq, Path.force_eq, ha, hb, Option.bind_eq_bind, Option.bind_some, Option.pure_def] at h
    obtain ⟨pa, qa⟩ := Term.over_word (sp := sp) known ha
    obtain ⟨pb, qb⟩ := Term.over_word (sp := sp) known hb
    have same : Test.word e.reg (oracle e.reg m s.reads) {t with a, b} = t.holds sp w e := by
      simp only [Test.word, Test.holds, qa, qb]
    have next : ∀ v, t.holds sp w e = v →
        Path.On A {s with tests := ({t with a, b}, v) :: s.tests} e.reg m := by
      intro v hv
      refine ⟨⟨on.good.ordered, on.good.cells⟩, ?_, ⟨same.trans hv, on.taken⟩, on.places⟩
      intro p hp
      rcases List.mem_cons.mp hp with rfl | hp
      · simp [Test.within, pa, pb]
      · exact on.tests p hp
    cases hy : possible (({t with a, b}, true) :: s.tests)
        (yes.check quiet σ site {s with tests := ({t with a, b}, true) :: s.tests} k) with
    | none => simp [hy] at h
    | some ys =>
    cases hn : possible (({t with a, b}, false) :: s.tests)
        (no.check quiet σ site {s with tests := ({t with a, b}, false) :: s.tests} k) with
    | none => simp [hy, hn] at h
    | some ns =>
    simp only [hy, hn, Option.bind_some, Option.some.injEq] at h
    subst h
    cases hv : t.holds sp w e with
    | true =>
      simp only [Tree.Meets, hv, ite_true]
      exact ihy _ _ {s with tests := ({t with a, b}, true) :: s.tests} e w now _
        (possible_some hy (next _ hv).taken) ok.append.1 (next _ hv) near known
    | false =>
      simp only [Tree.Meets, hv, Bool.false_eq_true, ite_false]
      exact ihn _ _ {s with tests := ({t with a, b}, false) :: s.tests} e w now _
        (possible_some hn (next _ hv).taken) ok.append.2 (next _ hv) near known
  | step ev rest ih =>
    intro σ site s e w now cs h ok on near known
    cases ev with
    | load a n =>
      by_cases le : n ≤ 8
      case neg => simp [Tree.check, Term.force_eq, Path.force_eq, le] at h
      cases ha : a.place s.tests σ with
      | none => simp [Tree.check, Term.force_eq, Path.force_eq, le, ha] at h
      | some a' =>
      cases inn : s.inside a' with
      | false => simp [Tree.check, Term.force_eq, Path.force_eq, le, ha, inn] at h
      | true =>
      simp only [Tree.check, Term.force_eq, Path.force_eq, le, ite_true, ha, inn, Option.bind_eq_bind, Option.bind_some] at h
      obtain ⟨pa, qa⟩ := Term.place_word (sp := sp) on.taken known ha
      obtain ⟨on', ext, small, heap, value⟩ := on.read pa
      have there : Covers A (a.eval sp w e) 8 := by rw [← qa]; exact on.inside inn
      have seen : now.load (a.eval sp w e) n = (s.heap e.reg m).load (a.eval sp w e) n :=
        near.load (there.fewer le)
      simp only [Tree.Meets]
      refine ⟨there.fewer le, ?_⟩
      rw [seen]
      have got := ih _ _ _ (e.answer site ((s.heap e.reg m).load (a.eval sp w e) n))
        (fun i => if i = site then n else w i) now _ h ok on' (Eq.mpr (congrArg (Agree A now) heap) near) ?_
      · exact got.mono fun _ _ ⟨after, eq, ended⟩ => ⟨after, eq, ended.earlier ext⟩
      · intro i u hu
        by_cases here : i = site
        · subst here
          simp only [note, ite_true, Option.some.injEq] at hu
          subst hu
          have value : (s.read a').2.word e.reg m (s.read a').1 =
              (s.heap e.reg m).load (a.eval sp w e) 8 := by rw [value]; congr 1
          simp only [Env.answer, ite_true]
          by_cases full : n = 8
          · subst full
            simp only [Term.low, ite_true]
            exact ⟨small, by rw [mask_eight]; exact value⟩
          · have lt : n < 8 := by omega
            simp only [Term.low, full, ite_false]
            refine ⟨by simp [Term.within, small], ?_⟩
            rw [mask_narrow lt, load_narrow _ _ lt, BitVec.and_assoc, BitVec.and_self, ← value]
            rfl
        · simp only [note, here, ite_false] at hu
          obtain ⟨p, q⟩ := known i u hu
          refine ⟨within_mono ext.length p, ?_⟩
          simp only [Env.answer, here, ite_false]
          rw [← q]
          exact Path.word_keep ext m p
    | store a n v =>
      by_cases eq : n = 8
      case neg => simp [Tree.check, Term.force_eq, Path.force_eq, eq] at h
      subst eq
      cases ha : a.place s.tests σ with
      | none => simp [Tree.check, Term.force_eq, Path.force_eq, ha] at h
      | some a' =>
      cases hv : v.over σ with
      | none => simp [Tree.check, Term.force_eq, Path.force_eq, ha, hv] at h
      | some v' =>
      cases inn : s.inside a' with
      | false => simp [Tree.check, Term.force_eq, Path.force_eq, ha, hv, inn] at h
      | true =>
      simp only [Tree.check, Term.force_eq, Path.force_eq, ite_true, ha, hv, inn, Option.bind_eq_bind, Option.bind_some] at h
      obtain ⟨pa, qa⟩ := Term.place_word (sp := sp) on.taken known ha
      obtain ⟨pv, qv⟩ := Term.over_word (sp := sp) known hv
      obtain ⟨on', heap⟩ := on.write pa pv
      simp only [Tree.Meets]
      refine ⟨by rw [← qa]; exact on.inside inn, ?_⟩
      have : (s.heap e.reg m).store (a.eval sp w e) 8 (v.eval sp w e) =
          (s.write a' v').heap e.reg m := by rw [heap, ← qa, ← qv]; rfl
      refine ih _ _ (s.write a' v') e _ _ _ h ok on' (this ▸ near.store _ _ _) ?_
      intro i u hu
      by_cases here : i = site
      · simp [note, here] at hu
      · simp only [note, here, ite_false] at hu ⊢
        exact known i u hu
    | call t args passed =>
      by_cases mem : t ∈ quiet
      case neg => simp [Tree.check, Term.force_eq, Path.force_eq, mem] at h
      simp only [Tree.check, Term.force_eq, Path.force_eq, mem, ite_true] at h
      simp only [Tree.Meets]
      refine ⟨mem, fun x m' same => ?_⟩
      refine ih _ _ _ (e.answer site x) _ m' _ h ok on (fun a ha => (same a ha).trans (near a ha)) ?_
      intro i u hu
      by_cases here : i = site
      · simp [note, here] at hu
      · simp only [note, here, ite_false] at hu ⊢
        simpa only [Env.answer, here, ite_false] using known i u hu

/-! ### What both sides left -/

/-- The values that have to agree for two lists of stores to leave the
    same memory. -/
def settle : List Cell → List Cell → Option (List (Term × Term))
  | [], [] => some []
  | p :: xs, ys => do
    let (v, rest) ← take p.1 ys
    return (p.2, v) :: (← settle xs rest)
  | [], _ :: _ => none

theorem settle_word (m : Heap) : ∀ {xs ys : List Cell} {gs : List (Term × Term)},
    settle xs ys = some gs → (∀ g ∈ gs, g.1.word reg c = g.2.word reg c) →
      commit reg c m xs = commit reg c m ys := by
  intro xs
  induction xs with
  | nil => intro ys gs h _; cases ys <;> simp_all [settle]
  | cons p xs ih =>
    intro ys gs h ok
    cases ht : take p.1 ys with
    | none => simp [settle, ht] at h
    | some r =>
    obtain ⟨v, rest⟩ := r
    cases hs : settle xs rest with
    | none => simp [settle, ht, hs] at h
    | some more =>
    simp [settle, ht, hs] at h
    subst h
    rw [take_word m ht]
    simp only [commit]
    rw [ih hs fun g hg => ok g (by simp [hg]), ok (p.2, v) (by simp)]

def settled (a b : Term) : Bool := alike a b || alike a.tidy b.tidy

theorem settled_word {a b : Term} (h : settled a b = true) : a.word reg c = b.word reg c := by
  simp only [settled, Bool.or_eq_true] at h
  rcases h with h | h
  · exact alike_word h
  · rw [← Term.tidy_word a, ← Term.tidy_word b]
    exact alike_word h

/-- Two words are the same on a path: as terms, or by its tests. -/
def agreed (ts : List (Test × Bool)) (a b : Term) : Bool :=
  settled a b || forced ts a b ||
    (settled (a.chosen ts) (b.chosen ts) || forced ts (a.chosen ts) (b.chosen ts))

theorem agreed_word {ts : List (Test × Bool)} {a b : Term} (h : agreed ts a b = true)
    (took : Taken reg c ts) : a.word reg c = b.word reg c := by
  simp only [agreed, Bool.or_eq_true] at h
  rcases h with (h | h) | (h | h)
  · exact settled_word h
  · exact forced_word h took
  · rw [← Term.chosen_word took a, ← Term.chosen_word took b]; exact settled_word h
  · rw [← Term.chosen_word took a, ← Term.chosen_word took b]; exact forced_word h took

/-- The conditions for two pairs of a word and stores to be the same. -/
def compare (tests : List (Test × Bool)) (y : Term) (left : List Cell) (x : Term) (right : List Cell) :
    Option (List Condition) := do
  let gs ← settle left right
  return ((y, x) :: gs).filterMap fun g =>
    if agreed tests g.1 g.2 then none else some ⟨tests, .equal g.1 g.2⟩

theorem compare_word {tests : List (Test × Bool)} {y x : Term} {left right : List Cell}
    {cs : List Condition} (h : compare tests y left x right = some cs) (ok : Holds cs)
    (took : Taken reg c tests) (m : Heap) :
    y.word reg c = x.word reg c ∧ commit reg c m left = commit reg c m right := by
  cases hs : settle left right with
  | none => simp [compare, hs] at h
  | some gs =>
    simp only [compare, hs, Option.bind_eq_bind, Option.bind_some, Option.pure_def,
      Option.some.injEq] at h
    subst h
    suffices ∀ gs : List (Term × Term), Holds (gs.filterMap fun g =>
        if agreed tests g.1 g.2 then none else some ⟨tests, .equal g.1 g.2⟩) →
        ∀ g ∈ gs, g.1.word reg c = g.2.word reg c by
      have all := this _ ok
      exact ⟨all (y, x) (by simp), settle_word m hs fun g hg => all g (by simp [hg])⟩
    intro gs
    induction gs with
    | nil => intro _ g hg; cases hg
    | cons q gs ih =>
      intro ok g hg
      cases hq : agreed tests q.1 q.2 with
      | true =>
        simp only [List.filterMap_cons, hq, ite_true] at ok
        rcases List.mem_cons.mp hg with rfl | hg
        · exact agreed_word hq took
        · exact ih ok g hg
      | false =>
        simp only [List.filterMap_cons, hq, Bool.false_eq_true, ite_false] at ok
        rcases List.mem_cons.mp hg with rfl | hg
        · exact ok.1 reg c took
        · exact ih ok.2 g hg

end HaleTrace.Arrays
