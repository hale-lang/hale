/- The structural command has one word result and no mutable receiver.
   A call consumes a checked body or a designated runtime operation.
   Exhausting either the call or instruction budget refuses the run. -/
namespace HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)

-- Invoke transports both i32 and i64 arguments in 64-bit slots. In
-- i32 slots only, bit 32 distinguishes an opaque arena from every
-- Wasm integer. Only the runtime consumes or creates these handles.
private def arenaTag : W := BitVec.ofNat 64 (2^32)

private def serveArena (s : Storage) (role : Role) (xs : List W) : Option (W × Storage) := do
  let a :: rest := xs | none
  guard (2^32 ≤ a.toNat && a.toNat < 2^33)
  let (v,h) ← serve s role ((a-arenaTag) :: rest)
  match role with
  | .create => return (arenaTag+v,h)
  | _ => return (v,h)

def execute (b : Bytes) (services : List (Int × Role)) : Nat → Invoke
  | 0,_,_,_ => none
  | depth+1,f,xs,s => do
    if let some role := services.lookup f then return ← serveArena s role xs
    guard (f ≥ 0)
    let signature ← typed (← openModule b) f.toNat
    guard (xs.length == signature.args.length)
    -- Follow the actual argument positions. A helper may take its
    -- arena after a data pointer, and a word can have any bit pattern.
    let mut arenas := []
    for (x,k) in xs.zip signature.args, i in [0:xs.length] do
      if k == 127 && x.toNat ≥ 2^32 then
        guard (x.toNat < 2^33)
        arenas := i :: arenas
    let create := services.findSome? fun (id,role) =>
      match role with
      | .create => some id.toNat
      | _ => none
    let t ← structuralBody b f.toNat arenas create
    let e : Env := ⟨(fun i => xs[i]?.getD 0), fun _ => 0, fun _ => 0⟩
    let (x,out) ← driveTo (execute b services depth) (fun _ v h _ => some (v,h))
      t e 0 (fun _ => 8) s []
    guard (out.live == s.live && out.live.contains out.caller)
    guard (signature.result == .word || x.toNat < 2^32)
    return (x,out)

end HaleWasm.Trace

namespace HaleWasm
open HaleCommand
open Trace (Storage Role)

private def extraCall (d : Driver) (rt : List (Int × Role)) (note : Option Nat)
    (s : Frame) (heap : Storage) (f : Nat) : Option (Frame × Storage) := do
  if note == some f then
    guard (s.world.phase == .ready && s.world.active)
    return (s,heap)
  if let some (_,k,_) := d.calls.find? (fun r => r.1 == f) then
    if k == .setQueue then
      let t ← runtimeCall d s f
      guard (t.world.phase == .installed && t.world.arenas == 1)
      return ({t with world := {t.world with phase := .ready}},heap)
    if k == .test && s.world.phase == .ready then
      return ({s with stack := 0 :: s.stack},heap)
    if k == .setter && s.world.active then
      let x :: rest := s.stack | none
      guard (x == handle 0 && s.world.phase == .ready)
      return ({s with stack := rest},heap)
    return (← runtimeCall d s f,heap)
  guard (s.world.phase == .ready && !s.world.active)
  let sig ← Trace.typed d.module f
  let arity := sig.args.length
  guard (s.stack.length ≥ arity)
  let a::xs := (s.stack.take arity).reverse | none
  guard (a == handle 0)
  let rest := s.stack.drop arity
  let v ← if let some role := rt.lookup (f : Int) then do
    let .alloc := role | none
    let [size,align] := xs | none
    Trace.reserve heap 16 size align
  else do
    guard (sig.result == .word && sig.args == List.replicate arity 127 && xs.all fun v => v < 2^32)
    Trace.execute d.module.bytes rt 128 f ((Trace.arenaTag+16) :: xs.map (BitVec.ofNat 64)) heap
  guard (v.2.live == [16])
  return ({s with stack := v.1.toNat :: rest},v.2)

private def advance (d : Driver) (rt : List (Int × Role)) (note : Option Nat)
    (s : Frame) (heap : Storage) (op a : Nat) : Option (Frame × Storage) := do
  if s.skip > 0 then return (← nextFrame d s op a,heap)
  if s.stack.head? == some (queue+10000) then guard (op == 26)
  if op == 16 then return ← extraCall d rt note s heap a
  if op == 54 || op == 55 then
    let v::p::rest := s.stack | none
    if p ≥ d.top then
      let k := if op == 54 then 4 else 8
      guard (Trace.inside heap (p+a) k && v < 2^(8*k))
      return ({s with stack := rest},{heap with world := heap.world.write (p+a) k v})
  if op == 40 || op == 41 then
    let p::rest := s.stack | none
    if p ≥ d.top then
      let k := if op == 40 then 4 else 8
      guard (Trace.inside heap (p+a) k)
      let v ← HaleCommand.load (p+a) k heap.world.memory
      return ({s with stack := v::rest},heap)
    -- The stack is private. Runtime-owned static bytes are opaque.
    -- Only a complete slot holding a startup handle can be read back.
    if p+a < s.sp then
      let v ← HaleCommand.load (p+a) (if op == 40 then 4 else 8) s.world.memory
      guard (v == handle 0 || v == queue)
  if [54,55,58,59].contains op then
    let v::p::_ := s.stack | none
    guard (p+a ≥ s.sp || (op == 54 && (v == handle 0 || v == queue)))
  return (← nextFrame d s op a,heap)

structure WordCall where
  target : Nat
  args : List Nat
  before : Storage
  result : BitVec 64

inductive Mark where
  | call (c : WordCall)
  | passed
  | printed

structure Report where
  output : HaleCommand.Result
  calls : List Mark

-- Only direct calls from the application command are recorded here.
-- The complete transitive evaluation already took place in advance.
private def record (d : Driver) (rt : List (Int × Role)) (note : Option Nat)
    (s t : Frame) (heap : Storage) (op a : Nat) (log : List Mark) :
    Option (List Mark) := do
  if s.skip != 0 || op != 16 then return log
  if note == some a then return .passed :: log
  if let some (_,k,_) := d.calls.find? (fun r => r.1 == a) then
    return if k == .print then .printed :: log else log
  if (rt.lookup (a : Int)).isSome then return log
  let sig ← Trace.typed d.module a
  let out :: _ := t.stack | none
  let _ :: xs := (s.stack.take sig.args.length).reverse | none
  return .call ⟨a,xs,heap,BitVec.ofNat 64 out⟩ :: log

-- The successful profile has no diagnostic path. A failure notice,
-- pass-count query or print during an assertion is a refusal.
private def runHeap (d : Driver) (rt : List (Int × Role)) (test : TestCalls)
    (p stop : Nat) (s : Frame) (heap : Storage) (log : List Mark) :
    Nat → Option Report
  | 0 => none
  | fuel+1 => do
    guard (p < stop)
    let b := d.module.bytes
    let op := byte b p
    if p+1 == stop then
      guard (op == 11 && s.depth == 0 && s.skip == 0 && s.sp == d.top)
      let [exitCode] := s.stack | none
      return ⟨← s.world.finish exitCode,log.reverse⟩
    let (a,q) ← decodeArg b op (p+1)
    if op == 16 && s.skip == 0 then
      guard (test.failed != some a && test.count != some a)
      if d.calls.any (fun r => r.1 == a && r.2.1 == .print) then
        let addr::_ := s.stack | none
        guard (!s.world.active && s.sp ≤ addr && addr+8 ≤ d.top)
    let (u,h) ← advance d rt test.passed s heap op a
    let next ← record d rt test.passed s u heap op a log
    runHeap d rt test q stop u h next fuel

def program (b : Bytes) (names : List (List Nat × Service)) : Option Report := do
  let (d,p,stop,initial) ← prepared b [] names none
  let rt ← Trace.roles b
  let test ← testCalls d rt
  guard (d.top > 16 && d.top ≤ 2^32)
  runHeap d rt test p stop initial {next := (d.top+15)/16*16} [] 2048

end HaleWasm
