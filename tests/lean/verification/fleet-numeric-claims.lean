import Artifact

/-! Adjusters that shade in floating point, against the exact scene of
the claims' own sweep: twelve cells of six draws, a draw of 0 to 6, and a
contribution of -15 where the draw and the region are below the band and
120 elsewhere. The source shares each cell's draws four, one and one
between three adjusters. The same jobs are checked as the source shares
them, in halves between two workers, and whole in one. -/
open HaleRaster.Numeric HaleWord HaleIR.Sampling HaleIR.Sampling.Visibility HaleIR.Sampling.Fleet

private def specOf {k : Nat} {d : Sweep k} {s : HaleIR.Body k} {c : Counts}
    (_ : Certified d s c) : HaleIR.Body k := s

private def errs {k : Nat} {d : Sweep k} {s : HaleIR.Body k} {c : Counts}
    (_ : Certified d s c) (read : Samples) (η : Rat) : Bool := errorsB d s read η

-- The inputs of a cell: the draw, then the region and the band.
private def at_ (p : Position) (r : Nat) : List HaleWord.W := (r :: p).map (BitVec.ofNat 64)

-- A value times the double nearest 1/49, then times 49. Both values come
-- out a little below their own.
private def ninths (v : Num) : Num := .mul (.mul v (.lit (HaleRound.rnd (1 / 49)))) (.lit 49)

private def paid (left right : Nat) : Shade :=
  { guards := [⟨.ofWord (.add (.input 0) (.input left)), .ofWord (.input right), false,
      ninths (.lit (-15))⟩],
    fallback := ninths (.lit 120) }

private def shading : Samples := fun p r => (paid 1 2).reading (at_ p r)
private def η : Rat := 1 / 2^44

example : errs c_0_sampling_1_visibility shading 0 = false := by decide +kernel
private theorem shades : errs c_0_sampling_1_visibility shading η = true := by decide +kernel
-- The band added to the draw instead of the region is another scene.
example : errs c_0_sampling_1_visibility (fun p r => (paid 2 1).reading (at_ p r)) η = false := by
  decide +kernel

private def value : Nat → Nat → Rat := fun i =>
  observed sweep_0_1 (specOf c_0_sampling_1_visibility) shading (sweep_0_1.rows.getD i [])

private def source : Crew := sweep_0_1_crew.crew 7
private def halves : Crew :=
  ⟨7,12,24,[(List.range 12).map (⟨·,3,fun _ => 0⟩),(List.range 12).map (⟨·,3,fun _ => 0⟩)]⟩
private def whole : Crew := ⟨7,12,12,[(List.range 12).map (⟨·,6,fun _ => 0⟩)]⟩

private def print : Print := Print.rounded 1 121
private def mag : Job → Nat := fun _ => 2000

example :=
  rendered_shaded (c := source) (mag := mag) c_0_sampling_1_visibility.exact (errors_checked shades)
    (rounded_close 1 121) (by decide +kernel)
example :=
  rendered_shaded (c := halves) (mag := mag) c_0_sampling_1_visibility.exact (errors_checked shades)
    (rounded_close 1 121) (by decide +kernel)
example :=
  rendered_shaded (c := whole) (mag := mag) c_0_sampling_1_visibility.exact (errors_checked shades)
    (rounded_close 1 121) (by decide +kernel)

-- Each job drops its own fraction. Where every draw pays 120, the exact
-- total is 720: one job prints 719, two print 718, and the source's three
-- print 717. Each is within its cell's budget, and the budgets grow in
-- the same order.
private def printedAt (c : Crew) (xs : List (List Nat)) : Int :=
  (((c.shaded print value).jobs.filter (·.cell == 0)).zip xs |>.map fun (j,a) => (j.value a).toInt).sum
example : printedAt whole [[0,1,2,3,4,5]] = 719 ∧ printedAt halves [[0,1,2],[3,4,5]] = 718 ∧
    printedAt source [[0,1,2,3],[4],[5]] = 717 := by decide +kernel
private def budget (c : Crew) : Rat := (c.shaded print value).budget (print.tolerance η) 0
example : budget whole < budget halves ∧ budget halves < budget source := by decide +kernel

/-! Crews the check refuses. -/

-- A cell with five draws.
private def short : Crew :=
  ⟨7,12,24,[(List.range 12).map (⟨·,3,fun _ => 0⟩),(List.range 12).map (⟨·,2,fun _ => 0⟩)]⟩
example : nearB (short.shaded print value) sweep_0_1 value 121 print mag = false := by decide +kernel
-- A value bound below a contribution of 120.
example : nearB (halves.shaded print value) sweep_0_1 value 100 print mag = false := by decide +kernel
-- A crew that counts one message more than it sends.
private def late : Crew := {halves with expect := 25}
example : nearB (late.shaded print value) sweep_0_1 value 121 print mag = false := by decide +kernel
