/- Interpreters for the System V x86-64 and AArch64 instructions of a
   keyed handler's wrapper. Each follows the linked bytes one instruction
   at a time from the entry and builds a tree of what the wrapper does
   that another party can see: loads, stores, calls and the tests it
   branches on. Registers hold terms over the entry registers, the
   values loaded and the results of calls. The frame is private until
   its address is passed to a call. An instruction outside the set ends
   the path in a `stuck` leaf, which no check accepts. The evaluation is
   symbolic: there is no theorem over every machine state here. -/
namespace HaleTrace

inductive Term where
  | arg (r : Nat)
  | lit (n : Nat)
  | frame (off : Int)
  | image (a : Int)
  | plus (base : Term) (d : Int)
  | read (site : Nat)
  | result (site : Nat)
  | lost
  deriving DecidableEq, Repr

inductive Event where
  | load (addr : Term) (bytes : Nat)
  | store (addr : Term) (bytes : Nat) (value : Term)
  | call (target : Int) (args : List Term) (passed : List (Int × Nat × Term))
  deriving DecidableEq, Repr

/-- `a` and `b` compared for equality as `bytes`-wide values. -/
structure Test where
  bytes : Nat
  a : Term
  b : Term
  deriving DecidableEq, Repr

inductive Tree where
  | step (e : Event) (rest : Tree)
  | branch (c : Test) (equal other : Tree)
  | ret
  | halt
  | stuck (pc : Nat)
  deriving Repr

structure State where
  regs : List (Nat × Term) := []
  sp : Int := 0
  -- Registers this function pushed, by offset from the entry RSP.
  saved : List (Int × Term) := []
  -- Its other stack words. A call that receives a frame address may
  -- rewrite these, never the pushed registers or the return address.
  frame : List (Int × Nat × Term) := []
  flags : Option Test := none
  site : Nat := 0
  -- How many bytes each load read, by its event number.
  widths : List (Nat × Nat) := []

def State.get (s : State) (r : Nat) : Term := (s.regs.lookup r).getD (.arg r)
def State.put (s : State) (r : Nat) (t : Term) : State := {s with regs := (r,t) :: s.regs}

def Term.offset (t : Term) (d : Int) : Term :=
  match t with
  | .frame o => .frame (o+d)
  | .image a => .image (a+d)
  | .plus b e => if e+d == 0 then b else .plus b (e+d)
  | t => if d == 0 then t else .plus t d

def signed (n bits : Nat) : Int :=
  if n < 2^(bits-1) then (n : Int) else (n : Int) - (2^bits : Nat)

def le32 (code : List Nat) (p : Nat) : Option Nat := do
  return (← code[p]?) + 256 * (← code[p+1]?) + 65536 * (← code[p+2]?) + 16777216 * (← code[p+3]?)

/-- A branch target has to lie in the function's window. -/
def inside (code : List Nat) (t : Int) : Option Nat :=
  if 0 ≤ t && t < code.length then some t.toNat else none

inductive Operand where
  | reg (r : Nat)
  | mem (address : Term)

/-- ModRM at `p`, with `tail` immediate bytes after the operand. Gives
    the register field, the operand and the position after it. Forms:
    register, [base], [base+disp8], [base+disp32], [RSP+disp] and
    [RIP+disp32]. An index register is refused. -/
def modrm (base : Nat) (code : List Nat) (p rex tail : Nat) (s : State) :
    Option (Nat × Operand × Nat) := do
  let m ← code[p]?
  let mode := m / 64
  let reg := m / 8 % 8 + 8 * (rex / 4 % 2)
  let rm := m % 8
  if mode == 3 then return (reg, .reg (rm + 8 * (rex % 2)), p+1)
  if rm == 4 then
    -- Only the stack pointer with no index.
    guard (code[p+1]? == some 0x24 && rex % 2 == 0 && rex / 2 % 2 == 0)
    if mode == 0 then return (reg, .mem (.frame s.sp), p+2)
    if mode == 1 then return (reg, .mem (.frame (s.sp + signed (← code[p+2]?) 8)), p+3)
    return (reg, .mem (.frame (s.sp + signed (← le32 code (p+2)) 32)), p+6)
  if mode == 0 && rm == 5 then
    let d := signed (← le32 code (p+1)) 32
    return (reg, .mem (.image ((base + p + 5 + tail : Nat) + d)), p+5)
  let b := s.get (rm + 8 * (rex % 2))
  if mode == 0 then return (reg, .mem b, p+1)
  if mode == 1 then return (reg, .mem (b.offset (signed (← code[p+1]?) 8)), p+2)
  return (reg, .mem (b.offset (signed (← le32 code (p+1)) 32)), p+5)

inductive Next where
  | go (pc : Nat) (s : State)
  | emit (e : Event) (pc : Nat) (s : State)
  | fork (c : Test) (equal other : Nat) (s : State)
  | done (t : Tree)

/-- RBX, RBP and R12 to R15 survive a call and must survive this one. -/
def preserved : List Nat := [3,5,12,13,14,15]

/-- A load. The frame answers from what this function stored there. -/
def State.load (s : State) (a : Term) (bytes r : Nat) (pc : Nat) : Option Next :=
  match a with
  | .frame o => do
    let (n,v) ← s.frame.lookup o
    guard (n == bytes)
    return .go pc (s.put r v)
  | a => some (.emit (.load a bytes) pc
      ({s with site := s.site+1, widths := (s.site,bytes) :: s.widths}.put r (.read s.site)))

/-- A comparison with a literal. A value zero-extended from a narrower
    load is compared at that load's width. -/
def State.compare (s : State) (bytes : Nat) (a : Term) (imm : Nat) : Test :=
  match a with
  | .read site =>
    match s.widths.lookup site with
    | some n => if n < bytes && imm < 2^(8*n) then ⟨n, a, .lit imm⟩ else ⟨bytes, a, .lit imm⟩
    | none => ⟨bytes, a, .lit imm⟩
  | a => ⟨bytes, a, .lit imm⟩

/-- A compare of memory with an immediate. -/
def State.probe (s : State) (a : Term) (bytes imm : Nat) (pc : Nat) : Option Next :=
  match a with
  | .frame _ => none
  | a => some (.emit (.load a bytes) pc
      {s with site := s.site+1, flags := some ⟨bytes, .read s.site, .lit imm⟩})

/-- What a store of `bytes` bytes keeps of a value. A literal is
    truncated to those bytes. Any other value narrower than a word is
    not followed, so a later load of it is unknown. -/
def Term.narrow (v : Term) (bytes : Nat) : Term :=
  match v with
  | .lit n => .lit (n % 2^(8*bytes))
  | v => if bytes ≥ 8 then v else .lost

/-- A store. Memory keeps `bytes` bytes of the value and no more, and
    a load of the same width zero-extends them. -/
def State.store (s : State) (a : Term) (bytes : Nat) (v : Term) (pc : Nat) : Option Next :=
  let v := v.narrow bytes
  match a with
  | .frame o => do
    guard (o ≥ s.sp && o + bytes ≤ 0)
    guard (s.saved.all fun e => o + bytes ≤ e.1 || e.1 + 8 ≤ o)
    guard (s.frame.all fun e => e.1 == o || o + bytes ≤ e.1 || e.1 + e.2.1 ≤ o)
    return .go pc {s with frame := (o,bytes,v) :: s.frame.filter fun e => e.1 != o}
  | a => some (.emit (.store a bytes v) pc {s with site := s.site+1})

def State.raise (s : State) (sp : Int) : State :=
  {s with
    sp := sp
    frame := s.frame.filter (fun e => e.1 ≥ sp)
    saved := s.saved.filter (fun e => e.1 ≥ sp)}

def step (base : Nat) (noreturn : List Int) (code : List Nat) (pc : Nat) (s : State) :
    Option Next := do
  let b0 ← code[pc]?
  if b0 == 0xc3 then
    return .done (if s.sp == 0 && preserved.all (fun r => s.get r == .arg r) then .ret
      else .stuck pc)
  if b0 == 0x90 then return .go (pc+1) s
  if b0 == 0xe8 then
    let target : Int := ((base + pc + 5 : Nat) : Int) + signed (← le32 code (pc+1)) 32
    -- RSP is 16-byte aligned at a call. The entry RSP is 8 past that.
    guard ((s.sp - 8) % 16 == 0)
    -- Six arguments in registers and the seventh in the word at RSP.
    let seventh := match s.frame.lookup s.sp with
      | some (8, v) => v
      | _ => Term.lost
    let args := [7,6,2,1,8,9].map s.get ++ [seventh]
    let escapes := args.any fun | .frame _ => true | _ => false
    let s := s.raise s.sp
    let live := s.frame
    let e := Event.call target args (if escapes then live else [])
    if noreturn.contains target then return .done (.step e .halt)
    let regs := (0, Term.result s.site) ::
      (preserved.map fun r => (r, s.get r)) ++
      ([1,2,6,7,8,9,10,11].map fun r => (r, Term.lost))
    return .emit e (pc+5)
      {s with regs, frame := [], flags := none, site := s.site+1}
  if b0 == 0xeb then
    return .go (← inside code ((pc + 2 : Nat) + signed (← code[pc+1]?) 8)) s
  if b0 == 0x74 || b0 == 0x75 then
    let c ← s.flags
    let target ← inside code ((pc + 2 : Nat) + signed (← code[pc+1]?) 8)
    return if b0 == 0x74 then .fork c target (pc+2) s else .fork c (pc+2) target s
  let rex := if 0x40 ≤ b0 && b0 < 0x50 then b0 else 0
  let p := if rex == 0 then pc else pc+1
  let op ← code[p]?
  let wide := rex ≥ 0x48
  if 0x50 ≤ op && op < 0x58 then
    let r := op-0x50 + 8*(rex%2)
    guard (r != 4)
    let sp := s.sp - 8
    return .go (p+1) {s with sp, saved := (sp,s.get r) :: s.saved}
  if 0x58 ≤ op && op < 0x60 then
    let r := op-0x58 + 8*(rex%2)
    guard (r != 4)
    let v ← s.saved.lookup s.sp
    return .go (p+1) ((s.put r v).raise (s.sp+8))
  if 0xb8 ≤ op && op < 0xc0 then
    -- MOV r32,imm32 zero-extends and keeps the flags.
    guard (!wide)
    let r := op-0xb8 + 8*(rex%2)
    guard (r != 4)
    return .go (p+5) (s.put r (.lit (← le32 code (p+1))))
  if op == 0x31 then
    -- XOR r32,r32 on one register clears all of it.
    let (reg,operand,next) ← modrm base code (p+1) rex 0 s
    let .reg r := operand | none
    guard (!wide && r == reg && r != 4)
    return .go next {s.put r (.lit 0) with flags := none}
  if op == 0x85 then
    -- TEST x,x compares x with zero.
    let (reg,operand,next) ← modrm base code (p+1) rex 0 s
    let .reg r := operand | none
    guard (r == reg)
    return .go next {s with flags := some ⟨if wide then 8 else 4, s.get r, .lit 0⟩}
  if op == 0x80 || op == 0xc6 then
    let (reg,operand,next) ← modrm base code (p+1) rex 1 s
    let .mem a := operand | none
    let imm ← code[next]?
    if op == 0x80 then
      guard (reg % 8 == 7)
      return ← s.probe a 1 imm (next+1)
    guard (reg % 8 == 0)
    return ← s.store a 1 (.lit imm) (next+1)
  if op == 0x83 then
    let (reg,operand,next) ← modrm base code (p+1) rex 1 s
    let imm ← code[next]?
    let bytes := if wide then 8 else 4
    match operand, reg % 8 with
    | .mem a, 7 =>
      -- CMP sign-extends imm8. Only a non-negative literal is read.
      guard (imm < 128)
      return ← s.probe a bytes imm (next+1)
    | .reg r, 7 =>
      guard (r != 4 && imm < 128)
      return .go (next+1) {s with flags := some ⟨bytes, s.get r, .lit imm⟩}
    | .reg 4, 5 =>
      guard (wide && imm < 128 && imm % 8 == 0)
      return .go (next+1) {s with sp := s.sp - imm, flags := none}
    | .reg 4, 0 =>
      guard (wide && imm < 128 && imm % 8 == 0 && s.sp + imm ≤ 0)
      return .go (next+1) {s.raise (s.sp + imm) with flags := none}
    | _, _ => none
  -- Everything below has a 64-bit operand size.
  guard wide
  if op == 0xc7 then
    let (reg,operand,next) ← modrm base code (p+1) rex 4 s
    let .mem a := operand | none
    guard (reg % 8 == 0)
    let imm ← le32 code next
    guard (imm < 2^31)
    return ← s.store a 8 (.lit imm) (next+4)
  let (reg,operand,next) ← modrm base code (p+1) rex 0 s
  match op, operand with
  | 0x89, .reg r =>
    guard (r != 4 && reg != 4)
    return .go next (s.put r (s.get reg))
  | 0x8b, .reg r =>
    guard (r != 4 && reg != 4)
    return .go next (s.put reg (s.get r))
  | 0x8b, .mem a =>
    guard (reg != 4)
    return ← s.load a 8 reg next
  | 0x8d, .mem a =>
    guard (reg != 4)
    return .go next (s.put reg a)
  | _, _ => none

namespace Arm

/-- X19 to X29 survive a call and must survive this one. -/
def preserved : List Nat := [19,20,21,22,23,24,25,26,27,28,29]

def field (w lo bits : Nat) : Int := signed ((w >>> lo) % 2^bits) bits

/-- One AArch64 instruction at `pc`. Register 31 is the stack pointer
    where the encoding says so and is refused elsewhere. -/
def step (base : Nat) (noreturn : List Int) (code : List Nat) (pc : Nat) (s : State) :
    Option Next := do
  let w ← le32 code pc
  let rd := w % 32
  let rn := (w >>> 5) % 32
  if w == 0xd65f03c0 then
    -- RET through X30.
    return .done (if s.sp == 0 && (30 :: preserved).all (fun r => s.get r == .arg r) then .ret
      else .stuck pc)
  if w == 0xd503201f then return .go (pc+4) s
  if w >>> 26 == 0x25 then
    -- BL. X0 to X6 carry the arguments. SP is 16-byte aligned.
    let target : Int := ((base + pc : Nat) : Int) + 4 * signed (w % 2^26) 26
    guard (s.sp % 16 == 0)
    let args := [0,1,2,3,4,5,6].map s.get
    let escapes := args.any fun | .frame _ => true | _ => false
    let s := s.raise s.sp
    let e := Event.call target args (if escapes then s.frame else [])
    if noreturn.contains target then return .done (.step e .halt)
    let regs := (0, Term.result s.site) ::
      (preserved.map fun r => (r, s.get r)) ++
      ((List.range 18).map fun i => (i+1, Term.lost)) ++ [(30, Term.lost)]
    return .emit e (pc+4)
      {s with regs, frame := [], flags := none, site := s.site+1}
  if w >>> 26 == 0x05 then
    return .go (← inside code ((pc : Int) + 4 * signed (w % 2^26) 26)) s
  if w &&& 0xff000010 == 0x54000000 then
    -- B.EQ and B.NE on the recorded comparison.
    let c ← s.flags
    let target ← inside code ((pc : Int) + 4 * field w 5 19)
    match w % 16 with
    | 0 => return .fork c target (pc+4) s
    | 1 => return .fork c (pc+4) target s
    | _ => none
  if w &&& 0x7e000000 == 0x34000000 then
    -- CBZ and CBNZ compare a register with zero.
    guard (rd != 31)
    let c := s.compare (if w >>> 31 == 1 then 8 else 4) (s.get rd) 0
    let target ← inside code ((pc : Int) + 4 * field w 5 19)
    return if (w >>> 24) % 2 == 0 then .fork c target (pc+4) s else .fork c (pc+4) target s
  if w &&& 0x7fc0001f == 0x7100001f then
    -- CMP Rn,#imm12.
    guard (rn != 31)
    let c := s.compare (if w >>> 31 == 1 then 8 else 4) (s.get rn) ((w >>> 10) % 4096)
    return .go (pc+4) {s with flags := some c}
  if w &&& 0xbfc00000 == 0x91000000 then
    -- ADD and SUB Xd|SP,Xn|SP,#imm12.
    let imm : Int := ((w >>> 10) % 4096 : Nat)
    let d := if (w >>> 30) % 2 == 1 then -imm else imm
    let v := (if rn == 31 then Term.frame s.sp else s.get rn).offset d
    if rd == 31 then
      let .frame o := v | none
      guard (o ≤ 0 && o ≥ -4096 && o % 16 == 0)
      return .go (pc+4) (if o ≥ s.sp then s.raise o else {s with sp := o})
    return .go (pc+4) (s.put rd v)
  if w &&& 0xffe0ffe0 == 0xaa0003e0 then
    -- MOV Xd,Xm.
    let rm := (w >>> 16) % 32
    guard (rm != 31 && rd != 31)
    return .go (pc+4) (s.put rd (s.get rm))
  if w &&& 0x7fe00000 == 0x52800000 then
    -- MOVZ with no shift, to W or X. Either clears the rest.
    guard (rd != 31)
    return .go (pc+4) (s.put rd (.lit ((w >>> 5) % 65536)))
  if w &&& 0x9f000000 == 0x90000000 then
    -- ADRP.
    guard (rd != 31)
    let off := ((w >>> 5) % 524288) * 4 + (w >>> 29) % 4
    let page : Int := (((base + pc) / 4096 * 4096 : Nat) : Int)
    return .go (pc+4) (s.put rd (.image (page + 4096 * signed off 21)))
  if w &&& 0xff800000 == 0xa9000000 then
    -- STP and LDP Xt1,Xt2,[SP,#imm]: the registers this function saves.
    let rt2 := (w >>> 10) % 32
    guard (rn == 31 && rd != 31 && rt2 != 31 && rd != rt2)
    let o := s.sp + 8 * field w 15 7
    if (w >>> 22) % 2 == 1 then
      let a ← s.saved.lookup o
      let b ← s.saved.lookup (o+8)
      return .go (pc+4) ((s.put rd a).put rt2 b)
    guard (o ≥ s.sp && o + 16 ≤ 0)
    guard (s.frame.all fun e => o + 16 ≤ e.1 || e.1 + e.2.1 ≤ o)
    let rest := s.saved.filter fun e => e.1 != o && e.1 != o+8
    return .go (pc+4) {s with saved := (o, s.get rd) :: (o+8, s.get rt2) :: rest}
  if w &&& 0x3f000000 == 0x39000000 then
    -- LDRB, LDR, STRB and STR with an unsigned scaled offset.
    let size := w >>> 30
    let opc := (w >>> 22) % 4
    guard (rd != 31 && (size == 0 || size == 2 || size == 3) && opc ≤ 1)
    let bytes := 2^size
    let d : Int := (((w >>> 10) % 4096) * bytes : Nat)
    let a := (if rn == 31 then Term.frame s.sp else s.get rn).offset d
    if opc == 1 then return ← s.load a bytes rd (pc+4)
    return ← s.store a bytes (s.get rd) (pc+4)
  none

end Arm

def explore (step : Nat → State → Option Next) : Nat → Nat → State → Tree
  | 0, pc, _ => .stuck pc
  | fuel+1, pc, s =>
    match step pc s with
    | none => .stuck pc
    | some (.go pc' s') => explore step fuel pc' s'
    | some (.emit e pc' s') => .step e (explore step fuel pc' s')
    | some (.fork c yes no s') => .branch c (explore step fuel yes s') (explore step fuel no s')
    | some (.done t) => t

/-- What the checker needs to know about the linked runtime. Every
    call must resolve to one of these. On the path of a live receiver
    the `other` calls are the arena and observer routines, which are
    assumed neither to publish nor to write the receiver. The stop and
    reclaim routines are reached only with a drain or failure latched.
    The live-session premise excludes that, so the check resolves those
    calls and claims nothing about what they do. -/
structure Runtime where
  dispatch : Int
  panic : Int
  other : List Int
  subjects : List Int

/-- The offsets of the receiver's retired word and of the marker, the
    payload literal and the key. -/
structure Expect where
  retired : Int
  offset : Int
  payload : Nat
  key : Nat
  deriving DecidableEq, Repr

/-- Which guard a path left the handler by. -/
inductive Mode where
  | undecided
  | retired
  | set
  | unset
  deriving DecidableEq, Repr

/-- What a path has established so far. -/
structure Path where
  site : Nat := 0
  retiredRead : Option Nat := none
  flagRead : Option Nat := none
  mode : Mode := .undecided
  sent : Option Nat := none
  delivered : Bool := false
  failed : Bool := false
  stored : Bool := false

/-- A keyed handler for a live session. Every returning path is one of
    three. The receiver's retired word read as nonzero. Or the marker
    read as set. Or the marker read as unset, and then the path
    published exactly once, the publication's result tested nonzero and
    1 was stored to the marker. A path that returns without having
    decided between these is refused, so a wrapper that just returns
    or that skips the publication is not a handler. A publication
    whose result tested zero ends in the root panic. Nothing else is
    written, and every other call resolves to a known routine. -/
def check (rt : Runtime) (self : Nat) (h : Expect) : Tree → Path → Bool
  | .stuck _, _ => false
  | .halt, p => p.sent.isSome && p.failed && !p.stored
  | .ret, p =>
    match p.mode with
    | .undecided => false
    | .retired | .set => p.sent.isNone
    | .unset => p.sent.isSome && p.delivered && p.stored
  | .branch c equal other, p =>
    if p.mode == .undecided && p.retiredRead.isSome &&
        c == ⟨8, .read (p.retiredRead.getD 0), .lit 0⟩ then
      check rt self h equal p && check rt self h other {p with mode := .retired}
    else if p.mode == .undecided && p.flagRead.isSome &&
        c == ⟨1, .read (p.flagRead.getD 0), .lit 1⟩ then
      check rt self h equal {p with mode := .set} && check rt self h other {p with mode := .unset}
    else if p.sent.isSome && c == ⟨4, .result (p.sent.getD 0), .lit 0⟩ then
      check rt self h equal {p with failed := true} &&
        check rt self h other {p with delivered := true}
    else check rt self h equal p && check rt self h other p
  | .step e rest, p =>
    let next := {p with site := p.site+1}
    match e with
    | .load a bytes =>
      if a == .plus (.arg self) h.retired && bytes == 8 then
        check rt self h rest {next with retiredRead := some p.site}
      else if a == .plus (.arg self) h.offset && bytes == 1 then
        check rt self h rest {next with flagRead := some p.site}
      else check rt self h rest next
    | .store a bytes v =>
      a == .plus (.arg self) h.offset && bytes == 1 && v == .lit 1 &&
        p.sent.isSome && p.delivered && !p.stored && check rt self h rest {next with stored := true}
    | .call target args passed =>
      if target == rt.dispatch then
        p.mode == .unset && p.sent.isNone && !p.stored &&
        -- The subject, the payload word, its length, the key and the
        -- high half of the key, which is zero for an integer key.
        (match args with
          | [_, .image subject, .frame at_, .lit 8, _, .lit key, .lit 0] =>
            rt.subjects.contains subject && key == h.key &&
              passed.lookup at_ == some (8, .lit h.payload)
          | _ => false) &&
        check rt self h rest {next with sent := some p.site}
      else if target == rt.panic then check rt self h rest next
      else rt.other.contains target && check rt self h rest next

/-- The wrapper's tree on System V x86-64. The receiver arrives in RDI. -/
def decodeSysV (base : Nat) (rt : Runtime) (code : List Nat) : Tree :=
  explore (step base [rt.panic] code) 256 0 {}

/-- The wrapper's tree on AArch64. The receiver arrives in X0. -/
def decodeARM (base : Nat) (rt : Runtime) (code : List Nat) : Tree :=
  explore (Arm.step base [rt.panic] code) 256 0 {}

/-- The handler of a live session, read from a wrapper's tree. The
    retired word sits at `retired` in the receiver and the marker at
    `off`, and the payload literal has to be the key. -/
def certify (rt : Runtime) (self retired off key : Nat) (t : Tree) :
    Option HaleSession.Handler :=
  if check rt self ⟨(retired : Int), (off : Int), key, key⟩ t {} then
    some ⟨BitVec.ofNat 64 key⟩
  else none

def sessionSysV (base : Nat) (rt : Runtime) (retired off key : Nat) (code : List Nat) :=
  certify rt 7 retired off key (decodeSysV base rt code)

def sessionARM (base : Nat) (rt : Runtime) (retired off key : Nat) (code : List Nat) :=
  certify rt 0 retired off key (decodeARM base rt code)

/-- What a linked wrapper adds to the session model. The wrapper
    decodes to the handler for `k`, the source rule is that handler's
    rule, and the model's theorem about every interleaving of a live
    session then applies to it. The model is `HaleSession`, unchanged. -/
def live (code : Option HaleSession.Handler) (k : HaleHistory.W) : Prop :=
  code = some ⟨k⟩ ∧ HaleHistory.once k (HaleSession.Handler.rule ⟨k⟩) ∧
  ∀ xs : List HaleSession.Action,
    let s := HaleSession.schedule ⟨k⟩ xs
    s.1.visible = HaleHistory.session (HaleSession.Handler.rule ⟨k⟩) s.2 ∧
    s.1.replies = (if HaleHistory.Event.deliver ∈ s.2 then [k] else []) ∧
    (s.1.acked = true → s.1.replies = [k])

theorem live_checked {code : Option HaleSession.Handler} {k : HaleHistory.W}
    (decoded : code = some ⟨k⟩) (src : HaleHistory.once k ⟨false,true,true,k⟩) :
    live code k :=
  ⟨decoded, src, fun xs => HaleSession.once_live ⟨k⟩ xs⟩

end HaleTrace
