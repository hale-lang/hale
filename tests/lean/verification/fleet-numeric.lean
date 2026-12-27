import Artifact

/-! Workers that shade in floating point, against the exact scene of the
package's own sweep. Each crew shares the cells out differently: by rows,
as the source does; every cell split in halves between two workers; and
every cell split one, one and two between three. Each job prints the
rounded sum of its own draws' values, and the collector adds them up. -/
open HaleRaster.Numeric HaleWord HaleIR.Sampling HaleIR.Sampling.Visibility HaleIR.Sampling.Fleet

private def specOf {k : Nat} {d : Sweep k} {s : HaleIR.Body k} {c : Counts}
    (_ : Certified d s c) : HaleIR.Body k := s

private def errs {k : Nat} {d : Sweep k} {s : HaleIR.Body k} {c : Counts}
    (_ : Certified d s c) (read : Samples) (η : Rat) : Bool := errorsB d s read η

-- The inputs of a cell: the draw, then the cell's coordinates.
private def at_ (p : Position) (r : Nat) : List HaleWord.W := (r :: p).map (BitVec.ofNat 64)

private def first : Expr := .pick .lt (.input 0) (.lit 2) (.lit 0) (.lit 1)
private def px (column : Nat) : Num :=
  .ofWord (.add (.mul (.input column) (.lit 2)) (.sub (.input 0) (.mul (.lit 2) first)))
private def py (row : Nat) : Num := .ofWord (.add (.mul (.input row) (.lit 2)) first)
private def dist (x y : Num) (cx cy : Rat) : Num :=
  .add (.mul (.sub x (.lit cx)) (.sub x (.lit cx))) (.mul (.sub y (.lit cy)) (.sub y (.lit cy)))

-- A value times the double nearest one tenth, then times ten: two
-- roundings, so most values are a little off.
private def tenths (v : Num) : Num := .mul (.mul v (.lit (HaleRound.rnd (1 / 10)))) (.lit 10)

private def rays (column row : Nat) : Shade :=
  { guards := [⟨dist (px column) (py row) 5 8, .lit 16, true, tenths (.lit 224)⟩,
               ⟨dist (px column) (py row) 10 7, .lit 25, true, tenths (.lit 96)⟩],
    fallback := tenths (.lit 16) }

private def shading : Samples := fun p r => (rays 2 1).reading (at_ p r)
private def η : Rat := 1 / 2^44

example : errs c_0_sampling_0_visibility shading 0 = false := by decide +kernel
private theorem shades : errs c_0_sampling_0_visibility shading η = true := by decide +kernel
-- The coordinates the other way round are another scene.
example : errs c_0_sampling_0_visibility (fun p r => (rays 1 2).reading (at_ p r)) η = false := by
  decide +kernel

/-- The machine value of an answer at a cell. -/
private def value : Nat → Nat → Rat := fun i =>
  observed sweep_0_0 (specOf c_0_sampling_0_visibility) shading (sweep_0_0.rows.getD i [])

-- Two workers, each a half of every cell; three, one, one and two.
private def halves : Crew :=
  ⟨4,64,128,[(List.range 64).map (⟨·,2,fun _ => 0⟩),(List.range 64).map (⟨·,2,fun _ => 0⟩)]⟩
private def thirds : Crew :=
  ⟨4,64,192,[(List.range 64).map (⟨·,1,fun _ => 0⟩),(List.range 64).map (⟨·,1,fun _ => 0⟩),
    (List.range 64).map (⟨·,2,fun _ => 0⟩)]⟩
private def rows : Crew := sweep_0_0_crew.crew 4

private def mag : Job → Nat := fun _ => 2000

-- At a scale that is not a whole number, as the mean of the draws is.
private def third : Rat := HaleRound.rnd (1 / 3)
private def budget (c : Crew) : Rat :=
  (c.shaded (Print.rounded 1 225) value).budget ((Print.rounded 1 225).tolerance η) 0
private def printedAt (c : Crew) (g : Rat) (xs : List (List Nat)) : Int :=
  (((c.shaded (Print.rounded g 225) value).jobs.filter (·.cell == 0)).zip xs |>.map fun (j,a) => (j.value a).toInt).sum
-- A cell with three draws; a job for a cell past the image; a worker with
-- a draw past the bound.
private def short : Crew :=
  ⟨4,64,128,[(List.range 64).map (⟨·,2,fun _ => 0⟩),(List.range 64).map (⟨·,1,fun _ => 0⟩)]⟩
private def outside : Crew :=
  ⟨4,64,128,[(List.range 64).map (⟨·+1,2,fun _ => 0⟩),(List.range 64).map (⟨·,2,fun _ => 0⟩)]⟩
private def wide : Crew := {halves with bound := 5}

/-- Every check below that reads the scene's values, in one declaration:
the kernel then works out each value once for all of them, not once for
each. Each is stated again, on its own, after it. -/
private theorem values :
    (nearB (rows.shaded (Print.rounded 1 225) value) sweep_0_0 value 225
      (Print.rounded 1 225) mag = true) ∧
    (nearB (halves.shaded (Print.rounded 1 225) value) sweep_0_0 value 225
      (Print.rounded 1 225) mag = true) ∧
    (nearB (thirds.shaded (Print.rounded 1 225) value) sweep_0_0 value 225
      (Print.rounded 1 225) mag = true) ∧
    (nearB (halves.shaded (Print.rounded third 225) value) sweep_0_0 value 225
      (Print.rounded third 225) mag = true) ∧
    (nearB (halves.shaded ((Print.rounded 1 225).plus 1) value) sweep_0_0 value 225
      ((Print.rounded 1 225).plus 1) mag = true) ∧
    ((rows.shaded ((Print.rounded 1 225).plus 1) value).offset (fun _ => 1) 0 = 1 ∧
      (halves.shaded ((Print.rounded 1 225).plus 1) value).offset (fun _ => 1) 0 = 2) ∧
    (budget rows < budget halves ∧ budget halves < budget thirds) ∧
    (printedAt rows third [[0,1,2,3]] = 21 ∧ printedAt halves third [[0,1],[2,3]] = 20) ∧
    (nearB (halves.shaded (Print.rounded 1 225) value) sweep_0_0 value 100
      (Print.rounded 1 225) mag = false) ∧
    (nearB (short.shaded (Print.rounded 1 225) value) sweep_0_0 value 225
      (Print.rounded 1 225) mag = false) ∧
    (nearB (outside.shaded (Print.rounded 1 225) value) sweep_0_0 value 225
      (Print.rounded 1 225) mag = false) ∧
    (nearB (halves.shaded (Print.rounded (2^61) 225) value) sweep_0_0 value 225
      (Print.rounded (2^61) 225) (fun _ => 2^62) = false) ∧
    (nearB (wide.shaded (Print.rounded 1 225) value) sweep_0_0 value 225
      (Print.rounded 1 225) mag = false) := by
  decide +kernel

-- The crews, each held to the scene: by rows, as the source does; every
-- cell in halves; one, one and two.
example : nearB (rows.shaded (Print.rounded 1 225) value) sweep_0_0 value 225
      (Print.rounded 1 225) mag = true := values.1
example :=
  rendered_shaded (c := rows) (mag := mag) c_0_sampling_0_visibility.exact (errors_checked shades)
    (rounded_close 1 225) values.1

example : nearB (halves.shaded (Print.rounded 1 225) value) sweep_0_0 value 225
      (Print.rounded 1 225) mag = true := values.2.1
example :=
  rendered_shaded (c := halves) (mag := mag) c_0_sampling_0_visibility.exact (errors_checked shades)
    (rounded_close 1 225) values.2.1

example : nearB (thirds.shaded (Print.rounded 1 225) value) sweep_0_0 value 225
      (Print.rounded 1 225) mag = true := values.2.2.1
example :=
  rendered_shaded (c := thirds) (mag := mag) c_0_sampling_0_visibility.exact (errors_checked shades)
    (rounded_close 1 225) values.2.2.1

-- At a scale that is not a whole number, as the mean of the draws is.
example : nearB (halves.shaded (Print.rounded third 225) value) sweep_0_0 value 225
      (Print.rounded third 225) mag = true := values.2.2.2.1
example :=
  rendered_shaded (c := halves) (mag := mag) c_0_sampling_0_visibility.exact (errors_checked shades)
    (rounded_close third 225) values.2.2.2.1

-- A job that adds one after it drops the fraction. The target of a cell
-- has that one once for each of its jobs: twice in halves.
example : nearB (halves.shaded ((Print.rounded 1 225).plus 1) value) sweep_0_0 value 225
      ((Print.rounded 1 225).plus 1) mag = true := values.2.2.2.2.1
example :=
  rendered_shaded (c := halves) (mag := mag) c_0_sampling_0_visibility.exact (errors_checked shades)
    (plus_close 1 (rounded_close 1 225)) values.2.2.2.2.1

example : (rows.shaded ((Print.rounded 1 225).plus 1) value).offset (fun _ => 1) 0 = 1 ∧
      (halves.shaded ((Print.rounded 1 225).plus 1) value).offset (fun _ => 1) 0 = 2 := values.2.2.2.2.2.1

-- A cell's budget grows with the number of jobs it is split into.
example : budget rows < budget halves ∧ budget halves < budget thirds := values.2.2.2.2.2.2.1

-- And the split shows. At that scale the first cell, whose four values
-- are 16, prints 21 from one job and 20 from two halves, because each
-- half drops its own fraction. Both are within budget of 64/3.
example : printedAt rows third [[0,1,2,3]] = 21 ∧ printedAt halves third [[0,1],[2,3]] = 20 := values.2.2.2.2.2.2.2.1

-- Crews the check refuses. A value bound too small for the values.
example : nearB (halves.shaded (Print.rounded 1 225) value) sweep_0_0 value 100
      (Print.rounded 1 225) mag = false := values.2.2.2.2.2.2.2.2.1

-- A cell with three draws.
example : nearB (short.shaded (Print.rounded 1 225) value) sweep_0_0 value 225
      (Print.rounded 1 225) mag = false := values.2.2.2.2.2.2.2.2.2.1

-- A job for a cell past the image.
example : nearB (outside.shaded (Print.rounded 1 225) value) sweep_0_0 value 225
      (Print.rounded 1 225) mag = false := values.2.2.2.2.2.2.2.2.2.2.1

-- A scale at which the collector's sum could wrap.
example : nearB (halves.shaded (Print.rounded (2^61) 225) value) sweep_0_0 value 225
      (Print.rounded (2^61) 225) (fun _ => 2^62) = false := values.2.2.2.2.2.2.2.2.2.2.2.1

-- A worker with a draw past the bound.
example : nearB (wide.shaded (Print.rounded 1 225) value) sweep_0_0 value 225
      (Print.rounded 1 225) mag = false := values.2.2.2.2.2.2.2.2.2.2.2.2
