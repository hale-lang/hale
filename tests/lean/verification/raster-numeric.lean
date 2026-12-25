import Artifact

/-! The ray tracer's scene, shaded in floating point by hand, against
the exact scene of the package's own sweep. -/
open HaleRaster.Numeric HaleWord HaleIR.Sampling HaleIR.Sampling.Visibility

/-- `Errors` for the sweep and reference a visibility theorem is about. -/
private def errs {k : Nat} {d : Sweep k} {s : HaleIR.Body k} {c : Counts}
    (_ : Certified d s c) (read : Samples) (η : Rat) : Bool := errorsB d s read η

-- The inputs of a cell: the draw, then the cell's row and column.
private def at_ (p : Position) (r : Nat) : List W := (r :: p).map (BitVec.ofNat 64)

private def first : Expr := .pick .lt (.input 0) (.lit 2) (.lit 0) (.lit 1)
private def px (column : Nat) : Num :=
  .ofWord (.add (.mul (.input column) (.lit 2)) (.sub (.input 0) (.mul (.lit 2) first)))
private def py (row : Nat) : Num := .ofWord (.add (.mul (.input row) (.lit 2)) first)
private def dist (x y : Num) (cx cy : Rat) : Num :=
  .add (.mul (.sub x (.lit cx)) (.sub x (.lit cx))) (.mul (.sub y (.lit cy)) (.sub y (.lit cy)))

/-- Two spheres and a background, with the values scaled by `gain`
    and back. -/
private def rays (column row : Nat) (gain : Num → Num) : Shade :=
  { guards := [⟨dist (px column) (py row) 5 8, .lit 16, true, gain (.lit 224)⟩,
               ⟨dist (px column) (py row) 10 7, .lit 25, true, gain (.lit 96)⟩],
    fallback := gain (.lit 16) }

-- Small integers in doubles: every operation is exact, and the reading
-- is the scene's, with no tolerance.
example : errs c_0_sampling_0_visibility (fun p r => (rays 2 1 id).reading (at_ p r)) 0 = true := by
  decide +kernel
-- The coordinates the other way round are another scene.
example : errs c_0_sampling_0_visibility (fun p r => (rays 1 2 id).reading (at_ p r)) 0 = false := by
  decide +kernel
-- A value multiplied by the double nearest one tenth and then by ten
-- is rounded twice. For two of the three values it is no longer the
-- scene's value, and it is within a part in 2^44 of it.
private def tenths (v : Num) : Num := .mul (.mul v (.lit (HaleRound.rnd (1 / 10)))) (.lit 10)
example : errs c_0_sampling_0_visibility (fun p r => (rays 2 1 tenths).reading (at_ p r)) 0 = false := by
  decide +kernel
example : errs c_0_sampling_0_visibility (fun p r => (rays 2 1 tenths).reading (at_ p r))
    (1 / 2^44) = true := by
  decide +kernel
-- A sphere whose test is moved by a quarter: where the exact gap is
-- zero the score has to be exact, so no tolerance on values admits it.
private def moved : Shade :=
  { guards := [⟨dist (px 2) (py 1) 5 8, .lit (65 / 4), true, .lit 224⟩,
               ⟨dist (px 2) (py 1) 10 7, .lit 25, true, .lit 96⟩],
    fallback := .lit 16 }
example : errs c_0_sampling_0_visibility (fun p r => moved.reading (at_ p r)) 1000 = false := by
  decide +kernel
