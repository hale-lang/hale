import Proofs
open HaleIR.Sampling HaleIR.Sampling.Host

-- A stateful driver accepts exactly n calls. On the next call it
-- changes its state and reports the error before accepting an event.
def stopAt (n : Nat) : Driver Nat String := fun i _ =>
  if i = n then .error ("device", i + 1000) else .ok (fun _ => i + 1)

def observe (n : Nat) (answers : List Nat) :=
  Host.run (stopAt n) 0 (schedule sweep_1_1 (fun _ => answers))

def ones : List Nat := [1,1,1,1,1]
def title : List Event := [.line "Levels"]
def batch : List Event := List.replicate 5 (.draw 7 1)

def attempt (answers : List Nat) := Command.events sweep_1_1_source (fun _ => answers)

#guard decide (attempt ones = some
  (title ++ batch ++ [.line "-15"] ++ batch ++ [.line "25"] ++ batch ++ [.line "25"]))
#guard decide (attempt [1,1,1,1,7] = none)
#guard decide (attempt [1,1,1,1] = none)
#guard decide (attempt [1,1,1,1,1,1] = none)

#guard decide (observe 0 ones = ⟨[], 1000, some (.line "Levels","device")⟩)
#guard decide (observe 3 ones =
  ⟨title ++ [.draw 7 1, .draw 7 1], 1003, some (.draw 7,"device")⟩)
-- The failed draw has no returned answer. Its putative value and
-- all later answers have no effect on the failure observation.
#guard decide (observe 3 [1,1,6,0,2] = observe 3 ones)
#guard decide (observe 6 ones = ⟨title ++ batch, 1006, some (.line "-15","device")⟩)
#guard decide (observe 7 ones =
  ⟨title ++ batch ++ [.line "-15"], 1007, some (.draw 7,"device")⟩)
#guard decide (observe 18 ones =
  ⟨title ++ batch ++ [.line "-15"] ++ batch ++ [.line "25"] ++ batch,
    1018, some (.line "25","device")⟩)
#guard decide (observe 19 ones =
  ⟨title ++ batch ++ [.line "-15"] ++ batch ++ [.line "25"] ++ batch ++ [.line "25"],
    19, none⟩)

open HaleIR.Sampling.Recording
#guard parse "-15" == some (-15)
#guard parse "0" == some 0
#guard parse "-9223372036854775808" == some (-9223372036854775808)
#guard parse "07" == none
#guard parse "-0" == none
#guard parse "+5" == none
#guard parse "5a" == none

-- A valid selected row cannot excuse malformed data elsewhere, even
-- in a different frame. The header remains free-form text.
def rowsWith (last : String) : Outcome Nat String :=
  ⟨[.line "demo", .line "7", .line last], 0, none⟩

def selected (last : String) :=
  decode ["demo"] [[0],[1]] 1 2 [rowsWith "-4", rowsWith last] [0]
#guard selected "22" == some 7
#guard selected "broken" == none
#guard selected "04" == none
#guard selected "-0" == none

-- A second invocation starts in the state left by the first. The
-- first coordinate changes from -15 to 25, for mean (25 - 15)/10.
def both : Tape := fun _ => ones ++ List.replicate 5 0
def framesUntil (n : Nat) := record sweep_1_1 (stopAt n) 0 2 both
def reading := decode ["Levels"] sweep_1_1.rows 5 2 (σ := Nat) (ε := String)

#guard reading (framesUntil 38) [0] == some 1
#guard reading (framesUntil 38) [1] == some 5
#guard reading (framesUntil 38) [3] == none
#guard reading ((framesUntil 38).take 1) [0] == none
#guard decode ["Wrong"] sweep_1_1.rows 5 2 (framesUntil 38) [0] == none
#guard (framesUntil 6).length == 1
#guard decide ((framesUntil 19).drop 1 = [⟨[], 1019, some (.line "Levels","device")⟩])
#guard reading (framesUntil 19) [0] == none
-- A refusal on the last line also invalidates earlier coordinates.
#guard reading (framesUntil 37) [0] == none
#guard decode ["Levels"] sweep_1_1.rows 5 0 ([] : List (Outcome Nat String)) [0] == none
#guard decode [] [[0]] 1 2
  ([⟨[.line "9223372036854775807"],0,none⟩, ⟨[.line "3"],0,none⟩] :
    List (Outcome Nat String)) [0] == some 4611686018427387905
