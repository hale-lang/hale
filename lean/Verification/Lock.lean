/- Direct calls and tail transfers for the public allocator. Register
   and stack operations share the reservation interpreter. A call
   invalidates the flags and gives each volatile register a fresh word.
   No ordinary data load may use the entry memory after a call. -/
namespace HaleLock
open HaleMachine

structure Image where
  base : Nat
  core : Nat
  lock : Nat
  unlock : Nat
  code : List Nat

inductive Event (α : Type) where
  | mutex (target : Nat) (p : α)
  | core (target : Nat) (arena size align : α)
  | tail (target : Nat) (arena size align : α)
  | ret (p : α)
  | unknown
  deriving DecidableEq, Repr

inductive Trace where
  | stop (e : Event Term)
  | call (e : Event Term) (rest : Trace)
  | branch (c : Test) (yes no : Trace)

def Event.eval (m : W → W) (ρ : Nat → W) : Event Term → Event W
  | .mutex t p => .mutex t (p.eval m ρ)
  | .core t a n k => .core t (a.eval m ρ) (n.eval m ρ) (k.eval m ρ)
  | .tail t a n k => .tail t (a.eval m ρ) (n.eval m ρ) (k.eval m ρ)
  | .ret p => .ret (p.eval m ρ)
  | .unknown => .unknown

def Trace.run (m : W → W) (ρ : Nat → W) : Trace → List (Event W)
  | .stop e => [e.eval m ρ]
  | .call e t => e.eval m ρ :: t.run m ρ
  | .branch c y n => if c.holds m ρ then y.run m ρ else n.run m ρ

/-- Indices 0..15 name entry registers. 32-word block i+1 names the registers
    returned by call i, counting from zero. The stack is disjoint from
    the callees' frames, and their calling convention preserves it. -/
def clobber (s : State) (i : Nat) : State :=
  [0,1,2,6,7,8,9,10,11].foldl (fun st r => st.put r (.arg (32*(i+1)+r)))
    {s with flags := none}

inductive Move where
  | localStep (n : Next)
  | call (target : Event Term) (pc : Nat)
  | tail (target : Event Term)

/-- The only data read admitted here is CMP r/m32,imm8 with disp32,
    before the first call. Its low word is read little endian. -/
def move (im : Image) (pc calls : Nat) (s : State) : Option Move := do
  let b ← im.code[pc]?
  if b == 0xe8 || b == 0xe9 then
    let dest ← rel 32 (← le32 im.code (pc+1)) (im.base+pc+5)
    if b == 0xe9 then
      guard (s.stack.isEmpty && preserved.all (fun r => s.get r == .arg r))
      return .tail (.tail dest (s.get 7) (s.get 6) (s.get 2))
    guard (s.stack.length % 2 == 1)
    if dest == im.core then
      return .call (.core dest (s.get 7) (s.get 6) (s.get 2)) (pc+5)
    guard (dest == im.lock || dest == im.unlock)
    return .call (.mutex dest (s.get 7)) (pc+5)
  if b == 0x83 then
    let m ← im.code[pc+1]?
    guard (calls == 0 && m / 8 == 23 && m % 8 != 4)
    let disp := (BitVec.ofNat 32 (← le32 im.code (pc+2))).signExtend 64
    let addr := Term.add (s.get (m%8)) (.lit disp)
    let val := Term.and (.load addr) (.lit 0xffffffff)
    let imm := ((BitVec.ofNat 8 (← im.code[pc+6]?)).signExtend 32).zeroExtend 64
    return .localStep (.go (pc+7) {s with flags := some (val,.lit imm)})
  -- For MOV and CMP admit register operands only. LEA computes an
  -- address without accessing memory. Push and pop use the private stack.
  let p := if 0x40 ≤ b && b < 0x50 then pc+1 else pc
  let op ← im.code[p]?
  if op == 0x8b || op == 0x89 || op == 0x3b then
    guard ((← im.code[p+1]?) ≥ 192)
  return .localStep (← step im.code pc s)

def explore (im : Image) : Nat → Nat → Nat → State → Trace
  | 0, _, _, _ => .stop .unknown
  | fuel+1, pc, i, s =>
    match move im pc i s with
    | some (.localStep (.go pc' s')) => explore im fuel pc' i s'
    | some (.localStep (.fork c y n s')) =>
      .branch c (explore im fuel y i s') (explore im fuel n i s')
    | some (.localStep (.done (.ret v []))) => .stop (.ret v)
    | some (.call e pc') => .call e (explore im fuel pc' (i+1) (clobber s i))
    | some (.tail e) => .stop e
    | _ => .stop .unknown

def decode (im : Image) : Trace := explore im 96 0 0 {}

namespace Darwin
open HaleMachine.Arm

/-- BL and its target may change X0 to X17, X30 and NZCV. X18 is
    reserved. The callee cannot overwrite the live part of our frame. -/
def clobber (s : Frame) (i : Nat) : Frame :=
  let cpu := (30 :: List.range 18).foldl
    (fun st r => st.put r (.arg (32*(i+1)+r))) {s.cpu with flags := none}
  {s with cpu}

inductive Move where
  | localStep (n : HaleMachine.Arm.Next)
  | call (e : Event Term)
  | tail (e : Event Term)

def move (im : Image) (pc calls : Nat) (s : Frame) : Option Move := do
  let w ← le32 im.code pc
  let rd := w % 32
  let rn := w >>> 5 % 32
  let op := w &&& 0xffc00000
  if w >>> 26 == 5 || w >>> 26 == 37 then
    let dest ← rel 28 (w % 2^26 * 4) (im.base+pc)
    if w >>> 26 == 5 then
      let saved := [19,20,21,22,23,24,25,26,27,28,29,30]
      guard (s.depth == 0 && !s.framePointer && saved.all (fun r => s.cpu.get r == .arg r))
      return .tail (.tail dest (s.cpu.get 0) (s.cpu.get 1) (s.cpu.get 2))
    guard (s.depth % 16 == 0)
    if dest == im.core then
      return .call (.core dest (s.cpu.get 0) (s.cpu.get 1) (s.cpu.get 2))
    guard (dest == im.lock || dest == im.unlock)
    return .call (.mutex dest (s.cpu.get 0))
  -- LDR Wt, [Xn, #imm] and CBZ Wt. Register writes zero-extend.
  if op == 0xb9400000 then
    guard (calls == 0 && rn != 31)
    let addr := add (← s.read rn) (4 * (w >>> 10 % 4096))
    return .localStep (.go (← s.write rd (.and (.load addr) (.lit 0xffffffff))))
  if w &&& 0xff000000 == 0x34000000 then
    let dest ← rel 21 ((w >>> 5 % 2^19) * 4) pc
    let val := Term.and (← s.read rd) (.lit 0xffffffff)
    return .localStep (.fork (.equal val (.lit 0)) dest (pc+4))
  -- MOV Xd, Xm (ORR with XZR).
  if w &&& 0xffe0ffe0 == 0xaa0003e0 then
    return .localStep (.go (← s.write rd (← s.read (w >>> 16 % 32))))
  -- Only private frame accesses can pass through to the local step.
  guard (op != 0xf9000000 && op != 0xf9400000 && (op != 0xa9400000 || rn == 31))
  return .localStep (← HaleMachine.Arm.step w pc s)

def explore (im : Image) : Nat → Nat → Nat → Frame → Trace
  | 0, _, _, _ => .stop .unknown
  | fuel+1, pc, i, s =>
    match move im pc i s with
    | some (.localStep (.go s')) => explore im fuel (pc+4) i s'
    | some (.localStep (.fork c y n)) =>
      .branch c (explore im fuel y i s) (explore im fuel n i s)
    | some (.localStep (.done (.ret v []))) => .stop (.ret v)
    | some (.call e) => .call e (explore im fuel (pc+4) (i+1) (clobber s i))
    | some (.tail e) => .stop e
    | _ => .stop .unknown

def decode (im : Image) : Trace := explore im 96 0 0 {}
end Darwin

structure Convention where
  decode : Image → Trace
  arena : Nat
  size : Nat
  flag : W

def sysV : Convention := ⟨decode,7,6,176⟩
def darwin : Convention := ⟨Darwin.decode,0,1,200⟩

/-- Pick the null-input behavior from one execution. The theorem must
    prove that same choice for every memory and every register state.
    No other exit or extra event is admitted. -/
def returnsNull (abi : Convention) (im : Image) : Bool :=
  decide ((abi.decode im).run (fun _ => 0) (fun _ => 0) = [.ret 0])

/-- An unshared arena delegates directly. Even if the shared allocation
    fails, the prefix must include the unlock. Only a non-null result
    commits the wrapper to returning that pointer. -/
def protocol (abi : Convention) (im : Image) (zero : Bool)
    (mem : W → W) (ρ : Nat → W) (events : List (Event W)) : Prop :=
  let arena := ρ abi.arena
  let direct := [Event.tail im.core arena (ρ abi.size) (ρ 2)]
  if arena = 0 then events = (if zero then [.ret 0] else direct) else
  if mem (arena + abi.flag) &&& 0xffffffff = 0 then events = direct else
  let calls := [Event.mutex im.lock (arena + 88), .core im.core arena (ρ abi.size) (ρ 2),
    .mutex im.unlock (arena + 88)]
  if ρ 64 = 0 then events.take 3 = calls else events = calls ++ [.ret (ρ 64)]

def checked (abi : Convention) (im : Image) (zero : Bool) : Prop :=
  ∀ mem ρ, protocol abi im zero mem ρ ((abi.decode im).run mem ρ)
end HaleLock
