import Artifact
open HaleTrace

-- The state words of a `Window`, all in records: `active` behind the
-- receiver's pointer at 8 and `backup` behind the one at 16, each
-- with `high` at 0 and `last` at 8.
private def scope : List Cell := [(.behind 8 0), (.behind 8 8), (.behind 16 0), (.behind 16 8)]

private def patch (bs : List Nat) (at_ : Nat) (new : List Nat) : List Nat :=
  bs.take at_ ++ new ++ bs.drop (at_ + new.length)

-- What `record(x)` leaves: the larger of `active.high` and `x` in
-- both words of `active`, and `backup` as it was.
private def recorded : Option (List Pos) :=
  some [.pick .lt (.state 0) (.arg 0) (.arg 0) (.state 0),
        .pick .lt (.state 0) (.arg 0) (.arg 0) (.state 0), .state 2, .state 3]
-- What `reset()` leaves.
private def cleared : Option (List Pos) := some [.state 0, .lit 0, .state 2, .state 3]

/-! The linked methods of record.hl built for Linux x86-64, and edits
of them. The reader follows each one from its entry. None is matched
byte for byte. -/

private def recordBase := 173888
private def resetBase := 173984
private def record : List Nat := [65, 87, 65, 86, 65, 84, 83, 80, 73, 137, 244, 73, 137, 255, 72, 139, 63, 232, 170, 40, 0, 0, 72, 137, 195, 232, 18, 82, 2, 0, 73, 137, 198, 73, 139, 71, 8, 72, 139, 8, 76, 57, 225, 125, 10, 76, 137, 32, 73, 139, 71, 8, 72, 139, 8, 72, 137, 72, 8, 72, 137, 223, 232, 253, 44, 0, 0, 76, 137, 247, 72, 131, 196, 8, 91, 65, 92, 65, 94, 65, 95, 233, 202, 99, 3, 0]
private def reset : List Nat := [65, 87, 65, 86, 83, 72, 137, 251, 72, 139, 63, 232, 80, 40, 0, 0, 73, 137, 198, 232, 184, 81, 2, 0, 73, 137, 199, 72, 139, 67, 8, 72, 199, 64, 8, 0, 0, 0, 0, 76, 137, 247, 232, 177, 44, 0, 0, 76, 137, 255, 91, 65, 94, 65, 95, 233, 132, 99, 3, 0]
-- The routines a method may call, and the root panic.
private def calls : List Int := [184320, 326000, 185472, 396128]
private def linked : Runtime := ⟨0, 442848, [], []⟩
private def sysv (base : Nat) (regs : List Nat) (code : List Nat) : Option (List Pos) :=
  program .eight 7 calls scope regs (decodeSysV base linked code)

example : sysv recordBase [6] record = recorded := by decide +kernel
example : sysv resetBase [] reset = cleared := by decide +kernel

-- One obligation, whatever the instructions. These two transitions
-- are the source's: `reset` clears `active.last`, and `record` keeps
-- the larger of `active.high` and its argument in both words of
-- `active`. Each linked method realizes its transition on every run
-- replayed on a memory, under separation and the called routines'
-- contract.
private def clears (all : List W) : List W :=
  match all with
  | [x0, _, x2, x3] => [x0, 0, x2, x3]
  | _ => []
private def keepsLarger (all : List W) : List W :=
  match all with
  | [x0, _, x2, x3, x4] => [if x0.slt x4 then x4 else x0, if x0.slt x4 then x4 else x0, x2, x3]
  | _ => []

example : Realizes .eight 7 4 scope [] (decodeSysV resetBase linked reset) clears :=
  realizes_of_program (calls := calls) 4 fun _ _ => by
    conv => lhs; arg 2; cbv
    simp [run, Pos.eval, List.getD, state, scope, clears]
example : Realizes .eight 7 4 scope [6] (decodeSysV recordBase linked record) keepsLarger :=
  realizes_of_program (calls := calls) 4 fun _ _ => by
    conv => lhs; arg 2; cbv
    simp [run, Pos.eval, Rel.holds, List.getD, state, scope, keepsLarger]

-- JGE for JL: the smaller value is kept, in both words.
example : sysv recordBase [6] (patch record 43 [0x7c]) ≠ recorded := by decide +kernel
example : sysv recordBase [6] (patch record 43 [0x7c]) =
    some [.pick .lt (.state 0) (.arg 0) (.state 0) (.arg 0),
      .pick .lt (.state 0) (.arg 0) (.state 0) (.arg 0), .state 2, .state 3] := by
  decide +kernel
-- The pointer at 16 for the one at 8: the method writes `backup`.
example : sysv recordBase [6] (patch (patch record 36 [16]) 51 [16]) =
    some [.state 0, .state 1, .pick .lt (.state 2) (.arg 0) (.arg 0) (.state 2),
      .pick .lt (.state 2) (.arg 0) (.arg 0) (.state 2)] := by decide +kernel
-- The second store at offset 0: `active.last` is never written.
example : sysv recordBase [6] (patch record 58 [0]) =
    some [.pick .lt (.state 0) (.arg 0) (.arg 0) (.state 0), .state 1, .state 2, .state 3] := by
  decide +kernel
-- A store through RSI, which is no record's address.
example : sysv recordBase [6] (patch record 45 [0x4c, 0x89, 0x26]) = none := by decide +kernel
-- A store of half the word.
example : sysv recordBase [6] (patch record 45 [0x44]) = none := by decide +kernel
-- A store to the receiver's own pointer word.
example : sysv recordBase [6] (patch record 45 [0x4d, 0x89, 0x27]) = none := by decide +kernel
-- A call to a routine that is not one of the four.
example : sysv recordBase [6] (patch record 18 [171, 40, 0, 0]) = none := by decide +kernel
-- A word of `active` left out of the scope: the store to it is refused.
example : program .eight 7 calls [(.behind 8 0), (.behind 16 0), (.behind 16 8)] [6] (decodeSysV recordBase linked record) = none := by
  decide +kernel
-- The argument in a register the method was not said to take it in.
example : sysv recordBase [2] record = none := by decide +kernel

/-! The same methods built for macOS ARM64. -/

private def armRecordBase := 4294969344
private def armResetBase := 4294969444
private def armRecord : List Nat := [246, 87, 189, 169, 244, 79, 1, 169, 253, 123, 2, 169, 246, 3, 1, 170, 245, 3, 0, 170, 0, 0, 64, 249, 234, 12, 0, 148, 243, 3, 0, 170, 81, 139, 0, 148, 244, 3, 0, 170, 168, 6, 64, 249, 9, 1, 64, 249, 63, 1, 22, 235, 138, 0, 0, 84, 22, 1, 0, 249, 168, 6, 64, 249, 9, 1, 64, 249, 9, 5, 0, 249, 224, 3, 19, 170, 253, 13, 0, 148, 224, 3, 20, 170, 253, 123, 66, 169, 244, 79, 65, 169, 246, 87, 195, 168, 210, 209, 0, 20]
private def armReset : List Nat := [246, 87, 189, 169, 244, 79, 1, 169, 253, 123, 2, 169, 243, 3, 0, 170, 0, 0, 64, 249, 210, 12, 0, 148, 244, 3, 0, 170, 57, 139, 0, 148, 245, 3, 0, 170, 104, 6, 64, 249, 31, 5, 0, 249, 224, 3, 20, 170, 235, 13, 0, 148, 224, 3, 21, 170, 253, 123, 66, 169, 244, 79, 65, 169, 246, 87, 195, 168, 192, 209, 0, 20]
private def armCalls : List Int := [4294982592, 4295112036, 4294983744, 4295184296]
private def armLinked : Runtime := ⟨0, 4295219744, [], []⟩
private def arm (base : Nat) (regs : List Nat) (code : List Nat) : Option (List Pos) :=
  program .eight 0 armCalls scope regs (decodeARM base armLinked code)

example : arm armRecordBase [1] armRecord = recorded := by decide +kernel
example : arm armResetBase [] armReset = cleared := by decide +kernel

-- The same two transitions, met by methods that share no instruction
-- with the x86-64 ones.
example : Realizes .eight 0 31 scope [] (decodeARM armResetBase armLinked armReset) clears :=
  realizes_of_program (calls := armCalls) 31 fun _ _ => by
    conv => lhs; arg 2; cbv
    simp [run, Pos.eval, List.getD, state, scope, clears]
example : Realizes .eight 0 31 scope [1] (decodeARM armRecordBase armLinked armRecord) keepsLarger :=
  realizes_of_program (calls := armCalls) 31 fun _ _ => by
    conv => lhs; arg 2; cbv
    simp [run, Pos.eval, Rel.holds, List.getD, state, scope, keepsLarger]

-- B.GE for B.LT: the smaller value is kept, in both words.
example : arm armRecordBase [1] (patch armRecord 52 [0x8b]) =
    some [.pick .lt (.state 0) (.arg 0) (.state 0) (.arg 0),
      .pick .lt (.state 0) (.arg 0) (.state 0) (.arg 0), .state 2, .state 3] := by
  decide +kernel
-- The pointer at 16 for the one at 8: the method writes `backup`.
example : arm armRecordBase [1] (patch (patch armRecord 41 [0x0a]) 61 [0x0a]) =
    some [.state 0, .state 1, .pick .lt (.state 2) (.arg 0) (.arg 0) (.state 2),
      .pick .lt (.state 2) (.arg 0) (.arg 0) (.state 2)] := by decide +kernel
-- A store of half the word.
example : arm armRecordBase [1] (patch armRecord 59 [0xb9]) = none := by decide +kernel
-- A store to the receiver's own pointer word: STR X22,[X21,#8].
example : arm armRecordBase [1] (patch armRecord 56 [0xb6, 0x06, 0x00, 0xf9]) = none := by
  decide +kernel
-- The zero register stored to `active.high` in `reset`.
example : arm armResetBase [] (patch armReset 41 [0x01]) =
    some [.lit 0, .state 1, .state 2, .state 3] := by decide +kernel

/-! The analysis on trees written out by hand. The receiver arrives in
register 7 and an argument in register 6. -/

private def one : List Cell := [(.behind 8 0), (.behind 8 8)]
private def pointer : Event := .load (.plus (.arg 7) 8) 8

-- Load the record's address, store the argument to its first word.
example : update .eight 7 [] one (.step pointer (.step (.store (.read 0) 8 (.arg 6)) (.ret (.arg 0)))) {} =
    some [((.behind 8 0), .arg 6), ((.behind 8 8), .cell (.behind 8 8))] := by decide
-- Copy the first word to the second.
example : update .eight 7 [] one
    (.step pointer (.step (.load (.read 0) 8) (.step (.store (.plus (.read 0) 8) 8 (.read 1)) (.ret (.arg 0)))))
    {} = some [((.behind 8 0), .cell (.behind 8 0)), ((.behind 8 8), .cell (.behind 8 0))] := by decide
-- A load after a store sees the stored value.
example : update .eight 7 [] one
    (.step pointer (.step (.store (.read 0) 8 (.lit 5)) (.step (.load (.read 0) 8)
      (.step (.store (.plus (.read 0) 8) 8 (.read 2)) (.ret (.arg 0)))))) {} =
    some [((.behind 8 0), .lit 5), ((.behind 8 8), .lit 5)] := by decide
-- A store to the receiver's pointer word is refused.
example : update .eight 7 [] one (.step (.store (.plus (.arg 7) 8) 8 (.arg 6)) (.ret (.arg 0))) {} = none := by
  decide
-- A store through an argument is refused.
example : update .eight 7 [] one (.step (.store (.arg 6) 8 (.lit 0)) (.ret (.arg 0))) {} = none := by decide
-- A value loaded from anywhere else has no meaning, so storing it is refused.
example : update .eight 7 [] one
    (.step pointer (.step (.load (.arg 6) 8) (.step (.store (.read 0) 8 (.read 1)) (.ret (.arg 0))))) {} =
    none := by decide
-- A test of it is refused where its two outcomes leave a state word
-- with different values: nothing says which one the run took.
example : update .eight 7 [] one
    (.step pointer (.step (.load (.arg 6) 8) (.branch ⟨8, .read 1, .lit 0, .eq⟩
      (.step (.store (.read 0) 8 (.lit 1)) (.ret (.arg 0))) (.ret (.arg 0))))) {} = none := by
  decide
-- Where both outcomes leave every state word the same, the test does
-- not matter, and the method is followed whatever was compared.
example : update .eight 7 [] one
    (.step (.load (.arg 6) 8) (.branch ⟨8, .read 0, .lit 0, .eq⟩ (.ret (.arg 0)) (.ret (.arg 0)))) {} =
    some [((.behind 8 0), .cell (.behind 8 0)), ((.behind 8 8), .cell (.behind 8 8))] := by decide
example : update .eight 7 [] one
    (.step pointer (.step (.load (.arg 6) 8) (.branch ⟨8, .read 1, .lit 0, .eq⟩
      (.step (.store (.read 0) 8 (.arg 6)) (.ret (.arg 0)))
      (.step (.store (.read 0) 8 (.arg 6)) (.ret (.arg 0)))))) {} =
    some [((.behind 8 0), .arg 6), ((.behind 8 8), .cell (.behind 8 8))] := by decide
-- A pointer read as four bytes is not a pointer.
example : update .eight 7 [] one
    (.step (.load (.plus (.arg 7) 8) 4) (.step (.store (.read 0) 8 (.lit 0)) (.ret (.arg 0)))) {} = none := by
  decide
-- A four-byte store to a record word is refused.
example : update .eight 7 [] one (.step pointer (.step (.store (.read 0) 4 (.lit 0)) (.ret (.arg 0)))) {} = none := by
  decide
-- A test narrower than a word is not followed as a choice: with two
-- outcomes that differ it is refused, and with two that agree it does
-- not matter.
example : update .eight 7 [] one
    (.step pointer (.step (.load (.read 0) 8) (.branch ⟨4, .read 1, .lit 0, .eq⟩
      (.step (.store (.read 0) 8 (.lit 1)) (.ret (.arg 0))) (.ret (.arg 0))))) {} = none := by
  decide
example : update .eight 7 [] one
    (.step pointer (.step (.load (.read 0) 8) (.branch ⟨4, .read 1, .lit 0, .eq⟩ (.ret (.arg 0)) (.ret (.arg 0))))) {} =
    some [((.behind 8 0), .cell (.behind 8 0)), ((.behind 8 8), .cell (.behind 8 8))] := by decide
-- A call outside the list, a halt and an instruction the reader could not follow.
example : update .eight 7 [9] one (.step (.call 10 [] []) (.ret (.arg 0))) {} = none := by decide
example : update .eight 7 [9] one (.step (.call 9 [] []) (.ret (.arg 0))) {} =
    some [((.behind 8 0), .cell (.behind 8 0)), ((.behind 8 8), .cell (.behind 8 8))] := by decide
example : update .eight 7 [] one .halt {} = none := by decide
example : update .eight 7 [] one (.stuck 0) {} = none := by decide
-- Two sides of a test that leave different values are joined.
example : update .eight 7 [] one
    (.step pointer (.step (.load (.read 0) 8)
      (.branch ⟨8, .read 1, .arg 6, .lt⟩ (.step (.store (.read 0) 8 (.arg 6)) (.ret (.arg 0))) (.ret (.arg 0))))) {} =
    some [((.behind 8 0), .pick .lt (.cell (.behind 8 0)) (.arg 6) (.arg 6) (.cell (.behind 8 0))),
      ((.behind 8 8), .cell (.behind 8 8))] := by decide

/-! Arithmetic and conditional moves: the methods of tally.hl, whose
record has `count` at 0, `total` at 8 and `peak` at 16. -/

private def figures : List Cell := [(.behind 8 0), (.behind 8 8), (.behind 8 16)]
-- `add(x)`: one more in `count`, `x` more in `total`.
private def added : Option (List Pos) :=
  some [.off (.state 0) 1, .add (.state 1) (.arg 0), .state 2]
-- `raise(x)`: the larger of `peak` and `x`.
private def raised : Option (List Pos) :=
  some [.state 0, .state 1, .pick .le (.state 2) (.arg 0) (.arg 0) (.state 2)]

private def tallyAdd : List Nat := [65, 87, 65, 86, 65, 84, 83, 80, 72, 137, 243, 73, 137, 254, 72, 139, 63, 232, 42, 41, 0, 0, 73, 137, 199, 232, 18, 82, 2, 0, 73, 137, 196, 73, 139, 70, 8, 72, 1, 88, 8, 73, 139, 70, 8, 72, 255, 0, 76, 137, 255, 232, 136, 45, 0, 0, 76, 137, 231, 72, 131, 196, 8, 91, 65, 92, 65, 94, 65, 95, 233, 213, 99, 3, 0, 204, 204, 204, 204, 204]
private def tallyRaise : List Nat := [65, 87, 65, 86, 65, 84, 83, 80, 72, 137, 243, 73, 137, 254, 72, 139, 63, 232, 218, 40, 0, 0, 73, 137, 199, 232, 194, 81, 2, 0, 73, 137, 196, 73, 139, 70, 8, 72, 139, 72, 16, 72, 57, 217, 72, 15, 79, 217, 72, 137, 88, 16, 76, 137, 255, 232, 52, 45, 0, 0, 76, 137, 231, 72, 131, 196, 8, 91, 65, 92, 65, 94, 65, 95, 233, 129, 99, 3, 0, 204]
private def tallyCalls : List Int := [184256, 185408, 325808, 395936]
private def tallyLinked : Runtime := ⟨0, 442656, [], []⟩
private def tally (base : Nat) (code : List Nat) : Option (List Pos) :=
  program .eight 7 tallyCalls figures [6] (decodeSysV base tallyLinked code)

-- ADD of a register to a word, INC of a word, and CMOVG.
example : tally 173696 tallyAdd = added := by decide +kernel
example : tally 173776 tallyRaise = raised := by decide +kernel
-- `raise` keeps the larger of `peak` and its argument. The x86-64
-- method chooses with a conditional move and has no branch. It meets
-- the same kind of obligation as the branching `record` above.
private def raises (all : List W) : List W :=
  match all with
  | [x0, x1, x2, x3] => [x0, x1, if x2.sle x3 then x3 else x2]
  | _ => []
example : Realizes .eight 7 4 figures [6] (decodeSysV 173776 tallyLinked tallyRaise) raises :=
  realizes_of_program (calls := tallyCalls) 4 fun _ _ => by
    conv => lhs; arg 2; cbv
    simp [run, Pos.eval, Rel.holds, List.getD, state, figures, raises]
-- DEC for INC: `count` goes down.
example : tally 173696 (patch tallyAdd 47 [0x08]) =
    some [.off (.state 0) (-1), .add (.state 1) (.arg 0), .state 2] := by decide +kernel
-- SUB for ADD.
example : tally 173696 (patch tallyAdd 38 [0x29]) =
    some [.off (.state 0) 1, .sub (.state 1) (.arg 0), .state 2] := by decide +kernel
-- CMOVL for CMOVG: the smaller of the two.
example : tally 173776 (patch tallyRaise 46 [0x4c]) =
    some [.state 0, .state 1, .pick .lt (.state 2) (.arg 0) (.state 2) (.arg 0)] := by
  decide +kernel
-- An unsigned condition, CMOVA, is not read.
example : tally 173776 (patch tallyRaise 46 [0x47]) = none := by decide +kernel

private def armTallyAdd : List Nat := [246, 87, 189, 169, 244, 79, 1, 169, 253, 123, 2, 169, 243, 3, 1, 170, 244, 3, 0, 170, 0, 0, 64, 249, 218, 12, 0, 148, 245, 3, 0, 170, 65, 139, 0, 148, 246, 3, 0, 170, 136, 6, 64, 249, 9, 5, 64, 249, 41, 1, 19, 139, 9, 5, 0, 249, 136, 6, 64, 249, 9, 1, 64, 249, 41, 5, 0, 145, 9, 1, 0, 249, 224, 3, 21, 170, 237, 13, 0, 148, 224, 3, 22, 170, 253, 123, 66, 169, 244, 79, 65, 169, 246, 87, 195, 168, 194, 209, 0, 20]
private def armTallyRaise : List Nat := [246, 87, 189, 169, 244, 79, 1, 169, 253, 123, 2, 169, 243, 3, 1, 170, 244, 3, 0, 170, 0, 0, 64, 249, 193, 12, 0, 148, 245, 3, 0, 170, 40, 139, 0, 148, 246, 3, 0, 170, 136, 6, 64, 249, 9, 9, 64, 249, 63, 1, 19, 235, 41, 193, 147, 154, 9, 9, 0, 249, 224, 3, 21, 170, 215, 13, 0, 148, 224, 3, 22, 170, 253, 123, 66, 169, 244, 79, 65, 169, 246, 87, 195, 168, 172, 209, 0, 20]
private def armTallyCalls : List Int := [4294982528, 4294983680, 4295111972, 4295184232]
private def armTallyLinked : Runtime := ⟨0, 4295219680, [], []⟩
private def armTally (base : Nat) (code : List Nat) : Option (List Pos) :=
  program .eight 0 armTallyCalls figures [1] (decodeARM base armTallyLinked code)

-- ADD of two registers, ADD of a literal, and CSEL.
example : armTally 4294969344 armTallyAdd = added := by decide +kernel
example : armTally 4294969444 armTallyRaise = raised := by decide +kernel
example : Realizes .eight 0 31 figures [1] (decodeARM 4294969444 armTallyLinked armTallyRaise) raises :=
  realizes_of_program (calls := armTallyCalls) 31 fun _ _ => by
    conv => lhs; arg 2; cbv
    simp [run, Pos.eval, Rel.holds, List.getD, state, figures, raises]
-- SUB for the ADD of 1.
example : armTally 4294969344 (patch armTallyAdd 67 [0xd1]) =
    some [.off (.state 0) (-1), .add (.state 1) (.arg 0), .state 2] := by decide +kernel
-- CSEL on LT for GT.
example : armTally 4294969444 (patch armTallyRaise 53 [0xb1]) =
    some [.state 0, .state 1, .pick .lt (.state 2) (.arg 0) (.state 2) (.arg 0)] := by
  decide +kernel
-- An unsigned condition, HI, is not read.
example : armTally 4294969444 (patch armTallyRaise 53 [0x81]) = none := by decide +kernel

-- A word read, changed and written back by one instruction.
example : update .eight 7 [] one
    (.step pointer (.step (.load (.read 0) 8)
      (.step (.store (.read 0) 8 (.add (.read 1) (.arg 6))) (.ret (.arg 0))))) {} =
    some [((.behind 8 0), .add (.cell (.behind 8 0)) (.arg 6)), ((.behind 8 8), .cell (.behind 8 8))] := by decide
-- A sum with a value that was not followed is refused.
example : update .eight 7 [] one
    (.step pointer (.step (.load (.arg 6) 8)
      (.step (.store (.read 0) 8 (.add (.read 1) (.lit 1))) (.ret (.arg 0))))) {} = none := by decide
-- A choice by a comparison narrower than a word is refused.
example : update .eight 7 [] one
    (.step pointer (.step (.store (.read 0) 8 (.pick 4 .eq (.arg 6) (.lit 0) (.lit 1) (.lit 2))) (.ret (.arg 0))))
    {} = none := by decide
-- The receiver's address is a value like any other register's, and the
-- program has no position for it.
example : program .eight 7 [] one [6]
    (.step pointer (.step (.store (.read 0) 8 (.plus (.arg 7) 8)) (.ret (.arg 0)))) = none := by decide

/-! The readers on a few instructions written out by hand. -/

private def words (ws : List Nat) : List Nat :=
  ws.flatMap fun w => [w % 256, w / 256 % 256, w / 65536 % 256, w / 16777216]
private def stores : Tree → List (Term × Term)
  | .step (.store a _ v) rest => (a, v) :: stores rest
  | .step _ rest => stores rest
  | _ => []
private def ends : Tree → Nat × Nat
  | .step _ rest => ends rest
  | .branch _ a b => ((ends a).1 + (ends b).1, (ends a).2 + (ends b).2)
  | .ret _ => (1, 0)
  | _ => (0, 1)
private def bare : Runtime := ⟨0, 0, [], []⟩

-- ARM64. ADD X9,X1,X2,LSL #1 then STR X9,[X0]: a register shifted left
-- by one is that register added to itself.
example : stores (decodeARM 0 bare (words [0x8b020429, 0xf9000009, 0xd65f03c0])) =
    [(.arg 0, .add (.arg 1) (.add (.arg 2) (.arg 2)))] := by decide +kernel
-- A shift by two is that register added four times. A shift by four
-- is the shift, and an arithmetic shift is read; reserved shift=3 is not read.
example : stores (decodeARM 0 bare (words [0x8b020829, 0xf9000009, 0xd65f03c0])) =
    [(.arg 0, .add (.arg 1) (.add (.add (.arg 2) (.arg 2)) (.add (.arg 2) (.arg 2))))] := by
  decide +kernel
example : stores (decodeARM 0 bare (words [0x8b021029, 0xf9000009, 0xd65f03c0])) =
    [(.arg 0, .add (.arg 1) (.shl (.arg 2) 4))] := by decide +kernel
example : stores (decodeARM 0 bare (words [0x8b821029, 0xf9000009, 0xd65f03c0])) =
    [(.arg 0, .add (.arg 1) ((Term.arg 2).ashr 4))] := by decide +kernel
example : ends (decodeARM 0 bare (words [0x8bc21029, 0xf9000009, 0xd65f03c0])) = (0, 1) := by
  decide +kernel
-- CMP X1,X2 then CSEL X9,X1,X2,GT: the larger of the two.
example : stores (decodeARM 0 bare (words [0xeb02003f, 0x9a82c029, 0xf9000009, 0xd65f03c0])) =
    [(.arg 0, .pick 8 .le (.arg 1) (.arg 2) (.arg 2) (.arg 1))] := by decide +kernel
-- x86-64. MOV RAX,[R12+8] then ADD [RAX],RSI: R12 is a base register,
-- and an addition to a word in memory is a load and a store of it.
example : stores (decodeSysV 0 bare [0x49, 0x8b, 0x44, 0x24, 0x08, 0x48, 0x01, 0x30, 0xc3]) =
    [(.read 0, .add (.read 1) (.arg 6))] := by decide +kernel
-- CMP [RDI],RSI then CMOVG RSI,RDX and a store of RSI: the word in
-- memory is loaded for the compare.
example : stores (decodeSysV 0 bare
    [0x48, 0x39, 0x37, 0x48, 0x0f, 0x4f, 0xf2, 0x48, 0x89, 0x37, 0xc3]) =
    [(.arg 7, .pick 8 .le (.read 0) (.arg 6) (.arg 6) (.arg 2))] := by decide +kernel
-- IMUL RSI,RDX is read as a product. A product stored to a state word
-- is still refused: the transitions followed here add, subtract and
-- choose.
example : ends (decodeSysV 0 bare [0x48, 0x0f, 0xaf, 0xf2, 0xc3]) = (1, 0) := by decide +kernel
example : update .eight 7 [] one
    (.step pointer (.step (.store (.read 0) 8 (.mul (.arg 6) (.arg 2))) (.ret (.arg 0)))) {} =
    none := by decide

-- The premises can hold. A receiver at 4096 whose pointers at 8 and 16
-- hold 8192 and 12288: the four record words and the two pointer words
-- share no byte.
private def laid : Mem := fun a => if a = 4105 then 0x20 else if a = 4113 then 0x30 else 0
example : laid.word 4104 = 8192 ∧ laid.word 4112 = 12288 := by decide +kernel
example : Sep .eight 4096 laid scope := ⟨by decide +kernel, by decide +kernel⟩
-- They fail when both pointers hold one address.
private def shared : Mem := fun a => if a = 4105 then 0x20 else if a = 4113 then 0x20 else 0
example : ¬ Sep .eight 4096 shared scope := fun h =>
  absurd (h.cells (.behind 8 0) (by decide) (.behind 16 0) (by decide) (by decide)) (by decide +kernel)

-- Memory: a stored word is read back, and a word eight bytes away is kept.
example (m : Mem) (a v : W) : (m.write a 8 v).word a = v := Mem.word_write m a v
example (m : Mem) (a v : W) : (m.write a 8 v).word (a + 8) = m.word (a + 8) :=
  Mem.word_write_apart m v ⟨by bv_omega, by bv_omega⟩
-- A four-byte pointer that ends where the stored word begins is kept.
-- An eight-byte one there would not be: it takes in half the word.
example (m : Mem) (a v : W) : (m.write a 8 v).pointer .four (a - 4) = m.pointer .four (a - 4) :=
  Mem.pointer_write_apart m .four v ⟨by bv_omega, by simp only [Pointer.bytes]; bv_omega⟩
example : ¬ apartP .eight (4096 : W) 4092 := by decide
-- At eight bytes the pointer is the word, and apart means what it did.
example (m : Mem) (a : W) : m.pointer .eight a = m.word a := Mem.pointer_eight m a
example (a q : W) : apartP .eight a q ↔ apartW a q := Iff.rfl
example : apartP .four (4096 : W) 4092 := by decide

/-! State in the receiver's own words beside a record: a count at 24
in the receiver, and a record behind the pointer at 8. -/

private def mixed : List Cell := [.direct 24, .behind 8 0]

-- Count up in place: a load and a store of the receiver's own word.
example : update .eight 7 [] mixed
    (.step (.load (.plus (.arg 7) 24) 8)
      (.step (.store (.plus (.arg 7) 24) 8 (.plus (.read 0) 1)) (.ret (.arg 0)))) {} =
    some [(.direct 24, .off (.cell (.direct 24)) 1), (.behind 8 0, .cell (.behind 8 0))] := by
  decide
-- Copy the receiver's word into the record.
example : update .eight 7 [] mixed
    (.step (.load (.plus (.arg 7) 24) 8) (.step pointer (.step (.store (.read 1) 8 (.read 0)) (.ret (.arg 0)))))
    {} = some [(.direct 24, .cell (.direct 24)), (.behind 8 0, .cell (.direct 24))] := by decide
-- A store to a word of the receiver that is no state word is refused,
-- and so is one to the pointer.
example : update .eight 7 [] mixed (.step (.store (.plus (.arg 7) 32) 8 (.lit 0)) (.ret (.arg 0))) {} = none := by
  decide
example : update .eight 7 [] mixed (.step (.store (.plus (.arg 7) 8) 8 (.lit 0)) (.ret (.arg 0))) {} = none := by
  decide
-- The receiver's word and the record's word, by position.
example : program .eight 7 [] mixed [6]
    (.step pointer (.step (.store (.read 0) 8 (.arg 6))
      (.step (.store (.plus (.arg 7) 24) 8 (.lit 0)) (.ret (.arg 0))))) =
    some [.lit 0, .arg 0] := by decide
-- Separation for the two: the receiver at 4096 with its record at 8192.
example : Sep .eight 4096 laid mixed := ⟨by decide +kernel, by decide +kernel⟩

-- ARM64. LDP X8,X9,[X0,#8] then STR X9,[X8]: a pair loaded through a
-- register is two loads, the first at the lower address.
example : stores (decodeARM 0 bare (words [0xa940a408, 0xf9000109, 0xd65f03c0])) =
    [(.read 0, .read 1)] := by decide +kernel
-- The same pair into the record behind the pointer at 8, from the
-- receiver's word at 16: the receiver's word is copied to the record.
example : program .eight 0 [] [.direct 16, .behind 8 0] []
    (decodeARM 0 bare (words [0xa940a408, 0xf9000109, 0xd65f03c0])) =
    some [.state 0, .state 0] := by decide +kernel

/-! Four-byte pointers, as a target with 32-bit addresses has them. A
state word is eight bytes there too. Nothing links such a target's
methods yet: these hold the proof itself to that width. -/

private def narrow : Tree :=
  .step (.load (.plus (.arg 0) 8) 4) (.step (.store (.read 0) 8 (.arg 1)) (.ret (.arg 0)))
private def whole : Tree :=
  .step (.load (.plus (.arg 0) 8) 8) (.step (.store (.read 0) 8 (.arg 1)) (.ret (.arg 0)))
-- A four-byte load of the receiver's pointer is the record's address.
example : update .four 0 [] one narrow {} =
    some [(.behind 8 0, .arg 1), (.behind 8 8, .cell (.behind 8 8))] := by decide
-- Each width refuses the other's load. Half of an eight-byte pointer
-- is no address, and eight bytes at a four-byte pointer take in
-- whatever follows it.
example : update .eight 0 [] one narrow {} = none := by decide
example : update .four 0 [] one whole {} = none := by decide
-- A four-byte load of a state word is not that word's value.
example : update .four 0 [] [.direct 16, .behind 8 0]
    (.step (.load (.plus (.arg 0) 8) 4) (.step (.load (.plus (.arg 0) 16) 4)
      (.step (.store (.read 0) 8 (.read 1)) (.ret (.arg 0))))) {} = none := by decide
-- The obligation at that width, met by the same route.
private def narrowCode : Option (List Pos) := program .four 0 [] one [1] narrow
private theorem narrowUpdate (x0 x1 x2 : W) : run 2 narrowCode [x0, x1, x2] = some [x2, x1] := by
  conv => lhs; arg 2; cbv
  simp [run, Pos.eval, List.getD]
example : Realizes .four 0 31 one [1] narrow
    (fun all => match all with | [_, b, x] => [x, b] | _ => []) :=
  realizes_of_program (calls := []) 31 fun _ _ => narrowUpdate _ _ _

-- Its premises can hold where the wider ones could not be stated: a
-- receiver at 4096 with two pointers side by side at 8 and 12, holding
-- 8192 and 12288. Read as eight bytes, the first takes in the second.
private def tight : Mem := fun a => if a = 4105 then 0x20 else if a = 4109 then 0x30 else 0
private def pair : List Cell := [.behind 8 0, .behind 12 0]
example : tight.pointer .four 4104 = 8192 ∧ tight.pointer .four 4108 = 12288 := by decide +kernel
example : tight.pointer .eight 4104 ≠ 8192 := by decide +kernel
example : Sep .four 4096 tight pair := ⟨by decide +kernel, by decide +kernel⟩

/-! A method of a child locus, in its parent's words. The parent keeps
a word of its own at 16 and points, at 8, to a child whose word is at 8
in the child. The child's method keeps the larger of its word and its
argument, and is read with the child as its receiver. -/

private def parent : List Cell := [.direct 16, .behind 8 8]
private def childOwn : List Cell := [.direct 8]
private def keep : Tree :=
  .step (.load (.plus (.arg 0) 8) 8)
    (.branch ⟨8, .read 0, .arg 1, .lt⟩
      (.step (.store (.plus (.arg 0) 8) 8 (.arg 1)) (.ret (.arg 0))) (.ret (.arg 0)))
-- The child's word is the parent's second: `under 2 [1]`.
private def keepCode : Option (List Pos) := under 2 [1] (program .eight 0 [] childOwn [1] keep)
example : keepCode = some [.state 0, .pick .lt (.state 1) (.arg 0) (.arg 0) (.state 1)] := by
  decide +kernel
private theorem keepUpdate (x0 x1 x2 : W) :
    run 2 keepCode [x0, x1, x2] = some [x0, if x1.slt x2 then x2 else x1] := by
  conv => lhs; arg 2; cbv
  simp [run, Pos.eval, Rel.holds, List.getD]
-- The obligation to the parent: its own word stays, the child's takes
-- the larger value.
example : RealizesUnder .eight 8 parent 0 31 [1] keep
    (fun all => match all with | [a, b, x] => [a, if b.slt x then x else b] | _ => []) :=
  realizes_under_of_program 31 (scalar_of_direct (by decide)) (by decide) (by decide)
    fun _ _ _ => keepUpdate _ _ _
-- The positions have to be the parent's. The child's word is not the
-- parent's first, and not behind another pointer.
example : childOwn.map (Cell.lifted 8) ≠ [0].map fun j => parent[j]? := by decide
example : childOwn.map (Cell.lifted 24) ≠ [1].map fun j => parent[j]? := by decide
-- A child that keeps a record of its own is not read this way.
example : direct [.behind 8 0] = false := by decide
-- A position the child does not have is no word of the parent's.
example : (Pos.state 0).under [1] = .state 1 := by decide
example : (Pos.state 3).under [1] = .lit 0 := by decide
-- A parent that names one word twice cannot tell them apart.
example : ¬ [Cell.direct 16, .direct 16].Nodup := by decide

/-! A method that keeps a word in its frame across calls. This is
`Gauge.record` of the parent-and-child program built for Linux x86-64:
it pushes RAX to align its stack, then stores the caller's arena in
that word, makes five more calls and loads it back. -/

private def spills : List Nat := [85,65,87,65,86,65,85,65,84,83,80,73,137,244,72,137,251,72,139,63,232,231,40,0,0,73,137,198,232,207,81,2,0,72,137,4,36,76,137,247,232,179,99,3,0,72,139,59,232,203,40,0,0,73,137,197,232,179,81,2,0,72,137,197,76,139,123,8,76,137,239,232,148,99,3,0,77,57,103,8,125,4,77,137,103,8,76,137,239,232,34,45,0,0,72,137,239,232,122,99,3,0,72,139,67,8,72,139,64,8,72,137,67,16,76,137,247,232,6,45,0,0,72,139,60,36,72,131,196,8,91,65,92,65,93,65,94,65,95,93,233,79,99,3,0]
private def arena : List Int := [184960, 186112, 326512, 396640]
-- Told that the arena routines take their arguments in registers, the
-- reader follows both paths to a return, and the method keeps the
-- larger value in the child's word and copies it to the parent's.
example : ends (followSysV 174464 [443360] arena spills) = (2, 0) := by decide +kernel
example : program .eight 7 arena parent [6] (followSysV 174464 [443360] arena spills) =
    some [.pick .lt (.state 1) (.arg 0) (.arg 0) (.state 1),
          .pick .lt (.state 1) (.arg 0) (.arg 0) (.state 1)] := by decide +kernel
-- Not told, it cannot say the frame word survived, and neither path
-- is followed to its end.
example : ends (readSysV 174464 [443360] spills) = (0, 2) := by decide +kernel
-- Told of only some of them, the same.
example : ends (followSysV 174464 [443360] [184960, 186112] spills) = (0, 2) := by decide +kernel
-- A frame address handed to a call ends the frame's privacy for good:
-- lea rdi,[rsp]; call; then a load of the word is not followed, even
-- though the callee is one of the quiet routines.
-- push rax; mov [rsp],rsi; lea rdi,[rsp]; call +0; mov rax,[rsp]; add rsp,8; ret
private def handed : List Nat :=
  [0x50, 0x48,0x89,0x34,0x24, 0x48,0x8d,0x3c,0x24, 0xe8,0,0,0,0, 0x48,0x8b,0x04,0x24,
   0x48,0x83,0xc4,0x08, 0xc3]
example : ends (followSysV 0 [] [14] handed) = (0, 1) := by decide +kernel
-- The same code without the address passed keeps the word.
-- push rax; mov [rsp],rsi; nop x4; call +0; mov rax,[rsp]; add rsp,8; ret
private def kept : List Nat :=
  [0x50, 0x48,0x89,0x34,0x24, 0x90,0x90,0x90,0x90, 0xe8,0,0,0,0, 0x48,0x8b,0x04,0x24,
   0x48,0x83,0xc4,0x08, 0xc3]
example : ends (followSysV 0 [] [14] kept) = (1, 0) := by decide +kernel
