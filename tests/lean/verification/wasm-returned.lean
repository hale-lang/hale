import Artifact
open HaleWasm

-- A single binary function over two i64 parameters. The body reads
-- both parameters in order. Only the instruction under test varies.
private def binary (ops : List Nat) (x y : BitVec 64) : Option (BitVec 64) := do
  let body := [0,32,0,32,1] ++ ops ++ [11]
  let bs := [0,97,115,109,1,0,0,0,1,7,1,96,2,126,126,1,126,3,2,1,0,
    10,body.length+2,1,body.length] ++ body
  let b : Bytes := ⟨bs.length, bs.foldr (fun a n => a + 256*n) 1⟩
  let (r,s) ← Trace.execute b [] 3 0 [x,y] {}
  guard (s.blocks.isEmpty && s.next == 32 && s.live == [16] && s.world.memory.isEmpty)
  return r

example : binary [0x81] (-7) 3 = some (-1) := by decide +kernel
example : binary [0x82] (-7) 3 = some 0 := by decide +kernel
example : binary [0x81] (1 <<< 63) (-1) = some 0 := by decide +kernel
example : binary [0x81] 7 0 = none := by decide +kernel
example : binary [0x82] 7 0 = none := by decide +kernel
example : binary [0x86] 3 0 = some 3 := by decide +kernel
example : binary [0x86] 3 64 = some 3 := by decide +kernel
example : binary [0x86] 3 65 = some 6 := by decide +kernel
example : binary [0x86] 2 63 = some 0 := by decide +kernel
example : binary [0x88] (-1) 65 = some (BitVec.ofNat 64 (2^63 - 1)) := by decide +kernel
example : binary [0x88] (-1) (-1) = some 1 := by decide +kernel
example : binary [0x5a,0xad] (-1) 1 = some 1 := by decide +kernel
example : binary [0x59,0xad] (-1) 1 = some 0 := by decide +kernel

-- A fixed source word may be omitted. An extra actual word, a
-- different value or an i32 in an i64 position must be refused.
private def accepts (args : List (Nat × BitVec 64)) : Bool :=
  Heap.answers ⟨1,(127,4294967312) :: args,{},126,11,{}⟩
    [(true,.word 4),(false,.word 7)] (.word 11)
example : accepts [(126,4),(126,7)] := by decide +kernel
example : accepts [(126,7)] := by decide +kernel
example : accepts [(126,7),(126,4)] = false := by decide +kernel
example : accepts [(126,7),(126,7)] = false := by decide +kernel
example : accepts [(127,7)] = false := by decide +kernel
