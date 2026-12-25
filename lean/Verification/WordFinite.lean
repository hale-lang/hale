/- A linked entry against the typed model where the value is a choice
   over a few input bits. Two expressions of the model's language that
   read only a few bits of their inputs are compared on every value of
   those bits. Which bits an expression reads is computed, and the
   computation is proved: two inputs that are alike on those bits give
   the same value. -/
namespace HaleIR.Finite

variable {n : Nat}

/-- The low `k` bits of a word. -/
def low (k : Nat) : BitVec 64 := BitVec.ofNat 64 (2 ^ k - 1)

/-- How many low bits cover every bit of `d`. -/
def span (d : BitVec 64) : Nat :=
  ((List.range 65).find? fun k => d &&& low k == d).getD 64

theorem span_le (d : BitVec 64) : span d ≤ 64 := by
  unfold span
  cases h : (List.range 65).find? fun k => d &&& low k == d with
  | none => simp
  | some k =>
    have := List.mem_range.mp (List.mem_of_find?_eq_some h)
    simp only [Option.getD_some]
    omega

theorem covered (d : BitVec 64) : d &&& low (span d) = d := by
  unfold span
  cases h : (List.range 65).find? fun k => d &&& low k == d with
  | none =>
    simp only [Option.getD_none]
    rw [show low 64 = BitVec.allOnes 64 by decide, BitVec.and_allOnes]
  | some k => simpa using List.find?_some h

theorem toNat_low {k : Nat} (h : k ≤ 64) (x : BitVec 64) :
    (x &&& low k).toNat = x.toNat % 2 ^ k := by
  have small : 2 ^ k - 1 < 2 ^ 64 := by
    have := Nat.pow_le_pow_right (show 0 < 2 by decide) h
    omega
  simp only [low, BitVec.toNat_and, BitVec.toNat_ofNat, Nat.mod_eq_of_lt small,
    Nat.and_two_pow_sub_one_eq_mod]

/-- Two words alike in their low `k` bits. -/
theorem low_iff {k : Nat} (h : k ≤ 64) (x y : BitVec 64) :
    x &&& low k = y &&& low k ↔ x.toNat % 2 ^ k = y.toNat % 2 ^ k := by
  rw [← toNat_low h, ← toNat_low h]
  exact ⟨fun e => by rw [e], BitVec.eq_of_toNat_eq⟩

theorem low_add {k : Nat} (h : k ≤ 64) {x y x' y' : BitVec 64}
    (a : x &&& low k = x' &&& low k) (b : y &&& low k = y' &&& low k) :
    (x + y) &&& low k = (x' + y') &&& low k := by
  rw [low_iff h] at a b ⊢
  have dvd : 2 ^ k ∣ 2 ^ 64 := Nat.pow_dvd_pow 2 h
  simp only [BitVec.toNat_add, Nat.mod_mod_of_dvd _ dvd]
  rw [Nat.add_mod, a, b, ← Nat.add_mod]

theorem low_mul {k : Nat} (h : k ≤ 64) {x y x' y' : BitVec 64}
    (a : x &&& low k = x' &&& low k) (b : y &&& low k = y' &&& low k) :
    (x * y) &&& low k = (x' * y') &&& low k := by
  rw [low_iff h] at a b ⊢
  have dvd : 2 ^ k ∣ 2 ^ 64 := Nat.pow_dvd_pow 2 h
  simp only [BitVec.toNat_mul, Nat.mod_mod_of_dvd _ dvd]
  rw [Nat.mul_mod, a, b, ← Nat.mul_mod]

theorem neg_eq_mul (x : BitVec 64) : -x = x * BitVec.allOnes 64 := by
  rw [← BitVec.neg_one_eq_allOnes, BitVec.mul_neg, BitVec.mul_one]

theorem low_neg {k : Nat} (h : k ≤ 64) {x x' : BitVec 64}
    (a : x &&& low k = x' &&& low k) : (-x) &&& low k = (-x') &&& low k := by
  rw [neg_eq_mul, neg_eq_mul]
  exact low_mul h a rfl

theorem low_sub {k : Nat} (h : k ≤ 64) {x y x' y' : BitVec 64}
    (a : x &&& low k = x' &&& low k) (b : y &&& low k = y' &&& low k) :
    (x - y) &&& low k = (x' - y') &&& low k := by
  rw [BitVec.sub_eq_add_neg, BitVec.sub_eq_add_neg]
  exact low_add h a (low_neg h b)

/-- What is alike in the low bits that cover `d` is alike on `d`. -/
theorem on_span {d u v : BitVec 64} (h : u &&& low (span d) = v &&& low (span d)) :
    u &&& d = v &&& d := by
  rw [← covered d, BitVec.and_comm d, ← BitVec.and_assoc, ← BitVec.and_assoc, h]

/-- The bits that can be set in what an expression evaluates to. -/
def maybe : {t : Ty} → Expr n t → BitVec 64
  | _, .lit x => x
  | _, .band x y => maybe x &&& maybe y
  | _, .bor x y | _, .bxor x y => maybe x ||| maybe y
  | _, .shl x k => maybe x <<< k.val
  | _, .shr x k => maybe x >>> k.val
  | _, .choose _ x y => maybe x ||| maybe y
  | _, _ => BitVec.allOnes 64

/-- A word with no bit outside a mask. A flag is not held to one. -/
def Inside : (t : Ty) → t.denote → BitVec 64 → Prop
  | .word, w, m => (w : BitVec 64) &&& m = w
  | .flag, _, _ => True

theorem maybe_sound (ρ : Inputs n) : ∀ {t : Ty} (e : Expr n t), Inside t (eval ρ e) (maybe e) := by
  intro t e
  induction e with
  | lit x => simp [Inside, eval, maybe]
  | band x y hx hy =>
    simp only [Inside, eval, maybe] at hx hy ⊢
    apply BitVec.eq_of_getLsbD_eq
    intro i hi
    have a := congrArg (·.getLsbD i) hx
    have b := congrArg (·.getLsbD i) hy
    simp only [BitVec.getLsbD_and] at a b ⊢
    grind
  | bor x y hx hy =>
    simp only [Inside, eval, maybe] at hx hy ⊢
    apply BitVec.eq_of_getLsbD_eq
    intro i hi
    have a := congrArg (·.getLsbD i) hx
    have b := congrArg (·.getLsbD i) hy
    simp only [BitVec.getLsbD_and, BitVec.getLsbD_or] at a b ⊢
    grind
  | bxor x y hx hy =>
    simp only [Inside, eval, maybe] at hx hy ⊢
    apply BitVec.eq_of_getLsbD_eq
    intro i hi
    have a := congrArg (·.getLsbD i) hx
    have b := congrArg (·.getLsbD i) hy
    simp only [BitVec.getLsbD_and, BitVec.getLsbD_or, BitVec.getLsbD_xor] at a b ⊢
    grind
  | shl x k hx =>
    simp only [Inside, eval, maybe] at hx ⊢
    apply BitVec.eq_of_getLsbD_eq
    intro i hi
    have a := congrArg (·.getLsbD (i - k.val)) hx
    simp only [BitVec.getLsbD_and, BitVec.getLsbD_shiftLeft] at a ⊢
    grind
  | shr x k hx =>
    simp only [Inside, eval, maybe] at hx ⊢
    apply BitVec.eq_of_getLsbD_eq
    intro i hi
    have a := congrArg (·.getLsbD (k.val + i)) hx
    simp only [BitVec.getLsbD_and, BitVec.getLsbD_ushiftRight] at a ⊢
    grind
  | choose p x y _ hx hy =>
    simp only [Inside, eval, maybe] at hx hy ⊢
    split
    · apply BitVec.eq_of_getLsbD_eq
      intro i hi
      have a := congrArg (·.getLsbD i) hx
      simp only [BitVec.getLsbD_and, BitVec.getLsbD_or] at a ⊢
      grind
    · apply BitVec.eq_of_getLsbD_eq
      intro i hi
      have b := congrArg (·.getLsbD i) hy
      simp only [BitVec.getLsbD_and, BitVec.getLsbD_or] at b ⊢
      grind
  | arg _ | neg _ _ | add _ _ _ _ | sub _ _ _ _ | mul _ _ _ _ | repeatAdd _ _ _ _ _ _ =>
    simp only [Inside, maybe, BitVec.and_allOnes]
  | flag _ | eq _ _ _ _ | lt _ _ _ _ | le _ _ _ _ | negated _ _ | both _ _ _ _ | either _ _ _ _ =>
    trivial

/-- Every bit of a word. -/
abbrev whole : BitVec 64 := BitVec.allOnes 64

/-- The bits of each input that the bits `d` of an expression's value
    can depend on. A mask or a shift narrows them, a sum or a product
    reaches every bit below the highest one asked for, and a comparison
    reads its operands whole. -/
def need : {t : Ty} → Expr n t → BitVec 64 → Fin n → BitVec 64
  | _, .lit _, _, _ => 0
  | _, .arg i, d, j => if j = i then d else 0
  | _, .neg x, d, j => need x (low (span d)) j
  | _, .add x y, d, j | _, .sub x y, d, j | _, .mul x y, d, j =>
    need x (low (span d)) j ||| need y (low (span d)) j
  | _, .band x y, d, j => need x (d &&& maybe y) j ||| need y (d &&& maybe x) j
  | _, .bor x y, d, j | _, .bxor x y, d, j => need x d j ||| need y d j
  | _, .shl x k, d, j => need x (d >>> k.val) j
  | _, .shr x k, d, j => need x (d <<< k.val) j
  | _, .choose p x y, d, j => need p whole j ||| (need x d j ||| need y d j)
  | _, .repeatAdd k x s, _, j => need k whole j ||| (need x whole j ||| need s whole j)
  | _, .flag _, _, _ => 0
  | _, .eq x y, _, j | _, .lt x y, _, j | _, .le x y, _, j => need x whole j ||| need y whole j
  | _, .negated p, _, j => need p whole j
  | _, .both p q, _, j | _, .either p q, _, j => need p whole j ||| need q whole j

/-- Two values alike on the bits `d`. Two flags are alike when equal. -/
def Alike : (t : Ty) → BitVec 64 → t.denote → t.denote → Prop
  | .word, d, a, b => (a : BitVec 64) &&& d = (b : BitVec 64) &&& d
  | .flag, _, a, b => a = b

theorem left_of_or {a b m k : BitVec 64} (h : a &&& (m ||| k) = b &&& (m ||| k)) :
    a &&& m = b &&& m := by
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  have e := congrArg (·.getLsbD i) h
  simp only [BitVec.getLsbD_and, BitVec.getLsbD_or] at e ⊢
  grind

theorem right_of_or {a b m k : BitVec 64} (h : a &&& (m ||| k) = b &&& (m ||| k)) :
    a &&& k = b &&& k := by
  rw [BitVec.or_comm] at h
  exact left_of_or h

theorem of_whole {a b : BitVec 64} (h : a &&& whole = b &&& whole) : a = b := by
  simp only [whole, BitVec.and_allOnes] at h
  exact h

/-- Two inputs alike on the bits an expression needs give it values
    alike on the bits asked for. -/
theorem need_sound (ρ σ : Inputs n) : ∀ {t : Ty} (e : Expr n t) (d : BitVec 64),
    (∀ i, ρ i &&& need e d i = σ i &&& need e d i) → Alike t d (eval ρ e) (eval σ e) := by
  intro t e
  induction e with
  | lit x => intro d _; rfl
  | arg i =>
    intro d h
    have := h i
    simpa [need, Alike, eval] using this
  | neg x hx =>
    intro d h
    exact on_span (low_neg (span_le d) (hx _ h))
  | add x y hx hy =>
    intro d h
    exact on_span (low_add (span_le d) (hx _ fun i => left_of_or (h i))
      (hy _ fun i => right_of_or (h i)))
  | sub x y hx hy =>
    intro d h
    exact on_span (low_sub (span_le d) (hx _ fun i => left_of_or (h i))
      (hy _ fun i => right_of_or (h i)))
  | mul x y hx hy =>
    intro d h
    exact on_span (low_mul (span_le d) (hx _ fun i => left_of_or (h i))
      (hy _ fun i => right_of_or (h i)))
  | band x y hx hy =>
    intro d h
    have a := hx _ fun i => left_of_or (h i)
    have b := hy _ fun i => right_of_or (h i)
    have xρ := maybe_sound ρ x
    have xσ := maybe_sound σ x
    have yρ := maybe_sound ρ y
    have yσ := maybe_sound σ y
    simp only [Alike, Inside, eval] at a b xρ xσ yρ yσ ⊢
    apply BitVec.eq_of_getLsbD_eq
    intro i hi
    have a := congrArg (·.getLsbD i) a
    have b := congrArg (·.getLsbD i) b
    have xρ := congrArg (·.getLsbD i) xρ
    have xσ := congrArg (·.getLsbD i) xσ
    have yρ := congrArg (·.getLsbD i) yρ
    have yσ := congrArg (·.getLsbD i) yσ
    simp only [BitVec.getLsbD_and] at a b xρ xσ yρ yσ ⊢
    grind
  | bor x y hx hy =>
    intro d h
    have a := hx _ fun i => left_of_or (h i)
    have b := hy _ fun i => right_of_or (h i)
    simp only [Alike, eval] at a b ⊢
    apply BitVec.eq_of_getLsbD_eq
    intro i hi
    have a := congrArg (·.getLsbD i) a
    have b := congrArg (·.getLsbD i) b
    simp only [BitVec.getLsbD_and, BitVec.getLsbD_or] at a b ⊢
    grind
  | bxor x y hx hy =>
    intro d h
    have a := hx _ fun i => left_of_or (h i)
    have b := hy _ fun i => right_of_or (h i)
    simp only [Alike, eval] at a b ⊢
    apply BitVec.eq_of_getLsbD_eq
    intro i hi
    have a := congrArg (·.getLsbD i) a
    have b := congrArg (·.getLsbD i) b
    simp only [BitVec.getLsbD_and, BitVec.getLsbD_xor] at a b ⊢
    grind
  | shl x k hx =>
    intro d h
    have a := hx _ h
    simp only [Alike, eval] at a ⊢
    apply BitVec.eq_of_getLsbD_eq
    intro i hi
    have a := congrArg (·.getLsbD (i - k.val)) a
    simp only [BitVec.getLsbD_and, BitVec.getLsbD_shiftLeft, BitVec.getLsbD_ushiftRight] at a ⊢
    by_cases lt : i < k.val
    · simp [lt]
    · rw [show k.val + (i - k.val) = i by omega] at a
      simp only [hi, lt, decide_true, decide_false, Bool.not_false, Bool.true_and]
      exact a
  | shr x k hx =>
    intro d h
    have a := hx _ h
    simp only [Alike, eval] at a ⊢
    apply BitVec.eq_of_getLsbD_eq
    intro i hi
    have a := congrArg (·.getLsbD (k.val + i)) a
    simp only [BitVec.getLsbD_and, BitVec.getLsbD_shiftLeft, BitVec.getLsbD_ushiftRight] at a ⊢
    by_cases lt : k.val + i < 64
    · rw [show k.val + i - k.val = i by omega] at a
      have ge : ¬ k.val + i < k.val := by omega
      simpa [lt, ge] using a
    · have out : ∀ w : BitVec 64, w.getLsbD (k.val + i) = false :=
        fun w => BitVec.getLsbD_of_ge w _ (by omega)
      simp [out]
  | choose p x y hp hx hy =>
    intro d h
    have c := hp whole fun i => left_of_or (h i)
    have a := hx _ fun i => left_of_or (right_of_or (h i))
    have b := hy _ fun i => right_of_or (right_of_or (h i))
    simp only [Alike, eval] at c a b ⊢
    rw [c]
    split <;> assumption
  | repeatAdd k x s hk hx hs =>
    intro d h
    have a := of_whole (hk whole fun i => left_of_or (h i))
    have b := of_whole (hx whole fun i => left_of_or (right_of_or (h i)))
    have c := of_whole (hs whole fun i => right_of_or (right_of_or (h i)))
    simp only [Alike, eval] at a b c ⊢
    rw [a, b, c]
  | flag b => intro d _; rfl
  | eq x y hx hy =>
    intro d h
    have a := of_whole (hx whole fun i => left_of_or (h i))
    have b := of_whole (hy whole fun i => right_of_or (h i))
    simp only [Alike, eval] at a b ⊢
    rw [a, b]
  | lt x y hx hy =>
    intro d h
    have a := of_whole (hx whole fun i => left_of_or (h i))
    have b := of_whole (hy whole fun i => right_of_or (h i))
    simp only [Alike, eval] at a b ⊢
    rw [a, b]
  | le x y hx hy =>
    intro d h
    have a := of_whole (hx whole fun i => left_of_or (h i))
    have b := of_whole (hy whole fun i => right_of_or (h i))
    simp only [Alike, eval] at a b ⊢
    rw [a, b]
  | negated p hp =>
    intro d h
    have a := hp whole h
    simp only [Alike, eval] at a ⊢
    rw [a]
  | both p q hp hq =>
    intro d h
    have a := hp whole fun i => left_of_or (h i)
    have b := hq whole fun i => right_of_or (h i)
    simp only [Alike, eval] at a b ⊢
    rw [a, b]
  | either p q hp hq =>
    intro d h
    have a := hp whole fun i => left_of_or (h i)
    have b := hq whole fun i => right_of_or (h i)
    simp only [Alike, eval] at a b ⊢
    rw [a, b]

/-- Whether `p` holds of every way to give each input in the list a
    value below two to its width, the other inputs as in `ρ`. -/
def every (k : Fin n → Nat) (p : Inputs n → Bool) : List (Fin n) → Inputs n → Bool
  | [], ρ => p ρ
  | i :: rest, ρ =>
    (List.range (2 ^ k i)).all fun v =>
      every k p rest fun j => if j = i then BitVec.ofNat 64 v else ρ j

theorem every_sound (k : Fin n → Nat) (p : Inputs n → Bool) :
    ∀ (L : List (Fin n)) (ρ₀ : Inputs n), every k p L ρ₀ = true →
      ∀ ρ : Inputs n, (∀ i ∈ L, (ρ i).toNat < 2 ^ k i) → (∀ i, i ∉ L → ρ i = ρ₀ i) →
        p ρ = true := by
  intro L
  induction L with
  | nil =>
    intro ρ₀ h ρ _ same
    have : ρ = ρ₀ := funext fun i => same i (by simp)
    rw [this]
    exact h
  | cons i rest ih =>
    intro ρ₀ h ρ small same
    simp only [every, List.all_eq_true, List.mem_range] at h
    have at_v := h (ρ i).toNat (small i (by simp))
    refine ih _ at_v ρ (fun j hj => small j (by simp [hj])) fun j hj => ?_
    by_cases e : j = i
    · subst e
      simp
    · simp only [e, ite_false]
      exact same j (by simp [e, hj])

/-- How many low bits of each input two expressions read between them. -/
def width (x y : Expr n .word) (i : Fin n) : Nat := span (need x whole i ||| need y whole i)

/-- Whether the comparison is carried out: the two expressions read at
    most twelve input bits between them. -/
def settles (x y : Expr n .word) : Bool :=
  decide (((List.finRange n).map (width x y)).sum ≤ 12)

/-- An input masked to the bits two expressions read of it is that
    input on any part of those bits. -/
theorem masked (x y : Expr n .word) (ρ : Inputs n) (m k : BitVec 64) (i : Fin n)
    (e : m ||| k = need x whole i ||| need y whole i) :
    ρ i &&& m = (ρ i &&& low (width x y i)) &&& m := by
  have cov := covered (need x whole i ||| need y whole i)
  rw [← e] at cov
  have inner : m &&& low (width x y i) = m := by
    unfold width
    rw [← e]
    apply BitVec.eq_of_getLsbD_eq
    intro j hj
    have c := congrArg (·.getLsbD j) cov
    simp only [BitVec.getLsbD_and, BitVec.getLsbD_or] at c ⊢
    grind
  rw [BitVec.and_assoc, BitVec.and_comm (low _), inner]

/-- Whether two expressions evaluate alike on every value of the input
    bits they read. A pair the comparison is not carried out for counts
    as different. -/
def agree (x y : Expr n .word) : Bool :=
  settles x y &&
    every (width x y) (fun ρ => eval ρ x == eval ρ y) (List.finRange n) fun _ => 0

theorem agree_sound {x y : Expr n .word} (h : agree x y = true) (ρ : Inputs n) :
    eval ρ x = eval ρ y := by
  simp only [agree, Bool.and_eq_true] at h
  let σ : Inputs n := fun i => ρ i &&& low (width x y i)
  have small : ∀ i ∈ List.finRange n, (σ i).toNat < 2 ^ width x y i := fun i _ => by
    show (ρ i &&& low (span (need x whole i ||| need y whole i))).toNat <
      2 ^ span (need x whole i ||| need y whole i)
    rw [toNat_low (span_le _)]
    exact Nat.mod_lt _ (Nat.two_pow_pos _)
  have at_σ := every_sound _ _ _ _ h.2 σ small fun i out => absurd (List.mem_finRange i) out
  have ex := of_whole (need_sound ρ σ x whole fun i => masked x y ρ _ _ i rfl)
  have ey := of_whole (need_sound ρ σ y whole fun i => masked x y ρ _ _ i (BitVec.or_comm _ _))
  rw [ex, ey]
  simpa using at_σ

/-! ### By cases of one input

Two expressions can read more bits between them than are worth
enumerating and still be easy to compare: one input selects, and what
is done with the others depends on what it selected. A table entry
that carries a mask for the bits to take from a second input is the
usual shape. Here one input is given each of its values in turn, what
then reads no input is evaluated, and the two that are left have to be
the same text up to the order of operands. Nothing is enumerated but
the values of the one input. -/

/-- The value of an expression that reads no input. -/
def value? : {t : Ty} → Expr n t → Option t.denote
  | _, .lit x => some x
  | _, .arg _ => none
  | _, .neg x => (value? x).map fun a => -(a : BitVec 64)
  | _, .add x y => (value? x).bind fun a => (value? y).map fun b => (a : BitVec 64) + b
  | _, .sub x y => (value? x).bind fun a => (value? y).map fun b => (a : BitVec 64) - b
  | _, .mul x y => (value? x).bind fun a => (value? y).map fun b => (a : BitVec 64) * b
  | _, .band x y => (value? x).bind fun a => (value? y).map fun b => (a : BitVec 64) &&& b
  | _, .bor x y => (value? x).bind fun a => (value? y).map fun b => (a : BitVec 64) ||| b
  | _, .bxor x y => (value? x).bind fun a => (value? y).map fun b => (a : BitVec 64) ^^^ b
  | _, .shl x k => (value? x).map fun a => (a : BitVec 64) <<< k.val
  | _, .shr x k => (value? x).map fun a => (a : BitVec 64) >>> k.val
  | _, .choose p x y => (value? p).bind fun c => if (c : Bool) then value? x else value? y
  | _, .repeatAdd _ _ _ => none
  | _, .flag b => some b
  | _, .eq x y => (value? x).bind fun a => (value? y).map fun b => decide ((a : BitVec 64) = b)
  | _, .lt x y => (value? x).bind fun a => (value? y).map fun b =>
      decide ((a : BitVec 64).toInt < (b : BitVec 64).toInt)
  | _, .le x y => (value? x).bind fun a => (value? y).map fun b =>
      decide ((a : BitVec 64).toInt ≤ (b : BitVec 64).toInt)
  | _, .negated p => (value? p).map fun a => !(a : Bool)
  | _, .both p q => (value? p).bind fun a => (value? q).map fun b => (a : Bool) && b
  | _, .either p q => (value? p).bind fun a => (value? q).map fun b => (a : Bool) || b

theorem value?_sound (ρ : Inputs n) : ∀ {t : Ty} (e : Expr n t) (v : t.denote),
    value? e = some v → eval ρ e = v := by
  intro t e
  induction e with
  | lit x => intro v h; simpa [value?, eval] using h
  | arg i => intro v h; simp [value?] at h
  | repeatAdd k x s => intro v h; simp [value?] at h
  | flag b => intro v h; simpa [value?, eval] using h
  | neg x hx | shl x k hx | shr x k hx | negated x hx =>
    intro v h
    cases a : value? x with
    | none => simp [value?, a] at h
    | some u =>
      simp only [value?, a, Option.map_some, Option.some.injEq] at h
      simp [eval, hx u a, ← h]
  | add x y hx hy | sub x y hx hy | mul x y hx hy | band x y hx hy | bor x y hx hy
  | bxor x y hx hy | eq x y hx hy | lt x y hx hy | le x y hx hy | both x y hx hy
  | either x y hx hy =>
    intro v h
    cases a : value? x with
    | none => simp [value?, a] at h
    | some u =>
      cases b : value? y with
      | none => simp [value?, a, b] at h
      | some w =>
        simp only [value?, a, b, Option.bind_some, Option.map_some, Option.some.injEq] at h
        simp [eval, hx u a, hy w b, ← h]
  | choose p x y hp hx hy =>
    intro v h
    cases a : value? p with
    | none => simp [value?, a] at h
    | some c =>
      simp only [value?, a, Option.bind_some] at h
      cases c with
      | true => simpa [eval, hp true a] using hx v (by simpa using h)
      | false => simpa [eval, hp false a] using hy v (by simpa using h)

/-- A word expression that reads no input, as its value. -/
def lit? (e : Expr n .word) : Expr n .word :=
  match value? e with
  | some v => .lit v
  | none => e

theorem lit?_sound (ρ : Inputs n) (e : Expr n .word) : eval ρ (lit? e) = eval ρ e := by
  unfold lit?
  split
  · rename_i v h
    exact (value?_sound ρ e v h).symm
  · rfl

/-- An expression with what reads no input evaluated: a word that does
    not is its value, and a choice whose condition does not is the side
    the condition takes. -/
def fold : {t : Ty} → Expr n t → Expr n t
  | _, .lit x => .lit x
  | _, .arg i => .arg i
  | _, .neg x => lit? (.neg (fold x))
  | _, .add x y => lit? (.add (fold x) (fold y))
  | _, .sub x y => lit? (.sub (fold x) (fold y))
  | _, .mul x y => lit? (.mul (fold x) (fold y))
  | _, .band x y => lit? (.band (fold x) (fold y))
  | _, .bor x y => lit? (.bor (fold x) (fold y))
  | _, .bxor x y => lit? (.bxor (fold x) (fold y))
  | _, .shl x k => lit? (.shl (fold x) k)
  | _, .shr x k => lit? (.shr (fold x) k)
  | _, .choose p x y =>
    match value? p with
    | some true => fold x
    | some false => fold y
    | none => .choose p (fold x) (fold y)
  | _, .repeatAdd k x s => .repeatAdd k x s
  | _, .flag b => .flag b
  | _, .eq x y => .eq x y
  | _, .lt x y => .lt x y
  | _, .le x y => .le x y
  | _, .negated p => .negated p
  | _, .both p q => .both p q
  | _, .either p q => .either p q

theorem fold_sound (ρ : Inputs n) : ∀ {t : Ty} (e : Expr n t), eval ρ (fold e) = eval ρ e := by
  intro t e
  induction e with
  | neg x hx | shl x k hx | shr x k hx =>
    simp only [fold, lit?_sound, eval, hx]
  | add x y hx hy | sub x y hx hy | mul x y hx hy | band x y hx hy | bor x y hx hy
  | bxor x y hx hy =>
    simp only [fold, lit?_sound, eval, hx, hy]
  | choose p x y hp hx hy =>
    simp only [fold]
    split
    · rename_i h
      simp [eval, value?_sound ρ p true h, hx]
    · rename_i h
      simp [eval, value?_sound ρ p false h, hy]
    · simp only [eval, hx, hy]
  | _ => rfl

/-- An expression with one input given a value. -/
def fix (i : Fin n) (v : BitVec 64) : {t : Ty} → Expr n t → Expr n t
  | _, .lit x => .lit x
  | _, .arg j => if j = i then .lit v else .arg j
  | _, .neg x => .neg (fix i v x)
  | _, .add x y => .add (fix i v x) (fix i v y)
  | _, .sub x y => .sub (fix i v x) (fix i v y)
  | _, .mul x y => .mul (fix i v x) (fix i v y)
  | _, .band x y => .band (fix i v x) (fix i v y)
  | _, .bor x y => .bor (fix i v x) (fix i v y)
  | _, .bxor x y => .bxor (fix i v x) (fix i v y)
  | _, .shl x k => .shl (fix i v x) k
  | _, .shr x k => .shr (fix i v x) k
  | _, .choose p x y => .choose (fix i v p) (fix i v x) (fix i v y)
  | _, .repeatAdd k x s => .repeatAdd (fix i v k) (fix i v x) (fix i v s)
  | _, .flag b => .flag b
  | _, .eq x y => .eq (fix i v x) (fix i v y)
  | _, .lt x y => .lt (fix i v x) (fix i v y)
  | _, .le x y => .le (fix i v x) (fix i v y)
  | _, .negated p => .negated (fix i v p)
  | _, .both p q => .both (fix i v p) (fix i v q)
  | _, .either p q => .either (fix i v p) (fix i v q)

theorem fix_sound (ρ : Inputs n) (i : Fin n) : ∀ {t : Ty} (e : Expr n t),
    eval ρ (fix i (ρ i) e) = eval ρ e := by
  intro t e
  induction e with
  | arg j =>
    simp only [fix]
    split
    · rename_i h
      simp [eval, h]
    · rfl
  | lit x => rfl
  | flag b => rfl
  | neg x hx | shl x k hx | shr x k hx | negated x hx => simp only [fix, eval, hx]
  | add x y hx hy | sub x y hx hy | mul x y hx hy | band x y hx hy | bor x y hx hy
  | bxor x y hx hy | eq x y hx hy | lt x y hx hy | le x y hx hy | both x y hx hy
  | either x y hx hy => simp only [fix, eval, hx, hy]
  | choose p x y hp hx hy => simp only [fix, eval, hp, hx, hy]
  | repeatAdd k x s hk hx hs => simp only [fix, eval, hk, hx, hs]

/-- Whether two expressions are the same text, or differ only in the
    order of the two operands of a sum, a product, a bitwise operation
    or an equality. -/
def same : {t : Ty} → Expr n t → Expr n t → Bool
  | _, .lit a, .lit b => a == b
  | _, .arg i, .arg j => i == j
  | _, .neg x, .neg u => same x u
  | _, .add x y, .add u v => (same x u && same y v) || (same x v && same y u)
  | _, .sub x y, .sub u v => same x u && same y v
  | _, .mul x y, .mul u v => (same x u && same y v) || (same x v && same y u)
  | _, .band x y, .band u v => (same x u && same y v) || (same x v && same y u)
  | _, .bor x y, .bor u v => (same x u && same y v) || (same x v && same y u)
  | _, .bxor x y, .bxor u v => (same x u && same y v) || (same x v && same y u)
  | _, .shl x k, .shl u j => k == j && same x u
  | _, .shr x k, .shr u j => k == j && same x u
  | _, .choose p x y, .choose q u v => same p q && (same x u && same y v)
  | _, .flag a, .flag b => a == b
  | _, .eq x y, .eq u v => (same x u && same y v) || (same x v && same y u)
  | _, .lt x y, .lt u v => same x u && same y v
  | _, .le x y, .le u v => same x u && same y v
  | _, .negated p, .negated q => same p q
  | _, .both p q, .both r s => same p r && same q s
  | _, .either p q, .either r s => same p r && same q s
  | _, _, _ => false

theorem same_sound (ρ : Inputs n) : ∀ {t : Ty} (x y : Expr n t), same x y = true →
    eval ρ x = eval ρ y := by
  intro t x
  induction x with
  | lit a =>
    intro z h
    cases z <;> first | (simp [same] at h; simp [eval, h]) | simp [same] at h
  | arg i =>
    intro z h
    cases z <;> first | (simp [same] at h; simp [eval, h]) | simp [same] at h
  | flag a =>
    intro z h
    cases z <;> first | (simp [same] at h; simp [eval, h]) | simp [same] at h
  | repeatAdd k x s =>
    intro z h
    cases z <;> simp [same] at h
  | neg x hx | negated x hx =>
    intro z h
    cases z <;> first | (simp only [same] at h; simp only [eval, hx _ h]) | simp [same] at h
  | shl x k hx | shr x k hx =>
    intro z h
    cases z <;> first
      | (simp only [same, Bool.and_eq_true, beq_iff_eq] at h
         simp only [eval, hx _ h.2, h.1])
      | simp [same] at h
  | sub x y hx hy | lt x y hx hy | le x y hx hy | both x y hx hy | either x y hx hy =>
    intro z h
    cases z <;> first
      | (simp only [same, Bool.and_eq_true] at h
         simp only [eval, hx _ h.1, hy _ h.2])
      | simp [same] at h
  | choose p x y hp hx hy =>
    intro z h
    cases z <;> first
      | (simp only [same, Bool.and_eq_true] at h
         simp only [eval, hp _ h.1, hx _ h.2.1, hy _ h.2.2])
      | simp [same] at h
  | add x y hx hy =>
    intro z h
    cases z <;> first
      | (simp only [same, Bool.or_eq_true, Bool.and_eq_true] at h
         rcases h with ⟨a, b⟩ | ⟨a, b⟩
         · simp only [eval, hx _ a, hy _ b]
         · simp only [eval, hx _ a, hy _ b]
           exact BitVec.add_comm _ _)
      | simp [same] at h
  | mul x y hx hy =>
    intro z h
    cases z <;> first
      | (simp only [same, Bool.or_eq_true, Bool.and_eq_true] at h
         rcases h with ⟨a, b⟩ | ⟨a, b⟩
         · simp only [eval, hx _ a, hy _ b]
         · simp only [eval, hx _ a, hy _ b]
           exact BitVec.mul_comm _ _)
      | simp [same] at h
  | band x y hx hy =>
    intro z h
    cases z <;> first
      | (simp only [same, Bool.or_eq_true, Bool.and_eq_true] at h
         rcases h with ⟨a, b⟩ | ⟨a, b⟩
         · simp only [eval, hx _ a, hy _ b]
         · simp only [eval, hx _ a, hy _ b]
           exact BitVec.and_comm _ _)
      | simp [same] at h
  | bor x y hx hy =>
    intro z h
    cases z <;> first
      | (simp only [same, Bool.or_eq_true, Bool.and_eq_true] at h
         rcases h with ⟨a, b⟩ | ⟨a, b⟩
         · simp only [eval, hx _ a, hy _ b]
         · simp only [eval, hx _ a, hy _ b]
           exact BitVec.or_comm _ _)
      | simp [same] at h
  | bxor x y hx hy =>
    intro z h
    cases z <;> first
      | (simp only [same, Bool.or_eq_true, Bool.and_eq_true] at h
         rcases h with ⟨a, b⟩ | ⟨a, b⟩
         · simp only [eval, hx _ a, hy _ b]
         · simp only [eval, hx _ a, hy _ b]
           exact BitVec.xor_comm _ _)
      | simp [same] at h
  | eq x y hx hy =>
    intro z h
    cases z <;> first
      | (simp only [same, Bool.or_eq_true, Bool.and_eq_true] at h
         rcases h with ⟨a, b⟩ | ⟨a, b⟩
         · simp only [eval, hx _ a, hy _ b]
         · simp only [eval, hx _ a, hy _ b]
           exact decide_eq_decide.mpr eq_comm)
      | simp [same] at h

/-- An expression with one input given a value and what then reads no
    input evaluated. -/
def given (i : Fin n) (v : Nat) (e : Expr n .word) : Expr n .word :=
  fold (fix i (BitVec.ofNat 64 v) e)

/-- Whether two expressions evaluate alike, by cases of input `i`: for
    each value of the bits of it they read, the two with that value
    given are the same up to the order of operands. It is carried out
    where `i` is read on at most twelve bits, and a pair it is not
    carried out for counts as different. -/
def staged (i : Fin n) (x y : Expr n .word) : Bool :=
  decide (width x y i ≤ 12) &&
    (List.range (2 ^ width x y i)).all fun v => same (given i v x) (given i v y)

theorem staged_sound {i : Fin n} {x y : Expr n .word} (h : staged i x y = true) (ρ : Inputs n) :
    eval ρ x = eval ρ y := by
  simp only [staged, Bool.and_eq_true, List.all_eq_true, List.mem_range] at h
  obtain ⟨_, each⟩ := h
  -- The inputs with `i` masked to the bits the two read of it.
  let σ : Inputs n := fun j => if j = i then ρ i &&& low (width x y i) else ρ j
  have at_i : σ i = ρ i &&& low (width x y i) := by simp [σ]
  have same_bits : ∀ (m k : BitVec 64) (j : Fin n),
      m ||| k = need x whole j ||| need y whole j → ρ j &&& m = σ j &&& m := by
    intro m k j e
    by_cases c : j = i
    · subst c
      rw [at_i]
      exact masked x y ρ m k j e
    · simp [σ, c]
  have ex := of_whole (need_sound ρ σ x whole fun j => same_bits _ _ j rfl)
  have ey := of_whole (need_sound ρ σ y whole fun j => same_bits _ _ j (BitVec.or_comm _ _))
  have small : (σ i).toNat < 2 ^ width x y i := by
    rw [at_i]
    unfold width
    rw [toNat_low (span_le _)]
    exact Nat.mod_lt _ (Nat.two_pow_pos _)
  have at_v := same_sound σ _ _ (each _ small)
  have back : BitVec.ofNat 64 (σ i).toNat = σ i := by simp
  unfold given at at_v
  rw [back, fold_sound, fold_sound, fix_sound, fix_sound] at at_v
  rw [ex, ey]
  exact at_v

end HaleIR.Finite

namespace HaleWord
open HaleIR

/-- A comparison of two words as a flag of the model's language. -/
def Cmp.flag {n : Nat} (op : Cmp) (a b : HaleIR.Expr n .word) : HaleIR.Expr n .flag :=
  match op with
  | .eq => .eq a b
  | .ne => .negated (.eq a b)
  | .lt => .lt a b
  | .le => .le a b
  | .gt => .lt b a
  | .ge => .le b a

theorem Cmp.select_flag {n : Nat} (ρ : Inputs n) (op : Cmp) (a b x y : HaleIR.Expr n .word) :
    op.select (HaleIR.eval ρ a) (HaleIR.eval ρ b) (HaleIR.eval ρ x) (HaleIR.eval ρ y) =
      HaleIR.eval ρ (.choose (op.flag a b) x y) := by
  cases op <;> simp [Cmp.select, Cmp.flag, HaleIR.eval]

/-- The decoded expression in the model's typed language, with its
    sums, products and choices. An input at or past `n`, a shift by 64
    or more and a host call have no translation. -/
def Expr.model (n : Nat) : Expr → Option (HaleIR.Expr n .word)
  | .clip x => (x.model n).map fun m => .choose (.le (.lit 0) m) m (.lit 0)
  | .pick op a b x y => do
    return .choose (op.flag (← a.model n) (← b.model n)) (← x.model n) (← y.model n)
  | .input i => if h : i < n then some (.arg ⟨i, h⟩) else none
  | .lit w => some (.lit w)
  | .add x y => do return .add (← x.model n) (← y.model n)
  | .sub x y => do return .sub (← x.model n) (← y.model n)
  | .mul x y => do return .mul (← x.model n) (← y.model n)
  | .band x y => do return .band (← x.model n) (← y.model n)
  | .bor x y => do return .bor (← x.model n) (← y.model n)
  | .bxor x y => do return .bxor (← x.model n) (← y.model n)
  | .shl x k => if h : k < 64 then (x.model n).map (.shl · ⟨k, h⟩) else none
  | .shr x k => if h : k < 64 then (x.model n).map (.shr · ⟨k, h⟩) else none
  | .host => none

/-- The translation evaluates as the expression it came from, on the
    inputs in order. -/
theorem Expr.eval_model {n : Nat} (ρ : Inputs n) :
    ∀ (e : Expr) (ir : HaleIR.Expr n .word), e.model n = some ir →
      e.eval (List.ofFn ρ) = some (HaleIR.eval ρ ir) := by
  intro e
  induction e with
  | clip x hx =>
    intro ir h
    simp only [Expr.model] at h
    cases a : x.model n with
    | none => simp [a] at h
    | some p =>
      simp only [a, Option.map_some, Option.some.injEq] at h
      subst h
      simp [Expr.eval, HaleIR.eval, hx p a]
  | pick op a b x y ha hb hx hy =>
    intro ir h
    simp only [Expr.model, bind, Option.bind, pure] at h
    cases ea : a.model n with
    | none => simp [ea] at h
    | some pa =>
      cases eb : b.model n with
      | none => simp [ea, eb] at h
      | some pb =>
        cases ex : x.model n with
        | none => simp [ea, eb, ex] at h
        | some px =>
          cases ey : y.model n with
          | none => simp [ea, eb, ex, ey] at h
          | some py =>
            simp only [ea, eb, ex, ey, Option.some.injEq] at h
            subst h
            simp only [Expr.eval, ha pa ea, hb pb eb, hx px ex, hy py ey, bind, Option.bind, pure]
            rw [Cmp.select_flag]
  | input i =>
    intro ir h
    simp only [Expr.model] at h
    split at h
    · rename_i lt
      cases h
      simp [Expr.eval, HaleIR.eval, List.getD, lt]
    · cases h
  | lit w => intro ir h; cases h; rfl
  | add x y hx hy | sub x y hx hy | mul x y hx hy | band x y hx hy | bor x y hx hy
      | bxor x y hx hy =>
    intro ir h
    simp only [Expr.model, bind, Option.bind, pure] at h
    cases a : x.model n with
    | none => simp [a] at h
    | some p =>
      cases b : y.model n with
      | none => simp [a, b] at h
      | some q =>
        simp only [a, b, Option.some.injEq] at h
        subst h
        simp [Expr.eval, HaleIR.eval, hx p a, hy q b]
  | shl x k hx | shr x k hx =>
    intro ir h
    simp only [Expr.model] at h
    split at h
    · cases a : x.model n with
      | none => simp [a] at h
      | some p =>
        simp only [a, Option.map_some, Option.some.injEq] at h
        subst h
        simp [Expr.eval, HaleIR.eval, hx p a]
    · cases h
  | host => intro ir h; cases h

/-- Whether a linked entry's expression and a body of the model
    evaluate alike on every value of the input bits they read. False
    where the entry was refused, has no translation, or the two read
    more bits than the comparison is carried out for. -/
def finiteAgree {n : Nat} (code : Option Expr) (body : HaleIR.Expr n .word) : Bool :=
  match code with
  | some e => match e.model n with
    | some ir => Finite.agree ir body
    | none => false
  | none => false

/-- Whether that comparison says nothing of an entry and a body: the
    entry was refused, its expression has no translation, or the two
    read more input bits than it is carried out for. Everywhere else it
    decides, and an entry it takes for different is given no other
    proof. -/
def unsettled {n : Nat} (code : Option Expr) (body : HaleIR.Expr n .word) : Bool :=
  match code with
  | some e => match e.model n with
    | some ir => !Finite.settles ir body
    | none => true
  | none => true

/-- An entry that agrees with a body on every value of the bits the two
    read computes that body: on every input it returns the word the
    model's evaluator gives. -/
theorem finite_agree {n : Nat} {code : Option Expr} {body : HaleIR.Expr n .word}
    (h : finiteAgree code body = true) (ρ : Inputs n) :
    run code (List.ofFn ρ) = some (HaleIR.eval ρ body) := by
  unfold finiteAgree at h
  split at h
  · rename_i e
    split at h
    · rename_i ir t
      simp only [run, Option.bind]
      rw [Expr.eval_model ρ e ir t, Finite.agree_sound h ρ]
    · cases h
  · cases h

/-- Whether an entry's expression and a body agree by cases of one of
    their inputs. False where the entry was refused, has no translation,
    or with no input given are the two left the same. -/
def stagedAgree {n : Nat} (code : Option Expr) (body : HaleIR.Expr n .word) : Bool :=
  match code with
  | some e => match e.model n with
    | some ir => (List.finRange n).any fun i => Finite.staged i ir body
    | none => false
  | none => false

/-- An entry that agrees with a body by cases of one input computes
    that body. -/
theorem staged_agree {n : Nat} {code : Option Expr} {body : HaleIR.Expr n .word}
    (h : stagedAgree code body = true) (ρ : Inputs n) :
    run code (List.ofFn ρ) = some (HaleIR.eval ρ body) := by
  unfold stagedAgree at h
  split at h
  · rename_i e
    split at h
    · rename_i ir t
      obtain ⟨i, _, hi⟩ := List.any_eq_true.mp h
      simp only [run, Option.bind]
      rw [Expr.eval_model ρ e ir t, Finite.staged_sound hi ρ]
    · cases h
  · cases h

/-! The forms a compiler writes `2 * x + b` in, for a bit `b`: a shift
    and an OR. A proof over every input rewrites them to the sum before
    it compares the two sides as polynomials. -/

/-- A literal the evaluator leaves as its bits is that number. -/
theorem ofFin_lit (n : Nat) (h : n < 2^64) :
    (BitVec.ofFin ⟨n, h⟩ : BitVec 64) = BitVec.ofNat 64 n := by
  apply BitVec.eq_of_toNat_eq
  simp [Nat.mod_eq_of_lt h]

theorem shl_one (x : W) : x <<< 1 = x * 2#64 := by
  rw [BitVec.shiftLeft_eq_mul_twoPow]; rfl

theorem shl_one_or_one (x : W) : x <<< 1 ||| 1#64 = x * 2#64 + 1#64 := by
  rw [← shl_one, BitVec.add_eq_or_of_and_eq_zero]
  ext i hi
  simp
  omega

/-- A doubled word with a bit put in its lowest place is the doubled
    word plus that bit. -/
theorem bit_or_shl (c : Prop) [Decidable c] (x : W) :
    (if c then 0#64 else 1#64) ||| x <<< 1 = x * 2#64 + (if c then 0#64 else 1#64) := by
  split
  · rw [BitVec.zero_or, shl_one, BitVec.add_zero]
  · rw [BitVec.or_comm, shl_one_or_one]

theorem bit_or_shl' (c : Prop) [Decidable c] (x : W) :
    (if c then 1#64 else 0#64) ||| x <<< 1 = x * 2#64 + (if c then 1#64 else 0#64) := by
  split
  · rw [BitVec.or_comm, shl_one_or_one]
  · rw [BitVec.zero_or, shl_one, BitVec.add_zero]

end HaleWord
