namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)
open HaleCore HaleCore.Retry
open HaleCore.Retry.Lifecycle

-- Match the ordinal among *all* direct uses of this target, including
-- occurrences outside the supported intervals. The typed site table may
-- include other targets and opaque statements. The compiler's mapping of
-- the hook to this command and its preservation of direct site order are
-- explicit assumptions. No ordinal is inferred from the filtered list.
def positions (b : Bytes) (i : Interval) : Option (List Nat) := do
  let m ← openModule b
  let (_,body) ← forwarded m
  let initial ← start b body [127,127]
  guard (initial.pc == i.entryPc)
  return (← scanSites b body.hi i.target 4096 initial.pc []).map Prod.fst

def corresponds (b : Bytes) (i : Interval) (t : Lifecycle.Trace) (c : Pair) : Bool :=
  let target := fun site : Nat × Fn => site.2 == c.first.target
  let n := ((t.sites.take c.ordinal).filter target).length
  match positions b i with
  | none => false
  | some ps => ps.length == (t.sites.filter target).length &&
      ps[n]? == some i.first && ps[n+1]? == some i.last

-- The located word is the only private field represented here. All
-- other coordinates are parameters, independent of the physical heap.
structure Cursor where
  localId : Nat
  link : Nat
  offset : Nat
  path : Lifecycle.Path

def Cursor.read (c : Cursor) (env : Env) (m : Mem) : W :=
  m.word (env.reg c.localId + BitVec.ofNat 64 c.offset)

def Cursor.frame (c : Cursor) (env : Env) (m : Mem) (rest : Lifecycle.Frame) : Lifecycle.Frame :=
  fun k => if k = c.path then c.read env m else rest k

def journalCode (i : Interval) (rt : Runtime) (c : Cursor) : Option Write → Bool
  | none => decide (betweenCalls i rt c.localId [] [] = some [])
  | some w => decide (w.path = c.path ∧
      betweenCalls i rt c.localId [.direct c.offset] [] =
        some [.add (.state 0) (.lit w.delta.toNat)])

def privateFrame (c : Cursor) (env : Env) (m : Mem) (rest : Lifecycle.Frame) :
    Option Write → Lifecycle.Frame
  | none => rest
  | some _ => c.frame env m rest

theorem Projects.frame {rt : Runtime} {i : Interval} {env : Env} {m n : Mem}
    (h : Projects rt i env m n) {c : Cursor} {change : Option Write}
    (checked : journalCode i rt c change = true) (rest : Lifecycle.Frame) :
    let a := privateFrame c env m rest change
    (change.map (Lifecycle.update a)).getD a = privateFrame c env n rest change := by
  cases change with
  | none => rfl
  | some w =>
    obtain ⟨path,code⟩ := of_decide_eq_true checked
    let field := Cell.direct c.offset
    have sep : Sep .four (env.reg c.localId) m [field] := by
      constructor <;> simp [field,Cell.through]
    have effect := h c.localId [field] [] [c.read env m + w.delta] sep (by
      rw [show betweenCalls i rt c.localId [field] [] = _ from code]
      simp [HaleTrace.run,state,Pos.eval,field,Cell.addr,Cursor.read])
    have actual : c.read env n = c.read env m + w.delta := by
      simpa [state,field,Cell.addr,Cursor.read] using effect
    funext k
    by_cases eq : k = c.path <;> simp [privateFrame,Lifecycle.update,Cursor.frame,path,actual,eq]

end HaleWasm.Trace.Dispatch

namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)
open HaleCore HaleCore.Retry HaleCore.Retry.Lifecycle

abbrev Receipt := W × Unit
abbrev MethodResult (S : Type) := S → Request → S × Receipt
abbrev Invoke (S : Type) := S → Request → Option (S × Receipt)

variable {S E : Type}

def wrap (step : MethodResult S) : Method S :=
  fun s x => ((step s x).1, some (step s x).2.1)

def emit (o : Observer S E) (s : S) (x : Request) (u : S) (r : Receipt) :=
  o.done s x u (some r.1)

-- Saved caller results and the completed method log contain the actual
-- words. Transport delivery is a separate history. In particular the
-- source disposition 'discard' cannot establish that a reply was lost.
def Agrees (invoke : Invoke S) (step : MethodResult S) (t : Lifecycle.Trace)
    (c : Pair) (f : Fn) (x : Request) (o : Observer S E)
    (initial first final : S) (before after : Lifecycle.Frame) (left right : Receipt)
    (one two : List E) (r r' : Note) : Prop :=
  let log : List (Notice Receipt × List E) := [(.answer left,one),(.answer right,two)]
  Lifecycle.run invoke (emit o) f c.first.receiver
    ((t.code.drop c.position).take (Lifecycle.segment c).length) none initial before =
    some (final,after,save c.first.reply left ++ save c.second.reply right,log) ∧
  HaleCore.Retry.History (completed invoke (emit o)) x initial log final ∧ first = final ∧
  (∀ w, c.change = some w → c.first.reply = .discard → c.second.reply ≠ .discard →
    r = .lost → r' = .answer (some right.1) →
    HaleCore.Retry.History (steps (delivery invoke (o.events (wrap step))) journal) x (initial,before)
      [(some .lost,one),(none,[]),(some (.answer right),two)] (final,after) ∧
    HaleCore.Retry.History (allowedWith step (o.events (wrap step)) o.stopped) x initial
      [(.lost,one),(.answer right,two)] final)

theorem agree {invoke : Invoke S} {step : MethodResult S} {l : Lower} {m : Model}
    {t : Lifecycle.Trace} {c : Pair} {f : Fn} {x : Request}
    (source : Checked invoke step l m t c f x)
    (stable : ∀ s x, (step (step s x).1 x).1 = (step s x).1)
    (o : Observer S E) {initial first final : S} {before after : Lifecycle.Frame}
    {left right : Receipt} (r r' : Note)
    (one : step initial x = (first,left))
    (two : step first x = (final,right))
    (frame : (c.change.map (Lifecycle.update before)).getD before = after) :
    Agrees invoke step t c f x o initial first final before after left right
      (emit o initial x first left) (emit o first x final right) r r' := by
  have path := source.answers (emit o) initial
  have exactRun := source.execution (emit o) initial before
  simp only [outcome,one,two,frame] at path exactRun
  have fixed := stable initial x
  simp only [one,two] at fixed
  subst final
  refine ⟨exactRun,path,rfl,?_⟩
  intro w change discard saved _ _
  have loss := source.loss w change discard saved (o.events (wrap step)) o.stopped initial before
  rw [change] at frame
  change Lifecycle.update before w = after at frame
  simp only [one,two,frame,Observer.events,wrap,emit] at loss ⊢
  exact loss

end HaleWasm.Trace.Dispatch

namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)
open HaleCore HaleCore.Retry HaleCore.Retry.Lifecycle

def selected (b : Bytes) (t : Lifecycle.Trace) (c : Pair) (cursor : Cursor) (i : Interval) : Bool :=
  reuse i && corresponds b i t c && journalCode i (runtime b) cursor c.change

variable {S : Type}

def Cursor.slot (c : Cursor) (env : Env) : W :=
  env.reg c.localId + BitVec.ofNat 64 c.link

def Cursor.subject (c : Cursor) (env : Env) (m : Mem) :=
  m.pointer .four (c.slot env)

def Cursor.field (c : Cursor) (env : Env) : W :=
  env.reg c.localId + BitVec.ofNat 64 c.offset

-- Runtime calls frame the hook owner's link and optional private word.
-- Every interpreted store must be disjoint from the protected locations.
structure Framed (c : Cursor) (env : Env) (change : Option Write)
    (m n : Mem) (ds : List Did) : Prop where
  calls : Replay (fun a b => c.subject env b = c.subject env a ∧
    (change.isSome → c.read env b = c.read env a)) m ds n
  link : ∀ q k v, Did.store q k v ∈ ds → k = 8 ∧ misses q (c.slot env)
  word : change.isSome → Away (c.field env) ds

theorem Framed.fixed {c : Cursor} {env : Env} {change : Option Write} {m n : Mem}
    {ds : List Did} (h : Framed c env change m n ds) (rest : Lifecycle.Frame) :
    c.subject env n = c.subject env m ∧
    privateFrame c env n rest change = privateFrame c env m rest change := by
  refine ⟨unchanged h.calls (fun _ _ a => a.1) h.link,?_⟩
  cases change with
  | none => rfl
  | some w =>
    have word : c.read env n = c.read env m :=
      untouched h.calls (fun _ _ a => a.2 rfl) (h.word rfl)
    funext k
    simp only [privateFrame,Cursor.frame,word]

def Cursor.atOwner (c : Cursor) (env : Env) (view : Env → Mem → S) (a : Env) (s : Caller) :=
  view {a with reg := fun k => if k = 0 then c.subject env s.mem else a.reg k} s.mem

structure Owner (c : Cursor) (change : Option Write) (env a d : Env) (body : Tree)
    (s u v z : Caller) (ds : List Did) : Prop where
  valid : env.reg c.localId ≠ 0 ∧ (env.reg c.localId).toNat + c.link + 4 ≤ 2^32 ∧
    (change.isSome → (env.reg c.localId).toNat + c.offset + 8 ≤ 2^32)
  receiver : c.subject env s.mem = a.reg 0
  first : Framed c env change s.mem u.mem (body.run 128 a 0 (fun _ => 8)).1
  gap : ∀ q k v, Did.store q k v ∈ ds → k = 8 ∧ misses q (c.slot env)
  last : Framed c env change v.mem z.mem (body.run 128 d 0 (fun _ => 8)).1

def Preserves (b : Bytes) (l : Layout) (body : Tree) (view : Env → Mem → S)
    (invoke : Invoke S) (step : MethodResult S) (t : Lifecycle.Trace)
    (c : Pair) (f : Fn) (x : Request) (cursor : Cursor) (xs : List Interval) : Prop :=
  ∀ i ∈ xs, selected b t c cursor i = true →
    ∀ {E : Type} (o : Observer S E) env a d s u v z p q r r' ds,
    Run l (runtime b) body o i env a d s u v z p q r r' ds →
    Owner cursor c.change env a d body s u v z ds →
    (s.mem.word (a.reg 1),()) = x → Away (a.reg 1) (memory ds) →
    ∀ rest : Lifecycle.Frame,
    Agrees invoke step t c f x o (cursor.atOwner env view a s)
      (cursor.atOwner env view a u) (cursor.atOwner env view a z)
      (privateFrame cursor env s.mem rest c.change) (privateFrame cursor env z.mem rest c.change)
      (u.mem.word p,()) (z.mem.word q,()) (events o view a s u p) (events o view d v z q) r r' ∧
    Records l (runtime b) body o view (wrap step) a d s u v z p q r r' ds ∧
    z.mem.word p = u.mem.word p ∧ ds.flatMap (traffic o) = []

private theorem unpack {step : MethodResult S} {s u : S} {x : Request} {w : W}
    (h : wrap step s x = (u,some w)) : step s x = (u,(w,())) := by
  simp only [wrap,Prod.mk.injEq,Option.some.injEq] at h
  exact Prod.ext h.1 (Prod.ext h.2 (Subsingleton.elim _ _))

theorem preserve {b : Bytes} {l : Layout} {body : Tree} {view : Env → Mem → S}
    {invoke : Invoke S} {step : MethodResult S} {lower : Lower} {m : Model}
    {t : Lifecycle.Trace} {c : Pair} {f : Fn} {x : Request} {xs : List Interval}
    (checked : Checked invoke step lower m t c f x)
    (stable : ∀ s x, (step (step s x).1 x).1 = (step s x).1)
    (depends : ∀ a d : Env, a.reg 0 = d.reg 0 → ∀ m, view a m = view d m)
    (dispatch : Refines l (runtime b) body view (wrap step) xs) (cursor : Cursor) :
    Preserves b l body view invoke step t c f x cursor xs := by
  intro i mem ok E o env a d s u v z p q r r' ds run owner input away rest
  simp only [selected,Bool.and_eq_true] at ok
  obtain ⟨⟨reuse,_⟩,code⟩ := ok
  obtain ⟨projection,observed⟩ := dispatch i mem o env a d s u v z p q r r' ds run
  obtain ⟨one,fixed,quiet,two,kept,same,hist⟩ := observed
  have second := same reuse away
  refine ⟨?_,(hist second).2.2.2.2,kept,quiet⟩
  obtain ⟨first,pre⟩ := owner.first.fixed rest
  obtain ⟨last,post⟩ := owner.last.fixed rest
  have gap : cursor.subject env v.mem = cursor.subject env u.mem :=
    unchanged run.gap.replay (by intro a b eq; cases eq; rfl) owner.gap
  have atChild : ∀ y : Caller, cursor.subject env y.mem = a.reg 0 →
      cursor.atOwner env view a y = seen view a y := by
    intro y eq
    exact depends _ _ eq y.mem
  have seenFirst := first.trans owner.receiver
  rw [atChild s owner.receiver,atChild u seenFirst,
    atChild z (last.trans (gap.trans seenFirst)),← pre,post]
  subst x
  rw [second] at two
  have equal : (v.mem.word (d.reg 1),()) = (s.mem.word (a.reg 1),()) := second
  unfold events
  rw [depends d a run.receiver,depends d a run.receiver,equal]
  change view a v.mem = view a u.mem at fixed
  rw [fixed]
  exact agree checked stable o r r' (unpack one) (unpack two) (projection.frame code rest)

end HaleWasm.Trace.Dispatch
