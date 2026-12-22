/- The runtime's caller-arena setter, followed one instruction at a
   time. A native target decodes each instruction of the linked function
   by its encoding fields and evaluates it on the values the registers
   held at entry. The setter is accepted when its only effect is one
   full-width store of its first argument to the resolved thread slot
   and it returns with the stack pointer and the callee-saved registers
   as it found them. An instruction outside the fragment rejects the
   function. The platform's TLS layout and resolver are premises. -/
namespace HaleWord

private def le32 (bytes : List Nat) : Option Nat :=
  match bytes with
  | a::b::c::d::_ => some (a + 256*b + 65536*c + 16777216*d)
  | _ => none

private def displaced (pc offset bits : Nat) (scale : Nat := 1) : Int :=
  (pc : Int) + (scale : Int) *
    (if offset < 2^(bits-1) then (offset : Int) else (offset : Int) - 2^bits)

namespace Setter

/-- Registers and one thread's slots, as machine words. -/
structure State (bits : Nat) where
  regs : Nat → BitVec bits
  slots : Nat → BitVec bits

/-- What a System V setter may execute. A register carries its ModR/M
    number with the REX extension. -/
inductive Sys
  | move (dst src : Nat)
  | keep (slot src : Nat)
  deriving Repr, DecidableEq

namespace Sys

/-- `MOV` between 64-bit registers, `MOV` of a 64-bit register to
    `fs:disp32`, and the `RET` that ends the function. -/
def decode : Nat → List Nat → Option (List Sys)
  | 0, _ => none
  | fuel+1, bs =>
    match bs with
    | b0 :: b1 :: b2 :: b3 :: rest =>
      if b0 == 0xc3 then some []
      else if b0 == 0x64 then
        -- REX.W with no index or base extension, an absolute SIB operand.
        if (b1 == 0x48 || b1 == 0x4c) && b2 == 0x89 && b3 / 64 == 0 && b3 % 8 == 4
            && rest.head? == some 0x25 then do
          let slot ← le32 (rest.drop 1)
          let tail ← decode fuel (rest.drop 5)
          return .keep slot (b3 / 8 % 8 + b1 / 4 % 2 * 8) :: tail
        else none
      else if b0 ≥ 0x48 && b0 ≤ 0x4f && b0 / 2 % 2 == 0 && (b1 == 0x89 || b1 == 0x8b)
          && b2 / 64 == 3 then do
        let reg := b2 / 8 % 8 + b0 / 4 % 2 * 8
        let rm := b2 % 8 + b0 % 2 * 8
        let tail ← decode fuel (b3 :: rest)
        return (if b1 == 0x89 then .move rm reg else .move reg rm) :: tail
      else none
    | b0 :: _ => if b0 == 0xc3 then some [] else none
    | [] => none

def step {bits : Nat} (s : State bits) : Sys → State bits
  | .move d r => {s with regs := fun x => if x = d then s.regs r else s.regs x}
  | .keep p r => {s with slots := fun a => if a = p then s.regs r else s.slots a}

def run {bits : Nat} (is : List Sys) (s : State bits) : State bits := is.foldl step s

/-- The entry register whose value each register holds afterwards. -/
def origin : List Sys → (Nat → Nat) → Nat → Nat
  | [], o => o
  | .move d r :: is, o => origin is fun x => if x = d then o r else o x
  | .keep _ _ :: is, o => origin is o

/-- Each store in order: the slot and the entry register stored. -/
def writes : List Sys → (Nat → Nat) → List (Nat × Nat)
  | [], _ => []
  | .move d r :: is, o => writes is fun x => if x = d then o r else o x
  | .keep p r :: is, o => (p, o r) :: writes is o

def replay {bits : Nat} (entry : State bits) (m : Nat → BitVec bits) (w : Nat × Nat) :
    Nat → BitVec bits :=
  fun a => if a = w.1 then entry.regs w.2 else m a

/-- Executing the instructions on any state agrees with the summary. -/
theorem run_spec {bits : Nat} (entry : State bits) (is : List Sys) :
    ∀ (o : Nat → Nat) (cur : State bits), (∀ x, cur.regs x = entry.regs (o x)) →
      (∀ x, (run is cur).regs x = entry.regs (origin is o x)) ∧
      (run is cur).slots = (writes is o).foldl (replay entry) cur.slots := by
  induction is with
  | nil => intro o cur h; exact ⟨h, rfl⟩
  | cons i is ih =>
    intro o cur h
    cases i with
    | move d r =>
      exact ih (fun x => if x = d then o r else o x) (step cur (.move d r)) (by
        intro x
        show (if x = d then cur.regs r else cur.regs x) = _
        split <;> simp [h])
    | keep p r =>
      have e : (step cur (.keep p r)).slots = replay entry cur.slots (p, o r) := by
        funext a; simp [step, replay, h r]
      have t := ih o (step cur (.keep p r)) (fun x => h x)
      refine ⟨t.1, ?_⟩
      show (run is (step cur (.keep p r))).slots = _
      rw [t.2, e]; rfl

/-- RBX, RSP, RBP and R12 to R15 belong to the caller. -/
def kept : List Nat := [3,4,5,12,13,14,15]

def accepts (tls : Nat) (is : List Sys) : Bool :=
  writes is id == [(tls,7)] && kept.all fun r => origin is id r == r

end Sys

/-- A register's value on ARM64 in terms of the state at entry. -/
inductive Val
  | entry (r : Nat)
  | stack (off : Int)
  | image (a : Int)
  | word (a : Int)
  | slot (d : Int)
  | lost
  deriving Repr, DecidableEq

structure Arm where
  regs : List (Nat × Val) := []
  sp : Int := 0
  frame : List (Int × Val) := []
  writes : List (Int × Val) := []

namespace Arm

def get (s : Arm) (r : Nat) : Val := (s.regs.lookup r).getD (.entry r)
def put (s : Arm) (r : Nat) (v : Val) : Arm := {s with regs := (r,v) :: s.regs}

private def pair (w : Nat) : Int × Nat × Nat × Nat :=
  (displaced 0 ((w >>> 15) % 128) 7 8, (w >>> 10) % 32, (w >>> 5) % 32, w % 32)

/-- Words below a raised stack pointer are no longer the function's. -/
def raise (s : Arm) (sp : Int) : Arm :=
  {s with sp, frame := s.frame.filter fun e => e.1 ≥ sp}

/-- One instruction at `pc`. Register 31 is the stack pointer only
    where the encoding says so. `tls` is the one descriptor whose
    resolver may be called. -/
def step (pc w : Nat) (tls : Int) (s : Arm) : Option Arm := do
  let rn := (w >>> 5) % 32
  let rd := w % 32
  -- STP Xt1,Xt2,[SP,#imm]!
  if w &&& 0xffc00000 == 0xa9800000 then
    let (imm,rt2,base,rt) := pair w
    let sp := s.sp + imm
    guard (base == 31 && rt != 31 && rt2 != 31 && imm < 0)
    -- Both eight-byte stores must lie strictly below the caller's SP.
    guard (sp ≥ -4096 && sp + 16 ≤ 0 && sp % 16 == 0)
    return {s with sp, frame := (sp, s.get rt) :: (sp+8, s.get rt2) :: s.frame}
  -- LDP Xt1,Xt2,[SP],#imm
  if w &&& 0xffc00000 == 0xa8c00000 then
    let (imm,rt2,base,rt) := pair w
    guard (base == 31 && rt != 31 && rt2 != 31 && rt != rt2 && imm > 0 && s.sp + imm ≤ 0)
    guard (s.sp + 16 ≤ 0 && (s.sp + imm) % 16 == 0)
    let a ← s.frame.lookup s.sp
    let b ← s.frame.lookup (s.sp+8)
    return ((s.put rt a).put rt2 b).raise (s.sp + imm)
  -- ADD Xd|SP,Xn|SP,#imm12
  if w &&& 0xffc00000 == 0x91000000 then
    let imm : Int := ((w >>> 10) % 4096 : Nat)
    let v ← match (if rn == 31 then Val.stack s.sp else s.get rn) with
      | .stack o => some (Val.stack (o + imm))
      | .image a => some (Val.image (a + imm))
      | _ => none
    if rd == 31 then
      match v with
      | .stack o => guard (o ≤ 0 && o ≥ -4096 && o % 16 == 0); return s.raise o
      | _ => none
    return s.put rd v
  -- MOV Xd,Xm
  if w &&& 0xffe0ffe0 == 0xaa0003e0 then
    let rm := (w >>> 16) % 32
    guard (rm != 31 && rd != 31)
    return s.put rd (s.get rm)
  -- ADRP Xd,page
  if w &&& 0x9f000000 == 0x90000000 then
    guard (rd != 31)
    let off := ((w >>> 5) % 524288) * 4 + (w >>> 29) % 4
    return s.put rd (.image (displaced (pc / 4096 * 4096) off 21 4096))
  -- LDR Xt,[Xn,#imm]
  if w &&& 0xffc00000 == 0xf9400000 then
    guard (rn != 31 && rd != 31)
    match s.get rn with
    | .image a => return s.put rd (.word (a + 8 * ((w >>> 10) % 4096 : Nat)))
    | _ => none
  -- BLR Xn, only through the first word of the expected descriptor
  -- with that descriptor in X0. The platform resolver returns the
  -- thread's variable in X0. It keeps every register but X0, X16, X17
  -- and X30, and the stack at and above SP.
  if w &&& 0xfffffc1f == 0xd63f0000 then
    guard (rn != 31 && s.sp % 16 == 0)
    match s.get rn, s.get 0 with
    | .word f, .image d =>
      guard (f == d && d == tls)
      let s := s.raise s.sp
      return (((s.put 0 (.slot d)).put 16 .lost).put 17 .lost).put 30 .lost
    | _, _ => none
  -- STR Xt,[Xn]
  if w &&& 0xffc00000 == 0xf9000000 then
    guard (rn != 31 && rd != 31 && (w >>> 10) % 4096 == 0)
    match s.get rn with
    | .slot d => return {s with writes := (d, s.get rd) :: s.writes}
    | _ => none
  none

/-- X18 to X29 and the stack pointer belong to the caller or the
    platform, and `RET` goes through the entry X30. -/
def finish (s : Arm) : Option (List (Int × Val)) := do
  guard (s.sp == 0 && (List.range 13).all fun i => s.get (18+i) == .entry (18+i))
  return s.writes.reverse

def run (pc : Nat) (tls : Int) (bs : List Nat) : Nat → Arm → Option (List (Int × Val))
  | 0, _ => none
  | fuel+1, s => do
    let w ← le32 bs
    if w == 0xd65f03c0 then finish s
    else run (pc+4) tls (bs.drop 4) fuel (← step pc w tls s)

end Arm
end Setter

/-- The setter stores RDI at `fs:tls` and nothing else. -/
def setSlotSysV (tls : Nat) (bs : List Nat) : Option Nat :=
  match Setter.Sys.decode 8 bs with
  | some is => if Setter.Sys.accepts tls is then some tls else none
  | none => none

/-- On every state, the decoded instructions change the one slot to
    the first argument and leave the caller's registers alone. -/
theorem setSlotSysV_runs {tls : Nat} {bs : List Nat}
    (h : (setSlotSysV tls bs).isSome = true) :
    ∃ is, Setter.Sys.decode 8 bs = some is ∧ setSlotSysV tls bs = some tls ∧
      ∀ s : Setter.State 64,
        (Setter.Sys.run is s).slots = (fun a => if a = tls then s.regs 7 else s.slots a) ∧
        ∀ r ∈ Setter.Sys.kept, (Setter.Sys.run is s).regs r = s.regs r := by
  unfold setSlotSysV at h ⊢
  cases hd : Setter.Sys.decode 8 bs with
  | none => simp [hd] at h
  | some is =>
    simp only [hd] at h ⊢
    by_cases ha : Setter.Sys.accepts tls is = true
    · refine ⟨is, rfl, by simp [ha], fun s => ?_⟩
      simp only [Setter.Sys.accepts, Bool.and_eq_true, beq_iff_eq, List.all_eq_true] at ha
      have t := Setter.Sys.run_spec s is id s (fun _ => rfl)
      refine ⟨?_, fun r hr => ?_⟩
      · rw [t.2, ha.1]; rfl
      · rw [t.1 r, ha.2 r hr]
    · simp [ha] at h

/-- The setter stores X0 in the thread's variable for the descriptor
    at `tls`, found through the platform resolver, and nothing else. -/
def setSlotARM (pc tls : Nat) (bs : List Nat) : Option Nat := do
  let ws ← Setter.Arm.run pc tls bs 16 {}
  guard (ws == [((tls : Int), Setter.Val.entry 0)])
  return tls

end HaleWord
