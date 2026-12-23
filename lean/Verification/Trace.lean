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

/-- How two values are compared: equal, signed less, or signed at most. -/
inductive Rel where
  | eq
  | lt
  | le
  deriving DecidableEq, Repr

/-- A word a register can hold. `add` and `sub` wrap. `pick` is `t`
    where `a` and `b` compare as `rel` at `bytes` bytes, and `f`
    elsewhere: a conditional move. -/
inductive Term where
  | arg (r : Nat)
  | lit (n : Nat)
  | frame (off : Int)
  | image (a : Int)
  | plus (base : Term) (d : Int)
  | read (site : Nat)
  | result (site : Nat)
  | fresh (n : Nat)
  | add (a b : Term)
  | sub (a b : Term)
  | pick (bytes : Nat) (rel : Rel) (a b t f : Term)
  deriving DecidableEq, Repr

inductive Event where
  | load (addr : Term) (bytes : Nat)
  | store (addr : Term) (bytes : Nat) (value : Term)
  | call (target : Int) (args : List Term) (passed : List (Int × Nat × Term))
  deriving DecidableEq, Repr

/-- `a` and `b` compared as `bytes`-wide values. The signed orders are
    read only on whole words. -/
structure Test where
  bytes : Nat
  a : Term
  b : Term
  rel : Rel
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
    register, [base], [base+disp8], [base+disp32], [RSP+disp],
    [R12+disp] and [RIP+disp32]. An index register is refused. -/
def modrm (base : Nat) (code : List Nat) (p rex tail : Nat) (s : State) :
    Option (Nat × Operand × Nat) := do
  let m ← code[p]?
  let mode := m / 64
  let reg := m / 8 % 8 + 8 * (rex / 4 % 2)
  let rm := m % 8
  if mode == 3 then return (reg, .reg (rm + 8 * (rex % 2)), p+1)
  if rm == 4 then
    -- A SIB byte with no index names the stack pointer, or R12 with
    -- REX.B.
    guard (code[p+1]? == some 0x24 && rex / 2 % 2 == 0)
    if rex % 2 == 1 then
      let b := s.get 12
      if mode == 0 then return (reg, .mem b, p+2)
      if mode == 1 then return (reg, .mem (b.offset (signed (← code[p+2]?) 8)), p+3)
      return (reg, .mem (b.offset (signed (← le32 code (p+2)) 32)), p+6)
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
  | emit2 (first second : Event) (pc : Nat) (s : State)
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
    | some n =>
      if n < bytes && imm < 2^(8*n) then ⟨n, a, .lit imm, .eq⟩ else ⟨bytes, a, .lit imm, .eq⟩
    | none => ⟨bytes, a, .lit imm, .eq⟩
  | a => ⟨bytes, a, .lit imm, .eq⟩

/-- A compare of memory with an immediate. -/
def State.probe (s : State) (a : Term) (bytes imm : Nat) (pc : Nat) : Option Next :=
  match a with
  | .frame _ => none
  | a => some (.emit (.load a bytes) pc
      {s with site := s.site+1, flags := some ⟨bytes, .read s.site, .lit imm, .eq⟩})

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

/-- A compare of a word in memory with a register. `c` makes the test
    from the word. -/
def State.weigh (s : State) (a : Term) (c : Term → Test) (pc : Nat) : Option Next :=
  match a with
  | .frame o => do
    let (n,v) ← s.frame.lookup o
    guard (n == 8)
    return .go pc {s with flags := some (c v)}
  | a => some (.emit (.load a 8) pc
      {s with site := s.site+1, widths := (s.site,8) :: s.widths, flags := some (c (.read s.site))})

/-- A whole word of memory read, changed and written back by one
    instruction. The stack is not changed this way. -/
def State.modify (s : State) (a : Term) (f : Term → Term) (pc : Nat) : Option Next :=
  match a with
  | .frame _ => none
  | a => some (.emit2 (.load a 8) (.store a 8 (f (.read s.site))) pc
      {s with site := s.site+2, widths := (s.site,8) :: s.widths, flags := none})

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
  if b0 == 0xe9 then
    let target : Int := ((base + pc + 5 : Nat) : Int) + signed (← le32 code (pc+1)) 32
    let near : Int := target - (base : Int)
    if 0 ≤ near && near < code.length then return .go near.toNat s
    -- A jump out of the function is a tail call: the callee returns
    -- to this function's caller, so the frame has to be gone already.
    guard (s.sp == 0 && preserved.all fun r => s.get r == .arg r)
    let args := [7,6,2,1,8,9].map s.get ++ [Term.fresh (64 * s.site + 40)]
    return .done (.step (.call target args []) (if noreturn.contains target then .halt else .ret))
  if b0 == 0x74 || b0 == 0x75 || (0x7c ≤ b0 && b0 ≤ 0x7f) then
    let c ← s.flags
    let target ← inside code ((pc + 2 : Nat) + signed (← code[pc+1]?) 8)
    -- JE and JNE test equality. JL, JGE, JLE and JG test the signed
    -- order of a whole-word compare.
    let rel ← if b0 < 0x76 then some Rel.eq else
      if c.bytes == 8 then some (if b0 < 0x7e then Rel.lt else Rel.le) else none
    let c := {c with rel}
    return if b0 % 2 == 0 then .fork c target (pc+2) s else .fork c (pc+2) target s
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
    return .go next {s with flags := some ⟨if wide then 8 else 4, s.get r, .lit 0, .eq⟩}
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
      return .go (next+1) {s with flags := some ⟨bytes, s.get r, .lit imm, .eq⟩}
    | .reg 4, 5 =>
      guard (wide && imm < 128 && imm % 8 == 0)
      return .go (next+1) {s with sp := s.sp - imm, flags := none}
    | .reg 4, 0 =>
      guard (wide && imm < 128 && imm % 8 == 0 && s.sp + imm ≤ 0)
      return .go (next+1) {s.raise (s.sp + imm) with flags := none}
    | .reg r, 0 =>
      -- ADD and SUB of a non-negative imm8 to a whole register or word.
      guard (wide && imm < 128)
      return .go (next+1) {s.put r ((s.get r).offset imm) with flags := none}
    | .reg r, 5 =>
      guard (wide && imm < 128)
      return .go (next+1) {s.put r ((s.get r).offset (-(imm : Int))) with flags := none}
    | .mem a, 0 =>
      guard (wide && imm < 128)
      return ← s.modify a (·.offset imm) (next+1)
    | .mem a, 5 =>
      guard (wide && imm < 128)
      return ← s.modify a (·.offset (-(imm : Int))) (next+1)
    | _, _ => none
  -- Everything below has a 64-bit operand size.
  guard wide
  if op == 0x0f then
    -- CMOVcc r64,r64 on the recorded comparison: equal, not equal and
    -- the signed orders of a whole-word compare.
    let cc ← code[p+1]?
    let (reg,operand,next) ← modrm base code (p+2) rex 0 s
    let .reg r := operand | none
    guard (r != 4 && reg != 4)
    let c ← s.flags
    let (rel, moves) ← match cc with
      | 0x44 => some (Rel.eq, true)
      | 0x45 => some (Rel.eq, false)
      | 0x4c => if c.bytes == 8 then some (Rel.lt, true) else none
      | 0x4d => if c.bytes == 8 then some (Rel.lt, false) else none
      | 0x4e => if c.bytes == 8 then some (Rel.le, true) else none
      | 0x4f => if c.bytes == 8 then some (Rel.le, false) else none
      | _ => none
    let v := if moves then Term.pick c.bytes rel c.a c.b (s.get r) (s.get reg)
      else Term.pick c.bytes rel c.a c.b (s.get reg) (s.get r)
    return .go next (s.put reg v)
  if op == 0xff then
    -- INC and DEC of a whole register or word.
    let (reg,operand,next) ← modrm base code (p+1) rex 0 s
    let d : Int ← match reg % 8 with
      | 0 => some 1
      | 1 => some (-1)
      | _ => none
    match operand with
    | .reg r =>
      guard (r != 4)
      return .go next {s.put r ((s.get r).offset d) with flags := none}
    | .mem a => return ← s.modify a (·.offset d) next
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
  | 0x89, .mem a =>
    guard (reg != 4)
    return ← s.store a 8 (s.get reg) next
  | 0x39, .reg r =>
    -- CMP r/m64,r64 compares the first operand with the second.
    guard (r != 4 && reg != 4)
    return .go next {s with flags := some ⟨8, s.get r, s.get reg, .eq⟩}
  | 0x3b, .reg r =>
    guard (r != 4 && reg != 4)
    return .go next {s with flags := some ⟨8, s.get reg, s.get r, .eq⟩}
  | 0x01, .reg r =>
    -- ADD and SUB of two registers, or of a register to a word.
    guard (r != 4 && reg != 4)
    return .go next {s.put r (.add (s.get r) (s.get reg)) with flags := none}
  | 0x29, .reg r =>
    guard (r != 4 && reg != 4)
    return .go next {s.put r (.sub (s.get r) (s.get reg)) with flags := none}
  | 0x03, .reg r =>
    guard (r != 4 && reg != 4)
    return .go next {s.put reg (.add (s.get reg) (s.get r)) with flags := none}
  | 0x2b, .reg r =>
    guard (r != 4 && reg != 4)
    return .go next {s.put reg (.sub (s.get reg) (s.get r)) with flags := none}
  | 0x39, .mem a =>
    -- CMP of a word in memory with a register, and the reverse.
    guard (reg != 4)
    return ← s.weigh a (fun v => ⟨8, v, s.get reg, .eq⟩) next
  | 0x3b, .mem a =>
    guard (reg != 4)
    return ← s.weigh a (fun v => ⟨8, s.get reg, v, .eq⟩) next
  | 0x01, .mem a =>
    guard (reg != 4)
    return ← s.modify a (.add · (s.get reg)) next
  | 0x29, .mem a =>
    guard (reg != 4)
    return ← s.modify a (.sub · (s.get reg)) next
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
    let near : Int := (pc : Int) + 4 * signed (w % 2^26) 26
    if 0 ≤ near && near < code.length then return .go near.toNat s
    -- A branch out of the function is a tail call: the callee returns
    -- to this function's caller, so the frame has to be gone already.
    guard (s.sp == 0 && (30 :: preserved).all fun r => s.get r == .arg r)
    let target : Int := ((base : Nat) : Int) + near
    let args := [0,1,2,3,4,5,6].map s.get
    return .done (.step (.call target args []) (if noreturn.contains target then .halt else .ret))
  if w &&& 0xff000010 == 0x54000000 then
    -- B.EQ and B.NE test equality. B.GE, B.LT, B.GT and B.LE test the
    -- signed order of a whole-word compare.
    let c ← s.flags
    let target ← inside code ((pc : Int) + 4 * field w 5 19)
    let cond := w % 16
    if cond == 0 then return .fork c target (pc+4) s
    if cond == 1 then return .fork c (pc+4) target s
    guard (c.bytes == 8)
    match cond with
    | 10 => return .fork {c with rel := .lt} (pc+4) target s
    | 11 => return .fork {c with rel := .lt} target (pc+4) s
    | 12 => return .fork {c with rel := .le} (pc+4) target s
    | 13 => return .fork {c with rel := .le} target (pc+4) s
    | _ => none
  if w &&& 0xffe0f800 == 0x8b000000 || w &&& 0xffe0f800 == 0xcb000000 then
    -- ADD and SUB Xd,Xn,Xm, with Xm as it is or shifted left by one,
    -- which is Xm added to itself.
    let rm := (w >>> 16) % 32
    guard (rd != 31 && rn != 31 && rm != 31)
    let m := if (w >>> 10) % 2 == 1 then Term.add (s.get rm) (s.get rm) else s.get rm
    let v := if w >>> 30 == 2 then Term.add (s.get rn) m else .sub (s.get rn) m
    return .go (pc+4) (s.put rd v)
  if w &&& 0xffe00c00 == 0x9a800000 then
    -- CSEL Xd,Xn,Xm: Xn where the recorded comparison holds as the
    -- condition says, Xm elsewhere. Register 31 is the zero register.
    let rm := (w >>> 16) % 32
    guard (rd != 31)
    let c ← s.flags
    let n := if rn == 31 then Term.lit 0 else s.get rn
    let m := if rm == 31 then Term.lit 0 else s.get rm
    let cond := (w >>> 12) % 16
    if cond == 0 then return .go (pc+4) (s.put rd (.pick c.bytes .eq c.a c.b n m))
    if cond == 1 then return .go (pc+4) (s.put rd (.pick c.bytes .eq c.a c.b m n))
    guard (c.bytes == 8)
    match cond with
    | 10 => return .go (pc+4) (s.put rd (.pick 8 .lt c.a c.b m n))
    | 11 => return .go (pc+4) (s.put rd (.pick 8 .lt c.a c.b n m))
    | 12 => return .go (pc+4) (s.put rd (.pick 8 .le c.a c.b m n))
    | 13 => return .go (pc+4) (s.put rd (.pick 8 .le c.a c.b n m))
    | _ => none
  if w &&& 0xffe0fc1f == 0xeb00001f then
    -- CMP Xn,Xm.
    let rm := (w >>> 16) % 32
    guard (rn != 31 && rm != 31)
    return .go (pc+4) {s with flags := some ⟨8, s.get rn, s.get rm, .eq⟩}
  if w >>> 22 == 0x2a6 then
    -- STP Xt1,Xt2,[SP,#imm]!: lower SP, then save the pair there.
    let rt2 := (w >>> 10) % 32
    guard (rn == 31 && rd != 31 && rt2 != 31 && rd != rt2)
    let o := s.sp + 8 * field w 15 7
    guard (o + 16 ≤ s.sp && o ≥ -4096 && o % 16 == 0)
    return .go (pc+4) {s with sp := o, saved := (o, s.get rd) :: (o+8, s.get rt2) :: s.saved}
  if w >>> 22 == 0x2a3 then
    -- LDP Xt1,Xt2,[SP],#imm: restore the pair at SP, then raise SP.
    let rt2 := (w >>> 10) % 32
    guard (rn == 31 && rd != 31 && rt2 != 31 && rd != rt2)
    let a ← s.saved.lookup s.sp
    let b ← s.saved.lookup (s.sp+8)
    let o := s.sp + 8 * field w 15 7
    guard (o ≥ s.sp + 16 && o ≤ 0 && o % 16 == 0)
    return .go (pc+4) (((s.put rd a).put rt2 b).raise o)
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
  if w &&& 0xff800000 == 0xa9000000 && rn != 31 then
    -- STP and LDP Xt1,Xt2,[Xn,#imm]: two words through a register, the
    -- first at the lower address. The stack is not reached this way.
    let rt2 := (w >>> 10) % 32
    guard (rd != 31 && rt2 != 31)
    let pair : Option Next :=
      match (s.get rn).offset (8 * field w 15 7) with
      | .frame _ => none
      | a =>
        if (w >>> 22) % 2 == 1 then
          if rd != rt2 && rd != rn && rt2 != rn then
            let s' := {s with site := s.site+2,
                              widths := (s.site+1,8) :: (s.site,8) :: s.widths}
            some (.emit2 (.load a 8) (.load (a.offset 8) 8) (pc+4)
              ((s'.put rd (.read s.site)).put rt2 (.read (s.site+1))))
          else none
        else
          some (.emit2 (.store a 8 (s.get rd)) (.store (a.offset 8) 8 (s.get rt2)) (pc+4)
            {s with site := s.site+2})
    return ← pair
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
    guard ((size == 0 || size == 2 || size == 3) && opc ≤ 1)
    let bytes := 2^size
    let d : Int := (((w >>> 10) % 4096) * bytes : Nat)
    let a := (if rn == 31 then Term.frame s.sp else s.get rn).offset d
    if opc == 1 then
      guard (rd != 31)
      return ← s.load a bytes rd (pc+4)
    -- Register 31 as the source of a store is the zero register.
    return ← s.store a bytes (if rd == 31 then .lit 0 else s.get rd) (pc+4)
  none

end Arm

def explore (step : Nat → State → Option Next) : Nat → Nat → State → Tree
  | 0, pc, _ => .stuck pc
  | fuel+1, pc, s =>
    match step pc s with
    | none => .stuck pc
    | some (.go pc' s') => explore step fuel pc' s'
    | some (.emit e pc' s') => .step e (explore step fuel pc' s')
    | some (.emit2 e1 e2 pc' s') => .step e1 (.step e2 (explore step fuel pc' s'))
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

/-- An address that is the receiver's plus a small offset other than
    `off`. It cannot be the receiver's word at `off`. -/
def apart (self : Nat) (off : Int) : Term → Bool
  | .arg r => r == self && 0 < off && off < 4096
  | .plus (.arg r) d => r == self && 0 ≤ d && d < 4096 && 0 ≤ off && off < 4096 && d != off
  | _ => false

/-- A keyed handler for a live session. Every returning path is one of
    three. The receiver's retired word read as nonzero. Or the marker
    read as set. Or the marker read as unset, and then the path
    published exactly once, the publication's result tested nonzero and
    1 was stored to the marker. A path that returns without having
    decided between these is refused, so a wrapper that just returns
    or that skips the publication is not a handler. A publication
    whose result tested zero ends in the root panic, which is called
    nowhere else and ends the path. Nothing else is written, and every
    other call resolves to a known routine. -/
def check (rt : Runtime) (self : Nat) (h : Expect) : Tree → Path → Bool
  | .stuck _, _ => false
  | .halt, _ => false
  | .ret, p =>
    match p.mode with
    | .undecided => false
    | .retired | .set => p.sent.isNone
    | .unset => p.sent.isSome && p.delivered && p.stored
  | .branch c equal other, p =>
    if p.mode == .undecided && p.retiredRead.isSome &&
        c == ⟨8, .read (p.retiredRead.getD 0), .lit 0, .eq⟩ then
      check rt self h equal p && check rt self h other {p with mode := .retired}
    else if p.mode == .undecided && p.flagRead.isSome &&
        c == ⟨1, .read (p.flagRead.getD 0), .lit 1, .eq⟩ then
      check rt self h equal {p with mode := .set} && check rt self h other {p with mode := .unset}
    else if p.sent.isSome && c == ⟨4, .result (p.sent.getD 0), .lit 0, .eq⟩ then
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
      else
        -- The first load of the retired word, and of the marker, is the
        -- read that counts. Until each has happened, no other load of
        -- its width may be at an address that could be its address.
        (bytes != 8 || p.retiredRead.isSome || apart self h.retired a) &&
        (bytes != 1 || p.flagRead.isSome || apart self h.offset a) &&
        check rt self h rest next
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
      else if target == rt.panic then
        -- The root panic follows a publication that failed, and it
        -- ends the run.
        p.sent.isSome && p.failed && !p.stored &&
        (match rest with
          | .halt => true
          | _ => false)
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

/-- Two words compared. Equality is of the low `bytes` bytes. The
    signed orders are of the whole words. -/
def Rel.test (rel : Rel) (bytes : Nat) (x y : W) : Bool :=
  match rel with
  | .eq => (x &&& mask bytes) == (y &&& mask bytes)
  | .lt => x.slt y
  | .le => x.sle y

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
  | .add a b => a.eval sp w e + b.eval sp w e
  | .sub a b => a.eval sp w e - b.eval sp w e
  | .pick bytes rel a b t f =>
    if rel.test bytes (a.eval sp w e) (b.eval sp w e) then t.eval sp w e else f.eval sp w e

def Test.holds (sp : Nat) (w : Nat → Nat) (e : Env) (c : Test) : Bool :=
  c.rel.test c.bytes (c.a.eval sp w e) (c.b.eval sp w e)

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
    and the marker as first read, the result of the publication, whether
    the marker has been stored, and whether the root panic was called. -/
structure Mon where
  rv : Option W := none
  mv : Option W := none
  sent : Option W := none
  stored : Bool := false
  panicked : Bool := false

/-- A publication: the reply subject, an eight-byte word holding the
    payload, its length, the key and a zero high half. -/
def Spec.good (c : Spec) (args : List W) (passed : List (W × Nat × W)) : Bool :=
  match args with
  | [_, subj, ptr, len, _, key, hi] =>
    c.subjects.contains subj && len == 8 && key == c.key && hi == 0 &&
      passed.contains (ptr, 8, c.payload)
  | _ => false

def Mon.unset (m : Mon) : Bool :=
  match m.mv with
  | some v => v != 1
  | none => false

def Mon.delivered (m : Mon) : Bool :=
  match m.sent with
  | some r => low 4 r != 0
  | none => false

/-- The root panic follows a publication that failed, before any store. -/
def Mon.aborted (m : Mon) : Bool :=
  match m.sent with
  | some r => low 4 r == 0 && !m.stored
  | none => false

/-- A return is one of three: retired, already set, or unset and then
    published, delivered and stored. -/
def Mon.returned (m : Mon) : Bool :=
  match m.sent with
  | none =>
    (match m.rv with
      | some v => v != 0
      | none => false) || m.mv == some 1
  | some _ => m.unset && m.delivered && m.stored

/-- One event of a run. `none` is a violation of the protocol.

    The first load of the retired word, and the first load of the
    marker byte, are the reads that count, and neither can be passed
    over. Any other load passes. The one store allowed is 1 to the
    marker after a publication that was delivered. A publication needs
    a marker first read as unset and well-formed arguments, once. The
    root panic needs a publication that failed and no store, and
    nothing follows it. Any other call has to be to a known routine. -/
def Mon.step (c : Spec) (m : Mon) (d : Did) : Option Mon :=
  if m.panicked then none else
  match d with
  | .load a b v =>
    if a == c.self + c.retired && b == 8 && m.rv.isNone then some {m with rv := some v}
    else if a == c.self + c.marker && b == 1 && m.mv.isNone then some {m with mv := some v}
    else some m
  | .store a b v =>
    if a == c.self + c.marker && b == 1 && v == 1 && !m.stored && m.delivered then
      some {m with stored := true}
    else none
  | .call t args passed r =>
    if t == c.dispatch then
      if m.sent.isNone && !m.stored && m.unset && c.good args passed then
        some {m with sent := some r}
      else none
    else if t == c.panic then
      if m.aborted then some {m with panicked := true} else none
    else if c.other.contains t then some m
    else none

/-- The live-session protocol on the events of one execution: every
    event is allowed, a run that returns returned in one of the three
    ways, a run that halts halted in the root panic, and no run ends
    unread. -/
def accepts (c : Spec) : List Did → End → Mon → Bool
  | [], .ret, m => !m.panicked && m.returned
  | [], .halt, m => m.panicked
  | [], .stuck, _ => false
  | d :: ds, fin, m =>
    match m.step c d with
    | some m' => accepts c ds fin m'
    | none => false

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
  calm : m.panicked = false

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

/-- Two small offsets from one base name different addresses. -/
theorem add_small_ne (x : W) {a b : Nat} (ha : a < 4096) (hb : b < 4096) (hne : a ≠ b) :
    x + BitVec.ofNat 64 a ≠ x + BitVec.ofNat 64 b := by
  intro h
  have hx := x.isLt
  have := congrArg BitVec.toNat h
  simp only [BitVec.toNat_add, BitVec.toNat_ofNat] at this
  omega

theorem ofInt_small {i : Int} (h0 : 0 ≤ i) : BitVec.ofInt 64 i = BitVec.ofNat 64 i.toNat := by
  obtain ⟨n, rfl⟩ := Int.eq_ofNat_of_zero_le h0
  simp

/-- An address the check calls apart from the receiver's word at `off`
    is a different address. -/
theorem apart_ne {self : Nat} {off : Int} {a : Term} (h : apart self off a = true)
    (sp : Nat) (w : Nat → Nat) (e : Env) :
    a.eval sp w e ≠ e.reg self + BitVec.ofInt 64 off := by
  cases a with
  | arg r =>
    simp only [apart, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at h
    obtain ⟨⟨hr, h0⟩, h1⟩ := h
    subst hr
    have hz := add_small_ne (e.reg r) (a := 0) (b := off.toNat) (by omega) (by omega) (by omega)
    rw [ofInt_small (by omega)]
    simpa [Term.eval] using hz
  | plus b d =>
    cases b with
    | arg r =>
      simp only [apart, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq, bne_iff_ne] at h
      obtain ⟨⟨⟨⟨⟨hr, hd0⟩, hd1⟩, ho0⟩, ho1⟩, hne⟩ := h
      subst hr
      have hz := add_small_ne (e.reg r) (a := d.toNat) (b := off.toNat) (by omega) (by omega)
        (by omega)
      rw [ofInt_small ho0]
      simpa [Term.eval, ofInt_small hd0] using hz
    | _ => simp [apart] at h
  | _ => simp [apart] at h

theorem Agree.withMode {p : Path} {m : Mon} {w : Nat → Nat} {e : Env} (ag : Agree p m w e)
    (md : Mode) (h1 : md = .retired → ∃ v, m.rv = some v ∧ v ≠ 0)
    (h2 : md = .set → m.mv = some 1) (h3 : md = .unset → ∃ v, m.mv = some v ∧ v ≠ 1) :
    Agree {p with mode := md} m w e :=
  ⟨ag.retired, ag.retired0, ag.flag, ag.flag0, h1, h2, h3, ag.sent, ag.sent0,
    ag.delivered, ag.failed, ag.stored, ag.calm⟩

theorem Agree.withFailed {p : Path} {m : Mon} {w : Nat → Nat} {e : Env} (ag : Agree p m w e)
    (hf : ∃ r, m.sent = some r ∧ low 4 r = 0) : Agree {p with failed := true} m w e :=
  ⟨ag.retired, ag.retired0, ag.flag, ag.flag0, ag.isRetired, ag.isSet, ag.isUnset, ag.sent,
    ag.sent0, ag.delivered, fun _ => hf, ag.stored, ag.calm⟩

theorem Agree.withDelivered {p : Path} {m : Mon} {w : Nat → Nat} {e : Env} (ag : Agree p m w e)
    (hd : ∃ r, m.sent = some r ∧ low 4 r ≠ 0) : Agree {p with delivered := true} m w e :=
  ⟨ag.retired, ag.retired0, ag.flag, ag.flag0, ag.isRetired, ag.isSet, ag.isUnset, ag.sent,
    ag.sent0, fun _ => hd, ag.failed, ag.stored, ag.calm⟩

/-- One more event that the record does not otherwise note. -/
theorem Agree.next {p : Path} {m : Mon} {w : Nat → Nat} {e : Env} (ag : Agree p m w e)
    (k : Nat) :
    Agree {p with site := p.site+1} m (fun s => if s = p.site then k else w s) e := by
  refine ⟨?_, ag.retired0, ?_, ag.flag0, ag.isRetired, ag.isSet, ag.isUnset, ?_, ag.sent0,
    ag.delivered, ag.failed, ag.stored, ag.calm⟩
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
    ag.delivered, ag.failed, ag.stored, ag.calm⟩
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
    ag.delivered, ag.failed, ag.stored, ag.calm⟩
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
    ?_, ?_, ?_, ?_, ag.stored, ag.calm⟩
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
    base.sent, ag.sent0, ag.delivered, ag.failed, rfl, ag.calm⟩

theorem holds_read (sp : Nat) (w : Nat → Nat) (e : Env) (bytes s n : Nat) :
    Test.holds sp w e ⟨bytes, .read s, .lit n, .eq⟩ =
      (low bytes (low (w s) (e.oracle s)) == low bytes (BitVec.ofNat 64 n)) := rfl

theorem holds_result (sp : Nat) (w : Nat → Nat) (e : Env) (bytes s n : Nat) :
    Test.holds sp w e ⟨bytes, .result s, .lit n, .eq⟩ =
      (low bytes (e.oracle s) == low bytes (BitVec.ofNat 64 n)) := rfl

theorem step_retired {c : Spec} {m : Mon} (hc : m.panicked = false) (hn : m.rv = none)
    (v : W) : m.step c (.load (c.self + c.retired) 8 v) = some {m with rv := some v} := by
  simp [Mon.step, hc, hn]

theorem step_marker {c : Spec} {m : Mon} (hc : m.panicked = false) (hn : m.mv = none)
    (v : W) : m.step c (.load (c.self + c.marker) 1 v) = some {m with mv := some v} := by
  simp [Mon.step, hc, hn]

theorem step_load {c : Spec} {m : Mon} (hc : m.panicked = false) {a : W} {b : Nat} (v : W)
    (h1 : ¬ (a = c.self + c.retired ∧ b = 8 ∧ m.rv = none))
    (h2 : ¬ (a = c.self + c.marker ∧ b = 1 ∧ m.mv = none)) :
    m.step c (.load a b v) = some m := by
  have e1 : (a == c.self + c.retired && b == 8 && m.rv.isNone) = false := by
    cases hb : (a == c.self + c.retired && b == 8 && m.rv.isNone)
    · rfl
    · exfalso
      apply h1
      simpa [Bool.and_eq_true, Option.isNone_iff_eq_none, and_assoc] using hb
  have e2 : (a == c.self + c.marker && b == 1 && m.mv.isNone) = false := by
    cases hb : (a == c.self + c.marker && b == 1 && m.mv.isNone)
    · rfl
    · exfalso
      apply h2
      simpa [Bool.and_eq_true, Option.isNone_iff_eq_none, and_assoc] using hb
  simp [Mon.step, hc, e1, e2]

theorem step_store {c : Spec} {m : Mon} (hc : m.panicked = false) (hs : m.stored = false)
    (hd : m.delivered = true) :
    m.step c (.store (c.self + c.marker) 1 1) = some {m with stored := true} := by
  simp [Mon.step, hc, hs, hd]

theorem step_publish {c : Spec} {m : Mon} (hc : m.panicked = false) (hs : m.sent = none)
    (hst : m.stored = false) (hu : m.unset = true) {args : List W}
    {passed : List (W × Nat × W)} (hg : c.good args passed = true) (r : W) :
    m.step c (.call c.dispatch args passed r) = some {m with sent := some r} := by
  simp [Mon.step, hc, hs, hst, hu, hg]

theorem step_panic {c : Spec} {m : Mon} (hc : m.panicked = false) (hne : c.panic ≠ c.dispatch)
    (ha : m.aborted = true) (args : List W) (passed : List (W × Nat × W)) (r : W) :
    m.step c (.call c.panic args passed r) = some {m with panicked := true} := by
  simp [Mon.step, hc, hne, ha]

theorem step_other {c : Spec} {m : Mon} (hc : m.panicked = false) {t : Int}
    (h1 : t ≠ c.dispatch) (h2 : t ≠ c.panic) (h3 : t ∈ c.other)
    (args : List W) (passed : List (W × Nat × W)) (r : W) :
    m.step c (.call t args passed r) = some m := by
  simp [Mon.step, hc, h1, h2, h3]

theorem unset_of {m : Mon} {v : W} (hv : m.mv = some v) (hne : v ≠ 1) : m.unset = true := by
  unfold Mon.unset
  rw [hv]
  exact bne_iff_ne.mpr hne

theorem delivered_of {m : Mon} {r : W} (hr : m.sent = some r) (hnz : low 4 r ≠ 0) :
    m.delivered = true := by
  unfold Mon.delivered
  rw [hr]
  exact bne_iff_ne.mpr hnz

theorem aborted_of {m : Mon} {r : W} (hr : m.sent = some r) (hz : low 4 r = 0)
    (hs : m.stored = false) : m.aborted = true := by
  unfold Mon.aborted
  rw [hr]
  show (low 4 r == 0 && !m.stored) = true
  rw [hz, hs]
  rfl

theorem returned_retired {m : Mon} {v : W} (hs : m.sent = none) (hv : m.rv = some v)
    (hne : v ≠ 0) : m.returned = true := by
  unfold Mon.returned
  rw [hs, hv]
  show ((v != 0) || (m.mv == some 1)) = true
  rw [bne_iff_ne.mpr hne, Bool.true_or]

theorem returned_set {m : Mon} (hs : m.sent = none) (hv : m.mv = some 1) :
    m.returned = true := by
  simp [Mon.returned, hs, hv]

theorem returned_unset {m : Mon} {r : W} (hs : m.sent = some r) (hu : m.unset = true)
    (hd : m.delivered = true) (hst : m.stored = true) : m.returned = true := by
  unfold Mon.returned
  rw [hs]
  show (m.unset && m.delivered && m.stored) = true
  rw [hu, hd, hst]
  rfl

theorem accepts_ret {c : Spec} {m : Mon} (hc : m.panicked = false) (hr : m.returned = true) :
    accepts c [] .ret m = true := by
  show (!m.panicked && m.returned) = true
  rw [hc, hr]
  rfl

theorem accepts_cons {c : Spec} {d : Did} {ds : List Did} {fin : End} {m m' : Mon}
    (hs : m.step c d = some m') : accepts c (d :: ds) fin m = accepts c ds fin m' := by
  simp [accepts, hs]

/-- If the check accepts a tree, every run of it follows the protocol. -/
theorem check_sound (rt : Runtime) (self : Nat) (h : Expect) (sp : Nat) (e : Env) :
    ∀ (t : Tree) (p : Path) (m : Mon) (w : Nat → Nat),
      check rt self h t p = true → Agree p m w e →
      accepts (spec rt self h e) (t.run sp e p.site w).1 (t.run sp e p.site w).2 m = true := by
  intro t
  induction t with
  | stuck pc =>
    intro p m w hc _
    simp [check] at hc
  | halt =>
    intro p m w hc _
    simp [check] at hc
  | ret =>
    intro p m w hc ag
    show accepts _ [] .ret m = true
    simp only [check] at hc
    have hcalm := ag.calm
    cases hm : p.mode with
    | undecided => simp [hm] at hc
    | retired =>
      simp [hm] at hc
      obtain ⟨v, hv, hne⟩ := ag.isRetired hm
      exact accepts_ret hcalm (returned_retired (ag.sent0 hc) hv hne)
    | set =>
      simp [hm] at hc
      exact accepts_ret hcalm (returned_set (ag.sent0 hc) (ag.isSet hm))
    | unset =>
      simp [hm] at hc
      obtain ⟨⟨hs, hd⟩, hst⟩ := hc
      obtain ⟨v, hv, hne⟩ := ag.isUnset hm
      obtain ⟨r, hr, hnz⟩ := ag.delivered hd
      have hstored : m.stored = true := by rw [← ag.stored]; exact hst
      exact accepts_ret hcalm
        (returned_unset hr (unset_of hv hne) (delivered_of hr hnz) hstored)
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
    have hcalm := ag.calm
    cases ev with
    | load a bytes =>
      simp only [check] at hc
      simp only [Tree.run, Event.did, Event.width]
      split at hc
      · rename_i h1
        simp only [Bool.and_eq_true, beq_iff_eq, Option.isNone_iff_eq_none] at h1
        obtain ⟨⟨ha, hb⟩, hnone⟩ := h1
        subst ha
        subst hb
        rw [show (Term.plus (.arg self) h.retired).eval sp w e =
          (spec rt self h e).self + (spec rt self h e).retired from rfl,
          accepts_cons (step_retired hcalm (ag.retired0 hnone) _)]
        exact ih _ _ _ hc (ag.readRetired hnone)
      · split at hc
        · rename_i _ h2
          simp only [Bool.and_eq_true, beq_iff_eq, Option.isNone_iff_eq_none] at h2
          obtain ⟨⟨ha, hb⟩, hnone⟩ := h2
          subst ha
          subst hb
          rw [show (Term.plus (.arg self) h.offset).eval sp w e =
            (spec rt self h e).self + (spec rt self h e).marker from rfl,
            accepts_cons (step_marker hcalm (ag.flag0 hnone) _)]
          exact ih _ _ _ hc (ag.readFlag hnone)
        · simp only [Bool.and_eq_true, Bool.or_eq_true, bne_iff_ne] at hc
          obtain ⟨⟨h8, h1⟩, hrest⟩ := hc
          have q1 : ¬ (a.eval sp w e = (spec rt self h e).self + (spec rt self h e).retired ∧
              bytes = 8 ∧ m.rv = none) := by
            intro ⟨hadr, hb, hrv⟩
            rcases h8 with (hne | hsome) | hap
            · exact hne hb
            · obtain ⟨s, hs⟩ := Option.isSome_iff_exists.mp hsome
              rw [(ag.retired s hs).2.2] at hrv
              cases hrv
            · exact apart_ne hap sp w e hadr
          have q2 : ¬ (a.eval sp w e = (spec rt self h e).self + (spec rt self h e).marker ∧
              bytes = 1 ∧ m.mv = none) := by
            intro ⟨hadr, hb, hmv⟩
            rcases h1 with (hne | hsome) | hap
            · exact hne hb
            · obtain ⟨s, hs⟩ := Option.isSome_iff_exists.mp hsome
              rw [(ag.flag s hs).2.2] at hmv
              cases hmv
            · exact apart_ne hap sp w e hadr
          rw [accepts_cons (step_load hcalm _ q1 q2)]
          exact ih _ m _ hrest (ag.next bytes)
    | store a bytes v =>
      simp only [check, Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true'] at hc
      obtain ⟨⟨⟨⟨⟨⟨ha, hb⟩, hv⟩, _⟩, hd⟩, hst⟩, hrest⟩ := hc
      subst ha
      subst hb
      subst hv
      obtain ⟨r, hr, hnz⟩ := ag.delivered hd
      have hone : (Term.lit 1).eval sp w e &&& mask 1 = (1 : W) := low_one_one
      have hdel : m.delivered = true := delivered_of hr hnz
      have hsto : m.stored = false := by rw [← ag.stored]; exact hst
      simp only [Tree.run, Event.did, Event.width, hone]
      rw [show (Term.plus (.arg self) h.offset).eval sp w e =
        (spec rt self h e).self + (spec rt self h e).marker from rfl,
        accepts_cons (step_store hcalm hsto hdel)]
      exact ih _ _ _ hrest ag.commit
    | call target args passed =>
      simp only [check] at hc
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
          obtain ⟨v, hv, hne⟩ := ag.isUnset hmode
          have hun : m.unset = true := unset_of hv hne
          have hsto : m.stored = false := by rw [← ag.stored]; exact hstored
          have hgood : (spec rt self h e).good
              ([q, Term.image subject, Term.frame at_, Term.lit 8, sr, Term.lit key,
                Term.lit 0].map fun a => a.eval sp w e)
              (passed.map fun p => (e.reg sp + BitVec.ofInt 64 p.1, p.2.1, p.2.2.eval sp w e))
              = true := by
            subst hkey
            have h1 : BitVec.ofInt 64 subject ∈ rt.subjects.map (BitVec.ofInt 64) :=
              List.mem_map.mpr ⟨subject, hsub, rfl⟩
            have h2 : (e.reg sp + BitVec.ofInt 64 at_, 8, BitVec.ofNat 64 h.payload) ∈
                passed.map fun p => (e.reg sp + BitVec.ofInt 64 p.1, p.2.1, p.2.2.eval sp w e) :=
              List.mem_map.mpr ⟨(at_, 8, .lit h.payload), mem_of_lookup hpay, rfl⟩
            simp [Spec.good, spec, Term.eval, h1, h2]
          simp only [Tree.run, Event.did, Event.width]
          rw [show rt.dispatch = (spec rt self h e).dispatch from rfl,
            accepts_cons (step_publish hcalm (ag.sent0 hsent) hsto hun hgood _)]
          exact ih _ _ _ hrest (ag.publish hsent)
        · simp at hargs
      · split at hc
        · -- The root panic, which ends the run.
          rename_i hnd hp
          have hp' : target = rt.panic := by simpa using hp
          have hnd' : target ≠ rt.dispatch := by simpa using hnd
          subst hp'
          simp only [Bool.and_eq_true, Bool.not_eq_true'] at hc
          obtain ⟨⟨⟨_, hf⟩, hst⟩, hrest⟩ := hc
          split at hrest
          · obtain ⟨r, hr, hz⟩ := ag.failed hf
            have hsto : m.stored = false := by rw [← ag.stored]; exact hst
            have hab : m.aborted = true := aborted_of hr hz hsto
            simp only [Tree.run, Event.did]
            rw [show rt.panic = (spec rt self h e).panic from rfl,
              accepts_cons (step_panic hcalm hnd' hab _ _ _)]
            simp [accepts]
          · simp at hrest
        · rename_i hnd hnp
          have hnd' : target ≠ rt.dispatch := by simpa using hnd
          have hnp' : target ≠ rt.panic := by simpa using hnp
          simp only [Bool.and_eq_true, List.contains_iff_mem] at hc
          simp only [Tree.run, Event.did, Event.width]
          rw [accepts_cons (step_other hcalm hnd' hnp' hc.1 _ _ _)]
          exact ih _ m _ hc.2 (ag.next 8)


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
    accepts (spec rt self ⟨(retired : Int), (off : Int), key, key⟩ e)
      (t.run sp e 0 fun _ => 8).1 (t.run sp e 0 fun _ => 8).2 {} = true := by
  unfold certify at h
  split at h
  · rename_i hc
    exact check_sound rt self _ sp e t {} {} _ hc (Agree.start _ e)
  · cases h

theorem sessionSysV_runs {base : Nat} {rt : Runtime} {retired off key : Nat} {code : List Nat}
    {k : HaleSession.Handler} (h : sessionSysV base rt retired off key code = some k) (e : Env) :
    accepts (spec rt 7 ⟨(retired : Int), (off : Int), key, key⟩ e)
      ((decodeSysV base rt code).run 4 e 0 fun _ => 8).1
      ((decodeSysV base rt code).run 4 e 0 fun _ => 8).2 {} = true :=
  certify_runs h 4 e

theorem sessionARM_runs {base : Nat} {rt : Runtime} {retired off key : Nat} {code : List Nat}
    {k : HaleSession.Handler} (h : sessionARM base rt retired off key code = some k) (e : Env) :
    accepts (spec rt 0 ⟨(retired : Int), (off : Int), key, key⟩ e)
      ((decodeARM base rt code).run 31 e 0 fun _ => 8).1
      ((decodeARM base rt code).run 31 e 0 fun _ => 8).2 {} = true :=
  certify_runs h 31 e

/-! ### What an accepted run is to the session model

`accepts` is stated on a run's own events. `HaleSession` is the model
the claim was proved in: a worker that holds a live receiver publishes
a reply where the ledger is unset and then stores the ledger, and
publishes nothing where it is set. `run_serves` connects the two. An
accepted run that returns, on a receiver whose retired word read as
zero and whose marker read as the model's ledger, made exactly the
publications the model's worker makes, each with the handler's
payload and key, and the model ends with the ledger set and the
receiver released. The state correspondence, marker for ledger, is a
premise. A run that halts is outside it: the model has no failed
publication. -/

/-- The monitor after a run's events, where every one is allowed. -/
def follow (c : Spec) : List Did → Mon → Option Mon
  | [], m => some m
  | d :: ds, m =>
    match m.step c d with
    | some m' => follow c ds m'
    | none => none

/-- The calls to the dispatch routine in a run: their arguments and
    the frame words they passed. -/
def publications (c : Spec) : List Did → List (List W × List (W × Nat × W))
  | [] => []
  | .call t args passed _ :: ds =>
    if t == c.dispatch then (args, passed) :: publications c ds else publications c ds
  | _ :: ds => publications c ds

theorem accepts_follow {c : Spec} :
    ∀ {ds : List Did} {m : Mon}, accepts c ds .ret m = true →
      ∃ m', follow c ds m = some m' ∧ m'.panicked = false ∧ m'.returned = true := by
  intro ds
  induction ds with
  | nil =>
    intro m h
    have h : (!m.panicked && m.returned) = true := h
    simp only [Bool.and_eq_true, Bool.not_eq_true'] at h
    exact ⟨m, rfl, h.1, h.2⟩
  | cons d ds ih =>
    intro m h
    simp only [accepts] at h
    split at h
    · rename_i m1 hs
      obtain ⟨m', hf, hp, hr⟩ := ih h
      exact ⟨m', by simp only [follow, hs]; exact hf, hp, hr⟩
    · cases h

/-- One allowed event is a publication with the handler's arguments,
    the first of the run, or it leaves the publication's record as it
    was. -/
theorem step_sent {c : Spec} {m m' : Mon} {d : Did} (h : m.step c d = some m') :
    (m.sent = none ∧ m'.sent.isSome = true ∧
      ∃ args passed, publications c [d] = [(args, passed)] ∧ c.good args passed = true) ∨
    (m'.sent = m.sent ∧ publications c [d] = []) := by
  unfold Mon.step at h
  split at h
  · cases h
  · cases d with
    | load a b v =>
      simp only at h
      refine .inr ⟨?_, rfl⟩
      split at h
      · cases h; rfl
      · split at h <;> cases h <;> rfl
    | store a b v =>
      simp only at h
      refine .inr ⟨?_, rfl⟩
      split at h
      · cases h; rfl
      · cases h
    | call t args passed r =>
      simp only at h
      split at h
      · rename_i ht
        split at h
        · rename_i hc
          cases h
          simp only [Bool.and_eq_true, Option.isNone_iff_eq_none] at hc
          refine .inl ⟨hc.1.1.1, rfl, args, passed, ?_, hc.2⟩
          simp [publications, ht]
        · cases h
      · rename_i ht
        have hne : (t == c.dispatch) = false := by simpa using ht
        refine .inr ⟨?_, by simp [publications, hne]⟩
        split at h
        · split at h
          · cases h; rfl
          · cases h
        · split at h
          · cases h; rfl
          · cases h

theorem publications_cons (c : Spec) (d : Did) (ds : List Did) :
    publications c (d :: ds) = publications c [d] ++ publications c ds := by
  cases d with
  | call t args passed r =>
    simp only [publications]
    split <;> simp
  | load a b v => simp [publications]
  | store a b v => simp [publications]

/-- A run makes no publication and leaves the record as it was, or it
    makes exactly one, the first. Each has the handler's arguments. -/
theorem follow_sent {c : Spec} :
    ∀ {ds : List Did} {m m' : Mon}, follow c ds m = some m' →
      ((publications c ds = [] ∧ m'.sent = m.sent) ∨
        (m.sent = none ∧ m'.sent.isSome = true ∧ (publications c ds).length = 1)) ∧
      ∀ p ∈ publications c ds, c.good p.1 p.2 = true := by
  intro ds
  induction ds with
  | nil =>
    intro m m' h
    simp only [follow, Option.some.injEq] at h
    subst h
    exact ⟨.inl ⟨rfl, rfl⟩, by intro p hp; cases hp⟩
  | cons d ds ih =>
    intro m m' h
    simp only [follow] at h
    split at h
    · rename_i m1 hs
      obtain ⟨rest, good⟩ := ih h
      rw [publications_cons]
      rcases step_sent hs with ⟨s0, s1, args, passed, pub, ok⟩ | ⟨same, none⟩
      · rw [pub]
        refine ⟨.inr ⟨s0, ?_, ?_⟩, ?_⟩
        · rcases rest with ⟨_, keep⟩ | ⟨fresh, _, _⟩
          · rw [keep]; exact s1
          · rw [fresh] at s1; cases s1
        · rcases rest with ⟨empty, _⟩ | ⟨fresh, _, _⟩
          · rw [empty]; rfl
          · rw [fresh] at s1; cases s1
        · intro p hp
          rcases List.mem_append.mp hp with here | later
          · have e : p = (args, passed) := by simpa using here
            subst e; exact ok
          · exact good p later
      · rw [none, List.nil_append]
        refine ⟨?_, good⟩
        rcases rest with ⟨empty, keep⟩ | ⟨fresh, has, one⟩
        · exact .inl ⟨empty, keep.trans same⟩
        · exact .inr ⟨same ▸ fresh, has, one⟩
    · cases h

/-- The session model's worker `w`, holding the receiver: it publishes,
    and then stores the ledger, which does nothing where it published
    no reply. -/
def served (h : HaleSession.Handler) (s : HaleSession.Machine) (w : Nat) : HaleSession.Machine :=
  (HaleSession.advance h (HaleSession.advance h s (.publish w)).1 (.store w)).1

/-- An accepted run that returns is the model's worker. The run's
    publications all carry the handler's arguments, and the model's
    replies grow by the handler's payload once for each. -/
theorem run_serves (h : HaleSession.Handler) {c : Spec} {ds : List Did}
    (acc : accepts c ds .ret {} = true) :
    ∃ m, follow c ds {} = some m ∧ (∀ p ∈ publications c ds, c.good p.1 p.2 = true) ∧
      ∀ (s : HaleSession.Machine) (w : Nat), s.phase = .held w →
        -- The receiver is live: its retired word, where read, was zero.
        (∀ v, m.rv = some v → v = 0) →
        -- The marker the run first read is the model's ledger.
        s.seen = (m.mv == some 1) →
        (served h s w).phase = .idle ∧ (served h s w).seen = true ∧
        (served h s w).replies = (publications c ds).map (fun _ => h.payload) ++ s.replies := by
  obtain ⟨m, hf, _, hr⟩ := accepts_follow acc
  obtain ⟨count, good⟩ := follow_sent hf
  refine ⟨m, hf, good, ?_⟩
  intro s w held live agree
  unfold Mon.returned at hr
  rcases count with ⟨empty, keep⟩ | ⟨_, has, one⟩
  · -- No publication: the marker read as set.
    have sent : m.sent = none := keep
    rw [sent] at hr
    have set : (m.mv == some 1) = true := by
      cases rv : m.rv with
      | none => simpa [rv] using hr
      | some v =>
        have z := live v rv
        subst z
        simpa [rv] using hr
    rw [set] at agree
    rw [empty]
    simp [served, HaleSession.advance, held, agree]
  · -- One publication: the marker read as unset.
    cases sent : m.sent with
    | none => rw [sent] at has; cases has
    | some r =>
      rw [sent] at hr
      simp only [Bool.and_eq_true] at hr
      have unset : (m.mv == some 1) = false := by
        have u := hr.1.1
        unfold Mon.unset at u
        cases mv : m.mv with
        | none => rw [mv] at u; cases u
        | some v =>
          rw [mv] at u
          have ne : v ≠ 1 := by simpa using u
          simpa using ne
      rw [unset] at agree
      obtain ⟨p, hp⟩ := List.length_eq_one_iff.mp one
      rw [hp]
      simp [served, HaleSession.advance, held, agree]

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
