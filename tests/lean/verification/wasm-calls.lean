import Artifact
open HaleWasm HaleWord

-- Small, independently encoded modules for the direct-call interpreter.
-- callee #0 takes (parent, x, y), #1 takes (parent, x, y, z).
-- These are instruction tests, independent of any source projection.
private def sizedBytes (xs : List Nat) := xs.length :: xs
private def image (caller : List Nat) (callee : List Nat := [0,32,1,32,2,125,11]) : Bytes :=
  let bs := [0,97,115,109,1,0,0,0,1] ++ sizedBytes
    [2,96,3,127,126,126,1,126,96,4,127,126,126,126,1,126] ++
    [3,3,2,0,1,5,3,1,0,1,7,1,0,10] ++ sizedBytes ([2] ++ sizedBytes callee ++ sizedBytes caller) ++
    [0,11,4,110,97,109,101,1,4,1,1,1,102]
  ⟨bs.length, bs.foldr (fun x n => x + 256*n) 1⟩

-- Keep z below a call, spill x, pass y then x, subtract the result
-- from z. The call index and the final local index use padded LEBs.
private def caller (arena y : Nat) : List Nat :=
  [2,1,126,1,127, 32,1,33,4, 32,3, 32,arena,32,y,32,132,0, 16,128,0, 125,11]
private def observe (b : Bytes) := do
  let e ← internal b [102] 3
  return (← e.value.eval [7,11,41],e.trace.length)

example : observe (image (caller 0 2)) = some (37,13) := by decide +kernel
example : observe (image (caller 0 1)) = some (41,13) := by decide +kernel
-- The hidden i32 is live, unlike the zero-initialized i32 temporary.
example : observe (image (caller 5 2)) = none := by decide +kernel
-- A reachable memory access cannot certify a pure word.
example : observe (image (caller 0 2) [0,32,0,41,3,0,11]) = none := by decide +kernel
