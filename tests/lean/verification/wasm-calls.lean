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

-- Two distinct 64-bit operands. The high bit must survive both
-- logical operations. Shift counts use only their low six bits.
private def bits (ops : List Nat) : Option W := do
  let e ← internal (image ([0,32,1] ++ ops ++ [11])) [102] 3
  e.value.eval [0x800000000000001f, 0x23, 0]

example : bits [32,2,0x84] = some 0x800000000000003f := by decide +kernel
example : bits [32,2,0x85] = some 0x800000000000003c := by decide +kernel
example : bits [66,0xc1,0,0x86] = some 62 := by decide +kernel
example : bits [66,0x7f,0x86] = some 0x8000000000000000 := by decide +kernel
example : bits [32,2,0x86] = none := by decide +kernel

-- A four-bit field can be replicated with a product by 17. A fifth
-- bit introduces a carry, so replacing the addition with or is wrong.
example : bits [66,15,0x83,66,17,0x7e] = some 255 := by decide +kernel
example : bits [66,31,0x83,66,17,0x7e] = some 527 := by decide +kernel
example : bits [66,15,0x83,66,19,0x7e] = some 285 := by decide +kernel

-- The callee exits two nested blocks when its first word is smaller.
-- With a different branch depth it always returns the second word.
-- Padding the index tests instruction boundaries in the skipped code.
private def chooseWord (depth : Nat) : List Nat :=
  [0,2,64,2,64,32,1,32,2,83,13,depth,11,32,130,0,33,1,11,32,1,11]

private def chooseResult (depth x y : Nat) := do
  let e ← branchValue (image (caller 0 2) (chooseWord depth)) [102] 3
  e.eval [BitVec.ofNat 64 x,BitVec.ofNat 64 y,41]

example : chooseResult 1 13 9 = some 32 := by decide +kernel
example : chooseResult 1 11 17 = some 30 := by decide +kernel
example : chooseResult 0 13 9 = some 28 := by decide +kernel
-- The joined result cannot be used as a fixed execution trace.
example : (internal (image (caller 0 2) (chooseWord 1)) [102] 3).isNone := by decide +kernel
-- A load in just one arm precludes even a value proof.
example : (branchValue (image (caller 0 2)
  [0,2,64,32,1,32,2,83,13,0,32,0,41,3,0,33,1,11,32,1,11]) [102] 3).isNone :=
  by decide +kernel
-- When x >= y, call the subtracting callee from inside an active
-- block. Only the choice of the hidden operand differs. Both modules
-- terminate, but the i32 temporary is not the incoming arena.
private def guardedCall (arena : Nat) := branchValue (image
  [1,1,127,2,64,32,1,32,2,83,13,0,32,arena,32,1,32,2,16,0,33,1,11,32,1,11]) [102] 3

example : (guardedCall 0).bind (fun e => e.eval [13,9,41]) = some 4 := by decide +kernel
example : (guardedCall 0).bind (fun e => e.eval [9,13,41]) = some 9 := by decide +kernel
example : (guardedCall 4).isNone := by decide +kernel

-- Void method f(self, delta). Keep a copy of self in local 2. Local 3
-- has the same type but starts at zero. The literal eleven is an
-- immediate, not the end of either block. Both paths copy the final
-- first field into the second field after the outer block.
private def receiverBody (depth address offset : Nat) : Bytes :=
  let body := [2,2,127,1,126, 32,0,33,2, 2,64,2,64,
    32,1,66,0,83,13,depth, 32,address,32,1,55,3,offset,11,
    32,2,32,2,41,3,8,66,11,124,55,3,8,11,
    32,0,41,3,8,33,4, 32,0,32,4,55,3,16,11]
  let bs := [0,97,115,109,1,0,0,0,1,6,1,96,2,127,126,0,3,2,1,0,
    5,3,1,0,1,7,1,0,10] ++ sizedBytes ([1] ++ sizedBytes body) ++
    [0,11,4,110,97,109,101,1,4,1,0,1,102]
  ⟨bs.length, bs.foldr (fun x n => x + 256*n) 1⟩

private def change (depth address offset : Nat) (delta : W) :=
  step (update (receiverBody depth address offset) [102] [8,16] 1) [30,50,delta]

example : change 1 2 8 7 = some [18,18] := by decide +kernel
example : change 1 2 8 (-7) = some [30,30] := by decide +kernel
example : change 0 2 8 (-7) = some [41,41] := by decide +kernel
-- The bad address is in the untaken arm for this input. Every
-- supported transition must be valid for all its inputs.
example : change 1 3 8 (-7) = none := by decide +kernel
example : change 1 2 0 (-7) = none := by decide +kernel
example : change 1 2 16 7 = some [41,41] := by decide +kernel
