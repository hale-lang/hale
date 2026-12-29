/- Native 64-bit (`ARM64` and `SysV x86-64`) physical output-buffer entry
   decoder and `LinkedWriter` bridge.

   Reads a private 5-parameter Hale native arena-ABI writer entry
   `(arena, ..., -> i64)` directly from its executable text window on
   AArch64 (`X0..X4`, including ARMv8.5 `CCMP` condition fusion) or
   System V x86-64 (`RDI, RSI, RDX, RCX, R8`), extending
   `HaleTrace.Arm.step` / `HaleTrace.step` locally with 1-byte non-frame
   stores (`STRB` / `STURB` / `MOV r/m8, r8`) and x86 sign-flag conditional
   branches (`JS` / `JNS` after `TEST`/`OR`/`AND`/`XOR`), projecting ABI
   call arities for 5-arg self-recursion and 1-arg scratch subregion
   routines, and instantiating `HaleTrace.Output.nativeLinkedWriter` at
   `bits = 64, ptrBytes = 8, limit = 2^64`. -/
namespace HaleNative.Output
open HaleTrace hiding W
open HaleWord (W)

structure OutputEntry where
  arm : Bool
  address : Nat
  code : List Nat
  createId : Int
  setId : Int
  releaseId : Int
  deriving DecidableEq, Repr

def OutputEntry.selfId (e : OutputEntry) : Int := (e.address : Int)

def OutputEntry.wellFormed (e : OutputEntry) : Bool :=
  !e.code.isEmpty &&
  e.code.all (· < 256) &&
  (!e.arm || (e.address % 4 == 0 && e.code.length % 4 == 0))

def writerCfg (e : OutputEntry) (capacity : Nat)
    (xsSlot dstSlot offSlot roomSlot byteTag tailSlot : Nat) :
    HaleTrace.Output.WriterCfg :=
  HaleTrace.Output.nativeWriterCfg e.arm capacity e.selfId e.createId e.setId e.releaseId
    xsSlot dstSlot offSlot roomSlot byteTag tailSlot

private def storeByte (s : State) (a : Term) (v : Term) (nextPc : Nat) : Option Next :=
  match a with
  | .frame o => s.store (.frame o) 1 v nextPc
  | _ =>
    let masked := match v with
      | .lit n => Term.lit (n % 256)
      | t => .band t (.lit 255)
    let seen := s.exposed || masked.hasFrame
    some (.emit (.store a 1 masked) nextPc { s with site := s.site + 1, exposed := seen })

private def armCondHolds (cond nzcv : Nat) : Bool :=
  let n := (nzcv >>> 3) % 2 == 1
  let z := (nzcv >>> 2) % 2 == 1
  let c := (nzcv >>> 1) % 2 == 1
  let v := nzcv % 2 == 1
  match cond with
  | 0 => z
  | 1 => !z
  | 2 => c
  | 3 => !c
  | 4 => n
  | 5 => !n
  | 6 => v
  | 7 => !v
  | 8 => c && !z
  | 9 => !c || z
  | 10 => n == v
  | 11 => n != v
  | 12 => !z && (n == v)
  | 13 => z || (n != v)
  | _ => true

private def armCondTest (cond : Nat) (s : State) : Option (Test × Bool) := do
  let c ← s.flags
  if cond == 0 then return (c, true)
  if cond == 1 then return (c, false)
  if cond == 2 || cond == 3 || cond == 8 || cond == 9 then
    let t ← s.unsigned (if cond < 4 then .lt else .le)
    return (t, cond == 3 || cond == 9)
  match cond with
  | 10 => return (← c.signedOrder .lt, false)
  | 11 => return (← c.signedOrder .lt, true)
  | 12 => return (← c.signedOrder .le, false)
  | 13 => return (← c.signedOrder .le, true)
  | _ => none

private inductive ArmNext where
  | base (n : Next) (nzcv : Option Nat)
  | ccmpFork (c : Test) (pc : Nat) (sYes : State) (nzcvYes : Option Nat)
      (sNo : State) (nzcvNo : Option Nat)

private def nextNzcv (prev : Option Nat) : Next → Option Nat
  | .go _ s' => if s'.flags.isSome then none else prev
  | .jump .. => none
  | .emit (.call ..) _ _ => none
  | .emit _ _ s' => if s'.flags.isSome then none else prev
  | .emit2 e1 e2 _ s' =>
    match e1, e2 with
    | .call .., _ | _, .call .. => none
    | _, _ => if s'.flags.isSome then none else prev
  | .emits es _ s' =>
    if (es.any fun | .call .. => true | _ => false) || s'.flags.isSome then none else prev
  | .fork _ _ _ _ | .done _ => prev

private def stepArm (base : Nat) (quiet : List Int) (code : List Nat) (pc : Nat)
    (s : State) (nzcv : Option Nat) : Option ArmNext := do
  guard ((base + pc) % 4 == 0)
  let w ← HaleTrace.le32 code pc
  let rd := w % 32
  let rn := (w >>> 5) % 32
  -- B.cond when hardware NZCV holds an immediate literal from a falsified CCMP.
  if let some bits := nzcv then
    if w &&& 0xff000010 == 0x54000000 then
      let off := 4 * Arm.field w 5 19
      let target ← inside code ((pc : Int) + off)
      let nextPc := if armCondHolds (w % 16) bits then target else pc + 4
      return .base (.go nextPc s) (some bits)
  -- CCMP Rn, #imm5|Rm, #nzcv, cond (`0x7a400000` / `0xfa400000` with bits 10 and 4 clear).
  if w &&& 0x7fe00410 == 0x7a400000 then
    let whole := w >>> 31 == 1
    let bytes := if whole then 8 else 4
    let immForm := (w >>> 11) % 2 == 1
    let rawField := (w >>> 16) % 32
    let cond := (w >>> 12) % 16
    let fallbackBits := w % 16
    let lhs := if rn == 31 then Term.lit 0 else s.get rn
    let c2 : Test :=
      if immForm then s.compare bytes lhs rawField
      else ⟨bytes, lhs, if rawField == 31 then .lit 0 else s.get rawField, .eq⟩
    let sCmp := s.subtracted c2
    let sLit := { s with flags := none, carry := none }
    match nzcv with
    | some bits =>
      if armCondHolds cond bits then
        return .base (.go (pc + 4) sCmp) none
      return .base (.go (pc + 4) sLit) (some fallbackBits)
    | none =>
      let (c1, holdsWhenTrue) ← armCondTest cond s
      if holdsWhenTrue then
        return .ccmpFork c1 (pc + 4) sCmp none sLit (some fallbackBits)
      return .ccmpFork c1 (pc + 4) sLit (some fallbackBits) sCmp none
  -- Register-offset 1-byte load/store: LDRB/STRB Wt, [Xn, Xm] (option = 011 LSL/UXTX or 111 SXTX, S = 0).
  if (w &&& 0xffa0fc00 == 0x38206800 || w &&& 0xffa0fc00 == 0x3820e800) then
    let rm := (w >>> 16) % 32
    guard (rn != 31 && rm != 31)
    let b := s.get rn
    let i := s.get rm
    guard (!b.hasFrame && !i.hasFrame)
    let a := Term.add b i
    if (w >>> 22) % 2 == 1 then
      guard (rd != 31)
      let nxt ← s.load a 1 rd (pc + 4)
      return .base nxt (nextNzcv nzcv nxt)
    let nxt ← storeByte s a (if rd == 31 then .lit 0 else s.get rd) (pc + 4)
    return .base nxt (nextNzcv nzcv nxt)
  -- Unsigned scaled immediate 1-byte store: STRB Wt, [Xn, #imm12] (non-frame).
  if w &&& 0xffc00000 == 0x39000000 && rn != 31 then
    let d : Int := ((w >>> 10) % 4096 : Nat)
    let a := (s.get rn).offset d
    if !a.hasFrame then
      let nxt ← storeByte s a (if rd == 31 then .lit 0 else s.get rd) (pc + 4)
      return .base nxt (nextNzcv nzcv nxt)
  -- Signed unscaled immediate 1-byte store: STURB Wt, [Xn, #simm9] (non-frame).
  if w &&& 0xffe00c00 == 0x38000000 && rn != 31 then
    let a := (s.get rn).offset (Arm.field w 12 9)
    if !a.hasFrame then
      let nxt ← storeByte s a (if rd == 31 then .lit 0 else s.get rd) (pc + 4)
      return .base nxt (nextNzcv nzcv nxt)
  let nxt ← Arm.step base [] quiet code pc s
  return .base nxt (nextNzcv nzcv nxt)

private def exploreArm (quiet : List Int) :
    Nat → List Nat → Nat → Nat → State → Option Nat → Tree
  | _, _, 0, pc, _, _ => .stuck pc
  | curBase, curCode, fuel + 1, pc, s, nzcv =>
    match stepArm curBase quiet curCode pc s nzcv with
    | none => .stuck pc
    | some (.ccmpFork c pc' sYes nzYes sNo nzNo) =>
      if c.hasMarker then .stuck pc
      else
        .branch c
          (exploreArm quiet curBase curCode fuel pc' { sYes with facts := (c, true) :: sYes.facts } nzYes)
          (exploreArm quiet curBase curCode fuel pc' { sNo with facts := (c, false) :: sNo.facts } nzNo)
    | some (.base (.go pc' s') nz') =>
      exploreArm quiet curBase curCode fuel pc' s' nz'
    | some (.base (.jump base' code' pc' s') nz') =>
      exploreArm quiet base' code' fuel pc' s' nz'
    | some (.base (.emit e pc' s') nz') =>
      if e.hasMarker then .stuck pc
      else .step e (exploreArm quiet curBase curCode fuel pc' s' nz')
    | some (.base (.emit2 e1 e2 pc' s') nz') =>
      if e1.hasMarker || e2.hasMarker then .stuck pc
      else .step e1 (.step e2 (exploreArm quiet curBase curCode fuel pc' s' nz'))
    | some (.base (.emits es pc' s') nz') =>
      if es.any Event.hasMarker then .stuck pc
      else es.foldr .step (exploreArm quiet curBase curCode fuel pc' s' nz')
    | some (.base (.fork c yes no s') nz') =>
      if c.hasMarker then .stuck pc
      else
        .branch c
          (exploreArm quiet curBase curCode fuel yes { s' with facts := (c, true) :: s'.facts } nz')
          (exploreArm quiet curBase curCode fuel no { s' with facts := (c, false) :: s'.facts } nz')
    | some (.base (.done t) _) =>
      if t.hasMarker then .stuck pc else t

private def stepSysV (base : Nat) (quiet : List Int) (code : List Nat) (pc : Nat)
    (s : State) : Option Next := do
  let b0 ← code[pc]?
  -- JS (0x78) and JNS (0x79) rel8 after a zero-RHS comparison (`TEST`, `OR`, `AND`, `XOR`, `CMP r, 0`),
  -- where OF = 0 so SF = 1 iff the signed value is `< 0`.
  if b0 == 0x78 || b0 == 0x79 then
    let c ← s.flags
    guard (c.b == .lit 0 && (c.bytes == 4 || c.bytes == 8))
    let c ← c.signedOrder .lt
    let target ← inside code ((pc + 2 : Nat) + signed (← code[pc + 1]?) 8)
    return if b0 == 0x78 then .fork c target (pc + 2) s else .fork c (pc + 2) target s
  -- JS (0x0f 0x88) and JNS (0x0f 0x89) rel32 under the same zero-RHS flag invariant.
  if b0 == 0x0f && (code[pc + 1]? == some 0x88 || code[pc + 1]? == some 0x89) then
    let b1 ← code[pc + 1]?
    let c ← s.flags
    guard (c.b == .lit 0 && (c.bytes == 4 || c.bytes == 8))
    let c ← c.signedOrder .lt
    let target ← inside code ((pc + 6 : Nat) + signed (← HaleTrace.le32 code (pc + 2)) 32)
    return if b1 == 0x88 then .fork c target (pc + 6) s else .fork c (pc + 6) target s
  -- MOV r/m8, r8 (opcode 0x88, optionally preceded by a non-REX.W prefix 0x40..0x47).
  let rex := if 0x40 ≤ b0 && b0 < 0x50 then b0 else 0
  let p := if rex == 0 then pc else pc + 1
  if rex < 0x48 && code[p]? == some 0x88 then
    let (reg, operand, next) ← modrm base code (p + 1) rex 0 s
    guard (reg != 4 && (rex != 0 || reg < 4))
    match operand with
    | .mem a =>
      return ← storeByte s a (s.get reg) next
    | .reg r =>
      guard (r != 4 && (rex != 0 || r < 4))
      let kept := Term.band (s.get r) (.lit (2^64 - 256))
      let low := Term.band (s.get reg) (.lit 255)
      return .go next (s.put r (.bor kept low))
  HaleTrace.step base [] quiet code pc s

private def trimCalls (selfId : Int) (quiet : List Int) : Tree → Tree
  | .step (.call fn args []) rest =>
    let args' :=
      if fn == selfId && 5 ≤ args.length then args.take 5
      else if quiet.contains fn && 1 ≤ args.length then args.take 1
      else args
    .step (.call fn args' []) (trimCalls selfId quiet rest)
  | .step ev rest => .step ev (trimCalls selfId quiet rest)
  | .branch c y n => .branch c (trimCalls selfId quiet y) (trimCalls selfId quiet n)
  | t => t

/-- Decode the executable writer window `e` into a `HaleTrace.Tree`. -/
def readTree (e : OutputEntry) : Tree :=
  let quiet := [e.createId, e.setId, e.releaseId]
  let raw :=
    if e.arm then
      exploreArm quiet e.address e.code 512 0 {} none
    else
      explore (fun b c => stepSysV b quiet c) e.address e.code 512 0 {}
  trimCalls e.selfId quiet raw

/-- Decode `e` and extract its terminal and byte `WriterPlan`s in one pass. -/
def readPlans (e : OutputEntry) (capacity : Nat)
    (xsSlot dstSlot offSlot roomSlot byteTag tailSlot : Nat) :
    Option (HaleTrace.Output.WriterPlan × HaleTrace.Output.WriterPlan) := do
  guard e.wellFormed
  HaleTrace.Output.readWriterTree
    (writerCfg e capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot)
    (readTree e)

theorem readWriterTree_of_readPlans {e : OutputEntry} {capacity : Nat}
    {xsSlot dstSlot offSlot roomSlot byteTag tailSlot : Nat}
    (his : (readPlans e capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot).isSome = true) :
    let pair := (readPlans e capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot).get his
    HaleTrace.Output.readWriterTree
      (writerCfg e capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot)
      (readTree e) = some (pair.1, pair.2) := by
  intro pair
  have h : readPlans e capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot =
      some (pair.1, pair.2) := (Option.some_get his).symm
  unfold readPlans at h
  cases hwf : e.wellFormed with
  | false => simp [hwf, guard, failure, Option.bind_eq_bind] at h
  | true => simpa [hwf, guard, Option.bind_eq_bind] using h

theorem validPlans_of_readPlans {e : OutputEntry} {capacity : Nat}
    {xsSlot dstSlot offSlot roomSlot byteTag tailSlot : Nat}
    (hplans : ∃ pt pb,
      readPlans e capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot = some (pt, pb) ∧
      HaleTrace.Output.ValidPlans capacity pt pb)
    (his : (readPlans e capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot).isSome = true) :
    let pair := (readPlans e capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot).get his
    HaleTrace.Output.ValidPlans capacity pair.1 pair.2 := by
  intro pair
  obtain ⟨pt, pb, hdec, hval⟩ := hplans
  have hp : (pt, pb) = pair :=
    Option.some.inj (hdec.symm.trans (Option.some_get his).symm)
  have hp1 : pt = pair.1 := congrArg Prod.fst hp
  have hp2 : pb = pair.2 := congrArg Prod.snd hp
  rwa [← hp1, ← hp2]

mutual
/-- Bridge `HaleNative.Spine.Image` (emitted for `NativeMapN_F.Output.image`)
    into target-neutral `HaleTrace.Output.Image` via structural recursion. -/
def toOutputImage : HaleNative.Spine.Image → HaleTrace.Output.Image
  | .word v => .word v
  | .ref x => .ref (toOutputImage x)
  | .node tag fields => .node tag (toOutputImageList fields)

def toOutputImageList : List HaleNative.Spine.Image → List HaleTrace.Output.Image
  | [] => []
  | x :: xs => toOutputImage x :: toOutputImageList xs
end

/-- Construct a verified 64-bit native `LinkedWriter` (`ARM64` or `SysV x86-64`)
    from its decoded executable window `e`. -/
def nativeLinkedWriter (e : OutputEntry) (capacity : Nat)
    (xsSlot dstSlot offSlot roomSlot byteTag tailSlot : Nat)
    (pt pb : HaleTrace.Output.WriterPlan)
    {A : Type} (v : HaleIR.Structural.Output.View A)
    (nativeImg : A → HaleNative.Spine.Image)
    (hstream : HaleTrace.Output.StreamImage v (fun x => toOutputImage (nativeImg x)) byteTag tailSlot)
    (hread : HaleTrace.Output.readWriterTree
      (writerCfg e capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot)
      (readTree e) = some (pt, pb))
    (hplans : HaleTrace.Output.ValidPlans capacity pt pb) :
    HaleTrace.Output.LinkedWriter 64 8 capacity v (fun x => toOutputImage (nativeImg x)) :=
  HaleTrace.Output.nativeLinkedWriter
    e.arm capacity e.selfId e.createId e.setId e.releaseId
    xsSlot dstSlot offSlot roomSlot byteTag tailSlot
    (readTree e) pt pb v (fun x => toOutputImage (nativeImg x))
    hstream hread hplans

theorem nativeLinkedWriter_spec
    {e : OutputEntry} {capacity : Nat}
    {xsSlot dstSlot offSlot roomSlot byteTag tailSlot : Nat}
    {pt pb : HaleTrace.Output.WriterPlan}
    {A : Type} {v : HaleIR.Structural.Output.View A}
    {nativeImg : A → HaleNative.Spine.Image}
    {hstream : HaleTrace.Output.StreamImage v (fun x => toOutputImage (nativeImg x)) byteTag tailSlot}
    {hread : HaleTrace.Output.readWriterTree
      (writerCfg e capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot)
      (readTree e) = some (pt, pb)}
    {hplans : HaleTrace.Output.ValidPlans capacity pt pb}
    {w : HaleTrace.Output.LinkedWriter 64 8 capacity v (fun x => toOutputImage (nativeImg x))}
    (hw : w = nativeLinkedWriter e capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot
      pt pb v nativeImg hstream hread hplans) :
    w.Ctx = HaleTrace.Env ∧
    w.limit = 2^64 ∧
    w.byteTag = byteTag ∧
    w.tailSlot = tailSlot ∧
    HEq w.Ready
      (HaleTrace.Output.WriterReady
        (writerCfg e capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot)) ∧
    HEq w.Exec
      (fun (ctx : HaleTrace.Env) R Wset m post =>
        HaleTrace.Output.ExecRec R Wset e.selfId
          (writerCfg e capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot).quiet
          (if e.arm then 31 else 4)
          (if e.arm then [0, 1, 2, 3, 4] else [7, 6, 2, 1, 8])
          (readTree e) (readTree e) ctx 0 (fun _ => 8) m post) := by
  subst hw
  exact ⟨rfl, rfl, rfl, rfl, HEq.rfl, HEq.rfl⟩

/-! ### Operational native producer, recursive worker, and deep-copier execution

Connects linked native producer entries (`caller` -> `worker` -> `copier`, or
direct `worker` -> `copier`) on `ARM64` and `SysV x86-64` to byte-addressed
memory (`HaleMemory.Bytes`), deriving `HaleTrace.Output.StoredImage` at the
actual returned pointer (`X0` on ARM64, `RAX` on SysV x86-64) under explicit
ownership, allocation-budget, and nonaliasing premises, and composing with
`LinkedWriter.publish` for the very same output value. -/

mutual
/-- Count constructor nodes in a `HaleNative.Spine.Image`. -/
def imageNodes : HaleNative.Spine.Image → Nat
  | .word _ => 0
  | .ref x => imageNodes x
  | .node _ fs => 1 + imageNodesList fs

def imageNodesList : List HaleNative.Spine.Image → Nat
  | [] => 0
  | x :: xs => imageNodes x + imageNodesList xs
end

set_option linter.unusedSimpArgs false
local instance : Inhabited Term := ⟨.lit 0⟩

/-- Concrete upper bound on bytes reserved in `callerSpan` by a producer
    caller, its recursive worker (`stepCap` bytes of local allocations per
    input node plus one deep copy of the intermediate output), and the caller's
    final deep copy (`copyCap` bytes per output node). -/
def producerBudget (stepCap copyCap : Nat)
    (inImg outImg : HaleNative.Spine.Image) : Nat :=
  let nIn := imageNodes inImg
  let nOut := imageNodes outImg
  nIn * (stepCap + copyCap * nOut) + copyCap * nOut

/-- Concrete upper bound on bytes reserved in `callerSpan` by a direct worker
    invocation without an outer wrapper caller. -/
def workerBudget (stepCap copyCap : Nat)
    (inImg outImg : HaleNative.Spine.Image) : Nat :=
  let nIn := imageNodes inImg
  let nOut := imageNodes outImg
  nIn * (stepCap + copyCap * nOut)

private theorem toOutputImageList_eq_map :
    ∀ fs : List HaleNative.Spine.Image,
      toOutputImageList fs = fs.map toOutputImage
  | [] => rfl
  | x :: xs => by simp [toOutputImageList, toOutputImageList_eq_map xs]

theorem toOutputImage_row (r : HaleNative.Spine.Row) (child : HaleNative.Spine.Image) :
    toOutputImage (r.image child) =
      .node r.tag (r.fields.map fun
        | some v => .word v
        | none => .ref (toOutputImage child)) := by
  unfold HaleNative.Spine.Row.image
  simp only [toOutputImage, toOutputImageList_eq_map, List.map_map]
  congr 1
  apply List.map_congr_left
  intro x _
  cases x <;> rfl

private theorem imageNodesList_row_fields (child : HaleNative.Spine.Image) :
    ∀ fs : List (Option W),
      imageNodesList (fs.map fun | some v => .word v | none => .ref child) =
        (fs.countP Option.isNone) * imageNodes child
  | [] => by simp [imageNodesList]
  | some _ :: tl => by
    simp [imageNodesList, imageNodes, imageNodesList_row_fields child tl]
  | none :: tl => by
    simp only [List.map_cons, imageNodesList, imageNodes, List.countP_cons, Option.isNone,
      ite_true, imageNodesList_row_fields child tl]
    rw [Nat.add_mul, Nat.one_mul, Nat.add_comm]

theorem imageNodes_row (r : HaleNative.Spine.Row) (child : HaleNative.Spine.Image) :
    imageNodes (r.image child) = 1 + (r.fields.countP Option.isNone) * imageNodes child := by
  unfold HaleNative.Spine.Row.image
  dsimp only [imageNodes]
  exact congrArg (1 + ·) (imageNodesList_row_fields child r.fields)

theorem imageNodes_pos_of_row (r : HaleNative.Spine.Row) (child : HaleNative.Spine.Image) :
    1 ≤ imageNodes (r.image child) := by
  rw [imageNodes_row]; omega

private theorem countP_isNone_zero_of_all_isSome :
    ∀ fs : List (Option W), fs.all Option.isSome = true → fs.countP Option.isNone = 0
  | [], _ => rfl
  | some _ :: tl, h => by
    simp only [List.all_cons, Option.isSome, Bool.true_and] at h
    simpa [List.countP_cons, Option.isNone] using countP_isNone_zero_of_all_isSome tl h
  | none :: _, h => by simp [Option.isSome] at h

theorem imageNodes_leaf_row {r : HaleNative.Spine.Row}
    (hall : r.fields.all Option.isSome = true) (child : HaleNative.Spine.Image) :
    imageNodes (r.image child) = 1 := by
  rw [imageNodes_row, countP_isNone_zero_of_all_isSome r.fields hall, Nat.zero_mul, Nat.add_zero]

private theorem countP_isNone_pos_of_contains_none :
    ∀ fs : List (Option W), fs.contains none = true → 1 ≤ fs.countP Option.isNone
  | [], h => by simp at h
  | some _ :: tl, h => by
    rw [List.contains_cons] at h
    simp only [Bool.or_eq_true, beq_iff_eq] at h
    rcases h with h0 | htl
    · cases h0
    · simpa [List.countP_cons, Option.isNone] using countP_isNone_pos_of_contains_none tl htl
  | none :: tl, _ => by
    simp only [List.countP_cons, Option.isNone, ite_true]
    omega

theorem imageNodes_child_le {r : HaleNative.Spine.Row}
    (hhas : r.fields.contains none = true) (child : HaleNative.Spine.Image) :
    1 + imageNodes child ≤ imageNodes (r.image child) := by
  rw [imageNodes_row]
  have hpos := countP_isNone_pos_of_contains_none r.fields hhas
  have hmul : 1 * imageNodes child ≤ (r.fields.countP Option.isNone) * imageNodes child :=
    Nat.mul_le_mul_right _ hpos
  omega

private theorem count_map_isNone :
    ∀ fs : List (Option W), (fs.map Option.isNone).count true = fs.countP Option.isNone
  | [] => rfl
  | x :: tl => by
    cases x <;> simp [List.count_cons, List.countP_cons, Option.isNone, count_map_isNone tl]

theorem imageNodes_one_child {r : HaleNative.Spine.Row}
    (hhas : r.fields.contains none = true)
    (hone : (r.fields.map Option.isNone).count true ≤ 1)
    (child : HaleNative.Spine.Image) :
    imageNodes (r.image child) = 1 + imageNodes child := by
  rw [imageNodes_row]
  have hpos := countP_isNone_pos_of_contains_none r.fields hhas
  rw [count_map_isNone] at hone
  have hc : r.fields.countP Option.isNone = 1 := by omega
  rw [hc, Nat.one_mul]

/-! ### Little-endian wide stores and `StoredImage` row pack/unpack lemmas -/

theorem readLE_prefix {m : HaleMemory.Bytes} {p k n : Nat} (hkn : k ≤ n) :
    HaleMemory.readLE m p k = HaleMemory.readLE m p n % 256^k := by
  induction k generalizing p n with
  | zero => simp [HaleMemory.readLE, Nat.mod_one]
  | succ k ih =>
    cases n with
    | zero => omega
    | succ n =>
      simp only [HaleMemory.readLE]
      rw [ih (by omega : k ≤ n)]
      let X := HaleMemory.readLE m (p + 1) n
      have hbyte : (m p).toNat < 256 := (m p).isLt
      have hrem : X % 256^k < 256^k := Nat.mod_lt _ (Nat.pow_pos (by decide))
      have hpow : 256^(k + 1) = 256 * 256^k := Nat.pow_succ'
      symm
      calc ((m p).toNat + 256 * X) % 256^(k + 1)
          = ((m p).toNat + 256 * (256^k * (X / 256^k) + X % 256^k)) % (256 * 256^k) := by
              rw [Nat.div_add_mod, hpow]
        _ = (((m p).toNat + 256 * (X % 256^k)) + (256 * 256^k) * (X / 256^k)) % (256 * 256^k) := by
              congr 1
              rw [Nat.mul_add, ← Nat.mul_assoc, Nat.add_comm (256 * 256^k * _), ← Nat.add_assoc]
        _ = ((m p).toNat + 256 * (X % 256^k)) % (256 * 256^k) := Nat.add_mul_mod_self_left _ _ _
        _ = (m p).toNat + 256 * (X % 256^k) := Nat.mod_eq_of_lt (by omega)

theorem heap_store_at (m : HaleMemory.Bytes) {d k : Nat}
    (hfit : d + k ≤ 2^64) (v : W) :
    (HaleTrace.Output.heap m).store (BitVec.ofNat 64 d) k v =
      HaleTrace.Output.heap (HaleMemory.replace m ⟨d, k⟩ (HaleMemory.octets v.toNat)) := by
  cases k with
  | zero =>
    funext p
    have hnot : ¬ (HaleMemory.Span.mk d 0).contains p.toNat := by
      simp only [HaleMemory.Span.contains, HaleMemory.Span.stop]; omega
    simp [HaleTrace.Output.Heap.store, HaleTrace.Output.heap, HaleMemory.outside hnot]
  | succ k' =>
    funext p
    unfold HaleTrace.Output.Heap.store HaleTrace.Output.heap HaleMemory.replace
    have hd : (BitVec.ofNat 64 d).toNat = d := Nat.mod_eq_of_lt (by omega)
    have hp : p.toNat < 2^64 := p.isLt
    by_cases hge : d ≤ p.toNat
    · have hsub : (p - BitVec.ofNat 64 d).toNat = p.toNat - d := by
        rw [BitVec.toNat_sub, hd]
        omega
      rw [hsub]
      by_cases hlt : p.toNat - d < k' + 1
      · have hcont : (HaleMemory.Span.mk d (k' + 1)).contains p.toNat := by
          simp only [HaleMemory.Span.contains, HaleMemory.Span.stop]; omega
        rw [ite_eq_left hlt, ite_eq_left hcont]
      · have hnot : ¬ (HaleMemory.Span.mk d (k' + 1)).contains p.toNat := by
          simp only [HaleMemory.Span.contains, HaleMemory.Span.stop]; omega
        rw [ite_eq_right hlt, ite_eq_right hnot]
    · have hsub : (p - BitVec.ofNat 64 d).toNat = p.toNat + 2^64 - d := by
        rw [BitVec.toNat_sub, hd]
        omega
      have hnlt : ¬ ((p - BitVec.ofNat 64 d).toNat < k' + 1) := by omega
      have hnot : ¬ (HaleMemory.Span.mk d (k' + 1)).contains p.toNat := by
        simp only [HaleMemory.Span.contains, HaleMemory.Span.stop]; omega
      rw [ite_eq_right hnlt, ite_eq_right hnot]

theorem fieldAt_write (m : HaleMemory.Bytes) {span : HaleMemory.Span} {p k : Nat} {v : W}
    (hins : (HaleMemory.Span.mk p k).inside span)
    (hbound : (k = 4 ∧ v.toNat < 2^32) ∨ k = 8) :
    HaleTrace.Output.FieldAt
      (HaleMemory.replace m ⟨p, k⟩ (HaleMemory.octets v.toNat))
      span p k v.toNat := by
  refine ⟨hins, ?_⟩
  rw [HaleMemory.readWritten]
  rcases hbound with ⟨rfl, hlt⟩ | rfl
  · exact Nat.mod_eq_of_lt hlt
  · exact Nat.mod_eq_of_lt v.isLt

theorem fieldAt_frame {m : HaleMemory.Bytes} {span b : HaleMemory.Span}
    {p k val : Nat} (w : HaleMemory.Bytes)
    (hdisj : (HaleMemory.Span.mk p k).disjoint b)
    (hf : HaleTrace.Output.FieldAt m span p k val) :
    HaleTrace.Output.FieldAt (HaleMemory.replace m b w) span p k val :=
  ⟨hf.1, (HaleMemory.readFrame hdisj m w).trans hf.2⟩

theorem fieldAt_widen {m : HaleMemory.Bytes} {s₁ s₂ : HaleMemory.Span}
    (hsub : s₁.inside s₂) {p k val : Nat}
    (hf : HaleTrace.Output.FieldAt m s₁ p k val) :
    HaleTrace.Output.FieldAt m s₂ p k val := by
  refine ⟨?_, hf.2⟩
  have h1 := hf.1
  simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at h1 hsub ⊢
  omega

theorem storedImage_frame {m : HaleMemory.Bytes} {span b : HaleMemory.Span}
    (w : HaleMemory.Bytes) (hdisj : span.disjoint b)
    {fuel : Nat} {img : HaleTrace.Output.Image} {p : Nat}
    (hs : HaleTrace.Output.StoredImage 8 m span fuel img p) :
    HaleTrace.Output.StoredImage 8 (HaleMemory.replace m b w) span fuel img p := by
  refine hs.congr fun q hq => ?_
  have hnot : ¬ b.contains q := by
    simp only [HaleMemory.Span.disjoint, HaleMemory.Span.contains, HaleMemory.Span.stop] at hdisj hq ⊢
    omega
  exact (HaleMemory.outside hnot m w).symm

theorem storedImage_widen {m : HaleMemory.Bytes} {s₁ s₂ : HaleMemory.Span}
    (hsub : s₁.inside s₂) {fuel : Nat} {img : HaleTrace.Output.Image} {p : Nat}
    (hs : HaleTrace.Output.StoredImage 8 m s₁ fuel img p) :
    HaleTrace.Output.StoredImage 8 m s₂ fuel img p := by
  induction hs with
  | word hf => exact .word (fieldAt_widen hsub hf)
  | ref hp _ ih => exact .ref (fieldAt_widen hsub hp) ih
  | node hp htag _ ih =>
    exact .node (fieldAt_widen hsub hp) (fieldAt_widen hsub htag) (fun j c hj => ih j c hj)

theorem storedImage_row_unpack {m : HaleMemory.Bytes} {span : HaleMemory.Span}
    {fuel : Nat} {r : HaleNative.Spine.Row} {child : HaleNative.Spine.Image} {ptr : Nat}
    (hs : HaleTrace.Output.StoredImage 8 m span fuel (toOutputImage (r.image child)) ptr) :
    ∃ fuel' q,
      fuel = fuel' + 1 ∧
      r.tag < 2^32 ∧
      HaleTrace.Output.FieldAt m span ptr 8 q ∧
      HaleTrace.Output.FieldAt m span q 4 r.tag ∧
      (∀ j wv, r.fields[j]? = some (some wv) →
        HaleTrace.Output.FieldAt m span (q + 4 + 8 * j) 8 wv.toNat) ∧
      (∀ j, r.fields[j]? = some none →
        ∃ cp, HaleTrace.Output.FieldAt m span (q + 4 + 8 * j) 8 cp ∧
          HaleTrace.Output.StoredImage 8 m span fuel' (toOutputImage child) cp) := by
  rw [toOutputImage_row] at hs
  cases hs with
  | @node fuel' _ q _ _ hwrap htag hchildren =>
    have htag_lt : r.tag < 2^32 := by
      have hread := htag.2
      have hbound : ∀ (n p : Nat), HaleMemory.readLE m p n < 256^n := by
        intro n
        induction n with
        | zero => intro _; simp [HaleMemory.readLE]
        | succ n ih =>
          intro p
          simp only [HaleMemory.readLE, Nat.pow_succ']
          have hb := (m p).isLt
          have ht := ih (p + 1)
          omega
      have := hbound 4 q
      omega
    refine ⟨fuel', q, rfl, htag_lt, hwrap, htag, ?_, ?_⟩
    · intro j wv hj
      have hmap : (r.fields.map (fun x => match x with
          | some v => HaleTrace.Output.Image.word v
          | none => .ref (toOutputImage child)))[j]? = some (.word wv) := by
        simp [hj]
      cases hchildren j (.word wv) hmap with
      | word hf => exact hf
    · intro j hj
      have hmap : (r.fields.map (fun x => match x with
          | some v => HaleTrace.Output.Image.word v
          | none => .ref (toOutputImage child)))[j]? = some (.ref (toOutputImage child)) := by
        simp [hj]
      cases hchildren j (.ref (toOutputImage child)) hmap with
      | @ref _ _ _ cp hcp hchild => exact ⟨cp, hcp, hchild⟩

theorem storedImage_row_pack_leaf {m : HaleMemory.Bytes} {span : HaleMemory.Span}
    {r : HaleNative.Spine.Row} {child : HaleNative.Spine.Image} {ptr q : Nat}
    (hall : r.fields.all Option.isSome = true)
    (hwrap : HaleTrace.Output.FieldAt m span ptr 8 q)
    (htag : HaleTrace.Output.FieldAt m span q 4 r.tag)
    (hwords : ∀ j wv, r.fields[j]? = some (some wv) →
      HaleTrace.Output.FieldAt m span (q + 4 + 8 * j) 8 wv.toNat) :
    HaleTrace.Output.StoredImage 8 m span 1 (toOutputImage (r.image child)) ptr := by
  rw [toOutputImage_row]
  refine .node hwrap htag ?_
  intro j c hj
  rw [List.getElem?_map] at hj
  cases hfj : r.fields[j]? with
  | none => simp [hfj] at hj
  | some opt =>
    rw [hfj] at hj
    cases opt with
    | some wv =>
      simp only [Option.map_some, Option.some.injEq] at hj
      subst hj
      exact .word (hwords j wv hfj)
    | none =>
      have hmem : none ∈ r.fields := List.mem_of_getElem? hfj
      have hsome := (List.all_eq_true.mp hall) none hmem
      simp [Option.isSome] at hsome

theorem storedImage_row_pack_child {m : HaleMemory.Bytes} {span : HaleMemory.Span}
    {fuel' : Nat} {r : HaleNative.Spine.Row} {child : HaleNative.Spine.Image}
    {ptr q cp : Nat}
    (hwrap : HaleTrace.Output.FieldAt m span ptr 8 q)
    (htag : HaleTrace.Output.FieldAt m span q 4 r.tag)
    (hwords : ∀ j wv, r.fields[j]? = some (some wv) →
      HaleTrace.Output.FieldAt m span (q + 4 + 8 * j) 8 wv.toNat)
    (hrefs : ∀ j, r.fields[j]? = some none →
      HaleTrace.Output.FieldAt m span (q + 4 + 8 * j) 8 cp)
    (hchild : HaleTrace.Output.StoredImage 8 m span fuel' (toOutputImage child) cp) :
    HaleTrace.Output.StoredImage 8 m span (fuel' + 1) (toOutputImage (r.image child)) ptr := by
  rw [toOutputImage_row]
  refine .node hwrap htag ?_
  intro j c hj
  rw [List.getElem?_map] at hj
  cases hfj : r.fields[j]? with
  | none => simp [hfj] at hj
  | some opt =>
    rw [hfj] at hj
    cases opt with
    | some wv =>
      simp only [Option.map_some, Option.some.injEq] at hj
      subst hj
      exact .word (hwords j wv hfj)
    | none =>
      simp only [Option.map_some, Option.some.injEq] at hj
      subst hj
      exact .ref (hrefs j hfj) hchild

/-! ### Unified `ARM64` / `SysV x86-64` instruction-window stepper & operational machine -/

/-- Decode one ARM64 instruction at `pc` inside the Nat-encoded window
    `(base, size, bytes)` into `HaleNative.Spine.X86.Step`, extending call
    events with `X7` so 8-argument arena+worker calls carry all parameters. -/
def stepWindowArm (base size bytes : Nat) (quiet : List Int) (pc : Nat)
    (st : State) : Option HaleNative.Spine.X86.Step := do
  guard (pc + 4 ≤ size)
  let w := (bytes >>> (8 * pc)) % 2^32
  let one := [w % 256, (w >>> 8) % 256, (w >>> 16) % 256, w >>> 24]
  let inside (off : Int) : Option Nat :=
    let t := (pc : Int) + off
    if 0 ≤ t && t < size then some t.toNat else none
  let x7 : Event → Event := fun
    | .call t args passed =>
      if t == mulHigh then .call t args passed else .call t (args ++ [st.get 7]) passed
    | ev => ev
  let delegate : Option HaleNative.Spine.X86.Step :=
    match Arm.step (base + pc) [] quiet one 0 st with
    | some (.go 4 st') => some (.go (pc + 4) st')
    | some (.emit ev 4 st') => some (.events [x7 ev] (pc + 4) st')
    | some (.emit2 e₁ e₂ 4 st') => some (.events [x7 e₁, x7 e₂] (pc + 4) st')
    | some (.emits es 4 st') => some (.events (es.map x7) (pc + 4) st')
    | some (.done t) =>
      some (.done (match t with | .step ev rest => .step (x7 ev) rest | t => t))
    | _ => none
  if w >>> 26 == 0x05 then
    match inside (4 * signed (w % 2^26) 26) with
    | some t => some (.go t st)
    | none => delegate
  else if w &&& 0xff000010 == 0x54000000 || w &&& 0x7e000000 == 0x34000000 ||
      w &&& 0x7e000000 == 0x36000000 then
    let (c, taken, off) ← Arm.condBranch w st
    let target ← inside off
    some (if taken then .fork c target (pc + 4) st else .fork c (pc + 4) target st)
  else delegate

/-- Target-unified single-instruction decoder for native producer callers,
    recursive workers, and deep copiers (`ARM64` and `SysV x86-64`). -/
def stepEntryWindow (arm : Bool) (base size bytes : Nat)
    (tables : List (Nat × Nat × Nat)) (quiet : List Int)
    (pc : Nat) (st : State) : Option HaleNative.Spine.X86.Step :=
  if arm then stepWindowArm base size bytes quiet pc st
  else HaleNative.Spine.X86.stepWindow base size bytes tables quiet pc st

/-- Resolve a computed jump-table step against runtime `(sp, w, env)`,
    accumulating negated arm facts on skipped arms and the positive arm fact
    on the taken arm. -/
def resolveTable (sp : Nat) (w : Nat → Nat) (env : Env) :
    List (Test × Nat) → Nat → State → Nat × State
  | [], fallback, st => (fallback, st)
  | (c, target) :: rest, fallback, st =>
    if c.holds sp w env then (target, { st with facts := (c, true) :: st.facts })
    else resolveTable sp w env rest fallback { st with facts := (c, false) :: st.facts }

/-- Explicit ownership and nonaliasing layout for native producer-to-writer
    execution over byte-addressed memory. -/
structure ProducerLayout (capacity : Nat) where
  callerHandle : W
  inSpan : HaleMemory.Span
  callerSpan : HaleMemory.Span
  dst : Nat
  scratchSpan : Nat → HaleMemory.Span

/-- Address-space bounds and pairwise nonaliasing across the input image,
    parent arena span, per-subregion scratch spans, and destination buffer. -/
structure ProducerLayout.Valid {capacity : Nat} (L : ProducerLayout capacity) : Prop where
  inStop : L.inSpan.stop ≤ 2^64
  callerStop : L.callerSpan.stop ≤ 2^64
  dstStop : L.dst + capacity ≤ 2^64
  scratchStop : ∀ d, (L.scratchSpan d).stop ≤ 2^64
  inDisjCaller : L.inSpan.disjoint L.callerSpan
  inDisjDst : L.inSpan.disjoint ⟨L.dst, capacity⟩
  callerDisjDst : L.callerSpan.disjoint ⟨L.dst, capacity⟩
  scratchDisjIn : ∀ d, (L.scratchSpan d).disjoint L.inSpan
  scratchDisjCaller : ∀ d, (L.scratchSpan d).disjoint L.callerSpan
  scratchDisjDst : ∀ d, (L.scratchSpan d).disjoint ⟨L.dst, capacity⟩

/-- Live bump cursor in `callerSpan`, monotonic subregion counter `nextId`, and
    LIFO stack of currently open `(subId, subHandle)` subregions. -/
structure ArenaState where
  cur : Nat
  nextId : Nat := 0
  scopes : List (Nat × W) := []

/-- Witness that every 16-byte-aligned bump reservation within `stop` has a
    canonical valid placement (`HaleArena.reserve`), ensuring `evAlloc` is
    non-vacuous whenever `cur + 15 + size ≤ stop`. -/
theorem exists_aligned_alloc {cur size stop : Nat}
    (hfit : cur + 15 + size ≤ stop) :
    ∃ p cur', cur ≤ p ∧ p % 16 = 0 ∧ p + size ≤ cur' ∧ cur' ≤ cur + 15 + size ∧ cur' ≤ stop :=
  ⟨((cur + 15) / 16) * 16, ((cur + 15) / 16) * 16 + size,
    by omega, Nat.mul_mod_left _ _, Nat.le_refl _, by omega, by omega⟩

/-- Execution control state for instruction windows, event lists, and trees. -/
inductive Control where
  | window (base size bytes pc : Nat) (st : State)
  | events (es : List Event) (base size bytes nextPc : Nat) (st : State)
  | onEvent (ev : Event) (next : Control)
  | tree (t : Tree)

def entrySp (e : HaleNative.Spine.Entry) : Nat :=
  if e.arm then 31 else 4

def entryInitState (e : HaleNative.Spine.Entry) : State :=
  if e.arm then {} else HaleNative.Spine.X86.entered

/-- Operational byte-memory and arena-subregion execution of native producer
    callers, recursive workers, and deep copiers over `HaleMemory.Bytes`. -/
inductive ExecProg {capacity : Nat} (L : ProducerLayout capacity)
    (e : HaleNative.Spine.Entry) : List (Nat × W) →
    Control → Env → Nat → (Nat → Nat) → ArenaState → HaleMemory.Bytes →
      (W → ArenaState → HaleMemory.Bytes → Prop) → Prop where
  | winGo {entryScopes base size bytes pc pc' st st' env site w ast m post} :
      stepEntryWindow e.arm base size bytes e.tables e.quiet pc st = some (.go pc' st') →
      ExecProg L e entryScopes (.window base size bytes pc' st') env site w ast m post →
      ExecProg L e entryScopes (.window base size bytes pc st) env site w ast m post
  | winForkYes {entryScopes base size bytes pc c yes no st st' env site w ast m post} :
      stepEntryWindow e.arm base size bytes e.tables e.quiet pc st = some (.fork c yes no st') →
      c.holds (entrySp e) w env = true →
      ExecProg L e entryScopes
        (.window base size bytes yes { st' with facts := (c, true) :: st'.facts })
        env site w ast m post →
      ExecProg L e entryScopes (.window base size bytes pc st) env site w ast m post
  | winForkNo {entryScopes base size bytes pc c yes no st st' env site w ast m post} :
      stepEntryWindow e.arm base size bytes e.tables e.quiet pc st = some (.fork c yes no st') →
      c.holds (entrySp e) w env = false →
      ExecProg L e entryScopes
        (.window base size bytes no { st' with facts := (c, false) :: st'.facts })
        env site w ast m post →
      ExecProg L e entryScopes (.window base size bytes pc st) env site w ast m post
  | winTable {entryScopes base size bytes pc arms fallback st st' env site w ast m post} :
      stepEntryWindow e.arm base size bytes e.tables e.quiet pc st =
        some (.table arms fallback st') →
      ExecProg L e entryScopes
        (.window base size bytes
          (resolveTable (entrySp e) w env arms fallback st').1
          (resolveTable (entrySp e) w env arms fallback st').2)
        env site w ast m post →
      ExecProg L e entryScopes (.window base size bytes pc st) env site w ast m post
  | winEvents {entryScopes base size bytes pc es pc' st st' env site w ast m post} :
      stepEntryWindow e.arm base size bytes e.tables e.quiet pc st = some (.events es pc' st') →
      ExecProg L e entryScopes (.events es base size bytes pc' st') env site w ast m post →
      ExecProg L e entryScopes (.window base size bytes pc st) env site w ast m post
  | winDone {entryScopes base size bytes pc t st env site w ast m post} :
      stepEntryWindow e.arm base size bytes e.tables e.quiet pc st = some (.done t) →
      ExecProg L e entryScopes (.tree t) env site w ast m post →
      ExecProg L e entryScopes (.window base size bytes pc st) env site w ast m post
  | evNil {entryScopes base size bytes nextPc st env site w ast m post} :
      ExecProg L e entryScopes (.window base size bytes nextPc st) env site w ast m post →
      ExecProg L e entryScopes (.events [] base size bytes nextPc st) env site w ast m post
  | evCons {entryScopes ev es base size bytes nextPc st env site w ast m post} :
      ExecProg L e entryScopes (.onEvent ev (.events es base size bytes nextPc st))
        env site w ast m post →
      ExecProg L e entryScopes (.events (ev :: es) base size bytes nextPc st)
        env site w ast m post
  | treeStep {entryScopes ev rest env site w ast m post} :
      ExecProg L e entryScopes (.onEvent ev (.tree rest)) env site w ast m post →
      ExecProg L e entryScopes (.tree (.step ev rest)) env site w ast m post
  | treeBranchYes {entryScopes c yes no env site w ast m post} :
      c.holds (entrySp e) w env = true →
      ExecProg L e entryScopes (.tree yes) env site w ast m post →
      ExecProg L e entryScopes (.tree (.branch c yes no)) env site w ast m post
  | treeBranchNo {entryScopes c yes no env site w ast m post} :
      c.holds (entrySp e) w env = false →
      ExecProg L e entryScopes (.tree no) env site w ast m post →
      ExecProg L e entryScopes (.tree (.branch c yes no)) env site w ast m post
  | treeRet {entryScopes v env site w ast m post} :
      ast.scopes = entryScopes →
      post (v.eval (entrySp e) w env) ast m →
      ExecProg L e entryScopes (.tree (.ret v)) env site w ast m post
  | onLoad {entryScopes a k next env site w ast m post} :
      k = 1 ∨ k = 2 ∨ k = 4 ∨ k = 8 →
      HaleTrace.Output.Covers (HaleTrace.Output.UnionSpan L.inSpan L.callerSpan)
        (a.eval (entrySp e) w env) k →
      ExecProg L e entryScopes next
        (HaleTrace.Output.stepEnv env site
          ((HaleTrace.Output.heap m).load (a.eval (entrySp e) w env) k))
        (site + 1) (fun s => if s = site then k else w s) ast m post →
      ExecProg L e entryScopes (.onEvent (.load a k) next) env site w ast m post
  | onStore {entryScopes a k v next env site w ast m post} :
      k = 4 ∨ k = 8 →
      HaleTrace.Output.Covers (HaleTrace.Output.SpanSet L.callerSpan)
        (a.eval (entrySp e) w env) k →
      (a.eval (entrySp e) w env).toNat + k ≤ 2^64 →
      ExecProg L e entryScopes next env (site + 1)
        (fun s => if s = site then 8 else w s) ast
        (HaleMemory.replace m ⟨(a.eval (entrySp e) w env).toNat, k⟩
          (HaleMemory.octets (v.eval (entrySp e) w env).toNat)) post →
      ExecProg L e entryScopes (.onEvent (.store a k v) next) env site w ast m post
  | onMulHigh {entryScopes a b next env site w ast m post} :
      ExecProg L e entryScopes next
        (HaleTrace.Output.stepEnv env site
          (HaleNative.Arith.smulh (a.eval (entrySp e) w env) (b.eval (entrySp e) w env)))
        (site + 1) (fun s => if s = site then 8 else w s) ast m post →
      ExecProg L e entryScopes (.onEvent (.call mulHigh [a, b] []) next) env site w ast m post
  | onAlloc {entryScopes fn args next env site w ast m post} :
      e.roles.lookup fn = some .alloc →
      3 ≤ args.length →
      args[0]!.eval (entrySp e) w env = L.callerHandle →
      0 < (args[1]!.eval (entrySp e) w env).toNat →
      (args[1]!.eval (entrySp e) w env).toNat < 2^32 →
      args[2]!.eval (entrySp e) w env = 16#64 →
      ast.cur + 15 + (args[1]!.eval (entrySp e) w env).toNat ≤ L.callerSpan.stop →
      (∀ p cur',
        ast.cur ≤ p → p % 16 = 0 →
        p + (args[1]!.eval (entrySp e) w env).toNat ≤ cur' →
        cur' ≤ ast.cur + 15 + (args[1]!.eval (entrySp e) w env).toNat →
        ExecProg L e entryScopes next
          (HaleTrace.Output.stepEnv env site (BitVec.ofNat 64 p))
          (site + 1) (fun s => if s = site then 8 else w s)
          { ast with cur := cur' } m post) →
      ExecProg L e entryScopes (.onEvent (.call fn args []) next) env site w ast m post
  | onCreate {entryScopes fn args next env site w ast m post} :
      e.roles.lookup fn = some .create →
      1 ≤ args.length →
      (args[0]!.eval (entrySp e) w env = L.callerHandle ∨
        ∃ topId topH rest,
          ast.scopes = (topId, topH) :: rest ∧ args[0]!.eval (entrySp e) w env = topH) →
      (∀ subH : W,
        ExecProg L e entryScopes next
          (HaleTrace.Output.stepEnv env site subH)
          (site + 1) (fun s => if s = site then 8 else w s)
          { ast with nextId := ast.nextId + 1, scopes := (ast.nextId, subH) :: ast.scopes }
          m post) →
      ExecProg L e entryScopes (.onEvent (.call fn args []) next) env site w ast m post
  | onSet {entryScopes fn args next env site w ast m post} :
      e.roles.lookup fn = some .set →
      1 ≤ args.length →
      args[0]!.eval (entrySp e) w env = L.callerHandle →
      (∀ retDummy : W,
        ExecProg L e entryScopes next
          (HaleTrace.Output.stepEnv env site retDummy)
          (site + 1) (fun s => if s = site then 8 else w s) ast m post) →
      ExecProg L e entryScopes (.onEvent (.call fn args []) next) env site w ast m post
  | onRelease {entryScopes fn args subId subH restScopes next env site w ast m post} :
      e.roles.lookup fn = some .release →
      1 ≤ args.length →
      ast.scopes = (subId, subH) :: restScopes →
      args[0]!.eval (entrySp e) w env = subH →
      (∀ retDummy : W, ∀ m' : HaleMemory.Bytes,
        (∀ q, ¬ (L.scratchSpan subId).contains q → m' q = m q) →
        ExecProg L e entryScopes next
          (HaleTrace.Output.stepEnv env site retDummy)
          (site + 1) (fun s => if s = site then 8 else w s)
          { ast with scopes := restScopes } m' post) →
      ExecProg L e entryScopes (.onEvent (.call fn args []) next) env site w ast m post
  | onCallCopy {entryScopes args next env site w ast m post}
      {mid : W → ArenaState → HaleMemory.Bytes → Prop} :
      2 ≤ args.length →
      (∀ eChild : Env,
        HaleTrace.Output.PlacedArgs (e.params.take 2)
          ((args.take 2).map (Term.eval (entrySp e) w env)) eChild.reg →
        ExecProg L e ast.scopes
          (.window e.copier e.copyCode.length (HaleNative.Spine.image e.copyCode)
            0 (entryInitState e))
          eChild 0 (fun _ => 8) ast m mid) →
      (∀ rv astMid mMid, mid rv astMid mMid →
        ExecProg L e entryScopes next
          (HaleTrace.Output.stepEnv env site rv)
          (site + 1) (fun s => if s = site then 8 else w s) astMid mMid post) →
      ExecProg L e entryScopes (.onEvent (.call (e.copier : Int) args []) next)
        env site w ast m post
  | onCallWorker {entryScopes} {arity : Nat} {args next env site w ast m post}
      {mid : W → ArenaState → HaleMemory.Bytes → Prop} :
      2 ≤ arity → arity ≤ args.length → arity ≤ e.params.length →
      (∀ eChild : Env,
        HaleTrace.Output.PlacedArgs (e.params.take arity)
          ((args.take arity).map (Term.eval (entrySp e) w env)) eChild.reg →
        ExecProg L e ast.scopes
          (.window e.worker e.code.length (HaleNative.Spine.image e.code)
            0 (entryInitState e))
          eChild 0 (fun _ => 8) ast m mid) →
      (∀ rv astMid mMid, mid rv astMid mMid →
        ExecProg L e entryScopes next
          (HaleTrace.Output.stepEnv env site rv)
          (site + 1) (fun s => if s = site then 8 else w s) astMid mMid post) →
      ExecProg L e entryScopes (.onEvent (.call (e.worker : Int) args []) next)
        env site w ast m post

theorem ExecProg.mono {capacity : Nat} {L : ProducerLayout capacity}
    {e : HaleNative.Spine.Entry} {entryScopes : List (Nat × W)}
    {ctrl : Control} {env : Env} {site : Nat} {w : Nat → Nat}
    {ast : ArenaState} {m : HaleMemory.Bytes}
    {p q : W → ArenaState → HaleMemory.Bytes → Prop}
    (h : ∀ rv ast' m', p rv ast' m' → q rv ast' m')
    (got : ExecProg L e entryScopes ctrl env site w ast m p) :
    ExecProg L e entryScopes ctrl env site w ast m q := by
  induction got with
  | winGo hs _ ih => exact .winGo hs (ih h)
  | winForkYes hs hc _ ih => exact .winForkYes hs hc (ih h)
  | winForkNo hs hc _ ih => exact .winForkNo hs hc (ih h)
  | winTable hs _ ih => exact .winTable hs (ih h)
  | winEvents hs _ ih => exact .winEvents hs (ih h)
  | winDone hs _ ih => exact .winDone hs (ih h)
  | evNil _ ih => exact .evNil (ih h)
  | evCons _ ih => exact .evCons (ih h)
  | treeStep _ ih => exact .treeStep (ih h)
  | treeBranchYes hc _ ih => exact .treeBranchYes hc (ih h)
  | treeBranchNo hc _ ih => exact .treeBranchNo hc (ih h)
  | treeRet hsc hp => exact .treeRet hsc (h _ _ _ hp)
  | onLoad hk hcov _ ih => exact .onLoad hk hcov (ih h)
  | onStore hk hcov hfit _ ih => exact .onStore hk hcov hfit (ih h)
  | onMulHigh _ ih => exact .onMulHigh (ih h)
  | onAlloc hr hlen ha hpos hlt hal hfit _ ih =>
    exact .onAlloc hr hlen ha hpos hlt hal hfit (fun p' c' h1 h2 h3 h4 => ih p' c' h1 h2 h3 h4 h)
  | onCreate hr hlen hp _ ih => exact .onCreate hr hlen hp (fun sh => ih sh h)
  | onSet hr hlen ha _ ih => exact .onSet hr hlen ha (fun rd => ih rd h)
  | onRelease hr hlen hsc harg _ ih =>
    exact .onRelease hr hlen hsc harg (fun rd m' hsame => ih rd m' hsame h)
  | onCallCopy hlen hchild _ _ ihrest =>
    exact .onCallCopy hlen hchild (fun rv am mm hm => ihrest rv am mm hm h)
  | onCallWorker ha1 ha2 ha3 hchild _ _ ihrest =>
    exact .onCallWorker ha1 ha2 ha3 hchild (fun rv am mm hm => ihrest rv am mm hm h)

def ExecCopy {capacity : Nat} (L : ProducerLayout capacity) (e : HaleNative.Spine.Entry)
    (entryScopes : List (Nat × W)) (env : Env) (ast : ArenaState) (m : HaleMemory.Bytes)
    (post : W → ArenaState → HaleMemory.Bytes → Prop) : Prop :=
  ExecProg L e entryScopes
    (.window e.copier e.copyCode.length (HaleNative.Spine.image e.copyCode)
      0 (entryInitState e))
    env 0 (fun _ => 8) ast m post

def ExecWorker {capacity : Nat} (L : ProducerLayout capacity) (e : HaleNative.Spine.Entry)
    (entryScopes : List (Nat × W)) (env : Env) (ast : ArenaState) (m : HaleMemory.Bytes)
    (post : W → ArenaState → HaleMemory.Bytes → Prop) : Prop :=
  ExecProg L e entryScopes
    (.window e.worker e.code.length (HaleNative.Spine.image e.code)
      0 (entryInitState e))
    env 0 (fun _ => 8) ast m post

structure ProducerCaller where
  address : Nat
  code : List Nat
  deriving DecidableEq, Repr

inductive CallerWord where
  | param (slot : Nat)
  | lit (val : W)
  deriving DecidableEq, Repr

def ExecCaller {capacity : Nat} (L : ProducerLayout capacity) (e : HaleNative.Spine.Entry)
    (caller : ProducerCaller) (env : Env) (ast : ArenaState) (m : HaleMemory.Bytes)
    (post : W → ArenaState → HaleMemory.Bytes → Prop) : Prop :=
  ExecProg L e []
    (.window caller.address caller.code.length (HaleNative.Spine.image caller.code)
      0 (entryInitState e))
    env 0 (fun _ => 8) ast m post

/-! ### Transparent symbolic+operational plan reader (`ExecRead`) & phase/caller checkers -/

namespace ExecRead

inductive Cell where
  | arena | scratch | wrapper | payload | child | result | copied
  | block (site bytes : Nat)
  | scalar (expr : Term)
  deriving DecidableEq, Repr

structure Frame where
  args : List (Nat × Cell)
  sites : List (Option Cell) := []
  writes : List ((Nat × Nat) × Cell) := []
  scopes : List (Nat × Bool) := []
  child : Bool := false
  arguments : List Term := []
  temporaries : Nat := 0
  result : Option HaleNative.Spine.Plan := none
  allocated : Nat := 0

def Frame.live (s : Frame) : Bool := !s.scopes.isEmpty

def Frame.get (s : Frame) : Term → Option Cell
  | .arg j => s.args.lookup j
  | .read i | .result i => s.sites[i]?.join
  | .lit n => some (.scalar (.lit n))
  | _ => none

def andLit : Term → Nat → Term
  | .band t (.lit m), n => if n &&& m == n then andLit t n else .band (.band t (.lit m)) (.lit n)
  | .shl t k, n => .shl (andLit t (n >>> k)) k
  | t, n => .band t (.lit n)

def scalar (s : Frame) : Term → Option Term
  | .add a b => return .add (← scalar s a) (← scalar s b)
  | .sub a b => return .sub (← scalar s a) (← scalar s b)
  | .mul a b => return .mul (← scalar s a) (← scalar s b)
  | .band a b => do
    let a' ← scalar s a
    let b' ← scalar s b
    return match b' with
      | .lit n => andLit a' n
      | _ => .band a' b'
  | .bor a b => return .bor (← scalar s a) (← scalar s b)
  | .bxor a b => return .bxor (← scalar s a) (← scalar s b)
  | .shl a n => return .shl (← scalar s a) n
  | .shr a n => return .shr (← scalar s a) n
  | .pick k r a b y n =>
    return .pick k r (← scalar s a) (← scalar s b) (← scalar s y) (← scalar s n)
  | .plus a i => return .add (← scalar s a) (.lit (i % (2^64 : Int)).toNat)
  | t => do
    let .scalar v ← s.get t | none
    return v

def address (s : Frame) : Term → Option (Cell × Nat)
  | .plus b i => do
    guard (i ≥ 0)
    return (← s.get b, i.toNat)
  | a => return (← s.get a, 0)

def readSlot (tag : Nat) (fields : List Bool) (k : Nat) :
    Cell × Nat → Option Cell
  | (.wrapper, 0) => do guard (k == 8); return .payload
  | (.payload, 0) => do guard (k == 4); return .scalar (.lit tag)
  | (.payload, d) => do
    guard (d % 8 == 4)
    let j := d / 8
    if ← fields[j]? then
      guard (k == 8)
      return .child
    if k == 1 then return .scalar (.band (.arg j) (.lit 255))
    if k == 2 then return .scalar (.band (.arg j) (.lit 65535))
    if k == 4 then return .scalar (.band (.arg j) (.lit 4294967295))
    guard (k == 8)
    return .scalar (.arg j)
  | _ => none

def putCell (s : Frame) (k : Nat) (v : Term) : Option Cell :=
  match k with
  | 4 => s.get v
  | 8 => match s.get v with
    | some c@(.block ..) | some c@.result => some c
    | _ => (scalar s v).map Cell.scalar
  | _ => none

def putCellOk (k d : Nat) : Cell → Bool
  | .scalar (.lit tag) => (k == 4 && d == 0 && decide (tag < 2^32)) || (k == 8 && d != 0)
  | .scalar _ => k == 8 && d != 0
  | .block .. => k == 8
  | .result => k == 8 && d != 0
  | _ => false

def put (s : Frame) (a : Term) (k : Nat) (v : Term) : Option Frame := do
  let (.block id size, d) ← address s a | none
  guard (d + k ≤ size && (d == 0 || d % 8 == 4) && (s.writes.lookup (id, d)).isNone)
  guard (k == 4 || d != 0 || size == 8)
  let c ← putCell s k v
  guard (putCellOk k d c)
  return { s with writes := ((id, d), c) :: s.writes }

structure Built where
  wrapper : Nat
  payload : Nat
  tag : Nat
  fields : List (Option Term)
  link : Option Cell

def inspectFields (writes : List ((Nat × Nat) × Cell)) (q : Nat) :
    Nat → List Bool → Option (List (Option Term) × Option Cell)
  | _, [] => some ([], none)
  | i, false :: fs => do
    let .scalar t ← writes.lookup (q, 4 + 8 * i) | none
    let (restVals, restLink) ← inspectFields writes q (i + 1) fs
    return (some t :: restVals, restLink)
  | i, true :: fs => do
    let x ← writes.lookup (q, 4 + 8 * i)
    let (restVals, restLink) ← inspectFields writes q (i + 1) fs
    let link := match restLink with | some l => some l | none => some x
    return (none :: restVals, link)

def inspect (layout : HaleNative.Spine.Layout) (s : Frame) (v : Cell) : Option Built := do
  let .block p n := v | none
  guard (n == 8)
  let .block q size ← s.writes.lookup (p, 0) | none
  let .scalar (.lit tag) ← s.writes.lookup (q, 0) | none
  let fs ← layout[tag]?
  guard (p != q && tag < 2^32 && size ≥ HaleNative.Spine.nodeBytes fs.length && fs.count true ≤ 1)
  let (vals, link) ← inspectFields s.writes q 0 fs
  return ⟨p, q, tag, vals, link⟩

def finish (layout : HaleNative.Spine.Layout) (s : Frame) (v : Cell) :
    Option HaleNative.Spine.Plan := do
  let r ← inspect layout s v
  match r.link with
  | some .result => guard s.child
  | none => guard (!s.child)
  | _ => none
  guard (s.writes.length == 2 + r.fields.length)
  if s.arguments.isEmpty then return .done r.tag r.fields
  return .resume s.arguments (some (r.tag, r.fields))

structure Code where
  self : Int
  copy : Option Int
  roles : HaleNative.Spine.Roles
  output : HaleNative.Spine.Layout

def call (c : Code) (s : Frame) (f : Int) (all : List Term) :
    Option (Option Cell × Frame) := do
  if f == c.self && !s.child && s.result.isNone then
    let args := all.take s.args.length
    let a :: x :: rest := args | none
    let some .arena := s.get (match c.copy with | some _ => a | none => x) | none
    let some .child := s.get (match c.copy with | some _ => x | none => a) | none
    guard (if c.copy.isSome then !rest.isEmpty else rest.isEmpty)
    return (some .result, { s with child := true, arguments := ← rest.mapM (scalar s) })
  if let some role := c.roles.lookup f then
    let args := all.take role.arity
    let vs ← args.mapM s.get
    match role, vs with
    | .alloc, [.arena, .scalar (.lit n), .scalar (.lit align)] =>
      guard (align == 16 && 0 < n && n < 2^32)
      return (some (.block s.sites.length n), { s with allocated := s.allocated + (15 + n) })
    | .create, [.arena] =>
      return (some .scratch, { s with scopes := (s.sites.length, false) :: s.scopes })
    | .create, [.scratch] =>
      let [.result j] := args | none
      let (k, true) :: _ := s.scopes | none
      guard (j == k)
      return (some .scratch, { s with scopes := (s.sites.length, true) :: s.scopes })
    | .set, [.arena] =>
      let (j, false) :: rest := s.scopes | none
      return (none, { s with scopes := (j, true) :: rest })
    | .release, [.scratch] =>
      let [.result j] := args | none
      let (k, active) :: rest := s.scopes | none
      guard (j == k)
      guard (active || (k + 1 == s.sites.length && rest.head?.any Prod.snd))
      return (none, { s with scopes := rest })
    | _, _ => none
  let some copier := c.copy | none
  guard (f == copier && s.result.isNone)
  let args := all.take 2
  let [v, .arena] ← args.mapM s.get | none
  if let .result := v then
    guard (s.child && !s.arguments.isEmpty && s.writes.isEmpty)
    return (some .copied, { s with result := some (.resume s.arguments none) })
  let row ← finish c.output s v
  return (some .copied, { s with result := some row })

def step (c : Code) (tag : Nat) (fields : List Bool) (s : Frame) :
    Event → Option (Option Cell × Frame)
  | .load a k => do
    guard (k == 1 || k == 2 || k == 4 || k == 8)
    return (some (← readSlot tag fields k (← address s a)), s)
  | .store a k v => do
    guard (k == 4 || k == 8)
    return (none, ← put s a k v)
  | .call f args [] => call c s f args
  | _ => none

def test (s : Frame) (t : Test) : Option Test := do
  return { t with a := ← scalar s t.a, b := ← scalar s t.b }

def fixed : Term → Bool
  | .lit _ => true
  | .band a b | .bxor a b | .bor a b | .mul a b | .add a b | .sub a b => fixed a && fixed b
  | .shl a _ | .shr a _ => fixed a
  | _ => false

def wordCount (s : Frame) : Nat :=
  s.args.countP fun
    | (_, .scalar (.arg _)) => true
    | _ => false

def onEvent (c : Code) (tag : Nat) (fields : List Bool) (s : Frame) (ev : Event)
    (k : Frame → HaleNative.Spine.Plan × Nat) : HaleNative.Spine.Plan × Nat :=
  match ev with
  | .call t [a, b] [] =>
    if t == mulHigh then
      let i := wordCount s + 1 + s.temporaries
      match scalar s a, scalar s b with
      | some x, some y =>
        let u : Frame :=
          { s with temporaries := s.temporaries + 1,
                   sites := s.sites ++ [some (.scalar (.arg i))] }
        let (p, alloc) := k u
        (.mulh i x y p, alloc)
      | _, _ => (.reject, 0)
    else
      match step c tag fields s (.call t [a, b] []) with
      | none => (.reject, 0)
      | some (r, u) => k { u with sites := u.sites ++ [r] }
  | ev =>
    match step c tag fields s ev with
    | none => (.reject, 0)
    | some (r, u) => k { u with sites := u.sites ++ [r] }

def onEvents (c : Code) (tag : Nat) (fields : List Bool) :
    Frame → List Event → (Frame → HaleNative.Spine.Plan × Nat) →
      HaleNative.Spine.Plan × Nat
  | s, [], k => k s
  | s, ev :: es, k => onEvent c tag fields s ev fun u => onEvents c tag fields u es k

def followTree (c : Code) (tag : Nat) (fields : List Bool) :
    Tree → Frame → HaleNative.Spine.Plan × Nat
  | .ret v, s =>
    if s.live then (.reject, 0)
    else
      match c.copy, s.get v, s.result with
      | some _, some .copied, some res => (res, s.allocated)
      | none, some a, none =>
        match finish c.output s a with
        | some (.done t xs) => (.done t xs, s.allocated)
        | _ => (.reject, 0)
      | _, _, _ => (.reject, 0)
  | .step ev rest, s =>
    onEvent c tag fields s ev fun u => followTree c tag fields rest u
  | .branch b yes no, s =>
    match test s b with
    | none => (.reject, 0)
    | some tt =>
      if fixed tt.a && fixed tt.b then
        if tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment []) then
          followTree c tag fields yes s
        else
          followTree c tag fields no s
      else
        let (py, ay) := followTree c tag fields yes s
        let (pn, an) := followTree c tag fields no s
        (.fork tt py pn, max ay an)
  | _, _ => (.reject, 0)

def walkArms (s : Frame) (k : Nat → State → HaleNative.Spine.Plan × Nat)
    (fallback : Nat) : List (Test × Nat) → State → HaleNative.Spine.Plan × Nat
  | [], st' => k fallback st'
  | (t, target) :: rest, st' =>
    if t.hasMarker then (.reject, 0)
    else
      match test s t with
      | none => (.reject, 0)
      | some tt =>
        if fixed tt.a && fixed tt.b then
          if tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment []) then
            k target { st' with facts := (t, true) :: st'.facts }
          else
            walkArms s k fallback rest { st' with facts := (t, false) :: st'.facts }
        else
          let (py, ay) := k target { st' with facts := (t, true) :: st'.facts }
          let (pn, an) := walkArms s k fallback rest { st' with facts := (t, false) :: st'.facts }
          (.fork tt py pn, max ay an)

def walkWindow (arm : Bool) (c : Code) (tag : Nat) (fields : List Bool)
    (base size bytes : Nat) (tables : List (Nat × Nat × Nat)) (quiet : List Int) :
    Nat → Nat → State → Frame → HaleNative.Spine.Plan × Nat
  | 0, _, _, _ => (.reject, 0)
  | fuel + 1, pc, st, s =>
    if s.sites.length != st.site then (.reject, 0)
    else
      match stepEntryWindow arm base size bytes tables quiet pc st with
      | none => (.reject, 0)
      | some (.go pc' st') =>
        if st'.site != s.sites.length then (.reject, 0)
        else walkWindow arm c tag fields base size bytes tables quiet fuel pc' st' s
      | some (.events es pc' st') =>
        if es.any Event.hasMarker || st'.site != s.sites.length + es.length then (.reject, 0)
        else
          onEvents c tag fields s es fun u =>
            walkWindow arm c tag fields base size bytes tables quiet fuel pc' st' u
      | some (.fork t yes no st') =>
        if t.hasMarker || st'.site != s.sites.length then (.reject, 0)
        else
          match test s t with
          | none => (.reject, 0)
          | some tt =>
            if fixed tt.a && fixed tt.b then
              if tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment []) then
                walkWindow arm c tag fields base size bytes tables quiet fuel yes
                  { st' with facts := (t, true) :: st'.facts } s
              else
                walkWindow arm c tag fields base size bytes tables quiet fuel no
                  { st' with facts := (t, false) :: st'.facts } s
            else
              let (py, ay) := walkWindow arm c tag fields base size bytes tables quiet fuel yes
                { st' with facts := (t, true) :: st'.facts } s
              let (pn, an) := walkWindow arm c tag fields base size bytes tables quiet fuel no
                { st' with facts := (t, false) :: st'.facts } s
              (.fork tt py pn, max ay an)
      | some (.table arms fallback st') =>
        if st'.site != s.sites.length then (.reject, 0)
        else
          walkArms s
            (fun pc' st'' =>
              walkWindow arm c tag fields base size bytes tables quiet fuel pc' st'' s)
            fallback arms st'
      | some (.done tr) =>
        if tr.hasMarker then (.reject, 0)
        else followTree c tag fields tr s

def readExecPlan (e : HaleNative.Spine.Entry) (mode : HaleNative.Spine.Mode)
    (tag : Nat) (extra : List Term := []) : Option (HaleNative.Spine.Plan × Nat) := do
  guard (e.worker != e.copier &&
    (e.roles.lookup (e.worker : Int)).isNone && (e.roles.lookup (e.copier : Int)).isNone)
  guard (extra.length + 2 ≤ e.params.length)
  let (base, code, layout, copy, args) := match mode with
    | .worker => (e.worker, e.code, e.input, some (e.copier : Int),
        [Cell.arena, .wrapper] ++ extra.map Cell.scalar)
    | .copy => (e.copier, e.copyCode, e.output, none, [Cell.wrapper, .arena])
  let args := e.params.zip args
  let fields ← layout[tag]?
  guard (fields.count true ≤ 1)
  let c : Code := ⟨base, copy, e.roles, e.output⟩
  return walkWindow e.arm c tag fields base code.length (HaleNative.Spine.image code)
    e.tables e.quiet 256 0 (entryInitState e) { args }

def copySlots (fs : List Bool) : List (Option Term) :=
  fs.zipIdx.map fun (child, i) => if child then none else some (.arg i)

def readCopy (e : HaleNative.Spine.Entry) (tag : Nat) : HaleNative.Spine.Plan × Nat :=
  match readExecPlan e .copy tag [] with
  | none => (.reject, 0)
  | some (p, alloc) =>
    match e.output[tag]? with
    | none => (.reject, 0)
    | some fs =>
      match p with
      | .done j ts => if j == tag && ts == copySlots fs then (.done j ts, alloc) else (.reject, 0)
      | _ => (.reject, 0)

def readWorkerStage (e : HaleNative.Spine.Entry) (tag : Nat) (phase : W) (arity : Nat) :
    HaleNative.Spine.Plan × Nat :=
  let regs := (List.range arity).map fun j => Term.arg (j + 1)
  let args := regs.take e.forwarded ++ [.lit phase.toNat] ++ regs.drop e.forwarded
  (readExecPlan e .worker tag args).getD (.reject, 0)

/-! ### Next-phase finite value extraction (`closedValues`) -/

def closedTerm : Term → Bool
  | .lit _ => true
  | .plus a _ | .shl a _ | .shr a _ => closedTerm a
  | .add a b | .sub a b | .mul a b | .band a b | .bor a b | .bxor a b =>
    closedTerm a && closedTerm b
  | _ => false

def firstPick : Term → Option Test
  | .pick bytes rel a b _ _ =>
    (firstPick a).orElse fun _ => (firstPick b).orElse fun _ => some ⟨bytes, a, b, rel⟩
  | .plus a _ | .shl a _ | .shr a _ => firstPick a
  | .add a b | .sub a b | .mul a b | .band a b | .bor a b | .bxor a b =>
    (firstPick a).orElse fun _ => firstPick b
  | _ => none

def substPick (target : Test) (val : Bool) : Term → Term
  | .pick bytes rel a b y n =>
    let a' := substPick target val a
    let b' := substPick target val b
    let y' := substPick target val y
    let n' := substPick target val n
    if (⟨bytes, a', b', rel⟩ : Test) == target then (if val then y' else n')
    else .pick bytes rel a' b' y' n'
  | .plus a d => .plus (substPick target val a) d
  | .shl a k => .shl (substPick target val a) k
  | .shr a k => .shr (substPick target val a) k
  | .add a b => .add (substPick target val a) (substPick target val b)
  | .sub a b => .sub (substPick target val a) (substPick target val b)
  | .mul a b => .mul (substPick target val a) (substPick target val b)
  | .band a b => .band (substPick target val a) (substPick target val b)
  | .bor a b => .bor (substPick target val a) (substPick target val b)
  | .bxor a b => .bxor (substPick target val a) (substPick target val b)
  | t => t

def closedValues : Nat → Term → Option (List W)
  | _, t =>
    if closedTerm t then
      some [t.eval 128 (fun _ => 8) (HaleNative.Spine.environment [])]
    else
      closedValuesPick 8 t
where
  closedValuesPick : Nat → Term → Option (List W)
    | 0, t =>
      if closedTerm t then
        some [t.eval 128 (fun _ => 8) (HaleNative.Spine.environment [])]
      else none
    | fuel + 1, t =>
      if closedTerm t then
        some [t.eval 128 (fun _ => 8) (HaleNative.Spine.environment [])]
      else
        match firstPick t with
        | none => none
        | some c => do
          let ys ← closedValuesPick fuel (substPick c true t)
          let ns ← closedValuesPick fuel (substPick c false t)
          return ys ++ ns

def planNextPhaseIn (phases : List W) (forwarded arity : Nat) :
    HaleNative.Spine.Plan → Bool
  | .done _ _ => true
  | .fork _ y n =>
    planNextPhaseIn phases forwarded arity y && planNextPhaseIn phases forwarded arity n
  | .mulh _ _ _ next => planNextPhaseIn phases forwarded arity next
  | .resume args _ =>
    args.length == arity + 1 &&
      match args[forwarded]? with
      | none => false
      | some nextPhase =>
        match closedValues 8 nextPhase with
        | none => false
        | some vals => vals.all phases.contains
  | _ => false

/-! ### Straight-line producer caller checker (`checkCaller`) -/

inductive CallerProgress where
  | start
  | ranWorker (workerSite : Nat)
  | ranCopy (copySite : Nat)
  deriving DecidableEq, Repr

structure CallerState where
  site : Nat := 0
  scopes : List (Nat × Bool) := []
  progress : CallerProgress := .start
  deriving DecidableEq, Repr

def matchCallerWord (params : List Nat) : CallerWord → Term → Bool
  | .param slot, t =>
    match params[1 + slot]? with
    | some reg => t == .arg reg
    | none => false
  | .lit val, t =>
    closedTerm t && t.eval 128 (fun _ => 8) (HaleNative.Spine.environment []) == val

def matchCallerWords (params : List Nat) : List CallerWord → List Term → Bool
  | [], _ => true
  | cw :: cws, t :: ts => matchCallerWord params cw t && matchCallerWords params cws ts
  | _ :: _, [] => false

def stepCallerEvent (e : HaleNative.Spine.Entry) (expectedWords : List CallerWord)
    (cs : CallerState) : Event → Option CallerState
  | .call fn args [] => do
    let arenaReg ← e.params[0]?
    let inReg ← e.params[1]?
    if fn == (e.worker : Int) then
      guard (cs.progress == .start)
      let arity := 2 + expectedWords.length
      guard (arity ≤ args.length && arity ≤ e.params.length)
      guard (args[0]? == some (.arg arenaReg) && args[1]? == some (.arg inReg))
      guard (matchCallerWords e.params expectedWords ((args.take arity).drop 2))
      return { cs with site := cs.site + 1, progress := .ranWorker cs.site }
    else if fn == (e.copier : Int) then
      let .ranWorker wSite := cs.progress | none
      guard (2 ≤ args.length)
      guard (args[0]? == some (.result wSite) && args[1]? == some (.arg arenaReg))
      return { cs with site := cs.site + 1, progress := .ranCopy cs.site }
    else
      match e.roles.lookup fn with
      | some .create =>
        guard (1 ≤ args.length && args[0]? == some (.arg arenaReg))
        return { cs with site := cs.site + 1, scopes := (cs.site, false) :: cs.scopes }
      | some .set =>
        guard (1 ≤ args.length && args[0]? == some (.arg arenaReg))
        let scopes' := match cs.scopes with
          | (k, false) :: rest => (k, true) :: rest
          | sc => sc
        return { cs with site := cs.site + 1, scopes := scopes' }
      | some .release =>
        let (k, _) :: rest := cs.scopes | none
        guard (1 ≤ args.length && args[0]? == some (.result k))
        return { cs with site := cs.site + 1, scopes := rest }
      | _ => none
  | _ => none

def stepCallerEvents (e : HaleNative.Spine.Entry) (expectedWords : List CallerWord) :
    CallerState → List Event → Option CallerState
  | cs, [] => some cs
  | cs, ev :: es => do
    let cs' ← stepCallerEvent e expectedWords cs ev
    stepCallerEvents e expectedWords cs' es

def checkCallerTree (e : HaleNative.Spine.Entry) (expectedWords : List CallerWord) :
    Tree → CallerState → Bool
  | .ret v, cs =>
    cs.scopes.isEmpty &&
      match cs.progress with
      | .ranCopy cSite => v == .result cSite
      | _ => false
  | .step ev rest, cs =>
    match stepCallerEvent e expectedWords cs ev with
    | none => false
    | some cs' => checkCallerTree e expectedWords rest cs'
  | _, _ => false

def walkCallerWindow (e : HaleNative.Spine.Entry) (caller : ProducerCaller)
    (expectedWords : List CallerWord) : Nat → Nat → State → CallerState → Bool
  | 0, _, _, _ => false
  | fuel + 1, pc, st, cs =>
    if cs.site != st.site then false
    else
      match stepEntryWindow e.arm caller.address caller.code.length
          (HaleNative.Spine.image caller.code) e.tables e.quiet pc st with
      | some (.go pc' st') =>
        st'.site == cs.site &&
          walkCallerWindow e caller expectedWords fuel pc' st' cs
      | some (.events es pc' st') =>
        !es.any Event.hasMarker &&
          st'.site == cs.site + es.length &&
          match stepCallerEvents e expectedWords cs es with
          | none => false
          | some cs' => walkCallerWindow e caller expectedWords fuel pc' st' cs'
      | some (.done tr) =>
        !tr.hasMarker && checkCallerTree e expectedWords tr cs
      | _ => false

end ExecRead

/-- Check that `e.copyCode` deep-copies every constructor in `e.output` into
    `callerSpan` using at most `copyCap` reserved bytes per node and agrees
    with `HaleNative.Spine.plan e .copy tag`. -/
def checkCopy (e : HaleNative.Spine.Entry) (copyCap : Nat) : Bool :=
  !e.copyCode.isEmpty &&
  e.copyCode.all (· < 256) &&
  (e.worker != e.copier) &&
  (e.roles.lookup (e.worker : Int)).isNone &&
  (e.roles.lookup (e.copier : Int)).isNone &&
  (List.range e.output.length).all fun tag =>
    let (p, alloc) := ExecRead.readCopy e tag
    p != .reject &&
    alloc ≤ copyCap &&
    HaleNative.Spine.plan e .copy tag == p

/-- Check a single control phase `phase` of `e.code` across all input tags:
    per-step allocation is bounded by `stepCap`, the plan agrees with
    `HaleNative.Spine.stage`, and every resumed control word stays in `allPhases`. -/
def checkWorkerPhase (e : HaleNative.Spine.Entry) (allPhases : List W)
    (arity stepCap : Nat) (phase : W) : Bool :=
  !e.code.isEmpty &&
  e.code.all (· < 256) &&
  e.forwarded ≤ arity &&
  arity + 3 ≤ e.params.length &&
  (e.worker != e.copier) &&
  (e.roles.lookup (e.worker : Int)).isNone &&
  (e.roles.lookup (e.copier : Int)).isNone &&
  (List.range e.input.length).all fun tag =>
    let (p, alloc) := ExecRead.readWorkerStage e tag phase arity
    p != .reject &&
    alloc ≤ stepCap &&
    HaleNative.Spine.stage e tag phase arity == p &&
    ExecRead.planNextPhaseIn allPhases e.forwarded arity p

/-- Check a chunk of reachable worker phases (split across small chunks so each
    `decide +kernel` check stays fast and low-memory). -/
def checkWorkerPhases (e : HaleNative.Spine.Entry) (allPhases chunk : List W)
    (arity stepCap : Nat) : Bool :=
  chunk.all (checkWorkerPhase e allPhases arity stepCap)

/-- Check that `caller` is a well-formed straight-line producer caller entering
    `e.worker` with `expectedWords`, deep-copying its result specifically via
    `e.copier` (rejecting any foreign copier!), and closing its scratch
    subregions before returning the deep-copied pointer. -/
def checkCaller (e : HaleNative.Spine.Entry) (caller : ProducerCaller)
    (expectedWords : List CallerWord) : Bool :=
  !caller.code.isEmpty &&
  caller.code.all (· < 256) &&
  (!e.arm || (caller.address % 4 == 0 && caller.code.length % 4 == 0)) &&
  (e.worker != e.copier) &&
  (e.roles.lookup (e.worker : Int)).isNone &&
  (e.roles.lookup (e.copier : Int)).isNone &&
  ExecRead.walkCallerWindow e caller expectedWords 256 0 (entryInitState e) {}

/-! ### Term evaluation, bitwise mask, and `Plan` monotonicity lemmas -/

namespace ExecRead

def termBelowSite (bound : Nat) : Term → Bool
  | .read i | .result i => decide (i < bound)
  | .frame _ | .image _ | .fresh _ => false
  | .arg _ | .lit _ => true
  | .plus a _ | .shl a _ | .shr a _ => termBelowSite bound a
  | .add a b | .sub a b | .mul a b | .band a b | .bor a b | .bxor a b =>
    termBelowSite bound a && termBelowSite bound b
  | .pick _ _ a b y n =>
    termBelowSite bound a && termBelowSite bound b &&
      termBelowSite bound y && termBelowSite bound n

theorem termBelowSite_mono {b₁ b₂ : Nat} (hle : b₁ ≤ b₂) :
    ∀ {t : Term}, termBelowSite b₁ t = true → termBelowSite b₂ t = true
  | .read i, h | .result i, h => by
    simp only [termBelowSite, decide_eq_true_eq] at h ⊢; omega
  | .frame _, h | .image _, h | .fresh _, h => by simp [termBelowSite] at h
  | .arg _, _ | .lit _, _ => rfl
  | .plus a _, h | .shl a _, h | .shr a _, h =>
    termBelowSite_mono hle (t := a) h
  | .add a b, h | .sub a b, h | .mul a b, h | .band a b, h | .bor a b, h | .bxor a b, h => by
    simp only [termBelowSite, Bool.and_eq_true] at h ⊢
    exact ⟨termBelowSite_mono hle h.1, termBelowSite_mono hle h.2⟩
  | .pick _ _ a b y n, h => by
    simp only [termBelowSite, Bool.and_eq_true] at h ⊢
    exact ⟨⟨⟨termBelowSite_mono hle h.1.1.1, termBelowSite_mono hle h.1.1.2⟩,
      termBelowSite_mono hle h.1.2⟩, termBelowSite_mono hle h.2⟩

theorem termBelowSite_sp_irrel {b : Nat} (sp₁ sp₂ : Nat) (w : Nat → Nat) (env : Env) :
    ∀ {t : Term}, termBelowSite b t = true → t.eval sp₁ w env = t.eval sp₂ w env
  | .read _, _ | .result _, _ | .arg _, _ | .lit _, _ => rfl
  | .frame _, h | .image _, h | .fresh _, h => by simp [termBelowSite] at h
  | .plus a d, h => by simp [Term.eval, termBelowSite_sp_irrel sp₁ sp₂ w env (t := a) h]
  | .shl a k, h => by simp [Term.eval, termBelowSite_sp_irrel sp₁ sp₂ w env (t := a) h]
  | .shr a k, h => by simp [Term.eval, termBelowSite_sp_irrel sp₁ sp₂ w env (t := a) h]
  | .add a c, h => by
    simp only [termBelowSite, Bool.and_eq_true] at h
    simp [Term.eval, termBelowSite_sp_irrel sp₁ sp₂ w env h.1,
      termBelowSite_sp_irrel sp₁ sp₂ w env h.2]
  | .sub a c, h => by
    simp only [termBelowSite, Bool.and_eq_true] at h
    simp [Term.eval, termBelowSite_sp_irrel sp₁ sp₂ w env h.1,
      termBelowSite_sp_irrel sp₁ sp₂ w env h.2]
  | .mul a c, h => by
    simp only [termBelowSite, Bool.and_eq_true] at h
    simp [Term.eval, termBelowSite_sp_irrel sp₁ sp₂ w env h.1,
      termBelowSite_sp_irrel sp₁ sp₂ w env h.2]
  | .band a c, h => by
    simp only [termBelowSite, Bool.and_eq_true] at h
    simp [Term.eval, termBelowSite_sp_irrel sp₁ sp₂ w env h.1,
      termBelowSite_sp_irrel sp₁ sp₂ w env h.2]
  | .bor a c, h => by
    simp only [termBelowSite, Bool.and_eq_true] at h
    simp [Term.eval, termBelowSite_sp_irrel sp₁ sp₂ w env h.1,
      termBelowSite_sp_irrel sp₁ sp₂ w env h.2]
  | .bxor a c, h => by
    simp only [termBelowSite, Bool.and_eq_true] at h
    simp [Term.eval, termBelowSite_sp_irrel sp₁ sp₂ w env h.1,
      termBelowSite_sp_irrel sp₁ sp₂ w env h.2]
  | .pick _ _ a c y n, h => by
    simp only [termBelowSite, Bool.and_eq_true] at h
    simp [Term.eval, termBelowSite_sp_irrel sp₁ sp₂ w env h.1.1.1,
      termBelowSite_sp_irrel sp₁ sp₂ w env h.1.1.2,
      termBelowSite_sp_irrel sp₁ sp₂ w env h.1.2,
      termBelowSite_sp_irrel sp₁ sp₂ w env h.2]

theorem termBelowSite_step {b site : Nat} (hle : b ≤ site) (sp : Nat)
    (w : Nat → Nat) (env : Env) (val : W) (kw : Nat) :
    ∀ {t : Term}, termBelowSite b t = true →
      t.eval sp (fun s => if s = site then kw else w s)
        (HaleTrace.Output.stepEnv env site val) = t.eval sp w env
  | .read i, h => by
    simp only [termBelowSite, decide_eq_true_eq] at h
    have hne : i ≠ site := by omega
    simp [Term.eval, HaleTrace.Output.stepEnv, hne]
  | .result i, h => by
    simp only [termBelowSite, decide_eq_true_eq] at h
    have hne : i ≠ site := by omega
    simp [Term.eval, HaleTrace.Output.stepEnv, hne]
  | .arg _, _ | .lit _, _ => rfl
  | .frame _, h | .image _, h | .fresh _, h => by simp [termBelowSite] at h
  | .plus a d, h => by
    simp [Term.eval, termBelowSite_step hle sp w env val kw (t := a) h]
  | .shl a k, h => by
    simp [Term.eval, termBelowSite_step hle sp w env val kw (t := a) h]
  | .shr a k, h => by
    simp [Term.eval, termBelowSite_step hle sp w env val kw (t := a) h]
  | .add a c, h => by
    simp only [termBelowSite, Bool.and_eq_true] at h
    simp [Term.eval, termBelowSite_step hle sp w env val kw h.1,
      termBelowSite_step hle sp w env val kw h.2]
  | .sub a c, h => by
    simp only [termBelowSite, Bool.and_eq_true] at h
    simp [Term.eval, termBelowSite_step hle sp w env val kw h.1,
      termBelowSite_step hle sp w env val kw h.2]
  | .mul a c, h => by
    simp only [termBelowSite, Bool.and_eq_true] at h
    simp [Term.eval, termBelowSite_step hle sp w env val kw h.1,
      termBelowSite_step hle sp w env val kw h.2]
  | .band a c, h => by
    simp only [termBelowSite, Bool.and_eq_true] at h
    simp [Term.eval, termBelowSite_step hle sp w env val kw h.1,
      termBelowSite_step hle sp w env val kw h.2]
  | .bor a c, h => by
    simp only [termBelowSite, Bool.and_eq_true] at h
    simp [Term.eval, termBelowSite_step hle sp w env val kw h.1,
      termBelowSite_step hle sp w env val kw h.2]
  | .bxor a c, h => by
    simp only [termBelowSite, Bool.and_eq_true] at h
    simp [Term.eval, termBelowSite_step hle sp w env val kw h.1,
      termBelowSite_step hle sp w env val kw h.2]
  | .pick _ _ a c y n, h => by
    simp only [termBelowSite, Bool.and_eq_true] at h
    simp [Term.eval, termBelowSite_step hle sp w env val kw h.1.1.1,
      termBelowSite_step hle sp w env val kw h.1.1.2,
      termBelowSite_step hle sp w env val kw h.1.2,
      termBelowSite_step hle sp w env val kw h.2]

def termBelowArg (bound : Nat) : Term → Bool
  | .arg i => decide (i < bound)
  | .read _ | .result _ | .frame _ | .image _ | .fresh _ => false
  | .lit _ => true
  | .plus a _ | .shl a _ | .shr a _ => termBelowArg bound a
  | .add a b | .sub a b | .mul a b | .band a b | .bor a b | .bxor a b =>
    termBelowArg bound a && termBelowArg bound b
  | .pick _ _ a b y n =>
    termBelowArg bound a && termBelowArg bound b &&
      termBelowArg bound y && termBelowArg bound n

theorem termBelowArg_mono {b₁ b₂ : Nat} (hle : b₁ ≤ b₂) :
    ∀ {t : Term}, termBelowArg b₁ t = true → termBelowArg b₂ t = true
  | .arg i, h => by simp only [termBelowArg, decide_eq_true_eq] at h ⊢; omega
  | .read _, h | .result _, h | .frame _, h | .image _, h | .fresh _, h => by
    simp [termBelowArg] at h
  | .lit _, _ => rfl
  | .plus a _, h | .shl a _, h | .shr a _, h =>
    termBelowArg_mono hle (t := a) h
  | .add a b, h | .sub a b, h | .mul a b, h | .band a b, h | .bor a b, h | .bxor a b, h => by
    simp only [termBelowArg, Bool.and_eq_true] at h ⊢
    exact ⟨termBelowArg_mono hle h.1, termBelowArg_mono hle h.2⟩
  | .pick _ _ a b y n, h => by
    simp only [termBelowArg, Bool.and_eq_true] at h ⊢
    exact ⟨⟨⟨termBelowArg_mono hle h.1.1.1, termBelowArg_mono hle h.1.1.2⟩,
      termBelowArg_mono hle h.1.2⟩, termBelowArg_mono hle h.2⟩

theorem termBelowArg_append (xs more : List W) :
    ∀ {t : Term}, termBelowArg xs.length t = true →
      t.eval 128 (fun _ => 8) (HaleNative.Spine.environment (xs ++ more)) =
        t.eval 128 (fun _ => 8) (HaleNative.Spine.environment xs)
  | .arg i, h => by
    simp only [termBelowArg, decide_eq_true_eq] at h
    simp [Term.eval, HaleNative.Spine.environment, List.getElem?_append_left h]
  | .lit _, _ => rfl
  | .read _, h | .result _, h | .frame _, h | .image _, h | .fresh _, h => by
    simp [termBelowArg] at h
  | .plus a d, h => by simp [Term.eval, termBelowArg_append xs more (t := a) h]
  | .shl a k, h => by simp [Term.eval, termBelowArg_append xs more (t := a) h]
  | .shr a k, h => by simp [Term.eval, termBelowArg_append xs more (t := a) h]
  | .add a b, h => by
    simp only [termBelowArg, Bool.and_eq_true] at h
    simp [Term.eval, termBelowArg_append xs more h.1, termBelowArg_append xs more h.2]
  | .sub a b, h => by
    simp only [termBelowArg, Bool.and_eq_true] at h
    simp [Term.eval, termBelowArg_append xs more h.1, termBelowArg_append xs more h.2]
  | .mul a b, h => by
    simp only [termBelowArg, Bool.and_eq_true] at h
    simp [Term.eval, termBelowArg_append xs more h.1, termBelowArg_append xs more h.2]
  | .band a b, h => by
    simp only [termBelowArg, Bool.and_eq_true] at h
    simp [Term.eval, termBelowArg_append xs more h.1, termBelowArg_append xs more h.2]
  | .bor a b, h => by
    simp only [termBelowArg, Bool.and_eq_true] at h
    simp [Term.eval, termBelowArg_append xs more h.1, termBelowArg_append xs more h.2]
  | .bxor a b, h => by
    simp only [termBelowArg, Bool.and_eq_true] at h
    simp [Term.eval, termBelowArg_append xs more h.1, termBelowArg_append xs more h.2]
  | .pick _ _ a b y n, h => by
    simp only [termBelowArg, Bool.and_eq_true] at h
    simp [Term.eval, termBelowArg_append xs more h.1.1.1, termBelowArg_append xs more h.1.1.2,
      termBelowArg_append xs more h.1.2, termBelowArg_append xs more h.2]

theorem closedTerm_eval_eq (sp : Nat) (w : Nat → Nat) (env : Env) :
    ∀ {t : Term}, closedTerm t = true →
      t.eval sp w env = t.eval 128 (fun _ => 8) (HaleNative.Spine.environment [])
  | .lit _, _ => rfl
  | .plus a d, h => by simp [Term.eval, closedTerm_eval_eq sp w env (t := a) h]
  | .shl a k, h => by simp [Term.eval, closedTerm_eval_eq sp w env (t := a) h]
  | .shr a k, h => by simp [Term.eval, closedTerm_eval_eq sp w env (t := a) h]
  | .add a b, h => by
    simp only [closedTerm, Bool.and_eq_true] at h
    simp [Term.eval, closedTerm_eval_eq sp w env h.1, closedTerm_eval_eq sp w env h.2]
  | .sub a b, h => by
    simp only [closedTerm, Bool.and_eq_true] at h
    simp [Term.eval, closedTerm_eval_eq sp w env h.1, closedTerm_eval_eq sp w env h.2]
  | .mul a b, h => by
    simp only [closedTerm, Bool.and_eq_true] at h
    simp [Term.eval, closedTerm_eval_eq sp w env h.1, closedTerm_eval_eq sp w env h.2]
  | .band a b, h => by
    simp only [closedTerm, Bool.and_eq_true] at h
    simp [Term.eval, closedTerm_eval_eq sp w env h.1, closedTerm_eval_eq sp w env h.2]
  | .bor a b, h => by
    simp only [closedTerm, Bool.and_eq_true] at h
    simp [Term.eval, closedTerm_eval_eq sp w env h.1, closedTerm_eval_eq sp w env h.2]
  | .bxor a b, h => by
    simp only [closedTerm, Bool.and_eq_true] at h
    simp [Term.eval, closedTerm_eval_eq sp w env h.1, closedTerm_eval_eq sp w env h.2]
  | .arg _, h | .frame _, h | .image _, h | .read _, h | .result _, h | .fresh _, h
  | .pick _ _ _ _ _ _, h => by simp [closedTerm] at h

theorem closedTerm_belowSite {b : Nat} :
    ∀ {t : Term}, closedTerm t = true → termBelowSite b t = true
  | .lit _, _ => rfl
  | .plus a _, h | .shl a _, h | .shr a _, h => closedTerm_belowSite (t := a) h
  | .add a c, h | .sub a c, h | .mul a c, h | .band a c, h | .bor a c, h | .bxor a c, h => by
    simp only [closedTerm, termBelowSite, Bool.and_eq_true] at h ⊢
    exact ⟨closedTerm_belowSite h.1, closedTerm_belowSite h.2⟩
  | .arg _, h | .frame _, h | .image _, h | .read _, h | .result _, h | .fresh _, h
  | .pick _ _ _ _ _ _, h => by simp [closedTerm] at h

theorem fixed_implies_closed :
    ∀ {t : Term}, fixed t = true → closedTerm t = true
  | .lit _, _ => rfl
  | .shl a _, h | .shr a _, h => fixed_implies_closed (t := a) h
  | .band a b, h | .bxor a b, h | .bor a b, h | .mul a b, h | .add a b, h | .sub a b, h => by
    simp only [fixed, closedTerm, Bool.and_eq_true] at h ⊢
    exact ⟨fixed_implies_closed h.1, fixed_implies_closed h.2⟩
  | .arg _, h | .frame _, h | .image _, h | .plus _ _, h | .read _, h | .result _, h
  | .fresh _, h | .pick _ _ _ _ _ _, h => by simp [fixed] at h

theorem substPick_eval {target : Test} {val : Bool} {sp : Nat} {w : Nat → Nat} {env : Env}
    (hh : target.holds sp w env = val) :
    ∀ t : Term, (substPick target val t).eval sp w env = t.eval sp w env
  | .arg _ | .lit _ | .frame _ | .image _ | .read _ | .result _ | .fresh _ => rfl
  | .plus a d => by simp [substPick, Term.eval, substPick_eval hh a]
  | .shl a k => by simp [substPick, Term.eval, substPick_eval hh a]
  | .shr a k => by simp [substPick, Term.eval, substPick_eval hh a]
  | .add a b => by simp [substPick, Term.eval, substPick_eval hh a, substPick_eval hh b]
  | .sub a b => by simp [substPick, Term.eval, substPick_eval hh a, substPick_eval hh b]
  | .mul a b => by simp [substPick, Term.eval, substPick_eval hh a, substPick_eval hh b]
  | .band a b => by simp [substPick, Term.eval, substPick_eval hh a, substPick_eval hh b]
  | .bor a b => by simp [substPick, Term.eval, substPick_eval hh a, substPick_eval hh b]
  | .bxor a b => by simp [substPick, Term.eval, substPick_eval hh a, substPick_eval hh b]
  | .pick bytes rel a b y n => by
    dsimp only [substPick]
    by_cases hmatch :
        ((⟨bytes, substPick target val a, substPick target val b, rel⟩ : Test) == target) = true
    · rw [ite_eq_left hmatch]
      have hteq : (⟨bytes, substPick target val a, substPick target val b, rel⟩ : Test) = target :=
        eq_of_beq hmatch
      have hcond : rel.test bytes (a.eval sp w env) (b.eval sp w env) = val := by
        rw [← substPick_eval hh a, ← substPick_eval hh b]
        change (⟨bytes, substPick target val a, substPick target val b, rel⟩ : Test).holds sp w env = val
        rw [hteq]
        exact hh
      cases val with
      | true =>
        simp [Term.eval, hcond, substPick_eval hh y]
      | false =>
        simp [Term.eval, hcond, substPick_eval hh n]
    · rw [ite_eq_right hmatch]
      simp [Term.eval, substPick_eval hh a, substPick_eval hh b,
        substPick_eval hh y, substPick_eval hh n]

private theorem closedValuesPick_mem (sp : Nat) (w : Nat → Nat) (env : Env) :
    ∀ (fuel : Nat) {t : Term} {vals : List W},
      closedValues.closedValuesPick fuel t = some vals →
      t.eval sp w env ∈ vals
  | 0, t, vals, h => by
    dsimp only [closedValues.closedValuesPick] at h
    cases hc : closedTerm t with
    | false => simp [hc] at h
    | true =>
      simp only [hc, ite_true, Option.some.injEq] at h
      subst h
      simp [closedTerm_eval_eq sp w env hc]
  | fuel + 1, t, vals, h => by
    dsimp only [closedValues.closedValuesPick] at h
    cases hc : closedTerm t with
    | true =>
      simp only [hc, ite_true, Option.some.injEq] at h
      subst h
      simp [closedTerm_eval_eq sp w env hc]
    | false =>
      simp only [hc, Bool.false_eq_true, ite_false] at h
      cases hfp : firstPick t with
      | none => simp [hfp] at h
      | some c =>
        simp only [hfp, Option.bind_eq_bind] at h
        cases hys : closedValues.closedValuesPick fuel (substPick c true t) with
        | none => simp [hys] at h
        | some ys =>
          cases hns : closedValues.closedValuesPick fuel (substPick c false t) with
          | none => simp [hys, hns] at h
          | some ns =>
            simp only [hys, hns, Option.bind_some, Option.pure_def, Option.some.injEq] at h
            subst h
            cases hch : c.holds sp w env with
            | true =>
              rw [← substPick_eval hch t]
              exact List.mem_append_left ns (closedValuesPick_mem sp w env fuel hys)
            | false =>
              rw [← substPick_eval hch t]
              exact List.mem_append_right ys (closedValuesPick_mem sp w env fuel hns)

theorem closedValues_mem (sp : Nat) (w : Nat → Nat) (env : Env) {t : Term} {vals : List W}
    (h : closedValues 8 t = some vals) :
    t.eval sp w env ∈ vals := by
  unfold closedValues at h
  cases hc : closedTerm t with
  | true =>
    simp only [hc, ite_true, Option.some.injEq] at h
    subst h
    simp [closedTerm_eval_eq sp w env hc]
  | false =>
    simp only [hc, Bool.false_eq_true, ite_false] at h
    exact closedValuesPick_mem sp w env 8 h

theorem ofNat_emod_eq_ofInt (i : Int) :
    BitVec.ofNat 64 (i % (2^64 : Int)).toNat = BitVec.ofInt 64 i := by
  apply BitVec.eq_of_toNat_eq
  have h0 : 0 ≤ i % (2^64 : Int) := Int.emod_nonneg i (by decide)
  have h1 : i % (2^64 : Int) < (2^64 : Int) := Int.emod_lt_of_pos i (by decide)
  have h2 : (i % (2^64 : Int)).toNat < 2^64 := by omega
  rw [BitVec.toNat_ofNat, Nat.mod_eq_of_lt h2]
  rfl

theorem andLit_eval (sp : Nat) (w : Nat → Nat) (env : Env) :
    ∀ (t : Term) (n : Nat),
      (andLit t n).eval sp w env = t.eval sp w env &&& BitVec.ofNat 64 n
  | .band a (.lit m), n => by
    dsimp only [andLit]
    by_cases hnm : (n &&& m == n) = true
    · rw [ite_eq_left hnm, andLit_eval sp w env a n]
      have heq : n &&& m = n := eq_of_beq hnm
      apply BitVec.eq_of_getLsbD_eq
      intro i hi
      simp only [Term.eval, BitVec.getLsbD_and, BitVec.getLsbD_ofNat, hi, decide_true,
        Bool.true_and]
      have hbit : n.testBit i = (m.testBit i && n.testBit i) := by
        rw [Bool.and_comm, ← Nat.testBit_and, heq]
      rw [Bool.and_assoc, ← hbit]
    · rw [ite_eq_right hnm]; rfl
  | .shl a k, n => by
    dsimp only [andLit, Term.eval]
    rw [andLit_eval sp w env a (n >>> k)]
    apply BitVec.eq_of_getLsbD_eq
    intro i hi
    simp only [BitVec.getLsbD_shiftLeft, BitVec.getLsbD_and, BitVec.getLsbD_ofNat, hi,
      decide_true, Bool.true_and]
    by_cases hik : i < k
    · simp [hik]
    · have hik' : i - k < 64 := by omega
      simp only [hik, decide_false, Bool.not_false, hik', decide_true, Bool.true_and,
        Nat.testBit_shiftRight, show k + (i - k) = i by omega]
  | .arg _, _ | .lit _, _ | .frame _, _ | .image _, _ | .plus _ _, _ | .read _, _
  | .result _, _ | .fresh _, _ | .add _ _, _ | .sub _ _, _ | .mul _ _, _
  | .bor _ _, _ | .bxor _ _, _ | .shr _ _, _ | .pick _ _ _ _ _ _, _ => rfl
  | .band _ (.arg _), _ | .band _ (.frame _), _ | .band _ (.image _), _
  | .band _ (.plus _ _), _ | .band _ (.read _), _ | .band _ (.result _), _
  | .band _ (.fresh _), _ | .band _ (.add _ _), _ | .band _ (.sub _ _), _
  | .band _ (.mul _ _), _ | .band _ (.band _ _), _ | .band _ (.bor _ _), _
  | .band _ (.bxor _ _), _ | .band _ (.shl _ _), _ | .band _ (.shr _ _), _
  | .band _ (.pick _ _ _ _ _ _), _ => rfl

def planBelowArg (bound : Nat) : HaleNative.Spine.Plan → Bool
  | .done _ fs => fs.all fun f => f.all (termBelowArg bound)
  | .resume args emit =>
    args.all (termBelowArg bound) &&
      emit.all fun (_, fs) => fs.all fun f => f.all (termBelowArg bound)
  | .fork t y n =>
    termBelowArg bound t.a && termBelowArg bound t.b &&
      planBelowArg bound y && planBelowArg bound n
  | .mulh i a b next =>
    termBelowArg bound a && termBelowArg bound b &&
      decide (i = bound) && planBelowArg (bound + 1) next
  | _ => true

theorem planEval_belowArg_append (xs more : List W) :
    ∀ {p : HaleNative.Spine.Plan}, planBelowArg xs.length p = true →
      p.eval (xs ++ more) = p.eval xs
  | .done tag fs, h => by
    simp only [planBelowArg, List.all_eq_true] at h
    simp only [HaleNative.Spine.Plan.eval]
    congr 2
    apply List.map_congr_left
    intro f hf
    cases f with
    | none => rfl
    | some t =>
      have ht : termBelowArg xs.length t = true := by simpa using h (some t) hf
      exact congrArg some (termBelowArg_append xs more ht)
  | .fork t y n, h => by
    simp only [planBelowArg, Bool.and_eq_true] at h
    have ha := termBelowArg_append xs more h.1.1.1
    have hb := termBelowArg_append xs more h.1.1.2
    have ht : t.holds 128 (fun _ => 8) (HaleNative.Spine.environment (xs ++ more)) =
        t.holds 128 (fun _ => 8) (HaleNative.Spine.environment xs) := by
      simp [Test.holds, ha, hb]
    simp [HaleNative.Spine.Plan.eval, ht, planEval_belowArg_append xs more h.1.2,
      planEval_belowArg_append xs more h.2]
  | .resume _ _, _ | .mulh _ _ _ _, _ | .expand _, _ | .suffix _ _, _ | .reject, _ => rfl

def isLeafPlan : HaleNative.Spine.Plan → Bool
  | .done _ _ | .resume _ _ => true
  | _ => false

theorem act_belowArg_append (xs more : List W) :
    ∀ {p : HaleNative.Spine.Plan},
      isLeafPlan p = true →
      planBelowArg xs.length p = true →
      HaleNative.Spine.act (xs ++ more) p = HaleNative.Spine.act xs p
  | .done tag fs, _, h => by
    simp [HaleNative.Spine.act, planEval_belowArg_append xs more (p := .done tag fs) h]
  | .resume args emit, _, h => by
    simp only [planBelowArg, Bool.and_eq_true, List.all_eq_true] at h
    simp only [HaleNative.Spine.act, Option.some.injEq, HaleNative.Spine.Action.resume.injEq]
    refine ⟨?_, ?_⟩
    · apply List.map_congr_left
      intro a ha
      exact termBelowArg_append xs more (h.1 a ha)
    · cases emit with
      | none => rfl
      | some pair =>
        rcases pair with ⟨j, fs⟩
        simp only [Option.map_some, Option.some.injEq, HaleNative.Spine.Row.mk.injEq, true_and]
        have hfs : ∀ x ∈ fs, x.all (termBelowArg xs.length) = true := by simpa using h.2
        apply List.map_congr_left
        intro f hf
        cases f with
        | none => rfl
        | some t =>
          have ht : termBelowArg xs.length t = true := by simpa using hfs (some t) hf
          exact congrArg some (termBelowArg_append xs more ht)
  | .fork _ _ _, hm, _ | .mulh _ _ _ _, hm, _ | .expand _, hm, _ | .suffix _ _, hm, _
  | .reject, hm, _ => by simp [isLeafPlan] at hm

def planResumeArgsEq (expected : List Term) : HaleNative.Spine.Plan → Bool
  | .resume args _ => args == expected
  | .fork _ y n => planResumeArgsEq expected y && planResumeArgsEq expected n
  | .mulh _ _ _ next => planResumeArgsEq expected next
  | _ => true

theorem act_resume_args_of_planResumeArgsEq {expected : List Term}
    {xs : List W} (hbelow : ∀ a ∈ expected, termBelowArg xs.length a = true) :
    ∀ {p : HaleNative.Spine.Plan} {more : List W} {emit : Option HaleNative.Spine.Row}
      (suffix : List W),
      planResumeArgsEq expected p = true →
      HaleNative.Spine.act (xs ++ suffix) p = some (.resume more emit) →
      more = expected.map (Term.eval 128 (fun _ => 8) (HaleNative.Spine.environment xs))
  | .resume args _, more, emit, suffix, heq, hact => by
    have hargs : args = expected := by simpa [planResumeArgsEq, beq_iff_eq] using heq
    subst hargs
    simp only [HaleNative.Spine.act, Option.some.injEq, HaleNative.Spine.Action.resume.injEq] at hact
    rw [← hact.1]
    apply List.map_congr_left
    intro a ha
    exact termBelowArg_append xs suffix (hbelow a ha)
  | .fork t y n, more, emit, suffix, heq, hact => by
    simp only [planResumeArgsEq, Bool.and_eq_true] at heq
    dsimp only [HaleNative.Spine.act] at hact
    split at hact
    · exact act_resume_args_of_planResumeArgsEq hbelow suffix heq.1 hact
    · exact act_resume_args_of_planResumeArgsEq hbelow suffix heq.2 hact
  | .mulh i a b next, more, emit, suffix, heq, hact => by
    simp only [planResumeArgsEq] at heq
    dsimp only [HaleNative.Spine.act] at hact
    split at hact
    · rw [List.append_assoc] at hact
      exact act_resume_args_of_planResumeArgsEq hbelow _ heq hact
    · cases hact
  | .done _ _, _, _, _, _, hact | .expand _, _, _, _, _, hact
  | .suffix _ _, _, _, _, _, hact | .reject, _, _, _, _, hact => by
    simp [HaleNative.Spine.act, HaleNative.Spine.Plan.eval] at hact

def planIsResult (res : HaleNative.Spine.Plan) : HaleNative.Spine.Plan → Bool
  | .reject => true
  | .fork _ y n => planIsResult res y && planIsResult res n
  | .mulh _ _ _ next => planIsResult res next
  | p => p == res

theorem act_of_planIsResult {res : HaleNative.Spine.Plan} {xs : List W}
    (hleaf : isLeafPlan res = true)
    (hbelow : planBelowArg xs.length res = true) :
    ∀ {p : HaleNative.Spine.Plan} {action : HaleNative.Spine.Action} (suffix : List W),
      planIsResult res p = true →
      HaleNative.Spine.act (xs ++ suffix) p = some action →
      HaleNative.Spine.act xs res = some action
  | .reject, _, _, _, hact => by simp [HaleNative.Spine.act, HaleNative.Spine.Plan.eval] at hact
  | .fork t y n, action, suffix, his, hact => by
    simp only [planIsResult, Bool.and_eq_true] at his
    dsimp only [HaleNative.Spine.act] at hact
    split at hact
    · exact act_of_planIsResult hleaf hbelow suffix his.1 hact
    · exact act_of_planIsResult hleaf hbelow suffix his.2 hact
  | .mulh i a b next, action, suffix, his, hact => by
    dsimp only [planIsResult] at his
    dsimp only [HaleNative.Spine.act] at hact
    split at hact
    · rw [List.append_assoc] at hact
      exact act_of_planIsResult hleaf hbelow _ his hact
    · cases hact
  | .done tag fs, action, suffix, his, hact => by
    have heq : HaleNative.Spine.Plan.done tag fs = res := by simpa [planIsResult, beq_iff_eq] using his
    subst heq
    rwa [act_belowArg_append xs suffix hleaf hbelow] at hact
  | .resume args emit, action, suffix, his, hact => by
    have heq : HaleNative.Spine.Plan.resume args emit = res := by
      simpa [planIsResult, beq_iff_eq] using his
    subst heq
    rwa [act_belowArg_append xs suffix hleaf hbelow] at hact
  | .expand rows, _, _, his, _ => by
    have heq : HaleNative.Spine.Plan.expand rows = res := by simpa [planIsResult, beq_iff_eq] using his
    subst heq; simp [isLeafPlan] at hleaf
  | .suffix hd tl, _, _, his, _ => by
    have heq : HaleNative.Spine.Plan.suffix hd tl = res := by simpa [planIsResult, beq_iff_eq] using his
    subst heq; simp [isLeafPlan] at hleaf

def planNoStop : HaleNative.Spine.Plan → Bool
  | .reject => true
  | .resume _ _ => true
  | .fork _ y n => planNoStop y && planNoStop n
  | .mulh _ _ _ next => planNoStop next
  | _ => false

theorem act_not_stop_of_planNoStop :
    ∀ {p : HaleNative.Spine.Plan} {xs : List W} {sRow : HaleNative.Spine.Row},
      planNoStop p = true →
      HaleNative.Spine.act xs p ≠ some (.stop sRow)
  | .reject, _, _, _ => by simp [HaleNative.Spine.act, HaleNative.Spine.Plan.eval]
  | .resume _ _, _, _, _ => by simp [HaleNative.Spine.act]
  | .fork _ y n, xs, sRow, hno => by
    simp only [planNoStop, Bool.and_eq_true] at hno
    dsimp only [HaleNative.Spine.act]
    split
    · exact act_not_stop_of_planNoStop hno.1
    · exact act_not_stop_of_planNoStop hno.2
  | .mulh _ _ _ next, xs, sRow, hno => by
    dsimp only [planNoStop] at hno
    dsimp only [HaleNative.Spine.act]
    split
    · exact act_not_stop_of_planNoStop hno
    · simp
  | .done _ _, _, _, hno | .expand _, _, _, hno | .suffix _ _, _, _, hno => by
    simp [planNoStop] at hno

/-! ### Syntactic `walkWindow` monotonicity lemmas -/

private theorem bind_some_eq {α β : Type} {x : Option α} {f : α → Option β} {y : β}
    (h : (x >>= f) = some y) : ∃ a, x = some a ∧ f a = some y := by
  cases x with
  | none => cases h
  | some a => exact ⟨a, rfl, h⟩

private theorem guard_eq_some {p : Prop} [Decidable p] {u : Unit}
    (h : guard p = some u) : p := by
  unfold guard at h
  split at h
  · assumption
  · cases h

theorem finish_is_resume_of_args_nonempty {layout : HaleNative.Spine.Layout}
    {s : Frame} {v : Cell} {p : HaleNative.Spine.Plan}
    (hne : s.arguments ≠ [])
    (hf : finish layout s v = some p) :
    ∃ emit, p = .resume s.arguments emit := by
  unfold finish at hf
  simp only [Option.bind_eq_bind, Option.pure_def] at hf
  obtain ⟨r, _, h1⟩ := bind_some_eq hf
  have hne_b : s.arguments.isEmpty = false := by
    cases h : s.arguments with
    | nil => exact absurd h hne
    | cons _ _ => rfl
  cases hlk : r.link with
  | none =>
    rw [hlk] at h1
    obtain ⟨_, _, h2⟩ := bind_some_eq h1
    obtain ⟨_, _, h3⟩ := bind_some_eq h2
    simp only [hne_b, Bool.false_eq_true, ite_false, Option.some.injEq] at h3
    exact ⟨some (r.tag, r.fields), h3.symm⟩
  | some lk =>
    rw [hlk] at h1
    cases lk <;> dsimp only at h1 <;> try (cases h1; done)
    obtain ⟨_, _, h2⟩ := bind_some_eq h1
    obtain ⟨_, _, h3⟩ := bind_some_eq h2
    simp only [hne_b, Bool.false_eq_true, ite_false, Option.some.injEq] at h3
    exact ⟨some (r.tag, r.fields), h3.symm⟩

private theorem put_props {s u : Frame} {a : Term} {k : Nat} {v : Term}
    (hput : put s a k v = some u) :
    u.args = s.args ∧ u.child = s.child ∧ u.arguments = s.arguments ∧
    u.result = s.result ∧ u.allocated = s.allocated := by
  unfold put at hput
  simp only [Option.bind_eq_bind, Option.pure_def] at hput
  obtain ⟨⟨bc, d⟩, _, hp1⟩ := bind_some_eq hput
  cases bc <;> dsimp only at hp1 <;> try (cases hp1; done)
  obtain ⟨_, _, hp2⟩ := bind_some_eq hp1
  obtain ⟨_, _, hp3⟩ := bind_some_eq hp2
  obtain ⟨_, _, hp4⟩ := bind_some_eq hp3
  obtain ⟨_, _, hp5⟩ := bind_some_eq hp4
  obtain rfl := Option.some.inj hp5
  exact ⟨rfl, rfl, rfl, rfl, rfl⟩

private theorem role_call_props {role : HaleNative.Spine.Role} {s u : Frame}
    {all : List Term} {cell : Option Cell}
    (h : (do
      let args := all.take role.arity
      let vs ← args.mapM s.get
      match role, vs with
      | .alloc, [.arena, .scalar (.lit n), .scalar (.lit align)] =>
        guard (align == 16 && 0 < n && n < 2^32)
        return (some (.block s.sites.length n), { s with allocated := s.allocated + (15 + n) })
      | .create, [.arena] =>
        return (some .scratch, { s with scopes := (s.sites.length, false) :: s.scopes })
      | .create, [.scratch] =>
        let [.result j] := args | none
        let (k, true) :: _ := s.scopes | none
        guard (j == k)
        return (some .scratch, { s with scopes := (s.sites.length, true) :: s.scopes })
      | .set, [.arena] =>
        let (j, false) :: rest := s.scopes | none
        return (none, { s with scopes := (j, true) :: rest })
      | .release, [.scratch] =>
        let [.result j] := args | none
        let (k, active) :: rest := s.scopes | none
        guard (j == k)
        guard (active || (k + 1 == s.sites.length && rest.head?.any Prod.snd))
        return (none, { s with scopes := rest })
      | _, _ => none) = some (cell, u)) :
    u.args = s.args ∧ u.child = s.child ∧ u.arguments = s.arguments ∧
    u.result = s.result ∧ s.allocated ≤ u.allocated := by
  simp only [Option.bind_eq_bind, Option.pure_def] at h
  obtain ⟨vs, hvs, hr1⟩ := bind_some_eq h
  clear hvs
  cases role with
  | alloc =>
    cases vs with | nil => try dsimp only at hr1; cases hr1 | cons v0 tl0 =>
    cases v0 <;> try dsimp only at hr1 <;> try (cases hr1; done)
    cases tl0 with | nil => try dsimp only at hr1; cases hr1 | cons v1 tl1 =>
    cases v1 <;> try dsimp only at hr1 <;> try (cases hr1; done)
    rename_i e1; cases e1 <;> try dsimp only at hr1 <;> try (cases hr1; done)
    cases tl1 with | nil => try dsimp only at hr1; cases hr1 | cons v2 tl2 =>
    cases v2 <;> try dsimp only at hr1 <;> try (cases hr1; done)
    rename_i e2; cases e2 <;> try dsimp only at hr1 <;> try (cases hr1; done)
    cases tl2 with | cons _ _ => try dsimp only at hr1; cases hr1 | nil =>
    try dsimp only at hr1
    obtain ⟨_, _, hr2⟩ := bind_some_eq hr1
    obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj hr2)
    exact ⟨rfl, rfl, rfl, rfl, by dsimp only; omega⟩
  | create =>
    dsimp only [HaleNative.Spine.Role.arity] at hr1
    cases vs with | nil => try dsimp only at hr1; cases hr1 | cons v0 tl0 =>
    cases v0 <;> try dsimp only at hr1 <;> try (cases hr1; done)
    · cases tl0 with | cons _ _ => try dsimp only at hr1; cases hr1 | nil =>
      obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj hr1)
      exact ⟨rfl, rfl, rfl, rfl, Nat.le_refl _⟩
    · cases tl0 with | cons _ _ => try dsimp only at hr1; cases hr1 | nil =>
      try dsimp only at hr1
      cases htk : all.take 1 with
      | nil => try rw [htk] at hr1; try dsimp only at hr1; cases hr1
      | cons t0 restA =>
        try rw [htk] at hr1
        cases t0 <;> try dsimp only at hr1 <;> try (cases hr1; done)
        cases restA with
        | cons _ _ => try dsimp only at hr1; cases hr1
        | nil =>
          cases hsc : s.scopes with
          | nil => try rw [hsc] at hr1; try dsimp only at hr1; cases hr1
          | cons sc restSc =>
            try rw [hsc] at hr1
            rcases sc with ⟨k, act⟩
            cases act <;> try dsimp only at hr1 <;> try (cases hr1; done)
            obtain ⟨_, _, hr2⟩ := bind_some_eq hr1
            obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj hr2)
            exact ⟨rfl, rfl, rfl, rfl, Nat.le_refl _⟩
  | set =>
    dsimp only [HaleNative.Spine.Role.arity] at hr1
    cases vs with | nil => try dsimp only at hr1; cases hr1 | cons v0 tl0 =>
    cases v0 <;> try dsimp only at hr1 <;> try (cases hr1; done)
    cases tl0 with | cons _ _ => try dsimp only at hr1; cases hr1 | nil =>
    try dsimp only at hr1
    cases hsc : s.scopes with
    | nil => try rw [hsc] at hr1; try dsimp only at hr1; cases hr1
    | cons sc restSc =>
      try rw [hsc] at hr1
      rcases sc with ⟨k, act⟩
      cases act <;> try dsimp only at hr1 <;> try (cases hr1; done)
      obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj hr1)
      exact ⟨rfl, rfl, rfl, rfl, Nat.le_refl _⟩
  | release =>
    dsimp only [HaleNative.Spine.Role.arity] at hr1
    cases vs with | nil => try dsimp only at hr1; cases hr1 | cons v0 tl0 =>
    cases v0 <;> try dsimp only at hr1 <;> try (cases hr1; done)
    cases tl0 with | cons _ _ => try dsimp only at hr1; cases hr1 | nil =>
    try dsimp only at hr1
    cases htk : all.take 1 with
    | nil => try rw [htk] at hr1; try dsimp only at hr1; cases hr1
    | cons t0 restA =>
      try rw [htk] at hr1
      cases t0 <;> try dsimp only at hr1 <;> try (cases hr1; done)
      cases restA with
      | cons _ _ => try dsimp only at hr1; cases hr1
      | nil =>
        cases hsc : s.scopes with
        | nil => try rw [hsc] at hr1; try dsimp only at hr1; cases hr1
        | cons sc restSc =>
          try rw [hsc] at hr1
          rcases sc with ⟨k, act⟩
          try dsimp only at hr1
          obtain ⟨_, _, hr2⟩ := bind_some_eq hr1
          obtain ⟨_, _, hr3⟩ := bind_some_eq hr2
          obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj hr3)
          exact ⟨rfl, rfl, rfl, rfl, Nat.le_refl _⟩

theorem step_preserves_worker_child {c : Code} {tag : Nat} {fields : List Bool}
    {s u : Frame} {ev : Event} {cell : Option Cell}
    (hch : s.child = true) (hne : s.arguments ≠ [])
    (hres : ∀ res, s.result = some res → ∃ em, res = .resume s.arguments em)
    (hs : step c tag fields s ev = some (cell, u)) :
    u.child = true ∧ u.arguments = s.arguments ∧
    (∀ res, u.result = some res → ∃ em, res = .resume s.arguments em) := by
  cases ev with
  | load a k =>
    simp only [step, Option.bind_eq_bind, Option.pure_def] at hs
    obtain ⟨_, _, h1⟩ := bind_some_eq hs
    obtain ⟨_, _, h2⟩ := bind_some_eq h1
    obtain ⟨_, _, h3⟩ := bind_some_eq h2
    obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj h3)
    exact ⟨hch, rfl, hres⟩
  | store a k v =>
    simp only [step, Option.bind_eq_bind, Option.pure_def] at hs
    obtain ⟨_, _, h1⟩ := bind_some_eq hs
    obtain ⟨u', hput, h2⟩ := bind_some_eq h1
    obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj h2)
    obtain ⟨_, h1p, h2p, h3p, _⟩ := put_props hput
    exact ⟨h1p.trans hch, h2p, fun res hr => hres res (h3p ▸ hr)⟩
  | call fn args passed =>
    cases passed with
    | cons _ _ => simp [step] at hs
    | nil =>
      simp only [step] at hs
      unfold call at hs
      have hself_cond : (fn == c.self && !s.child && s.result.isNone) = false := by
        simp [hch]
      rw [hself_cond] at hs
      simp only [Bool.false_eq_true, ite_false] at hs
      cases hrole : c.roles.lookup fn with
      | some role =>
        rw [hrole] at hs
        obtain ⟨_, h1p, h2p, h3p, _⟩ := role_call_props hs
        exact ⟨h1p.trans hch, h2p, fun res hr => hres res (h3p ▸ hr)⟩
      | none =>
        rw [hrole] at hs
        cases hcp : c.copy with
        | none => rw [hcp] at hs; cases hs
        | some copier =>
          rw [hcp] at hs
          dsimp only [Option.bind_eq_bind, Option.pure_def] at hs
          obtain ⟨_, _, hc2⟩ := bind_some_eq hs
          obtain ⟨cvs, hcvs, hc3⟩ := bind_some_eq hc2
          clear hcvs
          cases cvs with
          | nil => try dsimp only at hc3; cases hc3
          | cons v tl =>
            cases tl with
            | nil => try dsimp only at hc3; cases hc3
            | cons ar tl2 =>
              cases ar <;> try dsimp only at hc3 <;> try (cases hc3; done)
              cases tl2 with
              | cons _ _ => try dsimp only at hc3; cases hc3
              | nil =>
                by_cases hv : v = .result
                · subst hv
                  try dsimp only at hc3
                  obtain ⟨_, _, hc4⟩ := bind_some_eq hc3
                  obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj hc4)
                  refine ⟨hch, rfl, ?_⟩
                  intro res hr
                  obtain rfl := Option.some.inj hr
                  exact ⟨none, rfl⟩
                · cases v <;> try (exfalso; exact hv rfl)
                  all_goals
                    try dsimp only at hc3
                    obtain ⟨row, hfin, hc4⟩ := bind_some_eq hc3
                    obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj hc4)
                    refine ⟨hch, rfl, ?_⟩
                    intro res hr
                    obtain rfl := Option.some.inj hr
                    exact finish_is_resume_of_args_nonempty hne hfin

theorem step_preserves_result_some {c : Code} {tag : Nat} {fields : List Bool}
    {s u : Frame} {ev : Event} {cell : Option Cell} {res : HaleNative.Spine.Plan}
    (hres : s.result = some res)
    (hs : step c tag fields s ev = some (cell, u)) :
    u.result = some res := by
  cases ev with
  | load a k =>
    simp only [step, Option.bind_eq_bind, Option.pure_def] at hs
    obtain ⟨_, _, h1⟩ := bind_some_eq hs
    obtain ⟨_, _, h2⟩ := bind_some_eq h1
    obtain ⟨_, _, h3⟩ := bind_some_eq h2
    obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj h3)
    exact hres
  | store a k v =>
    simp only [step, Option.bind_eq_bind, Option.pure_def] at hs
    obtain ⟨_, _, h1⟩ := bind_some_eq hs
    obtain ⟨u', hput, h2⟩ := bind_some_eq h1
    obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj h2)
    exact (put_props hput).2.2.2.1.trans hres
  | call fn args passed =>
    cases passed with
    | cons _ _ => simp [step] at hs
    | nil =>
      simp only [step] at hs
      unfold call at hs
      have hnone : s.result.isNone = false := by simp [hres]
      have hself : (fn == c.self && !s.child && s.result.isNone) = false := by simp [hnone]
      rw [hself] at hs
      simp only [Bool.false_eq_true, ite_false] at hs
      cases hrole : c.roles.lookup fn with
      | some role =>
        rw [hrole] at hs
        exact (role_call_props hs).2.2.2.1.trans hres
      | none =>
        rw [hrole] at hs
        cases hcp : c.copy with
        | none => rw [hcp] at hs; cases hs
        | some copier =>
          rw [hcp] at hs
          dsimp only [Option.bind_eq_bind, Option.pure_def] at hs
          obtain ⟨_, hg, _⟩ := bind_some_eq hs
          simp [hnone, guard] at hg

private theorem onEvent_cases (c : Code) (tag : Nat) (fields : List Bool)
    (s : Frame) (ev : Event) (k : Frame → HaleNative.Spine.Plan × Nat) :
    (∃ a b, ev = .call mulHigh [a, b] [] ∧
      onEvent c tag fields s ev k =
        let i := wordCount s + 1 + s.temporaries
        match scalar s a, scalar s b with
        | some x, some y =>
          let u : Frame :=
            { s with temporaries := s.temporaries + 1,
                     sites := s.sites ++ [some (.scalar (.arg i))] }
          let (p, alloc) := k u
          (.mulh i x y p, alloc)
        | _, _ => (.reject, 0)) ∨
    onEvent c tag fields s ev k =
      match step c tag fields s ev with
      | none => (.reject, 0)
      | some (r, u) => k { u with sites := u.sites ++ [r] } := by
  cases ev with
  | load _ _ | store _ _ _ => exact Or.inr (by simp [onEvent])
  | call fn all passed =>
    cases passed with
    | cons _ _ => exact Or.inr (by simp [onEvent])
    | nil =>
      cases all with
      | nil => exact Or.inr (by simp [onEvent])
      | cons a tl1 =>
        cases tl1 with
        | nil => exact Or.inr (by simp [onEvent])
        | cons b tl2 =>
          cases tl2 with
          | cons _ _ => exact Or.inr (by simp [onEvent])
          | nil =>
            cases hmh : (fn == mulHigh) with
            | true =>
              have hfn : fn = mulHigh := eq_of_beq hmh
              subst hfn
              exact Or.inl ⟨a, b, rfl, by simp [onEvent]⟩
            | false =>
              exact Or.inr (by simp [onEvent, hmh])

private theorem onEvent_worker_child_props (c : Code) (tag : Nat) (fields : List Bool)
    (s : Frame) (ev : Event) (k : Frame → HaleNative.Spine.Plan × Nat)
    (hk : ∀ u : Frame, u.child = true → u.arguments = s.arguments →
      (∀ res, u.result = some res → ∃ em, res = .resume s.arguments em) →
      planNoStop (k u).1 = true ∧ planResumeArgsEq s.arguments (k u).1 = true)
    (hch : s.child = true) (hne : s.arguments ≠ [])
    (hres : ∀ res, s.result = some res → ∃ em, res = .resume s.arguments em) :
    let p := (onEvent c tag fields s ev k).1
    planNoStop p = true ∧ planResumeArgsEq s.arguments p = true := by
  dsimp only
  rcases onEvent_cases c tag fields s ev k with ⟨a, b, _, hdef⟩ | hdef
  · rw [hdef]
    dsimp only
    cases scalar s a with
    | none => exact ⟨rfl, rfl⟩
    | some x =>
      cases scalar s b with
      | none => exact ⟨rfl, rfl⟩
      | some y => exact hk _ hch rfl hres
  · rw [hdef]
    cases hst : step c tag fields s ev with
    | none => exact ⟨rfl, rfl⟩
    | some pair =>
      rcases pair with ⟨optC, u⟩
      obtain ⟨hch', harg', hres'⟩ := step_preserves_worker_child hch hne hres hst
      exact hk { u with sites := u.sites ++ [optC] } hch' harg' hres'

theorem followTree_worker_child_props (c : Code) (tag : Nat) (fields : List Bool)
    (hcopy : c.copy.isSome = true) :
    ∀ (tr : Tree) (s : Frame),
      s.child = true → s.arguments ≠ [] →
      (∀ res, s.result = some res → ∃ em, res = .resume s.arguments em) →
      let p := (followTree c tag fields tr s).1
      planNoStop p = true ∧ planResumeArgsEq s.arguments p = true
  | .ret v, s, _, _, hres => by
    dsimp only [followTree]
    cases s.live with
    | true => exact ⟨rfl, rfl⟩
    | false =>
      simp only [Bool.false_eq_true, ite_false]
      cases hcp : c.copy with
      | none => simp [hcp] at hcopy
      | some _ =>
        cases s.get v with
        | none => exact ⟨rfl, rfl⟩
        | some cv =>
          cases cv <;> try exact ⟨rfl, rfl⟩
          cases hrs : s.result with
          | none => exact ⟨rfl, rfl⟩
          | some res =>
            obtain ⟨em, rfl⟩ := hres res hrs
            simp [planNoStop, planResumeArgsEq]
  | .step ev rest, s, hch, hne, hres =>
    onEvent_worker_child_props c tag fields s ev
      (fun u => followTree c tag fields rest u)
      (fun u h1 h2 h3 => by
        have ih := followTree_worker_child_props c tag fields hcopy rest u h1
          (h2 ▸ hne) (fun res hr => h2 ▸ h3 res hr)
        simpa [h2] using ih)
      hch hne hres
  | .branch b yes no, s, hch, hne, hres => by
    dsimp only [followTree]
    cases test s b with
    | none => exact ⟨rfl, rfl⟩
    | some tt =>
      dsimp only
      cases (fixed tt.a && fixed tt.b) with
      | true =>
        cases tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment []) with
        | true => exact followTree_worker_child_props c tag fields hcopy yes s hch hne hres
        | false => exact followTree_worker_child_props c tag fields hcopy no s hch hne hres
      | false =>
        have ihy := followTree_worker_child_props c tag fields hcopy yes s hch hne hres
        have ihn := followTree_worker_child_props c tag fields hcopy no s hch hne hres
        simp [planNoStop, planResumeArgsEq, ihy.1, ihy.2, ihn.1, ihn.2]
  | .halt, _, _, _, _ | .stuck _, _, _, _, _ => ⟨rfl, rfl⟩

private theorem onEvents_worker_child_props (c : Code) (tag : Nat) (fields : List Bool) :
    ∀ (es : List Event) (s : Frame) (k : Frame → HaleNative.Spine.Plan × Nat),
      (∀ u : Frame, u.child = true → u.arguments = s.arguments →
        (∀ res, u.result = some res → ∃ em, res = .resume s.arguments em) →
        planNoStop (k u).1 = true ∧ planResumeArgsEq s.arguments (k u).1 = true) →
      s.child = true → s.arguments ≠ [] →
      (∀ res, s.result = some res → ∃ em, res = .resume s.arguments em) →
      let p := (onEvents c tag fields s es k).1
      planNoStop p = true ∧ planResumeArgsEq s.arguments p = true
  | [], s, _k, hk, hch, _, hres => hk s hch rfl hres
  | ev :: es, s, k, hk, hch, hne, hres =>
    onEvent_worker_child_props c tag fields s ev
      (fun u => onEvents c tag fields u es k)
      (fun u h1 h2 h3 => by
        have ih := onEvents_worker_child_props c tag fields es u k
          (fun u' h1' h2' h3' => by
            have := hk u' h1' (h2'.trans h2) (fun res hr => h2 ▸ h3' res hr)
            simpa [h2] using this)
          h1 (h2 ▸ hne) (fun res hr => h2 ▸ h3 res hr)
        simpa [h2] using ih)
      hch hne hres

private theorem walkArms_worker_child_props (s : Frame)
    (k : Nat → State → HaleNative.Spine.Plan × Nat)
    (hk : ∀ pc' st'', planNoStop (k pc' st'').1 = true ∧
      planResumeArgsEq s.arguments (k pc' st'').1 = true)
    (fallback : Nat) :
    ∀ (arms : List (Test × Nat)) (st' : State),
      let p := (walkArms s k fallback arms st').1
      planNoStop p = true ∧ planResumeArgsEq s.arguments p = true
  | [], st' => hk fallback st'
  | (t, target) :: rest, st' => by
    dsimp only [walkArms]
    cases t.hasMarker with
    | true => exact ⟨rfl, rfl⟩
    | false =>
      simp only [Bool.false_eq_true, ite_false]
      cases test s t with
      | none => exact ⟨rfl, rfl⟩
      | some tt =>
        dsimp only
        cases (fixed tt.a && fixed tt.b) with
        | true =>
          cases tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment []) with
          | true => exact hk target { st' with facts := (t, true) :: st'.facts }
          | false =>
            exact walkArms_worker_child_props s k hk fallback rest
              { st' with facts := (t, false) :: st'.facts }
        | false =>
          have hy := hk target { st' with facts := (t, true) :: st'.facts }
          have hn := walkArms_worker_child_props s k hk fallback rest
            { st' with facts := (t, false) :: st'.facts }
          simp [planNoStop, planResumeArgsEq, hy.1, hy.2, hn.1, hn.2]

theorem walkWindow_worker_child_props (arm : Bool) (c : Code) (tag : Nat)
    (fields : List Bool) (base size bytes : Nat)
    (tables : List (Nat × Nat × Nat)) (quiet : List Int)
    (hcopy : c.copy.isSome = true) :
    ∀ (fuel pc : Nat) (st : State) (s : Frame),
      s.child = true → s.arguments ≠ [] →
      (∀ res, s.result = some res → ∃ em, res = .resume s.arguments em) →
      let p := (walkWindow arm c tag fields base size bytes tables quiet fuel pc st s).1
      planNoStop p = true ∧ planResumeArgsEq s.arguments p = true
  | 0, _, _, _, _, _, _ => ⟨rfl, rfl⟩
  | fuel + 1, pc, st, s, hch, hne, hres => by
    dsimp only [walkWindow]
    cases (s.sites.length != st.site) with
    | true => exact ⟨rfl, rfl⟩
    | false =>
      simp only [Bool.false_eq_true, ite_false]
      cases stepEntryWindow arm base size bytes tables quiet pc st with
      | none => exact ⟨rfl, rfl⟩
      | some stp =>
        cases stp with
        | go pc' st' =>
          dsimp only
          cases (st'.site != s.sites.length) with
          | true => exact ⟨rfl, rfl⟩
          | false =>
            exact walkWindow_worker_child_props arm c tag fields base size bytes tables quiet
              hcopy fuel pc' st' s hch hne hres
        | events es pc' st' =>
          dsimp only
          cases (es.any Event.hasMarker || st'.site != s.sites.length + es.length) with
          | true => exact ⟨rfl, rfl⟩
          | false =>
            exact onEvents_worker_child_props c tag fields es s
              (fun u => walkWindow arm c tag fields base size bytes tables quiet fuel pc' st' u)
              (fun u h1 h2 h3 => by
                have ih := walkWindow_worker_child_props arm c tag fields base size bytes
                  tables quiet hcopy fuel pc' st' u h1 (h2 ▸ hne)
                  (fun res hr => h2 ▸ h3 res hr)
                simpa [h2] using ih)
              hch hne hres
        | fork t yes no st' =>
          dsimp only
          cases (t.hasMarker || st'.site != s.sites.length) with
          | true => exact ⟨rfl, rfl⟩
          | false =>
            simp only [Bool.false_eq_true, ite_false]
            cases test s t with
            | none => exact ⟨rfl, rfl⟩
            | some tt =>
              dsimp only
              cases (fixed tt.a && fixed tt.b) with
              | true =>
                cases tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment []) with
                | true =>
                  exact walkWindow_worker_child_props arm c tag fields base size bytes tables quiet
                    hcopy fuel yes { st' with facts := (t, true) :: st'.facts } s hch hne hres
                | false =>
                  exact walkWindow_worker_child_props arm c tag fields base size bytes tables quiet
                    hcopy fuel no { st' with facts := (t, false) :: st'.facts } s hch hne hres
              | false =>
                have hy := walkWindow_worker_child_props arm c tag fields base size bytes
                  tables quiet hcopy fuel yes { st' with facts := (t, true) :: st'.facts }
                  s hch hne hres
                have hn := walkWindow_worker_child_props arm c tag fields base size bytes
                  tables quiet hcopy fuel no { st' with facts := (t, false) :: st'.facts }
                  s hch hne hres
                simp [planNoStop, planResumeArgsEq, hy.1, hy.2, hn.1, hn.2]
        | table arms fallback st' =>
          dsimp only
          cases (st'.site != s.sites.length) with
          | true => exact ⟨rfl, rfl⟩
          | false =>
            exact walkArms_worker_child_props s
              (fun pc' st'' =>
                walkWindow arm c tag fields base size bytes tables quiet fuel pc' st'' s)
              (fun pc' st'' =>
                walkWindow_worker_child_props arm c tag fields base size bytes tables quiet
                  hcopy fuel pc' st'' s hch hne hres)
              fallback arms st'
        | done tr =>
          dsimp only
          cases tr.hasMarker with
          | true => exact ⟨rfl, rfl⟩
          | false => exact followTree_worker_child_props c tag fields hcopy tr s hch hne hres

private theorem onEvent_planIsResult (c : Code) (tag : Nat) (fields : List Bool)
    {res : HaleNative.Spine.Plan}
    (s : Frame) (ev : Event) (k : Frame → HaleNative.Spine.Plan × Nat)
    (hk : ∀ u : Frame, u.result = some res → planIsResult res (k u).1 = true)
    (hres : s.result = some res) :
    planIsResult res (onEvent c tag fields s ev k).1 = true := by
  rcases onEvent_cases c tag fields s ev k with ⟨a, b, _, hdef⟩ | hdef
  · rw [hdef]
    dsimp only
    cases scalar s a with
    | none => rfl
    | some _ =>
      cases scalar s b with
      | none => rfl
      | some _ => exact hk _ hres
  · rw [hdef]
    cases hst : step c tag fields s ev with
    | none => rfl
    | some pair =>
      rcases pair with ⟨optC, u⟩
      have hres' : u.result = some res := step_preserves_result_some hres hst
      exact hk { u with sites := u.sites ++ [optC] } hres'

theorem followTree_planIsResult (c : Code) (tag : Nat) (fields : List Bool)
    {res : HaleNative.Spine.Plan}
    (hcopy : c.copy.isSome = true) (hleaf : isLeafPlan res = true) :
    ∀ (tr : Tree) (s : Frame),
      s.result = some res →
      planIsResult res (followTree c tag fields tr s).1 = true
  | .ret v, s, hres => by
    dsimp only [followTree]
    cases s.live with
    | true => rfl
    | false =>
      simp only [Bool.false_eq_true, ite_false]
      cases hcp : c.copy with
      | none => simp [hcp] at hcopy
      | some _ =>
        rw [hres]
        cases s.get v with
        | none => rfl
        | some cv =>
          cases cv <;> try rfl
          cases res with
          | done _ _ | resume _ _ | reject => simp [planIsResult]
          | fork _ _ _ | mulh _ _ _ _ | expand _ | suffix _ _ => simp [isLeafPlan] at hleaf
  | .step ev rest, s, hres =>
    onEvent_planIsResult c tag fields s ev
      (fun u => followTree c tag fields rest u)
      (fun u hu => followTree_planIsResult c tag fields hcopy hleaf rest u hu)
      hres
  | .branch b yes no, s, hres => by
    dsimp only [followTree]
    cases test s b with
    | none => rfl
    | some tt =>
      dsimp only
      cases (fixed tt.a && fixed tt.b) with
      | true =>
        cases tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment []) with
        | true => exact followTree_planIsResult c tag fields hcopy hleaf yes s hres
        | false => exact followTree_planIsResult c tag fields hcopy hleaf no s hres
      | false =>
        simp [planIsResult, followTree_planIsResult c tag fields hcopy hleaf yes s hres,
          followTree_planIsResult c tag fields hcopy hleaf no s hres]
  | .halt, _, _ | .stuck _, _, _ => rfl

private theorem onEvents_planIsResult (c : Code) (tag : Nat) (fields : List Bool)
    {res : HaleNative.Spine.Plan} :
    ∀ (es : List Event) (s : Frame) (k : Frame → HaleNative.Spine.Plan × Nat),
      (∀ u : Frame, u.result = some res → planIsResult res (k u).1 = true) →
      s.result = some res →
      planIsResult res (onEvents c tag fields s es k).1 = true
  | [], s, _k, hk, hres => hk s hres
  | ev :: es, s, k, hk, hres =>
    onEvent_planIsResult c tag fields s ev
      (fun u => onEvents c tag fields u es k)
      (fun u hu => onEvents_planIsResult c tag fields es u k hk hu)
      hres

private theorem walkArms_planIsResult {res : HaleNative.Spine.Plan} (s : Frame)
    (k : Nat → State → HaleNative.Spine.Plan × Nat)
    (hk : ∀ pc' st'', planIsResult res (k pc' st'').1 = true)
    (fallback : Nat) :
    ∀ (arms : List (Test × Nat)) (st' : State),
      planIsResult res (walkArms s k fallback arms st').1 = true
  | [], st' => hk fallback st'
  | (t, target) :: rest, st' => by
    dsimp only [walkArms]
    cases t.hasMarker with
    | true => rfl
    | false =>
      simp only [Bool.false_eq_true, ite_false]
      cases test s t with
      | none => rfl
      | some tt =>
        dsimp only
        cases (fixed tt.a && fixed tt.b) with
        | true =>
          cases tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment []) with
          | true => exact hk target { st' with facts := (t, true) :: st'.facts }
          | false =>
            exact walkArms_planIsResult s k hk fallback rest
              { st' with facts := (t, false) :: st'.facts }
        | false =>
          have hy := hk target { st' with facts := (t, true) :: st'.facts }
          have hn := walkArms_planIsResult s k hk fallback rest
            { st' with facts := (t, false) :: st'.facts }
          simp [planIsResult, hy, hn]

theorem walkWindow_planIsResult (arm : Bool) (c : Code) (tag : Nat)
    (fields : List Bool) (base size bytes : Nat)
    (tables : List (Nat × Nat × Nat)) (quiet : List Int)
    {res : HaleNative.Spine.Plan}
    (hcopy : c.copy.isSome = true) (hleaf : isLeafPlan res = true) :
    ∀ (fuel pc : Nat) (st : State) (s : Frame),
      s.result = some res →
      planIsResult res
        (walkWindow arm c tag fields base size bytes tables quiet fuel pc st s).1 = true
  | 0, _, _, _, _ => rfl
  | fuel + 1, pc, st, s, hres => by
    dsimp only [walkWindow]
    cases (s.sites.length != st.site) with
    | true => rfl
    | false =>
      simp only [Bool.false_eq_true, ite_false]
      cases stepEntryWindow arm base size bytes tables quiet pc st with
      | none => rfl
      | some stp =>
        cases stp with
        | go pc' st' =>
          dsimp only
          cases (st'.site != s.sites.length) with
          | true => rfl
          | false =>
            exact walkWindow_planIsResult arm c tag fields base size bytes tables quiet
              hcopy hleaf fuel pc' st' s hres
        | events es pc' st' =>
          dsimp only
          cases (es.any Event.hasMarker || st'.site != s.sites.length + es.length) with
          | true => rfl
          | false =>
            exact onEvents_planIsResult c tag fields es s
              (fun u => walkWindow arm c tag fields base size bytes tables quiet fuel pc' st' u)
              (fun u hu =>
                walkWindow_planIsResult arm c tag fields base size bytes tables quiet
                  hcopy hleaf fuel pc' st' u hu)
              hres
        | fork t yes no st' =>
          dsimp only
          cases (t.hasMarker || st'.site != s.sites.length) with
          | true => rfl
          | false =>
            simp only [Bool.false_eq_true, ite_false]
            cases test s t with
            | none => rfl
            | some tt =>
              dsimp only
              cases (fixed tt.a && fixed tt.b) with
              | true =>
                cases tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment []) with
                | true =>
                  exact walkWindow_planIsResult arm c tag fields base size bytes tables quiet
                    hcopy hleaf fuel yes { st' with facts := (t, true) :: st'.facts } s hres
                | false =>
                  exact walkWindow_planIsResult arm c tag fields base size bytes tables quiet
                    hcopy hleaf fuel no { st' with facts := (t, false) :: st'.facts } s hres
              | false =>
                have hy := walkWindow_planIsResult arm c tag fields base size bytes tables quiet
                  hcopy hleaf fuel yes { st' with facts := (t, true) :: st'.facts } s hres
                have hn := walkWindow_planIsResult arm c tag fields base size bytes tables quiet
                  hcopy hleaf fuel no { st' with facts := (t, false) :: st'.facts } s hres
                simp [planIsResult, hy, hn]
        | table arms fallback st' =>
          dsimp only
          cases (st'.site != s.sites.length) with
          | true => rfl
          | false =>
            exact walkArms_planIsResult s
              (fun pc' st'' =>
                walkWindow arm c tag fields base size bytes tables quiet fuel pc' st'' s)
              (fun pc' st'' =>
                walkWindow_planIsResult arm c tag fields base size bytes tables quiet
                  hcopy hleaf fuel pc' st'' s hres)
              fallback arms st'
        | done tr =>
          dsimp only
          cases tr.hasMarker with
          | true => rfl
          | false =>
            exact followTree_planIsResult c tag fields hcopy hleaf tr s hres

/-! ### Allocation monotonicity & `planNoReject` lemmas -/

def planNoReject : HaleNative.Spine.Plan → Bool
  | .done _ _ | .resume _ _ => true
  | .fork _ y n => planNoReject y && planNoReject n
  | .mulh _ _ _ next => planNoReject next
  | _ => false

def noMulh : HaleNative.Spine.Plan → Bool
  | .mulh _ _ _ _ => false
  | .fork _ y n => noMulh y && noMulh n
  | _ => true

theorem planNoReject_of_planNextPhaseIn {phases : List W} {forwarded arity : Nat} :
    ∀ {p : HaleNative.Spine.Plan},
      planNextPhaseIn phases forwarded arity p = true →
      planNoReject p = true
  | .done _ _, _ => rfl
  | .resume _ _, _ => rfl
  | .fork _ y n, h => by
    simp only [planNextPhaseIn, planNoReject, Bool.and_eq_true] at h ⊢
    exact ⟨planNoReject_of_planNextPhaseIn h.1, planNoReject_of_planNextPhaseIn h.2⟩
  | .mulh _ _ _ next, h =>
    planNoReject_of_planNextPhaseIn (p := next) h
  | .expand _, h | .suffix _ _, h | .reject, h => by simp [planNextPhaseIn] at h

theorem step_allocated_le {c : Code} {tag : Nat} {fields : List Bool}
    {s u : Frame} {ev : Event} {cell : Option Cell}
    (hs : step c tag fields s ev = some (cell, u)) :
    s.allocated ≤ u.allocated := by
  cases ev with
  | load a k =>
    simp only [step, Option.bind_eq_bind, Option.pure_def] at hs
    obtain ⟨_, _, h1⟩ := bind_some_eq hs
    obtain ⟨_, _, h2⟩ := bind_some_eq h1
    obtain ⟨_, _, h3⟩ := bind_some_eq h2
    obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj h3)
    exact Nat.le_refl _
  | store a k v =>
    simp only [step, Option.bind_eq_bind, Option.pure_def] at hs
    obtain ⟨_, _, h1⟩ := bind_some_eq hs
    obtain ⟨u', hput, h2⟩ := bind_some_eq h1
    obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj h2)
    rw [(put_props hput).2.2.2.2]
    exact Nat.le_refl _
  | call fn args passed =>
    cases passed with
    | cons _ _ => simp [step] at hs
    | nil =>
      simp only [step] at hs
      unfold call at hs
      cases hself : (fn == c.self && !s.child && s.result.isNone) with
      | true =>
        simp only [hself, ite_true, Option.bind_eq_bind, Option.pure_def] at hs
        cases htk : args.take s.args.length with
        | nil => try rw [htk] at hs; try dsimp only at hs; cases hs
        | cons a tl1 =>
          cases tl1 with
          | nil => try rw [htk] at hs; try dsimp only at hs; cases hs
          | cons x rest =>
            try rw [htk] at hs
            try dsimp only at hs
            cases h1 : s.get (match c.copy with | some _ => a | none => x) with
            | none => try rw [h1] at hs; try dsimp only at hs; cases hs
            | some ca =>
              try rw [h1] at hs
              cases ca <;> try dsimp only at hs <;> try (cases hs; done)
              cases h2 : s.get (match c.copy with | some _ => x | none => a) with
              | none => try rw [h2] at hs; try dsimp only at hs; cases hs
              | some cx =>
                try rw [h2] at hs
                cases cx <;> try dsimp only at hs <;> try (cases hs; done)
                try dsimp only at hs
                obtain ⟨_, _, hs1⟩ := bind_some_eq hs
                obtain ⟨_, _, hs2⟩ := bind_some_eq hs1
                obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj hs2)
                exact Nat.le_refl _
      | false =>
        simp only [hself, Bool.false_eq_true, ite_false] at hs
        cases hrole : c.roles.lookup fn with
        | some role =>
          try rw [hrole] at hs
          exact (role_call_props hs).2.2.2.2
        | none =>
          try rw [hrole] at hs
          cases hcp : c.copy with
          | none => try rw [hcp] at hs; try dsimp only at hs; cases hs
          | some copier =>
            try rw [hcp] at hs
            dsimp only [Option.bind_eq_bind, Option.pure_def] at hs
            obtain ⟨_, _, hc2⟩ := bind_some_eq hs
            obtain ⟨cvs, hcvs, hc3⟩ := bind_some_eq hc2
            clear hcvs
            cases cvs with
            | nil => try dsimp only at hc3; cases hc3
            | cons v tl =>
              cases tl with
              | nil => try dsimp only at hc3; cases hc3
              | cons ar tl2 =>
                cases ar <;> try dsimp only at hc3 <;> try (cases hc3; done)
                cases tl2 with
                | cons _ _ => try dsimp only at hc3; cases hc3
                | nil =>
                  cases v <;> (
                    try dsimp only at hc3
                    obtain ⟨_, _, hc4⟩ := bind_some_eq hc3
                    obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj hc4)
                    exact Nat.le_refl _)

private theorem allocated_le_onEvent (c : Code) (tag : Nat) (fields : List Bool)
    (s : Frame) (ev : Event) (k : Frame → HaleNative.Spine.Plan × Nat)
    (hk : ∀ u : Frame, planNoReject (k u).1 = true → u.allocated ≤ (k u).2)
    (hok : planNoReject (onEvent c tag fields s ev k).1 = true) :
    s.allocated ≤ (onEvent c tag fields s ev k).2 := by
  rcases onEvent_cases c tag fields s ev k with ⟨a, b, _, hdef⟩ | hdef
  · rw [hdef] at hok ⊢
    dsimp only at hok ⊢
    cases ha : scalar s a with
    | none => try rw [ha] at hok; simp [planNoReject] at hok
    | some _ =>
      try rw [ha] at hok; try rw [ha]
      cases hb : scalar s b with
      | none => try rw [hb] at hok; simp [planNoReject] at hok
      | some _ =>
        try rw [hb] at hok; try rw [hb]
        simp only [planNoReject] at hok
        exact hk _ hok
  · rw [hdef] at hok ⊢
    cases hst : step c tag fields s ev with
    | none => try rw [hst] at hok; simp [planNoReject] at hok
    | some pair =>
      rcases pair with ⟨optC, u⟩
      try rw [hst] at hok; try rw [hst]
      try dsimp only at hok ⊢
      exact Nat.le_trans (step_allocated_le hst) (hk { u with sites := u.sites ++ [optC] } hok)

theorem allocated_le_followTree (c : Code) (tag : Nat) (fields : List Bool) :
    ∀ (tr : Tree) (s : Frame),
      planNoReject (followTree c tag fields tr s).1 = true →
      s.allocated ≤ (followTree c tag fields tr s).2
  | .ret v, s, hok => by
    dsimp only [followTree] at hok ⊢
    cases hlive : s.live with
    | true => simp [hlive, planNoReject] at hok
    | false =>
      simp only [hlive, Bool.false_eq_true, ite_false] at hok ⊢
      cases hcp : c.copy with
      | some _ =>
        try rw [hcp] at hok; try rw [hcp]
        cases hgv : s.get v with
        | none => try rw [hgv] at hok; simp [planNoReject] at hok
        | some cv =>
          try rw [hgv] at hok; try rw [hgv]
          cases cv <;> try (simp [planNoReject] at hok; done)
          try dsimp only at hok ⊢
          cases hrs : s.result with
          | none => try rw [hrs] at hok; simp [planNoReject] at hok
          | some _ => simp [hrs]
      | none =>
        try rw [hcp] at hok; try rw [hcp]
        cases hgv : s.get v with
        | none => try rw [hgv] at hok; simp [planNoReject] at hok
        | some cv =>
          try rw [hgv] at hok; try rw [hgv]
          cases hrs : s.result with
          | some _ => try rw [hrs] at hok; simp [planNoReject] at hok
          | none =>
            try rw [hrs] at hok; try rw [hrs]
            try dsimp only at hok ⊢
            cases hfin : finish c.output s cv with
            | none => try rw [hfin] at hok; simp [planNoReject] at hok
            | some fp =>
              try rw [hfin] at hok; try rw [hfin]
              cases fp <;> try (simp [planNoReject] at hok; done)
              try dsimp only
              exact Nat.le_refl _
  | .step ev rest, s, hok =>
    allocated_le_onEvent c tag fields s ev
      (fun u => followTree c tag fields rest u)
      (fun u hu => allocated_le_followTree c tag fields rest u hu)
      hok
  | .branch b yes no, s, hok => by
    dsimp only [followTree] at hok ⊢
    cases htest : test s b with
    | none => try rw [htest] at hok; simp [planNoReject] at hok
    | some tt =>
      try rw [htest] at hok; try rw [htest]
      try dsimp only at hok ⊢
      cases hfx : (fixed tt.a && fixed tt.b) with
      | true =>
        simp only [hfx, ite_true] at hok ⊢
        cases hh : tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment []) with
        | true =>
          simp only [hh, ite_true] at hok ⊢
          exact allocated_le_followTree c tag fields yes s hok
        | false =>
          simp only [hh, Bool.false_eq_true, ite_false] at hok ⊢
          exact allocated_le_followTree c tag fields no s hok
      | false =>
        simp only [hfx, Bool.false_eq_true, ite_false] at hok ⊢
        simp only [planNoReject, Bool.and_eq_true] at hok
        exact Nat.le_trans (allocated_le_followTree c tag fields yes s hok.1)
          (Nat.le_max_left _ _)
  | .halt, _, hok | .stuck _, _, hok => by simp [followTree, planNoReject] at hok

theorem allocated_le_onEvents (c : Code) (tag : Nat) (fields : List Bool) :
    ∀ (es : List Event) (s : Frame) (k : Frame → HaleNative.Spine.Plan × Nat),
      (∀ u : Frame, planNoReject (k u).1 = true → u.allocated ≤ (k u).2) →
      planNoReject (onEvents c tag fields s es k).1 = true →
      s.allocated ≤ (onEvents c tag fields s es k).2
  | [], s, _k, hk, hok => hk s hok
  | ev :: es, s, k, hk, hok =>
    allocated_le_onEvent c tag fields s ev
      (fun u => onEvents c tag fields u es k)
      (fun u hu => allocated_le_onEvents c tag fields es u k hk hu)
      hok

theorem allocated_le_walkArms (s : Frame)
    (k : Nat → State → HaleNative.Spine.Plan × Nat)
    (hk : ∀ pc' st'', planNoReject (k pc' st'').1 = true → s.allocated ≤ (k pc' st'').2)
    (fallback : Nat) :
    ∀ (arms : List (Test × Nat)) (st' : State),
      planNoReject (walkArms s k fallback arms st').1 = true →
      s.allocated ≤ (walkArms s k fallback arms st').2
  | [], st', hok => hk fallback st' hok
  | (t, target) :: rest, st', hok => by
    dsimp only [walkArms] at hok ⊢
    cases hnm : t.hasMarker with
    | true => simp [hnm, planNoReject] at hok
    | false =>
      simp only [hnm, Bool.false_eq_true, ite_false] at hok ⊢
      cases htest : test s t with
      | none => try rw [htest] at hok; simp [planNoReject] at hok
      | some tt =>
        try rw [htest] at hok; try rw [htest]
        try dsimp only at hok ⊢
        cases hfx : (fixed tt.a && fixed tt.b) with
        | true =>
          simp only [hfx, ite_true] at hok ⊢
          cases hh : tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment []) with
          | true =>
            simp only [hh, ite_true] at hok ⊢
            exact hk target { st' with facts := (t, true) :: st'.facts } hok
          | false =>
            simp only [hh, Bool.false_eq_true, ite_false] at hok ⊢
            exact allocated_le_walkArms s k hk fallback rest
              { st' with facts := (t, false) :: st'.facts } hok
        | false =>
          simp only [hfx, Bool.false_eq_true, ite_false] at hok ⊢
          simp only [planNoReject, Bool.and_eq_true] at hok
          exact Nat.le_trans
            (hk target { st' with facts := (t, true) :: st'.facts } hok.1)
            (Nat.le_max_left _ _)

theorem allocated_le_walkWindow (arm : Bool) (c : Code) (tag : Nat)
    (fields : List Bool) (base size bytes : Nat)
    (tables : List (Nat × Nat × Nat)) (quiet : List Int) :
    ∀ (fuel pc : Nat) (st : State) (s : Frame),
      planNoReject (walkWindow arm c tag fields base size bytes tables quiet fuel pc st s).1 = true →
      s.allocated ≤ (walkWindow arm c tag fields base size bytes tables quiet fuel pc st s).2
  | 0, _, _, _, hok => by simp [walkWindow, planNoReject] at hok
  | fuel + 1, pc, st, s, hok => by
    dsimp only [walkWindow] at hok ⊢
    cases hsite : (s.sites.length != st.site) with
    | true => simp [hsite, planNoReject] at hok
    | false =>
      simp only [hsite, Bool.false_eq_true, ite_false] at hok ⊢
      cases hstep : stepEntryWindow arm base size bytes tables quiet pc st with
      | none => try rw [hstep] at hok; simp [planNoReject] at hok
      | some stp =>
        try rw [hstep] at hok; try rw [hstep]
        cases stp with
        | go pc' st' =>
          try dsimp only at hok ⊢
          cases hs2 : (st'.site != s.sites.length) with
          | true => simp [hs2, planNoReject] at hok
          | false =>
            simp only [hs2, Bool.false_eq_true, ite_false] at hok ⊢
            exact allocated_le_walkWindow arm c tag fields base size bytes tables quiet
              fuel pc' st' s hok
        | events es pc' st' =>
          try dsimp only at hok ⊢
          cases hs2 : (es.any Event.hasMarker || st'.site != s.sites.length + es.length) with
          | true => simp [hs2, planNoReject] at hok
          | false =>
            simp only [hs2, Bool.false_eq_true, ite_false] at hok ⊢
            exact allocated_le_onEvents c tag fields es s
              (fun u => walkWindow arm c tag fields base size bytes tables quiet fuel pc' st' u)
              (fun u hu =>
                allocated_le_walkWindow arm c tag fields base size bytes tables quiet
                  fuel pc' st' u hu)
              hok
        | fork t yes no st' =>
          try dsimp only at hok ⊢
          cases hs2 : (t.hasMarker || st'.site != s.sites.length) with
          | true => simp [hs2, planNoReject] at hok
          | false =>
            simp only [hs2, Bool.false_eq_true, ite_false] at hok ⊢
            cases htest : test s t with
            | none => try rw [htest] at hok; simp [planNoReject] at hok
            | some tt =>
              try rw [htest] at hok; try rw [htest]
              try dsimp only at hok ⊢
              cases hfx : (fixed tt.a && fixed tt.b) with
              | true =>
                simp only [hfx, ite_true] at hok ⊢
                cases hh : tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment []) with
                | true =>
                  simp only [hh, ite_true] at hok ⊢
                  exact allocated_le_walkWindow arm c tag fields base size bytes tables quiet
                    fuel yes { st' with facts := (t, true) :: st'.facts } s hok
                | false =>
                  simp only [hh, Bool.false_eq_true, ite_false] at hok ⊢
                  exact allocated_le_walkWindow arm c tag fields base size bytes tables quiet
                    fuel no { st' with facts := (t, false) :: st'.facts } s hok
              | false =>
                simp only [hfx, Bool.false_eq_true, ite_false] at hok ⊢
                simp only [planNoReject, Bool.and_eq_true] at hok
                exact Nat.le_trans
                  (allocated_le_walkWindow arm c tag fields base size bytes tables quiet
                    fuel yes { st' with facts := (t, true) :: st'.facts } s hok.1)
                  (Nat.le_max_left _ _)
        | table arms fallback st' =>
          try dsimp only at hok ⊢
          cases hs2 : (st'.site != s.sites.length) with
          | true => simp [hs2, planNoReject] at hok
          | false =>
            simp only [hs2, Bool.false_eq_true, ite_false] at hok ⊢
            exact allocated_le_walkArms s
              (fun pc' st'' =>
                walkWindow arm c tag fields base size bytes tables quiet fuel pc' st'' s)
              (fun pc' st'' hu =>
                allocated_le_walkWindow arm c tag fields base size bytes tables quiet
                  fuel pc' st'' s hu)
              fallback arms st' hok
        | done tr =>
          try dsimp only at hok ⊢
          cases hs2 : tr.hasMarker with
          | true => simp [hs2, planNoReject] at hok
          | false =>
            simp only [hs2, Bool.false_eq_true, ite_false] at hok ⊢
            exact allocated_le_followTree c tag fields tr s hok

end ExecRead

/-! ### Memory preservation outside active bump and scratch spans -/

/-- Bytes outside `[lo, hi)` and outside every scratch subregion span are
    unchanged between `m₀` and `m₁`. -/
def PreservedOutside {capacity : Nat} (L : ProducerLayout capacity)
    (m₀ m₁ : HaleMemory.Bytes) (lo hi : Nat) : Prop :=
  ∀ q, ¬ (HaleMemory.Span.mk lo (hi - lo)).contains q →
    (∀ d, ¬ (L.scratchSpan d).contains q) → m₁ q = m₀ q

theorem PreservedOutside.refl {capacity : Nat} {L : ProducerLayout capacity}
    (m : HaleMemory.Bytes) (lo hi : Nat) :
    PreservedOutside L m m lo hi :=
  fun _ _ _ => rfl

theorem PreservedOutside.trans_sub {capacity : Nat} {L : ProducerLayout capacity}
    {m₀ m₁ m₂ : HaleMemory.Bytes} {lo₁ hi₁ lo₂ hi₂ lo hi : Nat}
    (h₀₁ : PreservedOutside L m₀ m₁ lo₁ hi₁)
    (h₁₂ : PreservedOutside L m₁ m₂ lo₂ hi₂)
    (hb : lo ≤ lo₁ ∧ hi₁ ≤ hi ∧ lo ≤ lo₂ ∧ hi₂ ≤ hi) :
    PreservedOutside L m₀ m₂ lo hi := by
  intro q hnot hscr
  have hn1 : ¬ (HaleMemory.Span.mk lo₁ (hi₁ - lo₁)).contains q := by
    simp only [HaleMemory.Span.contains, HaleMemory.Span.stop] at hnot ⊢; omega
  have hn2 : ¬ (HaleMemory.Span.mk lo₂ (hi₂ - lo₂)).contains q := by
    simp only [HaleMemory.Span.contains, HaleMemory.Span.stop] at hnot ⊢; omega
  exact (h₁₂ q hn2 hscr).trans (h₀₁ q hn1 hscr)

theorem PreservedOutside.store {capacity : Nat} {L : ProducerLayout capacity}
    {m₀ m : HaleMemory.Bytes} {lo hi p k : Nat} (w : HaleMemory.Bytes)
    (hins : (HaleMemory.Span.mk p k).inside ⟨lo, hi - lo⟩)
    (hp : PreservedOutside L m₀ m lo hi) :
    PreservedOutside L m₀ (HaleMemory.replace m ⟨p, k⟩ w) lo hi := by
  intro q hnot hscr
  have hnot_pk : ¬ (HaleMemory.Span.mk p k).contains q := by
    simp only [HaleMemory.Span.inside, HaleMemory.Span.contains, HaleMemory.Span.stop]
      at hins hnot ⊢
    omega
  exact (HaleMemory.outside hnot_pk m w).trans (hp q hnot hscr)

theorem PreservedOutside.release {capacity : Nat} {L : ProducerLayout capacity}
    {m₀ m m' : HaleMemory.Bytes} {lo hi subId : Nat}
    (hsame : ∀ q, ¬ (L.scratchSpan subId).contains q → m' q = m q)
    (hp : PreservedOutside L m₀ m lo hi) :
    PreservedOutside L m₀ m' lo hi :=
  fun q hnot hscr => (hsame q (hscr subId)).trans (hp q hnot hscr)

theorem PreservedOutside.eq_on_disjoint {capacity : Nat} {L : ProducerLayout capacity}
    {m₀ m₁ : HaleMemory.Bytes} {lo hi : Nat} {span : HaleMemory.Span}
    (hp : PreservedOutside L m₀ m₁ lo hi)
    (hdisj : span.disjoint ⟨lo, hi - lo⟩)
    (hscr : ∀ d, span.disjoint (L.scratchSpan d)) :
    ∀ q, span.contains q → m₁ q = m₀ q := by
  intro q hq
  have hnot : ¬ (HaleMemory.Span.mk lo (hi - lo)).contains q := by
    simp only [HaleMemory.Span.disjoint, HaleMemory.Span.contains, HaleMemory.Span.stop]
      at hdisj hq ⊢
    omega
  have hns : ∀ d, ¬ (L.scratchSpan d).contains q := by
    intro d
    have hd := hscr d
    simp only [HaleMemory.Span.disjoint, HaleMemory.Span.contains, HaleMemory.Span.stop]
      at hd hq ⊢
    omega
  exact hp q hnot hns

/-! ### `Runs e .copy` identity under `checkCopy` -/

private theorem copySlots_zipIdx_eval (pre : List W) :
    ∀ (fs : List (Option W)),
      (((fs.map Option.isNone).zipIdx pre.length).map fun (child, i) =>
        if child then none else some (Term.arg i)).map
          (Option.map (Term.eval 128 (fun _ => 8)
            (HaleNative.Spine.environment (pre ++ fs.map (fun x => x.getD 0))))) = fs
  | [] => rfl
  | opt :: tl => by
    have hget : (pre ++ (opt.getD 0 :: tl.map (fun x => x.getD 0)))[pre.length]? =
        some (opt.getD 0) := by
      rw [List.getElem?_append_right (Nat.le_refl _), Nat.sub_self]; rfl
    have ih := copySlots_zipIdx_eval (pre ++ [opt.getD 0]) tl
    have hlen : (pre ++ [opt.getD 0]).length = pre.length + 1 := by simp
    have happ : (pre ++ [opt.getD 0]) ++ tl.map (fun x => x.getD 0) =
        pre ++ (opt.getD 0 :: tl.map (fun x => x.getD 0)) := by simp
    rw [hlen, happ] at ih
    cases opt with
    | none =>
      simpa [List.zipIdx_cons, Option.isNone] using ih
    | some wv =>
      simpa [List.zipIdx_cons, Option.isNone, Term.eval, HaleNative.Spine.environment, hget]
        using ih

theorem checkCopy_tag_props {e : HaleNative.Spine.Entry} {copyCap tag : Nat}
    {fs : List Bool}
    (hchk : checkCopy e copyCap = true)
    (htag : e.output[tag]? = some fs) :
    e.worker ≠ e.copier ∧
    (e.roles.lookup (e.worker : Int)).isNone = true ∧
    (e.roles.lookup (e.copier : Int)).isNone = true ∧
    ∃ alloc,
      ExecRead.readExecPlan e .copy tag [] = some (.done tag (ExecRead.copySlots fs), alloc) ∧
      alloc ≤ copyCap ∧
      HaleNative.Spine.plan e .copy tag = .done tag (ExecRead.copySlots fs) := by
  unfold checkCopy at hchk
  simp only [Bool.and_eq_true, bne_iff_ne, beq_iff_eq, List.all_eq_true, List.mem_range] at hchk
  rcases hchk with ⟨⟨⟨⟨⟨_, _⟩, hwne⟩, hrw⟩, hrc⟩, hall⟩
  have hlt : tag < e.output.length :=
    Nat.lt_of_not_le fun hge => by
      rw [List.getElem?_eq_none hge] at htag
      cases htag
  have hrow := hall tag hlt
  rcases hrow with ⟨⟨hne_rej, halloc⟩, hplan_eq⟩
  unfold ExecRead.readCopy at hne_rej halloc hplan_eq
  rw [htag] at hne_rej halloc hplan_eq
  cases hrp : ExecRead.readExecPlan e .copy tag [] with
  | none => try rw [hrp] at hne_rej; simp at hne_rej
  | some pair =>
    try rw [hrp] at hne_rej; try rw [hrp] at halloc; try rw [hrp] at hplan_eq
    rcases pair with ⟨p, alloc⟩
    cases p <;> try (simp at hne_rej; done)
    rename_i j ts
    try dsimp only at hne_rej halloc hplan_eq
    split at hne_rej
    · rename_i hmatch
      simp only [hmatch, ite_true, decide_eq_true_eq] at halloc hplan_eq
      simp only [Bool.and_eq_true, beq_iff_eq] at hmatch
      rcases hmatch with ⟨rfl, rfl⟩
      exact ⟨hwne, hrw, hrc, alloc, rfl, halloc, hplan_eq⟩
    · simp at hne_rej

private theorem copy_runs_eq_aux {e : HaleNative.Spine.Entry} {copyCap : Nat}
    {m : HaleNative.Spine.Mode} {rawImg v : HaleNative.Spine.Image}
    (hr : HaleNative.Spine.Runs e m rawImg v) :
    m = .copy → checkCopy e copyCap = true → v = rawImg := by
  induction hr with
  | @leaf m r s v hfits heval _ _ hcopy _ =>
    intro rfl hchk
    obtain ⟨_, _, _, _, _, _, hplan⟩ := checkCopy_tag_props hchk hfits
    rw [hplan] at heval
    dsimp only [HaleNative.Spine.Plan.eval, HaleNative.Spine.Row.words, ExecRead.copySlots] at heval
    have hev := copySlots_zipIdx_eval [] r.fields
    simp only [List.length_nil, List.nil_append] at hev
    change some ⟨r.tag, _⟩ = some s at heval
    rw [hev] at heval
    have hsr : (⟨r.tag, r.fields⟩ : HaleNative.Spine.Row) = s := Option.some.inj heval
    rw [← hcopy rfl, ← hsr]
  | @next m r s x y v hfits heval _ _ _ hcopy _ ih =>
    intro rfl hchk
    obtain ⟨_, _, _, _, _, _, hplan⟩ := checkCopy_tag_props hchk hfits
    rw [hplan] at heval
    dsimp only [HaleNative.Spine.Plan.eval, HaleNative.Spine.Row.words, ExecRead.copySlots] at heval
    have hev := copySlots_zipIdx_eval [] r.fields
    simp only [List.length_nil, List.nil_append] at hev
    change some ⟨r.tag, _⟩ = some s at heval
    rw [hev] at heval
    have hsr : (⟨r.tag, r.fields⟩ : HaleNative.Spine.Row) = s := Option.some.inj heval
    rw [← hcopy rfl, ← hsr, ih rfl hchk]
  | expand => intro hm; cases hm
  | suffix => intro hm; cases hm

theorem copy_runs_eq {e : HaleNative.Spine.Entry} {copyCap : Nat}
    (hchk : checkCopy e copyCap = true)
    {rawImg v : HaleNative.Spine.Image}
    (hr : HaleNative.Spine.Runs e .copy rawImg v) :
    v = rawImg :=
  copy_runs_eq_aux hr rfl hchk

theorem processes_out_runs_copy {e : HaleNative.Spine.Entry} {copyCap : Nat}
    (hchk : checkCopy e copyCap = true)
    {args : List W} {inImg outImg : HaleNative.Spine.Image}
    (hp : HaleNative.Spine.Processes e args inImg outImg) :
    HaleNative.Spine.Runs e .copy outImg outImg := by
  cases hp with
  | stop _ _ _ hc => rwa [← copy_runs_eq hchk hc] at hc
  | skip _ _ _ _ hc => rwa [← copy_runs_eq hchk hc] at hc
  | emit _ _ _ _ _ hc => rwa [← copy_runs_eq hchk hc] at hc

/-! ### Bit-mask, parameter-register, and single-child helpers -/

private theorem entry_params_nodup (e : HaleNative.Spine.Entry) : e.params.Nodup := by
  unfold HaleNative.Spine.Entry.params
  split <;> decide

theorem entry_params_len (e : HaleNative.Spine.Entry) : e.params.length = 8 := by
  unfold HaleNative.Spine.Entry.params
  split <;> rfl

private theorem list_lookup_mem {α β : Type} [BEq α] [LawfulBEq α] :
    ∀ {xs : List (α × β)} {k : α} {v : β},
      xs.lookup k = some v → (k, v) ∈ xs
  | [], _, _, h => by simp [List.lookup] at h
  | (a, b) :: tl, k, v, h => by
    dsimp only [List.lookup] at h
    cases hka : (k == a) with
    | true =>
      rw [hka] at h
      obtain rfl := Option.some.inj h
      have heq : k = a := eq_of_beq hka
      subst heq
      exact List.Mem.head _
    | false =>
      rw [hka] at h
      exact List.Mem.tail _ (list_lookup_mem h)

private theorem list_lookup_none_not_mem {α β : Type} [BEq α] [LawfulBEq α] :
    ∀ {xs : List (α × β)} {k : α} {v : β},
      xs.lookup k = none → (k, v) ∉ xs
  | [], _, _, _ => by simp
  | (a, b) :: tl, k, v, h => by
    dsimp only [List.lookup] at h
    cases hka : (k == a) with
    | true => rw [hka] at h; cases h
    | false =>
      rw [hka] at h
      intro hmem
      cases hmem with
      | head => simp at hka
      | tail _ htl => exact list_lookup_none_not_mem h htl

private theorem zip_lookup_of_nodup {α β : Type} [DecidableEq α] :
    ∀ {ks : List α} {vs : List β} {r : α} {c : β},
      ks.Nodup → vs.length ≤ ks.length →
      (ks.zip vs).lookup r = some c →
      ∃ idx : Nat, ∃ (hk : idx < (ks.take vs.length).length) (hv : idx < vs.length),
        (ks.take vs.length)[idx] = r ∧ vs[idx] = c
  | [], [], _, _, _, _, h => by simp [List.lookup] at h
  | [], _ :: _, _, _, _, hlen, _ => by simp at hlen
  | _ :: _, [], _, _, _, _, h => by simp [List.lookup] at h
  | k :: ks, v :: vs, r, c, hnd, hlen, hlk => by
    have ⟨hk_not_mem, hnd_tl⟩ := List.nodup_cons.mp hnd
    have hlen_tl : vs.length ≤ ks.length := by simp at hlen; omega
    dsimp only [List.zip_cons_cons, List.lookup] at hlk
    cases hrk : (r == k) with
    | true =>
      rw [hrk] at hlk
      obtain rfl := Option.some.inj hlk
      have heq : r = k := eq_of_beq hrk
      subst heq
      exact ⟨0, by simp, by simp, rfl, rfl⟩
    | false =>
      rw [hrk] at hlk
      obtain ⟨idx, hk, hv, h1, h2⟩ := zip_lookup_of_nodup hnd_tl hlen_tl hlk
      exact ⟨idx + 1, by simpa using Nat.succ_lt_succ hk,
        by simpa using Nat.succ_lt_succ hv, by simpa using h1, by simpa using h2⟩

private theorem take_take_self {α : Type} (xs : List α) (n : Nat) :
    xs.take (xs.take n).length = xs.take n := by
  simp [List.length_take, Nat.min_le_right]

private theorem not_mem_true_of_count_zero :
    ∀ {fs : List Bool}, fs.count true = 0 → ∀ (i : Nat), fs[i]? ≠ some true
  | [], _, _ => by simp
  | false :: _, _, 0 => by simp
  | false :: _, hc, i + 1 =>
    not_mem_true_of_count_zero (by simpa [List.count_cons] using hc) i
  | true :: _, hc, _ => by simp [List.count_cons] at hc

private theorem atMostOneTrue_eq :
    ∀ {fs : List Bool} {i j : Nat},
      fs.count true ≤ 1 → fs[i]? = some true → fs[j]? = some true → i = j
  | [], _, _, _, hi, _ => by simp at hi
  | false :: _, 0, _, _, hi, _ => by simp at hi
  | false :: _, _ + 1, 0, _, _, hj => by simp at hj
  | false :: _, i + 1, j + 1, hc, hi, hj =>
    congrArg (· + 1) (atMostOneTrue_eq (by simpa [List.count_cons] using hc) hi hj)
  | true :: _, 0, 0, _, _, _ => rfl
  | true :: tl, 0, j + 1, hc, _, hj => by
    have h0 : tl.count true = 0 := by simp [List.count_cons] at hc; omega
    exact absurd hj (not_mem_true_of_count_zero h0 j)
  | true :: tl, i + 1, 0, hc, hi, _ => by
    have h0 : tl.count true = 0 := by simp [List.count_cons] at hc; omega
    exact absurd hi (not_mem_true_of_count_zero h0 i)
  | true :: tl, i + 1, _ + 1, hc, hi, _ => by
    have h0 : tl.count true = 0 := by simp [List.count_cons] at hc; omega
    exact absurd hi (not_mem_true_of_count_zero h0 i)

private def firstNoneIdx : List (Option W) → Option Nat
  | [] => none
  | none :: _ => some 0
  | some _ :: tl => (firstNoneIdx tl).map (· + 1)

private theorem firstNoneIdx_some :
    ∀ {fs : List (Option W)} {j : Nat},
      firstNoneIdx fs = some j → fs[j]? = some none
  | [], _, h => by simp [firstNoneIdx] at h
  | none :: _, _, h => by
    simp only [firstNoneIdx, Option.some.injEq] at h
    subst h; rfl
  | some _ :: tl, j, h => by
    dsimp only [firstNoneIdx] at h
    cases hfn : firstNoneIdx tl with
    | none => try rw [hfn] at h; cases h
    | some k =>
      try rw [hfn] at h
      simp only [Option.map_some, Option.some.injEq] at h
      subst h
      simpa using firstNoneIdx_some hfn

private theorem firstNoneIdx_none :
    ∀ {fs : List (Option W)},
      firstNoneIdx fs = none → ∀ (j : Nat), fs[j]? ≠ some none
  | [], _, _ => by simp
  | none :: _, h, _ => by simp [firstNoneIdx] at h
  | some _ :: _, _, 0 => by simp
  | some _ :: tl, h, j + 1 => by
    dsimp only [firstNoneIdx] at h
    cases hfn : firstNoneIdx tl with
    | none => exact firstNoneIdx_none hfn j
    | some _ => try rw [hfn] at h; cases h

private theorem unpack_single_child {P : Nat → Nat → Prop} {fs : List (Option W)}
    (hone : (fs.map Option.isNone).count true ≤ 1)
    (hall : ∀ j, fs[j]? = some none → ∃ cp, P j cp) :
    ∃ cp, ∀ j, fs[j]? = some none → P j cp := by
  cases hfn : firstNoneIdx fs with
  | none =>
    exact ⟨0, fun j hj => absurd hj (firstNoneIdx_none hfn j)⟩
  | some j₀ =>
    have hj₀ := firstNoneIdx_some hfn
    obtain ⟨cp, hp₀⟩ := hall j₀ hj₀
    refine ⟨cp, fun j hj => ?_⟩
    have h1 : (fs.map Option.isNone)[j]? = some true := by simp [hj, Option.isNone]
    have h2 : (fs.map Option.isNone)[j₀]? = some true := by simp [hj₀, Option.isNone]
    have heq := atMostOneTrue_eq hone h1 h2
    rwa [heq]

private theorem shl_ushr_56 (wv : W) :
    (wv <<< 56) >>> 56 = wv &&& BitVec.ofNat 64 255 := by
  rw [show BitVec.ofNat 64 255 = BitVec.allOnes 64 >>> 56 by decide]
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  simp only [BitVec.getLsbD_ushiftRight, BitVec.getLsbD_shiftLeft,
    BitVec.getLsbD_and, BitVec.getLsbD_allOnes]
  by_cases h : i < 8
  · have h1 : 56 + i < 64 := by omega
    have h2 : ¬ (56 + i < 56) := by omega
    have h3 : 56 + i - 56 = i := by omega
    simp [hi, h1, h2, h3]
  · have h1 : ¬ (56 + i < 64) := by omega
    simp [h1]

private theorem shl_ushr_48 (wv : W) :
    (wv <<< 48) >>> 48 = wv &&& BitVec.ofNat 64 65535 := by
  rw [show BitVec.ofNat 64 65535 = BitVec.allOnes 64 >>> 48 by decide]
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  simp only [BitVec.getLsbD_ushiftRight, BitVec.getLsbD_shiftLeft,
    BitVec.getLsbD_and, BitVec.getLsbD_allOnes]
  by_cases h : i < 16
  · have h1 : 48 + i < 64 := by omega
    have h2 : ¬ (48 + i < 48) := by omega
    have h3 : 48 + i - 48 = i := by omega
    simp [hi, h1, h2, h3]
  · have h1 : ¬ (48 + i < 64) := by omega
    simp [h1]

private theorem shl_ushr_32 (wv : W) :
    (wv <<< 32) >>> 32 = wv &&& BitVec.ofNat 64 4294967295 := by
  rw [show BitVec.ofNat 64 4294967295 = BitVec.allOnes 64 >>> 32 by decide]
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  simp only [BitVec.getLsbD_ushiftRight, BitVec.getLsbD_shiftLeft,
    BitVec.getLsbD_and, BitVec.getLsbD_allOnes]
  by_cases h : i < 32
  · have h1 : 32 + i < 64 := by omega
    have h2 : ¬ (32 + i < 32) := by omega
    have h3 : 32 + i - 32 = i := by omega
    simp [hi, h1, h2, h3]
  · have h1 : ¬ (32 + i < 64) := by omega
    simp [h1]

private theorem ofNat_mod_256_eq_band (wv : W) :
    BitVec.ofNat 64 (wv.toNat % 256) = wv &&& BitVec.ofNat 64 255 := by
  rw [← shl_ushr_56]
  apply BitVec.eq_of_toNat_eq
  have := wv.isLt
  rw [BitVec.toNat_ofNat, BitVec.toNat_ushiftRight, BitVec.toNat_shiftLeft,
    Nat.shiftRight_eq_div_pow, Nat.shiftLeft_eq]
  omega

private theorem ofNat_mod_65536_eq_band (wv : W) :
    BitVec.ofNat 64 (wv.toNat % 65536) = wv &&& BitVec.ofNat 64 65535 := by
  rw [← shl_ushr_48]
  apply BitVec.eq_of_toNat_eq
  have := wv.isLt
  rw [BitVec.toNat_ofNat, BitVec.toNat_ushiftRight, BitVec.toNat_shiftLeft,
    Nat.shiftRight_eq_div_pow, Nat.shiftLeft_eq]
  omega

private theorem ofNat_mod_4294967296_eq_band (wv : W) :
    BitVec.ofNat 64 (wv.toNat % 4294967296) = wv &&& BitVec.ofNat 64 4294967295 := by
  rw [← shl_ushr_32]
  apply BitVec.eq_of_toNat_eq
  have := wv.isLt
  rw [BitVec.toNat_ofNat, BitVec.toNat_ushiftRight, BitVec.toNat_shiftLeft,
    Nat.shiftRight_eq_div_pow, Nat.shiftLeft_eq]
  omega

private theorem mask_eight (x : W) : x &&& mask 8 = x := by
  have hm : mask 8 = BitVec.allOnes 64 := by decide
  rw [hm]
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  simp only [BitVec.getLsbD_and, BitVec.getLsbD_allOnes, hi, decide_true, Bool.and_true]

private theorem readLE_lt_pow (m : HaleMemory.Bytes) :
    ∀ (k p : Nat), HaleMemory.readLE m p k < 256^k
  | 0, _ => by simp [HaleMemory.readLE]
  | k + 1, p => by
    simp only [HaleMemory.readLE, Nat.pow_succ']
    have hb := (m p).isLt
    have ht := readLE_lt_pow m k (p + 1)
    omega

private theorem load_and_mask_eq (m : HaleMemory.Bytes) (addr : W) {k : Nat}
    (hk : k = 1 ∨ k = 2 ∨ k = 4 ∨ k = 8) :
    ((HaleTrace.Output.heap m).load addr k) &&& mask k =
      (HaleTrace.Output.heap m).load addr k := by
  unfold HaleTrace.Output.Heap.load
  let v := HaleMemory.readLE (fun i => (HaleTrace.Output.heap m) (addr + BitVec.ofNat 64 i)) 0 k
  change BitVec.ofNat 64 v &&& mask k = BitVec.ofNat 64 v
  rcases hk with rfl | rfl | rfl | rfl
  · have hlt : v < 256 := by simpa [v] using readLE_lt_pow _ 1 0
    have hv : (BitVec.ofNat 64 v).toNat % 256 = v := by rw [BitVec.toNat_ofNat]; omega
    have hm : mask 1 = BitVec.ofNat 64 255 := by decide
    rw [hm, ← ofNat_mod_256_eq_band, hv]
  · have hlt : v < 65536 := by simpa [v] using readLE_lt_pow _ 2 0
    have hv : (BitVec.ofNat 64 v).toNat % 65536 = v := by rw [BitVec.toNat_ofNat]; omega
    have hm : mask 2 = BitVec.ofNat 64 65535 := by decide
    rw [hm, ← ofNat_mod_65536_eq_band, hv]
  · have hlt : v < 4294967296 := by simpa [v] using readLE_lt_pow _ 4 0
    have hv : (BitVec.ofNat 64 v).toNat % 4294967296 = v := by rw [BitVec.toNat_ofNat]; omega
    have hm : mask 4 = BitVec.ofNat 64 4294967295 := by decide
    rw [hm, ← ofNat_mod_4294967296_eq_band, hv]
  · exact mask_eight _

private theorem covers_in_or_caller {capacity : Nat} {L : ProducerLayout capacity}
    (hL : L.Valid) {srcSpan : HaleMemory.Span}
    (hsrc : srcSpan.inside L.inSpan ∨ srcSpan.inside L.callerSpan)
    {d k : Nat} (hins : (HaleMemory.Span.mk d k).inside srcSpan) :
    d + k ≤ 2^64 ∧
    HaleTrace.Output.Covers (HaleTrace.Output.UnionSpan L.inSpan L.callerSpan)
      (BitVec.ofNat 64 d) k := by
  have h1 := hL.inStop
  have h2 := hL.callerStop
  rcases hsrc with hsub | hsub
  · have hfit : d + k ≤ 2^64 := by
      simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hins hsub h1
      omega
    refine ⟨hfit, fun i hi => ?_⟩
    have hd : (BitVec.ofNat 64 d).toNat = d := Nat.mod_eq_of_lt (by omega)
    have hi' : (BitVec.ofNat 64 i).toNat = i := Nat.mod_eq_of_lt (by omega)
    have hsum : (BitVec.ofNat 64 d + BitVec.ofNat 64 i).toNat = d + i := by
      rw [BitVec.toNat_add, hd, hi', Nat.mod_eq_of_lt (by omega)]
    left; rw [hsum]
    simp only [HaleMemory.Span.inside, HaleMemory.Span.contains, HaleMemory.Span.stop]
      at hins hsub ⊢
    omega
  · have hfit : d + k ≤ 2^64 := by
      simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hins hsub h2
      omega
    refine ⟨hfit, fun i hi => ?_⟩
    have hd : (BitVec.ofNat 64 d).toNat = d := Nat.mod_eq_of_lt (by omega)
    have hi' : (BitVec.ofNat 64 i).toNat = i := Nat.mod_eq_of_lt (by omega)
    have hsum : (BitVec.ofNat 64 d + BitVec.ofNat 64 i).toNat = d + i := by
      rw [BitVec.toNat_add, hd, hi', Nat.mod_eq_of_lt (by omega)]
    right; rw [hsum]
    simp only [HaleMemory.Span.inside, HaleMemory.Span.contains, HaleMemory.Span.stop]
      at hins hsub ⊢
    omega

private theorem covers_caller_span {capacity : Nat} {L : ProducerLayout capacity}
    (hL : L.Valid) {p k : Nat}
    (hins : (HaleMemory.Span.mk p k).inside L.callerSpan) :
    (BitVec.ofNat 64 p).toNat + k ≤ 2^64 ∧
    HaleTrace.Output.Covers (HaleTrace.Output.SpanSet L.callerSpan) (BitVec.ofNat 64 p) k := by
  cases k with
  | zero =>
    have hlt := (BitVec.ofNat 64 p).isLt
    exact ⟨by omega, fun _ hi => by omega⟩
  | succ k' =>
    have hc := hL.callerStop
    have hfit : p + (k' + 1) ≤ 2^64 := by
      simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hins hc
      omega
    have hp : (BitVec.ofNat 64 p).toNat = p := Nat.mod_eq_of_lt (by omega)
    refine ⟨by omega, fun i hi => ?_⟩
    have hi' : (BitVec.ofNat 64 i).toNat = i := Nat.mod_eq_of_lt (by omega)
    have hsum : (BitVec.ofNat 64 p + BitVec.ofNat 64 i).toNat = p + i := by
      rw [BitVec.toNat_add, hp, hi', Nat.mod_eq_of_lt (by omega)]
    unfold HaleTrace.Output.SpanSet
    rw [hsum]
    simp only [HaleMemory.Span.inside, HaleMemory.Span.contains, HaleMemory.Span.stop]
      at hins ⊢
    omega

inductive Forall2 {α β : Type} (R : α → β → Prop) : List α → List β → Prop where
  | nil : Forall2 R [] []
  | cons {a b as bs} : R a b → Forall2 R as bs → Forall2 R (a :: as) (b :: bs)

theorem Forall2.imp {α β : Type} {P Q : α → β → Prop}
    (h : ∀ a b, P a b → Q a b) :
    ∀ {as bs}, Forall2 P as bs → Forall2 Q as bs
  | _, _, .nil => .nil
  | _, _, .cons hr hrs => .cons (h _ _ hr) (hrs.imp h)

private theorem forall2_nil_inv {α β : Type} {R : α → β → Prop} {bs : List β}
    (h : Forall2 R [] bs) : bs = [] := by
  generalize hbs : bs = l at h
  cases h
  rfl

private theorem forall2_cons_inv {α β : Type} {R : α → β → Prop}
    {a : α} {as : List α} {bs : List β}
    (h : Forall2 R (a :: as) bs) :
    ∃ b bs', bs = b :: bs' ∧ R a b ∧ Forall2 R as bs' := by
  generalize hbs : bs = l at h
  cases h with
  | cons hr hrs => exact ⟨_, _, rfl, hr, hrs⟩

/-! ### Unified symbolic-to-operational frame invariant (`walkWindow_sound`) -/

namespace ExecRead

structure FrameCtx (capacity : Nat) where
  L : ProducerLayout capacity
  e : HaleNative.Spine.Entry
  mode : HaleNative.Spine.Mode
  entryScopes : List (Nat × W)
  m₀ : HaleMemory.Bytes
  srcSpan : HaleMemory.Span
  cur₀ : Nat
  allocBound : Nat
  subSelfCap : Nat
  subCopyCap : Nat
  inRow : HaleNative.Spine.Row
  inChild : HaleNative.Spine.Image
  childOut : HaleNative.Spine.Image
  outImg : HaleNative.Spine.Image
  inPtr : Nat
  payloadPtr : Nat
  childPtr : Nat
  childFuel : Nat
  baseXs : List W
  currentAction : HaleNative.Spine.Action

def FrameCtx.code {capacity : Nat} (ctx : FrameCtx capacity) : Code :=
  match ctx.mode with
  | .worker => ⟨ctx.e.worker, some (ctx.e.copier : Int), ctx.e.roles, ctx.e.output⟩
  | .copy => ⟨ctx.e.copier, none, ctx.e.roles, ctx.e.output⟩

def FrameCtx.fields {capacity : Nat} (ctx : FrameCtx capacity) : List Bool :=
  ctx.inRow.fields.map Option.isNone

structure FrameCtx.Valid {capacity : Nat} (ctx : FrameCtx capacity) : Prop where
  layoutValid : ctx.L.Valid
  workerNeCopier : ctx.e.worker ≠ ctx.e.copier
  workerNotRole : (ctx.e.roles.lookup (ctx.e.worker : Int)).isNone = true
  copierNotRole : (ctx.e.roles.lookup (ctx.e.copier : Int)).isNone = true
  curStart : ctx.L.callerSpan.start ≤ ctx.cur₀
  curFit : ctx.cur₀ + ctx.allocBound + ctx.subSelfCap + ctx.subCopyCap ≤ ctx.L.callerSpan.stop
  srcLoc : ctx.srcSpan.inside ctx.L.inSpan ∨
    (ctx.srcSpan.inside ctx.L.callerSpan ∧ ctx.srcSpan.stop ≤ ctx.cur₀)
  tagLt : ctx.inRow.tag < 2^32
  atMostOneChild : ctx.fields.count true ≤ 1
  wrapField : HaleTrace.Output.FieldAt ctx.m₀ ctx.srcSpan ctx.inPtr 8 ctx.payloadPtr
  tagField : HaleTrace.Output.FieldAt ctx.m₀ ctx.srcSpan ctx.payloadPtr 4 ctx.inRow.tag
  wordFields : ∀ j wv, ctx.inRow.fields[j]? = some (some wv) →
    HaleTrace.Output.FieldAt ctx.m₀ ctx.srcSpan (ctx.payloadPtr + 4 + 8 * j) 8 wv.toNat ∧
    ctx.baseXs[j]? = some wv
  refFields : ∀ j, ctx.inRow.fields[j]? = some none →
    HaleTrace.Output.FieldAt ctx.m₀ ctx.srcSpan (ctx.payloadPtr + 4 + 8 * j) 8 ctx.childPtr ∧
    HaleTrace.Output.StoredImage 8 ctx.m₀ ctx.srcSpan ctx.childFuel
      (toOutputImage ctx.inChild) ctx.childPtr
  copySpec : ctx.mode = .copy →
    ctx.currentAction = .stop ctx.inRow ∧
    ctx.subCopyCap = 0 ∧
    (ctx.inRow.fields.all Option.isSome = true → ctx.outImg = ctx.inRow.image (.word 0)) ∧
    (ctx.inRow.fields.contains none = true →
      ctx.childOut = ctx.inChild ∧ ctx.outImg = ctx.inRow.image ctx.inChild)
  runCopySelf : ctx.mode = .copy → ctx.inRow.fields.contains none = true →
    ∀ (ast : ArenaState) (m : HaleMemory.Bytes),
      ctx.cur₀ ≤ ast.cur →
      ast.cur + ctx.subSelfCap ≤ ctx.L.callerSpan.stop →
      PreservedOutside ctx.L ctx.m₀ m ctx.cur₀ ast.cur →
      ∀ eChild : Env,
        HaleTrace.Output.PlacedArgs (ctx.e.params.take 2)
          [BitVec.ofNat 64 ctx.childPtr, ctx.L.callerHandle] eChild.reg →
        ExecCopy ctx.L ctx.e ast.scopes eChild ast m
          (fun rv astMid mMid =>
            ast.cur ≤ astMid.cur ∧
            astMid.cur ≤ ast.cur + ctx.subSelfCap ∧
            astMid.scopes = ast.scopes ∧
            HaleTrace.Output.StoredImage 8 mMid ⟨ast.cur, astMid.cur - ast.cur⟩
              (imageNodes ctx.childOut) (toOutputImage ctx.childOut) rv.toNat ∧
            PreservedOutside ctx.L m mMid ast.cur astMid.cur)
  runWorkerSelf : ctx.mode = .worker → ctx.inRow.fields.contains none = true →
    ∀ (more : List W) (optEmit : Option HaleNative.Spine.Row),
      ctx.currentAction = .resume more optEmit →
      2 + more.length ≤ ctx.e.params.length →
      ∀ (ast : ArenaState) (m : HaleMemory.Bytes),
        ctx.cur₀ ≤ ast.cur →
        ast.cur + ctx.subSelfCap ≤ ctx.L.callerSpan.stop →
        PreservedOutside ctx.L ctx.m₀ m ctx.cur₀ ast.cur →
        ∀ eChild : Env,
          HaleTrace.Output.PlacedArgs (ctx.e.params.take (2 + more.length))
            ([ctx.L.callerHandle, BitVec.ofNat 64 ctx.childPtr] ++ more) eChild.reg →
          ExecWorker ctx.L ctx.e ast.scopes eChild ast m
            (fun rv astMid mMid =>
              ast.cur ≤ astMid.cur ∧
              astMid.cur ≤ ast.cur + ctx.subSelfCap ∧
              astMid.scopes = ast.scopes ∧
              HaleTrace.Output.StoredImage 8 mMid ⟨ast.cur, astMid.cur - ast.cur⟩
                (imageNodes ctx.childOut) (toOutputImage ctx.childOut) rv.toNat ∧
              PreservedOutside ctx.L m mMid ast.cur astMid.cur)
  runWorkerCopy : ctx.mode = .worker →
    ∀ (rawImg : HaleNative.Spine.Image),
      ((∃ sOut, ctx.currentAction = .stop sOut ∧ sOut.fields.all Option.isSome = true ∧
          rawImg = sOut.image (.word 0)) ∨
       (∃ more, ctx.currentAction = .resume more none ∧ rawImg = ctx.childOut) ∨
       (∃ more sOut, ctx.currentAction = .resume more (some sOut) ∧
          sOut.fields.contains none = true ∧ rawImg = sOut.image ctx.childOut)) →
      ∀ (rawSpan : HaleMemory.Span) (rawPtr : Nat) (ast : ArenaState) (m : HaleMemory.Bytes),
        rawSpan.inside ctx.L.callerSpan →
        rawSpan.stop ≤ ast.cur →
        ctx.cur₀ ≤ ast.cur →
        ast.cur + ctx.subCopyCap ≤ ctx.L.callerSpan.stop →
        HaleTrace.Output.StoredImage 8 m rawSpan (imageNodes rawImg) (toOutputImage rawImg) rawPtr →
        ∀ eChild : Env,
          HaleTrace.Output.PlacedArgs (ctx.e.params.take 2)
            [BitVec.ofNat 64 rawPtr, ctx.L.callerHandle] eChild.reg →
          ExecCopy ctx.L ctx.e ast.scopes eChild ast m
            (fun rv astMid mMid =>
              ast.cur ≤ astMid.cur ∧
              astMid.cur ≤ ast.cur + ctx.subCopyCap ∧
              astMid.scopes = ast.scopes ∧
              ctx.outImg = rawImg ∧
              HaleTrace.Output.StoredImage 8 mMid ⟨ast.cur, astMid.cur - ast.cur⟩
                (imageNodes ctx.outImg) (toOutputImage ctx.outImg) rv.toNat ∧
              PreservedOutside ctx.L m mMid ast.cur astMid.cur)

theorem FrameCtx.src_preserved {capacity : Nat} {ctx : FrameCtx capacity}
    (hv : ctx.Valid) {m : HaleMemory.Bytes} {cur : Nat}
    (hcur : ctx.cur₀ ≤ cur) (hstop : cur ≤ ctx.L.callerSpan.stop)
    (hpres : PreservedOutside ctx.L ctx.m₀ m ctx.cur₀ cur) :
    ∀ q, ctx.srcSpan.contains q → m q = ctx.m₀ q := by
  have hcStart := hv.curStart
  apply hpres.eq_on_disjoint
  · rcases hv.srcLoc with hin | ⟨hcal, hbef⟩
    · have hd := hv.layoutValid.inDisjCaller
      simp only [HaleMemory.Span.disjoint, HaleMemory.Span.inside, HaleMemory.Span.stop]
        at hd hin hstop ⊢
      omega
    · simp only [HaleMemory.Span.disjoint, HaleMemory.Span.stop] at hbef ⊢
      omega
  · intro d
    rcases hv.srcLoc with hin | ⟨hcal, _⟩
    · have hd := (hv.layoutValid.scratchDisjIn d).symm
      simp only [HaleMemory.Span.disjoint, HaleMemory.Span.inside, HaleMemory.Span.stop]
        at hd hin ⊢
      omega
    · have hd := (hv.layoutValid.scratchDisjCaller d).symm
      simp only [HaleMemory.Span.disjoint, HaleMemory.Span.inside, HaleMemory.Span.stop]
        at hd hcal ⊢
      omega

structure FrameWit where
  xs : List W
  blkAddr : Nat → Nat
  localUsed : Nat
  subSelfUsed : Nat
  subCopyUsed : Nat
  resPtr : Nat
  resSpan : HaleMemory.Span
  cpPtr : Nat
  cpSpan : HaleMemory.Span
  localScopes : List (Nat × W)

def ValidBlock (s : Frame) (blkAddr : Nat → Nat) (cur₀ cur : Nat) (id sz : Nat) : Prop :=
  id < s.sites.length ∧
  s.sites[id]? = some (some (.block id sz)) ∧
  0 < sz ∧ sz < 2^32 ∧
  (HaleMemory.Span.mk (blkAddr id) sz).inside ⟨cur₀, cur - cur₀⟩

def CellMeaning {capacity : Nat} (ctx : FrameCtx capacity) (s : Frame) (wit : FrameWit)
    (cur : Nat) (v : W) : Cell → Prop
  | .arena => v = ctx.L.callerHandle
  | .scratch => True
  | .wrapper => v = BitVec.ofNat 64 ctx.inPtr
  | .payload => v = BitVec.ofNat 64 ctx.payloadPtr
  | .child => ctx.inRow.fields.contains none = true ∧ v = BitVec.ofNat 64 ctx.childPtr
  | .result => s.child = true ∧ v = BitVec.ofNat 64 wit.resPtr
  | .copied => s.result.isSome = true ∧ v = BitVec.ofNat 64 wit.cpPtr
  | .block id sz => ValidBlock s wit.blkAddr ctx.cur₀ cur id sz ∧ v = BitVec.ofNat 64 (wit.blkAddr id)
  | .scalar expr =>
    termBelowArg wit.xs.length expr = true ∧
    v = expr.eval 128 (fun _ => 8) (HaleNative.Spine.environment wit.xs)

def WriteHolds (s : Frame) (wit : FrameWit) (cur₀ cur : Nat) (m : HaleMemory.Bytes) :
    (Nat × Nat) × Cell → Prop
  | ((id, d), c) =>
    ∃ sz, ValidBlock s wit.blkAddr cur₀ cur id sz ∧
      match d, c with
      | 0, .scalar (.lit tg) =>
        4 ≤ sz ∧ tg < 2^32 ∧
        HaleTrace.Output.FieldAt m ⟨wit.blkAddr id, sz⟩ (wit.blkAddr id) 4 tg
      | 0, .block q qsz =>
        sz = 8 ∧ ValidBlock s wit.blkAddr cur₀ cur q qsz ∧
        HaleTrace.Output.FieldAt m ⟨wit.blkAddr id, 8⟩ (wit.blkAddr id) 8 (wit.blkAddr q)
      | d', .scalar expr =>
        d' ≠ 0 ∧ d' % 8 = 4 ∧ d' + 8 ≤ sz ∧
        termBelowArg wit.xs.length expr = true ∧
        HaleTrace.Output.FieldAt m ⟨wit.blkAddr id, sz⟩ (wit.blkAddr id + d') 8
          (expr.eval 128 (fun _ => 8) (HaleNative.Spine.environment wit.xs)).toNat
      | d', .block q qsz =>
        d' ≠ 0 ∧ d' % 8 = 4 ∧ d' + 8 ≤ sz ∧
        ValidBlock s wit.blkAddr cur₀ cur q qsz ∧
        HaleTrace.Output.FieldAt m ⟨wit.blkAddr id, sz⟩ (wit.blkAddr id + d') 8 (wit.blkAddr q)
      | d', .result =>
        d' ≠ 0 ∧ d' % 8 = 4 ∧ d' + 8 ≤ sz ∧
        s.child = true ∧
        HaleTrace.Output.FieldAt m ⟨wit.blkAddr id, sz⟩ (wit.blkAddr id + d') 8 wit.resPtr
      | _, _ => False

structure FrameInv {capacity : Nat} (ctx : FrameCtx capacity) (s : Frame) (wit : FrameWit)
    (env : Env) (site : Nat) (w : Nat → Nat) (ast : ArenaState) (m : HaleMemory.Bytes) : Prop where
  sitesLen : s.sites.length = site
  curLo : ctx.cur₀ ≤ ast.cur
  localBound : wit.localUsed ≤ s.allocated
  selfBound : wit.subSelfUsed ≤ (if s.child then ctx.subSelfCap else 0)
  copyBound : wit.subCopyUsed ≤ (if s.result.isSome then ctx.subCopyCap else 0)
  curHi : ast.cur ≤ ctx.cur₀ + wit.localUsed + wit.subSelfUsed + wit.subCopyUsed
  curStop : ast.cur ≤ ctx.L.callerSpan.stop
  memPres : PreservedOutside ctx.L ctx.m₀ m ctx.cur₀ ast.cur
  xsLen : ctx.mode = .worker → wit.xs.length = wordCount s + 1 + s.temporaries
  xsBase : ∀ j < ctx.baseXs.length, wit.xs[j]? = ctx.baseXs[j]?
  argsOk : ∀ r cell, s.args.lookup r = some cell →
    CellMeaning ctx s wit ast.cur (env.reg r) cell
  sitesOk : ∀ i cell, s.sites[i]? = some (some cell) →
    CellMeaning ctx s wit ast.cur (env.oracle i &&& mask (w i)) cell ∧
    CellMeaning ctx s wit ast.cur (env.oracle i) cell
  blocksDisj : ∀ id₁ sz₁ id₂ sz₂,
    s.sites[id₁]? = some (some (.block id₁ sz₁)) →
    s.sites[id₂]? = some (some (.block id₂ sz₂)) →
    id₁ ≠ id₂ →
    (HaleMemory.Span.mk (wit.blkAddr id₁) sz₁).disjoint ⟨wit.blkAddr id₂, sz₂⟩
  writesOk : ∀ entry ∈ s.writes, WriteHolds s wit ctx.cur₀ ast.cur m entry
  childArgs : (s.child = false → s.arguments = []) ∧
    (ctx.mode = .worker → s.child = true →
      s.arguments ≠ [] ∧ ∀ a ∈ s.arguments, termBelowArg wit.xs.length a = true) ∧
    (ctx.mode = .copy → s.arguments = [])
  childRes : s.child = true →
    ctx.inRow.fields.contains none = true ∧
    wit.resSpan.inside ⟨ctx.cur₀, ast.cur - ctx.cur₀⟩ ∧
    HaleTrace.Output.StoredImage 8 m wit.resSpan
      (imageNodes ctx.childOut) (toOutputImage ctx.childOut) wit.resPtr ∧
    (∀ id sz, s.sites[id]? = some (some (.block id sz)) →
      (HaleMemory.Span.mk (wit.blkAddr id) sz).disjoint wit.resSpan)
  copiedRes : ∀ res, s.result = some res →
    ctx.mode = .worker ∧
    (s.child = true → ∃ em, res = .resume s.arguments em) ∧
    wit.cpSpan.inside ⟨ctx.cur₀, ast.cur - ctx.cur₀⟩ ∧
    HaleTrace.Output.StoredImage 8 m wit.cpSpan
      (imageNodes ctx.outImg) (toOutputImage ctx.outImg) wit.cpPtr ∧
    (∀ id sz, s.sites[id]? = some (some (.block id sz)) →
      (HaleMemory.Span.mk (wit.blkAddr id) sz).disjoint wit.cpSpan)
  scopesEq : ast.scopes = wit.localScopes ++ ctx.entryScopes
  scopesRel : Forall2
    (fun (sc : Nat × Bool) (rt : Nat × W) =>
      sc.1 < site ∧ s.sites[sc.1]? = some (some .scratch) ∧ env.oracle sc.1 = rt.2)
    s.scopes wit.localScopes

theorem get_sound {capacity : Nat} {ctx : FrameCtx capacity} {s : Frame} {wit : FrameWit}
    {env : Env} {site : Nat} {w : Nat → Nat} {ast : ArenaState} {m : HaleMemory.Bytes}
    (hinv : FrameInv ctx s wit env site w ast m)
    {t : Term} {c : Cell} (hg : s.get t = some c) :
    CellMeaning ctx s wit ast.cur (t.eval (entrySp ctx.e) w env) c := by
  cases t with
  | arg r => exact hinv.argsOk r c hg
  | lit n =>
    simp only [Frame.get, Option.some.injEq] at hg
    subst hg
    exact ⟨rfl, rfl⟩
  | read i =>
    simp only [Frame.get] at hg
    cases hsi : s.sites[i]? with
    | none => rw [hsi] at hg; cases hg
    | some opt =>
      rw [hsi] at hg
      cases opt with
      | none => cases hg
      | some cell =>
        obtain rfl := Option.some.inj hg
        exact (hinv.sitesOk i cell hsi).1
  | result i =>
    simp only [Frame.get] at hg
    cases hsi : s.sites[i]? with
    | none => rw [hsi] at hg; cases hg
    | some opt =>
      rw [hsi] at hg
      cases opt with
      | none => cases hg
      | some cell =>
        obtain rfl := Option.some.inj hg
        exact (hinv.sitesOk i cell hsi).2
  | _ => simp [Frame.get] at hg

theorem andLit_belowArg {bound : Nat} :
    ∀ {t : Term} (n : Nat),
      termBelowArg bound t = true →
      termBelowArg bound (andLit t n) = true
  | .band a (.lit m), n, h => by
    simp only [termBelowArg, Bool.and_eq_true] at h
    dsimp only [andLit]
    split
    · exact andLit_belowArg n h.1
    · simp [termBelowArg, h.1]
  | .shl a k, n, h => by
    simp only [termBelowArg] at h
    dsimp only [andLit]
    simp [termBelowArg, andLit_belowArg (n >>> k) h]
  | .arg _, _, h | .lit _, _, h | .frame _, _, h | .image _, _, h | .plus _ _, _, h
  | .read _, _, h | .result _, _, h | .fresh _, _, h | .add _ _, _, h | .sub _ _, _, h
  | .mul _ _, _, h | .bor _ _, _, h | .bxor _ _, _, h | .shr _ _, _, h
  | .pick _ _ _ _ _ _, _, h => by revert h; simp [andLit, termBelowArg]
  | .band _ (.arg _), _, h | .band _ (.frame _), _, h | .band _ (.image _), _, h
  | .band _ (.plus _ _), _, h | .band _ (.read _), _, h | .band _ (.result _), _, h
  | .band _ (.fresh _), _, h | .band _ (.add _ _), _, h | .band _ (.sub _ _), _, h
  | .band _ (.mul _ _), _, h | .band _ (.band _ _), _, h | .band _ (.bor _ _), _, h
  | .band _ (.bxor _ _), _, h | .band _ (.shl _ _), _, h | .band _ (.shr _ _), _, h
  | .band _ (.pick _ _ _ _ _ _), _, h => by revert h; simp [andLit, termBelowArg]

theorem scalar_sound {capacity : Nat} {ctx : FrameCtx capacity} {s : Frame} {wit : FrameWit}
    {env : Env} {site : Nat} {w : Nat → Nat} {ast : ArenaState} {m : HaleMemory.Bytes}
    (hinv : FrameInv ctx s wit env site w ast m) :
    ∀ {t u : Term}, scalar s t = some u →
      termBelowArg wit.xs.length u = true ∧
      t.eval (entrySp ctx.e) w env =
        u.eval 128 (fun _ => 8) (HaleNative.Spine.environment wit.xs)
  | .add a b, u, hs => by
    simp only [scalar, Option.bind_eq_bind, Option.pure_def] at hs
    obtain ⟨a', ha, h1⟩ := bind_some_eq hs
    obtain ⟨b', hb, h2⟩ := bind_some_eq h1
    obtain rfl := Option.some.inj h2
    obtain ⟨hba, hea⟩ := scalar_sound hinv ha
    obtain ⟨hbb, heb⟩ := scalar_sound hinv hb
    exact ⟨by simp [termBelowArg, hba, hbb], by simp [Term.eval, hea, heb]⟩
  | .sub a b, u, hs => by
    simp only [scalar, Option.bind_eq_bind, Option.pure_def] at hs
    obtain ⟨a', ha, h1⟩ := bind_some_eq hs
    obtain ⟨b', hb, h2⟩ := bind_some_eq h1
    obtain rfl := Option.some.inj h2
    obtain ⟨hba, hea⟩ := scalar_sound hinv ha
    obtain ⟨hbb, heb⟩ := scalar_sound hinv hb
    exact ⟨by simp [termBelowArg, hba, hbb], by simp [Term.eval, hea, heb]⟩
  | .mul a b, u, hs => by
    simp only [scalar, Option.bind_eq_bind, Option.pure_def] at hs
    obtain ⟨a', ha, h1⟩ := bind_some_eq hs
    obtain ⟨b', hb, h2⟩ := bind_some_eq h1
    obtain rfl := Option.some.inj h2
    obtain ⟨hba, hea⟩ := scalar_sound hinv ha
    obtain ⟨hbb, heb⟩ := scalar_sound hinv hb
    exact ⟨by simp [termBelowArg, hba, hbb], by simp [Term.eval, hea, heb]⟩
  | .band a b, u, hs => by
    simp only [scalar, Option.bind_eq_bind, Option.pure_def] at hs
    obtain ⟨a', ha, h1⟩ := bind_some_eq hs
    obtain ⟨b', hb, h2⟩ := bind_some_eq h1
    obtain rfl := Option.some.inj h2
    obtain ⟨hba, hea⟩ := scalar_sound hinv ha
    obtain ⟨hbb, heb⟩ := scalar_sound hinv hb
    by_cases hlit : ∃ n, b' = .lit n
    · rcases hlit with ⟨n, rfl⟩
      dsimp only
      refine ⟨andLit_belowArg n hba, ?_⟩
      rw [andLit_eval]
      simp [Term.eval, hea, heb]
    · have hmatch : (match b' with | .lit n => andLit a' n | _ => .band a' b') = .band a' b' := by
        cases b' <;> simp_all
      rw [hmatch]
      exact ⟨by simp [termBelowArg, hba, hbb], by simp [Term.eval, hea, heb]⟩
  | .bor a b, u, hs => by
    simp only [scalar, Option.bind_eq_bind, Option.pure_def] at hs
    obtain ⟨a', ha, h1⟩ := bind_some_eq hs
    obtain ⟨b', hb, h2⟩ := bind_some_eq h1
    obtain rfl := Option.some.inj h2
    obtain ⟨hba, hea⟩ := scalar_sound hinv ha
    obtain ⟨hbb, heb⟩ := scalar_sound hinv hb
    exact ⟨by simp [termBelowArg, hba, hbb], by simp [Term.eval, hea, heb]⟩
  | .bxor a b, u, hs => by
    simp only [scalar, Option.bind_eq_bind, Option.pure_def] at hs
    obtain ⟨a', ha, h1⟩ := bind_some_eq hs
    obtain ⟨b', hb, h2⟩ := bind_some_eq h1
    obtain rfl := Option.some.inj h2
    obtain ⟨hba, hea⟩ := scalar_sound hinv ha
    obtain ⟨hbb, heb⟩ := scalar_sound hinv hb
    exact ⟨by simp [termBelowArg, hba, hbb], by simp [Term.eval, hea, heb]⟩
  | .shl a n, u, hs => by
    simp only [scalar, Option.bind_eq_bind, Option.pure_def] at hs
    obtain ⟨a', ha, h1⟩ := bind_some_eq hs
    obtain rfl := Option.some.inj h1
    obtain ⟨hba, hea⟩ := scalar_sound hinv ha
    exact ⟨by simp [termBelowArg, hba], by simp [Term.eval, hea]⟩
  | .shr a n, u, hs => by
    simp only [scalar, Option.bind_eq_bind, Option.pure_def] at hs
    obtain ⟨a', ha, h1⟩ := bind_some_eq hs
    obtain rfl := Option.some.inj h1
    obtain ⟨hba, hea⟩ := scalar_sound hinv ha
    exact ⟨by simp [termBelowArg, hba], by simp [Term.eval, hea]⟩
  | .pick k r a b y n, u, hs => by
    simp only [scalar, Option.bind_eq_bind, Option.pure_def] at hs
    obtain ⟨a', ha, h1⟩ := bind_some_eq hs
    obtain ⟨b', hb, h2⟩ := bind_some_eq h1
    obtain ⟨y', hy, h3⟩ := bind_some_eq h2
    obtain ⟨n', hn, h4⟩ := bind_some_eq h3
    obtain rfl := Option.some.inj h4
    obtain ⟨hba, hea⟩ := scalar_sound hinv ha
    obtain ⟨hbb, heb⟩ := scalar_sound hinv hb
    obtain ⟨hby, hey⟩ := scalar_sound hinv hy
    obtain ⟨hbn, hen⟩ := scalar_sound hinv hn
    exact ⟨by simp [termBelowArg, hba, hbb, hby, hbn],
      by simp [Term.eval, hea, heb, hey, hen]⟩
  | .plus a i, u, hs => by
    simp only [scalar, Option.bind_eq_bind, Option.pure_def] at hs
    obtain ⟨a', ha, h1⟩ := bind_some_eq hs
    obtain rfl := Option.some.inj h1
    obtain ⟨hba, hea⟩ := scalar_sound hinv ha
    exact ⟨by simp [termBelowArg, hba], by simp only [Term.eval, hea, ofNat_emod_eq_ofInt]⟩
  | t@(.arg _), u, hs | t@(.lit _), u, hs | t@(.frame _), u, hs | t@(.image _), u, hs
  | t@(.read _), u, hs | t@(.result _), u, hs | t@(.fresh _), u, hs => by
    simp only [scalar, Option.bind_eq_bind, Option.pure_def] at hs
    obtain ⟨cell, hg, h1⟩ := bind_some_eq hs
    cases cell with
    | scalar v =>
      dsimp only at h1
      obtain rfl := Option.some.inj h1
      exact get_sound hinv hg
    | _ => simp at h1

theorem test_sound {capacity : Nat} {ctx : FrameCtx capacity} {s : Frame} {wit : FrameWit}
    {env : Env} {site : Nat} {w : Nat → Nat} {ast : ArenaState} {m : HaleMemory.Bytes}
    (hinv : FrameInv ctx s wit env site w ast m)
    {t tt : Test} (ht : test s t = some tt) :
    termBelowArg wit.xs.length tt.a = true ∧
    termBelowArg wit.xs.length tt.b = true ∧
    t.holds (entrySp ctx.e) w env =
      tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment wit.xs) ∧
    (fixed tt.a && fixed tt.b = true →
      t.holds (entrySp ctx.e) w env =
        tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment [])) := by
  unfold test at ht
  simp only [Option.bind_eq_bind, Option.pure_def] at ht
  obtain ⟨a', ha, h1⟩ := bind_some_eq ht
  obtain ⟨b', hb, h2⟩ := bind_some_eq h1
  obtain rfl := Option.some.inj h2
  obtain ⟨hba, hea⟩ := scalar_sound hinv ha
  obtain ⟨hbb, heb⟩ := scalar_sound hinv hb
  have hholds : t.holds (entrySp ctx.e) w env =
      ({ t with a := a', b := b' } : Test).holds 128 (fun _ => 8)
        (HaleNative.Spine.environment wit.xs) := by
    simp [Test.holds, hea, heb]
  refine ⟨hba, hbb, hholds, fun hfx => ?_⟩
  simp only [Bool.and_eq_true] at hfx
  rw [hholds]
  simp [Test.holds,
    closedTerm_eval_eq 128 (fun _ => 8) (HaleNative.Spine.environment wit.xs)
      (fixed_implies_closed hfx.1),
    closedTerm_eval_eq 128 (fun _ => 8) (HaleNative.Spine.environment wit.xs)
      (fixed_implies_closed hfx.2)]

theorem address_sound {capacity : Nat} {ctx : FrameCtx capacity} {s : Frame} {wit : FrameWit}
    {env : Env} {site : Nat} {w : Nat → Nat} {ast : ArenaState} {m : HaleMemory.Bytes}
    (hinv : FrameInv ctx s wit env site w ast m)
    {a : Term} {c : Cell} {d : Nat} (ha : address s a = some (c, d)) :
    ∃ base : W,
      CellMeaning ctx s wit ast.cur base c ∧
      a.eval (entrySp ctx.e) w env = base + BitVec.ofNat 64 d := by
  cases a with
  | plus b i =>
    unfold address at ha
    simp only [Option.bind_eq_bind, Option.pure_def] at ha
    obtain ⟨_, hgi, h1⟩ := bind_some_eq ha
    have hi : i ≥ 0 := guard_eq_some hgi
    obtain ⟨c', hgb, h2⟩ := bind_some_eq h1
    obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj h2)
    refine ⟨b.eval (entrySp ctx.e) w env, get_sound hinv hgb, ?_⟩
    simp only [Term.eval]
    congr 1
    have heq : (i.toNat : Int) = i := Int.toNat_of_nonneg hi
    rw [← heq]; rfl
  | _ =>
    unfold address at ha
    simp only [Option.bind_eq_bind, Option.pure_def] at ha
    obtain ⟨c', hga, h1⟩ := bind_some_eq ha
    obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj h1)
    refine ⟨_, get_sound hinv hga, ?_⟩
    change _ = _ + 0#64
    rw [BitVec.add_zero]

private theorem lift_cellMeaning {capacity : Nat} {ctx : FrameCtx capacity}
    {s u : Frame} {wit wit' : FrameWit} {cur cur' : Nat} {v : W} {cell : Cell}
    (hcur : cur ≤ cur')
    (hsites : ∀ i < s.sites.length, u.sites[i]? = s.sites[i]?)
    (hlen : s.sites.length ≤ u.sites.length)
    (hblk : ∀ id < s.sites.length, wit'.blkAddr id = wit.blkAddr id)
    (hxs : ∃ more, wit'.xs = wit.xs ++ more)
    (hch : s.child = true → u.child = true ∧ wit'.resPtr = wit.resPtr)
    (hcp : s.result.isSome = true → u.result.isSome = true ∧ wit'.cpPtr = wit.cpPtr)
    (hm : CellMeaning ctx s wit cur v cell) :
    CellMeaning ctx u wit' cur' v cell := by
  cases cell with
  | arena | scratch | wrapper | payload | child => exact hm
  | result =>
    obtain ⟨hc, hv⟩ := hm
    obtain ⟨hc', hr'⟩ := hch hc
    exact ⟨hc', hr' ▸ hv⟩
  | copied =>
    obtain ⟨hc, hv⟩ := hm
    obtain ⟨hc', hr'⟩ := hcp hc
    exact ⟨hc', hr' ▸ hv⟩
  | block id sz =>
    obtain ⟨⟨hid, hsi, hpos, hlt, hins⟩, hv⟩ := hm
    have heq := hblk id hid
    refine ⟨⟨Nat.lt_of_lt_of_le hid hlen, ?_, hpos, hlt, ?_⟩, heq ▸ hv⟩
    · rw [hsites id hid, hsi]
    · rw [heq]
      simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hins ⊢
      omega
  | scalar expr =>
    obtain ⟨hb, hv⟩ := hm
    obtain ⟨more, hxeq⟩ := hxs
    dsimp only [CellMeaning]
    rw [hxeq]
    exact ⟨termBelowArg_mono (by simp) hb, by rw [termBelowArg_append wit.xs more hb, hv]⟩

private theorem lift_writeHolds {s u : Frame} {wit wit' : FrameWit}
    {cur₀ cur cur' : Nat} {m m' : HaleMemory.Bytes} {entry : (Nat × Nat) × Cell}
    (hcur : cur ≤ cur')
    (hsites : ∀ i < s.sites.length, u.sites[i]? = s.sites[i]?)
    (hlen : s.sites.length ≤ u.sites.length)
    (hblk : ∀ id < s.sites.length, wit'.blkAddr id = wit.blkAddr id)
    (hxs : ∃ more, wit'.xs = wit.xs ++ more)
    (hch : s.child = true → u.child = true ∧ wit'.resPtr = wit.resPtr)
    (hm : ∀ id sz, ValidBlock s wit.blkAddr cur₀ cur id sz →
      ∀ q, (HaleMemory.Span.mk (wit.blkAddr id) sz).contains q → m' q = m q)
    (hw : WriteHolds s wit cur₀ cur m entry) :
    WriteHolds u wit' cur₀ cur' m' entry := by
  rcases entry with ⟨⟨id, d⟩, c⟩
  obtain ⟨sz, hvb, hrest⟩ := hw
  have hvb' : ValidBlock u wit'.blkAddr cur₀ cur' id sz := by
    obtain ⟨hid, hsi, hpos, hlt, hins⟩ := hvb
    have heq := hblk id hid
    refine ⟨Nat.lt_of_lt_of_le hid hlen, by rw [hsites id hid, hsi], hpos, hlt, ?_⟩
    rw [heq]
    simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hins ⊢
    omega
  have hid_eq := hblk id hvb.1
  have hsame : ∀ q, (HaleMemory.Span.mk (wit.blkAddr id) sz).contains q → m q = m' q :=
    fun q hq => (hm id sz hvb q hq).symm
  refine ⟨sz, hvb', ?_⟩
  cases d with
  | zero =>
    cases c with
    | block q qsz =>
      obtain ⟨hsz8, hq, hf⟩ := hrest
      subst hsz8
      have hq_eq := hblk q hq.1
      have hq' : ValidBlock u wit'.blkAddr cur₀ cur' q qsz := by
        obtain ⟨hidq, hsiq, hposq, hltq, hinsq⟩ := hq
        refine ⟨Nat.lt_of_lt_of_le hidq hlen, by rw [hsites q hidq, hsiq], hposq, hltq, ?_⟩
        rw [hq_eq]
        simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hinsq ⊢
        omega
      refine ⟨rfl, hq', ?_⟩
      rw [hid_eq, hq_eq]
      exact hf.congr hsame
    | scalar expr =>
      cases expr <;> try exact absurd rfl hrest.1
      obtain ⟨h4, htg, hf⟩ := hrest
      refine ⟨h4, htg, ?_⟩
      rw [hid_eq]
      exact hf.congr hsame
    | result => exact absurd rfl hrest.1
    | _ => exact hrest
  | succ d1 =>
    cases c with
    | result =>
      obtain ⟨hne, hmod, hfit, hsc, hf⟩ := hrest
      obtain ⟨hsc', hr'⟩ := hch hsc
      refine ⟨hne, hmod, hfit, hsc', ?_⟩
      rw [hid_eq, hr']
      exact hf.congr hsame
    | block q qsz =>
      obtain ⟨hne, hmod, hfit, hq, hf⟩ := hrest
      have hq_eq := hblk q hq.1
      have hq' : ValidBlock u wit'.blkAddr cur₀ cur' q qsz := by
        obtain ⟨hidq, hsiq, hposq, hltq, hinsq⟩ := hq
        refine ⟨Nat.lt_of_lt_of_le hidq hlen, by rw [hsites q hidq, hsiq], hposq, hltq, ?_⟩
        rw [hq_eq]
        simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hinsq ⊢
        omega
      refine ⟨hne, hmod, hfit, hq', ?_⟩
      rw [hid_eq, hq_eq]
      exact hf.congr hsame
    | scalar expr =>
      obtain ⟨hne, hmod, hfit, hbel, hf⟩ := hrest
      obtain ⟨more, hxeq⟩ := hxs
      refine ⟨hne, hmod, hfit, ?_, ?_⟩
      · rw [hxeq]; exact termBelowArg_mono (by simp) hbel
      · rw [hid_eq, hxeq, termBelowArg_append wit.xs more hbel]
        exact hf.congr hsame
    | _ => exact hrest

theorem inspectFields_sound {s : Frame} {wit : FrameWit} {cur₀ cur q : Nat}
    {m : HaleMemory.Bytes}
    (hwrites : ∀ entry ∈ s.writes, WriteHolds s wit cur₀ cur m entry) :
    ∀ (i : Nat) (fs : List Bool) (vals : List (Option Term)) (link : Option Cell),
      (fs.count true ≤ 1) →
      inspectFields s.writes q i fs = some (vals, link) →
      vals.length = fs.length ∧
      vals.map Option.isNone = fs ∧
      (∀ idx t, vals[idx]? = some (some t) →
        termBelowArg wit.xs.length t = true ∧
        HaleTrace.Output.FieldAt m ⟨cur₀, cur - cur₀⟩
          (wit.blkAddr q + 4 + 8 * (i + idx)) 8
          (t.eval 128 (fun _ => 8) (HaleNative.Spine.environment wit.xs)).toNat) ∧
      (link = none → vals.all Option.isSome = true) ∧
      (link = some .result →
        s.child = true ∧
        fs.contains true = true ∧
        ∀ idx, vals[idx]? = some none →
          HaleTrace.Output.FieldAt m ⟨cur₀, cur - cur₀⟩
            (wit.blkAddr q + 4 + 8 * (i + idx)) 8 wit.resPtr)
  | _, [], vals, link, _, h => by
    simp only [inspectFields, Option.some.injEq, Prod.mk.injEq] at h
    rcases h with ⟨rfl, rfl⟩
    exact ⟨rfl, rfl, fun idx _ h => by simp at h, fun _ => rfl, fun h => by cases h⟩
  | i, false :: fs, vals, link, hcnt, h => by
    simp only [inspectFields, Option.bind_eq_bind, Option.pure_def] at h
    obtain ⟨c0, hlk0, h1⟩ := bind_some_eq h
    cases c0 <;> dsimp only at h1 <;> try (cases h1; done)
    rename_i t0
    obtain ⟨⟨restVals, restLink⟩, hrest, h2⟩ := bind_some_eq h1
    obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj h2)
    have hcnt' : fs.count true ≤ 1 := by simpa [List.count_cons] using hcnt
    obtain ⟨hlen, hmap, hwords, hnone, hres⟩ :=
      inspectFields_sound hwrites (i + 1) fs restVals restLink hcnt' hrest
    have hw0 := hwrites _ (list_lookup_mem hlk0)
    obtain ⟨sz, hvb, hw0_body⟩ := hw0
    have hne0 : 4 + 8 * i ≠ 0 := by omega
    cases hd0 : 4 + 8 * i with
    | zero => omega
    | succ d1 =>
      rw [hd0] at hw0_body
      obtain ⟨_, _, _, hbel0, hf0⟩ := hw0_body
      rw [← hd0] at hf0
      have hf0_w := fieldAt_widen hvb.2.2.2.2 hf0
      refine ⟨by simp [hlen], by simp [Option.isNone, hmap], ?_, ?_, ?_⟩
      · intro idx t hidx
        cases idx with
        | zero =>
          simp only [List.getElem?_cons_zero, Option.some.injEq] at hidx
          subst hidx
          exact ⟨hbel0, by simpa [Nat.add_assoc] using hf0_w⟩
        | succ idx' =>
          have ⟨hb, hf⟩ := hwords idx' t (by simpa using hidx)
          exact ⟨hb, by simpa [show i + 1 + idx' = i + (idx' + 1) by omega] using hf⟩
      · intro hln; simp [Option.isSome, hnone hln]
      · intro hlr
        obtain ⟨hch, hct, hrefs⟩ := hres hlr
        refine ⟨hch, List.contains_iff_mem.mpr (List.mem_cons_of_mem false
          (List.contains_iff_mem.mp hct)), fun idx hidx => ?_⟩
        cases idx with
        | zero => simp at hidx
        | succ idx' =>
          simpa [show i + 1 + idx' = i + (idx' + 1) by omega] using hrefs idx' (by simpa using hidx)
  | i, true :: fs, vals, link, hcnt, h => by
    simp only [inspectFields, Option.bind_eq_bind, Option.pure_def] at h
    obtain ⟨x, hlk0, h1⟩ := bind_some_eq h
    obtain ⟨⟨restVals, restLink⟩, hrest, h2⟩ := bind_some_eq h1
    obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj h2)
    have hfs0 : fs.count true = 0 := by simp [List.count_cons] at hcnt; omega
    have hrl_none : restLink = none := by
      have haux : ∀ (j : Nat) (gs : List Bool) (vs : List (Option Term)) (lk : Option Cell),
          gs.count true = 0 → inspectFields s.writes q j gs = some (vs, lk) → lk = none := by
        intro j gs
        induction gs generalizing j with
        | nil =>
          intro vs lk _ hg
          simp only [inspectFields, Option.some.injEq, Prod.mk.injEq] at hg
          exact hg.2.symm
        | cons g tl ih =>
          intro vs lk hgc hg
          cases g with
          | true => simp [List.count_cons] at hgc
          | false =>
            simp only [inspectFields, Option.bind_eq_bind, Option.pure_def] at hg
            obtain ⟨c1, _, hg1⟩ := bind_some_eq hg
            cases c1 <;> try dsimp only at hg1 <;> try (cases hg1; done)
            obtain ⟨⟨rv, rlk⟩, hg2, hg3⟩ := bind_some_eq hg1
            obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj hg3)
            exact ih (j + 1) rv rlk (by simpa [List.count_cons] using hgc) hg2
      exact haux (i + 1) fs restVals restLink hfs0 hrest
    rw [hrl_none] at hrest ⊢
    dsimp only
    obtain ⟨hlen, hmap, hwords, hnone, _⟩ :=
      inspectFields_sound hwrites (i + 1) fs restVals none (by omega) hrest
    have hall_rest := hnone rfl
    refine ⟨by simp [hlen], by simp [Option.isNone, hmap], ?_, ?_, ?_⟩
    · intro idx t hidx
      cases idx with
      | zero => simp at hidx
      | succ idx' =>
        have ⟨hb, hf⟩ := hwords idx' t (by simpa using hidx)
        exact ⟨hb, by simpa [show i + 1 + idx' = i + (idx' + 1) by omega] using hf⟩
    · intro hnone_eq
      cases hnone_eq
    · intro hlr
      obtain rfl := Option.some.inj hlr
      have hw0 := hwrites _ (list_lookup_mem hlk0)
      obtain ⟨sz, hvb, hw0_body⟩ := hw0
      cases hd0 : 4 + 8 * i with
      | zero => omega
      | succ d1 =>
        rw [hd0] at hw0_body
        obtain ⟨_, _, _, hch, hf0⟩ := hw0_body
        rw [← hd0] at hf0
        have hf0_w := fieldAt_widen hvb.2.2.2.2 hf0
        refine ⟨hch, by simp, fun idx hidx => ?_⟩
        cases idx with
        | zero => simpa [Nat.add_assoc] using hf0_w
        | succ idx' =>
          have hmem : none ∈ restVals := List.mem_of_getElem? (by simpa using hidx)
          have hsome := (List.all_eq_true.mp hall_rest) none hmem
          simp [Option.isSome] at hsome

theorem inspect_pack_sound {capacity : Nat} {ctx : FrameCtx capacity} {s : Frame} {wit : FrameWit}
    {env : Env} {site : Nat} {w : Nat → Nat} {ast : ArenaState} {m : HaleMemory.Bytes}
    (hinv : FrameInv ctx s wit env site w ast m)
    {v : Cell} {rBuilt : Built}
    (hinsp : inspect ctx.e.output s v = some rBuilt) :
    ∃ p, v = .block p 8 ∧
      ValidBlock s wit.blkAddr ctx.cur₀ ast.cur p 8 ∧
      rBuilt.tag < 2^32 ∧
      (∀ opt ∈ rBuilt.fields, opt.all (termBelowArg wit.xs.length) = true) ∧
      let eval := Term.eval 128 (fun _ => 8) (HaleNative.Spine.environment wit.xs)
      let sRow : HaleNative.Spine.Row := ⟨rBuilt.tag, rBuilt.fields.map (Option.map eval)⟩
      ctx.e.output[rBuilt.tag]? = some (sRow.fields.map Option.isNone) ∧
      (sRow.fields.map Option.isNone).count true ≤ 1 ∧
      (rBuilt.link = none →
        sRow.fields.all Option.isSome = true ∧
        HaleTrace.Output.StoredImage 8 m ⟨ctx.cur₀, ast.cur - ctx.cur₀⟩
          (imageNodes (sRow.image (.word 0)))
          (toOutputImage (sRow.image (.word 0))) (wit.blkAddr p)) ∧
      (rBuilt.link = some .result →
        s.child = true ∧
        sRow.fields.contains none = true ∧
        HaleTrace.Output.StoredImage 8 m ⟨ctx.cur₀, ast.cur - ctx.cur₀⟩
          (imageNodes (sRow.image ctx.childOut))
          (toOutputImage (sRow.image ctx.childOut)) (wit.blkAddr p)) := by
  unfold inspect at hinsp
  cases v <;> try dsimp only at hinsp <;> try (cases hinsp; done)
  rename_i p n
  simp only [Option.bind_eq_bind, Option.pure_def] at hinsp
  obtain ⟨_, hgn, h1⟩ := bind_some_eq hinsp
  have hn8 : n = 8 := by simpa [beq_iff_eq] using guard_eq_some hgn
  subst hn8
  obtain ⟨cq, hlk_p, h2⟩ := bind_some_eq h1
  cases cq <;> try dsimp only at h2 <;> try (cases h2; done)
  rename_i q qsize
  obtain ⟨ctg, hlk_q, h3⟩ := bind_some_eq h2
  cases ctg <;> try dsimp only at h3 <;> try (cases h3; done)
  rename_i tgExpr
  cases tgExpr <;> try dsimp only at h3 <;> try (cases h3; done)
  rename_i tg
  obtain ⟨fs, hfs, h4⟩ := bind_some_eq h3
  obtain ⟨_, hg2, h5⟩ := bind_some_eq h4
  obtain ⟨⟨vals, link⟩, hif, h6⟩ := bind_some_eq h5
  obtain rfl := Option.some.inj h6
  have hg2' := guard_eq_some hg2
  simp only [Bool.and_eq_true, bne_iff_ne, decide_eq_true_eq] at hg2'
  have htg_lt : tg < 2^32 := hg2'.1.1.2
  have hcnt : fs.count true ≤ 1 := hg2'.2
  have hwp := hinv.writesOk _ (list_lookup_mem hlk_p)
  obtain ⟨psz, hvbp, hszp, hvbq, hwrap_raw⟩ := hwp
  subst hszp
  have hwq := hinv.writesOk _ (list_lookup_mem hlk_q)
  obtain ⟨qsz', hvbq', _, _, htag_raw⟩ := hwq
  have hwrap := fieldAt_widen hvbp.2.2.2.2 hwrap_raw
  have htag := fieldAt_widen hvbq'.2.2.2.2 htag_raw
  obtain ⟨hlen, hmap, hwords, hnone, hres⟩ :=
    inspectFields_sound hinv.writesOk 0 fs vals link hcnt hif
  let eval := Term.eval 128 (fun _ => 8) (HaleNative.Spine.environment wit.xs)
  let sRow : HaleNative.Spine.Row := ⟨tg, vals.map (Option.map eval)⟩
  have hsmap : sRow.fields.map Option.isNone = fs := by
    show (vals.map (Option.map eval)).map Option.isNone = fs
    rw [List.map_map]
    have hfn : (Option.isNone ∘ Option.map eval) = Option.isNone := by
      funext x; cases x <;> rfl
    rw [hfn, hmap]
  have hbel_all : ∀ opt ∈ vals, opt.all (termBelowArg wit.xs.length) = true := by
    intro opt hmem
    obtain ⟨idx, _, hget⟩ := List.getElem_of_mem hmem
    have hget? : vals[idx]? = some opt := by simp [← hget]
    cases opt with
    | none => rfl
    | some t =>
      simp only [Option.all]
      exact (hwords idx t hget?).1
  have hwords_sRow : ∀ j wv, sRow.fields[j]? = some (some wv) →
      HaleTrace.Output.FieldAt m ⟨ctx.cur₀, ast.cur - ctx.cur₀⟩
        (wit.blkAddr q + 4 + 8 * j) 8 wv.toNat := by
    intro j wv hj
    change (vals.map (Option.map eval))[j]? = some (some wv) at hj
    rw [List.getElem?_map] at hj
    cases hvj : vals[j]? with
    | none => simp [hvj] at hj
    | some opt =>
      rw [hvj] at hj
      cases opt with
      | none => simp at hj
      | some t =>
        simp only [Option.map_some, Option.some.injEq] at hj
        subst hj
        simpa [Nat.zero_add, Nat.add_assoc] using (hwords j t hvj).2
  refine ⟨p, rfl, hvbp, htg_lt, hbel_all, hsmap ▸ hfs, hsmap.symm ▸ hcnt, ?_, ?_⟩
  · intro hln
    have hall_v := hnone hln
    have hall_s : sRow.fields.all Option.isSome = true := by
      show (vals.map (Option.map eval)).all Option.isSome = true
      rw [List.all_map]
      have hfn : (Option.isSome ∘ Option.map eval) = Option.isSome := by
        funext x; cases x <;> rfl
      rwa [hfn]
    refine ⟨hall_s, ?_⟩
    rw [imageNodes_leaf_row hall_s]
    exact storedImage_row_pack_leaf hall_s hwrap htag hwords_sRow
  · intro hlr
    obtain ⟨hch, hct, hrefs⟩ := hres hlr
    have hhas_s : sRow.fields.contains none = true := by
      have : true ∈ sRow.fields.map Option.isNone := by
        rw [hsmap]; exact List.contains_iff_mem.mp hct
      obtain ⟨opt, hmem, his⟩ := List.mem_map.mp this
      cases opt with
      | none => exact List.contains_iff_mem.mpr hmem
      | some _ => simp [Option.isNone] at his
    obtain ⟨_, hres_ins, hres_st, _⟩ := hinv.childRes hch
    have hchild_w := storedImage_widen hres_ins hres_st
    have hrefs_sRow : ∀ j, sRow.fields[j]? = some none →
        HaleTrace.Output.FieldAt m ⟨ctx.cur₀, ast.cur - ctx.cur₀⟩
          (wit.blkAddr q + 4 + 8 * j) 8 wit.resPtr := by
      intro j hj
      change (vals.map (Option.map eval))[j]? = some none at hj
      rw [List.getElem?_map] at hj
      cases hvj : vals[j]? with
      | none => simp [hvj] at hj
      | some opt =>
        rw [hvj] at hj
        cases opt with
        | some _ => simp at hj
        | none => simpa [Nat.zero_add, Nat.add_assoc] using hrefs j hvj
    refine ⟨hch, hhas_s, ?_⟩
    rw [imageNodes_one_child hhas_s (hsmap.symm ▸ hcnt), Nat.add_comm 1 _]
    exact storedImage_row_pack_child hwrap htag hwords_sRow hrefs_sRow hchild_w

theorem finish_belowArg {capacity : Nat} {ctx : FrameCtx capacity} {s : Frame} {wit : FrameWit}
    {env : Env} {site : Nat} {w : Nat → Nat} {ast : ArenaState} {m : HaleMemory.Bytes}
    (hinv : FrameInv ctx s wit env site w ast m)
    {v : Cell} {rowPlan : HaleNative.Spine.Plan}
    (hfin : finish ctx.e.output s v = some rowPlan) :
    isLeafPlan rowPlan = true ∧
    planBelowArg wit.xs.length rowPlan = true := by
  unfold finish at hfin
  simp only [Option.bind_eq_bind, Option.pure_def] at hfin
  obtain ⟨r, hinsp, h1⟩ := bind_some_eq hfin
  obtain ⟨_, _, _, _, hbel_fields, _⟩ := inspect_pack_sound hinv hinsp
  have hfs_bel : (r.fields.all fun f => f.all (termBelowArg wit.xs.length)) = true :=
    List.all_eq_true.mpr hbel_fields
  have finish_tail : ∀ (h3 : Option HaleNative.Spine.Plan),
      h3 = (if s.arguments.isEmpty then some (.done r.tag r.fields)
            else some (.resume s.arguments (some (r.tag, r.fields)))) →
      h3 = some rowPlan →
      isLeafPlan rowPlan = true ∧
      planBelowArg wit.xs.length rowPlan = true := by
    intro h3 hdef hsome
    rw [hdef] at hsome
    cases hemp : s.arguments.isEmpty with
    | true =>
      simp only [hemp, ite_true] at hsome
      obtain rfl := Option.some.inj hsome
      exact ⟨rfl, hfs_bel⟩
    | false =>
      simp only [hemp, Bool.false_eq_true, ite_false] at hsome
      obtain rfl := Option.some.inj hsome
      have hch_true : s.child = true := by
        cases hc : s.child with
        | true => rfl
        | false =>
          rw [hinv.childArgs.1 hc] at hemp
          simp at hemp
      have hmode_w : ctx.mode = .worker := by
        cases hm : ctx.mode with
        | worker => rfl
        | copy =>
          rw [hinv.childArgs.2.2 hm] at hemp
          simp at hemp
      have hargs_bel : s.arguments.all (termBelowArg wit.xs.length) = true :=
        List.all_eq_true.mpr (hinv.childArgs.2.1 hmode_w hch_true).2
      exact ⟨rfl, by simp [planBelowArg, hargs_bel, hfs_bel]⟩
  cases hlk : r.link with
  | none =>
    rw [hlk] at h1
    obtain ⟨_, _, h2⟩ := bind_some_eq h1
    obtain ⟨_, _, h3⟩ := bind_some_eq h2
    exact finish_tail (some rowPlan) h3.symm rfl
  | some lk =>
    try rw [hlk] at h1
    cases lk <;> dsimp only at h1 <;> try (cases h1; done)
    obtain ⟨_, _, h2⟩ := bind_some_eq h1
    obtain ⟨_, _, h3⟩ := bind_some_eq h2
    exact finish_tail (some rowPlan) h3.symm rfl

def FramePost {capacity : Nat} (ctx : FrameCtx capacity) :
    W → ArenaState → HaleMemory.Bytes → Prop :=
  fun rv ast' m' =>
    ctx.cur₀ ≤ ast'.cur ∧
    ast'.cur ≤ ctx.cur₀ + ctx.allocBound + ctx.subSelfCap + ctx.subCopyCap ∧
    ast'.scopes = ctx.entryScopes ∧
    HaleTrace.Output.StoredImage 8 m' ⟨ctx.cur₀, ast'.cur - ctx.cur₀⟩
      (imageNodes ctx.outImg) (toOutputImage ctx.outImg) rv.toNat ∧
    PreservedOutside ctx.L ctx.m₀ m' ctx.cur₀ ast'.cur

private theorem ofNat_add_of_lt {a b : Nat} (h : a + b < 2^64) :
    BitVec.ofNat 64 a + BitVec.ofNat 64 b = BitVec.ofNat 64 (a + b) := by
  apply BitVec.eq_of_toNat_eq
  rw [BitVec.toNat_add, BitVec.toNat_ofNat, BitVec.toNat_ofNat, BitVec.toNat_ofNat,
    Nat.mod_eq_of_lt (by omega : a < 2^64), Nat.mod_eq_of_lt (by omega : b < 2^64)]

private theorem wordCount_eq_of_args_eq {s u : Frame} (h : u.args = s.args) :
    wordCount u = wordCount s := by
  unfold wordCount; rw [h]

theorem step_load_sound {capacity : Nat} {ctx : FrameCtx capacity}
    (hctx : ctx.Valid) {s u : Frame} {wit : FrameWit}
    {env : Env} {site : Nat} {w : Nat → Nat} {ast : ArenaState} {m : HaleMemory.Bytes}
    (hinv : FrameInv ctx s wit env site w ast m)
    {a : Term} {k : Nat} {optC : Option Cell}
    (hst : step ctx.code ctx.inRow.tag ctx.fields s (.load a k) = some (optC, u)) :
    (k = 1 ∨ k = 2 ∨ k = 4 ∨ k = 8) ∧
    HaleTrace.Output.Covers (HaleTrace.Output.UnionSpan ctx.L.inSpan ctx.L.callerSpan)
      (a.eval (entrySp ctx.e) w env) k ∧
    FrameInv ctx { u with sites := u.sites ++ [optC] } wit
      (HaleTrace.Output.stepEnv env site
        ((HaleTrace.Output.heap m).load (a.eval (entrySp ctx.e) w env) k))
      (site + 1) (fun j => if j = site then k else w j) ast m := by
  simp only [step, Option.bind_eq_bind, Option.pure_def] at hst
  obtain ⟨_, hgk, h1⟩ := bind_some_eq hst
  have hk_bool := guard_eq_some hgk
  have hk : k = 1 ∨ k = 2 ∨ k = 4 ∨ k = 8 := by
    simp only [Bool.or_eq_true, beq_iff_eq] at hk_bool
    rcases hk_bool with ((h | h) | h) | h
    · exact Or.inl h
    · exact Or.inr (Or.inl h)
    · exact Or.inr (Or.inr (Or.inl h))
    · exact Or.inr (Or.inr (Or.inr h))
  obtain ⟨⟨baseCell, d⟩, haddr, h2⟩ := bind_some_eq h1
  obtain ⟨cell, hrs, h3⟩ := bind_some_eq h2
  obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj h3)
  obtain ⟨baseVal, hbaseMean, ha_ev⟩ := address_sound hinv haddr
  have hsrc_same := FrameCtx.src_preserved hctx hinv.curLo hinv.curStop hinv.memPres
  have hsrc_either : ctx.srcSpan.inside ctx.L.inSpan ∨ ctx.srcSpan.inside ctx.L.callerSpan :=
    hctx.srcLoc.elim Or.inl (fun h => Or.inr h.1)
  have hload_spec :
      HaleTrace.Output.Covers (HaleTrace.Output.UnionSpan ctx.L.inSpan ctx.L.callerSpan)
        (a.eval (entrySp ctx.e) w env) k ∧
      CellMeaning ctx { s with sites := s.sites ++ [some cell] } wit ast.cur
        ((HaleTrace.Output.heap m).load (a.eval (entrySp ctx.e) w env) k) cell := by
    cases baseCell <;> try (simp [readSlot] at hrs)
    · -- `.wrapper`
      cases d with
      | succ _ => simp [readSlot] at hrs
      | zero =>
        simp only [readSlot, Option.bind_eq_bind, Option.pure_def] at hrs
        obtain ⟨_, hgk8, hr1⟩ := bind_some_eq hrs
        have hk8 : k = 8 := by simpa [beq_iff_eq] using guard_eq_some hgk8
        subst hk8
        obtain rfl := Option.some.inj hr1
        have hbEq : baseVal = BitVec.ofNat 64 ctx.inPtr := hbaseMean
        have haEq : a.eval (entrySp ctx.e) w env = BitVec.ofNat 64 ctx.inPtr := by
          rw [ha_ev, hbEq]; change _ + 0#64 = _; rw [BitVec.add_zero]
        have hwf_m : HaleTrace.Output.FieldAt m ctx.srcSpan ctx.inPtr 8 ctx.payloadPtr :=
          hctx.wrapField.congr (fun q hq => (hsrc_same q hq).symm)
        obtain ⟨hfit, hcov⟩ := covers_in_or_caller hctx.layoutValid hsrc_either hwf_m.1
        rw [haEq]
        refine ⟨hcov, ?_⟩
        rw [HaleTrace.Output.heap_load_at m hfit, hwf_m.2]
        rfl
    · -- `.payload`
      cases d with
      | zero =>
        simp only [readSlot, Option.bind_eq_bind, Option.pure_def] at hrs
        obtain ⟨_, hgk4, hr1⟩ := bind_some_eq hrs
        have hk4 : k = 4 := by simpa [beq_iff_eq] using guard_eq_some hgk4
        subst hk4
        obtain rfl := Option.some.inj hr1
        have hbEq : baseVal = BitVec.ofNat 64 ctx.payloadPtr := hbaseMean
        have haEq : a.eval (entrySp ctx.e) w env = BitVec.ofNat 64 ctx.payloadPtr := by
          rw [ha_ev, hbEq]; change _ + 0#64 = _; rw [BitVec.add_zero]
        have htf_m : HaleTrace.Output.FieldAt m ctx.srcSpan ctx.payloadPtr 4 ctx.inRow.tag :=
          hctx.tagField.congr (fun q hq => (hsrc_same q hq).symm)
        obtain ⟨hfit, hcov⟩ := covers_in_or_caller hctx.layoutValid hsrc_either htf_m.1
        rw [haEq]
        refine ⟨hcov, rfl, ?_⟩
        rw [HaleTrace.Output.heap_load_at m hfit, htf_m.2]
        rfl
      | succ d1 =>
        simp only [readSlot, Option.bind_eq_bind, Option.pure_def] at hrs
        obtain ⟨_, hgd4, hr1⟩ := bind_some_eq hrs
        have hdmod : (d1 + 1) % 8 = 4 := by simpa [beq_iff_eq] using guard_eq_some hgd4
        let j := (d1 + 1) / 8
        have hd_eq : d1 + 1 = 4 + 8 * j := by omega
        obtain ⟨isChild, hfj, hr2⟩ := bind_some_eq hr1
        have hfj_raw : (ctx.inRow.fields.map Option.isNone)[j]? = some isChild := hfj
        rw [List.getElem?_map] at hfj_raw
        cases hrfj : ctx.inRow.fields[j]? with
        | none => simp [hrfj] at hfj_raw
        | some optField =>
          try rw [hrfj] at hfj_raw
          cases optField with
          | none =>
            have hisCh : isChild = true := by simpa [Option.isNone] using hfj_raw.symm
            subst hisCh
            simp only [ite_true] at hr2
            obtain ⟨_, hgk8, hr3⟩ := bind_some_eq hr2
            have hk8 : k = 8 := by simpa [beq_iff_eq] using guard_eq_some hgk8
            subst hk8
            obtain rfl := Option.some.inj hr3
            have ⟨href_0, _⟩ := hctx.refFields j hrfj
            have href_m := href_0.congr (fun q hq => (hsrc_same q hq).symm)
            obtain ⟨hfit, hcov⟩ := covers_in_or_caller hctx.layoutValid hsrc_either href_m.1
            have hbEq : baseVal = BitVec.ofNat 64 ctx.payloadPtr := hbaseMean
            have haEq : a.eval (entrySp ctx.e) w env =
                BitVec.ofNat 64 (ctx.payloadPtr + 4 + 8 * j) := by
              rw [ha_ev, hbEq, hd_eq, ofNat_add_of_lt (by omega)]
              congr 1; omega
            rw [haEq]
            have hhas : ctx.inRow.fields.contains none = true :=
              List.contains_iff_mem.mpr (List.mem_of_getElem? hrfj)
            exact ⟨hcov, hhas, by rw [HaleTrace.Output.heap_load_at m hfit, href_m.2]⟩
          | some wv =>
            have hisCh : isChild = false := by simpa [Option.isNone] using hfj_raw.symm
            subst hisCh
            simp only [Bool.false_eq_true, ite_false] at hr2
            have ⟨hwf_0, hbase_j⟩ := hctx.wordFields j wv hrfj
            have hwf_m := hwf_0.congr (fun q hq => (hsrc_same q hq).symm)
            have hj_lt_base : j < ctx.baseXs.length :=
              Nat.lt_of_not_le fun hge => by
                rw [List.getElem?_eq_none hge] at hbase_j
                cases hbase_j
            have hxs_j : wit.xs[j]? = some wv :=
              (hinv.xsBase j hj_lt_base).trans hbase_j
            have hj_lt_xs : j < wit.xs.length :=
              Nat.lt_of_not_le fun hge => by
                rw [List.getElem?_eq_none hge] at hxs_j
                cases hxs_j
            have hk_le8 : k ≤ 8 := by rcases hk with rfl | rfl | rfl | rfl <;> decide
            have hins_k : (HaleMemory.Span.mk (ctx.payloadPtr + 4 + 8 * j) k).inside ctx.srcSpan := by
              have h8 := hwf_m.1
              simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at h8 ⊢; omega
            obtain ⟨hfit, hcov⟩ := covers_in_or_caller hctx.layoutValid hsrc_either hins_k
            have hbEq : baseVal = BitVec.ofNat 64 ctx.payloadPtr := hbaseMean
            have haEq : a.eval (entrySp ctx.e) w env =
                BitVec.ofNat 64 (ctx.payloadPtr + 4 + 8 * j) := by
              rw [ha_ev, hbEq, hd_eq, ofNat_add_of_lt (by omega)]
              congr 1; omega
            rw [haEq]
            dsimp only [j] at hj_lt_xs hxs_j
            refine ⟨hcov, ?_⟩
            rcases hk with rfl | rfl | rfl | rfl
            · dsimp only [Option.bind_eq_bind, Option.bind, Option.pure_def, guard] at hr2
              obtain rfl := Option.some.inj hr2
              refine ⟨by simp [termBelowArg, hj_lt_xs], ?_⟩
              rw [HaleTrace.Output.heap_load_at m hfit, readLE_prefix (n := 8) (by decide),
                hwf_m.2]
              change BitVec.ofNat 64 (wv.toNat % 256) = _
              rw [ofNat_mod_256_eq_band]
              simp [Term.eval, HaleNative.Spine.environment, hxs_j]
            · dsimp only [Option.bind_eq_bind, Option.bind, Option.pure_def, guard] at hr2
              obtain rfl := Option.some.inj hr2
              refine ⟨by simp [termBelowArg, hj_lt_xs], ?_⟩
              rw [HaleTrace.Output.heap_load_at m hfit, readLE_prefix (n := 8) (by decide),
                hwf_m.2]
              change BitVec.ofNat 64 (wv.toNat % 65536) = _
              rw [ofNat_mod_65536_eq_band]
              simp [Term.eval, HaleNative.Spine.environment, hxs_j]
            · dsimp only [Option.bind_eq_bind, Option.bind, Option.pure_def, guard] at hr2
              obtain rfl := Option.some.inj hr2
              refine ⟨by simp [termBelowArg, hj_lt_xs], ?_⟩
              rw [HaleTrace.Output.heap_load_at m hfit, readLE_prefix (n := 8) (by decide),
                hwf_m.2]
              change BitVec.ofNat 64 (wv.toNat % 4294967296) = _
              rw [ofNat_mod_4294967296_eq_band]
              simp [Term.eval, HaleNative.Spine.environment, hxs_j]
            · dsimp only [Option.bind_eq_bind, Option.bind, Option.pure_def, guard] at hr2
              obtain rfl := Option.some.inj hr2
              refine ⟨by simp [termBelowArg, hj_lt_xs], ?_⟩
              rw [HaleTrace.Output.heap_load_at m hfit, hwf_m.2, BitVec.ofNat_toNat,
                BitVec.setWidth_eq]
              simp [Term.eval, HaleNative.Spine.environment, hxs_j]
  obtain ⟨hcov, hcell⟩ := hload_spec
  let u' : Frame := { s with sites := s.sites ++ [some cell] }
  have hsites_pre : ∀ i < s.sites.length, u'.sites[i]? = s.sites[i]? :=
    fun i hi => List.getElem?_append_left hi
  have hlen_le : s.sites.length ≤ u'.sites.length := by simp [u']
  refine ⟨hk, hcov, ?_⟩
  refine {
    sitesLen := by simp [u', hinv.sitesLen]
    curLo := hinv.curLo
    localBound := hinv.localBound
    selfBound := hinv.selfBound
    copyBound := hinv.copyBound
    curHi := hinv.curHi
    curStop := hinv.curStop
    memPres := hinv.memPres
    xsLen := hinv.xsLen
    xsBase := hinv.xsBase
    argsOk := fun r c hr =>
      lift_cellMeaning (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
        ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) (hinv.argsOk r c hr)
    sitesOk := ?_
    blocksDisj := ?_
    writesOk := fun ent hent =>
      lift_writeHolds (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
        ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun _ _ _ _ _ => rfl) (hinv.writesOk ent hent)
    childArgs := hinv.childArgs
    childRes := ?_
    copiedRes := ?_
    scopesEq := hinv.scopesEq
    scopesRel := ?_
  }
  · intro i c hi
    change (s.sites ++ [some cell])[i]? = some (some c) at hi
    rw [List.getElem?_append] at hi
    split at hi
    · rename_i hlt
      have hne : i ≠ site := by rw [← hinv.sitesLen]; omega
      have ⟨hm1, hm2⟩ := hinv.sitesOk i c hi
      simp only [HaleTrace.Output.stepEnv, hne, ite_false]
      exact ⟨lift_cellMeaning (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
          ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) hm1,
        lift_cellMeaning (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
          ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) hm2⟩
    · rename_i hge
      cases hd_sub : i - s.sites.length with
      | succ _ => rw [hd_sub] at hi; simp at hi
      | zero =>
        have hieq : i = site := by rw [← hinv.sitesLen]; omega
        subst hieq
        rw [hd_sub] at hi
        simp only [List.getElem?_cons_zero, Option.some.injEq] at hi
        subst hi
        simp only [HaleTrace.Output.stepEnv, ite_true]
        rw [load_and_mask_eq m (a.eval (entrySp ctx.e) w env) hk]
        exact ⟨hcell, hcell⟩
  · intro id₁ sz₁ id₂ sz₂ h1 h2 hne
    have hnb : ∀ sz, cell ≠ .block id₁ sz ∧ cell ≠ .block id₂ sz := by
      intro sz
      cases baseCell <;> try (simp [readSlot] at hrs)
      · cases d <;> simp [readSlot] at hrs
        obtain ⟨_, _, hr1⟩ := bind_some_eq hrs
        obtain rfl := Option.some.inj hr1; simp
      · cases d with
        | zero =>
          simp only [readSlot, Option.bind_eq_bind, Option.pure_def] at hrs
          obtain ⟨_, _, hr1⟩ := bind_some_eq hrs
          obtain rfl := Option.some.inj hr1; simp
        | succ d1 =>
          simp only [readSlot, Option.bind_eq_bind, Option.pure_def] at hrs
          obtain ⟨_, _, hr1⟩ := bind_some_eq hrs
          obtain ⟨ic, _, hr2⟩ := bind_some_eq hr1
          cases ic
          · simp only [Bool.false_eq_true, ite_false] at hr2
            split at hr2
            · obtain rfl := Option.some.inj hr2; simp
            · split at hr2
              · obtain rfl := Option.some.inj hr2; simp
              · split at hr2
                · obtain rfl := Option.some.inj hr2; simp
                · obtain ⟨_, _, hr3⟩ := bind_some_eq hr2
                  obtain rfl := Option.some.inj hr3; simp
          · simp only [ite_true] at hr2
            obtain ⟨_, _, hr3⟩ := bind_some_eq hr2
            obtain rfl := Option.some.inj hr3; simp
    have hlt1 : id₁ < s.sites.length := by
      change (s.sites ++ [some cell])[id₁]? = _ at h1
      rw [List.getElem?_append] at h1
      split at h1
      · assumption
      · cases hd1 : id₁ - s.sites.length with
        | succ _ => rw [hd1] at h1; simp at h1
        | zero =>
          rw [hd1] at h1
          simp only [List.getElem?_cons_zero, Option.some.injEq] at h1
          exfalso; exact (hnb sz₁).1 h1
    have hlt2 : id₂ < s.sites.length := by
      change (s.sites ++ [some cell])[id₂]? = _ at h2
      rw [List.getElem?_append] at h2
      split at h2
      · assumption
      · cases hd2 : id₂ - s.sites.length with
        | succ _ => rw [hd2] at h2; simp at h2
        | zero =>
          rw [hd2] at h2
          simp only [List.getElem?_cons_zero, Option.some.injEq] at h2
          exfalso; exact (hnb sz₂).2 h2
    rw [hsites_pre id₁ hlt1] at h1
    rw [hsites_pre id₂ hlt2] at h2
    exact hinv.blocksDisj id₁ sz₁ id₂ sz₂ h1 h2 hne
  · intro hch
    obtain ⟨hhas, hins, hst_img, hdisj⟩ := hinv.childRes hch
    refine ⟨hhas, hins, hst_img, fun id sz hid => ?_⟩
    change (s.sites ++ [some cell])[id]? = _ at hid
    rw [List.getElem?_append] at hid
    split at hid
    · exact hdisj id sz hid
    · cases hd : id - s.sites.length with
      | succ _ => rw [hd] at hid; simp at hid
      | zero =>
        rw [hd] at hid
        simp only [List.getElem?_cons_zero, Option.some.injEq] at hid
        subst hid
        cases baseCell <;> try (simp [readSlot] at hrs)
        · cases d <;> simp [readSlot] at hrs
          obtain ⟨_, _, hr1⟩ := bind_some_eq hrs; cases hr1
        · cases d with
          | zero =>
            simp only [readSlot, Option.bind_eq_bind, Option.pure_def] at hrs
            obtain ⟨_, _, hr1⟩ := bind_some_eq hrs; cases hr1
          | succ _ =>
            simp only [readSlot, Option.bind_eq_bind, Option.pure_def] at hrs
            obtain ⟨_, _, hr1⟩ := bind_some_eq hrs
            obtain ⟨ic, _, hr2⟩ := bind_some_eq hr1
            cases ic
            · simp only [Bool.false_eq_true, ite_false] at hr2
              repeat' (split at hr2 <;> try cases hr2)
              obtain ⟨_, _, hr3⟩ := bind_some_eq hr2; cases hr3
            · simp only [ite_true] at hr2
              obtain ⟨_, _, hr3⟩ := bind_some_eq hr2; cases hr3
  · intro res hres
    obtain ⟨hmw, hrem, hins, hst_img, hdisj⟩ := hinv.copiedRes res hres
    refine ⟨hmw, hrem, hins, hst_img, fun id sz hid => ?_⟩
    change (s.sites ++ [some cell])[id]? = _ at hid
    rw [List.getElem?_append] at hid
    split at hid
    · exact hdisj id sz hid
    · cases hd : id - s.sites.length with
      | succ _ => rw [hd] at hid; simp at hid
      | zero =>
        rw [hd] at hid
        simp only [List.getElem?_cons_zero, Option.some.injEq] at hid
        subst hid
        cases baseCell <;> try (simp [readSlot] at hrs)
        · cases d <;> simp [readSlot] at hrs
          obtain ⟨_, _, hr1⟩ := bind_some_eq hrs; cases hr1
        · cases d with
          | zero =>
            simp only [readSlot, Option.bind_eq_bind, Option.pure_def] at hrs
            obtain ⟨_, _, hr1⟩ := bind_some_eq hrs; cases hr1
          | succ _ =>
            simp only [readSlot, Option.bind_eq_bind, Option.pure_def] at hrs
            obtain ⟨_, _, hr1⟩ := bind_some_eq hrs
            obtain ⟨ic, _, hr2⟩ := bind_some_eq hr1
            cases ic
            · simp only [Bool.false_eq_true, ite_false] at hr2
              repeat' (split at hr2 <;> try cases hr2)
              obtain ⟨_, _, hr3⟩ := bind_some_eq hr2; cases hr3
            · simp only [ite_true] at hr2
              obtain ⟨_, _, hr3⟩ := bind_some_eq hr2; cases hr3
  · refine hinv.scopesRel.imp ?_
    intro sc rt ⟨hlt, hsi, hor⟩
    have hlt_s : sc.1 < s.sites.length := by rwa [hinv.sitesLen]
    have hne : sc.1 ≠ site := by omega
    exact ⟨by omega, by rw [hsites_pre sc.1 hlt_s, hsi],
      by simp [HaleTrace.Output.stepEnv, hne, hor]⟩

private theorem put_guard_k4 {d : Nat} {wc : Cell}
    (hg : putCellOk 4 d wc = true) :
    ∃ tg, wc = .scalar (.lit tg) ∧ d = 0 ∧ tg < 2^32 := by
  unfold putCellOk at hg
  cases wc with
  | scalar expr =>
    cases expr with
    | lit tg =>
      have h' : d = 0 ∧ tg < 2^32 := by
        simpa [Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] using hg
      exact ⟨tg, rfl, h'.1, h'.2⟩
    | _ => simp at hg
  | _ => simp at hg

private theorem put_guard_k8_zero {wc : Cell}
    (hg : putCellOk 8 0 wc = true) :
    ∃ q qsz, wc = .block q qsz := by
  unfold putCellOk at hg
  cases wc with
  | block q qsz => exact ⟨q, qsz, rfl⟩
  | scalar expr => cases expr <;> simp at hg
  | _ => simp at hg

private theorem put_guard_k8_succ {d1 : Nat} {wc : Cell}
    (hg : putCellOk 8 (d1 + 1) wc = true) :
    wc = .result ∨ (∃ q qsz, wc = .block q qsz) ∨ (∃ expr, wc = .scalar expr) := by
  unfold putCellOk at hg
  cases wc with
  | result => exact Or.inl rfl
  | block q qsz => exact Or.inr (Or.inl ⟨q, qsz, rfl⟩)
  | scalar expr => exact Or.inr (Or.inr ⟨expr, rfl⟩)
  | _ => simp at hg

private theorem map_scalar_eq_some {o : Option Term} {c : Cell}
    (h : o.map Cell.scalar = some c) : ∃ e, o = some e ∧ c = .scalar e := by
  cases o with
  | none => cases h
  | some e => exact ⟨e, rfl, (Option.some.inj h).symm⟩

private theorem fieldAt_eq_val {m : HaleMemory.Bytes} {span : HaleMemory.Span}
    {p k v₁ v₂ : Nat} (h : HaleTrace.Output.FieldAt m span p k v₁) (hv : v₁ = v₂) :
    HaleTrace.Output.FieldAt m span p k v₂ :=
  hv ▸ h

theorem step_store_sound {capacity : Nat} {ctx : FrameCtx capacity}
    (hctx : ctx.Valid) {s u : Frame} {wit : FrameWit}
    {env : Env} {site : Nat} {w : Nat → Nat} {ast : ArenaState} {m : HaleMemory.Bytes}
    (hinv : FrameInv ctx s wit env site w ast m)
    {a v : Term} {k : Nat} {optC : Option Cell}
    (hst : step ctx.code ctx.inRow.tag ctx.fields s (.store a k v) = some (optC, u)) :
    (k = 4 ∨ k = 8) ∧
    HaleTrace.Output.Covers (HaleTrace.Output.SpanSet ctx.L.callerSpan)
      (a.eval (entrySp ctx.e) w env) k ∧
    (a.eval (entrySp ctx.e) w env).toNat + k ≤ 2^64 ∧
    FrameInv ctx { u with sites := u.sites ++ [optC] } wit
      env (site + 1) (fun j => if j = site then 8 else w j) ast
      (HaleMemory.replace m ⟨(a.eval (entrySp ctx.e) w env).toNat, k⟩
        (HaleMemory.octets (v.eval (entrySp ctx.e) w env).toNat)) := by
  simp only [step, Option.bind_eq_bind, Option.pure_def] at hst
  obtain ⟨_, hgk, h1⟩ := bind_some_eq hst
  have hk : k = 4 ∨ k = 8 := by
    simpa [Bool.or_eq_true, beq_iff_eq] using guard_eq_some hgk
  obtain ⟨u0, hput, h2⟩ := bind_some_eq h1
  obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj h2)
  unfold put at hput
  simp only [Option.bind_eq_bind, Option.pure_def] at hput
  obtain ⟨⟨bc, d⟩, haddr, hp1⟩ := bind_some_eq hput
  cases bc <;> try dsimp only at hp1 <;> try (cases hp1; done)
  rename_i id size
  obtain ⟨_, hg1, hp2⟩ := bind_some_eq hp1
  obtain ⟨_, hg2, hp3⟩ := bind_some_eq hp2
  obtain ⟨wc, hwc, hp4⟩ := bind_some_eq hp3
  obtain ⟨_, hg3, hp5⟩ := bind_some_eq hp4
  have hu0_eq : u0 = { s with writes := ((id, d), wc) :: s.writes } :=
    (Option.some.inj hp5).symm
  subst hu0_eq
  have hg1' := guard_eq_some hg1
  have hg2' := guard_eq_some hg2
  have hg3' := guard_eq_some hg3
  simp only [Bool.and_eq_true, Bool.or_eq_true, beq_iff_eq, bne_iff_ne,
    Option.isNone_iff_eq_none, decide_eq_true_eq] at hg1' hg2'
  rcases hg1' with ⟨⟨hdk_le, hd_align⟩, hlk_none⟩
  obtain ⟨baseVal, ⟨hvb_id, hbase_eq⟩, ha_ev⟩ := address_sound hinv haddr
  have hcurLo := hinv.curLo
  have hcStart := hctx.curStart
  have hcStop := hctx.layoutValid.callerStop
  have hcurStop := hinv.curStop
  have hk_pos : 0 < k := by rcases hk with rfl | rfl <;> decide
  have hblk_ins := hvb_id.2.2.2.2
  have hpk_cur : (HaleMemory.Span.mk (wit.blkAddr id + d) k).inside
      ⟨ctx.cur₀, ast.cur - ctx.cur₀⟩ := by
    simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hblk_ins ⊢; omega
  have hpk_caller : (HaleMemory.Span.mk (wit.blkAddr id + d) k).inside ctx.L.callerSpan := by
    simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hpk_cur hcStop hcurStop ⊢; omega
  have ha_eq : a.eval (entrySp ctx.e) w env = BitVec.ofNat 64 (wit.blkAddr id + d) := by
    rw [ha_ev, hbase_eq, ofNat_add_of_lt (by
      simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hpk_caller hcStop; omega)]
  have ha_nat : (a.eval (entrySp ctx.e) w env).toNat = wit.blkAddr id + d := by
    rw [ha_eq, BitVec.toNat_ofNat, Nat.mod_eq_of_lt (by
      simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hpk_caller hcStop; omega)]
  obtain ⟨hfit64, hcov_cal⟩ := covers_caller_span hctx.layoutValid hpk_caller
  rw [ha_eq] at *
  have hfit64' : (BitVec.ofNat 64 (wit.blkAddr id + d)).toNat + k ≤ 2^64 := hfit64
  generalize hm'_raw : HaleMemory.replace m ⟨(BitVec.ofNat 64 (wit.blkAddr id + d)).toNat, k⟩
      (HaleMemory.octets (v.eval (entrySp ctx.e) w env).toNat) = m'
  have hspan_eq : (⟨(BitVec.ofNat 64 (wit.blkAddr id + d)).toNat, k⟩ : HaleMemory.Span) =
      ⟨wit.blkAddr id + d, k⟩ := by
    rw [ha_nat]
  have hm'_def : m' = HaleMemory.replace m ⟨wit.blkAddr id + d, k⟩
      (HaleMemory.octets (v.eval (entrySp ctx.e) w env).toNat) := by
    rw [← hm'_raw, hspan_eq]
  let u' : Frame := { s with writes := ((id, d), wc) :: s.writes, sites := s.sites ++ [none] }
  have hu'_sites : u'.sites = s.sites ++ [none] := rfl
  have hsites_pre : ∀ i < s.sites.length, u'.sites[i]? = s.sites[i]? := by
    intro i hi; rw [hu'_sites]; exact List.getElem?_append_left hi
  have hlen_le : s.sites.length ≤ u'.sites.length := by rw [hu'_sites]; simp
  have hvb_u' : ValidBlock u' wit.blkAddr ctx.cur₀ ast.cur id size := by
    obtain ⟨hid, hsi, hpos, hlt, hins⟩ := hvb_id
    exact ⟨Nat.lt_of_lt_of_le hid hlen_le, by rw [hsites_pre id hid, hsi], hpos, hlt, hins⟩
  have hnew_write : WriteHolds u' wit ctx.cur₀ ast.cur m' ((id, d), wc) := by
    have hins_blk : (HaleMemory.Span.mk (wit.blkAddr id + d) k).inside ⟨wit.blkAddr id, size⟩ := by
      simp only [HaleMemory.Span.inside, HaleMemory.Span.stop]; omega
    rcases hk with rfl | rfl
    · -- k = 4
      obtain ⟨tg, rfl, rfl, htg_lt⟩ := put_guard_k4 hg3'
      dsimp only [putCell] at hwc
      have ⟨_, hv_ev⟩ := get_sound hinv hwc
      simp only [Term.eval] at hv_ev
      have hv_nat : (v.eval (entrySp ctx.e) w env).toNat = tg := by
        rw [hv_ev, BitVec.toNat_ofNat, Nat.mod_eq_of_lt (by omega)]
      refine ⟨size, hvb_u', by omega, htg_lt, ?_⟩
      rw [hm'_def, Nat.add_zero]
      exact fieldAt_eq_val
        (fieldAt_write m (span := ⟨wit.blkAddr id, size⟩)
          (p := wit.blkAddr id) (k := 4) (v := v.eval (entrySp ctx.e) w env)
          (by simpa [Nat.add_zero] using hins_blk) (Or.inl ⟨rfl, by omega⟩))
        hv_nat
    · -- k = 8
      dsimp only [putCell] at hwc
      cases d with
      | zero =>
        obtain ⟨q, qsz, rfl⟩ := put_guard_k8_zero hg3'
        have hsz8 : size = 8 := by
          rcases hg2' with (h4 | hne0) | h8
          · cases h4
          · exact absurd rfl hne0
          · exact h8
        have hv_get : s.get v = some (.block q qsz) := by
          cases hsg : s.get v with
          | none =>
            rw [hsg] at hwc; dsimp only at hwc
            obtain ⟨_, _, hce⟩ := map_scalar_eq_some hwc; cases hce
          | some cv =>
            rw [hsg] at hwc
            cases cv with
            | block _ _ => exact hwc
            | result => cases hwc
            | _ =>
              dsimp only at hwc
              obtain ⟨_, _, hce⟩ := map_scalar_eq_some hwc; cases hce
        obtain ⟨hvb_q, hv_ev⟩ := get_sound hinv hv_get
        have hvb_q' : ValidBlock u' wit.blkAddr ctx.cur₀ ast.cur q qsz := by
          obtain ⟨hidq, hsiq, hposq, hltq, hinsq⟩ := hvb_q
          exact ⟨Nat.lt_of_lt_of_le hidq hlen_le, by rw [hsites_pre q hidq, hsiq],
            hposq, hltq, hinsq⟩
        have hq_lt : wit.blkAddr q < 2^64 := by
          have hqpos := hvb_q.2.2.1
          have hqins := hvb_q.2.2.2.2
          simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hqins hcStop hcurStop; omega
        have hv_nat : (v.eval (entrySp ctx.e) w env).toNat = wit.blkAddr q := by
          rw [hv_ev, BitVec.toNat_ofNat, Nat.mod_eq_of_lt hq_lt]
        refine ⟨size, hvb_u', hsz8, hvb_q', ?_⟩
        rw [hm'_def, Nat.add_zero]
        exact fieldAt_eq_val
          (fieldAt_write m (span := ⟨wit.blkAddr id, 8⟩)
            (p := wit.blkAddr id) (k := 8) (v := v.eval (entrySp ctx.e) w env)
            (by subst hsz8; simpa [Nat.add_zero] using hins_blk) (Or.inr rfl))
          hv_nat
      | succ d1 =>
        have hd_ne : d1 + 1 ≠ 0 := by omega
        have hd_mod : (d1 + 1) % 8 = 4 := by
          rcases hd_align with h0 | hm4
          · omega
          · exact hm4
        rcases put_guard_k8_succ hg3' with rfl | ⟨q, qsz, rfl⟩ | ⟨expr, rfl⟩
        · -- `.result`
          have hv_get : s.get v = some .result := by
            cases hsg : s.get v with
            | none =>
              rw [hsg] at hwc; dsimp only at hwc
              obtain ⟨_, _, hce⟩ := map_scalar_eq_some hwc; cases hce
            | some cv =>
              rw [hsg] at hwc
              cases cv with
              | result => rfl
              | block _ _ => cases hwc
              | _ =>
                dsimp only at hwc
                obtain ⟨_, _, hce⟩ := map_scalar_eq_some hwc; cases hce
          obtain ⟨hch_t, hv_ev⟩ := get_sound hinv hv_get
          obtain ⟨_, hres_ins, hres_st, _⟩ := hinv.childRes hch_t
          have hres_lt : wit.resPtr < 2^64 :=
            hres_st.ptr_lt (by decide) (by
              simp only [HaleMemory.Span.inside, HaleMemory.Span.stop]
                at hres_ins hcStop hcurStop ⊢
              omega)
          have hv_nat : (v.eval (entrySp ctx.e) w env).toNat = wit.resPtr := by
            rw [hv_ev, BitVec.toNat_ofNat, Nat.mod_eq_of_lt hres_lt]
          refine ⟨size, hvb_u', hd_ne, hd_mod, hdk_le, hch_t, ?_⟩
          rw [hm'_def]
          exact fieldAt_eq_val
            (fieldAt_write m (span := ⟨wit.blkAddr id, size⟩)
              (p := wit.blkAddr id + (d1 + 1)) (k := 8) (v := v.eval (entrySp ctx.e) w env)
              hins_blk (Or.inr rfl))
            hv_nat
        · -- `.block q qsz`
          have hv_get : s.get v = some (.block q qsz) := by
            cases hsg : s.get v with
            | none =>
              rw [hsg] at hwc; dsimp only at hwc
              obtain ⟨_, _, hce⟩ := map_scalar_eq_some hwc; cases hce
            | some cv =>
              rw [hsg] at hwc
              cases cv with
              | block _ _ => exact hwc
              | result => cases hwc
              | _ =>
                dsimp only at hwc
                obtain ⟨_, _, hce⟩ := map_scalar_eq_some hwc; cases hce
          obtain ⟨hvb_q, hv_ev⟩ := get_sound hinv hv_get
          have hvb_q' : ValidBlock u' wit.blkAddr ctx.cur₀ ast.cur q qsz := by
            obtain ⟨hidq, hsiq, hposq, hltq, hinsq⟩ := hvb_q
            exact ⟨Nat.lt_of_lt_of_le hidq hlen_le, by rw [hsites_pre q hidq, hsiq],
              hposq, hltq, hinsq⟩
          have hq_lt : wit.blkAddr q < 2^64 := by
            have hqpos := hvb_q.2.2.1
            have hqins := hvb_q.2.2.2.2
            simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hqins hcStop hcurStop; omega
          have hv_nat : (v.eval (entrySp ctx.e) w env).toNat = wit.blkAddr q := by
            rw [hv_ev, BitVec.toNat_ofNat, Nat.mod_eq_of_lt hq_lt]
          refine ⟨size, hvb_u', hd_ne, hd_mod, hdk_le, hvb_q', ?_⟩
          rw [hm'_def]
          exact fieldAt_eq_val
            (fieldAt_write m (span := ⟨wit.blkAddr id, size⟩)
              (p := wit.blkAddr id + (d1 + 1)) (k := 8) (v := v.eval (entrySp ctx.e) w env)
              hins_blk (Or.inr rfl))
            hv_nat
        · -- `.scalar expr`
          have hsc_v : scalar s v = some expr := by
            cases hsg : s.get v with
            | none =>
              try rw [hsg] at hwc
              dsimp only at hwc
              obtain ⟨e', hsc, hce⟩ := map_scalar_eq_some hwc
              cases hce; exact hsc
            | some cv =>
              try rw [hsg] at hwc
              cases cv with
              | block _ _ | result => cases hwc
              | _ =>
                dsimp only at hwc
                obtain ⟨e', hsc, hce⟩ := map_scalar_eq_some hwc
                cases hce; exact hsc
          obtain ⟨hbel_e, hv_ev⟩ := scalar_sound hinv hsc_v
          refine ⟨size, hvb_u', hd_ne, hd_mod, hdk_le, hbel_e, ?_⟩
          rw [hm'_def]
          exact fieldAt_eq_val
            (fieldAt_write m (span := ⟨wit.blkAddr id, size⟩)
              (p := wit.blkAddr id + (d1 + 1)) (k := 8) (v := v.eval (entrySp ctx.e) w env)
              hins_blk (Or.inr rfl))
            (congrArg BitVec.toNat hv_ev)
  refine ⟨hk, hcov_cal, hfit64', ?_⟩
  change FrameInv ctx u' wit env (site + 1) (fun j => if j = site then 8 else w j) ast m'
  refine {
    sitesLen := by rw [hu'_sites]; simp [hinv.sitesLen]
    curLo := hinv.curLo
    localBound := by simp [u', hinv.localBound]
    selfBound := by simp [u', hinv.selfBound]
    copyBound := by simp [u', hinv.copyBound]
    curHi := hinv.curHi
    curStop := hinv.curStop
    memPres := by rw [hm'_def]; exact hinv.memPres.store _ hpk_cur
    xsLen := fun hmw => by
      have hw1 : wordCount u' = wordCount s := wordCount_eq_of_args_eq rfl
      have ht1 : u'.temporaries = s.temporaries := rfl
      rw [hw1, ht1]
      exact hinv.xsLen hmw
    xsBase := hinv.xsBase
    argsOk := fun r c hr =>
      lift_cellMeaning (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
        ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) (hinv.argsOk r c hr)
    sitesOk := ?_
    blocksDisj := ?_
    writesOk := ?_
    childArgs := hinv.childArgs
    childRes := ?_
    copiedRes := ?_
    scopesEq := hinv.scopesEq
    scopesRel := ?_
  }
  · intro i c hi
    rw [hu'_sites, List.getElem?_append] at hi
    split at hi
    · rename_i hlt
      have hne : i ≠ site := by rw [← hinv.sitesLen]; omega
      have ⟨hm1, hm2⟩ := hinv.sitesOk i c hi
      simp only [hne, ite_false]
      exact ⟨lift_cellMeaning (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
          ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) hm1,
        lift_cellMeaning (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
          ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) hm2⟩
    · cases hd_sub : i - s.sites.length with
      | succ _ => rw [hd_sub] at hi; simp at hi
      | zero => rw [hd_sub] at hi; simp at hi
  · intro id₁ sz₁ id₂ sz₂ h1 h2 hne
    rw [hu'_sites, List.getElem?_append] at h1 h2
    have hlt1 : id₁ < s.sites.length := by
      split at h1
      · assumption
      · cases hd1 : id₁ - s.sites.length <;> rw [hd1] at h1 <;> simp at h1
    have hlt2 : id₂ < s.sites.length := by
      split at h2
      · assumption
      · cases hd2 : id₂ - s.sites.length <;> rw [hd2] at h2 <;> simp at h2
    simp only [hlt1, hlt2, ite_true] at h1 h2
    exact hinv.blocksDisj id₁ sz₁ id₂ sz₂ h1 h2 hne
  · intro ent hent
    have hent' : ent = ((id, d), wc) ∨ ent ∈ s.writes := by
      simpa [u'] using hent
    rcases hent' with rfl | hold
    · exact hnew_write
    · rcases ent with ⟨⟨id', d'⟩, c'⟩
      have hne_key : (id', d') ≠ (id, d) := by
        intro heq
        rw [heq] at hold
        exact list_lookup_none_not_mem hlk_none hold
      have hw_old := hinv.writesOk ((id', d'), c') hold
      obtain ⟨sz', hvb', hbody'⟩ := hw_old
      have hvb_u'' : ValidBlock u' wit.blkAddr ctx.cur₀ ast.cur id' sz' := by
        obtain ⟨hid, hsi, hpos, hlt, hins⟩ := hvb'
        exact ⟨Nat.lt_of_lt_of_le hid hlen_le, by rw [hsites_pre id' hid, hsi],
          hpos, hlt, hins⟩
      refine ⟨sz', hvb_u'', ?_⟩
      have hdisj_blk : id' ≠ id →
          ∀ p' k', (HaleMemory.Span.mk p' k').inside ⟨wit.blkAddr id', sz'⟩ →
            (HaleMemory.Span.mk p' k').disjoint ⟨wit.blkAddr id + d, k⟩ := by
        intro hne_id p' k' hp'
        have hbd := hinv.blocksDisj id' sz' id size hvb'.2.1 hvb_id.2.1 hne_id
        simp only [HaleMemory.Span.disjoint, HaleMemory.Span.inside, HaleMemory.Span.stop]
          at hbd hp' ⊢
        omega
      have hsz_same : id' = id → sz' = size := by
        intro heq_id; subst heq_id
        have h1 := hvb'.2.1; rw [hvb_id.2.1] at h1
        cases Option.some.inj (Option.some.inj h1); rfl
      cases d' with
      | zero =>
        cases c' with
        | arena | scratch | wrapper | payload | child | copied => exact hbody'
        | result => exact absurd rfl hbody'.1
        | block q qsz =>
          obtain ⟨hsz8', hvbq, hf'⟩ := hbody'
          have hvbq' : ValidBlock u' wit.blkAddr ctx.cur₀ ast.cur q qsz :=
            ⟨Nat.lt_of_lt_of_le hvbq.1 hlen_le, by rw [hsites_pre q hvbq.1, hvbq.2.1],
              hvbq.2.2.1, hvbq.2.2.2.1, hvbq.2.2.2.2⟩
          have hne_id : id' ≠ id := by
            intro heq_id
            have hs8 := (hsz_same heq_id).symm.trans hsz8'
            have hne_d : d ≠ 0 := fun hd0 => hne_key (Prod.ext heq_id hd0.symm)
            rcases hd_align with hd0 | hm4
            · exact hne_d hd0
            · rcases hk with rfl | rfl
              · obtain ⟨_, _, hd0, _⟩ := put_guard_k4 hg3'
                exact hne_d hd0
              · omega
          refine ⟨hsz8', hvbq', ?_⟩
          rw [hm'_def]
          exact fieldAt_frame _ (hdisj_blk hne_id (wit.blkAddr id') 8
            (by subst hsz8'; simp [HaleMemory.Span.inside, HaleMemory.Span.stop])) hf'
        | scalar expr =>
          cases expr with
          | lit tg =>
            obtain ⟨h4', htg', hf'⟩ := hbody'
            refine ⟨h4', htg', ?_⟩
            rw [hm'_def]
            by_cases heq_id : id' = id
            · subst heq_id
              have hne_d : d ≠ 0 := fun hd0 => hne_key (Prod.ext rfl hd0.symm)
              have hm4 : d % 8 = 4 := hd_align.resolve_left hne_d
              have hdisj : (HaleMemory.Span.mk (wit.blkAddr id') 4).disjoint
                  ⟨wit.blkAddr id' + d, k⟩ := by
                simp only [HaleMemory.Span.disjoint, HaleMemory.Span.stop]; omega
              exact fieldAt_frame _ hdisj hf'
            · exact fieldAt_frame _ (hdisj_blk heq_id (wit.blkAddr id') 4
                (by simp only [HaleMemory.Span.inside, HaleMemory.Span.stop]; omega)) hf'
          | _ => exact absurd rfl hbody'.1
      | succ d1' =>
        have hdisj_d1 : d1' + 1 ≠ 0 → (d1' + 1) % 8 = 4 → d1' + 1 + 8 ≤ sz' →
            (HaleMemory.Span.mk (wit.blkAddr id' + (d1' + 1)) 8).disjoint
              ⟨wit.blkAddr id + d, k⟩ := by
          intro _ hm4' hfit'
          by_cases heq_id : id' = id
          · subst heq_id
            have hsz_eq := hsz_same rfl
            have hne_d : d1' + 1 ≠ d := fun hde => hne_key (Prod.ext rfl hde)
            rcases hd_align with hd0 | hm4
            · subst hd0
              have hk4 : k = 4 := by
                rcases hk with rfl | rfl
                · rfl
                · rcases hg2' with (h4 | hne0) | h8
                  · cases h4
                  · exact absurd rfl hne0
                  · omega
              subst hk4
              simp only [HaleMemory.Span.disjoint, HaleMemory.Span.stop]; omega
            · simp only [HaleMemory.Span.disjoint, HaleMemory.Span.stop]; omega
          · exact hdisj_blk heq_id (wit.blkAddr id' + (d1' + 1)) 8
              (by simp only [HaleMemory.Span.inside, HaleMemory.Span.stop]; omega)
        cases c' with
        | arena | scratch | wrapper | payload | child | copied => exact hbody'
        | result =>
          obtain ⟨hne', hm4', hfit', hch', hf'⟩ := hbody'
          refine ⟨hne', hm4', hfit', hch', ?_⟩
          rw [hm'_def]
          exact fieldAt_frame _ (hdisj_d1 hne' hm4' hfit') hf'
        | block q qsz =>
          obtain ⟨hne', hm4', hfit', hvbq, hf'⟩ := hbody'
          have hvbq' : ValidBlock u' wit.blkAddr ctx.cur₀ ast.cur q qsz :=
            ⟨Nat.lt_of_lt_of_le hvbq.1 hlen_le, by rw [hsites_pre q hvbq.1, hvbq.2.1],
              hvbq.2.2.1, hvbq.2.2.2.1, hvbq.2.2.2.2⟩
          refine ⟨hne', hm4', hfit', hvbq', ?_⟩
          rw [hm'_def]
          exact fieldAt_frame _ (hdisj_d1 hne' hm4' hfit') hf'
        | scalar expr =>
          obtain ⟨hne', hm4', hfit', hbel', hf'⟩ := hbody'
          refine ⟨hne', hm4', hfit', hbel', ?_⟩
          rw [hm'_def]
          exact fieldAt_frame _ (hdisj_d1 hne' hm4' hfit') hf'
  · intro hch
    obtain ⟨hhas, hins, hst_img, hdisj⟩ := hinv.childRes hch
    have hdisj_id := hdisj id size hvb_id.2.1
    have hdisj_pk : wit.resSpan.disjoint ⟨wit.blkAddr id + d, k⟩ := by
      have hsym := hdisj_id.symm
      simp only [HaleMemory.Span.disjoint, HaleMemory.Span.stop] at hsym ⊢; omega
    refine ⟨hhas, hins, ?_, fun id1 sz1 hid1 => ?_⟩
    · rw [hm'_def]; exact storedImage_frame _ hdisj_pk hst_img
    · rw [hu'_sites, List.getElem?_append] at hid1
      split at hid1
      · exact hdisj id1 sz1 hid1
      · cases hd1 : id1 - s.sites.length <;> rw [hd1] at hid1 <;> simp at hid1
  · intro res hres
    obtain ⟨hmw, hrem, hins, hst_img, hdisj⟩ := hinv.copiedRes res hres
    have hdisj_id := hdisj id size hvb_id.2.1
    have hdisj_pk : wit.cpSpan.disjoint ⟨wit.blkAddr id + d, k⟩ := by
      have hsym := hdisj_id.symm
      simp only [HaleMemory.Span.disjoint, HaleMemory.Span.stop] at hsym ⊢; omega
    refine ⟨hmw, hrem, hins, ?_, fun id1 sz1 hid1 => ?_⟩
    · rw [hm'_def]; exact storedImage_frame _ hdisj_pk hst_img
    · rw [hu'_sites, List.getElem?_append] at hid1
      split at hid1
      · exact hdisj id1 sz1 hid1
      · cases hd1 : id1 - s.sites.length <;> rw [hd1] at hid1 <;> simp at hid1
  · refine hinv.scopesRel.imp ?_
    intro sc rt ⟨hlt, hsi, hor⟩
    have hlt_s : sc.1 < s.sites.length := by rwa [hinv.sitesLen]
    exact ⟨by omega, by rw [hsites_pre sc.1 hlt_s, hsi], hor⟩

private theorem mapM_get_sound {capacity : Nat} {ctx : FrameCtx capacity}
    {s : Frame} {wit : FrameWit} {env : Env} {site : Nat} {w : Nat → Nat}
    {ast : ArenaState} {m : HaleMemory.Bytes}
    (hinv : FrameInv ctx s wit env site w ast m) :
    ∀ {ts : List Term} {cs : List Cell},
      ts.mapM s.get = some cs →
      ts.length = cs.length ∧
      Forall2
        (fun t c => CellMeaning ctx s wit ast.cur (t.eval (entrySp ctx.e) w env) c)
        ts cs
  | [], cs, h => by
    have : cs = [] := by simpa using h.symm
    subst this; exact ⟨rfl, .nil⟩
  | t :: ts, cs, h => by
    simp only [List.mapM_cons, bind, Option.bind_eq_bind, pure, Option.pure_def] at h
    obtain ⟨c, hc, h1⟩ := bind_some_eq h
    obtain ⟨cs', hcs, h2⟩ := bind_some_eq h1
    obtain rfl := Option.some.inj h2
    obtain ⟨hlen, hrel⟩ := mapM_get_sound hinv hcs
    exact ⟨by simp [hlen], .cons (get_sound hinv hc) hrel⟩

private theorem mapM_scalar_sound {capacity : Nat} {ctx : FrameCtx capacity}
    {s : Frame} {wit : FrameWit} {env : Env} {site : Nat} {w : Nat → Nat}
    {ast : ArenaState} {m : HaleMemory.Bytes}
    (hinv : FrameInv ctx s wit env site w ast m) :
    ∀ {ts us : List Term},
      ts.mapM (scalar s) = some us →
      ts.length = us.length ∧
      (∀ u ∈ us, termBelowArg wit.xs.length u = true) ∧
      ts.map (Term.eval (entrySp ctx.e) w env) =
        us.map (Term.eval 128 (fun _ => 8) (HaleNative.Spine.environment wit.xs))
  | [], us, h => by
    have : us = [] := by simpa using h.symm
    subst this; exact ⟨rfl, fun _ h => by simp at h, rfl⟩
  | t :: ts, us, h => by
    simp only [List.mapM_cons, bind, Option.bind_eq_bind, pure, Option.pure_def] at h
    obtain ⟨u, hu, h1⟩ := bind_some_eq h
    obtain ⟨us', hus, h2⟩ := bind_some_eq h1
    obtain rfl := Option.some.inj h2
    obtain ⟨hbu, heu⟩ := scalar_sound hinv hu
    obtain ⟨hlen, hbus, heus⟩ := mapM_scalar_sound hinv hus
    refine ⟨by simp [hlen], ?_, by simp [heu, heus]⟩
    intro x hx
    rcases List.mem_cons.mp hx with rfl | hmem
    · exact hbu
    · exact hbus x hmem

theorem call_role_sound {capacity : Nat} {ctx : FrameCtx capacity}
    (hctx : ctx.Valid) {s u : Frame} {wit : FrameWit}
    {env : Env} {site : Nat} {w : Nat → Nat} {ast : ArenaState} {m : HaleMemory.Bytes}
    (hinv : FrameInv ctx s wit env site w ast m)
    {fn : Int} {role : HaleNative.Spine.Role} {all : List Term}
    {optC : Option Cell} {nextCtrl : Control}
    (hrole : ctx.e.roles.lookup fn = some role)
    (hbranch : (do
      let args := all.take role.arity
      let vs ← args.mapM s.get
      match role, vs with
      | .alloc, [.arena, .scalar (.lit n), .scalar (.lit align)] =>
        guard (align == 16 && 0 < n && n < 2^32)
        return (some (.block s.sites.length n), { s with allocated := s.allocated + (15 + n) })
      | .create, [.arena] =>
        return (some .scratch, { s with scopes := (s.sites.length, false) :: s.scopes })
      | .create, [.scratch] =>
        let [.result j] := args | none
        let (k, true) :: _ := s.scopes | none
        guard (j == k)
        return (some .scratch, { s with scopes := (s.sites.length, true) :: s.scopes })
      | .set, [.arena] =>
        let (j, false) :: rest := s.scopes | none
        return (none, { s with scopes := (j, true) :: rest })
      | .release, [.scratch] =>
        let [.result j] := args | none
        let (k, active) :: rest := s.scopes | none
        guard (j == k)
        guard (active || (k + 1 == s.sites.length && rest.head?.any Prod.snd))
        return (none, { s with scopes := rest })
      | _, _ => none) = some (optC, u))
    (hu_alloc : u.allocated ≤ ctx.allocBound)
    (hcont : ∀ env' ast' m' wit',
      wit'.xs = wit.xs →
      FrameInv ctx { u with sites := u.sites ++ [optC] } wit' env' (site + 1)
        (fun j => if j = site then 8 else w j) ast' m' →
      ExecProg ctx.L ctx.e ctx.entryScopes nextCtrl env' (site + 1)
        (fun j => if j = site then 8 else w j) ast' m' (FramePost ctx)) :
    ExecProg ctx.L ctx.e ctx.entryScopes (.onEvent (.call fn all []) nextCtrl)
      env site w ast m (FramePost ctx) := by
  simp only [Option.bind_eq_bind, Option.pure_def] at hbranch
  obtain ⟨vs, hvs, hb1⟩ := bind_some_eq hbranch
  obtain ⟨harg_len, harg_rel⟩ := mapM_get_sound hinv hvs
  clear hvs
  cases role with
  | alloc =>
    dsimp only [HaleNative.Spine.Role.arity] at harg_len harg_rel hb1
    cases vs with | nil => try dsimp only at hb1; cases hb1 | cons v0 tl0 =>
    cases v0 <;> try dsimp only at hb1 <;> try (cases hb1; done)
    cases tl0 with | nil => try dsimp only at hb1; cases hb1 | cons v1 tl1 =>
    cases v1 <;> try dsimp only at hb1 <;> try (cases hb1; done)
    rename_i e1; cases e1 <;> try dsimp only at hb1 <;> try (cases hb1; done)
    rename_i n
    cases tl1 with | nil => try dsimp only at hb1; cases hb1 | cons v2 tl2 =>
    cases v2 <;> try dsimp only at hb1 <;> try (cases hb1; done)
    rename_i e2; cases e2 <;> try dsimp only at hb1 <;> try (cases hb1; done)
    rename_i align
    cases tl2 with | cons _ _ => try dsimp only at hb1; cases hb1 | nil =>
    try dsimp only at hb1
    obtain ⟨_, hgn, hb2⟩ := bind_some_eq hb1
    obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hb2)
    have hn_bounds : (align = 16 ∧ 0 < n) ∧ n < 2^32 := by
      simpa [Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] using guard_eq_some hgn
    rcases hn_bounds with ⟨⟨rfl, hn_pos⟩, hn_lt⟩
    cases all with | nil => simp at harg_len | cons t0 all1 =>
    cases all1 with | nil => simp at harg_len | cons t1 all2 =>
    cases all2 with | nil => simp at harg_len | cons t2 restAll =>
    dsimp only [List.take] at harg_rel
    cases harg_rel with
    | cons hm0 hrel1 =>
      cases hrel1 with
      | cons hm1 hrel2 =>
        cases hrel2 with
        | cons hm2 hrel3 =>
          cases hrel3
          have hlen3 : 3 ≤ (t0 :: t1 :: t2 :: restAll).length := by simp
          have ha0 : (t0 :: t1 :: t2 :: restAll)[0]! = t0 := rfl
          have ha1 : (t0 :: t1 :: t2 :: restAll)[1]! = t1 := rfl
          have ha2 : (t0 :: t1 :: t2 :: restAll)[2]! = t2 := rfl
          have ht0_ev : t0.eval (entrySp ctx.e) w env = ctx.L.callerHandle := hm0
          have ht1_ev : (t1.eval (entrySp ctx.e) w env).toNat = n := by
            rw [hm1.2]; simp only [Term.eval, BitVec.toNat_ofNat]
            exact Nat.mod_eq_of_lt (by omega)
          have ht2_ev : t2.eval (entrySp ctx.e) w env = 16#64 := hm2.2
          have hself_le : wit.subSelfUsed ≤ ctx.subSelfCap := by
            have := hinv.selfBound; split at this <;> omega
          have hcopy_le : wit.subCopyUsed ≤ ctx.subCopyCap := by
            have := hinv.copyBound; split at this <;> omega
          have hfit_stop : ast.cur + 15 +
              ((t0 :: t1 :: t2 :: restAll)[1]!.eval (entrySp ctx.e) w env).toNat ≤
              ctx.L.callerSpan.stop := by
            change ast.cur + 15 + (t1.eval (entrySp ctx.e) w env).toNat ≤ ctx.L.callerSpan.stop
            rw [ht1_ev]
            have h1 := hctx.curFit
            have h2 := hinv.localBound
            have h3 := hinv.curHi
            dsimp only at hu_alloc
            omega
          refine .onAlloc hrole hlen3 ht0_ev
            (by change 0 < (t1.eval (entrySp ctx.e) w env).toNat; rw [ht1_ev]; exact hn_pos)
            (by change (t1.eval (entrySp ctx.e) w env).toNat < 2^32; rw [ht1_ev]; exact hn_lt)
            ht2_ev hfit_stop ?_
          intro p cur' hp_lo hp_al hp_hi hcur'_hi
          change p + (t1.eval (entrySp ctx.e) w env).toNat ≤ cur' at hp_hi
          change cur' ≤ ast.cur + 15 + (t1.eval (entrySp ctx.e) w env).toNat at hcur'_hi
          rw [ht1_ev] at hp_hi hcur'_hi
          have hfit_n : ast.cur + 15 + n ≤ ctx.L.callerSpan.stop := by
            change ast.cur + 15 + (t1.eval (entrySp ctx.e) w env).toNat ≤
              ctx.L.callerSpan.stop at hfit_stop
            rwa [ht1_ev] at hfit_stop
          have hlo := hinv.curLo
          let wit' : FrameWit :=
            { wit with
                blkAddr := fun id => if id = s.sites.length then p else wit.blkAddr id
                localUsed := wit.localUsed + (cur' - ast.cur) }
          let u' : Frame :=
            { s with allocated := s.allocated + (15 + n),
                     sites := s.sites ++ [some (.block s.sites.length n)] }
          have hsites_pre : ∀ i < s.sites.length, u'.sites[i]? = s.sites[i]? :=
            fun i hi => List.getElem?_append_left hi
          have hlen_le : s.sites.length ≤ u'.sites.length := by simp [u']
          have hblk_pre : ∀ id < s.sites.length, wit'.blkAddr id = wit.blkAddr id := by
            intro id hid; dsimp only [wit']; rw [ite_eq_right (by omega)]
          have hcur_le : ast.cur ≤ cur' := by omega
          have hvb_new : ValidBlock u' wit'.blkAddr ctx.cur₀ cur' s.sites.length n := by
            refine ⟨by simp [u'], ?_, hn_pos, hn_lt, ?_⟩
            · change (s.sites ++ [some (.block s.sites.length n)])[s.sites.length]? = _
              rw [List.getElem?_append_right (Nat.le_refl _), Nat.sub_self]; rfl
            · dsimp only [wit']; rw [ite_eq_left rfl]
              simp only [HaleMemory.Span.inside, HaleMemory.Span.stop]; omega
          apply hcont _ _ _ wit' rfl
          refine {
            sitesLen := by simp [u', hinv.sitesLen]
            curLo := by dsimp only; exact Nat.le_trans hinv.curLo hcur_le
            localBound := by dsimp only [wit', u']; have := hinv.localBound; omega
            selfBound := hinv.selfBound
            copyBound := hinv.copyBound
            curHi := by dsimp only [wit']; have := hinv.curHi; omega
            curStop := by dsimp only; omega
            memPres := hinv.memPres.trans_sub (PreservedOutside.refl m ast.cur cur')
              ⟨Nat.le_refl _, hcur_le, hinv.curLo, Nat.le_refl _⟩
            xsLen := hinv.xsLen
            xsBase := hinv.xsBase
            argsOk := fun r c hr =>
              lift_cellMeaning hcur_le hsites_pre hlen_le hblk_pre ⟨[], (List.append_nil _).symm⟩
                (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) (hinv.argsOk r c hr)
            sitesOk := ?_
            blocksDisj := ?_
            writesOk := fun ent hent =>
              lift_writeHolds hcur_le hsites_pre hlen_le hblk_pre ⟨[], (List.append_nil _).symm⟩
                (fun h => ⟨h, rfl⟩) (fun _ _ _ _ _ => rfl) (hinv.writesOk ent hent)
            childArgs := hinv.childArgs
            childRes := ?_
            copiedRes := ?_
            scopesEq := hinv.scopesEq
            scopesRel := ?_
          }
          · intro i c hi
            change (s.sites ++ [some (.block s.sites.length n)])[i]? = some (some c) at hi
            rw [List.getElem?_append] at hi
            split at hi
            · rename_i hlt
              have hne : i ≠ site := by rw [← hinv.sitesLen]; omega
              have ⟨hm1, hm2⟩ := hinv.sitesOk i c hi
              simp only [HaleTrace.Output.stepEnv, hne, ite_false]
              exact ⟨lift_cellMeaning hcur_le hsites_pre hlen_le hblk_pre ⟨[], (List.append_nil _).symm⟩
                  (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) hm1,
                lift_cellMeaning hcur_le hsites_pre hlen_le hblk_pre ⟨[], (List.append_nil _).symm⟩
                  (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) hm2⟩
            · cases hd_sub : i - s.sites.length with
              | succ _ => rw [hd_sub] at hi; simp at hi
              | zero =>
                have hieq : i = site := by rw [← hinv.sitesLen]; omega
                subst hieq
                rw [hd_sub] at hi
                simp only [List.getElem?_cons_zero, Option.some.injEq] at hi
                subst hi
                simp only [HaleTrace.Output.stepEnv, ite_true, mask_eight]
                have hcm : CellMeaning ctx u' wit' cur' (BitVec.ofNat 64 p)
                    (.block s.sites.length n) := by
                  refine ⟨hvb_new, ?_⟩
                  dsimp only [wit']; rw [ite_eq_left rfl]
                exact ⟨hcm, hcm⟩
          · intro id₁ sz₁ id₂ sz₂ h1 h2 hne
            change (s.sites ++ [some (.block s.sites.length n)])[id₁]? = _ at h1
            change (s.sites ++ [some (.block s.sites.length n)])[id₂]? = _ at h2
            rw [List.getElem?_append] at h1 h2
            split at h1 <;> split at h2
            · rename_i hlt1 hlt2
              rw [hblk_pre id₁ hlt1, hblk_pre id₂ hlt2]
              exact hinv.blocksDisj id₁ sz₁ id₂ sz₂ h1 h2 hne
            · rename_i hlt1 hge2
              cases hd2 : id₂ - s.sites.length with
              | succ _ => rw [hd2] at h2; simp at h2
              | zero =>
                rw [hd2] at h2
                simp only [List.getElem?_cons_zero, Option.some.injEq, Cell.block.injEq] at h2
                rcases h2 with ⟨_, rfl⟩
                have heq2 : id₂ = s.sites.length := by omega
                subst heq2
                have ⟨hvb1, _⟩ := (hinv.sitesOk id₁ (.block id₁ sz₁) h1).2
                have hins1 := hvb1.2.2.2.2
                rw [hblk_pre id₁ hlt1]
                dsimp only [wit']; rw [ite_eq_left rfl]
                simp only [HaleMemory.Span.disjoint, HaleMemory.Span.inside,
                  HaleMemory.Span.stop] at hins1 ⊢
                omega
            · rename_i hge1 hlt2
              cases hd1 : id₁ - s.sites.length with
              | succ _ => rw [hd1] at h1; simp at h1
              | zero =>
                rw [hd1] at h1
                simp only [List.getElem?_cons_zero, Option.some.injEq, Cell.block.injEq] at h1
                rcases h1 with ⟨_, rfl⟩
                have heq1 : id₁ = s.sites.length := by omega
                subst heq1
                have ⟨hvb2, _⟩ := (hinv.sitesOk id₂ (.block id₂ sz₂) h2).2
                have hins2 := hvb2.2.2.2.2
                rw [hblk_pre id₂ hlt2]
                dsimp only [wit']; rw [ite_eq_left rfl]
                simp only [HaleMemory.Span.disjoint, HaleMemory.Span.inside,
                  HaleMemory.Span.stop] at hins2 ⊢
                omega
            · rename_i hge1 hge2
              cases hd1 : id₁ - s.sites.length with
              | succ _ => rw [hd1] at h1; simp at h1
              | zero =>
                cases hd2 : id₂ - s.sites.length with
                | succ _ => rw [hd2] at h2; simp at h2
                | zero => exfalso; apply hne; omega
          · intro hch
            obtain ⟨hhas, hins, hst_img, hdisj⟩ := hinv.childRes hch
            refine ⟨hhas, ?_, hst_img, fun id sz hid => ?_⟩
            · dsimp only [wit']
              simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hins ⊢; omega
            · change (s.sites ++ [some (.block s.sites.length n)])[id]? = _ at hid
              rw [List.getElem?_append] at hid
              split at hid
              · rename_i hlt; rw [hblk_pre id hlt]; dsimp only [wit']; exact hdisj id sz hid
              · cases hd : id - s.sites.length with
                | succ _ => rw [hd] at hid; simp at hid
                | zero =>
                  rw [hd] at hid
                  simp only [List.getElem?_cons_zero, Option.some.injEq, Cell.block.injEq] at hid
                  rcases hid with ⟨_, rfl⟩
                  have heq : id = s.sites.length := by omega
                  subst heq
                  dsimp only [wit']; rw [ite_eq_left rfl]
                  simp only [HaleMemory.Span.disjoint, HaleMemory.Span.inside,
                    HaleMemory.Span.stop] at hins ⊢
                  omega
          · intro res hres
            obtain ⟨hmw, hrem, hins, hst_img, hdisj⟩ := hinv.copiedRes res hres
            refine ⟨hmw, hrem, ?_, hst_img, fun id sz hid => ?_⟩
            · dsimp only [wit']
              simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hins ⊢; omega
            · change (s.sites ++ [some (.block s.sites.length n)])[id]? = _ at hid
              rw [List.getElem?_append] at hid
              split at hid
              · rename_i hlt; rw [hblk_pre id hlt]; dsimp only [wit']; exact hdisj id sz hid
              · cases hd : id - s.sites.length with
                | succ _ => rw [hd] at hid; simp at hid
                | zero =>
                  rw [hd] at hid
                  simp only [List.getElem?_cons_zero, Option.some.injEq, Cell.block.injEq] at hid
                  rcases hid with ⟨_, rfl⟩
                  have heq : id = s.sites.length := by omega
                  subst heq
                  dsimp only [wit']; rw [ite_eq_left rfl]
                  simp only [HaleMemory.Span.disjoint, HaleMemory.Span.inside,
                    HaleMemory.Span.stop] at hins ⊢
                  omega
          · refine hinv.scopesRel.imp ?_
            intro sc rt ⟨hlt, hsi, hor⟩
            have hlt_s : sc.1 < s.sites.length := by rwa [hinv.sitesLen]
            have hne : sc.1 ≠ site := by omega
            exact ⟨by omega, by rw [hsites_pre sc.1 hlt_s, hsi],
              by simp [HaleTrace.Output.stepEnv, hne, hor]⟩
  | create =>
    dsimp only [HaleNative.Spine.Role.arity] at harg_len harg_rel hb1
    cases vs with | nil => try dsimp only at hb1; cases hb1 | cons v0 tl0 =>
    cases all with | nil => simp at harg_len | cons t0 restAll =>
    dsimp only [List.take] at harg_rel hb1
    have hlen1 : 1 ≤ (t0 :: restAll).length := by simp
    have ha0 : (t0 :: restAll)[0]! = t0 := rfl
    cases v0 <;> try dsimp only at hb1 <;> try (cases hb1; done)
    · -- `.arena`
      cases tl0 with | cons _ _ => try dsimp only at hb1; cases hb1 | nil =>
      cases harg_rel with
      | cons hm0 hrel1 =>
        cases hrel1
        obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hb1)
        refine .onCreate hrole hlen1 (Or.inl (by rwa [ha0])) ?_
        intro subH
        let wit' : FrameWit := { wit with localScopes := (ast.nextId, subH) :: wit.localScopes }
        let u' : Frame :=
          { s with scopes := (s.sites.length, false) :: s.scopes,
                   sites := s.sites ++ [some .scratch] }
        have hsites_pre : ∀ i < s.sites.length, u'.sites[i]? = s.sites[i]? :=
          fun i hi => List.getElem?_append_left hi
        have hlen_le : s.sites.length ≤ u'.sites.length := by simp [u']
        apply hcont _ _ _ wit' rfl
        refine {
          sitesLen := by simp [u', hinv.sitesLen]
          curLo := hinv.curLo
          localBound := hinv.localBound
          selfBound := hinv.selfBound
          copyBound := hinv.copyBound
          curHi := hinv.curHi
          curStop := hinv.curStop
          memPres := hinv.memPres
          xsLen := hinv.xsLen
          xsBase := hinv.xsBase
          argsOk := fun r c hr =>
            lift_cellMeaning (wit := wit) (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
              ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) (hinv.argsOk r c hr)
          sitesOk := ?_
          blocksDisj := ?_
          writesOk := fun ent hent =>
            lift_writeHolds (wit := wit) (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
              ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun _ _ _ _ _ => rfl) (hinv.writesOk ent hent)
          childArgs := hinv.childArgs
          childRes := ?_
          copiedRes := ?_
          scopesEq := by simp [wit', hinv.scopesEq]
          scopesRel := ?_
        }
        · intro i c hi
          change (s.sites ++ [some .scratch])[i]? = some (some c) at hi
          rw [List.getElem?_append] at hi
          split at hi
          · rename_i hlt
            have hne : i ≠ site := by rw [← hinv.sitesLen]; omega
            have ⟨hm1, hm2⟩ := hinv.sitesOk i c hi
            simp only [HaleTrace.Output.stepEnv, hne, ite_false]
            exact ⟨lift_cellMeaning (wit := wit) (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
                ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) hm1,
              lift_cellMeaning (wit := wit) (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
                ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) hm2⟩
          · cases hd_sub : i - s.sites.length with
            | succ _ => rw [hd_sub] at hi; simp at hi
            | zero =>
              rw [hd_sub] at hi
              simp only [List.getElem?_cons_zero, Option.some.injEq] at hi
              subst hi
              exact ⟨trivial, trivial⟩
        · intro id₁ sz₁ id₂ sz₂ h1 h2 hne
          change (s.sites ++ [some .scratch])[id₁]? = _ at h1
          change (s.sites ++ [some .scratch])[id₂]? = _ at h2
          rw [List.getElem?_append] at h1 h2
          have hlt1 : id₁ < s.sites.length := by
            split at h1
            · assumption
            · cases hd1 : id₁ - s.sites.length <;> rw [hd1] at h1 <;> simp at h1
          have hlt2 : id₂ < s.sites.length := by
            split at h2
            · assumption
            · cases hd2 : id₂ - s.sites.length <;> rw [hd2] at h2 <;> simp at h2
          simp only [hlt1, hlt2, ite_true] at h1 h2
          exact hinv.blocksDisj id₁ sz₁ id₂ sz₂ h1 h2 hne
        · intro hch
          obtain ⟨hhas, hins, hst_img, hdisj⟩ := hinv.childRes hch
          refine ⟨hhas, hins, hst_img, fun id sz hid => ?_⟩
          change (s.sites ++ [some .scratch])[id]? = _ at hid
          rw [List.getElem?_append] at hid
          split at hid
          · exact hdisj id sz hid
          · cases hd : id - s.sites.length <;> rw [hd] at hid <;> simp at hid
        · intro res hres
          obtain ⟨hmw, hrem, hins, hst_img, hdisj⟩ := hinv.copiedRes res hres
          refine ⟨hmw, hrem, hins, hst_img, fun id sz hid => ?_⟩
          change (s.sites ++ [some .scratch])[id]? = _ at hid
          rw [List.getElem?_append] at hid
          split at hid
          · exact hdisj id sz hid
          · cases hd : id - s.sites.length <;> rw [hd] at hid <;> simp at hid
        · refine .cons ⟨by rw [hinv.sitesLen]; omega, ?_, ?_⟩ (hinv.scopesRel.imp ?_)
          · change (s.sites ++ [some .scratch])[s.sites.length]? = _
            rw [List.getElem?_append_right (Nat.le_refl _), Nat.sub_self]; rfl
          · simp [HaleTrace.Output.stepEnv, hinv.sitesLen]
          · intro sc rt ⟨hlt, hsi, hor⟩
            have hlt_s : sc.1 < s.sites.length := by rwa [hinv.sitesLen]
            have hne : sc.1 ≠ site := by omega
            exact ⟨by omega, by rw [hsites_pre sc.1 hlt_s, hsi],
              by simp [HaleTrace.Output.stepEnv, hne, hor]⟩
    · -- `.scratch`
      cases tl0 with | cons _ _ => try dsimp only at hb1; cases hb1 | nil =>
      cases harg_rel with
      | cons hm0 hrel1 =>
        cases hrel1
        cases t0 <;> try dsimp only at hb1 <;> try (cases hb1; done)
        rename_i j
        cases hsc : s.scopes with
        | nil => try rw [hsc] at hb1; try dsimp only at hb1; cases hb1
        | cons topSc restSc =>
          try rw [hsc] at hb1
          rcases topSc with ⟨k, act⟩
          cases act with
          | false => try dsimp only at hb1; cases hb1
          | true =>
            try dsimp only at hb1
            obtain ⟨_, hgjk, hb2⟩ := bind_some_eq hb1
            have hjk : j = k := by simpa [beq_iff_eq] using guard_eq_some hgjk
            subst hjk
            obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hb2)
            have hrel_sc := hinv.scopesRel
            rw [hsc] at hrel_sc
            obtain ⟨⟨topId, topH⟩, restRt, hls_eq, hhead, htail⟩ := forall2_cons_inv hrel_sc
            refine .onCreate hrole hlen1 (Or.inr ⟨topId, topH, restRt ++ ctx.entryScopes,
              by simpa [hls_eq] using hinv.scopesEq, by rw [ha0]; exact hhead.2.2⟩) ?_
            intro subH
            let wit' : FrameWit :=
              { wit with localScopes := (ast.nextId, subH) :: (topId, topH) :: restRt }
            let u' : Frame :=
              { s with scopes := (s.sites.length, true) :: (j, true) :: restSc,
                       sites := s.sites ++ [some .scratch] }
            have hsites_pre : ∀ i < s.sites.length, u'.sites[i]? = s.sites[i]? :=
              fun i hi => List.getElem?_append_left hi
            have hlen_le : s.sites.length ≤ u'.sites.length := by simp [u']
            apply hcont _ _ _ wit' rfl
            refine {
              sitesLen := by simp [u', hinv.sitesLen]
              curLo := hinv.curLo
              localBound := hinv.localBound
              selfBound := hinv.selfBound
              copyBound := hinv.copyBound
              curHi := hinv.curHi
              curStop := hinv.curStop
              memPres := hinv.memPres
              xsLen := hinv.xsLen
              xsBase := hinv.xsBase
              argsOk := fun r c hr =>
                lift_cellMeaning (wit := wit) (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
                  ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) (hinv.argsOk r c hr)
              sitesOk := ?_
              blocksDisj := ?_
              writesOk := fun ent hent =>
                lift_writeHolds (wit := wit) (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
                  ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun _ _ _ _ _ => rfl)
                  (hinv.writesOk ent hent)
              childArgs := hinv.childArgs
              childRes := ?_
              copiedRes := ?_
              scopesEq := by simp [wit', hinv.scopesEq, hls_eq]
              scopesRel := ?_
            }
            · intro i c hi
              change (s.sites ++ [some .scratch])[i]? = some (some c) at hi
              rw [List.getElem?_append] at hi
              split at hi
              · rename_i hlt
                have hne : i ≠ site := by rw [← hinv.sitesLen]; omega
                have ⟨hm1, hm2⟩ := hinv.sitesOk i c hi
                simp only [HaleTrace.Output.stepEnv, hne, ite_false]
                exact ⟨lift_cellMeaning (wit := wit) (Nat.le_refl _) hsites_pre hlen_le
                    (fun _ _ => rfl) ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) hm1,
                  lift_cellMeaning (wit := wit) (Nat.le_refl _) hsites_pre hlen_le
                    (fun _ _ => rfl) ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) hm2⟩
              · cases hd_sub : i - s.sites.length with
                | succ _ => rw [hd_sub] at hi; simp at hi
                | zero =>
                  rw [hd_sub] at hi
                  simp only [List.getElem?_cons_zero, Option.some.injEq] at hi
                  subst hi
                  exact ⟨trivial, trivial⟩
            · intro id₁ sz₁ id₂ sz₂ h1 h2 hne
              change (s.sites ++ [some .scratch])[id₁]? = _ at h1
              change (s.sites ++ [some .scratch])[id₂]? = _ at h2
              rw [List.getElem?_append] at h1 h2
              have hlt1 : id₁ < s.sites.length := by
                split at h1
                · assumption
                · cases hd1 : id₁ - s.sites.length <;> rw [hd1] at h1 <;> simp at h1
              have hlt2 : id₂ < s.sites.length := by
                split at h2
                · assumption
                · cases hd2 : id₂ - s.sites.length <;> rw [hd2] at h2 <;> simp at h2
              simp only [hlt1, hlt2, ite_true] at h1 h2
              exact hinv.blocksDisj id₁ sz₁ id₂ sz₂ h1 h2 hne
            · intro hch
              obtain ⟨hhas, hins, hst_img, hdisj⟩ := hinv.childRes hch
              refine ⟨hhas, hins, hst_img, fun id sz hid => ?_⟩
              change (s.sites ++ [some .scratch])[id]? = _ at hid
              rw [List.getElem?_append] at hid
              split at hid
              · exact hdisj id sz hid
              · cases hd : id - s.sites.length <;> rw [hd] at hid <;> simp at hid
            · intro res hres
              obtain ⟨hmw, hrem, hins, hst_img, hdisj⟩ := hinv.copiedRes res hres
              refine ⟨hmw, hrem, hins, hst_img, fun id sz hid => ?_⟩
              change (s.sites ++ [some .scratch])[id]? = _ at hid
              rw [List.getElem?_append] at hid
              split at hid
              · exact hdisj id sz hid
              · cases hd : id - s.sites.length <;> rw [hd] at hid <;> simp at hid
            · refine .cons ⟨by rw [hinv.sitesLen]; omega, ?_, ?_⟩
                ((hls_eq ▸ hrel_sc).imp ?_)
              · change (s.sites ++ [some .scratch])[s.sites.length]? = _
                rw [List.getElem?_append_right (Nat.le_refl _), Nat.sub_self]; rfl
              · simp [HaleTrace.Output.stepEnv, hinv.sitesLen]
              · intro sc rt ⟨hlt, hsi, hor⟩
                have hlt_s : sc.1 < s.sites.length := by rwa [hinv.sitesLen]
                have hne : sc.1 ≠ site := by omega
                exact ⟨by omega, by rw [hsites_pre sc.1 hlt_s, hsi],
                  by simp [HaleTrace.Output.stepEnv, hne, hor]⟩
  | set =>
    dsimp only [HaleNative.Spine.Role.arity] at harg_len harg_rel hb1
    cases vs with | nil => try dsimp only at hb1; cases hb1 | cons v0 tl0 =>
    cases v0 <;> try dsimp only at hb1 <;> try (cases hb1; done)
    cases tl0 with | cons _ _ => try dsimp only at hb1; cases hb1 | nil =>
    cases hsc : s.scopes with
    | nil => try rw [hsc] at hb1; try dsimp only at hb1; cases hb1
    | cons topSc restSc =>
      try rw [hsc] at hb1
      rcases topSc with ⟨j, act⟩
      cases act with
      | true => try dsimp only at hb1; cases hb1
      | false =>
        obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hb1)
        cases all with | nil => simp at harg_len | cons t0 restAll =>
        dsimp only [List.take] at harg_rel
        have hlen1 : 1 ≤ (t0 :: restAll).length := by simp
        have ha0 : (t0 :: restAll)[0]! = t0 := rfl
        cases harg_rel with
        | cons hm0 hrel1 =>
          cases hrel1
          refine .onSet hrole hlen1 (by rwa [ha0]) ?_
          intro retDummy
          let u' : Frame :=
            { s with scopes := (j, true) :: restSc, sites := s.sites ++ [none] }
          have hsites_pre : ∀ i < s.sites.length, u'.sites[i]? = s.sites[i]? :=
            fun i hi => List.getElem?_append_left hi
          have hlen_le : s.sites.length ≤ u'.sites.length := by simp [u']
          apply hcont _ _ _ wit rfl
          refine {
            sitesLen := by simp [u', hinv.sitesLen]
            curLo := hinv.curLo
            localBound := hinv.localBound
            selfBound := hinv.selfBound
            copyBound := hinv.copyBound
            curHi := hinv.curHi
            curStop := hinv.curStop
            memPres := hinv.memPres
            xsLen := hinv.xsLen
            xsBase := hinv.xsBase
            argsOk := fun r c hr =>
              lift_cellMeaning (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
                ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) (hinv.argsOk r c hr)
            sitesOk := ?_
            blocksDisj := ?_
            writesOk := fun ent hent =>
              lift_writeHolds (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
                ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun _ _ _ _ _ => rfl) (hinv.writesOk ent hent)
            childArgs := hinv.childArgs
            childRes := ?_
            copiedRes := ?_
            scopesEq := hinv.scopesEq
            scopesRel := ?_
          }
          · intro i c hi
            change (s.sites ++ [none])[i]? = some (some c) at hi
            rw [List.getElem?_append] at hi
            split at hi
            · rename_i hlt
              have hne : i ≠ site := by rw [← hinv.sitesLen]; omega
              have ⟨hm1, hm2⟩ := hinv.sitesOk i c hi
              simp only [HaleTrace.Output.stepEnv, hne, ite_false]
              exact ⟨lift_cellMeaning (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
                  ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) hm1,
                lift_cellMeaning (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
                  ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) hm2⟩
            · cases hd : i - s.sites.length <;> rw [hd] at hi <;> simp at hi
          · intro id₁ sz₁ id₂ sz₂ h1 h2 hne
            change (s.sites ++ [none])[id₁]? = _ at h1
            change (s.sites ++ [none])[id₂]? = _ at h2
            rw [List.getElem?_append] at h1 h2
            have hlt1 : id₁ < s.sites.length := by
              split at h1
              · assumption
              · cases hd1 : id₁ - s.sites.length <;> rw [hd1] at h1 <;> simp at h1
            have hlt2 : id₂ < s.sites.length := by
              split at h2
              · assumption
              · cases hd2 : id₂ - s.sites.length <;> rw [hd2] at h2 <;> simp at h2
            simp only [hlt1, hlt2, ite_true] at h1 h2
            exact hinv.blocksDisj id₁ sz₁ id₂ sz₂ h1 h2 hne
          · intro hch
            obtain ⟨hhas, hins, hst_img, hdisj⟩ := hinv.childRes hch
            refine ⟨hhas, hins, hst_img, fun id sz hid => ?_⟩
            change (s.sites ++ [none])[id]? = _ at hid
            rw [List.getElem?_append] at hid
            split at hid
            · exact hdisj id sz hid
            · cases hd : id - s.sites.length <;> rw [hd] at hid <;> simp at hid
          · intro res hres
            obtain ⟨hmw, hrem, hins, hst_img, hdisj⟩ := hinv.copiedRes res hres
            refine ⟨hmw, hrem, hins, hst_img, fun id sz hid => ?_⟩
            change (s.sites ++ [none])[id]? = _ at hid
            rw [List.getElem?_append] at hid
            split at hid
            · exact hdisj id sz hid
            · cases hd : id - s.sites.length <;> rw [hd] at hid <;> simp at hid
          · have hrel_sc := hinv.scopesRel
            rw [hsc] at hrel_sc
            obtain ⟨bRt, restRt, hls_eq, hhead, htail⟩ := forall2_cons_inv hrel_sc
            rw [hls_eq]
            refine (Forall2.cons
              (R := fun (sc : Nat × Bool) (rt : Nat × W) =>
                sc.1 < site ∧ s.sites[sc.1]? = some (some .scratch) ∧ env.oracle sc.1 = rt.2)
              (a := (j, true)) hhead htail).imp ?_
            intro sc rt ⟨hlt, hsi, hor⟩
            have hlt_s : sc.1 < s.sites.length := by rwa [hinv.sitesLen]
            have hne : sc.1 ≠ site := by omega
            exact ⟨by omega, by rw [hsites_pre sc.1 hlt_s, hsi],
              by simp [HaleTrace.Output.stepEnv, hne, hor]⟩
  | release =>
    dsimp only [HaleNative.Spine.Role.arity] at harg_len harg_rel hb1
    cases vs with | nil => try dsimp only at hb1; cases hb1 | cons v0 tl0 =>
    cases v0 <;> try dsimp only at hb1 <;> try (cases hb1; done)
    cases tl0 with | cons _ _ => try dsimp only at hb1; cases hb1 | nil =>
    cases all with | nil => simp at harg_len | cons t0 restAll =>
    dsimp only [List.take] at harg_rel hb1
    have hlen1 : 1 ≤ (t0 :: restAll).length := by simp
    have ha0 : (t0 :: restAll)[0]! = t0 := rfl
    cases harg_rel with
    | cons hm0 hrel1 =>
      cases hrel1
      cases t0 <;> try dsimp only at hb1 <;> try (cases hb1; done)
      rename_i j
      cases hsc : s.scopes with
      | nil => try rw [hsc] at hb1; try dsimp only at hb1; cases hb1
      | cons topSc restSc =>
        try rw [hsc] at hb1
        rcases topSc with ⟨k, active⟩
        try dsimp only at hb1
        obtain ⟨_, hgjk, hb2⟩ := bind_some_eq hb1
        have hjk : j = k := by simpa [beq_iff_eq] using guard_eq_some hgjk
        subst hjk
        obtain ⟨_, _, hb3⟩ := bind_some_eq hb2
        obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hb3)
        have hrel_sc := hinv.scopesRel
        rw [hsc] at hrel_sc
        obtain ⟨⟨subId, subH⟩, restRt, hls_eq, hhead, htail⟩ := forall2_cons_inv hrel_sc
        refine .onRelease hrole hlen1 (by simpa [hls_eq] using hinv.scopesEq)
          (by rw [ha0]; exact hhead.2.2) ?_
        intro retDummy m' hsame_scr
        let wit' : FrameWit := { wit with localScopes := restRt }
        let u' : Frame := { s with scopes := restSc, sites := s.sites ++ [none] }
        have hsites_pre : ∀ i < s.sites.length, u'.sites[i]? = s.sites[i]? :=
          fun i hi => List.getElem?_append_left hi
        have hlen_le : s.sites.length ≤ u'.sites.length := by simp [u']
        have hcal_same : ∀ q, ctx.L.callerSpan.contains q → m' q = m q := by
          intro q hq
          have hd := hctx.layoutValid.scratchDisjCaller subId
          have hnot : ¬ (ctx.L.scratchSpan subId).contains q := by
            simp only [HaleMemory.Span.disjoint, HaleMemory.Span.contains,
              HaleMemory.Span.stop] at hd hq ⊢
            omega
          exact hsame_scr q hnot
        have hcurLo := hinv.curLo
        have hcStart := hctx.curStart
        have hcStop := hinv.curStop
        apply hcont _ _ _ wit' rfl
        refine {
          sitesLen := by simp [u', hinv.sitesLen]
          curLo := hinv.curLo
          localBound := hinv.localBound
          selfBound := hinv.selfBound
          copyBound := hinv.copyBound
          curHi := hinv.curHi
          curStop := hinv.curStop
          memPres := hinv.memPres.release hsame_scr
          xsLen := hinv.xsLen
          xsBase := hinv.xsBase
          argsOk := fun r c hr =>
            lift_cellMeaning (wit := wit) (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
              ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) (hinv.argsOk r c hr)
          sitesOk := ?_
          blocksDisj := ?_
          writesOk := fun ent hent =>
            lift_writeHolds (wit := wit) (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
              ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩)
              (fun id sz hvb q hq => by
                have hins := hvb.2.2.2.2
                apply hcal_same
                simp only [HaleMemory.Span.inside, HaleMemory.Span.contains,
                  HaleMemory.Span.stop] at hins hq hcStart hcStop ⊢
                omega)
              (hinv.writesOk ent hent)
          childArgs := hinv.childArgs
          childRes := ?_
          copiedRes := ?_
          scopesEq := rfl
          scopesRel := ?_
        }
        · intro i c hi
          change (s.sites ++ [none])[i]? = some (some c) at hi
          rw [List.getElem?_append] at hi
          split at hi
          · rename_i hlt
            have hne : i ≠ site := by rw [← hinv.sitesLen]; omega
            have ⟨hm1, hm2⟩ := hinv.sitesOk i c hi
            simp only [HaleTrace.Output.stepEnv, hne, ite_false]
            exact ⟨lift_cellMeaning (wit := wit) (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
                ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) hm1,
              lift_cellMeaning (wit := wit) (Nat.le_refl _) hsites_pre hlen_le (fun _ _ => rfl)
                ⟨[], (List.append_nil _).symm⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) hm2⟩
          · cases hd : i - s.sites.length <;> rw [hd] at hi <;> simp at hi
        · intro id₁ sz₁ id₂ sz₂ h1 h2 hne
          change (s.sites ++ [none])[id₁]? = _ at h1
          change (s.sites ++ [none])[id₂]? = _ at h2
          rw [List.getElem?_append] at h1 h2
          have hlt1 : id₁ < s.sites.length := by
            split at h1
            · assumption
            · cases hd1 : id₁ - s.sites.length <;> rw [hd1] at h1 <;> simp at h1
          have hlt2 : id₂ < s.sites.length := by
            split at h2
            · assumption
            · cases hd2 : id₂ - s.sites.length <;> rw [hd2] at h2 <;> simp at h2
          simp only [hlt1, hlt2, ite_true] at h1 h2
          exact hinv.blocksDisj id₁ sz₁ id₂ sz₂ h1 h2 hne
        · intro hch
          obtain ⟨hhas, hins, hst_img, hdisj⟩ := hinv.childRes hch
          refine ⟨hhas, hins, hst_img.congr (fun q hq => (hcal_same q (by
            dsimp only [wit'] at hq
            simp only [HaleMemory.Span.inside, HaleMemory.Span.contains,
              HaleMemory.Span.stop] at hins hq hcStart hcStop ⊢; omega)).symm), fun id sz hid => ?_⟩
          change (s.sites ++ [none])[id]? = _ at hid
          rw [List.getElem?_append] at hid
          split at hid
          · exact hdisj id sz hid
          · cases hd : id - s.sites.length <;> rw [hd] at hid <;> simp at hid
        · intro res hres
          obtain ⟨hmw, hrem, hins, hst_img, hdisj⟩ := hinv.copiedRes res hres
          refine ⟨hmw, hrem, hins, hst_img.congr (fun q hq => (hcal_same q (by
            dsimp only [wit'] at hq
            simp only [HaleMemory.Span.inside, HaleMemory.Span.contains,
              HaleMemory.Span.stop] at hins hq hcStart hcStop ⊢; omega)).symm), fun id sz hid => ?_⟩
          change (s.sites ++ [none])[id]? = _ at hid
          rw [List.getElem?_append] at hid
          split at hid
          · exact hdisj id sz hid
          · cases hd : id - s.sites.length <;> rw [hd] at hid <;> simp at hid
        · refine htail.imp ?_
          intro sc rt ⟨hlt, hsi, hor⟩
          have hlt_s : sc.1 < s.sites.length := by rwa [hinv.sitesLen]
          have hne : sc.1 ≠ site := by omega
          exact ⟨by omega, by rw [hsites_pre sc.1 hlt_s, hsi],
            by simp [HaleTrace.Output.stepEnv, hne, hor]⟩

private theorem preserved_before_cur {capacity : Nat} {L : ProducerLayout capacity}
    (hL : L.Valid) {m mMid : HaleMemory.Bytes} {cur₀ cur curMid : Nat}
    (hcStart : L.callerSpan.start ≤ cur₀) (hcurLo : cur₀ ≤ cur)
    (hcurMid : cur ≤ curMid) (hcStop : curMid ≤ L.callerSpan.stop)
    (hpres : PreservedOutside L m mMid cur curMid)
    {span : HaleMemory.Span} (hins : span.inside ⟨cur₀, cur - cur₀⟩) :
    ∀ q, span.contains q → mMid q = m q := by
  apply hpres.eq_on_disjoint
  · simp only [HaleMemory.Span.disjoint, HaleMemory.Span.inside, HaleMemory.Span.stop]
      at hins ⊢
    omega
  · intro d
    have hd := (hL.scratchDisjCaller d).symm
    simp only [HaleMemory.Span.disjoint, HaleMemory.Span.inside, HaleMemory.Span.stop]
      at hd hins hcStart hcStop ⊢
    omega

theorem call_self_sound {capacity : Nat} {ctx : FrameCtx capacity}
    (hctx : ctx.Valid) {s u : Frame} {wit : FrameWit}
    {env : Env} {site : Nat} {w : Nat → Nat} {ast : ArenaState} {m : HaleMemory.Bytes}
    (hinv : FrameInv ctx s wit env site w ast m)
    (hs_args_len : s.args.length ≤ ctx.e.params.length)
    {fn : Int} {all : List Term} {optC : Option Cell} {nextCtrl : Control}
    {kPlan : HaleNative.Spine.Plan} {kAlloc : Nat}
    (hself : (fn == ctx.code.self && !s.child && s.result.isNone) = true)
    (hbranch : (do
      let args := all.take s.args.length
      let a :: x :: rest := args | none
      let some .arena := s.get (match ctx.code.copy with | some _ => a | none => x) | none
      let some .child := s.get (match ctx.code.copy with | some _ => x | none => a) | none
      guard (if ctx.code.copy.isSome then !rest.isEmpty else rest.isEmpty)
      return (some .result, { s with child := true, arguments := ← rest.mapM (scalar s) }))
      = some (optC, u))
    (hact : HaleNative.Spine.act wit.xs kPlan = some ctx.currentAction)
    (hk_alloc : u.allocated ≤ kAlloc)
    (hk_bound : kAlloc ≤ ctx.allocBound)
    (hk_child : ctx.code.copy.isSome = true →
      u.child = true → u.arguments ≠ [] →
      (∀ res, u.result = some res → ∃ em, res = .resume u.arguments em) →
      planNoStop kPlan = true ∧ planResumeArgsEq u.arguments kPlan = true)
    (hcont : ∀ env' ast' m' wit',
      wit'.xs = wit.xs →
      FrameInv ctx { u with sites := u.sites ++ [optC] } wit' env' (site + 1)
        (fun j => if j = site then 8 else w j) ast' m' →
      ExecProg ctx.L ctx.e ctx.entryScopes nextCtrl env' (site + 1)
        (fun j => if j = site then 8 else w j) ast' m' (FramePost ctx)) :
    ExecProg ctx.L ctx.e ctx.entryScopes (.onEvent (.call fn all []) nextCtrl)
      env site w ast m (FramePost ctx) := by
  simp only [Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true', Option.isNone_iff_eq_none] at hself
  rcases hself with ⟨⟨hfn_eq, hch_f⟩, hres_n⟩
  simp only [Option.bind_eq_bind, Option.pure_def] at hbranch
  cases htk : all.take s.args.length with
  | nil => try rw [htk] at hbranch; cases hbranch
  | cons a tl1 =>
    cases tl1 with
    | nil => try rw [htk] at hbranch; cases hbranch
    | cons x rest =>
      try rw [htk] at hbranch
      dsimp only at hbranch
      have hsub_zero : wit.subSelfUsed = 0 ∧ wit.subCopyUsed = 0 := by
        have h1 := hinv.selfBound; rw [hch_f] at h1
        have h2 := hinv.copyBound; rw [hres_n] at h2
        simp at h1 h2; exact ⟨h1, h2⟩
      cases hmode : ctx.mode with
      | copy =>
        have hcode_eq : ctx.code = ⟨ctx.e.copier, none, ctx.e.roles, ctx.e.output⟩ := by
          simp [FrameCtx.code, hmode]
        have hfn_cp : fn = (ctx.e.copier : Int) := by rw [hfn_eq, hcode_eq]
        subst hfn_cp
        try rw [hcode_eq] at hbranch
        dsimp only at hbranch
        cases hgx : s.get x with
        | none => try rw [hgx] at hbranch; dsimp only at hbranch; cases hbranch
        | some cx =>
          try rw [hgx] at hbranch
          cases cx <;> dsimp only at hbranch <;> try (cases hbranch; done)
          cases hga : s.get a with
          | none => try rw [hga] at hbranch; dsimp only at hbranch; cases hbranch
          | some ca =>
            try rw [hga] at hbranch
            cases ca <;> dsimp only at hbranch <;> try (cases hbranch; done)
            simp only [Option.isSome, Bool.false_eq_true, ite_false] at hbranch
            obtain ⟨_, hg_emp, hb1⟩ := bind_some_eq hbranch
            have hrest_nil : rest = [] := by
              simpa [List.isEmpty_iff] using guard_eq_some hg_emp
            subst hrest_nil
            dsimp only [List.mapM_nil, pure] at hb1
            obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hb1)
            have hx_ev : x.eval (entrySp ctx.e) w env = ctx.L.callerHandle :=
              get_sound hinv hgx
            obtain ⟨hhas_none, ha_ev⟩ := get_sound hinv hga
            have hlen2 : 2 ≤ all.length := by
              have : (all.take s.args.length).length = 2 := by rw [htk]; rfl
              rw [List.length_take] at this; omega
            have htake2 : all.take 2 = [a, x] := by
              have := take_take_self all s.args.length
              rwa [htk, show ([a, x] : List Term).length = 2 from rfl] at this
            have hu_al : s.allocated ≤ ctx.allocBound := Nat.le_trans hk_alloc hk_bound
            have hfit_self : ast.cur + ctx.subSelfCap ≤ ctx.L.callerSpan.stop := by
              have := hctx.curFit; have := hinv.localBound; have := hinv.curHi
              omega
            refine .onCallCopy hlen2
              (mid := fun rv astMid mMid =>
                ast.cur ≤ astMid.cur ∧
                astMid.cur ≤ ast.cur + ctx.subSelfCap ∧
                astMid.scopes = ast.scopes ∧
                HaleTrace.Output.StoredImage 8 mMid ⟨ast.cur, astMid.cur - ast.cur⟩
                  (imageNodes ctx.childOut) (toOutputImage ctx.childOut) rv.toNat ∧
                PreservedOutside ctx.L m mMid ast.cur astMid.cur)
              (fun eChild hpl => by
                rw [htake2] at hpl
                simp only [List.map_cons, List.map_nil, ha_ev, hx_ev] at hpl
                exact hctx.runCopySelf hmode hhas_none ast m hinv.curLo hfit_self hinv.memPres
                  eChild hpl)
              ?_
            intro rv astMid mMid ⟨hcur_le, hcur_hi, hsc_mid, hst_mid, hpres_mid⟩
            let wit' : FrameWit :=
              { wit with
                  subSelfUsed := astMid.cur - ast.cur
                  resPtr := rv.toNat
                  resSpan := ⟨ast.cur, astMid.cur - ast.cur⟩ }
            let u' : Frame :=
              { s with child := true, arguments := [], sites := s.sites ++ [some .result] }
            have hsites_pre : ∀ i < s.sites.length, u'.sites[i]? = s.sites[i]? :=
              fun i hi => List.getElem?_append_left hi
            have hlen_le : s.sites.length ≤ u'.sites.length := by simp [u']
            have hcurMid_stop : astMid.cur ≤ ctx.L.callerSpan.stop := by omega
            have hsame_pre := fun {sp : HaleMemory.Span}
                (hsp : sp.inside ⟨ctx.cur₀, ast.cur - ctx.cur₀⟩) =>
              preserved_before_cur hctx.layoutValid hctx.curStart hinv.curLo hcur_le hcurMid_stop
                hpres_mid hsp
            apply hcont _ _ _ wit' rfl
            refine {
              sitesLen := by simp [u', hinv.sitesLen]
              curLo := Nat.le_trans hinv.curLo hcur_le
              localBound := hinv.localBound
              selfBound := by dsimp only [wit', u']; simp; omega
              copyBound := by dsimp only [wit', u']; rw [hres_n]; simp [hsub_zero.2]
              curHi := by dsimp only [wit']; have := hinv.curHi; omega
              curStop := hcurMid_stop
              memPres := hinv.memPres.trans_sub hpres_mid
                ⟨Nat.le_refl _, hcur_le, hinv.curLo, Nat.le_refl _⟩
              xsLen := fun hmw => by rw [hmode] at hmw; cases hmw
              xsBase := hinv.xsBase
              argsOk := fun r c hr =>
                lift_cellMeaning (wit := wit) hcur_le hsites_pre hlen_le (fun _ _ => rfl)
                  ⟨[], (List.append_nil _).symm⟩
                  (fun h => by rw [hch_f] at h; cases h)
                  (fun h => by rw [hres_n] at h; cases h)
                  (hinv.argsOk r c hr)
              sitesOk := ?_
              blocksDisj := ?_
              writesOk := fun ent hent =>
                lift_writeHolds (wit := wit) hcur_le hsites_pre hlen_le (fun _ _ => rfl)
                  ⟨[], (List.append_nil _).symm⟩
                  (fun h => by rw [hch_f] at h; cases h)
                  (fun id sz hvb q hq => hsame_pre hvb.2.2.2.2 q hq)
                  (hinv.writesOk ent hent)
              childArgs := by
                refine ⟨fun _ => rfl, ?_, fun _ => rfl⟩
                intro hmw _
                rw [hmode] at hmw
                cases hmw
              childRes := ?_
              copiedRes := fun res hr => by change s.result = some res at hr; rw [hres_n] at hr; cases hr
              scopesEq := hsc_mid.trans hinv.scopesEq
              scopesRel := ?_
            }
            · intro i c hi
              change (s.sites ++ [some .result])[i]? = some (some c) at hi
              rw [List.getElem?_append] at hi
              split at hi
              · rename_i hlt
                have hne : i ≠ site := by rw [← hinv.sitesLen]; omega
                have ⟨hm1, hm2⟩ := hinv.sitesOk i c hi
                simp only [HaleTrace.Output.stepEnv, hne, ite_false]
                exact ⟨lift_cellMeaning (wit := wit) hcur_le hsites_pre hlen_le (fun _ _ => rfl)
                    ⟨[], (List.append_nil _).symm⟩
                    (fun h => by rw [hch_f] at h; cases h)
                    (fun h => by rw [hres_n] at h; cases h) hm1,
                  lift_cellMeaning (wit := wit) hcur_le hsites_pre hlen_le (fun _ _ => rfl)
                    ⟨[], (List.append_nil _).symm⟩
                    (fun h => by rw [hch_f] at h; cases h)
                    (fun h => by rw [hres_n] at h; cases h) hm2⟩
              · cases hd : i - s.sites.length with
                | succ _ => rw [hd] at hi; simp at hi
                | zero =>
                  have hieq : i = site := by rw [← hinv.sitesLen]; omega
                  subst hieq; rw [hd] at hi
                  simp only [List.getElem?_cons_zero, Option.some.injEq] at hi
                  subst hi
                  simp only [HaleTrace.Output.stepEnv, ite_true, mask_eight]
                  have hcm : CellMeaning ctx u' wit' astMid.cur rv .result :=
                    ⟨rfl, by simp [wit', BitVec.ofNat_toNat, BitVec.setWidth_eq]⟩
                  exact ⟨hcm, hcm⟩
            · intro id₁ sz₁ id₂ sz₂ h1 h2 hne
              change (s.sites ++ [some .result])[id₁]? = _ at h1
              change (s.sites ++ [some .result])[id₂]? = _ at h2
              rw [List.getElem?_append] at h1 h2
              have hlt1 : id₁ < s.sites.length := by
                split at h1
                · assumption
                · cases hd1 : id₁ - s.sites.length <;> rw [hd1] at h1 <;> simp at h1
              have hlt2 : id₂ < s.sites.length := by
                split at h2
                · assumption
                · cases hd2 : id₂ - s.sites.length <;> rw [hd2] at h2 <;> simp at h2
              simp only [hlt1, hlt2, ite_true] at h1 h2
              exact hinv.blocksDisj id₁ sz₁ id₂ sz₂ h1 h2 hne
            · intro _
              have hlo := hinv.curLo
              refine ⟨hhas_none, ?_, hst_mid, fun id sz hid => ?_⟩
              · dsimp only [wit']
                simp only [HaleMemory.Span.inside, HaleMemory.Span.stop]; omega
              · change (s.sites ++ [some .result])[id]? = _ at hid
                rw [List.getElem?_append] at hid
                split at hid
                · have ⟨hvb, _⟩ := (hinv.sitesOk id (.block id sz) hid).2
                  have hins := hvb.2.2.2.2
                  dsimp only [wit']
                  simp only [HaleMemory.Span.disjoint, HaleMemory.Span.inside,
                    HaleMemory.Span.stop] at hins ⊢
                  omega
                · cases hd : id - s.sites.length <;> rw [hd] at hid <;> simp at hid
            · refine hinv.scopesRel.imp ?_
              intro sc rt ⟨hlt, hsi, hor⟩
              have hlt_s : sc.1 < s.sites.length := by rwa [hinv.sitesLen]
              have hne : sc.1 ≠ site := by omega
              exact ⟨by omega, by rw [hsites_pre sc.1 hlt_s, hsi],
                by simp [HaleTrace.Output.stepEnv, hne, hor]⟩
      | worker =>
        have hcode_eq :
            ctx.code = ⟨ctx.e.worker, some (ctx.e.copier : Int), ctx.e.roles, ctx.e.output⟩ := by
          simp [FrameCtx.code, hmode]
        have hfn_wk : fn = (ctx.e.worker : Int) := by rw [hfn_eq, hcode_eq]
        subst hfn_wk
        try rw [hcode_eq] at hbranch
        dsimp only at hbranch
        cases hga : s.get a with
        | none => try rw [hga] at hbranch; dsimp only at hbranch; cases hbranch
        | some ca =>
          try rw [hga] at hbranch
          cases ca <;> dsimp only at hbranch <;> try (cases hbranch; done)
          cases hgx : s.get x with
          | none => try rw [hgx] at hbranch; dsimp only at hbranch; cases hbranch
          | some cx =>
            try rw [hgx] at hbranch
            cases cx <;> dsimp only at hbranch <;> try (cases hbranch; done)
            simp only [Option.isSome, ite_true] at hbranch
            obtain ⟨_, hg_ne, hb1⟩ := bind_some_eq hbranch
            obtain ⟨argTerms, hsc_rest, hb2⟩ := bind_some_eq hb1
            obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hb2)
            have hrest_ne : rest ≠ [] := by
              intro hnil; rw [hnil] at hg_ne; simp [guard] at hg_ne
            obtain ⟨hlen_rest, hbel_args, hev_args⟩ := mapM_scalar_sound hinv hsc_rest
            have hargTerms_ne : argTerms ≠ [] := by
              intro hnil; apply hrest_ne
              have : rest.length = 0 := by rw [hlen_rest, hnil]; rfl
              exact List.eq_nil_of_length_eq_zero this
            have ⟨hno_stop, hres_eq⟩ :=
              hk_child (by simp [hcode_eq]) rfl hargTerms_ne
                (fun res hr => by change s.result = some res at hr; rw [hres_n] at hr; cases hr)
            cases hact_val : ctx.currentAction with
            | stop sRow =>
              rw [hact_val] at hact
              exact absurd hact (act_not_stop_of_planNoStop hno_stop)
            | resume more optEmit =>
              rw [hact_val] at hact
              have hact_nil : HaleNative.Spine.act (wit.xs ++ []) kPlan =
                  some (.resume more optEmit) := by simpa using hact
              have hmore_eq := act_resume_args_of_planResumeArgsEq hbel_args [] hres_eq hact_nil
              have hmore_len : more.length = rest.length := by
                rw [hmore_eq, List.length_map, hlen_rest]
              have ha_ev : a.eval (entrySp ctx.e) w env = ctx.L.callerHandle :=
                get_sound hinv hga
              obtain ⟨hhas_none, hx_ev⟩ := get_sound hinv hgx
              have hlen_call1 : 2 ≤ 2 + more.length := by omega
              have htk_len : (all.take s.args.length).length = 2 + more.length := by
                rw [htk]; simp [hmore_len]; omega
              have hlen_call2 : 2 + more.length ≤ all.length := by
                have := List.length_take (l := all) (i := s.args.length)
                omega
              have hlen_call3 : 2 + more.length ≤ ctx.e.params.length := by
                have := List.length_take (l := all) (i := s.args.length)
                omega
              have htake_call : all.take (2 + more.length) = a :: x :: rest := by
                have := take_take_self all s.args.length
                rwa [htk_len, htk] at this
              have hu_al : s.allocated ≤ ctx.allocBound := Nat.le_trans hk_alloc hk_bound
              have hfit_self : ast.cur + ctx.subSelfCap ≤ ctx.L.callerSpan.stop := by
                have := hctx.curFit; have := hinv.localBound; have := hinv.curHi
                omega
              refine .onCallWorker (arity := 2 + more.length) hlen_call1 hlen_call2 hlen_call3
                (mid := fun rv astMid mMid =>
                  ast.cur ≤ astMid.cur ∧
                  astMid.cur ≤ ast.cur + ctx.subSelfCap ∧
                  astMid.scopes = ast.scopes ∧
                  HaleTrace.Output.StoredImage 8 mMid ⟨ast.cur, astMid.cur - ast.cur⟩
                    (imageNodes ctx.childOut) (toOutputImage ctx.childOut) rv.toNat ∧
                  PreservedOutside ctx.L m mMid ast.cur astMid.cur)
                (fun eChild hpl => by
                  rw [htake_call] at hpl
                  simp only [List.map_cons, ha_ev, hx_ev, hev_args, ← hmore_eq] at hpl
                  exact hctx.runWorkerSelf hmode hhas_none more optEmit hact_val hlen_call3
                    ast m hinv.curLo hfit_self hinv.memPres eChild hpl)
                ?_
              intro rv astMid mMid ⟨hcur_le, hcur_hi, hsc_mid, hst_mid, hpres_mid⟩
              let wit' : FrameWit :=
                { wit with
                    subSelfUsed := astMid.cur - ast.cur
                    resPtr := rv.toNat
                    resSpan := ⟨ast.cur, astMid.cur - ast.cur⟩ }
              let u' : Frame :=
                { s with child := true, arguments := argTerms,
                         sites := s.sites ++ [some .result] }
              have hsites_pre : ∀ i < s.sites.length, u'.sites[i]? = s.sites[i]? :=
                fun i hi => List.getElem?_append_left hi
              have hlen_le : s.sites.length ≤ u'.sites.length := by simp [u']
              have hcurMid_stop : astMid.cur ≤ ctx.L.callerSpan.stop := by omega
              have hsame_pre := fun {sp : HaleMemory.Span}
                  (hsp : sp.inside ⟨ctx.cur₀, ast.cur - ctx.cur₀⟩) =>
                preserved_before_cur hctx.layoutValid hctx.curStart hinv.curLo hcur_le hcurMid_stop
                  hpres_mid hsp
              apply hcont _ _ _ wit' rfl
              refine {
                sitesLen := by simp [u', hinv.sitesLen]
                curLo := Nat.le_trans hinv.curLo hcur_le
                localBound := hinv.localBound
                selfBound := by dsimp only [wit', u']; simp; omega
                copyBound := by dsimp only [wit', u']; rw [hres_n]; simp [hsub_zero.2]
                curHi := by dsimp only [wit']; have := hinv.curHi; omega
                curStop := hcurMid_stop
                memPres := hinv.memPres.trans_sub hpres_mid
                  ⟨Nat.le_refl _, hcur_le, hinv.curLo, Nat.le_refl _⟩
                xsLen := hinv.xsLen
                xsBase := hinv.xsBase
                argsOk := fun r c hr =>
                  lift_cellMeaning (wit := wit) hcur_le hsites_pre hlen_le (fun _ _ => rfl)
                    ⟨[], (List.append_nil _).symm⟩
                    (fun h => by rw [hch_f] at h; cases h)
                    (fun h => by rw [hres_n] at h; cases h)
                    (hinv.argsOk r c hr)
                sitesOk := ?_
                blocksDisj := ?_
                writesOk := fun ent hent =>
                  lift_writeHolds (wit := wit) hcur_le hsites_pre hlen_le (fun _ _ => rfl)
                    ⟨[], (List.append_nil _).symm⟩
                    (fun h => by rw [hch_f] at h; cases h)
                    (fun id sz hvb q hq => hsame_pre hvb.2.2.2.2 q hq)
                    (hinv.writesOk ent hent)
                childArgs := by
                  refine ⟨?_, fun _ _ => ⟨hargTerms_ne, hbel_args⟩, ?_⟩
                  · intro h; dsimp only [u'] at h; cases h
                  · intro hmc; rw [hmode] at hmc; cases hmc
                childRes := ?_
                copiedRes := fun res hr => by
                  change s.result = some res at hr; rw [hres_n] at hr; cases hr
                scopesEq := hsc_mid.trans hinv.scopesEq
                scopesRel := ?_
              }
              · intro i c hi
                change (s.sites ++ [some .result])[i]? = some (some c) at hi
                rw [List.getElem?_append] at hi
                split at hi
                · rename_i hlt
                  have hne : i ≠ site := by rw [← hinv.sitesLen]; omega
                  have ⟨hm1, hm2⟩ := hinv.sitesOk i c hi
                  simp only [HaleTrace.Output.stepEnv, hne, ite_false]
                  exact ⟨lift_cellMeaning (wit := wit) hcur_le hsites_pre hlen_le (fun _ _ => rfl)
                      ⟨[], (List.append_nil _).symm⟩
                      (fun h => by rw [hch_f] at h; cases h)
                      (fun h => by rw [hres_n] at h; cases h) hm1,
                    lift_cellMeaning (wit := wit) hcur_le hsites_pre hlen_le (fun _ _ => rfl)
                      ⟨[], (List.append_nil _).symm⟩
                      (fun h => by rw [hch_f] at h; cases h)
                      (fun h => by rw [hres_n] at h; cases h) hm2⟩
                · cases hd : i - s.sites.length with
                  | succ _ => rw [hd] at hi; simp at hi
                  | zero =>
                    have hieq : i = site := by rw [← hinv.sitesLen]; omega
                    subst hieq; rw [hd] at hi
                    simp only [List.getElem?_cons_zero, Option.some.injEq] at hi
                    subst hi
                    simp only [HaleTrace.Output.stepEnv, ite_true, mask_eight]
                    have hcm : CellMeaning ctx u' wit' astMid.cur rv .result :=
                      ⟨rfl, by simp [wit', BitVec.ofNat_toNat, BitVec.setWidth_eq]⟩
                    exact ⟨hcm, hcm⟩
              · intro id₁ sz₁ id₂ sz₂ h1 h2 hne
                change (s.sites ++ [some .result])[id₁]? = _ at h1
                change (s.sites ++ [some .result])[id₂]? = _ at h2
                rw [List.getElem?_append] at h1 h2
                have hlt1 : id₁ < s.sites.length := by
                  split at h1
                  · assumption
                  · cases hd1 : id₁ - s.sites.length <;> rw [hd1] at h1 <;> simp at h1
                have hlt2 : id₂ < s.sites.length := by
                  split at h2
                  · assumption
                  · cases hd2 : id₂ - s.sites.length <;> rw [hd2] at h2 <;> simp at h2
                simp only [hlt1, hlt2, ite_true] at h1 h2
                exact hinv.blocksDisj id₁ sz₁ id₂ sz₂ h1 h2 hne
              · intro _
                have hlo := hinv.curLo
                refine ⟨hhas_none, ?_, hst_mid, fun id sz hid => ?_⟩
                · dsimp only [wit']
                  simp only [HaleMemory.Span.inside, HaleMemory.Span.stop]; omega
                · change (s.sites ++ [some .result])[id]? = _ at hid
                  rw [List.getElem?_append] at hid
                  split at hid
                  · have ⟨hvb, _⟩ := (hinv.sitesOk id (.block id sz) hid).2
                    have hins := hvb.2.2.2.2
                    dsimp only [wit']
                    simp only [HaleMemory.Span.disjoint, HaleMemory.Span.inside,
                      HaleMemory.Span.stop] at hins ⊢
                    omega
                  · cases hd : id - s.sites.length <;> rw [hd] at hid <;> simp at hid
              · refine hinv.scopesRel.imp ?_
                intro sc rt ⟨hlt, hsi, hor⟩
                have hlt_s : sc.1 < s.sites.length := by rwa [hinv.sitesLen]
                have hne : sc.1 ≠ site := by omega
                exact ⟨by omega, by rw [hsites_pre sc.1 hlt_s, hsi],
                  by simp [HaleTrace.Output.stepEnv, hne, hor]⟩

theorem call_copier_sound {capacity : Nat} {ctx : FrameCtx capacity}
    (hctx : ctx.Valid) {s u : Frame} {wit : FrameWit}
    {env : Env} {site : Nat} {w : Nat → Nat} {ast : ArenaState} {m : HaleMemory.Bytes}
    (hinv : FrameInv ctx s wit env site w ast m)
    {fn : Int} {all : List Term} {optC : Option Cell} {nextCtrl : Control}
    {kPlan : HaleNative.Spine.Plan} {kAlloc : Nat}
    (hbranch : (do
      let some copier := ctx.code.copy | none
      guard (fn == copier && s.result.isNone)
      let args := all.take 2
      let [v, .arena] ← args.mapM s.get | none
      if let .result := v then
        guard (s.child && !s.arguments.isEmpty && s.writes.isEmpty)
        return (some .copied, { s with result := some (.resume s.arguments none) })
      let row ← finish ctx.code.output s v
      return (some .copied, { s with result := some row })) = some (optC, u))
    (hact : HaleNative.Spine.act wit.xs kPlan = some ctx.currentAction)
    (hk_alloc : u.allocated ≤ kAlloc)
    (hk_bound : kAlloc ≤ ctx.allocBound)
    (hk_res : ∀ res, u.result = some res → isLeafPlan res = true → ctx.code.copy.isSome = true →
      planIsResult res kPlan = true)
    (hcont : ∀ env' ast' m' wit',
      wit'.xs = wit.xs →
      FrameInv ctx { u with sites := u.sites ++ [optC] } wit' env' (site + 1)
        (fun j => if j = site then 8 else w j) ast' m' →
      ExecProg ctx.L ctx.e ctx.entryScopes nextCtrl env' (site + 1)
        (fun j => if j = site then 8 else w j) ast' m' (FramePost ctx)) :
    ExecProg ctx.L ctx.e ctx.entryScopes (.onEvent (.call fn all []) nextCtrl)
      env site w ast m (FramePost ctx) := by
  cases hmode : ctx.mode with
  | copy => simp [FrameCtx.code, hmode] at hbranch
  | worker =>
    have hcode_eq :
        ctx.code = ⟨ctx.e.worker, some (ctx.e.copier : Int), ctx.e.roles, ctx.e.output⟩ := by
      simp [FrameCtx.code, hmode]
    rw [hcode_eq] at hbranch
    simp only [Option.bind_eq_bind, Option.pure_def] at hbranch
    obtain ⟨_, hgf, hb1⟩ := bind_some_eq hbranch
    have hgf' := guard_eq_some hgf
    simp only [Bool.and_eq_true, beq_iff_eq, Option.isNone_iff_eq_none] at hgf'
    rcases hgf' with ⟨hfn_eq, hres_n⟩
    subst hfn_eq
    obtain ⟨cvs, hcvs, hb2⟩ := bind_some_eq hb1
    obtain ⟨hlen_c, hrel_c⟩ := mapM_get_sound hinv hcvs
    clear hcvs
    cases cvs with | nil => try dsimp only at hb2; cases hb2 | cons v tl1 =>
    cases tl1 with | nil => try dsimp only at hb2; cases hb2 | cons ar tl2 =>
    cases ar <;> try dsimp only at hb2 <;> try (cases hb2; done)
    cases tl2 with | cons _ _ => try dsimp only at hb2; cases hb2 | nil =>
    cases all with | nil => simp at hlen_c | cons t0 all1 =>
    cases all1 with | nil => simp at hlen_c | cons t1 restAll =>
    dsimp only [List.take] at hrel_c
    cases hrel_c with
    | cons hmv hrel1 =>
      cases hrel1 with
      | cons hmar hrel2 =>
        cases hrel2
        have hlen2 : 2 ≤ (t0 :: t1 :: restAll).length := by simp
        have htake2 : (t0 :: t1 :: restAll).take 2 = [t0, t1] := rfl
        have ht1_ev : t1.eval (entrySp ctx.e) w env = ctx.L.callerHandle := hmar
        have hcopy_zero : wit.subCopyUsed = 0 := by
          have h2 := hinv.copyBound; rw [hres_n] at h2; simpa using h2
        have hself_le : wit.subSelfUsed ≤ ctx.subSelfCap := by
          have := hinv.selfBound; split at this <;> omega
        have hcopy_spec :
            ∃ (rowPlan : HaleNative.Spine.Plan) (rawImg : HaleNative.Spine.Image)
              (rawSpan : HaleMemory.Span) (rawPtr : Nat),
              optC = some .copied ∧
              u = { s with result := some rowPlan } ∧
              (s.child = true → ∃ em, rowPlan = .resume s.arguments em) ∧
              t0.eval (entrySp ctx.e) w env = BitVec.ofNat 64 rawPtr ∧
              rawSpan.inside ctx.L.callerSpan ∧
              rawSpan.stop ≤ ast.cur ∧
              HaleTrace.Output.StoredImage 8 m rawSpan (imageNodes rawImg)
                (toOutputImage rawImg) rawPtr ∧
              ((∃ sOut, ctx.currentAction = .stop sOut ∧ sOut.fields.all Option.isSome = true ∧
                  rawImg = sOut.image (.word 0)) ∨
               (∃ more, ctx.currentAction = .resume more none ∧ rawImg = ctx.childOut) ∨
               (∃ more sOut, ctx.currentAction = .resume more (some sOut) ∧
                  sOut.fields.contains none = true ∧ rawImg = sOut.image ctx.childOut)) := by
          by_cases hvr : v = .result
          · subst hvr
            dsimp only at hb2
            obtain ⟨_, hg_sk, hb3⟩ := bind_some_eq hb2
            obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hb3)
            have hg_sk' := guard_eq_some hg_sk
            simp only [Bool.and_eq_true] at hg_sk'
            have hch_t : s.child = true := hg_sk'.1.1
            have hbel_args : s.arguments.all (termBelowArg wit.xs.length) = true :=
              List.all_eq_true.mpr (hinv.childArgs.2.1 hmode hch_t).2
            have his_res := hk_res (.resume s.arguments none) rfl rfl (by simp [hcode_eq])
            have hact_res := act_of_planIsResult (xs := wit.xs) (res := .resume s.arguments none) rfl
              (by simp [planBelowArg, hbel_args]) [] his_res (by simpa using hact)
            simp only [HaleNative.Spine.act] at hact_res
            have hca_eq : ctx.currentAction =
                .resume (s.arguments.map (Term.eval 128 (fun _ => 8)
                  (HaleNative.Spine.environment wit.xs))) none :=
              (Option.some.inj hact_res).symm
            obtain ⟨_, hres_ins, hres_st, _⟩ := hinv.childRes hch_t
            have hcurLo := hinv.curLo
            have hcStart := hctx.curStart
            have hcStop := hinv.curStop
            refine ⟨.resume s.arguments none, ctx.childOut, wit.resSpan, wit.resPtr,
              rfl, rfl, fun _ => ⟨none, rfl⟩, hmv.2, ?_, ?_, hres_st,
              Or.inr (Or.inl ⟨_, hca_eq, rfl⟩)⟩
            · simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hres_ins hcStop ⊢; omega
            · simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hres_ins ⊢; omega
          · have hb2_fin :
                ((finish ctx.e.output s v).bind fun row =>
                  some (some Cell.copied, { s with result := some row })) =
                some (optC, u) := by
              cases v <;> (try exact absurd rfl hvr) <;> simpa using hb2
            obtain ⟨rowPlan, hfin, hb3⟩ := bind_some_eq hb2_fin
            obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hb3)
            obtain ⟨hleaf_rp, hbel_rp⟩ := finish_belowArg hinv hfin
            have his_res := hk_res rowPlan rfl hleaf_rp (by simp [hcode_eq])
            have hact_rp := act_of_planIsResult (xs := wit.xs) hleaf_rp hbel_rp [] his_res
              (by simpa using hact)
            unfold finish at hfin
            simp only [Option.bind_eq_bind, Option.pure_def] at hfin
            obtain ⟨rBuilt, hinsp, hf1⟩ := bind_some_eq hfin
            obtain ⟨p, hv_blk, hvbp, _, _, _, _, hpack_none, hpack_res⟩ :=
              inspect_pack_sound hinv hinsp
            subst hv_blk
            have ht0_ev : t0.eval (entrySp ctx.e) w env = BitVec.ofNat 64 (wit.blkAddr p) :=
              hmv.2
            have hcStart := hctx.curStart
            have hcStop := hinv.curStop
            have hcurSpan_ins : (HaleMemory.Span.mk ctx.cur₀ (ast.cur - ctx.cur₀)).inside
                ctx.L.callerSpan := by
              have := hinv.curLo
              simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hcStop ⊢; omega
            have hcurSpan_stop :
                (HaleMemory.Span.mk ctx.cur₀ (ast.cur - ctx.cur₀)).stop ≤ ast.cur := by
              have := hinv.curLo
              simp only [HaleMemory.Span.stop]; omega
            cases hlk : rBuilt.link with
            | none =>
              rw [hlk] at hf1
              obtain ⟨_, hgn_ch, hf2⟩ := bind_some_eq hf1
              have hch_false : s.child = false := by
                simpa [Bool.not_eq_true'] using guard_eq_some hgn_ch
              obtain ⟨_, _, hf3⟩ := bind_some_eq hf2
              rw [hinv.childArgs.1 hch_false] at hf3
              simp only [List.isEmpty_nil, ite_true, Option.some.injEq] at hf3
              subst hf3
              obtain ⟨hall_s, hst_leaf⟩ := hpack_none hlk
              simp only [HaleNative.Spine.act, HaleNative.Spine.Plan.eval,
                Option.map_some, Option.some.injEq] at hact_rp
              refine ⟨.done rBuilt.tag rBuilt.fields, _, ⟨ctx.cur₀, ast.cur - ctx.cur₀⟩,
                wit.blkAddr p, rfl, rfl, ?_,
                ht0_ev, hcurSpan_ins, hcurSpan_stop, hst_leaf,
                Or.inl ⟨_, hact_rp.symm, hall_s, rfl⟩⟩
              intro hct
              rw [hch_false] at hct
              cases hct
            | some lk =>
              try rw [hlk] at hf1
              cases lk <;> try dsimp only at hf1 <;> try (cases hf1; done)
              obtain ⟨_, hg_ch, hf2⟩ := bind_some_eq hf1
              have hch_true : s.child = true := guard_eq_some hg_ch
              obtain ⟨_, _, hf3⟩ := bind_some_eq hf2
              have hne_args : s.arguments.isEmpty = false := by
                cases ha_eq : s.arguments with
                | nil => exact absurd ha_eq (hinv.childArgs.2.1 hmode hch_true).1
                | cons _ _ => rfl
              rw [hne_args] at hf3
              simp only [Bool.false_eq_true, ite_false, Option.some.injEq] at hf3
              subst hf3
              obtain ⟨_, hhas_s, hst_emit⟩ := hpack_res hlk
              simp only [HaleNative.Spine.act, Option.map_some, Option.some.injEq] at hact_rp
              exact ⟨.resume s.arguments (some (rBuilt.tag, rBuilt.fields)), _,
                ⟨ctx.cur₀, ast.cur - ctx.cur₀⟩, wit.blkAddr p, rfl, rfl,
                fun _ => ⟨some (rBuilt.tag, rBuilt.fields), rfl⟩,
                ht0_ev, hcurSpan_ins, hcurSpan_stop, hst_emit,
                Or.inr (Or.inr ⟨_, _, hact_rp.symm, hhas_s, rfl⟩)⟩
        obtain ⟨rowPlan, rawImg, rawSpan, rawPtr, rfl, rfl, hrem_rp, ht0_ev,
          hraw_ins, hraw_stop, hraw_st, hcases⟩ := hcopy_spec
        have hu_al : s.allocated ≤ ctx.allocBound := Nat.le_trans hk_alloc hk_bound
        have hfit_copy : ast.cur + ctx.subCopyCap ≤ ctx.L.callerSpan.stop := by
          have := hctx.curFit; have := hinv.localBound; have := hinv.curHi
          omega
        refine .onCallCopy hlen2
          (mid := fun rv astMid mMid =>
            ast.cur ≤ astMid.cur ∧
            astMid.cur ≤ ast.cur + ctx.subCopyCap ∧
            astMid.scopes = ast.scopes ∧
            ctx.outImg = rawImg ∧
            HaleTrace.Output.StoredImage 8 mMid ⟨ast.cur, astMid.cur - ast.cur⟩
              (imageNodes ctx.outImg) (toOutputImage ctx.outImg) rv.toNat ∧
            PreservedOutside ctx.L m mMid ast.cur astMid.cur)
          (fun eChild hpl => by
            rw [htake2] at hpl
            simp only [List.map_cons, List.map_nil, ht0_ev, ht1_ev] at hpl
            exact hctx.runWorkerCopy hmode rawImg hcases rawSpan rawPtr ast m
              hraw_ins hraw_stop hinv.curLo hfit_copy hraw_st eChild hpl)
          ?_
        intro rv astMid mMid ⟨hcur_le, hcur_hi, hsc_mid, _, hst_mid, hpres_mid⟩
        let wit' : FrameWit :=
          { wit with
              subCopyUsed := astMid.cur - ast.cur
              cpPtr := rv.toNat
              cpSpan := ⟨ast.cur, astMid.cur - ast.cur⟩ }
        let u' : Frame :=
          { s with result := some rowPlan, sites := s.sites ++ [some .copied] }
        have hsites_pre : ∀ i < s.sites.length, u'.sites[i]? = s.sites[i]? :=
          fun i hi => List.getElem?_append_left hi
        have hlen_le : s.sites.length ≤ u'.sites.length := by simp [u']
        have hcurMid_stop : astMid.cur ≤ ctx.L.callerSpan.stop := by omega
        have hsame_pre := fun {sp : HaleMemory.Span}
            (hsp : sp.inside ⟨ctx.cur₀, ast.cur - ctx.cur₀⟩) =>
          preserved_before_cur hctx.layoutValid hctx.curStart hinv.curLo hcur_le hcurMid_stop
            hpres_mid hsp
        apply hcont _ _ _ wit' rfl
        refine {
          sitesLen := by simp [u', hinv.sitesLen]
          curLo := Nat.le_trans hinv.curLo hcur_le
          localBound := hinv.localBound
          selfBound := hinv.selfBound
          copyBound := by dsimp only [wit', u']; simp; omega
          curHi := by dsimp only [wit']; have := hinv.curHi; omega
          curStop := hcurMid_stop
          memPres := hinv.memPres.trans_sub hpres_mid
            ⟨Nat.le_refl _, hcur_le, hinv.curLo, Nat.le_refl _⟩
          xsLen := hinv.xsLen
          xsBase := hinv.xsBase
          argsOk := fun r c hr =>
            lift_cellMeaning (wit := wit) hcur_le hsites_pre hlen_le (fun _ _ => rfl)
              ⟨[], (List.append_nil _).symm⟩
              (fun h => ⟨h, rfl⟩)
              (fun h => by rw [hres_n] at h; cases h)
              (hinv.argsOk r c hr)
          sitesOk := ?_
          blocksDisj := ?_
          writesOk := fun ent hent =>
            lift_writeHolds (wit := wit) hcur_le hsites_pre hlen_le (fun _ _ => rfl)
              ⟨[], (List.append_nil _).symm⟩
              (fun h => ⟨h, rfl⟩)
              (fun id sz hvb q hq => hsame_pre hvb.2.2.2.2 q hq)
              (hinv.writesOk ent hent)
          childArgs := hinv.childArgs
          childRes := ?_
          copiedRes := ?_
          scopesEq := hsc_mid.trans hinv.scopesEq
          scopesRel := ?_
        }
        · intro i c hi
          change (s.sites ++ [some .copied])[i]? = some (some c) at hi
          rw [List.getElem?_append] at hi
          split at hi
          · rename_i hlt
            have hne : i ≠ site := by rw [← hinv.sitesLen]; omega
            have ⟨hm1, hm2⟩ := hinv.sitesOk i c hi
            simp only [HaleTrace.Output.stepEnv, hne, ite_false]
            exact ⟨lift_cellMeaning (wit := wit) hcur_le hsites_pre hlen_le (fun _ _ => rfl)
                ⟨[], (List.append_nil _).symm⟩
                (fun h => ⟨h, rfl⟩) (fun h => by rw [hres_n] at h; cases h) hm1,
              lift_cellMeaning (wit := wit) hcur_le hsites_pre hlen_le (fun _ _ => rfl)
                ⟨[], (List.append_nil _).symm⟩
                (fun h => ⟨h, rfl⟩) (fun h => by rw [hres_n] at h; cases h) hm2⟩
          · cases hd : i - s.sites.length with
            | succ _ => rw [hd] at hi; simp at hi
            | zero =>
              have hieq : i = site := by rw [← hinv.sitesLen]; omega
              subst hieq; rw [hd] at hi
              simp only [List.getElem?_cons_zero, Option.some.injEq] at hi
              subst hi
              simp only [HaleTrace.Output.stepEnv, ite_true, mask_eight]
              have hcm : CellMeaning ctx u' wit' astMid.cur rv .copied :=
                ⟨rfl, by simp [wit', BitVec.ofNat_toNat, BitVec.setWidth_eq]⟩
              exact ⟨hcm, hcm⟩
        · intro id₁ sz₁ id₂ sz₂ h1 h2 hne
          change (s.sites ++ [some .copied])[id₁]? = _ at h1
          change (s.sites ++ [some .copied])[id₂]? = _ at h2
          rw [List.getElem?_append] at h1 h2
          have hlt1 : id₁ < s.sites.length := by
            split at h1
            · assumption
            · cases hd1 : id₁ - s.sites.length <;> rw [hd1] at h1 <;> simp at h1
          have hlt2 : id₂ < s.sites.length := by
            split at h2
            · assumption
            · cases hd2 : id₂ - s.sites.length <;> rw [hd2] at h2 <;> simp at h2
          simp only [hlt1, hlt2, ite_true] at h1 h2
          exact hinv.blocksDisj id₁ sz₁ id₂ sz₂ h1 h2 hne
        · intro hch
          obtain ⟨hhas, hins, hst_img, hdisj⟩ := hinv.childRes hch
          have hlo := hinv.curLo
          refine ⟨hhas, ?_, hst_img.congr (fun q hq => (hsame_pre hins q hq).symm),
            fun id sz hid => ?_⟩
          · dsimp only [wit']
            simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hins ⊢; omega
          · change (s.sites ++ [some .copied])[id]? = _ at hid
            rw [List.getElem?_append] at hid
            split at hid
            · dsimp only [wit']; exact hdisj id sz hid
            · cases hd : id - s.sites.length <;> rw [hd] at hid <;> simp at hid
        · intro res hres
          obtain rfl := Option.some.inj hres
          have hlo := hinv.curLo
          refine ⟨hmode, hrem_rp, ?_, hst_mid, fun id sz hid => ?_⟩
          · dsimp only [wit']
            simp only [HaleMemory.Span.inside, HaleMemory.Span.stop]; omega
          · change (s.sites ++ [some .copied])[id]? = _ at hid
            rw [List.getElem?_append] at hid
            split at hid
            · have ⟨hvb, _⟩ := (hinv.sitesOk id (.block id sz) hid).2
              have hins := hvb.2.2.2.2
              dsimp only [wit']
              simp only [HaleMemory.Span.disjoint, HaleMemory.Span.inside,
                HaleMemory.Span.stop] at hins ⊢
              omega
            · cases hd : id - s.sites.length <;> rw [hd] at hid <;> simp at hid
        · refine hinv.scopesRel.imp ?_
          intro sc rt ⟨hlt, hsi, hor⟩
          have hlt_s : sc.1 < s.sites.length := by rwa [hinv.sitesLen]
          have hne : sc.1 ≠ site := by omega
          exact ⟨by omega, by rw [hsites_pre sc.1 hlt_s, hsi],
            by simp [HaleTrace.Output.stepEnv, hne, hor]⟩

theorem onEvent_sound {capacity : Nat} {ctx : FrameCtx capacity}
    (hctx : ctx.Valid) {s : Frame} {wit : FrameWit}
    {env : Env} {site : Nat} {w : Nat → Nat} {ast : ArenaState} {m : HaleMemory.Bytes}
    (hinv : FrameInv ctx s wit env site w ast m)
    (hs_args_len : s.args.length ≤ ctx.e.params.length)
    {ev : Event} {nextCtrl : Control}
    {k : Frame → HaleNative.Spine.Plan × Nat}
    (hnorej : planNoReject (onEvent ctx.code ctx.inRow.tag ctx.fields s ev k).1 = true)
    (hnomulh : ctx.mode = .copy →
      noMulh (onEvent ctx.code ctx.inRow.tag ctx.fields s ev k).1 = true)
    (hbound : (onEvent ctx.code ctx.inRow.tag ctx.fields s ev k).2 ≤ ctx.allocBound)
    (hact : HaleNative.Spine.act wit.xs
      (onEvent ctx.code ctx.inRow.tag ctx.fields s ev k).1 = some ctx.currentAction)
    (hk_alloc : ∀ u, planNoReject (k u).1 = true → u.allocated ≤ (k u).2)
    (hk_child : ∀ u, ctx.code.copy.isSome = true →
      u.child = true → u.arguments ≠ [] →
      (∀ res, u.result = some res → ∃ em, res = .resume u.arguments em) →
      planNoStop (k u).1 = true ∧ planResumeArgsEq u.arguments (k u).1 = true)
    (hk_res : ∀ u res, u.result = some res → isLeafPlan res = true → ctx.code.copy.isSome = true →
      planIsResult res (k u).1 = true)
    (hk_exec : ∀ u wit' env' w' ast' m',
      u.args = s.args →
      FrameInv ctx u wit' env' (site + 1) w' ast' m' →
      planNoReject (k u).1 = true →
      (ctx.mode = .copy → noMulh (k u).1 = true) →
      (k u).2 ≤ ctx.allocBound →
      HaleNative.Spine.act wit'.xs (k u).1 = some ctx.currentAction →
      ExecProg ctx.L ctx.e ctx.entryScopes nextCtrl env' (site + 1) w' ast' m' (FramePost ctx)) :
    ExecProg ctx.L ctx.e ctx.entryScopes (.onEvent ev nextCtrl)
      env site w ast m (FramePost ctx) := by
  have step_case : ∀ (ev' : Event),
      onEvent ctx.code ctx.inRow.tag ctx.fields s ev k =
        (match step ctx.code ctx.inRow.tag ctx.fields s ev' with
         | none => (.reject, 0)
         | some (r, u) => k { u with sites := u.sites ++ [r] }) →
      ev = ev' →
      ExecProg ctx.L ctx.e ctx.entryScopes (.onEvent ev nextCtrl)
        env site w ast m (FramePost ctx) := by
    intro ev' hdef hev_eq
    subst hev_eq
    rw [hdef] at hnorej hnomulh hbound hact
    cases hst : step ctx.code ctx.inRow.tag ctx.fields s ev with
    | none => rw [hst] at hnorej; simp [planNoReject] at hnorej
    | some pair =>
      rw [hst] at hnorej hnomulh hbound hact
      rcases pair with ⟨optC, u⟩
      try dsimp only at hnorej hnomulh hbound hact
      have hu_args : ({ u with sites := u.sites ++ [optC] } : Frame).args = s.args := by
        cases ev with
        | load a kl =>
          simp only [step, Option.bind_eq_bind, Option.pure_def] at hst
          obtain ⟨_, _, h1⟩ := bind_some_eq hst
          obtain ⟨_, _, h2⟩ := bind_some_eq h1
          obtain ⟨_, _, h3⟩ := bind_some_eq h2
          obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj h3); rfl
        | store a ks v =>
          simp only [step, Option.bind_eq_bind, Option.pure_def] at hst
          obtain ⟨_, _, h1⟩ := bind_some_eq hst
          obtain ⟨u0, hput, h2⟩ := bind_some_eq h1
          obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj h2)
          exact (put_props hput).1
        | call fn all passed =>
          cases passed with | cons _ _ => simp [step] at hst | nil =>
          simp only [step] at hst
          unfold call at hst
          cases hself_b : (fn == ctx.code.self && !s.child && s.result.isNone) with
          | true =>
            simp only [hself_b, ite_true, Option.bind_eq_bind, Option.pure_def] at hst
            cases htk : all.take s.args.length with
            | nil => try rw [htk] at hst; try dsimp only at hst; cases hst
            | cons a tl1 =>
              cases tl1 with
              | nil => try rw [htk] at hst; try dsimp only at hst; cases hst
              | cons x rest =>
                try rw [htk] at hst
                try dsimp only at hst
                cases h1 : s.get (match ctx.code.copy with | some _ => a | none => x) with
                | none => try rw [h1] at hst; try dsimp only at hst; cases hst
                | some ca =>
                  try rw [h1] at hst
                  cases ca <;> try dsimp only at hst <;> try (cases hst; done)
                  cases h2 : s.get (match ctx.code.copy with | some _ => x | none => a) with
                  | none => try rw [h2] at hst; try dsimp only at hst; cases hst
                  | some cx =>
                    try rw [h2] at hst
                    cases cx <;> try dsimp only at hst <;> try (cases hst; done)
                    try dsimp only at hst
                    obtain ⟨_, _, hs1⟩ := bind_some_eq hst
                    obtain ⟨_, _, hs2⟩ := bind_some_eq hs1
                    obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj hs2); rfl
          | false =>
            simp only [hself_b, Bool.false_eq_true, ite_false] at hst
            cases hr_lk : ctx.code.roles.lookup fn with
            | some role =>
              try rw [hr_lk] at hst
              exact (role_call_props hst).1
            | none =>
              try rw [hr_lk] at hst
              cases hcp_b : ctx.code.copy with
              | none => try rw [hcp_b] at hst; try dsimp only at hst; cases hst
              | some copier =>
                try rw [hcp_b] at hst
                dsimp only [Option.bind_eq_bind, Option.pure_def] at hst
                obtain ⟨_, _, hc2⟩ := bind_some_eq hst
                obtain ⟨cvs, hcvs, hc3⟩ := bind_some_eq hc2
                clear hcvs
                cases cvs with | nil => try dsimp only at hc3; cases hc3 | cons v tl1 =>
                cases tl1 with | nil => try dsimp only at hc3; cases hc3 | cons ar tl2 =>
                cases ar <;> try dsimp only at hc3 <;> try (cases hc3; done)
                cases tl2 with | cons _ _ => try dsimp only at hc3; cases hc3 | nil =>
                cases v <;> (
                  try dsimp only at hc3
                  obtain ⟨_, _, hc4⟩ := bind_some_eq hc3
                  obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj hc4); rfl)
      cases ev with
      | load a kl =>
        obtain ⟨hkl, hcov, hinv'⟩ := step_load_sound hctx hinv hst
        exact .onLoad hkl hcov
          (hk_exec _ wit _ _ _ _ hu_args hinv' hnorej hnomulh hbound hact)
      | store a ks v =>
        obtain ⟨hks, hcov, hfit, hinv'⟩ := step_store_sound hctx hinv hst
        exact .onStore hks hcov hfit
          (hk_exec _ wit _ _ _ _ hu_args hinv' hnorej hnomulh hbound hact)
      | call fn all passed =>
        cases passed with
        | cons _ _ => simp [step] at hst
        | nil =>
          simp only [step] at hst
          unfold call at hst
          have hu_alloc : u.allocated ≤ (k { u with sites := u.sites ++ [optC] }).2 :=
            hk_alloc { u with sites := u.sites ++ [optC] } hnorej
          cases hself : (fn == ctx.code.self && !s.child && s.result.isNone) with
          | true =>
            simp only [hself, ite_true] at hst
            exact call_self_sound hctx hinv hs_args_len hself hst hact hu_alloc hbound
              (fun hc1 hc2 hc3 hc4 =>
                hk_child { u with sites := u.sites ++ [optC] } hc1 hc2 hc3 hc4)
              (fun env' ast' m' wit' hwit_xs hinv' =>
                hk_exec _ wit' env' _ ast' m' hu_args hinv' hnorej hnomulh hbound
                  (hwit_xs.symm ▸ hact))
          | false =>
            simp only [hself, Bool.false_eq_true, ite_false] at hst
            have hroles_eq : ctx.code.roles = ctx.e.roles := by
              unfold FrameCtx.code; cases ctx.mode <;> rfl
            rw [hroles_eq] at hst
            cases hrole : ctx.e.roles.lookup fn with
            | some role =>
              try rw [hrole] at hst
              exact call_role_sound hctx hinv hrole hst (Nat.le_trans hu_alloc hbound)
                (fun env' ast' m' wit' hwit_xs hinv' =>
                  hk_exec _ wit' env' _ ast' m' hu_args hinv' hnorej hnomulh hbound
                    (hwit_xs.symm ▸ hact))
            | none =>
              try rw [hrole] at hst
              exact call_copier_sound hctx hinv hst hact hu_alloc hbound
                (fun res hr hleaf hc =>
                  hk_res { u with sites := u.sites ++ [optC] } res hr hleaf hc)
                (fun env' ast' m' wit' hwit_xs hinv' =>
                  hk_exec _ wit' env' _ ast' m' hu_args hinv' hnorej hnomulh hbound
                    (hwit_xs.symm ▸ hact))
  cases ev with
  | load a kl => exact step_case (.load a kl) rfl rfl
  | store a ks v => exact step_case (.store a ks v) rfl rfl
  | call fn all passed =>
    cases passed with
    | cons p ps =>
      simp [onEvent, step, planNoReject] at hnorej
    | nil =>
      cases all with
      | nil => exact step_case (.call fn [] []) rfl rfl
      | cons a tl1 =>
        cases tl1 with
        | nil => exact step_case (.call fn [a] []) rfl rfl
        | cons b tl2 =>
          cases tl2 with
          | cons c tl3 => exact step_case (.call fn (a :: b :: c :: tl3) []) rfl rfl
          | nil =>
            by_cases hmh : (fn == mulHigh) = true
            · -- `mulHigh`
              have hfn : fn = mulHigh := eq_of_beq hmh
              subst hfn
              dsimp only [onEvent] at hnorej hnomulh hbound hact
              rw [ite_eq_left (by simp)] at hnorej hnomulh hbound hact
              cases hmode : ctx.mode with
              | copy =>
                have hnm := hnomulh hmode
                cases ha_c : scalar s a with
                | none => try rw [ha_c] at hnorej; simp [planNoReject] at hnorej
                | some _ =>
                  cases hb_c : scalar s b with
                  | none =>
                    try rw [ha_c] at hnorej; try rw [hb_c] at hnorej
                    simp [planNoReject] at hnorej
                  | some _ =>
                    try rw [ha_c] at hnm; try rw [hb_c] at hnm
                    simp [noMulh] at hnm
              | worker =>
                cases ha_sc : scalar s a with
                | none => try rw [ha_sc] at hnorej; simp [planNoReject] at hnorej
                | some x =>
                  cases hb_sc : scalar s b with
                  | none => try rw [ha_sc] at hnorej; try rw [hb_sc] at hnorej; simp [planNoReject] at hnorej
                  | some y =>
                    try rw [ha_sc] at hnorej; try rw [ha_sc] at hbound; try rw [ha_sc] at hact
                    try rw [hb_sc] at hnorej; try rw [hb_sc] at hbound; try rw [hb_sc] at hact
                    try dsimp only at hnorej hbound hact
                    obtain ⟨hbx, hex⟩ := scalar_sound hinv ha_sc
                    obtain ⟨hby, hey⟩ := scalar_sound hinv hb_sc
                    let i := wordCount s + 1 + s.temporaries
                    have hxs_i : wit.xs.length = wordCount s + 1 + s.temporaries := hinv.xsLen hmode
                    simp only [HaleNative.Spine.act, hxs_i, ite_true, ← hex, ← hey] at hact
                    change wit.xs.length = i at hxs_i
                    let prodVal := HaleNative.Arith.smulh
                      (a.eval (entrySp ctx.e) w env) (b.eval (entrySp ctx.e) w env)
                    let wit' : FrameWit := { wit with xs := wit.xs ++ [prodVal] }
                    let u : Frame :=
                      { s with temporaries := s.temporaries + 1,
                               sites := s.sites ++ [some (.scalar (.arg i))] }
                    have hsites_pre : ∀ j < s.sites.length, u.sites[j]? = s.sites[j]? :=
                      fun j hj => List.getElem?_append_left hj
                    have hlen_le : s.sites.length ≤ u.sites.length := by simp [u]
                    refine .onMulHigh ?_
                    refine hk_exec u wit'
                      (HaleTrace.Output.stepEnv env site prodVal)
                      (fun j => if j = site then 8 else w j) ast m rfl ?_
                      hnorej (fun hmc => nomatch hmode.symm.trans hmc) hbound hact
                    refine {
                      sitesLen := by simp [u, hinv.sitesLen]
                      curLo := hinv.curLo
                      localBound := hinv.localBound
                      selfBound := hinv.selfBound
                      copyBound := hinv.copyBound
                      curHi := hinv.curHi
                      curStop := hinv.curStop
                      memPres := hinv.memPres
                      xsLen := fun _ => by
                        have hw_eq : wordCount u = wordCount s := wordCount_eq_of_args_eq rfl
                        simp [wit', u, hw_eq, hxs_i, i]
                        omega
                      xsBase := fun j hj => by
                        have hj_lt : j < wit.xs.length :=
                          Nat.lt_of_not_le fun hge => by
                            have hb := hinv.xsBase j hj
                            rw [List.getElem?_eq_none hge, List.getElem?_eq_getElem hj] at hb
                            cases hb
                        dsimp only [wit']
                        rw [List.getElem?_append_left hj_lt]
                        exact hinv.xsBase j hj
                      argsOk := fun r c hr =>
                        lift_cellMeaning (wit := wit) (Nat.le_refl _) hsites_pre hlen_le
                          (fun _ _ => rfl)
                          ⟨[prodVal], rfl⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩)
                          (hinv.argsOk r c hr)
                      sitesOk := ?_
                      blocksDisj := ?_
                      writesOk := fun ent hent =>
                        lift_writeHolds (wit := wit) (Nat.le_refl _) hsites_pre hlen_le
                          (fun _ _ => rfl)
                          ⟨[prodVal], rfl⟩ (fun h => ⟨h, rfl⟩) (fun _ _ _ _ _ => rfl)
                          (hinv.writesOk ent hent)
                      childArgs := ⟨hinv.childArgs.1,
                        fun hmw hch => by
                          obtain ⟨hne, hbel⟩ := hinv.childArgs.2.1 hmw hch
                          refine ⟨hne, fun t ht => ?_⟩
                          dsimp only [wit']
                          exact termBelowArg_mono (by simp) (hbel t ht),
                        hinv.childArgs.2.2⟩
                      childRes := ?_
                      copiedRes := ?_
                      scopesEq := hinv.scopesEq
                      scopesRel := ?_
                    }
                    · intro idx c hidx
                      change (s.sites ++ [some (.scalar (.arg i))])[idx]? = some (some c) at hidx
                      rw [List.getElem?_append] at hidx
                      split at hidx
                      · rename_i hlt
                        have hne : idx ≠ site := by rw [← hinv.sitesLen]; omega
                        have ⟨hm1, hm2⟩ := hinv.sitesOk idx c hidx
                        simp only [HaleTrace.Output.stepEnv, hne, ite_false]
                        exact ⟨lift_cellMeaning (wit := wit) (Nat.le_refl _) hsites_pre hlen_le
                            (fun _ _ => rfl)
                            ⟨[prodVal], rfl⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) hm1,
                          lift_cellMeaning (wit := wit) (Nat.le_refl _) hsites_pre hlen_le
                            (fun _ _ => rfl)
                            ⟨[prodVal], rfl⟩ (fun h => ⟨h, rfl⟩) (fun h => ⟨h, rfl⟩) hm2⟩
                      · cases hd : idx - s.sites.length with
                        | succ _ => rw [hd] at hidx; simp at hidx
                        | zero =>
                          have hieq : idx = site := by rw [← hinv.sitesLen]; omega
                          subst hieq; rw [hd] at hidx
                          simp only [List.getElem?_cons_zero, Option.some.injEq] at hidx
                          subst hidx
                          simp only [HaleTrace.Output.stepEnv, ite_true, mask_eight]
                          have hcm : CellMeaning ctx u wit' ast.cur prodVal (.scalar (.arg i)) := by
                            refine ⟨by simp [wit', termBelowArg, hxs_i], ?_⟩
                            dsimp only [wit', Term.eval, HaleNative.Spine.environment]
                            rw [← hxs_i, List.getElem?_append_right (Nat.le_refl _), Nat.sub_self]
                            rfl
                          exact ⟨hcm, hcm⟩
                    · intro id₁ sz₁ id₂ sz₂ h1 h2 hne
                      change (s.sites ++ [some (.scalar (.arg i))])[id₁]? = _ at h1
                      change (s.sites ++ [some (.scalar (.arg i))])[id₂]? = _ at h2
                      rw [List.getElem?_append] at h1 h2
                      have hlt1 : id₁ < s.sites.length := by
                        split at h1
                        · assumption
                        · cases hd1 : id₁ - s.sites.length <;> rw [hd1] at h1 <;> simp at h1
                      have hlt2 : id₂ < s.sites.length := by
                        split at h2
                        · assumption
                        · cases hd2 : id₂ - s.sites.length <;> rw [hd2] at h2 <;> simp at h2
                      simp only [hlt1, hlt2, ite_true] at h1 h2
                      exact hinv.blocksDisj id₁ sz₁ id₂ sz₂ h1 h2 hne
                    · intro hch
                      obtain ⟨hhas, hins, hst_img, hdisj⟩ := hinv.childRes hch
                      refine ⟨hhas, hins, hst_img, fun id sz hid => ?_⟩
                      change (s.sites ++ [some (.scalar (.arg i))])[id]? = _ at hid
                      rw [List.getElem?_append] at hid
                      split at hid
                      · exact hdisj id sz hid
                      · cases hd : id - s.sites.length <;> rw [hd] at hid <;> simp at hid
                    · intro res hres
                      obtain ⟨hmw, hrem, hins, hst_img, hdisj⟩ := hinv.copiedRes res hres
                      refine ⟨hmw, hrem, hins, hst_img, fun id sz hid => ?_⟩
                      change (s.sites ++ [some (.scalar (.arg i))])[id]? = _ at hid
                      rw [List.getElem?_append] at hid
                      split at hid
                      · exact hdisj id sz hid
                      · cases hd : id - s.sites.length <;> rw [hd] at hid <;> simp at hid
                    · refine hinv.scopesRel.imp ?_
                      intro sc rt ⟨hlt, hsi, hor⟩
                      have hlt_s : sc.1 < s.sites.length := by rwa [hinv.sitesLen]
                      have hne : sc.1 ≠ site := by omega
                      exact ⟨by omega, by rw [hsites_pre sc.1 hlt_s, hsi],
                        by simp [HaleTrace.Output.stepEnv, hne, hor]⟩
            · exact step_case (.call fn [a, b] []) (by dsimp only [onEvent]; rw [ite_eq_right hmh]) rfl

theorem onEvents_sound {capacity : Nat} {ctx : FrameCtx capacity}
    (hctx : ctx.Valid) :
    ∀ (es : List Event) {s : Frame} {wit : FrameWit}
      {env : Env} {site : Nat} {w : Nat → Nat} {ast : ArenaState} {m : HaleMemory.Bytes}
      {base size bytes nextPc : Nat} {st' : State}
      {k : Frame → HaleNative.Spine.Plan × Nat},
      FrameInv ctx s wit env site w ast m →
      s.args.length ≤ ctx.e.params.length →
      planNoReject (onEvents ctx.code ctx.inRow.tag ctx.fields s es k).1 = true →
      (ctx.mode = .copy →
        noMulh (onEvents ctx.code ctx.inRow.tag ctx.fields s es k).1 = true) →
      (onEvents ctx.code ctx.inRow.tag ctx.fields s es k).2 ≤ ctx.allocBound →
      HaleNative.Spine.act wit.xs
        (onEvents ctx.code ctx.inRow.tag ctx.fields s es k).1 = some ctx.currentAction →
      (∀ u, planNoReject (k u).1 = true → u.allocated ≤ (k u).2) →
      (∀ u, ctx.code.copy.isSome = true →
        u.child = true → u.arguments ≠ [] →
        (∀ res, u.result = some res → ∃ em, res = .resume u.arguments em) →
        planNoStop (k u).1 = true ∧ planResumeArgsEq u.arguments (k u).1 = true) →
      (∀ u res, u.result = some res → isLeafPlan res = true → ctx.code.copy.isSome = true →
        planIsResult res (k u).1 = true) →
      (∀ u wit' env' w' ast' m',
        u.args = s.args →
        FrameInv ctx u wit' env' (site + es.length) w' ast' m' →
        planNoReject (k u).1 = true →
        (ctx.mode = .copy → noMulh (k u).1 = true) →
        (k u).2 ≤ ctx.allocBound →
        HaleNative.Spine.act wit'.xs (k u).1 = some ctx.currentAction →
        ExecProg ctx.L ctx.e ctx.entryScopes (.window base size bytes nextPc st')
          env' (site + es.length) w' ast' m' (FramePost ctx)) →
      ExecProg ctx.L ctx.e ctx.entryScopes (.events es base size bytes nextPc st')
        env site w ast m (FramePost ctx)
  | [], s, wit, env, site, w, ast, m, _, _, _, _, _, _,
      hinv, _, hnorej, hnomulh, hbound, hact, _, _, _, hk_exec =>
    .evNil (by
      simpa [Nat.add_zero] using hk_exec s wit env w ast m rfl
        (by simpa [Nat.add_zero] using hinv) hnorej hnomulh hbound hact)
  | ev :: es, s, wit, env, site, w, ast, m, base, size, bytes, nextPc, st', k,
      hinv, hs_len, hnorej, hnomulh, hbound, hact, hk_alloc, hk_child, hk_res, hk_exec => by
    refine .evCons ?_
    exact onEvent_sound hctx hinv hs_len hnorej hnomulh hbound hact
      (fun u hu =>
        allocated_le_onEvents ctx.code ctx.inRow.tag ctx.fields es u k hk_alloc hu)
      (fun u hcp hch hne hr =>
        onEvents_worker_child_props ctx.code ctx.inRow.tag ctx.fields es u k
          (fun u' h1 h2 h3 => by
            have := hk_child u' hcp h1 (h2 ▸ hne) (fun res hres => h2 ▸ h3 res hres)
            simpa [h2] using this)
          hch hne hr)
      (fun u res hr hleaf hcp =>
        onEvents_planIsResult ctx.code ctx.inRow.tag ctx.fields es u k
          (fun u' hr' => hk_res u' res hr' hleaf hcp) hr)
      (fun u wit' env' w' ast' m' hu_args hinv' hnr' hnm' hb' ha' =>
        onEvents_sound hctx es hinv' (hu_args ▸ hs_len) hnr' hnm' hb' ha'
          hk_alloc hk_child hk_res
          (fun u2 wit2 env2 w2 ast2 m2 hu2 hinv2 hnr2 hnm2 hb2 ha2 => by
            have hadd : site + 1 + es.length = site + (ev :: es).length := by simp; omega
            rw [hadd] at hinv2 ⊢
            exact hk_exec u2 wit2 env2 w2 ast2 m2 (hu2.trans hu_args) hinv2 hnr2 hnm2 hb2 ha2))

theorem followTree_sound {capacity : Nat} {ctx : FrameCtx capacity}
    (hctx : ctx.Valid) :
    ∀ (tr : Tree) {s : Frame} {wit : FrameWit}
      {env : Env} {site : Nat} {w : Nat → Nat} {ast : ArenaState} {m : HaleMemory.Bytes},
      FrameInv ctx s wit env site w ast m →
      s.args.length ≤ ctx.e.params.length →
      planNoReject (followTree ctx.code ctx.inRow.tag ctx.fields tr s).1 = true →
      (ctx.mode = .copy →
        noMulh (followTree ctx.code ctx.inRow.tag ctx.fields tr s).1 = true) →
      (followTree ctx.code ctx.inRow.tag ctx.fields tr s).2 ≤ ctx.allocBound →
      HaleNative.Spine.act wit.xs
        (followTree ctx.code ctx.inRow.tag ctx.fields tr s).1 = some ctx.currentAction →
      ExecProg ctx.L ctx.e ctx.entryScopes (.tree tr) env site w ast m (FramePost ctx)
  | .halt, _, _, _, _, _, _, _, _, _, hnr, _, _, _
  | .stuck _, _, _, _, _, _, _, _, _, _, hnr, _, _, _ => by
    simp [followTree, planNoReject] at hnr
  | .ret v, s, wit, env, site, w, ast, m, hinv, _, hnr, _, hbound, hact => by
    dsimp only [followTree] at hnr hbound hact
    cases hlive : s.live with
    | true => simp [hlive, planNoReject] at hnr
    | false =>
      simp only [hlive, Bool.false_eq_true, ite_false] at hnr hbound hact
      have hsc_nil : s.scopes = [] := by
        unfold Frame.live at hlive
        simpa [Bool.not_eq_false', List.isEmpty_iff] using hlive
      have hloc_nil : wit.localScopes = [] := by
        have hrel := hinv.scopesRel
        rw [hsc_nil] at hrel
        exact forall2_nil_inv hrel
      have hast_scopes : ast.scopes = ctx.entryScopes := by
        rw [hinv.scopesEq, hloc_nil, List.nil_append]
      have hself_le : wit.subSelfUsed ≤ ctx.subSelfCap := by
        have := hinv.selfBound; split at this <;> omega
      have hcopy_le : wit.subCopyUsed ≤ ctx.subCopyCap := by
        have := hinv.copyBound; split at this <;> omega
      cases hmode : ctx.mode with
      | worker =>
        have hcode_eq :
            ctx.code = ⟨ctx.e.worker, some (ctx.e.copier : Int), ctx.e.roles, ctx.e.output⟩ := by
          simp [FrameCtx.code, hmode]
        try rw [hcode_eq] at hnr; try rw [hcode_eq] at hbound; try rw [hcode_eq] at hact
        try dsimp only at hnr hbound hact
        cases hgv : s.get v with
        | none => try rw [hgv] at hnr; simp [planNoReject] at hnr
        | some cv =>
          try rw [hgv] at hnr; try rw [hgv] at hbound; try rw [hgv] at hact
          cases cv <;> try (simp [planNoReject] at hnr; done)
          cases hrs : s.result with
          | none => try rw [hrs] at hnr; simp [planNoReject] at hnr
          | some res =>
            try rw [hrs] at hnr; try rw [hrs] at hbound
            try dsimp only at hbound
            obtain ⟨_, hv_ev⟩ := get_sound hinv hgv
            obtain ⟨_, _, hcp_ins, hcp_st, _⟩ := hinv.copiedRes res hrs
            have hcurLo := hinv.curLo
            have hcStart := hctx.curStart
            have hcStop := hinv.curStop
            have hcs := hctx.layoutValid.callerStop
            have hcp_lt : wit.cpPtr < 2^64 :=
              hcp_st.ptr_lt (by decide) (by
                simp only [HaleMemory.Span.inside, HaleMemory.Span.stop]
                  at hcp_ins hcStop hcs ⊢
                omega)
            have hv_nat : (v.eval (entrySp ctx.e) w env).toNat = wit.cpPtr := by
              rw [hv_ev, BitVec.toNat_ofNat, Nat.mod_eq_of_lt hcp_lt]
            refine .treeRet hast_scopes ⟨hinv.curLo, ?_, hast_scopes, ?_, hinv.memPres⟩
            · have := hinv.localBound; have := hinv.curHi; omega
            · rw [hv_nat]; exact storedImage_widen hcp_ins hcp_st
      | copy =>
        have hcode_eq : ctx.code = ⟨ctx.e.copier, none, ctx.e.roles, ctx.e.output⟩ := by
          simp [FrameCtx.code, hmode]
        try rw [hcode_eq] at hnr; try rw [hcode_eq] at hbound; try rw [hcode_eq] at hact
        try dsimp only at hnr hbound hact
        cases hgv : s.get v with
        | none => try rw [hgv] at hnr; simp [planNoReject] at hnr
        | some cv =>
          try rw [hgv] at hnr; try rw [hgv] at hbound; try rw [hgv] at hact
          cases hrs : s.result with
          | some _ => try rw [hrs] at hnr; simp [planNoReject] at hnr
          | none =>
            try rw [hrs] at hnr; try rw [hrs] at hbound; try rw [hrs] at hact
            try dsimp only at hnr hbound hact
            cases hfin : finish ctx.e.output s cv with
            | none => try rw [hfin] at hnr; simp [planNoReject] at hnr
            | some fp =>
              try rw [hfin] at hnr; try rw [hfin] at hbound; try rw [hfin] at hact
              cases fp <;> try (simp [planNoReject] at hnr; done)
              rename_i t fTerms
              try dsimp only at hbound hact
              obtain ⟨hca_eq, _, hout_leaf, hout_child⟩ := hctx.copySpec hmode
              rw [hca_eq] at hact
              simp only [HaleNative.Spine.act, HaleNative.Spine.Plan.eval,
                Option.map_some, Option.some.injEq, HaleNative.Spine.Action.stop.injEq] at hact
              unfold finish at hfin
              simp only [Option.bind_eq_bind, Option.pure_def] at hfin
              obtain ⟨rBuilt, hinsp, hf1⟩ := bind_some_eq hfin
              obtain ⟨p, hcv_blk, hvbp, _, _, _, _, hpack_none, hpack_res⟩ :=
                inspect_pack_sound hinv hinsp
              subst hcv_blk
              obtain ⟨_, hv_ev⟩ := get_sound hinv hgv
              have hcStart := hctx.curStart
              have hcStop := hinv.curStop
              have hcs := hctx.layoutValid.callerStop
              have hp_lt : wit.blkAddr p < 2^64 := by
                have hins := hvbp.2.2.2.2
                simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hins hcStop hcs; omega
              have hv_nat : (v.eval (entrySp ctx.e) w env).toNat = wit.blkAddr p := by
                rw [hv_ev, BitVec.toNat_ofNat, Nat.mod_eq_of_lt hp_lt]
              rw [hinv.childArgs.2.2 hmode] at hf1
              cases hlk : rBuilt.link with
              | none =>
                try rw [hlk] at hf1
                obtain ⟨_, hgn_ch, hf2⟩ := bind_some_eq hf1
                have hch_false : s.child = false := by
                  simpa [Bool.not_eq_true'] using guard_eq_some hgn_ch
                obtain ⟨_, _, hf3⟩ := bind_some_eq hf2
                simp only [List.isEmpty_nil, ite_true, Option.some.injEq,
                  HaleNative.Spine.Plan.done.injEq] at hf3
                rcases hf3 with ⟨rfl, rfl⟩
                obtain ⟨hall_s, hst_leaf⟩ := hpack_none hlk
                have hall_in : ctx.inRow.fields.all Option.isSome = true := by
                  rwa [← hact]
                refine .treeRet hast_scopes ⟨hinv.curLo, ?_, hast_scopes, ?_, hinv.memPres⟩
                · have := hinv.localBound; have := hinv.curHi; omega
                · rw [hv_nat, hout_leaf hall_in, ← hact]; exact hst_leaf
              | some lk =>
                try rw [hlk] at hf1
                cases lk <;> try dsimp only at hf1 <;> try (cases hf1; done)
                obtain ⟨_, hg_ch, hf2⟩ := bind_some_eq hf1
                have hch_true : s.child = true := guard_eq_some hg_ch
                obtain ⟨_, _, hf3⟩ := bind_some_eq hf2
                simp only [List.isEmpty_nil, ite_true, Option.some.injEq,
                  HaleNative.Spine.Plan.done.injEq] at hf3
                rcases hf3 with ⟨rfl, rfl⟩
                obtain ⟨_, _, hst_child⟩ := hpack_res hlk
                have hhas_in : ctx.inRow.fields.contains none = true :=
                  (hinv.childRes hch_true).1
                obtain ⟨hco_eq, hout_eq⟩ := hout_child hhas_in
                refine .treeRet hast_scopes ⟨hinv.curLo, ?_, hast_scopes, ?_, hinv.memPres⟩
                · have := hinv.localBound; have := hinv.curHi; omega
                · rw [hv_nat, hout_eq, ← hco_eq, ← hact]; exact hst_child
  | .step ev rest, s, wit, env, site, w, ast, m, hinv, hs_len, hnr, hnm, hbound, hact =>
    .treeStep (onEvent_sound hctx hinv hs_len hnr hnm hbound hact
      (fun u hu => allocated_le_followTree ctx.code ctx.inRow.tag ctx.fields rest u hu)
      (fun u hcp hch hne hr =>
        followTree_worker_child_props ctx.code ctx.inRow.tag ctx.fields hcp rest u hch hne hr)
      (fun u res hr hleaf hcp =>
        followTree_planIsResult ctx.code ctx.inRow.tag ctx.fields hcp hleaf rest u hr)
      (fun u wit' env' w' ast' m' hu_args hinv' hnr' hnm' hb' ha' =>
        followTree_sound hctx rest hinv' (hu_args ▸ hs_len) hnr' hnm' hb' ha'))
  | .branch b yes no, s, wit, env, site, w, ast, m, hinv, hs_len, hnr, hnm, hbound, hact => by
    dsimp only [followTree] at hnr hnm hbound hact
    cases htest : test s b with
    | none => try rw [htest] at hnr; simp [planNoReject] at hnr
    | some tt =>
      try rw [htest] at hnr; try rw [htest] at hnm; try rw [htest] at hbound; try rw [htest] at hact
      try dsimp only at hnr hnm hbound hact
      obtain ⟨_, _, hholds, hfixed_holds⟩ := test_sound hinv htest
      cases hfx : (fixed tt.a && fixed tt.b) with
      | true =>
        simp only [hfx, ite_true] at hnr hnm hbound hact
        have heq_f := hfixed_holds hfx
        cases hh : tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment []) with
        | true =>
          simp only [hh, ite_true] at hnr hnm hbound hact
          exact .treeBranchYes (heq_f.trans hh)
            (followTree_sound hctx yes hinv hs_len hnr hnm hbound hact)
        | false =>
          simp only [hh, Bool.false_eq_true, ite_false] at hnr hnm hbound hact
          exact .treeBranchNo (heq_f.trans hh)
            (followTree_sound hctx no hinv hs_len hnr hnm hbound hact)
      | false =>
        simp only [hfx, Bool.false_eq_true, ite_false] at hnr hnm hbound hact
        simp only [planNoReject, Bool.and_eq_true] at hnr
        have hay : (followTree ctx.code ctx.inRow.tag ctx.fields yes s).2 ≤ ctx.allocBound :=
          Nat.le_trans (Nat.le_max_left _ _) hbound
        have han : (followTree ctx.code ctx.inRow.tag ctx.fields no s).2 ≤ ctx.allocBound :=
          Nat.le_trans (Nat.le_max_right _ _) hbound
        dsimp only [HaleNative.Spine.act] at hact
        cases hh : tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment wit.xs) with
        | true =>
          simp only [hh, ite_true] at hact
          exact .treeBranchYes (hholds.trans hh)
            (followTree_sound hctx yes hinv hs_len hnr.1
              (fun hc => by have := hnm hc; simp only [noMulh, Bool.and_eq_true] at this; exact this.1)
              hay hact)
        | false =>
          simp only [hh, Bool.false_eq_true, ite_false] at hact
          exact .treeBranchNo (hholds.trans hh)
            (followTree_sound hctx no hinv hs_len hnr.2
              (fun hc => by have := hnm hc; simp only [noMulh, Bool.and_eq_true] at this; exact this.2)
              han hact)

theorem walkArms_sound {capacity : Nat} {ctx : FrameCtx capacity}
    {s : Frame} {wit : FrameWit}
    {env : Env} {site : Nat} {w : Nat → Nat} {ast : ArenaState} {m : HaleMemory.Bytes}
    {base size bytes fallback : Nat}
    (hinv : FrameInv ctx s wit env site w ast m)
    (k : Nat → State → HaleNative.Spine.Plan × Nat)
    (hk : ∀ pc' st'', st''.site = site →
      planNoReject (k pc' st'').1 = true →
      (ctx.mode = .copy → noMulh (k pc' st'').1 = true) →
      (k pc' st'').2 ≤ ctx.allocBound →
      HaleNative.Spine.act wit.xs (k pc' st'').1 = some ctx.currentAction →
      ExecProg ctx.L ctx.e ctx.entryScopes (.window base size bytes pc' st'')
        env site w ast m (FramePost ctx)) :
    ∀ (arms : List (Test × Nat)) (st' : State),
      st'.site = site →
      planNoReject (walkArms s k fallback arms st').1 = true →
      (ctx.mode = .copy → noMulh (walkArms s k fallback arms st').1 = true) →
      (walkArms s k fallback arms st').2 ≤ ctx.allocBound →
      HaleNative.Spine.act wit.xs (walkArms s k fallback arms st').1 = some ctx.currentAction →
      ExecProg ctx.L ctx.e ctx.entryScopes
        (.window base size bytes
          (resolveTable (entrySp ctx.e) w env arms fallback st').1
          (resolveTable (entrySp ctx.e) w env arms fallback st').2)
        env site w ast m (FramePost ctx)
  | [], st', hst_site, hnr, hnm, hbound, hact =>
    hk fallback st' hst_site hnr hnm hbound hact
  | (t, target) :: rest, st', hst_site, hnr, hnm, hbound, hact => by
    dsimp only [walkArms] at hnr hnm hbound hact
    cases hnm_t : t.hasMarker with
    | true => simp [hnm_t, planNoReject] at hnr
    | false =>
      simp only [hnm_t, Bool.false_eq_true, ite_false] at hnr hnm hbound hact
      cases htest : test s t with
      | none => try rw [htest] at hnr; simp [planNoReject] at hnr
      | some tt =>
        try rw [htest] at hnr; try rw [htest] at hnm; try rw [htest] at hbound; try rw [htest] at hact
        try dsimp only at hnr hnm hbound hact
        obtain ⟨_, _, hholds, hfixed_holds⟩ := test_sound hinv htest
        cases hfx : (fixed tt.a && fixed tt.b) with
        | true =>
          simp only [hfx, ite_true] at hnr hnm hbound hact
          have heq_f := hfixed_holds hfx
          cases hh : tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment []) with
          | true =>
            simp only [hh, ite_true] at hnr hnm hbound hact
            have ht_true := heq_f.trans hh
            dsimp only [resolveTable]; simp only [ht_true, ite_true]
            exact hk target { st' with facts := (t, true) :: st'.facts }
              hst_site hnr hnm hbound hact
          | false =>
            simp only [hh, Bool.false_eq_true, ite_false] at hnr hnm hbound hact
            have ht_false := heq_f.trans hh
            dsimp only [resolveTable]; simp only [ht_false, Bool.false_eq_true, ite_false]
            exact walkArms_sound hinv k hk rest { st' with facts := (t, false) :: st'.facts }
              hst_site hnr hnm hbound hact
        | false =>
          simp only [hfx, Bool.false_eq_true, ite_false] at hnr hnm hbound hact
          simp only [planNoReject, Bool.and_eq_true] at hnr
          have hay : (k target { st' with facts := (t, true) :: st'.facts }).2 ≤ ctx.allocBound :=
            Nat.le_trans (Nat.le_max_left _ _) hbound
          have han : (walkArms s k fallback rest { st' with facts := (t, false) :: st'.facts }).2 ≤
              ctx.allocBound :=
            Nat.le_trans (Nat.le_max_right _ _) hbound
          dsimp only [HaleNative.Spine.act] at hact
          cases hh : tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment wit.xs) with
          | true =>
            simp only [hh, ite_true] at hact
            have ht_true := hholds.trans hh
            dsimp only [resolveTable]; simp only [ht_true, ite_true]
            exact hk target { st' with facts := (t, true) :: st'.facts } hst_site hnr.1
              (fun hc => by have := hnm hc; simp only [noMulh, Bool.and_eq_true] at this; exact this.1)
              hay hact
          | false =>
            simp only [hh, Bool.false_eq_true, ite_false] at hact
            have ht_false := hholds.trans hh
            dsimp only [resolveTable]; simp only [ht_false, Bool.false_eq_true, ite_false]
            exact walkArms_sound hinv k hk rest { st' with facts := (t, false) :: st'.facts }
              hst_site hnr.2
              (fun hc => by have := hnm hc; simp only [noMulh, Bool.and_eq_true] at this; exact this.2)
              han hact

theorem walkWindow_sound {capacity : Nat} {ctx : FrameCtx capacity}
    (hctx : ctx.Valid) {base size bytes : Nat} :
    ∀ (fuel pc : Nat) (st : State) {s : Frame} {wit : FrameWit}
      {env : Env} {site : Nat} {w : Nat → Nat} {ast : ArenaState} {m : HaleMemory.Bytes},
      FrameInv ctx s wit env site w ast m →
      s.args.length ≤ ctx.e.params.length →
      planNoReject
        (walkWindow ctx.e.arm ctx.code ctx.inRow.tag ctx.fields base size bytes
          ctx.e.tables ctx.e.quiet fuel pc st s).1 = true →
      (ctx.mode = .copy →
        noMulh
          (walkWindow ctx.e.arm ctx.code ctx.inRow.tag ctx.fields base size bytes
            ctx.e.tables ctx.e.quiet fuel pc st s).1 = true) →
      (walkWindow ctx.e.arm ctx.code ctx.inRow.tag ctx.fields base size bytes
        ctx.e.tables ctx.e.quiet fuel pc st s).2 ≤ ctx.allocBound →
      HaleNative.Spine.act wit.xs
        (walkWindow ctx.e.arm ctx.code ctx.inRow.tag ctx.fields base size bytes
          ctx.e.tables ctx.e.quiet fuel pc st s).1 = some ctx.currentAction →
      ExecProg ctx.L ctx.e ctx.entryScopes (.window base size bytes pc st)
        env site w ast m (FramePost ctx)
  | 0, _, _, _, _, _, _, _, _, _, _, _, hnr, _, _, _ => by
    simp [walkWindow, planNoReject] at hnr
  | fuel + 1, pc, st, s, wit, env, site, w, ast, m,
      hinv, hs_len, hnr, hnm, hbound, hact => by
    dsimp only [walkWindow] at hnr hnm hbound hact
    cases hsite_ne : (s.sites.length != st.site) with
    | true => simp [hsite_ne, planNoReject] at hnr
    | false =>
      simp only [hsite_ne, Bool.false_eq_true, ite_false] at hnr hnm hbound hact
      cases hstep :
          stepEntryWindow ctx.e.arm base size bytes ctx.e.tables ctx.e.quiet pc st with
      | none => try rw [hstep] at hnr; simp [planNoReject] at hnr
      | some stp =>
        try rw [hstep] at hnr; try rw [hstep] at hnm; try rw [hstep] at hbound; try rw [hstep] at hact
        cases stp with
        | go pc' st' =>
          try dsimp only at hnr hnm hbound hact
          cases hst'_ne : (st'.site != s.sites.length) with
          | true => simp [hst'_ne, planNoReject] at hnr
          | false =>
            simp only [hst'_ne, Bool.false_eq_true, ite_false] at hnr hnm hbound hact
            exact .winGo hstep
              (walkWindow_sound hctx fuel pc' st' hinv hs_len hnr hnm hbound hact)
        | events es pc' st' =>
          try dsimp only at hnr hnm hbound hact
          cases hes_ok : (es.any Event.hasMarker || st'.site != s.sites.length + es.length) with
          | true => simp [hes_ok, planNoReject] at hnr
          | false =>
            simp only [hes_ok, Bool.false_eq_true, ite_false] at hnr hnm hbound hact
            exact .winEvents hstep
              (onEvents_sound hctx es hinv hs_len hnr hnm hbound hact
                (fun u hu =>
                  allocated_le_walkWindow ctx.e.arm ctx.code ctx.inRow.tag ctx.fields
                    base size bytes ctx.e.tables ctx.e.quiet fuel pc' st' u hu)
                (fun u hcp hch hne hr =>
                  walkWindow_worker_child_props ctx.e.arm ctx.code ctx.inRow.tag ctx.fields
                    base size bytes ctx.e.tables ctx.e.quiet hcp fuel pc' st' u hch hne hr)
                (fun u res hr hleaf hcp =>
                  walkWindow_planIsResult ctx.e.arm ctx.code ctx.inRow.tag ctx.fields
                    base size bytes ctx.e.tables ctx.e.quiet hcp hleaf fuel pc' st' u hr)
                (fun u wit' env' w' ast' m' hu_args hinv' hnr' hnm' hb' ha' =>
                  walkWindow_sound hctx fuel pc' st' hinv' (hu_args ▸ hs_len)
                    hnr' hnm' hb' ha'))
        | fork t yes no st' =>
          try dsimp only at hnr hnm hbound hact
          cases hfk_ok : (t.hasMarker || st'.site != s.sites.length) with
          | true => simp [hfk_ok, planNoReject] at hnr
          | false =>
            simp only [hfk_ok, Bool.false_eq_true, ite_false] at hnr hnm hbound hact
            cases htest : test s t with
            | none => try rw [htest] at hnr; simp [planNoReject] at hnr
            | some tt =>
              try rw [htest] at hnr; try rw [htest] at hnm; try rw [htest] at hbound; try rw [htest] at hact
              try dsimp only at hnr hnm hbound hact
              obtain ⟨_, _, hholds, hfixed_holds⟩ := test_sound hinv htest
              cases hfx : (fixed tt.a && fixed tt.b) with
              | true =>
                simp only [hfx, ite_true] at hnr hnm hbound hact
                have heq_f := hfixed_holds hfx
                cases hh : tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment []) with
                | true =>
                  simp only [hh, ite_true] at hnr hnm hbound hact
                  exact .winForkYes hstep (heq_f.trans hh)
                    (walkWindow_sound hctx fuel yes { st' with facts := (t, true) :: st'.facts }
                      hinv hs_len hnr hnm hbound hact)
                | false =>
                  simp only [hh, Bool.false_eq_true, ite_false] at hnr hnm hbound hact
                  exact .winForkNo hstep (heq_f.trans hh)
                    (walkWindow_sound hctx fuel no { st' with facts := (t, false) :: st'.facts }
                      hinv hs_len hnr hnm hbound hact)
              | false =>
                simp only [hfx, Bool.false_eq_true, ite_false] at hnr hnm hbound hact
                simp only [planNoReject, Bool.and_eq_true] at hnr
                have hay := Nat.le_trans (Nat.le_max_left _ _) hbound
                have han := Nat.le_trans (Nat.le_max_right _ _) hbound
                dsimp only [HaleNative.Spine.act] at hact
                cases hh : tt.holds 128 (fun _ => 8) (HaleNative.Spine.environment wit.xs) with
                | true =>
                  simp only [hh, ite_true] at hact
                  exact .winForkYes hstep (hholds.trans hh)
                    (walkWindow_sound hctx fuel yes { st' with facts := (t, true) :: st'.facts }
                      hinv hs_len hnr.1
                      (fun hc => by
                        have := hnm hc
                        simp only [noMulh, Bool.and_eq_true] at this; exact this.1)
                      hay hact)
                | false =>
                  simp only [hh, Bool.false_eq_true, ite_false] at hact
                  exact .winForkNo hstep (hholds.trans hh)
                    (walkWindow_sound hctx fuel no { st' with facts := (t, false) :: st'.facts }
                      hinv hs_len hnr.2
                      (fun hc => by
                        have := hnm hc
                        simp only [noMulh, Bool.and_eq_true] at this; exact this.2)
                      han hact)
        | table arms fallback st' =>
          try dsimp only at hnr hnm hbound hact
          cases htb_ok : (st'.site != s.sites.length) with
          | true => simp [htb_ok, planNoReject] at hnr
          | false =>
            simp only [htb_ok, Bool.false_eq_true, ite_false] at hnr hnm hbound hact
            have hst'_site : st'.site = site := by
              rw [hinv.sitesLen] at htb_ok
              simpa [bne_eq_false_iff_eq] using htb_ok
            exact .winTable hstep
              (walkArms_sound hinv
                (fun pc' st'' =>
                  walkWindow ctx.e.arm ctx.code ctx.inRow.tag ctx.fields base size bytes
                    ctx.e.tables ctx.e.quiet fuel pc' st'' s)
                (fun pc' st'' _ hnr' hnm' hb' ha' =>
                  walkWindow_sound hctx fuel pc' st'' hinv hs_len hnr' hnm' hb' ha')
                arms st' hst'_site hnr hnm hbound hact)
        | done tr =>
          try dsimp only at hnr hnm hbound hact
          cases hdn_ok : tr.hasMarker with
          | true => simp [hdn_ok, planNoReject] at hnr
          | false =>
            simp only [hdn_ok, Bool.false_eq_true, ite_false] at hnr hnm hbound hact
            exact .winDone hstep
              (followTree_sound hctx tr hinv hs_len hnr hnm hbound hact)

end ExecRead

/-! ### Top-level operational soundness for deep-copiers, recursive workers, and producer callers -/

private theorem countP_zip_snd {α β : Type} (p : β → Bool) :
    ∀ {ks : List α} {vs : List β},
      vs.length ≤ ks.length →
      (ks.zip vs).countP (fun x => p x.2) = vs.countP p
  | [], [], _ => rfl
  | [], _ :: _, h => by simp at h
  | _ :: _, [], _ => rfl
  | _ :: ks, v :: vs, h => by
    have htl : vs.length ≤ ks.length := by simp at h; omega
    simp [List.zip_cons_cons, List.countP_cons, countP_zip_snd p htl]

private theorem row_words_getElem {r : HaleNative.Spine.Row} {j : Nat} {wv : W}
    (hj : r.fields[j]? = some (some wv)) :
    r.words[j]? = some wv := by
  unfold HaleNative.Spine.Row.words
  rw [List.getElem?_map, hj]
  rfl

private theorem exec_copy_runs_aux {capacity : Nat} {L : ProducerLayout capacity}
    (hL : L.Valid) {e : HaleNative.Spine.Entry} {copyCap : Nat}
    (hchk : checkCopy e copyCap = true)
    {mode : HaleNative.Spine.Mode} {rawImg outImg : HaleNative.Spine.Image}
    (hruns : HaleNative.Spine.Runs e mode rawImg outImg) :
    mode = .copy →
    ∀ (srcSpan : HaleMemory.Span)
      (fuel inPtr : Nat) (env : Env) (ast : ArenaState) (m : HaleMemory.Bytes),
      (srcSpan.inside L.inSpan ∨ (srcSpan.inside L.callerSpan ∧ srcSpan.stop ≤ ast.cur)) →
      L.callerSpan.start ≤ ast.cur →
      ast.cur + copyCap * imageNodes rawImg ≤ L.callerSpan.stop →
      HaleTrace.Output.StoredImage 8 m srcSpan fuel (toOutputImage rawImg) inPtr →
      HaleTrace.Output.PlacedArgs (e.params.take 2)
        [BitVec.ofNat 64 inPtr, L.callerHandle] env.reg →
      ExecCopy L e ast.scopes env ast m
        (fun rv ast' m' =>
          ast.cur ≤ ast'.cur ∧
          ast'.cur ≤ ast.cur + copyCap * imageNodes outImg ∧
          ast'.scopes = ast.scopes ∧
          outImg = rawImg ∧
          HaleTrace.Output.StoredImage 8 m' ⟨ast.cur, ast'.cur - ast.cur⟩
            (imageNodes outImg) (toOutputImage outImg) rv.toNat ∧
          PreservedOutside L m m' ast.cur ast'.cur) := by
  induction hruns with
  | @leaf m0 r s v hfits heval hall_r _ hcopy_eq _ =>
    intro rfl srcSpan fuel inPtr env ast m hsrc hcur hfit hstored hplaced
    have hv_eq : v = r.image (.word 0) := copy_runs_eq hchk
      (.leaf hfits heval hall_r ‹_› hcopy_eq ‹_›)
    obtain ⟨hwne, hrw, hrc, alloc, hrp, halloc_le, hplan⟩ := checkCopy_tag_props hchk hfits
    have hact_r : HaleNative.Spine.act r.words (.done r.tag (ExecRead.copySlots (r.fields.map Option.isNone))) =
        some (.stop r) := by
      rw [hplan] at heval
      have hsr : s = r := by
        dsimp only [HaleNative.Spine.Plan.eval, HaleNative.Spine.Row.words, ExecRead.copySlots] at heval
        have hev := copySlots_zipIdx_eval [] r.fields
        simp only [List.length_nil, List.nil_append] at hev
        change some ⟨r.tag, _⟩ = some s at heval
        rw [hev] at heval
        exact (Option.some.inj heval).symm
      subst hsr
      simp [HaleNative.Spine.act, heval]
    obtain ⟨fuel', q, _, htag_lt, hwrap, htag, hwords, hrefs_ex⟩ := storedImage_row_unpack hstored
    unfold ExecRead.readExecPlan at hrp
    simp only [Option.bind_eq_bind, Option.pure_def] at hrp
    obtain ⟨_, _, hrp1⟩ := ExecRead.bind_some_eq hrp
    obtain ⟨_, _, hrp2⟩ := ExecRead.bind_some_eq hrp1
    try dsimp only at hrp2
    rw [hfits] at hrp2
    obtain ⟨_, hfs_eq, hrp2'⟩ := ExecRead.bind_some_eq hrp2
    obtain rfl := Option.some.inj hfs_eq
    obtain ⟨_, hcnt_g, hrp3⟩ := ExecRead.bind_some_eq hrp2'
    have hcnt : (r.fields.map Option.isNone).count true ≤ 1 := by
      simpa [decide_eq_true_eq] using ExecRead.guard_eq_some hcnt_g
    obtain ⟨childPtr, hrefs⟩ := unpack_single_child hcnt hrefs_ex
    have hwalk := Option.some.inj hrp3
    let ctx : ExecRead.FrameCtx capacity := {
      L := L, e := e, mode := .copy, entryScopes := ast.scopes, m₀ := m,
      srcSpan := srcSpan, cur₀ := ast.cur, allocBound := copyCap,
      subSelfCap := 0, subCopyCap := 0,
      inRow := r, inChild := .word 0, childOut := .word 0, outImg := r.image (.word 0),
      inPtr := inPtr, payloadPtr := q, childPtr := childPtr, childFuel := fuel',
      baseXs := r.words, currentAction := .stop r
    }
    have hnodes1 : imageNodes (r.image (.word 0)) = 1 := imageNodes_leaf_row hall_r _
    have hctx_val : ctx.Valid := {
      layoutValid := hL
      workerNeCopier := hwne
      workerNotRole := hrw
      copierNotRole := hrc
      curStart := hcur
      curFit := by dsimp only [ctx]; rw [hnodes1, Nat.mul_one] at hfit; omega
      srcLoc := hsrc
      tagLt := htag_lt
      atMostOneChild := hcnt
      wrapField := hwrap
      tagField := htag
      wordFields := fun j wv hj => ⟨hwords j wv hj, row_words_getElem hj⟩
      refFields := hrefs
      copySpec := fun _ => ⟨rfl, rfl, fun _ => rfl, fun hhas => by
        have hmem := List.contains_iff_mem.mp hhas
        have hsome := (List.all_eq_true.mp hall_r) none hmem
        simp [Option.isSome] at hsome⟩
      runCopySelf := fun _ hhas => by
        have hmem := List.contains_iff_mem.mp hhas
        have hsome := (List.all_eq_true.mp hall_r) none hmem
        simp [Option.isSome] at hsome
      runWorkerSelf := fun hmw => by dsimp only [ctx] at hmw; cases hmw
      runWorkerCopy := fun hmw => by dsimp only [ctx] at hmw; cases hmw
    }
    let s₀ : ExecRead.Frame := { args := e.params.zip [ExecRead.Cell.wrapper, .arena] }
    let wit₀ : ExecRead.FrameWit := {
      xs := r.words, blkAddr := fun _ => 0,
      localUsed := 0, subSelfUsed := 0, subCopyUsed := 0,
      resPtr := 0, resSpan := ⟨0, 0⟩, cpPtr := 0, cpSpan := ⟨0, 0⟩,
      localScopes := []
    }
    have hlen_p : ([ExecRead.Cell.wrapper, .arena] : List ExecRead.Cell).length ≤ e.params.length := by
      rw [entry_params_len]; decide
    have hinv₀ : ExecRead.FrameInv ctx s₀ wit₀ env 0 (fun _ => 8) ast m := {
      sitesLen := rfl
      curLo := Nat.le_refl _
      localBound := Nat.zero_le _
      selfBound := Nat.zero_le _
      copyBound := Nat.zero_le _
      curHi := by simp [ctx, wit₀]
      curStop := by dsimp only [ctx]; rw [hnodes1, Nat.mul_one] at hfit; omega
      memPres := PreservedOutside.refl m ast.cur ast.cur
      xsLen := fun hmw => by dsimp only [ctx] at hmw; cases hmw
      xsBase := fun _ _ => rfl
      argsOk := fun reg cell hlk => by
        dsimp only [s₀] at hlk
        obtain ⟨idx, hk, hv, hreg_eq, hcell_eq⟩ :=
          zip_lookup_of_nodup (entry_params_nodup e) hlen_p hlk
        dsimp only [List.length_cons, List.length_nil] at hreg_eq
        have hval := hplaced.2 idx hk (by simpa using hv)
        rw [← hreg_eq, hval, ← hcell_eq]
        cases idx with
        | zero => rfl
        | succ idx1 =>
          cases idx1 with
          | zero => rfl
          | succ _ => simp at hv; omega
      sitesOk := fun _ _ h => by simp [s₀] at h
      blocksDisj := fun _ _ _ _ h => by simp [s₀] at h
      writesOk := fun _ h => by simp [s₀] at h
      childArgs := by
        refine ⟨fun _ => rfl, ?_, fun _ => rfl⟩
        intro hmw _
        dsimp only [ctx] at hmw
        cases hmw
      childRes := fun h => by simp [s₀] at h
      copiedRes := fun _ h => by simp [s₀] at h
      scopesEq := rfl
      scopesRel := .nil
    }
    have hexec := ExecRead.walkWindow_sound hctx_val
      (base := e.copier) (size := e.copyCode.length) (bytes := HaleNative.Spine.image e.copyCode)
      256 0 (entryInitState e) hinv₀ (by simp [s₀, entry_params_len])
      (by dsimp only [ctx, s₀, ExecRead.FrameCtx.code, ExecRead.FrameCtx.fields]; rw [hwalk]; rfl)
      (fun _ => by
        dsimp only [ctx, s₀, ExecRead.FrameCtx.code, ExecRead.FrameCtx.fields]; rw [hwalk]; rfl)
      (by
        dsimp only [ctx, s₀, ExecRead.FrameCtx.code, ExecRead.FrameCtx.fields]
        rw [hwalk]; exact halloc_le)
      (by
        dsimp only [ctx, s₀, wit₀, ExecRead.FrameCtx.code, ExecRead.FrameCtx.fields]
        rw [hwalk]; exact hact_r)
    refine hexec.mono ?_
    intro rv ast' m' ⟨h1, h2, h3, h4, h5⟩
    subst hv_eq
    refine ⟨h1, ?_, h3, rfl, h4, h5⟩
    dsimp only [ctx] at h2
    rw [hnodes1, Nat.mul_one]
    omega
  | @next m0 r s x y v hfits heval hhas_r _ hchild_runs hcopy_eq _ ih =>
    intro rfl srcSpan fuel inPtr env ast m hsrc hcur hfit hstored hplaced
    have hy_eq : y = x := copy_runs_eq hchk hchild_runs
    have hv_eq : v = r.image x := copy_runs_eq hchk
      (.next hfits heval hhas_r ‹_› hchild_runs hcopy_eq ‹_›)
    obtain ⟨hwne, hrw, hrc, alloc, hrp, halloc_le, hplan⟩ := checkCopy_tag_props hchk hfits
    have hact_r : HaleNative.Spine.act r.words (.done r.tag (ExecRead.copySlots (r.fields.map Option.isNone))) =
        some (.stop r) := by
      rw [hplan] at heval
      have hsr : s = r := by
        dsimp only [HaleNative.Spine.Plan.eval, HaleNative.Spine.Row.words, ExecRead.copySlots] at heval
        have hev := copySlots_zipIdx_eval [] r.fields
        simp only [List.length_nil, List.nil_append] at hev
        change some ⟨r.tag, _⟩ = some s at heval
        rw [hev] at heval
        exact (Option.some.inj heval).symm
      subst hsr
      simp [HaleNative.Spine.act, heval]
    obtain ⟨fuel', q, _, htag_lt, hwrap, htag, hwords, hrefs_ex⟩ := storedImage_row_unpack hstored
    unfold ExecRead.readExecPlan at hrp
    simp only [Option.bind_eq_bind, Option.pure_def] at hrp
    obtain ⟨_, _, hrp1⟩ := ExecRead.bind_some_eq hrp
    obtain ⟨_, _, hrp2⟩ := ExecRead.bind_some_eq hrp1
    try dsimp only at hrp2
    rw [hfits] at hrp2
    obtain ⟨_, hfs_eq, hrp2'⟩ := ExecRead.bind_some_eq hrp2
    obtain rfl := Option.some.inj hfs_eq
    obtain ⟨_, hcnt_g, hrp3⟩ := ExecRead.bind_some_eq hrp2'
    have hcnt : (r.fields.map Option.isNone).count true ≤ 1 := by
      simpa [decide_eq_true_eq] using ExecRead.guard_eq_some hcnt_g
    obtain ⟨childPtr, hrefs⟩ := unpack_single_child hcnt hrefs_ex
    have hwalk := Option.some.inj hrp3
    have hnodes_next : imageNodes (r.image x) = 1 + imageNodes x :=
      imageNodes_one_child hhas_r hcnt x
    have hchild_st_m₀ : HaleTrace.Output.StoredImage 8 m srcSpan fuel' (toOutputImage x) childPtr := by
      obtain ⟨j0, hj0_lt, hj0⟩ := List.getElem_of_mem (List.contains_iff_mem.mp hhas_r)
      exact (hrefs j0 ((List.getElem?_eq_getElem hj0_lt).trans (congrArg some hj0))).2
    let ctx : ExecRead.FrameCtx capacity := {
      L := L, e := e, mode := .copy, entryScopes := ast.scopes, m₀ := m,
      srcSpan := srcSpan, cur₀ := ast.cur, allocBound := copyCap,
      subSelfCap := copyCap * imageNodes x, subCopyCap := 0,
      inRow := r, inChild := x, childOut := x, outImg := r.image x,
      inPtr := inPtr, payloadPtr := q, childPtr := childPtr, childFuel := fuel',
      baseXs := r.words, currentAction := .stop r
    }
    have hctx_val : ctx.Valid := {
      layoutValid := hL
      workerNeCopier := hwne
      workerNotRole := hrw
      copierNotRole := hrc
      curStart := hcur
      curFit := by
        dsimp only [ctx]
        rw [hnodes_next, Nat.mul_add, Nat.mul_one] at hfit
        omega
      srcLoc := hsrc
      tagLt := htag_lt
      atMostOneChild := hcnt
      wrapField := hwrap
      tagField := htag
      wordFields := fun j wv hj => ⟨hwords j wv hj, row_words_getElem hj⟩
      refFields := hrefs
      copySpec := fun _ => ⟨rfl, rfl, fun hall => by
        have hmem := List.contains_iff_mem.mp hhas_r
        have hsome := (List.all_eq_true.mp hall) none hmem
        simp [Option.isSome] at hsome, fun _ => ⟨rfl, rfl⟩⟩
      runCopySelf := fun _ _ ast1 m1 hcur1 hfit1 hpres1 eChild hpl1 => by
        dsimp only [ctx] at hcur1 hfit1 hpres1
        have hsrc1 : srcSpan.inside L.inSpan ∨ (srcSpan.inside L.callerSpan ∧ srcSpan.stop ≤ ast1.cur) :=
          hsrc.elim Or.inl (fun ⟨hc, hs⟩ => Or.inr ⟨hc, Nat.le_trans hs hcur1⟩)
        have hsame_src : ∀ q1, srcSpan.contains q1 → m1 q1 = m q1 := by
          apply hpres1.eq_on_disjoint
          · rcases hsrc with hin | ⟨_, hbef⟩
            · have hd := hL.inDisjCaller
              simp only [HaleMemory.Span.disjoint, HaleMemory.Span.inside,
                HaleMemory.Span.stop] at hd hin hfit1 ⊢
              omega
            · simp only [HaleMemory.Span.disjoint, HaleMemory.Span.stop] at hbef ⊢; omega
          · intro d
            rcases hsrc with hin | ⟨hcal, _⟩
            · have hd := (hL.scratchDisjIn d).symm
              simp only [HaleMemory.Span.disjoint, HaleMemory.Span.inside,
                HaleMemory.Span.stop] at hd hin ⊢
              omega
            · have hd := (hL.scratchDisjCaller d).symm
              simp only [HaleMemory.Span.disjoint, HaleMemory.Span.inside,
                HaleMemory.Span.stop] at hd hcal ⊢
              omega
        have hst1 := hchild_st_m₀.congr (fun q1 hq1 => (hsame_src q1 hq1).symm)
        have hih := ih rfl srcSpan fuel' childPtr eChild ast1 m1
          hsrc1 (Nat.le_trans hcur hcur1) hfit1 hst1 hpl1
        refine hih.mono ?_
        intro rv am mm ⟨hc1, hc2, hsc1, _, hst_m, hpr_m⟩
        subst hy_eq
        exact ⟨hc1, hc2, hsc1, hst_m, hpr_m⟩
      runWorkerSelf := fun hmw => by dsimp only [ctx] at hmw; cases hmw
      runWorkerCopy := fun hmw => by dsimp only [ctx] at hmw; cases hmw
    }
    let s₀ : ExecRead.Frame := { args := e.params.zip [ExecRead.Cell.wrapper, .arena] }
    let wit₀ : ExecRead.FrameWit := {
      xs := r.words, blkAddr := fun _ => 0,
      localUsed := 0, subSelfUsed := 0, subCopyUsed := 0,
      resPtr := 0, resSpan := ⟨0, 0⟩, cpPtr := 0, cpSpan := ⟨0, 0⟩,
      localScopes := []
    }
    have hlen_p : ([ExecRead.Cell.wrapper, .arena] : List ExecRead.Cell).length ≤ e.params.length := by
      rw [entry_params_len]; decide
    have hinv₀ : ExecRead.FrameInv ctx s₀ wit₀ env 0 (fun _ => 8) ast m := {
      sitesLen := rfl
      curLo := Nat.le_refl _
      localBound := Nat.zero_le _
      selfBound := Nat.zero_le _
      copyBound := Nat.zero_le _
      curHi := by simp [ctx, wit₀]
      curStop := by dsimp only [ctx]; omega
      memPres := PreservedOutside.refl m ast.cur ast.cur
      xsLen := fun hmw => by dsimp only [ctx] at hmw; cases hmw
      xsBase := fun _ _ => rfl
      argsOk := fun reg cell hlk => by
        dsimp only [s₀] at hlk
        obtain ⟨idx, hk, hv, hreg_eq, hcell_eq⟩ :=
          zip_lookup_of_nodup (entry_params_nodup e) hlen_p hlk
        dsimp only [List.length_cons, List.length_nil] at hreg_eq
        have hval := hplaced.2 idx hk (by simpa using hv)
        rw [← hreg_eq, hval, ← hcell_eq]
        cases idx with
        | zero => rfl
        | succ idx1 =>
          cases idx1 with
          | zero => rfl
          | succ _ => simp at hv; omega
      sitesOk := fun _ _ h => by simp [s₀] at h
      blocksDisj := fun _ _ _ _ h => by simp [s₀] at h
      writesOk := fun _ h => by simp [s₀] at h
      childArgs := by
        refine ⟨fun _ => rfl, ?_, fun _ => rfl⟩
        intro hmw _
        dsimp only [ctx] at hmw
        cases hmw
      childRes := fun h => by simp [s₀] at h
      copiedRes := fun _ h => by simp [s₀] at h
      scopesEq := rfl
      scopesRel := .nil
    }
    have hexec := ExecRead.walkWindow_sound hctx_val
      (base := e.copier) (size := e.copyCode.length) (bytes := HaleNative.Spine.image e.copyCode)
      256 0 (entryInitState e) hinv₀ (by simp [s₀, entry_params_len])
      (by dsimp only [ctx, s₀, ExecRead.FrameCtx.code, ExecRead.FrameCtx.fields]; rw [hwalk]; rfl)
      (fun _ => by
        dsimp only [ctx, s₀, ExecRead.FrameCtx.code, ExecRead.FrameCtx.fields]; rw [hwalk]; rfl)
      (by
        dsimp only [ctx, s₀, ExecRead.FrameCtx.code, ExecRead.FrameCtx.fields]
        rw [hwalk]; exact halloc_le)
      (by
        dsimp only [ctx, s₀, wit₀, ExecRead.FrameCtx.code, ExecRead.FrameCtx.fields]
        rw [hwalk]; exact hact_r)
    refine hexec.mono ?_
    intro rv ast' m' ⟨h1, h2, h3, h4, h5⟩
    subst hv_eq
    refine ⟨h1, ?_, h3, rfl, h4, h5⟩
    dsimp only [ctx] at h2
    rw [hnodes_next, Nat.mul_add, Nat.mul_one]
    omega
  | expand => intro hm; cases hm
  | suffix => intro hm; cases hm

/-- Operational byte-memory soundness of `e.copyCode` (`ExecCopy`). -/
theorem exec_copy_sound {capacity : Nat} {L : ProducerLayout capacity}
    (hL : L.Valid) {e : HaleNative.Spine.Entry} {copyCap : Nat}
    (hchk : checkCopy e copyCap = true)
    {rawImg outImg : HaleNative.Spine.Image}
    (hruns : HaleNative.Spine.Runs e .copy rawImg outImg)
    (srcSpan : HaleMemory.Span)
    (fuel inPtr : Nat) (env : Env) (ast : ArenaState) (m : HaleMemory.Bytes)
    (hsrc : srcSpan.inside L.inSpan ∨ (srcSpan.inside L.callerSpan ∧ srcSpan.stop ≤ ast.cur))
    (hcur : L.callerSpan.start ≤ ast.cur)
    (hfit : ast.cur + copyCap * imageNodes rawImg ≤ L.callerSpan.stop)
    (hstored : HaleTrace.Output.StoredImage 8 m srcSpan fuel (toOutputImage rawImg) inPtr)
    (hplaced : HaleTrace.Output.PlacedArgs (e.params.take 2)
      [BitVec.ofNat 64 inPtr, L.callerHandle] env.reg) :
    ExecCopy L e ast.scopes env ast m
      (fun rv ast' m' =>
        ast.cur ≤ ast'.cur ∧
        ast'.cur ≤ ast.cur + copyCap * imageNodes outImg ∧
        ast'.scopes = ast.scopes ∧
        outImg = rawImg ∧
        HaleTrace.Output.StoredImage 8 m' ⟨ast.cur, ast'.cur - ast.cur⟩
          (imageNodes outImg) (toOutputImage outImg) rv.toNat ∧
        PreservedOutside L m m' ast.cur ast'.cur) :=
  exec_copy_runs_aux hL hchk hruns rfl srcSpan fuel inPtr env ast m
    hsrc hcur hfit hstored hplaced

theorem checkWorkerPhases_append {e : HaleNative.Spine.Entry} {allPhases c₁ c₂ : List W}
    {arity stepCap : Nat}
    (h₁ : checkWorkerPhases e allPhases c₁ arity stepCap = true)
    (h₂ : checkWorkerPhases e allPhases c₂ arity stepCap = true) :
    checkWorkerPhases e allPhases (c₁ ++ c₂) arity stepCap = true := by
  unfold checkWorkerPhases at *
  rw [List.all_eq_true] at *
  intro x hx
  rcases List.mem_append.mp hx with h | h
  · exact h₁ x h
  · exact h₂ x h

private theorem act_nextPhase_mem {phases : List W} {forwarded arity : Nat} :
    ∀ {p : HaleNative.Spine.Plan} {xs more : List W} {optEmit : Option HaleNative.Spine.Row},
      ExecRead.planNextPhaseIn phases forwarded arity p = true →
      HaleNative.Spine.act xs p = some (.resume more optEmit) →
      more.length = arity + 1 ∧ ∃ ph' ∈ phases, more[forwarded]? = some ph'
  | .done _ _, _, _, _, _, hact => by
    simp [HaleNative.Spine.act] at hact
  | .fork t y n, xs, more, optEmit, hpn, hact => by
    simp only [ExecRead.planNextPhaseIn, Bool.and_eq_true] at hpn
    dsimp only [HaleNative.Spine.act] at hact
    split at hact
    · exact act_nextPhase_mem hpn.1 hact
    · exact act_nextPhase_mem hpn.2 hact
  | .mulh i a b next, xs, more, optEmit, hpn, hact => by
    dsimp only [ExecRead.planNextPhaseIn] at hpn
    dsimp only [HaleNative.Spine.act] at hact
    split at hact
    · exact act_nextPhase_mem hpn hact
    · cases hact
  | .resume argTerms em, xs, more, optEmit, hpn, hact => by
    simp only [ExecRead.planNextPhaseIn, Bool.and_eq_true, beq_iff_eq] at hpn
    rcases hpn with ⟨hlen, hph_chk⟩
    simp only [HaleNative.Spine.act, Option.some.injEq, HaleNative.Spine.Action.resume.injEq] at hact
    rcases hact with ⟨hmore_eq, _⟩
    subst hmore_eq
    refine ⟨by simp [hlen], ?_⟩
    cases hget : argTerms[forwarded]? with
    | none => try rw [hget] at hph_chk; simp at hph_chk
    | some nextTerm =>
      try rw [hget] at hph_chk
      dsimp only at hph_chk
      cases hcv : ExecRead.closedValues 8 nextTerm with
      | none => try rw [hcv] at hph_chk; simp at hph_chk
      | some vals =>
        try rw [hcv] at hph_chk
        have hmem_vals := ExecRead.closedValues_mem 128 (fun _ => 8)
          (HaleNative.Spine.environment xs) hcv
        have hmem_phases :
            nextTerm.eval 128 (fun _ => 8) (HaleNative.Spine.environment xs) ∈ phases :=
          List.contains_iff_mem.mp ((List.all_eq_true.mp hph_chk) _ hmem_vals)
        exact ⟨_, hmem_phases, by simp [List.getElem?_map, hget]⟩
  | .expand _, _, _, _, hpn, _ | .suffix _ _, _, _, _, hpn, _ | .reject, _, _, _, hpn, _ => by
    simp [ExecRead.planNextPhaseIn] at hpn

private theorem checkWorkerPhase_tag_props {e : HaleNative.Spine.Entry}
    {allPhases : List W} {arity stepCap tag : Nat} {phase : W} {fs : List Bool}
    (hchk : checkWorkerPhase e allPhases arity stepCap phase = true)
    (htag : e.input[tag]? = some fs) :
    e.forwarded ≤ arity ∧
    arity + 3 ≤ e.params.length ∧
    e.worker ≠ e.copier ∧
    (e.roles.lookup (e.worker : Int)).isNone = true ∧
    (e.roles.lookup (e.copier : Int)).isNone = true ∧
    ∃ p alloc,
      ExecRead.readWorkerStage e tag phase arity = (p, alloc) ∧
      ExecRead.planNoReject p = true ∧
      alloc ≤ stepCap ∧
      HaleNative.Spine.stage e tag phase arity = p ∧
      ExecRead.planNextPhaseIn allPhases e.forwarded arity p = true := by
  unfold checkWorkerPhase at hchk
  simp only [Bool.and_eq_true, bne_iff_ne, beq_iff_eq, decide_eq_true_eq,
    List.all_eq_true, List.mem_range] at hchk
  rcases hchk with ⟨⟨⟨⟨⟨⟨⟨_, _⟩, hfw⟩, hpar⟩, hwne⟩, hrw⟩, hrc⟩, hall⟩
  have hlt : tag < e.input.length :=
    Nat.lt_of_not_le fun hge => by
      rw [List.getElem?_eq_none hge] at htag
      cases htag
  have hrow := hall tag hlt
  rcases hrow with ⟨⟨⟨_, halloc⟩, hst_eq⟩, hnext_in⟩
  exact ⟨hfw, hpar, hwne, hrw, hrc,
    (ExecRead.readWorkerStage e tag phase arity).1,
    (ExecRead.readWorkerStage e tag phase arity).2,
    Prod.eta _, ExecRead.planNoReject_of_planNextPhaseIn hnext_in,
    halloc, hst_eq, hnext_in⟩

private theorem advance_worker_shape {e : HaleNative.Spine.Entry}
    {r : HaleNative.Spine.Row} {args : List W} {arity : Nat} {phase : W}
    {action : HaleNative.Spine.Action}
    (hfw : e.forwarded ≤ arity)
    (hlen : args.length = arity + 1)
    (hph : args[e.forwarded]? = some phase)
    (hadv : HaleNative.Spine.advance e r args = some action) :
    let regVals := args.take e.forwarded ++ args.drop (e.forwarded + 1)
    regVals.length = arity ∧
    (∀ (j : Nat) wv, r.fields[j]? = some (some wv) → ((r.words.headD 0) :: regVals)[j]? = some wv) ∧
    (r.fields.contains none = true → (r.fields.map Option.isNone).count true ≤ 1) ∧
    HaleNative.Spine.act ((r.words.headD 0) :: regVals)
      (HaleNative.Spine.stage e r.tag phase arity) = some action := by
  unfold HaleNative.Spine.advance at hadv
  simp only [Option.bind_eq_bind, Option.pure_def] at hadv
  obtain ⟨_, hgg, ha1⟩ := ExecRead.bind_some_eq hadv
  have hg := ExecRead.guard_eq_some hgg
  have hne_fw : (args.length == e.forwarded) = false := by
    simp only [beq_eq_false_iff_ne, ne_eq]; omega
  simp only [hne_fw, Bool.false_eq_true, ite_false, hph] at ha1
  try dsimp only at ha1
  have hreg_len : (args.take e.forwarded ++ args.drop (e.forwarded + 1)).length = arity := by
    simp [List.length_take, List.length_drop, hlen]; omega
  rw [hreg_len] at ha1
  refine ⟨hreg_len, ?_, ?_, ha1⟩
  · intro j wv hj
    simp only [Bool.or_eq_true, Bool.and_eq_true, List.isEmpty_iff,
      Option.isSome_iff_exists, beq_iff_eq, decide_eq_true_eq] at hg
    rcases hg with hnil | ⟨⟨hlen2, ⟨w0, hw0⟩⟩, h12⟩
    · rw [hnil] at hj; simp at hj
    · cases hrf : r.fields with
      | nil => rw [hrf] at hw0; simp at hw0
      | cons f0 tl =>
        rw [hrf] at hw0 hj hlen2 h12
        simp only [List.head?_cons, Option.join] at hw0
        cases f0 with
        | none => simp at hw0
        | some v0 =>
          obtain rfl := Option.some.inj hw0
          cases j with
          | zero =>
            simp only [List.getElem?_cons_zero, Option.some.injEq] at hj
            subst hj
            simp [HaleNative.Spine.Row.words, hrf]
          | succ j1 =>
            cases tl with
            | nil => simp at hj
            | cons f1 tl2 =>
              cases tl2 with
              | cons _ _ => simp at hlen2
              | nil =>
                rcases h12 with hlen1 | hf1_none
                · simp at hlen1
                · simp only [List.getElem?_cons_succ, List.getElem?_cons_zero,
                    Option.some.injEq] at hf1_none
                  subst hf1_none
                  cases j1 <;> simp at hj
  · intro _
    simp only [Bool.or_eq_true, Bool.and_eq_true, List.isEmpty_iff,
      Option.isSome_iff_exists, beq_iff_eq, decide_eq_true_eq] at hg
    rcases hg with hnil | ⟨⟨hlen2, ⟨w0, hw0⟩⟩, _⟩
    · rw [hnil]; decide
    · cases hrf : r.fields with
      | nil => decide
      | cons f0 tl =>
        rw [hrf] at hw0 hlen2
        cases f0 with
        | none => simp [Option.join] at hw0
        | some _ =>
          cases tl with
          | nil => simp [Option.isNone]
          | cons f1 tl2 =>
            cases tl2 with
            | cons _ _ => simp at hlen2
            | nil => cases f1 <;> simp [Option.isNone]

private theorem worker_entry_argsOk {capacity : Nat}
    {ctx : ExecRead.FrameCtx capacity} {s₀ : ExecRead.Frame} {wit₀ : ExecRead.FrameWit}
    {env : Env} {ast : ArenaState} {arity : Nat} {phase : W} {args : List W}
    (hfw : ctx.e.forwarded ≤ arity)
    (hpar : arity + 3 ≤ ctx.e.params.length)
    (hlen : args.length = arity + 1)
    (hph : args[ctx.e.forwarded]? = some phase)
    (hs₀ : s₀ = {
      args := ctx.e.params.zip ([ExecRead.Cell.arena, .wrapper] ++
        (((List.range arity).map fun j => Term.arg (j + 1)).take ctx.e.forwarded ++
          [Term.lit phase.toNat] ++
          ((List.range arity).map fun j => Term.arg (j + 1)).drop ctx.e.forwarded).map
            ExecRead.Cell.scalar) })
    (hwit₀ : wit₀.xs = (ctx.inRow.words.headD 0) ::
      (args.take ctx.e.forwarded ++ args.drop (ctx.e.forwarded + 1)))
    (hplaced : HaleTrace.Output.PlacedArgs (ctx.e.params.take (2 + args.length))
      ([ctx.L.callerHandle, BitVec.ofNat 64 ctx.inPtr] ++ args) env.reg) :
    s₀.args.length ≤ ctx.e.params.length ∧
    ExecRead.wordCount s₀ = arity ∧
    (∀ r cell, s₀.args.lookup r = some cell →
      ExecRead.CellMeaning ctx s₀ wit₀ ast.cur (env.reg r) cell) := by
  let regs := (List.range arity).map fun j => Term.arg (j + 1)
  let extra := regs.take ctx.e.forwarded ++ [Term.lit phase.toNat] ++ regs.drop ctx.e.forwarded
  let cells := [ExecRead.Cell.arena, .wrapper] ++ extra.map ExecRead.Cell.scalar
  have hextra_len : extra.length = arity + 1 := by
    simp [extra, regs, List.length_take, List.length_drop]; omega
  have hcells_len : cells.length = arity + 3 := by simp [cells, hextra_len]
  have hcells_le : cells.length ≤ ctx.e.params.length := by omega
  have hs₀' : s₀ = { args := ctx.e.params.zip cells } := hs₀
  clear hs₀
  subst hs₀'
  refine ⟨by simp [List.length_zip, hcells_len]; omega, ?_, ?_⟩
  · unfold ExecRead.wordCount
    dsimp only
    let isArgCell : ExecRead.Cell → Bool := fun | .scalar (.arg _) => true | _ => false
    have hpred : (fun x : Nat × ExecRead.Cell =>
        match x with | (_, .scalar (.arg _)) => true | _ => false) =
        (fun x => isArgCell x.2) := by
      funext ⟨_, c⟩
      cases c with
      | scalar e => cases e <;> rfl
      | _ => rfl
    rw [hpred, countP_zip_snd isArgCell hcells_le]
    have hmap_cnt : ∀ ts : List Term,
        (ts.map ExecRead.Cell.scalar).countP isArgCell =
          ts.countP (fun | .arg _ => true | _ => false) := by
      intro ts
      induction ts with
      | nil => rfl
      | cons t tl ih => cases t <;> simp [isArgCell, List.countP_cons, ih]
    simp only [cells, List.cons_append, List.nil_append, List.countP_cons, isArgCell]
    rw [hmap_cnt]
    simp only [extra, List.countP_append, List.countP_cons, List.countP_nil,
      Bool.false_eq_true, ite_false]
    have hrejoin : (regs.take ctx.e.forwarded).countP (fun | .arg _ => true | _ => false) +
        (regs.drop ctx.e.forwarded).countP (fun | .arg _ => true | _ => false) =
        regs.countP (fun | .arg _ => true | _ => false) := by
      rw [← List.countP_append, List.take_append_drop]
    have hregs_cnt : regs.countP (fun | .arg _ => true | _ => false) = arity := by
      have : ∀ xs : List Nat,
          (xs.map fun j => Term.arg (j + 1)).countP (fun | .arg _ => true | _ => false) =
            xs.length := by
        intro xs; induction xs with
        | nil => rfl
        | cons _ tl ih => simp [List.countP_cons, ih]
      simpa [regs] using this (List.range arity)
    omega
  · intro reg cell hlk
    obtain ⟨idx, hk, hv, hreg_eq, hcell_eq⟩ :=
      zip_lookup_of_nodup (entry_params_nodup ctx.e) hcells_le hlk
    have h2len : 2 + args.length = cells.length := by omega
    have hpl' : HaleTrace.Output.PlacedArgs (ctx.e.params.take cells.length)
        ([ctx.L.callerHandle, BitVec.ofNat 64 ctx.inPtr] ++ args) env.reg :=
      h2len ▸ hplaced
    have hval := hpl'.2 idx hk (by simp; omega)
    rw [← hreg_eq, hval, ← hcell_eq]
    cases idx with
    | zero => rfl
    | succ idx1 =>
      cases idx1 with
      | zero => rfl
      | succ k =>
        have hk_lt : k < arity + 1 := by omega
        have hcell_k : cells[k + 2]'hv = ExecRead.Cell.scalar (extra[k]'(by omega)) := by
          simp [cells]
        have hval_k : ([ctx.L.callerHandle, BitVec.ofNat 64 ctx.inPtr] ++ args)[k + 2]'(by simp; omega) =
            args[k]'(by omega) := by simp
        rw [hcell_k, hval_k]
        let regVals := args.take ctx.e.forwarded ++ args.drop (ctx.e.forwarded + 1)
        have hwit₀_rv : wit₀.xs = (ctx.inRow.words.headD 0) :: regVals := hwit₀
        have hxs_len : wit₀.xs.length = arity + 1 := by
          rw [hwit₀_rv]; simp [regVals, List.length_take, List.length_drop, hlen]; omega
        by_cases hk_fw : k < ctx.e.forwarded
        · have hex_k : extra[k]'(by omega) = Term.arg (k + 1) := by
            have h1 : k < (regs.take ctx.e.forwarded).length := by simp [regs]; omega
            have h2 : k < (regs.take ctx.e.forwarded ++ [Term.lit phase.toNat]).length := by
              simp [regs]; omega
            simp only [extra]
            rw [List.getElem_append_left h2, List.getElem_append_left h1, List.getElem_take]
            simp [regs]
          rw [hex_k]
          refine ⟨by simp [ExecRead.termBelowArg, hxs_len]; omega, ?_⟩
          simp only [Term.eval, HaleNative.Spine.environment, hwit₀_rv,
            List.getElem?_cons_succ]
          have hrv_k : regVals[k]? = some (args[k]'(by omega)) := by
            have h1 : k < (args.take ctx.e.forwarded).length := by simp [hlen]; omega
            rw [List.getElem?_append_left h1, List.getElem?_eq_getElem h1, List.getElem_take]
          simp [hrv_k]
        · by_cases hk_eq : k = ctx.e.forwarded
          · subst hk_eq
            have h1 : (regs.take ctx.e.forwarded).length = ctx.e.forwarded := by
              simp [regs]; omega
            have hex_k : extra[ctx.e.forwarded]'(by omega) = Term.lit phase.toNat := by
              have h2 : ctx.e.forwarded < (regs.take ctx.e.forwarded ++ [Term.lit phase.toNat]).length := by
                simp [h1]
              simp only [extra]
              rw [List.getElem_append_left h2, List.getElem_append_right (by omega)]
              simp [h1]
            rw [hex_k]
            refine ⟨rfl, ?_⟩
            have harg_ph : args[ctx.e.forwarded]'(by omega) = phase := by
              have := (List.getElem?_eq_getElem (by omega : ctx.e.forwarded < args.length)).symm.trans hph
              exact Option.some.inj this
            simp [Term.eval, harg_ph, BitVec.ofNat_toNat, BitVec.setWidth_eq]
          · have hk_gt : ctx.e.forwarded < k := by omega
            have hpre_len : (regs.take ctx.e.forwarded ++ [Term.lit phase.toNat]).length =
                ctx.e.forwarded + 1 := by simp [regs]; omega
            have hex_k : extra[k]'(by omega) = Term.arg k := by
              simp only [extra]
              rw [List.getElem_append_right (by omega)]
              simp only [hpre_len, List.getElem_drop, regs, List.getElem_map, List.getElem_range]
              congr 1; omega
            rw [hex_k]
            refine ⟨by simp [ExecRead.termBelowArg, hxs_len]; omega, ?_⟩
            cases k with
            | zero => omega
            | succ k1 =>
              simp only [Term.eval, HaleNative.Spine.environment, hwit₀_rv,
                List.getElem?_cons_succ]
              have htk_len : (args.take ctx.e.forwarded).length = ctx.e.forwarded := by
                simp [hlen]; omega
              have hrv_k : regVals[k1]? = some (args[k1 + 1]'(by omega)) := by
                rw [List.getElem?_append_right (by omega), htk_len,
                  List.getElem?_drop, show ctx.e.forwarded + 1 + (k1 - ctx.e.forwarded) = k1 + 1 by omega]
                exact List.getElem?_eq_getElem (by omega)
              simp [hrv_k]

/-- Operational byte-memory soundness of recursive worker execution (`Processes` -> `ExecWorker`). -/
theorem exec_processes_sound {capacity : Nat} {L : ProducerLayout capacity}
    (hL : L.Valid) {e : HaleNative.Spine.Entry}
    {allPhases : List W} {arity stepCap copyCap : Nat}
    (hcopy : checkCopy e copyCap = true)
    (hworker : checkWorkerPhases e allPhases allPhases arity stepCap = true)
    {args : List W} {inImg outImg : HaleNative.Spine.Image}
    (hproc : HaleNative.Spine.Processes e args inImg outImg) :
    args.length = arity + 1 →
    (∃ ph ∈ allPhases, args[e.forwarded]? = some ph) →
    ∀ (inFuel inPtr : Nat)
      (env : Env) (ast : ArenaState) (m : HaleMemory.Bytes),
      L.callerSpan.start ≤ ast.cur →
      ast.cur + workerBudget stepCap copyCap inImg outImg ≤ L.callerSpan.stop →
      HaleTrace.Output.StoredImage 8 m L.inSpan inFuel (toOutputImage inImg) inPtr →
      HaleTrace.Output.PlacedArgs (e.params.take (2 + args.length))
        ([L.callerHandle, BitVec.ofNat 64 inPtr] ++ args) env.reg →
      ExecWorker L e ast.scopes env ast m
        (fun rv ast' m' =>
          ast.cur ≤ ast'.cur ∧
          ast'.cur ≤ ast.cur + workerBudget stepCap copyCap inImg outImg ∧
          ast'.scopes = ast.scopes ∧
          HaleTrace.Output.StoredImage 8 m' ⟨ast.cur, ast'.cur - ast.cur⟩
            (imageNodes outImg) (toOutputImage outImg) rv.toNat ∧
          PreservedOutside L m m' ast.cur ast'.cur) := by
  induction hproc with
  | @stop args r s x v hfits hadv hall_s hc_runs =>
    intro hlen ⟨ph, hph_mem, hph_get⟩ inFuel inPtr env ast m
      hcur hfit hstored hplaced
    have hchk_ph : checkWorkerPhase e allPhases arity stepCap ph = true :=
      (List.all_eq_true.mp hworker) ph hph_mem
    obtain ⟨hfw, hpar, hwne, hrw, hrc, p, alloc, hrws, hnr, halloc_le, hst_eq, _⟩ :=
      checkWorkerPhase_tag_props hchk_ph hfits
    obtain ⟨hreg_len, hbase_words, _, hact⟩ :=
      advance_worker_shape hfw hlen hph_get hadv
    rw [hst_eq] at hact
    obtain ⟨fuel', q, _, htag_lt, hwrap, htag, hwords, hrefs_ex⟩ := storedImage_row_unpack hstored
    let regs := (List.range arity).map fun j => Term.arg (j + 1)
    let extra := regs.take e.forwarded ++ [Term.lit ph.toNat] ++ regs.drop e.forwarded
    unfold ExecRead.readWorkerStage at hrws
    dsimp only at hrws
    cases hrp_opt : ExecRead.readExecPlan e .worker r.tag extra with
    | none =>
      rw [hrp_opt] at hrws
      dsimp only [Option.getD] at hrws
      rcases Prod.mk.inj hrws with ⟨rfl, _⟩
      simp [ExecRead.planNoReject] at hnr
    | some pair =>
      rw [hrp_opt] at hrws
      dsimp only [Option.getD] at hrws
      subst hrws
      unfold ExecRead.readExecPlan at hrp_opt
      simp only [Option.bind_eq_bind, Option.pure_def] at hrp_opt
      obtain ⟨_, _, hrp1⟩ := ExecRead.bind_some_eq hrp_opt
      obtain ⟨_, _, hrp2⟩ := ExecRead.bind_some_eq hrp1
      try dsimp only at hrp2
      rw [hfits] at hrp2
      obtain ⟨_, hfs_eq, hrp2'⟩ := ExecRead.bind_some_eq hrp2
      obtain rfl := Option.some.inj hfs_eq
      obtain ⟨_, hg_cnt, hrp3⟩ := ExecRead.bind_some_eq hrp2'
      have hcnt : (r.fields.map Option.isNone).count true ≤ 1 := by
        simpa [decide_eq_true_eq] using ExecRead.guard_eq_some hg_cnt
      have hwalk := Option.some.inj hrp3
      obtain ⟨childPtr, hrefs⟩ := unpack_single_child hcnt hrefs_ex
      have hv_eq : v = s.image (.word 0) := copy_runs_eq hcopy hc_runs
      have hbud_le : stepCap + 0 + copyCap * imageNodes v ≤
          workerBudget stepCap copyCap (r.image x) v := by
        unfold workerBudget
        dsimp only
        have hpos := imageNodes_pos_of_row r x
        have : 1 * (stepCap + copyCap * imageNodes v) ≤
            imageNodes (r.image x) * (stepCap + copyCap * imageNodes v) :=
          Nat.mul_le_mul_right _ hpos
        omega
      let regVals := args.take e.forwarded ++ args.drop (e.forwarded + 1)
      let ctx : ExecRead.FrameCtx capacity := {
        L := L, e := e, mode := .worker, entryScopes := ast.scopes, m₀ := m,
        srcSpan := L.inSpan, cur₀ := ast.cur, allocBound := stepCap,
        subSelfCap := 0, subCopyCap := copyCap * imageNodes v,
        inRow := r, inChild := x, childOut := .word 0, outImg := v,
        inPtr := inPtr, payloadPtr := q, childPtr := childPtr, childFuel := fuel',
        baseXs := (r.words.headD 0) :: regVals, currentAction := .stop s
      }
      have hctx_val : ctx.Valid := {
        layoutValid := hL
        workerNeCopier := hwne
        workerNotRole := hrw
        copierNotRole := hrc
        curStart := hcur
        curFit := by dsimp only [ctx]; omega
        srcLoc := Or.inl ⟨Nat.le_refl _, Nat.le_refl _⟩
        tagLt := htag_lt
        atMostOneChild := hcnt
        wrapField := hwrap
        tagField := htag
        wordFields := fun j wv hj => ⟨hwords j wv hj, hbase_words j wv hj⟩
        refFields := hrefs
        copySpec := fun hmc => by dsimp only [ctx] at hmc; cases hmc
        runCopySelf := fun hmc => by dsimp only [ctx] at hmc; cases hmc
        runWorkerSelf := fun _ _ _ _ hca => by dsimp only [ctx] at hca; cases hca
        runWorkerCopy := fun _ rawImg hcases rawSpan rawPtr ast1 m1
            hraw_ins hraw_stop hcur1 hfit1 hraw_st eChild hpl1 => by
          dsimp only [ctx] at hcases hcur1 hfit1 ⊢
          rcases hcases with ⟨sOut, hca_eq, _, rfl⟩ | ⟨_, hca_eq, _⟩ | ⟨_, _, hca_eq, _⟩
          · injection hca_eq with hs_eq
            subst hs_eq
            have hfit_raw : ast1.cur + copyCap * imageNodes (s.image (.word 0)) ≤ L.callerSpan.stop := by
              rw [← hv_eq]; exact hfit1
            exact exec_copy_sound hL hcopy hc_runs rawSpan
              (imageNodes (s.image (.word 0))) rawPtr eChild ast1 m1
              (Or.inr ⟨hraw_ins, hraw_stop⟩) (Nat.le_trans hcur hcur1) hfit_raw hraw_st hpl1
          · cases hca_eq
          · cases hca_eq
      }
      let s₀ : ExecRead.Frame :=
        { args := e.params.zip ([ExecRead.Cell.arena, .wrapper] ++ extra.map ExecRead.Cell.scalar) }
      let wit₀ : ExecRead.FrameWit := {
        xs := (r.words.headD 0) :: regVals, blkAddr := fun _ => 0,
        localUsed := 0, subSelfUsed := 0, subCopyUsed := 0,
        resPtr := 0, resSpan := ⟨0, 0⟩, cpPtr := 0, cpSpan := ⟨0, 0⟩,
        localScopes := []
      }
      obtain ⟨hs₀_len, hwc₀, hargs₀⟩ :=
        worker_entry_argsOk (ctx := ctx) (s₀ := s₀) (wit₀ := wit₀) (env := env) (ast := ast)
          hfw hpar hlen hph_get rfl rfl hplaced
      have hinv₀ : ExecRead.FrameInv ctx s₀ wit₀ env 0 (fun _ => 8) ast m := {
        sitesLen := rfl
        curLo := Nat.le_refl _
        localBound := Nat.zero_le _
        selfBound := Nat.zero_le _
        copyBound := Nat.zero_le _
        curHi := by simp [ctx, wit₀]
        curStop := by dsimp only [ctx]; omega
        memPres := PreservedOutside.refl m ast.cur ast.cur
        xsLen := fun _ => by dsimp only [wit₀]; rw [hwc₀, List.length_cons, hreg_len]; simp [s₀]
        xsBase := fun _ _ => rfl
        argsOk := hargs₀
        sitesOk := fun _ _ h => by simp [s₀] at h
        blocksDisj := fun _ _ _ _ h => by simp [s₀] at h
        writesOk := fun _ h => by simp [s₀] at h
        childArgs := by
          refine ⟨fun _ => rfl, fun _ h => by simp [s₀] at h, ?_⟩
          intro hmc
          dsimp only [ctx] at hmc
          cases hmc
        childRes := fun h => by simp [s₀] at h
        copiedRes := fun _ h => by simp [s₀] at h
        scopesEq := rfl
        scopesRel := .nil
      }
      have hexec := ExecRead.walkWindow_sound hctx_val
        (base := e.worker) (size := e.code.length) (bytes := HaleNative.Spine.image e.code)
        256 0 (entryInitState e) hinv₀ hs₀_len
        (by
          dsimp only [ctx, s₀, ExecRead.FrameCtx.code, ExecRead.FrameCtx.fields]
          rw [hwalk]; exact hnr)
        (fun hmc => by dsimp only [ctx] at hmc; cases hmc)
        (by
          dsimp only [ctx, s₀, ExecRead.FrameCtx.code, ExecRead.FrameCtx.fields]
          rw [hwalk]; exact halloc_le)
        (by
          dsimp only [ctx, s₀, wit₀, ExecRead.FrameCtx.code, ExecRead.FrameCtx.fields]
          rw [hwalk]; exact hact)
      refine hexec.mono ?_
      intro rv ast' m' ⟨h1, h2, h3, h4, h5⟩
      exact ⟨h1, by dsimp only [ctx] at h2; omega, h3, h4, h5⟩
  | @skip args r more x y v hfits hadv hhas_r _ hc_runs ih =>
    intro hlen ⟨ph, hph_mem, hph_get⟩ inFuel inPtr env ast m
      hcur hfit hstored hplaced
    have hchk_ph : checkWorkerPhase e allPhases arity stepCap ph = true :=
      (List.all_eq_true.mp hworker) ph hph_mem
    obtain ⟨hfw, hpar, hwne, hrw, hrc, p, alloc, hrws, hnr, halloc_le, hst_eq, hnext_in⟩ :=
      checkWorkerPhase_tag_props hchk_ph hfits
    obtain ⟨hreg_len, hbase_words, hcnt_adv, hact⟩ :=
      advance_worker_shape hfw hlen hph_get hadv
    rw [hst_eq] at hact
    obtain ⟨hmore_len, hmore_ph⟩ := act_nextPhase_mem hnext_in hact
    obtain ⟨fuel', q, _, htag_lt, hwrap, htag, hwords, hrefs_ex⟩ := storedImage_row_unpack hstored
    have hcnt := hcnt_adv hhas_r
    obtain ⟨childPtr, hrefs⟩ := unpack_single_child hcnt hrefs_ex
    have hchild_st_m₀ : HaleTrace.Output.StoredImage 8 m L.inSpan fuel' (toOutputImage x) childPtr := by
      obtain ⟨j0, hj0_lt, hj0⟩ := List.getElem_of_mem (List.contains_iff_mem.mp hhas_r)
      exact (hrefs j0 ((List.getElem?_eq_getElem hj0_lt).trans (congrArg some hj0))).2
    have hv_eq : v = y := copy_runs_eq hcopy hc_runs
    have hnodes_in : imageNodes (r.image x) = 1 + imageNodes x :=
      imageNodes_one_child hhas_r hcnt x
    have hbud_eq : stepCap + workerBudget stepCap copyCap x y + copyCap * imageNodes v =
        workerBudget stepCap copyCap (r.image x) v := by
      unfold workerBudget
      dsimp only
      rw [hnodes_in, hv_eq, Nat.add_mul, Nat.one_mul]
      omega
    let regs := (List.range arity).map fun j => Term.arg (j + 1)
    let extra := regs.take e.forwarded ++ [Term.lit ph.toNat] ++ regs.drop e.forwarded
    unfold ExecRead.readWorkerStage at hrws
    dsimp only at hrws
    cases hrp_opt : ExecRead.readExecPlan e .worker r.tag extra with
    | none =>
      rw [hrp_opt] at hrws
      dsimp only [Option.getD] at hrws
      rcases Prod.mk.inj hrws with ⟨rfl, _⟩
      simp [ExecRead.planNoReject] at hnr
    | some pair =>
      rw [hrp_opt] at hrws
      dsimp only [Option.getD] at hrws
      subst hrws
      unfold ExecRead.readExecPlan at hrp_opt
      simp only [Option.bind_eq_bind, Option.pure_def] at hrp_opt
      obtain ⟨_, _, hrp1⟩ := ExecRead.bind_some_eq hrp_opt
      obtain ⟨_, _, hrp2⟩ := ExecRead.bind_some_eq hrp1
      try dsimp only at hrp2
      rw [hfits] at hrp2
      obtain ⟨_, hfs_eq, hrp2'⟩ := ExecRead.bind_some_eq hrp2
      obtain rfl := Option.some.inj hfs_eq
      obtain ⟨_, _, hrp3⟩ := ExecRead.bind_some_eq hrp2'
      have hwalk := Option.some.inj hrp3
      let regVals := args.take e.forwarded ++ args.drop (e.forwarded + 1)
      let ctx : ExecRead.FrameCtx capacity := {
        L := L, e := e, mode := .worker, entryScopes := ast.scopes, m₀ := m,
        srcSpan := L.inSpan, cur₀ := ast.cur, allocBound := stepCap,
        subSelfCap := workerBudget stepCap copyCap x y,
        subCopyCap := copyCap * imageNodes v,
        inRow := r, inChild := x, childOut := y, outImg := v,
        inPtr := inPtr, payloadPtr := q, childPtr := childPtr, childFuel := fuel',
        baseXs := (r.words.headD 0) :: regVals, currentAction := .resume more none
      }
      have hctx_val : ctx.Valid := {
        layoutValid := hL
        workerNeCopier := hwne
        workerNotRole := hrw
        copierNotRole := hrc
        curStart := hcur
        curFit := by dsimp only [ctx]; omega
        srcLoc := Or.inl ⟨Nat.le_refl _, Nat.le_refl _⟩
        tagLt := htag_lt
        atMostOneChild := hcnt
        wrapField := hwrap
        tagField := htag
        wordFields := fun j wv hj => ⟨hwords j wv hj, hbase_words j wv hj⟩
        refFields := hrefs
        copySpec := fun hmc => by dsimp only [ctx] at hmc; cases hmc
        runCopySelf := fun hmc => by dsimp only [ctx] at hmc; cases hmc
        runWorkerSelf := fun _ _ more1 optEmit1 hca1 _ ast1 m1 hcur1 hfit1 hpres1 eChild hpl1 => by
          dsimp only [ctx] at hca1 hcur1 hfit1 hpres1
          injection hca1 with hm_eq _
          subst hm_eq
          have hfit1_stop : ast1.cur ≤ L.callerSpan.stop := by omega
          have hsame_in : ∀ q1, L.inSpan.contains q1 → m1 q1 = m q1 := by
            apply hpres1.eq_on_disjoint
            · have hd := hL.inDisjCaller
              simp only [HaleMemory.Span.disjoint, HaleMemory.Span.stop] at hd hfit1_stop ⊢; omega
            · exact fun d => (hL.scratchDisjIn d).symm
          have hst1 := hchild_st_m₀.congr (fun q1 hq1 => (hsame_in q1 hq1).symm)
          exact ih hmore_len hmore_ph fuel' childPtr eChild ast1 m1
            (Nat.le_trans hcur hcur1) hfit1 hst1 hpl1
        runWorkerCopy := fun _ rawImg hcases rawSpan rawPtr ast1 m1
            hraw_ins hraw_stop hcur1 hfit1 hraw_st eChild hpl1 => by
          dsimp only [ctx] at hcases hcur1 hfit1 ⊢
          rcases hcases with ⟨_, hca_eq, _⟩ | ⟨_, _, hraw_eq⟩ | ⟨_, _, hca_eq, _⟩
          · cases hca_eq
          · rw [hraw_eq] at hraw_st ⊢
            have hfit_raw : ast1.cur + copyCap * imageNodes y ≤ L.callerSpan.stop := by
              rw [← hv_eq]; exact hfit1
            exact exec_copy_sound hL hcopy hc_runs rawSpan
              (imageNodes y) rawPtr eChild ast1 m1
              (Or.inr ⟨hraw_ins, hraw_stop⟩) (Nat.le_trans hcur hcur1) hfit_raw hraw_st hpl1
          · cases hca_eq
      }
      let s₀ : ExecRead.Frame :=
        { args := e.params.zip ([ExecRead.Cell.arena, .wrapper] ++ extra.map ExecRead.Cell.scalar) }
      let wit₀ : ExecRead.FrameWit := {
        xs := (r.words.headD 0) :: regVals, blkAddr := fun _ => 0,
        localUsed := 0, subSelfUsed := 0, subCopyUsed := 0,
        resPtr := 0, resSpan := ⟨0, 0⟩, cpPtr := 0, cpSpan := ⟨0, 0⟩,
        localScopes := []
      }
      obtain ⟨hs₀_len, hwc₀, hargs₀⟩ :=
        worker_entry_argsOk (ctx := ctx) (s₀ := s₀) (wit₀ := wit₀) (env := env) (ast := ast)
          hfw hpar hlen hph_get rfl rfl hplaced
      have hinv₀ : ExecRead.FrameInv ctx s₀ wit₀ env 0 (fun _ => 8) ast m := {
        sitesLen := rfl
        curLo := Nat.le_refl _
        localBound := Nat.zero_le _
        selfBound := Nat.zero_le _
        copyBound := Nat.zero_le _
        curHi := by simp [ctx, wit₀]
        curStop := by dsimp only [ctx]; omega
        memPres := PreservedOutside.refl m ast.cur ast.cur
        xsLen := fun _ => by dsimp only [wit₀]; rw [hwc₀, List.length_cons, hreg_len]; simp [s₀]
        xsBase := fun _ _ => rfl
        argsOk := hargs₀
        sitesOk := fun _ _ h => by simp [s₀] at h
        blocksDisj := fun _ _ _ _ h => by simp [s₀] at h
        writesOk := fun _ h => by simp [s₀] at h
        childArgs := by
          refine ⟨fun _ => rfl, fun _ h => by simp [s₀] at h, ?_⟩
          intro hmc
          dsimp only [ctx] at hmc
          cases hmc
        childRes := fun h => by simp [s₀] at h
        copiedRes := fun _ h => by simp [s₀] at h
        scopesEq := rfl
        scopesRel := .nil
      }
      have hexec := ExecRead.walkWindow_sound hctx_val
        (base := e.worker) (size := e.code.length) (bytes := HaleNative.Spine.image e.code)
        256 0 (entryInitState e) hinv₀ hs₀_len
        (by
          dsimp only [ctx, s₀, ExecRead.FrameCtx.code, ExecRead.FrameCtx.fields]
          rw [hwalk]; exact hnr)
        (fun hmc => by dsimp only [ctx] at hmc; cases hmc)
        (by
          dsimp only [ctx, s₀, ExecRead.FrameCtx.code, ExecRead.FrameCtx.fields]
          rw [hwalk]; exact halloc_le)
        (by
          dsimp only [ctx, s₀, wit₀, ExecRead.FrameCtx.code, ExecRead.FrameCtx.fields]
          rw [hwalk]; exact hact)
      refine hexec.mono ?_
      intro rv ast' m' ⟨h1, h2, h3, h4, h5⟩
      exact ⟨h1, by dsimp only [ctx] at h2; omega, h3, h4, h5⟩
  | @emit args r more s x y v hfits hadv hhas_r hhas_s _ hc_runs ih =>
    intro hlen ⟨ph, hph_mem, hph_get⟩ inFuel inPtr env ast m
      hcur hfit hstored hplaced
    have hchk_ph : checkWorkerPhase e allPhases arity stepCap ph = true :=
      (List.all_eq_true.mp hworker) ph hph_mem
    obtain ⟨hfw, hpar, hwne, hrw, hrc, p, alloc, hrws, hnr, halloc_le, hst_eq, hnext_in⟩ :=
      checkWorkerPhase_tag_props hchk_ph hfits
    obtain ⟨hreg_len, hbase_words, hcnt_adv, hact⟩ :=
      advance_worker_shape hfw hlen hph_get hadv
    rw [hst_eq] at hact
    obtain ⟨hmore_len, hmore_ph⟩ := act_nextPhase_mem hnext_in hact
    obtain ⟨fuel', q, _, htag_lt, hwrap, htag, hwords, hrefs_ex⟩ := storedImage_row_unpack hstored
    have hcnt := hcnt_adv hhas_r
    obtain ⟨childPtr, hrefs⟩ := unpack_single_child hcnt hrefs_ex
    have hchild_st_m₀ : HaleTrace.Output.StoredImage 8 m L.inSpan fuel' (toOutputImage x) childPtr := by
      obtain ⟨j0, hj0_lt, hj0⟩ := List.getElem_of_mem (List.contains_iff_mem.mp hhas_r)
      exact (hrefs j0 ((List.getElem?_eq_getElem hj0_lt).trans (congrArg some hj0))).2
    have hv_eq : v = s.image y := copy_runs_eq hcopy hc_runs
    have hnodes_in : imageNodes (r.image x) = 1 + imageNodes x :=
      imageNodes_one_child hhas_r hcnt x
    have hy_le_v : imageNodes y ≤ imageNodes v := by
      rw [hv_eq]
      have := imageNodes_child_le hhas_s y
      omega
    have hbud_le : stepCap + workerBudget stepCap copyCap x y + copyCap * imageNodes v ≤
        workerBudget stepCap copyCap (r.image x) v := by
      unfold workerBudget
      dsimp only
      have hmul1 : copyCap * imageNodes y ≤ copyCap * imageNodes v :=
        Nat.mul_le_mul_left _ hy_le_v
      have hmul2 : imageNodes x * (stepCap + copyCap * imageNodes y) ≤
          imageNodes x * (stepCap + copyCap * imageNodes v) :=
        Nat.mul_le_mul_left _ (by omega)
      rw [hnodes_in, Nat.add_mul, Nat.one_mul]
      omega
    let regs := (List.range arity).map fun j => Term.arg (j + 1)
    let extra := regs.take e.forwarded ++ [Term.lit ph.toNat] ++ regs.drop e.forwarded
    unfold ExecRead.readWorkerStage at hrws
    dsimp only at hrws
    cases hrp_opt : ExecRead.readExecPlan e .worker r.tag extra with
    | none =>
      rw [hrp_opt] at hrws
      dsimp only [Option.getD] at hrws
      rcases Prod.mk.inj hrws with ⟨rfl, _⟩
      simp [ExecRead.planNoReject] at hnr
    | some pair =>
      rw [hrp_opt] at hrws
      dsimp only [Option.getD] at hrws
      subst hrws
      unfold ExecRead.readExecPlan at hrp_opt
      simp only [Option.bind_eq_bind, Option.pure_def] at hrp_opt
      obtain ⟨_, _, hrp1⟩ := ExecRead.bind_some_eq hrp_opt
      obtain ⟨_, _, hrp2⟩ := ExecRead.bind_some_eq hrp1
      try dsimp only at hrp2
      rw [hfits] at hrp2
      obtain ⟨_, hfs_eq, hrp2'⟩ := ExecRead.bind_some_eq hrp2
      obtain rfl := Option.some.inj hfs_eq
      obtain ⟨_, _, hrp3⟩ := ExecRead.bind_some_eq hrp2'
      have hwalk := Option.some.inj hrp3
      let regVals := args.take e.forwarded ++ args.drop (e.forwarded + 1)
      let ctx : ExecRead.FrameCtx capacity := {
        L := L, e := e, mode := .worker, entryScopes := ast.scopes, m₀ := m,
        srcSpan := L.inSpan, cur₀ := ast.cur, allocBound := stepCap,
        subSelfCap := workerBudget stepCap copyCap x y,
        subCopyCap := copyCap * imageNodes v,
        inRow := r, inChild := x, childOut := y, outImg := v,
        inPtr := inPtr, payloadPtr := q, childPtr := childPtr, childFuel := fuel',
        baseXs := (r.words.headD 0) :: regVals, currentAction := .resume more (some s)
      }
      have hctx_val : ctx.Valid := {
        layoutValid := hL
        workerNeCopier := hwne
        workerNotRole := hrw
        copierNotRole := hrc
        curStart := hcur
        curFit := by dsimp only [ctx]; omega
        srcLoc := Or.inl ⟨Nat.le_refl _, Nat.le_refl _⟩
        tagLt := htag_lt
        atMostOneChild := hcnt
        wrapField := hwrap
        tagField := htag
        wordFields := fun j wv hj => ⟨hwords j wv hj, hbase_words j wv hj⟩
        refFields := hrefs
        copySpec := fun hmc => by dsimp only [ctx] at hmc; cases hmc
        runCopySelf := fun hmc => by dsimp only [ctx] at hmc; cases hmc
        runWorkerSelf := fun _ _ more1 optEmit1 hca1 _ ast1 m1 hcur1 hfit1 hpres1 eChild hpl1 => by
          dsimp only [ctx] at hca1 hcur1 hfit1 hpres1
          injection hca1 with hm_eq _
          subst hm_eq
          have hsame_in : ∀ q1, L.inSpan.contains q1 → m1 q1 = m q1 := by
            apply hpres1.eq_on_disjoint
            · have hd := hL.inDisjCaller
              simp only [HaleMemory.Span.disjoint, HaleMemory.Span.stop] at hd hfit1 ⊢; omega
            · exact fun d => (hL.scratchDisjIn d).symm
          have hst1 := hchild_st_m₀.congr (fun q1 hq1 => (hsame_in q1 hq1).symm)
          exact ih hmore_len hmore_ph fuel' childPtr eChild ast1 m1
            (Nat.le_trans hcur hcur1) hfit1 hst1 hpl1
        runWorkerCopy := fun _ rawImg hcases rawSpan rawPtr ast1 m1
            hraw_ins hraw_stop hcur1 hfit1 hraw_st eChild hpl1 => by
          dsimp only [ctx] at hcases hcur1 hfit1 ⊢
          rcases hcases with ⟨_, hca_eq, _⟩ | ⟨_, hca_eq, _⟩ | ⟨_, sOut, hca_eq, _, rfl⟩
          · cases hca_eq
          · cases hca_eq
          · injection hca_eq with _ hs_eq
            injection hs_eq with hs_eq'
            subst hs_eq'
            have hfit_raw : ast1.cur + copyCap * imageNodes (s.image y) ≤ L.callerSpan.stop := by
              rw [← hv_eq]; exact hfit1
            exact exec_copy_sound hL hcopy hc_runs rawSpan
              (imageNodes (s.image y)) rawPtr eChild ast1 m1
              (Or.inr ⟨hraw_ins, hraw_stop⟩) (Nat.le_trans hcur hcur1) hfit_raw hraw_st hpl1
      }
      let s₀ : ExecRead.Frame :=
        { args := e.params.zip ([ExecRead.Cell.arena, .wrapper] ++ extra.map ExecRead.Cell.scalar) }
      let wit₀ : ExecRead.FrameWit := {
        xs := (r.words.headD 0) :: regVals, blkAddr := fun _ => 0,
        localUsed := 0, subSelfUsed := 0, subCopyUsed := 0,
        resPtr := 0, resSpan := ⟨0, 0⟩, cpPtr := 0, cpSpan := ⟨0, 0⟩,
        localScopes := []
      }
      obtain ⟨hs₀_len, hwc₀, hargs₀⟩ :=
        worker_entry_argsOk (ctx := ctx) (s₀ := s₀) (wit₀ := wit₀) (env := env) (ast := ast)
          hfw hpar hlen hph_get rfl rfl hplaced
      have hinv₀ : ExecRead.FrameInv ctx s₀ wit₀ env 0 (fun _ => 8) ast m := {
        sitesLen := rfl
        curLo := Nat.le_refl _
        localBound := Nat.zero_le _
        selfBound := Nat.zero_le _
        copyBound := Nat.zero_le _
        curHi := by simp [ctx, wit₀]
        curStop := by dsimp only [ctx]; omega
        memPres := PreservedOutside.refl m ast.cur ast.cur
        xsLen := fun _ => by dsimp only [wit₀]; rw [hwc₀, List.length_cons, hreg_len]; simp [s₀]
        xsBase := fun _ _ => rfl
        argsOk := hargs₀
        sitesOk := fun _ _ h => by simp [s₀] at h
        blocksDisj := fun _ _ _ _ h => by simp [s₀] at h
        writesOk := fun _ h => by simp [s₀] at h
        childArgs := by
          refine ⟨fun _ => rfl, fun _ h => by simp [s₀] at h, ?_⟩
          intro hmc
          dsimp only [ctx] at hmc
          cases hmc
        childRes := fun h => by simp [s₀] at h
        copiedRes := fun _ h => by simp [s₀] at h
        scopesEq := rfl
        scopesRel := .nil
      }
      have hexec := ExecRead.walkWindow_sound hctx_val
        (base := e.worker) (size := e.code.length) (bytes := HaleNative.Spine.image e.code)
        256 0 (entryInitState e) hinv₀ hs₀_len
        (by
          dsimp only [ctx, s₀, ExecRead.FrameCtx.code, ExecRead.FrameCtx.fields]
          rw [hwalk]; exact hnr)
        (fun hmc => by dsimp only [ctx] at hmc; cases hmc)
        (by
          dsimp only [ctx, s₀, ExecRead.FrameCtx.code, ExecRead.FrameCtx.fields]
          rw [hwalk]; exact halloc_le)
        (by
          dsimp only [ctx, s₀, wit₀, ExecRead.FrameCtx.code, ExecRead.FrameCtx.fields]
          rw [hwalk]; exact hact)
      refine hexec.mono ?_
      intro rv ast' m' ⟨h1, h2, h3, h4, h5⟩
      exact ⟨h1, by dsimp only [ctx] at h2; omega, h3, h4, h5⟩

/-! ### Producer caller soundness (`checkCaller` -> `ExecCaller`) & `ProducedAndPublished` -/

/-- Evaluate a `CallerWord` against the caller's trailing scalar parameters
    (slots `1, 2, ...` after `input` at slot `0`). -/
def CallerWord.eval (scalarParams : List W) : CallerWord → Option W
  | .lit val => some val
  | .param slot =>
    if slot == 0 then none else scalarParams[slot - 1]?

private theorem matchCallerWords_eval {e : HaleNative.Spine.Entry}
    {callerVals scalarParams : List W} {env : Env} (w : Nat → Nat)
    (hvals : callerVals = [0#64, 0#64] ++ scalarParams ∨
      ∃ a0 a1, callerVals = [a0, a1] ++ scalarParams)
    (hpar : callerVals.length ≤ e.params.length)
    (hpl : HaleTrace.Output.PlacedArgs (e.params.take callerVals.length) callerVals env.reg) :
    ∀ {cws : List CallerWord} {ts : List Term} {initWords : List W},
      cws.length = ts.length →
      ExecRead.matchCallerWords e.params cws ts = true →
      cws.mapM (CallerWord.eval scalarParams) = some initWords →
      ts.map (Term.eval (entrySp e) w env) = initWords
  | [], [], initWords, _, _, hmap => by
    have : initWords = [] := by simpa using hmap.symm
    subst this; rfl
  | [], _ :: _, _, hlen, _, _ => by simp at hlen
  | _ :: _, [], _, hlen, _, _ => by simp at hlen
  | cw :: cws, t :: ts, initWords, hlen, hmatch, hmap => by
    simp only [ExecRead.matchCallerWords, Bool.and_eq_true] at hmatch
    simp only [List.mapM_cons, bind, Option.bind_eq_bind, pure, Option.pure_def] at hmap
    obtain ⟨w0, hw0, hm1⟩ := ExecRead.bind_some_eq hmap
    obtain ⟨ws, hws, hm2⟩ := ExecRead.bind_some_eq hm1
    obtain rfl := Option.some.inj hm2
    have htail := matchCallerWords_eval w hvals hpar hpl (by simp at hlen; omega) hmatch.2 hws
    simp only [List.map_cons, htail, List.cons.injEq, and_true]
    cases cw with
    | lit val =>
      simp only [CallerWord.eval, Option.some.injEq] at hw0
      subst hw0
      simp only [ExecRead.matchCallerWord, Bool.and_eq_true, beq_iff_eq] at hmatch
      have h1 := hmatch.1
      rw [ExecRead.closedTerm_eval_eq (entrySp e) w env h1.1, h1.2]
    | param slot =>
      dsimp only [CallerWord.eval] at hw0
      cases hsl0 : (slot == 0) with
      | true => simp [hsl0] at hw0
      | false =>
        simp only [hsl0, Bool.false_eq_true, ite_false] at hw0
        have hpos : 1 ≤ slot := by simp at hsl0; omega
        have hlt_sp : slot - 1 < scalarParams.length :=
          Nat.lt_of_not_le fun hge => by
            rw [List.getElem?_eq_none hge] at hw0; cases hw0
        obtain ⟨a0, a1, hcv_eq⟩ : ∃ a0 a1, callerVals = [a0, a1] ++ scalarParams := by
          rcases hvals with h | h
          · exact ⟨_, _, h⟩
          · exact h
        have hcv_len : callerVals.length = 2 + scalarParams.length := by
          simp [hcv_eq]; omega
        have hidx_lt : 1 + slot < callerVals.length := by omega
        have hpar_get : e.params[1 + slot]? = some (e.params[1 + slot]'(by omega)) :=
          List.getElem?_eq_getElem (by omega)
        dsimp only [ExecRead.matchCallerWord] at hmatch
        have hm1' := hmatch.1
        rw [hpar_get] at hm1'
        dsimp only at hm1'
        have ht_eq : t = .arg (e.params[1 + slot]'(by omega)) := eq_of_beq hm1'
        rw [ht_eq]
        have hreg_val := hpl.2 (1 + slot) (by simp [List.length_take]; omega) hidx_lt
        simp only [List.getElem_take] at hreg_val
        simp only [Term.eval, hreg_val, hcv_eq]
        have hget_sp : ([a0, a1] ++ scalarParams)[1 + slot]'(by simp; omega) = w0 := by
          have : ([a0, a1] ++ scalarParams)[1 + slot]? = some w0 := by
            rw [List.getElem?_append_right (by simp; omega)]
            simpa [show 1 + slot - 2 = slot - 1 by omega] using hw0
          exact Option.some.inj ((List.getElem?_eq_getElem _).symm.trans this)
        exact hget_sp

private structure CallerInv {capacity : Nat} (L : ProducerLayout capacity)
    (e : HaleNative.Spine.Entry) (stepCap copyCap cur₀ : Nat)
    (inImg outImg : HaleNative.Spine.Image) (m₀ : HaleMemory.Bytes)
    (cs : ExecRead.CallerState) (env : Env) (ast : ArenaState) (m : HaleMemory.Bytes) : Prop where
  curLo : cur₀ ≤ ast.cur
  curStop : ast.cur ≤ L.callerSpan.stop
  memPres : PreservedOutside L m₀ m cur₀ ast.cur
  scopesRel : Forall2
    (fun (sc : Nat × Bool) (rt : Nat × W) => sc.1 < cs.site ∧ env.oracle sc.1 = rt.2)
    cs.scopes ast.scopes
  progSpec : match cs.progress with
    | .start => ast.cur = cur₀
    | .ranWorker wSite =>
      wSite < cs.site ∧
      ast.cur ≤ cur₀ + workerBudget stepCap copyCap inImg outImg ∧
      HaleTrace.Output.StoredImage 8 m ⟨cur₀, ast.cur - cur₀⟩
        (imageNodes outImg) (toOutputImage outImg) (env.oracle wSite).toNat
    | .ranCopy cSite =>
      cSite < cs.site ∧
      ast.cur ≤ cur₀ + producerBudget stepCap copyCap inImg outImg ∧
      HaleTrace.Output.StoredImage 8 m L.callerSpan
        (imageNodes outImg) (toOutputImage outImg) (env.oracle cSite).toNat

private theorem stepCallerEvent_sound {capacity : Nat} {L : ProducerLayout capacity}
    (hL : L.Valid) {e : HaleNative.Spine.Entry}
    {allPhases : List W} {arity stepCap copyCap : Nat}
    (hcopy : checkCopy e copyCap = true)
    (hworker : checkWorkerPhases e allPhases allPhases arity stepCap = true)
    (_hwne : e.worker ≠ e.copier)
    (_hrw : (e.roles.lookup (e.worker : Int)).isNone = true)
    (_hrc : (e.roles.lookup (e.copier : Int)).isNone = true)
    {expectedWords : List CallerWord} {scalarParams initWords : List W}
    (heval : expectedWords.mapM (CallerWord.eval scalarParams) = some initWords)
    {inImg outImg : HaleNative.Spine.Image}
    (hproc : HaleNative.Spine.Processes e initWords inImg outImg)
    (hlen : initWords.length = arity + 1)
    (hph : ∃ ph ∈ allPhases, initWords[e.forwarded]? = some ph)
    (hparamLen : 2 + scalarParams.length ≤ e.params.length)
    {cur₀ inFuel inPtr : Nat} {m₀ : HaleMemory.Bytes}
    (hcur₀ : L.callerSpan.start ≤ cur₀)
    (hfit₀ : cur₀ + producerBudget stepCap copyCap inImg outImg ≤ L.callerSpan.stop)
    (hstored₀ : HaleTrace.Output.StoredImage 8 m₀ L.inSpan inFuel (toOutputImage inImg) inPtr)
    {cs cs' : ExecRead.CallerState} {ev : Event} {nextCtrl : Control}
    {env : Env} {w : Nat → Nat} {ast : ArenaState} {m : HaleMemory.Bytes}
    {post : W → ArenaState → HaleMemory.Bytes → Prop}
    (hpl : HaleTrace.Output.PlacedArgs (e.params.take (2 + scalarParams.length))
      ([L.callerHandle, BitVec.ofNat 64 inPtr] ++ scalarParams) env.reg)
    (hinv : CallerInv L e stepCap copyCap cur₀ inImg outImg m₀ cs env ast m)
    (hstep : ExecRead.stepCallerEvent e expectedWords cs ev = some cs')
    (hcont : ∀ env' w' ast' m',
      env'.reg = env.reg →
      CallerInv L e stepCap copyCap cur₀ inImg outImg m₀ cs' env' ast' m' →
      ExecProg L e [] nextCtrl env' cs'.site w' ast' m' post) :
    ExecProg L e [] (.onEvent ev nextCtrl) env cs.site w ast m post := by
  cases ev with
  | load _ _ | store _ _ _ => simp [ExecRead.stepCallerEvent] at hstep
  | call fn args passed =>
    cases passed with
    | cons _ _ => simp [ExecRead.stepCallerEvent] at hstep
    | nil =>
      unfold ExecRead.stepCallerEvent at hstep
      have hplen8 : e.params.length = 8 := entry_params_len e
      let arenaReg := e.params[0]'(by omega)
      let inReg := e.params[1]'(by omega)
      have hp0_eq : e.params[0]? = some arenaReg := List.getElem?_eq_getElem (by omega)
      have hp1_eq : e.params[1]? = some inReg := List.getElem?_eq_getElem (by omega)
      rw [hp0_eq, hp1_eq] at hstep
      dsimp only [Option.bind_eq_bind, Option.bind, Option.pure_def] at hstep
      have hreg_arena : env.reg arenaReg = L.callerHandle := by
        have h0 := hpl.2 0 (by simp [List.length_take]; omega) (by simp)
        simp only [List.getElem_take] at h0
        exact h0
      have hreg_in : env.reg inReg = BitVec.ofNat 64 inPtr := by
        have h1 := hpl.2 1 (by simp [List.length_take]; omega) (by simp)
        simp only [List.getElem_take] at h1
        exact h1
      by_cases hfn_w : (fn == (e.worker : Int)) = true
      · rw [ite_eq_left hfn_w] at hstep
        have hfn_eq : fn = (e.worker : Int) := eq_of_beq hfn_w
        subst hfn_eq
        obtain ⟨_, hg_pr, hs1⟩ := ExecRead.bind_some_eq hstep
        have hpr_st : cs.progress = .start := eq_of_beq (ExecRead.guard_eq_some hg_pr)
        obtain ⟨_, hg_ar, hs2⟩ := ExecRead.bind_some_eq hs1
        obtain ⟨_, hg_01, hs3⟩ := ExecRead.bind_some_eq hs2
        obtain ⟨_, hg_mw, hs4⟩ := ExecRead.bind_some_eq hs3
        obtain rfl := Option.some.inj hs4
        have hg_ar' := ExecRead.guard_eq_some hg_ar
        have hg_01' := ExecRead.guard_eq_some hg_01
        have hg_mw' := ExecRead.guard_eq_some hg_mw
        simp only [Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq] at hg_ar' hg_01'
        let arCall := 2 + expectedWords.length
        have hew_len : expectedWords.length = initWords.length := by
          have : ∀ (cws : List CallerWord) (ws : List W),
              cws.mapM (CallerWord.eval scalarParams) = some ws → cws.length = ws.length := by
            intro cws; induction cws with
            | nil =>
              intro ws h
              simp only [List.mapM_nil, pure, Option.pure_def, Option.some.injEq] at h
              subst h; rfl
            | cons c tl ih =>
              intro ws h
              simp only [List.mapM_cons, bind, Option.bind_eq_bind, pure, Option.pure_def] at h
              obtain ⟨_, _, h1⟩ := ExecRead.bind_some_eq h
              obtain ⟨ws', h2, h3⟩ := ExecRead.bind_some_eq h1
              obtain rfl := Option.some.inj h3
              simp [ih ws' h2]
          exact this expectedWords initWords heval
        have harCall_eq : arCall = 2 + initWords.length := by simp [arCall, hew_len]
        have hcur_eq0 : ast.cur = cur₀ := by
          have hp := hinv.progSpec; rw [hpr_st] at hp; exact hp
        have hcStop := hinv.curStop
        have hsame_in : ∀ q, L.inSpan.contains q → m q = m₀ q := by
          apply hinv.memPres.eq_on_disjoint
          · have hd := hL.inDisjCaller
            simp only [HaleMemory.Span.disjoint, HaleMemory.Span.stop] at hd hcStop ⊢; omega
          · exact fun d => (hL.scratchDisjIn d).symm
        have hstored_m := hstored₀.congr (fun q hq => (hsame_in q hq).symm)
        have hfit_w : ast.cur + workerBudget stepCap copyCap inImg outImg ≤ L.callerSpan.stop := by
          unfold producerBudget at hfit₀
          unfold workerBudget
          dsimp only at hfit₀ ⊢
          omega
        have hargs_ev : (args.take arCall).map (Term.eval (entrySp e) w env) =
            [L.callerHandle, BitVec.ofNat 64 inPtr] ++ initWords := by
          cases args with | nil => simp at hg_ar'; try omega | cons a0 tl0 =>
          cases tl0 with | nil => simp at hg_ar'; try omega | cons a1 restArgs =>
          simp only [List.getElem?_cons_zero, List.getElem?_cons_succ, Option.some.injEq] at hg_01'
          rcases hg_01' with ⟨rfl, rfl⟩
          have harCall_add : arCall = expectedWords.length + 2 := by dsimp only [arCall]; omega
          have htk_eq : (Term.arg arenaReg :: Term.arg inReg :: restArgs).take arCall =
              Term.arg arenaReg :: Term.arg inReg :: restArgs.take expectedWords.length := by
            rw [harCall_add]; rfl
          rw [htk_eq] at hg_mw' ⊢
          simp only [List.drop_succ_cons, List.drop_zero] at hg_mw'
          have hrest_len : expectedWords.length = (restArgs.take expectedWords.length).length := by
            have har1 : 2 + expectedWords.length ≤ restArgs.length + 2 := by
              simpa [arCall] using hg_ar'.1
            rw [List.length_take]
            omega
          have hcv_len :
              ([L.callerHandle, BitVec.ofNat 64 inPtr] ++ scalarParams).length =
                2 + scalarParams.length := by
            simp; omega
          have htail_ev := matchCallerWords_eval w
            (Or.inr ⟨L.callerHandle, BitVec.ofNat 64 inPtr, rfl⟩)
            (by rw [hcv_len]; exact hparamLen)
            (by rw [hcv_len]; exact hpl)
            hrest_len hg_mw' heval
          simp [Term.eval, hreg_arena, hreg_in, htail_ev]
        refine .onCallWorker (arity := arCall) (by dsimp only [arCall]; omega) hg_ar'.1 hg_ar'.2
          (mid := fun rv astMid mMid =>
            ast.cur ≤ astMid.cur ∧
            astMid.cur ≤ ast.cur + workerBudget stepCap copyCap inImg outImg ∧
            astMid.scopes = ast.scopes ∧
            HaleTrace.Output.StoredImage 8 mMid ⟨ast.cur, astMid.cur - ast.cur⟩
              (imageNodes outImg) (toOutputImage outImg) rv.toNat ∧
            PreservedOutside L m mMid ast.cur astMid.cur)
          (fun eChild hpl_c => by
            rw [hargs_ev, harCall_eq] at hpl_c
            exact exec_processes_sound hL hcopy hworker hproc hlen hph
              inFuel inPtr eChild ast m (hcur_eq0 ▸ hcur₀) hfit_w hstored_m hpl_c)
          ?_
        intro rv astMid mMid ⟨hc_lo, hc_hi, hsc_eq, hst_mid, hpr_mid⟩
        refine hcont _ _ _ _ rfl ?_
        refine {
          curLo := by omega
          curStop := by omega
          memPres := hinv.memPres.trans_sub hpr_mid ⟨Nat.le_refl _, hc_lo, by omega, Nat.le_refl _⟩
          scopesRel := by
            dsimp only
            rw [hsc_eq]
            refine hinv.scopesRel.imp ?_
            intro sc rt ⟨hlt, hor⟩
            have hne : sc.1 ≠ cs.site := by omega
            exact ⟨by omega, by simp [HaleTrace.Output.stepEnv, hne, hor]⟩
          progSpec := by
            dsimp only
            simp only [HaleTrace.Output.stepEnv, ite_true]
            refine ⟨by omega, by omega, ?_⟩
            rwa [hcur_eq0] at hst_mid
        }
      · rw [ite_eq_right hfn_w] at hstep
        by_cases hfn_c : (fn == (e.copier : Int)) = true
        · rw [ite_eq_left hfn_c] at hstep
          have hfn_eq : fn = (e.copier : Int) := eq_of_beq hfn_c
          subst hfn_eq
          cases hpr : cs.progress with
          | start | ranCopy _ => rw [hpr] at hstep; cases hstep
          | ranWorker wSite =>
            rw [hpr] at hstep; dsimp only at hstep
            obtain ⟨_, hg_l2, hs1⟩ := ExecRead.bind_some_eq hstep
            obtain ⟨_, hg_01, hs2⟩ := ExecRead.bind_some_eq hs1
            obtain rfl := Option.some.inj hs2
            have hlen2 : 2 ≤ args.length := by
              simpa [decide_eq_true_eq] using ExecRead.guard_eq_some hg_l2
            have hg_01' := ExecRead.guard_eq_some hg_01
            simp only [Bool.and_eq_true, beq_iff_eq] at hg_01'
            have hps := hinv.progSpec; rw [hpr] at hps
            obtain ⟨hw_lt, hcur_wb, hst_w⟩ := hps
            have hargs_ev : (args.take 2).map (Term.eval (entrySp e) w env) =
                [BitVec.ofNat 64 (env.oracle wSite).toNat, L.callerHandle] := by
              cases args with | nil => simp at hlen2 | cons a0 tl0 =>
              cases tl0 with | nil => simp at hlen2 | cons a1 _ =>
              simp only [List.getElem?_cons_zero, List.getElem?_cons_succ, Option.some.injEq] at hg_01'
              rcases hg_01' with ⟨rfl, rfl⟩
              simp [Term.eval, hreg_arena, BitVec.ofNat_toNat, BitVec.setWidth_eq]
            have hruns_out := processes_out_runs_copy hcopy hproc
            have hsrc_ins : (HaleMemory.Span.mk cur₀ (ast.cur - cur₀)).inside L.callerSpan := by
              have := hinv.curLo; have hcStop := hinv.curStop
              simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hcStop ⊢; omega
            have hsrc_stop : (HaleMemory.Span.mk cur₀ (ast.cur - cur₀)).stop ≤ ast.cur := by
              have := hinv.curLo; simp only [HaleMemory.Span.stop]; omega
            have hfit_c : ast.cur + copyCap * imageNodes outImg ≤ L.callerSpan.stop := by
              unfold producerBudget at hfit₀; unfold workerBudget at hcur_wb
              dsimp only at hfit₀ hcur_wb; omega
            refine .onCallCopy hlen2
              (mid := fun rv astMid mMid =>
                ast.cur ≤ astMid.cur ∧
                astMid.cur ≤ ast.cur + copyCap * imageNodes outImg ∧
                astMid.scopes = ast.scopes ∧
                outImg = outImg ∧
                HaleTrace.Output.StoredImage 8 mMid ⟨ast.cur, astMid.cur - ast.cur⟩
                  (imageNodes outImg) (toOutputImage outImg) rv.toNat ∧
                PreservedOutside L m mMid ast.cur astMid.cur)
              (fun eChild hpl_c => by
                rw [hargs_ev] at hpl_c
                exact exec_copy_sound hL hcopy hruns_out ⟨cur₀, ast.cur - cur₀⟩
                  (imageNodes outImg) (env.oracle wSite).toNat eChild ast m
                  (Or.inr ⟨hsrc_ins, hsrc_stop⟩) (Nat.le_trans hcur₀ hinv.curLo)
                  hfit_c hst_w hpl_c)
              ?_
            intro rv astMid mMid ⟨hc_lo, hc_hi, hsc_eq, _, hst_mid, hpr_mid⟩
            refine hcont _ _ _ _ rfl ?_
            refine {
              curLo := Nat.le_trans hinv.curLo hc_lo
              curStop := by omega
              memPres := hinv.memPres.trans_sub hpr_mid
                ⟨Nat.le_refl _, hc_lo, hinv.curLo, Nat.le_refl _⟩
              scopesRel := by
                dsimp only
                rw [hsc_eq]
                refine hinv.scopesRel.imp ?_
                intro sc rt ⟨hlt, hor⟩
                have hne : sc.1 ≠ cs.site := by omega
                exact ⟨by omega, by simp [HaleTrace.Output.stepEnv, hne, hor]⟩
              progSpec := by
                dsimp only
                simp only [HaleTrace.Output.stepEnv, ite_true]
                have hcal_ins : (HaleMemory.Span.mk ast.cur (astMid.cur - ast.cur)).inside
                    L.callerSpan := by
                  have := hinv.curLo
                  simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hfit_c ⊢; omega
                refine ⟨by omega, ?_, storedImage_widen hcal_ins hst_mid⟩
                unfold producerBudget; unfold workerBudget at hcur_wb
                dsimp only at hcur_wb ⊢; omega
            }
        · rw [ite_eq_right hfn_c] at hstep
          cases hrole : e.roles.lookup fn with
          | none => rw [hrole] at hstep; cases hstep
          | some role =>
            rw [hrole] at hstep
            cases role with
            | alloc => cases hstep
            | create =>
              dsimp only at hstep
              obtain ⟨_, hg_cr, hs1⟩ := ExecRead.bind_some_eq hstep
              obtain rfl := Option.some.inj hs1
              have hg_cr' := ExecRead.guard_eq_some hg_cr
              simp only [Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq] at hg_cr'
              have ha0 : args[0]! = .arg arenaReg := by
                cases args with | nil => simp at hg_cr' | cons a0 _ =>
                  simpa using hg_cr'.2
              refine .onCreate hrole hg_cr'.1
                (Or.inl (by rw [ha0]; exact hreg_arena)) ?_
              intro subH
              refine hcont _ _ _ _ rfl ?_
              refine {
                curLo := hinv.curLo
                curStop := hinv.curStop
                memPres := hinv.memPres
                scopesRel := by
                  dsimp only
                  exact Forall2.cons
                    (R := fun (sc : Nat × Bool) (rt : Nat × W) =>
                      sc.1 < cs.site + 1 ∧
                        (HaleTrace.Output.stepEnv env cs.site subH).oracle sc.1 = rt.2)
                    ⟨by omega, by simp [HaleTrace.Output.stepEnv]⟩
                    (hinv.scopesRel.imp fun sc rt ⟨hlt, hor⟩ => by
                      have hne : sc.1 ≠ cs.site := by omega
                      exact ⟨by omega, by simp [HaleTrace.Output.stepEnv, hne, hor]⟩)
                progSpec := by
                  have hps := hinv.progSpec
                  cases hpr : cs.progress <;> rw [hpr] at hps <;> dsimp only
                  · exact hps
                  · rename_i wSite
                    have hne : wSite ≠ cs.site := by omega
                    simp only [HaleTrace.Output.stepEnv, hne, ite_false]
                    exact ⟨by omega, hps.2.1, hps.2.2⟩
                  · rename_i cSite
                    have hne : cSite ≠ cs.site := by omega
                    simp only [HaleTrace.Output.stepEnv, hne, ite_false]
                    exact ⟨by omega, hps.2.1, hps.2.2⟩
              }
            | set =>
              dsimp only at hstep
              obtain ⟨_, hg_st, hs1⟩ := ExecRead.bind_some_eq hstep
              obtain rfl := Option.some.inj hs1
              have hg_st' := ExecRead.guard_eq_some hg_st
              simp only [Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq] at hg_st'
              have ha0 : args[0]! = .arg arenaReg := by
                cases args with | nil => simp at hg_st' | cons a0 _ =>
                  simpa using hg_st'.2
              refine .onSet hrole hg_st'.1 (by rw [ha0]; exact hreg_arena) ?_
              intro retDummy
              refine hcont _ _ _ _ rfl ?_
              refine {
                curLo := hinv.curLo
                curStop := hinv.curStop
                memPres := hinv.memPres
                scopesRel := by
                  dsimp only
                  have hrel := hinv.scopesRel
                  cases hsc : cs.scopes with
                  | nil =>
                    rw [hsc] at hrel
                    rw [forall2_nil_inv hrel]
                    exact .nil
                  | cons hd tl =>
                    rw [hsc] at hrel
                    rcases hd with ⟨k, act⟩
                    obtain ⟨bRt, restRt, has_eq, hhead, htail⟩ := forall2_cons_inv hrel
                    rw [has_eq]
                    cases act
                    · refine (Forall2.cons
                        (R := fun (sc : Nat × Bool) (rt : Nat × W) =>
                          sc.1 < cs.site ∧ env.oracle sc.1 = rt.2)
                        (a := (k, true)) hhead htail).imp ?_
                      intro sc rt ⟨hlt, hor⟩
                      have hne : sc.1 ≠ cs.site := by omega
                      exact ⟨by omega, by simp [HaleTrace.Output.stepEnv, hne, hor]⟩
                    · refine (Forall2.cons
                        (R := fun (sc : Nat × Bool) (rt : Nat × W) =>
                          sc.1 < cs.site ∧ env.oracle sc.1 = rt.2)
                        (a := (k, true)) hhead htail).imp ?_
                      intro sc rt ⟨hlt, hor⟩
                      have hne : sc.1 ≠ cs.site := by omega
                      exact ⟨by omega, by simp [HaleTrace.Output.stepEnv, hne, hor]⟩
                progSpec := by
                  have hps := hinv.progSpec
                  cases hpr : cs.progress <;> rw [hpr] at hps <;> dsimp only
                  · exact hps
                  · rename_i wSite
                    have hne : wSite ≠ cs.site := by omega
                    simp only [HaleTrace.Output.stepEnv, hne, ite_false]
                    exact ⟨by omega, hps.2.1, hps.2.2⟩
                  · rename_i cSite
                    have hne : cSite ≠ cs.site := by omega
                    simp only [HaleTrace.Output.stepEnv, hne, ite_false]
                    exact ⟨by omega, hps.2.1, hps.2.2⟩
              }
            | release =>
              dsimp only at hstep
              cases hsc : cs.scopes with
              | nil => rw [hsc] at hstep; cases hstep
              | cons topSc restSc =>
                rw [hsc] at hstep
                rcases topSc with ⟨k, act⟩
                dsimp only at hstep
                obtain ⟨_, hg_rl, hs1⟩ := ExecRead.bind_some_eq hstep
                obtain rfl := Option.some.inj hs1
                have hg_rl' := ExecRead.guard_eq_some hg_rl
                simp only [Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq] at hg_rl'
                have ha0 : args[0]! = .result k := by
                  cases args with | nil => simp at hg_rl' | cons a0 _ =>
                    simpa using hg_rl'.2
                have hrel := hinv.scopesRel
                rw [hsc] at hrel
                obtain ⟨⟨subId, subH⟩, restRt, has_eq, hhead, htail⟩ := forall2_cons_inv hrel
                refine .onRelease hrole hg_rl'.1 has_eq
                  (by rw [ha0]; exact hhead.2) ?_
                intro retDummy m' hsame_scr
                have hcal_same : ∀ q, L.callerSpan.contains q → m' q = m q := by
                  intro q hq
                  have hd := hL.scratchDisjCaller subId
                  have hnot : ¬ (L.scratchSpan subId).contains q := by
                    simp only [HaleMemory.Span.disjoint, HaleMemory.Span.contains,
                      HaleMemory.Span.stop] at hd hq ⊢
                    omega
                  exact hsame_scr q hnot
                refine hcont _ _ _ _ rfl ?_
                refine {
                  curLo := hinv.curLo
                  curStop := hinv.curStop
                  memPres := hinv.memPres.release hsame_scr
                  scopesRel := by
                    dsimp only
                    exact htail.imp fun sc rt ⟨hlt, hor⟩ => by
                      have hne : sc.1 ≠ cs.site := by omega
                      exact ⟨by omega, by simp [HaleTrace.Output.stepEnv, hne, hor]⟩
                  progSpec := by
                    have hps := hinv.progSpec
                    cases hpr : cs.progress <;> rw [hpr] at hps <;> dsimp only
                    · exact hps
                    · rename_i wSite
                      have hne : wSite ≠ cs.site := by omega
                      simp only [HaleTrace.Output.stepEnv, hne, ite_false]
                      have hlo := hinv.curLo; have hhi := hinv.curStop
                      refine ⟨by omega, hps.2.1, hps.2.2.congr fun q hq => (hcal_same q ?_).symm⟩
                      simp only [HaleMemory.Span.contains, HaleMemory.Span.stop] at hq hhi ⊢
                      omega
                    · rename_i cSite
                      have hne : cSite ≠ cs.site := by omega
                      simp only [HaleTrace.Output.stepEnv, hne, ite_false]
                      exact ⟨by omega, hps.2.1,
                        hps.2.2.congr fun q hq => (hcal_same q hq).symm⟩
                }

/-- Operational byte-memory soundness of a linked producer caller
    (`checkCaller` -> `ExecCaller`), deriving `StoredImage` of `outImg` in
    `L.callerSpan` at the returned pointer without assuming any output image. -/
theorem exec_caller_sound {capacity : Nat} {L : ProducerLayout capacity}
    (hL : L.Valid) {e : HaleNative.Spine.Entry}
    {allPhases : List W} {arity stepCap copyCap : Nat}
    {caller : ProducerCaller} {expectedWords : List CallerWord}
    {scalarParams initWords : List W}
    (hcopy : checkCopy e copyCap = true)
    (hworker : checkWorkerPhases e allPhases allPhases arity stepCap = true)
    (hcaller : checkCaller e caller expectedWords = true)
    (heval : expectedWords.mapM (CallerWord.eval scalarParams) = some initWords)
    {inImg outImg : HaleNative.Spine.Image}
    (hproc : HaleNative.Spine.Processes e initWords inImg outImg)
    (hlen : initWords.length = arity + 1)
    (hph : ∃ ph ∈ allPhases, initWords[e.forwarded]? = some ph)
    (hparamLen : 2 + scalarParams.length ≤ e.params.length)
    (inFuel inPtr : Nat) (env : Env) (ast : ArenaState) (m : HaleMemory.Bytes)
    (hscopes : ast.scopes = [])
    (hcur : L.callerSpan.start ≤ ast.cur)
    (hfit : ast.cur + producerBudget stepCap copyCap inImg outImg ≤ L.callerSpan.stop)
    (hstored : HaleTrace.Output.StoredImage 8 m L.inSpan inFuel (toOutputImage inImg) inPtr)
    (hplaced : HaleTrace.Output.PlacedArgs (e.params.take (2 + scalarParams.length))
      ([L.callerHandle, BitVec.ofNat 64 inPtr] ++ scalarParams) env.reg) :
    ExecCaller L e caller env ast m
      (fun rv ast' m' =>
        ast.cur ≤ ast'.cur ∧
        ast'.cur ≤ ast.cur + producerBudget stepCap copyCap inImg outImg ∧
        ast'.scopes = [] ∧
        HaleTrace.Output.StoredImage 8 m' L.callerSpan
          (imageNodes outImg) (toOutputImage outImg) rv.toNat ∧
        PreservedOutside L m m' ast.cur ast'.cur) := by
  unfold checkCaller at hcaller
  simp only [Bool.and_eq_true, bne_iff_ne] at hcaller
  rcases hcaller with ⟨⟨⟨⟨⟨⟨_, _⟩, _⟩, hwne⟩, hrw⟩, hrc⟩, hwalk⟩
  let post : W → ArenaState → HaleMemory.Bytes → Prop := fun rv ast' m' =>
    ast.cur ≤ ast'.cur ∧
    ast'.cur ≤ ast.cur + producerBudget stepCap copyCap inImg outImg ∧
    ast'.scopes = [] ∧
    HaleTrace.Output.StoredImage 8 m' L.callerSpan
      (imageNodes outImg) (toOutputImage outImg) rv.toNat ∧
    PreservedOutside L m m' ast.cur ast'.cur
  have tree_sound : ∀ (tr : Tree) (cs : ExecRead.CallerState)
      (env1 : Env) (w1 : Nat → Nat) (ast1 : ArenaState) (m1 : HaleMemory.Bytes),
      env1.reg = env.reg →
      CallerInv L e stepCap copyCap ast.cur inImg outImg m cs env1 ast1 m1 →
      ExecRead.checkCallerTree e expectedWords tr cs = true →
      ExecProg L e [] (.tree tr) env1 cs.site w1 ast1 m1 post := by
    intro tr
    induction tr with
    | halt | stuck _ | branch _ _ _ =>
      intro _ _ _ _ _ _ _ h; simp [ExecRead.checkCallerTree] at h
    | ret v =>
      intro cs env1 w1 ast1 m1 _ hinv1 htr
      dsimp only [ExecRead.checkCallerTree] at htr
      simp only [Bool.and_eq_true, List.isEmpty_iff] at htr
      rcases htr with ⟨hsc_nil, hpr_chk⟩
      have hrel := hinv1.scopesRel
      rw [hsc_nil] at hrel
      have hast_nil : ast1.scopes = [] := forall2_nil_inv hrel
      cases hpr : cs.progress with
      | start | ranWorker _ => try rw [hpr] at hpr_chk; simp at hpr_chk
      | ranCopy cSite =>
        try rw [hpr] at hpr_chk
        have hv_eq : v = .result cSite := eq_of_beq hpr_chk
        subst hv_eq
        have hps := hinv1.progSpec; rw [hpr] at hps
        exact .treeRet hast_nil ⟨hinv1.curLo, hps.2.1, hast_nil, hps.2.2, hinv1.memPres⟩
    | step ev rest ih =>
      intro cs env1 w1 ast1 m1 hreg1 hinv1 htr
      dsimp only [ExecRead.checkCallerTree] at htr
      cases hst : ExecRead.stepCallerEvent e expectedWords cs ev with
      | none => try rw [hst] at htr; simp at htr
      | some cs' =>
        try rw [hst] at htr
        have hpl1 : HaleTrace.Output.PlacedArgs (e.params.take (2 + scalarParams.length))
            ([L.callerHandle, BitVec.ofNat 64 inPtr] ++ scalarParams) env1.reg := by
          rwa [hreg1]
        exact .treeStep (stepCallerEvent_sound hL hcopy hworker hwne hrw hrc heval
          hproc hlen hph hparamLen hcur hfit hstored hpl1 hinv1 hst
          (fun env2 w2 ast2 m2 hreg2 hinv2 =>
            ih cs' env2 w2 ast2 m2 (hreg2.trans hreg1) hinv2 htr))
  have events_sound : ∀ (es : List Event) (cs csEnd : ExecRead.CallerState)
      (nextPc : Nat) (st' : State)
      (env1 : Env) (w1 : Nat → Nat) (ast1 : ArenaState) (m1 : HaleMemory.Bytes),
      env1.reg = env.reg →
      CallerInv L e stepCap copyCap ast.cur inImg outImg m cs env1 ast1 m1 →
      ExecRead.stepCallerEvents e expectedWords cs es = some csEnd →
      (∀ env2 w2 ast2 m2,
        env2.reg = env.reg →
        CallerInv L e stepCap copyCap ast.cur inImg outImg m csEnd env2 ast2 m2 →
        ExecProg L e []
          (.window caller.address caller.code.length (HaleNative.Spine.image caller.code)
            nextPc st')
          env2 csEnd.site w2 ast2 m2 post) →
      ExecProg L e []
        (.events es caller.address caller.code.length (HaleNative.Spine.image caller.code)
          nextPc st')
        env1 cs.site w1 ast1 m1 post := by
    intro es
    induction es with
    | nil =>
      intro cs csEnd _ _ env1 w1 ast1 m1 hreg1 hinv1 hes hk
      obtain rfl := Option.some.inj hes
      exact .evNil (hk env1 w1 ast1 m1 hreg1 hinv1)
    | cons ev tl ih =>
      intro cs csEnd nextPc st' env1 w1 ast1 m1 hreg1 hinv1 hes hk
      dsimp only [ExecRead.stepCallerEvents, Option.bind_eq_bind] at hes
      obtain ⟨cs1, hst, hes_tl⟩ := ExecRead.bind_some_eq hes
      have hpl1 : HaleTrace.Output.PlacedArgs (e.params.take (2 + scalarParams.length))
          ([L.callerHandle, BitVec.ofNat 64 inPtr] ++ scalarParams) env1.reg := by
        rwa [hreg1]
      exact .evCons (stepCallerEvent_sound hL hcopy hworker hwne hrw hrc heval
        hproc hlen hph hparamLen hcur hfit hstored hpl1 hinv1 hst
        (fun env2 w2 ast2 m2 hreg2 hinv2 =>
          ih cs1 csEnd nextPc st' env2 w2 ast2 m2 (hreg2.trans hreg1) hinv2 hes_tl hk))
  have win_sound : ∀ (fuel pc : Nat) (st : State) (cs : ExecRead.CallerState)
      (env1 : Env) (w1 : Nat → Nat) (ast1 : ArenaState) (m1 : HaleMemory.Bytes),
      env1.reg = env.reg →
      CallerInv L e stepCap copyCap ast.cur inImg outImg m cs env1 ast1 m1 →
      ExecRead.walkCallerWindow e caller expectedWords fuel pc st cs = true →
      ExecProg L e []
        (.window caller.address caller.code.length (HaleNative.Spine.image caller.code) pc st)
        env1 cs.site w1 ast1 m1 post := by
    intro fuel
    induction fuel with
    | zero => intro _ _ _ _ _ _ _ _ _ h; simp [ExecRead.walkCallerWindow] at h
    | succ fuel ih =>
      intro pc st cs env1 w1 ast1 m1 hreg1 hinv1 hw
      dsimp only [ExecRead.walkCallerWindow] at hw
      split at hw
      · cases hw
      · cases hstp : stepEntryWindow e.arm caller.address caller.code.length
            (HaleNative.Spine.image caller.code) e.tables e.quiet pc st with
        | none => try rw [hstp] at hw; simp at hw
        | some stp =>
          try rw [hstp] at hw
          cases stp with
          | fork _ _ _ _ | table _ _ _ => simp at hw
          | go pc' st' =>
            simp only [Bool.and_eq_true] at hw
            exact .winGo hstp (ih pc' st' cs env1 w1 ast1 m1 hreg1 hinv1 hw.2)
          | events es pc' st' =>
            simp only [Bool.and_eq_true] at hw
            cases hes : ExecRead.stepCallerEvents e expectedWords cs es with
            | none => try rw [hes] at hw; simp at hw
            | some cs' =>
              try rw [hes] at hw
              exact .winEvents hstp (events_sound es cs cs' pc' st' env1 w1 ast1 m1
                hreg1 hinv1 hes (fun env2 w2 ast2 m2 hreg2 hinv2 =>
                  ih pc' st' cs' env2 w2 ast2 m2 hreg2 hinv2 hw.2))
          | done tr =>
            simp only [Bool.and_eq_true] at hw
            exact .winDone hstp (tree_sound tr cs env1 w1 ast1 m1 hreg1 hinv1 hw.2)
  have hinv₀ : CallerInv L e stepCap copyCap ast.cur inImg outImg m {} env ast m := {
    curLo := Nat.le_refl _
    curStop := by omega
    memPres := PreservedOutside.refl m ast.cur ast.cur
    scopesRel := by rw [hscopes]; exact .nil
    progSpec := rfl
  }
  exact win_sound 256 0 (entryInitState e) {} env (fun _ => 8) ast m rfl hinv₀ hwalk

/-- End-to-end operational composition of a linked native producer caller
    (`caller` -> `e.worker` -> `e.copier`) with a verified physical `[U8; K]`
    output-buffer `LinkedWriter` on the very same output `spec` and returned
    pointer (`X0` on ARM64, `RAX` on SysV x86-64), starting solely from
    `StoredImage` of the input `x` under explicit layout, budget, and
    nonaliasing premises. -/
def ProducedAndPublished {capacity : Nat} {A : Type}
    (L : ProducerLayout capacity) (e : HaleNative.Spine.Entry)
    (caller : ProducerCaller) (stepCap copyCap : Nat)
    (inImg : HaleNative.Spine.Image) (nativeOut : A → HaleNative.Spine.Image)
    (view : HaleIR.Structural.Output.View A)
    (writer : HaleTrace.Output.LinkedWriter 64 8 capacity view
      (fun y => toOutputImage (nativeOut y)))
    (callerEnv : Env) (ast₀ : ArenaState) (m₀ : HaleMemory.Bytes)
    (off room : W) (spec : A) : Prop :=
  ExecCaller L e caller callerEnv ast₀ m₀
    (fun retWord astProd mProd =>
      ast₀.cur ≤ astProd.cur ∧
      astProd.cur ≤ ast₀.cur + producerBudget stepCap copyCap inImg (nativeOut spec) ∧
      astProd.scopes = [] ∧
      retWord.toNat < 2^64 ∧
      HaleTrace.Output.StoredImage 8 mProd L.callerSpan
        (imageNodes (nativeOut spec)) (toOutputImage (nativeOut spec)) retWord.toNat ∧
      (∃ tf tp,
        HaleTrace.Output.StoredImage 8 mProd L.callerSpan tf
          (toOutputImage (nativeOut (view.terminal spec))) tp) ∧
      PreservedOutside L m₀ mProd ast₀.cur astProd.cur ∧
      ∀ (wCtx : writer.Ctx) (Keep : W → Prop),
        writer.Ready wCtx retWord.toNat L.dst off room →
        (∀ a, HaleTrace.Output.UnionSpan L.callerSpan ⟨L.dst, capacity⟩ a → Keep a) →
        HaleTrace.Output.Published view (fun y => toOutputImage (nativeOut y))
          writer wCtx Keep mProd L.callerSpan (imageNodes (nativeOut spec))
          retWord.toNat L.dst off room spec ∧
        (HaleIR.Structural.Output.Fits 64 ⟨L.dst, capacity⟩ off.toNat room.toNat →
          ∃ after,
            HaleIR.Structural.Output.publish view spec m₀ 64 ⟨L.dst, capacity⟩
              off.toNat room.toNat = some (after, view.span spec, view.terminal spec) ∧
            writer.Exec wCtx Keep
              (HaleTrace.Output.SpanSet ⟨L.dst + off.toNat, view.span spec⟩)
              (HaleTrace.Output.heap mProd)
              (fun wRet last =>
                wRet = BitVec.ofNat 64 (view.span spec) ∧
                view.span spec ≤ room.toNat ∧
                (∀ i (hi : i < (view.words spec).length),
                  (last (BitVec.ofNat 64 (L.dst + off.toNat + i))).toNat =
                    (view.words spec)[i].toNat) ∧
                (HaleIR.Structural.Output.readBack (fun p => last (BitVec.ofNat 64 p))
                  (L.dst + off.toNat) (view.span spec)).foldr view.cons (view.terminal spec) =
                    spec ∧
                (∀ q, (HaleMemory.Span.mk L.dst capacity).contains q →
                  ¬ (HaleMemory.Span.mk (L.dst + off.toNat) (view.span spec)).contains q →
                  last (BitVec.ofNat 64 q) = m₀ q) ∧
                (∀ a, Keep a →
                  ¬ L.callerSpan.contains a.toNat →
                  (∀ d, ¬ (L.scratchSpan d).contains a.toNat) →
                  ¬ (HaleMemory.Span.mk (L.dst + off.toNat) (view.span spec)).contains a.toNat →
                  last a = m₀ a.toNat) ∧
                ∃ tf tp,
                  HaleTrace.Output.StoredImage 8 (fun p => last (BitVec.ofNat 64 p))
                    L.callerSpan tf (toOutputImage (nativeOut (view.terminal spec))) tp)) ∧
        (capacity < off.toNat + room.toNat →
          HaleIR.Structural.Output.publish view spec m₀ 64 ⟨L.dst, capacity⟩
            off.toNat room.toNat = none ∧
          writer.Exec wCtx Keep (fun _ => False) (HaleTrace.Output.heap mProd)
            (fun wRet last =>
              wRet = BitVec.ofInt 64 (-1) ∧
              (∀ q, (HaleMemory.Span.mk L.dst capacity).contains q →
                last (BitVec.ofNat 64 q) = m₀ q) ∧
              (∀ a, Keep a →
                ¬ L.callerSpan.contains a.toNat →
                (∀ d, ¬ (L.scratchSpan d).contains a.toNat) →
                last a = m₀ a.toNat))))

private theorem publish_congr_on_dst {A : Type}
    (view : HaleIR.Structural.Output.View A) (spec : A)
    {m₀ m₁ : HaleMemory.Bytes} {dst capacity off room : Nat}
    (_hsame : ∀ q, (HaleMemory.Span.mk dst capacity).contains q → m₁ q = m₀ q)
    (hfit : HaleIR.Structural.Output.Fits 64 ⟨dst, capacity⟩ off room)
    {after₁ : HaleMemory.Bytes}
    (hpub₁ : HaleIR.Structural.Output.publish view spec m₁ 64 ⟨dst, capacity⟩ off room =
      some (after₁, view.span spec, view.terminal spec)) :
    ∃ after₀,
      HaleIR.Structural.Output.publish view spec m₀ 64 ⟨dst, capacity⟩ off room =
        some (after₀, view.span spec, view.terminal spec) := by
  unfold HaleIR.Structural.Output.publish at hpub₁ ⊢
  split at hpub₁
  · rename_i hok
    injection hpub₁ with hp1
    rcases Prod.mk.inj hp1 with ⟨_, hp2⟩
    rcases Prod.mk.inj hp2 with ⟨hs1, ht1⟩
    rw [ite_eq_left ⟨hfit, hok.2⟩]
    exact ⟨_, congrArg some (Prod.ext rfl (Prod.ext hs1 ht1))⟩
  · cases hpub₁

theorem produce_and_publish {capacity : Nat} {A : Type}
    {L : ProducerLayout capacity} (hL : L.Valid)
    {e : HaleNative.Spine.Entry} {allPhases : List W} {arity stepCap copyCap : Nat}
    {caller : ProducerCaller} {expectedWords : List CallerWord}
    {scalarParams initWords : List W}
    (hcopy : checkCopy e copyCap = true)
    (hworker : checkWorkerPhases e allPhases allPhases arity stepCap = true)
    (hcaller : checkCaller e caller expectedWords = true)
    (heval : expectedWords.mapM (CallerWord.eval scalarParams) = some initWords)
    {inImg : HaleNative.Spine.Image} {nativeOut : A → HaleNative.Spine.Image}
    {view : HaleIR.Structural.Output.View A}
    (writer : HaleTrace.Output.LinkedWriter 64 8 capacity view
      (fun y => toOutputImage (nativeOut y)))
    (hw_lim : writer.limit = 2^64)
    {Req : Type → Type} {body : HaleIR.Structural.Bodies Req} {req : Req A}
    {spec y : A} {off room : W}
    (hproc : HaleNative.Spine.Processes e initWords inImg (nativeOut spec))
    (hlen : initWords.length = arity + 1)
    (hph : ∃ ph ∈ allPhases, initWords[e.forwarded]? = some ph)
    (hparamLen : 2 + scalarParams.length ≤ e.params.length)
    (hready : HaleIR.Structural.Output.Ready body req view spec room.toNat)
    (hcall : HaleIR.Structural.Runs body (.call req) y)
    (hsame : y = spec)
    (inFuel inPtr : Nat) (callerEnv : Env) (ast₀ : ArenaState) (m₀ : HaleMemory.Bytes)
    (hscopes : ast₀.scopes = [])
    (hcur : L.callerSpan.start ≤ ast₀.cur)
    (hfit : ast₀.cur + producerBudget stepCap copyCap inImg (nativeOut spec) ≤ L.callerSpan.stop)
    (hstored : HaleTrace.Output.StoredImage 8 m₀ L.inSpan inFuel (toOutputImage inImg) inPtr)
    (hplaced : HaleTrace.Output.PlacedArgs (e.params.take (2 + scalarParams.length))
      ([L.callerHandle, BitVec.ofNat 64 inPtr] ++ scalarParams) callerEnv.reg) :
    ProducedAndPublished L e caller stepCap copyCap inImg nativeOut view writer
      callerEnv ast₀ m₀ off room spec := by
  have hexec := exec_caller_sound hL hcopy hworker hcaller heval hproc hlen hph hparamLen
    inFuel inPtr callerEnv ast₀ m₀ hscopes hcur hfit hstored hplaced
  refine hexec.mono ?_
  intro retWord astProd mProd ⟨hlo, hhi, hsc_nil, hst_out, hpres⟩
  have hdst_same : ∀ q, (HaleMemory.Span.mk L.dst capacity).contains q → mProd q = m₀ q := by
    apply hpres.eq_on_disjoint
    · have hd := hL.callerDisjDst.symm
      simp only [HaleMemory.Span.disjoint, HaleMemory.Span.stop] at hd hfit ⊢; omega
    · exact fun d => (hL.scratchDisjDst d).symm
  have houtside_same : ∀ q, ¬ L.callerSpan.contains q →
      (∀ d, ¬ (L.scratchSpan d).contains q) → mProd q = m₀ q := by
    intro q hnc hns
    refine hpres q ?_ hns
    intro hc
    apply hnc
    simp only [HaleMemory.Span.contains, HaleMemory.Span.stop] at hc hfit ⊢
    omega
  refine ⟨hlo, hhi, hsc_nil, retWord.isLt, hst_out, hst_out.terminal writer.stream, hpres, ?_⟩
  intro wCtx Keep hwReady hkeep
  have hpub := writer.publish (by decide) hready hcall hsame wCtx Keep mProd
    L.callerSpan (imageNodes (nativeOut spec)) retWord.toNat L.dst
    hwReady (hw_lim ▸ hL.callerStop) (hw_lim ▸ hL.dstStop) hL.callerDisjDst hst_out hkeep
  refine ⟨hpub, ?_, ?_⟩
  · intro hfits
    obtain ⟨afterProd, hpubProd, _, hexecW⟩ := hpub.valid hfits
    obtain ⟨after₀, hpub₀⟩ := publish_congr_on_dst view spec hdst_same hfits hpubProd
    refine ⟨after₀, hpub₀, writer.mono ?_ hexecW⟩
    intro wRet last ⟨hret, hspan_le, _, hbytes, hrec, hframe_out, _, hterm⟩
    refine ⟨hret, hspan_le, hbytes, hrec, ?_, ?_, hterm⟩
    · intro q hq_dst hq_not_w
      have hq_lt : q < 2^64 := by
        have := hL.dstStop
        simp only [HaleMemory.Span.contains, HaleMemory.Span.stop] at hq_dst; omega
      have hU : HaleTrace.Output.UnionSpan L.callerSpan ⟨L.dst, capacity⟩ (BitVec.ofNat 64 q) := by
        right; rwa [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hq_lt]
      have h1 := hframe_out (BitVec.ofNat 64 q) (hkeep _ hU)
        (by simpa [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hq_lt] using hq_not_w)
      rw [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hq_lt] at h1
      exact h1.trans (hdst_same q hq_dst)
    · intro a ha hnc hns hnw
      exact (hframe_out a ha hnw).trans (houtside_same a.toNat hnc hns)
  · intro hbad
    obtain ⟨_, hrefW⟩ := hpub.refused hbad
    have hnone₀ :
        HaleIR.Structural.Output.publish view spec m₀ 64 ⟨L.dst, capacity⟩
          off.toNat room.toNat = none := by
      unfold HaleIR.Structural.Output.publish
      split
      · rename_i hok; have := hok.1.2.2.2; simp only at this; omega
      · rfl
    refine ⟨hnone₀, writer.mono ?_ hrefW⟩
    intro wRet last ⟨hret, hkeep_same⟩
    refine ⟨hret, ?_, ?_⟩
    · intro q hq_dst
      have hq_lt : q < 2^64 := by
        have := hL.dstStop
        simp only [HaleMemory.Span.contains, HaleMemory.Span.stop] at hq_dst; omega
      have hU : HaleTrace.Output.UnionSpan L.callerSpan ⟨L.dst, capacity⟩ (BitVec.ofNat 64 q) := by
        right; rwa [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hq_lt]
      have h1 := hkeep_same (BitVec.ofNat 64 q) (hkeep _ hU)
      rw [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hq_lt] at h1
      exact h1.trans (hdst_same q hq_dst)
    · intro a ha hnc hns
      exact (hkeep_same a ha).trans (houtside_same a.toNat hnc hns)

/-- Worker-to-writer composition when the outer member wrapper was inlined away
    by the compiler so no separate caller symbol exists in the binary, keeping
    the unlinked member-entry gap explicit (`"open": ["member_caller_entry"]`). -/
def WorkerProducedAndPublished {capacity : Nat} {A : Type}
    (L : ProducerLayout capacity) (e : HaleNative.Spine.Entry)
    (stepCap copyCap : Nat)
    (inImg : HaleNative.Spine.Image) (nativeOut : A → HaleNative.Spine.Image)
    (view : HaleIR.Structural.Output.View A)
    (writer : HaleTrace.Output.LinkedWriter 64 8 capacity view
      (fun y => toOutputImage (nativeOut y)))
    (workerEnv : Env) (ast₀ : ArenaState) (m₀ : HaleMemory.Bytes)
    (off room : W) (spec : A) : Prop :=
  ExecWorker L e ast₀.scopes workerEnv ast₀ m₀
    (fun retWord astProd mProd =>
      ast₀.cur ≤ astProd.cur ∧
      astProd.cur ≤ ast₀.cur + workerBudget stepCap copyCap inImg (nativeOut spec) ∧
      astProd.scopes = ast₀.scopes ∧
      retWord.toNat < 2^64 ∧
      HaleTrace.Output.StoredImage 8 mProd L.callerSpan
        (imageNodes (nativeOut spec)) (toOutputImage (nativeOut spec)) retWord.toNat ∧
      (∃ tf tp,
        HaleTrace.Output.StoredImage 8 mProd L.callerSpan tf
          (toOutputImage (nativeOut (view.terminal spec))) tp) ∧
      PreservedOutside L m₀ mProd ast₀.cur astProd.cur ∧
      ∀ (wCtx : writer.Ctx) (Keep : W → Prop),
        writer.Ready wCtx retWord.toNat L.dst off room →
        (∀ a, HaleTrace.Output.UnionSpan L.callerSpan ⟨L.dst, capacity⟩ a → Keep a) →
        HaleTrace.Output.Published view (fun y => toOutputImage (nativeOut y))
          writer wCtx Keep mProd L.callerSpan (imageNodes (nativeOut spec))
          retWord.toNat L.dst off room spec)

theorem produce_worker_and_publish {capacity : Nat} {A : Type}
    {L : ProducerLayout capacity} (hL : L.Valid)
    {e : HaleNative.Spine.Entry} {allPhases : List W} {arity stepCap copyCap : Nat}
    {initWords : List W}
    (hcopy : checkCopy e copyCap = true)
    (hworker : checkWorkerPhases e allPhases allPhases arity stepCap = true)
    {inImg : HaleNative.Spine.Image} {nativeOut : A → HaleNative.Spine.Image}
    {view : HaleIR.Structural.Output.View A}
    (writer : HaleTrace.Output.LinkedWriter 64 8 capacity view
      (fun y => toOutputImage (nativeOut y)))
    (hw_lim : writer.limit = 2^64)
    {Req : Type → Type} {body : HaleIR.Structural.Bodies Req} {req : Req A}
    {spec y : A} {off room : W}
    (hproc : HaleNative.Spine.Processes e initWords inImg (nativeOut spec))
    (hlen : initWords.length = arity + 1)
    (hph : ∃ ph ∈ allPhases, initWords[e.forwarded]? = some ph)
    (hready : HaleIR.Structural.Output.Ready body req view spec room.toNat)
    (hcall : HaleIR.Structural.Runs body (.call req) y)
    (hsame : y = spec)
    (inFuel inPtr : Nat) (workerEnv : Env) (ast₀ : ArenaState) (m₀ : HaleMemory.Bytes)
    (hcur : L.callerSpan.start ≤ ast₀.cur)
    (hfit : ast₀.cur + workerBudget stepCap copyCap inImg (nativeOut spec) ≤ L.callerSpan.stop)
    (hstored : HaleTrace.Output.StoredImage 8 m₀ L.inSpan inFuel (toOutputImage inImg) inPtr)
    (hplaced : HaleTrace.Output.PlacedArgs (e.params.take (2 + initWords.length))
      ([L.callerHandle, BitVec.ofNat 64 inPtr] ++ initWords) workerEnv.reg) :
    WorkerProducedAndPublished L e stepCap copyCap inImg nativeOut view writer
      workerEnv ast₀ m₀ off room spec := by
  have hexec := exec_processes_sound hL hcopy hworker hproc hlen hph
    inFuel inPtr workerEnv ast₀ m₀ hcur hfit hstored hplaced
  refine hexec.mono ?_
  intro retWord astProd mProd ⟨hlo, hhi, hsc_nil, hst_raw, hpres⟩
  have hcal_ins : (HaleMemory.Span.mk ast₀.cur (astProd.cur - ast₀.cur)).inside L.callerSpan := by
    simp only [HaleMemory.Span.inside, HaleMemory.Span.stop] at hfit ⊢; omega
  have hst_out := storedImage_widen hcal_ins hst_raw
  refine ⟨hlo, hhi, hsc_nil, retWord.isLt, hst_out, hst_out.terminal writer.stream, hpres, ?_⟩
  intro wCtx Keep hwReady hkeep
  exact writer.publish (by decide) hready hcall hsame wCtx Keep mProd
    L.callerSpan (imageNodes (nativeOut spec)) retWord.toNat L.dst
    hwReady (hw_lim ▸ hL.callerStop) (hw_lim ▸ hL.dstStop) hL.callerDisjDst hst_out hkeep

end HaleNative.Output
