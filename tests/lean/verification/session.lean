import Artifact
open HaleTrace

-- The linked wrapper of the keyed handler in session.hl, built for
-- Linux x86-64, and edits of it. The interpreter follows each one from
-- its entry. None is matched byte for byte.
private def wrapperBase := 172800
private def wrapper : List Nat := [65, 87, 65, 86, 83, 72, 131, 236, 16, 72, 137, 251, 72, 139, 63, 232, 236, 49, 0, 0, 73, 137, 199, 232, 84, 91, 2, 0, 73, 137, 198, 72, 131, 123, 32, 0, 117, 93, 128, 123, 8, 1, 116, 87, 72, 141, 5, 241, 105, 8, 0, 131, 56, 0, 116, 8, 72, 137, 223, 232, 192, 130, 5, 0, 72, 199, 68, 36, 8, 7, 0, 0, 0, 72, 139, 61, 224, 47, 6, 0, 72, 199, 4, 36, 0, 0, 0, 0, 72, 141, 53, 132, 170, 254, 255, 76, 141, 5, 74, 244, 255, 255, 72, 141, 84, 36, 8, 185, 8, 0, 0, 0, 65, 185, 7, 0, 0, 0, 232, 181, 196, 1, 0, 133, 192, 116, 80, 198, 67, 8, 1, 76, 137, 255, 232, 245, 53, 0, 0, 76, 137, 247, 232, 205, 108, 3, 0, 72, 139, 67, 48, 72, 133, 192, 116, 41, 72, 131, 248, 2, 117, 27, 72, 131, 187, 128, 0, 0, 0, 0, 116, 17, 72, 131, 123, 112, 0, 117, 10, 72, 137, 223, 232, 85, 213, 1, 0, 235, 8, 72, 137, 223, 232, 43, 245, 255, 255, 72, 131, 196, 16, 91, 65, 94, 65, 95, 195, 72, 141, 21, 123, 139, 254, 255, 49, 255, 49, 246, 232, 1, 35, 4, 0]

-- The dispatch routine, the root panic, the other routines the wrapper
-- calls and the address of the reply subject.
private def linked : Runtime :=
  ⟨288816, 444128, [185600, 327280, 534016, 186752, 397408, 293136, 170224], [85475]⟩

private def patch (bs : List Nat) (at_ : Nat) (new : List Nat) : List Nat :=
  bs.take at_ ++ new ++ bs.drop (at_ + new.length)

private def leaves : Tree → Nat × Nat × Nat
  | .step _ r => leaves r
  | .branch _ a b =>
    let (x,y,z) := leaves a
    let (u,v,w) := leaves b
    (x+u,y+v,z+w)
  | .ret => (1,0,0)
  | .halt => (0,1,0)
  | .stuck _ => (0,0,1)

-- Twenty paths return, two end in the root panic and none is stuck.
example : leaves (decode wrapperBase linked wrapper) = (20,2,0) := by decide +kernel
example : session wrapperBase linked 8 7 wrapper = some ⟨8,7,7⟩ := by decide +kernel

-- Publishes when the marker is already set: JE at 42 becomes JNE.
example : session wrapperBase linked 8 7 (patch wrapper 42 [0x75]) = none := by decide +kernel
-- Never stores the marker.
example : session wrapperBase linked 8 7 (patch wrapper 127 [0x90,0x90,0x90,0x90]) = none := by
  decide +kernel
-- Stores the marker after a failed publication: the JE at 125 falls through.
example : session wrapperBase linked 8 7 (patch wrapper 125 [0x74,0x00]) = none := by
  decide +kernel
-- Clears the marker in place of setting it.
example : session wrapperBase linked 8 7 (patch wrapper 130 [0]) = none := by decide +kernel
-- A second publication where the reclaim call was. The edited wrapper
-- is still followed to the end on every path.
example : leaves (decode wrapperBase linked (patch wrapper 192 [0xe8,0x6b,0xc4,0x01,0x00])) =
    (20,2,0) := by decide +kernel
example : session wrapperBase linked 8 7 (patch wrapper 192 [0xe8,0x6b,0xc4,0x01,0x00]) = none := by
  decide +kernel
-- Another payload.
example : session wrapperBase linked 8 7 (patch wrapper 69 [8]) = none := by decide +kernel
-- Another key.
example : session wrapperBase linked 8 7 (patch wrapper 114 [9]) = none := by decide +kernel
-- A call to a routine the check does not know.
example : session wrapperBase linked 8 7 (patch wrapper 59 [0xe8,0,0,0,0]) = none := by
  decide +kernel
-- The marker at another offset.
example : session wrapperBase linked 16 7 wrapper = none := by decide +kernel
-- A subject that is not the reply's.
example : session wrapperBase ⟨288816, 444128, linked.other, [85476]⟩ 8 7 wrapper = none := by
  decide +kernel
-- An instruction outside the set leaves a path stuck.
example : session wrapperBase linked 8 7 (patch wrapper 9 [0x48,0x0f,0xaf]) = none := by
  decide +kernel
