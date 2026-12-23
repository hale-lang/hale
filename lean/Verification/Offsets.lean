namespace HaleIR.Structural

/-- A masked subtraction checks a contiguous range when neither endpoint
    wraps and the complete range lies in the nonnegative signed half. -/
theorem mask_range (x lo mask hi : BitVec 64) (width : Nat)
    (bound : mask.toNat = 2^width - 1 ∧
      lo.toNat + mask.toNat = hi.toNat ∧ hi.toNat < 2^63) :
    ((x - lo) &&& mask) = x - lo ↔ lo.toInt ≤ x.toInt ∧ x.toInt ≤ hi.toInt := by
  have interval : ((x - lo) &&& mask) = x - lo ↔ (x - lo).toNat ≤ mask.toNat := by
    rw [← BitVec.toNat_inj, BitVec.toNat_and, bound.1, Nat.and_two_pow_sub_one_eq_mod]
    have pos : 0 < 2^width := Nat.two_pow_pos _
    constructor
    · intro h
      have h' := Nat.mod_lt (x - lo).toNat pos
      omega
    · intro h
      exact Nat.mod_eq_of_lt (by omega)
  rw [interval, BitVec.toNat_sub]
  have hx := x.isLt
  rw [BitVec.toInt_eq_toNat_cond, BitVec.toInt_eq_toNat_cond, BitVec.toInt_eq_toNat_cond]
  split <;> split <;> split <;> omega

theorem offset_zero (x lo : BitVec 64) : x - lo = 0#64 ↔ x = lo := by
  grind

end HaleIR.Structural
