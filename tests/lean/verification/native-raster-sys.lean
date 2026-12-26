import Artifact

open HaleRaster.Native
set_option maxRecDepth 8192

/-! The native rendering reader's own steps, on x86-64 code written by
hand. -/

/-- An image that is nothing but the code of a `main`. -/
private def image (code : List Nat) : HaleCommand.Image :=
  { start := 4096, size := code.length, code := code.foldr (fun b n => b + 256 * n) 0,
    services := [], guards := [], globals := [], formats := [], headers := [],
    waitSlot := 0, domainSlot := 0, layout := [] }

/-! A cell that stores a word at the stack pointer and then four bytes
at the same place has written eight bytes there. The frame at the end
has only the narrower slot, and what the cell is taken to have written
is the highest end of any slot on the way: after the cell the machine
knows nothing of those eight bytes, the upper four included. -/

-- MOV QWORD PTR [RSP],-1; MOV DWORD PTR [RSP],0; CALL
private def narrowed : List Nat :=
  [0x48, 0xc7, 0x04, 0x24, 0xff, 0xff, 0xff, 0xff, 0xc7, 0x04, 0x24, 0, 0, 0, 0,
   0xe8, 0, 0, 0, 0]

example :
    ((reach ((sys []).arch (image narrowed)) [] none 16 0
        (tidy ((sys []).arch (image narrowed)) {sp := depth}) {} 0).map
      fun (p, s, _, top) => (p, extent s, top)) = some (15, 4, 8) := by
  decide +kernel

/-! The code between cells follows no instruction that writes the stack:
the reading ends in front of it, for the runner on numbers to take. -/

-- INC R12; MOV QWORD PTR [RSP],-1; CALL
private def counted : List Nat :=
  [0x49, 0xff, 0xc4, 0x48, 0xc7, 0x04, 0x24, 0xff, 0xff, 0xff, 0xff, 0xe8, 0, 0, 0, 0]

example :
    ((ways ((sys []).arch (image counted)) [] 64
        (tidy ((sys []).arch (image counted)) {sp := depth}) 16 0
        (tidy ((sys []).arch (image counted)) {sp := depth}) {}).map
      fun | .stop p regs _ _ => (p, regs.map (·.1)) | _ => (0, [])) = some (3, [12]) := by
  decide +kernel

/-! Evaluating a shift of a literal: the low 64 bits are shifted. -/

example : fold (.shr (.lit (2^64 + 8)) 1) = .lit 4 := by decide +kernel
example : fold (.shl (.lit (2^63 + 1)) 1) = .lit 2 := by decide +kernel

/-! A call of a listed address is no event of a cell: after it the
registers a call may change are unknown and the ones it keeps are as
they were. Without the list the call is refused. The call that ends
the cell is the one the caller names. -/

-- CALL to 4096+5+0x100; CALL to 4096+10+0x200
private def passing : List Nat := [0xe8, 0, 1, 0, 0, 0xe8, 0, 2, 0, 0]

example :
    ((body ((sys []).arch (image passing)) (image passing) 0 4 0 [] 0 [4357] (· == 4618) []).map
      fun (p, s, _) => (p, s.get 3, s.get 0)) = some (5, .arg 3, .fresh 64) := by
  decide +kernel

example :
    (body ((sys []).arch (image passing)) (image passing) 0 4 0 [] 0 [] (· == 4618) []).isNone
      = true := by
  decide +kernel

/-! A slot the frame holds when the cell is entered is an input of the
cell under the number given with it, and counts as part of the stack the
cell has a slot in. -/

-- MOV RCX,[RSP+8]; CALL to 4096+10+0x200
private def loaded : List Nat := [0x48, 0x8b, 0x4c, 0x24, 0x08, 0xe8, 0, 2, 0, 0]

example :
    ((body ((sys []).arch (image loaded)) (image loaded) 0 4 0 [] 0 [] (· == 4618)
        [(8, 8, 3000)]).map
      fun (p, s, _, top) => (p, s.get 1, top)) = some (5, .arg 3000, 16) := by
  decide +kernel

/-! A RIP-relative load of a runtime guard word (`mov rax, [rip + 0x1000]; call`)
    emits `.load (.image 8199) 8` when `rodata` is empty and is read as zero. -/

private def guarded : List Nat :=
  [0x48, 0x8b, 0x05, 0x00, 0x10, 0x00, 0x00, 0xe8, 0, 0, 0, 0]

example :
    ((reach ((sys []).arch (image guarded)) [(8199, 8)] none 16 0
        (tidy ((sys []).arch (image guarded)) {sp := depth}) {} 0).map
      fun (p, s, _, _) => (p, s.get 0)) = some (7, .lit 0) := by
  decide +kernel

/-! The flags are one register for integer and floating-point
instructions. After VUCOMISD and an instruction that writes the flags in
a way the reader does not follow (SAR), the conditional jump reads
neither: the reading of the cell refuses. Without the SAR it is a branch
on the numbers compared. -/

-- VUCOMISD XMM1,XMM0; SAR RDX,1; JAE +0; CALL
private def shifted : List Nat :=
  [0xc5, 0xf9, 0x2e, 0xc8, 0x48, 0xd1, 0xfa, 0x73, 0x00, 0xe8, 0, 0, 0, 0]
-- VUCOMISD XMM1,XMM0; JAE +0; CALL
private def compared : List Nat :=
  [0xc5, 0xf9, 0x2e, 0xc8, 0x73, 0x00, 0xe8, 0, 0, 0, 0]

example :
    (reach ((sys []).arch (image shifted)) [] none 16 0
      (tidy ((sys []).arch (image shifted)) {sp := depth}) {} 0).isNone = true := by
  decide +kernel
example :
    ((reach ((sys []).arch (image compared)) [] none 16 0
      (tidy ((sys []).arch (image compared)) {sp := depth}) {} 0).map (·.1)) = some 6 := by
  decide +kernel

/-! A number a cell stores to the frame stays counted as written after a
narrower integer store takes its slot, and a slot left below the stack
pointer is gone. A call the cell makes with the stack pointer above the
one it started with is refused: the callee would write the frame. -/

-- VMOVSD [RSP+8],XMM0; MOV DWORD PTR [RSP+8],1; CALL
private def narrowed64 : List Nat :=
  [0xc5, 0xfb, 0x11, 0x44, 0x24, 0x08, 0xc7, 0x44, 0x24, 0x08, 1, 0, 0, 0, 0xe8, 0, 0, 0, 0]
-- VMOVSD [RSP+8],XMM0; ADD RSP,16; CALL
private def raised : List Nat :=
  [0xc5, 0xfb, 0x11, 0x44, 0x24, 0x08, 0x48, 0x83, 0xc4, 0x10, 0xe8, 0, 0, 0, 0]

example :
    ((reach ((sys []).arch (image narrowed64)) [] none 16 0
      (tidy ((sys []).arch (image narrowed64)) {sp := depth}) {} 0).map
      fun (p, _, f, _) => (p, f.frame.isEmpty, f.wrote.contains (depth + 8, 8))) =
      some (14, true, true) := by
  decide +kernel
example :
    ((reach ((sys []).arch (image raised)) [] none 16 0
      (tidy ((sys []).arch (image raised)) {sp := depth}) {} 0).map
      fun (p, _, f, _) => (p, f.frame.isEmpty)) = some (10, true) := by
  decide +kernel
example :
    (body ((sys []).arch (image raised)) (image raised) 0 4 0 [] 0 [] (· == 4111) []).isNone = true := by
  decide +kernel

/-! The VEX forms are 128-bit ones. A 256-bit VMOVDDUP is not read, nor
is VBLENDVPD with W set, with a frame slot as its operand, or with
fewer than the sixteen read-only bytes its memory operand is. -/

private def fetchOf (code : List Nat) (i : Nat) : Option Nat := code[i]?
private def masked : Floats := {masks := [(3, true, .lit 0, .lit 1)]}
private def twoLanes : List (Nat × Nat × Nat) :=
  [(4362, 16, 0x3ff0000000000000 + 2^64 * 0x4000000000000000)]
private def oneLane : List (Nat × Nat × Nat) := [(4362, 8, 0x3ff0000000000000)]

-- VMOVDDUP XMM0,XMM1, and the same with L set.
example : (sysFloat 4096 [] (fetchOf [0xc5, 0xfb, 0x12, 0xc1]) 0 {} {}).isSome = true := by
  decide +kernel
example : (sysFloat 4096 [] (fetchOf [0xc5, 0xff, 0x12, 0xc1]) 0 {} {}).isNone = true := by
  decide +kernel
-- VBLENDVPD XMM0,XMM1,XMM2,XMM3, and the same with W set.
example : (sysFloat 4096 [] (fetchOf [0xc4, 0xe3, 0x71, 0x4b, 0xc2, 0x30]) 0 {} masked).isSome = true := by
  decide +kernel
example : (sysFloat 4096 [] (fetchOf [0xc4, 0xe3, 0xf1, 0x4b, 0xc2, 0x30]) 0 {} masked).isNone = true := by
  decide +kernel
-- VBLENDVPD XMM0,XMM1,[RSP+8],XMM3.
example :
    (sysFloat 4096 [] (fetchOf [0xc4, 0xe3, 0x71, 0x4b, 0x44, 0x24, 0x08, 0x30]) 0 {sp := depth}
      masked).isNone = true := by
  decide +kernel
-- VBLENDVPD XMM0,XMM1,[RIP+0x100],XMM3, over sixteen bytes and over eight.
example :
    (sysFloat 4096 twoLanes (fetchOf [0xc4, 0xe3, 0x71, 0x4b, 0x05, 0, 1, 0, 0, 0x30]) 0 {}
      masked).isSome = true := by
  decide +kernel
example :
    (sysFloat 4096 oneLane (fetchOf [0xc4, 0xe3, 0x71, 0x4b, 0x05, 0, 1, 0, 0, 0x30]) 0 {}
      masked).isNone = true := by
  decide +kernel

/-! A register pushed after the stack pointer is raised lands above where
the cell started: those eight bytes are counted in what it wrote. -/

-- ADD RSP,16; PUSH RBX; CALL
private def pushed : List Nat := [0x48, 0x83, 0xc4, 0x10, 0x53, 0xe8, 0, 0, 0, 0]

example :
    ((reach ((sys []).arch (image pushed)) [] none 16 0
      (tidy ((sys []).arch (image pushed)) {sp := depth}) {} 0).map
      fun (p, _, f, _) => (p, f.wrote.contains (depth + 8, 8))) = some (5, true) := by
  decide +kernel

/-! A slot's number from before the cell is read only where the cell has
not written the slot. A number stored, left below a raised stack pointer
and then read back after the pointer is lowered again is not read as
the slot's number from before; nor is a slot below where the cell
began. The bytes a raise leaves below the stack pointer count as
written. A slot the cell never wrote reads as its number from before. -/

-- VMOVSD [RSP+8],XMM0; ADD RSP,16; SUB RSP,16; VMOVSD XMM1,[RSP+8]; CALL
private def reread : List Nat :=
  [0xc5, 0xfb, 0x11, 0x44, 0x24, 0x08, 0x48, 0x83, 0xc4, 0x10, 0x48, 0x83, 0xec, 0x10,
   0xc5, 0xfb, 0x10, 0x4c, 0x24, 0x08, 0xe8, 0, 0, 0, 0]
-- SUB RSP,16; VMOVSD XMM1,[RSP]; CALL
private def under : List Nat :=
  [0x48, 0x83, 0xec, 0x10, 0xc5, 0xfb, 0x10, 0x4c, 0x24, 0x00, 0xe8, 0, 0, 0, 0]
-- VMOVSD XMM1,[RSP+8]; CALL
private def given : List Nat := [0xc5, 0xfb, 0x10, 0x4c, 0x24, 0x08, 0xe8, 0, 0, 0, 0]
-- ADD RSP,16; CALL
private def uncovered : List Nat := [0x48, 0x83, 0xc4, 0x10, 0xe8, 0, 0, 0, 0]

example :
    (reach ((sys []).arch (image reread)) [] none 32 0
      (tidy ((sys []).arch (image reread)) {sp := depth}) {} 0).isNone = true := by
  decide +kernel
example :
    (reach ((sys []).arch (image under)) [] none 16 0
      (tidy ((sys []).arch (image under)) {sp := depth}) {} 0).isNone = true := by
  decide +kernel
example :
    ((reach ((sys []).arch (image given)) [] none 16 0
      (tidy ((sys []).arch (image given)) {sp := depth}) {} 0).map
      fun (p, _, f, _) => (p, f.read 1)) = some (6, some (.slot 8)) := by
  decide +kernel
example :
    ((reach ((sys []).arch (image uncovered)) [] none 16 0
      (tidy ((sys []).arch (image uncovered)) {sp := depth}) {} 0).map
      fun (p, _, f, _) => (p, f.wrote.contains (depth, 16))) = some (4, true) := by
  decide +kernel
