/- Signed interval rules for the evaluator's 64-bit words. Each arithmetic
   rule checks both endpoints against the signed representation before
   using an integer identity for that operation. -/
namespace HaleIR.Range

abbrev W := BitVec 64
def Safe (lo hi : Int) : Prop := -(2^63) ≤ lo ∧ hi < 2^63
instance (l h : Int) : Decidable (Safe l h) := by unfold Safe; infer_instance

def Between (x : W) (lo hi : Int) : Prop := lo ≤ x.toInt ∧ x.toInt ≤ hi

variable {x y : W} {a b c d l h : Int}

private theorem fits {v : Int} (safe : Safe l h) (lo : l ≤ v) (hi : v ≤ h) :
    v.bmod (2^64) = v := by
  unfold Safe at safe
  exact Int.bmod_eq_of_le (by omega) (by omega)

theorem literal (x : W) : Between x x.toInt x.toInt := ⟨Int.le_refl _, Int.le_refl _⟩

theorem mask (x m : W) (ok : m.toNat < 2^63) : Between (x &&& m) 0 m.toNat := by
  have lim : (x &&& m).toNat ≤ m.toNat := by rw [BitVec.toNat_and]; exact Nat.and_le_right
  unfold Between
  rw [BitVec.toInt_eq_toNat_of_lt (by omega)]
  omega

theorem add (hx : Between x a b) (hy : Between y c d) (safe : Safe (a+c) (b+d)) :
    Between (x+y) (a+c) (b+d) := by
  unfold Between at *
  rw [BitVec.toInt_add, fits safe (by omega) (by omega)]
  omega

theorem sub (hx : Between x a b) (hy : Between y c d) (safe : Safe (a-d) (b-c)) :
    Between (x-y) (a-d) (b-c) := by
  unfold Between at *
  rw [BitVec.toInt_sub, fits safe (by omega) (by omega)]
  omega

private theorem linear {p q : Int} (hx : a ≤ p ∧ p ≤ b)
    (left : l ≤ a*q ∧ a*q ≤ h) (right : l ≤ b*q ∧ b*q ≤ h) :
    l ≤ p*q ∧ p*q ≤ h := by
  by_cases sign : 0 ≤ q
  · exact ⟨Int.le_trans left.1 (Int.mul_le_mul_of_nonneg_right hx.1 sign),
      Int.le_trans (Int.mul_le_mul_of_nonneg_right hx.2 sign) right.2⟩
  · have hn : q ≤ 0 := by omega
    exact ⟨Int.le_trans right.1 (Int.mul_le_mul_of_nonpos_right hx.2 hn),
      Int.le_trans (Int.mul_le_mul_of_nonpos_right hx.1 hn) left.2⟩

/-- Checking the four corners covers both signs of each factor. -/
theorem mul (hx : Between x a b) (hy : Between y c d) (lo hi : Int)
    (corners : (lo ≤ a*c ∧ a*c ≤ hi) ∧ (lo ≤ a*d ∧ a*d ≤ hi) ∧
      (lo ≤ b*c ∧ b*c ≤ hi) ∧ (lo ≤ b*d ∧ b*d ≤ hi))
    (safe : Safe lo hi) : Between (x*y) lo hi := by
  obtain ⟨ac, ad, bc, bd⟩ := corners
  have p : lo ≤ x.toInt * y.toInt ∧ x.toInt * y.toInt ≤ hi := by
    apply linear hx
    · rw [Int.mul_comm a y.toInt]
      apply linear hy <;> simp only [Int.mul_comm _ a] <;> assumption
    · rw [Int.mul_comm b y.toInt]
      apply linear hy <;> simp only [Int.mul_comm _ b] <;> assumption
  unfold Between
  rw [BitVec.toInt_mul, fits safe p.1 p.2]
  exact p

theorem split (x m : W) : x - (x &&& m) = x &&& ~~~m := by
  apply BitVec.sub_eq_iff_eq_add.mpr
  rw [BitVec.add_comm, BitVec.add_eq_or_of_and_eq_zero, ← BitVec.and_or_distrib_left,
    BitVec.or_not_self, BitVec.and_allOnes]
  rw [← BitVec.and_assoc, BitVec.and_assoc x m x, BitVec.and_comm m x,
      ← BitVec.and_assoc, BitVec.and_self, BitVec.and_assoc, BitVec.and_not_self]
  simp

theorem sumDelta (x y z t : W) : x+y-(z+t) = (x-z)+(y-t) := by
  simp only [BitVec.sub_eq_add_neg, BitVec.neg_add]
  ac_rfl

theorem diffDelta (x y z t : W) : x-y-(z-t) = (x-z)-(y-t) := by
  simp only [BitVec.sub_eq_add_neg, BitVec.neg_add, BitVec.neg_neg]
  ac_rfl

/-- The error of dropping any subset of the kept bits is precisely
the contribution of those bits. No shift or width is predetermined. -/
theorem lost (x m n : W) (subset : m &&& n = n) (ok : (m &&& ~~~n).toNat < 2^63) :
    Between ((x &&& m) - (x &&& n)) 0 (m &&& ~~~n).toNat := by
  have same : x &&& m &&& n = x &&& n := by rw [BitVec.and_assoc, subset]
  rw [← same, split, BitVec.and_assoc]
  exact mask x _ ok

theorem same (x : W) : Between (x - x) 0 0 := by
  rw [BitVec.sub_self]
  unfold Between
  decide

/-- Keep a mask containing the sign bit. Its complement is
nonnegative and describes the discarded part of the original word. -/
theorem highMask (m : W) (hx : Between x a b) (ok : (~~~m).toNat < 2^63)
    (safe : Safe (a - (~~~m).toNat) (b - 0)) :
    Between (x &&& m) (a - (~~~m).toNat) (b - 0) := by
  have kept := sub hx (mask x (~~~m) ok) safe
  rw [split, BitVec.not_not] at kept
  exact kept

/-- Account separately for a bias and for bits discarded after it.
The difference premise can itself compare two different expressions. -/
theorem byMask (m : W) (delta : Between (x-y) a b) (ok : (~~~m).toNat < 2^63)
    (safe : Safe (a + 0) (b + (~~~m).toNat)) :
    Between (x - (y &&& m)) (a + 0) (b + (~~~m).toNat) := by
  have total := add delta (mask y (~~~m) ok) safe
  rw [← split, BitVec.sub_eq_add_neg y _, ← BitVec.add_assoc,
    BitVec.sub_add_cancel, ← BitVec.sub_eq_add_neg] at total
  exact total

theorem byOffset (x : W) (hy : Between y c d) (safe : Safe (0-d) (0-c)) :
    Between (x - (x+y)) (0-d) (0-c) := by
  rw [← BitVec.sub_sub]
  exact sub (same x) hy safe

theorem bySum {w z : W} (e : Between ((x-w)+(y-z)) l h) :
    Between (x+y-(w+z)) l h := by rw [sumDelta]; exact e

theorem byDiff {w z : W} (e : Between ((x-w)-(y-z)) l h) :
    Between (x-y-(w-z)) l h := by rw [diffDelta]; exact e

theorem byLeft {w : W} (e : Between (x*(y-w)) l h) :
    Between (x*y-x*w) l h := by rw [← BitVec.mul_sub]; exact e

theorem byRight {w : W} (e : Between ((y-w)*x) l h) :
    Between (y*x-w*x) l h := by
  rw [BitVec.mul_comm y x, BitVec.mul_comm w x, ← BitVec.mul_sub, BitVec.mul_comm]
  exact e

theorem endpoints (hx : Between x a b) (lo hi : Int) (eq : a = lo ∧ b = hi) :
    Between x lo hi := by rw [← eq.1, ← eq.2]; exact hx

theorem le (hx : Between x a b) (hy : Between y c d) (ok : b ≤ c) :
    x.toInt ≤ y.toInt := Int.le_trans hx.2 (Int.le_trans ok hy.1)

theorem lt (hx : Between x a b) (hy : Between y c d) (ok : b < c) :
    x.toInt < y.toInt := by unfold Between at *; omega

/-- In particular the mathematical difference fits before using its
tighter correlated bound. A wrapped subtraction would be insufficient. -/
theorem exactDelta (hx : Between x a b) (hy : Between y c d)
    (safe : Safe (a-d) (b-c)) (delta : Between (x-y) l h) :
    Between (x-y) l h ∧ (x-y).toInt = x.toInt-y.toInt ∧
      l ≤ x.toInt-y.toInt ∧ x.toInt-y.toInt ≤ h := by
  unfold Between at *
  have eq : (x-y).toInt = x.toInt-y.toInt := by
    rw [BitVec.toInt_sub, fits safe (by omega) (by omega)]
  exact ⟨delta, eq, eq ▸ delta⟩

end HaleIR.Range
