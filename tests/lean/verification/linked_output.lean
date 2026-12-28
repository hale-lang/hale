/- Kernel regression tests and negative controls for the target-neutral
   `HaleTrace.Output.LinkedWriter` theory and 64-bit native (`ARM64` and
   `SysV x86-64`) common interface (`nativeLinkedWriter` + `Published`). -/

namespace LinkedOutputTests
open HaleTrace HaleTrace.Output

set_option maxHeartbeats 2000000

/-! ### 1. Head-first output stream (`tailSlot = 1`, `byteTag = 1`) on ARM64 (`arm = true`) -/

inductive StreamA where
  | end_
  | more (b : W) (rest : StreamA)
  | badChecksum

def StreamA.span : StreamA → Nat
  | .more _ rest => rest.span + 1
  | _ => 0

def StreamA.words : StreamA → List W
  | .more b rest => b :: rest.words
  | _ => []

def StreamA.terminal : StreamA → StreamA
  | .more _ rest => rest.terminal
  | x => x

def StreamA.view : HaleIR.Structural.Output.View StreamA where
  span := StreamA.span
  words := StreamA.words
  terminal := StreamA.terminal
  cons := StreamA.more
  length x := by
    induction x with
    | more _ _ ih => simp [StreamA.words, StreamA.span, ih]
    | _ => rfl
  ends x := by
    induction x with
    | more _ _ ih => exact ih
    | _ => rfl
  recover x := by
    induction x with
    | more _ _ ih => simp [StreamA.words, StreamA.terminal, ih]
    | _ => rfl

def StreamA.image : StreamA → Image
  | .end_ => .node 0 []
  | .more b rest => .node 1 [.word b, .ref rest.image]
  | .badChecksum => .node 2 []

theorem StreamA.streamImage : StreamImage StreamA.view StreamA.image 1 1 where
  tailOk := by decide
  tagOk := by decide
  classify x := by
    cases x with
    | end_ => exact Or.inl ⟨rfl, rfl, 0, [], by decide, by decide, rfl⟩
    | badChecksum => exact Or.inl ⟨rfl, rfl, 2, [], by decide, by decide, rfl⟩
    | more b rest => exact Or.inr ⟨b, rest, rfl, rfl, rfl, rfl⟩

/-- Realistic 64-bit ARM64 (`regs = [0, 1, 2, 3, 4], sp = 31`) output-writer tree
    for `(arena: x0, xs: x1, dst: x2, off: x3, room: x4)` into `[U8; 16]`,
    with scratch subregion `createId = 100, setId = 101, releaseId = 102`,
    `selfId = 200`, signed `.plus` pointer displacements, and trailing `releaseId`
    after both the 1-byte store and direct self-recursion. -/
def armTree : Tree :=
  .step (.call 100 [.arg 0] []) <|
  .step (.call 101 [.arg 0] []) <|
  .branch ⟨8, .lit (16 ^^^ 9223372036854775808), .bxor (.arg 3) (.lit 9223372036854775808), .lt⟩
    (.step (.call 102 [.result 0] []) (.ret (.lit 18446744073709551615))) <|
  .branch ⟨8, .arg 4, .lit 0, .lt⟩
    (.step (.call 102 [.result 0] []) (.ret (.lit 18446744073709551615))) <|
  .branch ⟨8, .sub (.lit 16) (.arg 3), .arg 4, .lt⟩
    (.step (.call 102 [.result 0] []) (.ret (.lit 18446744073709551615))) <|
  .step (.load (.arg 1) 8) <|
  .step (.load (.read 2) 4) <|
  .branch ⟨4, .read 3, .lit 1, .eq⟩
    ( .branch ⟨8, .arg 4, .lit 0, .eq⟩
        (.step (.call 102 [.result 0] []) (.ret (.lit 0)))
        ( .step (.load (.plus (.read 2) 4) 8) <|
          .step (.load (.plus (.read 2) 12) 8) <|
          .step (.store (.add (.arg 2) (.arg 3)) 1 (.band (.read 4) (.lit 255))) <|
          .step (.call 200 [.arg 0, .read 5, .arg 2, .plus (.arg 3) 1, .plus (.arg 4) (-1)] []) <|
          .step (.call 102 [.result 0] []) <|
          .ret (.plus (.result 7) 1) ) )
    (.step (.call 102 [.result 0] []) (.ret (.lit 0)))

def armCfg : WriterCfg :=
  nativeWriterCfg true 16 200 100 101 102 0 1 2 3 1 1

set_option linter.defProp false in
private def armDecoded := checkedVal (readWriterTree armCfg armTree)

theorem armIsSome : (readWriterTree armCfg armTree).isSome = true := by
  have hd := armDecoded
  cases h : readWriterTree armCfg armTree <;> simp [h] at hd ⊢

set_option linter.unusedSimpArgs false in
theorem armValid :
    match readWriterTree armCfg armTree with
    | some (pt, pb) => ValidPlans 16 pt pb
    | none => False := by
  have hdec := armDecoded
  rw [hdec]
  dsimp only
  unfold ValidPlans
  intro off room
  have hoff : off.toNat < 18446744073709551616 := off.isLt
  have hroom : room.toNat < 18446744073709551616 := room.isLt
  dsimp only [WriterPlan.eval, ScalarTest.holds, Rel.test, ScalarExpr.eval]
  simp only [GuardLemmas.mask8_eq, GuardLemmas.beq64_nat,
    GuardLemmas.slt_toInt, GuardLemmas.sle_toInt,
    GuardLemmas.toInt_zero64, GuardLemmas.toInt_neg1_64,
    GuardLemmas.bor_toInt_neg, GuardLemmas.bor_toInt_le_neg1,
    GuardLemmas.bor_toInt_gt_neg1, GuardLemmas.bor_toInt_nonneg,
    GuardLemmas.xor_msb_toInt, GuardLemmas.xor_msb_toInt_comm]
  simp only [GuardLemmas.toInt_eq64, GuardLemmas.toNat_sub64,
    GuardLemmas.toNat_add64, GuardLemmas.toNat_ofNat64]
  (repeat' split)
  all_goals
    simp only [decide_eq_true_eq, Bool.not_eq_true, decide_eq_false_iff_not] at *
    (repeat' (split at *))
    first | trivial | omega | (constructor <;> first | rfl | omega)

def armPlans : WriterPlan × WriterPlan :=
  (readWriterTree armCfg armTree).get armIsSome

def armWriter : LinkedWriter 64 8 16 StreamA.view StreamA.image :=
  have heq : readWriterTree armCfg armTree = some armPlans :=
    (Option.some_get armIsSome).symm
  nativeLinkedWriter true 16 200 100 101 102 0 1 2 3 1 1
    armTree armPlans.1 armPlans.2 StreamA.view StreamA.image StreamA.streamImage
    heq
    (by have hv := armValid; rw [heq] at hv; exact hv)

/-! ### 2. Tail-first output stream (`tailSlot = 0`) with 64-bit terminal payload
        and reordered parameters `(dst, off, room, xs)` on SysV x86-64 (`arm = false`) -/

inductive StreamB where
  | closed (digest : W)
  | append (rest : StreamB) (b : W)
  | truncated

def StreamB.span : StreamB → Nat
  | .append rest _ => rest.span + 1
  | _ => 0

def StreamB.words : StreamB → List W
  | .append rest b => b :: rest.words
  | _ => []

def StreamB.terminal : StreamB → StreamB
  | .append rest _ => rest.terminal
  | x => x

def StreamB.view : HaleIR.Structural.Output.View StreamB where
  span := StreamB.span
  words := StreamB.words
  terminal := StreamB.terminal
  cons b rest := StreamB.append rest b
  length x := by
    induction x with
    | append _ _ ih => simp [StreamB.words, StreamB.span, ih]
    | _ => rfl
  ends x := by
    induction x with
    | append _ _ ih => exact ih
    | _ => rfl
  recover x := by
    induction x with
    | append _ _ ih => simp [StreamB.words, StreamB.terminal, ih]
    | _ => rfl

def StreamB.image : StreamB → Image
  | .closed d => .node 0 [Image.word d]
  | .append rest b => .node 1 [Image.ref rest.image, Image.word b]
  | .truncated => .node 2 []

theorem StreamB.streamImage : StreamImage StreamB.view StreamB.image 1 0 where
  tailOk := by decide
  tagOk := by decide
  classify x := by
    cases x with
    | closed d => exact Or.inl ⟨rfl, rfl, 0, [Image.word d], by decide, by decide, rfl⟩
    | truncated => exact Or.inl ⟨rfl, rfl, 2, [], by decide, by decide, rfl⟩
    | append rest b => exact Or.inr ⟨b, rest, rfl, rfl, rfl, rfl⟩

/-- SysV x86-64 (`regs = [7, 6, 2, 1, 8], sp = 4`) output-writer tree
    for `(arena: rdi=7, dst: rsi=6, off: rdx=2, room: rcx=1, xs: r8=8)` into `[U8; 12]`,
    reading `child` at `q + 4` (`tailSlot = 0`) and 1-byte `word` load at `q + 12`. -/
def sysvTree : Tree :=
  .branch ⟨8, .bor (.arg 2) (.arg 1), .lit 0, .lt⟩
    (.ret (.lit 18446744073709551615)) <|
  .branch ⟨8, .lit 12, .arg 2, .lt⟩
    (.ret (.lit 18446744073709551615)) <|
  .branch ⟨8, .sub (.lit 12) (.arg 2), .arg 1, .lt⟩
    (.ret (.lit 18446744073709551615)) <|
  .step (.load (.arg 8) 8) <|
  .step (.load (.read 0) 4) <|
  .branch ⟨4, .read 1, .lit 1, .eq⟩
    ( .branch ⟨8, .arg 1, .lit 0, .eq⟩
        (.ret (.lit 0))
        ( .step (.load (.add (.read 0) (.lit 4)) 8) <|
          .step (.load (.add (.read 0) (.lit 12)) 1) <|
          .step (.store (.add (.arg 2) (.arg 6)) 1 (.read 3)) <|
          .step (.call 300 [.arg 7, .arg 6, .add (.arg 2) (.lit 1), .sub (.arg 1) (.lit 1), .read 2] []) <|
          .ret (.add (.lit 1) (.result 5)) ) )
    (.ret (.lit 0))

def sysvCfg : WriterCfg :=
  nativeWriterCfg false 12 300 (-1) (-2) (-3) 3 0 1 2 1 0

set_option linter.defProp false in
private def sysvDecoded := checkedVal (readWriterTree sysvCfg sysvTree)

theorem sysvIsSome : (readWriterTree sysvCfg sysvTree).isSome = true := by
  have hd := sysvDecoded
  cases h : readWriterTree sysvCfg sysvTree <;> simp [h] at hd ⊢

set_option linter.unusedSimpArgs false in
theorem sysvValid :
    match readWriterTree sysvCfg sysvTree with
    | some (pt, pb) => ValidPlans 12 pt pb
    | none => False := by
  have hdec := sysvDecoded
  rw [hdec]
  dsimp only
  unfold ValidPlans
  intro off room
  have hoff : off.toNat < 18446744073709551616 := off.isLt
  have hroom : room.toNat < 18446744073709551616 := room.isLt
  dsimp only [WriterPlan.eval, ScalarTest.holds, Rel.test, ScalarExpr.eval]
  simp only [GuardLemmas.mask8_eq, GuardLemmas.beq64_nat,
    GuardLemmas.slt_toInt, GuardLemmas.sle_toInt,
    GuardLemmas.toInt_zero64, GuardLemmas.toInt_neg1_64,
    GuardLemmas.bor_toInt_neg, GuardLemmas.bor_toInt_le_neg1,
    GuardLemmas.bor_toInt_gt_neg1, GuardLemmas.bor_toInt_nonneg,
    GuardLemmas.xor_msb_toInt, GuardLemmas.xor_msb_toInt_comm]
  simp only [GuardLemmas.toInt_eq64, GuardLemmas.toNat_sub64,
    GuardLemmas.toNat_add64, GuardLemmas.toNat_ofNat64]
  (repeat' split)
  all_goals
    simp only [decide_eq_true_eq, Bool.not_eq_true, decide_eq_false_iff_not] at *
    (repeat' (split at *))
    first | trivial | omega | (constructor <;> first | rfl | omega)

def sysvPlans : WriterPlan × WriterPlan :=
  (readWriterTree sysvCfg sysvTree).get sysvIsSome

def sysvWriter : LinkedWriter 64 8 12 StreamB.view StreamB.image :=
  have heq : readWriterTree sysvCfg sysvTree = some sysvPlans :=
    (Option.some_get sysvIsSome).symm
  nativeLinkedWriter false 12 300 (-1) (-2) (-3) 3 0 1 2 1 0
    sysvTree sysvPlans.1 sysvPlans.2 StreamB.view StreamB.image StreamB.streamImage
    heq
    (by have hv := sysvValid; rw [heq] at hv; exact hv)

/-- End-to-end native `Published` composition with `Output.Ready`: proves writes,
    bounds, prefix on failure, preserved 64-bit terminal payload, untouched memory
    frame (`Keep`), and zero-store `-1` refusal on invalid destination spans. -/
theorem sysvPublished_compose {Req : Type → Type} {body : HaleIR.Structural.Bodies Req}
    {req : Req StreamB} {spec y : StreamB} {off room : W}
    (hready : HaleIR.Structural.Output.Ready body req StreamB.view spec room.toNat)
    (hcall : HaleIR.Structural.Runs body (.call req) y)
    (hsame : y = spec)
    (ctx : sysvWriter.Ctx) (Keep : W → Prop) (m : HaleMemory.Bytes)
    (imgSpan : HaleMemory.Span) (fuel outPtr dst : Nat)
    (hargs : sysvWriter.Ready ctx outPtr dst off room)
    (himg : imgSpan.stop ≤ sysvWriter.limit)
    (hdst : dst + 12 ≤ sysvWriter.limit)
    (hdisj : imgSpan.disjoint ⟨dst, 12⟩)
    (hstored : StoredImage 8 m imgSpan fuel (StreamB.image spec) outPtr)
    (hkeep : ∀ a, UnionSpan imgSpan ⟨dst, 12⟩ a → Keep a) :
    Published StreamB.view StreamB.image sysvWriter ctx Keep m imgSpan fuel outPtr dst off room spec :=
  sysvWriter.publish (Nat.le_refl 64) hready hcall hsame ctx Keep m imgSpan fuel outPtr dst
    hargs himg hdst hdisj hstored hkeep

/-! ### 3. Negative controls (must all fail closed) -/

/-- Negative control 1: wrapping `off + room > 16` guard accepts
    `off = 2^63 - 1, room = 1` (signed sum wraps to `-2^63 ≤ 16`) and fails `ValidPlans`. -/
def wrappingPlan : WriterPlan :=
  .fork ⟨8, .off, .lit 0, .lt⟩ .refuse
    (.fork ⟨8, .room, .lit 0, .lt⟩ .refuse
      (.fork ⟨8, .lit 16, .add .off .room, .lt⟩ .refuse .stop))

theorem wrapping_guard_rejected : ¬ ValidPlans 16 wrappingPlan wrappingPlan := by
  intro hv
  have h := hv (BitVec.ofNat 64 9223372036854775807) (1#64)
  revert h
  decide +kernel

/-- Negative control 2: IPSCCP-specialized guard missing `room < 0` accepts
    `off = 0, room = -1` (`16 - 0 >= -1` signed) and fails `ValidPlans`. -/
def missingRoomNegPlan : WriterPlan :=
  .fork ⟨8, .lit (16 ^^^ 9223372036854775808), .bxor .off (.lit 9223372036854775808), .lt⟩ .refuse
    (.fork ⟨8, .sub (.lit 16) .off, .room, .lt⟩ .refuse .stop)

theorem missing_room_neg_rejected : ¬ ValidPlans 16 missingRoomNegPlan missingRoomNegPlan := by
  intro hv
  have h := hv 0#64 (BitVec.ofInt 64 (-1))
  revert h
  decide +kernel

/-- Negative control 3: per-byte `off >= 16` check that accepts short region
    `(off = 12, room = 5)` on empty/terminal output fails `ValidPlans`. -/
def shortRegionAcceptPlan : WriterPlan :=
  .fork ⟨8, .off, .lit 0, .lt⟩ .refuse
    (.fork ⟨8, .room, .lit 0, .lt⟩ .refuse
      (.fork ⟨8, .lit 16, .off, .le⟩ .refuse .stop))

theorem short_region_accept_rejected : ¬ ValidPlans 16 shortRegionAcceptPlan shortRegionAcceptPlan := by
  intro hv
  have h := hv 12#64 5#64
  revert h
  decide +kernel

/-- Negative control 4: omitting the physical 1-byte store before recursion is rejected. -/
def noStoreTree : Tree :=
  .step (.load (.arg 1) 8) <|
  .step (.load (.read 0) 4) <|
  .branch ⟨4, .read 1, .lit 1, .eq⟩
    ( .branch ⟨8, .arg 4, .lit 0, .eq⟩
        (.ret (.lit 0))
        ( .step (.load (.plus (.read 0) 12) 8) <|
          .step (.call 200 [.arg 0, .read 2, .arg 2, .plus (.arg 3) 1, .plus (.arg 4) (-1)] []) <|
          .ret (.plus (.result 3) 1) ) )
    (.ret (.lit 0))

theorem missing_store_rejected : readWriterTree armCfg noStoreTree = none := by
  decide +kernel

/-- Negative control 5: storing at wrong offset `dst + 1` instead of `dst + off` is rejected. -/
def wrongOffsetTree : Tree :=
  .step (.load (.arg 1) 8) <|
  .step (.load (.read 0) 4) <|
  .branch ⟨4, .read 1, .lit 1, .eq⟩
    ( .branch ⟨8, .arg 4, .lit 0, .eq⟩
        (.ret (.lit 0))
        ( .step (.load (.plus (.read 0) 4) 8) <|
          .step (.load (.plus (.read 0) 12) 8) <|
          .step (.store (.add (.arg 2) (.lit 1)) 1 (.band (.read 2) (.lit 255))) <|
          .step (.call 200 [.arg 0, .read 3, .arg 2, .plus (.arg 3) 1, .plus (.arg 4) (-1)] []) <|
          .ret (.plus (.result 5) 1) ) )
    (.ret (.lit 0))

theorem wrong_offset_rejected : readWriterTree armCfg wrongOffsetTree = none := by
  decide +kernel

/-- Negative control 6: leaking an unreleased scratch subregion is rejected. -/
def leakedScratchTree : Tree :=
  .step (.call 100 [.arg 0] []) <|
  .step (.call 101 [.arg 0] []) <|
  .ret (.lit 0)

theorem leaked_scratch_rejected : readWriterTree armCfg leakedScratchTree = none := by
  decide +kernel

end LinkedOutputTests
