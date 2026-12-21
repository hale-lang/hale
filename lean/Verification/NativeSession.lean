/- Linked entry of a keyed, flat-payload handler for a live session.
   Match the whole normal path, including the branches around the store.
   The queue pointer and successful local transport are runtime inputs.
   On failed dispatch control must transfer to root panic. -/
namespace HaleWord
structure SessionTargets where
  create : Nat
  prior : Nat
  observe : Nat
  dispatch : Nat
  destroy : Nat
  setter : Nat
  panic : Nat
  subjects : List Nat

private def armCallAt (bs : List Nat) (pc index target : Nat) : Option Unit := do
  let inst ← le32 (bs.drop (4*index))
  guard (inst >>> 26 == 0x25 && displaced (pc+4*index) (inst%2^26) 26 4 == (target : Int))

private def armAddress (bs : List Nat) (pc index reg : Nat) : Option Int := do
  let [page,add] ← wordsAt bs index 2 | none
  guard (page%32 == reg && add%1024 == reg*33)
  literalARM (pc+4*index) (page-reg) (add-reg*33)

def sessionARM (t : SessionTargets) (pc : Nat) (bs : List Nat) : Option HaleSession.Handler := do
  -- Save the receiver and child handle in callee-preserved registers.
  guard ((← wordsAt bs 0 6) == [0xd10103ff,0xa90157f6,0xa9024ff4,0xa9037bfd,0xaa0003f3,0xf9400000])
  armCallAt bs pc 6 t.create
  guard ((← le32 (bs.drop 28)) == 0xaa0003f5)
  armCallAt bs pc 8 t.prior
  -- Retired receiver and duplicate delivery both branch to cleanup.
  guard ((← wordsAt bs 9 6) == [0xaa0003f4,0xf9401268,0xb5000348,0x39402268,0x7100051f,0x540002e0])
  let _ ← armAddress bs pc 15 8
  guard ((← wordsAt bs 17 3) == [0xb9400108,0x34000068,0xaa1303e0])
  armCallAt bs pc 20 t.observe
  let [payload,store,page,load] ← wordsAt bs 21 4 | none
  guard (payload &&& 0xffe0001f == 0x52800008 && store == 0xf90007e8)
  guard (page &&& 0x9f00001f == 0x90000008 && load &&& 0xffc003ff == 0xf9400100)
  let subject ← armAddress bs pc 25 1
  guard (t.subjects.any (fun address => (address : Int) == subject))
  let _ ← armAddress bs pc 27 4
  let [arg,len,key,hi] ← wordsAt bs 29 4 | none
  guard (arg == 0x910023e2 && len == 0x52800103 && key &&& 0xffe0001f == 0x52800005 && hi == 0xd2800006)
  armCallAt bs pc 33 t.dispatch
  -- CBZ W0 goes to the panic block. Only the fallthrough stores 1.
  guard ((← wordsAt bs 34 4) == [0x340003a0,0x52800028,0x39002268,0xaa1503e0])
  armCallAt bs pc 38 t.destroy
  guard ((← le32 (bs.drop 156)) == 0xaa1403e0)
  armCallAt bs pc 40 t.setter
  -- A live receiver has no pending failure. Its branch must reach RET.
  guard ((← wordsAt bs 41 2) == [0xf9401a68,0xb4000128])
  guard ((← wordsAt bs 51 5) == [0xa9437bfd,0xa9424ff4,0xa94157f6,0x910103ff,0xd65f03c0])
  let _ ← armAddress bs pc 63 2
  guard ((← wordsAt bs 65 2) == [0xd2800000,0xd2800001])
  armCallAt bs pc 67 t.panic
  return ⟨8, BitVec.ofNat 64 ((payload >>> 5)%65536), BitVec.ofNat 64 ((key >>> 5)%65536)⟩

private def sysAt (bs : List Nat) (i : Nat) (pattern : List Nat) : Option Unit :=
  guard ((bs.drop i).take pattern.length == pattern)
private def sysRel (bs : List Nat) (pc i : Nat) : Option Int := do
  return displaced (pc+i+4) (← le32 (bs.drop i)) 32
private def sysCallAt (bs : List Nat) (pc i target : Nat) : Option Unit := do
  sysAt bs i [0xe8]
  guard ((← sysRel bs pc (i+1)) == (target : Int))

def sessionSysV (t : SessionTargets) (pc : Nat) (bs : List Nat) : Option HaleSession.Handler := do
  sysAt bs 0 [0x41,0x57,0x41,0x56,0x53,0x48,0x83,0xec,16,0x48,0x89,0xfb,0x48,0x8b,0x3f]
  sysCallAt bs pc 15 t.create
  sysAt bs 20 [0x49,0x89,0xc7]
  sysCallAt bs pc 23 t.prior
  sysAt bs 28 [0x49,0x89,0xc6,0x48,0x83,0x7b,32,0,0x75,0x5d,0x80,0x7b,8,1,0x74,0x57,0x48,0x8d,5]
  sysAt bs 51 [0x83,0x38,0,0x74,8,0x48,0x89,0xdf]
  sysCallAt bs pc 59 t.observe
  sysAt bs 64 [0x48,0xc7,0x44,0x24,8]
  let payload ← le32 (bs.drop 69)
  sysAt bs 73 [0x48,0x8b,0x3d]
  sysAt bs 80 [0x48,0xc7,4,0x24,0,0,0,0,0x48,0x8d,0x35]
  let subject ← sysRel bs pc 91
  guard (t.subjects.any (fun address => (address : Int) == subject))
  sysAt bs 95 [0x4c,0x8d,5]
  sysAt bs 102 [0x48,0x8d,0x54,0x24,8,0xb9,8,0,0,0,0x41,0xb9]
  let key ← le32 (bs.drop 114)
  sysCallAt bs pc 118 t.dispatch
  sysAt bs 123 [0x85,0xc0,0x74,0x50,0xc6,0x43,8,1,0x4c,0x89,0xff]
  sysCallAt bs pc 134 t.destroy
  sysAt bs 139 [0x4c,0x89,0xf7]
  sysCallAt bs pc 142 t.setter
  sysAt bs 147 [0x48,0x8b,0x43,0x30,0x48,0x85,0xc0,0x74,0x29]
  sysAt bs 197 [0x48,0x83,0xc4,16,0x5b,0x41,0x5e,0x41,0x5f,0xc3,0x48,0x8d,0x15]
  sysAt bs 214 [0x31,0xff,0x31,0xf6]
  sysCallAt bs pc 218 t.panic
  return ⟨8, BitVec.ofInt 64 (displaced 0 payload 32), BitVec.ofNat 64 key⟩
end HaleWord
