/- A ranking establishes progress. To use the same loop in an enclosing
   result proof, keep its exit expression and prove its value as well. -/
namespace HaleControl

def remaining (minimum step : W) (finish : W → W) (x : W) : W :=
  if _h : 0 < step.toInt ∧ step.toInt ≤ minimum.toInt ∧ minimum.toInt ≤ x.toInt then
    remaining minimum step finish (x-step)
  else finish x
termination_by x.toNat
decreasing_by
  have hx := x.isLt
  have hs := step.isLt
  simp only [BitVec.toInt_eq_toNat_cond] at _h
  have le : step ≤ x := by rw [BitVec.le_def]; omega
  rw [BitVec.toNat_sub_of_le le]
  omega

theorem constant_exit (minimum step value x : W) :
    remaining minimum step (fun _ => value) x = value := by
  fun_induction remaining <;> simp_all

private theorem mask_value (x : W) (h : 2 ≤ x.toInt) :
    (x - (x &&& 0x7ffffffffffffffe)).toNat = x.toNat % 2 := by
  have hx := x.isLt
  rw [BitVec.toInt_eq_toNat_cond] at h
  have div : (x.toNat &&& 9223372036854775806) / 2 = x.toNat/2 := by
    rw [Nat.and_div_two]
    exact Nat.and_two_pow_sub_one_of_lt_two_pow (n := 62) (by omega)
  have even := Nat.and_mod_two_eq_one (a := x.toNat) (b := 9223372036854775806)
  have m : (x &&& 0x7ffffffffffffffe).toNat = x.toNat &&& 9223372036854775806 := rfl
  have le : x &&& 0x7ffffffffffffffe ≤ x := by rw [BitVec.le_def,m]; omega
  rw [BitVec.toNat_sub_of_le le,m]
  omega

private theorem remaining_two (x : W) :
    (remaining 2 2 id x).toNat = if 2 ≤ x.toInt then x.toNat%2 else x.toNat := by
  fun_induction remaining with
  | case1 x h ih =>
    rw [ih]
    have hx := x.isLt
    have step : (2:W).toInt = 2 := rfl
    rw [step] at h
    have le : (2:W) ≤ x := by
      simp only [BitVec.toInt_eq_toNat_cond] at h
      rw [BitVec.le_def]; change 2 ≤ x.toNat; omega
    rw [ite_eq_left h.2.2]
    have : (2:W).toNat = 2 := rfl
    split <;> simp only [BitVec.toInt_eq_toNat_cond,BitVec.toNat_sub_of_le le,this] at * <;> omega
  | case2 x h =>
    simp at h
    simp [show ¬2 ≤ x.toInt by omega]

theorem mask_exit (x : W) :
    remaining 2 2 id x = x - ((if x.toInt > 1 then x else 1) &&& 0x7ffffffffffffffe) := by
  apply BitVec.eq_of_toNat_eq
  rw [remaining_two]
  split
  · next h => rw [ite_eq_left (by omega), mask_value x h]
  · rw [ite_eq_right (by omega), show (1:W) &&& 0x7ffffffffffffffe = 0 by decide]
    simp

end HaleControl
