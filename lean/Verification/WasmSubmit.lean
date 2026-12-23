/- Observation of an ordinary request sender at its local dispatch
   boundary. A successful insertion and any work that the subsequent
   drain performs are separate obligations. -/
namespace HaleWasm.Trace
open HaleTrace

structure Sender where
  rt : HaleTrace.Runtime
  drain : Int
  tree : Tree

private def senderImpl (b : Bytes) (name subject : List Nat) : Option Sender := do
  let drain := symbol "lotus_bus_queue_drain"
  let pump ← privateIndex b drain
  let w ← readWrapper b name subject [127] [(drain,[127],false)]
  return ⟨w.rt,pump,w.tree⟩

def sender (b : Bytes) (name subject : List Nat) : Sender :=
  (senderImpl b name subject).getD ⟨⟨0,0,[],[]⟩,0,.stuck 0⟩

-- Keep the ordering and return values of the externally significant
-- calls. Ordinary loads and arena calls are silent. A non-frame store
-- and an unknown callee both prevent a certificate.
inductive Observation where
  | request (good : Bool) (result : HaleTrace.W)
  | panic
  | drain
  | forbidden
  deriving DecidableEq

def observe (c : Spec) (drain : Int) : Did → List Observation
  | .call f args words r =>
    if f == c.dispatch then [.request (c.good args words) r]
    else if f == c.panic then [.panic]
    else if f == drain then [.drain]
    else if c.other.contains f then []
    else [.forbidden]
  | .load .. => []
  | .store .. => [.forbidden]

def Sends (c : Spec) (drain : Int) (ds : List Did) (fin : End) : Prop :=
  ∃ r, ds.flatMap (observe c drain) =
    [.request true r, if low 4 r = 0 then .panic else .drain] ∧
    fin = (if low 4 r = 0 then .halt else .ret) ∧
    ∃ p, publications c ds = [p] ∧ c.good p.1 p.2 = true

open HaleSession

/-- The submission prefix only. A drain can advance the worker again.
    The queue contract must witness insertion at the successful call. -/
def Submission (c : Spec) (drain : Int) (ds : List Did) (s : HaleSession.Machine) : Prop :=
  (∃ r, low 4 r ≠ 0 ∧ ds.flatMap (observe c drain) = [.request true r, .drain]) ∧
  (∀ p ∈ publications c ds, c.good p.1 p.2 = true) ∧
  (advance ⟨c.payload⟩ s .submit).1.pending = s.pending + (publications c ds).length ∧
  (advance ⟨c.payload⟩ s .submit).1.visible = s.visible

theorem Sends.submitted {c : Spec} {drain : Int} {ds : List Did}
    (h : Sends c drain ds .ret) (s : HaleSession.Machine) : Submission c drain ds s := by
  obtain ⟨r,calls,fin,p,pubs,good⟩ := h
  by_cases h0 : low 4 r = (0 : HaleTrace.W)
  · rw [ite_eq_left h0] at fin; contradiction
  · exact ⟨⟨r,h0,by simpa only [ite_eq_right h0] using calls⟩, by simpa [pubs] using good,
      by simp [pubs,advance], rfl⟩

theorem Sends.terminal {c : Spec} {drain : Int} {ds : List Did}
    (h : Sends c drain ds .halt) :
    ∃ r, low 4 r = 0 ∧ ds.flatMap (observe c drain) = [.request true r, .panic] := by
  obtain ⟨r,calls,fin,_⟩ := h
  by_cases h0 : low 4 r = (0 : HaleTrace.W)
  · exact ⟨r,h0,by simpa only [ite_eq_left h0] using calls⟩
  · rw [ite_eq_right h0] at fin; contradiction

end HaleWasm.Trace

-- Check dispatches against the shared payload contract and branches
-- against the call result that actually reached the operand stack.
namespace HaleWasm.Trace
open HaleTrace

private inductive Stage where
  | initial
  | waiting (site : Nat)
  | failure
  | success
  | drained
  deriving DecidableEq

private def payloadOK (rt : HaleTrace.Runtime) (h : Expect) (args : List Term)
    (passed : List (Int × Nat × Term)) : Bool :=
  match args with
  | [_, .image p, .frame a, .lit 8, _, .lit k, .lit 0] =>
    rt.subjects.contains p && k == h.key && passed.lookup a == some (8,.lit h.payload)
  | _ => false

private def verifies (rt : HaleTrace.Runtime) (h : Expect) (drain : Int) : Tree → Nat → Stage → Bool
  | .ret _, _, stage => stage == .drained
  | .halt, _, _ | .stuck _, _, _ => false
  | .branch c y n, i, st =>
    match st with
    | .waiting j =>
      if c == ⟨4,.result j,.lit 0,.eq⟩ then
        verifies rt h drain y i .failure && verifies rt h drain n i .success
      else verifies rt h drain y i st && verifies rt h drain n i st
    | _ => verifies rt h drain y i st && verifies rt h drain n i st
  | .step (.store ..) _, _, _ => false
  | .step (.load ..) t, i, st => verifies rt h drain t (i+1) st
  | .step (.call f args passed) t, i, st =>
    if f == rt.dispatch then
      st == .initial && payloadOK rt h args passed && verifies rt h drain t (i+1) (.waiting i)
    else if f == rt.panic then
      st == .failure && (match t with | .halt => true | _ => false)
    else if f == drain then
      st == .success && verifies rt h drain t (i+1) .drained
    else rt.other.contains f && verifies rt h drain t (i+1) st

private def Tail (c : Spec) (d : Int) (ds : List Did) (fin : End)
    (events : List Observation) (ending : End) : Prop :=
  ds.flatMap (observe c d) = events ∧ fin = ending ∧ publications c ds = []

private def Remaining (c : Spec) (d : Int) (e : Env) (ds : List Did) (fin : End) : Stage → Prop
  | .initial => Sends c d ds fin
  | .waiting j =>
    if low 4 (e.oracle j) = 0 then Tail c d ds fin [.panic] .halt
    else Tail c d ds fin [.drain] .ret
  | .failure => Tail c d ds fin [.panic] .halt
  | .success => Tail c d ds fin [.drain] .ret
  | .drained => Tail c d ds fin [] .ret

private theorem silent {c : Spec} {d : Int} {e : Env} {ds : List Did} {fin : End}
    {st : Stage} {a : Did} (obs : observe c d a = []) (pub : publications c (a :: ds) = publications c ds)
    (ok : Remaining c d e ds fin st) : Remaining c d e (a :: ds) fin st := by
  cases st <;> simpa only [Remaining,Sends,Tail,List.flatMap_cons,obs,List.nil_append,pub] using ok

private theorem dispatched {c : Spec} {d : Int} {e : Env} {ds : List Did} {fin : End}
    {i : Nat} {args : List HaleTrace.W} {passed : List (HaleTrace.W × Nat × HaleTrace.W)}
    (good : c.good args passed = true)
    (ok : Remaining c d e ds fin (.waiting i)) :
    Remaining c d e (.call c.dispatch args passed (e.oracle i) :: ds) fin .initial := by
  refine ⟨e.oracle i, ?_⟩
  simp only [Remaining,Tail] at ok
  split at ok <;> simp [observe,publications,ok.1,ok.2.1,ok.2.2, *] <;> assumption

private theorem payload {rt : HaleTrace.Runtime} {h : Expect} {args : List Term}
    {passed : List (Int × Nat × Term)} (ok : payloadOK rt h args passed = true)
    (e : Env) (w : Nat → Nat) :
    (spec rt 0 h e).good (args.map fun a => a.eval 128 w e)
      (passed.map fun p => (e.reg 128 + BitVec.ofInt 64 p.1, p.2.1, p.2.2.eval 128 w e)) = true := by
  unfold payloadOK at ok
  split at ok
  · rename_i q p a sr k
    simp only [Bool.and_eq_true,beq_iff_eq,List.contains_iff_mem] at ok
    obtain ⟨⟨hsub,rfl⟩,hpay⟩ := ok
    have h1 : BitVec.ofInt 64 p ∈ rt.subjects.map (BitVec.ofInt 64) :=
      List.mem_map.mpr ⟨p,hsub,rfl⟩
    have h2 : (e.reg 128 + BitVec.ofInt 64 a, 8, BitVec.ofNat 64 h.payload) ∈
        passed.map fun p => (e.reg 128 + BitVec.ofInt 64 p.1,p.2.1,p.2.2.eval 128 w e) :=
      List.mem_map.mpr ⟨(a,8,.lit h.payload),mem_of_lookup hpay,rfl⟩
    simp [Spec.good,spec,Term.eval,h1,h2]
  · contradiction

private theorem correct (rt : HaleTrace.Runtime) (h : Expect) (d : Int) (e : Env) (t : Tree) :
    ∀ i st w, verifies rt h d t i st = true →
      Remaining (spec rt 0 h e) d e (t.run 128 e i w).1 (t.run 128 e i w).2 st := by
  induction t with
  | stuck | halt => intros; contradiction
  | ret =>
    intro i st w chk
    simp [verifies] at chk
    subst st
    simp [Remaining,Tail,Tree.run,publications]
  | branch c y n iy ino =>
    intro i st w chk
    simp only [verifies] at chk
    rw [Tree.run]
    split at chk
    · rename_i j
      split at chk
      · rename_i cond
        simp only [beq_iff_eq] at cond
        subst c
        simp only [Bool.and_eq_true] at chk
        simp [Test.holds,Term.eval,Rel.test,Remaining,low]
        split
        · exact iy _ _ _ chk.1
        · exact ino _ _ _ chk.2
      · simp only [Bool.and_eq_true] at chk
        split
        · exact iy _ _ _ chk.1
        · exact ino _ _ _ chk.2
    · simp only [Bool.and_eq_true] at chk
      split
      · exact iy _ _ _ chk.1
      · exact ino _ _ _ chk.2
  | step ev t ih =>
    intro i st w chk
    rw [Tree.run]
    cases ev with
    | store => contradiction
    | load => exact silent rfl rfl (ih _ _ _ chk)
    | call f args passed =>
      simp only [verifies] at chk
      split at chk
      · rename_i disp
        simp only [Bool.and_eq_true,beq_iff_eq] at chk disp
        subst f
        obtain ⟨⟨rfl,good⟩,next⟩ := chk
        exact dispatched (payload good e w) (ih _ _ _ next)
      · rename_i nd
        split at chk
        · rename_i panic
          simp only [Bool.and_eq_true,beq_iff_eq] at chk panic
          subst f
          obtain ⟨rfl,closed⟩ := chk
          cases t <;> try contradiction
          all_goals simp [Remaining,Tail,Tree.run,Event.did,observe,publications,spec,nd]
        · rename_i np
          split at chk
          · rename_i drain
            simp only [Bool.and_eq_true,beq_iff_eq] at chk drain
            subst f
            obtain ⟨rfl,next⟩ := chk
            have hdone := ih _ _ (fun j => if j = i then 8 else w j) next
            simp only [Remaining,Tail] at hdone
            simp [Remaining,Tail,Event.did,Event.width,observe,publications,nd,np,
              show (spec rt 0 h e).dispatch = rt.dispatch from rfl,
              show (spec rt 0 h e).panic = rt.panic from rfl,hdone.1,hdone.2]
          · rename_i nq
            simp only [Bool.and_eq_true] at chk
            apply silent _ _ (ih _ _ _ chk.2)
            · simpa [Event.did,observe,spec,nd,np,nq] using chk.1
            · simp [Event.did,publications,spec,nd]

def Sender.check (s : Sender) (h : Expect) : Bool :=
  verifies s.rt h s.drain s.tree 0 .initial

theorem Sender.checked {s : Sender} {h : Expect} (ok : s.check h = true) (e : Env) :
    Sends (spec s.rt 0 h e) s.drain
      (s.tree.run 128 e 0 (fun _ => 8)).1 (s.tree.run 128 e 0 (fun _ => 8)).2 :=
  correct s.rt h s.drain e s.tree 0 .initial _ ok

end HaleWasm.Trace

/- A sequence of matching sender and worker invocations, on one
   live receiver. The queue supplies the pairing. The state relation
   links the first marker load of each run to the previous commit. -/
namespace HaleWasm.Trace
open HaleTrace

structure Route where
  sender : Sender
  worker : Wrapper
  retired : Nat
  marker : Nat
  key : Nat

structure Attempt where
  send : Env
  handle : Env
  thread : Nat

namespace Route

-- Follow each queue operand back to the four-byte load that supplied
-- it on this path. A constant or a different reload cannot establish
-- routing to the same slot. Reads on distinct paths use distinct maps.
private def queueSlots (dispatch drain : Int) (site : Nat)
    (loads : List (Nat × Int)) : Tree → Option (List Int)
  | .step (.load (.image p) 4) t =>
    queueSlots dispatch drain (site+1) ((site,p) :: loads) t
  | .step (.call f args _) t => do
    let rest ← queueSlots dispatch drain (site+1) loads t
    if f != dispatch && f != drain then return rest
    let some (.read i) := args.head? | none
    return (← loads.lookup i) :: rest
  | .step _ t => queueSlots dispatch drain (site+1) loads t
  | .branch _ y n => do
    return (← queueSlots dispatch drain site loads y) ++
      (← queueSlots dispatch drain site loads n)
  | .stuck _ => none
  | _ => some []

/-- The two dispatch sites and the drain read the queue from one slot.
    Its identity and stability remain runtime assumptions. -/
def sameQueue (srcEntry : Sender) (dstEntry : Wrapper) : Bool :=
  let src := queueSlots srcEntry.rt.dispatch srcEntry.drain 0 [] srcEntry.tree
  let dst := queueSlots dstEntry.rt.dispatch srcEntry.drain 0 [] dstEntry.tree
  match src, dst with
  | some (p :: ps), some (q :: qs) =>
    srcEntry.rt.dispatch == dstEntry.rt.dispatch && p == q &&
      0 ≤ p && p + 4 ≤ 2^32 && (ps ++ qs).all (· == p)
  | _, _ => false

def commonQueue (r : Route) : Bool := sameQueue r.sender r.worker

def handler (r : Route) : HaleSession.Handler := ⟨BitVec.ofNat 64 r.key⟩

def request (r : Route) (e : Env) := spec r.sender.rt 0 ⟨0,0,r.key,r.key⟩ e
def reply (r : Route) (e : Env) := spec r.worker.rt 0 ⟨r.retired,r.marker,r.key,r.key⟩ e
def submitRun (r : Route) (e : Env) := r.sender.tree.run 128 e 0 (fun _ => 8)
def workerRun (r : Route) (e : Env) := r.worker.tree.run 128 e 0 (fun _ => 8)

/-- A drain schedules one invocation before the next send. These are
    the shared transitions for insertion, acquisition and handling. -/
def acquire (r : Route) (s : HaleSession.Machine) (w : Nat) :=
  let queue := (HaleSession.advance r.handler s .submit).1
  (HaleSession.advance r.handler queue (.enter w)).1

def next (r : Route) (s : HaleSession.Machine) (w : Nat) :=
  served r.handler (r.acquire s w) w

def Matches (r : Route) (s : HaleSession.Machine) (a : Attempt) : Prop :=
  (r.submitRun a.send).2 = .ret ∧ (r.workerRun a.handle).2 = .ret ∧
  Canonical 128 a.handle r.worker.tree 0 (fun _ => 8) ∧
  ∀ m, HaleTrace.follow (r.reply a.handle) (r.workerRun a.handle).1 {} = some m →
    (∀ v, m.rv = some v → v = 0) ∧ s.seen = (m.mv == some 1)

def Paired (r : Route) (s : HaleSession.Machine) : List Attempt → Prop
  | [] => True
  | a :: xs => r.Matches s a ∧ r.Paired (r.next s a.thread) xs

def requests (r : Route) (a : Attempt) :=
  (publications (r.request a.send) (r.submitRun a.send).1).length

def replies (r : Route) (a : Attempt) :=
  (publications (r.reply a.handle) (r.workerRun a.handle).1).length

theorem count (r : Route)
    (sent : ∀ e, Sends (r.request e) r.sender.drain (r.submitRun e).1 (r.submitRun e).2)
    (handled : ∀ e, Canonical 128 e r.worker.tree 0 (fun _ => 8) →
      accepts (r.reply e) (r.workerRun e).1 (r.workerRun e).2 {} = true)
    (xs : List Attempt) (s : HaleSession.Machine)
    (idle : s.phase = .idle) (empty : s.pending = 0) (ok : r.Paired s xs) :
    (xs.map r.requests).sum = xs.length ∧
    (xs.map r.replies).sum = if s.seen || xs.isEmpty then 0 else 1 := by
  induction xs generalizing s with
  | nil => simp
  | cons a xs ih =>
    obtain ⟨⟨normal,ret,canonical,observed⟩,rest⟩ := ok
    have submit := sent a.send
    rw [normal] at submit
    obtain ⟨_,_,_,_,one,_⟩ := submit
    have req : r.requests a = 1 := by simp [requests,one]
    have accept := handled a.handle canonical
    rw [ret] at accept
    obtain ⟨m',path,_,step⟩ := run_serves r.handler accept
    obtain ⟨live,seen⟩ := observed m' path
    have entry : r.acquire s a.thread = {s with phase := .held a.thread} := by
      simp [acquire,HaleSession.advance,idle,empty]
    obtain ⟨done,marked,published⟩ := step _ a.thread
      (show (r.acquire s a.thread).phase = .held a.thread by rw [entry]) live
      (by rw [entry]; exact seen)
    have pending : (r.next s a.thread).pending = 0 := by
      cases b : s.seen <;> simp [next,entry,served,HaleSession.advance,b,empty]
    have rep : r.replies a = if s.seen then 0 else 1 := by
      have len := congrArg List.length published
      rw [entry] at len
      cases b : s.seen <;>
        simp [served,HaleSession.advance,b] at len <;>
        simp [replies] <;> omega
    obtain ⟨requests',replies'⟩ := ih _ done pending rest
    simp [req,rep,requests',replies',marked,Nat.add_comm]

end Route
end HaleWasm.Trace
