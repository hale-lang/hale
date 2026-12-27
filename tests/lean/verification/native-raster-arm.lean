import Artifact

open HaleRaster.Native
set_option maxRecDepth 8192

/-! The native rendering reader's own steps, on ARM64 code written by
hand. -/

private def word (w : Nat) : List Nat :=
  [w % 256, (w >>> 8) % 256, (w >>> 16) % 256, (w >>> 24) % 256]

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

-- MOVN X8,#0; STR X8,[SP]; STR W8,[SP]; BL
private def narrowed : List Nat :=
  word 0x92800008 ++ word 0xf90003e8 ++ word 0xb90003e8 ++ word 0x94000000

example :
    ((reach (arm.arch (image narrowed)) [] none 16 0
        (tidy (arm.arch (image narrowed)) {sp := depth}) {} 0).map
      fun (p, s, _, top) => (p, extent s, top)) = some (12, 4, 8) := by
  decide +kernel

/-! The code between cells follows no instruction that writes the stack:
the reading ends in front of it, for the runner on numbers to take. -/

-- ADD X9,X9,#1; STR X9,[SP]; BL
private def counted : List Nat :=
  word 0x91000529 ++ word 0xf90003e9 ++ word 0x94000000

example :
    ((ways (arm.arch (image counted)) [] 64 (tidy (arm.arch (image counted)) {sp := depth}) 16 0
        (tidy (arm.arch (image counted)) {sp := depth}) {}).map
      fun | .stop p regs _ _ => (p, regs.map (·.1)) | _ => (0, [])) = some (4, [9]) := by
  decide +kernel

/-! Evaluating a shift of a literal: the low 64 bits are shifted. -/

example : fold (.shr (.lit (2^64 + 8)) 1) = .lit 4 := by decide +kernel
example : fold (.shl (.lit (2^63 + 1)) 1) = .lit 2 := by decide +kernel

/-! A call of a listed address is no event of a cell: after it the
registers a call may change are unknown and the ones it keeps are as
they were. Without the list the call is refused. The call that ends
the cell is the one the caller names. -/

-- BL to 4096+0x100; BL to 4096+4+0x200
private def passing : List Nat := word 0x94000040 ++ word 0x94000080

example :
    ((body (arm.arch (image passing)) (image passing) 0 4 0 [] 0 [4352] (· == 4612) []).map
      fun (p, s, _) => (p, s.get 19, s.get 0)) = some (4, .arg 19, .fresh 64) := by
  decide +kernel

example :
    (body (arm.arch (image passing)) (image passing) 0 4 0 [] 0 [] (· == 4612) []).isNone = true := by
  decide +kernel

/-! A slot the frame holds when the cell is entered is an input of the
cell under the number given with it, and counts as part of the stack the
cell has a slot in. -/

-- LDR X9,[SP,#8]; BL to 4096+4+0x200
private def loaded : List Nat := word 0xf94007e9 ++ word 0x94000080

example :
    ((body (arm.arch (image loaded)) (image loaded) 0 4 0 [] 0 [] (· == 4612) [(8, 8, 3000)]).map
      fun (p, s, _, top) => (p, s.get 9, top)) = some (4, .arg 3000, 16) := by
  decide +kernel

/-! The flags are one register for integer and floating-point
instructions. On numbers, FCMP writes them: no comparison of words is
known after it, so a later conditional branch that the integer reader
would decide from one is not decided. -/

-- FCMP D0,D1
private def fcmp : List Nat := word 0x1e612000

example :
    ((floatOn arm.stack (arm.arch (image fcmp)) (image fcmp)
        {pc := 4096, regs := [(arm.stack, 2^20)], order := some .lt}
        {open_ := false, regs := [(0, .lit 1), (1, .lit 2)]}).map
      fun (s, f) => (s.order, f.compared.isSome)) = some (none, true) := by
  decide +kernel

/-! A register a cell saves to the stack is a write of its eight bytes:
counted in what the cell wrote, and taking any number stored there. -/

-- STP X19,X20,[SP,#32]; BL
private def paired : List Nat := word 0xa90253f3 ++ word 0x94000000
-- DUP V0.2D,X1; STR Q0,[SP,#16]; STP X19,X20,[SP,#16]; BL
private def overwritten : List Nat :=
  word 0x4e080c20 ++ word 0x3d8007e0 ++ word 0xa90153f3 ++ word 0x94000000

example :
    ((reach (arm.arch (image paired)) [] none 16 0
      (tidy (arm.arch (image paired)) {sp := depth}) {} 0).map
      fun (p, _, f, _) => (p, f.wrote.contains (depth + 32, 8), f.wrote.contains (depth + 40, 8))) =
      some (4, true, true) := by
  decide +kernel
example :
    ((reach (arm.arch (image overwritten)) [] none 16 0
      (tidy (arm.arch (image overwritten)) {sp := depth}) {} 0).map
      fun (p, _, f, _) => (p, f.frame.isEmpty, f.wrote.contains (depth + 16, 8))) =
      some (12, true, true) := by
  decide +kernel

/-! After a call, a register the call keeps still has no number where it
had none before it: one lost, one holding a comparison's outcome, one
whose low lane is no number. In an open reading it does not read as the
number it was entered with. A register the call keeps and the reading
never wrote does. -/

example : ((({lost := [8]} : Floats).called [8, 9] 32).read 8) = none := by decide +kernel
example : ((({masks := [(8, true, .lit 0, .lit 1)]} : Floats).called [8] 32).read 8) = none := by
  decide +kernel
example :
    ((({lanes := [(9, .mask true (.lit 0) (.lit 1), .word (.lit 0))]} : Floats).called [9] 32).read 9) =
      none := by
  decide +kernel
example : ((({regs := [(8, .lit 2)]} : Floats).called [8] 32).read 8) = some (.lit 2) := by
  decide +kernel
example : ((({} : Floats).called [8] 32).read 8) = some (.entry 8) := by decide +kernel

/-! A call keeps only the low half of a kept vector register (ARM64 keeps
the low 64 bits of V8-V15). After it the register has no two lanes to
read, though its low lane is kept; a scalar write gives it both again,
the upper lane zero. -/

example : (({regs := [(8, .lit 1)]} : Floats).vread 8) = some (.num (.lit 1), .word (.lit 0)) := by
  decide +kernel
example : ((({regs := [(8, .lit 1)]} : Floats).called [8] 32).vread 8) = none := by decide +kernel
example : ((({regs := [(8, .lit 1)]} : Floats).called [8] 32).read 8) = some (.lit 1) := by
  decide +kernel
example :
    (((({regs := [(8, .lit 1)]} : Floats).called [8] 32).set 8 (.lit 2)).vread 8) =
      some (.num (.lit 2), .word (.lit 0)) := by
  decide +kernel

/-! `main` is entered with the caller's numbers in the registers it has
to keep, and their upper lanes are the caller's: there are no two lanes
to read. A register that is a scalar on one side of a join and was not
written on the other has no two lanes after it either; one that is a
scalar on both sides keeps its upper lane of zero bits. -/

example : arm.entryFloats.vread 8 = none := by decide +kernel
example :
    ((joinFloat (arm.arch (image fcmp)) true (.lit 0) (.lit 1) {} {regs := [(3, .lit 1)]} {} {}).map
      fun (_, f) => f.vread 3) = some none := by
  decide +kernel
example :
    ((joinFloat (arm.arch (image fcmp)) true (.lit 0) (.lit 1) {} {regs := [(3, .lit 1)]} {}
        {regs := [(3, .lit 2)]}).map fun (_, f) => (f.vread 3).isSome) = some true := by
  decide +kernel

/-! A pair load into one register twice is unpredictable, and is read
neither as a vector pair nor as `main`'s restore of the registers it
keeps. A pair `main` restores is at addresses the command reader forms:
one past the top of the stack is in no region and is not read. -/

-- LDP Q0,Q0,[SP,#16], and LDP Q0,Q1,[SP,#16].
example : (armFloat 0 0xad4083e0 {sp := depth} {}).isNone = true := by decide +kernel
example : (armFloat 0 0xad4087e0 {sp := depth} {}).isSome = true := by decide +kernel

/-- `armFrame` on one instruction word, with the stack pointer `sp` and
    the caller's words for D8 and D9 at `at_` and eight bytes above. -/
private def restore (w sp at_ : Nat) : Option (CPU × Floats) :=
  armFrame (image (word w))
    {pc := 4096, regs := [(31, sp)],
     world := {memory := [⟨at_, 8, some (HaleCommand.saved 108)⟩, ⟨at_ + 8, 8, some (HaleCommand.saved 109)⟩]}}
    {open_ := false}

-- LDP D8,D9,[SP,#16], and LDP D8,D8,[SP,#16].
example : ((restore 0x6d4127e8 (HaleCommand.stack - 64) (HaleCommand.stack - 48)).map
    fun (_, f) => (f.read 8, f.read 9)) = some (some (.saved 8), some (.saved 9)) := by
  decide +kernel
example : (restore 0x6d4123e8 (HaleCommand.stack - 64) (HaleCommand.stack - 48)).isNone = true := by
  decide +kernel
-- LDP D8,D9,[SP,#32] with the stack pointer sixteen bytes below the top.
example : (restore 0x6d4227e8 (HaleCommand.stack - 16) (HaleCommand.stack + 16)).isNone = true := by
  decide +kernel
