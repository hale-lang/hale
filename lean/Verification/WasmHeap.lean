namespace HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)

structure Block where
  address : Nat
  size : Nat
  arena : Nat
  deriving Repr

structure Storage where
  world : HaleCommand.World := {}
  blocks : List Block := []
  live : List Nat := [16]
  next : Nat := 32
  caller : Nat := 16

def inside (s : Storage) (addr width : Nat) : Bool :=
  s.blocks.any fun b =>
    s.live.contains b.arena && b.address ≤ addr && addr+width ≤ b.address+b.size

def reserve (s : Storage) (arena size align : Nat) : Option (W × Storage) := do
  guard (s.live.contains arena && size > 0 && size < 2^32 && align == 16)
  let pos := s.next
  let next := pos + (size+15)/16*16
  guard (next ≤ 2^32)
  return (BitVec.ofNat 64 pos,{s with next, blocks := ⟨pos,size,arena⟩ :: s.blocks})

inductive Role where
  | alloc | create | release | set

private def executable (m : Module) (f : Nat) (args : List Nat) (ptr : Bool) :
    Option Unit := do
  let results := if ptr then [1,127] else [0]
  let body ← entryBody m f ([96,args.length] ++ args ++ results)
  let (n,p) ← read m.bytes body.lo
  let q ← localsEnd m.bytes p n
  guard (q < body.hi && byte m.bytes q != 0)

def roles (b : Bytes) : Option (List (Int × Role)) := do
  let m ← openModule b
  let mut roles := []
  for (name,role,types,result) in
      [("lotus_arena_alloc",Role.alloc,[127,126,126],true),
       ("lotus_arena_alloc_reusable",.alloc,[127,126,126],true),
       ("lotus_arena_create_subregion",.create,[127],true),
       ("lotus_arena_destroy",.release,[127],false),
       ("lotus_set_caller_arena",.set,[127],false)] do
    if let some k := privateIndex b (symbol name) then
      executable m k types result
      guard (!roles.any fun p => p.1 == (k : Int))
      roles := ((k : Int),role) :: roles
  return roles

def serve (s : Storage) (role : Role) (xs : List W) : Option (W × Storage) := do
  match role, xs.map BitVec.toNat with
  | .alloc, [a,n,k] => reserve s a n k
  | .create, [a] =>
    guard (s.live.contains a && s.next+16 ≤ 2^32)
    return (BitVec.ofNat 64 s.next, {s with live := s.next :: s.live, next := s.next+16})
  | .release, [a] =>
    guard (a != 16 && s.live.head? == some a && s.caller != a)
    return (0,{s with live := s.live.drop 1})
  | .set, [a] =>
    guard (s.live.contains a)
    return (0,{s with caller := a})
  | _, _ => none

end HaleWasm.Trace
