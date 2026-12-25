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
