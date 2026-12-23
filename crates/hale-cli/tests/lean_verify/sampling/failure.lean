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
