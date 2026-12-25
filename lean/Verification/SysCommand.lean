/- Linux x86-64 System V. Decode instructions in the linked entry,
   including REX register extensions, ModR/M, SIB and RIP-relative data.
   Unknown instructions and reads of clobbered registers stop replay. -/
namespace HaleCommand
namespace Sys

def preserved := [3,5,12,13,14,15]

structure Operand where
  next : Nat
  reg : Nat
  rm : Nat
  direct : Bool

/-- Memory operands carry their address, register operands a register index.
    PC points at ModR/M. RIP-relative displacements include trailing immediates. -/
def operand (im : Image) (s : CPU) (pc rex tailBytes : Nat) (scale := 1) :
    Option Operand := do
  let b ← im.fetch pc 1
  let mode := b/64
  let reg := b/8%8 + rex/4%2*8
  let rm := b%8 + rex%2*8
  if mode == 3 then return ⟨pc+1,reg,rm,true⟩
  let sib := b%8 == 4
  let sibByte ← if sib then im.fetch (pc+1) 1 else some 0
  let base := if sib then sibByte%8 + rex%2*8 else rm
  let index := sibByte/8%8 + rex/2%2*8
  let absolute := mode == 0 && base%8 == 5
  let n := if mode == 1 then 1 else if mode == 2 || absolute then 4 else 0
  let endPC := pc+1+(if sib then 1 else 0)+n
  let raw ← im.fetch (endPC-n) n
  let d := if n == 0 then (0:Int) else signed raw (8*n)
  let p ← if absolute then pure (if sib then 0 else relocated (endPC+tailBytes)) else s.get base
  let mut x := 0
  if sib && index != 4 then
    let v ← s.get index
    guard (v < queue)
    x := v <<< (sibByte/64)
  let addr ← plus p ((x:Int)+d*(if n == 1 then scale else 1))
  return ⟨endPC,reg,addr,false⟩

def read (im : Image) (s : CPU) (a : Operand) (n : Nat) : Option Nat := do
  if !a.direct then return ← s.read im a.rm n
  let x ← s.get a.rm
  if n == 8 then return x
  guard (x < queue)
  return x % 2^32

def write (im : Image) (s : CPU) (a : Operand) (v : Nat) : Option CPU := do
  if a.direct then return s.put a.rm v
  s.store im (← s.get 4) a.rm 8 v

def cond (s : CPU) (cc : Nat) : Option Bool := do
  let c ← s.order
  if cc == 4 then return c == .eq
  if cc == 5 then return c != .eq
  guard (!s.equalityOnly)
  match cc with
  | 12 => return c == .lt
  | 13 => return c != .lt
  | 14 => return c != .gt
  | 15 => return c == .gt
  | _ => none

def jump (im : Image) (s : CPU) (pc n cc : Nat) : Option CPU := do
  let d := signed (← im.fetch pc n) (8*n)
  let take ← if cc == 16 then pure true else cond s cc
  return {s with pc := if take then offset (pc+n) d else pc+n}

/-- After a compare of the words `x` and `y`. JB, JAE, JBE and JA right
    behind it are run with it, on the unsigned order, which is recorded
    nowhere else. -/
def compared (im : Image) (s : CPU) (x y : Nat) : Option CPU := do
  let b ← im.fetch s.pc 1
  let ext := if b == 0x0f then (im.fetch (s.pc+1) 1).getD 0 else 0
  let (cc,at_,n) := if b/16 == 7 then (b%16,s.pc+1,1) else if ext/16 == 8 then (ext%16,s.pc+2,4) else (0,0,0)
  guard (x < queue && y < queue)
  let take ← match cc with
    | 2 => some (x < y : Bool)
    | 3 => some (y ≤ x : Bool)
    | 6 => some (x ≤ y : Bool)
    | 7 => some (y < x : Bool)
    | _ => return s
  let d := signed (← im.fetch at_ n) (8*n)
  return {s with pc := if take then offset (at_+n) d else at_+n}

def vector (im : Image) (s : CPU) (pc : Nat) : Option CPU := do
  let pre ← im.fetch pc 3
  if pre == 0x77f8c5 then return {s with pc := pc+3}
  let w ← im.fetch pc 4
  if w == 0xc057f8c5 || w == 0xc957f0c5 || w == 0xc057fcc5 || w == 0xc957f4c5 then
    return {s with pc := pc+4, vector := none, zeros := (if w >>> 24 == 0xc0 then 0 else 1,64) :: s.zeros}
  let (p,n,scale) ← if pre == 0x11f8c5 then some (pc+3,16,1)
    else if pre == 0x11fcc5 then some (pc+3,32,1)
    else if (← im.fetch pc 5) == 0x11487cf162 then some (pc+5,64,64)
    else none
  let a ← operand im s p 0 0 scale
  guard (!a.direct && (s.zeros.lookup a.reg).getD 0 ≥ n)
  let v ← s.store im (← s.get 4) a.rm n 0
  return {v with pc := a.next}

def localExec (im : Image) (s : CPU) (pc : Nat) : Option CPU := do
  if im.fetch pc 9 == some 0x25048b4864 then
    return ({s with pc := pc+9} : CPU).put 0 thread
  let rex ← im.fetch (pc+1) 1
  guard (rex ≥ 0x48 && rex ≤ 0x4f && (← im.fetch (pc+2) 1) == 0x8b)
  let a ← operand im s (pc+3) rex 0
  guard (!a.direct && a.rm == queue-2^32+im.domainSlot)
  return ({s with pc := a.next} : CPU).put a.reg 0

def storeImm (im : Image) (s : CPU) (pc rex n : Nat) : Option CPU := do
  let a ← operand im s pc rex n
  guard (!a.direct && a.reg == 0)
  let v ← im.fetch a.next n
  let s ← s.store im (← s.get 4) a.rm n v
  return {s with pc := a.next+n}

def scalar (im : Image) (s : CPU) (pc rex op : Nat) : Option CPU := do
  let wide := rex ≥ 0x48
  let n := if wide then 8 else 4
  if op ≥ 0xb8 && op ≤ 0xbf then
    let imm ← im.fetch pc n
    return ({s with pc := pc+n} : CPU).put (op-0xb8+8*(rex%2)) imm
  if op == 0xc6 then return ← storeImm im s pc rex 1
  if op == 0xc7 && !wide then return ← storeImm im s pc rex 4
  if op == 0x84 then
    -- TEST of a byte register with itself.
    let a ← operand im s pc rex 0
    guard (a.direct && a.reg == a.rm && a.rm != 4 && (rex != 0 || a.rm < 4))
    let x ← s.get a.rm <|> s.low.lookup a.rm
    guard (x < queue)
    return {s with pc := a.next, order := some (compare (signed (x%256) 8) 0), equalityOnly := false}
  let bytes := if op == 0x83 then 1 else if op == 0x81 || op == 0xc7 then 4 else 0
  let a ← operand im s pc rex bytes
  let next := a.next+bytes
  let s := {s with pc := next}
  if op == 0x8b then return s.put a.reg (← read im s a n)
  if op == 0x31 && a.direct && a.rm == a.reg then
    return ({s with order := some .eq, equalityOnly := false} : CPU).put a.reg 0
  if op == 0x85 && a.direct && a.reg == a.rm then
    let x ← read im s a n
    guard (x < 2*queue)
    return {s with order := some (if x ≥ queue then .gt else compare (signed x (8*n)) 0), equalityOnly := x ≥ queue}
  if op == 0x89 && !wide then
    -- The low half of a word. A register move clears the upper half.
    let v ← s.get a.reg
    guard (v < queue)
    if a.direct then return s.put a.rm (v % 2^32)
    return ← s.store im (← s.get 4) a.rm 4 (v % 2^32)
  if op == 0x39 || op == 0x3b then
    let x ← read im s a n
    let y ← s.get a.reg
    guard (x < queue && y < queue)
    let (x,y) := (x % 2^(8*n),y % 2^(8*n))
    let (x,y) := if op == 0x39 then (x,y) else (y,x)
    return ← compared im {s with order := some (compare (signed x (8*n)) (signed y (8*n))), equalityOnly := false} x y
  if (op == 0x83 || op == 0x81) && !wide && a.reg%8 == 7 then
    -- CMP of 32 bits with a literal: the signed order of the halves.
    let x ← read im s a 4
    let d := signed (← im.fetch a.next bytes) (8*bytes)
    return ← compared im {s with order := some (compare (signed x 32) d), equalityOnly := false} x (d % 2^32).toNat
  guard wide
  -- ADD r64,[rip+disp32] in the initial-exec TLS sequence. Only a
  -- known word may displace a symbolic base. ADD invalidates flags.
  if op == 0x03 && (← im.fetch pc 1) &&& 0xc7 == 0x05 then
    let d ← s.read im a.rm 8
    guard (d < queue)
    let v ← plus (← s.get a.reg) (signed d 64)
    return ({s with order := none} : CPU).put a.reg v
  if op == 0x63 && !a.direct then
    -- MOVSXD: an entry of a jump table.
    return s.put a.reg ((signed (← s.read im a.rm 4) 32) % queue).toNat
  if op == 0x01 && a.direct && (s.get a.reg).any (· ≥ queue) then
    -- A table's address and an entry of it.
    let x ← s.get a.rm
    guard (x < queue)
    return ← write im {s with order := none} a (← plus (← s.get a.reg) (signed x 64))
  if op == 0x03 || op == 0x2b then
    let x ← s.get a.reg
    let y ← read im s a 8
    guard (x < queue && y < queue)
    return ({s with order := none} : CPU).put a.reg
      ((if op == 0x03 then x+y else queue+x-y) % queue)
  if op == 0x8d && !a.direct then return s.put a.reg a.rm
  if op == 0x89 then return ← write im s a (← s.get a.reg)
  if bytes != 0 then
    let d := signed (← im.fetch a.next bytes) (8*bytes)
    if op == 0xc7 && a.reg == 0 then return ← write im s a (← plus 0 d)
    guard (op == 0x81 || op == 0x83)
    let x ← read im s a 8
    if a.reg == 7 then
      guard (x < queue || (x < 2*queue && d == 0))
      if x ≥ queue then return {s with order := some .gt, equalityOnly := true}
      return ← compared im {s with order := some (compare (signed x 64) d), equalityOnly := false} x (d % queue).toNat
    guard (a.reg == 0 || a.reg == 5)
    let y ← plus x (if a.reg == 0 then d else -d)
    return ← write im {s with order := none} a y
  let x ← read im s a 8
  let y ← s.get a.reg
  guard (x < queue && y < queue)
  match op with
  | 0x01 => write im {s with order := none} a ((x+y)%queue)
  | 0x29 => write im {s with order := none} a ((queue+x-y)%queue)
  | 0x09 => write im {s with order := some (compare (signed (x ||| y) 64) 0), equalityOnly := false} a (x ||| y)
  | _ => none

def step (im : Image) (s : CPU) (first : Nat) : Option CPU := do
  let sp ← s.get 4
  guard (stack-65536 ≤ sp && sp ≤ stack-8)
  let pc := s.pc
  if first == 0xe8 then
    let target := offset (pc+5) (signed (← im.fetch (pc+1) 4) 32)
    return ← CPU.call {s with pc := pc+5} im target sp 7 false (4 :: preserved)
  if first == 0xc5 || first == 0x62 then return ← vector im s pc
  if first == 0x66 then
    guard ((← im.fetch (pc+1) 1) == 0xc7)
    return ← storeImm im s (pc+2) 0 2
  if first == 0x64 then return ← localExec im s pc
  if first == 0xff then
    -- JMP of a register that holds an address of the image.
    let m ← im.fetch (pc+1) 1
    guard (m/8 == 28 && m%8 != 4)
    let p ← s.get (m%8)
    guard (relocated 0 ≤ p && p < relocated 0 + 2^32)
    return {s with pc := p - relocated 0}
  if first == 0xeb || first == 0xe9 then
    return ← jump im s (pc+1) (if first == 0xeb then 1 else 4) 16
  if first ≥ 0x70 && first ≤ 0x7f then return ← jump im s (pc+1) 1 (first%16)
  if first == 0x6a || first == 0x68 then
    -- PUSH of a literal.
    let n := if first == 0x6a then 1 else 4
    let v := ((signed (← im.fetch (pc+1) n) (8*n)) % queue).toNat
    return ← (({s with pc := pc+1+n} : CPU).put 4 (sp-8)).store im (sp-8) (sp-8) 8 v
  let rex := if first ≥ 0x40 && first ≤ 0x4f then first else 0
  let op ← if rex == 0 then some first else im.fetch (pc+1) 1
  let p := pc + (if rex == 0 then 1 else 2)
  if op ≥ 0x50 && op < 0x60 then
    let r := op%8 + 8*(rex%2)
    guard (r != 4)
    let s := {s with pc := p}
    if op < 0x58 then
      -- An unknown word is pushed to align the stack. It stays unknown.
      if (s.get r).isNone then
        return {(s.put 4 (sp-8)) with world := s.world.forget (sp-8) sp}
      return ← (s.put 4 (sp-8)).store im (sp-8) (sp-8) 8 (← s.get r)
    return (s.put r (← s.read im sp 8)).put 4 (sp+8)
  if op == 0x0f then
    let ext ← im.fetch p 1
    -- Legacy XORPS leaves upper lanes untouched. A subsequent wider
    -- store cannot consume this certificate for a zeroed XMM register.
    if rex == 0 && ext == 0x57 then
      let a ← operand im s (p+1) rex 0
      guard (a.direct && a.reg == a.rm)
      let vector := if a.reg == 0 then none else s.vector
      return {s with pc := a.next, zeros := (a.reg,16) :: s.zeros, vector}
    if rex == 0 && ext == 0x11 then
      let a ← operand im s (p+1) rex 0
      if a.reg == 0 && !a.direct then
        if let some (lo,hi) := s.vector then
          let s ← s.store im sp a.rm 8 lo
          let s ← s.store im sp (a.rm+8) 8 hi
          return {s with pc := a.next}
      guard (!a.direct && (s.zeros.lookup a.reg).getD 0 ≥ 16)
      let v ← s.store im sp a.rm 16 0
      return {v with pc := a.next}
    if ext ≥ 0x90 && ext ≤ 0x9f then
      -- SETcc of the low byte. A runtime address keeps no known word.
      let a ← operand im s (p+1) rex 0
      guard (a.direct && a.rm != 4 && (rex != 0 || a.rm < 4))
      let bit := if ← cond s (ext%16) then 1 else 0
      let x := (s.get a.rm).getD queue
      if x ≥ queue then
        return {s with pc := a.next, regs := s.regs.filter (·.1 != a.rm), low := (a.rm,bit) :: s.low}
      return ({s with pc := a.next} : CPU).put a.rm (x - x%256 + bit)
    if rex == 0 && (ext == 0x28 || ext == 0x10) then
      -- MOVAPS and MOVUPS of two known words into XMM0.
      let a ← operand im s (p+1) rex 0
      guard (!a.direct && a.reg == 0)
      let lo ← s.read im a.rm 8
      let hi ← s.read im (a.rm+8) 8
      return {s with pc := a.next, zeros := s.zeros.filter (·.1 != 0), vector := some (lo,hi)}
    if ext ≥ 0x80 && ext ≤ 0x8f then return ← jump im s (p+1) 4 (ext%16)
    guard (rex ≥ 0x48 && (ext == 0xaf || ext ≥ 0x40 && ext ≤ 0x4f))
    let a ← operand im s (p+1) rex 0
    let v ← read im s a 8
    if ext == 0xaf then
      let x ← s.get a.reg
      guard (x < queue && v < queue)
      return ({s with pc := a.next, order := none} : CPU).put a.reg (x*v % queue)
    let s := {s with pc := a.next}
    return if ← cond s (ext%16) then s.put a.reg v else s
  scalar im s p rex op

def run (im : Image) : Nat → CPU → Option Result
  | 0,_ => none
  | fuel+1,s => do
    let w ← im.fetch s.pc 1
    if w == 0xc3 then
      guard (s.read im (stack-8) 8 == some (saved 16))
      s.finish (← s.get 4) (stack-8) preserved
    else run im fuel (← step im s w)

end Sys

def sys (im : Image) (tlsOffsets : List (Nat × Nat)) (literal : Option HaleText.Text)
    (enter : Option (Nat → List (Option Nat) → Heap → Option (Option Nat × Heap)) := none)
    (checks : Nat := 0) (fuel : Nat := 1024) (data : List (Nat × Nat × Nat) := []) :=
  Sys.run im fuel
  {pc := im.start, enter, checks, data, tlsOffsets, world := {literal, memory := [⟨stack-8,8,some (saved 16)⟩]},
   regs := (4,stack-8) :: Sys.preserved.map (fun r => (r,saved r))}

end HaleCommand
