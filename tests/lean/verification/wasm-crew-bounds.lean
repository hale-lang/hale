import Artifact

/-! Addresses the Wasm crew reader forms, on words written by hand. A
32-bit sum wraps, so an address that a sum could take past 2^32 has no
reading. -/
open HaleRaster.Crew.Linear

-- Twice 2^31 taken from an address of the data: the machine is back at
-- 1024, and the reading has no address for it.
example : ((binary 0x6b (.image 1024) (.lit (2^31))).bind fun a =>
    binary 0x6b a (.lit (2^31))).isNone = true := by decide
-- A small distance is read.
example : (binary 0x6a (.image 1024) (.lit 16)) = some (.image 1040) := by decide
-- From a block: a distance of 2^24 or more is refused.
example : (binary 0x6a (.arg 700) (.lit (2^24))).isNone = true := by decide
example : (binary 0x6a (.arg 700) (.lit 8)).isSome = true := by decide

/-! Each write `main` makes lies in its own region. -/

-- A block of 64 bytes: its last word is written, the word past it is not.
private def one : Launch := {blocks := 1, sizes := [64]}
example : (one.write 0 56 8 (some (.lit 1))).isSome = true := by decide
example : (one.write 0 60 8 (some (.lit 1))).isNone = true := by decide
example : (one.write 0 (-8) 8 (some (.lit 1))).isNone = true := by decide
-- A block the reading has no size for has no room.
example : (one.write 1 0 8 (some (.lit 1))).isNone = true := by decide
-- The frame of a function that took 32 bytes: a memset of its 32 bytes
-- is in it, one that runs past its top or below its stack pointer is not.
example : inFrame {sp := -32} (-32) 32 = true := by decide
example : inFrame {sp := -32} (-16) 24 = false := by decide
example : inFrame {sp := -32} (-40) 8 = false := by decide
-- The stack starts at 1168, with data from 1024 to 1040: a store below
-- the data, or after it and below the stack, is in static memory; one
-- over the data, at or past the stack's start, or below zero is not.
private def layout : Starts :=
  {allocate := [], pool := 0, fill := 0, copy := 0, register := 0, drain := 0, quiet := [],
   data := [(1024, 16, 0)], static := 1168}
example : layout.storable 1000 8 = true := by decide
example : layout.storable 1040 8 = true := by decide
example : layout.storable 1032 8 = false := by decide
example : layout.storable 1164 8 = false := by decide
example : layout.storable (-8) 8 = false := by decide
