/- An interpreter for the System V x86-64 instructions of a keyed
   handler's wrapper. It follows the linked bytes one instruction at a
   time from the entry and builds a tree of what the wrapper does that
   another party can see: loads, stores, calls and the tests it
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
  | a => some (.emit (.load a bytes) pc ({s with site := s.site+1}.put r (.read s.site)))

/-- A compare of memory with an immediate. -/
def State.probe (s : State) (a : Term) (bytes imm : Nat) (pc : Nat) : Option Next :=
  match a with
  | .frame _ => none
  | a => some (.emit (.load a bytes) pc
      {s with site := s.site+1, flags := some ⟨bytes, .read s.site, .lit imm⟩})

def State.store (s : State) (a : Term) (bytes : Nat) (v : Term) (pc : Nat) : Option Next :=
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
    let args := [7,6,2,1,8,9].map s.get
    let escapes := args.any fun | .frame _ => true | _ => false
    let s := s.raise s.sp
    let live := s.frame
    let e := Event.call target args (if escapes then live else [])
    if noreturn.contains target then return .done (.step e .halt)
    let regs := (0, Term.result s.site) ::
      (preserved.map fun r => (r, s.get r)) ++
      ([1,2,6,7,8,9,10,11].map fun r => (r, Term.lost))
    return .emit e (pc+5)
      {s with regs, frame := if escapes then [] else live, flags := none, site := s.site+1}
  if b0 == 0xeb then
    return .go ((pc + 2 : Nat) + signed (← code[pc+1]?) 8).toNat s
  if b0 == 0x74 || b0 == 0x75 then
    let c ← s.flags
    let target := ((pc + 2 : Nat) + signed (← code[pc+1]?) 8).toNat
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
    | .mem a, 7 => return ← s.probe a bytes imm (next+1)
    | .reg r, 7 =>
      guard (r != 4)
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

def explore (base : Nat) (noreturn : List Int) (code : List Nat) : Nat → Nat → State → Tree
  | 0, pc, _ => .stuck pc
  | fuel+1, pc, s =>
    match step base noreturn code pc s with
    | none => .stuck pc
    | some (.go pc' s') => explore base noreturn code fuel pc' s'
    | some (.emit e pc' s') => .step e (explore base noreturn code fuel pc' s')
    | some (.fork c yes no s') =>
      .branch c (explore base noreturn code fuel yes s') (explore base noreturn code fuel no s')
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

/-- The marker's offset in the receiver, the payload literal and the key. -/
structure Expect where
  offset : Int
  payload : Nat
  key : Nat
  deriving DecidableEq, Repr

/-- What a path has established so far. -/
structure Path where
  site : Nat := 0
  flagRead : Option Nat := none
  unseen : Bool := false
  sent : Option Nat := none
  delivered : Bool := false
  stored : Bool := false

/-- A keyed handler for a live session. On every path the receiver's
    flag is read before any publication, a publication happens at most
    once and only where the flag was read as unset, the flag is stored
    only after a publication that succeeded, a failed publication never
    reaches the return, and nothing else is written or called. -/
def check (rt : Runtime) (h : Expect) : Tree → Path → Bool
  | .stuck _, _ => false
  | .halt, _ => true
  | .ret, p => p.sent.isNone || (p.delivered && p.stored)
  | .branch c equal other, p =>
    if p.flagRead.isSome && c == ⟨1, .read (p.flagRead.getD 0), .lit 1⟩ then
      check rt h equal {p with unseen := false} && check rt h other {p with unseen := true}
    else if p.sent.isSome && c == ⟨4, .result (p.sent.getD 0), .lit 0⟩ then
      check rt h equal {p with delivered := false} && check rt h other {p with delivered := true}
    else check rt h equal p && check rt h other p
  | .step e rest, p =>
    let next := {p with site := p.site+1}
    match e with
    | .load a bytes =>
      if a == .plus (.arg 7) h.offset && bytes == 1 then
        check rt h rest {next with flagRead := some p.site, unseen := false}
      else check rt h rest next
    | .store a bytes v =>
      a == .plus (.arg 7) h.offset && bytes == 1 && v == .lit 1 &&
        p.sent.isSome && p.delivered && !p.stored && check rt h rest {next with stored := true}
    | .call target args passed =>
      if target == rt.dispatch then
        p.sent.isNone && p.unseen && !p.stored &&
        (match args with
          | [_, .image subject, .frame at_, .lit 8, _, .lit key] =>
            rt.subjects.contains subject && key == h.key &&
              passed.lookup at_ == some (8, .lit h.payload)
          | _ => false) &&
        check rt h rest {next with sent := some p.site, delivered := false}
      else if target == rt.panic then true
      else rt.other.contains target && check rt h rest next

def decode (base : Nat) (rt : Runtime) (code : List Nat) : Tree :=
  explore base [rt.panic] code 256 0 {}

/-- The handler of a live session, read from the linked wrapper at
    `base`. The payload literal has to be the key. -/
def session (base : Nat) (rt : Runtime) (off key : Nat) (code : List Nat) :
    Option HaleSession.Handler :=
  if check rt ⟨(off : Int), key, key⟩ (decode base rt code) {} then
    some ⟨off, BitVec.ofNat 64 key, BitVec.ofNat 64 key⟩
  else none

end HaleTrace
