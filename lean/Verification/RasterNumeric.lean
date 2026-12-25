/- The numerical contract of a cell that shades in floating point.

   What one draw contributes is a `Shade`: guards in order, each a
   comparison of two numbers and the number chosen where it hits, and
   the number chosen where none does. A number is the operations the
   code performs, in their order, on constants and on words converted.
   Its machine value is every operation's exact result rounded to the
   nearest binary64 value (`HaleRound`).

   A shade gives, at a cell's registers and one value of the draw, the
   `Reading` the source side's visibility theorems ask a numerical
   implementation for: the score of each guard, which is the right
   number less the left as the machine has them, and the value of each
   alternative. `errorsB` checks by evaluation what `Visibility.Errors`
   states: every score is exact or off by less than the gap it stands
   for, so every comparison comes out as in the exact scene, and the
   chosen value is within `η` of the scene's result.

   Nothing here reads an instruction. A target's reader supplies the
   shade, and has to show the linked cell performs these operations. -/
namespace HaleRaster
namespace Numeric
open HaleWord HaleIR.Sampling HaleIR.Sampling.Visibility

/-- A number a cell computes in floating point. -/
inductive Num where
  | lit (v : Rat)
  | ofWord (e : Expr)
  | add (a b : Num)
  | sub (a b : Num)
  | mul (a b : Num)
  | div (a b : Num)

/-- The value the machine has: each operation's exact result, rounded.
    A word is converted as the signed integer it is. There is no value
    where a word is not read or a divisor is zero. -/
def Num.machine (ρ : List W) : Num → Option Rat
  | .lit v => some v
  | .ofWord e => (e.eval ρ).map fun w => HaleRound.ofInt w.toInt
  | .add a b => do pure (HaleRound.add (← a.machine ρ) (← b.machine ρ))
  | .sub a b => do pure (HaleRound.sub (← a.machine ρ) (← b.machine ρ))
  | .mul a b => do pure (HaleRound.mul (← a.machine ρ) (← b.machine ρ))
  | .div a b => do
    let y ← b.machine ρ
    if y = 0 then none else pure (HaleRound.div (← a.machine ρ) y)

/-- One guard: it hits where `left` is below `right`, or equal to it
    when `closed`, and then `value` is chosen. -/
structure Guard where
  left : Num
  right : Num
  closed : Bool
  value : Num

/-- What one draw contributes: the first guard that hits decides, and
    `fallback` is chosen where none does. -/
structure Shade where
  guards : List Guard
  fallback : Num

/-- The reading of a shade at a cell's registers and one draw. A
    comparison of two machine values is exact, so a score is their
    difference without a rounding of its own. -/
def Shade.reading (s : Shade) (ρ : List W) : Option Reading := do
  let scores ← s.guards.mapM fun g => do
    pure ((← g.right.machine ρ) - (← g.left.machine ρ))
  let values ← (s.guards.map (·.value) ++ [s.fallback]).mapM (·.machine ρ)
  pure ⟨fun i => scores.getD i 0, fun i => values.getD i 0⟩

/-- `Margin`, decided. -/
def marginB (exact observed : Rat) : Bool :=
  observed == exact || decide ((observed - exact).abs < exact.abs)

theorem margin_checked {exact observed : Rat} (h : marginB exact observed = true) :
    Margin exact observed := by
  unfold marginB at h
  rcases Bool.or_eq_true _ _ |>.mp h with eq | near
  · exact .inl (by simpa using eq)
  · exact .inr (by simpa using near)

/-- `Protected`, decided. -/
def protectedB (score : Nat → Rat) : List Layer → Bool
  | [] => true
  | x :: xs => marginB x.gap (score 0) && protectedB (fun i => score (i+1)) xs

theorem protected_checked {score : Nat → Rat} {xs : List Layer}
    (h : protectedB score xs = true) : Protected score xs := by
  induction xs generalizing score with
  | nil => trivial
  | cons x xs ih =>
    have both := Bool.and_eq_true _ _ |>.mp h
    exact ⟨margin_checked both.1, ih both.2⟩

variable {k : Nat}

/-- `Errors`, decided: at every cell and every value of the draw where
    the exact scene is defined, there is a reading, its scores are
    protected and its chosen value is within `η` of the scene's. -/
def errorsB (d : Sweep k) (spec : HaleIR.Body k) (read : Samples) (η : Rat) : Bool :=
  decide (0 ≤ η) && d.rows.all fun p => d.population.values.all fun r =>
    match scene d spec p r with
    | none => true
    | some c =>
      match read p r with
      | none => false
      | some y => protectedB y.scores c.layers &&
          decide ((y.values c.visible - c.result).abs ≤ η)

theorem errors_checked {d : Sweep k} {spec : HaleIR.Body k} {read : Samples} {η : Rat}
    (h : errorsB d spec read η = true) : Errors d spec read η := by
  have both := Bool.and_eq_true _ _ |>.mp h
  refine ⟨by simpa using both.1, ?_⟩
  intro p hp r hr c eq
  have at_ := List.all_eq_true.mp (List.all_eq_true.mp both.2 p hp) r hr
  simp only [eq] at at_
  cases e : read p r with
  | none => simp [e] at at_
  | some y =>
    simp only [e] at at_
    have parts := Bool.and_eq_true _ _ |>.mp at_
    exact ⟨y, rfl, protected_checked parts.1, by simpa using parts.2⟩

end Numeric
end HaleRaster
