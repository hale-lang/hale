/- The Wasm allocator wrapper has a public (i32,i64,i64) ABI. Its
   private core consumes three i32s. Interpret a validated module with
   one unshared memory and a stable, readable arena sharing flag. -/
namespace HaleWasm.Allocator

structure Body where
  code : Bytes
  core : Nat

private def name (s : String) := s.toList.map Char.toNat

def project (b : Bytes) : Option Body := do
  let m ← openModule b
  let _ ← memorySize b
  let f ← privateIndex b (name "lotus_arena_alloc")
  let g ← privateIndex b (name "lotus_arena_alloc_nolock")
  guard (f != g)
  let wrapper ← entryBody m f [0x60,3,127,126,126,1,127]
  let _ ← entryBody m g [0x60,3,127,127,127,1,127]
  let n := wrapper.hi - wrapper.lo
  guard (n ≤ 512)
  return ⟨⟨n, (b.data >>> (8*wrapper.lo)) % (2^(8*n))⟩, g⟩

abbrev W := BitVec 32
structure Input where
  arena : W
  size : BitVec 64
  alignment : BitVec 64
  mem : Nat → W
  result : W

inductive Term where
  | arena | size | alignment | result
  | load (base : Term) (offset : Nat)
  | eqz (x : Term)
  deriving DecidableEq, Repr

def Term.eval (i : Input) : Term → W
  | .arena => i.arena
  | .size => i.size.truncate 32
  | .alignment => i.alignment.truncate 32
  | .result => i.result
  | .load a d => i.mem ((a.eval i).toNat + d)
  | .eqz a => if a.eval i = 0 then 1 else 0

inductive Value where
  | word (v : Term)
  | wide (low : Term)

inductive Event where
  | read (address : Nat)
  | call (a n k : W)
  | ret (v : W)
  | unknown
  deriving DecidableEq, Repr

inductive Trace where
  | read (base : Term) (offset : Nat) (rest : Trace)
  | unknown
  | ret (v : Term)
  | call (a n k : Term) (rest : Trace)
  | branch (v : Term) (taken fall : Trace)

def Trace.run (i : Input) : Trace → List Event
  | .read a d t => .read ((a.eval i).toNat + d) :: t.run i
  | .unknown => [.unknown]
  | .ret v => [.ret (v.eval i)]
  | .call a n k t => .call (a.eval i) (n.eval i) (k.eval i) :: t.run i
  | .branch v t f => if v.eval i = 0 then f.run i else t.run i

/-- Find the end of a void block by decoding instruction boundaries,
    including LEB immediates and nested blocks in the skipped arm. -/
def blockEnd (b : Bytes) (p depth : Nat) : Nat → Option Nat
  | 0 => none
  | fuel+1 => do
    match byte b p with
    | 0x0b => if depth == 0 then return p+1 else blockEnd b (p+1) (depth-1) fuel
    | 0x02 =>
      guard (byte b (p+1) == 0x40)
      blockEnd b (p+2) (depth+1) fuel
    | 0x20 | 0x21 | 0x22 | 0x10 | 0x41 | 0x0d | 0x0c =>
      blockEnd b (← read b (p+1)).2 depth fuel
    | 0x28 =>
      let (_,q) ← read b (p+1)
      blockEnd b (← read b q).2 depth fuel
    | 0x00 | 0x01 | 0x0f | 0x45 | 0xa7 => blockEnd b (p+1) depth fuel
    | _ => none

structure State where
  pc : Nat
  locals : List Value := [.word .arena,.wide .size,.wide .alignment]
  stack : List Value := []
  ends : List Nat := []
  called : Bool := false

inductive Next where
  | read (base : Term) (offset : Nat) (s : State)
  | go (s : State)
  | call (a n k : Term) (s : State)
  | fork (v : Term) (taken fall : State)
  | ret (v : Term)

def step (body : Body) (s : State) : Option Next := do
  let b := body.code
  let p := s.pc + 1
  match byte b s.pc with
  | 0x01 => return .go {s with pc := p}
  | 0x02 =>
    guard (s.stack.isEmpty && byte b p == 0x40)
    let stop ← blockEnd b (p+1) 0 512
    return .go {s with pc := p+1, ends := stop :: s.ends}
  | 0x0b =>
    if let endPC :: rest := s.ends then
      guard (p == endPC && s.stack.isEmpty)
      return .go {s with pc := p, ends := rest}
    let [.word v] := s.stack | none
    guard (p == b.size)
    return .ret v
  | 0x0f =>
    let [.word v] := s.stack | none
    return .ret v
  | 0x0c | 0x0d =>
    let (d,q) ← read b p
    let target ← s.ends[d]?
    let taken := {s with pc := target, ends := s.ends.drop (d+1), stack := []}
    if byte b s.pc == 0x0c then
      guard s.stack.isEmpty
      return .go taken
    let [.word v] := s.stack | none
    return .fork v taken {s with pc := q, stack := []}
  | 0x20 =>
    let (k,q) ← read b p
    let v ← s.locals[k]?
    return .go {s with pc := q, stack := v :: s.stack}
  | 0x21 | 0x22 =>
    let (k,q) ← read b p
    let v :: xs := s.stack | none
    let old ← s.locals[k]?
    match old, v with
    | .wide _, .wide _ | .word _, .word _ =>
      let stack := if byte b s.pc == 0x21 then xs else s.stack
      return .go {s with pc := q, locals := s.locals.set k v, stack}
    | _, _ => none
  | 0x28 =>
    let (a,q) ← read b p
    let (d,r) ← read b q
    guard (a ≤ 2 && !s.called)
    let .word base :: xs := s.stack | none
    return .read base d {s with pc := r, stack := .word (.load base d) :: xs}
  | 0x45 =>
    let .word v :: xs := s.stack | none
    return .go {s with pc := p, stack := .word (.eqz v) :: xs}
  | 0xa7 =>
    let .wide low :: xs := s.stack | none
    return .go {s with pc := p, stack := .word low :: xs}
  | 0x10 =>
    let (f,q) ← read b p
    guard (f == body.core && !s.called)
    let .word k :: .word n :: .word a :: xs := s.stack | none
    return .call a n k {s with pc := q, called := true, stack := .word .result :: xs}
  | _ => none

def follow (body : Body) : Nat → State → Trace
  | 0, _ => .unknown
  | fuel+1, s =>
    match step body s with
    | some (.read base d next) => .read base d (follow body fuel next)
    | some (.go next) => follow body fuel next
    | some (.call a n k next) => .call a n k (follow body fuel next)
    | some (.fork v t f) => .branch v (follow body fuel t) (follow body fuel f)
    | some (.ret v) => .ret v
    | none => .unknown

def decode (body : Body) : Trace :=
  match read body.code 0 with
  | some (0,p) => follow body 96 {pc := p}
  | _ => .unknown

/-- On a shared arena with a null allocation result the failure
    handler remains open. Even there the core call is required. -/
def protocol (i : Input) (events : List Event) : Prop :=
  let call := Event.call i.arena (i.size.truncate 32) (i.alignment.truncate 32)
  if i.arena = 0 then events = [call,.ret i.result] else
  let flag := Event.read (i.arena.toNat + 76)
  if i.mem (i.arena.toNat + 76) ≠ 0 ∧ i.result = 0 then
    events.take 2 = [flag, call]
  else events = [flag,call,.ret i.result]

def checked (b : Bytes) : Prop :=
  ∃ body, project b = some body ∧ ∀ i, protocol i ((decode body).run i)
end HaleWasm.Allocator
