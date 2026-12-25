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
