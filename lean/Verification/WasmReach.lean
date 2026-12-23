namespace HaleWasm.Trace.Dispatch
open HaleCommand

-- Replay earlier invocations with the same receiver ABI and heap.
-- The call result is a pointer. Keep both the result and its contents
-- even when the command drops it or later overwrites its local.
structure Prior where
  receiver : Nat
  argument : Nat
  request : Nat
  pointer : Nat
  receipt : Nat
  trace : List HaleTrace.Did
  env : HaleTrace.Env
  before : Storage
  after : Storage
  preceding : List (Nat × Nat) := []

private def answer (rt : Runtime) : Invoke := fun f xs h => do
  if f == rt.query then
    guard (xs.isEmpty && h.live.contains h.caller)
    return (BitVec.ofNat 64 h.caller,h)
  if f == rt.contains then
    let [a,p] := xs | none
    guard (h.live.contains a.toNat && inside h p.toNat 1)
    let hit := h.blocks.any fun block =>
      block.arena == a.toNat && block.address ≤ p.toNat && p.toNat < block.address + block.size
    return (if hit then 1 else 0,h)
  if f == rt.create then return ← serve h .create xs
  if f == rt.set then return ← serve h .set xs
  if f == rt.release then
    let [a] := xs | none
    -- Destroying the current arena clears the override. Refuse to
    -- guess a fallback if the program queries it before restoring it.
    let caller := if h.caller == a.toNat then 0 else h.caller
    return ← serve {h with caller} .release xs
  guard (rt.alloc.contains f)
  serve h .alloc xs

private def resume (b : Bytes) (target self arg : Nat) (h : Storage) :
    Option (Prior × Storage) := do
  guard (self < 2^32 && arg < 2^32 && inside h self 4 && inside h arg 8)
  let request ← HaleCommand.load arg 8 h.world.memory
  let body ← serviceAt b target
  let regs := fun k => if k == 0 then self else if k == 1 then arg else 0
  let e : HaleTrace.Env := ⟨fun k => BitVec.ofNat 64 (regs k),fun _ => 0,fun _ => 0⟩
  let done := fun (env : HaleTrace.Env) (result : HaleWord.W) (u : Storage) (holes : List Nat) => do
    guard (holes.isEmpty && u.live == h.live && u.caller == h.caller && u.live.contains u.caller)
    guard (body.value 128 env 0 (fun _ => 8) == some result)
    let pointer := result.toNat
    guard (pointer < 2^32 && inside u pointer 8)
    let receipt ← HaleCommand.load pointer 8 u.world.memory
    let trace := (body.run 128 env 0 (fun _ => 8)).1
    return (Prior.mk self arg request pointer receipt trace env h u [],u)
  driveTo (answer (runtime b)) done body e 0 (fun _ => 8) h []

-- Keep the command frame and allocation log distinct. In this profile
-- every pointer, including every opaque runtime handle, fits in i32.
-- The schedule begins just above the shadow stack and requires enough
-- successful memory growth. No static or boot slot supplies a user read.
structure Arrival where
  frame : Frame
  heap : Storage
  top : Nat
  root : Option Nat := none
  bus : Option Nat := none
  -- Address and value of each static startup registration. Their
  -- ownership and separation from runtime-private data are external.
  slots : List (Nat × Nat) := []
  branches : List Nat := []
  target : Nat
  prior : List Prior := []
  -- Heap writes outside methods since the most recent return.
  writes : List (Nat × Nat) := []
  test : TestState := {}
  -- Positions after earlier method calls, newest first.
  passes : List Nat := []

private def runtimeRoles (m : Module) : Option Calls :=
  calls m [(symbol "lotus_unwind_set_head",[127],false),
    (symbol "lotus_unwind_push",[127,127,127],false),
    (symbol "lotus_caller_arena_or_global",[],true),
    (symbol "lotus_arena_alloc",[127,126,126],true),
    (symbol "lotus_arena_alloc_reusable",[127,126,126],true),
    (symbol "lotus_arena_contains_ptr",[127,127],true)]

private def startCall (d : Driver) (roles : Calls) (s : Arrival) (f : Nat) :
    Option Arrival := do
  let t := s.frame
  let h := s.heap
  if f == s.target then
    let arg :: self :: rest := t.stack | none
    let (call,u) ← resume d.module.bytes f self arg h
    return {s with
      frame := {t with stack := call.pointer :: rest}, heap := u,
      prior := {call with preceding := s.writes} :: s.prior, writes := []}
  if let some role := roles.lookup f then
    guard (role.args.length ≤ t.stack.length)
    let xs := (t.stack.take role.args.length).reverse
    let rest := t.stack.drop role.args.length
    let matchesRole := fun n => privateIndex d.module.bytes (symbol n) == some f
    if matchesRole "lotus_arena_contains_ptr" then
      let (v,_) ← answer (runtime d.module.bytes) f (xs.map (BitVec.ofNat 64)) h
      return {s with frame := {t with stack := v.toNat :: rest}}
    if matchesRole "lotus_arena_alloc" || matchesRole "lotus_arena_alloc_reusable" then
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
      heap := {h with live := h.next :: h.live, next := h.next+16}
      root := s.root <|> some h.next}
  | .makeQueue, [] =>
    let (world,_) ← HaleCommand.service t.world 4 .makeQueue []
    guard (h.next+16 ≤ 2^32 && s.bus.isNone)
    return {s with
      frame := {t with world, stack := h.next :: rest}
      heap := {h with next := h.next+16}, bus := some h.next}
  | .setQueue, [p] =>
    guard (s.bus == some p)
    let (world,_) ← HaleCommand.service t.world 4 .setQueue [queue]
    -- This prefix enters the hook with a quiescent installed queue.
    -- No eager teardown or queue delivery is inferred from setup.
    return {s with frame := {t with world := {world with phase := .ready}, stack := rest}}
  | .subregion, [a] =>
    let (p,u) ← serve h .create [BitVec.ofNat 64 a]
    return {s with frame := {t with stack := p.toNat :: rest}, heap := u}
  | .setter, [a] =>
    let (_,u) ← serve h .set [BitVec.ofNat 64 a]
    return {s with frame := {t with stack := rest}, heap := u}
  | .destroy, [a] =>
    let (_,u) ← answer (runtime d.module.bytes) f [BitVec.ofNat 64 a] h
    return {s with frame := {t with stack := rest}, heap := u}
  | .test, [] =>
    guard (t.world.phase == .ready && !s.test.failed)
    return {s with frame := {t with stack := 0 :: rest}}
  | .zero, [p,x,k] =>
    if p < d.top then return {s with frame := ← runtimeCall d t f}
    guard (x == 0 && inside h p k)
    return {s with
      frame := {t with stack := p :: rest}
      heap := {h with world := h.world.write p k 0}, writes := (p,k) :: s.writes}
  | _,_ => none

-- The assertion is an ordinary linked function. Execute its selected
-- branch and observe a real pass call on the success path. A report,
-- unwind or failed test cannot reach the next interval in this profile.
private def checkStep (d : Driver) (roles : Calls) (test : TestCalls) (outer : Nat)
    (s : Arrival) (op a : Nat) : Option Arrival := do
  let t := s.frame
  if t.skip > 0 then return {s with frame := ← nextFrame d t op a}
  if op == 36 then
    let v :: rest := t.stack | none
    guard (a == 0 && d.limit ≤ v && v ≤ outer && v%16 == 0)
    guard (s.slots.all fun slot => slot.1 + 4 ≤ v)
    return {s with frame := {t with stack := rest, sp := v}}
  if op == 16 then
    if test.passed == some a then
      guard (!s.test.failed && s.test.log.isEmpty && s.test.count+1 < 2^63)
      return {s with test := {s.test with count := s.test.count+1}}
    let some (_,kind,_) := d.calls.find? (fun r => r.1 == a) | none
    guard (kind == .subregion || kind == .destroy || kind == .setter || kind == .test)
    return ← startCall d roles s a
  -- No assertion memory effects are hidden. Reject even a stack
  -- load or store on this path. The enclosing frame remains intact.
  guard (![40,41,54,55,58,59].contains op)
  return {s with frame := ← nextFrame d t op a}

private def checkBody (d : Driver) (roles : Calls) (test : TestCalls) (outer stop : Nat) :
    Nat → Nat → Arrival → Option Arrival
  | 0,_,_ => none
  | fuel+1,p,s => do
    guard (p < stop)
    let op := byte d.module.bytes p
    if p+1 == stop then
      guard (op == 11 && s.frame.skip == 0 && s.frame.depth == 0 &&
        s.frame.stack.isEmpty && s.frame.sp == outer)
      return s
    let (a,q) ← decodeArg d.module.bytes op (p+1)
    let z ← checkStep d roles test outer s op a
    checkBody d roles test outer stop fuel q z

private def assertion (d : Driver) (targets : Calls) (s : Arrival) (f : Nat) :
    Option Arrival := do
  let msg :: flag :: arena :: tail := s.frame.stack | none
  guard (s.frame.world.phase == .ready && arena < 2^32 && flag < 2^32 && msg < 2^32)
  let body ← entryBody d.module f [96,3,127,127,127,0]
  let (n,p) ← commandLocals d.module.bytes body false
  let t : Frame := {
    world := s.frame.world, sp := s.frame.sp,
    locals := [arena,flag,msg] ++ List.replicate n 0}
  let test ← testCalls d (← Trace.roles d.module.bytes)
  guard (!d.calls.any fun r => r.1 == f)
  guard ((targets.lookup f).isNone && f != s.target)
  let endState ← checkBody d targets test t.sp body.hi 512 p {s with frame := t}
  guard (flag == 1 && endState.test.count == s.test.count+1)
  guard (endState.heap.live == s.heap.live && endState.heap.caller == s.heap.caller)
  return {endState with frame := {s.frame with stack := tail}, passes := s.prior.length :: s.passes}

private def advanceStart (d : Driver) (roles : Calls) (s : Arrival) (op a : Nat) :
    Option Arrival := do
  let t := s.frame
  let h := s.heap
  if t.skip > 0 then return {s with frame := ← nextFrame d t op a}
  if op == 16 then
    if privateIndex d.module.bytes (symbol "__test_assert") == some a then
      return ← assertion d roles s a
    return ← startCall d roles s a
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
        heap := {h with world := h.world.write (p+a) k x}, writes := (p+a,k) :: s.writes}
  if [54,55,58,59].contains op then
    let x :: p :: _ := t.stack | none
    let addr := p+a
    if addr < t.sp then
      guard (op == 54 && s.prior.isEmpty && s.passes.isEmpty && addr%4 == 0 && addr+4 ≤ t.sp)
      if s.root != some x && s.bus != some x then
        guard (t.sp ≤ x && x%4 == 0 && x+4 ≤ d.top)
        guard (s.slots.all fun slot => s.root == some slot.2 || s.bus == some slot.2)
      guard (s.slots.all fun slot => slot.1 != addr && slot.2 != x)
      guard (d.writes.all fun seg => addr+4 ≤ seg.lo || seg.hi ≤ addr)
      return {s with frame := ← nextFrame d t op a, slots := (addr,x) :: s.slots}
  return {s with frame := ← nextFrame d t op a}

private def walk (d : Driver) (roles : Calls) (dest stop : Nat) :
    Nat → Nat → Arrival → Option Arrival
  | 0,_,_ => none
  | fuel+1,p,s => do
    guard (p < stop && p ≤ dest)
    if p == dest then
      guard (s.frame.skip == 0 && s.frame.stack.isEmpty && s.frame.world.phase == .ready)
      guard (s.heap.caller != 0 && s.heap.live.contains s.heap.caller)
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
  guard (!roles.any fun r => r.1 == i.target)
  guard (!d.calls.any fun r => r.1 == i.target)
  let base := (d.top+15)/16*16
  guard (base > 0 && base+16 ≤ 2^32)
  let heap : Storage := {next := base+16, caller := base, live := [base]}
  walk d roles i.startPc stop 4096 p {frame := t, heap, top := d.top, target := i.target}

end HaleWasm.Trace.Dispatch

namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)

-- Runtime calls supply only the event oracle. The interpreter supplies
-- all actual command locals at the first executed instruction.
def Arrival.reg (z : Arrival) (k : Nat) : W :=
  BitVec.ofNat 64 (z.frame.locals[k]?.getD 0)

def Arrival.raw (z : Arrival) (p : W) (k : Nat) : Option W := do
  let cells ← if inside z.heap p.toNat k then pure z.heap.world.memory else do
    guard (z.frame.sp ≤ p.toNat && p.toNat+k ≤ z.top)
    pure z.frame.world.memory
  return BitVec.ofNat 64 (← HaleCommand.load p.toNat k cells)

-- Materialize a byte witness lazily. A read must be supplied by the
-- same log at its actual width and at each individual byte. Padding
-- outside the read cannot supply an uninitialized byte.
def Arrival.image (z : Arrival) : Mem := fun p =>
  BitVec.ofNat 8 ((z.raw p 1).getD 0).toNat

def Arrival.load (z : Arrival) (p : W) (k : Nat) : Option W := do
  guard (k ∈ [1,4,8] ∧ p.toNat + k ≤ 2^32)
  let v ← z.raw p k
  guard ((List.range k).all fun i => (z.raw (p + BitVec.ofNat 64 i) 1).isSome)
  guard (z.image.word p &&& mask k = v)
  return v

-- Unknown memory remains unconstrained. Known bytes and complete
-- pointer and word reads agree with the same little-endian byte memory.
def Arrival.agrees (z : Arrival) (m : Mem) : Prop :=
  ∀ p k v, k ∈ [1,4,8] → z.load p k = some v → m.word p &&& mask k = v

theorem Arrival.realized (z : Arrival) : z.agrees z.image := by
  intro p k v _ hit
  simp only [Arrival.load,bind,Option.bind_eq_some_iff] at hit
  obtain ⟨_,_,w,_,_,_,_,ok,eq⟩ := hit
  cases eq
  simpa [guard,failure] using ok

def Arrival.request (z : Arrival) (i : Interval) : Option W := do
  z.load (z.reg (← i.events.head?.bind arg)) 8

-- For the command join, check every intervening setter against the
-- caller override at entry. The condition is on the actual operand,
-- independently of the request local and of the reply notice.
private def sameOwner (z : Arrival) (setter : Int) : Event → Bool
  | .call f xs _ =>
    if f == setter then
      match xs with
      | [.arg k] => z.reg k == BitVec.ofNat 64 z.heap.caller
      | _ => false
    else true
  | _ => true

private theorem owner (z : Arrival) (setter : Int) (env : Env) (n stop : Nat) (w : Nat → Nat)
    (es : List Event) (ok : es.all (sameOwner z setter) = true)
    {xs passed result} (mem : Did.call setter xs passed result ∈
      acts stop {env with reg := z.reg} es n w) :
    xs = [BitVec.ofNat 64 z.heap.caller] := by
  induction es generalizing n w with
  | nil => contradiction
  | cons ev es ih =>
    simp only [List.all_cons,Bool.and_eq_true] at ok
    obtain ⟨head,tail⟩ := ok
    change Did.call setter xs passed result ∈ ev.did 128 w {env with reg := z.reg} n ::
      acts stop {env with reg := z.reg} es (n+1) (fun j => if j = n then ev.width else w j) at mem
    rcases List.mem_cons.mp mem with eq|mem
    · cases ev with
      | load | store => contradiction
      | call f args vs =>
        simp only [Event.did,Did.call.injEq] at eq
        obtain ⟨rfl,rfl,rfl,rfl⟩ := eq
        simp only [sameOwner,beq_self_eq_true,↓reduceIte] at head
        split at head
        · exact congrArg (fun v => [v]) (eq_of_beq head)
        · contradiction
    · exact ih _ _ tail mem

def enter (b : Bytes) (names : List (List Nat × HaleCommand.Service)) (xs : List Interval) :
    Option (Arrival × W) := do
  let i ← xs.head?
  let z ← arrive b names i
  guard (i.events.all (sameOwner z (runtime b).set))
  return (z,← z.request i)

-- Connect the arena override on entering the pair to both executions,
-- including the setter between them. The host must keep that arena live.
def Arrival.current (z : Arrival) (rt : Runtime) (body : Tree) (a b : Env) (ds : List Did) : Prop :=
  let owner := BitVec.ofNat 64 z.heap.caller
  owner ≠ 0 ∧ owner.toNat < 2^32 ∧
  truthful rt (some owner) ((body.run 128 a 0 (fun _ => 8)).1 ++ ds ++
    (body.run 128 b 0 (fun _ => 8)).1)

def FromEntry {S : Type} (l : Layout) (bytes : Bytes) (names : List (List Nat × HaleCommand.Service))
    (body : Tree) (view : Env → Mem → S) (step : Method S) (xs : List Interval) : Prop :=
  ∀ i z x, i ∈ xs → enter bytes names [i] = some (z,x) →
    ∀ {E : Type} (o : Observer S E) (env a b : Env) (s u v t : Caller) p q r r' ds,
    z.agrees s.mem → z.current (runtime bytes) body a b ds →
    Executed l (runtime bytes) body o i {env with reg := z.reg} a b s u v t p q r r' ds →
    arrive bytes names i = some z ∧ s.mem.word (a.reg 1) = x ∧
    Run l (runtime bytes) body o i {env with reg := z.reg} a b s u v t p q r r' ds ∧
    Projects (runtime bytes) i {env with reg := z.reg} u.mem v.mem ∧
    Observed l (runtime bytes) body view step i o a b s u v t p q r r' ds

theorem connect {S : Type} {l : Layout} {body : Tree} {view : Env → Mem → S}
    {step : Method S} {bytes : Bytes} {xs : List Interval} (names : List (List Nat × HaleCommand.Service))
    (refined : Refines l (runtime bytes) body view step xs) :
    FromEntry l bytes names body view step xs := by
  intro i z x member reached E o env a b s u v t p q r r' ds init tls exec
  cases hz : arrive bytes names i with
  | none => simp [enter,hz] at reached
  | some pre =>
    have joined : i.events.all (sameOwner pre (runtime bytes).set) = true := by
      cases ok : i.events.all (sameOwner pre (runtime bytes).set) with
      | true => rfl
      | false => simp [enter,hz,ok,guard,failure,-List.all_eq_true] at reached
    cases hk : i.events.head?.bind arg with
    | none => simp [enter,hz,Arrival.request,hk] at reached
    | some k =>
      cases h : pre.load (pre.reg k) 8 with
      | none => simp [enter,hz,joined,guard,-List.all_eq_true,Arrival.request,hk,h] at reached
      | some w =>
        simp [enter,hz,joined,guard,-List.all_eq_true,Arrival.request,hk,h] at reached
        obtain ⟨rfl,rfl⟩ := reached
        have run : Run l (runtime bytes) body o i {env with reg := pre.reg} a b s u v t p q r r' ds := by
          refine ⟨exec, BitVec.ofNat 64 pre.heap.caller, tls.1,tls.2.1,?_,tls.2.2⟩
          intro f args passed result mem
          have target := (exec.gap.setup f args passed result mem).1
          subst f
          apply owner pre _ env 0 i.last (fun _ => 8) i.events joined
          change Did.call _ args passed result ∈ i.run {env with reg := pre.reg}
          rw [exec.trace]
          exact List.mem_cons_of_mem _ (List.mem_append_left _ mem)
        refine ⟨rfl,?_,run,refined i member o _ _ _ _ _ _ _ _ _ _ _ _ run⟩
        rw [run.input hk]
        have eq := init _ _ _ (by simp) h
        change _ &&& BitVec.allOnes 64 = _ at eq
        simpa only [BitVec.and_allOnes] using eq
end HaleWasm.Trace.Dispatch
