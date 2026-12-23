namespace HaleWasm.Count
open HaleIR.Quantity hiding W
open HaleWord (W)

theorem residual (x : W) (d : Nat) (ok : Valid d) :
    x - x.sdiv (divisor d) * divisor d = x.srem (divisor d) := by
  have laws := defined d ok x
  have exactSum : (x.sdiv (divisor d)).toInt * (divisor d).toInt +
      (x.srem (divisor d)).toInt = x.toInt := by
    rw [laws.quotient, laws.encoded, laws.remainder, Int.mul_comm, Int.mul_tdiv_add_tmod]
  have bits := congrArg (BitVec.ofInt 64) exactSum
  simp only [BitVec.ofInt_add,BitVec.ofInt_mul,BitVec.ofInt_toInt] at bits
  rw [BitVec.sub_eq_iff_eq_add,BitVec.add_comm]
  exact bits.symm

theorem absWord (r : W) :
    (r ^^^ r.sshiftRight 63) - r.sshiftRight 63 = magnitude r := by
  unfold BitVec.sshiftRight magnitude
  rw [Int.shiftRight_eq_div_pow]
  have lo := BitVec.le_toInt r
  have hi := BitVec.toInt_lt (x:=r)
  split
  · rw [show r.toInt / (↑(2^63 : Nat) : Int) = -1 by omega,
      show BitVec.ofInt 64 (-1) = BitVec.allOnes 64 by decide,
      BitVec.xor_allOnes, BitVec.not_eq_neg_add,
      show BitVec.allOnes 64 = -1 by decide]
    simp [BitVec.sub_eq_add_neg, BitVec.add_assoc]
  · rw [show r.toInt / (↑(2^63 : Nat) : Int) = 0 by omega]
    simp

theorem sameOrder (a b : W) (x : 0 ≤ a.toInt) (y : 0 ≤ b.toInt) :
    a < b ↔ a.toInt < b.toInt := by
  have h := a.isLt
  have g := b.isLt
  rw [BitVec.lt_def]
  simp only [BitVec.toInt_eq_toNat_cond] at x y ⊢
  split <;> split <;> omega

theorem magnitudeOrder (x : W) (d : Nat) (ok : Valid d) :
    let r := x.srem (divisor d)
    let m := magnitude r
    divisor d - m < m ↔ (divisor d - m).toInt < m.toInt := by
  have laws := defined d ok x
  have pos : (0 : Int) < d := by omega
  have lo := Int.lt_tmod_of_pos x.toInt pos
  have hi := Int.tmod_lt_of_pos x.toInt pos
  have rem := laws.remainder
  dsimp only
  apply sameOrder
  · rw [laws.subtraction]
    unfold magnitude
    split <;> simp only [laws.negation, laws.remainder] <;> omega
  · unfold magnitude
    split <;> simp only [laws.negation, laws.remainder] <;> omega

-- The linked comparison is unsigned. Magnitudes and complements are
-- nonnegative signed words. This permits the same comparison even for
-- the most negative input, without doubling the remainder.
theorem corrected (x adjustment : W) {d : Nat} (ok : Valid d)
    (same :
      let den := divisor d
      let q := x.sdiv den
      let r := x - q * den
      let m := magnitude r
      adjustment = if den - m < m ∨ (den - m = m ∧ q &&& 1 ≠ 0) then
        if r.toInt < 0 then -1 else 1
      else 0) :
    adjustment + x.sdiv (divisor d) = halfEven d x := by
  have order := magnitudeOrder x d ok
  dsimp only at same order
  simp only [residual x d ok, order] at same
  rw [same, BitVec.add_comm]
  rfl

end HaleWasm.Count
