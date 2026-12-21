import Artifact
open HaleWord

-- The runtime's caller-arena setter is followed one instruction at a
-- time. These images are the linked function and edits of it. None is
-- matched byte for byte.

-- Linux x86-64: mov %rdi,%fs:disp32 ; ret
private def setterSys : List Nat := [100, 72, 137, 60, 37, 232, 245, 253, 255, 195]
private def setterTls := 4294833640

example : setSlotSysV setterTls setterSys = some setterTls := by decide +kernel

-- Another register allocation: mov %rdi,%rax ; mov %rax,%fs:disp32 ; ret
private def setterAlt : List Nat :=
  [0x48,0x89,0xf8, 0x64,0x48,0x89,0x04,0x25,232,245,253,255, 0xc3]

example : setSlotSysV setterTls setterAlt = some setterTls := by decide +kernel

-- The other MOV direction: mov %rdi,%rcx, then the store of RCX.
example : setSlotSysV setterTls
    [0x48,0x8b,0xcf, 0x64,0x48,0x89,0x0c,0x25,232,245,253,255, 0xc3] = some setterTls := by
  decide +kernel

-- On every state the accepted instructions change the one slot to RDI
-- and keep the caller's registers.
example : ∃ code, Setter.Sys.decode 8 setterAlt = some code ∧
    setSlotSysV setterTls setterAlt = some setterTls ∧
    ∀ s : Setter.State 64,
      (Setter.Sys.run code s).slots =
        (fun a => if a = setterTls then s.regs 7 else s.slots a) ∧
      ∀ r ∈ Setter.Sys.kept, (Setter.Sys.run code s).regs r = s.regs r :=
  setSlotSysV_runs (by decide +kernel)

-- Stores RSI, not the first argument.
example : setSlotSysV setterTls [100, 72, 137, 0x34, 37, 232, 245, 253, 255, 195] = none := by
  decide +kernel
-- A 32-bit store.
example : setSlotSysV setterTls [100, 137, 60, 37, 232, 245, 253, 255, 195] = none := by
  decide +kernel
-- Another slot.
example : setSlotSysV (setterTls+8) setterSys = none := by decide +kernel
-- Two stores.
example : setSlotSysV setterTls (setterSys.take 9 ++ setterSys) = none := by decide +kernel
-- Overwrites RBX on the way.
example : setSlotSysV setterTls ([0x48,0x89,0xfb] ++ setterSys) = none := by decide +kernel
-- No return.
example : setSlotSysV setterTls (setterSys.take 9) = none := by decide +kernel
-- An instruction outside the fragment.
example : setSlotSysV setterTls (0x90 :: setterSys) = none := by decide +kernel

-- macOS ARM64: the frame, the descriptor address, the call through
-- the platform resolver, the store and the return.
private def setterArm : List Nat :=
  [253, 123, 191, 169, 253, 3, 0, 145, 232, 3, 0, 170, 64, 33, 0, 176, 0, 96, 58, 145,
   9, 0, 64, 249, 32, 1, 63, 214, 8, 0, 0, 249, 253, 123, 193, 168, 192, 3, 95, 214]
private def setterPc := 4295180852
private def setterTlv := 4299546264

private def word (w : Nat) : List Nat :=
  [w % 256, w / 256 % 256, w / 65536 % 256, w / 16777216]

example : setSlotARM setterPc setterTlv setterArm = some setterTlv := by decide +kernel

-- X10 carries the argument across the resolver.
example : setSlotARM setterPc setterTlv
    (setterArm.take 8 ++ word 0xaa0003ea ++ (setterArm.drop 12).take 16 ++ word 0xf900000a ++
      setterArm.drop 32) = some setterTlv := by
  decide +kernel
-- No frame pointer. The frame still balances.
example : setSlotARM setterPc setterTlv (setterArm.take 4 ++ setterArm.drop 8) = some setterTlv := by
  decide +kernel

-- X16 does not survive the resolver.
example : setSlotARM setterPc setterTlv
    (setterArm.take 8 ++ word 0xaa0003f0 ++ (setterArm.drop 12).take 16 ++ word 0xf9000010 ++
      setterArm.drop 32) = none := by
  decide +kernel
-- Another descriptor.
example : setSlotARM setterPc (setterTlv+8) setterArm = none := by decide +kernel
-- Stores the resolver pointer, not the argument.
example : setSlotARM setterPc setterTlv
    (setterArm.take 28 ++ word 0xf9000009 ++ setterArm.drop 32) = none := by
  decide +kernel
-- No call to the resolver: the store would land in the descriptor.
example : setSlotARM setterPc setterTlv (setterArm.take 24 ++ setterArm.drop 28) = none := by
  decide +kernel
-- Returns without restoring the frame.
example : setSlotARM setterPc setterTlv (setterArm.take 32 ++ setterArm.drop 36) = none := by
  decide +kernel
-- Restores X19 in place of the frame pointer.
example : setSlotARM setterPc setterTlv
    (setterArm.take 32 ++ word 0xa8c17bf3 ++ setterArm.drop 36) = none := by
  decide +kernel
-- Two stores.
example : setSlotARM setterPc setterTlv
    (setterArm.take 32 ++ word 0xf9000008 ++ setterArm.drop 32) = none := by
  decide +kernel
-- Calls through the next descriptor first. Only the expected
-- descriptor's resolver has a contract.
example : setSlotARM setterPc setterTlv
    (setterArm.take 16 ++ word 0x913a8000 ++ (setterArm.drop 20).take 8 ++
      setterArm.drop 12) = none := by
  decide +kernel
-- Overwrites the platform register.
example : setSlotARM setterPc setterTlv
    (setterArm.take 8 ++ word 0xaa0003f2 ++ setterArm.drop 8) = none := by
  decide +kernel

-- After restoring entry SP, STP X8,X9,[SP,#-8]! writes X9 at
-- the caller's SP. Rebalancing the stack cannot undo that store.
example : setSlotARM setterPc setterTlv
    (setterArm.take 36 ++ word 0xa9bfa7e8 ++ word 0x910023ff ++
      setterArm.drop 36) = none := by
  decide +kernel

-- Reserving both words keeps this extra spill inside the private frame.
example : setSlotARM setterPc setterTlv
    (setterArm.take 36 ++ word 0xa9bf27e8 ++ word 0x910043ff ++
      setterArm.drop 36) = some setterTlv := by
  decide +kernel
