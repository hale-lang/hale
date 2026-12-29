/- Kernel regression tests and negative controls for 64-bit native (`ARM64`
   and `SysV x86-64`) physical output-buffer entry decoding (`HaleNative.Output`)
   and composition with `HaleTrace.Output.nativeLinkedWriter` + `Published`. -/

namespace NativeOutputTests
open HaleTrace hiding W
open HaleWord (W)
open HaleTrace.Output HaleNative.Output

inductive NativeOut where
  | end_
  | more (b : W) (rest : NativeOut)
  | badChecksum

def NativeOut.span : NativeOut → Nat
  | .more _ rest => rest.span + 1
  | _ => 0

def NativeOut.words : NativeOut → List W
  | .more b rest => b :: rest.words
  | _ => []

def NativeOut.terminal : NativeOut → NativeOut
  | .more _ rest => rest.terminal
  | x => x

def NativeOut.view : HaleIR.Structural.Output.View NativeOut where
  span := NativeOut.span
  words := NativeOut.words
  terminal := NativeOut.terminal
  cons := NativeOut.more
  length x := by
    induction x with
    | more _ _ ih => simp [NativeOut.words, NativeOut.span, ih]
    | _ => rfl
  ends x := by
    induction x with
    | more _ _ ih => exact ih
    | _ => rfl
  recover x := by
    induction x with
    | more _ _ ih => simp [NativeOut.words, NativeOut.terminal, ih]
    | _ => rfl

def NativeOut.nativeImage : NativeOut → HaleNative.Spine.Image
  | .end_ => .node 0 []
  | .more b rest => .node 1 [.word b, .ref rest.nativeImage]
  | .badChecksum => .node 8 []

theorem NativeOut.streamImage :
    StreamImage NativeOut.view (fun x => toOutputImage x.nativeImage) 1 1 where
  tailOk := by decide
  tagOk := by decide
  classify x := by
    cases x with
    | end_ => exact Or.inl ⟨rfl, rfl, 0, [], by decide, by decide, rfl⟩
    | badChecksum => exact Or.inl ⟨rfl, rfl, 8, [], by decide, by decide, rfl⟩
    | more b rest => exact Or.inr ⟨b, rest, rfl, rfl, rfl, rfl⟩

/-! ### 1. Real compiled macOS ARM64 `write_output` executable window (`[U8; 16]`) -/

def armRealEntry : OutputEntry := {
  arm := true
  address := 4294976128
  code := [
    250, 103, 187, 169, 248, 95, 1, 169, 246, 87, 2, 169, 244, 79, 3, 169,
    253, 123, 4, 169, 247, 3, 4, 170, 245, 3, 3, 170, 244, 3, 2, 170,
    249, 3, 1, 170, 246, 3, 0, 170, 54, 13, 0, 148, 243, 3, 0, 170,
    224, 3, 22, 170, 224, 209, 0, 148, 24, 0, 128, 146, 181, 2, 248, 183,
    151, 2, 248, 183, 8, 2, 128, 82, 8, 1, 21, 203, 31, 1, 23, 235,
    11, 2, 0, 84, 40, 3, 64, 249, 248, 3, 31, 170, 9, 1, 64, 185,
    63, 5, 0, 113, 97, 1, 0, 84, 87, 1, 0, 180, 1, 193, 64, 248,
    8, 65, 64, 248, 228, 6, 0, 209, 163, 6, 0, 145, 224, 3, 22, 170,
    226, 3, 20, 170, 136, 106, 53, 56, 222, 255, 255, 151, 24, 4, 0, 145,
    224, 3, 19, 170, 43, 14, 0, 148, 224, 3, 24, 170, 253, 123, 68, 169,
    244, 79, 67, 169, 246, 87, 66, 169, 248, 95, 65, 169, 250, 103, 197, 168,
    192, 3, 95, 214
  ]
  createId := 4294989696
  setId := 4295191092
  releaseId := 4294990784
}

set_option linter.unusedSimpArgs false in
theorem armReal_plans :
    ∃ pt pb,
      readPlans armRealEntry 16 0 1 2 3 1 1 = some (pt, pb) ∧
      ValidPlans 16 pt pb := by
  have hdec := checkedVal (readPlans armRealEntry 16 0 1 2 3 1 1)
  generalize he : armRealEntry = e at hdec ⊢
  rw [hdec]
  refine ⟨_, _, rfl, ?_⟩
  clear he hdec e
  intro offW roomW
  have hoff := offW.isLt
  have hroom := roomW.isLt
  dsimp only [WriterPlan.eval, ScalarTest.holds, Rel.test, ScalarExpr.eval]
  simp only [GuardLemmas.mask8_eq, GuardLemmas.beq64_nat,
    GuardLemmas.slt_toInt, GuardLemmas.sle_toInt,
    GuardLemmas.toInt_zero64, GuardLemmas.toInt_neg1_64,
    GuardLemmas.bor_toInt_neg, GuardLemmas.bor_toInt_le_neg1,
    GuardLemmas.bor_toInt_gt_neg1, GuardLemmas.bor_toInt_nonneg,
    GuardLemmas.xor_msb_toInt, GuardLemmas.xor_msb_toInt_comm,
    GuardLemmas.toNat_and_msb64, GuardLemmas.toNat_and_msb64_comm,
    GuardLemmas.toNat_bor_lt_msb64]
  simp (config := {ground := true}) only [GuardLemmas.toInt_eq64,
    GuardLemmas.toNat_sub64, GuardLemmas.toNat_add64, GuardLemmas.toNat_ofNat64]
  simp only [decide_eq_true_eq]
  repeat' (first | split | split at *)
  all_goals
    first | decide | (constructor <;> decide) | omega

theorem armReal_isSome :
    (readPlans armRealEntry 16 0 1 2 3 1 1).isSome = true := by
  obtain ⟨pt, pb, h, _⟩ := armReal_plans
  simp [h]

def armRealWriter :
    LinkedWriter 64 8 16 NativeOut.view (fun x => toOutputImage x.nativeImage) :=
  HaleNative.Output.nativeLinkedWriter
    armRealEntry 16 0 1 2 3 1 1
    ((readPlans armRealEntry 16 0 1 2 3 1 1).get armReal_isSome).1
    ((readPlans armRealEntry 16 0 1 2 3 1 1).get armReal_isSome).2
    NativeOut.view NativeOut.nativeImage NativeOut.streamImage
    (readWriterTree_of_readPlans armReal_isSome)
    (validPlans_of_readPlans armReal_plans armReal_isSome)

example :
    armRealWriter.Ctx = HaleTrace.Env ∧
    armRealWriter.limit = 2^64 ∧
    armRealWriter.byteTag = 1 ∧
    armRealWriter.tailSlot = 1 ∧
    HEq armRealWriter.Ready
      (WriterReady (writerCfg armRealEntry 16 0 1 2 3 1 1)) ∧
    HEq armRealWriter.Exec
      (fun (ctx : HaleTrace.Env) R Wset m post =>
        ExecRec R Wset armRealEntry.selfId
          (writerCfg armRealEntry 16 0 1 2 3 1 1).quiet
          31 [0, 1, 2, 3, 4]
          (readTree armRealEntry) (readTree armRealEntry) ctx 0 (fun _ => 8) m post) :=
  nativeLinkedWriter_spec (w := armRealWriter) (e := armRealEntry) rfl

/-! ### 2. Real compiled Linux SysV x86-64 `write_output` executable window (`[U8; 16]`) -/

def x86RealEntry : OutputEntry := {
  arm := false
  address := 18140224
  code := [
    85, 65, 87, 65, 86, 65, 85, 65, 84, 83, 80, 77, 137, 198, 73, 137,
    207, 72, 137, 20, 36, 73, 137, 244, 73, 137, 253, 232, 160, 54, 0, 0,
    72, 137, 195, 76, 137, 239, 232, 53, 116, 3, 0, 72, 199, 197, 255, 255,
    255, 255, 77, 133, 255, 120, 76, 77, 133, 246, 120, 71, 184, 16, 0, 0,
    0, 76, 41, 248, 76, 57, 240, 124, 58, 73, 139, 4, 36, 49, 237, 131,
    56, 1, 117, 47, 77, 133, 246, 116, 42, 72, 139, 112, 12, 15, 182, 64,
    4, 72, 139, 20, 36, 66, 136, 4, 58, 73, 255, 199, 73, 255, 206, 76,
    137, 239, 76, 137, 249, 77, 137, 240, 232, 131, 255, 255, 255, 72, 137, 197,
    72, 255, 197, 72, 137, 223, 232, 245, 58, 0, 0, 72, 137, 232, 72, 131,
    196, 8, 91, 65, 92, 65, 93, 65, 94, 65, 95, 93, 195, 15, 31, 0
  ]
  createId := 18154240
  setId := 18366624
  releaseId := 18155456
}

set_option linter.unusedSimpArgs false in
theorem x86Real_plans :
    ∃ pt pb,
      readPlans x86RealEntry 16 0 1 2 3 1 1 = some (pt, pb) ∧
      ValidPlans 16 pt pb := by
  have hdec := checkedVal (readPlans x86RealEntry 16 0 1 2 3 1 1)
  generalize he : x86RealEntry = e at hdec ⊢
  rw [hdec]
  refine ⟨_, _, rfl, ?_⟩
  clear he hdec e
  intro offW roomW
  have hoff := offW.isLt
  have hroom := roomW.isLt
  dsimp only [WriterPlan.eval, ScalarTest.holds, Rel.test, ScalarExpr.eval]
  simp only [GuardLemmas.mask8_eq, GuardLemmas.beq64_nat,
    GuardLemmas.slt_toInt, GuardLemmas.sle_toInt,
    GuardLemmas.toInt_zero64, GuardLemmas.toInt_neg1_64,
    GuardLemmas.bor_toInt_neg, GuardLemmas.bor_toInt_le_neg1,
    GuardLemmas.bor_toInt_gt_neg1, GuardLemmas.bor_toInt_nonneg,
    GuardLemmas.xor_msb_toInt, GuardLemmas.xor_msb_toInt_comm,
    GuardLemmas.toNat_and_msb64, GuardLemmas.toNat_and_msb64_comm,
    GuardLemmas.toNat_bor_lt_msb64]
  simp (config := {ground := true}) only [GuardLemmas.toInt_eq64,
    GuardLemmas.toNat_sub64, GuardLemmas.toNat_add64, GuardLemmas.toNat_ofNat64]
  simp only [decide_eq_true_eq]
  repeat' (first | split | split at *)
  all_goals
    first | decide | (constructor <;> decide) | omega

theorem x86Real_isSome :
    (readPlans x86RealEntry 16 0 1 2 3 1 1).isSome = true := by
  obtain ⟨pt, pb, h, _⟩ := x86Real_plans
  simp [h]

def x86RealWriter :
    LinkedWriter 64 8 16 NativeOut.view (fun x => toOutputImage x.nativeImage) :=
  HaleNative.Output.nativeLinkedWriter
    x86RealEntry 16 0 1 2 3 1 1
    ((readPlans x86RealEntry 16 0 1 2 3 1 1).get x86Real_isSome).1
    ((readPlans x86RealEntry 16 0 1 2 3 1 1).get x86Real_isSome).2
    NativeOut.view NativeOut.nativeImage NativeOut.streamImage
    (readWriterTree_of_readPlans x86Real_isSome)
    (validPlans_of_readPlans x86Real_plans x86Real_isSome)

theorem x86Real_publish {Req : Type → Type} {body : HaleIR.Structural.Bodies Req}
    {req : Req NativeOut} {spec y : NativeOut} {off room : W}
    (hready : HaleIR.Structural.Output.Ready body req NativeOut.view spec room.toNat)
    (hcall : HaleIR.Structural.Runs body (.call req) y)
    (hsame : y = spec)
    (ctx : x86RealWriter.Ctx) (Keep : W → Prop) (m : HaleMemory.Bytes)
    (imgSpan : HaleMemory.Span) (fuel outPtr dst : Nat)
    (hargs : x86RealWriter.Ready ctx outPtr dst off room)
    (himg : imgSpan.stop ≤ x86RealWriter.limit)
    (hdst : dst + 16 ≤ x86RealWriter.limit)
    (hdisj : imgSpan.disjoint ⟨dst, 16⟩)
    (hstored : StoredImage 8 m imgSpan fuel (toOutputImage spec.nativeImage) outPtr)
    (hkeep : ∀ a, UnionSpan imgSpan ⟨dst, 16⟩ a → Keep a) :
    Published NativeOut.view (fun x => toOutputImage x.nativeImage)
      x86RealWriter ctx Keep m imgSpan fuel outPtr dst off room spec :=
  x86RealWriter.publish (Nat.le_refl 64) hready hcall hsame ctx Keep m imgSpan fuel outPtr dst
    hargs himg hdst hdisj hstored hkeep

/-! ### 3. Negative controls on ARM64 and SysV x86-64 machine instructions -/

/-- Negative control 1a (ARM64): mutating `mov w8, #16` (`0x52800208`, byte 68 = `8`)
    to `mov w8, #17` (`0x52800228`, byte 68 = `40`) accepts `(off = 16, room = 1)` and fails `ValidPlans 16`. -/
def armBadCapEntry : OutputEntry :=
  { armRealEntry with code := armRealEntry.code.set 68 40 }

theorem armBadCap_rejected :
    ∀ pt pb, readPlans armBadCapEntry 16 0 1 2 3 1 1 = some (pt, pb) → ¬ ValidPlans 16 pt pb := by
  have hdec := checkedVal (readPlans armBadCapEntry 16 0 1 2 3 1 1)
  intro pt pb hr hv
  rw [hdec] at hr
  obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hr)
  have h17 := hv (16#64) (1#64)
  revert h17
  decide +kernel

/-- Negative control 1b (ARM64): mutating `mov w8, #16` to `mov w24, #16` (byte 68 = `24`),
    clobbering the `-1` refusal return register with `16`, is rejected by `readPlans`. -/
def armBadRefuseRetEntry : OutputEntry :=
  { armRealEntry with code := armRealEntry.code.set 68 24 }

theorem armBadRefuseRet_rejected :
    readPlans armBadRefuseRetEntry 16 0 1 2 3 1 1 = none := by
  decide +kernel

/-- Negative control 2 (SysV x86-64): mutating `movl $16, %eax` (byte 61: `16 -> 17`)
    accepts `(off = 16, room = 1)` and fails `ValidPlans 16`. -/
def x86BadCapEntry : OutputEntry :=
  { x86RealEntry with code := x86RealEntry.code.set 61 17 }

theorem x86BadCap_rejected :
    ∀ pt pb, readPlans x86BadCapEntry 16 0 1 2 3 1 1 = some (pt, pb) → ¬ ValidPlans 16 pt pb := by
  have hdec := checkedVal (readPlans x86BadCapEntry 16 0 1 2 3 1 1)
  intro pt pb hr hv
  rw [hdec] at hr
  obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hr)
  have h17 := hv (16#64) (1#64)
  revert h17
  decide +kernel

/-- Negative control 3 (ARM64): mutating `strb w8, [x20, x21]` (`dst + off`, byte 134 = `53`)
    to `strb w8, [x20, x23]` (`dst + room`, byte 134 = `55`) is rejected by `readPlans`. -/
def armWrongStoreIdx : OutputEntry :=
  { armRealEntry with code := armRealEntry.code.set 134 55 }

theorem armWrongStoreIdx_rejected :
    readPlans armWrongStoreIdx 16 0 1 2 3 1 1 = none := by
  decide +kernel

/-- Negative control 4 (SysV x86-64): mutating `movb %al, (%rdx, %r15)` (`dst + off`, SIB byte 104 = `58`)
    to `movb %al, (%rdx, %r14)` (`dst + room`, SIB byte 104 = `50`) is rejected by `readPlans`. -/
def x86WrongStoreIdx : OutputEntry :=
  { x86RealEntry with code := x86RealEntry.code.set 104 50 }

theorem x86WrongStoreIdx_rejected :
    readPlans x86WrongStoreIdx 16 0 1 2 3 1 1 = none := by
  decide +kernel

/-! ### 4. ARMv8.5 `CCMP` condition-fusion window (`apple-m1` `--target-cpu native`) + negative control -/

/-- `armRealEntry` with bytes 100..108 (`b.ne +44; cbz x23, +40`) replaced by
    `ccmp x23, #0, #0x4, eq` (`0xfa400ae4`) + `b.eq +40` (`0x54000140`). -/
def armCcmpEntry : OutputEntry :=
  { armRealEntry with
    code := armRealEntry.code.take 100 ++ [228, 10, 64, 250, 64, 1, 0, 84] ++
      armRealEntry.code.drop 108 }

set_option linter.unusedSimpArgs false in
theorem armCcmp_plans :
    ∃ pt pb,
      readPlans armCcmpEntry 16 0 1 2 3 1 1 = some (pt, pb) ∧
      ValidPlans 16 pt pb := by
  have hdec := checkedVal (readPlans armCcmpEntry 16 0 1 2 3 1 1)
  generalize he : armCcmpEntry = e at hdec ⊢
  rw [hdec]
  refine ⟨_, _, rfl, ?_⟩
  clear he hdec e
  intro offW roomW
  have hoff := offW.isLt
  have hroom := roomW.isLt
  dsimp only [WriterPlan.eval, ScalarTest.holds, Rel.test, ScalarExpr.eval]
  simp only [GuardLemmas.mask8_eq, GuardLemmas.beq64_nat,
    GuardLemmas.slt_toInt, GuardLemmas.sle_toInt,
    GuardLemmas.toInt_zero64, GuardLemmas.toInt_neg1_64,
    GuardLemmas.bor_toInt_neg, GuardLemmas.bor_toInt_le_neg1,
    GuardLemmas.bor_toInt_gt_neg1, GuardLemmas.bor_toInt_nonneg,
    GuardLemmas.xor_msb_toInt, GuardLemmas.xor_msb_toInt_comm,
    GuardLemmas.toNat_and_msb64, GuardLemmas.toNat_and_msb64_comm,
    GuardLemmas.toNat_bor_lt_msb64]
  simp (config := {ground := true}) only [GuardLemmas.toInt_eq64,
    GuardLemmas.toNat_sub64, GuardLemmas.toNat_add64, GuardLemmas.toNat_ofNat64]
  simp only [decide_eq_true_eq]
  repeat' (first | split | split at *)
  all_goals
    first | decide | (constructor <;> decide) | omega

/-- Negative control 5 (ARMv8.5 `CCMP`): mutating `#nzcv` in `ccmp x23, #0, #0x4, eq`
    from `#0x4` (`Z = 1`, byte 100 = `228`) to `#0x0` (`Z = 0`, byte 100 = `224`) falls
    through `b.eq` when `tag != 1` and is rejected by `readPlans`. -/
def armBadCcmpNzcv : OutputEntry :=
  { armCcmpEntry with code := armCcmpEntry.code.set 100 224 }

theorem armBadCcmpNzcv_rejected :
    readPlans armBadCcmpNzcv 16 0 1 2 3 1 1 = none := by
  decide +kernel

/-! ### 5. End-to-end real compiled ARM64 and SysV x86-64 producer-to-writer bridge + negative controls -/

inductive StoredOut where
  | end_
  | more (b : W) (rest : StoredOut)
  | badHeader
  | dictionary
  | badType
  | reserved
  | badLength
  | badChecksum
  | trailing
  | full
  | truncated

def StoredOut.span : StoredOut → Nat
  | .more _ rest => rest.span + 1
  | _ => 0

def StoredOut.words : StoredOut → List W
  | .more b rest => b :: rest.words
  | _ => []

def StoredOut.terminal : StoredOut → StoredOut
  | .more _ rest => rest.terminal
  | x => x

def StoredOut.view : HaleIR.Structural.Output.View StoredOut where
  span := StoredOut.span
  words := StoredOut.words
  terminal := StoredOut.terminal
  cons := StoredOut.more
  length x := by
    induction x with
    | more _ _ ih => simp [StoredOut.words, StoredOut.span, ih]
    | _ => rfl
  ends x := by
    induction x with
    | more _ _ ih => exact ih
    | _ => rfl
  recover x := by
    induction x with
    | more _ _ ih => simp [StoredOut.words, StoredOut.terminal, ih]
    | _ => rfl

def StoredOut.nativeImage : StoredOut → HaleNative.Spine.Image
  | .end_ => .node 0 []
  | .more b rest => .node 1 [.word b, .ref rest.nativeImage]
  | .badHeader => .node 2 []
  | .dictionary => .node 3 []
  | .badType => .node 4 []
  | .reserved => .node 5 []
  | .badLength => .node 6 []
  | .badChecksum => .node 7 []
  | .trailing => .node 8 []
  | .full => .node 9 []
  | .truncated => .node 10 []

theorem StoredOut.streamImage :
    StreamImage StoredOut.view (fun x => toOutputImage x.nativeImage) 1 1 where
  tailOk := by decide
  tagOk := by decide
  classify x := by
    cases x with
    | more b rest => exact Or.inr ⟨b, rest, rfl, rfl, rfl, rfl⟩
    | end_ => exact Or.inl ⟨rfl, rfl, 0, [], by decide, by decide, rfl⟩
    | badHeader => exact Or.inl ⟨rfl, rfl, 2, [], by decide, by decide, rfl⟩
    | dictionary => exact Or.inl ⟨rfl, rfl, 3, [], by decide, by decide, rfl⟩
    | badType => exact Or.inl ⟨rfl, rfl, 4, [], by decide, by decide, rfl⟩
    | reserved => exact Or.inl ⟨rfl, rfl, 5, [], by decide, by decide, rfl⟩
    | badLength => exact Or.inl ⟨rfl, rfl, 6, [], by decide, by decide, rfl⟩
    | badChecksum => exact Or.inl ⟨rfl, rfl, 7, [], by decide, by decide, rfl⟩
    | trailing => exact Or.inl ⟨rfl, rfl, 8, [], by decide, by decide, rfl⟩
    | full => exact Or.inl ⟨rfl, rfl, 9, [], by decide, by decide, rfl⟩
    | truncated => exact Or.inl ⟨rfl, rfl, 10, [], by decide, by decide, rfl⟩

def armStoredWriter :
    LinkedWriter 64 8 16 StoredOut.view (fun x => toOutputImage x.nativeImage) :=
  HaleNative.Output.nativeLinkedWriter
    armRealEntry 16 0 1 2 3 1 1
    ((readPlans armRealEntry 16 0 1 2 3 1 1).get armReal_isSome).1
    ((readPlans armRealEntry 16 0 1 2 3 1 1).get armReal_isSome).2
    StoredOut.view StoredOut.nativeImage StoredOut.streamImage
    (readWriterTree_of_readPlans armReal_isSome)
    (validPlans_of_readPlans armReal_plans armReal_isSome)

def x86StoredWriter :
    LinkedWriter 64 8 16 StoredOut.view (fun x => toOutputImage x.nativeImage) :=
  HaleNative.Output.nativeLinkedWriter
    x86RealEntry 16 0 1 2 3 1 1
    ((readPlans x86RealEntry 16 0 1 2 3 1 1).get x86Real_isSome).1
    ((readPlans x86RealEntry 16 0 1 2 3 1 1).get x86Real_isSome).2
    StoredOut.view StoredOut.nativeImage StoredOut.streamImage
    (readWriterTree_of_readPlans x86Real_isSome)
    (validPlans_of_readPlans x86Real_plans x86Real_isSome)

def storedPhases : List W :=
  [0#64, 1#64, 2#64, 3#64, 4#64, 5#64, 6#64, 7#64, 8#64, 9#64, 10#64, 11#64, 12#64]

def storedExpectedWords : List CallerWord :=
  [.lit 0#64, .lit 0#64, .lit 0#64, .lit 1#64, .lit 0#64, .param 1]

/-- Real compiled macOS ARM64 `stream` worker window (`stored.hl`). -/
@[irreducible] def armStreamCode : List Nat := [
  252, 111, 186, 169, 250, 103, 1, 169, 248, 95, 2, 169, 246, 87, 3, 169,
  244, 79, 4, 169, 253, 123, 5, 169, 245, 3, 7, 170, 246, 3, 6, 170,
  247, 3, 5, 170, 249, 3, 4, 170, 248, 3, 3, 170, 250, 3, 2, 170,
  251, 3, 1, 170, 244, 3, 0, 170, 34, 15, 0, 148, 243, 3, 0, 170,
  224, 3, 20, 170, 204, 211, 0, 148, 104, 3, 64, 249, 9, 1, 64, 185,
  201, 2, 0, 52, 63, 5, 0, 113, 97, 4, 0, 84, 28, 65, 64, 248,
  1, 193, 64, 248, 95, 23, 0, 241, 204, 4, 0, 84, 95, 11, 0, 241,
  76, 6, 0, 84, 58, 9, 0, 180, 95, 7, 0, 241, 0, 14, 0, 84,
  95, 11, 0, 241, 65, 26, 0, 84, 136, 7, 127, 146, 31, 25, 0, 241,
  128, 29, 0, 84, 232, 30, 0, 181, 131, 3, 64, 146, 224, 3, 20, 170,
  98, 0, 128, 82, 5, 1, 0, 20, 224, 3, 20, 170, 1, 1, 128, 82,
  2, 2, 128, 82, 179, 13, 0, 148, 245, 3, 0, 170, 224, 3, 20, 170,
  129, 2, 128, 82, 2, 2, 128, 82, 174, 13, 0, 148, 95, 51, 0, 241,
  232, 3, 0, 170, 193, 0, 0, 84, 31, 1, 0, 185, 224, 3, 21, 170,
  6, 0, 0, 20, 224, 3, 31, 170, 249, 0, 0, 20, 233, 0, 128, 82,
  224, 3, 21, 170, 9, 1, 0, 185, 168, 2, 0, 249, 244, 0, 0, 20,
  95, 35, 0, 241, 44, 3, 0, 84, 95, 27, 0, 241, 128, 5, 0, 84,
  95, 31, 0, 241, 224, 12, 0, 84, 95, 35, 0, 241, 129, 21, 0, 84,
  136, 35, 86, 74, 31, 29, 64, 242, 97, 19, 0, 84, 224, 3, 20, 170,
  34, 1, 128, 82, 224, 0, 0, 20, 95, 15, 0, 241, 160, 6, 0, 84,
  95, 19, 0, 241, 96, 17, 0, 84, 95, 23, 0, 241, 1, 20, 0, 84,
  136, 3, 57, 74, 31, 29, 64, 242, 65, 4, 0, 84, 224, 3, 20, 170,
  194, 0, 128, 82, 28, 0, 0, 20, 95, 39, 0, 241, 192, 5, 0, 84,
  95, 43, 0, 241, 160, 16, 0, 84, 95, 47, 0, 241, 129, 18, 0, 84,
  136, 3, 23, 74, 31, 29, 64, 242, 97, 16, 0, 84, 224, 3, 20, 170,
  130, 1, 128, 82, 200, 0, 0, 20, 232, 17, 128, 82, 136, 3, 8, 138,
  31, 33, 0, 241, 225, 6, 0, 84, 132, 15, 125, 146, 224, 3, 20, 170,
  34, 0, 128, 82, 227, 3, 31, 170, 193, 0, 0, 20, 136, 35, 121, 74,
  31, 29, 64, 242, 225, 0, 0, 84, 217, 22, 0, 180, 224, 3, 20, 170,
  226, 0, 128, 82, 227, 3, 24, 170, 228, 3, 25, 170, 184, 0, 0, 20,
  224, 3, 20, 170, 1, 1, 128, 82, 2, 2, 128, 82, 101, 13, 0, 148,
  245, 3, 0, 170, 224, 3, 20, 170, 129, 2, 128, 82, 2, 2, 128, 82,
  96, 13, 0, 148, 232, 3, 0, 170, 201, 0, 128, 82, 185, 255, 255, 23,
  132, 31, 64, 146, 224, 3, 20, 170, 130, 0, 128, 82, 227, 3, 24, 170,
  167, 0, 0, 20, 136, 3, 22, 74, 31, 29, 64, 242, 65, 11, 0, 84,
  224, 3, 20, 170, 66, 1, 128, 82, 159, 0, 0, 20, 233, 123, 143, 210,
  232, 3, 28, 170, 10, 33, 132, 210, 233, 189, 183, 242, 40, 223, 120, 179,
  138, 16, 162, 242, 233, 222, 219, 242, 74, 8, 193, 242, 105, 239, 253, 242,
  42, 132, 224, 242, 8, 41, 9, 155, 41, 66, 136, 210, 9, 33, 164, 242,
  137, 16, 194, 242, 73, 8, 225, 242, 31, 1, 9, 235, 3, 12, 0, 84,
  224, 3, 20, 170, 1, 1, 128, 82, 2, 2, 128, 82, 61, 13, 0, 148,
  245, 3, 0, 170, 224, 3, 20, 170, 129, 2, 128, 82, 2, 2, 128, 82,
  56, 13, 0, 148, 232, 3, 0, 170, 73, 0, 128, 82, 145, 255, 255, 23,
  251, 3, 1, 170, 224, 3, 20, 170, 1, 1, 128, 82, 2, 2, 128, 82,
  48, 13, 0, 148, 250, 3, 0, 170, 53, 10, 0, 180, 233, 92, 156, 210,
  156, 31, 64, 146, 31, 7, 0, 241, 233, 210, 176, 242, 136, 3, 23, 139,
  167, 6, 0, 209, 9, 14, 208, 242, 224, 3, 20, 170, 225, 3, 27, 170,
  233, 0, 240, 242, 10, 125, 73, 155, 74, 1, 8, 139, 75, 253, 79, 147,
  106, 253, 74, 139, 43, 254, 159, 82, 69, 161, 11, 155, 168, 0, 22, 139,
  9, 125, 73, 155, 41, 1, 8, 139, 42, 253, 79, 147, 73, 253, 73, 139,
  38, 161, 11, 155, 72, 0, 128, 82, 9, 1, 128, 82, 40, 1, 136, 154,
  36, 7, 0, 241, 233, 0, 128, 82, 2, 1, 137, 154, 227, 3, 152, 154,
  48, 255, 255, 151, 245, 3, 0, 170, 224, 3, 20, 170, 129, 2, 128, 82,
  2, 2, 128, 82, 11, 13, 0, 148, 41, 0, 128, 82, 232, 3, 0, 170,
  28, 64, 0, 248, 9, 0, 0, 185, 21, 192, 0, 248, 47, 0, 0, 20,
  136, 31, 120, 211, 224, 3, 20, 170, 162, 0, 128, 82, 227, 3, 24, 170,
  4, 1, 25, 170, 78, 0, 0, 20, 136, 35, 87, 74, 31, 29, 64, 242,
  32, 5, 0, 84, 224, 3, 20, 170, 1, 1, 128, 82, 2, 2, 128, 82,
  22, 1, 128, 82, 247, 12, 0, 148, 245, 3, 0, 170, 224, 3, 20, 170,
  129, 2, 128, 82, 2, 2, 128, 82, 242, 12, 0, 148, 232, 3, 0, 170,
  224, 3, 21, 170, 22, 1, 0, 185, 76, 255, 255, 23, 224, 3, 20, 170,
  1, 1, 128, 82, 2, 2, 128, 82, 234, 12, 0, 148, 245, 3, 0, 170,
  224, 3, 20, 170, 129, 2, 128, 82, 2, 2, 128, 82, 229, 12, 0, 148,
  232, 3, 0, 170, 41, 1, 128, 82, 62, 255, 255, 23, 224, 3, 20, 170,
  28, 8, 40, 55, 66, 0, 128, 82, 43, 0, 0, 20, 224, 3, 20, 170,
  129, 2, 128, 82, 2, 2, 128, 82, 218, 12, 0, 148, 232, 3, 0, 170,
  73, 1, 128, 82, 9, 0, 0, 185, 224, 3, 26, 170, 72, 3, 0, 249,
  39, 0, 0, 20, 224, 3, 20, 170, 98, 1, 128, 82, 30, 0, 0, 20,
  224, 3, 20, 170, 1, 1, 128, 82, 2, 2, 128, 82, 205, 12, 0, 148,
  245, 3, 0, 170, 224, 3, 20, 170, 129, 2, 128, 82, 2, 2, 128, 82,
  200, 12, 0, 148, 232, 3, 0, 170, 137, 0, 128, 82, 33, 255, 255, 23,
  224, 3, 20, 170, 1, 1, 128, 82, 2, 2, 128, 82, 193, 12, 0, 148,
  245, 3, 0, 170, 224, 3, 20, 170, 129, 2, 128, 82, 2, 2, 128, 82,
  188, 12, 0, 148, 232, 3, 0, 170, 169, 0, 128, 82, 21, 255, 255, 23,
  31, 7, 0, 241, 72, 0, 128, 82, 9, 1, 128, 82, 34, 1, 136, 154,
  224, 3, 20, 170, 227, 3, 31, 170, 228, 3, 31, 170, 229, 3, 23, 170,
  230, 3, 22, 170, 231, 3, 21, 170, 206, 254, 255, 151, 225, 3, 20, 170,
  164, 1, 0, 148, 244, 3, 0, 170, 224, 3, 19, 170, 9, 15, 0, 148,
  224, 3, 20, 170, 253, 123, 69, 169, 244, 79, 68, 169, 246, 87, 67, 169,
  248, 95, 66, 169, 250, 103, 65, 169, 252, 111, 198, 168, 192, 3, 95, 214,
  1, 1, 128, 82, 2, 2, 128, 82, 158, 12, 0, 148, 245, 3, 0, 170,
  224, 3, 20, 170, 129, 2, 128, 82, 2, 2, 128, 82, 153, 12, 0, 148,
  232, 3, 0, 170, 105, 0, 128, 82, 242, 254, 255, 23
]

/-- Real compiled macOS ARM64 `__hale_deep_copy.Output.shared` window (`stored.hl`). -/
@[irreducible] def armOutputCopierCode : List Nat := [
  246, 87, 189, 169, 244, 79, 1, 169, 253, 123, 2, 169, 244, 3, 1, 170,
  245, 3, 0, 170, 224, 3, 1, 170, 1, 1, 128, 82, 2, 2, 128, 82,
  171, 36, 0, 148, 170, 2, 64, 249, 243, 3, 0, 170, 232, 3, 31, 170,
  73, 1, 64, 185, 63, 17, 0, 113, 13, 2, 0, 84, 63, 29, 0, 113,
  172, 3, 0, 84, 63, 21, 0, 113, 224, 12, 0, 84, 63, 25, 0, 113,
  0, 10, 0, 84, 63, 29, 0, 113, 161, 6, 0, 84, 224, 3, 20, 170,
  129, 2, 128, 82, 2, 2, 128, 82, 153, 36, 0, 148, 232, 3, 0, 170,
  233, 0, 128, 82, 105, 0, 0, 20, 63, 5, 0, 113, 109, 3, 0, 84,
  63, 9, 0, 113, 32, 10, 0, 84, 63, 13, 0, 113, 64, 7, 0, 84,
  63, 17, 0, 113, 193, 4, 0, 84, 224, 3, 20, 170, 129, 2, 128, 82,
  2, 2, 128, 82, 138, 36, 0, 148, 232, 3, 0, 170, 137, 0, 128, 82,
  90, 0, 0, 20, 63, 33, 0, 113, 64, 10, 0, 84, 63, 37, 0, 113,
  96, 7, 0, 84, 63, 41, 0, 113, 33, 3, 0, 84, 224, 3, 20, 170,
  129, 2, 128, 82, 2, 2, 128, 82, 125, 36, 0, 148, 232, 3, 0, 170,
  73, 1, 128, 82, 77, 0, 0, 20, 233, 2, 0, 52, 63, 5, 0, 113,
  225, 1, 0, 84, 64, 193, 64, 248, 86, 65, 64, 248, 225, 3, 20, 170,
  192, 255, 255, 151, 245, 3, 0, 170, 224, 3, 20, 170, 129, 2, 128, 82,
  2, 2, 128, 82, 110, 36, 0, 148, 41, 0, 128, 82, 232, 3, 0, 170,
  22, 64, 0, 248, 9, 0, 0, 185, 21, 192, 0, 248, 224, 3, 19, 170,
  104, 2, 0, 249, 253, 123, 66, 169, 244, 79, 65, 169, 246, 87, 195, 168,
  192, 3, 95, 214, 224, 3, 20, 170, 129, 2, 128, 82, 2, 2, 128, 82,
  95, 36, 0, 148, 232, 3, 0, 170, 31, 0, 0, 185, 224, 3, 19, 170,
  104, 2, 0, 249, 253, 123, 66, 169, 244, 79, 65, 169, 246, 87, 195, 168,
  192, 3, 95, 214, 224, 3, 20, 170, 129, 2, 128, 82, 2, 2, 128, 82,
  83, 36, 0, 148, 232, 3, 0, 170, 105, 0, 128, 82, 35, 0, 0, 20,
  224, 3, 20, 170, 129, 2, 128, 82, 2, 2, 128, 82, 76, 36, 0, 148,
  232, 3, 0, 170, 201, 0, 128, 82, 28, 0, 0, 20, 224, 3, 20, 170,
  129, 2, 128, 82, 2, 2, 128, 82, 69, 36, 0, 148, 232, 3, 0, 170,
  41, 1, 128, 82, 21, 0, 0, 20, 224, 3, 20, 170, 129, 2, 128, 82,
  2, 2, 128, 82, 62, 36, 0, 148, 232, 3, 0, 170, 73, 0, 128, 82,
  14, 0, 0, 20, 224, 3, 20, 170, 129, 2, 128, 82, 2, 2, 128, 82,
  55, 36, 0, 148, 232, 3, 0, 170, 169, 0, 128, 82, 7, 0, 0, 20,
  224, 3, 20, 170, 129, 2, 128, 82, 2, 2, 128, 82, 48, 36, 0, 148,
  232, 3, 0, 170, 9, 1, 128, 82, 9, 0, 0, 185, 224, 3, 19, 170,
  104, 2, 0, 249, 253, 123, 66, 169, 244, 79, 65, 169, 246, 87, 195, 168,
  192, 3, 95, 214
]

def armStreamEntry : HaleNative.Spine.Entry := {
  arm := true
  worker := 4294973632
  code := armStreamCode
  copier := 4294976544
  copyCode := armOutputCopierCode
  roles := {
    alloc := [4294987840, 4295014124]
    create := 4294989184
    set := 4295190580
    release := 4294990272
  }
  input := [[], [false, true]]
  output := [[], [false, true], [], [], [], [], [], [], [], [], []]
  forwarded := 0
}

@[irreducible] def armStreamingCallerCode : List Nat := [
  246, 87, 189, 169, 244, 79, 1, 169, 253, 123, 2, 169, 243, 3, 2, 170,
  244, 3, 1, 170, 245, 3, 0, 170, 223, 13, 0, 148, 246, 3, 0, 170,
  224, 3, 21, 170, 137, 210, 0, 148, 224, 3, 21, 170, 225, 3, 20, 170,
  226, 3, 31, 170, 227, 3, 31, 170, 228, 3, 31, 170, 37, 0, 128, 82,
  230, 3, 31, 170, 231, 3, 19, 170, 163, 254, 255, 151, 225, 3, 21, 170,
  121, 1, 0, 148, 243, 3, 0, 170, 224, 3, 22, 170, 222, 14, 0, 148,
  224, 3, 19, 170, 253, 123, 66, 169, 244, 79, 65, 169, 246, 87, 195, 168,
  192, 3, 95, 214
]

def armStreamingCaller : ProducerCaller := {
  address := 4294974956
  code := armStreamingCallerCode
}

theorem armStream_copy_ok : checkCopy armStreamEntry 64 = true := by decide +kernel

theorem armStream_worker_0 :
    checkWorkerPhases armStreamEntry storedPhases [0#64, 1#64] 5 128 = true := by
  decide +kernel

theorem armStream_worker_1 :
    checkWorkerPhases armStreamEntry storedPhases [2#64, 3#64] 5 128 = true := by
  decide +kernel

theorem armStream_worker_2 :
    checkWorkerPhases armStreamEntry storedPhases [4#64, 5#64] 5 128 = true := by
  decide +kernel

theorem armStream_worker_3 :
    checkWorkerPhases armStreamEntry storedPhases [6#64, 7#64] 5 128 = true := by
  decide +kernel

theorem armStream_worker_4 :
    checkWorkerPhases armStreamEntry storedPhases [8#64, 9#64] 5 128 = true := by
  decide +kernel

theorem armStream_worker_5 :
    checkWorkerPhases armStreamEntry storedPhases [10#64, 11#64, 12#64] 5 128 = true := by
  decide +kernel

theorem armStream_worker_ok :
    checkWorkerPhases armStreamEntry storedPhases storedPhases 5 128 = true :=
  checkWorkerPhases_append armStream_worker_0
    (checkWorkerPhases_append armStream_worker_1
      (checkWorkerPhases_append armStream_worker_2
        (checkWorkerPhases_append armStream_worker_3
          (checkWorkerPhases_append armStream_worker_4 armStream_worker_5))))

theorem armStreaming_caller_ok :
    checkCaller armStreamEntry armStreamingCaller storedExpectedWords = true := by
  decide +kernel

theorem armStreaming_produce_and_publish
    {Req : Type → Type} {body : HaleIR.Structural.Bodies Req}
    {req : Req StoredOut} {spec y : StoredOut} {off room : W}
    {L : ProducerLayout 16} (hL : L.Valid)
    {inImg : HaleNative.Spine.Image}
    (hproc : HaleNative.Spine.Processes armStreamEntry
      [0#64, 0#64, 0#64, 1#64, 0#64, room] inImg spec.nativeImage)
    (hready : HaleIR.Structural.Output.Ready body req StoredOut.view spec room.toNat)
    (hcall : HaleIR.Structural.Runs body (.call req) y)
    (hsame : y = spec)
    (inFuel inPtr : Nat) (callerEnv : Env) (ast₀ : ArenaState) (m₀ : HaleMemory.Bytes)
    (hscopes : ast₀.scopes = [])
    (hcur : L.callerSpan.start ≤ ast₀.cur)
    (hfit : ast₀.cur + producerBudget 128 64 inImg spec.nativeImage ≤ L.callerSpan.stop)
    (hstored : StoredImage 8 m₀ L.inSpan inFuel (toOutputImage inImg) inPtr)
    (hplaced : PlacedArgs (armStreamEntry.params.take 3)
      [L.callerHandle, BitVec.ofNat 64 inPtr, room] callerEnv.reg) :
    ProducedAndPublished L armStreamEntry armStreamingCaller 128 64
      inImg StoredOut.nativeImage StoredOut.view armStoredWriter
      callerEnv ast₀ m₀ off room spec :=
  produce_and_publish (scalarParams := [room]) hL armStream_copy_ok armStream_worker_ok
    armStreaming_caller_ok rfl
    armStoredWriter
    (nativeLinkedWriter_spec (w := armStoredWriter) (e := armRealEntry) rfl).2.1
    hproc rfl ⟨0#64, by decide, rfl⟩ (by rw [entry_params_len]; simp) hready hcall hsame
    inFuel inPtr callerEnv ast₀ m₀ hscopes hcur hfit hstored hplaced

/-- Real compiled Linux SysV x86-64 `stream` worker window (`stored.hl`). -/
@[irreducible] def x86StreamCode : List Nat := [
  85, 65, 87, 65, 86, 65, 85, 65, 84, 83, 72, 131, 236, 24, 77, 137,
  205, 76, 137, 197, 72, 137, 203, 73, 137, 212, 73, 137, 247, 73, 137, 254,
  232, 155, 61, 0, 0, 72, 137, 68, 36, 8, 76, 137, 247, 232, 46, 123,
  3, 0, 73, 139, 7, 139, 8, 133, 201, 116, 92, 131, 249, 1, 15, 133,
  143, 0, 0, 0, 73, 131, 252, 11, 15, 135, 92, 3, 0, 0, 76, 139,
  92, 36, 88, 76, 139, 84, 36, 80, 76, 139, 120, 4, 72, 139, 112, 12,
  72, 141, 5, 205, 140, 235, 255, 74, 99, 12, 160, 72, 1, 193, 255, 225,
  68, 137, 248, 37, 143, 0, 0, 0, 131, 248, 8, 15, 133, 24, 2, 0,
  0, 65, 131, 231, 120, 186, 1, 0, 0, 0, 76, 137, 247, 49, 201, 77,
  137, 248, 233, 130, 3, 0, 0, 190, 8, 0, 0, 0, 186, 16, 0, 0,
  0, 76, 137, 247, 232, 23, 55, 0, 0, 73, 137, 197, 190, 20, 0, 0,
  0, 186, 16, 0, 0, 0, 76, 137, 247, 232, 2, 55, 0, 0, 73, 131,
  252, 12, 117, 23, 199, 0, 0, 0, 0, 0, 73, 137, 69, 0, 233, 89,
  3, 0, 0, 69, 49, 237, 233, 81, 3, 0, 0, 199, 0, 7, 0, 0,
  0, 73, 137, 69, 0, 233, 66, 3, 0, 0, 69, 48, 239, 15, 133, 129,
  2, 0, 0, 186, 12, 0, 0, 0, 233, 20, 3, 0, 0, 65, 193, 231,
  8, 69, 15, 183, 199, 73, 9, 232, 186, 5, 0, 0, 0, 235, 73, 69,
  48, 215, 15, 133, 92, 2, 0, 0, 186, 10, 0, 0, 0, 233, 239, 2,
  0, 0, 68, 137, 248, 131, 224, 6, 72, 131, 248, 6, 15, 132, 39, 3,
  0, 0, 72, 133, 192, 15, 133, 81, 3, 0, 0, 65, 131, 231, 1, 186,
  3, 0, 0, 0, 76, 137, 247, 76, 137, 249, 233, 199, 2, 0, 0, 69,
  15, 182, 199, 186, 4, 0, 0, 0, 76, 137, 247, 72, 137, 217, 233, 182,
  2, 0, 0, 77, 137, 236, 72, 137, 116, 36, 16, 190, 8, 0, 0, 0,
  186, 16, 0, 0, 0, 76, 137, 247, 77, 137, 221, 232, 64, 54, 0, 0,
  77, 137, 235, 73, 137, 197, 77, 133, 219, 15, 132, 78, 2, 0, 0, 72,
  131, 251, 1, 184, 2, 0, 0, 0, 185, 8, 0, 0, 0, 72, 15, 68,
  193, 49, 201, 72, 131, 253, 1, 65, 184, 7, 0, 0, 0, 76, 15, 68,
  192, 69, 15, 182, 255, 72, 15, 69, 203, 77, 1, 252, 72, 190, 231, 226,
  151, 134, 112, 128, 7, 128, 76, 137, 224, 72, 247, 238, 76, 1, 226, 72,
  137, 208, 72, 193, 232, 63, 72, 193, 250, 15, 72, 1, 194, 72, 105, 194,
  241, 255, 0, 0, 73, 41, 196, 76, 139, 84, 36, 80, 77, 1, 226, 76,
  137, 208, 72, 247, 238, 72, 255, 205, 76, 1, 210, 72, 137, 208, 72, 193,
  232, 63, 72, 193, 250, 15, 72, 1, 194, 72, 105, 194, 241, 255, 0, 0,
  73, 41, 194, 73, 255, 203, 76, 137, 247, 72, 139, 116, 36, 16, 76, 137,
  194, 73, 137, 232, 77, 137, 225, 65, 83, 65, 82, 232, 208, 253, 255, 255,
  72, 131, 196, 16, 72, 137, 195, 190, 20, 0, 0, 0, 186, 16, 0, 0,
  0, 76, 137, 247, 232, 119, 53, 0, 0, 199, 0, 1, 0, 0, 0, 76,
  137, 120, 4, 72, 137, 88, 12, 73, 137, 69, 0, 233, 204, 1, 0, 0,
  72, 193, 229, 8, 65, 15, 182, 199, 72, 9, 232, 72, 185, 223, 123, 239,
  189, 247, 222, 123, 239, 72, 15, 175, 200, 72, 184, 8, 33, 132, 16, 66,
  8, 33, 4, 72, 1, 200, 72, 185, 17, 66, 8, 33, 132, 16, 66, 8,
  72, 57, 200, 15, 130, 98, 1, 0, 0, 190, 8, 0, 0, 0, 186, 16,
  0, 0, 0, 76, 137, 247, 232, 21, 53, 0, 0, 73, 137, 197, 190, 20,
  0, 0, 0, 186, 16, 0, 0, 0, 76, 137, 247, 232, 0, 53, 0, 0,
  199, 0, 2, 0, 0, 0, 73, 137, 69, 0, 233, 93, 1, 0, 0, 65,
  49, 239, 65, 128, 255, 255, 117, 66, 186, 6, 0, 0, 0, 76, 137, 247,
  72, 137, 217, 73, 137, 232, 233, 46, 1, 0, 0, 137, 232, 193, 232, 8,
  65, 49, 199, 65, 128, 255, 255, 117, 33, 72, 133, 237, 76, 139, 124, 36,
  8, 15, 132, 241, 1, 0, 0, 186, 7, 0, 0, 0, 76, 137, 247, 72,
  137, 217, 73, 137, 232, 233, 248, 1, 0, 0, 190, 8, 0, 0, 0, 186,
  16, 0, 0, 0, 76, 137, 247, 232, 148, 52, 0, 0, 73, 137, 197, 190,
  20, 0, 0, 0, 186, 16, 0, 0, 0, 76, 137, 247, 232, 127, 52, 0,
  0, 199, 0, 6, 0, 0, 0, 73, 137, 69, 0, 233, 220, 0, 0, 0,
  68, 137, 232, 193, 232, 8, 68, 48, 248, 117, 25, 186, 11, 0, 0, 0,
  233, 172, 0, 0, 0, 68, 137, 208, 193, 232, 8, 68, 48, 248, 15, 132,
  152, 0, 0, 0, 190, 8, 0, 0, 0, 186, 16, 0, 0, 0, 76, 137,
  247, 232, 58, 52, 0, 0, 73, 137, 197, 190, 20, 0, 0, 0, 186, 16,
  0, 0, 0, 76, 137, 247, 232, 37, 52, 0, 0, 199, 0, 8, 0, 0,
  0, 73, 137, 69, 0, 233, 130, 0, 0, 0, 190, 8, 0, 0, 0, 186,
  16, 0, 0, 0, 76, 137, 247, 232, 4, 52, 0, 0, 73, 137, 197, 190,
  20, 0, 0, 0, 186, 16, 0, 0, 0, 76, 137, 247, 232, 239, 51, 0,
  0, 199, 0, 9, 0, 0, 0, 73, 137, 69, 0, 235, 79, 190, 20, 0,
  0, 0, 186, 16, 0, 0, 0, 76, 137, 247, 232, 209, 51, 0, 0, 199,
  0, 10, 0, 0, 0, 73, 137, 69, 0, 235, 49, 65, 246, 199, 32, 15,
  133, 189, 0, 0, 0, 186, 2, 0, 0, 0, 235, 5, 186, 9, 0, 0,
  0, 76, 137, 247, 49, 201, 69, 49, 192, 77, 137, 233, 65, 83, 65, 82,
  232, 219, 251, 255, 255, 72, 131, 196, 16, 73, 137, 197, 76, 139, 124, 36,
  8, 76, 137, 239, 76, 137, 246, 232, 52, 6, 0, 0, 72, 137, 195, 76,
  137, 255, 232, 57, 62, 0, 0, 72, 137, 216, 72, 131, 196, 24, 91, 65,
  92, 65, 93, 65, 94, 65, 95, 93, 195, 190, 8, 0, 0, 0, 186, 16,
  0, 0, 0, 76, 137, 247, 232, 85, 51, 0, 0, 73, 137, 197, 190, 20,
  0, 0, 0, 186, 16, 0, 0, 0, 76, 137, 247, 232, 64, 51, 0, 0,
  199, 0, 4, 0, 0, 0, 73, 137, 69, 0, 235, 160, 190, 8, 0, 0,
  0, 186, 16, 0, 0, 0, 76, 137, 247, 232, 34, 51, 0, 0, 73, 137,
  197, 190, 20, 0, 0, 0, 186, 16, 0, 0, 0, 76, 137, 247, 232, 13,
  51, 0, 0, 199, 0, 5, 0, 0, 0, 73, 137, 69, 0, 233, 106, 255,
  255, 255, 190, 8, 0, 0, 0, 186, 16, 0, 0, 0, 76, 137, 247, 232,
  236, 50, 0, 0, 73, 137, 197, 190, 20, 0, 0, 0, 186, 16, 0, 0,
  0, 76, 137, 247, 232, 215, 50, 0, 0, 199, 0, 3, 0, 0, 0, 73,
  137, 69, 0, 233, 52, 255, 255, 255, 72, 131, 251, 1, 184, 8, 0, 0,
  0, 186, 2, 0, 0, 0, 72, 15, 68, 208, 76, 137, 247, 49, 201, 69,
  49, 192, 77, 137, 233, 65, 83, 65, 82, 232, 226, 250, 255, 255, 72, 131,
  196, 16, 73, 137, 197, 233, 7, 255, 255, 255
]

/-- Real compiled Linux SysV x86-64 `__hale_deep_copy.Output.shared` window (`stored.hl`). -/
@[irreducible] def x86OutputCopierCode : List Nat := [
  65, 87, 65, 86, 65, 84, 83, 80, 73, 137, 246, 73, 137, 255, 190, 8,
  0, 0, 0, 186, 16, 0, 0, 0, 76, 137, 247, 232, 0, 158, 0, 0,
  72, 137, 195, 73, 139, 7, 139, 8, 72, 131, 249, 10, 15, 135, 91, 1,
  0, 0, 72, 141, 21, 227, 130, 235, 255, 72, 99, 12, 138, 72, 1, 209,
  255, 225, 190, 20, 0, 0, 0, 186, 16, 0, 0, 0, 76, 137, 247, 232,
  204, 157, 0, 0, 199, 0, 0, 0, 0, 0, 233, 48, 1, 0, 0, 190,
  20, 0, 0, 0, 186, 16, 0, 0, 0, 76, 137, 247, 232, 175, 157, 0,
  0, 199, 0, 4, 0, 0, 0, 233, 19, 1, 0, 0, 190, 20, 0, 0,
  0, 186, 16, 0, 0, 0, 76, 137, 247, 232, 146, 157, 0, 0, 199, 0,
  9, 0, 0, 0, 233, 246, 0, 0, 0, 190, 20, 0, 0, 0, 186, 16,
  0, 0, 0, 76, 137, 247, 232, 117, 157, 0, 0, 199, 0, 2, 0, 0,
  0, 233, 217, 0, 0, 0, 190, 20, 0, 0, 0, 186, 16, 0, 0, 0,
  76, 137, 247, 232, 88, 157, 0, 0, 199, 0, 3, 0, 0, 0, 233, 188,
  0, 0, 0, 190, 20, 0, 0, 0, 186, 16, 0, 0, 0, 76, 137, 247,
  232, 59, 157, 0, 0, 199, 0, 7, 0, 0, 0, 233, 159, 0, 0, 0,
  76, 139, 96, 4, 72, 139, 120, 12, 76, 137, 246, 232, 0, 255, 255, 255,
  73, 137, 199, 190, 20, 0, 0, 0, 186, 16, 0, 0, 0, 76, 137, 247,
  232, 11, 157, 0, 0, 199, 0, 1, 0, 0, 0, 76, 137, 96, 4, 76,
  137, 120, 12, 235, 106, 190, 20, 0, 0, 0, 186, 16, 0, 0, 0, 76,
  137, 247, 232, 233, 156, 0, 0, 199, 0, 5, 0, 0, 0, 235, 80, 190,
  20, 0, 0, 0, 186, 16, 0, 0, 0, 76, 137, 247, 232, 207, 156, 0,
  0, 199, 0, 6, 0, 0, 0, 235, 54, 190, 20, 0, 0, 0, 186, 16,
  0, 0, 0, 76, 137, 247, 232, 181, 156, 0, 0, 199, 0, 10, 0, 0,
  0, 235, 28, 190, 20, 0, 0, 0, 186, 16, 0, 0, 0, 76, 137, 247,
  232, 155, 156, 0, 0, 199, 0, 8, 0, 0, 0, 235, 2, 49, 192, 72,
  137, 3, 72, 137, 216, 72, 131, 196, 8, 91, 65, 92, 65, 94, 65, 95,
  195
]

def x86StreamEntry : HaleNative.Spine.Entry := {
  arm := false
  worker := 18137856
  code := x86StreamCode
  copier := 18140528
  copyCode := x86OutputCopierCode
  roles := {
    alloc := [18152128, 18181008]
    create := 18153664
    set := 18366048
    release := 18154880
  }
  input := [[], [false, true]]
  output := [[], [false, true], [], [], [], [], [], [], [], [], []]
  forwarded := 0
  tables := [
    (16797748, 64, 0x00014789c0014789400147873001478d1001473b60014761c001473db001476310014742f001475b70014759b001473c90014741b001473ee0014752c0014733c),
    (16797836, 64, 0x02e6370722e6970615f5f007974706d655f746f6e00147e3d00147d6000147e5700147db700147e2300147e0900147d4300147d9a00147d7d00147dd400147d26)
  ]
}

@[irreducible] def x86StreamingCallerCode : List Nat := [
  65, 87, 65, 86, 65, 84, 83, 80, 73, 137, 215, 73, 137, 244, 72, 137,
  251, 232, 122, 56, 0, 0, 73, 137, 198, 72, 137, 223, 232, 15, 118, 3,
  0, 65, 185, 1, 0, 0, 0, 72, 137, 223, 76, 137, 230, 49, 210, 49,
  201, 69, 49, 192, 65, 87, 106, 0, 232, 147, 250, 255, 255, 72, 131, 196,
  16, 72, 137, 199, 72, 137, 222, 232, 244, 4, 0, 0, 72, 137, 195, 76,
  137, 247, 232, 249, 60, 0, 0, 72, 137, 216, 72, 131, 196, 8, 91, 65,
  92, 65, 94, 65, 95, 195
]

def x86StreamingCaller : ProducerCaller := {
  address := 18139184
  code := x86StreamingCallerCode
}

theorem x86Stream_copy_ok : checkCopy x86StreamEntry 64 = true := by decide +kernel

theorem x86Stream_worker_0 :
    checkWorkerPhases x86StreamEntry storedPhases [0#64, 1#64] 5 128 = true := by
  decide +kernel

theorem x86Stream_worker_1 :
    checkWorkerPhases x86StreamEntry storedPhases [2#64, 3#64] 5 128 = true := by
  decide +kernel

theorem x86Stream_worker_2 :
    checkWorkerPhases x86StreamEntry storedPhases [4#64, 5#64] 5 128 = true := by
  decide +kernel

theorem x86Stream_worker_3 :
    checkWorkerPhases x86StreamEntry storedPhases [6#64, 7#64] 5 128 = true := by
  decide +kernel

theorem x86Stream_worker_4 :
    checkWorkerPhases x86StreamEntry storedPhases [8#64, 9#64] 5 128 = true := by
  decide +kernel

theorem x86Stream_worker_5 :
    checkWorkerPhases x86StreamEntry storedPhases [10#64, 11#64, 12#64] 5 128 = true := by
  decide +kernel

theorem x86Stream_worker_ok :
    checkWorkerPhases x86StreamEntry storedPhases storedPhases 5 128 = true :=
  checkWorkerPhases_append x86Stream_worker_0
    (checkWorkerPhases_append x86Stream_worker_1
      (checkWorkerPhases_append x86Stream_worker_2
        (checkWorkerPhases_append x86Stream_worker_3
          (checkWorkerPhases_append x86Stream_worker_4 x86Stream_worker_5))))

theorem x86Streaming_caller_ok :
    checkCaller x86StreamEntry x86StreamingCaller storedExpectedWords = true := by
  decide +kernel

theorem x86Streaming_produce_and_publish
    {Req : Type → Type} {body : HaleIR.Structural.Bodies Req}
    {req : Req StoredOut} {spec y : StoredOut} {off room : W}
    {L : ProducerLayout 16} (hL : L.Valid)
    {inImg : HaleNative.Spine.Image}
    (hproc : HaleNative.Spine.Processes x86StreamEntry
      [0#64, 0#64, 0#64, 1#64, 0#64, room] inImg spec.nativeImage)
    (hready : HaleIR.Structural.Output.Ready body req StoredOut.view spec room.toNat)
    (hcall : HaleIR.Structural.Runs body (.call req) y)
    (hsame : y = spec)
    (inFuel inPtr : Nat) (callerEnv : Env) (ast₀ : ArenaState) (m₀ : HaleMemory.Bytes)
    (hscopes : ast₀.scopes = [])
    (hcur : L.callerSpan.start ≤ ast₀.cur)
    (hfit : ast₀.cur + producerBudget 128 64 inImg spec.nativeImage ≤ L.callerSpan.stop)
    (hstored : StoredImage 8 m₀ L.inSpan inFuel (toOutputImage inImg) inPtr)
    (hplaced : PlacedArgs (x86StreamEntry.params.take 3)
      [L.callerHandle, BitVec.ofNat 64 inPtr, room] callerEnv.reg) :
    ProducedAndPublished L x86StreamEntry x86StreamingCaller 128 64
      inImg StoredOut.nativeImage StoredOut.view x86StoredWriter
      callerEnv ast₀ m₀ off room spec :=
  produce_and_publish (scalarParams := [room]) hL x86Stream_copy_ok x86Stream_worker_ok
    x86Streaming_caller_ok rfl
    x86StoredWriter
    (nativeLinkedWriter_spec (w := x86StoredWriter) (e := x86RealEntry) rfl).2.1
    hproc rfl ⟨0#64, by decide, rfl⟩ (by rw [entry_params_len]; simp) hready hcall hsame
    inFuel inPtr callerEnv ast₀ m₀ hscopes hcur hfit hstored hplaced

theorem x86Stream_produce_worker_and_publish
    {Req : Type → Type} {body : HaleIR.Structural.Bodies Req}
    {req : Req StoredOut} {spec y : StoredOut} {off room : W}
    {L : ProducerLayout 16} (hL : L.Valid)
    {inImg : HaleNative.Spine.Image}
    (hproc : HaleNative.Spine.Processes x86StreamEntry
      [0#64, 0#64, 0#64, 1#64, 0#64, room] inImg spec.nativeImage)
    (hready : HaleIR.Structural.Output.Ready body req StoredOut.view spec room.toNat)
    (hcall : HaleIR.Structural.Runs body (.call req) y)
    (hsame : y = spec)
    (inFuel inPtr : Nat) (workerEnv : Env) (ast₀ : ArenaState) (m₀ : HaleMemory.Bytes)
    (hcur : L.callerSpan.start ≤ ast₀.cur)
    (hfit : ast₀.cur + workerBudget 128 64 inImg spec.nativeImage ≤ L.callerSpan.stop)
    (hstored : StoredImage 8 m₀ L.inSpan inFuel (toOutputImage inImg) inPtr)
    (hplaced : PlacedArgs (x86StreamEntry.params.take 8)
      [L.callerHandle, BitVec.ofNat 64 inPtr, 0#64, 0#64, 0#64, 1#64, 0#64, room]
      workerEnv.reg) :
    WorkerProducedAndPublished L x86StreamEntry 128 64
      inImg StoredOut.nativeImage StoredOut.view x86StoredWriter
      workerEnv ast₀ m₀ off room spec :=
  produce_worker_and_publish hL x86Stream_copy_ok x86Stream_worker_ok
    x86StoredWriter
    (nativeLinkedWriter_spec (w := x86StoredWriter) (e := x86RealEntry) rfl).2.1
    hproc rfl ⟨0#64, by decide, rfl⟩ hready hcall hsame
    inFuel inPtr workerEnv ast₀ m₀ hcur hfit hstored hplaced

/-- Negative control 6a (ARM64 producer caller): retargeting `bl Output.shared` (`4294976544`)
    at offset 80..84 to `bl Octets.shared` (`4294976332`) is rejected by `checkCaller`. -/
@[irreducible] def armCallerForeignCopierCode : List Nat :=
  armStreamingCallerCode.take 80 ++ [68, 1, 0, 148] ++ armStreamingCallerCode.drop 84

def armCallerForeignCopier : ProducerCaller :=
  { armStreamingCaller with code := armCallerForeignCopierCode }

theorem armCallerForeignCopier_rejected :
    checkCaller armStreamEntry armCallerForeignCopier storedExpectedWords = false := by
  decide +kernel

/-- Negative control 6b (SysV x86-64 producer caller): retargeting `callq Output.shared` (`18140528`)
    at offset 71..76 to `callq Octets.shared` (`18140368`) is rejected by `checkCaller`. -/
@[irreducible] def x86CallerForeignCopierCode : List Nat :=
  x86StreamingCallerCode.take 71 ++ [232, 84, 4, 0, 0] ++ x86StreamingCallerCode.drop 76

def x86CallerForeignCopier : ProducerCaller :=
  { x86StreamingCaller with code := x86CallerForeignCopierCode }

theorem x86CallerForeignCopier_rejected :
    checkCaller x86StreamEntry x86CallerForeignCopier storedExpectedWords = false := by
  decide +kernel

/-- Negative control 7a (ARM64 producer caller): mutating `mov w5, #1` (`0x52800025`, byte 60 = `37`)
    to `mov w5, #0` (`0x52800005`, byte 60 = `5`) corrupts the initial Adler-A word and is rejected. -/
@[irreducible] def armCallerBadAdlerWordCode : List Nat :=
  armStreamingCallerCode.set 60 5

def armCallerBadAdlerWord : ProducerCaller :=
  { armStreamingCaller with code := armCallerBadAdlerWordCode }

theorem armCallerBadAdlerWord_rejected :
    checkCaller armStreamEntry armCallerBadAdlerWord storedExpectedWords = false := by
  decide +kernel

/-- Negative control 7b (SysV x86-64 producer caller): mutating `movl $1, %r9d` (byte 35 = `1`)
    to `movl $0, %r9d` (byte 35 = `0`) corrupts the initial Adler-A word and is rejected. -/
@[irreducible] def x86CallerBadAdlerWordCode : List Nat :=
  x86StreamingCallerCode.set 35 0

def x86CallerBadAdlerWord : ProducerCaller :=
  { x86StreamingCaller with code := x86CallerBadAdlerWordCode }

theorem x86CallerBadAdlerWord_rejected :
    checkCaller x86StreamEntry x86CallerBadAdlerWord storedExpectedWords = false := by
  decide +kernel

/-- Negative control 8 (SysV x86-64 stack discipline): mutating `addq $16, %rsp` (byte 63 = `16`)
    after the 2-stack-word `callq <stream>` to `addq $8, %rsp` (byte 63 = `8`) leaves the stack
    misaligned/corrupted across epilogue `pop`s and is rejected by `checkCaller`. -/
@[irreducible] def x86CallerBadStackPopCode : List Nat :=
  x86StreamingCallerCode.set 63 8

def x86CallerBadStackPop : ProducerCaller :=
  { x86StreamingCaller with code := x86CallerBadStackPopCode }

theorem x86CallerBadStackPop_rejected :
    checkCaller x86StreamEntry x86CallerBadStackPop storedExpectedWords = false := by
  decide +kernel

/-- Negative control 9a (ARM64 output copier budget): mutating wrapper `mov w1, #8` (byte 25 = `1`)
    to `mov w1, #64` (byte 25 = `8`) exceeds `copyCap = 64` (`79 + 35 = 114 > 64`) and is rejected. -/
@[irreducible] def armCopierOverCapCode : List Nat :=
  armOutputCopierCode.set 25 8

def armCopierOverCapEntry : HaleNative.Spine.Entry :=
  { armStreamEntry with copyCode := armCopierOverCapCode }

theorem armCopierOverCap_rejected :
    checkCopy armCopierOverCapEntry 64 = false := by
  decide +kernel

/-- Negative control 9b (SysV x86-64 output copier budget): mutating wrapper `movl $8, %esi`
    (byte 15 = `8`) to `movl $64, %esi` (byte 15 = `64`) exceeds `copyCap = 64` and is rejected. -/
@[irreducible] def x86CopierOverCapCode : List Nat :=
  x86OutputCopierCode.set 15 64

def x86CopierOverCapEntry : HaleNative.Spine.Entry :=
  { x86StreamEntry with copyCode := x86CopierOverCapCode }

theorem x86CopierOverCap_rejected :
    checkCopy x86CopierOverCapEntry 64 = false := by
  decide +kernel

end NativeOutputTests
