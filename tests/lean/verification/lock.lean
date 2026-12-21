import Artifact
open HaleLock

private def sample (code : List Nat) : Image := ⟨100, 120, 130, 140, code⟩
private def run (code : List Nat) :=
  (decode (sample code)).run (fun _ => 0) (fun r => BitVec.ofNat 64 r)

-- Two different spills around the same call, with the PC-relative
-- displacement adjusted. The return uses the fresh RAX, not entry RAX.
example : run [0x53,0xe8,24,0,0,0,0x5b,0xc3] = [.mutex 130 7,.ret 32] := by
  decide +kernel
example : run [0x41,0x54,0xe8,23,0,0,0,0x41,0x5c,0xc3] = [.mutex 130 7,.ret 32] := by
  decide +kernel
-- Misaligned call and an unbalanced tail transfer.
example : run [0xe8,25,0,0,0] = [.unknown] := by decide +kernel
example : run [0x53,0xe9,14,0,0,0] = [.unknown] := by decide +kernel
-- No use of pre-call flags or memory after a call.
example : run [0x53,0x48,0x85,0xff,0xe8,21,0,0,0,0x74,0,0x5b,0xc3] =
    [.mutex 130 7,.unknown] := by decide +kernel
example : run [0x53,0xe8,24,0,0,0,0x83,0xbf,176,0,0,0,0,0x5b,0xc3] =
    [.mutex 130 7,.unknown] := by decide +kernel

private def arm (code : List Nat) :=
  (Darwin.decode ⟨100, 120, 128, 140, code⟩).run (fun _ => 0) (fun r => BitVec.ofNat 64 r)
-- BL without saving the link register cannot return to the caller.
example : arm [7,0,0,0x94,0xc0,3,0x5f,0xd6] =
    [.mutex 128 0,.unknown] := by decide +kernel
-- STP X29,X30,[SP,#-16]!, BL, LDP X29,X30,[SP],#16, RET.
example : arm [0xfd,0x7b,0xbf,0xa9,6,0,0,0x94,0xfd,0x7b,0xc1,0xa8,0xc0,3,0x5f,0xd6] =
    [.mutex 128 0,.ret 32] := by decide +kernel
-- Neither a second flag load after BL nor a caller-frame spill is allowed.
example : arm [7,0,0,0x94,8,0xc8,0x40,0xb9] =
    [.mutex 128 0,.unknown] := by decide +kernel
example : arm [0xe8,0xa7,0xbf,0xa9,6,0,0,0x94] = [.unknown] := by decide +kernel
