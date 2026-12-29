/- Kernel regression tests and negative controls for 64-bit native (`ARM64`
   and `SysV x86-64`) physical output-buffer entry decoding (`HaleNative.Output`)
   and composition with `HaleTrace.Output.nativeLinkedWriter` + `Published`. -/

namespace NativeOutputTests
open HaleTrace HaleTrace.Output HaleNative.Output

set_option maxHeartbeats 2000000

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

end NativeOutputTests
