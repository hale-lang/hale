namespace HaleWasm.Trace.Keyed
open HaleTrace hiding State W
open HaleWord (W)
open HaleHistory.Keyed

theorem Visible.contract {w : Worker} {table : W} {value : W → W} {ds : List Did}
    {s t : State} (host : Visible w table value ds s t) : Contract w table value ds s t := by
  unfold Contract
  unfold Visible at host
  induction ds generalizing s with
  | nil => exact host
  | cons d tail ih =>
    cases ok : w.important d <;> simp only [ok, Bool.false_eq_true, ite_true, ite_false,
      List.filter_cons, List.foldr_cons] at host ⊢
    · exact ⟨s,rfl,ih host⟩
    · obtain ⟨u,effect,rest⟩ := host
      exact ⟨u,effect,ih rest⟩

variable {w : Worker} {x : Input} {l : Layout} {e : Env} {ds : List Did}
  {s t : State} {value : W → W}

def Answered (w : Worker) (s : State) (k : W) (ds : List Did) : Prop :=
  ∀ args frame r, Did.call w.has args frame r ∈ ds → (low 4 r = 0 ↔ k ∉ s.ledger)

theorem Ordered.realizes (diff : w.separate) (ne : w.has ≠ w.insert)
    (order : Ordered l w x e ds) (key : value (x.message + BitVec.ofNat 64 l.keyOffset) = x.id)
    (answers : Answered w s x.id ds) :
    Contract w (x.handle l) value ds s (HaleHistory.Keyed.step direct s x.id .deliver) := by
  apply Visible.contract
  unfold Visible
  obtain ⟨p,r,rest,trace,choice⟩ := order
  have absent := answers [x.handle l,p] [(p,8,x.id)] r
    (List.mem_filter.mp (show Did.call w.has [x.handle l,p] [(p,8,x.id)] r ∈
      ds.filter w.important by rw [trace]; exact List.mem_cons_self)).1
  rw [trace]
  obtain ⟨different,other⟩ := diff
  simp only [List.foldr_cons,Responds]
  refine ⟨s,⟨?_,fun h => (different h).elim,fun h => (ne h).elim⟩,?_⟩
  · intro _ a k args mem
    simp only [List.cons.injEq] at args
    obtain ⟨_,rfl,_⟩ := args
    simp only [List.mem_singleton, Prod.mk.injEq] at mem
    exact ⟨by rw [mem.2.2]; exact absent,rfl⟩
  split at choice
  · rename_i zero
    obtain ⟨args,frame,out,done,pointer,cell,copy,rfl,reply,_,place⟩ := choice
    simp only [List.foldr_cons,List.foldr_nil]
    refine ⟨publish direct s x.id,⟨fun h => (different h.symm).elim,?_,fun h =>
      (other h.symm).elim⟩,mark direct (publish direct s x.id) x.id,
      ⟨fun h => (ne h.symm).elim,fun h => (other h).elim,?_⟩,?_⟩
    · intro _ _ _ k _ arg
      rw [reply.key] at arg
      rw [Option.some.inj arg]
    · intro _ a b k arg read
      simp only [List.cons.injEq] at arg
      rw [← arg.2.1,place.index key] at read
      rw [Option.some.inj read]
    · simp [HaleHistory.Keyed.step,direct,absent.mp zero]
  · subst rest
    have present := Classical.byContradiction (fun miss => ‹low 4 r ≠ 0› (absent.mpr miss))
    simp [HaleHistory.Keyed.step,direct,present]

def Realizable (l : Layout) (a : Sender) (w : Worker) (owner child queue : W) : Prop :=
  ∀ (s : State) (k : W) (args : Nat → W), ∃ p, p.send.reg l.keyLocal = k ∧
    (∀ j, 1 ≤ j → j ≤ 32 → j ≠ l.keyLocal → p.send.reg j = args j) ∧
    Live l a w owner child queue p s (HaleHistory.Keyed.step direct s k .deliver)

theorem Realizable.matchAll {l : Layout} {a : Sender} {w : Worker} {owner child queue : W}
    (possible : Realizable l a w owner child queue) (h : History) :
    ∃ actual, Matched l a w owner child queue direct h (HaleHistory.Keyed.run direct h) actual := by
  induction h with
  | nil => exact ⟨[],.start⟩
  | cons h tail ih =>
    obtain ⟨k,ev⟩ := h
    obtain ⟨actual,prev⟩ := ih
    by_cases delivery : ev = .deliver
    · subst ev
      obtain ⟨p,rfl,_,live⟩ := possible (HaleHistory.Keyed.run direct tail) k (fun _ => 0)
      exact ⟨_, .delivery prev live⟩
    · exact ⟨_,.transport prev delivery rfl⟩
end HaleWasm.Trace.Keyed

namespace HaleWasm.Trace.Keyed
open HaleTrace hiding State W
open HaleWord (W)
open HaleHistory.Keyed

-- Witnesses for the abstract host assumptions. Only Tree.run checks
-- the resulting environment. Non-map call results are opaque here.
def proposal (answer : Did → W) : Tree → Env → Nat → (Nat → Nat) → Env
  | .branch c yes no,e,i,widths =>
    if c.holds 128 widths e then proposal answer yes e i widths
    else proposal answer no e i widths
  | .step ev rest,e,i,widths =>
    let result := answer (ev.did 128 widths e i)
    proposal answer rest {e with oracle := fun j => if i = j then result else e.oracle j}
      (i+1) (fun j => if i = j then ev.width else widths j)
  | _,e,_,_ => e

-- One address assignment witnesses the abstract host predicates. These
-- addresses are never used in the universal refinement statements.
-- The receiver, child, message, queue, sender and stack are distinct.
def startEnv (owner key : W) : Env :=
  ⟨fun i => if i = 0 then owner else if i = 1 then key else if i = 128 then 0x10000 else 0,
    fun _ => 0,fun _ => 0⟩

def arguments (l : Layout) (k : W) (args : Nat → W) : Env :=
  let initial := startEnv 0x25000 0
  {initial with reg := fun j => if j = l.keyLocal then k else
    if 1 ≤ j ∧ j ≤ 32 then args j else initial.reg j}

-- The witness assigns the same queue to every possible sender load.
-- Tree.run still has to use that queue for both dispatch and drain.
def submitEnv (l : Layout) (_a : Sender) (k : W) (args : Nat → W) : Env :=
  {arguments l k args with oracle := fun _ => 0x24000}

def extraWords (l : Layout) (k : W) (args : Nat → W) (off : Nat) :=
  (l.words (arguments l k args))[off/8]?.getD 0

def CanSubmit (l : Layout) (a : Sender) : Prop :=
  ∀ (k : W) (args : Nat → W),
    let e := submitEnv l a k args
    e.reg l.keyLocal = k ∧
    (∀ j, 1 ≤ j → j ≤ 32 → j ≠ l.keyLocal → e.reg j = args j) ∧
    Queue 0x24000 (fun f => f = a.rt.dispatch ∨ f = a.drain)
      (a.tree.run 128 e 0 (fun _ => 8)).1 ∧
    Copied l a e ⟨0x20000,0x23000,0x22000,k,extraWords l k args⟩

-- Specialize the universal sender result to the proposed queue.
-- The copy is the packet read by Submits, so no second symbolic
-- execution is needed under the concrete host assignment.
theorem withSubmission {l : Layout} {a : Sender} (send : Submits l a)
    (queued : ∀ k inputs, Queue 0x24000 (fun f => f = a.rt.dispatch ∨ f = a.drain)
      (a.tree.run 128 (submitEnv l a k inputs) 0 (fun _ => 8)).1)
    (fields : ∀ k inputs, Input.row ⟨0x20000,0x23000,0x22000,k,extraWords l k inputs⟩ l =
      l.words (arguments l k inputs)) :
    Submits l a ∧ CanSubmit l a := by
  refine ⟨send,?_⟩
  intro k inputs
  let e := submitEnv l a k inputs
  have key : e.reg l.keyLocal = k := by simp [e,submitEnv,arguments]
  refine ⟨key,?_,queued k inputs,?_⟩
  · intro j lo hi ne
    simp [submitEnv,arguments,ne,lo,hi]
  · intro args frame mem id row read
    obtain ⟨xs,slots,only,_,actual⟩ := (send e).2.2
    rw [only,List.mem_singleton] at mem
    obtain ⟨rfl,rfl⟩ := Prod.mk.inj mem
    obtain ⟨eq,words⟩ := Prod.mk.inj (Option.some.inj (actual.symm.trans read))
    refine ⟨key.symm.trans eq,?_⟩
    exact (fields k inputs).trans words

def handleEnv (l : Layout) (w : Worker) (k present : W) (other : Nat → W) : Env :=
  let answer : Did → W := fun d => match d with
    | .load p 8 _ => if p = 0x23000 + BitVec.ofNat 64 l.keyOffset then k
        else if 0x23000 ≤ p.toNat then other (p.toNat - 0x23000) else 0
    | .load p 4 _ => if p = 0x20000 + BitVec.ofNat 64 l.child then 0x22000 else 0x24000
    | .call f .. => if f = w.has then present else 1
    | _ => 0
  proposal answer w.wrapper.tree (startEnv 0x20000 0x23000) 0 (fun _ => 8)

def CanHandle (l : Layout) (w : Worker) : Prop :=
  ∀ (s : State) (k : W) (other : Nat → W),
    let e := handleEnv l w k (if k ∈ s.ledger then 1 else 0) other
    let ds := (w.wrapper.tree.run 128 e 0 (fun _ => 8)).1
    Queue 0x24000 (· = w.wrapper.rt.dispatch) ds ∧
    Active l ⟨0x20000,0x23000,0x22000,k,other⟩ e ds ∧ Answered w s k ds

-- Check satisfiability for each delivered record independently of the
-- existence of an ordinary sender in the module.
def Admits (l : Layout) (w : Worker) : Prop :=
  ∀ (s : State) (k : W) (other : Nat → W), ∃ (x : Input) (e : Env) (value : W → W),
    let ds := (w.wrapper.tree.run 128 e 0 (fun _ => 8)).1
    x.id = k ∧ x.other = other ∧ Active l x e ds ∧ (value (x.message + BitVec.ofNat 64 l.keyOffset) = x.id) ∧
    Contract w (x.handle l) value ds s (HaleHistory.Keyed.step direct s k .deliver)

theorem admits (exec : Follows l w) (diff : w.has ≠ w.insert)
    (receive : CanHandle l w) : Admits l w := by
  intro s k other
  let x : Input := ⟨0x20000,0x23000,0x22000,k,other⟩
  let e := handleEnv l w k (if k ∈ s.ledger then 1 else 0) other
  obtain ⟨_,active,answers⟩ := receive s k other
  exact ⟨x,e,fun _ => k,rfl,rfl,active,rfl,
    (exec.2 e x active).2.realizes exec.1 diff rfl answers⟩

theorem realize {a : Sender} {l : Layout} {w : Worker}
    (send : CanSubmit l a) (receive : CanHandle l w) (exec : Follows l w)
    (diff : w.has ≠ w.insert) : Realizable l a w 0x20000 0x22000 0x24000 := by
  intro s k args
  let x : Input := ⟨0x20000,0x23000,0x22000,k,extraWords l k args⟩
  let e := handleEnv l w k (if k ∈ s.ledger then 1 else 0) (extraWords l k args)
  obtain ⟨same,rest,d,c⟩ := send k args
  obtain ⟨q,active,answers⟩ := receive s k (extraWords l k args)
  exact ⟨⟨submitEnv l a k args,e,x,fun _ => k⟩,same,rest,
    ⟨rfl,rfl,by decide,d,q,c,rfl,active,(exec.2 e x active).2.realizes exec.1 diff rfl answers⟩⟩

theorem realizations {a : Sender} {l : Layout} {w : Worker}
    (source : Checked direct) (send : Submits l a) (receive : Follows l w)
    (outgoing : CanSubmit l a) (incoming : CanHandle l w) (diff : w.has ≠ w.insert)
    (h : History) :
    ∃ owner child queue actual, Matched l a w owner child queue direct h
        (HaleHistory.Keyed.run direct h) actual ∧
      actual = (HaleHistory.Keyed.run direct h).replies.map some := by
  obtain ⟨actual,matched⟩ := (realize outgoing incoming receive diff).matchAll h
  exact ⟨_,_,_,actual,matched,(histories source send receive matched).2.1⟩

end HaleWasm.Trace.Keyed
