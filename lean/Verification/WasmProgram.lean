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
    guard (sig.wide && sig.args == List.replicate arity 127 && xs.all fun v => v < 2^32)
    Trace.execute d.module.bytes rt 128 f (16 :: xs.map (BitVec.ofNat 64)) heap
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

structure FailedReport where
  calls : List Mark
  diagnostics : List Diagnostic
  passes : Nat
  status : Nat

inductive Completion where
  | printed (report : Report)
  | stopped (report : FailedReport)

private def testStep (d : Driver) (rt : List (Int × Role)) (test : TestCalls)
    (s : Frame) (heap : Storage) (a : Nat) (t : TestState) :
    Option (Frame × Storage × TestState) := do
  guard (s.stack.head? != some (queue+10000))
  if test.passed == some a then
    guard (!t.failed && t.log.isEmpty && !t.nested && t.count+1 < 2^63)
    let (f,h) ← extraCall d rt test.passed s heap a
    return (f,h,{t with count := t.count+1})
  if test.failed == some a then
    guard (!t.failed && !t.nested && s.world.active && s.world.phase == .ready)
    guard (!t.log.isEmpty)
    return ({s with world := {s.world with phase := .printed}},heap,{t with failed := true})
  if test.count == some a then
    guard (!t.failed && s.world.active && s.world.phase == .ready)
    return ({s with stack := t.count :: s.stack},heap,t)
  if let some (_,role,_) := d.calls.find? (fun r => r.1 == a) then
    if role == .test then
      if s.world.phase == .ready || (t.failed && s.world.phase == .printed) then
        return ({s with stack := (if t.failed then 1 else 0)::s.stack},heap,t)
      let u ← runtimeCall d s a
      let _::rest := u.stack | none
      return ({u with stack := (if t.failed then 1 else 0)::rest},heap,t)
    if role == .subregion && s.world.active then
      let parent::rest := s.stack | none
      guard (parent == handle 0 && !t.nested && !t.failed && s.world.phase == .ready)
      return ({s with stack := innerTestArena :: rest},heap,{t with nested := true})
    if role == .destroy && t.nested then
      let value::rest := s.stack | none
      guard (value == innerTestArena)
      return ({s with stack := rest},heap,{t with nested := false})
    -- Once reporting starts the assertion stays active until the
    -- failure notice. No application call can split the diagnostics.
    if role == .destroy then guard (t.log.isEmpty || t.failed)
    if role == .print && !s.world.active then
      let p::_ := s.stack | none
      guard (s.sp ≤ p && p+8 ≤ d.top)
    if role == .print && s.world.active then
      guard (!t.failed && s.world.phase == .ready)
      let p::fmt::rest := s.stack | none
      let item ← diagnostic d s fmt p
      return ({s with stack := (queue+10000)::rest},heap,{t with log := item :: t.log})
  let (f,h) ← extraCall d rt test.passed s heap a
  return (f,h,t)

private def runHeap (d : Driver) (rt : List (Int × Role)) (test : TestCalls)
    (p stop : Nat) (s : Frame) (heap : Storage) (t : TestState) (log : List Mark) :
    Nat → Option Completion
  | 0 => none
  | fuel+1 => do
    guard (p < stop)
    let b := d.module.bytes
    let op := byte b p
    if p+1 == stop then
      guard (op == 11 && s.depth == 0 && s.skip == 0 && s.sp == d.top && !t.nested)
      let [exitCode] := s.stack | none
      if t.failed then
        guard (s.world.phase == .finished && s.world.quarantined.isNone && !s.world.active)
        guard (s.world.released+1 == s.world.arenas && s.world.observed.isNone && exitCode < 2^32)
        return .stopped ⟨log.reverse,t.log.reverse,t.count,exitCode⟩
      guard t.log.isEmpty
      return .printed ⟨← s.world.finish exitCode,log.reverse⟩
    let (a,q) ← decodeArg b op (p+1)
    let (u,h,state) ← if op == 16 && s.skip == 0 then testStep d rt test s heap a t else do
      let (u,h) ← advance d rt test.passed s heap op a
      pure (u,h,t)
    let next ← if op == 16 && (test.failed == some a || test.count == some a ||
        (s.world.active && d.calls.any fun r => r.1 == a && r.2.1 == .print)) then pure log
      else record d rt test.passed s u heap op a log
    runHeap d rt test q stop u h state next fuel

def execution (b : Bytes) (names : List (List Nat × Service)) : Option Completion := do
  let (d,p,stop,initial) ← prepared b [] names none
  let rt ← Trace.roles b
  let test ← testCalls d rt
  guard (d.top > 16 && d.top ≤ 2^32)
  runHeap d rt test p stop initial {next := (d.top+15)/16*16} {} [] 2048

def program (b : Bytes) (names : List (List Nat × Service)) : Option Report := do
  let .printed r ← execution b names | none
  return r

end HaleWasm
