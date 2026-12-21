import Artifact

open HaleCommand

-- xorps xmm0,xmm0 clears exactly the low 128 bits. Accept movups to
-- the frame, refuse a wider store and a read of an unrelated register.
private def replayStore (bytes : Nat) : Option Nat := do
  let im : Image := ⟨0,8,bytes,[],[],[],[],[],0,0,[]⟩
  let s : CPU := { pc := 0, regs := [(4,stack-64)] }
  let t ← Sys.step im s (← im.fetch 0 1)
  let u ← Sys.step im t (← im.fetch t.pc 1)
  let c :: _ := u.world.memory | none
  guard (c.address == stack-64 && c.value == some 0)
  return c.width

example : replayStore 0x2404110fc0570f = some 16 := by decide +kernel
example : replayStore 0x240411fcc5c0570f = none := by decide +kernel
example : replayStore 0x240c110fc0570f = none := by decide +kernel
example : replayStore 0x2404110fc1570f = none := by decide +kernel

-- A call owns the stack below RSP and stores its return address at
-- RSP-8. A cell left behind by push and pop is unreadable afterwards.
-- A slot at or above RSP keeps its value.
private def stepsTo (im : Image) : Nat → CPU → Option CPU
  | 0,_ => none
  | fuel+1,s => if s.pc == im.size then some s else do
    stepsTo im fuel (← Sys.step im s (← im.fetch s.pc 1))

private def replayAcross (bytes n : Nat) : Option Nat := do
  let im : Image := ⟨0,n,bytes,[(0x100,.quiet)],[],[],[],[],0,0,[]⟩
  (← stepsTo im 8 { pc := 0, regs := [(0,5),(4,stack-32)] }).get 0

-- mov [rsp+8],rax; call; mov rax,[rsp+8]
example : replayAcross 0x0824448b48000000f6e80824448948 15 = some 5 := by decide +kernel
-- push rax; pop rcx; call; mov rax,[rsp-8]
example : replayAcross 0xf824448b48000000f9e85950 12 = none := by decide +kernel
-- Without the call the popped cell is still inside the red zone.
example : replayAcross 0xf824448b485950 7 = some 5 := by decide +kernel

-- An index of -16 is the word 2^64-16. With a displacement of 32 the
-- load addresses the slot the store just wrote, not another region.
-- mov [rsp+16],rax; mov rcx,-16; mov rax,[rsp+rcx+32]
example : replayAcross 0x200c448b48fffffff0c1c7481024448948 17 = some 5 := by decide +kernel
-- Scaled by eight the same index addresses RSP-128, which nothing
-- stored to. mov rcx,-16; mov rax,[rsp+rcx*8]
example : replayAcross 0xcc048b48fffffff0c1c748 11 = none := by decide +kernel
