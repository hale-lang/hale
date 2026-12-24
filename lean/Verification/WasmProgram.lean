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

-- The command may also check the complete arguments and returned
-- value of a linked call. Keep its incoming and outgoing heaps apart.
structure Invocation where
  index : Nat
  args : List (Nat × W)
  before : Storage
  resultType : Nat
  result : W
  after : Storage

abbrev Inspector := Option (Invocation → Bool)

-- Both Wasm remainders trap at zero. Unlike signed division, the
-- signed remainder of the minimum integer by minus one is defined.
private def arithmetic (op : Nat) (xs : List W) : Option W := do
  let [x,y] := xs | none
  match op with
  | 0x81 => if y == 0 then none else some (x.srem y)
  | 0x82 => if y == 0 then none else some (x % y)
  | 0x86 => some (x <<< (y.toNat % 64))
  | 0x88 => some (x >>> (y.toNat % 64))
  | _ => none

def executeWith (b : Bytes) (services : List (Int × Role)) (inspectCall : Inspector) : Nat → Invoke
  | 0,_,_,_ => none
  | depth+1,f,xs,s => do
    if f < 0 then return (← arithmetic (-f).toNat xs,s)
    if let some role := services.lookup f then return ← serveArena s role xs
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
    let (x,out) ← driveTo (executeWith b services inspectCall depth) (fun _ v h _ => some (v,h))
      t e 0 (fun _ => 8) s []
    guard (out.live == s.live && out.live.contains out.caller)
    guard (signature.result == .word || x.toNat < 2^32)
    if let some check := inspectCall then
      let resultType := match signature.result with
        | .unit => 0
        | .ptr => 127
        | .word => 126
      guard (check ⟨f.toNat,signature.args.zip xs,s,resultType,x,out⟩)
    return (x,out)

def execute (b : Bytes) (services : List (Int × Role)) : Nat → Invoke :=
  executeWith b services none

end HaleWasm.Trace

namespace HaleWasm
open HaleCommand
open Trace (Storage Role)

private def extraCall (check : Trace.Inspector) (d : Driver) (rt : List (Int × Role)) (note : Option Nat)
    (s : Frame) (heap : Storage) (f : Nat) : Option (Frame × Storage) := do
  if note == some f then
    guard (s.world.phase == .ready && s.world.active)
    return (s,heap)
  -- Inlined calls in main can create nested scratch arenas. Use
  -- the same live stack as the callees, reserving values beyond all
  -- ordinary words for the handles in the untyped command frame.
  if check.isSome && s.world.phase == .ready then
    if let some role := rt.lookup (f : Int) then
      let a :: rest := s.stack | none
      match role with
      | .create | .set | .release =>
        let i ← if a == handle 0 then some 16 else do
          guard (a ≥ queue + 2^32 && a < queue + 2^33)
          pure (a-(queue+2^32))
        let (v,h) ← Trace.serve heap role [BitVec.ofNat 64 i]
        let next := match role with
          | .create => (queue + 2^32 + v.toNat) :: rest
          | _ => rest
        return ({s with stack := next},h)
      | _ => pure ()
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
  guard (a == handle 0 || (check.isSome && xs.contains (handle 0)))
  let rest := s.stack.drop arity
  let v ← if let some role := rt.lookup (f : Int) then do
    guard (a == handle 0)
    let .alloc := role | none
    let [size,align] := xs | none
    Trace.reserve heap 16 size align
  else do
    if check.isNone then
      guard (sig.result == .word && sig.args == List.replicate arity 127 && xs.all fun v => v < 2^32)
      Trace.execute d.module.bytes rt 128 f ((Trace.arenaTag+16) :: xs.map (BitVec.ofNat 64)) heap
    else
      guard (sig.result != .unit)
      let values ← ((a :: xs).zip sig.args).mapM fun (x,ty) => do
        if ty == 127 && x == handle 0 then return Trace.arenaTag + 16
        guard (x < (if ty == 127 then 2^32 else 2^64))
        return BitVec.ofNat 64 x
      Trace.executeWith d.module.bytes rt check 128 f values heap
  guard (v.2.live == heap.live)
  return ({s with stack := v.1.toNat :: rest},v.2)

private def advance (check : Trace.Inspector) (d : Driver) (rt : List (Int × Role)) (note : Option Nat)
    (s : Frame) (heap : Storage) (op a : Nat) : Option (Frame × Storage) := do
  if s.skip > 0 then return (← nextFrame d s op a,heap)
  if s.stack.head? == some (queue+10000) then guard (op == 26)
  if check.isSome && (op == 13 || op == 69) then
    let x :: _ := s.stack | none
    guard (x < 2^32)
  if op == 16 then return ← extraCall check d rt note s heap a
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
private def runHeap (check : Trace.Inspector) (d : Driver) (rt : List (Int × Role)) (test : TestCalls)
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
      guard (heap.live == [16])
      return ⟨← s.world.finish exitCode,log.reverse⟩
    if check.isSome && op == 0x0e then
      let (arms,last,q) ← Trace.jumpTable b (p+1)
      if s.skip > 0 then return ← runHeap check d rt test q stop s heap log fuel
      let [i] := s.stack | none
      guard (i < 2^32)
      let dst := arms[i]?.getD last
      guard (dst < s.depth)
      return ← runHeap check d rt test q stop {s with stack := [], skip := dst+1} heap log fuel
    if check.isSome && [0x1b,0x46,0x47,0x53,0x56,0x57].contains op then
      if s.skip > 0 then return ← runHeap check d rt test (p+1) stop s heap log fuel
      let x :: y :: rest := s.stack | none
      guard (x < queue && y < queue)
      let stack ← if op == 0x1b then do
          let z :: tail := rest | none
          guard (x < 2^32 && z < queue)
          pure ((if x == 0 then y else z) :: tail)
        else do
          let cond ← match op with
            | 0x46 | 0x47 => do
              guard (x < 2^32 && y < 2^32)
              pure ((x == y) == (op == 0x46))
            | 0x53 => some ((BitVec.ofNat 64 y).slt (BitVec.ofNat 64 x))
            | 0x56 => some (decide (y > x))
            | _ => some ((BitVec.ofNat 64 y).sle (BitVec.ofNat 64 x))
          pure ((if cond then 1 else 0) :: rest)
      return ← runHeap check d rt test (p+1) stop {s with stack} heap log fuel
    let (a,q) ← decodeArg b op (p+1)
    if op == 16 && s.skip == 0 then
      guard (test.failed != some a && test.count != some a)
      if d.calls.any (fun r => r.1 == a && r.2.1 == .print) then
        let addr::_ := s.stack | none
        guard (!s.world.active && s.sp ≤ addr && addr+8 ≤ d.top)
    let (u,h) ← advance check d rt test.passed s heap op a
    let next ← record d rt test.passed s u heap op a log
    runHeap check d rt test q stop u h next fuel

def inspectedProgram (b : Bytes) (names : List (List Nat × Service)) (check : Trace.Inspector) : Option Report := do
  let (d,p,stop,initial) ← prepared b [] names none
  let rt ← Trace.roles b
  let test ← testCalls d rt
  guard (d.top > 16 && d.top ≤ 2^32)
  runHeap check d rt test p stop initial {next := (d.top+15)/16*16} [] 2048

def program (b : Bytes) (names : List (List Nat × Service)) : Option Report :=
  inspectedProgram b names none

end HaleWasm
