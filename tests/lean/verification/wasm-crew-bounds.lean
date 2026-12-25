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
