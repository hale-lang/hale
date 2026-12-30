/- A parser invocation owns a fresh frame. The input pointers need not
   coincide, even when their images agree. Each non-runtime call appends
   one new result slot. The callee, its operands, and its return through
   the checked copier are obligations of the same execution derivation. -/
namespace HaleWasm.Heap.Spine.ParserResult
open HaleTrace hiding W
open HaleWord (W)

structure Target where
  entry : Entry
  second : Option Layout

structure Group where
  root : Target
  helpers : List Target

def Group.targets (g : Group) := g.root :: g.helpers

-- The first three reference slots are the first argument, the second
-- argument and the child of the first. An absent slot cannot be read.
structure Request (α : Type) where
  target : Nat
  refs : List Nat
  words : List α
  deriving DecidableEq, Repr

inductive Result (α : Type) where
  | pass (ref : Nat)
  | make (tag : Nat) (fields : List (Option α)) (link : Option Nat)
  deriving DecidableEq, Repr

inductive Path where
  | reject
  | branch (c : Test) (yes no : Path)
  | unary (fn operand : Term) (next : Path)
  | shift (value amount : Term) (next : Path)
  | done (requests : List (Request Term)) (result : Result Term)
  deriving DecidableEq, Repr

def applyWord (fn : Term) (v : W) := fn.eval 128 (fun _ => 8) (environment [v])

def eval (ws : List W) : Path → Option (List (Request W) × Result W)
  | .reject => none
  | .branch c y n =>
    if c.holds 128 (fun _ => 8) (environment ws) then eval ws y else eval ws n
  | .unary fn operand next =>
    let v := operand.eval 128 (fun _ => 8) (environment ws)
    eval (ws ++ [applyWord fn v]) next
  | .shift value amount next =>
    let val := Term.eval 128 (fun _ => 8) (environment ws)
    eval (ws ++ [val value <<< ((val amount).toNat % 64)]) next
  | .done requests r =>
    let val := Term.eval 128 (fun _ => 8) (environment ws)
    some (requests.map fun q => ⟨q.target,q.refs,q.words.map val⟩, match r with
      | .pass i => .pass i
      | .make t fs child => .make t (fs.map (Option.map val)) child)

-- A finite-domain test for one decoded transition. Continue only through
-- a call on the very next cell, using the surviving register positions.
-- The execution theorem checks the full request and returned image.
def follows (reader suffix count acc flag : Nat) (next : W → W → W → Bool) :
    Option (List (Request W) × Result W) → Bool
  | some ([],_) => true
  | some ([⟨i,[1],ws⟩],_) =>
    if i == reader then
      match ws[count]?,ws[acc]?,ws[flag]? with
      | some n,some v,some f => next n v f
      | _,_,_ => false
    else i == suffix
  | _ => false

private structure Reader where
  code : Code
  targets : List (Int × Target)
  first : Nat × List Bool
  second : Option (Nat × List Bool)
  unary : Bool
  -- Additional opened children of the second focus. An opaque final
  -- child may be forwarded, but it cannot be used as a load address.
  more : List (Option (Nat × List Bool))
  forwarded : Nat
  extended : Option Bytes

private structure State where
  frame : Frame
  requests : List (Request Term) := []
  replies : List (Nat × Nat) := []
  link : Option Nat := none
  copied : Option (Nat × Result Term) := none

private def State.reference (s : State) (v : Term) : Option Nat := do
  match ← s.frame.get v with
  | .wrapper => return 0
  | .held => return 1
  | .child => return 2
  | .cursor i false => return 3+i
  | .result =>
    let .result i := v | none
    s.replies.lookup i
  | _ => none

private def load (r : Reader) (s : Frame) (a : Term) (width : Nat) : Option Cell := do
  let (p,d) ← address s a
  match p with
  | .cursor index payload =>
    let (tag,fs) ← (← r.more[index]?)
    let v ← readSlot tag fs width (if payload then .payload else .wrapper,d)
    match v with
    | .payload => return .cursor index true
    | .scalar (.arg 0) => return .scalar (.arg (2+r.forwarded+index))
    | .scalar (.lit n) => return .scalar (.lit n)
    | .child =>
      guard (index + 1 < r.more.length)
      return .cursor (index+1) false
    | _ => none
  | .held | .copied =>
    let (tag,fs) ← r.second
    let v ← readSlot tag fs width (match p with | .held => .wrapper | _ => .payload,d)
    match v with
    | .payload => return .copied
    | .child =>
      guard (!r.more.isEmpty)
      return .cursor 0 false
    | .scalar (.arg 0) => return .scalar (.arg 1)
    | .scalar (.lit n) => return .scalar (.lit n)
    | _ => none
  | _ =>
    let v ← readSlot r.first.1 r.first.2 width (p,d)
    match v with
    | .child => return if r.unary then .held else .child
    | _ => return v

private def source (r : Reader) (s : State) (v : Term) : Option (Result Term) := do
  if let some (site,y) := s.copied then
    guard (v == .result site)
    return y
  if let some i := s.reference v then
    -- A one-reference boundary can pass slot 1 to the checked copier.
    -- This is its loaded child in a unary worker or the second argument
    -- in a binary worker. All other direct returns must be call replies.
    let boundary := r.first.2 == [true] && i == 1
    guard (s.frame.writes.isEmpty && (boundary || i ≥ 3 + r.more.length))
    return .pass i
  let built ← inspect r.code.output s.frame (← s.frame.get v)
  guard (s.frame.writes.length == built.fields.length+2)
  match built.link,s.link with
  | some .result,some _ | none,none => return .make built.tag built.fields s.link
  | some .held,some 1 => return .make built.tag built.fields s.link
  | _,_ => none

private def event (r : Reader) (s : State) (e : Event) : Option State := do
  let f := s.frame
  let site := f.sites.length
  let add := fun (u : State) (v : Option Cell) =>
    {u with frame := {u.frame with sites := f.sites ++ [v]}}
  if s.copied.isSome then
    -- After committing the image only a copy chain or scratch release is legal.
    let .call id _ [] := e | none
    guard (some id == r.code.copy.map Int.ofNat ||
      match r.code.roles.lookup id with | some .release => true | _ => false)
  match e with
  | .load a width => return add s (some (← load r f a width))
  | .store a width v =>
    let t ← put f a width v
    -- A returned row may carry the actual unread tail. An opaque
    -- pointer is never a scalar and only a checked reference can link it.
    if (f.get v).any (fun c => match c with | .result | .held => true | _ => false) then
      guard (width == 4 && s.link.isNone)
      return add {s with frame := t, link := some (← s.reference v)} none
    return add {s with frame := t} none
  | .call id args [] =>
    if some id == r.code.copy.map Int.ofNat then
      let [x,a] := args | none
      let some .arena := f.get a | none
      let y ← source r s x
      return add {s with copied := some (site,y)} none
    if let some j := r.targets.findIdx? (·.1 == id) then
      let (_,target) ← r.targets[j]?
      let a::xs := args | none
      let some .arena := f.get a | none
      let n := if target.second.isSome then 2 else 1
      guard (xs.length == n + target.entry.forwarded)
      let refs ← (xs.take n).mapM s.reference
      let words ← (xs.drop n).mapM (scalar f)
      return add {s with
        requests := s.requests ++ [⟨j,refs,words⟩],
        replies := (site,3+r.more.length+s.requests.length) :: s.replies} (some .result)
    -- The word operands precede the reference on a chain appender.
    -- Indices past the ordinary group are disjoint and name the actual
    -- module function, whose body and copier must be proved by .append.
    if r.extended.isSome && id ≥ 0 && (r.code.roles.lookup id).isNone then
      let [a,n,d,x] := args | none
      let some .arena := f.get a | none
      let ref ← s.reference x
      let q : Request Term := ⟨r.targets.length + id.toNat,[ref],[← scalar f n,← scalar f d]⟩
      return add {s with
        requests := s.requests ++ [q],
        replies := (site,3+r.more.length+s.requests.length) :: s.replies} (some .result)
    -- An inlined observation can own a scratch handle across immutable
    -- input loads only. It is never installed, used or passed on.
    let role ← r.code.roles.lookup id
    if let .release := role then
      if let (j,false)::outer := f.scopes then
        guard (args == [.result j] && outer.head?.any Prod.snd &&
          (f.sites.drop (j+1)).all fun slot => match slot with
          | some .payload | some .copied | some .child | some .held | some (.cursor ..) | some (.scalar _) => true
          | _ => false)
        return add {s with frame := {f with scopes := outer}} none
    let (v,t) ← call r.code f id args
    return add {s with frame := t} v
  | _ => none

-- A retained pure word function has no loads, effects, traps or calls.
-- Both arms must be total. Folding a branch to a pick therefore cannot
-- discard a failing operation.
private def expression (s : Frame) : Tree → Option Term
  | .ret v => scalar s v
  | .branch c y n => do
    let t ← test s c
    return .pick t.bytes t.rel t.a t.b (← expression s y) (← expression s n)
  | _ => none

def index := privateIndex

def wordBody (b : Bytes) (id : Nat) : Option Term := do
  let m ← openModule b
  let _ ← entryBody m id [96,1,126,1,126]
  expression {args := [.scalar (.arg 0)]} (← Trace.structuralBody b id [] none)

private def extra (r : Reader) (s : State) (e : Event) : Option (Path → Path) := do
  let b ← r.extended
  guard s.copied.isNone
  match e with
  | .call (-134) [x,n] [] =>
    return .shift (← scalar s.frame x) (← scalar s.frame n)
  | .call id [x] [] =>
    guard (id ≥ 0 && (r.code.roles.lookup id).isNone)
    return .unary (← wordBody b id.toNat) (← scalar s.frame x)
  | _ => none

private def walk (r : Reader) : Tree → State → Path
  | .step e rest,s =>
    match extra r s e with
    | some bind =>
      let i := 2 + r.forwarded + s.frame.temporaries
      bind (walk r rest {s with frame := s.frame.temporary i})
    | none =>
      match event r s e with
      | some u => walk r rest u
      | none => .reject
  | .branch c y n,s =>
    match test s.frame c with
    | none => .reject
    | some t =>
      if fixed t.a && fixed t.b then
        if t.holds 128 (fun _ => 8) (environment []) then walk r y s else walk r n s
      else .branch t (walk r y s) (walk r n s)
  | .ret v,s =>
    match s.copied with
    | some (i,y) => if !s.frame.live && v == .result i then .done s.requests y else .reject
    | none => .reject
  | _,_ => .reject

-- A focus is either an opened constructor, or an opaque reference
-- (usable as an operand but never a source of fields).
inductive Focus where
  | opaqueRef (x : Image)
  | stop (tag : Nat)
  | more (tag : Nat) (w : W) (tail : Image)
  | link (tag : Nat) (tail : Image)

def Focus.image : Focus → Image
  | .opaqueRef x => x
  | .stop k => .node k []
  | .more k w t => .node k [.word w,.ref t]
  | .link k t => .node k [.ref t]

def Focus.shape : Focus → Option (Nat × Bool)
  | .opaqueRef _ | .link .. => none
  | .stop k => some (k,false)
  | .more k .. => some (k,true)

def Focus.word : Focus → W
  | .more _ w _ => w
  | _ => 0

def Focus.child : Focus → Option Image
  | .more _ _ t | .link _ t => some t
  | _ => none

private def opened (layout : Layout) (shape : Nat × Bool) : Option (Nat × List Bool) := do
  let fs ← layout[shape.1]?
  guard (fs == if shape.2 then [false,true] else [])
  return (shape.1,fs)

private def resolve (b : Bytes) (g : Group) (index : Nat)
    (left right : Option (Nat × Bool)) (more : List (Option (Nat × Bool)))
    (extended := false) (link : Option Nat := none) : Option Path := do
  let m ← openModule b
  let roles ← Trace.roles b
  let targets ← g.targets.mapM fun t => do
    let f ← privateIndex b t.entry.name
    guard (t.entry.forwarded ≤ 30 && (roles.lookup (f : Int)).isNone)
    let ptr := if t.second.isSome then 3 else 2
    let _ ← entryBody m f ([96,ptr+t.entry.forwarded] ++ List.replicate ptr 127 ++
      List.replicate t.entry.forwarded 126 ++ [1,127])
    pure ((f : Int),t)
  let (id,t) ← targets[index]?
  let e := t.entry
  if extended then
    guard (t.second.isNone && more.isEmpty && right.isNone &&
      g.root.entry.copier == e.copier && g.root.entry.output == e.output)
  let copier ← privateIndex b e.copier
  guard ((roles.lookup (copier : Int)).isNone && ((copier : Int) :: targets.map Prod.fst).Nodup)
  let _ ← entryBody m copier [96,2,127,127,1,127]
  let first ← match link with
    | none => opened e.input (← left)
    | some k => do
      guard (e.input[k]? == some [true])
      pure (k,[true])
  let second ← match right with
    | some shape => some <$> opened (t.second.getD e.input) shape
    | none => pure none
  let extra ← more.mapM fun shape => match shape with
    | some pair => some <$> opened (t.second.getD e.input) pair
    | none => pure none
  let create := roles.findSome? fun (i,r) => match r with
    | .create => some i.toNat
    | _ => none
  let tree ← Trace.structuralBody b id.toNat [0] create
  let r : Reader := ⟨⟨id.toNat,some copier,roles,e.output⟩,targets,first,second,t.second.isNone,
    extra,e.forwarded,if extended then some b else none⟩
  let args := [Cell.arena,.wrapper] ++ (if t.second.isSome then [.held] else []) ++
    (List.range e.forwarded).map fun i => Cell.scalar (.arg (2+i))
  return walk r tree {frame := {args}}

def readTokens (b : Bytes) (g : Group) (index : Nat) (left : Nat × Bool) :=
  (resolve b g index (some left) none [] true).getD .reject

def readPrefix (b : Bytes) (g : Group) (index : Nat) (left right : Option (Nat × Bool))
    (more : List (Option (Nat × Bool))) :=
  (resolve b g index left right more).getD .reject

def read (b : Bytes) (g : Group) (index : Nat) (left right : Option (Nat × Bool)) :=
  readPrefix b g index left right []

-- A one-reference row has no leading scalar. It is opened only
-- in the first position, with the exact layout checked by resolve.
def readLink (b : Bytes) (g : Group) (i tag : Nat) :=
  (resolve b g i none none [] (link := some tag)).getD .reject

def readFirst (b : Bytes) (g : Group) (i : Nat) (x : Focus)
    (right : Option (Nat × Bool)) (more : List (Option (Nat × Bool))) : Path :=
  match x with
  | .link k _ => (resolve b g i none right more (link := some k)).getD .reject
  | _ => readPrefix b g i x.shape right more

def Chain : Focus → List Focus → Prop
  | _, [] => True
  | x, y :: rest => x.child = some y.image ∧ Chain y rest

-- In a unary worker, only a checked load from the first argument
-- can expose the next constructor. In a binary worker it stays opaque.
def Inputs (t : Target) (x y : Focus) (xs : List Image) : Prop :=
  if t.second.isSome then xs = [x.image,y.image]
  else xs = [x.image] ∧ (x.child = none ∨ x.child = some y.image)

def finish (env : List (Option Image)) : Result W → Option Image
  | .pass k => env[k]?.join
  | .make k fields link => do
    let child ← match link with
      | some i => env[i]?.join
      | none => pure (.word 0)
    return Row.image ⟨k,fields⟩ child

-- For an output with a child in a different family the self-recursive
-- copier alone is insufficient. Use the same certificate as the caller,
-- pinned to the reached entry's copier, output layout and actual child.
inductive Copied (b : Bytes) (e : Entry) (x : Image) : Prop where
  | regular : Spine.Runs b e .copy x x → Copied b e x
  | mixed {pair : Entry} : OutputCopy b e.copier e.output pair x → Copied b e x

mutual
inductive Executes (b : Bytes) (g : Group) : Nat → List Image → List W → Image → Prop where
  | run {i t xs ws out requests result} (x y : Focus) (more : List Focus) :
      g.targets[i]? = some t → Inputs t x y xs → Chain y more → ws.length = t.entry.forwarded →
      eval (x.word :: y.word :: (ws ++ more.map Focus.word))
        (readFirst b g i x y.shape (more.map Focus.shape)) = some (requests,result) →
      Returns b g ([some x.image,some y.image,x.child] ++ more.map (some ∘ Focus.image))
        requests result out →
      Copied b t.entry out →
      Executes b g i xs ws out
  | cell {i t tag w child ws requests result out} :
      g.targets[i]? = some t → t.second = none → ws.length = t.entry.forwarded →
      eval (w :: 0 :: ws) (readTokens b g i (tag,true)) = some (requests,result) →
      Returns b g [some (Focus.more tag w child).image,some child,some child] requests result out →
      Copied b t.entry out →
      Executes b g i [(Focus.more tag w child).image] ws out
  | append {id tag names steps x n d} :
      Append.read b g.root.entry id tag names = some steps →
      (∀ k, Copied b g.root.entry (Append.rows tag d x k)) →
      Executes b g (g.targets.length + id) [x] [n,d]
        (Append.rows tag d x (Append.count n d steps))

inductive Returns (b : Bytes) (g : Group) :
    List (Option Image) → List (Request W) → Result W → Image → Prop where
  | done {env r v} : finish env r = some v → Returns b g env [] r v
  | call {env i refs ws rest r args x v} :
      refs.mapM (fun j => env[j]?.join) = some args →
      Executes b g i args ws x →
      Returns b g (env ++ [some x]) rest r v →
      Returns b g env (⟨i,refs,ws⟩ :: rest) r v
end

def Runs (b : Bytes) (g : Group) (fuel tape result : Image) :=
  Executes b g 0 [fuel,tape] [] result

-- Use only copy proofs for the returned family and actual returned tag.
theorem terminal {b} {e : Entry} {k : Nat}
    (fit : e.output[k]? = some [])
    (h : plan b e .copy k = .done k []) :
    Spine.Runs b e .copy (.node k []) (.node k []) := by
  refine .leaf (r := ⟨k,[]⟩) (s := ⟨k,[]⟩) fit ?_ rfl rfl (fun _ => rfl) (by intro h; cases h)
  rw [h]
  rfl

theorem execute {b} {g : Group} {i : Nat} {t : Target} {xs} {ws : List W} {out requests result} (x y : Focus)
    (target : g.targets[i]? = some t) (input : Inputs t x y xs)
    (arity : ws.length = t.entry.forwarded)
    (path : eval (x.word :: y.word :: ws) (readFirst b g i x y.shape []) = some (requests,result))
    (returns : Returns b g [some x.image,some y.image,x.child] requests result out)
    (copy : Spine.Runs b t.entry .copy out out) :
    Executes b g i xs ws out :=
  .run x y [] target input trivial arity (by simpa only [List.map_nil, List.append_nil, read] using path)
    returns (.regular copy)

theorem executePrefix {b} {g : Group} {i : Nat} {t : Target} {xs} {ws : List W} {out requests result}
    (x y : Focus) (more : List Focus)
    (target : g.targets[i]? = some t) (input : Inputs t x y xs) (chain : Chain y more)
    (arity : ws.length = t.entry.forwarded)
    (path : eval (x.word :: y.word :: (ws ++ more.map Focus.word))
      (readFirst b g i x y.shape (more.map Focus.shape)) = some (requests,result))
    (returns : Returns b g ([some x.image,some y.image,x.child] ++ more.map (some ∘ Focus.image))
      requests result out)
    (copy : Spine.Runs b t.entry .copy out out) :
    Executes b g i xs ws out :=
  .run x y more target input chain arity path returns (.regular copy)

theorem executeOutput {b} {g : Group} {i : Nat} {t : Target} {xs} {ws : List W} {out requests result}
    {pair : Entry} (x y : Focus) (more : List Focus)
    (target : g.targets[i]? = some t) (input : Inputs t x y xs) (chain : Chain y more)
    (arity : ws.length = t.entry.forwarded)
    (path : eval (x.word :: y.word :: (ws ++ more.map Focus.word))
      (readFirst b g i x y.shape (more.map Focus.shape)) = some (requests,result))
    (returns : Returns b g ([some x.image,some y.image,x.child] ++ more.map (some ∘ Focus.image))
      requests result out)
    (copy : OutputCopy b t.entry.copier t.entry.output pair out) :
    Executes b g i xs ws out :=
  .run x y more target input chain arity path returns (.mixed copy)

end HaleWasm.Heap.Spine.ParserResult
