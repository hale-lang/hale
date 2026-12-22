import Artifact
open HaleCommand

-- Execute one instruction against a known word in a private frame.
private def acquire (w p : Nat) : Option Nat := do
  let im : Image := ⟨0,4,w,[],[],[],[],[],0,0,[]⟩
  let s : CPU := {pc := 0, regs := [(31,stack-32),(23,p)]}
  let s ← s.store im (stack-32) p 8 37
  let t ← Arm.step im s (← im.fetch 0 4)
  t.get 8

-- LDAR X8,[X23] and LDAR X8,[SP].
example : acquire 0xc8dffee8 (stack-8) = some 37 := by decide +kernel
example : acquire 0xc8dfffe8 (stack-32) = some 37 := by decide +kernel
-- Unaligned, unknown address, or the release store instead of a load.
example : acquire 0xc8dffee8 (stack-9) = none := by decide +kernel
example : acquire 0xc8dffec8 (stack-8) = none := by decide +kernel
example : acquire 0xc89ffee8 (stack-8) = none := by decide +kernel

private def moveWord (w v : Nat) : Option Nat := do
  let im : Image := ⟨0,4,w,[],[],[],[],[],0,0,[]⟩
  let s : CPU := {pc := 0, regs := [(31,stack),(1,v)]}
  let t ← Arm.step im s (← im.fetch 0 4)
  t.get 0

-- MOV W0,WZR, MOV W0,W1 and the distinct full-width MOV X0,X1.
example : moveWord 0x2a1f03e0 37 = some 0 := by decide +kernel
example : moveWord 0x2a0103e0 (2^32+37) = some 37 := by decide +kernel
example : moveWord 0xaa0103e0 (2^32+37) = some (2^32+37) := by decide +kernel
example : moveWord 0x2a0103e0 stack = none := by decide +kernel
