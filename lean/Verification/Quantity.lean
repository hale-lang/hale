/- Signed quantity conversion with scale 1/d, zero offset and half_even.
   The word operation uses signed truncating division and remainder. The
   observation instead constrains the error in mathematical integers.
   Neither widening by a numerator nor shifting an origin is implicit. -/
namespace HaleIR.Quantity

abbrev W := BitVec 64

/-- A positive scale denominator representable by Hale's signed Int. -/
abbrev Valid (d : Nat) : Prop := 0 < d ∧ d < 2^63

def divisor (d : Nat) : W := BitVec.ofNat 64 d

def magnitude (r : W) : W := if r.toInt < 0 then -r else r

/-- Compare the remainder magnitude to its complement. Doubling a
    remainder in a word could overflow, even at a legal scale. -/
def correction (den q r : W) : W :=
  let m := magnitude r
  let other := den - m
  if other.toInt < m.toInt ∨ (other = m ∧ q &&& 1 ≠ 0) then
    if r.toInt < 0 then -1 else 1
  else 0

def halfEven (d : Nat) (x : W) : W :=
  let den := divisor d
  let q := x.sdiv den
  let r := x.srem den
  q + correction den q r

/-- The signed residual is measured in input units. Its doubled value
    lies in [-d, d]. Either endpoint forces an even output count. -/
def NearestEven (d : Nat) (x y : Int) : Prop :=
  let e := 2 * (x - (d : Int) * y)
  (-(d : Int) ≤ e) ∧ e ≤ (d : Int) ∧
    (e = -(d : Int) ∨ e = (d : Int) → y % 2 = 0)

/-- Signed division has neither exceptional operand pair. Every
    intermediate word and the final addition have exact Int readings. -/
structure Defined (d : Nat) (x : W) : Prop where
  valid : Valid d
  encoded : (divisor d).toInt = (d : Int)
  nonzero : divisor d ≠ 0
  safe : x ≠ BitVec.intMin 64 ∨ divisor d ≠ -1
  quotient : (x.sdiv (divisor d)).toInt = x.toInt.tdiv d
  remainder : (x.srem (divisor d)).toInt = x.toInt.tmod d
  negation : (-(x.srem (divisor d))).toInt = -(x.srem (divisor d)).toInt
  subtraction : (divisor d - magnitude (x.srem (divisor d))).toInt =
    (d : Int) - (magnitude (x.srem (divisor d))).toInt
  addition : (halfEven d x).toInt =
    (x.sdiv (divisor d)).toInt +
    (correction (divisor d) (x.sdiv (divisor d)) (x.srem (divisor d))).toInt

private theorem low_bit (q : W) : q &&& 1 ≠ 0 ↔ q.toInt % 2 ≠ 0 := by
  rw [ne_eq, BitVec.toNat_eq, BitVec.toNat_and, show (1 : W).toNat = 1 by decide,
    Nat.and_one_is_mod, show (0 : W).toNat = 0 by decide, BitVec.toInt_eq_toNat_cond]
  split <;> omega

private theorem within_word {d : Nat} (pos : 0 < d) (x : W) {y : Int}
    (nearest : NearestEven d x.toInt y) :
    -2^63 ≤ y ∧ y < 2^63 := by
  have hn : (0 : Int) ≤ d := by omega
  have lo := BitVec.le_toInt x
  have hi := BitVec.toInt_lt (x := x)
  unfold NearestEven at nearest
  constructor
  · apply Decidable.byContradiction
    intro h
    have ht := Int.mul_le_mul_of_nonneg_left (show y ≤ -9223372036854775809 by omega) hn
    omega
  · apply Decidable.byContradiction
    intro h
    have ht := Int.mul_le_mul_of_nonneg_left (show 9223372036854775808 ≤ y by omega) hn
    omega

private theorem corrected {d : Nat} {x : Int} {den q r : W}
    (eqn : (d : Int) * q.toInt + r.toInt = x)
    (lo : -(d : Int) < r.toInt) (hi : r.toInt < (d : Int))
    (negation : (-r).toInt = -r.toInt)
    (subtraction : (den - magnitude r).toInt = (d : Int) - (magnitude r).toInt) :
    NearestEven d x (q.toInt + (correction den q r).toInt) := by
  have tie : den - magnitude r = magnitude r ↔
      (d : Int) - (magnitude r).toInt = (magnitude r).toInt := by
    rw [← BitVec.toInt_inj, subtraction]
  have zero : (0 : W).toInt = 0 := by decide
  have one : (1 : W).toInt = 1 := by decide
  have minus : (-1 : W).toInt = -1 := by decide
  unfold correction
  simp only [tie, low_bit, subtraction]
  by_cases sign : r.toInt < 0
  · simp only [magnitude, ite_eq_left sign, negation]
    split <;> simp only [NearestEven, zero, minus, Int.mul_add, Int.mul_neg, Int.mul_one,
      Int.mul_zero] <;> omega
  · simp only [magnitude, ite_eq_right sign]
    split <;> simp only [NearestEven, zero, one, Int.mul_add, Int.mul_one,
      Int.mul_zero] <;> omega

private theorem certified (d : Nat) (h : Valid d) (x : W) :
    Defined d x ∧ NearestEven d x.toInt (halfEven d x).toInt := by
  have pos : (0 : Int) < d := by omega
  have encoded : (divisor d).toInt = (d : Int) := by
    rw [divisor, BitVec.toInt_ofNat']
    apply Int.bmod_eq_of_le <;> omega
  have nz : divisor d ≠ 0 := by
    intro h0
    rw [h0, show (0 : W).toInt = 0 by decide] at encoded
    omega
  have safe : x ≠ BitVec.intMin 64 ∨ divisor d ≠ -1 := by
    right
    intro h1
    rw [h1, show (-1 : W).toInt = -1 by decide] at encoded
    omega
  let den := divisor d
  let q := x.sdiv den
  let r := x.srem den
  have quotient : q.toInt = x.toInt.tdiv d := by
    rw [show q = x.sdiv (divisor d) by rfl, BitVec.toInt_sdiv_of_ne_or_ne _ _ safe, encoded]
  have remainder : r.toInt = x.toInt.tmod d := by
    rw [show r = x.srem (divisor d) by rfl, BitVec.toInt_srem, encoded]
  have eqn : (d : Int) * q.toInt + r.toInt = x.toInt := by
    rw [quotient, remainder, Int.mul_tdiv_add_tmod]
  have lo : -(d : Int) < r.toInt := by
    rw [remainder]
    exact Int.lt_tmod_of_pos _ pos
  have hi : r.toInt < (d : Int) := by
    rw [remainder]
    exact Int.tmod_lt_of_pos _ pos
  have negation : (-r).toInt = -r.toInt := by
    rw [BitVec.toInt_neg_eq_ite]
    split
    · rename_i e
      rw [e, show (BitVec.intMin 64).toInt = -9223372036854775808 by decide] at lo
      omega
    · rfl
  have mag : 0 ≤ (magnitude r).toInt ∧ (magnitude r).toInt < (d : Int) := by
    unfold magnitude
    split <;> omega
  have subtraction : (den - magnitude r).toInt = (d : Int) - (magnitude r).toInt := by
    rw [BitVec.toInt_sub, show den.toInt = (d : Int) from encoded]
    apply Int.bmod_eq_of_le <;> omega
  have nearest := corrected eqn lo hi negation subtraction
  have bound := within_word h.1 x nearest
  have addition : (halfEven d x).toInt = q.toInt + (correction den q r).toInt := by
    change (q + correction den q r).toInt = _
    rw [BitVec.toInt_add]
    apply Int.bmod_eq_of_le <;> omega
  exact ⟨⟨h, encoded, nz, safe, quotient, remainder, negation, subtraction, addition⟩,
    addition.symm ▸ nearest⟩

theorem defined (d : Nat) (h : Valid d) (x : W) : Defined d x :=
  (certified d h x).1

/-- Invalid factors have no conversion contract, even though the
    underlying bit-vector operations are total Lean functions. -/
theorem defined_iff (d : Nat) (x : W) : Defined d x ↔ Valid d :=
  ⟨fun h => h.valid, fun h => defined d h x⟩

theorem checked (d : Nat) (h : Valid d) (x : W) :
    NearestEven d x.toInt (halfEven d x).toInt :=
  (certified d h x).2

private theorem cannot_both {d : Nat} {x y z : Int} (pos : 0 < d)
    (hy : NearestEven d x y) (hz : NearestEven d x z) (lt : y < z) : False := by
  have hn : (0 : Int) ≤ d := by omega
  have step := Int.mul_le_mul_of_nonneg_left (show y + 1 ≤ z by omega) hn
  rw [Int.mul_add, Int.mul_one] at step
  unfold NearestEven at hy hz
  have evenY := hy.2.2 (Or.inr (by omega))
  have evenZ := hz.2.2 (Or.inl (by omega))
  have gap := Int.mul_le_mul_of_nonneg_left (show y + 2 ≤ z by omega) hn
  rw [Int.mul_add] at gap
  omega

/-- Two acceptable integer observations agree, including at either tie. -/
theorem unique {d : Nat} {x y z : Int} (pos : 0 < d)
    (hy : NearestEven d x y) (hz : NearestEven d x z) : y = z := by
  exact Int.le_antisymm (Int.le_of_not_gt (cannot_both pos hz hy))
    (Int.le_of_not_gt (cannot_both pos hy hz))

/-- A different implementation may meet the observation relation
    without reproducing the division and correction sequence. -/
theorem characterizes (d : Nat) (h : Valid d) (x y : W) :
    halfEven d x = y ↔ NearestEven d x.toInt y.toInt := by
  constructor
  · rintro rfl
    exact checked d h x
  · intro hy
    exact BitVec.toInt_inj.mp (unique h.1 (checked d h x) hy)

/-- Rounding preserves the input amount exactly at all and only
    integral conversions. The product in the statement is unbounded. -/
theorem exact_iff (d : Nat) (h : Valid d) (x : W) :
    (d : Int) * (halfEven d x).toInt = x.toInt ↔ (d : Int) ∣ x.toInt := by
  constructor
  · intro he
    exact ⟨_, he.symm⟩
  · rintro ⟨y, hy⟩
    have nearest : NearestEven d x.toInt y := by
      have pos := h.1
      unfold NearestEven
      omega
    rw [unique h.1 (checked d h x) nearest, hy]

/-- A unit scale needs no code. -/
theorem identity (x : W) : halfEven 1 x = x := by
  apply BitVec.toInt_inj.mp
  have e := (exact_iff 1 (by decide) x).mpr (by simp)
  simpa using e

end HaleIR.Quantity
