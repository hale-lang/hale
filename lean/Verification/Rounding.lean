/- Rounding to the nearest binary64 value, over the rationals, for the
   numerical side of a linked rendering proof: what a floating-point
   operation returns is the exact result of the operation, rounded.

   `nearest`, `roundAt`, `exponent` and `rn64` are those of the budget
   model in HaleCore (`Language/BudgetMachine.lean`), which a generated
   package does not carry: they round a positive value to 53 significant
   bits, a tie to the even neighbour. `rnd` extends that to negative
   values by symmetry, which is how round-to-nearest-even behaves.

   What is outside this model: a result that overflows, a result below
   the normal range, a NaN, and the sign of a zero. A use of it has to
   keep every value it rounds in the normal range or be zero.
   That a processor's operations round this way in the default
   floating-point environment is assumed, not proved. -/
namespace HaleRound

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

/-- `rn64` moves a nonnegative value by at most one part in 2^53. -/
theorem rn64_close (x : Rat) (h : 0 ≤ x) :
    (1 - 1 / 2^53) * x ≤ rn64 x ∧ rn64 x ≤ (1 + 1 / 2^53) * x := by
  unfold rn64
  split
  · exact roundAt_close _ x h
  · constructor <;> grind

/-- The nearest binary64 value to any rational in the model's range:
    round the magnitude, keep the sign. -/
def rnd (x : Rat) : Rat := if x < 0 then -(rn64 (-x)) else rn64 x

/-- A rounded value is within one part in 2^53 of the exact one. -/
theorem rnd_close (x : Rat) : (rnd x - x).abs ≤ x.abs / 2^53 := by
  unfold rnd
  split
  · rename_i neg
    have pos : 0 ≤ -x := by grind
    obtain ⟨lo, hi⟩ := rn64_close (-x) pos
    rw [Rat.abs_of_nonpos (by grind : x ≤ 0)]
    rcases Rat.le_total (a := 0) (b := -(rn64 (-x)) - x) with s | s
    · rw [Rat.abs_of_nonneg s]; grind
    · rw [Rat.abs_of_nonpos s]; grind
  · rename_i nonneg
    have pos : 0 ≤ x := by grind
    obtain ⟨lo, hi⟩ := rn64_close x pos
    rw [Rat.abs_of_nonneg pos]
    rcases Rat.le_total (a := 0) (b := rn64 x - x) with s | s
    · rw [Rat.abs_of_nonneg s]; grind
    · rw [Rat.abs_of_nonpos s]; grind

/-! The operations a compiled cell performs, each the exact result
    rounded. A conversion from an integer is exact below 2^53 in
    magnitude and rounded above. A conversion to an integer drops the
    fraction, toward zero. -/

def add (x y : Rat) : Rat := rnd (x + y)
def sub (x y : Rat) : Rat := rnd (x - y)
def mul (x y : Rat) : Rat := rnd (x * y)
def div (x y : Rat) : Rat := rnd (x / y)
def ofInt (n : Int) : Rat := rnd n
def toInt (x : Rat) : Int := if x < 0 then -((-x).floor) else x.floor

/-! A sum of several numbers, each addition rounded, and how far it
    can be from the exact sum. -/

/-- The sum the machine has of numbers added one after another, from a
    start: each addition rounded. -/
def total (start : Rat) (vs : List Rat) : Rat := vs.foldl add start

private theorem abs_le (a : Rat) : a ≤ a.abs ∧ -a ≤ a.abs := by
  rcases Rat.le_total (a := 0) (b := a) with h | h
  · rw [Rat.abs_of_nonneg h]; constructor <;> grind
  · rw [Rat.abs_of_nonpos h]; constructor <;> grind

private theorem abs_add (a b : Rat) : (a + b).abs ≤ a.abs + b.abs := by
  have ha := abs_le a
  have hb := abs_le b
  rcases Rat.le_total (a := 0) (b := a + b) with h | h
  · rw [Rat.abs_of_nonneg h]; grind
  · rw [Rat.abs_of_nonpos h]; grind

/-- One more rounded addition. `e` bounds how far the machine's partial
    sum is from the exact one, `m` bounds the exact partial sum, and
    the number added is at most `B` in size. -/
private theorem step_close (acc A v e m B : Rat) (he : (acc - A).abs ≤ e)
    (hA : A.abs ≤ m) (hv : v.abs ≤ B) :
    (add acc v - (A + v)).abs ≤ e * (1 + 1 / 2^53) + (m + B) / 2^53 := by
  have close := rnd_close (acc + v)
  unfold add
  have tri1 : (rnd (acc + v) - (A + v)).abs ≤ (rnd (acc + v) - (acc + v)).abs + (acc - A).abs := by
    have := abs_add (rnd (acc + v) - (acc + v)) (acc - A)
    have eq : rnd (acc + v) - (acc + v) + (acc - A) = rnd (acc + v) - (A + v) := by grind
    rw [eq] at this
    exact this
  have size : (acc + v).abs ≤ e + m + B := by
    have t := abs_add (acc - A) (A + v)
    have eq : acc - A + (A + v) = acc + v := by grind
    rw [eq] at t
    have t2 := abs_add A v
    grind
  have scaled : (acc + v).abs / 2^53 ≤ (e + m + B) / 2^53 := by
    rw [Rat.div_def, Rat.div_def]
    exact Rat.mul_le_mul_of_nonneg_right size (by decide +kernel)
  grind

/-- How far the machine's sum of `n` numbers, each at most `B` in
    size, can be from the exact sum: each addition keeps what was off
    before, grown by a part in 2^53, and adds a part in 2^53 of the
    largest the exact sum can be by then. -/
def drift (B : Rat) : Nat → Rat
  | 0 => 0
  | n+1 => drift B n * (1 + 1 / 2^53) + ((n : Rat) * B + B) / 2^53

private theorem total_step (B : Rat) :
    ∀ (vs : List Rat) (acc A : Rat) (n : Nat), (acc - A).abs ≤ drift B n →
      A.abs ≤ (n : Rat) * B → (∀ v ∈ vs, v.abs ≤ B) →
      (total acc vs - (A + vs.sum)).abs ≤ drift B (n + vs.length) := by
  intro vs
  induction vs with
  | nil =>
    intro acc A n he _ _
    show (acc - (A + 0)).abs ≤ drift B (n + 0)
    rw [Rat.add_zero]
    exact he
  | cons v vs ih =>
    intro acc A n he hA hvs
    have hv : v.abs ≤ B := hvs v (by simp)
    have next := step_close acc A v (drift B n) ((n : Rat) * B) B he hA hv
    have size : (A + v).abs ≤ ((n + 1 : Nat) : Rat) * B := by
      have t := abs_add A v
      have cast : ((n + 1 : Nat) : Rat) = (n : Rat) + 1 := by simp
      rw [cast]
      grind
    have rest := ih (add acc v) (A + v) (n + 1) next size
      (fun w hw => hvs w (List.mem_cons_of_mem v hw))
    have sums : A + v + vs.sum = A + (v :: vs).sum := by simp [List.sum_cons]; grind
    have lens : n + 1 + vs.length = n + (v :: vs).length := by simp; omega
    rw [sums, lens] at rest
    exact rest

/-- The machine's sum of numbers that are each at most `B` in size is
    within `drift B` of their exact sum. -/
theorem total_close (B : Rat) (vs : List Rat) (bound : ∀ v ∈ vs, v.abs ≤ B) :
    (total 0 vs - vs.sum).abs ≤ drift B vs.length := by
  have start : ((0 : Rat) - 0).abs ≤ drift B 0 := by
    show ((0 : Rat) - 0).abs ≤ 0
    decide +kernel
  have h := total_step B vs 0 0 0 start (by simp) bound
  rw [Rat.zero_add, Nat.zero_add] at h
  exact h

/-! Scaling a number the machine has by an exact factor, and dropping
    the fraction of a number: the two steps from a cell's sum to the
    whole number it prints. -/

private theorem abs_mul (a b : Rat) : (a * b).abs = a.abs * b.abs := by
  rcases Rat.le_total (a := 0) (b := a) with ha | ha <;>
    rcases Rat.le_total (a := 0) (b := b) with hb | hb
  · rw [Rat.abs_of_nonneg ha, Rat.abs_of_nonneg hb, Rat.abs_of_nonneg (Rat.mul_nonneg ha hb)]
  · have nb : 0 ≤ -b := by grind
    have p := Rat.mul_nonneg ha nb
    have np : a * b ≤ 0 := by grind
    rw [Rat.abs_of_nonneg ha, Rat.abs_of_nonpos hb, Rat.abs_of_nonpos np]; grind
  · have na : 0 ≤ -a := by grind
    have p := Rat.mul_nonneg na hb
    have np : a * b ≤ 0 := by grind
    rw [Rat.abs_of_nonpos ha, Rat.abs_of_nonneg hb, Rat.abs_of_nonpos np]; grind
  · have na : 0 ≤ -a := by grind
    have nb : 0 ≤ -b := by grind
    have p := Rat.mul_nonneg na nb
    have pp : 0 ≤ a * b := by grind
    rw [Rat.abs_of_nonpos ha, Rat.abs_of_nonpos hb, Rat.abs_of_nonneg pp]; grind

/-- A rounded product with an exact factor `g`: what the other factor
    was off by, scaled, and a part in 2^53 of the product as the
    machine has it. -/
theorem mul_close (x y g : Rat) :
    (mul x g - y * g).abs ≤ (x - y).abs * g.abs + (x * g).abs / 2^53 := by
  have close := rnd_close (x * g)
  unfold mul
  have tri := abs_add (rnd (x * g) - x * g) (x * g - y * g)
  have eq : rnd (x * g) - x * g + (x * g - y * g) = rnd (x * g) - y * g := by grind
  rw [eq] at tri
  have factor : x * g - y * g = (x - y) * g := by grind
  rw [factor, abs_mul] at tri
  grind

/-- Dropping the fraction moves a number by less than one. -/
theorem toInt_close (x : Rat) : ((toInt x : Rat) - x).abs < 1 := by
  unfold toInt
  split
  · rename_i neg
    have lo := Rat.floor_le (-x)
    have hi := Rat.lt_floor_add_one (-x)
    rw [Rat.intCast_add, Rat.intCast_one] at hi
    rw [Rat.intCast_neg]
    rcases Rat.le_total (a := 0) (b := -((-x).floor : Rat) - x) with s | s
    · rw [Rat.abs_of_nonneg s]; grind
    · rw [Rat.abs_of_nonpos s]; grind
  · have lo := Rat.floor_le x
    have hi := Rat.lt_floor_add_one x
    rw [Rat.intCast_add, Rat.intCast_one] at hi
    rcases Rat.le_total (a := 0) (b := (x.floor : Rat) - x) with s | s
    · rw [Rat.abs_of_nonneg s]; grind
    · rw [Rat.abs_of_nonpos s]; grind

/-! The three together: what a cell prints against the exact sum of
    its draws' values, scaled. -/

private theorem abs_nonneg (a : Rat) : 0 ≤ a.abs := by
  rcases Rat.le_total (a := 0) (b := a) with h | h
  · rw [Rat.abs_of_nonneg h]; exact h
  · rw [Rat.abs_of_nonpos h]; grind

private theorem sum_bound (B : Rat) (vs : List Rat) (bound : ∀ v ∈ vs, v.abs ≤ B) :
    vs.sum.abs ≤ (vs.length : Rat) * B := by
  induction vs with
  | nil => simp [Rat.abs_of_nonneg]
  | cons v vs ih =>
    have hv := bound v (by simp)
    have rest := ih (fun w hw => bound w (List.mem_cons_of_mem v hw))
    have tri := abs_add v vs.sum
    have cast : (((v :: vs).length : Nat) : Rat) = (vs.length : Rat) + 1 := by simp
    rw [List.sum_cons, cast]
    grind

/-- What a cell prints for the machine values of its draws: their sum
    with each addition rounded, scaled by `g` with a rounding, and the
    fraction dropped. -/
def printed (g : Rat) (vs : List Rat) : Int := toInt (mul (total 0 vs) g)

/-- How far a printed number can be from the exact sum scaled, for `n`
    values of size at most `B`: less than one for the dropped fraction,
    the drift of the sum scaled, and a part in 2^53 of the largest the
    scaled sum can be. -/
def slack (B g : Rat) (n : Nat) : Rat :=
  1 + drift B n * g.abs + (((n : Rat) * B + drift B n) * g.abs) / 2^53

theorem printed_close (B g : Rat) (vs : List Rat) (bound : ∀ v ∈ vs, v.abs ≤ B) :
    ((printed g vs : Rat) - vs.sum * g).abs < slack B g vs.length := by
  have sum := total_close B vs bound
  have size := sum_bound B vs bound
  have scale := mul_close (total 0 vs) vs.sum g
  have drop := toInt_close (mul (total 0 vs) g)
  have g0 := abs_nonneg g
  -- The machine's sum is at most the exact one and its drift in size.
  have machine : (total 0 vs).abs ≤ (vs.length : Rat) * B + drift B vs.length := by
    have t := abs_add (total 0 vs - vs.sum) vs.sum
    have eq : total 0 vs - vs.sum + vs.sum = total 0 vs := by grind
    rw [eq] at t
    grind
  have product : (total 0 vs * g).abs ≤ ((vs.length : Rat) * B + drift B vs.length) * g.abs := by
    rw [abs_mul]
    exact Rat.mul_le_mul_of_nonneg_right machine g0
  have part : (total 0 vs * g).abs / 2^53 ≤
      (((vs.length : Rat) * B + drift B vs.length) * g.abs) / 2^53 := by
    rw [Rat.div_def, Rat.div_def]
    exact Rat.mul_le_mul_of_nonneg_right product (by decide +kernel)
  have drifted : (total 0 vs - vs.sum).abs * g.abs ≤ drift B vs.length * g.abs :=
    Rat.mul_le_mul_of_nonneg_right sum g0
  have tri := abs_add ((printed g vs : Rat) - mul (total 0 vs) g) (mul (total 0 vs) g - vs.sum * g)
  have eq : (printed g vs : Rat) - mul (total 0 vs) g + (mul (total 0 vs) g - vs.sum * g) =
      (printed g vs : Rat) - vs.sum * g := by grind
  rw [eq] at tri
  unfold slack
  unfold printed at tri drop ⊢
  grind

section Examples

/-- The binary64 values nearest one tenth, two tenths and three tenths. -/
private def tenth : Rat := 3602879701896397 / 36028797018963968
private def fifth : Rat := 3602879701896397 / 18014398509481984

example : rnd (1 / 10) = tenth := by decide +kernel
example : rnd (-(1 / 10)) = -tenth := by decide +kernel
-- 0.1 + 0.2 is 0.30000000000000004: the sum is not the value nearest
-- three tenths.
example : add tenth fifth = 5404319552844596 / 18014398509481984 := by decide +kernel
example : add tenth fifth ≠ rnd (3 / 10) := by decide +kernel
-- A small dyadic value is its own rounding, and so is an integer.
example : rnd (11 / 2) = 11 / 2 := by decide +kernel
example : ofInt (-7) = -7 := by decide +kernel
example : mul (11 / 2) (11 / 2) = 121 / 4 := by decide +kernel
-- Above 2^53 an integer is rounded: 2^53 + 1 is a tie and goes to the even one.
example : ofInt (2^53 + 1) = 2^53 := by decide +kernel
example : toInt (255 / 4) = 63 := by decide +kernel
example : toInt (-(255 / 4)) = -63 := by decide +kernel
-- Four numbers of size at most one: the sum is off by less than eleven
-- parts in 2^53.
example : drift 1 4 < 11 / 2^53 := by decide +kernel
-- Four draws of size at most one, scaled by 255/4: the printed level is
-- less than one and a little away from the exact level.
example : slack 1 (255 / 4) 4 < 1 + 1 / 2^40 := by decide +kernel

end Examples

end HaleRound
