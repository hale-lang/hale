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

theorem wordBounds (x : W) : Between x (-(2^63)) (2^63 - 1) := by
  unfold Between
  have lo := x.le_toInt
  have hi := x.toInt_lt
  omega

theorem byEqual (eq : x = y) (hy : Between y l h) : Between x l h := eq ▸ hy

theorem neg (hx : Between x a b) (safe : Safe (-b) (-a)) :
    Between (-x) (-b) (-a) := by
  have hz : Between (0 : W) 0 0 := ⟨by decide, by decide⟩
  have hsub := sub hz hx (by unfold Safe at *; omega)
  have eq : (0 : W) - x = -x := by
    change 0#64 - x = -x
    rw [BitVec.sub_eq_add_neg, BitVec.zero_add]
  rw [eq] at hsub
  exact endpoints hsub (-b) (-a) (by omega)

theorem byNegSwap (e : Between (y - x) l h) : Between ((-x) - (-y)) l h := by
  have eq : (-x) - (-y) = y - x := by
    simp only [BitVec.sub_eq_add_neg, BitVec.neg_neg]
    ac_rfl
  rwa [eq]

theorem byNeg (e : Between (x - y) a b) (safe : Safe (-b) (-a)) :
    Between ((-x) - (-y)) (-b) (-a) := by
  have eq : (-x) - (-y) = -(x - y) := by
    simp only [BitVec.sub_eq_add_neg, BitVec.neg_add]
  rw [eq]
  exact neg e safe

theorem byAddRight {z : W} (dxy : Between (x - y) a b) (hz : Between z c d)
    (safe : Safe (a - d) (b - c)) :
    Between (x - (y + z)) (a - d) (b - c) := by
  have eq : x - (y + z) = (x - y) - z := by
    simp only [BitVec.sub_eq_add_neg, BitVec.neg_add]
    ac_rfl
  rw [eq]
  exact sub dxy hz safe

theorem bySubRight {z : W} (dxy : Between (x - y) a b) (hz : Between z c d)
    (safe : Safe (a + c) (b + d)) :
    Between (x - (y - z)) (a + c) (b + d) := by
  have eq : x - (y - z) = (x - y) + z := by
    simp only [BitVec.sub_eq_add_neg, BitVec.neg_add, BitVec.neg_neg]
    ac_rfl
  rw [eq]
  exact add dxy hz safe

theorem byAddLeft {z : W} (dxy : Between (x - y) a b) (hz : Between z c d)
    (safe : Safe (a + c) (b + d)) :
    Between ((x + z) - y) (a + c) (b + d) := by
  have eq : (x + z) - y = (x - y) + z := by
    simp only [BitVec.sub_eq_add_neg]
    ac_rfl
  rw [eq]
  exact add dxy hz safe

theorem bySubLeft {z : W} (dxy : Between (x - y) a b) (hz : Between z c d)
    (safe : Safe (a - d) (b - c)) :
    Between ((x - z) - y) (a - d) (b - c) := by
  have eq : (x - z) - y = (x - y) - z := by
    simp only [BitVec.sub_eq_add_neg]
    ac_rfl
  rw [eq]
  exact sub dxy hz safe

theorem bilinearDelta (x y w z : W) : x * y - w * z = x * (y - z) + (x - w) * z := by
  have h1 : x * (y - z) + (x - w) * z = (x * y - w * z) + (x * z - x * z) := by
    rw [BitVec.mul_sub, BitVec.mul_comm (x - w) z, BitVec.mul_sub,
      BitVec.mul_comm z x, BitVec.mul_comm z w]
    simp only [BitVec.sub_eq_add_neg]
    ac_rfl
  rw [h1, BitVec.sub_self, BitVec.add_zero]

theorem bilinearAltDelta (x y w z : W) : x * y - w * z = (x - w) * y + w * (y - z) := by
  have h1 : (x - w) * y + w * (y - z) = (x * y - w * z) + (w * y - w * y) := by
    rw [BitVec.mul_comm (x - w) y, BitVec.mul_sub, BitVec.mul_sub,
      BitVec.mul_comm y x, BitVec.mul_comm y w]
    simp only [BitVec.sub_eq_add_neg]
    ac_rfl
  rw [h1, BitVec.sub_self, BitVec.add_zero]

theorem byBilinear {w z : W} (e : Between (x * (y - z) + (x - w) * z) l h) :
    Between (x * y - w * z) l h := by
  rw [bilinearDelta]
  exact e

theorem byBilinearAlt {w z : W} (e : Between ((x - w) * y + w * (y - z)) l h) :
    Between (x * y - w * z) l h := by
  rw [bilinearAltDelta]
  exact e

private theorem nat_two_pow_int (k : Nat) : ((2 ^ k : Nat) : Int) = ((2 : Int) ^ k) := by
  induction k with
  | zero => rfl
  | succ k ih =>
    rw [Nat.pow_succ, Int.pow_succ, ← ih]
    omega

private theorem two_pow_int_pos (k : Nat) : (0 : Int) < ((2 : Int) ^ k) := by
  rw [← nat_two_pow_int k]
  have hpos : 0 < 2 ^ k := Nat.two_pow_pos k
  omega

theorem shl (hx : Between x a b) (k : Nat) (lo hi : Int)
    (ok : k < 63 ∧ lo ≤ a * ((2 : Int) ^ k) ∧ b * ((2 : Int) ^ k) ≤ hi)
    (safe : Safe lo hi) :
    Between (x <<< k) lo hi := by
  have hpow_lt : 2 ^ k < 2 ^ 63 := Nat.pow_lt_pow_right (by omega) ok.1
  have hpow_lt64 : 2 ^ k < 2 ^ 64 := by omega
  have hmul : x <<< k = x * BitVec.ofNat 64 (2 ^ k) := by
    apply BitVec.eq_of_toNat_eq
    rw [BitVec.toNat_shiftLeft, BitVec.toNat_mul, BitVec.toNat_ofNat,
      Nat.shiftLeft_eq, Nat.mod_eq_of_lt hpow_lt64]
  have hk_int : (BitVec.ofNat 64 (2 ^ k)).toInt = ((2 : Int) ^ k) := by
    rw [BitVec.toInt_eq_toNat_of_lt]
    · simp only [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hpow_lt64, nat_two_pow_int]
    · simp only [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hpow_lt64]
      omega
  have hlit : Between (BitVec.ofNat 64 (2 ^ k)) ((2 : Int) ^ k) ((2 : Int) ^ k) := by
    rw [← hk_int]
    exact literal _
  have hab : a ≤ b := by unfold Between at hx; omega
  have hpos : (0 : Int) ≤ (2 : Int) ^ k := Int.le_of_lt (two_pow_int_pos k)
  have hmid : a * ((2 : Int) ^ k) ≤ b * ((2 : Int) ^ k) :=
    Int.mul_le_mul_of_nonneg_right hab hpos
  have ha_bounds : lo ≤ a * ((2 : Int) ^ k) ∧ a * ((2 : Int) ^ k) ≤ hi := ⟨ok.2.1, Int.le_trans hmid ok.2.2⟩
  have hb_bounds : lo ≤ b * ((2 : Int) ^ k) ∧ b * ((2 : Int) ^ k) ≤ hi := ⟨Int.le_trans ok.2.1 hmid, ok.2.2⟩
  rw [hmul]
  exact mul hx hlit lo hi ⟨ha_bounds, ha_bounds, hb_bounds, hb_bounds⟩ safe

private theorem toInt_ushiftRight_of_nonneg {v : W} (hv : 0 ≤ v.toInt) (k : Nat) :
    (v >>> k).toInt = v.toInt / ((2 : Int) ^ k) := by
  have hv_lt : v.toNat < 2 ^ 63 := by
    apply Classical.byContradiction
    intro hge
    have hneg : v.toInt < 0 := by
      rw [BitVec.toInt_eq_toNat_cond]
      have hlt64 := v.isLt
      split <;> omega
    omega
  have hv_eq : v.toInt = (v.toNat : Int) := BitVec.toInt_eq_toNat_of_lt (by omega)
  have hshr_nat : (v >>> k).toNat = v.toNat / (2 ^ k) := by
    rw [BitVec.toNat_ushiftRight, Nat.shiftRight_eq_div_pow]
  have hshr_lt : (v >>> k).toNat < 2 ^ 63 := by
    rw [hshr_nat]
    exact Nat.lt_of_le_of_lt (Nat.div_le_self _ _) hv_lt
  rw [BitVec.toInt_eq_toNat_of_lt (by omega), hshr_nat, hv_eq, Int.natCast_ediv, nat_two_pow_int]

theorem shr (hx : Between x a b) (k : Nat) (lo hi : Int)
    (ok : 0 ≤ a ∧ b < 2 ^ 63 ∧ lo ≤ a / ((2 : Int) ^ k) ∧ b / ((2 : Int) ^ k) ≤ hi) :
    Between (x >>> k) lo hi := by
  unfold Between at hx
  have hx_nn : 0 ≤ x.toInt := by omega
  have hpos : (0 : Int) < (2 : Int) ^ k := two_pow_int_pos k
  have hlo : a / ((2 : Int) ^ k) ≤ x.toInt / ((2 : Int) ^ k) :=
    Int.ediv_le_ediv hpos hx.1
  have hhi : x.toInt / ((2 : Int) ^ k) ≤ b / ((2 : Int) ^ k) :=
    Int.ediv_le_ediv hpos hx.2
  unfold Between
  rw [toInt_ushiftRight_of_nonneg hx_nn k]
  omega

theorem shrDiff {v u : W} {av bv au bu elo ehi : Int}
    (hv : Between v av bv) (hu : Between u au bu) (hdiff : Between (v - u) elo ehi)
    (k : Nat) (lo hi : Int)
    (nonneg : 0 ≤ av ∧ bv < 2 ^ 63 ∧ 0 ≤ au ∧ bu < 2 ^ 63)
    (noWrap : Safe (av - bu) (bv - au))
    (step : (lo - 1) * ((2 : Int) ^ k) < elo - (((2 : Int) ^ k) - 1) ∧
      ehi + (((2 : Int) ^ k) - 1) < (hi + 1) * ((2 : Int) ^ k))
    (safe : Safe lo hi) :
    Between ((v >>> k) - (u >>> k)) lo hi := by
  have exact := (exactDelta hv hu noWrap hdiff).2.2
  unfold Between at hv hu
  have hv_nn : 0 ≤ v.toInt := by omega
  have hu_nn : 0 ≤ u.toInt := by omega
  let S : Int := (2 : Int) ^ k
  have hS_pos : 0 < S := two_pow_int_pos k
  have hS_ne : S ≠ 0 := by omega
  have hv_div := Int.emod_def v.toInt S
  have hu_div := Int.emod_def u.toInt S
  have hv_mod0 : 0 ≤ v.toInt % S := Int.emod_nonneg _ hS_ne
  have hv_mod1 : v.toInt % S < S := Int.emod_lt_of_pos _ hS_pos
  have hu_mod0 : 0 ≤ u.toInt % S := Int.emod_nonneg _ hS_ne
  have hu_mod1 : u.toInt % S < S := Int.emod_lt_of_pos _ hS_pos
  let q := (v.toInt / S) - (u.toInt / S)
  have hq_eq : q * S = (v.toInt - u.toInt) - ((v.toInt % S) - (u.toInt % S)) := by
    dsimp only [q]
    rw [Int.sub_mul, Int.mul_comm (v.toInt / S) S, Int.mul_comm (u.toInt / S) S]
    omega
  have hq_lo_mul : (lo - 1) * S < q * S := by
    change (lo - 1) * S < elo - (S - 1) ∧ ehi + (S - 1) < (hi + 1) * S at step
    omega
  have hq_hi_mul : q * S < (hi + 1) * S := by
    change (lo - 1) * S < elo - (S - 1) ∧ ehi + (S - 1) < (hi + 1) * S at step
    omega
  have hq_lo : lo ≤ q := by
    apply Classical.byContradiction
    intro hlt
    have hle : q ≤ lo - 1 := by omega
    have hmul : q * S ≤ (lo - 1) * S := Int.mul_le_mul_of_nonneg_right hle (by omega)
    omega
  have hq_hi : q ≤ hi := by
    apply Classical.byContradiction
    intro hgt
    have hge : hi + 1 ≤ q := by omega
    have hmul : (hi + 1) * S ≤ q * S := Int.mul_le_mul_of_nonneg_right hge (by omega)
    omega
  have hshr_v := toInt_ushiftRight_of_nonneg hv_nn k
  have hshr_u := toInt_ushiftRight_of_nonneg hu_nn k
  unfold Between
  rw [BitVec.toInt_sub, hshr_v, hshr_u]
  change (q).bmod (2 ^ 64) ≥ lo ∧ (q).bmod (2 ^ 64) ≤ hi
  rw [fits safe hq_lo hq_hi]
  exact ⟨hq_lo, hq_hi⟩

theorem choose {P : Prop} [Decidable P] (hx : Between x a b) (hy : Between y c d)
    (lo hi : Int) (ok : lo ≤ a ∧ lo ≤ c ∧ b ≤ hi ∧ d ≤ hi) :
    Between (if P then x else y) lo hi := by
  by_cases hp : P
  · rw [ite_eq_left hp]; unfold Between at *; omega
  · rw [ite_eq_right hp]; unfold Between at *; omega

theorem chooseWith {P : Prop} [Decidable P]
    (hx : P → Between x a b) (hy : ¬ P → Between y c d)
    (lo hi : Int) (ok : lo ≤ a ∧ lo ≤ c ∧ b ≤ hi ∧ d ≤ hi) :
    Between (if P then x else y) lo hi := by
  by_cases hp : P
  · rw [ite_eq_left hp]; have := hx hp; unfold Between at *; omega
  · rw [ite_eq_right hp]; have := hy hp; unfold Between at *; omega

theorem refineLt {k : W} (hp : x.toInt < k.toInt) (hx : Between x a b)
    (hi : Int) (ok : min b (k.toInt - 1) ≤ hi) : Between x a hi := by
  unfold Between at *; omega

theorem refineNotLt {k : W} (hp : ¬ (x.toInt < k.toInt)) (hx : Between x a b)
    (lo : Int) (ok : lo ≤ max a k.toInt) : Between x lo b := by
  unfold Between at *; omega

theorem refineLe {k : W} (hp : x.toInt ≤ k.toInt) (hx : Between x a b)
    (hi : Int) (ok : min b k.toInt ≤ hi) : Between x a hi := by
  unfold Between at *; omega

theorem refineNotLe {k : W} (hp : ¬ (x.toInt ≤ k.toInt)) (hx : Between x a b)
    (lo : Int) (ok : lo ≤ max a (k.toInt + 1)) : Between x lo b := by
  unfold Between at *; omega

/-- Compositional saturation / clamping / ReLU characterization on 64-bit signed words.
    ReLU is `IsClamp w x 0 (2^63 - 1)`; upper-only clipping is `IsClamp w x (-(2^63)) H`. -/
def IsClamp (w x : W) (L H : Int) : Prop :=
  L ≤ H ∧ w.toInt = max L (min H x.toInt)

abbrev ExactDelta (x y : W) (lo hi : Int) : Prop :=
  Between (x - y) lo hi ∧
  (x - y).toInt = (x.toInt - y.toInt) ∧
  lo ≤ (x.toInt - y.toInt) ∧ (x.toInt - y.toInt) ≤ hi

theorem clampId {x : W} : IsClamp x x (-(2^63)) (2^63 - 1) := by
  have hb := wordBounds x
  unfold IsClamp Between at *
  refine ⟨by omega, ?_⟩
  omega

theorem clampLowerLt {x rest : W} (cmp c : W) {L H : Int} (hrest : IsClamp rest x L H)
    (ok : c.toInt ≤ H ∧ L ≤ c.toInt ∧ (cmp.toInt = c.toInt ∨ cmp.toInt = c.toInt + 1)) :
    IsClamp (if x.toInt < cmp.toInt then c else rest) x c.toInt H := by
  unfold IsClamp at *
  refine ⟨ok.1, ?_⟩
  by_cases hp : x.toInt < cmp.toInt <;> simp [hp, hrest.2] <;> omega

theorem clampLowerLe {x rest : W} (cmp c : W) {L H : Int} (hrest : IsClamp rest x L H)
    (ok : c.toInt ≤ H ∧ L ≤ c.toInt ∧ (cmp.toInt = c.toInt ∨ cmp.toInt + 1 = c.toInt)) :
    IsClamp (if x.toInt ≤ cmp.toInt then c else rest) x c.toInt H := by
  unfold IsClamp at *
  refine ⟨ok.1, ?_⟩
  by_cases hp : x.toInt ≤ cmp.toInt <;> simp [hp, hrest.2] <;> omega

theorem clampLowerGeSwap {x rest : W} (cmp c : W) {L H : Int} (hrest : IsClamp rest x L H)
    (ok : c.toInt ≤ H ∧ L ≤ c.toInt ∧ (cmp.toInt = c.toInt ∨ cmp.toInt = c.toInt + 1)) :
    IsClamp (if cmp.toInt ≤ x.toInt then rest else c) x c.toInt H := by
  unfold IsClamp at *
  refine ⟨ok.1, ?_⟩
  by_cases hp : cmp.toInt ≤ x.toInt <;> simp [hp, hrest.2] <;> omega

theorem clampLowerGtSwap {x rest : W} (cmp c : W) {L H : Int} (hrest : IsClamp rest x L H)
    (ok : c.toInt ≤ H ∧ L ≤ c.toInt ∧ (cmp.toInt = c.toInt ∨ cmp.toInt + 1 = c.toInt)) :
    IsClamp (if cmp.toInt < x.toInt then rest else c) x c.toInt H := by
  unfold IsClamp at *
  refine ⟨ok.1, ?_⟩
  by_cases hp : cmp.toInt < x.toInt <;> simp [hp, hrest.2] <;> omega

theorem clampUpperGt {x rest : W} (cmp c : W) {L H : Int} (hrest : IsClamp rest x L H)
    (ok : L ≤ c.toInt ∧ c.toInt ≤ H ∧ (cmp.toInt = c.toInt ∨ cmp.toInt + 1 = c.toInt)) :
    IsClamp (if cmp.toInt < x.toInt then c else rest) x L c.toInt := by
  unfold IsClamp at *
  refine ⟨ok.1, ?_⟩
  by_cases hp : cmp.toInt < x.toInt <;> simp [hp, hrest.2] <;> omega

theorem clampUpperGe {x rest : W} (cmp c : W) {L H : Int} (hrest : IsClamp rest x L H)
    (ok : L ≤ c.toInt ∧ c.toInt ≤ H ∧ (cmp.toInt = c.toInt ∨ cmp.toInt = c.toInt + 1)) :
    IsClamp (if cmp.toInt ≤ x.toInt then c else rest) x L c.toInt := by
  unfold IsClamp at *
  refine ⟨ok.1, ?_⟩
  by_cases hp : cmp.toInt ≤ x.toInt <;> simp [hp, hrest.2] <;> omega

theorem clampUpperLeSwap {x rest : W} (cmp c : W) {L H : Int} (hrest : IsClamp rest x L H)
    (ok : L ≤ c.toInt ∧ c.toInt ≤ H ∧ (cmp.toInt = c.toInt ∨ cmp.toInt + 1 = c.toInt)) :
    IsClamp (if x.toInt ≤ cmp.toInt then rest else c) x L c.toInt := by
  unfold IsClamp at *
  refine ⟨ok.1, ?_⟩
  by_cases hp : x.toInt ≤ cmp.toInt <;> simp [hp, hrest.2] <;> omega

theorem clampUpperLtSwap {x rest : W} (cmp c : W) {L H : Int} (hrest : IsClamp rest x L H)
    (ok : L ≤ c.toInt ∧ c.toInt ≤ H ∧ (cmp.toInt = c.toInt ∨ cmp.toInt = c.toInt + 1)) :
    IsClamp (if x.toInt < cmp.toInt then rest else c) x L c.toInt := by
  unfold IsClamp at *
  refine ⟨ok.1, ?_⟩
  by_cases hlt : x.toInt < cmp.toInt <;> simp [hlt, hrest.2] <;> omega

theorem clampBounds {w x : W} {L H : Int} (hc : IsClamp w x L H) (hx : Between x a b)
    (lo hi : Int) (ok : lo ≤ max L (min H a) ∧ max L (min H b) ≤ hi) :
    Between w lo hi := by
  unfold IsClamp Between at *
  rw [hc.2]
  omega

/-- 1-Lipschitz error propagation when both reference and approximation pass
through the same saturation / ReLU / clamp interval `[L, H]`. -/
theorem clampBothDiff {cu cv u v : W} {L H au bu av bv elo ehi : Int}
    (hcu : IsClamp cu u L H) (hcv : IsClamp cv v L H)
    (hu : Between u au bu) (hv : Between v av bv)
    (noWrap : Safe (au - bv) (bu - av)) (hdiff : Between (u - v) elo ehi)
    (lo hi : Int) (ok : lo ≤ min 0 elo ∧ max 0 ehi ≤ hi) (safe : Safe lo hi) :
    Between (cu - cv) lo hi := by
  have exact := (exactDelta hu hv noWrap hdiff).2.2
  unfold IsClamp at hcu hcv
  have hd_lo : lo ≤ cu.toInt - cv.toInt := by rw [hcu.2, hcv.2]; omega
  have hd_hi : cu.toInt - cv.toInt ≤ hi := by rw [hcu.2, hcv.2]; omega
  unfold Between
  rw [BitVec.toInt_sub, fits safe hd_lo hd_hi]
  exact ⟨hd_lo, hd_hi⟩

/-- Error between an unclamped reference `u` and a saturated / clamped
approximation `cv` over `[L, H]`, accounting soundly for any clipping beyond `[L, H]`. -/
theorem clampRightDiff {cv u v : W} {L H au bu av bv elo ehi : Int}
    (hcv : IsClamp cv v L H)
    (hu : Between u au bu) (hv : Between v av bv)
    (noWrap : Safe (au - bv) (bu - av)) (hdiff : Between (u - v) elo ehi)
    (lo hi : Int)
    (ok : lo ≤ min (au - L) (min 0 elo) ∧ max (bu - H) (max 0 ehi) ≤ hi)
    (safe : Safe lo hi) :
    Between (u - cv) lo hi := by
  have exact := (exactDelta hu hv noWrap hdiff).2.2
  unfold IsClamp at hcv
  unfold Between at hu
  have hd_lo : lo ≤ u.toInt - cv.toInt := by rw [hcv.2]; omega
  have hd_hi : u.toInt - cv.toInt ≤ hi := by rw [hcv.2]; omega
  unfold Between
  rw [BitVec.toInt_sub, fits safe hd_lo hd_hi]
  exact ⟨hd_lo, hd_hi⟩

/-- Symmetric error between a saturated / clamped reference `cu` over `[L, H]`
and an unclamped approximation `v`. -/
theorem clampLeftDiff {cu u v : W} {L H au bu av bv elo ehi : Int}
    (hcu : IsClamp cu u L H)
    (hu : Between u au bu) (hv : Between v av bv)
    (noWrap : Safe (au - bv) (bu - av)) (hdiff : Between (u - v) elo ehi)
    (lo hi : Int)
    (ok : lo ≤ min (L - bv) (min 0 elo) ∧ max (H - av) (max 0 ehi) ≤ hi)
    (safe : Safe lo hi) :
    Between (cu - v) lo hi := by
  have exact := (exactDelta hu hv noWrap hdiff).2.2
  unfold IsClamp at hcu
  unfold Between at hv
  have hd_lo : lo ≤ cu.toInt - v.toInt := by rw [hcu.2]; omega
  have hd_hi : cu.toInt - v.toInt ≤ hi := by rw [hcu.2]; omega
  unfold Between
  rw [BitVec.toInt_sub, fits safe hd_lo hd_hi]
  exact ⟨hd_lo, hd_hi⟩

theorem lowMaskId {y m : W} {a b : Int} (hy : Between y a b) (k : Nat)
    (ok : k < 63 ∧ 0 ≤ a ∧ b < ((2 : Int) ^ k) ∧ m = BitVec.ofNat 64 (2 ^ k - 1)) :
    (y &&& m) = y := by
  have hpow63 : 2 ^ k < 2 ^ 63 := Nat.pow_lt_pow_right (by omega) ok.1
  have hpow64 : 2 ^ k - 1 < 2 ^ 64 := by omega
  unfold Between at hy
  have hy_nn : 0 ≤ y.toInt := by omega
  have hy_lt_int : y.toInt < ((2 : Int) ^ k) := by omega
  have hy_lt63 : y.toNat < 2 ^ 63 := by
    apply Classical.byContradiction
    intro hge
    have hneg : y.toInt < 0 := by
      rw [BitVec.toInt_eq_toNat_cond]
      have := y.isLt
      split <;> omega
    omega
  have hy_eq : y.toInt = (y.toNat : Int) := BitVec.toInt_eq_toNat_of_lt (by omega)
  have hy_lt_pow : y.toNat < 2 ^ k := by
    rw [← nat_two_pow_int k] at hy_lt_int
    omega
  rw [ok.2.2.2]
  apply BitVec.eq_of_toNat_eq
  rw [BitVec.toNat_and, BitVec.toNat_ofNat, Nat.mod_eq_of_lt hpow64,
    Nat.and_two_pow_sub_one_eq_mod, Nat.mod_eq_of_lt hy_lt_pow]

theorem lowMaskBounds {y m : W} {a b : Int} (hy : Between y a b) (k : Nat)
    (ok : k < 63 ∧ 0 ≤ a ∧ b < ((2 : Int) ^ k) ∧ m = BitVec.ofNat 64 (2 ^ k - 1)) :
    Between (y &&& m) a b := by
  rw [lowMaskId hy k ok]
  exact hy

theorem byLowMaskRight {x y m : W} {a b lo hi : Int}
    (hy : Between y a b) (k : Nat)
    (ok : k < 63 ∧ 0 ≤ a ∧ b < ((2 : Int) ^ k) ∧ m = BitVec.ofNat 64 (2 ^ k - 1))
    (hdiff : Between (x - y) lo hi) :
    Between (x - (y &&& m)) lo hi := by
  rw [lowMaskId hy k ok]
  exact hdiff

theorem byLowMaskLeft {x y m : W} {a b lo hi : Int}
    (hx : Between x a b) (k : Nat)
    (ok : k < 63 ∧ 0 ≤ a ∧ b < ((2 : Int) ^ k) ∧ m = BitVec.ofNat 64 (2 ^ k - 1))
    (hdiff : Between (x - y) lo hi) :
    Between ((x &&& m) - y) lo hi := by
  rw [lowMaskId hx k ok]
  exact hdiff

end HaleIR.Range
