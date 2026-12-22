import Language.Budget

/-!
# The machine quotient for `k_max` (F.16)

`Language.Budget` proves the accounting rule in exact arithmetic and
says that connecting machine Float operations to it is a separate
obligation. This is that connection for the arithmetic.

A read of `k_max` lowers to five floating-point operations on one
snapshot of the parameters: `1 - phi`, two products, their sum and the
quotient. Each returns its exact result rounded. `quotient` is that
computation over the rationals with the rounding as a parameter, and
`Rounds` is what the proofs ask of a rounding: a relative error of at
most `u` on a nonnegative value. A correctly rounded binary64 operation
gives that with `u = 2^-53` while its result neither overflows nor
falls below the normal range. That the processor's operations are of
that kind, and that the compiler emits these five and does not fuse a
product into the sum, are assumed and not proved. The parameters here
are the operands as the operations receive them: an `Int` parameter
enters as its conversion to a `Float`, which is exact up to 2^53 and a
rounding of its own above that.
-/

namespace HaleCore.Budget

/-- A rounding whose relative error on a nonnegative value is at most `u`. -/
structure Rounds (u : Rat) (rn : Rat → Rat) : Prop where
  low : 0 ≤ u
  high : u < 1
  below : ∀ x, 0 ≤ x → (1 - u) * x ≤ rn x
  above : ∀ x, 0 ≤ x → rn x ≤ (1 + u) * x

/-- What a read of `k_max` computes, with every operation rounded by `rn`. -/
def quotient (rn : Rat → Rat) (p : Params) : Rat :=
  rn (p.B / rn (rn (rn (1 - p.phi) * p.c) + rn (p.phi * p.sigma)))

/-- The machine quotient is within the rounding of the exact one. With
    `d` the charge: `(1 - u) * B ≤ q * ((1 + u)^3 * d)` and
    `q * ((1 - u)^3 * d) ≤ (1 + u) * B`. So
    `B / d * (1 - u) / (1 + u)^3 ≤ q ≤ B / d * (1 + u) / (1 - u)^3`. -/
theorem quotient_bounds {u : Rat} {rn : Rat → Rat} (r : Rounds u rn) {p : Params} (v : Valid p) :
    (1 - u) * p.B ≤ quotient rn p * ((1 + u) * ((1 + u) * ((1 + u) * charge p))) ∧
    quotient rn p * ((1 - u) * ((1 - u) * ((1 - u) * charge p))) ≤ (1 + u) * p.B := by
  obtain ⟨hB, hc, hs, hphi0, hphi1, hd⟩ := v
  have hlow := r.low
  have hhigh := r.high
  have hL0 : 0 ≤ 1 - u := by grind
  have hLp : 0 < 1 - u := by grind
  have hL1 : 1 - u ≤ 1 := by grind
  have hU0 : 0 ≤ 1 + u := by grind
  have hU1 : 1 ≤ 1 + u := by grind
  -- `1 - phi`, rounded.
  have hA : 0 ≤ 1 - p.phi := by grind
  have a_lo := r.below _ hA
  have a_hi := r.above _ hA
  have a0 : 0 ≤ rn (1 - p.phi) := Rat.le_trans (Rat.mul_nonneg hL0 hA) a_lo
  -- The left product.
  have hX : 0 ≤ rn (1 - p.phi) * p.c := Rat.mul_nonneg a0 hc
  have tl_lo := r.below _ hX
  have tl_hi := r.above _ hX
  have tl_lo' : (1 - u) * ((1 - u) * (1 - p.phi) * p.c) ≤ rn (rn (1 - p.phi) * p.c) :=
    Rat.le_trans
      (Rat.mul_le_mul_of_nonneg_left (Rat.mul_le_mul_of_nonneg_right a_lo hc) hL0) tl_lo
  have tl_hi' : rn (rn (1 - p.phi) * p.c) ≤ (1 + u) * ((1 + u) * (1 - p.phi) * p.c) :=
    Rat.le_trans tl_hi
      (Rat.mul_le_mul_of_nonneg_left (Rat.mul_le_mul_of_nonneg_right a_hi hc) hU0)
  -- The right product.
  have hY : 0 ≤ p.phi * p.sigma := Rat.mul_nonneg hphi0 hs
  have tr_lo := r.below _ hY
  have tr_hi := r.above _ hY
  have y_lo : (1 - u) * (p.phi * p.sigma) ≤ p.phi * p.sigma := by
    have := Rat.mul_le_mul_of_nonneg_right hL1 hY
    rwa [Rat.one_mul] at this
  have y_hi : p.phi * p.sigma ≤ (1 + u) * (p.phi * p.sigma) := by
    have := Rat.mul_le_mul_of_nonneg_right hU1 hY
    rwa [Rat.one_mul] at this
  have tr_lo' : (1 - u) * ((1 - u) * (p.phi * p.sigma)) ≤ rn (p.phi * p.sigma) :=
    Rat.le_trans (Rat.mul_le_mul_of_nonneg_left y_lo hL0) tr_lo
  have tr_hi' : rn (p.phi * p.sigma) ≤ (1 + u) * ((1 + u) * (p.phi * p.sigma)) :=
    Rat.le_trans tr_hi (Rat.mul_le_mul_of_nonneg_left y_hi hU0)
  -- Their sum.
  have tl0 : 0 ≤ rn (rn (1 - p.phi) * p.c) := Rat.le_trans (Rat.mul_nonneg hL0 hX) tl_lo
  have tr0 : 0 ≤ rn (p.phi * p.sigma) := Rat.le_trans (Rat.mul_nonneg hL0 hY) tr_lo
  have hS : 0 ≤ rn (rn (1 - p.phi) * p.c) + rn (p.phi * p.sigma) := Rat.add_nonneg tl0 tr0
  have s_lo : (1 - u) * ((1 - u) * charge p) ≤
      rn (rn (1 - p.phi) * p.c) + rn (p.phi * p.sigma) := by
    have e : (1 - u) * ((1 - u) * charge p) =
        (1 - u) * ((1 - u) * (1 - p.phi) * p.c) + (1 - u) * ((1 - u) * (p.phi * p.sigma)) := by
      unfold charge; grind
    rw [e]; grind
  have s_hi : rn (rn (1 - p.phi) * p.c) + rn (p.phi * p.sigma) ≤
      (1 + u) * ((1 + u) * charge p) := by
    have e : (1 + u) * ((1 + u) * charge p) =
        (1 + u) * ((1 + u) * (1 - p.phi) * p.c) + (1 + u) * ((1 + u) * (p.phi * p.sigma)) := by
      unfold charge; grind
    rw [e]; grind
  -- The rounded sum, which the budget is divided by.
  have d_lo : (1 - u) * ((1 - u) * ((1 - u) * charge p)) ≤
      rn (rn (rn (1 - p.phi) * p.c) + rn (p.phi * p.sigma)) :=
    Rat.le_trans (Rat.mul_le_mul_of_nonneg_left s_lo hL0) (r.below _ hS)
  have d_hi : rn (rn (rn (1 - p.phi) * p.c) + rn (p.phi * p.sigma)) ≤
      (1 + u) * ((1 + u) * ((1 + u) * charge p)) :=
    Rat.le_trans (r.above _ hS) (Rat.mul_le_mul_of_nonneg_left s_hi hU0)
  have lo_pos : 0 < (1 - u) * ((1 - u) * ((1 - u) * charge p)) :=
    Rat.mul_pos hLp (Rat.mul_pos hLp (Rat.mul_pos hLp hd))
  have den_pos : 0 < rn (rn (rn (1 - p.phi) * p.c) + rn (p.phi * p.sigma)) := by grind
  have den_ne : rn (rn (rn (1 - p.phi) * p.c) + rn (p.phi * p.sigma)) ≠ 0 := by grind
  -- The quotient.
  have hT : 0 ≤ p.B / rn (rn (rn (1 - p.phi) * p.c) + rn (p.phi * p.sigma)) := by
    rw [Rat.div_def]
    exact Rat.mul_nonneg hB (Rat.le_of_lt (Rat.inv_pos.mpr den_pos))
  have cancel := Rat.div_mul_cancel (a := p.B) den_ne
  have q_lo := r.below _ hT
  have q_hi := r.above _ hT
  have q0 : 0 ≤ quotient rn p := Rat.le_trans (Rat.mul_nonneg hL0 hT) q_lo
  constructor
  · -- (1 - u) * B = (1 - u) * T * den ≤ (1 - u) * T * hi ≤ q * hi
    have step1 := Rat.mul_le_mul_of_nonneg_left d_hi (Rat.mul_nonneg hL0 hT)
    have step2 := Rat.mul_le_mul_of_nonneg_right q_lo
      (Rat.le_trans (Rat.le_of_lt lo_pos) (Rat.le_trans d_lo d_hi))
    have e : (1 - u) * p.B = (1 - u) *
        (p.B / rn (rn (rn (1 - p.phi) * p.c) + rn (p.phi * p.sigma))) *
        rn (rn (rn (1 - p.phi) * p.c) + rn (p.phi * p.sigma)) := by
      rw [Rat.mul_assoc, cancel]
    rw [e]
    exact Rat.le_trans step1 step2
  · -- q * lo ≤ (1 + u) * T * lo ≤ (1 + u) * T * den = (1 + u) * B
    have step1 := Rat.mul_le_mul_of_nonneg_right q_hi (Rat.le_of_lt lo_pos)
    have step2 := Rat.mul_le_mul_of_nonneg_left d_lo (Rat.mul_nonneg hU0 hT)
    have e : (1 + u) * p.B = (1 + u) *
        (p.B / rn (rn (rn (1 - p.phi) * p.c) + rn (p.phi * p.sigma))) *
        rn (rn (rn (1 - p.phi) * p.c) + rn (p.phi * p.sigma)) := by
      rw [Rat.mul_assoc, cancel]
    rw [e]
    exact Rat.le_trans step1 step2

/-- A whole count at or below the machine quotient fits a budget that
    is larger by the rounding. It need not fit the budget itself:
    `edge` below is ten children against a limit of nine. The
    comparison here is of the exact count. Hale's own `n <= k_max`
    converts an `Int` count to a `Float` first: `admitted_widened`. -/
theorem admitted {u : Rat} {rn : Rat → Rat} (r : Rounds u rn) {p : Params} (v : Valid p)
    (n : Nat) (h : (n : Rat) ≤ quotient rn p) :
    (n : Rat) * ((1 - u) * ((1 - u) * ((1 - u) * charge p))) ≤ (1 + u) * p.B := by
  have hlow := r.low
  have hhigh := r.high
  have hLp : 0 < 1 - u := by grind
  have pos : 0 < (1 - u) * ((1 - u) * ((1 - u) * charge p)) :=
    Rat.mul_pos hLp (Rat.mul_pos hLp (Rat.mul_pos hLp v.2.2.2.2.2))
  exact Rat.le_trans (Rat.mul_le_mul_of_nonneg_right h (Rat.le_of_lt pos)) (quotient_bounds r v).2

/-- The comparison Hale makes. An `Int` count is converted to a `Float`
    before it is compared with the read, and the conversion rounds a
    count above 2^53. A count whose conversion is at or below the read
    fits a budget larger by one more rounding than `admitted` gives.
    `wide` below is a count the conversion rounds down to the read. -/
theorem admitted_widened {u : Rat} {rn : Rat → Rat} (r : Rounds u rn) {p : Params}
    (v : Valid p) (n : Nat) (h : rn (n : Rat) ≤ quotient rn p) :
    (n : Rat) * ((1 - u) * ((1 - u) * ((1 - u) * ((1 - u) * charge p)))) ≤ (1 + u) * p.B := by
  have hlow := r.low
  have hhigh := r.high
  have hLp : 0 < 1 - u := by grind
  have pos : 0 < (1 - u) * ((1 - u) * ((1 - u) * charge p)) :=
    Rat.mul_pos hLp (Rat.mul_pos hLp (Rat.mul_pos hLp v.2.2.2.2.2))
  have conv : (1 - u) * (n : Rat) ≤ quotient rn p :=
    Rat.le_trans (r.below _ Rat.natCast_nonneg) h
  have step := Rat.mul_le_mul_of_nonneg_right conv (Rat.le_of_lt pos)
  have shape : (n : Rat) * ((1 - u) * ((1 - u) * ((1 - u) * ((1 - u) * charge p)))) =
      (1 - u) * (n : Rat) * ((1 - u) * ((1 - u) * ((1 - u) * charge p))) := by grind
  rw [shape]
  exact Rat.le_trans step (quotient_bounds r v).2

/-- Where the exact quotient is clear of `k` and of `k + 1` by more
    than the rounding, the whole part of the machine quotient is `k`,
    which is then the exact limit. -/
theorem same_limit {u : Rat} {rn : Rat → Rat} (r : Rounds u rn) {p : Params} (v : Valid p)
    (k : Nat)
    (lo : (k : Rat) * ((1 + u) * ((1 + u) * ((1 + u) * charge p))) ≤ (1 - u) * p.B)
    (hi : (1 + u) * p.B < ((k + 1 : Nat) : Rat) * ((1 - u) * ((1 - u) * ((1 - u) * charge p)))) :
    (k : Rat) ≤ quotient rn p ∧ quotient rn p < ((k + 1 : Nat) : Rat) := by
  have hlow := r.low
  have hhigh := r.high
  have hLp : 0 < 1 - u := by grind
  have hUp : 0 < 1 + u := by grind
  have hd := v.2.2.2.2.2
  have lo_pos : 0 < (1 - u) * ((1 - u) * ((1 - u) * charge p)) :=
    Rat.mul_pos hLp (Rat.mul_pos hLp (Rat.mul_pos hLp hd))
  have hi_pos : 0 < (1 + u) * ((1 + u) * ((1 + u) * charge p)) :=
    Rat.mul_pos hUp (Rat.mul_pos hUp (Rat.mul_pos hUp hd))
  obtain ⟨b1, b2⟩ := quotient_bounds r v
  constructor
  · exact Rat.le_of_mul_le_mul_right (Rat.le_trans lo b1) hi_pos
  · apply (Rat.mul_lt_mul_right lo_pos).mp
    grind

/-! ### A rounding to compute with

`rn64` rounds a positive value to 53 significant bits, a tie to the
even neighbour: binary64 rounding to nearest where the value is in the
normal range. It finds the exponent by a guess that it then checks,
and returns its argument where the check fails, so `rn64_rounds` holds
without a proof that the guess is always right. Overflow, subnormal
results and signed zeros are not modelled. -/

/-- Two to a whole power. -/
def two (z : Int) : Rat :=
  if 0 ≤ z then ((2 ^ z.toNat : Nat) : Rat) else 1 / ((2 ^ (-z).toNat : Nat) : Rat)

theorem two_pos (z : Int) : 0 < two z := by
  unfold two
  split
  · exact Rat.natCast_pos.mpr (Nat.two_pow_pos _)
  · rw [Rat.div_def, Rat.one_mul]
    exact Rat.inv_pos.mpr (Rat.natCast_pos.mpr (Nat.two_pow_pos _))

/-- The nearest whole number, a tie to the even one. -/
def nearest (m : Rat) : Int :=
  if ((m + 1/2).floor : Rat) = m + 1/2 ∧ (m + 1/2).floor % 2 = 1 then (m + 1/2).floor - 1
  else (m + 1/2).floor

theorem nearest_close (m : Rat) : (nearest m : Rat) - m ≤ 1/2 ∧ m - (nearest m : Rat) ≤ 1/2 := by
  have lo := Rat.floor_le (m + 1/2)
  have hi := Rat.lt_floor_add_one (m + 1/2)
  rw [Rat.intCast_add, Rat.intCast_one] at hi
  unfold nearest
  split
  · rename_i tie
    rw [Rat.intCast_sub, Rat.intCast_one]
    have := tie.1
    constructor <;> grind
  · constructor <;> grind

/-- `x` to 53 significant bits at exponent `e`, where `e` is its
    exponent, and `x` itself elsewhere. -/
def roundAt (e : Int) (x : Rat) : Rat :=
  if (2^52 : Rat) ≤ x / two (e - 52) ∧ x / two (e - 52) < 2^53 then
    (nearest (x / two (e - 52)) : Rat) * two (e - 52)
  else x

theorem roundAt_close (e : Int) (x : Rat) (h : 0 ≤ x) :
    (1 - 1 / 2^53) * x ≤ roundAt e x ∧ roundAt e x ≤ (1 + 1 / 2^53) * x := by
  unfold roundAt
  split
  · rename_i range
    have sp := two_pos (e - 52)
    have ne : two (e - 52) ≠ 0 := by grind
    have cancel := Rat.div_mul_cancel (a := x) ne
    obtain ⟨c1, c2⟩ := nearest_close (x / two (e - 52))
    have big := range.1
    have below : (1 - 1 / 2^53) * (x / two (e - 52)) ≤ (nearest (x / two (e - 52)) : Rat) := by
      grind
    have above : (nearest (x / two (e - 52)) : Rat) ≤ (1 + 1 / 2^53) * (x / two (e - 52)) := by
      grind
    have b := Rat.mul_le_mul_of_nonneg_right below (Rat.le_of_lt sp)
    have a := Rat.mul_le_mul_of_nonneg_right above (Rat.le_of_lt sp)
    rw [Rat.mul_assoc, cancel] at a b
    exact ⟨b, a⟩
  · constructor <;> grind

/-- The exponent of a positive value: a guess from the sizes of its
    numerator and denominator, lowered by one where it is too high. -/
def exponent (x : Rat) : Int :=
  if x < two ((x.num.natAbs.log2 : Int) - (x.den.log2 : Int)) then
    (x.num.natAbs.log2 : Int) - (x.den.log2 : Int) - 1
  else (x.num.natAbs.log2 : Int) - (x.den.log2 : Int)

def rn64 (x : Rat) : Rat := if 0 < x then roundAt (exponent x) x else x

theorem rn64_rounds : Rounds (1 / 2^53) rn64 where
  low := by decide +kernel
  high := by decide +kernel
  below := by
    intro x h
    unfold rn64
    split
    · exact (roundAt_close _ x h).1
    · grind
  above := by
    intro x h
    unfold rn64
    split
    · exact (roundAt_close _ x h).2
    · grind

section Examples

/-- The binary64 value nearest one tenth. It is a little above it. -/
def tenth : Rat := 3602879701896397 / 36028797018963968
example : (1 : Rat) / 10 < tenth := by decide +kernel

/-- A budget of one and a charge of `tenth`. Nine children fit. Ten
    cost more than the budget. A read of `k_max` on these parameters
    prints 10 on both native targets, which `rounds_to_ten` below
    reproduces: `k_max` as lowered is not the accounting limit. -/
def edge : Params := ⟨1, 0, 1, tenth⟩
example : limit? edge = some 9 := by decide +kernel
example : edge.B < (10 : Rat) * charge edge := by decide +kernel
-- Ten is inside what `quotient_bounds` allows at `u = 2^-53`, so no
-- statement of that form can exclude it.
example : (10 : Rat) * ((1 - 1/2^53) * ((1 - 1/2^53) * ((1 - 1/2^53) * charge edge))) ≤
    (1 + 1/2^53) * edge.B := by decide +kernel

/-- The lowering's five operations on `edge`, each rounded to binary64,
    give exactly ten. The exact limit is nine. -/
theorem rounds_to_ten : quotient rn64 edge = 10 := by decide +kernel

-- `rn64` on values whose binary64 neighbours are known.
example : rn64 (1/10) = tenth := by decide +kernel
example : rn64 (1/3) = 6004799503160661 / 18014398509481984 := by decide +kernel
example : rn64 (2^53 + 1) = 2^53 := by decide +kernel
example : rn64 (2^53 + 3) = 2^53 + 4 := by decide +kernel
example : rn64 3 = 3 := by decide +kernel
-- An `Int` parameter above 2^53 does not survive its conversion.
example : rn64 9007199254740993 = 9007199254740992 := by decide +kernel

/-- A count above 2^53 that Hale's comparison admits and an exact one
    does not. Its conversion to a `Float` rounds it down by two, onto
    the read. The exact count exceeds what `admitted` allows, and is
    inside what `admitted_widened` allows. -/
def wide : Params :=
  ⟨18014399348342788, 4503599660924927 / 2251799813685248, 1 / 4503599627370496,
    9007199120523263 / 18014398509481984⟩
def wideCount : Nat := 18014398945689602
example : Valid wide := by decide +kernel
example : quotient rn64 wide = 18014398945689600 := by decide +kernel
example : rn64 wideCount = quotient rn64 wide := by decide +kernel
example : ¬ ((wideCount : Rat) ≤ quotient rn64 wide) := by decide +kernel
example : ¬ ((wideCount : Rat) * ((1 - 1/2^53) * ((1 - 1/2^53) * ((1 - 1/2^53) * charge wide))) ≤
    (1 + 1/2^53) * wide.B) := by decide +kernel
example : (wideCount : Rat) *
    ((1 - 1/2^53) * ((1 - 1/2^53) * ((1 - 1/2^53) * ((1 - 1/2^53) * charge wide)))) ≤
    (1 + 1/2^53) * wide.B :=
  admitted_widened rn64_rounds (by decide +kernel) wideCount (by decide +kernel)

-- The F.16 example is clear of both neighbours, so its whole part is exact.
private def mixed' : Params := ⟨100, 10, 1, 1/2⟩
example {rn : Rat → Rat} (r : Rounds (1/2^53) rn) :
    (18 : Rat) ≤ quotient rn mixed' ∧ quotient rn mixed' < 19 :=
  same_limit r (by decide +kernel) 18 (by decide +kernel) (by decide +kernel)

end Examples

end HaleCore.Budget
