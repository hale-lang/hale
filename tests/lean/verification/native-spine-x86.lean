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

end NativeSpineX86Tests
