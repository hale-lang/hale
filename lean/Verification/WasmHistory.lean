namespace HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)
open HaleCore.Retry

-- Replies may escape to the caller. These histories keep every returned
-- receipt live, including one whose acknowledgement was lost. Later
-- runtime operations must respect the caller's retained allocations.
structure Caller where
  mem : Mem
  held : List W

def Caller.keeps (s t : Caller) : Prop :=
  ∀ p ∈ s.held, p ∈ t.held ∧ t.mem.word p = s.mem.word p

-- Private traffic is confined to loads and whole writes disjoint from
-- the observed fields, both headers, the child link and prior receipts.
-- The absence of calls excludes notification, refusal and loss. Every
-- intermediate write must be private, even if a later write undoes it.
structure Private (l : Layout) (a : Env) (s : Caller) (m : Mem) (ds : List Did) : Prop where
  run : Replay (fun _ _ => False) s.mem ds m
  header : ∀ p k v, Did.store p k v ∈ ds → k = 8 ∧ misses p (a.reg 0)
  link : ∀ p k v, Did.store p k v ∈ ds → k = 8 ∧ misses p (l.link a)
  child : ∀ p k v, Did.store p k v ∈ ds → k = 8 ∧ misses p (l.base a s.mem)
  state : ∀ p ∈ l.words a s.mem, Away p ds
  saved : ∀ p ∈ s.held, Away p ds

def Reads {S : Type} (l : Layout) (view : Env → Mem → S) : Prop :=
  ∀ a m n, l.base a n = l.base a m → (∀ p ∈ l.words a m, n.word p = m.word p) →
    view a n = view a m

variable {S E : Type} {l : Layout} {a : Env} {view : Env → Mem → S}
  {s t : Caller} {m : Mem} {ds : List Did}

theorem Private.same (h : Private l a s m ds) (reads : Reads l view) :
    view a m = view a s.mem ∧
    m.word (a.reg 0) &&& mask 4 = s.mem.word (a.reg 0) &&& mask 4 ∧
    m.word (l.base a s.mem) &&& mask 4 = s.mem.word (l.base a s.mem) &&& mask 4 ∧
    ∀ p ∈ s.held, m.word p = s.mem.word p := by
  refine ⟨reads _ _ _ (l.agree _ _ _ (unchanged h.run (by simp) h.link)) ?_,
    unchanged h.run (by simp) h.header,unchanged h.run (by simp) h.child,?_⟩
  · exact fun p hp => untouched h.run (fun _ _ h => h.elim) (h.state p hp)
  · exact fun p hp => untouched h.run (fun _ _ h => h.elim) (h.saved p hp)

-- These are the ordered observations at the invocation boundary.
-- The completed observer consumes actual bytes even for a lost reply.
-- No ordering of compiler-private subexpressions is exposed.
structure Observer (S E : Type) where
  done : S → W × Unit → S → Option W → List E
  stopped : S → W × Unit → List E
  call : Int → List W → W → List E

abbrev Method (S : Type) := S → W × Unit → S × Option W

def Observer.events (o : Observer S E) (step : Method S) (s : S) (x : W × Unit) :=
  o.done s x (step s x).1 (step s x).2

def seen (view : Env → Mem → S) (a : Env) (s : Caller) := view a s.mem

-- Project any external calls encountered during a private step. The
-- actual replay, rather than an empty event list in the specification,
-- rules out such a call. The same state projection applies to all steps.
def traffic (o : Observer S E) : Did → List E
  | .call f xs _ r => o.call f xs r
  | _ => []

def inner (l : Layout) (a : Env) (o : Observer S E) : Internal Caller (W × Unit) E :=
  fun s _ t events => t.held = s.held ∧ ∃ ds,
    Private l a s t.mem ds ∧ events = ds.flatMap (traffic o)

theorem no_calls (o : Observer S E) {b c : Mem}
    (path : Replay (fun _ _ => False) b ds c) :
    ds.flatMap (traffic o) = [] := by
  induction path with
  | done => rfl
  | load _ _ ih | store _ ih => simpa [traffic] using ih
  | call impossible _ _ => exact impossible.elim

theorem quiet (reads : Reads l view) (a : Env) (o : Observer S E) :
    Silent (seen view a) (inner l a o) := by
  rintro s x t events ⟨_,ds,h,rfl⟩
  exact ⟨(h.same reads).1,no_calls o h.run⟩

-- One memory threads through all attempts. A refusal or pre-entry loss
-- is still a recorded attempt. A successful invocation may be followed
-- by either delivery or loss. The transport chooses the notice.
def attempts (l : Layout) (rt : Runtime) (body : Tree) (a : Env)
    (view : Env → Mem → S) (o : Observer S E) :
    Action Caller (W × Unit) (Option W) E :=
  fun s x t notice events =>
    (∃ (e : Env) (p : W),
      e.reg 0 = a.reg 0 ∧ s.mem.word (e.reg 1) = x.1 ∧
      Live l rt e s.mem t.mem (body.run 128 e 0 (fun _ => 8)).1 ∧
      Steps (l.keep e s.mem) s.held s.mem (body.run 128 e 0 (fun _ => 8)).1 t.mem ∧
      (∀ q ∈ s.held, Away q (body.run 128 e 0 (fun _ => 8)).1) ∧
      body.value 128 e 0 (fun _ => 8) = some p ∧
      t.held = p :: s.held ∧
      (notice = .answer (some (t.mem.word p)) ∨ notice = .lost) ∧
      (body.run 128 e 0 (fun _ => 8)).1.flatMap (traffic o) = [] ∧
      events = o.done (view a s.mem) x (view a t.mem) (some (t.mem.word p))) ∨
    (t = s ∧ (notice = .refused ∨ notice = .lost) ∧
      events = o.stopped (view a s.mem) x)

variable {rt : Runtime} {body : Tree} {step : Method S} {x : W × Unit}
  {o : Observer S E} {log : List (Option (Notice (Option W)) × List E)}

theorem held_history (reads : Reads l view)
    (path : HaleCore.Retry.History (steps (attempts l rt body a view o) (inner l a o)) x s log t) :
    s.keeps t := by
  induction path with
  | start => exact fun _ h => ⟨h,rfl⟩
  | @next log t u notice events _ call ih =>
    intro p hp
    obtain ⟨kept,eq⟩ := ih p hp
    cases notice with
    | none =>
      obtain ⟨held,ds,hidden,_⟩ := call
      rw [held]
      exact ⟨kept,((hidden.same reads).2.2.2 p kept).trans eq⟩
    | some r =>
      rcases call with ⟨e,q,_,_,_,protection,frame,_,held,_⟩ | ⟨rfl,_⟩
      · rw [held]
        exact ⟨List.mem_cons_of_mem q kept,
          (untouched (protection.kept kept) (fun _ _ h => h) (frame p kept)).trans eq⟩
      · exact ⟨kept,eq⟩

-- The final caller can read *all* completed receipts in newest-first
-- order, even when it started empty. A loss can arise before entry
-- (no receipt) or after commit (one retained receipt). Silent steps
-- and refusals never contribute a receipt.
inductive Captured (initial : List W) :
    List (Option (Notice (Option W)) × List E) → List W → Prop
  | start : Captured initial [] initial
  | unchanged {log words n events} : Captured initial log words →
      (n = none ∨ n = some .refused ∨ n = some .lost) →
      Captured initial (log ++ [(n,events)]) words
  | completed {log words n events v} : Captured initial log words →
      (n = .answer (some v) ∨ n = .lost) →
      Captured initial (log ++ [(some n,events)]) (v :: words)

def Caller.receipts (s : Caller) := s.held.map s.mem.word

theorem captured (reads : Reads l view)
    (path : HaleCore.Retry.History (steps (attempts l rt body a view o) (inner l a o)) x s log t) :
    Captured s.receipts log t.receipts := by
  induction path with
  | start => exact .start
  | @next log t u notice events prev call ih =>
    have one : HaleCore.Retry.History (steps (attempts l rt body a view o) (inner l a o))
        x t [(notice,events)] u := .next .start call
    have kept := held_history reads one
    have eq : t.held.map u.mem.word = t.receipts :=
      List.map_congr_left (fun p hp => (kept p hp).2)
    cases notice with
    | none =>
      have same : u.receipts = t.receipts := by unfold Caller.receipts; rw [call.1]; exact eq
      rw [same]
      exact .unchanged ih (.inl rfl)
    | some n =>
      rcases call with ⟨e,p,_,_,_,_,_,_,held,seen,_⟩ | ⟨rfl,stopped,_⟩
      · have added : u.receipts = u.mem.word p :: t.receipts := by
          unfold Caller.receipts
          rw [held,List.map_cons,eq]
          rfl
        rw [added]
        exact .completed ih seen
      · apply Captured.unchanged ih
        rcases stopped with rfl|rfl
        · exact .inr (.inl rfl)
        · exact .inr (.inr rfl)

theorem Answers.simulates (answer : Answers l view rt body step)
    (depends : ∀ a b : Env, a.reg 0 = b.reg 0 → ∀ m, view a m = view b m)
    (a : Env) (o : Observer S E) :
    Simulates (seen view a) (attempts l rt body a view o)
      (allowedWith step (o.events step) o.stopped) := by
  intro s x t notice events h
  unfold seen
  rcases h with ⟨e,p,self,word,live,_,_,ret,_,observed,_,ordered⟩ | ⟨rfl,stopped,ordered⟩
  · obtain ⟨_,q,hq,_,_,call⟩ := answer e s.mem t.mem live
    rw [ret] at hq
    cases hq
    rw [depends e a self s.mem,depends e a self t.mem,word] at call
    left
    rw [show step (view a s.mem) x = _ from call,Observer.events,show step (view a s.mem) x = _ from call]
    exact ⟨rfl,observed,ordered⟩
  · exact .inr ⟨rfl,stopped,ordered⟩

end HaleWasm.Trace
