namespace HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)
-- Bound only the number of nested activations. Branches consume
-- the already interpreted body. A failed read or a missing body
-- does not yield a numeric result.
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

abbrev Invoke := Int → List W → Storage → Option (W × Storage)

private def effect (invoke : Invoke) (s : Storage) : Did → Option (W × Storage)
  | .load a k _ => do
    guard (inside s a.toNat k)
    let v ← HaleCommand.load a.toNat k s.world.memory
    return (BitVec.ofNat 64 v,s)
  | .store a k v => do
    guard (inside s a.toNat k)
    return (0,{s with world := s.world.write a.toNat k v.toNat})
  | .call f xs [] _ => invoke f xs s
  | _ => none

-- A load in a live block can precede the constructor test. Bytes of
-- an inactive field have no initialized value in this allocation.
-- Record that site and reject any later dependence on the chosen path.
def ready (holes : List Nat) : Term → Bool
  | .read i | .result i => !(holes.contains i)
  | .plus a _ => ready holes a
  | .add a b | .mul a b | .sub a b => ready holes a && ready holes b
  | .pick _ _ a b y n => ready holes a && ready holes b && ready holes y && ready holes n
  | _ => true

theorem agree (holes : List Nat) (e e' : Env) (regs : e.reg = e'.reg)
    (extra : e.fresh = e'.fresh) (same : ∀ i, i ∉ holes → e.oracle i = e'.oracle i)
    (sp : Nat) (w : Nat → Nat) (t : Term) (h : ready holes t) :
    t.eval sp w e = t.eval sp w e' := by
  induction t <;> simp [ready] at h <;> simp only [Term.eval,regs,extra] <;> grind

private def clean (holes : List Nat) : Event → Bool
  | .load a _ => ready holes a
  | .store a _ v => ready holes a && ready holes v
  | .call _ args [] => args.all (ready holes)
  | _ => false

def drive (invoke : Invoke) :
    Tree → Env → Nat → (Nat → Nat) → Storage → List Nat → Option (W × Storage)
  | .ret v,e,_,w,s,holes => do
    guard (holes.isEmpty || ready holes v)
    return (v.eval 128 w e,s)
  | .branch c yes no,e,i,w,s,holes => do
    guard (holes.isEmpty || (ready holes c.a && ready holes c.b))
    if c.holds 128 w e then drive invoke yes e i w s holes else drive invoke no e i w s holes
  | .step ev t,e,i,w,s,holes => do
    guard (holes.isEmpty || clean holes ev)
    let act := ev.did 128 w e i
    let widths := fun j => if i = j then ev.width else w j
    match effect invoke s act with
    | some (v,s') =>
      let e := {e with oracle := fun j => if i = j then v else e.oracle j}
      drive invoke t e (i+1) widths s' holes
    | none =>
      let .load addr k _ := act | none
      guard (inside s addr.toNat k)
      drive invoke t e (i+1) widths s (i::holes)
  | _,_,_,_,_,_ => none

def execute (b : Bytes) (services : List (Int × Role)) : Nat → Invoke
  | 0,_,_,_ => none
  | depth+1,f,xs,s => do
    if let some role := services.lookup f then return ← serve s role xs
    guard (f ≥ 0)
    let signature ← typed (← openModule b) f.toNat
    guard (xs.length == signature.args.length)
    for (x,k) in xs.zip signature.args do
      guard (k == 126 || x.toNat < 2^32)
    let t ← structuralBody b f.toNat
    let e : Env := ⟨(fun i => xs[i]?.getD 0), fun _ => 0, fun _ => 0⟩
    let (x,out) ← drive (execute b services depth) t e 0 (fun _ => 8) s []
    guard (out.live == s.live && out.live.contains out.caller)
    guard (signature.wide || x.toNat < 2^32)
    return (x,out)

end HaleWasm.Trace
