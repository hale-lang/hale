/- A small interpreter for the System V x86-64 instructions in the
   allocator's reservation path. It follows the linked bytes one
   instruction at a time and builds a tree of branch tests, returns and
   exits. Registers hold terms over the entry registers and the entry
   memory. A path that reads memory after a store, touches the stack
   pointer other than by push and pop, or meets an instruction outside
   this set ends in an exit leaf that makes no claim. -/
namespace HaleMachine

abbrev W := BitVec 64

inductive Term where
  | arg (i : Nat)
  | lit (w : W)
  | add (a b : Term)
  | sub (a b : Term)
  | and (a b : Term)
  | load (p : Term)
  | less (a b t e : Term)
  | equal (a b t e : Term)
  deriving DecidableEq, Repr

/-- `mem p` is the 64-bit word at address `p` when the entry is called.
    `ρ r` is register `r` at that moment. Comparisons are unsigned. -/
def Term.eval (mem : W → W) (ρ : Nat → W) : Term → W
  | .arg i => ρ i
  | .lit w => w
  | .add a b => a.eval mem ρ + b.eval mem ρ
  | .sub a b => a.eval mem ρ - b.eval mem ρ
  | .and a b => a.eval mem ρ &&& b.eval mem ρ
  | .load p => mem (p.eval mem ρ)
  | .less a b t e => if a.eval mem ρ < b.eval mem ρ then t.eval mem ρ else e.eval mem ρ
  | .equal a b t e => if a.eval mem ρ = b.eval mem ρ then t.eval mem ρ else e.eval mem ρ

inductive Test where
  | equal (a b : Term)
  | less (a b : Term)
  | lessEq (a b : Term)
  deriving DecidableEq, Repr

def Test.holds (mem : W → W) (ρ : Nat → W) : Test → Bool
  | .equal a b => decide (a.eval mem ρ = b.eval mem ρ)
  | .less a b => decide (a.eval mem ρ < b.eval mem ρ)
  | .lessEq a b => decide (a.eval mem ρ ≤ b.eval mem ρ)

/-- Stores are in execution order. `stuck` is a return that left the
    frame or a preserved register changed. -/
inductive Tree where
  | ret (value : Term) (stores : List (Term × Term))
  | leave (pc : Nat) (stores : List (Term × Term))
  | branch (c : Test) (yes no : Tree)
  | stuck
  deriving DecidableEq, Repr

inductive Outcome where
  | ret (value : W) (stores : List (W × W))
  | leave (pc : Nat) (stores : List (W × W))
  deriving DecidableEq, Repr

def writes (mem : W → W) (ρ : Nat → W) (ss : List (Term × Term)) : List (W × W) :=
  ss.map fun s => (s.1.eval mem ρ, s.2.eval mem ρ)

def Tree.run (mem : W → W) (ρ : Nat → W) : Tree → Option Outcome
  | .ret v ss => some (.ret (v.eval mem ρ) (writes mem ρ ss))
  | .leave pc ss => some (.leave pc (writes mem ρ ss))
  | .branch c y n => if c.holds mem ρ then y.run mem ρ else n.run mem ρ
  | .stuck => none

structure State where
  regs : List (Nat × Term) := []
  flags : Option (Term × Term) := none
  stack : List Term := []
  stores : List (Term × Term) := []

def State.get (s : State) (r : Nat) : Term := (s.regs.lookup r).getD (.arg r)
def State.put (s : State) (r : Nat) (t : Term) : State := {s with regs := (r,t) :: s.regs}
/-- Every arithmetic instruction here rewrites the flags. Dropping the
    recorded comparison is the conservative reading. -/
def State.set (s : State) (r : Nat) (t : Term) : State :=
  {s with regs := (r,t) :: s.regs, flags := none}

inductive Operand where
  | reg (r : Nat)
  | mem (address : Term)

def simm8 (d : Nat) : Term := .lit ((BitVec.ofNat 8 d).signExtend 64)

/-- ModRM with an optional SIB byte. Register-direct, [base],
    [base+disp8], [base+index] and [base+index+disp8] only. RIP-relative
    forms, scaled indexes and any use of RSP are refused. -/
def modrm (bs : List Nat) (rex : Nat) (s : State) : Option (Nat × Operand × Nat) := do
  let m ← bs[0]?
  let mode := m / 64
  let reg := m / 8 % 8 + 8 * (rex / 4 % 2)
  let rm := m % 8
  if mode == 3 then
    guard (rm + 8 * (rex % 2) != 4)
    return (reg, .reg (rm + 8 * (rex % 2)), 1)
  guard (mode == 0 || mode == 1)
  if rm == 4 then
    let sib ← bs[1]?
    let base := sib % 8 + 8 * (rex % 2)
    let index := sib / 8 % 8 + 8 * (rex / 2 % 2)
    guard (sib / 64 == 0 && index != 4 && base != 4 && (mode == 1 || sib % 8 != 5))
    let sum := Term.add (s.get base) (s.get index)
    if mode == 0 then return (reg, .mem sum, 2)
    return (reg, .mem (.add sum (simm8 (← bs[2]?))), 3)
  guard (mode == 1 || rm != 5)
  let base := rm + 8 * (rex % 2)
  if mode == 0 then return (reg, .mem (s.get base), 1)
  return (reg, .mem (.add (s.get base) (simm8 (← bs[1]?))), 2)

def le32 (code : List Nat) (p : Nat) : Option Nat := do
  return (← code[p]?) + 256 * (← code[p+1]?) + 65536 * (← code[p+2]?) + 16777216 * (← code[p+3]?)

def rel (bits d pc : Nat) : Option Nat := do
  if d < 2^(bits-1) then return pc + d
  guard (2^bits ≤ pc + d)
  return pc + d - 2^bits

/-- The unsigned and equality conditions over a recorded comparison of
    `a` with `b`. The Boolean is the sense in which the test selects. -/
def cond (cc : Nat) (flags : Option (Term × Term)) : Option (Test × Bool) := do
  let (a,b) ← flags
  match cc with
  | 2 => return (.less a b, true)
  | 3 => return (.less a b, false)
  | 4 => return (.equal a b, true)
  | 5 => return (.equal a b, false)
  | 6 => return (.lessEq a b, true)
  | 7 => return (.lessEq a b, false)
  | _ => none

def pick (c : Test) (t e : Term) : Term :=
  match c with
  | .equal a b => .equal a b t e
  | .less a b => .less a b t e
  | .lessEq a b => .less b a e t

inductive Next where
  | go (pc : Nat) (s : State)
  | fork (c : Test) (yes no : Nat) (s : State)
  | done (t : Tree)

def preserved := [3,5,12,13,14,15]

def step (code : List Nat) (pc : Nat) (s : State) : Option Next := do
  let b0 ← code[pc]?
  if b0 == 0xc3 then
    return .done (if s.stack.isEmpty && preserved.all (fun r => s.get r == .arg r)
      then .ret (s.get 0) s.stores.reverse else .stuck)
  if b0 == 0xeb then return .go (← rel 8 (← code[pc+1]?) (pc+2)) s
  if b0 == 0xe9 then return .go (← rel 32 (← le32 code (pc+1)) (pc+5)) s
  if 0x70 ≤ b0 && b0 < 0x80 then
    let (c,sense) ← cond (b0-0x70) s.flags
    let target ← rel 8 (← code[pc+1]?) (pc+2)
    return if sense then .fork c target (pc+2) s else .fork c (pc+2) target s
  if b0 == 0x0f then
    let b1 ← code[pc+1]?
    guard (0x80 ≤ b1 && b1 < 0x90)
    let (c,sense) ← cond (b1-0x80) s.flags
    let target ← rel 32 (← le32 code (pc+2)) (pc+6)
    return if sense then .fork c target (pc+6) s else .fork c (pc+6) target s
  if b0 == 0x31 then
    -- XOR EAX,EAX clears all of RAX.
    guard (code[pc+1]? == some 0xc0)
    return .go (pc+2) (s.set 0 (.lit 0))
  let rex := if 0x40 ≤ b0 && b0 < 0x50 then b0 else 0
  let p := if rex == 0 then pc else pc+1
  let op ← code[p]?
  if 0x50 ≤ op && op < 0x58 then
    let r := op-0x50 + 8*(rex%2)
    guard (r != 4)
    return .go (p+1) {s with stack := s.get r :: s.stack}
  if 0x58 ≤ op && op < 0x60 then
    let r := op-0x58 + 8*(rex%2)
    guard (r != 4)
    let v :: rest := s.stack | none
    return .go (p+1) ({s with stack := rest}.put r v)
  if 0xb8 ≤ op && op < 0xc0 then
    -- MOV r32,imm32 zero-extends and keeps the flags.
    guard (rex == 0 || rex == 0x41)
    let r := op-0xb8 + 8*(rex%2)
    guard (r != 4)
    return .go (p+5) (s.put r (.lit (BitVec.ofNat 64 (← le32 code (p+1)))))
  -- Everything below has a 64-bit operand size.
  guard (rex ≥ 0x48)
  let rest := code.drop (p+1)
  if op == 0x0f then
    let cc ← rest[0]?
    guard (0x40 ≤ cc && cc < 0x50)
    let (reg,operand,n) ← modrm (rest.drop 1) rex s
    let .reg rm := operand | none
    guard (reg != 4)
    let (c,sense) ← cond (cc-0x40) s.flags
    let v := if sense then pick c (s.get rm) (s.get reg) else pick c (s.get reg) (s.get rm)
    return .go (p+2+n) (s.put reg v)
  let (reg,operand,n) ← modrm rest rex s
  let next := p+1+n
  let digit := reg % 8
  match op, operand with
  | 0x85, .reg r =>
    -- TEST x,x compares x with zero for every condition in `cond`.
    guard (r == reg)
    return .go next {s with flags := some (s.get r,.lit 0)}
  | 0x89, .reg r =>
    guard (reg != 4)
    return .go next (s.put r (s.get reg))
  | 0x89, .mem a =>
    guard (reg != 4)
    return .go next {s with stores := (a,s.get reg) :: s.stores}
  | 0x8b, .reg r =>
    guard (reg != 4)
    return .go next (s.put reg (s.get r))
  | 0x8b, .mem a =>
    guard (reg != 4 && s.stores.isEmpty)
    return .go next (s.put reg (.load a))
  | 0x8d, .mem a =>
    guard (reg != 4)
    return .go next (s.put reg a)
  | 0x01, .reg r =>
    guard (reg != 4)
    return .go next (s.set r (.add (s.get r) (s.get reg)))
  | 0x29, .reg r =>
    guard (reg != 4)
    return .go next (s.set r (.sub (s.get r) (s.get reg)))
  | 0x21, .reg r =>
    guard (reg != 4)
    return .go next (s.set r (.and (s.get r) (s.get reg)))
  | 0x39, .reg r =>
    guard (reg != 4)
    return .go next {s with flags := some (s.get r,s.get reg)}
  | 0x3b, .reg r =>
    guard (reg != 4)
    return .go next {s with flags := some (s.get reg,s.get r)}
  | 0x3b, .mem a =>
    guard (reg != 4 && s.stores.isEmpty)
    return .go next {s with flags := some (s.get reg,.load a)}
  | 0x83, .reg r =>
    let imm := simm8 (← code[next]?)
    let x := s.get r
    match digit with
    | 0 => return .go (next+1) (s.set r (.add x imm))
    | 2 =>
      -- ADC adds the carry of the recorded comparison.
      let (a,b) ← s.flags
      return .go (next+1) (s.set r (.add (.add x imm) (.less a b (.lit 1) (.lit 0))))
    | 4 => return .go (next+1) (s.set r (.and x imm))
    | 5 => return .go (next+1) (s.set r (.sub x imm))
    | 7 => return .go (next+1) {s with flags := some (x,imm)}
    | _ => none
  | 0xff, .reg r =>
    guard (digit == 1)
    return .go next (s.set r (.sub (s.get r) (.lit 1)))
  | 0xf7, .reg r =>
    guard (digit == 3)
    return .go next (s.set r (.sub (.lit 0) (s.get r)))
  | _, _ => none

def explore (code : List Nat) : Nat → Nat → State → Tree
  | 0, pc, s => .leave pc s.stores.reverse
  | fuel+1, pc, s =>
    match step code pc s with
    | none => .leave pc s.stores.reverse
    | some (.go pc' s') => explore code fuel pc' s'
    | some (.fork c yes no s') => .branch c (explore code fuel yes s') (explore code fuel no s')
    | some (.done t) => t

/-- The reservation on the current head chunk, over machine words. -/
structure Shape where
  header : W
  used : W
  capacity : W

def sizeW (n : W) : W := if n = 0 then 1 else n
def alignW (a : W) : W := if a = 0 then 8 else a

def bumpW (k : Shape) (head used cap n a : W) : Option (W × W) :=
  let base := head + k.header
  let raw := base + used + alignW a - 1
  let off := (raw &&& (- alignW a)) - base
  let stop := off + sizeW n
  if stop ≤ cap then some (base + off, stop) else none

structure Convention where
  decode : List Nat → Tree
  arena : Nat
  size : Nat

/-- What the reservation path does from the entry state: a null arena
    returns null, a null head or a capacity miss leaves for the growth
    path with no store, and a hit returns the pointer after exactly one
    store of the new cursor. -/
def fast (abi : Convention) (k : Shape) (miss : Nat) (mem : W → W) (ρ : Nat → W) : Option Outcome :=
  let arena := ρ abi.arena
  if arena = 0 then some (.ret 0 []) else
  let head := mem arena
  if head = 0 then some (.leave miss []) else
  match bumpW k head (mem (head + k.used)) (mem (head + k.capacity)) (ρ abi.size) (ρ 2) with
  | some (p,u) => some (.ret p [(head + k.used,u)])
  | none => some (.leave miss [])

/-- The label of the first exit leaf: where the reservation path hands
    over to the growth path. -/
def Tree.exit : Tree → Option Nat
  | .leave pc _ => some pc
  | .branch _ y n => match y.exit with
    | some pc => some pc
    | none => n.exit
  | _ => none

def decode (code : List Nat) : Tree := explore code 96 0 {}

/-- The linked entry, followed instruction by instruction from every
    entry memory and register state, does what `fast` says. -/
def checked (abi : Convention) (code : List Nat) (k : Shape) : Prop :=
  ∀ mem ρ, (abi.decode code).run mem ρ = fast abi k ((abi.decode code).exit.getD 0) mem ρ

@[simp] def sysV : Convention := ⟨decode,7,6⟩
end HaleMachine
