import Main

section NativeSpineX86Tests
open HaleTrace
open HaleNative.Spine
open HaleNative.Spine.X86

-- Negative control on `div31Left`: perturbing the inverse multiplier by 2
-- invalidates the zero-remainder equivalence at `w = 31 * 10^17`.
example :
    ¬ (((BitVec.toNat (297528130221121800#64 + 17256631552825064417#64 * (3100000000000000000#64)) : Int) -
        9223372036854775808 < -8628315776412532207) ↔
      (3100000000000000000#64).srem 31#64 = 0#64) := by
  decide +kernel

-- Positive: `entered` places the 5th and 6th worker words at `[RSP+8]`
-- (`.arg 500`) and `[RSP+16]` (`.arg 501`).
-- `4c 8b 54 24 08` = `movq 8(%rsp), %r10`
-- `4c 8b 5c 24 10` = `movq 16(%rsp), %r11`
private def readStackWords : Option (Term × Term) := do
  let bytes := image [0x4c, 0x8b, 0x54, 0x24, 0x08, 0x4c, 0x8b, 0x5c, 0x24, 0x10]
  let .go pc1 st1 ← stepWindow 0x1000 10 bytes [] [] 0 entered | none
  let .go _ st2 ← stepWindow 0x1000 10 bytes [] [] pc1 st1 | none
  return (st2.get 10, st2.get 11)

example : readStackWords = some (.arg 500, .arg 501) := by
  decide +kernel

-- Positive: `pushq %rbp` (`55`, 16-byte frame alignment), `pushq %rbx`
-- (`53`, callee-saved -> `st.saved`, 8th call argument), `pushq %r10`
-- (`41 52`, `st.frame`, 7th call argument), and `callq -9`
-- (`e8 f7 ff ff ff` -> `0x2000`).
private def eightArgCall : Option (List Term) := do
  let code := [0x55, 0x53, 0x41, 0x52, 0xe8, 0xf7, 0xff, 0xff, 0xff]
  let bytes := image code
  let st0 := (entered.put 10 (.lit 77)).put 3 (.lit 88)
  let .go pc1 st1 ← stepWindow 0x2000 code.length bytes [] [0x2000] 0 st0 | none
  let .go pc2 st2 ← stepWindow 0x2000 code.length bytes [] [0x2000] pc1 st1 | none
  let .go pc3 st3 ← stepWindow 0x2000 code.length bytes [] [0x2000] pc2 st2 | none
  let .events [Event.call 0x2000 args []] _ _ ←
    stepWindow 0x2000 code.length bytes [] [0x2000] pc3 st3 | none
  return args

example :
    eightArgCall =
      some [.arg 7, .arg 6, .arg 2, .arg 1, .arg 8, .arg 9, .lit 77, .lit 88] := by
  decide +kernel

-- Positive: one-operand `imulq %rsi` (`48 f7 ee`) emits `mulHigh` for the
-- high word in `RDX` (`2`) and keeps the low 64-bit product in `RAX` (`0`).
private def oneOperandImul : Option (Event × Term × Term) := do
  let code := [0x48, 0xf7, 0xee]
  let st0 := (entered.put 0 (.arg 1)).put 6 (.lit 99)
  let .events [e] 3 st1 ← stepWindow 0x3000 3 (image code) [] [] 0 st0 | none
  return (e, st1.get 0, st1.get 2)

example :
    oneOperandImul =
      some (.call mulHigh [.arg 1, .lit 99] [], .mul (.arg 1) (.lit 99), .result 0) := by
  decide +kernel

-- Jump-table helper:
-- `48 63 0c 90` = `movslq (%rax,%rdx,4), %rcx`
-- `48 01 c1`    = `addq %rax, %rcx`
-- `ff e1`       = `jmpq *%rcx`
-- `c3`          = `retq` (at pc = 9 and pc = 10)
private def jumpCode : List Nat := [0x48, 0x63, 0x0c, 0x90, 0x48, 0x01, 0xc1, 0xff, 0xe1, 0xc3, 0xc3]

-- Table at `0x4000`, worker at `0x5000` (size 11):
-- entry 0 -> `0x5009` (`rel = +0x1009`), entry 1 -> `0x500a` (`rel = +0x100a`).
private def validTable : List (Nat × Nat × Nat) :=
  [(0x4000, 8, image [0x09, 0x10, 0x00, 0x00, 0x0a, 0x10, 0x00, 0x00])]

-- Path fact proving `%rdx ≤u 1` (`mBound = 2`), as `cmpq $1, %rdx; ja` records.
private def boundedState : State :=
  { (entered.put 0 (.image 0x4000)) with
    facts := [(⟨8, (Term.arg 2).flipped, (Term.lit 1).flipped, .le⟩, true)] }

private def boundedJump : Option (List (Test × Nat) × Nat) := do
  let bytes := image jumpCode
  let .go pc1 st1 ← stepWindow 0x5000 jumpCode.length bytes validTable [] 0 boundedState | none
  let .go pc2 st2 ← stepWindow 0x5000 jumpCode.length bytes validTable [] pc1 st1 | none
  let .table arms fallback _ ← stepWindow 0x5000 jumpCode.length bytes validTable [] pc2 st2 | none
  return (arms, fallback)

example : boundedJump = some ([(⟨8, .arg 2, .lit 0, .eq⟩, 9)], 10) := by
  decide +kernel

-- Fail-closed negative control 1: without the path's unsigned upper-bound
-- fact on `%rdx`, `movslq` from the jump table is refused (`none`).
example :
    (stepWindow 0x5000 jumpCode.length (image jumpCode) validTable [] 0
      (entered.put 0 (.image 0x4000))).isNone = true := by
  decide +kernel

-- Fail-closed negative control 2: a `.rodata` slice too short for the
-- bounded index range (`4` bytes instead of `8` for `mBound = 2`) is refused.
private def truncatedTable : List (Nat × Nat × Nat) :=
  [(0x4000, 4, image [0x09, 0x10, 0x00, 0x00])]

example :
    (stepWindow 0x5000 jumpCode.length (image jumpCode) truncatedTable [] 0
      boundedState).isNone = true := by
  decide +kernel

-- Fail-closed negative control 3: a jump-table offset targeting `0x500b`
-- (past `size = 11`) is refused at `jmpq *%rcx`.
private def outOfWindowTable : List (Nat × Nat × Nat) :=
  [(0x4000, 8, image [0x09, 0x10, 0x00, 0x00, 0x0b, 0x10, 0x00, 0x00])]

private def outOfWindowJump : Option Step := do
  let bytes := image jumpCode
  let .go pc1 st1 ← stepWindow 0x5000 jumpCode.length bytes outOfWindowTable [] 0 boundedState | none
  let .go pc2 st2 ← stepWindow 0x5000 jumpCode.length bytes outOfWindowTable [] pc1 st1 | none
  stepWindow 0x5000 jumpCode.length bytes outOfWindowTable [] pc2 st2

example : outOfWindowJump.isNone = true := by
  decide +kernel

-- Fail-closed negative control 4: `cmpb $-1, %r15b` (`41 80 ff ff`) allows
-- equality branch `jne` (`75 01`), and refuses signed order `jl` (`7c 01`).
private def cmpbJne : List Nat := [0x41, 0x80, 0xff, 0xff, 0x75, 0x01, 0xc3, 0xc3]
private def cmpbJl : List Nat := [0x41, 0x80, 0xff, 0xff, 0x7c, 0x01, 0xc3, 0xc3]

example :
    (do
      let .go pc1 st1 ← stepWindow 0x6000 cmpbJne.length (image cmpbJne) [] [] 0 entered | none
      stepWindow 0x6000 cmpbJne.length (image cmpbJne) [] [] pc1 st1).isSome = true := by
  decide +kernel

example :
    (do
      let .go pc1 st1 ← stepWindow 0x6000 cmpbJl.length (image cmpbJl) [] [] 0 entered | none
      stepWindow 0x6000 cmpbJl.length (image cmpbJl) [] [] pc1 st1).isNone = true := by
  decide +kernel

-- Fail-closed negative control 5: `xorb %ah, %al` (`30 e0`, no REX prefix
-- with high-byte register encoding `4`) is refused.
example : (stepWindow 0x7000 2 (image [0x30, 0xe0]) [] [] 0 entered).isNone = true := by
  decide +kernel

-- Fail-closed negative control 6: `andb $0x80, %al; jl +1` (`24 80 7c 01`)
-- sets a 1-byte flags record through `HaleTrace.step`, and `stepWindow`
-- refuses the signed order branch on widths narrower than four bytes.
private def andbJl : List Nat := [0x24, 0x80, 0x7c, 0x01, 0xc3, 0xc3]

example :
    (do
      let .go pc1 st1 ← stepWindow 0x8000 andbJl.length (image andbJl) [] [] 0 entered | none
      stepWindow 0x8000 andbJl.length (image andbJl) [] [] pc1 st1).isNone = true := by
  decide +kernel

-- Fail-closed negative control 7: a signed upper-bound fact (`%rdx <s 2`,
-- admitting negative 64-bit indices) is refused by `movslq` jump-table loads.
private def signedOnlyState : State :=
  { (entered.put 0 (.image 0x4000)) with
    facts := [(⟨8, Term.arg 2, Term.lit 2, .lt⟩, true)] }

example :
    (stepWindow 0x5000 jumpCode.length (image jumpCode) validTable [] 0
      signedOnlyState).isNone = true := by
  decide +kernel

-- Fail-closed negative control 8: `cmpq $0, %rcx; testq %rcx, %rdx; jb +1`
-- (`48 83 f9 00 48 85 d1 72 01 c3 c3`) clears `CF`, refusing `jb`.
private def testClearsCarry : List Nat :=
  [0x48, 0x83, 0xf9, 0x00, 0x48, 0x85, 0xd1, 0x72, 0x01, 0xc3, 0xc3]

example :
    (do
      let bytes := image testClearsCarry
      let .go pc1 st1 ← stepWindow 0x9000 testClearsCarry.length bytes [] [] 0 entered | none
      let .go pc2 st2 ← stepWindow 0x9000 testClearsCarry.length bytes [] [] pc1 st1 | none
      stepWindow 0x9000 testClearsCarry.length bytes [] [] pc2 st2).isNone = true := by
  decide +kernel

-- Positive: `andl $3, %eax` (`83 e0 03`) followed by `leaq (%rax,%r15,4), %r13`
-- (`4e 8d 2c b8`, `pair_bits.hl`'s `pack` insertion) decodes to the
-- 32-bit-masked low bits plus the 2-level doubling tree, and normalizes
-- identically to `(x &&& 3#64) ^^^ (acc <<< 2)` over all `BitVec 64` words.
private def leaInsert2 : Option Term := do
  let code := [0x83, 0xe0, 0x03, 0x4e, 0x8d, 0x2c, 0xb8]
  let bytes := image code
  let st0 := (entered.put 0 (.arg 1)).put 15 (.arg 2)
  let .go pc1 st1 ← stepWindow 0xa000 code.length bytes [] [] 0 st0 | none
  let .go _ st2 ← stepWindow 0xa000 code.length bytes [] [] pc1 st1 | none
  return st2.get 13

example :
    leaInsert2 =
      some (.add (.band (.band (.arg 1) (.lit 3)) (.lit 4294967295))
        (.add (.add (.arg 2) (.arg 2)) (.add (.arg 2) (.arg 2)))) := by
  decide +kernel

example (x acc : BitVec 64) :
    ((x &&& 3#64) &&& 4294967295#64) + ((acc + acc) + (acc + acc)) =
      (x &&& 3#64) ^^^ (acc <<< 2) := by
  simp only [HaleNative.Arith.X86.maskLow32 _ 3#64 (by decide),
    HaleNative.Arith.X86.doubleShl1,
    HaleNative.Arith.X86.doubleShl2,
    joinLowShl _ _ 3#64 2 (by decide),
    HaleNative.Arith.X86.orDisjointShlLeft _ _ 3#64 2 (by decide),
    BitVec.add_comm]

-- Positive: 3-level `leaq` scale-8 doubling tree normalizes via `simp`
-- to `(y <<< 3) + (x &&& 7)`.
example (x y : BitVec 64) :
    (((y + y) + (y + y)) + ((y + y) + (y + y))) + ((x &&& 7#64) &&& 4294967295#64) =
      (y <<< 3) ^^^ (x &&& 7#64) := by
  simp only [HaleNative.Arith.X86.maskLow32 _ 7#64 (by decide),
    HaleNative.Arith.X86.doubleShl1,
    HaleNative.Arith.X86.doubleShl2,
    HaleNative.Arith.X86.doubleShl3,
    HaleNative.Arith.X86.xorDisjointShlRight _ _ 7#64 3 (by decide)]

-- Counterexample 1: when `low.toNat ≥ 2^n` (`low = 7#64, n = 2`, matching
-- the `andl $3 -> andl $7` binary mutation on `pack`), bit 2 carries in
-- `+` so `(y <<< 2) ||| (x &&& 7)` disagrees with `(y <<< 2) + (x &&& 7)`.
example :
    ((1#64 <<< 2) ||| (4#64 &&& 7#64)) ≠ ((1#64 <<< 2) + (4#64 &&& 7#64)) := by
  decide +kernel

-- Counterexample 2: when `low` exceeds 32 bits (`0x1_0000_0001#64`), a
-- 32-bit `andl` mask drops bit 32 rather than preserving `x &&& low`.
example :
    ((0x100000001#64 &&& 0x100000001#64) &&& 4294967295#64) ≠
      (0x100000001#64 &&& 0x100000001#64) := by
  decide +kernel

-- Positive: 32-bit `notl %eax` (`f7 d0`) complements the low 32 bits,
-- zero-extends to 64 bits, and preserves `flags` and `carry` (matching
-- x86-64 `NOT r/m`, which leaves EFLAGS unchanged); `notl %esp` (`f7 d4`)
-- is refused.
private def not32PreservesFlags : Option (Term × Option Test × Option Test) := do
  let sentinel : Test := ⟨8, .arg 1, .lit 9, .eq⟩
  let st0 : State :=
    { (entered.put 0 (.arg 5)) with flags := some sentinel, carry := some sentinel }
  let .go 2 st1 ← stepWindow 0xb000 2 (image [0xf7, 0xd0]) [] [] 0 st0 | none
  return (st1.get 0, st1.flags, st1.carry)

example :
    not32PreservesFlags =
      some (.bxor (.band (.arg 5) (.lit 4294967295)) (.lit 4294967295),
        some ⟨8, .arg 1, .lit 9, .eq⟩,
        some ⟨8, .arg 1, .lit 9, .eq⟩) := by
  decide +kernel

example : (stepWindow 0xb000 2 (image [0xf7, 0xd4]) [] [] 0 entered).isNone = true := by
  decide +kernel

-- Positive: 64-bit `xorq %rax, %r14` (`49 31 c6`, emitted in `stored.hl`'s
-- `trailer` and 6-word `writeLines`) decodes through `moreSysV` without
-- 32-bit truncation, sets an 8-byte zero-equality flags record, and clears
-- `carry`.
private def xor64Reg : Option (Term × Option Test × Option Test) := do
  let st0 := (entered.put 14 (.arg 6)).put 0 (.arg 2)
  let .go 3 st1 ← stepWindow 0xb100 3 (image [0x49, 0x31, 0xc6]) [] [] 0 st0 | none
  return (st1.get 14, st1.flags, st1.carry)

example :
    xor64Reg =
      some (.bxor (.arg 6) (.arg 2),
        some ⟨8, .bxor (.arg 6) (.arg 2), .lit 0, .eq⟩,
        none) := by
  decide +kernel

-- Positive: `notl %eax; shrl $8, %eax` (`stored.hl`'s `scan` phase 6)
-- normalizes through `shr8Low` and `notShr8Low` to the 64-bit complement's
-- shifted low byte; past bit 31 (`>>> 32`), the 32-bit complement differs.
example (x : BitVec 64) :
    (((x &&& 4294967295#64) ^^^ 4294967295#64) &&& 4294967295#64) >>> 8 &&& 255#64 =
      (x ^^^ 18446744073709551615#64) >>> 8 &&& 255#64 := by
  simp only [HaleNative.Arith.shr8Low, HaleNative.Arith.notShr8Low]

example :
    ((((0#64 &&& 4294967295#64) ^^^ 4294967295#64) &&& 4294967295#64) >>> 32 &&& 255#64) ≠
      ((0#64 ^^^ 18446744073709551615#64) >>> 32 &&& 255#64) := by
  decide +kernel

-- Positive: `followWriterSysV` reads the 5th and 6th writer words from
-- `[RSP+8]` (`.arg 500`) and `[RSP+16]` (`.arg 501`), pushes updated
-- 7th and 8th C-ABI arguments onto an aligned stack for a recursive
-- self-call, restores `RSP` and callee-saved registers, and returns the
-- call's result:
-- `55`                = `pushq %rbp`        (`sp = -8`, 16-byte aligned)
-- `4c 8b 54 24 10`    = `movq 16(%rsp), %r10` (`-8 + 16 = +8` -> `.arg 500`)
-- `49 83 c2 02`       = `addq $2, %r10`
-- `48 8b 44 24 18`    = `movq 24(%rsp), %rax` (`-8 + 24 = +16` -> `.arg 501`)
-- `48 83 c0 05`       = `addq $5, %rax`
-- `50`                = `pushq %rax`        (8th arg `u + 5`)
-- `41 52`             = `pushq %r10`        (7th arg `t + 2`)
-- `e8 e5 ff ff ff`    = `callq 0xc000`      (`pc + 5 = 27`, `rel32 = -27`)
-- `48 83 c4 10`       = `addq $16, %rsp`
-- `5d`                = `popq %rbp`
-- `c3`                = `retq`
private def stackedSixWordWriter : Option (Event × Term) :=
  let code :=
    [0x55,
     0x4c, 0x8b, 0x54, 0x24, 0x10,
     0x49, 0x83, 0xc2, 0x02,
     0x48, 0x8b, 0x44, 0x24, 0x18,
     0x48, 0x83, 0xc0, 0x05,
     0x50,
     0x41, 0x52,
     0xe8, 0xe5, 0xff, 0xff, 0xff,
     0x48, 0x83, 0xc4, 0x10,
     0x5d,
     0xc3]
  match followWriterSysV 0xc000 code [] [0xc000] with
  | .step e (.ret v) => some (e, v)
  | _ => none

example :
    stackedSixWordWriter =
      some
        (.call 0xc000
          [.arg 7, .arg 6, .arg 2, .arg 1, .arg 8, .arg 9,
           .plus (.arg 500) 2, .plus (.arg 501) 5]
          [],
         .result 0) := by
  decide +kernel

-- Fail-closed on `followWriterSysV`: calling out with a misaligned stack
-- (two pushes -> `sp = -16`, `(sp - 8) % 16 != 0`) yields `.stuck 2`.
private def writerStuckAt (t : Tree) : Option Nat :=
  match t with
  | .stuck pc => some pc
  | _ => none

example :
    writerStuckAt (followWriterSysV 0xd000 [0x55, 0x50, 0xe8, 0xf9, 0xff, 0xff, 0xff] [] [0xd000]) =
      some 2 := by
  decide +kernel

end NativeSpineX86Tests
