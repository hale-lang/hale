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
