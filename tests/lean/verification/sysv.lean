import Artifact
open HaleText

-- A private string entry that trims in a child arena and clones the
-- result into the parent. Both images keep the frame, the preserved
-- registers and the outer return address intact.
private def roles : List (Nat × Service) :=
  [(0x2000,.enter),(0x2010,.set),(0x2020,.transform .trim),(0x2030,.clone),(0x2040,.leave)]

-- The clone waits in a spill slot above the call boundary while the
-- child arena is destroyed.
example : sys 0x1000 86 0xc35b5e415f4110c483480824448b4800000ff9e8ff894c082444894800000ff6e8c68948df894800000ff1e8f7894c00000fe9e8ff894c00000ff1e8df8948c7894900000fece8f68949fb894810ec83485741564153 roles = some [.trim] := by decide +kernel

-- Here the clone is pushed and popped before the call and reloaded
-- from RSP-8 after it. The CALL stored its return address in that
-- slot, so the entry would return a code address.
example : (sys 0x1000 83 0xc35b5e415f4110c48348f824448b4800000ffce8ff894c595000000ff6e8c68948df894800000ff1e8f7894c00000fe9e8ff894c00000ff1e8df8948c7894900000fece8f68949fb894810ec83485741564153 roles).isSome = false := by decide +kernel
