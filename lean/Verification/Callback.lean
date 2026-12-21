/- Successful native re-entry during a same-thread FFI call. The TLS
   slot must hold the live caller arena. The platform TLS resolver,
   stack and ABI preservation across the call are premises. Reject
   unsupported frame layouts or calls to any other destination. -/
namespace HaleWord

private def le32 (bytes : List Nat) : Option Nat :=
  match bytes with
  | a::b::c::d::_ => some (a + 256*b + 65536*c + 16777216*d)
  | _ => none

private def displaced (pc offset bits : Nat) (scale : Nat := 1) : Int :=
  (pc : Int) + (scale : Int) *
    (if offset < 2^(bits-1) then (offset : Int) else (offset : Int) - 2^bits)

-- Stop only at the complete, matching restoration sequence. The leaf
-- decoder must reach the synthetic return exactly at this boundary.
private def beforeRestore (restore : List Nat) : List Nat → Option (List Nat)
  | [] => none
  | b::bs => if (b::bs).take restore.length == restore then some []
    else (beforeRestore restore bs).map (b :: ·)

private def bytesOf (w : Nat) : List Nat :=
  [w%256, (w >>> 8)%256, (w >>> 16)%256, w >>> 24]

private def wordsAt (bs : List Nat) (start count : Nat) : Option (List Nat) :=
  (List.range count).mapM fun i => le32 (bs.drop (4*(start+i)))

-- Decode the page-relative address of the actual TLV descriptor or
-- the diagnostic name. The name is unused on a successful re-entry.
private def literalARM (pc page add : Nat) : Option Int := do
  guard (page &&& 0x9f00001f == 0x90000000 && add &&& 0xffc003ff == 0x91000000)
  let off := ((page >>> 5)%524288)*4 + ((page >>> 29)%4)
  return displaced (pc / 4096 * 4096) off 21 4096 + ((add >>> 10)%4096 : Nat)

private def lookupARM (pc tls : Nat) (bs : List Nat) : Option Nat := do
  -- Reserve a frame, resolve the descriptor, load the arena and test
  -- for null. The zero path aborts, outside the live-entry contract.
  guard ((← wordsAt bs 0 4) == [0xd10083ff,0xa9017bfd,0x910043fd,0xaa0003e8])
  let [page,add] ← wordsAt bs 4 2 | none
  guard ((← literalARM (pc+16) page add) == (tls : Int))
  guard ((← wordsAt bs 6 7) ==
    [0xf9400009,0xd63f0120,0xf9400000,0xb4000080,0xa9417bfd,0x910083ff,0xd65f03c0])
  return 13

private def armCopies (arity : Nat) (r : Regs) (saved : List Nat) :
    List Nat → Option (Regs × List Nat × Nat)
  | b::c::d::e::tail => do
    let w ← le32 [b,c,d,e]
    let dst := w%32
    if w &&& 0xffe0ffe0 == 0xaa0003e0 && saved.contains dst then
      let i := (w >>> 16)%32
      guard (i < arity)
      let (s,bs,n) ← armCopies arity ((dst,.input i)::r) saved tail
      return (s,bs,n+1)
    else return (r,b::c::d::e::tail,0)
  | _ => none

def callbackARM (arity pc lookup tls : Nat) (bs runtime : List Nat) : Option Entry := do
  guard (arity ≤ 8)
  let cost ← lookupARM lookup tls runtime
  let (saved,n,restore) ←
    if (← wordsAt bs 0 2) == [0xa9be4ff4,0xa9017bfd] then
      some ([19,20],2,[0xa9417bfd,0xa8c24ff4])
    else if (← wordsAt bs 0 3) == [0xa9bd57f6,0xa9014ff4,0xa9027bfd] then
      some ([19,20,21,22],3,[0xa9427bfd,0xa9414ff4,0xa8c357f6])
    else none
  let (r,tail,k) ← armCopies arity [] saved (bs.drop (4*n))
  let [page,add,call] ← wordsAt tail 0 3 | none
  let here := pc + 4*(k+n)
  let _ ← literalARM here page add
  guard (call >>> 26 == 0x25 && displaced (here+8) (call%67108864) 26 4 == (lookup : Int))
  let body ← beforeRestore ((restore ++ [0xd65f03c0]).flatMap bytesOf) (tail.drop 12)
  let e ← a64 r (body ++ bytesOf 0xd65f03c0)
  guard (e.trace.getLast? == some 3)
  return {e with startup := cost + n + k + 3 + restore.length}

private def lookupSysV (tls : Nat) (bs : List Nat) : Option Nat := do
  -- MOV %fs:disp32,%rax; TEST; JE abort; RET.
  guard (bs.take 5 == [0x64,0x48,0x8b,4,0x25])
  guard ((← le32 (bs.drop 5)) == tls)
  guard ((bs.drop 9).take 6 == [0x48,0x85,0xc0,0x74,1,0xc3])
  return 4

private def sysCopies (args r : Regs) (saved : List Nat) :
    List Nat → Option (Regs × List Nat × Nat)
  | rex::op::m::tail => do
    if rex >= 0x48 && rex < 0x50 && op == 0x89 && m >= 192 then
      let dst := m%8 + 8*(rex%2)
      guard (saved.contains dst)
      let value ← args.lookup ((m >>> 3)%8 + 8*((rex >>> 2)%2))
      let (s,bs,n) ← sysCopies args ((dst,value)::r) saved tail
      return (s,bs,n+1)
    else return (r,rex::op::m::tail,0)
  | _ => none

def callbackSysV (arity pc lookup tls : Nat) (bs runtime : List Nat) : Option Entry := do
  guard (arity ≤ 6)
  let cost ← lookupSysV tls runtime
  let args : Regs := [(7,.input 0),(6,.input 1),(2,.input 2),(1,.input 3),(8,.input 4),(9,.input 5)]
  let (saved,n,restore) ←
    if bs.take 1 == [0x53] then some ([3],1,[0x5b])
    else if bs.take 5 == [0x41,0x57,0x41,0x56,0x53] then
      some ([3,14,15],5,[0x5b,0x41,0x5e,0x41,0x5f])
    else none
  let (r,tail,k) ← sysCopies (args.take arity) [] saved (bs.drop n)
  guard (tail.take 3 == [0x48,0x8d,0x3d] && tail[7]? == some 0xe8)
  let offset ← le32 (tail.drop 8)
  guard (displaced (pc+n+3*k+12) offset 32 == (lookup : Int))
  let body ← beforeRestore (restore ++ [0xc3]) (tail.drop 12)
  let e ← x64With saved none r (body ++ [0xc3])
  guard (e.trace.getLast? == some 0)
  return {e with startup := cost + 2*saved.length + k + 2}

/-- The setter and the re-entry lookup resolve the same TLS slot.
    The platform TLV resolver on Apple preserves x8. -/
def setSlotARM (pc tls : Nat) (bs : List Nat) : Option Nat := do
  guard ((← wordsAt bs 0 3) == [0xa9bf7bfd,0x910003fd,0xaa0003e8])
  let [page,add] ← wordsAt bs 3 2 | none
  guard ((← literalARM (pc+12) page add) == (tls : Int))
  guard ((← wordsAt bs 5 5) == [0xf9400009,0xd63f0120,0xf9000008,0xa8c17bfd,0xd65f03c0])
  return tls

def setSlotSysV (tls : Nat) (bs : List Nat) : Option Nat := do
  guard (bs.take 5 == [0x64,0x48,0x89,0x3c,0x25])
  guard ((← le32 (bs.drop 5)) == tls && bs[9]? == some 0xc3)
  return tls

end HaleWord

namespace HaleWord

-- Single-word scratch frames. The child pointer in x0 (rax on
-- SysV) must survive the arithmetic and reach destroy unchanged.
-- Accept only the exact balanced frame, a preserved input register
-- and an arithmetic instruction writing that same saved register.
def regionARM (arity pc create release : Nat) (bs : List Nat) : Option Entry := do
  if arity == 2 then
    -- Save the two input words across creation. MUL, CMP #0, CSEL
    -- leave the returned child in x0 until its matching release.
    guard ((← wordsAt bs 0 4) == [0xa9be4ff4,0xa9017bfd,0xaa0203f3,0xaa0103f4])
    let [beginCall,mul,cmp,pick,endCall] ← wordsAt bs 4 5 | none
    guard (beginCall >>> 26 == 0x25 && endCall >>> 26 == 0x25)
    guard (displaced (pc+16) (beginCall%67108864) 26 4 == (create : Int))
    guard (displaced (pc+32) (endCall%67108864) 26 4 == (release : Int))
    guard (mul == 0x9b147e68 && cmp == 0xf100029f && pick &&& 0xffff0fff == 0x9a9f0113)
    let cond ← armCond ((pick >>> 12)%16)
    guard ((← wordsAt bs 9 4) == [0xaa1303e0,0xa9417bfd,0xa8c24ff4,0xd65f03c0])
    return ⟨.pick cond (.input 0) (.lit 0) (.mul (.input 1) (.input 0)) (.lit 0), [7,6,5], 10⟩
  guard (arity == 1)
  guard ((← wordsAt bs 0 3) == [0xa9be4ff4,0xa9017bfd,0xaa0103f3])
  let [beginCall,op,endCall] ← wordsAt bs 3 3 | none
  guard (beginCall >>> 26 == 0x25 &&
    displaced (pc+12) (beginCall%67108864) 26 4 == (create : Int))
  guard (endCall >>> 26 == 0x25 &&
    displaced (pc+20) (endCall%67108864) 26 4 == (release : Int))
  guard ((← wordsAt bs 6 4) == [0xaa1303e0,0xa9417bfd,0xa8c24ff4,0xd65f03c0])
  guard (op%32 == 19 && (op &&& 0xffe00000 == 0x8b000000 ||
    op &&& 0xffe00000 == 0xcb000000 || op &&& 0xffc00000 == 0x91000000 ||
    op &&& 0xffc00000 == 0xd1000000 || op &&& 0xffc00000 == 0xd3400000))
  -- Rename just the destination of the checked instruction for
  -- the leaf evaluator. x0 cannot occur as a source.
  let e ← a64 [(19,.input 0)] (bytesOf (op-19) ++ bytesOf 0xd65f03c0)
  return {e with startup := 8}

def regionSysV (arity pc create release : Nat) (bs : List Nat) : Option Entry := do
  if arity == 2 then
    -- Save rate in RBX and count in R14. The arithmetic only touches
    -- these registers and R15. Move the child from RAX into RDI.
    guard (bs.take 12 == [0x41,0x57,0x41,0x56,0x53,0x48,0x89,0xd3,0x49,0x89,0xf6,0xe8])
    guard (displaced (pc+16) (← le32 (bs.drop 12)) 32 == (create : Int))
    guard ((bs.drop 16).take 10 == [0x49,0x0f,0xaf,0xde,0x45,0x31,0xff,0x4d,0x85,0xf6])
    -- CMOVcc R15,RBX and MOV RDI,RAX appear in either order. MOV
    -- leaves the flags and both CMOV operands alone.
    let (cc,select) ← match (bs.drop 26).take 7 with
      | [0x4c,0x0f,cc,0xfb,0x48,0x89,0xc7] => some (cc,18)
      | [0x48,0x89,0xc7,0x4c,0x0f,cc,0xfb] => some (cc,15)
      | _ => none
    let cond ← sysCond cc
    guard (bs[33]? == some 0xe8)
    guard (displaced (pc+38) (← le32 (bs.drop 34)) 32 == (release : Int))
    guard ((bs.drop 38).take 9 == [0x4c,0x89,0xf8,0x5b,0x41,0x5e,0x41,0x5f,0xc3])
    return ⟨.pick cond (.input 0) (.lit 0) (.mul (.input 1) (.input 0)) (.lit 0), [select,21,24,28], 13⟩
  guard (arity == 1)
  guard (bs.take 5 == [0x53,0x48,0x89,0xf3,0xe8])
  guard (displaced (pc+9) (← le32 (bs.drop 5)) 32 == (create : Int))
  -- LEA RBX,[RBX+RBX*k] and MOV RDI,RAX appear in either order.
  let sib ← match (bs.drop 9).take 7 with
    | [0x48,0x8d,0x1c,sib,0x48,0x89,0xc7] => some sib
    | [0x48,0x89,0xc7,0x48,0x8d,0x1c,sib] => some sib
    | _ => none
  guard (sib%64 == 0x1b && bs[16]? == some 0xe8)
  guard (displaced (pc+21) (← le32 (bs.drop 17)) 32 == (release : Int))
  guard ((bs.drop 21).take 5 == [0x48,0x89,0xd8,0x5b,0xc3])
  let e ← x64 [(3,.input 0)] [0x48,0x8d,0x04,sib,0xc3]
  return {e with startup := 7}
end HaleWord
