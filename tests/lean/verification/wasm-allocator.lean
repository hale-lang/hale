import Artifact
open HaleWasm.Allocator

-- High bits are discarded even when size and alignment differ.
private def body (data : Nat) : Body := ⟨⟨14,data⟩,7⟩
private def input : Input := ⟨8,0x100000005,0x200000010,fun _ => 0,47⟩

-- no locals, nop, local.get 0, local.get 1, wrap, local.get 2, wrap,
-- call 7, return
example : (decode (body 0x0b0f0710a70220a7012000200100)).run input =
    [.call 8 5 16,.ret 47] := by decide +kernel
-- A different target cannot serve as the private core.
example : (decode (body 0x0b0f0810a70220a7012000200100)).run input =
    [.unknown] := by decide +kernel
-- An end-like byte in the index of a skipped call is an immediate.
example : blockEnd ⟨3,0x0b0b10⟩ 0 0 3 = some 3 := by decide +kernel
example : blockEnd ⟨2,0x0b10⟩ 0 0 3 = none := by decide +kernel
-- The branch destination follows both nested void blocks.
example : blockEnd ⟨4,0x0b0b4002⟩ 0 0 4 = some 4 := by decide +kernel
