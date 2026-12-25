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
        (tidy ((sys []).arch (image narrowed)) {sp := depth}) 0).map
      fun (p, s, top) => (p, extent s, top)) = some (15, 4, 8) := by
  decide +kernel

/-! The code between cells follows no instruction that writes the stack:
the reading ends in front of it, for the runner on numbers to take. -/

-- INC R12; MOV QWORD PTR [RSP],-1; CALL
private def counted : List Nat :=
  [0x49, 0xff, 0xc4, 0x48, 0xc7, 0x04, 0x24, 0xff, 0xff, 0xff, 0xff, 0xe8, 0, 0, 0, 0]

example :
    ((ways ((sys []).arch (image counted)) [] 64
        (tidy ((sys []).arch (image counted)) {sp := depth}) 16 0
        (tidy ((sys []).arch (image counted)) {sp := depth})).map
      fun | .stop p regs => (p, regs.map (·.1)) | .test _ _ _ => (0, [])) = some (3, [12]) := by
  decide +kernel

/-! Evaluating a shift of a literal: the low 64 bits are shifted. -/

example : fold (.shr (.lit (2^64 + 8)) 1) = .lit 4 := by decide +kernel
example : fold (.shl (.lit (2^63 + 1)) 1) = .lit 2 := by decide +kernel

/-! A RIP-relative load of a runtime guard word (`mov rax, [rip + 0x1000]; call`)
    emits `.load (.image 8199) 8` when `rodata` is empty and is read as zero. -/

private def guarded : List Nat :=
  [0x48, 0x8b, 0x05, 0x00, 0x10, 0x00, 0x00, 0xe8, 0, 0, 0, 0]

example :
    ((reach ((sys []).arch (image guarded)) [(8199, 8)] none 16 0
        (tidy ((sys []).arch (image guarded)) {sp := depth}) 0).map
      fun (p, s, _) => (p, s.get 0)) = some (7, .lit 0) := by
  decide +kernel
