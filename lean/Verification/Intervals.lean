/- Natural intervals for nonnegative computations on 64-bit words.
   Arithmetic side conditions refer to the actual wrapped operations.
   A signed comparison can only lower-bound the count after checking
   that the compared literal represents a nonnegative integer. -/
namespace HaleIR.Structural.Output

structure Band (x : BitVec 64) (lo hi : Nat) : Prop where
  lower : lo ≤ x.toNat
  upper : x.toNat ≤ hi

namespace Band
variable {x y : BitVec 64} {a b c d : Nat}

theorem literal (x : BitVec 64) : Band x x.toNat x.toNat :=
  ⟨Nat.le_refl _, Nat.le_refl _⟩

theorem bit (h : x.toNat < 2) : Band x 0 1 :=
  ⟨Nat.zero_le _, Nat.le_of_lt_succ h⟩

theorem byte (hx : Band x a b) (hi : b < 256) : x.toNat < 256 :=
  Nat.lt_of_le_of_lt hx.upper hi

theorem weaken (hx : Band x a b) (lo : c ≤ a) (hi : b ≤ d) : Band x c d :=
  ⟨Nat.le_trans lo hx.lower, Nat.le_trans hx.upper hi⟩

theorem add (hx : Band x a b) (hy : Band y c d) (fits : b + d < 2^64) :
    Band (x + y) (a + c) (b + d) := by
  have upper := Nat.add_le_add hx.upper hy.upper
  constructor <;> rw [BitVec.toNat_add, Nat.mod_eq_of_lt (Nat.lt_of_le_of_lt upper fits)]
  · exact Nat.add_le_add hx.lower hy.lower
  · exact upper

theorem mul (hx : Band x a b) (hy : Band y c d) (fits : b * d < 2^64) :
    Band (x * y) (a * c) (b * d) := by
  have upper := Nat.mul_le_mul hx.upper hy.upper
  constructor <;> rw [BitVec.toNat_mul, Nat.mod_eq_of_lt (Nat.lt_of_le_of_lt upper fits)]
  · exact Nat.mul_le_mul hx.lower hy.lower
  · exact upper

theorem sub (hx : Band x a b) (hy : Band y c d) (fits : d ≤ a) :
    Band (x - y) (a - d) (b - c) := by
  have ok := Nat.le_trans (Nat.le_trans hy.upper fits) hx.lower
  obtain ⟨hxl, hxu⟩ := hx
  obtain ⟨hyl, hyu⟩ := hy
  constructor <;> rw [BitVec.toNat_sub_of_le ok] <;> omega

theorem ge (hx : Band x a b) (h : ¬ x.toInt < y.toInt) (ok : 2 * y.toNat < 2^64) :
    Band x y.toNat b := by
  refine ⟨?_, hx.upper⟩
  rw [BitVec.toInt_eq_toNat_of_lt ok, BitVec.toInt_eq_toNat_cond] at h
  split at h <;> omega

theorem maskLeft (h : x.toNat < 2) : (x &&& y).toNat < 2 := by
  rw [BitVec.toNat_and]
  exact Nat.lt_of_le_of_lt Nat.and_le_left h

theorem maskRight (h : y.toNat < 2) : (x &&& y).toNat < 2 := by
  rw [BitVec.toNat_and]
  exact Nat.lt_of_le_of_lt Nat.and_le_right h

end Band
end HaleIR.Structural.Output
