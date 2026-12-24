import Artifact
open HaleTrace
namespace HaleWasm.Trace
set_option maxRecDepth 8192
set_option maxHeartbeats 6000000

-- A bit operation cannot hide a dependency on an inactive load or
-- an unavailable call result. The literal shift counts remain usable.
private def bitFields : Term :=
  .bor (.shl (.band (.read 3) (.lit 255)) 8) (.shr (.bxor (.lit 255) (.result 4)) 1)

example : ready [3] bitFields = false := by decide +kernel
example : ready [4] bitFields = false := by decide +kernel
example : ready [1,8] bitFields = true := by decide +kernel

-- A replay with no incidental runtime memory changes. The event
-- results are checked against the evolving memory, not assigned once
-- from the entry snapshot.
def playback : Mem → List Did → Option Mem
  | m, [] => some m
  | m, .call .. :: ds => playback m ds
  | m, .store a k v :: ds => playback (m.write a k v) ds
  | m, .load a k x :: ds =>
    if x = m.word a &&& mask k then playback m ds else none

theorem playback_steps {l : Layout} {e : Env} {m n initial : Mem} {ds : List Did}
    (h : playback m ds = some n) (ps : List W) : Steps (l.keep e initial) ps m ds n := by
  induction ds generalizing m ps with
  | nil => cases h; exact .done _ _
  | cons d ds ih =>
    cases d with
    | load a k x =>
      rw [playback] at h
      split at h
      · rename_i correct
        exact .next (.load correct (.done _)) (ih h _)
      · contradiction
    | store a k v => exact .next (.store (.done _)) (ih h _)
    | call f args sent r =>
      exact .next (.call ⟨⟨rfl,rfl,rfl,rfl,fun _ _ => rfl⟩,fun _ _ => rfl⟩ (.done _)) (ih h _)

-- Independent concrete environment for testing that both paths
-- have witnesses to the hypotheses of the general storage theorem.
structure TestState where
  mem : Mem
  env : Env
  caller : W

def exercise (rt : Runtime) (copy : Bool) :
    Tree → Nat → (Nat → Nat) → TestState → TestState
  | .branch c t f,i,w,s =>
    if c.holds 128 w s.env then exercise rt copy t i w s else exercise rt copy f i w s
  | .step ev t,i,w,s =>
    let (v,m,caller) := match ev.did 128 w s.env i with
      | .load a k _ => (s.mem.word a &&& mask k,s.mem,s.caller)
      | .store a k x => (0,s.mem.write a k x,s.caller)
      | .call f args _ _ =>
        if f = rt.query then (s.caller,s.mem,s.caller)
        else if f = rt.set then (0,s.mem,args.headD 0)
        else if f = rt.contains then (if copy then 0 else 1,s.mem,s.caller)
        else (BitVec.ofNat 64 (8192 + i * 32),s.mem,s.caller)
    let env := {s.env with oracle := fun j => if j = i then v else s.env.oracle j}
    exercise rt copy t (i+1) (fun j => if j = i then ev.width else w j) ⟨m,env,caller⟩
  | _,_,_,s => s

def trial (l : Layout) : TestState :=
  let recv : W := 512
  let req : W := 1024
  let memory : Mem := fun _ => 0
  let m := ((memory.write recv 4 2048).write (recv + BitVec.ofNat 64 l.child) 4 4096).write req 8 19 |>.write 4096 4 4096
  ⟨m,⟨(fun r => if r = 0 then recv else req),fun _ => 0,fun _ => 0⟩,6144⟩

def test (rt : Runtime) (t : Tree) (l : Layout) (copy : Bool) : TestState :=
  exercise rt copy t 0 (fun _ => 8) (trial l)
end HaleWasm.Trace
namespace HaleWasm.Trace
open HaleTrace
local instance (a p : W) : Decidable (misses a p) := by unfold misses; infer_instance

open Dispatch (proper correct checked)

def Sample (l : Layout) (rt : Runtime) (t : Tree) (copy : Bool) : Prop :=
  let m := (trial l).mem
  let e := (test rt t l copy).env
  let ds := (t.run 128 e 0 (fun _ => 8)).1
  ∃ n, Live l rt e m n ds ∧ (allocated rt.alloc ds).length = (if copy then 2 else 1)

theorem checkSample {l : Layout} {rt : Runtime} {t : Tree} {copy : Bool}
    (ok : let m := (trial l).mem
          let e := (test rt t l copy).env
          let ds := (t.run 128 e 0 (fun _ => 8)).1
          let pts := l.words e m
          let outs := allocated rt.alloc ds
          correct rt none ds = true ∧
          (playback m ds).isSome = true ∧ outs.length = (if copy then 2 else 1) ∧
          (e.reg 0 ≠ 0 ∧ (e.reg 0).toNat + l.child + 4 ≤ 2^32) ∧
          (e.reg 1 ≠ 0 ∧ (e.reg 1).toNat + 8 ≤ 2^32) ∧
          (m.word (e.reg 0) &&& mask 4 ≠ 0) ∧
          (m.word (l.base e m) &&& mask 4 ≠ 0) ∧
          (l.base e m ≠ 0 ∧ (l.offsets.all fun k => decide ((l.base e m).toNat + k + 8 ≤ 2^32)) = true) ∧
          ds.all proper = true ∧
          ((outs).all fun p => decide (p ≠ 0 ∧ p.toNat + 8 ≤ 2^32 ∧ p.toNat % 16 = 0)) = true ∧
          ((pts ++ outs).all fun p => decide (misses p (e.reg 0))) = true ∧
          ((pts ++ outs).all fun p => decide (misses p (l.base e m))) = true ∧
          ((pts ++ outs).all fun p => decide (apartW p (e.reg 1))) = true ∧
          ((pts ++ outs).all fun p => decide (misses p (l.link e))) = true ∧
          (pts.all fun p => pts.all fun q => decide (p ≠ q → apartW p q)) = true ∧
          (outs.all fun p => pts.all fun q => decide (apartW p q)) = true ∧ outs.Nodup ∧
          (outs.all fun p => outs.all fun q => decide (p ≠ q → apartW p q)) = true) :
    Sample l rt t copy := by
  obtain ⟨qs,run,count,self,req,parent,ch,child,replies,out,header,cf,input,link,sep,fresh,diff,apart⟩ := ok
  simp only [List.all_eq_true,decide_eq_true_eq] at child out header cf input link sep fresh apart
  obtain ⟨m,h⟩ := Option.isSome_iff_exists.mp run
  refine ⟨m,⟨checked qs,playback_steps h [],self,req,parent,ch,child,?_,out,header,cf,input,link,sep,fresh,diff,apart⟩,count⟩
  intro f xs vs r mem
  exact of_decide_eq_true (List.all_eq_true.mp replies _ mem)
end HaleWasm.Trace
open HaleWasm.Trace WasmService1
set_option synthInstance.maxSize 4096
set_option maxRecDepth 8192
set_option maxHeartbeats 6000000
example : Sample locations (runtime artifactBytes) serviceTree true := checkSample (by decide +kernel)
example : Sample locations (runtime artifactBytes) serviceTree false := checkSample (by decide +kernel)

-- A cleared override permits a nonzero fallback. Wrong routing has
-- to fail at the call, not by eliminating this possible execution.
example : truthful ⟨1,2,3,4,5,[6]⟩ (some 11)
    [.call 2 [0] [] 0,.call 1 [] [] 19] := by simp [truthful]
-- Destroying the active override makes the fallback observable before
-- the next setter. Releasing an unrelated child leaves the override.
example : truthful ⟨1,2,3,4,5,[6]⟩ (some 11)
    [.call 4 [11] [] 0,.call 1 [] [] 19] := by simp [truthful]
example : ¬truthful ⟨1,2,3,4,5,[6]⟩ (some 11)
    [.call 4 [12] [] 0,.call 1 [] [] 19] := by simp [truthful]
example {s : Caller} {a : Env} {o : Observer Unit Nat} (f : Int)
    (xs : List HaleTrace.W) (r : HaleTrace.W) (visible : o.call f xs r ≠ []) :
    ¬Private locations a s s.mem [.call f xs [] r] := by
  intro h
  exact visible (by simpa [traffic] using no_calls o h.run)

-- Changing just the order of two observations cannot pass as the same
-- answered attempt, even with an identical final state and receipt.
open HaleCore.Retry in
example {S : Type} (rt : HaleWasm.Trace.Runtime) (body : Tree) (a : Env)
    (view : Env → Mem → S) (s u : Caller) (x : HaleTrace.W × Unit) (v : HaleTrace.W) :
    ¬attempts locations rt body a view
      (⟨fun _ _ _ _ => [1,2],fun _ _ => [],fun _ _ _ => []⟩ : Observer S Nat)
      s x u (.answer (some v)) [2,1] := by
  rintro (⟨_,_,_,_,_,_,_,_,_,_,_,h⟩ | ⟨_,h,_⟩) <;> simp at h

-- A refusal can carry its own event and cannot be erased as a private step.
open HaleCore.Retry in
example {S : Type} (rt : HaleWasm.Trace.Runtime) (body : Tree) (a : Env)
    (view : Env → Mem → S) (s u : Caller) (x : HaleTrace.W × Unit) :
    ¬attempts locations rt body a view
      (⟨fun _ _ _ _ => [],fun _ _ => [42],fun _ _ _ => []⟩ : Observer S Nat)
      s x u .refused [] := by
  rintro (⟨_,_,_,_,_,_,_,_,_,h,_⟩ | ⟨_,_,h⟩) <;> simp at h

-- Exercise the scalar ABI independently of receipt pointers. At zero
-- the request cannot serve as a live Wasm32 address. A negative request
-- also exercises the signed select on a distinct stored word.
namespace HaleWasm.Trace.Scalar
open HaleWasm.Trace.Dispatch (proper correct checked)
open HaleTrace
local instance (a p : W) : Decidable (misses a p) := by unfold misses; infer_instance

def supply (l : Layout) (rt : Runtime) (body : Tree) (x : W) : Env :=
  let a := trial l
  let e := {a.env with reg := fun r => if r = 1 then x else a.env.reg r}
  (exercise rt false body 0 (fun _ => 8) {a with env := e}).env

theorem sample {l : Layout} {rt : Runtime} {body : Tree} {x : W}
    (ok : let m := (trial l).mem
          let e := supply l rt body x
          let ds := (body.run 128 e 0 (fun _ => 8)).1
          let pts := l.words e m
          e.reg 1 = x ∧ correct rt none ds = true ∧ (playback m ds).isSome = true ∧
          (e.reg 0 ≠ 0 ∧ (e.reg 0).toNat + l.child + 4 ≤ 2^32) ∧
          (m.word (e.reg 0) &&& mask 4 ≠ 0) ∧
          (m.word (l.base e m) &&& mask 4 ≠ 0) ∧
          (l.base e m ≠ 0 ∧ (l.offsets.all fun k => decide ((l.base e m).toNat + k + 8 ≤ 2^32)) = true) ∧
          ds.all proper = true ∧
          (pts.all fun p => decide (misses p (e.reg 0))) = true ∧
          (pts.all fun p => decide (misses p (l.base e m))) = true ∧
          (pts.all fun p => decide (misses p (l.link e))) = true ∧
          (pts.all fun p => pts.all fun q => decide (p ≠ q → apartW p q)) = true) :
    ∃ (e : Env) (m n : Mem), e.reg 1 = x ∧ Ready l rt e m n (body.run 128 e 0 (fun _ => 8)).1 := by
  obtain ⟨reg,qs,run,self,parent,ch,child,replies,header,cf,link,sep⟩ := ok
  simp only [List.all_eq_true,decide_eq_true_eq] at child header cf link sep
  obtain ⟨n,h⟩ := Option.isSome_iff_exists.mp run
  refine ⟨supply l rt body x,(trial l).mem,n,reg,checked qs,?_,self,parent,ch,child,?_,header,cf,link,sep⟩
  · suffices ∀ ds m, playback m ds = some n → Replay (keep l (supply l rt body x) (trial l).mem) m ds n from
      this _ _ h
    intro ds
    induction ds with
    | nil => intro m eq; cases eq; exact .done _
    | cons d ds ih =>
      intro m eq
      cases d with
      | call => exact .call ⟨rfl,rfl,rfl,fun _ _ => rfl⟩ (ih m eq)
      | store => exact .store (ih _ eq)
      | load =>
        rw [playback] at eq
        split at eq
        · exact .load (by assumption) (ih m eq)
        · contradiction
  · intro f xs vs r mem
    exact of_decide_eq_true (List.all_eq_true.mp replies _ mem)
end HaleWasm.Trace.Scalar

example : ∃ (e : Env) (m n : Mem), e.reg 1 = 0 ∧
    Scalar.Ready WasmService2.locations (runtime artifactBytes) e m n
      (WasmService2.serviceTree.run 128 e 0 (fun _ => 8)).1 :=
  Scalar.sample (by decide +kernel)

example : ∃ (e : Env) (m n : Mem), e.reg 1 = -4 ∧
    Scalar.Ready WasmService5.locations (runtime artifactBytes) e m n
      (WasmService5.serviceTree.run 128 e 0 (fun _ => 8)).1 :=
  Scalar.sample (by decide +kernel)

-- The generated proof exported for each pair selected the successful
-- branch. The exact words and journal below are independent checks.
example : wasm_lifecycle_0_0_1_available.val = true := rfl
example : wasm_lifecycle_0_10_1_available.val = true := rfl

-- Each replay reaches its source pair and threads one heap through
-- both calls. The source orders the fields as present, key, level.
example : wasm_lifecycle_0_0_1_outcome =
    some ⟨0,18,none,[0,0,0],[1,7,18],[1,7,18]⟩ := by decide +kernel
example : wasm_lifecycle_0_10_1_outcome =
    some ⟨18,27,some 1,[1,7,18],[1,7,27],[1,7,27]⟩ := by decide +kernel

-- Change a prior reply at its retained address in the final heap.
-- The later pair and both of its own receipts stay unchanged.
open HaleWasm.Trace HaleWasm.Trace.Dispatch in
def priorWords : Option (List HaleWord.W × Bool × Bool) := do
  let (cursor,pre,_) ← wasm_lifecycle_0_10_1_registered
  let xs ← service_1_intervals
  let i ← xs.find? (selected artifactBytes lifecycleTrace_0 lifecycle_0_10_1_segment cursor)
  let e ← followPair artifactBytes i pre
  let earlier ← pre.prior.head?
  let h := e.finish.heap
  let world := h.world.write earlier.pointer 8 (earlier.receipt+1)
  let changed := {e.finish with heap := {h with world}}
  return (pre.receipts.reverse,pre.readable e.finish,pre.readable changed)

example : priorWords = some ([0,18,18,0],true,false) := by decide +kernel

open HaleWasm.Trace HaleWasm.Trace.Dispatch WasmService1 in
def earlierConnections : Option (List (Nat × Nat) × Bool × Bool × Bool × Bool) := do
  let (cursor,pre,_) ← wasm_lifecycle_0_10_1_registered
  let xs ← service_1_intervals
  let i ← xs.find? (selected artifactBytes lifecycleTrace_0 lifecycle_0_10_1_segment cursor)
  let e ← followPair artifactBytes i pre
  let p :: older := pre.prior | none
  let test := fun (z : Arrival) => connected locations (runtime artifactBytes) serviceTree cursor
    (e.env z) e.first z.prior z
  -- Touch an old receipt and restore it. A final byte comparison
  -- alone cannot distinguish these two overlapping caller stores.
  let overwritten := {pre with writes := (p.pointer,8) :: (p.pointer,8) :: pre.writes}
  let stale := {pre with prior := {p with before := p.after} :: older}
  let wrong := {p.env with reg := fun k => if k == 0 then p.env.reg 0 + 4 else p.env.reg k}
  let moved := {pre with prior := {p with env := wrong} :: older}
  return (pre.prior.reverse.map (fun d => (d.request,d.receipt)),
    test pre,test overwritten,test stale,test moved)

example : earlierConnections =
    some ([(18,0),(18,18),(2^64-9,18),(18,0)],true,false,false,false) := by
  decide +kernel

-- A completed local call and the observation of a provider attempt are
-- distinct. Even with the correct final state, swapping visible events
-- or using the second receipt for the first completion is detectable.
namespace HaleWasm.Trace.Dispatch
private def observed (after : Nat) (notice : Note) (es : List Nat) : Prop :=
  Compared (fun _ _ => [3,5]) (fun _ _ => [8]) (27,()) 18 27 18 after notice es

example : observed 27 (.answer (some 18)) [3,5] := by simp [observed, Compared]
example : ¬ observed 27 (.answer (some 27)) [3,5] := by simp [observed, Compared]
example : ¬ observed 27 (.answer (some 18)) [5,3] := by simp [observed, Compared]
example : observed 18 .refused [8] := by simp [observed, Compared]
example : ¬ observed 27 .refused [8] := by simp [observed, Compared]
example : observed 27 .lost [3,5] ∧ observed 18 .lost [8] := by simp [observed, Compared]
end HaleWasm.Trace.Dispatch

-- Derive the arguments of the last interval from the same forwarded
-- command. The actual earlier receipts and successful assertions
-- have to cross the prefix in order, even when a result was dropped.
open HaleWasm.Trace in
example : (service_1_intervals.bind fun xs => do
    let i ← xs.getLast?
    let (z,x) ← Dispatch.enter artifactBytes wasmServiceCalls [i]
    return (x.toNat,z.prior.reverse.map (fun p => (p.request,p.receipt)),z.passes.reverse)) =
    some (27,[(18,0),(18,18),(2^64-9,18),(18,0)],[2,2,4,4]) := by
  decide +kernel
