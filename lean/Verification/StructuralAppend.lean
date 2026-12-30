/- Forward guards over an immutable chain. Execute both successors up
   to the actual join. Only the last pointer argument may be reassigned
   among the parameters. Non-argument locals die at each join. A later
   local.get must be dominated by a new definition in that region. -/
namespace HaleWasm.Trace
open HaleTrace

private structure Segment where
  skip : Machine
  test : Test
  events : List Event := []
  defined : List Nat := []

private abbrev Guarded := List (Test × List Event × Term)

private def guarded (b : Bytes) (stop link : Nat) :
    Nat → Machine → Option Segment → Option Guarded
  | 0,_,_ => none
  | fuel+1,s,region => do
    if let some r := region then
      guard (s.pc ≤ r.skip.pc)
      if s.pc == r.skip.pc then
        guard (s.labels == r.skip.labels && s.stack.isEmpty && s.frame.isEmpty &&
          s.sp == 0 && s.bytes.isEmpty)
        let .ptr v ← s.locals[link]? | none
        return (r.test,r.events.reverse,v) :: (← guarded b stop link fuel r.skip none)
    let op := byte b s.pc
    let mut live := region
    if op == 0x20 || op == 0x21 || op == 0x22 then
      let (j,_) ← read b (s.pc+1)
      if op == 0x20 then
        guard (j ≤ link || region.any (·.defined.contains j))
      else
        let some r := region | none
        guard (j ≥ link)
        live := some {r with defined := j :: r.defined}
    match ← step b stop [] s with
    | .go t => guarded b stop link fuel t live
    | .emit e t =>
      let some r := live | none
      guarded b stop link fuel t (some {r with events := e :: r.events})
    | .fork c y n =>
      guard (region.isNone && y.pc > n.pc && y.stack.isEmpty && n.stack.isEmpty)
      guarded b stop link fuel n (some {skip := y, test := c})
    | .ret v =>
      guard (region.isNone && v == .arg link)
      return []
    | _ => none

private def regions (m : Module) (f : Nat) (create : Option Nat) : Option Guarded := do
  let k ← typed m f
  guard (k.args == [127,126,126,127] && k.result == .ptr)
  let body ← m.bodies[f-m.imported]?
  let s ← start m.bytes body k.args
  guarded m.bytes body.hi 3 512 {s with
    structural := true, result := k.result,
    arenaCreate := create, locals := s.locals.set 0 (.arena (.arg 0))} none

end HaleWasm.Trace

namespace HaleWasm.Heap.Spine.Append
open HaleTrace hiding W
open HaleWord (W)

-- One retained straight-line helper, or one branch of an accumulator.
-- A returned reference must be the current chain, including every call
-- and every field written since entry. Copying retires the local blocks.
private structure Build where
  frame : Frame
  current : Term
  size : Nat := 0

private def build (c : Code) (tag : Nat) (spans : List (Int × Nat))
    (s : Build) (ev : Event) : Option Build := do
  let f := s.frame
  let site := f.sites.length
  let add := fun (t : Frame) (v : Option Cell) => {t with sites := t.sites ++ [v]}
  let extend := fun (t : Frame) (n : Nat) =>
    Build.mk (add t (some .held)) (.result site) (s.size+n)
  match ev with
  | .store a k v =>
    if let some .held := f.get v then guard (v == s.current)
    return {s with frame := add (← put f a k v) none}
  | .call id args [] =>
    if let some n := spans.lookup id then
      let [a,d,x] := args | none
      let some .arena := f.get a | none
      guard (f.writes.isEmpty && x == s.current && (← scalar f d) == .arg 1)
      return extend f n
    if some id == c.copy.map Int.ofNat then
      let [x,a] := args | none
      let some .arena := f.get a | none
      if x == s.current then
        guard f.writes.isEmpty
        return extend f 0
      let row ← inspect c.output f (← f.get x)
      let some .held := row.link | none
      guard (row.tag == tag && row.fields == [some (.arg 1),none] && f.writes.length == 4)
      let sites := f.sites.map fun v => match v with
        | some (.block ..) => none
        | _ => v
      return extend {f with sites, writes := []} 1
    guard (c.roles.lookup id).isSome
    let (v,t) ← call c f id args
    return {s with frame := add t v}
  | _ => none

private def finish (s : Build) (v : Term) : Option Nat := do
  guard (!s.frame.live && s.frame.writes.isEmpty && v == s.current)
  return s.size

private def straight (c : Code) (tag : Nat) (spans : List (Int × Nat)) :
    Tree → Build → Option Nat
  | .step e rest, s => do straight c tag spans rest (← build c tag spans s e)
  | .ret v, s => finish s v
  | _,_ => none

abbrev Steps := List (Test × Nat)

-- Resolve each direct call bottom-up. Only previously checked callees
-- with the same distance operand, tag, link and copier can be reused.
def read (b : Bytes) (e : Entry) (id tag : Nat) (names : List (List Nat)) : Option Steps := do
  let m ← openModule b
  let roles ← Trace.roles b
  let copier ← privateIndex b e.copier
  let _ ← entryBody m copier [96,2,127,127,1,127]
  guard ((roles.lookup (copier : Int)).isNone && copier != id &&
    (roles.lookup (id : Int)).isNone && e.output[tag]? == some [false,true])
  let c : Code := ⟨id,some copier,roles,e.output⟩
  let create := roles.findSome? fun (i,r) => match r with
    | .create => some i.toNat
    | _ => none
  let mut spans : List (Int × Nat) := []
  for name in names do
    let f ← privateIndex b name
    guard (f != copier && f != id && (roles.lookup (f : Int)).isNone && (spans.lookup (f : Int)).isNone)
    let _ ← entryBody m f [96,3,127,126,127,1,127]
    let t ← Trace.structuralBody b f [0] create
    let s : Build := ⟨{args := [.arena,.scalar (.arg 1),.held]}, .arg 2,0⟩
    let n ← straight c tag spans t s
    spans := (f,n) :: spans
  let frame : Frame := {args := [.arena,.scalar (.arg 0),.scalar (.arg 1),.held]}
  let parts ← Trace.regions m id create
  parts.mapM fun (guarded,events,v) => do
    let t ← test frame guarded
    let final ← events.foldlM (build c tag spans) ⟨frame,.arg 3,0⟩
    return (t,← finish final v)

def count (n d : W) : Steps → Nat
  | [] => 0
  | (t,k) :: more =>
    (if t.holds 128 (fun _ => 8) (environment [n,d]) then 0 else k) + count n d more

def rows (tag : Nat) (d : W) (x : Image) : Nat → Image
  | 0 => x
  | n+1 => .node tag [.word d, .ref (rows tag d x n)]

theorem rows_add (tag : Nat) (d : W) (x : Image) (n m : Nat) :
    rows tag d x (n+m) = rows tag d (rows tag d x n) m := by
  induction m with
  | zero => rfl
  | succ m ih => exact congrArg (fun y => Image.node tag [.word d,.ref y]) ih

end HaleWasm.Heap.Spine.Append
