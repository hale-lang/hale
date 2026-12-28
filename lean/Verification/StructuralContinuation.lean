/- Continue a checked paired request. The parser itself is a parameter.
   Follow the actual reply through its deep copy, the empty-history
   stream call, optional pass, delivery and all copies up to return. -/
namespace HaleWasm.Heap.Spine.Continuation
open HaleTrace hiding W
open HaleWord (W)

structure Site where
  pair : Entry
  path : ParserCall.Site
  copier : List Nat
  reader : Stream
  empty : Nat
  post : Option Entry
  delivery : List Nat

def Site.parser (s : Site) : Entry :=
  ⟨s.path.parser,s.copier,s.pair.output,s.reader.worker.input,0⟩

-- The result may contain either a recursive child or a value of the
-- expansion family. Decode the result copier at its own address even
-- when the unique child call must go to a different copier.
def checkCopy (b : Bytes) (s : Site) (tag : Nat) (fs : List Bool)
    (nested : Bool) : Bool :=
  let check : Option Unit := do
    guard (s.reader.worker.input[tag]? == some fs && fs.count true ≤ 1)
    let m ← openModule b
    let roles ← Trace.roles b
    let f ← privateIndex b s.copier
    let g ← if nested then privateIndex b s.pair.copier else some f
    guard ((roles.lookup (f : Int)).isNone && (roles.lookup (g : Int)).isNone)
    let _ ← entryBody m f [96,2,127,127,1,127]
    let .done k ts ← readFrame b f ⟨g,none,roles,s.reader.worker.input⟩ 1
      (.node tag fs) [.wrapper,.arena] | none
    guard (tag == k && ts == slots fs)
  check.isSome

inductive Copied (b : Bytes) (s : Site) : Image → Prop where
  | leaf (r : Row) :
      r.fields.all Option.isSome →
      checkCopy b s r.tag (r.fields.map Option.isNone) false →
      Copied b s (r.image (.word 0))
  | next (r : Row) {x} :
      r.fields.contains none →
      checkCopy b s r.tag (r.fields.map Option.isNone) false →
      Copied b s x → Copied b s (r.image x)
  | nested (r : Row) {x} :
      r.fields.contains none →
      checkCopy b s r.tag (r.fields.map Option.isNone) true →
      Runs b s.pair .copy x x → Copied b s (r.image x)

structure Route where
  words : List Term
  post : List Term
  extra : Nat
  deriving DecidableEq, Repr

private structure Targets where
  code : Code
  inputCopy : Int
  post : Option Int
  delivery : Int
  empty : Nat

private inductive Phase where
  | parsed
  | input
  | read (ws : List Term)
  | copied (ws : List Term)
  | inspected (ws ps : List Term)
  | delivered (ws ps : List Term)
  | finished (route : Route)

-- Only the most recent stage result is usable. It has no scalar or
-- address interpretation. In particular a previous result cannot be
-- substituted for an image just copied to the parent arena.
private def advance (c : Targets) (s : Frame) (phase : Phase) (last : Nat)
    (f : Int) (args : List Term) : Option Phase := do
  guard (s.scopes.head?.any Prod.snd)
  let copy := c.code.copy == some f.toNat && f ≥ 0 && args == [.result last,.arg 0]
  match phase with
  | .parsed =>
    guard (f == c.inputCopy && args == [.result last,.arg 0])
    return .input
  | .input =>
    let .arg 0 :: .result i :: .arg 2 :: state :: ws := args | none
    guard (f == c.code.self && i == last)
    let .done k [] ← finish c.code.output s (← s.get state) | none
    guard (k == c.empty)
    return .read (← ws.mapM (scalar s))
  | .read ws => guard copy; return .copied ws
  | .copied ws =>
    if let some p := c.post then
      let .arg 0 :: .result i :: ps := args | none
      guard (f == p && i == last)
      return .inspected ws (← ps.mapM (scalar s))
    else
      let [.arg 0,h,.result i] := args | none
      let some .wrapper := s.get h | none
      guard (f == c.delivery && i == last)
      return .delivered ws []
  | .inspected ws ps =>
    let [.arg 0,h,.result i] := args | none
    let some .wrapper := s.get h | none
    guard (f == c.delivery && i == last)
    return .delivered ws ps
  | .delivered ws ps => guard copy; return .finished ⟨ws,ps,0⟩
  | .finished r => guard copy; return .finished {r with extra := r.extra + 1}

private def walk (c : Targets) (tag : Nat) (fs : List Bool) :
    Tree → Frame → Phase → Nat → Option Route
  | .ret (.result i),s,.finished r,last => do
    guard (i == last && !s.live && s.writes.isEmpty)
    return r
  | .branch b y n,s,p,i => do
    let t ← test s b
    guard (fixed t.a && fixed t.b)
    if t.holds 128 (fun _ => 8) (environment []) then walk c tag fs y s p i
    else walk c tag fs n s p i
  | .step e rest,s,p,i => do
    if let .call f args [] := e then
      match c.code.roles.lookup f with
      | none =>
        let next ← advance c s p i f args
        let t := {s with sites := s.sites ++ [none], writes := []}
        return ← walk c tag fs rest t next s.sites.length
      | some .release =>
        -- An inlined tag projection can leave an inactive scratch
        -- around its loads. No call or store may use that scratch.
        if let (j,false)::tail := s.scopes then
          guard (args == [.result j] && tail.head?.any Prod.snd)
          return ← walk c tag fs rest {s with scopes := tail, sites := s.sites ++ [none]} p i
      | some .alloc =>
        let .input := p | none
        guard (s.scopes.head?.any Prod.snd)
      | _ => pure ()
    if let .store .. := e then
      let .input := p | none
      guard (s.scopes.head?.any Prod.snd)
    let (v,t) ← step c.code tag fs s e
    walk c tag fs rest {t with sites := t.sites ++ [v]} p i
  | _,_,_,_ => none

-- ParserCall.check validates the complete prefix. Revisit it to retain
-- scratch lifetimes, the original header and the parser result site.
private def seek (c : Targets) (r : ParserCall.Route) (tag : Nat) (fs : List Bool) :
    Tree → Frame → Option Route
  | .step (.call f args []) rest,s => do
    if f == r.create || f == r.setArena then
      let (v,t) ← call c.code s f args
      seek c r tag fs rest {t with sites := t.sites ++ [v]}
    else
      guard (s.scopes.head?.any Prod.snd)
      let header := r.prepare.head?.any (fun a => a.1 == f)
      let t := {s with sites := s.sites ++ [if header then some .wrapper else none]}
      if f == r.parser then walk c tag fs rest t .parsed s.sites.length
      else seek c r tag fs rest t
  | _,_ => none

def read (b : Bytes) (s : Site) (tag : Nat) (fs : List Bool) : Option Route := do
  let (r,t) ← ParserCall.resolve b s.pair s.path
  guard (ParserCall.check r 512 t 0 (.arg 1) r.prepare)
  let m ← openModule b
  let roles ← Trace.roles b
  let target := fun (name args : List Nat) => do
    let f ← privateIndex b name
    guard (roles.lookup (f : Int)).isNone
    let _ ← entryBody m f ([96,args.length] ++ args ++ [1,127])
    pure f
  let n := s.reader.worker.forwarded
  guard (0 < n && n ≤ 29)
  let worker ← target s.reader.worker.name ([127,127,126,127] ++ List.replicate (n-1) 126)
  let copy ← target s.reader.worker.copier [127,127]
  let input ← target s.copier [127,127]
  let delivery ← target s.delivery [127,127,127]
  let post ← s.post.mapM fun w => do
    guard (w.forwarded ≤ 30)
    return (← target w.name ([127,127] ++ List.replicate w.forwarded 126) : Int)
  let ids := [worker,copy,input,delivery].map Nat.cast ++ post.toList
  guard (ids ++ [r.parser,r.expand] ++ r.prepare.map Prod.fst).Nodup
  let c := ⟨⟨worker,some copy,roles,s.reader.history.input⟩,input,post,delivery,s.empty⟩
  let x := if r.prepare.isEmpty then Cell.wrapper else Cell.held
  seek c r tag fs t {args := [.arena,x,.held]}

def operands (b : Bytes) (s : Site) (tag : Nat) (fs : List Bool) :
    Option (List Term × List Term) :=
  (read b s tag fs).map fun p => (p.words,p.post)

def evaluate (r : Row) (ts : List Term) : List W :=
  ts.map (Term.eval 128 (fun _ => 8) (environment r.words))

def Pass (b : Bytes) (s : Site) (ws : List W) (x y : Image) : Prop :=
  match s.post with
  | some p => Processes b p ws x y
  | none => ws = [] ∧ x = y

inductive Continues (b : Bytes) (s : Site) : Image → Image → W → Image → Prop where
  | run (r : Row) (path : Route) {child parsed room result checked delivered out} :
      read b s r.tag (r.fields.map Option.isNone) = some path →
      Copied b s parsed →
      Streams b s.reader parsed (.node s.empty []) (room :: evaluate r path.words) result →
      Runs b s.reader.worker .copy result result →
      Pass b s (evaluate r path.post) result checked →
      Delivers b s.reader.worker s.delivery (r.image child) checked delivered →
      Copies b s.reader.worker (path.extra+1) delivered out →
      Continues b s (r.image child) parsed room out

-- Every trailing copy is checked, regardless of how many enclosing
-- scopes the compiler retained.
theorem resume {b s} (r : Row) (ws ps : List Term)
    {child parsed room result checked delivered}
    (path : operands b s r.tag (r.fields.map Option.isNone) = some (ws,ps))
    (input : Copied b s parsed)
    (stream : Streams b s.reader parsed (.node s.empty []) (room :: evaluate r ws) result)
    (copy : Runs b s.reader.worker .copy result result)
    (stage : Pass b s (evaluate r ps) result checked)
    (deliver : Delivers b s.reader.worker s.delivery (r.image child) checked delivered)
    (out : Runs b s.reader.worker .copy delivered delivered) :
    Continues b s (r.image child) parsed room delivered := by
  unfold operands at path
  cases h : read b s r.tag (r.fields.map Option.isNone) with
  | none => rw [h] at path; contradiction
  | some route =>
    rw [h] at path
    obtain ⟨rfl,rfl⟩ := Prod.mk.inj (Option.some.inj path)
    exact .run r route h input stream copy stage deliver (out.repeat_copy _)

inductive Prepared (b : Bytes) (s : Site) : Image → Image → Image → Prop where
  | direct {x} : s.path.prepare = [] → Prepared b s x x x
  | selected {x h data} (selector : Entry) (name : List Nat) (p q : W) :
      s.path.prepare = [(name,[p.toNat,q.toNat]),(selector.name,[])] →
      Preparation.Returns b selector name p q x h →
      Selects b selector h data → Prepared b s x h data

abbrev Parser := Bytes → Entry → Image → Image → Image → Prop

-- The premise concerns this exact pair of operands, symbol and result.
-- No claim about availability or totality of a parser is made here.
def Executes (b : Bytes) (s : Site) (parse : Parser) (input : Image) (room : W) (out : Image) : Prop :=
  ParserCall.Reaches b s.pair s.path ∧
  ∃ header data fuel tape parsed,
    Prepared b s input header data ∧
    Unrolls b s.pair data fuel ∧ Unrolls b s.pair data tape ∧
    parse b s.parser fuel tape parsed ∧
    Continues b s header parsed room out

def ParserCorrespondence (b : Bytes) (s : Site) (parse : Parser)
    (expanded result : Image) : Prop :=
  parse b s.parser expanded expanded result

def Conditional (b : Bytes) (s : Site) (input : Image) (room : W)
    (expanded parsed out : Image) : Prop :=
  ∀ parse, ParserCorrespondence b s parse expanded parsed →
    Executes b s parse input room out

end HaleWasm.Heap.Spine.Continuation
