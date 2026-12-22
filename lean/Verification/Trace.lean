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
  | fresh (n : Nat)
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
def Term.narrow (v : Term) (bytes : Nat) : Option Term :=
  match v with
  | .lit n => some (.lit (n % 2^(8*bytes)))
  | v => if bytes ≥ 8 then some v else none

/-- A store. Memory keeps `bytes` bytes of the value and no more, and
    a load of the same width zero-extends them. -/
def State.store (s : State) (a : Term) (bytes : Nat) (v : Term) (pc : Nat) : Option Next := do
  let v ← v.narrow bytes
  match a with
  | .frame o =>
    guard (o ≥ s.sp && o + bytes ≤ 0)
    guard (s.saved.all fun e => o + bytes ≤ e.1 || e.1 + 8 ≤ o)
    guard (s.frame.all fun e => e.1 == o || o + bytes ≤ e.1 || e.1 + e.2.1 ≤ o)
    return .go pc {s with frame := (o,bytes,v) :: s.frame.filter fun e => e.1 != o}
  | a => return .emit (.store a bytes v) pc {s with site := s.site+1}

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
      | _ => Term.fresh (64 * s.site + 40)
    let args := [7,6,2,1,8,9].map s.get ++ [seventh]
    let escapes := args.any fun | .frame _ => true | _ => false
    let s := s.raise s.sp
    let live := s.frame
    let e := Event.call target args (if escapes then live else [])
    if noreturn.contains target then return .done (.step e .halt)
    let regs := (0, Term.result s.site) ::
      (preserved.map fun r => (r, s.get r)) ++
      ([1,2,6,7,8,9,10,11].map fun r => (r, Term.fresh (64 * s.site + r)))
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
      ((List.range 18).map fun i => (i+1, Term.fresh (64 * s.site + i + 1))) ++
      [(30, Term.fresh (64 * s.site + 30))]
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
      if a == .plus (.arg self) h.retired && bytes == 8 && p.retiredRead.isNone then
        check rt self h rest {next with retiredRead := some p.site}
      else if a == .plus (.arg self) h.offset && bytes == 1 && p.flagRead.isNone then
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

/-! ### What a tree does when it runs -/

abbrev W := BitVec 64

/-- What the machine supplies that the wrapper does not determine: the
    registers at entry, the word each load returned and each call
    returned, by event number, and the values the reader does not
    follow. -/
structure Env where
  reg : Nat → W
  oracle : Nat → W
  fresh : Nat → W

def mask (bytes : Nat) : W :=
  if bytes ≥ 8 then BitVec.allOnes 64 else BitVec.ofNat 64 (2^(8*bytes) - 1)

/-- `sp` names the stack pointer register. `w` gives the width of the
    load at each event so far: a load returns only that many bytes. -/
def Term.eval (sp : Nat) (w : Nat → Nat) (e : Env) : Term → W
  | .arg r => e.reg r
  | .lit n => BitVec.ofNat 64 n
  | .frame off => e.reg sp + BitVec.ofInt 64 off
  | .image a => BitVec.ofInt 64 a
  | .plus b d => b.eval sp w e + BitVec.ofInt 64 d
  | .read s => e.oracle s &&& mask (w s)
  | .result s => e.oracle s
  | .fresh n => e.fresh n

def Test.holds (sp : Nat) (w : Nat → Nat) (e : Env) (c : Test) : Bool :=
  (c.a.eval sp w e &&& mask c.bytes) == (c.b.eval sp w e &&& mask c.bytes)

/-- One thing the wrapper did, with the words involved. -/
inductive Did where
  | load (addr : W) (bytes : Nat) (value : W)
  | store (addr : W) (bytes : Nat) (value : W)
  | call (target : Int) (args : List W) (passed : List (W × Nat × W)) (result : W)
  deriving DecidableEq

inductive End where
  | ret
  | halt
  | stuck
  deriving DecidableEq

def Event.did (sp : Nat) (w : Nat → Nat) (e : Env) (site : Nat) : Event → Did
  | .load a bytes => .load (a.eval sp w e) bytes (e.oracle site &&& mask bytes)
  | .store a bytes v => .store (a.eval sp w e) bytes (v.eval sp w e &&& mask bytes)
  | .call t args passed =>
    .call t (args.map fun a => a.eval sp w e)
      (passed.map fun p => (e.reg sp + BitVec.ofInt 64 p.1, p.2.1, p.2.2.eval sp w e))
      (e.oracle site)

def Event.width : Event → Nat
  | .load _ bytes => bytes
  | _ => 8

/-- The events of one execution and how it ended. `site` numbers the
    events along the path. -/
def Tree.run (sp : Nat) (e : Env) : Tree → Nat → (Nat → Nat) → List Did × End
  | .ret, _, _ => ([], .ret)
  | .halt, _, _ => ([], .halt)
  | .stuck _, _, _ => ([], .stuck)
  | .branch c y n, site, w => if c.holds sp w e then y.run sp e site w else n.run sp e site w
  | .step ev rest, site, w =>
    let r := rest.run sp e (site+1) (fun s => if s = site then ev.width else w s)
    (ev.did sp w e site :: r.1, r.2)

/-! ### The session protocol on a run, and why the check implies it -/

def low (bytes : Nat) (x : W) : W := x &&& mask bytes

/-- The receiver, its retired word and its marker, and the routines and
    the reply this handler is allowed, as machine words. -/
structure Spec where
  self : W
  retired : W
  marker : W
  dispatch : Int
  panic : Int
  other : List Int
  subjects : List W
  payload : W
  key : W

/-- What a run has done that the protocol cares about: the retired word
    and the marker as read, the result of the publication, and whether
    the marker has been stored. -/
structure Mon where
  rv : Option W := none
  mv : Option W := none
  sent : Option W := none
  stored : Bool := false

/-- A publication: the reply subject, an eight-byte word holding the
    payload, its length, the key and a zero high half. -/
def Spec.good (c : Spec) (args : List W) (passed : List (W × Nat × W)) : Prop :=
  ∃ q subj ptr s, args = [q, subj, ptr, 8, s, c.key, 0] ∧ subj ∈ c.subjects ∧
    (ptr, 8, c.payload) ∈ passed

/-- Events the protocol lets pass: any load, and a call to the root
    panic or to one of the other known routines. -/
def Spec.quiet (c : Spec) : Did → Prop
  | .load _ _ _ => True
  | .store _ _ _ => False
  | .call t _ _ _ => t ≠ c.dispatch ∧ (t = c.panic ∨ t ∈ c.other)

/-- A return is one of three: retired, already set, or unset and then
    published, delivered and stored. -/
def Mon.returned (m : Mon) : Prop :=
  (∃ v, m.rv = some v ∧ v ≠ 0 ∧ m.sent = none) ∨
  (m.mv = some 1 ∧ m.sent = none) ∨
  (∃ v r, m.mv = some v ∧ v ≠ 1 ∧ m.sent = some r ∧ low 4 r ≠ 0 ∧ m.stored = true)

/-- The root panic follows a publication that failed, before any store. -/
def Mon.aborted (m : Mon) : Prop := ∃ r, m.sent = some r ∧ low 4 r = 0 ∧ m.stored = false

/-- The live-session protocol, on the events of one execution. -/
inductive Accepts (c : Spec) : Mon → List Did → End → Prop
  | ret {m : Mon} : m.returned → Accepts c m [] .ret
  | halt {m : Mon} : m.aborted → Accepts c m [] .halt
  | skip {m : Mon} {d : Did} {ds : List Did} {fin : End} :
      c.quiet d → Accepts c m ds fin → Accepts c m (d :: ds) fin
  | retired {m : Mon} {v : W} {ds : List Did} {fin : End} :
      m.rv = none → Accepts c {m with rv := some v} ds fin →
      Accepts c m (.load (c.self + c.retired) 8 v :: ds) fin
  | marker {m : Mon} {v : W} {ds : List Did} {fin : End} :
      m.mv = none → Accepts c {m with mv := some v} ds fin →
      Accepts c m (.load (c.self + c.marker) 1 v :: ds) fin
  | publish {m : Mon} {args : List W} {passed : List (W × Nat × W)} {r : W}
      {ds : List Did} {fin : End} :
      m.sent = none → m.stored = false → (∃ v, m.mv = some v ∧ v ≠ 1) → c.good args passed →
      Accepts c {m with sent := some r} ds fin →
      Accepts c m (.call c.dispatch args passed r :: ds) fin
  | commit {m : Mon} {r : W} {ds : List Did} {fin : End} :
      m.sent = some r → low 4 r ≠ 0 → m.stored = false →
      Accepts c {m with stored := true} ds fin →
      Accepts c m (.store (c.self + c.marker) 1 1 :: ds) fin

def spec (rt : Runtime) (self : Nat) (h : Expect) (e : Env) : Spec where
  self := e.reg self
  retired := BitVec.ofInt 64 h.retired
  marker := BitVec.ofInt 64 h.offset
  dispatch := rt.dispatch
  panic := rt.panic
  other := rt.other
  subjects := rt.subjects.map (BitVec.ofInt 64)
  payload := BitVec.ofNat 64 h.payload
  key := BitVec.ofNat 64 h.key

/-- How the check's record of a path lines up with the run so far. -/
structure Agree (p : Path) (m : Mon) (w : Nat → Nat) (e : Env) : Prop where
  retired : ∀ s, p.retiredRead = some s → s < p.site ∧ w s = 8 ∧ m.rv = some (low 8 (e.oracle s))
  retired0 : p.retiredRead = none → m.rv = none
  flag : ∀ s, p.flagRead = some s → s < p.site ∧ w s = 1 ∧ m.mv = some (low 1 (e.oracle s))
  flag0 : p.flagRead = none → m.mv = none
  isRetired : p.mode = .retired → ∃ v, m.rv = some v ∧ v ≠ 0
  isSet : p.mode = .set → m.mv = some 1
  isUnset : p.mode = .unset → ∃ v, m.mv = some v ∧ v ≠ 1
  sent : ∀ s, p.sent = some s → s < p.site ∧ m.sent = some (e.oracle s)
  sent0 : p.sent = none → m.sent = none
  delivered : p.delivered = true → ∃ r, m.sent = some r ∧ low 4 r ≠ 0
  failed : p.failed = true → ∃ r, m.sent = some r ∧ low 4 r = 0
  stored : p.stored = m.stored

theorem low_idem (b : Nat) (x : W) : low b (low b x) = low b x := by
  simp [low, BitVec.and_assoc]

theorem low_eight (x : W) : low 8 x = x := by
  have hm : mask 8 = BitVec.allOnes 64 := by decide
  rw [low, hm, BitVec.and_allOnes]

theorem low_one_one : low 1 (BitVec.ofNat 64 1) = 1 := by decide

theorem low_zero (b : Nat) : low b (BitVec.ofNat 64 0) = 0 := by
  simp [low]

theorem mem_of_lookup {α β : Type} [BEq α] [LawfulBEq α] {k : α} {v : β} :
    ∀ {l : List (α × β)}, l.lookup k = some v → (k, v) ∈ l := by
  intro l
  induction l with
  | nil => intro h; simp [List.lookup] at h
  | cons x xs ih =>
    intro h
    obtain ⟨a, b⟩ := x
    simp only [List.lookup] at h
    split at h
    · rename_i heq
      have : k = a := by simpa using heq
      cases h
      simp [this]
    · exact List.mem_cons_of_mem _ (ih h)

theorem Agree.withMode {p : Path} {m : Mon} {w : Nat → Nat} {e : Env} (ag : Agree p m w e)
    (md : Mode) (h1 : md = .retired → ∃ v, m.rv = some v ∧ v ≠ 0)
    (h2 : md = .set → m.mv = some 1) (h3 : md = .unset → ∃ v, m.mv = some v ∧ v ≠ 1) :
    Agree {p with mode := md} m w e :=
  ⟨ag.retired, ag.retired0, ag.flag, ag.flag0, h1, h2, h3, ag.sent, ag.sent0,
    ag.delivered, ag.failed, ag.stored⟩

theorem Agree.withFailed {p : Path} {m : Mon} {w : Nat → Nat} {e : Env} (ag : Agree p m w e)
    (hf : ∃ r, m.sent = some r ∧ low 4 r = 0) : Agree {p with failed := true} m w e :=
  ⟨ag.retired, ag.retired0, ag.flag, ag.flag0, ag.isRetired, ag.isSet, ag.isUnset, ag.sent,
    ag.sent0, ag.delivered, fun _ => hf, ag.stored⟩

theorem Agree.withDelivered {p : Path} {m : Mon} {w : Nat → Nat} {e : Env} (ag : Agree p m w e)
    (hd : ∃ r, m.sent = some r ∧ low 4 r ≠ 0) : Agree {p with delivered := true} m w e :=
  ⟨ag.retired, ag.retired0, ag.flag, ag.flag0, ag.isRetired, ag.isSet, ag.isUnset, ag.sent,
    ag.sent0, fun _ => hd, ag.failed, ag.stored⟩

/-- One more event that the record does not otherwise note. -/
theorem Agree.next {p : Path} {m : Mon} {w : Nat → Nat} {e : Env} (ag : Agree p m w e)
    (k : Nat) :
    Agree {p with site := p.site+1} m (fun s => if s = p.site then k else w s) e := by
  refine ⟨?_, ag.retired0, ?_, ag.flag0, ag.isRetired, ag.isSet, ag.isUnset, ?_, ag.sent0,
    ag.delivered, ag.failed, ag.stored⟩
  · intro s hs
    obtain ⟨lt, ws, hv⟩ := ag.retired s hs
    refine ⟨Nat.lt_succ_of_lt lt, ?_, hv⟩
    simp [Nat.ne_of_lt lt, ws]
  · intro s hs
    obtain ⟨lt, ws, hv⟩ := ag.flag s hs
    refine ⟨Nat.lt_succ_of_lt lt, ?_, hv⟩
    simp [Nat.ne_of_lt lt, ws]
  · intro s hs
    obtain ⟨lt, hv⟩ := ag.sent s hs
    exact ⟨Nat.lt_succ_of_lt lt, hv⟩

/-- The first load of the retired word. -/
theorem Agree.readRetired {p : Path} {m : Mon} {w : Nat → Nat} {e : Env} (ag : Agree p m w e)
    (hn : p.retiredRead = none) :
    Agree {p with site := p.site+1, retiredRead := some p.site}
      {m with rv := some (low 8 (e.oracle p.site))} (fun s => if s = p.site then 8 else w s) e := by
  have base := ag.next 8
  have rv0 := ag.retired0 hn
  refine ⟨?_, ?_, base.flag, ag.flag0, ?_, ag.isSet, ag.isUnset, base.sent, ag.sent0,
    ag.delivered, ag.failed, ag.stored⟩
  · intro s hs
    have : p.site = s := by simpa using hs
    subst this
    exact ⟨Nat.lt_succ_self _, by simp, rfl⟩
  · intro hs; simp at hs
  · intro hm
    obtain ⟨v, hv, _⟩ := ag.isRetired hm
    rw [rv0] at hv
    cases hv

/-- The first load of the marker. -/
theorem Agree.readFlag {p : Path} {m : Mon} {w : Nat → Nat} {e : Env} (ag : Agree p m w e)
    (hn : p.flagRead = none) :
    Agree {p with site := p.site+1, flagRead := some p.site}
      {m with mv := some (low 1 (e.oracle p.site))} (fun s => if s = p.site then 1 else w s) e := by
  have base := ag.next 1
  have mv0 := ag.flag0 hn
  refine ⟨base.retired, ag.retired0, ?_, ?_, ag.isRetired, ?_, ?_, base.sent, ag.sent0,
    ag.delivered, ag.failed, ag.stored⟩
  · intro s hs
    have : p.site = s := by simpa using hs
    subst this
    exact ⟨Nat.lt_succ_self _, by simp, rfl⟩
  · intro hs; simp at hs
  · intro hm
    have hv := ag.isSet hm
    rw [mv0] at hv
    cases hv
  · intro hm
    obtain ⟨v, hv, _⟩ := ag.isUnset hm
    rw [mv0] at hv
    cases hv

/-- The publication. -/
theorem Agree.publish {p : Path} {m : Mon} {w : Nat → Nat} {e : Env} (ag : Agree p m w e)
    (hn : p.sent = none) :
    Agree {p with site := p.site+1, sent := some p.site}
      {m with sent := some (e.oracle p.site)} (fun s => if s = p.site then 8 else w s) e := by
  have base := ag.next 8
  have s0 := ag.sent0 hn
  refine ⟨base.retired, ag.retired0, base.flag, ag.flag0, ag.isRetired, ag.isSet, ag.isUnset,
    ?_, ?_, ?_, ?_, ag.stored⟩
  · intro s hs
    have : p.site = s := by simpa using hs
    subst this
    exact ⟨Nat.lt_succ_self _, rfl⟩
  · intro hs; simp at hs
  · intro hd
    obtain ⟨r, hr, _⟩ := ag.delivered hd
    rw [s0] at hr
    cases hr
  · intro hf
    obtain ⟨r, hr, _⟩ := ag.failed hf
    rw [s0] at hr
    cases hr

/-- The marker store. -/
theorem Agree.commit {p : Path} {m : Mon} {w : Nat → Nat} {e : Env} (ag : Agree p m w e) :
    Agree {p with site := p.site+1, stored := true} {m with stored := true}
      (fun s => if s = p.site then 8 else w s) e := by
  have base := ag.next 8
  exact ⟨base.retired, ag.retired0, base.flag, ag.flag0, ag.isRetired, ag.isSet, ag.isUnset,
    base.sent, ag.sent0, ag.delivered, ag.failed, rfl⟩

theorem holds_read (sp : Nat) (w : Nat → Nat) (e : Env) (bytes s n : Nat) :
    Test.holds sp w e ⟨bytes, .read s, .lit n⟩ =
      (low bytes (low (w s) (e.oracle s)) == low bytes (BitVec.ofNat 64 n)) := rfl

theorem holds_result (sp : Nat) (w : Nat → Nat) (e : Env) (bytes s n : Nat) :
    Test.holds sp w e ⟨bytes, .result s, .lit n⟩ =
      (low bytes (e.oracle s) == low bytes (BitVec.ofNat 64 n)) := rfl

/-- If the check accepts a tree, every run of it follows the protocol. -/
theorem check_sound (rt : Runtime) (self : Nat) (h : Expect) (sp : Nat) (e : Env) :
    ∀ (t : Tree) (p : Path) (m : Mon) (w : Nat → Nat),
      check rt self h t p = true → Agree p m w e →
      Accepts (spec rt self h e) m (t.run sp e p.site w).1 (t.run sp e p.site w).2 := by
  intro t
  induction t with
  | stuck pc =>
    intro p m w hc _
    simp [check] at hc
  | halt =>
    intro p m w hc ag
    show Accepts _ m [] .halt
    simp only [check, Bool.and_eq_true, Bool.not_eq_true'] at hc
    obtain ⟨⟨_, hf⟩, hst⟩ := hc
    obtain ⟨r, hr, hz⟩ := ag.failed hf
    exact Accepts.halt ⟨r, hr, hz, by rw [← ag.stored]; exact hst⟩
  | ret =>
    intro p m w hc ag
    show Accepts _ m [] .ret
    apply Accepts.ret
    simp only [check] at hc
    cases hm : p.mode with
    | undecided => simp [hm] at hc
    | retired =>
      simp [hm] at hc
      obtain ⟨v, hv, hne⟩ := ag.isRetired hm
      exact Or.inl ⟨v, hv, hne, ag.sent0 hc⟩
    | set =>
      simp [hm] at hc
      exact Or.inr (Or.inl ⟨ag.isSet hm, ag.sent0 hc⟩)
    | unset =>
      simp [hm] at hc
      obtain ⟨⟨_, hd⟩, hst⟩ := hc
      obtain ⟨v, hv, hne⟩ := ag.isUnset hm
      obtain ⟨r, hr, hnz⟩ := ag.delivered hd
      exact Or.inr (Or.inr ⟨v, r, hv, hne, hr, hnz, by rw [← ag.stored]; exact hst⟩)
  | branch c equal other ihe iho =>
    intro p m w hc ag
    simp only [check] at hc
    simp only [Tree.run]
    split at hc
    · -- The test of the retired word.
      rename_i h1
      simp only [Bool.and_eq_true, beq_iff_eq] at h1 hc
      obtain ⟨⟨_, hsome⟩, hceq⟩ := h1
      obtain ⟨s, hs⟩ := Option.isSome_iff_exists.mp hsome
      obtain ⟨_, ws, hv⟩ := ag.retired s hs
      rw [hs] at hceq
      simp only [Option.getD_some] at hceq
      by_cases hh : c.holds sp w e = true
      · simp only [hh, ↓reduceIte]
        exact ihe p m w hc.1 ag
      · simp only [hh]
        refine iho {p with mode := .retired} m w hc.2
          (ag.withMode _ ?_ (by intro x; cases x) (by intro x; cases x))
        intro _
        refine ⟨_, hv, ?_⟩
        intro hz
        apply hh
        rw [hceq, holds_read, ws, low_idem, hz, low_zero]
        simp
    · split at hc
      · -- The test of the marker.
        rename_i _ h2
        simp only [Bool.and_eq_true, beq_iff_eq] at h2 hc
        obtain ⟨⟨_, hsome⟩, hceq⟩ := h2
        obtain ⟨s, hs⟩ := Option.isSome_iff_exists.mp hsome
        obtain ⟨_, ws, hv⟩ := ag.flag s hs
        rw [hs] at hceq
        simp only [Option.getD_some] at hceq
        by_cases hh : c.holds sp w e = true
        · simp only [hh, ↓reduceIte]
          refine ihe {p with mode := .set} m w hc.1
            (ag.withMode _ (by intro x; cases x) ?_ (by intro x; cases x))
          intro _
          rw [hceq, holds_read, ws, low_idem, low_one_one] at hh
          rw [hv, eq_of_beq hh]
        · simp only [hh]
          refine iho {p with mode := .unset} m w hc.2
            (ag.withMode _ (by intro x; cases x) (by intro x; cases x) ?_)
          intro _
          refine ⟨_, hv, ?_⟩
          intro h1
          apply hh
          rw [hceq, holds_read, ws, low_idem, h1, low_one_one]
          simp
      · split at hc
        · -- The test of the publication's result.
          rename_i _ _ h3
          simp only [Bool.and_eq_true, beq_iff_eq] at h3 hc
          obtain ⟨hsome, hceq⟩ := h3
          obtain ⟨s, hs⟩ := Option.isSome_iff_exists.mp hsome
          obtain ⟨_, hv⟩ := ag.sent s hs
          rw [hs] at hceq
          simp only [Option.getD_some] at hceq
          by_cases hh : c.holds sp w e = true
          · simp only [hh, ↓reduceIte]
            refine ihe {p with failed := true} m w hc.1 (ag.withFailed ⟨_, hv, ?_⟩)
            rw [hceq, holds_result, low_zero] at hh
            exact eq_of_beq hh
          · simp only [hh]
            refine iho {p with delivered := true} m w hc.2 (ag.withDelivered ⟨_, hv, ?_⟩)
            intro hz
            apply hh
            rw [hceq, holds_result, hz, low_zero]
            simp
        · simp only [Bool.and_eq_true] at hc
          by_cases hh : c.holds sp w e = true
          · simp only [hh, ↓reduceIte]
            exact ihe p m w hc.1 ag
          · simp only [hh]
            exact iho p m w hc.2 ag
  | step ev rest ih =>
    intro p m w hc ag
    simp only [Tree.run]
    cases ev with
    | load a bytes =>
      simp only [check] at hc
      simp only [Event.did, Event.width]
      split at hc
      · rename_i h1
        simp only [Bool.and_eq_true, beq_iff_eq, Option.isNone_iff_eq_none] at h1
        obtain ⟨⟨ha, hb⟩, hnone⟩ := h1
        subst ha
        subst hb
        exact Accepts.retired (ag.retired0 hnone) (ih _ _ _ hc (ag.readRetired hnone))
      · split at hc
        · rename_i _ h2
          simp only [Bool.and_eq_true, beq_iff_eq, Option.isNone_iff_eq_none] at h2
          obtain ⟨⟨ha, hb⟩, hnone⟩ := h2
          subst ha
          subst hb
          exact Accepts.marker (ag.flag0 hnone) (ih _ _ _ hc (ag.readFlag hnone))
        · exact Accepts.skip trivial (ih _ m _ hc (ag.next bytes))
    | store a bytes v =>
      simp only [check, Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true'] at hc
      obtain ⟨⟨⟨⟨⟨⟨ha, hb⟩, hv⟩, _⟩, hd⟩, hst⟩, hrest⟩ := hc
      subst ha
      subst hb
      subst hv
      obtain ⟨r, hr, hnz⟩ := ag.delivered hd
      have hone : (Term.lit 1).eval sp w e &&& mask 1 = (1 : W) := low_one_one
      simp only [Event.did, Event.width, hone]
      exact Accepts.commit hr hnz (by rw [← ag.stored]; exact hst) (ih _ _ _ hrest ag.commit)
    | call target args passed =>
      simp only [check] at hc
      simp only [Event.did, Event.width]
      split at hc
      · -- The publication.
        rename_i hd
        have hd' : target = rt.dispatch := by simpa using hd
        subst hd'
        simp only [Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true',
          Option.isNone_iff_eq_none] at hc
        obtain ⟨⟨⟨⟨hmode, hsent⟩, hstored⟩, hargs⟩, hrest⟩ := hc
        split at hargs
        · rename_i q subject at_ sr key
          simp only [Bool.and_eq_true, beq_iff_eq, List.contains_iff_mem] at hargs
          obtain ⟨⟨hsub, hkey⟩, hpay⟩ := hargs
          refine Accepts.publish (ag.sent0 hsent) (by rw [← ag.stored]; exact hstored)
            (ag.isUnset hmode) ?_ (ih _ _ _ hrest (ag.publish hsent))
          refine ⟨q.eval sp w e, BitVec.ofInt 64 subject, e.reg sp + BitVec.ofInt 64 at_,
            sr.eval sp w e, ?_, List.mem_map.mpr ⟨subject, hsub, rfl⟩,
            List.mem_map.mpr ⟨(at_, 8, .lit h.payload), mem_of_lookup hpay, rfl⟩⟩
          subst hkey
          rfl
        · simp at hargs
      · split at hc
        · rename_i hnd hp
          have hp' : target = rt.panic := by simpa using hp
          have hnd' : target ≠ rt.dispatch := by simpa using hnd
          exact Accepts.skip ⟨hnd', Or.inl hp'⟩ (ih _ m _ hc (ag.next 8))
        · rename_i hnd _
          have hnd' : target ≠ rt.dispatch := by simpa using hnd
          simp only [Bool.and_eq_true, List.contains_iff_mem] at hc
          exact Accepts.skip ⟨hnd', Or.inr hc.1⟩ (ih _ m _ hc.2 (ag.next 8))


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

theorem Agree.start (w : Nat → Nat) (e : Env) : Agree {} {} w e := by
  constructor <;> intros <;> simp_all

/-- Every run of an accepted wrapper follows the live-session protocol:
    whatever the registers at entry, whatever each load and each call
    returns. `sp` names the stack pointer register. -/
theorem certify_runs {rt : Runtime} {self retired off key : Nat} {t : Tree}
    {k : HaleSession.Handler} (h : certify rt self retired off key t = some k)
    (sp : Nat) (e : Env) :
    Accepts (spec rt self ⟨(retired : Int), (off : Int), key, key⟩ e) {}
      (t.run sp e 0 fun _ => 8).1 (t.run sp e 0 fun _ => 8).2 := by
  unfold certify at h
  split at h
  · rename_i hc
    exact check_sound rt self _ sp e t {} {} _ hc (Agree.start _ e)
  · cases h

theorem sessionSysV_runs {base : Nat} {rt : Runtime} {retired off key : Nat} {code : List Nat}
    {k : HaleSession.Handler} (h : sessionSysV base rt retired off key code = some k) (e : Env) :
    Accepts (spec rt 7 ⟨(retired : Int), (off : Int), key, key⟩ e) {}
      ((decodeSysV base rt code).run 4 e 0 fun _ => 8).1
      ((decodeSysV base rt code).run 4 e 0 fun _ => 8).2 :=
  certify_runs h 4 e

theorem sessionARM_runs {base : Nat} {rt : Runtime} {retired off key : Nat} {code : List Nat}
    {k : HaleSession.Handler} (h : sessionARM base rt retired off key code = some k) (e : Env) :
    Accepts (spec rt 0 ⟨(retired : Int), (off : Int), key, key⟩ e) {}
      ((decodeARM base rt code).run 31 e 0 fun _ => 8).1
      ((decodeARM base rt code).run 31 e 0 fun _ => 8).2 :=
  certify_runs h 31 e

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
