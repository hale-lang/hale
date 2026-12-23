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
  step initial x = (first,left) ∧ step first x = (final,right) ∧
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
  refine ⟨exactRun,path,rfl,one,two,?_⟩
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

namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)
open HaleCore HaleCore.Retry HaleCore.Retry.Lifecycle

-- The first call consumes two arguments. Resolve the receiver from
-- the first operand of that same call, before any gap events.
def receiverLocal : Event → Option Nat
  | .call _ [.arg k,_] [] => some k
  | _ => none

variable {S E : Type} {b : Bytes} {l : Layout} {body : Tree}
  {view : Env → Mem → S} {invoke : Invoke S} {step : MethodResult S}
  {t : Lifecycle.Trace} {c : Pair} {f : Fn} {x : Request} {xs : List Interval}
  {cursor : Cursor} {names : List (List Nat × HaleCommand.Service)}

theorem Executed.receiverLocal {i : Interval} {env a d : Env}
    {s u v z : Caller} {p q : W} {r r' : Note} {ds : List Did}
    {o : Observer S E} {rt : Runtime} {k : Nat}
    (h : Executed l rt body o i env a d s u v z p q r r' ds)
    (ptr : i.events.head?.bind Dispatch.receiverLocal = some k) :
    a.reg 0 = env.reg k := by
  have eq := h.trace
  unfold Interval.run at eq
  cases hx : i.events with
  | nil => simp [hx] at ptr
  | cons ev es =>
    rw [hx] at eq ptr
    change Dispatch.receiverLocal ev = some k at ptr
    unfold Dispatch.receiverLocal at ptr
    split at ptr <;> cases ptr
    simp only [List.foldr_cons,Tree.run,Event.did,List.cons.injEq,Did.call.injEq,
      List.map,Term.eval] at eq
    exact eq.1.2.1.1.symm

-- Successful replay has to reach the selected pair with the exact
-- source request. Read the child slot and any journal word from
-- memory at this instruction boundary.
def sample (c : Pair) (x : Request) (cursor : Cursor) (i : Interval)
    (z : Arrival) (v : W) : Option (Option W) := do
  guard (v == x.1)
  let k ← i.events.head?.bind receiverLocal
  let base := z.reg cursor.localId
  guard (base ≠ 0 ∧ base.toNat + cursor.link + 4 ≤ 2^32)
  guard (z.load (base + BitVec.ofNat 64 cursor.link) 4 == some (z.reg k))
  guard (z.reg k != 0 && (z.load (z.reg k) 4).any fun a => z.heap.live.contains a.toNat)
  if c.change.isSome then
    guard (base.toNat + cursor.offset + 8 ≤ 2^32)
    return some (← z.load (base + BitVec.ofNat 64 cursor.offset) 8)
  return none

def capture (b : Bytes) (names : List (List Nat × HaleCommand.Service))
    (t : Lifecycle.Trace) (c : Pair) (x : Request) (cursor : Cursor)
    (xs : List Interval) : Option (Arrival × Option W) := do
  let i ← xs.find? (selected b t c cursor)
  let (z,v) ← enter b names [i]
  return (z,← sample c x cursor i z v)

-- Read the actual static registrations independently of the command
-- frame's local values. The host must keep the installed queue idle.
def Arrival.registered (z : Arrival) (ptr : Nat) : Bool :=
  z.slots.any fun (addr,v) =>
    v == ptr && HaleCommand.load addr 4 z.frame.world.memory == some ptr

-- One stack registration identifies the hook owner. Its base may
-- follow spills or temporaries in the outer command's frame. Use the
-- unique i32 local holding that frame, never a coincident i64 value.
def anchored (b : Bytes) (z : Arrival) (source : Cursor) (journal : Bool) : Option Cursor := do
  let (_,body) ← forwarded (← openModule b)
  let initial ← start b body [127,127]
  let candidates := initial.locals.zipIdx.filter fun (v,i) =>
    v.ty == 127 && z.frame.locals[i]? == some z.frame.sp
  let [(_,k)] := candidates | none
  let root ← z.root
  let queue ← z.bus
  guard (root != queue && z.heap.live.contains root && z.registered root && z.registered queue)
  let [(_,base)] := z.slots.filter (fun row : Nat × Nat => row.2 < z.top) | none
  guard (z.registered base && z.frame.sp ≤ base && base % 4 == 0 && base + source.link + 4 ≤ z.top)
  guard (!journal || base + source.offset + 8 ≤ z.top)
  let owner ← z.load (BitVec.ofNat 64 base) 4
  guard (owner != 0 && z.heap.live.contains owner.toNat)
  let child ← z.load (BitVec.ofNat 64 (base + source.link)) 4
  guard (z.heap.blocks.any fun alloc =>
    alloc.address == child.toNat && alloc.arena == owner.toNat && alloc.size ≥ 4)
  let bias := base - z.frame.sp
  return ⟨k,bias + source.link,bias + source.offset,source.path⟩

-- Restrict by the original unfiltered call ordinals before running
-- the prefix. The journal check then uses the recovered local.
def discover (b : Bytes) (names : List (List Nat × HaleCommand.Service))
    (t : Lifecycle.Trace) (c : Pair) (x : Request) (source : Cursor) (xs : List Interval) :
    Option (Cursor × Arrival × Option W) := do
  let i ← xs.find? (fun i => reuse i && corresponds b i t c)
  let (z,v) ← enter b names [i]
  let cursor ← anchored b z source c.change.isSome
  guard (journalCode i (runtime b) cursor c.change)
  return (cursor,z,← sample c x cursor i z v)

theorem discovered {source : Cursor} {z : Arrival} {word : Option W}
    (ok : discover b names t c x source xs = some (cursor,z,word)) :
    anchored b z source c.change.isSome = some cursor ∧
    ∃ i, xs.find? (selected b t c cursor) = some i ∧
      capture b names t c x cursor xs = some (z,word) := by
  unfold discover at ok
  simp only [bind,Option.bind_eq_some_iff] at ok
  obtain ⟨i,site,⟨a,v⟩,entry,h⟩ := ok
  dsimp only at h
  obtain ⟨found,owner,h⟩ := h
  by_cases journal : journalCode i (runtime b) found c.change = true
  · simp [guard,journal] at h
    obtain ⟨w,sampled,eq,eq',rfl⟩ := h
    subst cursor z
    have picked : xs.find? (selected b t c found) = some i := by
      obtain ⟨yes,ys,tail,rfl,no⟩ := List.find?_eq_some_iff_append.mp site
      refine List.find?_eq_some_iff_append.mpr ⟨by unfold selected; rw [yes,journal]; rfl,ys,tail,rfl,?_⟩
      intro j mem
      have missing : (reuse j && corresponds b j t c) = false := by
        have neg := no j mem
        cases yes : (reuse j && corresponds b j t c) <;> simp [yes] at neg ⊢
      unfold selected
      rw [missing]
      rfl
    refine ⟨owner,i,picked,?_⟩
    unfold capture
    rw [picked]
    simp [entry,sampled]
  · simp [guard,journal] at h

structure Located (b : Bytes) (names : List (List Nat × HaleCommand.Service))
    (t : Lifecycle.Trace) (c : Pair) (x : Request) (cursor : Cursor)
    (xs : List Interval) (i : Interval) (z : Arrival) (word : Option W) : Prop where
  site : selected b t c cursor i = true
  member : i ∈ xs
  entry : enter b names [i] = some (z,x.1)
  target : ∃ k, i.events.head?.bind receiverLocal = some k ∧
    z.load (z.reg cursor.localId + BitVec.ofNat 64 cursor.link) 4 = some (z.reg k)
  live : z.reg cursor.localId ≠ 0 ∧
    (z.reg cursor.localId).toNat + cursor.link + 4 ≤ 2^32 ∧
    (c.change.isSome → (z.reg cursor.localId).toNat + cursor.offset + 8 ≤ 2^32)
  journal : ∀ v, word = some v →
    z.load (z.reg cursor.localId + BitVec.ofNat 64 cursor.offset) 8 = some v

theorem locate {i : Interval} {z : Arrival} {word : Option W} (found : xs.find? (selected b t c cursor) = some i)
    (ok : capture b names t c x cursor xs = some (z,word)) :
    Located b names t c x cursor xs i z word := by
  have valid := List.find?_some found
  unfold capture at ok
  rw [found] at ok
  unfold sample at ok
  cases e : enter b names [i] with
  | none => simp [e,guard] at ok
  | some result =>
    obtain ⟨a,v⟩ := result
    cases r : i.events.head?.bind receiverLocal with
    | none => simp [e,r,guard] at ok
    | some k =>
      by_cases change : c.change.isSome = true
      · cases w : a.load (a.reg cursor.localId + BitVec.ofNat 64 cursor.offset) 8 with
        | none => simp [e,guard,change,w] at ok
        | some value =>
          simp [e,r,guard,change,w] at ok
          repeat (split at ok <;> simp [failure] at ok)
          all_goals refine ⟨valid,List.mem_of_find?_eq_some found,?_,⟨k,r,?_⟩,?_,?_⟩ <;> grind
      · simp [e,r,guard,change] at ok
        repeat (split at ok <;> simp [failure] at ok)
        all_goals refine ⟨valid,List.mem_of_find?_eq_some found,?_,⟨k,r,?_⟩,?_,?_⟩ <;> grind

-- The host supplies frame preservation and actual method execution.
-- The replay supplies the request, receiver link, caller arena and
-- optional initial journal word at this very site.
def AtEntry (b : Bytes) (names : List (List Nat × HaleCommand.Service))
    (l : Layout) (body : Tree) (view : Env → Mem → S)
    (invoke : Invoke S) (step : MethodResult S) (t : Lifecycle.Trace)
    (c : Pair) (f : Fn) (x : Request) (cursor : Cursor) (xs : List Interval) : Prop :=
  ∀ i pre word, xs.find? (selected b t c cursor) = some i → capture b names t c x cursor xs = some (pre,word) →
    ∀ {E : Type} (o : Observer S E) (host a d : Env) (s u v z : Caller) p q r r' ds,
    let env := {host with reg := pre.reg}
    pre.agrees s.mem → pre.current (runtime b) body a d ds →
    Executed l (runtime b) body o i env a d s u v z p q r r' ds →
    Framed cursor env c.change s.mem u.mem (body.run 128 a 0 (fun _ => 8)).1 →
    (∀ q k v, Did.store q k v ∈ ds → k = 8 ∧ misses q (cursor.slot env)) →
    Framed cursor env c.change v.mem z.mem (body.run 128 d 0 (fun _ => 8)).1 →
    Away (a.reg 1) (memory ds) →
    arrive b names i = some pre ∧ selected b t c cursor i = true ∧
    (s.mem.word (a.reg 1),()) = x ∧ cursor.subject env s.mem = a.reg 0 ∧
    (∀ j, word = some j → cursor.read env s.mem = j) ∧
    ∀ rest : Lifecycle.Frame,
    Agrees invoke step t c f x o (cursor.atOwner env view a s)
      (cursor.atOwner env view a u) (cursor.atOwner env view a z)
      (privateFrame cursor env s.mem rest c.change) (privateFrame cursor env z.mem rest c.change)
      (u.mem.word p,()) (z.mem.word q,()) (events o view a s u p) (events o view d v z q) r r' ∧
    Records l (runtime b) body o view (wrap step) a d s u v z p q r r' ds ∧
    z.mem.word p = u.mem.word p ∧ ds.flatMap (traffic o) = []

theorem atEntry
    (start : FromEntry l b names body view (wrap step) xs)
    (source : Preserves b l body view invoke step t c f x cursor xs) :
    AtEntry b names l body view invoke step t c f x cursor xs := by
  intro i pre word found captured E o host a d s u v z p q r r' ds
  dsimp only
  intro init tls exec first gap last away
  have site := locate found captured
  obtain ⟨reached,input,run,_⟩ := start _ _ _ site.member site.entry o host a d s u v z p q r r' ds
    init tls exec
  let env : Env := {host with reg := pre.reg}
  have receiver : cursor.subject env s.mem = a.reg 0 := by
    obtain ⟨k,localEq,child⟩ := site.target
    rw [exec.receiverLocal localEq]
    exact init _ 4 _ (by simp) child
  have actual : (s.mem.word (a.reg 1),()) = x :=
    Prod.ext input (Subsingleton.elim _ _)
  refine ⟨reached,site.site,actual,receiver,?_,?_⟩
  · intro j found
    have value := init _ _ _ (by simp) (site.journal j found)
    change _ &&& BitVec.allOnes 64 = _ at value
    simpa only [BitVec.and_allOnes,Cursor.read] using value
  · exact source i site.member site.site o env a d s u v z p q r r' ds run
      ⟨site.live,receiver,first,gap,last⟩ actual away

-- The same theorem also applies when no owner local is supplied.
-- A successful match includes the exact site and entry evidence, so
-- the caller need not exhibit a second, possibly different, prefix.
def Automatic (b : Bytes) (names : List (List Nat × HaleCommand.Service))
    (l : Layout) (body : Tree) (view : Env → Mem → S)
    (invoke : Invoke S) (step : MethodResult S) (t : Lifecycle.Trace)
    (c : Pair) (f : Fn) (x : Request) (source : Cursor) (xs : List Interval) : Prop :=
  ∀ cursor z word, discover b names t c x source xs = some (cursor,z,word) →
    anchored b z source c.change.isSome = some cursor ∧
    (∃ i, xs.find? (selected b t c cursor) = some i ∧
      capture b names t c x cursor xs = some (z,word)) ∧
    AtEntry b names l body view invoke step t c f x cursor xs

theorem automatic {source : Cursor}
    (start : FromEntry l b names body view (wrap step) xs)
    (kept : ∀ u, Preserves b l body view invoke step t c f x u xs) :
    Automatic b names l body view invoke step t c f x source xs := by
  intro u z word ok
  obtain ⟨link,located⟩ := discovered ok
  exact ⟨link,located,atEntry start (kept u)⟩

end HaleWasm.Trace.Dispatch
