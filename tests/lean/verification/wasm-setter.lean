import Artifact
open HaleWasm.Setter HaleMemory

-- A store consumes value above address and preserves all other bytes.
-- In particular its effective address does not wrap at the i32 limit.
private def heap : HaleMemory.Bytes := fun _ => 0xaa
private def sample (base : BitVec 32) (off p : Nat) :=
  (run 0x12345678 [.const base, .param, .store off] [] heap).map fun m => m p

example : sample 12 4 15 = some 0xaa := by decide +kernel
example : sample 12 4 16 = some 0x78 := by decide +kernel
example : sample 12 4 19 = some 0x12 := by decide +kernel
example : sample 12 4 20 = some 0xaa := by decide +kernel
example : sample 0xffffffff 1 0 = some 0xaa := by decide +kernel
example : (run 7 [.param,.store 4] [] heap).isNone := by decide +kernel
example : (run 7 [.param] [] heap).isNone := by decide +kernel
