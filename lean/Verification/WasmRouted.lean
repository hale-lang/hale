
namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)
open HaleCore HaleCore.Retry HaleCore.Retry.Lifecycle

variable {S T K E : Type} {emit stopped : S → Request → List E}
    {read : T → K → S} {schedule : Partition.Schedule T K Request (Option W) E}
    {inner : Internal T Unit E} {p : Partition.Projection S Request Receipt}
    {initial middle final : S} {x : Request} {first last : W}

-- A loss carries no information about admission. In particular, after a
-- refusal or a loss before entry the next attempt sees the original state.
def Compared (emit stopped : S → Request → List E) (x : Request)
    (s t : S) (value : W) (after : S) (r : Note) (es : List E) : Prop :=
  (after = t ∧ (r = .answer (some value) ∨ r = .lost) ∧ es = emit s x) ∨
  (after = s ∧ (r = .refused ∨ r = .lost) ∧ es = stopped s x)

def Routed (emit stopped : S → Request → List E) (read : T → K → S)
    (schedule : Partition.Schedule T K Request (Option W) E) (inner : Internal T Unit E)
    (initial middle final : S) (x : Request) (first last : W) : Prop :=
  ∀ a b c d k r r' es fs trail, read a k = initial →
    schedule a () b ⟨k,x,r⟩ es →
    HaleCore.Retry.History (steps schedule inner) () b trail c → visible trail = [] →
    schedule c () d ⟨k,x,r'⟩ fs →
    read c = read b ∧ trail.flatMap Prod.snd = [] ∧
    (∀ j, j ≠ k → read b j = read a j ∧ read d j = read a j) ∧
    ((read b k = middle ∧ (r = .answer (some first) ∨ r = .lost) ∧
      es = emit initial x ∧ Compared emit stopped x middle final last (read d k) r' fs) ∨
     (read b k = initial ∧ (r = .refused ∨ r = .lost) ∧
      es = stopped initial x ∧ Compared emit stopped x initial middle first (read d k) r' fs))

private theorem noRows {A N : Type} {run : A → Unit → A → N → List E → Prop}
    {s t : A} {log} (path : HaleCore.Retry.History run () s log t) (empty : log = []) : t = s := by
  cases path with
  | start => rfl
  | next => simp at empty

theorem comparePair [DecidableEq K]
    (provider : Partition.Session p (fun r => some r.1) emit stopped read schedule inner)
    (checked : Partition.Checked p)
    (one : p.step initial x = (middle,first,()))
    (two : p.step middle x = (final,last,())) :
    Routed emit stopped read schedule inner initial middle final x first last := by
  intro a b c d k r r' es fs trail atStart left gap empty right
  obtain ⟨path,events,_⟩ := provider.observed _ _ _ gap
  have silent := noRows path empty
  rw [empty] at events
  have firstRun := (checked.run initial x).trans (congrArg some one)
  have lastRun := (checked.run middle x).trans (congrArg some two)
  obtain ⟨others,result⟩ := routedAnswer provider atStart firstRun left
  have rest {s t : S} {w : W} (before : read b k = s)
      (call : p.invoke s x = some (t,w,())) :
      (∀ j, j ≠ k → read b j = read a j ∧ read d j = read a j) ∧
      Compared emit stopped x s t w (read d k) r' fs := by
    obtain ⟨kept,outcome⟩ := routedAnswer provider ((congrFun silent k).trans before) call right
    exact ⟨fun j ne => ⟨others j ne,(kept j ne).trans ((congrFun silent j).trans (others j ne))⟩,
      outcome⟩
  refine ⟨silent,events.symm,?_⟩
  rcases result with ⟨ran,note,trace⟩ | ⟨miss,note,trace⟩
  · obtain ⟨kept,retry⟩ := rest ran lastRun
    exact ⟨kept,.inl ⟨ran,note,trace,retry⟩⟩
  · obtain ⟨kept,retry⟩ := rest miss firstRun
    exact ⟨kept,.inr ⟨miss,note,trace,retry⟩⟩

-- Compare only the two selected requests, on the same receiver that
-- replay found. Keep the provider's notices separate from the two
-- completed local returns. In particular a drop cannot prove loss.
def RoutedReplay (b : Bytes) (names : List (List Nat × HaleCommand.Service))
    (l : Layout) (body : Tree) (view : Env → Mem → S)
    (t : Lifecycle.Trace) (c : Pair) (x : Request) (source : Cursor)
    (xs : List Interval) (y : Outcome) (emit stopped : S → Request → List E)
    (read : T → K → S) (schedule : Partition.Schedule T K Request (Option W) E)
    (inner : Internal T Unit E) : Prop :=
  ∃ cursor pre word i e,
    discover b names t c x source xs = some (cursor,pre,word) ∧
    xs.find? (selected b t c cursor) = some i ∧ followPair b i pre = some e ∧
    pre.agrees pre.image ∧
    ∀ {F : Type} (o : Observer S F) (m : Mem), pre.agrees m → Quiet o (runtime b) →
    let atCall := cursor.atOwner (e.env pre) view e.first
    let s := Caller.mk m pre.held
    ∃ u v z, Executed l (runtime b) body o i (e.env pre) e.first e.last s u v z e.p e.q
        (.answer (some y.first)) (.answer (some y.last)) e.gap ∧
      (m.word (e.first.reg 1),()) = x ∧ cursor.subject (e.env pre) m = e.first.reg 0 ∧
      snapshot l e.first m = y.before ∧ snapshot l e.first u.mem = y.installed ∧
      snapshot l e.first z.mem = y.final ∧
      u.mem.word e.p = y.first ∧ z.mem.word e.q = y.last ∧
      e.gap.flatMap (traffic o) = [] ∧
      Routed emit stopped read schedule inner (atCall s) (atCall u) (atCall z) x y.first y.last

theorem Completed.routed [DecidableEq K]
    {Store : Type} {b : Bytes} {names : List (List Nat × HaleCommand.Service)}
    {l : Layout} {body : Tree} {view : Env → Mem → S}
    {t : Lifecycle.Trace} {c : Pair} {f : Fn} {source : Cursor} {xs : List Interval}
    {pack : S → Store} {method : Store → Request → Store × Option W} {y : Outcome}
    (h : Completed b names l body view p.invoke p.step t c f x source xs pack method y)
    (provider : Partition.Session p (fun r => some r.1) emit stopped read schedule inner)
    (checked : Partition.Checked p) :
    RoutedReplay b names l body view t c x source xs y emit stopped read schedule inner := by
  obtain ⟨cursor,pre,word,i,e,found,site,follow,_,init,_,_,runs⟩ := h
  refine ⟨cursor,pre,word,i,e,found,site,follow,init,?_⟩
  intro F o m start quiet
  obtain ⟨u,v,z,exec,input,owner,_,_,before,installed,final,a,d,_,_,_,_,_,agree⟩ :=
    runs o m (.answer (some y.first)) (.answer (some y.last)) start quiet (.inl rfl) (.inl rfl)
  obtain ⟨sourceRun,_,silent⟩ := agree (fun _ => 0)
  obtain ⟨_,_,_,one,two,_⟩ := sourceRun
  exact ⟨u,v,z,exec,input,owner,before,installed,final,a,d,silent,comparePair provider checked one two⟩

theorem Verified.map {A B : Type} {segments : Option A} {run : A → Option B}
    {left right : A → B → Prop} {available : Bool}
    (h : Verified segments run left available)
    (carry : ∀ xs y, left xs y → right xs y) :
    Verified segments run right available := by
  cases available with
  | false => exact h
  | true =>
    simp only [Verified,ite_true] at h ⊢
    obtain ⟨xs,y,found,done,ok⟩ := h
    exact ⟨xs,y,found,done,carry xs y ok⟩

end HaleWasm.Trace.Dispatch
