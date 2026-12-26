import Artifact

/-! The join of the two sides of a test on numbers, on states written by
hand. A word only one side writes is unknown after the join: the join
goes through, and a reading that uses the word fails. -/
open HaleRaster.Native

private def a : Arch :=
  { registers := 16, keep := [], step := fun _ _ => none, call := fun _ => none, first := 0,
    printed := fun _ => none, ready := fun _ => true }

-- One side formed an address in register 8 and the other did not.
private def taken : HaleTrace.State := {regs := [(8, .lit 4096)]}
private def fell : HaleTrace.State := {}
private def joined := joinFloat a true (.lit 0) (.lit 1) taken {open_ := false} fell {open_ := false}

example : joined.isSome = true := by decide
-- The register is a name of the join's own, which no expression of the
-- cell's inputs has.
example : (joined.map fun (s, _) => (HaleTrace.Term.expr [] (fold (s.get 8))).isNone) = some true := by
  decide
-- A register both sides leave alike keeps its word.
example : (joinFloat a true (.lit 0) (.lit 1) taken {open_ := false} taken {open_ := false}).map
    (fun (s, _) => fold (s.get 8)) = some (.lit 4096) := by decide
-- A slot of the frame that differs is gone.
example : (joinFloat a true (.lit 0) (.lit 1) {frame := [(-8, 8, .lit 1)]} {open_ := false}
    {frame := [(-8, 8, .lit 2)]} {open_ := false}).map (fun (s, _) => s.frame) = some [] := by
  decide

-- The same join come to again, as in a loop of draws: the word the first
-- left unknown is kept in register 9, and the second leaves register 8
-- unknown again. The two are different names, so nothing takes them for
-- one word.
private def again : Option HaleTrace.State := do
  let (s, _) ← joined
  let kept := s.put 9 (s.get 8)
  let (t, _) ← joinFloat a true (.lit 0) (.lit 1) (kept.put 8 (.lit 4096)) {open_ := false} kept
    {open_ := false}
  pure t
example : (again.map fun t => fold (t.get 8) == fold (t.get 9)) = some false := by decide
example : (again.map fun t => (HaleTrace.Term.expr [] (fold (t.get 9))).isNone) = some true := by decide

/-! The meet of the two sides of a test on words: what both hold. -/

-- A quiet call on one side leaves register 0 with no number there.
private def kept : Floats := {open_ := false, regs := [(0, .lit 1), (8, .lit 2)]}
private def called : Floats := {open_ := false, regs := [(8, .lit 2)], lost := [0]}
example : (Floats.meet kept called).map (fun f => (f.read 0, f.read 8)) = some (none, some (.lit 2)) := by
  decide
-- In an open reading a register that differs is lost, not the number the
-- reading began with.
example : (Floats.meet {regs := [(3, .lit 1)]} {regs := [(3, .lit 2)]}).map (·.read 3) = some none := by
  decide
-- Two sides that hold different dropped words are not joined.
example : (Floats.meet {dropped := [(1, .lit 1)]} {}).isNone = true := by decide
-- A register with lanes on one side and a number on the other: its upper
-- lane is not known after, so it has no number at all.
example : (Floats.meet {open_ := false, lanes := [(2, .num (.lit 1), .num (.lit 7))]}
    {open_ := false, regs := [(2, .lit 1)]}).map (·.read 2) = some none := by decide

/-! A slot the reading wrote does not read as its number from before. -/

-- In an open reading, two sides stored different numbers at -8, and the
-- meet keeps neither. The slot was written, so it is not the slot's
-- first number either.
private def storedOne : Floats := {frame := [(-8, .lit 1)], wrote := [(-8, 8)]}
private def storedTwo : Floats := {frame := [(-8, .lit 2)], wrote := [(-8, 8)]}
example : ((Floats.meet storedOne storedTwo).bind fun f => f.load {sp := -16} (-8)).isNone = true := by
  decide
-- A slot nothing wrote does read as its first number.
example : (({} : Floats).load {sp := -16} (-8)).isSome = true := by decide
-- The same where the integer side's slots differ: the join drops the
-- slot, and the slots both sides wrote stay written.
private def frameOne : HaleTrace.State := {sp := -16, frame := [(-8, 8, .lit 1)]}
private def frameTwo : HaleTrace.State := {sp := -16, frame := [(-8, 8, .lit 2)]}
example : ((joinFloat a true (.lit 0) (.lit 1) frameOne {wrote := [(-8, 8)]} frameTwo
    {wrote := [(-8, 8)]}).bind fun (s, f) => f.load s (-8)).isNone = true := by decide

/-! A push or a pair store is a write to the frame. -/

-- A register pushed over a stored number: the number is gone, and the
-- slot is written.
example : (({frame := [(-16, .lit 1)]} : Floats).written {sp := -32, saved := [(-16, .arg 19)]}).frame
    = [] := by decide
example : (({} : Floats).written {sp := -32, saved := [(-16, .arg 19)]}).wrote.contains (-16, 8) = true := by
  decide

/-! A worker's frame slots that are inputs of its cells have names of
their own: one below the reader's depth is not an input. -/

open HaleRaster.Crew in
example : (loop a {sp := -6000} []
    {open_ := false, frame := [(-5000, .ofWord (.arg 3)), (-16, .ofWord (.arg 4))]}).slots = [-16] := by
  decide
example : slotName (-16 - depth) ≠ slotName (-24 - depth) := by decide

/-! The upper lane of a vector register a call or the loop carries is not
known. -/

-- A scalar written in the cell has an upper lane of zero.
example : (({regs := [(8, .lit 1)]} : Floats).vread 8) = some (.num (.lit 1), .word (.lit 0)) := by
  decide
-- A call keeps its low lane only, and a scalar write gives it back.
example : ((({regs := [(8, .lit 1)]} : Floats).called [8] 32).vread 8).isNone = true := by decide
example : ((({regs := [(8, .lit 1)]} : Floats).called [8] 32).read 8) = some (.lit 1) := by decide
example : (((({regs := [(8, .lit 1)]} : Floats).called [8] 32).set 8 (.lit 2)).vread 8).isSome = true := by
  decide
-- A cell of a worker starts with the number the loop gives a kept
-- register, low lane only.
private def a8 : Arch := {a with floatKeep := [8]}
open HaleRaster.Crew in
example : ((loop a8 {sp := -64} [] {open_ := false, regs := [(8, .lit 1)]}).numbers.vread 8).isNone = true := by
  decide
open HaleRaster.Crew in
example : (loop a8 {sp := -64} [] {open_ := false, regs := [(8, .lit 1)]}).numbers.read 8 = some (.lit 1) := by
  decide
-- Two lanes written before the way back are not taken to the next cell.
open HaleRaster.Crew in
example : ((loop a8 {sp := -64} []
    (({open_ := false} : Floats).vset 8 (.num (.lit 1), .num (.lit 2)))).numbers.vread 8).isNone = true := by
  decide
-- The meet keeps what either side does not know.
example : ((Floats.meet {regs := [(8, .lit 1)], halves := [8]} {regs := [(8, .lit 1)]}).bind
    (·.vread 8)).isNone = true := by decide
-- A register one side holds as a scalar and the other only as the
-- number it was entered with: the meet keeps the number, not the upper
-- lane.
example : ((Floats.meet {regs := [(3, .entry 3)]} {}).bind (·.vread 3)).isNone = true := by decide
example : ((Floats.meet {regs := [(3, .entry 3)]} {}).bind (·.read 3)) = some (.entry 3) := by decide

-- A worker's `run` starts with the caller's d8–d15 in their low lanes:
-- `worked` enters it as `Target.entryFloats` enters `main`.
example : (({regs := [(8, .saved 8)], halves := [8]} : Floats).vread 8).isNone = true := by decide
example : (({regs := [(8, .saved 8)], halves := [8]} : Floats).read 8) = some (.saved 8) := by decide
