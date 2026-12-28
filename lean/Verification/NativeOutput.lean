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
open HaleTrace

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
  let w ← le32 code pc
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
    let target ← inside code ((pc + 6 : Nat) + signed (← le32 code (pc + 2)) 32)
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
  step base [] quiet code pc s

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

end HaleNative.Output
