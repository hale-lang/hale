/- A recursive worker on a stream of constructors, carrying an immutable
   history and a vector of word registers. Resolve each helper from the
   module. Record its actual operands even when its result is discarded. -/
namespace HaleWasm.Heap.Spine
open HaleTrace hiding W
open HaleWord (W)

structure Stream where
  worker : Entry
  history : Entry
  query : ScalarQuery
  update : List Nat
  word : ScalarQuery

inductive StreamCall (α : Type) where
  | query (args : List α)
  | update (args : List α)
  | trim (limit : α)
  | prepend (tag : Nat) (head : α)
  | word (args : List α)
  deriving DecidableEq, Repr

inductive StreamPlan where
  | action (events : List (StreamCall Term)) (result : Plan)
  | fork (test : Test) (yes no : StreamPlan)
  | srem (slot : Nat) (dividend : Term) (divisor : Nat) (next : StreamPlan)
  | reject
  deriving DecidableEq, Repr

def StreamCall.eval (xs : List W) : StreamCall Term → StreamCall W
  | .query args => .query (args.map (Term.eval 128 (fun _ => 8) (environment xs)))
  | .update args => .update (args.map (Term.eval 128 (fun _ => 8) (environment xs)))
  | .trim limit => .trim (limit.eval 128 (fun _ => 8) (environment xs))
  | .prepend tag head => .prepend tag (head.eval 128 (fun _ => 8) (environment xs))
  | .word args => .word (args.map (Term.eval 128 (fun _ => 8) (environment xs)))

def evalStream (xs : List W) : StreamPlan → Option (List (StreamCall W) × Action)
  | .action events p => return (events.map (StreamCall.eval xs), ← act xs p)
  | .fork t y n =>
    if t.holds 128 (fun _ => 8) (environment xs) then evalStream xs y else evalStream xs n
  | .srem i v k next =>
    if xs.length = i then
      let value := Term.eval 128 (fun _ => 8) (environment xs) v
      evalStream (xs ++ [value.srem (BitVec.ofNat 64 k)]) next
    else none
  | .reject => none

private structure StreamCode where
  code : Code
  query : Nat
  update : Option Nat
  trim : Option Nat
  word : Option Nat
  historyCopy : Option (Nat × Layout)

private def StreamCode.isWord (c : StreamCode) (f : Int) : Bool :=
  c.word.any fun i => f == i

private structure StreamFrame where
  frame : Frame
  events : List (StreamCall Term) := []
  readArgs : Option (List Term) := none
  updated : Option Nat := none
  trimmed : Option Nat := none
  hasWord : Bool := false

-- Slot zero is the incoming constructor word. The two slots after the
-- registers hold the query and word results. No instruction can name
-- either slot until its call site has actually been interpreted.
private def helper (c : StreamCode) (s : StreamFrame) (f : Int) (args : List Term) :
    Option (Option Cell × StreamFrame) := do
  let t := s.frame
  guard (!t.child && t.result.isNone && s.trimmed.isNone)
  let a::rest := args | none
  let some .arena := t.get a | none
  if f == c.query then
    let h::ws := rest | none
    let some .held := t.get h | none
    let xs ← ws.mapM (scalar t)
    guard (s.readArgs.all (· == xs))
    return (some (.scalar (.arg (t.args.length-2))),
      {s with readArgs := some xs, events := .query xs :: s.events})
  if c.isWord f then
    guard (!s.hasWord)
    let xs ← rest.mapM (scalar t)
    return (some (.scalar (.arg (t.args.length-1))),
      {s with hasWord := true, events := .word xs :: s.events})
  if c.update.any (fun i => f == i) then
    guard s.updated.isNone
    let v::h::ws := rest | none
    let some .held := t.get h | none
    let xs ← (v::ws).mapM (scalar t)
    -- Keep the result opaque. Its exact site can only be used as the
    -- history argument of the recursive call, never as a word or row.
    return (none,{s with updated := some t.sites.length, events := .update xs :: s.events})
  guard (f == c.code.self && args.length == t.args.length)
  let x::w::(.result j)::ws := rest | none
  let some .child := t.get x | none
  guard (s.updated == some j)
  let more ← (w::ws).mapM (scalar t)
  return (some .result,{s with frame := {t with child := true, arguments := more}})

private def streamStep (c : StreamCode) (tag : Nat) (fs : List Bool) (s : StreamFrame)
    (e : Event) : Option (Option Cell × StreamFrame) := do
  let t := s.frame
  if let .call f args [] := e then
    -- The pass result is the only result cell before descent. Its
    -- site lives just until the history copier consumes the stored tail.
    if c.trim.any (fun i => f == i) then
      guard (!t.child && t.result.isNone && s.trimmed.isNone && s.updated.isNone)
      let [a,h,w] := args | none
      let some .arena := t.get a | none
      let some .held := t.get h | none
      let limit ← scalar t w
      return (some .result,{s with trimmed := some t.sites.length, events := .trim limit :: s.events})
    if f == c.query || c.update.any (fun i => f == i) || c.isWord f || f == c.code.self then
      return ← helper c s f args
    -- An inlined constructor calls the history copier itself. Check
    -- the head and the original or trimmed link before retiring the blocks.
    -- As for a named update, only this call site can supply the next
    -- recursive history. No invocation of the update is inferred.
    if let some (g,layout) := c.historyCopy then
      if f == g then
        guard (!t.child && t.result.isNone && s.updated.isNone)
        let [head,a] := args | none
        let some .arena := t.get a | none
        guard (c.trim.isSome == s.trimmed.isSome)
        let (j,w,next) ← takeHead layout t head s.trimmed.isSome
        let frame := match s.trimmed with
          | some i => {next with sites := next.sites.set i none}
          | none => next
        let events := StreamCall.prepend j w :: s.events
        return (none,{s with frame, trimmed := none, updated := some t.sites.length, events})
    -- An inlined expression may create and immediately release an
    -- unused scratch scope. Only the exact handle of the preceding
    -- event may close it without a set, under a live configured parent.
    if let some .release := c.code.roles.lookup f then
      if let (j,false)::(_,true)::_ := t.scopes then
        guard (j+1 == t.sites.length)
        let [.result i] := args | none
        guard (i == j)
        return (none,{s with frame := {t with scopes := t.scopes.tail}})
  if let .store .. := e then guard t.result.isNone
  let (v,u) ← step c.code tag fs t e
  return (v,{s with frame := u})

-- Dispatch through a shifted constructor table can use the i32.add
-- wrap test. Fold it only when all its inputs are closed.
private def constantTerm : Term → Bool
  | .pick _ _ a b y n => constantTerm a && constantTerm b && constantTerm y && constantTerm n
  | t => fixed t

private def streamWalk (c : StreamCode) (tag : Nat) (fs : List Bool) :
    Tree → StreamFrame → StreamPlan
  | .ret v,s =>
    let t := s.frame
    if t.live || s.trimmed.isSome || t.child != s.updated.isSome then .reject else
    match t.get v,t.result with
    | some .copied,some p@(.done ..) | some .copied,some p@(.resume _ (some _)) =>
      .action s.events.reverse p
    | _,_ => .reject
  | .step (.call (-129) [v,.lit k] []) rest,s =>
    let t := s.frame
    match scalar t v with
    | some x =>
      if k > 0 && k < 2^64 then
        let i := t.args.length + t.temporaries
        .srem i x k (streamWalk c tag fs rest {s with frame := {t with
          temporaries := t.temporaries+1, sites := t.sites ++ [some (.scalar (.arg i))]}})
      else .reject
    | none => .reject
  | .step e rest,s =>
    match streamStep c tag fs s e with
    | some (v,u) => streamWalk c tag fs rest {u with frame := {u.frame with sites := u.frame.sites ++ [v]}}
    | none => .reject
  | .branch b y n,s =>
    match test s.frame b with
    | none => .reject
    | some t =>
      if constantTerm t.a && constantTerm t.b then
        if t.holds 128 (fun _ => 8) (environment []) then streamWalk c tag fs y s
        else streamWalk c tag fs n s
      else .fork t (streamWalk c tag fs y s) (streamWalk c tag fs n s)
  | _,_ => .reject

-- The history pointer follows the first word register in the ABI.
-- Slot zero is reserved even for constructors without an input word.
def readStream (b : Bytes) (s : Stream) (tag : Nat) : Option StreamPlan := do
  let e := s.worker
  let n := e.forwarded
  let k := s.history.forwarded
  guard (0 < n && n ≤ 29 && k ≤ 29 && s.query.arity ≤ 30 && s.word.arity ≤ 31)
  let fields ← e.input[tag]?
  guard (fields.isEmpty || fields == [true] || fields == [false,true])
  let m ← openModule b
  let f ← privateIndex b e.name
  let g ← privateIndex b e.copier
  let q ← privateIndex b s.query.name
  -- An inline-only prepend has no target of its own. Resolve the
  -- history copier under this worker and require the stored row.
  let u ← if s.update.isEmpty then do
    guard ((k == 0 && s.history.name == e.name) || (k == 1 && s.word.name.isEmpty))
    pure none
  else do pure (some (← privateIndex b s.update))
  -- An absent word helper has no target index. It cannot authorize a
  -- call, even if the module happens to contain an unnamed function.
  let w ← if s.word.name.isEmpty then do
    guard (s.word.arity == 0)
    pure none
  else do
    let i ← privateIndex b s.word.name
    let _ ← entryBody m i ([96,1+s.word.arity,127] ++ List.replicate s.word.arity 126 ++ [1,126])
    pure (some i)
  let rt ← Trace.roles b
  let trim ← if u.isNone && k == 1 then do
    let i ← privateIndex b s.history.name
    let _ ← entryBody m i [96,3,127,127,126,1,127]
    pure (some i)
  else pure none
  let historyCopy ← if k == 0 || trim.isSome then do
    guard ((u.isNone || s.update == s.history.name) && s.history.input == s.history.output)
    let i ← privateIndex b s.history.copier
    -- A shared output copier cannot distinguish the two destinations.
    if i == g then pure none else do
      let _ ← entryBody m i [96,2,127,127,1,127]
      pure (some (i,s.history.output))
  else pure none
  guard (u.isSome || historyCopy.isSome)
  let ids := [f,g,q] ++ u.toList ++ trim.toList ++ w.toList ++ (historyCopy.map Prod.fst).toList
  guard (ids.eraseDups.length == ids.length && ids.all fun i => (rt.lookup (i : Int)).isNone)
  let _ ← entryBody m f ([96,3+n,127,127,126,127] ++ List.replicate (n-1) 126 ++ [1,127])
  let _ ← entryBody m g [96,2,127,127,1,127]
  let _ ← entryBody m q ([96,2+s.query.arity,127,127] ++ List.replicate s.query.arity 126 ++ [1,126])
  if let some i := u then
    let _ ← entryBody m i ([96,3+k,127,126,127] ++ List.replicate k 126 ++ [1,127])
  let create := rt.findSome? fun (i,r) => match r with
    | .create => some i.toNat
    | _ => none
  let tree ← Trace.structuralBody b f [0] create
  let args := [Cell.arena,.wrapper,.scalar (.arg 1),.held] ++
    (List.range (n-1)).map fun j => .scalar (.arg (j+2))
  return streamWalk ⟨⟨f,some g,rt,e.output⟩,q,u,trim,w,historyCopy⟩ tag fields tree {frame := {args}}

def streamPlan (b : Bytes) (s : Stream) (tag : Nat) : StreamPlan :=
  (readStream b s tag).getD .reject

-- Replay helper calls in order, at one immutable history. Every
-- repeated read has a proof on the same image and words. An update
-- supplies the unique image passed to the next recursive invocation.
inductive Calls (b : Bytes) (s : Stream) (state : Image) (readValue wordValue : W) :
    List (StreamCall W) → Option Image → Prop where
  | nil : Calls b s state readValue wordValue [] none
  | query {args rest next} :
    ReadsWords b s.history s.query state args readValue →
    Calls b s state readValue wordValue rest next →
    Calls b s state readValue wordValue (.query args :: rest) next
  | update {args rest next} :
    Updates b s.update s.history args state next →
    Calls b s state readValue wordValue rest none →
    Calls b s state readValue wordValue (.update args :: rest) (some next)
  | prepend {tag head rest next} :
    Runs b s.history .copy ((Row.mk tag [some head,none]).image state) next →
    Calls b s state readValue wordValue rest none →
    Calls b s state readValue wordValue (.prepend tag head :: rest) (some next)
  | trimmed {limit tag head rest tail next} :
    Processes b s.history [limit] state tail →
    Runs b s.history .copy ((Row.mk tag [some head,none]).image tail) next →
    Calls b s state readValue wordValue rest none →
    Calls b s state readValue wordValue (.trim limit :: .prepend tag head :: rest) (some next)
  | word {args rest next} :
    act args ((readWords b s.word.name s.word.arity).getD .reject) =
      some (.stop ⟨0,[some wordValue]⟩) →
    Calls b s state readValue wordValue rest next →
    Calls b s state readValue wordValue (.word args :: rest) next

-- A unary step has a child at offset 4, a payload step at offset 12.
-- Both require a derivation on that exact child. Terminal arms may
-- ignore a child from another family without traversing it.
inductive Streams (b : Bytes) (s : Stream) : Image → Image → List W → Image → Prop where
  | stop {r : Row} {child state} {regs : List W} {readValue wordValue events row out} :
    Fits s.worker .worker r → regs.length = s.worker.forwarded →
    evalStream ((r.words.headD 0 :: regs) ++ [readValue,wordValue]) (streamPlan b s r.tag) =
      some (events,.stop row) →
    Calls b s state readValue wordValue events none →
    row.fields.all Option.isSome →
    Runs b s.worker .copy (row.image (.word 0)) out →
    Streams b s (r.image child) state regs out
  | emit {r : Row} {child state} {regs : List W} {readValue wordValue events more row next tail out} :
    Fits s.worker .worker r → regs.length = s.worker.forwarded →
    (r.fields.map Option.isNone == [false,true] || r.fields == [none]) = true →
    evalStream ((r.words.headD 0 :: regs) ++ [readValue,wordValue]) (streamPlan b s r.tag) =
      some (events,.resume more (some row)) →
    Calls b s state readValue wordValue events (some next) →
    row.fields.contains none →
    Streams b s child next more tail →
    Runs b s.worker .copy (row.image tail) out →
    Streams b s (r.image child) state regs out

end HaleWasm.Heap.Spine
