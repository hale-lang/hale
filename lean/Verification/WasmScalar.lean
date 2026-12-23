namespace HaleWasm.Trace.Scalar
open HaleTrace hiding W
open HaleWord (W)

-- A caller supplies the argument in local one. It can be any word,
-- including zero, and need not refer to a readable allocation.
private def method (b : Bytes) (name : List Nat) : Option Tree := do
  let m ← openModule b
  let f ← privateIndex b name
  let body ← entryBody m f [96,2,127,126,1,126]
  let initial ← start b body [127,126]
  let targets ← calls m arenaCalls
  return follow b body.hi targets 512 {initial with result := .word, receiver := true}

def readMethod (b : Bytes) (name : List Nat) : Tree :=
  (method b name).getD (.stuck 0)

def keep (l : Layout) (e : Env) (m a b : Mem) : Prop :=
  b.word (l.link e) &&& mask 4 = a.word (l.link e) &&& mask 4 ∧
  b.word (e.reg 0) &&& mask 4 = a.word (e.reg 0) &&& mask 4 ∧
  b.word (l.base e m) &&& mask 4 = a.word (l.base e m) &&& mask 4 ∧
  ∀ p ∈ l.words e m, b.word p = a.word p

structure Ready (l : Layout) (rt : Runtime) (e : Env) (m n : Mem) (ds : List Did) : Prop where
  queries : truthful rt none ds
  replay : Replay (keep l e m) m ds n
  self : e.reg 0 ≠ 0 ∧ (e.reg 0).toNat + l.child + 4 ≤ 2^32
  parent : m.word (e.reg 0) &&& mask 4 ≠ 0
  childHeader : m.word (l.base e m) &&& mask 4 ≠ 0
  child : l.base e m ≠ 0 ∧ ∀ k ∈ l.offsets, (l.base e m).toNat + k + 8 ≤ 2^32
  returned : ∀ f xs vs r, Did.call f xs vs r ∈ ds → r.toNat < 2^32
  header : ∀ p ∈ l.words e m, misses p (e.reg 0)
  childFrame : ∀ p ∈ l.words e m, misses p (l.base e m)
  link : ∀ p ∈ l.words e m, misses p (l.link e)
  separate : ∀ p ∈ l.words e m, ∀ q ∈ l.words e m, p ≠ q → apartW p q

def Writes (l : Layout) (e : Env) (m : Mem) (ds : List Did) : Prop :=
  ∀ p k x, Did.store p k x ∈ ds → k = 8 ∧ p ∈ l.words e m

variable {l : Layout} {rt : Runtime} {e : Env} {m n : Mem} {ds : List Did}

theorem Ready.inputs (h : Ready l rt e m n ds) :
    Before (l.link e) 4 (m.word (l.link e) &&& mask 4) ds ∧
    Before (e.reg 0) 4 (m.word (e.reg 0) &&& mask 4) ds :=
  ⟨before h.replay (fun _ _ h => h.1),before h.replay (fun _ _ h => h.2.1)⟩

theorem Ready.fields (h : Ready l rt e m n ds) (writes : Writes l e m ds) :
    l.base e n = l.base e m ∧
    ∀ p ∈ l.words e m, Flow p (m.word p) ds (n.word p) := by
  constructor
  · apply Layout.agree
    apply unchanged h.replay (fun _ _ h => h.1)
    intro p k v ev
    obtain ⟨rfl,here⟩ := writes _ _ _ ev
    exact ⟨rfl,h.link p here⟩
  intro p hp
  apply flow h.replay (fun _ _ h => h.2.2.2 p hp)
  apply whole_of_mem
  intro q k v ev
  obtain ⟨rfl,here⟩ := writes _ _ _ ev
  by_cases same : q = p
  · exact ⟨rfl, .inl same⟩
  · exact ⟨rfl, .inr (h.separate q here p hp same)⟩

theorem Ready.headers (h : Ready l rt e m n ds) (writes : Writes l e m ds) :
    n.word (e.reg 0) &&& mask 4 = m.word (e.reg 0) &&& mask 4 ∧
    n.word (l.base e m) &&& mask 4 = m.word (l.base e m) &&& mask 4 := by
  constructor
  · apply unchanged h.replay (fun _ _ h => h.2.1)
    intro p k v ev
    obtain ⟨rfl,here⟩ := writes _ _ _ ev
    exact ⟨rfl,h.header p here⟩
  · apply unchanged h.replay (fun _ _ h => h.2.2.1)
    intro p k v ev
    obtain ⟨rfl,here⟩ := writes _ _ _ ev
    exact ⟨rfl,h.childFrame p here⟩

open HaleCore.Retry
variable {S E : Type} {view : Env → Mem → S} {body : Tree} {step : Method S}

def Answers (l : Layout) (view : Env → Mem → S) (rt : Runtime) (t : Tree) (step : Method S) : Prop :=
  ∀ e m n, let ds := (t.run 128 e 0 (fun _ => 8)).1
           Ready l rt e m n ds → Writes l e m ds ∧
            ∃ v, t.value 128 e 0 (fun _ => 8) = some v ∧
              routed rt l e m none {} ds ∧ step (view e m) (e.reg 1,()) = (view e n, some v)

theorem Answers.repeated (answer : Answers l view rt body step)
    (idem : HaleRetry.idempotent step)
    (depends : ∀ a b : Env, a.reg 0 = b.reg 0 → ∀ m, view a m = view b m)
    (a b : Env) (m mid n : Mem) (receiver : b.reg 0 = a.reg 0) (request : b.reg 1 = a.reg 1)
    (first : Ready l rt a m mid (body.run 128 a 0 (fun _ => 8)).1)
    (retry : Ready l rt b mid n (body.run 128 b 0 (fun _ => 8)).1) :
    view b n = view a mid := by
  obtain ⟨_,_,_,_,call⟩ := answer a m mid first
  obtain ⟨_,_,_,_,again⟩ := answer b mid n retry
  rw [depends b a receiver mid,request] at again
  have stable := idem (view a m) (a.reg 1,())
  rw [call] at stable
  exact (congrArg Prod.fst again).symm.trans stable

-- No receipt allocation is added to the caller's held words. A loss
-- after commit still observes the real return through the event map.
def attempts (l : Layout) (rt : Runtime) (body : Tree) (a : Env)
    (view : Env → Mem → S) (o : Observer S E) :
    Action Caller (W × Unit) (Option W) E :=
  fun s x t notice events =>
    (∃ (e : Env) (v : W),
      e.reg 0 = a.reg 0 ∧ e.reg 1 = x.1 ∧
      Ready l rt e s.mem t.mem (body.run 128 e 0 (fun _ => 8)).1 ∧
      body.value 128 e 0 (fun _ => 8) = some v ∧
      t.held = s.held ∧
      (∀ p ∈ s.held, Away p (body.run 128 e 0 (fun _ => 8)).1 ∧
        Replay (fun a b => b.word p = a.word p) s.mem (body.run 128 e 0 (fun _ => 8)).1 t.mem) ∧
      (notice = .answer (some v) ∨ notice = .lost) ∧
      (body.run 128 e 0 (fun _ => 8)).1.flatMap (traffic o) = [] ∧
      events = o.done (view a s.mem) x (view a t.mem) (some v)) ∨
    (t = s ∧ (notice = .refused ∨ notice = .lost) ∧ events = o.stopped (view a s.mem) x)

theorem held_history {a : Env} {o : Observer S E} {s t : Caller} {x log}
    (reads : Reads l view)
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
      rcases call with ⟨e,v,_,_,_,_,held,frame,_⟩ | ⟨rfl,_⟩
      · rw [held]
        obtain ⟨away,run⟩ := frame p kept
        exact ⟨kept,(untouched run (fun _ _ h => h) away).trans eq⟩
      · exact ⟨kept,eq⟩

theorem Answers.simulates (answer : Answers l view rt body step)
    (depends : ∀ a b : Env, a.reg 0 = b.reg 0 → ∀ m, view a m = view b m)
    (a : Env) (o : Observer S E) :
    Simulates (seen view a) (attempts l rt body a view o)
      (allowedWith step (o.events step) o.stopped) := by
  intro s x t notice events h
  unfold seen
  rcases h with ⟨e,v,self,word,live,ret,_,_,observed,_,ordered⟩ | ⟨rfl,stopped,ordered⟩
  · obtain ⟨_,q,hq,_,call⟩ := answer e s.mem t.mem live
    rw [ret] at hq
    cases hq
    rw [depends e a self s.mem,depends e a self t.mem,word] at call
    left
    rw [show step (view a s.mem) x = _ from call,Observer.events,show step (view a s.mem) x = _ from call]
    exact ⟨rfl,observed,ordered⟩
  · exact .inr ⟨rfl,stopped,ordered⟩

end HaleWasm.Trace.Scalar
