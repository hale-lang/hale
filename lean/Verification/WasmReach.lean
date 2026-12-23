namespace HaleWasm.Trace.Dispatch
open HaleCommand

-- Keep the command frame and allocation log distinct. In this profile
-- every pointer, including every opaque runtime handle, fits in i32.
-- The schedule begins just above the shadow stack and requires enough
-- successful memory growth. No static or boot slot supplies a user read.
structure Arrival where
  frame : Frame
  heap : Storage
  top : Nat
  bus : Option Nat := none
  branches : List Nat := []

private def runtimeRoles (m : Module) : Option Calls :=
  calls m [(symbol "lotus_unwind_set_head",[127],false),
    (symbol "lotus_unwind_push",[127,127,127],false),
    (symbol "lotus_caller_arena_or_global",[],true),
    (symbol "lotus_arena_alloc",[127,126,126],true)]

private def startCall (d : Driver) (roles : Calls) (s : Arrival) (f : Nat) :
    Option Arrival := do
  let t := s.frame
  let h := s.heap
  if let some role := roles.lookup f then
    guard (role.args.length ≤ t.stack.length)
    let xs := (t.stack.take role.args.length).reverse
    let rest := t.stack.drop role.args.length
    let matchesRole := fun n => privateIndex d.module.bytes (symbol n) == some f
    if matchesRole "lotus_arena_alloc" then
      let [a,n,k] := xs | none
      let (p,u) ← reserve h a n k
      return {s with frame := {t with stack := p.toNat :: rest}, heap := u}
    if matchesRole "lotus_caller_arena_or_global" then
      guard (h.live.contains h.caller)
      return {s with frame := {t with stack := h.caller :: rest}}
    -- Registering teardown callbacks must not invoke them or change
    -- application memory on this normal prefix.
    guard (matchesRole "lotus_unwind_set_head" || matchesRole "lotus_unwind_push")
    return {s with frame := {t with stack := rest}}
  let some (_,kind,n) := d.calls.find? (fun r => r.1 == f) | none
  guard (n ≤ t.stack.length)
  let args := (t.stack.take n).reverse
  let rest := t.stack.drop n
  match kind,args with
  | .env, _ => return {s with frame := ← runtimeCall d t f}
  | .create, [_] =>
    let (world,_) ← HaleCommand.service t.world 4 .create args
    guard (h.next+16 ≤ 2^32)
    return {s with
      frame := {t with world, stack := h.next :: rest}
      heap := {h with live := h.next :: h.live, next := h.next+16}}
  | .makeQueue, [] =>
    let (world,_) ← HaleCommand.service t.world 4 .makeQueue []
    guard (h.next+16 ≤ 2^32 && s.bus.isNone)
    return {s with
      frame := {t with world, stack := h.next :: rest}
      heap := {h with next := h.next+16}, bus := some h.next}
  | .setQueue, [p] =>
    guard (s.bus == some p)
    let (world,_) ← HaleCommand.service t.world 4 .setQueue [queue]
    return {s with frame := {t with world := {world with phase := .ready}, stack := rest}}
  | .subregion, [a] =>
    let (p,u) ← serve h .create [BitVec.ofNat 64 a]
    return {s with frame := {t with stack := p.toNat :: rest}, heap := u}
  | .setter, [a] =>
    let (_,u) ← serve h .set [BitVec.ofNat 64 a]
    return {s with frame := {t with stack := rest}, heap := u}
  | .zero, [p,x,k] =>
    if p < d.top then return {s with frame := ← runtimeCall d t f}
    guard (x == 0 && inside h p k)
    return {s with
      frame := {t with stack := p :: rest}
      heap := {h with world := h.world.write p k 0}}
  | _,_ => none

private def advanceStart (d : Driver) (roles : Calls) (s : Arrival) (op a : Nat) :
    Option Arrival := do
  let t := s.frame
  let h := s.heap
  if t.skip > 0 then return {s with frame := ← nextFrame d t op a}
  if op == 16 then return ← startCall d roles s a
  if op == 35 && a > 1 then
    let g ← baseGlobal d.module.bytes a
    return {s with frame := {t with stack := g :: t.stack}}
  if op == 40 || op == 41 then
    let p :: rest := t.stack | none
    let k := if op == 40 then 4 else 8
    if p ≥ d.top then
      guard (inside h (p+a) k)
      let x ← HaleCommand.load (p+a) k h.world.memory
      return {s with frame := {t with stack := x :: rest}}
    guard (t.sp ≤ p+a)
  if op == 54 || op == 55 then
    let x :: p :: rest := t.stack | none
    let k := if op == 54 then 4 else 8
    if p ≥ d.top then
      guard (inside h (p+a) k && x < 2^(8*k))
      return {s with
        frame := {t with stack := rest}
        heap := {h with world := h.world.write (p+a) k x}}
  return {s with frame := ← nextFrame d t op a}

private def walk (d : Driver) (roles : Calls) (dest stop : Nat) :
    Nat → Nat → Arrival → Option Arrival
  | 0,_,_ => none
  | fuel+1,p,s => do
    guard (p < stop && p ≤ dest)
    if p == dest then
      guard (s.frame.skip == 0 && s.frame.stack.isEmpty && s.frame.world.phase == .ready)
      return s
    let op := byte d.module.bytes p
    let (a,q) ← decodeArg d.module.bytes op (p+1)
    let u ← advanceStart d roles s op a
    let branches := if s.frame.skip == 0 && op == 13 then p :: s.branches else s.branches
    walk d roles dest stop fuel q {u with branches}

def arrive (b : Bytes) (names : List (List Nat × Service)) (i : Interval) : Option Arrival := do
  let (d,p,stop,t) ← prepared b [] names none
  guard (p == i.entryPc)
  let roles ← runtimeRoles d.module
  guard (roles.all fun r => !d.calls.any fun c => r.1 == c.1)
  let base := (d.top+15)/16*16
  guard (base > 0 && base+16 ≤ 2^32)
  let heap : Storage := {next := base+16, caller := base, live := [base]}
  walk d roles i.startPc stop 4096 p {frame := t, heap, top := d.top}

end HaleWasm.Trace.Dispatch

namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)

-- Runtime calls supply only the event oracle. The interpreter supplies
-- all actual command locals at the first executed instruction.
def Arrival.reg (z : Arrival) (k : Nat) : W :=
  BitVec.ofNat 64 (z.frame.locals[k]?.getD 0)

def Arrival.load (z : Arrival) (p : W) (k : Nat) : Option W := do
  let cells ← if inside z.heap p.toNat k then pure z.heap.world.memory else do
    guard (z.frame.sp ≤ p.toNat && p.toNat+k ≤ z.top)
    pure z.frame.world.memory
  return BitVec.ofNat 64 (← HaleCommand.load p.toNat k cells)

-- Unknown memory remains unconstrained. Both complete i32 pointer and
-- i64 word reads agree with the same little-endian byte memory.
def Arrival.agrees (z : Arrival) (m : Mem) : Prop :=
  ∀ p k v, k ∈ [4,8] → z.load p k = some v → m.word p &&& mask k = v

def Arrival.request (z : Arrival) (i : Interval) : Option W := do
  z.load (z.reg (← i.events.head?.bind arg)) 8

def enter (b : Bytes) (names : List (List Nat × HaleCommand.Service)) (xs : List Interval) :
    Option (Arrival × W) := do
  let i ← xs.head?
  let z ← arrive b names i
  return (z,← z.request i)

-- Connect the arena override on entering the pair to both executions,
-- including the setter between them. The host must keep that arena live.
def Arrival.current (z : Arrival) (rt : Runtime) (body : Tree) (a b : Env) (ds : List Did) : Prop :=
  let owner := BitVec.ofNat 64 z.heap.caller
  owner ≠ 0 ∧ owner.toNat < 2^32 ∧
  (∀ f xs passed result, Did.call f xs passed result ∈ ds → xs = [owner]) ∧
  truthful rt (some owner) ((body.run 128 a 0 (fun _ => 8)).1 ++ ds ++
    (body.run 128 b 0 (fun _ => 8)).1)

def FromEntry {S : Type} (l : Layout) (bytes : Bytes) (names : List (List Nat × HaleCommand.Service))
    (body : Tree) (view : Env → Mem → S) (step : Method S) (xs : List Interval) : Prop :=
  ∀ i z x, xs.head? = some i → enter bytes names xs = some (z,x) →
    ∀ {E : Type} (o : Observer S E) (env a b : Env) (s u v t : Caller) p q r r' ds,
    z.agrees s.mem → z.current (runtime bytes) body a b ds →
    Executed l (runtime bytes) body o i {env with reg := z.reg} a b s u v t p q r r' ds →
    arrive bytes names i = some z ∧ s.mem.word (a.reg 1) = x ∧
    Observed l (runtime bytes) body view step i o a b s u v t p q r r' ds

theorem connect {S : Type} {l : Layout} {body : Tree} {view : Env → Mem → S}
    {step : Method S} {bytes : Bytes} {xs : List Interval} (names : List (List Nat × HaleCommand.Service))
    (refined : Refines l (runtime bytes) body view step xs) :
    FromEntry l bytes names body view step xs := by
  intro i z x head reached E o env a b s u v t p q r r' ds init tls exec
  obtain ⟨tail,rfl⟩ := List.head?_eq_some_iff.mp head
  have run : Run l (runtime bytes) body o i {env with reg := z.reg} a b s u v t p q r r' ds :=
    ⟨exec, BitVec.ofNat 64 z.heap.caller, tls⟩
  cases hz : arrive bytes names i with
  | none => simp [enter,hz] at reached
  | some pre =>
    cases hk : i.events.head?.bind arg with
    | none => simp [enter,hz,Arrival.request,hk] at reached
    | some k =>
      cases h : pre.load (pre.reg k) 8 with
      | none => simp [enter,hz,Arrival.request,hk,h] at reached
      | some w =>
        simp [enter,hz,Arrival.request,hk,h] at reached
        obtain ⟨rfl,rfl⟩ := reached
        refine ⟨rfl,?_,refined i (by simp) o _ _ _ _ _ _ _ _ _ _ _ _ run⟩
        rw [run.input hk]
        have eq := init _ _ _ (by simp) h
        change _ &&& BitVec.allOnes 64 = _ at eq
        simpa only [BitVec.and_allOnes] using eq
end HaleWasm.Trace.Dispatch
