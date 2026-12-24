namespace HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)

-- A straight-line interval in a linked caller. The enclosing control
-- path has to reach the first call. The stack below its two parameters
-- is abstract, and no instruction may pop through that prefix.
structure Interval where
  entryPc : Nat
  startPc : Nat
  first : Nat
  last : Nat
  target : Nat
  events : List Event

def Interval.run (i : Interval) (e : Env) : List Did :=
  ((i.events.foldr Tree.step (.stuck i.last)).run 128 e 0 (fun _ => 8)).1

-- Execute from a checked instruction boundary, using the ordinary
-- stack reader. Stop at the next direct call to the same method.
-- A transfer of control or an unsupported instruction breaks the interval.
private def between (b : Bytes) (stop : Nat) (targets : Calls) (f : Nat) :
    Nat → Machine → Option (Nat × List Event)
  | 0,_ => none
  | fuel+1,s => do
    let op := byte b s.pc
    guard (![0x02,0x0b,0x0c,0x0d,0x0e,0x0f,0x24].contains op)
    if op == 0x23 then guard ((← read b (s.pc+1)).1 != 0)
    match ← step b stop targets s with
    | .go t => between b stop targets f fuel t
    | .emit ev t =>
      if let .call g _ [] := ev then
        if g == (f : Int) && s.site != 0 then return (s.pc,[ev])
      let (last,events) ← between b stop targets f fuel t
      return (last,ev :: events)
    | _ => none

-- Walk back over instruction boundaries, never over raw bytes. The
-- shortest prefix supplying both arguments without a prior load, call
-- or branch determines the locals at which the interval begins.
private def inputs (b : Bytes) (stop pc : Nat) : Nat → Machine → Option Machine
  | 0,_ => none
  | fuel+1,s => do
    if s.pc == pc then
      guard (s.stack.length == 2)
      return s
    let op := byte b s.pc
    guard (s.pc < pc && ![0x02,0x0b,0x0c,0x0d,0x0e,0x0f,0x23,0x24].contains op)
    let .go t ← step b stop [] s | none
    inputs b stop pc fuel t

private def scanSites (b : Bytes) (stop f : Nat) :
    Nat → Nat → List Nat → Option (List (Nat × List Nat))
  | 0,_,_ => none
  | fuel+1,p,prev => do
    if p == stop then return []
    guard (p < stop)
    let op := byte b p
    -- These numeric instructions have no immediate. They can occur
    -- outside the interval. Only step interprets instructions in it.
    let (a,q) ← if [0x46,0x71,0x84].contains op then some (0,p+1)
      else immediate b op (p+1)
    let tail ← scanSites b stop f fuel q (p :: prev)
    return if op == 16 && a == f then (p,prev.take 32) :: tail else tail

-- Registers 0..127 are the live locals at startPc.
def intervals (b : Bytes) (name : List Nat) : Option (List Interval) := do
  let m ← openModule b
  let f ← privateIndex b name
  let targets ← calls m [(name,[127,127],true),(symbol "lotus_set_caller_arena",[127],false)]
  let (_,body) ← forwarded m
  let initial ← start b body [127,127]
  let locals := initial.locals.zipIdx.map fun (v,k) =>
    if v.ty == 127 then Value.ptr (.arg k) else Value.word (.arg k)
  let sites ← scanSites b body.hi f 4096 initial.pc []
  return sites.filterMap fun p => do
    let (p,prev) := p
    let (startPc,s) ← prev.findSome? fun pc => do
      return (pc,← inputs b body.hi p 33 {pc,locals})
    let (last,events) ← between b body.hi targets f 256 s
    return ⟨initial.pc,startPc,p,last,f,events⟩
end HaleWasm.Trace
namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)
open HaleCore.Retry

def memory : List Did → List Did
  | [] => []
  | .call .. :: ds => memory ds
  | d :: ds => d :: memory ds

-- A caller-arena setter has a TLS effect but no write to the modeled
-- heap. Remove it only under that contract. Retain all loads and stores.
theorem erase {m n : Mem} {ds : List Did} (run : Replay Eq m ds n) :
    Replay (fun _ _ => False) m (memory ds) n := by
  induction run with
  | done => exact .done _
  | load read _ ih => exact .load read ih
  | store _ ih => exact .store ih
  | call eq _ ih => cases eq; exact ih

variable {S E : Type}
abbrev Note := Notice (Option W)

-- Give the interpreter's event arguments to this activation and use
-- its actual result at the call site. Transport loss remains explicit.
structure Returned (l : Layout) (rt : Runtime) (body : Tree) (o : Observer S E)
    (e : Env) (s t : Caller) (p : W) (note : Note) : Prop where
  live : Live l rt e s.mem t.mem (body.run 128 e 0 (fun _ => 8)).1
  keep : Steps (l.keep e s.mem) s.held s.mem (body.run 128 e 0 (fun _ => 8)).1 t.mem
  saved : ∀ q ∈ s.held, Away q (body.run 128 e 0 (fun _ => 8)).1
  returned : body.value 128 e 0 (fun _ => 8) = some p
  retained : t.held = p :: s.held
  notice : note = .answer (some (t.mem.word p)) ∨ note = .lost
  silent : (body.run 128 e 0 (fun _ => 8)).1.flatMap (traffic o) = []

-- The sole allowed external effect between invocations is setting
-- the caller arena. It must be silent for the chosen observer.
structure Gap (l : Layout) (rt : Runtime) (a : Env) (o : Observer S E)
    (s t : Caller) (ds : List Did) : Prop where
  replay : Replay Eq s.mem ds t.mem
  setup : ∀ f xs passed r, Did.call f xs passed r ∈ ds →
    f = rt.set ∧ passed = [] ∧ (∃ p, xs = [p]) ∧ o.call f xs r = []
  retained : t.held = s.held
  header : ∀ p k v, Did.store p k v ∈ memory ds → k = 8 ∧ misses p (a.reg 0)
  link : ∀ p k v, Did.store p k v ∈ memory ds → k = 8 ∧ misses p (l.link a)
  child : ∀ p k v, Did.store p k v ∈ memory ds → k = 8 ∧ misses p (l.base a s.mem)
  state : ∀ p ∈ l.words a s.mem, Away p (memory ds)
  saved : ∀ p ∈ s.held, Away p (memory ds)

variable {l : Layout} {rt : Runtime} {a b : Env} {o : Observer S E}
  {s u v t : Caller} {ds : List Did} {p q : W} {r r' : Note}
  {body : Tree} {view : Env → Mem → S} {step : Method S}

theorem Gap.internal (h : Gap l rt a o u v ds) (x : W × Unit) :
    inner l a o u x v (ds.flatMap (traffic o)) := by
  have run := erase h.replay
  refine ⟨h.retained,memory ds,⟨run,h.header,h.link,h.child,h.state,h.saved⟩,?_⟩
  rw [no_calls o run]
  apply List.flatMap_eq_nil_iff.mpr
  intro d hd
  cases d with
  | call f xs passed result => exact (h.setup f xs passed result hd).2.2.2
  | load | store => rfl

-- This relation checks the event list from the linked instructions.
-- The two calls need not see the same request, even on the same receiver.
structure Executed (l : Layout) (rt : Runtime) (body : Tree) (o : Observer S E)
    (i : Interval) (env a b : Env) (s u v t : Caller) (p q : W)
    (r r' : Note) (ds : List Did) : Prop where
  trace : i.run env = Did.call i.target [a.reg 0,a.reg 1] [] p ::
      (ds ++ [Did.call i.target [b.reg 0,b.reg 1] [] q])
  receiver : b.reg 0 = a.reg 0
  first : Returned l rt body o a s u p r
  gap : Gap l rt a o u v ds
  last : Returned l rt body o b v t q r'

structure Run (l : Layout) (rt : Runtime) (body : Tree) (o : Observer S E)
    (i : Interval) (env a b : Env) (s u v t : Caller) (p q : W)
    (r r' : Note) (ds : List Did) : Prop
    extends Executed l rt body o i env a b s u v t p q r r' ds where
  tls : ∃ owner : W, owner ≠ 0 ∧ owner.toNat < 2^32 ∧
    (∀ f xs passed result, Did.call f xs passed result ∈ ds → xs = [owner]) ∧
    truthful rt (some owner) ((body.run 128 a 0 (fun _ => 8)).1 ++ ds ++
      (body.run 128 b 0 (fun _ => 8)).1)

def events (o : Observer S E) (view : Env → Mem → S) (a : Env) (s u : Caller) (p : W) :=
  o.done (view a s.mem) (s.mem.word (a.reg 1),()) (view a u.mem) (some (u.mem.word p))

def trail (o : Observer S E) (view : Env → Mem → S) (a b : Env) (s u v t : Caller)
    (p q : W) (r r' : Note) (ds : List Did) :=
  [(some r,events o view a s u p),(none,ds.flatMap (traffic o)),
   (some r',events o view b v t q)]

variable {i : Interval} {env : Env}


-- A symbolic identity test, independent of the values in the two
-- activation records. Different slots may still contain equal requests.
def arg : Event → Option Nat
  | .call _ [_,.arg k] [] => some k
  | _ => none

def reuse (i : Interval) : Bool := Id.run do
  let some k := i.events.head?.bind arg | return false
  return i.events.getLast?.bind arg == some k

private def actual : Did → Option W
  | .call _ [_,x] [] _ => some x
  | _ => none

private def acts (stop : Nat) (e : Env) (xs : List Event) (n : Nat) (w : Nat → Nat) :=
  ((xs.foldr Tree.step (.stuck stop)).run 128 e n w).1

private theorem at_arg {x : Event} {k : Nat} (h : arg x = some k)
    (n : Nat) (w : Nat → Nat) (e : Env) : actual (x.did 128 w e n) = some (e.reg k) := by
  unfold arg at h
  split at h <;> cases h
  rfl

private theorem ends (stop : Nat) (e : Env) (xs : List Event) (k n : Nat) (w : Nat → Nat)
    (h : xs.getLast?.bind arg = some k) :
    (acts stop e xs n w).getLast?.bind actual = some (e.reg k) := by
  induction xs generalizing n w with
  | nil => contradiction
  | cons x xs ih =>
    cases xs with
    | nil => exact at_arg h n w e
    | cons y ys =>
      have tail := ih (n+1) (fun j => if j = n then x.width else w j) h
      exact tail

theorem Run.input (h : Run l rt body o i env a b s u v t p q r r' ds)
    {k : Nat} (ptr : i.events.head?.bind arg = some k) : a.reg 1 = env.reg k := by
  have eq := h.trace
  cases hx : i.events with
  | nil => simp [hx] at ptr
  | cons x xs =>
    rw [hx] at ptr
    have first : (acts i.last env (x :: xs) 0 (fun _ => 8)).head?.bind actual = some (env.reg k) :=
      at_arg ptr 0 _ env
    change acts i.last env i.events 0 (fun _ => 8) = _ at eq
    rw [hx] at eq
    rw [eq] at first
    exact Option.some.inj first

theorem Run.shared (h : Run l rt body o i env a b s u v t p q r r' ds)
    (same : reuse i = true) : b.reg 1 = a.reg 1 := by
  have eq := h.trace
  change acts i.last env i.events 0 (fun _ => 8) = _ at eq
  unfold reuse at same
  cases hx : i.events with
  | nil => simp [hx] at same
  | cons x xs =>
    cases ha : arg x with
    | none => simp [hx,ha] at same
    | some k =>
      have last : (x :: xs).getLast?.bind arg = some k := by simpa [hx,ha] using same
      have first : (acts i.last env (x :: xs) 0 (fun _ => 8)).head?.bind actual = some (env.reg k) :=
        at_arg ha 0 _ env
      have second := ends i.last env (x :: xs) k 0 (fun _ => 8) last
      rw [hx] at eq
      rw [eq] at first second
      change some (a.reg 1) = some (env.reg k) at first
      rw [← List.cons_append, List.getLast?_append] at second
      change some (b.reg 1) = some (env.reg k) at second
      exact (Option.some.inj second).trans (Option.some.inj first.symm)

-- A recorded post-state is the projection immediately after that
-- call, including a committed write whose reply was lost in transit.
def recorded (o : Observer S E) (view : Env → Mem → S) (a b : Env) (s u v t : Caller)
    (p q : W) (r r' : Note) (ds : List Did) :=
  [(some (r,seen view a u),events o view a s u p),(none,ds.flatMap (traffic o)),
   (some (r',seen view a t),events o view b v t q)]

def Records (l : Layout) (rt : Runtime) (body : Tree) (o : Observer S E)
    (view : Env → Mem → S) (step : Method S) (a b : Env) (s u v t : Caller)
    (p q : W) (r r' : Note) (ds : List Did) : Prop :=
  let x := (s.mem.word (a.reg 1),())
  let rows := recorded o view a b s u v t p q r r' ds
  HaleCore.Retry.History (steps (withState (seen view a) (attempts l rt body a view o))
    (inner l a o)) x s rows t ∧
  HaleCore.Retry.History (withState id (allowedWith step (o.events step) o.stopped))
    x (seen view a s) (visible rows) (seen view a t)

theorem Run.path (h : Run l rt body o i env a b s u v t p q r r' ds)
    (depends : ∀ a b : Env, a.reg 0 = b.reg 0 → ∀ m, view a m = view b m)
    (reads : Reads l view) (answer : Answers l view rt body step)
    (same : v.mem.word (b.reg 1) = s.mem.word (a.reg 1)) :
    HaleCore.Retry.History (steps (attempts l rt body a view o) (inner l a o))
      (s.mem.word (a.reg 1),()) s (trail o view a b s u v t p q r r' ds) t ∧
    Records l rt body o view step a b s u v t p q r r' ds := by
  let x := (s.mem.word (a.reg 1),())
  have left : attempts l rt body a view o s x u r (events o view a s u p) := Or.inl
    ⟨a,p,rfl,rfl,h.first.live,h.first.keep,h.first.saved,h.first.returned,
      h.first.retained,h.first.notice,h.first.silent,rfl⟩
  have right : attempts l rt body a view o v x t r' (events o view b v t q) := by
    refine Or.inl ⟨b,q,h.receiver,same,h.last.live,h.last.keep,h.last.saved,
      h.last.returned,h.last.retained,h.last.notice,h.last.silent,?_⟩
    unfold events
    rw [depends b a h.receiver,depends b a h.receiver,same]
  have one : HaleCore.Retry.History (steps (attempts l rt body a view o) (inner l a o))
      x s [(some r,events o view a s u p)] u := .next .start left
  have two := HaleCore.Retry.History.next (r := none) one (h.gap.internal x)
  have first : HaleCore.Retry.History
      (steps (withState (seen view a) (attempts l rt body a view o)) (inner l a o))
      x s [(some (r,seen view a u),events o view a s u p)] u :=
    .next .start ⟨left,rfl⟩
  have gap := HaleCore.Retry.History.next (r := none) first (h.gap.internal x)
  refine ⟨.next (r := some r') two right,
    .next (r := some (r',seen view a t)) (events := events o view b v t q) gap ⟨right,rfl⟩,?_⟩
  have sim := answer.simulates depends a o
  have visibleFirst : HaleCore.Retry.History (withState id (allowedWith step (o.events step) o.stopped))
      x (seen view a s) [((r,seen view a u),events o view a s u p)] (seen view a u) :=
    .next .start ⟨sim _ _ _ _ _ left,rfl⟩
  have finish := sim _ _ _ _ _ right
  rw [(quiet reads a o u x v _ (h.gap.internal x)).1] at finish
  exact .next (r := (r',seen view a t)) (events := events o view b v t q) visibleFirst ⟨finish,rfl⟩
end HaleWasm.Trace.Dispatch

namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)

-- The two calls bound an interval. Project its interior effect from
-- the post-state of the first call to the pre-state of the next one.
-- Retain both events for site numbering. The end marker closes only
-- this projection and makes no assertion about returning from main.
def segment (i : Interval) : Tree := i.events.foldr Tree.step (.ret (.lit 0))

private theorem same_events (last : Nat) (es : List Event) (env : Env) (n : Nat)
    (w : Nat → Nat) :
    ((es.foldr Tree.step (.ret (.lit 0))).run 128 env n w).1 =
    ((es.foldr Tree.step (.stuck last)).run 128 env n w).1 := by
  induction es generalizing n w with
  | nil => rfl
  | cons ev es ih => simp only [List.foldr_cons,Tree.run,ih]

private theorem close {m n : Mem} {keep : Mem → Mem → Prop} (fixed : ∀ m, keep m m)
    {ds : List Did} (run : Replay Eq m ds n) (f : Int) (args : List W) (q : W) :
    Replay keep m (ds ++ [.call f args [] q]) n := by
  induction run with
  | done => exact .call (fixed _) (.done _)
  | load read _ ih => exact .load read ih
  | store _ ih => exact .store ih
  | call eq _ ih => cases eq; exact .call (fixed _) ih

def betweenCalls (i : Interval) (rt : Runtime) (self : Nat) (scope : List Cell)
    (regs : List Nat) :=
  HaleTrace.program .four self [i.target,rt.set] scope regs (segment i)

def Projects (rt : Runtime) (i : Interval) (env : Env) (before after : Mem) : Prop :=
  ∀ (self : Nat) (scope : List Cell) (regs : List Nat) (ys : List W),
    Sep .four (env.reg self) before scope →
    HaleTrace.run scope.length (betweenCalls i rt self scope regs)
      (state .four (env.reg self) before before scope ++ regs.map env.reg) = some ys →
    state .four (env.reg self) before after scope = ys

theorem Run.projects {S E : Type} {l : Layout} {rt : Runtime} {body : Tree} {o : Observer S E}
    {i : Interval} {env a b : Env} {s u v t : Caller} {p q : W} {r r' : Note} {ds : List Did}
    (run : Run l rt body o i env a b s u v t p q r r' ds) :
    Projects rt i env u.mem v.mem := by
  intro self scope regs ys sep computed
  have replay : Replay (Keeps .four (env.reg self) u.mem scope)
      u.mem ((segment i).run 128 env 0 (fun _ => 8)).1 v.mem := by
    unfold segment
    rw [same_events i.last]
    change Replay _ _ (i.run env) _
    rw [run.trace]
    have fixed : ∀ m, Keeps .four (env.reg self) u.mem scope m m :=
      fun _ _ _ => ⟨fun _ _ => rfl,rfl⟩
    exact .call (fixed _) (close fixed run.gap.replay _ _ _)
  exact (program_runs 128 env _ _ sep replay computed).2

end HaleWasm.Trace.Dispatch

namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)
open HaleCore.Retry

-- Keep the two invocation equations even when the second request is
-- different. The private transition cannot obscure either receipt.
def Observed {S E : Type} (l : Layout) (rt : Runtime) (body : Tree) (view : Env → Mem → S)
    (step : Method S) (i : Interval) (o : Observer S E) (a b : Env) (s u v t : Caller)
    (p q : W) (r r' : Note) (ds : List Did) : Prop :=
    let x := (s.mem.word (a.reg 1),())
    let y := (v.mem.word (b.reg 1),())
    let log := trail o view a b s u v t p q r r' ds
    step (seen view a s) x = (seen view a u,some (u.mem.word p)) ∧
    seen view a v = seen view a u ∧ ds.flatMap (traffic o) = [] ∧
    step (seen view a u) y = (seen view a t,some (t.mem.word q)) ∧
    t.mem.word p = u.mem.word p ∧
    (reuse i = true → Away (a.reg 1) (memory ds) → y = x) ∧
    (y = x →
      HaleCore.Retry.History (steps (attempts l rt body a view o) (inner l a o)) x s log t ∧
      HaleCore.Retry.History (allowedWith step (o.events step) o.stopped)
        x (seen view a s) (visible log) (seen view a t) ∧
      (visible log).flatMap Prod.snd = log.flatMap Prod.snd ∧
      Captured s.receipts log t.receipts ∧
      Records l rt body o view step a b s u v t p q r r' ds)

def Refines {S : Type} (l : Layout) (rt : Runtime) (body : Tree) (view : Env → Mem → S)
    (step : Method S) (segments : List Interval) : Prop :=
  ∀ i ∈ segments, ∀ {E : Type} (o : Observer S E) env a b s u v t p q r r' ds,
    Run l rt body o i env a b s u v t p q r r' ds →
    Projects rt i env u.mem v.mem ∧
    Observed l rt body view step i o a b s u v t p q r r' ds

theorem refine_intervals {S : Type} {l : Layout} {rt : Runtime} {body : Tree}
    {view : Env → Mem → S} {step : Method S}
    (answer : Answers l view rt body step)
    (depends : ∀ a b : Env, a.reg 0 = b.reg 0 → ∀ m, view a m = view b m)
    (reads : Reads l view) (segments : List Interval) :
    Refines l rt body view step segments := by
  intro i _ E o env a b s u v t p q r r' ds run
  refine ⟨run.projects,?_⟩
  unfold Observed
  intro x y log
  obtain ⟨fits,p',ret,_,_,first⟩ := answer a s.mem u.mem run.first.live
  obtain ⟨_,q',ret',_,_,last⟩ := answer b v.mem t.mem run.last.live
  rw [run.first.returned] at ret
  rw [run.last.returned] at ret'
  cases ret
  cases ret'
  obtain ⟨unchanged,silent⟩ := quiet reads a o u x v _ (run.gap.internal x)
  unfold seen at unchanged
  rw [depends b a run.receiver,depends b a run.receiver,unchanged] at last
  refine ⟨first,unchanged,silent,last,?_,?_,?_⟩
  · have old : p ∈ u.held := by rw [run.first.retained]; simp
    have held : p ∈ v.held := by rw [run.gap.retained]; exact old
    have keep := untouched (run.last.keep.kept held) (fun _ _ h => h) (run.last.saved p held)
    exact keep.trans (untouched (erase run.gap.replay) (fun _ _ h => h.elim) (run.gap.saved p old))
  · intro reused frame
    have ptr := run.shared reused
    have kept := untouched (erase run.gap.replay) (fun _ _ h => h.elim) frame
    exact Prod.ext (by dsimp only [x,y]; rw [ptr,kept,run.first.live.request fits]) rfl
  · intro same
    obtain ⟨path,states⟩ := run.path depends reads answer (congrArg Prod.fst same)
    obtain ⟨abstract,order⟩ := (answer.simulates depends a o).explain (quiet reads a o) path
    exact ⟨path,abstract,order,captured reads path,states⟩

end HaleWasm.Trace.Dispatch

namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)

-- Unsupported callers and callers without a straight-line pair
-- provide no evidence of dispatch. Method proofs are independent.
def linked (b : Bytes) (name : List Nat) : Option (List Interval) := do
  match ← intervals b name with
  | [] => none
  | x :: xs => return x :: xs

theorem certify {S : Type} {l : Layout} {b : Bytes} {name : List Nat}
    {view : Env → Mem → S} {step : Method S}
    (answer : Answers l view (runtime b) (service b name) step)
    (depends : ∀ a b : Env, a.reg 0 = b.reg 0 → ∀ m, view a m = view b m)
    (reads : Reads l view) (xs : List Interval) (found : linked b name = some xs) :
    xs ≠ [] ∧ Refines l (runtime b) (service b name) view step xs := by
  refine ⟨?_,refine_intervals answer depends reads xs⟩
  rintro rfl
  cases h : intervals b name with
  | none => simp [linked,h] at found
  | some ys => cases ys <;> simp [linked,h] at found

end HaleWasm.Trace.Dispatch
