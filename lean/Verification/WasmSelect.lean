/- Normalize branch-local additions, widened comparison results and
   signed literal cutoffs. Take the successor in Int so the signed
   maximum remains a valid endpoint. -/
namespace HaleWasm
open HaleWord

private theorem doubled (x : W) : x <<< 1 = x * 2 := by
  rw [BitVec.shiftLeft_eq_mul_twoPow]
  rfl

private theorem lowBit (x : W) (p : Prop) [Decidable p] :
    (x <<< 1 ||| (if p then (1 : W) else 0)) = x * 2 + (if p then 1 else 0) := by
  split
  · exact (@BitVec.shiftLeft_add_eq_shiftLeft_or 64 (1:W) x).symm.trans
      (congrArg (· + (1:W)) (doubled x))
  · simp [doubled]

private theorem selectGT (x : W) (y : Nat) (a b : W) :
    (if x.toInt > (BitVec.ofNat 64 y).toInt then a else b) = (if x.toInt < (BitVec.ofNat 64 y).toInt + 1 then b else a) := by
  split <;> split <;> first | rfl | omega

private theorem selectLE (x : W) (y : Nat) (a b : W) :
    (if x.toInt ≤ (BitVec.ofNat 64 y).toInt then a else b) = (if x.toInt < (BitVec.ofNat 64 y).toInt + 1 then a else b) := by
  split <;> split <;> first | rfl | omega

private theorem scaleSelect (x a b : W) (p : Prop) [Decidable p] :
    x * (if p then a else b) = if p then x*a else x*b := by split <;> rfl

private theorem negSelect (a b : W) (p : Prop) [Decidable p] :
    -(if p then a else b) = if p then -a else -b := by split <;> rfl

private theorem selectGTNum (x : W) (y : Nat) (a b : W) :
    (if x.toInt > (no_index (OfNat.ofNat y : BitVec 64)).toInt then a else b) =
      (if x.toInt < (no_index (OfNat.ofNat y : BitVec 64)).toInt + 1 then b else a) := by
  split <;> split <;> first | rfl | omega

private theorem addSelect (a b x : W) (p : Prop) [Decidable p] :
    (if p then a else b) + x = x + (if p then a else b) := BitVec.add_comm _ _

private theorem mergeSelect (a b x : W) (p : Prop) [Decidable p] :
    (if p then a+x else b+x) = (if p then a else b) + x := by split <;> rfl

end HaleWasm
