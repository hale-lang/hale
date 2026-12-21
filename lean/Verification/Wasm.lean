/-! Structural projection of validated Wasm32 bytes. This intentionally
    recognizes a small subset, with just one function import (env.notify),
    ordinary single-memory memargs and no proposals. Unsupported reachable
    code fails. No trust in symbol or debug information. These definitions
    are the specification of the graph, not a proof of the Wasm spec. -/
namespace HaleWasm

structure Bytes where
  size : Nat
  data : Nat  -- little endian, with a high 0x01 sentinel

def byte (b : Bytes) (p : Nat) : Nat :=
  if p < b.size then (b.data >>> (p * 8)) % 256 else 256

/-- LEB128 for indices and sizes. For i32.const only the end is used. -/
def leb (b : Bytes) (p : Nat) : Nat → Option (Nat × Nat)
  | 0 => none
  | fuel + 1 => do
    let x := byte b p
    if x < 128 then return (x, p+1)
    guard (x < 256)
    let (y,q) ← leb b (p+1) fuel
    return (x - 128 + 128*y, q)

def read (b : Bytes) (p : Nat) := leb b p 5

structure Span where
  lo : Nat
  hi : Nat
deriving DecidableEq, Repr

def sized (b : Bytes) (p : Nat) : Option Span := do
  let (n,q) ← read b p
  guard (q+n ≤ b.size)
  return ⟨q,q+n⟩

def matchesAt (b : Bytes) (p : Nat) : List Nat → Bool
  | [] => true
  | x :: xs => byte b p == x && matchesAt b (p+1) xs

def findSection (b : Bytes) (id p : Nat) : Nat → Option Span
  | 0 => none
  | fuel + 1 => do
    let s ← sized b (p+1)
    if byte b p == id then return s
    findSection b id s.hi fuel

def findExport (b : Bytes) (name : List Nat) (p : Nat) : Nat → Option Nat
  | 0 => none
  | n + 1 => do
    let s ← sized b p
    let (i,q) ← read b (s.hi+1)
    if s.hi == s.lo + name.length && matchesAt b s.lo name then
      guard (byte b s.hi == 0)
      return i
    findExport b name q n

def codeBodies (b : Bytes) (p stop : Nat) : Nat → Option (List Span)
  | 0 => do
    guard (p == stop)
    return []
  | n + 1 => do
    let s ← sized b p
    return s :: (← codeBodies b s.hi stop n)

/-- The single import occupies function index zero. -/
structure Image where
  bytes : Bytes
  entry : Nat
  bodies : List Span

def load (b : Bytes) (name : List Nat) : Option Image := do
  guard (b.data >>> (8*b.size) == 1)
  guard (matchesAt b 0 [0,97,115,109,1,0,0,0])
  let i ← findSection b 2 8 32
  guard (i.hi == i.lo + 14)
  -- One env.notify, kind func, type index 1.
  guard (matchesAt b i.lo [1,3,101,110,118,6,110,111,116,105,102,121,0,1])
  let e ← findSection b 7 8 32
  let (n,p) ← read b e.lo
  let entry ← findExport b name p n
  let code ← findSection b 10 8 32
  let (k,q) ← read b code.lo
  let bodies ← codeBodies b q code.hi k
  return ⟨b,entry,bodies⟩

def localsEnd (b : Bytes) (p : Nat) : Nat → Option Nat
  | 0 => some p
  | n + 1 => do
    let (_,q) ← read b p
    guard (byte b q == 127 || byte b q == 126)
    localsEnd b (q+1) n

/-- Read every instruction, even after branches. Only a direct call can
    leave a function in this fragment. The two permitted memarg fields
    are alignment and offset. Reject flags for multiple memories. -/
def scan (b : Bytes) (p stop : Nat) : Nat → Option (List Nat)
  | 0 => none
  | fuel + 1 => do
    guard (p < stop)
    let op := byte b p
    if p+1 == stop then
      guard (op == 0x0b)
      return []
    if op == 0x10 then
      let (callee,q) ← read b (p+1)
      return callee :: (← scan b q stop fuel)
    if [0x0b,0x4b,0x6a,0xad,0xa0].contains op then
      scan b (p+1) stop fuel
    else if op == 0x02 then
      guard (byte b (p+1) == 0x40)
      scan b (p+2) stop fuel
    else if [0x0d,0x20,0x21,0x22,0x41].contains op then
      let (_,q) ← read b (p+1)
      scan b q stop fuel
    else if [0x28,0x2d,0x36,0x37,0x3a].contains op then
      let (align,q) ← read b (p+1)
      guard (align ≤ 3)
      let (_,r) ← read b q
      scan b r stop fuel
    else none

def calls (img : Image) (i : Nat) : Option (List Nat) := do
  guard (i > 0)
  let s ← img.bodies[i-1]?
  let (n,p) ← read img.bytes s.lo
  let q ← localsEnd img.bytes p n
  scan img.bytes q s.hi (s.hi - q)

/-- A finite path to an import OR to code we cannot classify. -/
inductive Exposed (img : Image) : Nat → Prop
  | unknown {i} : calls img i = none → Exposed img i
  | host {i js} : calls img i = some js → 0 ∈ js → Exposed img i
  | via {i js j} : calls img i = some js → j ∈ js → Exposed img j → Exposed img i

end HaleWasm
