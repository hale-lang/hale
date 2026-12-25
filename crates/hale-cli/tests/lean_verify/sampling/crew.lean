import Main
/- Changed crews do not share out the image, whatever the package says
   about them, and an order of steps cannot print twice or early. -/
open HaleIR.Sampling HaleIR.Sampling.Fleet

abbrev crew := sweep_0_0_crew

example : crew.partitions sweep_0_0 = true := by decide +kernel

-- one worker twice, one worker missing, a worker too many
example : Source.partitions { crew with tasks := [sweep_0_0_crew_0, sweep_0_0_crew_0] } sweep_0_0 = false := by
  decide +kernel
example : Source.partitions { crew with tasks := [sweep_0_0_crew_0] } sweep_0_0 = false := by decide +kernel
example : Source.partitions { crew with tasks := crew.tasks ++ [sweep_0_0_crew_1] } sweep_0_0 = false := by
  decide +kernel
-- a wrong cell, an early print, a late print, a smaller image
example : Source.partitions { crew with index := .arg 0 } sweep_0_0 = false := by decide +kernel
example : Source.partitions { crew with expect := 63 } sweep_0_0 = false := by decide +kernel
example : Source.partitions { crew with expect := 65 } sweep_0_0 = false := by decide +kernel
example : Source.partitions { crew with size := 63 } sweep_0_0 = false := by decide +kernel
-- a share of the draws is missing
example : Source.partitions { crew with
    tasks := [{ sweep_0_0_crew_0 with count := 3 }, sweep_0_0_crew_1] } sweep_0_0 = false := by
  decide +kernel

/- Two workers and one cell. Either may be first, and the total does not
   depend on it. -/
def one (n : Nat) : Job := ⟨0, 1, fun xs => BitVec.ofNat 64 (n * xs.getD 0 0)⟩
def pair : Crew := ⟨4, 1, 2, [[one 1], [one 10]]⟩

example : (pair.collected [⟨one 1,[3]⟩, ⟨one 10,[2]⟩]).prints = [[23]] := by decide +kernel
example : (pair.collected [⟨one 10,[2]⟩, ⟨one 1,[3]⟩]).prints = [[23]] := by decide +kernel
example : (pair.collected [⟨one 10,[2]⟩]).prints = [] := by decide +kernel

/- A message delivered twice would be counted for one that is missing. No
   reachable state has that, which is why delivery at most once is named
   as an assumption about the runtime. -/
example : ¬ ∃ s, Reaches pair s ∧ s.arrived.map Sent.job = [one 1, one 1] := by
  rintro ⟨s,run,same⟩
  have all := (complete run rfl).2 (by
    show s.arrived.length = 2
    simpa using congrArg List.length same)
  have jobs := all.2.2
  rw [same] at jobs
  have cells := (jobs.map fun j : Job => j.value [1]).mem_iff (a := 10)
  revert cells
  decide +kernel

/- A crew can finish: here the second worker is first throughout. So the
   theorems above are not about an empty set of runs. -/
example : ∃ s, Reaches pair s ∧ (pair.collected s.arrived).prints = [[23]] := by
  let a := one 1
  let b := one 10
  have s1 : Reaches pair ⟨[⟨[],[a]⟩, ⟨[2],[b]⟩],[],[]⟩ :=
    .step .start (Step.draw (a := [⟨[],[a]⟩]) (b := []) (taken := []) (by decide) (by decide))
  have s2 : Reaches pair ⟨[⟨[],[a]⟩, ⟨[],[]⟩],[⟨b,[2]⟩],[]⟩ :=
    .step s1 (Step.send (a := [⟨[],[a]⟩]) (b := []) rfl)
  have s3 : Reaches pair ⟨[⟨[3],[a]⟩, ⟨[],[]⟩],[⟨b,[2]⟩],[]⟩ :=
    .step s2 (Step.draw (a := []) (taken := []) (by decide) (by decide))
  have s4 : Reaches pair ⟨[⟨[],[]⟩, ⟨[],[]⟩],[⟨a,[3]⟩, ⟨b,[2]⟩],[]⟩ :=
    .step s3 (Step.send (a := []) rfl)
  have s5 : Reaches pair ⟨[⟨[],[]⟩, ⟨[],[]⟩],[⟨a,[3]⟩],[⟨b,[2]⟩]⟩ :=
    .step s4 (Step.deliver (f₁ := [⟨a,[3]⟩]) (f₂ := []))
  have s6 : Reaches pair ⟨[⟨[],[]⟩, ⟨[],[]⟩],[],[⟨b,[2]⟩, ⟨a,[3]⟩]⟩ :=
    .step s5 (Step.deliver (f₁ := []) (f₂ := []))
  exact ⟨_,s6,by decide +kernel⟩
