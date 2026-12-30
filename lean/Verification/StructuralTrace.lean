/- A separated frame for the event tree of a recursive constructor map.
   The caller supplies a well-formed image and a live parent arena. Each
   allocation is fresh, disjoint, aligned and fits in the target address
   space. Addresses can only select slots, never contribute to a word.
   A summary retains the word expressions and tests from the linked tree.
   A child result is available only through an actual recursive call. -/
namespace HaleWasm.Heap.Spine
open HaleTrace hiding W
open HaleWord (W)

-- True denotes a child pointer. This fragment admits at most one per row.
abbrev Layout := List (List Bool)
structure Row where
  tag : Nat
  fields : List (Option W)
  deriving DecidableEq, Repr

-- A successful row selects every observable field, in order. In
-- particular a zero-width token and an absent token remain distinct.
inductive Plan where
  | done (tag : Nat) (fields : List (Option Term))
  | fork (test : Test) (yes no : Plan)
  | resume (args : List Term) (emit : Option (Nat × List (Option Term)))
  | expand (rows : List (Nat × List (Option Term)))
  | suffix (head tail : Row)
  | srem (slot : Nat) (dividend : Term) (divisor : Nat) (next : Plan)
  | urem (slot : Nat) (dividend : Term) (divisor : Nat) (next : Plan)
  | shl (slot : Nat) (value count : Term) (next : Plan)
  | reject
  deriving Repr

def environment (xs : List W) : Env := ⟨fun i => xs[i]?.getD 0, fun _ => 0, fun _ => 0⟩

def Plan.eval (xs : List W) : Plan → Option Row
  | .done tag fs =>
    some ⟨tag,fs.map (Option.map (Term.eval 128 (fun _ => 8) (environment xs)))⟩
  | .fork c l r =>
    if c.holds 128 (fun _ => 8) (environment xs) then l.eval xs else r.eval xs
  | .expand .. | .suffix .. | .resume .. | .srem .. | .urem .. | .shl .. | .reject => none

private inductive Cell where
  | arena | scratch | wrapper | payload | child | result | copied | held
  | cursor (depth : Nat) (payload : Bool)
  | block (site bytes : Nat)
  | scalar (expr : Term)

private structure Frame where
  args : List Cell
  sites : List (Option Cell) := []
  writes : List ((Nat × Nat) × Cell) := []
  temporaries : Nat := 0
  scopes : List (Nat × Bool) := []
  child : Bool := false
  arguments : List Term := []
  result : Option Plan := none

private def Frame.live (s : Frame) : Bool := !s.scopes.isEmpty

private def Frame.get (s : Frame) : Term → Option Cell
  | .arg j => s.args[j]?
  | .read i | .result i => s.sites[i]?.join
  | .lit n => some (.scalar (.lit n))
  | _ => none

-- Reindex scalar expressions to the word slots of the input. Neither a
-- pointer nor an opaque handle is an admissible scalar observation.
private def scalar (s : Frame) : Term → Option Term
  | .add a b => return .add (← scalar s a) (← scalar s b)
  | .sub a b => return .sub (← scalar s a) (← scalar s b)
  | .mul a b => return .mul (← scalar s a) (← scalar s b)
  | .band a b => return .band (← scalar s a) (← scalar s b)
  | .bor a b => return .bor (← scalar s a) (← scalar s b)
  | .bxor a b => return .bxor (← scalar s a) (← scalar s b)
  | .shl a n => return .shl (← scalar s a) n
  | .shr a n => return .shr (← scalar s a) n
  | .pick k r a b y n => return .pick k r (← scalar s a) (← scalar s b) (← scalar s y) (← scalar s n)
  | t => do let .scalar v ← s.get t | none
            return v

-- The reader expresses i32.add as a conditional subtraction of 2^32.
-- Only an in-block access with that exact displacement is admitted.
private def address (s : Frame) : Term → Option (Cell × Nat)
  | .plus b i => do guard (i ≥ 0); return (← s.get b, i.toNat)
  | .pick 8 .lt (.add b (.lit n)) (.lit 4294967296) y (.sub z (.lit 4294967296)) => do
      guard (y == .add b (.lit n) && z == y && n < 2^32)
      return (← s.get b, n)
  | a => return (← s.get a, 0)

private def readSlot (tag : Nat) (fields : List Bool) (k : Nat) :
    Cell × Nat → Option Cell
  | (.wrapper,0) => do guard (k == 4); return .payload
  | (.payload,0) => do guard (k == 4); return .scalar (.lit tag)
  | (.payload,d) => do
    guard (d % 8 == 4)
    let j := d/8
    if ← fields[j]? then
      guard (k == 4)
      return .child
    if k == 1 then return .scalar (.band (.arg j) (.lit 255))
    if k == 2 then return .scalar (.band (.arg j) (.lit 65535))
    guard (k == 8)
    return .scalar (.arg j)
  | _ => none

private def put (s : Frame) (a : Term) (k : Nat) (v : Term) : Option Frame := do
  let (.block id size,d) ← address s a | none
  guard (d+k ≤ size && (d == 0 || d%8 == 4) && (s.writes.lookup (id,d)).isNone)
  let c : Cell ← match k with
    | 4 => s.get v
    | 8 => (scalar s v).map Cell.scalar
    | _ => none
  match k,d,c with
  | 4,_,.block .. | 4,0,.scalar (.lit _) | 4,_,.result | 4,_,.held | 8,_,.scalar _ => guard (d != 0 || k == 4)
  | _,_,_ => none
  return {s with writes := ((id,d),c) :: s.writes}

private structure Built where
  wrapper : Nat
  payload : Nat
  tag : Nat
  fields : List (Option Term)
  link : Option Cell

private def inspect (layout : Layout) (s : Frame) (v : Cell) : Option Built := do
  let .block p 4 := v | none
  let .block q size ← s.writes.lookup (p,0) | none
  let .scalar (.lit tag) ← s.writes.lookup (q,0) | none
  let fs ← layout[tag]?
  guard (p != q && tag < 2^32 && size ≥ 4+8*fs.length && fs.count true ≤ 1)
  let mut values := []
  let mut link := none
  for child in fs, i in [:fs.length] do
    match child, ← s.writes.lookup (q,4+8*i) with
    | true, x => link := some x; values := none :: values
    | false, .scalar t => values := some t :: values
    | _,_ => none
  return ⟨p,q,tag,values.reverse,link⟩

-- A closed suffix consumes two distinct wrapper/payload pairs. It
-- cannot use a recursive result, a payload alias or a dangling pointer.
-- Only a nullary input with no registers may use this plan (Runs.suffix).
private def Built.closed (r : Built) : Row :=
  ⟨r.tag,r.fields.map (Option.map (Term.eval 128 (fun _ => 8) (environment [])))⟩

-- Consume the distinct wrapper/payload writes of each emitted node.
-- A recursive expansion must terminate in the actual child result. Its
-- depth is bounded by this frame's stores, never by the input length.
private def expand (layout : Layout) : Nat → Frame → Built →
    Option (List (Nat × List (Option Term)))
  | 0,_,_ => none
  | n+1,s,r => do
    let (used,rest) := s.writes.partition fun ((i,_),_) => i == r.wrapper || i == r.payload
    guard (used.length == r.fields.length + 2)
    let item := (r.tag,r.fields)
    match r.link with
    | some x@(.block ..) =>
      let next := {s with writes := rest}
      return item :: (← expand layout n next (← inspect layout next x))
    | some .result => guard rest.isEmpty; return [item]
    | _ => none

private def finish (layout : Layout) (s : Frame) (v : Cell) : Option Plan := do
  let r ← inspect layout s v
  match r.link with
  | some x@(.block ..) =>
    guard s.arguments.isEmpty
    if s.child then return .expand (← expand layout s.writes.length s r)
    let t ← inspect layout s x
    guard (t.link.isNone && r.wrapper != t.wrapper && r.wrapper != t.payload &&
      r.payload != t.wrapper && r.payload != t.payload &&
      s.writes.length == 4+r.fields.length+t.fields.length)
    return .suffix r.closed t.closed
  | some .result => guard s.child
  | none => guard (!s.child)
  | _ => none
  guard (s.writes.length == 2+r.fields.length)
  if s.arguments.isEmpty then return .done r.tag r.fields
  return .resume s.arguments (some (r.tag,r.fields))

private structure Code where
  self : Nat
  copy : Option Nat
  roles : List (Int × Trace.Role)
  output : Layout

-- Both image-producing workers and scalar queries recurse on the
-- actual child. Keep every word in the order supplied by the call.
private def descend (s : Frame) (args : List Term) : Option (Option Cell × Frame) := do
  let a::x::rest := args | none
  let some .arena := s.get a | none
  let some .child := s.get x | none
  guard (!s.child && s.result.isNone && args.length == s.args.length)
  return (some .result,{s with child := true, arguments := ← rest.mapM (scalar s)})

private def call (c : Code) (s : Frame) (f : Int) (args : List Term) :
    Option (Option Cell × Frame) := do
  if f == c.self && !s.child && s.result.isNone then
    match c.copy,args with
    | some _,_ => return ← descend s args
    | none,[x,a] =>
      let some .arena := s.get a | none
      let some .child := s.get x | none
      return (some .result,{s with child := true})
    | _,_ => none
  let vs ← args.mapM s.get
  if let some role := c.roles.lookup f then
    match role,vs with
    | .alloc,[.arena,.scalar (.lit n),.scalar (.lit 16)] =>
      guard (0 < n && n < 2^32)
      return (some (.block s.sites.length n),s)
    | .create,[.arena] =>
      -- An inlined helper can create another scratch arena. The
      -- parent is still the only allocation and copy destination.
      return (some .scratch,{s with scopes := (s.sites.length,false) :: s.scopes})
    | .create,[.scratch] =>
      -- An inlined call may create a child of the current scratch
      -- arena. It inherits the active setting and must close first.
      let [.result j] := args | none
      let (k,true)::_ := s.scopes | none
      guard (j == k)
      return (some .scratch,{s with scopes := (s.sites.length,true) :: s.scopes})
    | .set,[.arena] =>
      let (j,false)::rest := s.scopes | none
      return (none,{s with scopes := (j,true)::rest})
    | .release,[.scratch] =>
      let [.result j] := args | none
      let (k,active)::rest := s.scopes | none
      guard (j == k)
      -- An inlined pure helper may leave just a create/release
      -- pair inside the live worker. No event can use that arena.
      guard (active || (k+1 == s.sites.length && rest.head?.any Prod.snd))
      return (none,{s with scopes := rest})
    | _,_ => none
  let some copier := c.copy | none
  let [v,.arena] := vs | none
  guard (f == copier)
  if s.result.isSome then
    -- Only the previous copy can feed the next copy. Retire its
    -- site so neither a later call nor the return can use it again.
    -- Runs.repeat_copy justifies reusing the very same image.
    let .copied := v | none
    let [.result j,_] := args | none
    return (some .copied,{s with sites := s.sites.set j none})
  if let .result := v then
    guard (s.child && !s.arguments.isEmpty && s.writes.isEmpty)
    return (some .copied,{s with result := some (.resume s.arguments none)})
  let row ← finish c.output s v
  return (some .copied,{s with result := some row})

private def step (c : Code) (tag : Nat) (fields : List Bool) (s : Frame) :
    Event → Option (Option Cell × Frame)
  | .load a k => return (some (← readSlot tag fields k (← address s a)),s)
  | .store a k v => return (none,← put s a k v)
  | .call f args [] => call c s f args
  | _ => none

private def test (s : Frame) (t : Test) : Option Test := do
  return {t with a := ← scalar s t.a, b := ← scalar s t.b}

private def fixed : Term → Bool
  | .lit _ => true
  | .band a b | .bxor a b | .bor a b | .mul a b | .add a b | .sub a b => fixed a && fixed b
  | .shl a _ | .shr a _ => fixed a
  -- A wrapped i32 tag switch can retain a conditional even after the
  -- constructor is known. No comparison or arm may read the environment.
  | .pick _ _ a b y n => fixed a && fixed b && fixed y && fixed n
  | _ => false

private inductive InputFrame where
  | node (tag : Nat) (fields : List Bool)
  | update
  | prepend
  | words

private def InputFrame.isWords : InputFrame → Bool
  | .words => true
  | _ => false

-- A state update may call its worker once, on the original immutable
-- state. Record every word passed to that call. Only its returned
-- pointer can occupy the child slot of a copied row.
private def updateStep (c : Code) (s : Frame) (e : Event) :
    Option (Option Cell × Frame) := do
  match e with
  | .call f args [] =>
    if f == c.self then
      let a::x::ws := args | none
      let some .arena := s.get a | none
      let some .held := s.get x | none
      guard (!s.child && s.result.isNone && args.length + 1 == s.args.length)
      return (some .result,{s with child := true, arguments := ← ws.mapM (scalar s)})
    call c s f args
  | .store a k v => return (none,← put s a k v)
  | _ => none

-- Prepend builds one fresh row whose link is the original immutable
-- history. Only the actual copier may consume it. Neither an unlinked
-- allocation nor a recursive result can stand in for the history.
private def prependStep (c : Code) (s : Frame) : Event → Option (Option Cell × Frame)
  | .store a k v => do
    guard s.result.isNone
    return (none,← put s a k v)
  | .call f args [] => do
    if (c.roles.lookup f).isSome then return ← call c s f args
    let some g := c.copy | none
    guard (f == g && s.result.isNone)
    let [row,a] := args | none
    let some .arena := s.get a | none
    let r ← inspect c.output s (← s.get row)
    let some .held := r.link | none
    guard (s.writes.length == 2+r.fields.length)
    return (some .copied,{s with result := some (.resume [] (some (r.tag,r.fields)))})
  | _ => none

-- A word helper has no pointer inputs, memory effects or recursive
-- calls. The same scratch lifetime checks apply as for workers.
private def InputFrame.step (input : InputFrame) (c : Code) (s : Frame) (e : Event) :
    Option (Option Cell × Frame) := do
  if let .node tag fs := input then return ← Spine.step c tag fs s e
  if let .update := input then return ← updateStep c s e
  if let .prepend := input then return ← prependStep c s e
  let .call f args [] := e | none
  match ← c.roles.lookup f with
  | .alloc => none
  | _ => call c s f args

-- A temporary occupies the next environment slot, but its result
-- is read at the original event site, including intervening calls.
private def Frame.temporary (s : Frame) (i : Nat) : Frame :=
  {s with temporaries := s.temporaries + 1, sites := s.sites ++ [some (.scalar (.arg i))]}

-- Trace reserves -0x82 for i64.rem_u. A zero divisor traps.
-- Only a nonzero literal divisor is supported.
private def unsignedStep (s : Frame) (base : Nat) (ev : Event)
    (next : Frame → Plan) : Plan :=
  match ev with
  | .call (-130) [v,.lit k] [] =>
    match scalar s v with
    | some x =>
      if k > 0 && k < 2^64 then
        let i := base + s.temporaries
        .urem i x k (next (s.temporary i))
      else .reject
    | none => .reject
  | _ => .reject

-- Only a variable i64.shl emits the -0x86 event. The trace already
-- represents shifts by an immediate as ordinary scalar terms.
private def shiftStep (s : Frame) (base : Nat) (ev : Event)
    (next : Frame → Plan) : Plan :=
  match ev with
  | .call (-134) [v,n] [] =>
    if let .lit _ := n then .reject else
    match scalar s v, scalar s n with
    | some x, some y =>
      let i := base + s.temporaries
      .shl i x y (next (s.temporary i))
    | _,_ => .reject
  | _ => .reject

-- A fixed phase consumes no environment slot. Reserve the first slot
-- for a node's data word, even when this tag has no payload.
private def temporaryBase (input : InputFrame) (s : Frame) : Nat :=
  let words := s.args.countP fun
    | .scalar (.arg _) => true
    | _ => false
  match input with | .node .. => words + 1 | _ => words

private def follow (c : Code) (input : InputFrame) : Tree → Frame → Plan
  | .ret v,s =>
    if s.live then .reject
    else if input.isWords then
      match scalar s v with
      | some w => .done 0 [some w]
      | none => .reject
    else
      match input,c.copy,s.get v,s.result with
      | .node ..,some _,some .copied,some result => result
      | .prepend,_,some .copied,some result@(.resume [] (some _)) => result
      | .update,_,some .copied,some result@(.resume _ (some _)) => result
      | .node ..,none,some a,none | .update,_,some a,none =>
        match finish c.output s a with
        | some (.done t xs) => .done t xs
        | _ => .reject
      | _,_,_,_ => .reject
  | .step (.call (-129) [v,.lit k] []) rest,s =>
    -- Trace reserves -0x81 for i64.rem_s. A Wasm function index is
    -- unsigned. No division by zero or substitution of unsigned rem.
    match scalar s v with
    | some x =>
      if k > 0 && k < 2^64 && (input.isWords || (c.copy.isSome && s.args.length > 2)) then
        let i := temporaryBase input s + s.temporaries
        .srem i x k (follow c input rest {s with
          temporaries := s.temporaries + 1, sites := s.sites ++ [some (.scalar (.arg i))]})
      else .reject
    | none => .reject
  | .step ev@(.call (-130) ..) rest,s =>
    if input.isWords || (c.copy.isSome && s.args.length > 2) then
      unsignedStep s (temporaryBase input s) ev fun u => follow c input rest u
    else .reject
  | .step ev@(.call (-134) ..) rest,s =>
    if input.isWords || (c.copy.isSome && s.args.length > 2) then
      shiftStep s (temporaryBase input s) ev fun u => follow c input rest u
    else .reject
  | .step e rest,s =>
    match input.step c s e with
    | none => .reject
    | some (a,u) => follow c input rest {u with sites := u.sites ++ [a]}
  | .branch b y n,s =>
    match test s b with
    | none => .reject
    | some t =>
      if fixed t.a && fixed t.b then
        if t.holds 128 (fun _ => 8) (environment [])
        then follow c input y s else follow c input n s
      else .fork t (follow c input y s) (follow c input n s)
  | _,_ => .reject

private def readFrame (b : Bytes) (f : Nat) (c : Code) (arena : Nat) (input : InputFrame)
    (args : List Cell) : Option Plan := do
  let create := c.roles.findSome? fun (i,r) => match r with
    | .create => some i.toNat
    | _ => none
  let t ← Trace.structuralBody b f [arena] create
  return follow c input t {args}

-- Resolve an arena-taking scalar helper. The caller supplies its i64
-- arguments in order, with no constructor field at position zero.
def readWords (b : Bytes) (name : List Nat) (arity : Nat) : Option Plan := do
  guard (arity ≤ 31)
  let m ← openModule b
  let f ← privateIndex b name
  let rt ← Trace.roles b
  guard (rt.lookup (f : Int)).isNone
  let _ ← entryBody m f ([96,1+arity,127] ++ List.replicate arity 126 ++ [1,126])
  let args := Cell.arena :: (List.range arity).map fun j => .scalar (.arg j)
  readFrame b f ⟨f,none,rt,[]⟩ 0 .words args

end HaleWasm.Heap.Spine

namespace HaleWasm.Heap.Spine
open HaleTrace hiding W
open HaleWord (W)

structure Entry where
  name : List Nat
  copier : List Nat
  input : Layout
  output : Layout
  forwarded : Nat

inductive Mode where
  | worker | copy

-- Resolve both full pointer signatures, including the helper's reversed
-- arena position. Never infer an erased argument from a closed call.
def readPlan (b : Bytes) (e : Entry) (mode : Mode) (tag : Nat) (extra : List Term := []) : Option Plan := do
  let m ← openModule b
  let f ← privateIndex b e.name
  let g ← privateIndex b e.copier
  if let .worker := mode then
    guard (extra.length ≤ 30)
    let _ ← entryBody m f ([96,2+extra.length,127,127] ++ List.replicate extra.length 126 ++ [1,127])
  let _ ← entryBody m g [96,2,127,127,1,127]
  let rt ← Trace.roles b
  guard (f != g && (rt.lookup (f : Int)).isNone && (rt.lookup (g : Int)).isNone)
  let (id,arena,layout,copy,args) := match mode with
    | .worker => (f,0,e.input,some g,[Cell.arena,.wrapper] ++ extra.map Cell.scalar)
    | .copy => (g,1,e.output,none,[Cell.wrapper,.arena])
  let fields ← layout[tag]?
  guard (fields.count true ≤ 1)
  readFrame b id ⟨id,copy,rt,e.output⟩ arena (.node tag fields) args

-- A state update takes the new word before the state pointer, then
-- the worker's word arguments. The copy uses the reversed arena ABI.
def readUpdate (b : Bytes) (name : List Nat) (worker : Entry) : Option Plan := do
  let n := worker.forwarded
  guard (0 < n && n ≤ 29 && worker.input == worker.output)
  let m ← openModule b
  let f ← privateIndex b name
  let g ← privateIndex b worker.name
  let h ← privateIndex b worker.copier
  let roles ← Trace.roles b
  guard (f != g && g != h && f != h && [f,g,h].all fun i => (roles.lookup (i : Int)).isNone)
  let words := List.replicate n 126
  let _ ← entryBody m f ([96,3+n,127,126,127] ++ words ++ [1,127])
  let _ ← entryBody m g ([96,2+n,127,127] ++ words ++ [1,127])
  let _ ← entryBody m h [96,2,127,127,1,127]
  let args := [Cell.arena,.scalar (.arg 0),.held] ++
    (List.range n).map fun j => .scalar (.arg (j+1))
  readFrame b f ⟨g,some h,roles,worker.output⟩ 0 .update args

-- A direct constructor takes exactly one word and the old history.
-- There is no trimming worker, and the copy still runs with the
-- reversed arena ABI on the freshly assembled image.
def readPrepend (b : Bytes) (name : List Nat) (worker : Entry) : Option Plan := do
  guard (worker.forwarded == 0 && worker.input == worker.output && name == worker.name)
  let m ← openModule b
  let f ← privateIndex b name
  let g ← privateIndex b worker.copier
  let roles ← Trace.roles b
  guard (f != g && [f,g].all fun i => (roles.lookup (i : Int)).isNone)
  let _ ← entryBody m f [96,3,127,126,127,1,127]
  let _ ← entryBody m g [96,2,127,127,1,127]
  readFrame b f ⟨f,some g,roles,worker.output⟩ 0 .prepend [.arena,.scalar (.arg 0),.held]

-- The kernel already checks the copier on every constructor. Keep
-- exactly the plans forwarding the same tag and each field in place.
private def slots (fs : List Bool) : List (Option Term) :=
  fs.zipIdx.map fun (child,i) => if child then none else some (.arg i)

def plan (b : Bytes) (e : Entry) (mode : Mode) (tag : Nat) : Plan :=
  let p := (readPlan b e mode tag).getD .reject
  match mode with
  | .worker => p
  | .copy =>
    match e.output[tag]? with
    | none => .reject
    | some fs =>
      match p with
      | .done j ts => if j = tag ∧ ts = slots fs then .done j ts else .reject
      | _ => .reject

-- The fields in a frame use offsets 4+8*j in the pointed-to payload.
-- The wrapper and reference slots are four bytes, the words eight.
def Row.image (r : Row) (child : Image) : Image :=
  .node r.tag (r.fields.map fun x => match x with
    | some v => .word v
    | none => .ref child)

def Row.words (r : Row) : List W := r.fields.map fun x => x.getD 0

def Fits (e : Entry) (m : Mode) (r : Row) : Prop :=
  let layout := match m with | .worker => e.input | .copy => e.output
  layout[r.tag]? = some (r.fields.map Option.isNone)

def expansion (xs : List W) : Plan → Option (List Row)
  | .expand rs => some (rs.map fun (tag,fs) =>
    ⟨tag,fs.map (Option.map (Term.eval 128 (fun _ => 8) (environment xs)))⟩)
  | _ => none

def prepend : List Row → Image → Image
  | [],y => y
  | r::rs,y => r.image (prepend rs y)

-- Finite proof trees only. Both the child and the final copy have to
-- return the exact images used by the parent. There is no oracle for an
-- inlined field, an unavailable callee or an unverified copy.
inductive Runs (b : Bytes) (e : Entry) : Mode → Image → Image → Prop where
  | leaf {m r s v} :
      Fits e m r → (plan b e m r.tag).eval r.words = some s →
      r.fields.all Option.isSome → s.fields.all Option.isSome →
      (m = .copy → s.image (.word 0) = v) →
      (m = .worker → Runs b e .copy (s.image (.word 0)) v) →
      Runs b e m (r.image (.word 0)) v
  | next {m r s x y v} :
      Fits e m r → (plan b e m r.tag).eval r.words = some s →
      r.fields.contains none → s.fields.contains none →
      Runs b e m x y →
      (m = .copy → s.image y = v) →
      (m = .worker → Runs b e .copy (s.image y) v) →
      Runs b e m (r.image x) v
  | expand {r rows x y v} :
      Fits e .worker r → expansion r.words (plan b e .worker r.tag) = some rows →
      r.fields.contains none → Runs b e .worker x y →
      Runs b e .copy (prepend rows y) v →
      Runs b e .worker (r.image x) v
  | suffix {tag head tail v} :
      Fits e .worker ⟨tag,[]⟩ →
      plan b e .worker tag = .suffix head tail →
      Runs b e .copy (head.image (tail.image (.word 0))) v →
      Runs b e .worker (.node tag []) v

-- The result may contain either a recursive child or a value of the
-- expansion family. Decode the result copier at its own address even
-- when the unique child call must go to a different copier.
def checkOutputCopy (b : Bytes) (copier : List Nat) (layout : Layout) (pair : Entry) (tag : Nat) (fs : List Bool)
    (nested : Bool) : Bool :=
  let check : Option Unit := do
    guard (layout[tag]? == some fs && fs.count true ≤ 1)
    let m ← openModule b
    let roles ← Trace.roles b
    let f ← privateIndex b copier
    let g ← if nested then privateIndex b pair.copier else some f
    guard ((roles.lookup (f : Int)).isNone && (roles.lookup (g : Int)).isNone)
    let _ ← entryBody m f [96,2,127,127,1,127]
    let .done k ts ← readFrame b f ⟨g,none,roles,layout⟩ 1
      (.node tag fs) [.wrapper,.arena] | none
    guard (tag == k && ts == slots fs)
  check.isSome

inductive OutputCopy (b : Bytes) (copier : List Nat) (layout : Layout) (pair : Entry) : Image → Prop where
  | leaf (r : Row) :
      r.fields.all Option.isSome →
      checkOutputCopy b copier layout pair r.tag (r.fields.map Option.isNone) false →
      OutputCopy b copier layout pair (r.image (.word 0))
  | next (r : Row) {x} :
      r.fields.contains none →
      checkOutputCopy b copier layout pair r.tag (r.fields.map Option.isNone) false →
      OutputCopy b copier layout pair x → OutputCopy b copier layout pair (r.image x)
  | nested (r : Row) {x} :
      r.fields.contains none →
      checkOutputCopy b copier layout pair r.tag (r.fields.map Option.isNone) true →
      Runs b pair .copy x x → OutputCopy b copier layout pair (r.image x)

private theorem copy_row {b : Bytes} {e : Entry} {r s : Row} (fit : Fits e .copy r)
    (ok : (plan b e .copy r.tag).eval r.words = some s) : r = s := by
  unfold Fits at fit
  simp only [plan, fit] at ok
  split at ok <;> try contradiction
  split at ok <;> try contradiction
  rename_i eq
  rw [eq.1, eq.2] at ok
  rw [← Option.some.inj ok]
  obtain ⟨tag,fields⟩ := r
  congr 1
  apply List.ext_getElem
  · simp [slots]
  · intro i h k
    simp only [slots, List.getElem_map, List.getElem_zipIdx, Nat.zero_add]
    cases f : fields[i] <;>
      simp [Term.eval, environment, Row.words, List.getElem?_eq_getElem h, f]

theorem Runs.copy_eq {b : Bytes} {e : Entry} {x y : Image}
    (run : Runs b e .copy x y) : x = y := by
  generalize same : Mode.copy = m at run
  induction run with
  | leaf fit ok _ _ eq _ =>
    cases same
    rw [copy_row fit ok, eq rfl]
  | next fit ok _ _ _ eq _ ih _ =>
    cases same
    rw [copy_row fit ok, ih rfl, eq rfl]
  | expand | suffix => contradiction

def Copies (b : Bytes) (e : Entry) : Nat → Image → Image → Prop
  | 0,x,y => x = y
  | n+1,x,y => ∃ z, Runs b e .copy x z ∧ Copies b e n z y

theorem Runs.repeat_copy {b : Bytes} {e : Entry} {x y : Image}
    (run : Runs b e .copy x y) (n : Nat) : Copies b e (n+1) x y := by
  have eq := run.copy_eq
  subst y
  induction n with
  | zero => exact ⟨x,run,rfl⟩
  | succ n ih => exact ⟨x,run,ih⟩

-- This relation concerns two linked entries invoked in sequence.
-- It does not assert a call site, a fused entry or a particular caller.
def Composed (b : Bytes) (first second : Entry) (x z : Image) : Prop :=
  ∃ y, Runs b first .worker x y ∧ Runs b second .worker y z

theorem compose {b : Bytes} {first second : Entry} {X Y Z : Type}
    {input : X → Image} {middle : Y → Image} {output : Z → Image}
    {f : X → Y} {g : Y → Z}
    (a : ∀ x, Runs b first .worker (input x) (middle (f x)))
    (c : ∀ y, Runs b second .worker (middle y) (output (g y))) (x : X) :
    Composed b first second (input x) (output (g (f x))) :=
  ⟨_,a x,c (f x)⟩

end HaleWasm.Heap.Spine

namespace HaleWasm.Heap.Spine
open HaleTrace hiding W
open HaleWord (W)

deriving instance DecidableEq for Plan

-- Factor a small mask only if every use of the input in the linked
-- branch tests AND the stored values passes through that exact mask.
private def limited (k : Nat) : Term → Bool
  | .lit _ => true
  | .band a b =>
    (a == .arg 0 && b == .lit k) || (limited k a && limited k b)
  | .add a b | .mul a b | .sub a b | .bxor a b | .bor a b => limited k a && limited k b
  | .shl a _ | .shr a _ => limited k a
  | .pick _ _ a b y n => limited k a && limited k b && limited k y && limited k n
  | _ => false

private theorem limited_eval {k : Nat} (x : W) (xs : List W) {t : Term} (h : limited k t) :
    t.eval 128 (fun _ => 8) (environment (x::xs)) =
    t.eval 128 (fun _ => 8) (environment [x &&& (BitVec.ofNat 64 k)]) := by
  induction t <;> simp only [limited, Bool.and_eq_true,Bool.or_eq_true,beq_iff_eq] at h
    <;> try contradiction
  case band a b ih jh =>
    rcases h with ⟨rfl,rfl⟩|⟨u,v⟩
    · change x &&& BitVec.ofNat 64 k = (x &&& BitVec.ofNat 64 k) &&& BitVec.ofNat 64 k
      rw [BitVec.and_assoc,BitVec.and_self]
    · simp only [Term.eval,ih u,jh v]
  all_goals simp only [Term.eval] <;> grind

def Plan.limitedTo (k : Nat) : Plan → Bool
  | .done _ fs => fs.all fun f => f.all (limited k)
  | .fork t y n => limited k t.a && limited k t.b && y.limitedTo k && n.limitedTo k
  | .expand .. | .suffix .. | .resume .. | .srem .. | .urem .. | .shl .. | .reject => false

private theorem factor {k : Nat} (x : W) (xs : List W) {p : Plan} (h : p.limitedTo k) :
    p.eval (x::xs) = p.eval [x &&& BitVec.ofNat 64 k] := by
  induction p with
  | reject | expand | suffix | resume | srem | urem | shl => contradiction
  | fork t y n ih jh =>
    simp only [Plan.limitedTo,Bool.and_eq_true] at h
    simp only [Plan.eval,Test.holds,limited_eval x xs h.1.1.1,limited_eval x xs h.1.1.2,ih h.1.2,jh h.2]
    rfl
  | done tag fs =>
    simp only [Plan.limitedTo,List.all_eq_true] at h
    simp only [Plan.eval]
    congr 2
    apply List.map_congr_left
    intro f hf
    cases f with
    | none => rfl
    | some t => exact congrArg some (limited_eval x xs (t := t) (h _ hf))

theorem checked {p : Plan} (k : Nat) (expected : W → Row)
    (safe : p.limitedTo k)
    (cases : (List.range (k+1)).all fun i =>
      decide (p.eval [BitVec.ofNat 64 i] = some (expected (BitVec.ofNat 64 i))))
    (x : W) (xs : List W) :
    p.eval (x::xs) = some (expected (x &&& BitVec.ofNat 64 k)) := by
  rw [factor x xs safe]
  simp only [List.all_eq_true,List.mem_range,decide_eq_true_eq] at cases
  let v := x &&& BitVec.ofNat 64 k
  have hl : v.toNat < k+1 := by
    unfold v
    rw [BitVec.toNat_and]
    exact Nat.lt_succ_of_le (Nat.le_trans Nat.and_le_right (Nat.mod_le k _))
  have h := cases v.toNat hl
  rw [BitVec.ofNat_toNat,BitVec.setWidth_eq] at h
  exact h

end HaleWasm.Heap.Spine
