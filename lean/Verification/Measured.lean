/- Typed signed quantities. Each positive scale is expressed relative
   to its dimension's reference unit. Only the carrier uses wrapping
   arithmetic. The observations use unbounded integers and rationals. -/
namespace HaleIR.Quantity

/-- The three identities are lists of UTF-8 bytes from the projection. -/
structure UnitSpec where
  name : List Nat
  dimension : List Nat
  unitName : List Nat
  num : Nat
  den : Nat
  deriving DecidableEq

abbrev Positive (u : UnitSpec) := 0 < u.num ∧ 0 < u.den

/-- Size of one count in reference units. -/
def size (u : UnitSpec) : Rat := (u.num : Rat) / u.den

/-- Lift a signed carrier into the exact quantity it denotes. -/
def lift (u : UnitSpec) (x : W) : Rat := (x.toInt : Rat) * size u

/-- Numerator with the declared denominator, prior to any reduction. -/
def scaled (u : UnitSpec) (x : W) : Int := (u.num : Int) * x.toInt

/-- A full turn of the carrier in units of 1 / den. -/
def modulus (u : UnitSpec) : Int := (u.num : Int) * ((2^64 : Nat) : Int)

def Fits (z : Int) : Prop := -2^63 ≤ z ∧ z < 2^63

theorem positiveSize {u : UnitSpec} (h : Positive u) : 0 < size u := by
  rw [size, Rat.div_def]
  exact Rat.mul_pos (Rat.natCast_pos.mpr h.1) (Rat.inv_pos.mpr (Rat.natCast_pos.mpr h.2))

private theorem cancel {a b c : Rat} (pos : 0 < c) : a * c = b * c ↔ a = b := by
  constructor
  · intro eqn
    have v := congrArg (fun z => z / c) eqn
    simpa only [Rat.mul_div_cancel (Rat.ne_of_gt pos)] using v
  · intro eqn
    rw [eqn]

private theorem cancel_le {a b c : Rat} (pos : 0 < c) : a * c ≤ b * c ↔ a ≤ b := by
  rw [← Rat.not_lt, Rat.mul_lt_mul_right pos, Rat.not_lt]

theorem reading (u : UnitSpec) (x : W) :
    lift u x = (scaled u x : Rat) / u.den := by
  rw [lift, size, scaled, Rat.intCast_mul, Rat.intCast_natCast, Rat.div_def, Rat.div_def,
    ← Rat.mul_assoc, Rat.mul_comm (x.toInt : Rat)]

private theorem congruent (u : UnitSpec) (h : Positive u) (z : Int) :
    (u.num : Int) * z.bmod (2^64) % modulus u = (u.num : Int) * z % modulus u := by
  have hn := Int.natCast_pos.mpr h.1
  rw [modulus, Int.mul_emod_mul_of_pos _ _ hn, Int.mul_emod_mul_of_pos _ _ hn, Int.bmod_emod]

private theorem fits_iff (x : W) (z : Int) (eqn : x.toInt = z.bmod (2^64)) :
    x.toInt = z ↔ Fits z := by
  constructor
  · rintro rfl
    exact ⟨BitVec.le_toInt x, BitVec.toInt_lt⟩
  · intro h
    unfold Fits at h
    rw [eqn]
    apply Int.bmod_eq_of_le <;> omega

/-- The same unit index applies to both inputs and to the result.
    Equality of physical amounts holds exactly on the non-overflow
    domain. Modular equality of scaled numerators is unconditional. -/
structure ExactArithmetic (u : UnitSpec) : Prop where
  positive : Positive u
  size_pos : 0 < size u
  carrier : ∀ x, lift u x = (scaled u x : Rat) / u.den
  faithful : ∀ x y, lift u x = lift u y ↔ x = y
  add_mod : ∀ x y : W, scaled u (x + y) % modulus u =
    (scaled u x + scaled u y) % modulus u
  sub_mod : ∀ x y : W, scaled u (x - y) % modulus u =
    (scaled u x - scaled u y) % modulus u
  add_exact : ∀ x y : W, lift u (x + y) = lift u x + lift u y ↔ Fits (x.toInt + y.toInt)
  sub_exact : ∀ x y : W, lift u (x - y) = lift u x - lift u y ↔ Fits (x.toInt - y.toInt)

theorem arithmetic (u : UnitSpec) (h : Positive u) : ExactArithmetic u := by
  have pos := positiveSize h
  refine ⟨h, pos, reading u, ?_, ?_, ?_, ?_, ?_⟩
  · intro x y
    rw [lift, lift, cancel pos, Rat.intCast_inj, BitVec.toInt_inj]
  · intro x y
    simp only [scaled, BitVec.toInt_add, ← Int.mul_add]
    exact congruent u h _
  · intro x y
    simp only [scaled, BitVec.toInt_sub, ← Int.mul_sub]
    exact congruent u h _
  · intro x y
    simp only [lift, ← Rat.add_mul, ← Rat.intCast_add, cancel pos, Rat.intCast_inj]
    exact fits_iff _ _ (BitVec.toInt_add x y)
  · intro x y
    simp only [lift, Rat.sub_eq_add_neg, ← Rat.neg_mul, ← Rat.add_mul,
      ← Rat.intCast_neg, ← Rat.intCast_add, cancel pos, Rat.intCast_inj, ← Int.sub_eq_add_neg]
    exact fits_iff _ _ BitVec.toInt_sub

/-- A target count covers exactly d source counts. Cross multiplication
    uses unbounded naturals and accepts different representations of
    the same rational scale. The dimension identities must agree. -/
abbrev Scale (s t : UnitSpec) (d : Nat) :=
  Positive s ∧ Positive t ∧ Valid d ∧ s.dimension = t.dimension ∧
  t.num * s.den = d * s.num * t.den

theorem ratio {s t : UnitSpec} {d : Nat} (h : Scale s t d) :
    size t = (d : Rat) * size s := by
  rcases h with ⟨hs, ht, _, _, cross⟩
  have a := Rat.natCast_pos.mpr hs.2
  have b := Rat.natCast_pos.mpr ht.2
  have eqn := congrArg (fun k : Nat => (k : Rat)) cross
  simp only [Rat.natCast_mul] at eqn
  apply (cancel a).mp
  apply (cancel b).mp
  rw [size, size, Rat.mul_assoc, Rat.mul_comm (s.den : Rat), ← Rat.mul_assoc,
    Rat.div_mul_cancel (Rat.ne_of_gt b), Rat.mul_assoc (d : Rat),
    Rat.div_mul_cancel (Rat.ne_of_gt a)]
  exact eqn

/-- The observation compares amounts in their common reference unit.
    At a half-unit tie, parity belongs to the target count. -/
def Accepts (s t : UnitSpec) (x y : W) : Prop :=
  let e := 2 * (lift s x - lift t y)
  (-size t ≤ e) ∧ e ≤ size t ∧ (e = -size t ∨ e = size t → y.toInt % 2 = 0)

theorem residual {s t : UnitSpec} {d : Nat} (h : Scale s t d) (x y : W) :
    2 * (lift s x - lift t y) =
      ((2 * (x.toInt - (d : Int) * y.toInt) : Int) : Rat) * size s := by
  simp only [lift, ratio h, Rat.intCast_mul, Rat.intCast_ofNat, Rat.intCast_sub,
    Rat.intCast_natCast, Rat.sub_eq_add_neg, Rat.mul_assoc, Rat.add_mul, Rat.neg_mul]
  rw [← Rat.mul_assoc (y.toInt : Rat), Rat.mul_comm (y.toInt : Rat), Rat.mul_assoc (d : Rat)]

theorem accepts_iff {s t : UnitSpec} {d : Nat} (h : Scale s t d) (x y : W) :
    Accepts s t x y ↔ NearestEven d x.toInt y.toInt := by
  have pos := positiveSize h.1
  have ht : size t = ((d : Int) : Rat) * size s := by
    rw [Rat.intCast_natCast, ratio h]
  simp only [Accepts, NearestEven, residual h, ht, ← Rat.neg_mul, ← Rat.intCast_neg,
    cancel_le pos, cancel pos, Rat.intCast_le_intCast, Rat.intCast_inj]

/-- Both count-level and physical statements about the same operation.
    A different implementation can be checked using its reading alone
    plus the target parity at exact ties. -/
structure Converts (s t : UnitSpec) (d : Nat) : Prop where
  valid : Scale s t d
  factor : size t = (d : Rat) * size s
  defined : ∀ x, Defined d x
  nearest : ∀ x, NearestEven d x.toInt (halfEven d x).toInt
  unique : ∀ x y : W, NearestEven d x.toInt y.toInt → halfEven d x = y
  physical : ∀ x, Accepts s t x (halfEven d x)
  characterizes : ∀ x y : W, halfEven d x = y ↔ Accepts s t x y

theorem converts (s t : UnitSpec) (d : Nat) (h : Scale s t d) : Converts s t d := by
  have valid := h.2.2.1
  exact ⟨h, ratio h, defined d valid, checked d valid,
    fun x y => (characterizes d valid x y).mpr,
    fun x => (accepts_iff h _ _).mpr (checked d valid x),
    fun x y => (characterizes d valid x y).trans (accepts_iff h x y).symm⟩

end HaleIR.Quantity
