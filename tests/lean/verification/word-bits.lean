import Artifact

open HaleWord
set_option maxHeartbeats 6000000

/-! Bit operations on linked entries. The functions are those of
`lengths.hl` as the compiler builds them for x86-64 and for ARM64, read
by the two word readers and compared with their source bodies on all
64 output wires. Both readers are checked on every host. -/

private def word (w : Nat) : List Nat :=
  [w % 256, (w >>> 8) % 256, (w >>> 16) % 256, (w >>> 24) % 256]

/-- `bytes(n)`: the low sixteen bits of `n` as two bytes, with their
    complement in the next sixteen. -/
private def bytesBody : HaleIR.Expr 1 .word :=
  let n : HaleIR.Expr 1 .word := .arg ⟨0, by decide⟩
  let lo := HaleIR.Expr.band n (.lit 255)
  let hi := HaleIR.Expr.band (.shr n ⟨8, by decide⟩) (.lit 255)
  let a := HaleIR.Expr.bor lo (.shl hi ⟨8, by decide⟩)
  let nlo := HaleIR.Expr.band (.bxor lo (.lit (-1))) (.lit 255)
  let nhi := HaleIR.Expr.band (.bxor hi (.lit (-1))) (.lit 255)
  .bor a (.shl (.bor nlo (.shl nhi ⟨8, by decide⟩)) ⟨16, by decide⟩)

/-- `unpack(n)`: the low sixteen bits of `bytes(n)`. -/
private def unpackBody : HaleIR.Expr 1 .word := .band bytesBody (.lit 65535)

-- x86-64: movzx ecx,si; shl esi,16; or rcx,rsi; mov eax,0xffff0000;
-- xor rax,rcx; ret.
private def sysBytes : List Nat :=
  [0x0f,0xb7,0xce, 0xc1,0xe6,0x10, 0x48,0x09,0xf1, 0xb8,0x00,0x00,0xff,0xff, 0x48,0x31,0xc8, 0xc3]
-- ARM64: lsl w8,w1,#16; bfxil x8,x1,#0,#16; eor x0,x8,#0xffff0000; ret.
private def armBytes : List Nat :=
  word 0x53103c28 ++ word 0xb3403c28 ++ word 0xd2703d00 ++ word 0xd65f03c0

example : bitsAgree ((haleSysV 1 sysBytes).map Entry.value) bytesBody = true := by decide +kernel
example : bitsAgree ((haleARM 1 armBytes).map Entry.value) bytesBody = true := by decide +kernel

-- What agreement gives: on every input the entry returns the word the
-- model's evaluator gives for the body.
example (ρ : HaleIR.Inputs 1) :
    run ((haleARM 1 armBytes).map Entry.value) (List.ofFn ρ) = some (HaleIR.eval ρ bytesBody) :=
  bits_agree (by decide +kernel) ρ

-- The model's own comparison takes two wires for the same only where
-- they are the same term. The x86-64 code has `0xffff0000 ^^^ x` where
-- the body has `x ^^^ -1` under a mask, so it answers no for a pair
-- that agrees, and the comparison of wires as functions answers yes.
example : (((haleSysV 1 sysBytes).map Entry.value).bind (Expr.toIR 1)).map
    (HaleIR.Bits.agrees · bytesBody) = some false := by decide +kernel

-- A different function is not accepted: `unpack` drops the high half.
example : bitsAgree ((haleARM 1 armBytes).map Entry.value) unpackBody = false := by
  decide +kernel
-- ARM64 `unpack` is one instruction: and x0,x1,#0xffff; ret.
example : bitsAgree ((haleARM 1 (word 0x92403c20 ++ word 0xd65f03c0)).map Entry.value)
    unpackBody = true := by decide +kernel
-- One bit of the immediate changed, `eor x0,x8,#0x7fff0000`: refused.
example : bitsAgree ((haleARM 1 (word 0x53103c28 ++ word 0xb3403c28 ++ word 0xd2703900 ++
    word 0xd65f03c0)).map Entry.value) bytesBody = false := by decide +kernel
-- The same on x86-64, `mov eax,0xfffe0000`.
example : bitsAgree ((haleSysV 1 [0x0f,0xb7,0xce, 0xc1,0xe6,0x10, 0x48,0x09,0xf1,
    0xb8,0x00,0x00,0xfe,0xff, 0x48,0x31,0xc8, 0xc3]).map Entry.value) bytesBody = false := by
  decide +kernel

-- For these the comparison decides. An entry with a sum in it is
-- outside the fragment, a refused entry has no expression, and neither
-- is decided: such an entry keeps the proof it had.
example : undecided ((haleSysV 1 sysBytes).map Entry.value) bytesBody = false := by
  decide +kernel
example : undecided (some (.add (.input 0) (.lit 1))) bytesBody = true := by decide +kernel
example : undecided none bytesBody = true := by decide +kernel
-- Nor is a wire that mentions more than twelve input bits: seven
-- two-bit ands ored together, against themselves.
private def wide : HaleIR.Expr 1 .word :=
  let x : HaleIR.Expr 1 .word := .arg ⟨0, by decide⟩
  let pair (k : Fin 64) : HaleIR.Expr 1 .word := .band (.shr x k) (.shr x ⟨63, by decide⟩)
  .bor (.bor (.bor (pair 1) (pair 2)) (.bor (pair 3) (pair 4))) (.bor (.bor (pair 5) (pair 6)) (pair 7))
example : HaleIR.Bits.alike wide wide = false := by decide +kernel
example : undecided (some (.band (.input 0) (.lit 1))) wide = true := by decide +kernel

/-! The proof of a refined entry, in the shape the generator writes it.
A false verdict has to fail its alternative, so that the next one is
tried. `decide` fails. A goal left open at the end of a `by` is only
reported, and the proof would go on with the verdict admitted. -/

-- Outside the fragment the comparison says nothing and the general
-- proof is tried: `(x ||| 1) - 0` against `x ||| 1`.
example : ∀ x0 : W, run (some (.sub (.bor (.input 0) (.lit 1)) (.lit 0))) [x0] = some (x0 ||| 1) := by
  intro x0
  first
    | exact bits_agree (code := some (.sub (.bor (.input 0) (.lit 1)) (.lit 0)))
        (body := (.bor (.arg ⟨0, by decide⟩) (.lit 1) : HaleIR.Expr 1 .word))
        (by decide +kernel) (fun i : Fin 1 => [x0].getD i.val 0)
    | have _ : undecided (some (.sub (.bor (.input 0) (.lit 1)) (.lit 0)))
          (.bor (.arg ⟨0, by decide⟩) (.lit 1) : HaleIR.Expr 1 .word) = true := by
        decide +kernel
      simp [run, Expr.eval]
    | fail "not shown"

-- Inside it the comparison decides. `x &&& 1` is not `x &&& 3`: the
-- first alternative fails, the second is closed to it before the
-- general proof is tried, and the proof as a whole fails. It does not
-- go through with a verdict admitted.
example : True := by
  fail_if_success
    have : ∀ x0 : W, run (some (.band (.input 0) (.lit 1))) [x0] = some (x0 &&& 3) := by
      intro x0
      first
        | exact bits_agree (code := some (.band (.input 0) (.lit 1)))
            (body := (.band (.arg ⟨0, by decide⟩) (.lit 3) : HaleIR.Expr 1 .word))
            (by decide +kernel) (fun i : Fin 1 => [x0].getD i.val 0)
        | have _ : undecided (some (.band (.input 0) (.lit 1)))
              (.band (.arg ⟨0, by decide⟩) (.lit 3) : HaleIR.Expr 1 .word) = true := by
            decide +kernel
          simp [run, Expr.eval]
        | fail "not shown"
  trivial

/-! The ARM64 immediate of AND, ORR and EOR. -/

example : bitmask 1 0 15 = some 0xffff := by decide +kernel
example : bitmask 1 48 15 = some 0xffff0000 := by decide +kernel
example : bitmask 1 63 61 = some 0x7ffffffffffffffe := by decide +kernel
-- A byte of ones in every 32-bit element, and one bit in each.
example : bitmask 0 0 7 = some 0x000000ff000000ff := by decide +kernel
example : bitmask 0 0 0 = some 0x0000000100000001 := by decide +kernel
-- All ones is not an immediate, at either element size.
example : bitmask 1 0 63 = none := by decide +kernel
example : bitmask 0 0 63 = none := by decide +kernel

/-! What the readers refuse. -/

-- A 32-bit shift by zero, a shift of a register nothing has defined,
-- and the flag-setting ANDS are not read.
example : haleSysV 1 [0xc1,0xe6,0x00, 0x48,0x89,0xf0, 0xc3] = none := by decide +kernel
example : haleSysV 1 [0xc1,0xe1,0x10, 0x48,0x89,0xc8, 0xc3] = none := by decide +kernel
example : haleARM 1 (word 0xf2403c20 ++ word 0xd65f03c0) = none := by decide +kernel
-- BFM into a register nothing has defined: `bfxil x8,x1,#0,#16` first.
example : haleARM 1 (word 0xb3403c28 ++ word 0xaa0803e0 ++ word 0xd65f03c0) = none := by
  decide +kernel
-- SBFM, which extends a sign: `sxth x0,x1`.
example : haleARM 1 (word 0x93403c20 ++ word 0xd65f03c0) = none := by decide +kernel

/-! Wires compared as functions. -/

open HaleIR.Bits in
example : same (n := 1) (.xorGate (.fixed true) (.input ⟨0, by decide⟩ 3))
    (.xorGate (.input ⟨0, by decide⟩ 3) (.fixed true)) = true := by decide +kernel
open HaleIR.Bits in
example : same (n := 1) (.orGate (.input ⟨0, by decide⟩ 1) (.input ⟨0, by decide⟩ 2))
    (.orGate (.input ⟨0, by decide⟩ 2) (.input ⟨0, by decide⟩ 1)) = true := by decide +kernel
-- And and or of the same two bits differ on one assignment in four.
open HaleIR.Bits in
example : same (n := 1) (.orGate (.input ⟨0, by decide⟩ 1) (.input ⟨0, by decide⟩ 2))
    (.andGate (.input ⟨0, by decide⟩ 2) (.input ⟨0, by decide⟩ 1)) = false := by decide +kernel
