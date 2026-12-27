/- Subtract a base from a bounded word or its logical right shift.
   The lower bound uses the caller's signed comparison. Both sides
   must fit the nonnegative signed domain before conversion. -/
namespace HaleIR.Structural.Output

theorem offsetExact {x low z base : BitVec 64} (top shift : Nat)
    (guard : low.toInt ≤ x.toInt) (cap : x.toNat ≤ top)
    (value : z.toNat = x.toNat / 2 ^ shift)
    (nonnegative : top < 2 ^ 63) (floor : low.toNat < 2 ^ 63)
    (start : base.toNat ≤ low.toNat / 2 ^ shift)
    (stop : top / 2 ^ shift < base.toNat + 256) :
    (z - base).toNat < 256 := by
  rw [BitVec.toInt_eq_toNat_of_lt (x := low) (by omega),
      BitVec.toInt_eq_toNat_of_lt (x := x) (by omega)] at guard
  have lower : base.toNat ≤ z.toNat := by
    rw [value]
    exact Nat.le_trans start (Nat.div_le_div_right (Int.ofNat_le.mp guard))
  have upper : z.toNat < base.toNat + 256 := by
    rw [value]
    exact Nat.lt_of_le_of_lt (Nat.div_le_div_right cap) stop
  rw [BitVec.toNat_sub_of_le (BitVec.le_def.mpr lower)]
  omega

end HaleIR.Structural.Output
