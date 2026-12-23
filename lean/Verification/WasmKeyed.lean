namespace HaleWasm.Trace.Keyed
open HaleTrace hiding W
open HaleWord (W)

structure Worker where
  wrapper : Wrapper
  has : Int
  insert : Int
  reclaim : Int
  stop : Int

def worker (b : Bytes) (name reclaim subject : List Nat) : Option Worker := do
  let has := symbol "lotus_hashmap_has"
  let put := symbol "lotus_hashmap_set"
  let w ← readDispatch false b name subject [127,127] [
    (reclaim,[127],false),
    (symbol "lotus_bus_stop_failed_self",[127],true),
    (symbol "lotus_arena_flush_retired",[127],false),
    (has,[127,127],true), (put,[127,127,127],false)]
  return ⟨w,← privateIndex b has,← privateIndex b put,← privateIndex b reclaim,
    ← privateIndex b (symbol "lotus_bus_stop_failed_self")⟩

def sender (b : Bytes) (name subject : List Nat) (arity : Nat) : Option Sender := do
  let drain := symbol "lotus_bus_queue_drain"
  guard (arity ≤ 32)
  let w ← readDispatch false b name subject (127 :: List.replicate arity 126) [(drain,[127],false)]
  return ⟨w.rt,← privateIndex b drain,w.tree⟩

end HaleWasm.Trace.Keyed
namespace HaleWasm.Trace.Keyed
open HaleTrace hiding W
open HaleWord (W)

-- Positional projection of the checked reply operands, in the
-- declaration order of the output record.
inductive Origin where
  | field (offset : Nat)
  | literal (bits : W)

inductive Operand where
  | localId (k : Nat)
  | literal (bits : W)

structure Layout where
  child : Nat
  retired : Nat
  drain : Nat
  table : Nat
  requestSize : Nat
  keyOffset : Nat
  replySize : Nat
  replyOffset : Nat
  reply : List Origin
  keyLocal : Nat
  request : List Operand

-- The input copy belongs to the queue. Its address need not equal the
-- earlier sender's scratch slot. A table is inside the live collection.
structure Input where
  parent : W
  message : W
  child : W
  id : W
  other : Nat → W

def Input.atOffset (x : Input) (l : Layout) (i : Nat) : W :=
  if i = l.keyOffset then x.id else x.other i

def Input.resolve (x : Input) (l : Layout) : Origin → W
  | .field i => x.atOffset l i
  | .literal v => v

-- Constrain actual reads at every declared word in the queue copy.
def Input.agrees (x : Input) (l : Layout) (p v : W) : Nat → Prop
  | 0 => True
  | n+1 =>
    (p = x.message + BitVec.ofNat 64 (8*n) → v = x.atOffset l (8*n)) ∧ x.agrees l p v n

def Input.handle (x : Input) (l : Layout) : W := x.child + BitVec.ofNat 64 l.table

-- Stability only constrains loads of the registered input, the live
-- receiver and the child's link. No map or dispatch operand is assumed.
def Reads (l : Layout) (x : Input) : List Did → Prop
  | [] => True
  | .load p n v :: ds =>
    (n = 8 → p = x.parent + BitVec.ofNat 64 l.retired → v = 0) ∧
    (n = 8 → p = x.parent + BitVec.ofNat 64 l.drain → v = 0) ∧
    (n = 8 → x.agrees l p v (l.requestSize / 8)) ∧
    (n = 4 → p = x.parent + BitVec.ofNat 64 l.child → v = x.child) ∧
    Reads l x ds
  | _ :: ds => Reads l x ds

def Active (l : Layout) (x : Input) (e : Env) (ds : List Did) : Prop :=
  x.parent = e.reg 0 ∧ x.message = e.reg 1 ∧
  (x.child ≠ 0 ∧ x.parent ≠ 0 ∧ x.message ≠ 0 ∧
    x.parent.toNat + l.drain + 8 ≤ 2^32 ∧ x.message.toNat + l.requestSize ≤ 2^32 ∧
    4096 < (e.reg 128).toNat ∧ (e.reg 128).toNat < 2^32) ∧
  x.child.toNat + l.table < 2^32 ∧ Reads l x ds

def Worker.important (w : Worker) : Did → Bool
  | .call f .. => f == w.has || f == w.insert || f == w.wrapper.rt.dispatch ||
                    f == w.reclaim || f == w.stop || f == w.wrapper.rt.panic || !w.wrapper.rt.other.contains f
  | .store .. => true
  | .load .. => false

def sent (rt : HaleTrace.Runtime) (e : Env) (id : W) (args : List W)
    (frame : List (W × Nat × W)) : Prop :=
  (spec rt 0 ⟨0,0,id.toNat,id.toNat⟩ e).good args frame = true

-- Every exposed slot must have been initialized since the last
-- call that received a frame pointer. Only the index value is observed.
def initialized (ptr : W) (frame : List (W × Nat × W)) : Nat → Bool
  | 0 => true
  | n+1 => frame.any (fun a => a.1 == ptr + BitVec.ofNat 64 (8*n) && a.2.1 == 8) &&
      initialized ptr frame n

-- The dispatch must use the declared subject, record size and key.
-- The external serializer is responsible for preserving these bytes.
def Packet (l : Layout) (rt : HaleTrace.Runtime) (e : Env) (id : W) (args : List W)
    (frame : List (W × Nat × W)) : Prop :=
  match args with
  | [q,subj,ptr,len,serializer,key,hi] =>
    len = BitVec.ofNat 64 l.replySize ∧
    l.replyOffset + 8 ≤ l.replySize ∧ initialized ptr frame (l.replySize / 8) = true ∧
    sent rt e id [q,subj,ptr + BitVec.ofNat 64 l.replyOffset,8,serializer,key,hi] frame
  | _ => False

-- Read a map key from the stack bytes passed to the runtime. Only
-- direct insertion of a queue-owned message uses the host memory.
def indexAt (value : W → W) (p : W) (frame : List (W × Nat × W)) : Option W :=
  if frame.isEmpty then some (value p) else
    (frame.find? fun a => a.1 == p && a.2.1 == 8).map fun a => a.2.2

def Placement (l : Layout) (x : Input) (p v : W) (frame : List (W × Nat × W)) : Prop :=
  p = v + BitVec.ofNat 64 l.keyOffset ∧ l.keyOffset + 8 ≤ l.requestSize ∧
    match frame with
    | [] => v = x.message
    | _ :: _ => initialized v frame (l.requestSize / 8) = true ∧
        indexAt (fun _ => 0) p frame = some x.id

theorem Placement.index {l : Layout} {x : Input} {p v : W} {frame : List (W × Nat × W)}
    {value : W → W} (place : Placement l x p v frame)
    (stable : value (x.message + BitVec.ofNat 64 l.keyOffset) = x.id) :
    indexAt value p frame = some x.id := by
  obtain ⟨rfl,_,place⟩ := place
  cases frame with
  | nil =>
    change v = x.message at place
    subst v
    exact congrArg some stable
  | cons => exact place.2

-- Both sides read the word at the effective dispatch pointer. A
-- stale or shadowed copy of an earlier value cannot justify a reply.
def readRow (frame : List (W × Nat × W)) (ptr : W) : Nat → Option (List W)
  | 0 => some []
  | n+1 => do
    let slot ← indexAt (fun _ => 0) ptr frame
    return slot :: (← readRow frame (ptr+8) n)

def Published (l : Layout) (x : Input) (args : List W)
    (frame : List (W × Nat × W)) : Prop :=
  match args[2]?,frame with
  | some ptr, _ :: _ =>
      readRow frame ptr l.reply.length = some (l.reply.map (x.resolve l))
  | _,_ => False

def Ordered (l : Layout) (w : Worker) (x : Input) (e : Env) (ds : List Did) : Prop :=
  ∃ p r rest,
    let query := Did.call w.has [x.handle l,p] [(p,8,x.id)] r
    ds.filter w.important = query :: rest ∧
    if low 4 r = 0 then
      ∃ args frame ignored done keyPtr cell copied,
        rest = [.call w.wrapper.rt.dispatch args frame ignored,
          .call w.insert [x.handle l,keyPtr,cell] copied done] ∧
        Packet l w.wrapper.rt e x.id args frame ∧ Published l x args frame ∧
        Placement l x keyPtr cell copied
    else rest = []

def Worker.separate (w : Worker) : Prop :=
  w.has ≠ w.wrapper.rt.dispatch ∧ w.insert ≠ w.wrapper.rt.dispatch

def Follows (l : Layout) (w : Worker) : Prop :=
  w.separate ∧ ∀ e x, let run := w.wrapper.tree.run 128 e 0 (fun _ => 8)
         Active l x e run.1 → run.2 = .ret ∧ Ordered l w x e run.1

theorem fits (a : W) (n : Nat) (fits : a.toNat + n < 2^32) :
    (a + BitVec.ofNat 64 n).slt (BitVec.ofNat 64 (2^32)) = true := by
  rw [BitVec.slt_eq_decide]
  simp [BitVec.toInt, BitVec.toNat_add, BitVec.toNat_ofNat]
  omega
end HaleWasm.Trace.Keyed
namespace HaleWasm.Trace.Keyed
open HaleTrace hiding State W
open HaleWord (W)
open HaleHistory.Keyed

-- Each external contract consumes the actual arguments. No clause
-- identifies a key with the incoming message or postulates a retry law.
def Responds (w : Worker) (table : W) (value : W → W) (s t : State) : Did → Prop
  | .call f args frame result =>
    (f = w.has → ∀ p k, args = [table,p] → (p,8,k) ∈ frame →
      (low 4 result = 0 ↔ k ∉ s.ledger) ∧ t = s) ∧
    (f = w.wrapper.rt.dispatch → ∀ l e k, Packet l w.wrapper.rt e k args frame →
      args[5]? = some k → t = publish direct s k) ∧
    (f = w.insert → ∀ p v k, args = [table,p,v] → indexAt value p frame = some k →
      t = mark direct s k)
  | _ => False

-- The host supplies the contents of the queue copy, stable throughout
-- an invocation. Hash membership and publication cover a single
-- serialized worker session. No interruption between publish and set.
def Visible (w : Worker) (table : W) (value : W → W) (ds : List Did) (s t : State) : Prop :=
  (ds.filter w.important).foldr
    (fun d rest u => ∃ v, Responds w table value u v d ∧ rest v) (fun u => u = t) s

-- For each actual step the host must witness the next observed
-- state. Hiding a load or an arena call requires unchanged observations.
def Contract (w : Worker) (table : W) (value : W → W) (ds : List Did) (s t : State) : Prop :=
  ds.foldr (fun d rest u => ∃ v, (if w.important d then Responds w table value u v d
    else v = u) ∧ rest v) (fun u => u = t) s

theorem Contract.visible {w : Worker} {table : W} {value : W → W} {ds : List Did}
    {s t : State} (host : Contract w table value ds s t) : Visible w table value ds s t := by
  unfold Contract at host
  unfold Visible
  induction ds generalizing s with
  | nil => exact host
  | cons d tail ih =>
    obtain ⟨u,effect,rest⟩ := host
    cases ok : w.important d <;> simp only [ok, Bool.false_eq_true, ite_true, ite_false,
      List.filter_cons, List.foldr_cons] at effect ⊢
    · subst u
      exact ih rest
    · exact ⟨u,effect,ih rest⟩

theorem sent.key {rt : HaleTrace.Runtime} {e : Env} {k : W} {args : List W}
    {frame : List (W × Nat × W)} (ok : sent rt e k args frame) : args[5]? = some k := by
  unfold sent Spec.good at ok
  split at ok
  · simp [spec] at ok
    simp [ok]
  · contradiction

theorem Packet.key {l : Layout} {rt : HaleTrace.Runtime} {e : Env} {k : W} {args : List W}
    {frame : List (W × Nat × W)} (ok : Packet l rt e k args frame) : args[5]? = some k := by
  unfold Packet at ok
  split at ok
  · have key := sent.key ok.2.2.2
    exact key
  · contradiction

variable {w : Worker} {x : Input} {l : Layout} {e : Env} {ds : List Did}
  {s t : State} {value : W → W} {r : Rule}

-- Preserve the sequence, including malformed publications. A missing
-- key does not disappear, even when the next request has ID zero.
def observed (w : Worker) (e : Env) (ds : List Did) : List (Option W) :=
  let c := spec w.wrapper.rt 0 ⟨0,0,0,0⟩ e
  (publications c ds).map (fun p => p.1[5]?)

def packets (w : Worker) (e : Env) (ds : List Did) :=
  publications (spec w.wrapper.rt 0 ⟨0,0,0,0⟩ e) ds

theorem packets.visible (w : Worker) (e : Env) (ds : List Did) :
    packets w e ds = packets w e (ds.filter w.important) := by
  unfold packets
  induction ds with
  | nil => rfl
  | cons d ds ih =>
    cases d with
    | call f args frame result =>
      by_cases eq : f = w.wrapper.rt.dispatch
      · simp [Worker.important,publications,spec,eq] at ih ⊢
        exact ih
      · simp [List.filter_cons,Worker.important,publications,spec,eq] at ih ⊢
        split <;> simpa [publications,eq] using ih
    | _ => simpa [List.filter_cons,Worker.important,publications] using ih

theorem observed.visible (w : Worker) (e : Env) (ds : List Did) :
    observed w e ds = observed w e (ds.filter w.important) := by
  exact congrArg (List.map fun p => p.1[5]?) (packets.visible w e ds)

theorem Ordered.published (diff : w.separate) (order : Ordered l w x e ds) :
    ∀ p ∈ packets w e ds, Published l x p.1 p.2 := by
  obtain ⟨p,r,rest,trace,choice⟩ := order
  obtain ⟨different,other⟩ := diff
  rw [packets.visible,trace]
  split at choice
  · obtain ⟨args,frame,out,done,pointer,cell,copy,rfl,_,reply,_⟩ := choice
    simpa [packets,publications,spec,different,other] using reply
  · subst rest
    simp [packets,publications,spec,different]

theorem Ordered.delivery (diff : w.separate) (order : Ordered l w x e ds)
    (key : value (x.message + BitVec.ofNat 64 l.keyOffset) = x.id)
    (host : Contract w (x.handle l) value ds s t) (source : Checked r) :
    t = HaleHistory.Keyed.step r s x.id .deliver ∧
    (∀ y, x.id ≠ y → t.atKey y = s.atKey y) ∧
    t.replies.map some = observed w e ds ++ s.replies.map some := by
  suffices effect : t = HaleHistory.Keyed.step r s x.id .deliver ∧
      t.replies.map some = observed w e ds ++ s.replies.map some from
    ⟨effect.1, (fun y distinct => by rw [effect.1]; exact source.other s _ y _ distinct), effect.2⟩
  obtain ⟨p,a,rest,trace,choice⟩ := order
  have host := host.visible
  unfold Visible at host
  rw [trace] at host
  rw [observed.visible,trace]
  obtain ⟨different,other⟩ := diff
  simp only [List.foldr_cons,Responds] at host
  obtain ⟨u,⟨check,_,_⟩,host⟩ := host
  obtain ⟨absent,back⟩ := check trivial p x.id rfl List.mem_cons_self
  subst u
  rw [source.delivery]
  split at choice
  · rename_i zero
    obtain ⟨args,frame,out,done,pointer,cell,copy,rfl,reply,_,place⟩ := choice
    simp only [List.foldr_cons,List.foldr_nil] at host
    obtain ⟨v,⟨_,dispatch,_⟩,z,⟨_,_,put⟩,rfl⟩ := host
    rw [put trivial _ _ _ rfl (place.index key),dispatch trivial l e x.id reply reply.key]
    simp [publish,mark,direct,State.setAck,List.insert,absent.mp zero,
      observed,publications,spec,different,other,reply.key]
  · subst rest
    have present := Classical.byContradiction (fun miss => ‹low 4 a ≠ 0› (absent.mpr miss))
    have stay : s = t := host
    subst t
    simp [present,observed,publications,spec,different]

end HaleWasm.Trace.Keyed
namespace HaleWasm.Trace.Keyed
open HaleTrace hiding State W
open HaleWord (W)
open HaleHistory.Keyed

def Layout.words (l : Layout) (e : Env) : List W :=
  l.request.map fun source => match source with
    | .localId k => e.reg k
    | .literal v => v

def Input.row (x : Input) (l : Layout) : List W :=
  (List.range (l.requestSize / 8)).map fun i => x.atOffset l (8*i)

-- Read from the actual frame and base pointer passed to dispatch.
-- The callback has to preserve every word, even when the receiving
-- worker observes only the key or the queue moves the message.
def recordAt (l : Layout) (args : List W) (frame : List (W × Nat × W)) :
    Option (W × List W) :=
  match args,frame with
  | _ :: _ :: ptr :: _, _ :: _ => do
    let key ← indexAt (fun _ => 0) (ptr + BitVec.ofNat 64 l.keyOffset) frame
    return (key, ← readRow frame ptr (l.requestSize / 8))
  | _,_ => none

def specFor (l : Layout) (a : Sender) (e : Env) :=
  let k := (e.reg l.keyLocal).toNat
  spec a.rt 0 ⟨0,0,k,k⟩ e

def outgoing (l : Layout) (a : Sender) (e : Env) :=
  publications (specFor l a e) (a.tree.run 128 e 0 (fun _ => 8)).1

-- Project only the key slice for the existing one-word call monitor.
-- Packet and recordAt separately check the unmodified arguments.
def submission (l : Layout) (a : Sender) (e : Env) (d : Did) :=
  let slice := match d with
    | .call f [q,s,p,_,ser,k,hi] frame r =>
      if f = a.rt.dispatch then
        Did.call f [q,s,p + BitVec.ofNat 64 l.keyOffset,8,ser,k,hi] frame r
      else d
    | _ => d
  observe (specFor l a e) a.drain slice

def Submits (l : Layout) (a : Sender) : Prop :=
  ∀ e, let run := a.tree.run 128 e 0 (fun _ => 8)
       run.2 = .ret ∧
       (∃ r, run.1.flatMap (submission l a e) = [.request true r,.drain]) ∧
       ∃ args frame, outgoing l a e = [(args,frame)] ∧
         Packet {l with replySize := l.requestSize, replyOffset := l.keyOffset}
           a.rt e (e.reg l.keyLocal) args frame ∧
         recordAt l args frame = some (e.reg l.keyLocal,l.words e)

def Copied (l : Layout) (a : Sender) (e : Env) (x : Input) : Prop :=
  ∀ args frame, (args,frame) ∈ outgoing l a e → ∀ k row,
    recordAt l args frame = some (k,row) → x.id = k ∧ x.row l = row

structure Pair where
  send : Env
  handle : Env
  input : Input
  value : W → W

-- Identity of the queue and stability across dispatch and drain are
-- external. The linked proof checks the common load slot separately.
def Queue (q : W) (used : Int → Prop) (ds : List Did) : Prop :=
  ∀ f args frame out, Did.call f args frame out ∈ ds → used f → args.head? = some q

def replies (w : Worker) (p : Pair) :=
  observed w p.handle (w.wrapper.tree.run 128 p.handle 0 (fun _ => 8)).1

structure Live (l : Layout) (a : Sender) (w : Worker) (owner child queue : W)
    (p : Pair) (s t : State) : Prop where
  receiver : p.input.parent = owner
  ledger : p.input.child = child
  valid : queue ≠ 0 ∧ queue.toNat < 2^32
  requests : Queue queue (fun f => f = a.rt.dispatch ∨ f = a.drain)
    (a.tree.run 128 p.send 0 (fun _ => 8)).1
  publications : Queue queue (· = w.wrapper.rt.dispatch)
    (w.wrapper.tree.run 128 p.handle 0 (fun _ => 8)).1
  copy : Copied l a p.send p.input
  stable : p.value (p.input.message + BitVec.ofNat 64 l.keyOffset) = p.input.id
  reads : Active l p.input p.handle (w.wrapper.tree.run 128 p.handle 0 (fun _ => 8)).1
  host : Contract w (p.input.handle l) p.value (w.wrapper.tree.run 128 p.handle 0 (fun _ => 8)).1 s t

variable {l : Layout} {a : Sender} {w : Worker} {r : Rule} {owner child queue : W}
  {s t : State} {p : Pair}

theorem Live.delivers (source : Checked r) (send : Submits l a) (exec : Follows l w)
    (live : Live l a w owner child queue p s t) :
    let k := p.send.reg l.keyLocal
    p.input.id = k ∧ p.input.row l = l.words p.send ∧
    (∃ args frame, outgoing l a p.send = [(args,frame)] ∧ args[5]? = some k ∧
      recordAt l args frame = some (k,l.words p.send)) ∧
    (∀ d ∈ packets w p.handle (w.wrapper.tree.run 128 p.handle 0 (fun _ => 8)).1,
      Published l p.input d.1 d.2) ∧
    (w.wrapper.tree.run 128 p.handle 0 (fun _ => 8)).2 = .ret ∧
    t = HaleHistory.Keyed.step r s k .deliver ∧
    (∀ y, k ≠ y → t.atKey y = s.atKey y) ∧
    t.replies.map some = replies w p ++ s.replies.map some := by
  obtain ⟨_,_,args,frame,h,request,read⟩ := send p.send
  obtain ⟨same,row⟩ := live.copy args frame (by simp [h]) _ _ read
  obtain ⟨ret,order⟩ := exec.2 p.handle p.input live.reads
  have result := order.delivery exec.1 live.stable live.host source
  rw [same] at result
  exact ⟨same,row,⟨args,frame,h,request.key,read⟩,order.published exec.1,ret,result⟩

-- Newest first, like the shared history. The transport must account
-- separately for refusal, acknowledgement, loss and session resumption.
inductive Matched (l : Layout) (a : Sender) (w : Worker) (owner child queue : W)
    (r : Rule) : History → State → List (Option W) → Prop where
  | start : Matched l a w owner child queue r [] empty []
  | delivery {h s t p actual} : Matched l a w owner child queue r h s actual →
      Live l a w owner child queue p s t →
      Matched l a w owner child queue r ((p.send.reg l.keyLocal,.deliver) :: h) t (replies w p ++ actual)
  | transport {h s t k ev actual} : Matched l a w owner child queue r h s actual → ev ≠ .deliver →
      t = HaleHistory.Keyed.step r s k ev → Matched l a w owner child queue r ((k,ev) :: h) t actual

theorem histories (source : Checked r) (send : Submits l a) (exec : Follows l w)
    {h : History} {actual : List (Option W)}
    (matched : Matched l a w owner child queue r h t actual) :
    t = run r h ∧ actual = t.replies.map some ∧ t.replies = t.ledger ∧ t.ledger.Nodup ∧
      ∀ k, Exact (t.atKey k) k (restrict k h) := by
  suffices same : t = run r h ∧ actual = t.replies.map some from by
    obtain ⟨rfl,rfl⟩ := same
    exact ⟨rfl,rfl,(source.stream h).1,(source.stream h).2,source.once h⟩
  induction matched with
  | start => exact ⟨rfl,rfl⟩
  | delivery _ live ih =>
    obtain ⟨_,_,_,_,_,effect,_,calls⟩ := live.delivers source send exec
    exact ⟨by rw [effect,ih.1]; rfl, by rw [calls,ih.2]⟩
  | @transport h s t k ev actual _ skip effect ih =>
    refine ⟨by rw [effect,ih.1]; rfl, ?_⟩
    rw [effect,ih.2]
    cases ev <;> first | rfl | contradiction

end HaleWasm.Trace.Keyed
namespace HaleWasm.Trace.Keyed
open HaleHistory.Keyed

/-- Resolved source identity is a parameter of the history. The
    kernel checks this correspondence against the actual reply words. -/
theorem identifiedHistory {l : Layout} {a : Sender} {w : Worker} {r : Rule}
    {owner child queue : HaleTrace.W} {domain : String}
    (source : Identified domain r) (send : Submits l a) (exec : Follows l w)
    {h : List (Identity domain × HaleHistory.Event)} {t : State}
    {actual : List (Option HaleTrace.W)}
    (matched : Matched l a w owner child queue r (forget h) t actual) :
    t = run r (forget h) ∧ actual = t.replies.map some ∧
    ∀ k : Identity domain,
      let atId := t.atKey k.bits
      let ids := atId.replies.map (Identity.mk (domain := domain))
      ids = (if HaleHistory.Event.deliver ∈ events k h then [k] else []) ∧
      (atId.acked = true → ids = [k]) := by
  obtain ⟨state,pubs,_⟩ := histories source.raw send exec matched
  exact ⟨state,pubs,by rw [state]; exact source.once h⟩

end HaleWasm.Trace.Keyed
