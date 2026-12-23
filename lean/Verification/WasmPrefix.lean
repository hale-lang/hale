namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)
open HaleCore.Retry HaleCore.Retry.Lifecycle

-- Only caller stores and zero fills are in this list. The method's
-- own stores are checked independently against its decoded trace.
def clearOf (writes : List (Nat × Nat)) (p : W) (n : Nat) : Bool :=
  writes.all fun (q,k) => decide (q+k ≤ p.toNat ∨ p.toNat+n ≤ q)

def sameRow (l : Layout) (a : Env) (r t : Known) : Bool :=
  match r (l.link a) 4, collect r l a with
  | some link, some fields =>
    t (l.link a) 4 == some link && collect t l a == some fields
  | _,_ => false

-- Reconstruct the earlier call's entry from the allocation log at
-- that call. Service reads are through allocated pointers. The
-- caller frame supplies no bytes of a method's heap inputs.
def Arrival.rollback (z : Arrival) (p : Prior) (rest : List Prior) : Arrival :=
  {z with heap := p.before, prior := rest, writes := p.preceding}

def Prior.input (p : Prior) : Request := (BitVec.ofNat 64 p.request, ())
def Prior.result (p : Prior) := BitVec.ofNat 64 p.receipt
def Prior.address (p : Prior) := BitVec.ofNat 64 p.pointer

def separated (z : Arrival) (l : Layout) (a : Env) : Bool :=
  let base := baseOf z.load l a
  let outside := clearOf z.writes
  outside (a.reg 0) 4 && outside (l.link a) 4 && outside base 4 &&
    (fieldsAt l base ++ z.held).all fun x => outside x 8

def previous (z : Arrival) (l : Layout) (rt : Runtime) (body : Tree)
    (c : Cursor) (env a : Env) (p : Prior) (rest : List Prior) : Bool :=
  let fromCall := z.rollback p rest
  let after := {z with heap := p.after}
  let ds := (body.run 128 p.env 0 (fun _ => 8)).1
  match play fromCall.load ds with
  | none => false
  | some out =>
    decide (p.env.reg 0 = a.reg 0 ∧ p.trace = ds ∧
      correct rt (some (BitVec.ofNat 64 p.before.caller)) ds = true ∧
      bodyCheck fromCall.load l rt body c env p.env none fromCall.held p.address = true ∧
      fromCall.load (p.env.reg 1) 8 = some p.input.1 ∧ out p.address 8 = some p.result ∧
      after.load p.address 8 = some p.result ∧
      sameRow l p.env out after.load = true ∧ sameRow l p.env after.load z.load = true ∧
      separated z l p.env = true)

def connected (l : Layout) (rt : Runtime) (body : Tree) (c : Cursor) (env a : Env) :
    List Prior → Arrival → Bool
  | [],_ => true
  | p :: rest,z => previous z l rt body c env a p rest &&
      connected l rt body c env a rest (z.rollback p rest)

variable {S T E : Type} {l : Layout} {rt : Runtime} {body : Tree} {view : Env → Mem → S}
    {o : Observer T E} {step : Method S} {c : Cursor} {env a : Env} {z : Arrival}

theorem Arrival.agrees.sound {x : Arrival} {m : Mem} (h : x.agrees m) : Sound x.load m :=
  fun p k v mem => h p k v (List.mem_cons_of_mem _ mem)

theorem joined {r t : Known} {m n : Mem} (reads : Reads l view)
    (hm : Sound r m) (hn : Sound t n) (ok : sameRow l a r t) :
    view a m = view a n := by
  unfold sameRow at ok
  split at ok
  · rename_i link xs hlink rows
    simp only [Bool.and_eq_true,beq_iff_eq] at ok
    have base := l.agree a n m ((hm _ _ _ (by simp) hlink).trans (hn _ _ _ (by simp) ok.1).symm)
    have same := (hm.snapshot rows).trans (hn.snapshot ok.2).symm
    unfold snapshot at same
    rw [show l.words a m = l.words a n by simp only [Layout.words,base]] at same
    exact reads _ _ _ base (List.map_inj_left.mp same)
  · contradiction

theorem previous_step {p : Prior} {rest : List Prior} {m : Mem}
    (answer : Answers l view rt body step) (reads : Reads l view)
    (depends : ∀ e f : Env, e.reg 0 = f.reg 0 → ∀ u, view e u = view f u)
    (quiet : Quiet o rt) (init : z.agrees m) (ok : previous z l rt body c env a p rest) :
    let start := z.rollback p rest
    step (view a start.image) p.input = (view a m,some p.result) ∧
    p.env.reg 0 = a.reg 0 ∧
    truthful rt (some (BitVec.ofNat 64 p.before.caller)) p.trace ∧
    p.trace.flatMap (traffic o) = [] ∧
    ∀ q ∈ start.held, Away q p.trace := by
  intro start
  unfold previous at ok
  dsimp only at ok
  split at ok
  · contradiction
  rename_i out playOk
  obtain ⟨self,trace,tls,valid,input,result,_,mid,last,_⟩ := of_decide_eq_true ok
  have before : Sound start.load start.image := start.realized.sound
  obtain ⟨n,run,done⟩ := played playOk before
  have ret := (bodyChecked quiet before valid run (.answer (some (n.word p.address))) (.inl rfl)).1
  obtain ⟨_,ptr,hit,_,_,effect⟩ := answer p.env _ _ ret.live
  rw [ret.returned] at hit
  cases hit
  have after : Sound ({z with heap := p.after} : Arrival).load
      ({z with heap := p.after} : Arrival).image := (Arrival.realized _).sound
  have same := (joined reads done after mid).trans (joined reads after init.sound last)
  rw [same,before.full input,done.full result,depends p.env a self,depends p.env a self] at effect
  rw [trace]
  exact ⟨effect,self,checked tls,ret.silent,ret.saved⟩

end HaleWasm.Trace.Dispatch

namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)
open HaleCore.Retry HaleCore.Retry.Lifecycle

variable {S E : Type} {l : Layout} {rt : Runtime} {body : Tree} {view : Env → Mem → S}
    {o : Observer S E} {step : Method S} {c : Cursor} {env a : Env} {z : Arrival}

-- A single receiver in the shared partition history. Include the
-- post-state and completed events even if the notice is lost.
def mark (o : Observer S E) (s : S) (x : Request) (t : S) (v : W) (note : Note) :=
  ((Partition.Row.mk () x note, fun _ : Unit => t), o.done s x t (some v))

def recordedSteps (step : Method S) (o : Observer S E) :=
  Partition.stamp (K := Unit) id
    (Partition.routed (allowedWith step (o.events step) o.stopped))

theorem nextRecorded {s t : S} {x : Request} {v : W} {r : Note} {first log}
    (before : HaleCore.Retry.History (recordedSteps step o) () first log (fun _ => s))
    (effect : step s x = (t,some v)) (notice : r = .answer (some v) ∨ r = .lost) :
    HaleCore.Retry.History (recordedSteps step o) () first (log ++ [mark o s x t v r]) (fun _ => t) := by
  refine HaleCore.Retry.History.next before ⟨⟨.inl ?_,fun k hk => (hk (Subsingleton.elim _ _)).elim⟩,rfl⟩
  change t = (step s x).1 ∧ (r = .answer (step s x).2 ∨ r = .lost) ∧
    o.done s x t (some v) = o.events step s x
  rw [Observer.events,effect]
  exact ⟨rfl,notice,rfl⟩

def prefixRows (view : Env → Mem → S) (a : Env) (o : Observer S E) (lost : Nat → Bool) :
    List Prior → Arrival → Mem →
      List ((Partition.Row Unit Request (Option W) × (Unit → S)) × List E)
  | [],_,_ => []
  | p :: rest,z,m =>
    let start := z.rollback p rest
    let note := if lost rest.length then Notice.lost else .answer (some p.result)
    prefixRows view a o lost rest start start.image ++
      [mark o (view a start.image) p.input (view a m) p.result note]

def earliest (view : Env → Mem → S) (a : Env) : List Prior → Arrival → Mem → S
  | [],_,m => view a m
  | p :: rest,z,_ =>
    let start := z.rollback p rest
    earliest view a rest start start.image

theorem prefixHistory {Store : Type} {o : Observer Store E}
    {pack : S → Store} {method : Method Store}
    (project : ∀ s x, (pack (step s x).1, (step s x).2) = method (pack s) x)
    {ps : List Prior} {m : Mem}
    (answer : Answers l view rt body step) (reads : Reads l view)
    (depends : ∀ e f : Env, e.reg 0 = f.reg 0 → ∀ u, view e u = view f u)
    (quiet : Quiet o rt) (init : z.agrees m) (ok : connected l rt body c env a ps z)
    (lost : Nat → Bool) :
    HaleCore.Retry.History (recordedSteps method o) ()
      (fun _ => pack (earliest view a ps z m))
      (prefixRows (fun e n => pack (view e n)) a o lost ps z m) (fun _ => pack (view a m)) := by
  induction ps generalizing z m with
  | nil => exact .start
  | cons p rest ih =>
    simp only [connected,Bool.and_eq_true] at ok
    have h := ih (Arrival.realized _) ok.2
    obtain ⟨effect,_⟩ := previous_step answer reads depends quiet init ok.1
    refine nextRecorded h ?_ ?_
    · rw [← project,effect]
    split <;> simp

end HaleWasm.Trace.Dispatch

namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)
open HaleCore HaleCore.Retry HaleCore.Retry.Lifecycle

-- Check agreement of the independently replayed byte effects with
-- the concrete allocation log. The first receipt must still be live.
def confirmed (e : Execution) (l : Layout) (z : Arrival) (u : Cursor) (y : Outcome) : Bool :=
  let load := e.finish.load
  e.firstRead == y.first.toNat && e.lastRead == y.last.toNat &&
    load e.p 8 == some y.first && load e.q 8 == some y.last &&
    collect ({z with heap := e.middle} : Arrival).load l e.first == some y.installed &&
    collect load l e.first == some y.final &&
    match y.journal with
    | none => true
    | some j => load (u.field (e.env z)) 8 == some j

def replayPair (b : Bytes) (names : List (List Nat × HaleCommand.Service))
    (l : Layout) (body : Tree) (t : Lifecycle.Trace) (c : Pair)
    (x : Request) (source : Cursor) (xs : List Interval) : Option Outcome := do
  let (u,z,_) ← discover b names t c x source xs
  let i ← xs.find? (selected b t c u)
  let e ← followPair b i z
  let y ← validate i z e l (runtime b) body u c.change
  guard (confirmed e l z u y && z.readable e.finish &&
    connected l (runtime b) body u (e.env z) e.first z.prior z)
  return y

end HaleWasm.Trace.Dispatch

namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)
open HaleCore HaleCore.Retry HaleCore.Retry.Lifecycle

-- Keep the store snapshots, both receipts and their notices separate.
-- The host supplies the memory at the previously checked join, and
-- the runtime contract on calls. Execution is derived from the bytes.
def Completed {S Store : Type} (b : Bytes) (names : List (List Nat × HaleCommand.Service))
    (l : Layout) (body : Tree) (view : Env → Mem → S)
    (invoke : Invoke S) (step : MethodResult S) (t : Lifecycle.Trace)
    (c : Pair) (f : Fn) (x : Request) (source : Cursor) (xs : List Interval)
    (pack : S → Store) (method : Store → Request → Store × Option W) (y : Outcome) : Prop :=
    ∃ cursor pre word i e,
      discover b names t c x source xs = some (cursor,pre,word) ∧
      xs.find? (selected b t c cursor) = some i ∧ followPair b i pre = some e ∧
      confirmed e l pre cursor y = true ∧ pre.agrees pre.image ∧
      pre.readable e.finish = true ∧
      connected l (runtime b) body cursor (e.env pre) e.first pre.prior pre = true ∧
      ∀ {E : Type} (o : Observer S E) (m : Mem) (r r' : Note),
      pre.agrees m → Quiet o (runtime b) →
      (r = .answer (some y.first) ∨ r = .lost) →
      (r' = .answer (some y.last) ∨ r' = .lost) →
      let s := Caller.mk m pre.held
      let env := e.env pre
      ∃ u v z, Executed l (runtime b) body o i env e.first e.last s u v z e.p e.q r r' e.gap ∧
        (m.word (e.first.reg 1),()) = x ∧ cursor.subject env m = e.first.reg 0 ∧
        (∀ j, word = some j → cursor.read env m = j) ∧
        (∀ j, y.journal = some j → cursor.read env z.mem = j) ∧
        snapshot l e.first m = y.before ∧ snapshot l e.first u.mem = y.installed ∧
        snapshot l e.first z.mem = y.final ∧
        u.mem.word e.p = y.first ∧ z.mem.word e.q = y.last ∧ z.mem.word e.p = y.first ∧
        z.receipts = y.last :: y.first :: pre.receipts ∧
        let initial := cursor.atOwner env view e.first s
        let middle := cursor.atOwner env view e.first u
        let final := cursor.atOwner env view e.first z
        method (pack initial) x = (pack middle,some y.first) ∧
        method (pack middle) x = (pack final,some y.last) ∧
        (∀ {F : Type} (obs : Observer Store F), Quiet obs (runtime b) → ∀ lost,
          let atStore := fun a n => pack (view a n)
          let ps := prefixRows atStore e.first obs lost pre.prior pre m
          HaleCore.Retry.History (recordedSteps method obs) ()
            (fun _ => pack (earliest view e.first pre.prior pre m))
            ((ps ++ [mark obs (pack initial) x (pack middle) y.first r]) ++
              [mark obs (pack middle) x (pack final) y.last r'])
            (fun _ => pack final)) ∧
        ∀ rest : Lifecycle.Frame,
        Agrees invoke step t c f x o (cursor.atOwner env view e.first s)
          (cursor.atOwner env view e.first u) (cursor.atOwner env view e.first z)
          (privateFrame cursor env m rest c.change) (privateFrame cursor env z.mem rest c.change)
          (y.first,()) (y.last,()) (events o view e.first s u e.p) (events o view e.last v z e.q) r r' ∧
        Records l (runtime b) body o view (wrap step) e.first e.last s u v z e.p e.q r r' e.gap ∧
        e.gap.flatMap (traffic o) = []

def Replayed {S Store : Type} (b : Bytes) (names : List (List Nat × HaleCommand.Service))
    (l : Layout) (body : Tree) (view : Env → Mem → S)
    (invoke : Invoke S) (step : MethodResult S) (t : Lifecycle.Trace)
    (c : Pair) (f : Fn) (x : Request) (source : Cursor) (xs : List Interval)
    (pack : S → Store) (method : Store → Request → Store × Option W) : Prop :=
  ∀ y, replayPair b names l body t c x source xs = some y →
    Completed b names l body view invoke step t c f x source xs pack method y

theorem Automatic.replayed {S Store : Type} {b : Bytes} {names : List (List Nat × HaleCommand.Service)}
    {l : Layout} {body : Tree} {view : Env → Mem → S}
    {invoke : Invoke S} {step : MethodResult S} {t : Lifecycle.Trace}
    {c : Pair} {f : Fn} {x : Request} {source : Cursor} {xs : List Interval}
    {pack : S → Store} {method : Store → Request → Store × Option W}
    (checked : Automatic b names l body view invoke step t c f x source xs)
    (answer : Answers l view (runtime b) body (wrap step))
    (reads : Reads l view)
    (depends : ∀ a d : Env, a.reg 0 = d.reg 0 → ∀ m, view a m = view d m)
    (project : ∀ s r, (pack (step s r).1, some (step s r).2.1) = method (pack s) r) :
    Replayed b names l body view invoke step t c f x source xs pack method := by
  intro y result
  simp only [replayPair,bind,Option.bind_eq_some_iff] at result
  obtain ⟨⟨cursor,pre,word⟩,start,rest⟩ := result
  dsimp only at rest
  obtain ⟨i,site,e,follow,out,valid,success⟩ := rest
  by_cases clean : (confirmed e l pre cursor out && pre.readable e.finish &&
      connected l (runtime b) body cursor (e.env pre) e.first pre.prior pre) = true
  case neg => simp [guard,clean,failure] at success
  have eq : out = y := by simpa [guard,clean] using success
  subst out
  simp only [Bool.and_eq_true] at clean
  obtain ⟨_,⟨j,hit,entry⟩,proved⟩ := checked cursor pre word start
  rw [site] at hit
  cases hit
  refine ⟨cursor,pre,word,i,e,start,site,follow,clean.1.1,pre.realized,clean.1.2,clean.2,?_⟩
  intro E o m r r' init quiet left right
  obtain ⟨tls,u,v,z,exec,first,gap,last,away,preState,firstState,lastState,a,d,after⟩ := executes valid init quiet r r' left right
  obtain ⟨_,_,input,owner,before,path⟩ := proved i pre word site entry o e.caller e.first e.last
    ⟨m,pre.held⟩ u v z e.p e.q r r' e.gap init tls exec first gap last away
  refine ⟨u,v,z,exec,input,owner,before,after,preState,firstState,lastState,a,d,((path (fun _ => 0)).2.2.1.trans a),?_⟩
  have held := exec.receipts
  rw [a,d,Arrival.earlier clean.1.2 init] at held
  refine ⟨held,?_⟩
  have actual := (path (fun _ => 0)).1
  rw [a,d] at actual
  obtain ⟨_,_,_,leftStep,rightStep,_⟩ := actual
  have storeStep {s t : S} {w : W} (eq : step s x = (t,w,())) :
      method (pack s) x = (pack t,some w) := by
    rw [← project,eq]
  have one := storeStep leftStep
  have two := storeStep rightStep
  refine ⟨one,two,?_,?_⟩
  · intro F obs silent lost
    have earlier := prefixHistory (step := wrap step) project answer reads depends silent init clean.2 lost
    have linked : cursor.atOwner (e.env pre) view e.first ⟨m,pre.held⟩ = view e.first m :=
      depends _ _ owner m
    rw [← linked] at earlier
    exact nextRecorded (nextRecorded earlier one left) two right
  intro extra
  obtain ⟨run,logged,_,silent⟩ := path extra
  rw [a,d] at run
  exact ⟨run,logged,silent⟩

-- Reduce the linked selection in the kernel independently of the
-- universally quantified interval lemma. A missing outcome is an
-- explicit negative result and supplies no execution witness.
def Verified {A B : Type} (segments : Option A) (run : A → Option B)
    (holds : A → B → Prop) (available : Bool) : Prop :=
  if available then ∃ xs y, segments = some xs ∧ run xs = some y ∧ holds xs y
  else segments.bind run = none

theorem verified {A B : Type} {segments : Option A} {run : A → Option B}
    {holds : A → B → Prop} {available : Bool}
    (status : (segments.bind run).isSome = available)
    (prove : ∀ xs, segments = some xs → ∀ y, run xs = some y → holds xs y) :
    Verified segments run holds available := by
  unfold Verified
  subst available
  cases h : segments.bind run with
  | none => exact rfl
  | some y =>
    obtain ⟨xs,found,done⟩ := Option.bind_eq_some_iff.mp h
    exact ⟨xs,y,found,done,prove xs found y done⟩

end HaleWasm.Trace.Dispatch
