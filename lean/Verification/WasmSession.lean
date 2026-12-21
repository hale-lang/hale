/- Match a live keyed handler with a single eight-byte payload. The
   instantiated queue is stable, stack space is available and the
   receiver flag is valid. Check the tag, route, success edge and store
   independently of the source rule. -/
namespace HaleWasm

private def expect (b : Bytes) (p : Nat) (bytes : List Nat) : Option Nat := do
  guard (matchesAt b p bytes)
  return p + bytes.length

private def nonnegative (b : Bytes) (p : Nat) : Option (Nat × Nat) := do
  let (v,q) ← read b p
  guard (byte b (q-1) < 64 && v < 2^31)
  return (v,q)

private def globalInit (b : Bytes) (p : Nat) : Nat → Option Nat
  | 0 => do
    guard (matchesAt b p [0x7f,0,0x41])
    let (v,q) ← nonnegative b (p+3)
    guard (byte b q == 0x0b)
    return v
  | n+1 => do
    guard (byte b p == 0x7f && byte b (p+2) == 0x41)
    let (_,q) ← read b (p+3)
    guard (byte b q == 0x0b)
    globalInit b (q+1) n

private def baseGlobal (b : Bytes) (i : Nat) : Option Nat := do
  let s ← findSection b 6 8 64
  let (n,p) ← read b s.lo
  guard (i < n)
  globalInit b p i

private def literalData (b : Bytes) (addr : Nat) (name : List Nat) : Option Unit := do
  let d ← findSection b 11 8 64
  let (n,p) ← read b d.lo
  let mut cursor := p
  let mut found := false
  for _ in [0:n] do
    guard (matchesAt b cursor [0,0x41])
    let (start,q) ← nonnegative b (cursor+2)
    guard (byte b q == 0x0b)
    let s ← sized b (q+1)
    cursor := s.hi
    let stop := start + (s.hi-s.lo)
    if start < addr + name.length && addr < stop then
      guard (!found && start ≤ addr && addr+name.length ≤ stop)
      guard (matchesAt b (s.lo+(addr-start)) name)
      found := true
  guard (cursor == d.hi && found)

private def keyedCall (m : Module) (p : Nat) (name ty : List Nat) : Option Nat := do
  let b := m.bytes
  guard (byte b p == 0x10)
  let (index,q) ← read b (p+1)
  guard (index == (← privateIndex b name))
  let s ← entryBody m index ty
  let (count,u) ← read b s.lo
  let first ← localsEnd b u count
  -- LLD may resolve a C ABI mismatch to an unreachable trap stub.
  guard (first+1 < s.hi && byte b first != 0)
  return q

private def replyWord (b : Bytes) (p : Nat) : Option (BitVec 64 × Nat) := do
  guard (byte b p == 0x42)
  let (v,q) ← leb b (p+1) 10
  let n := BitVec.ofNat 64 v
  return (if byte b (q-1) >= 64 then n - BitVec.ofNat 64 (2^(7*(q-p-1))) else n, q)

def sessionHandler (b : Bytes) (name subject : List Nat) (runtime : List (List Nat)) :
    Option HaleSession.Handler := do
  let [create,prior,dispatch,destroy,setter,panic] := runtime | none
  let m ← openModule b
  let f ← privateIndex b name
  let s ← entryBody m f [0x60,2,127,127,0]
  let p ← expect b s.lo [2,5,127,1,126,0x23,128,128,128,128,0,0x41,16,0x6b,0x22,2,
    0x24,128,128,128,128,0,0x20,0,0x28,2,0]
  let p ← keyedCall m p create [0x60,1,127,1,127]
  let p ← expect b p [0x21,3]
  let p ← keyedCall m p prior [0x60,0,1,127]
  -- The outer blocks are return, failure and cleanup, respectively.
  let p ← expect b p [0x21,4,2,64,2,64,2,64,0x20,0,0x29,3,24,0x50,0x45,0x0d,0,
    0x20,0,0x2d,0,4,0x0d,0,0x20,2]
  let (payload,p) ← replyWord b p
  let p ← expect b p [0x37,3,8,0x23]
  let (table,p) ← read b p
  let p ← expect b p [0x21,5,0x23]
  let (base,p) ← read b p
  guard ((← baseGlobal b base) == 0 && (← baseGlobal b table) == 1)
  let p ← expect b p [0x22,6,0x41]
  let (queue,p) ← nonnegative b p
  guard (queue%4 == 0 && queue+4 ≤ (← memorySize b))
  let p ← expect b p [0x6a,0x28,2,0,0x20,6,0x41]
  let (addr,p) ← nonnegative b p
  literalData b addr subject
  let p ← expect b p [0x6a,0x20,2,0x41,8,0x6a,0x42,8,0x20,5,0x41]
  let (_,p) ← nonnegative b p -- remote serializer is unused in a local session
  let p ← expect b p [0x6a]
  let (key,p) ← replyWord b p
  let p ← expect b p [0x42,0]
  let p ← keyedCall m p dispatch [0x60,7,127,127,127,126,127,126,126,1,127]
  let p ← expect b p [0x45,0x0d,1,0x20,0,0x41,1,0x3a,0,4,0x0b,0x20,3]
  let p ← keyedCall m p destroy [0x60,1,127,0]
  let p ← expect b p [0x20,4]
  let p ← keyedCall m p setter [0x60,1,127,0]
  let p ← expect b p [0x20,0,0x29,3,40,0x22,7,0x50,0x0d,1]
  -- Validate the structured block nesting even on the stopped path.
  let p ← expect b p [2,64,2,64,0x20,7,0x42,2,0x52,0x0d,0,0x20,0,0x29,3,96,0x50,
    0x0d,0,0x20,0,0x28,2,88,0x45,0x0d,1,0x0b,0x20,0,0x10]
  let (_,p) ← read b p
  let p ← expect b p [0x0c,2,0x0b,0x20,0,0x10]
  let (_,p) ← read b p
  let p ← expect b p [0x1a,0x0c,1,0x0b,0x41,0,0x42,0,0x23]
  let (_,p) ← read b p
  let p ← expect b p [0x41]
  let (_,p) ← nonnegative b p
  let p ← expect b p [0x6a]
  let p ← keyedCall m p panic [0x60,3,127,126,127,0]
  let p ← expect b p [0,0x0b,0x20,2,0x41,16,0x6a,0x24,128,128,128,128,0,0x0b]
  guard (p == s.hi)
  return ⟨4,payload,key⟩
end HaleWasm
