/- A recursive constructor map in a linked native file, read on the
   shared event tree of `followSysV` / `followARM` and summarized as the
   same plan the Wasm32 reader writes (`HaleWasm.Heap.Spine.Plan`).

   The caller supplies a well-formed image and a live parent arena. Each
   allocation is fresh, disjoint, aligned and fits in the address space.
   Addresses can only select slots, never contribute to a word. A child
   result is available only through an actual recursive call.

   On both targets a wrapper is an eight-byte pointer to its node, a node
   has a four-byte tag at offset 0 and field j in the eight bytes at
   4 + 8j, and a child field holds an eight-byte pointer to a wrapper.
   The worker takes the parent arena and the input wrapper in the first
   two argument registers and returns the output wrapper, copied into the
   parent arena by the deep copier, which takes the value and the arena
   in that order. -/
namespace HaleNative.Spine
open HaleTrace hiding W
open HaleWord (W)

/-! The target-neutral core, as `HaleWasm.Heap.Spine` and
`HaleWasm.Heap` define it for Wasm32: images, rows, plans and their
evaluation, and the check of a masked word on every value. Those files
also hold the Wasm32 reader and storage, which a native package does not
carry, so the same definitions are stated here. -/

-- The proof uses the source family's constructor index and list of
-- field images.
inductive Image where
  | word (v : W)
  | ref (value : Image)
  | node (tag : Nat) (fields : List Image)

-- True denotes a child pointer. This fragment admits at most one per row.
abbrev Layout := List (List Bool)
structure Row where
  tag : Nat
  fields : List (Option W)
  deriving DecidableEq, Repr

inductive Plan where
  | done (tag : Nat) (fields : List (Option Term))
  | fork (test : Test) (yes no : Plan)
  -- A worker with words goes on with the child and the words it passes,
  -- and puts a row of its own over the child's result, or none.
  | resume (args : List Term) (emit : Option (Nat × List (Option Term)))
  -- The high word of a signed product, named as the variable `slot`.
  | mulh (slot : Nat) (a b : Term) (next : Plan)
  | expand (rows : List (Nat × List (Option Term)))
  | suffix (head tail : Row)
  | reject
  deriving Repr, DecidableEq

def environment (xs : List W) : Env := ⟨fun i => xs[i]?.getD 0, fun _ => 0, fun _ => 0⟩

def Plan.eval (xs : List W) : Plan → Option Row
  | .done tag fs =>
    some ⟨tag,fs.map (Option.map (Term.eval 128 (fun _ => 8) (environment xs)))⟩
  | .fork c l r =>
    if c.holds 128 (fun _ => 8) (environment xs) then l.eval xs else r.eval xs
  | .expand .. | .suffix .. | .resume .. | .mulh .. | .reject => none

inductive Mode where
  | worker | copy

def Row.image (r : Row) (child : Image) : Image :=
  .node r.tag (r.fields.map fun x => match x with
    | some v => .word v
    | none => .ref child)

def Row.words (r : Row) : List W := r.fields.map fun x => x.getD 0

def expansion (xs : List W) : Plan → Option (List Row)
  | .expand rs => some (rs.map fun (tag,fs) =>
    ⟨tag,fs.map (Option.map (Term.eval 128 (fun _ => 8) (environment xs)))⟩)
  | _ => none

def prepend : List Row → Image → Image
  | [],y => y
  | r::rs,y => r.image (prepend rs y)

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
  | .expand .. | .suffix .. | .resume .. | .mulh .. | .reject => false

private theorem factor {k : Nat} (x : W) (xs : List W) {p : Plan} (h : p.limitedTo k) :
    p.eval (x::xs) = p.eval [x &&& BitVec.ofNat 64 k] := by
  induction p with
  | reject | expand | suffix | resume | mulh => contradiction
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

/-- A plan whose words use the input only through a mask of `k` gives,
    on every input, its value on the masked word: checking the `k+1`
    masked values checks them all. -/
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

/-! The native layout of a constructor value, on both targets. -/

/-- A wrapper is one pointer. -/
def wrapperBytes : Nat := 8
/-- A node's tag comes first. -/
def tagBytes : Nat := 4
/-- Field `j` of a node: a word, or a pointer to a child's wrapper. -/
def fieldOffset (j : Nat) : Nat := tagBytes + 8 * j
/-- The bytes of a node with `n` fields. -/
def nodeBytes (n : Nat) : Nat := tagBytes + 8 * n

/-- The runtime routines a worker may call, by address in the linked
    file: the allocators, and the scratch arena's create, set and
    release. -/
structure Roles where
  alloc : List Int
  create : Int
  set : Int
  release : Int
  deriving DecidableEq, Repr

inductive Role where
  | alloc | create | set | release

def Roles.lookup (r : Roles) (f : Int) : Option Role :=
  if r.alloc.contains f then some .alloc
  else if f == r.create then some .create
  else if f == r.set then some .set
  else if f == r.release then some .release
  else none

/-- How many argument registers a routine reads. The rest of the seven
    the reader hands a call hold whatever they held. -/
def Role.arity : Role → Nat
  | .alloc => 3
  | .create | .set | .release => 1

/-- The worker and its copier, each at its address in the linked file
    with the bytes of its code, on x86-64 (`arm = false`) or ARM64. -/
structure Entry where
  arm : Bool
  worker : Nat
  code : List Nat
  copier : Nat
  copyCode : List Nat
  roles : Roles
  input : Layout
  output : Layout
  -- How many of the worker's words come before its control word.
  forwarded : Nat := 0
  -- Verified immutable `.rodata` slices `(address, size, bytes)` for
  -- System V x86-64 PIC relative jump tables; empty otherwise.
  tables : List (Nat × Nat × Nat) := []
  deriving DecidableEq, Repr

private inductive Cell where
  | arena | scratch | wrapper | payload | child | result | copied | held
  | block (site bytes : Nat)
  | scalar (expr : Term)
  deriving DecidableEq, Repr

private structure Frame where
  -- The cells the entry's registers hold, by register number.
  args : List (Nat × Cell)
  sites : List (Option Cell) := []
  writes : List ((Nat × Nat) × Cell) := []
  scopes : List (Nat × Bool) := []
  child : Bool := false
  -- The words this worker passes to its call on the child.
  arguments : List Term := []
  -- How many high products are named so far.
  temporaries : Nat := 0
  result : Option Plan := none

private def Frame.live (s : Frame) : Bool := !s.scopes.isEmpty

private def Frame.get (s : Frame) : Term → Option Cell
  | .arg j => s.args.lookup j
  | .read i | .result i => s.sites[i]?.join
  | .lit n => some (.scalar (.lit n))
  | _ => none

/-- A word under a literal mask, with the mask moved inward where the
    result is the same 64-bit word. A narrow load is a word under a mask:
    masked again with fewer bits it is the word under the second mask
    alone, (t & m) & n = t & n where n's bits are all in m. A shifted
    word under a mask is the masked word shifted, (t << k) & n =
    (t & (n >> k)) << k: the low k bits of the shift are zero, and the
    mask keeps no bit the shift drops. -/
private def andLit : Term → Nat → Term
  | .band t (.lit m), n => if n &&& m == n then andLit t n else .band (.band t (.lit m)) (.lit n)
  | .shl t k, n => .shl (andLit t (n >>> k)) k
  | t, n => .band t (.lit n)

-- Reindex scalar expressions to the word slots of the input. Neither a
-- pointer nor an opaque handle is an admissible scalar observation.
private def scalar (s : Frame) : Term → Option Term
  | .add a b => return .add (← scalar s a) (← scalar s b)
  | .sub a b => return .sub (← scalar s a) (← scalar s b)
  | .mul a b => return .mul (← scalar s a) (← scalar s b)
  | .band a b => do
    let a ← scalar s a
    let b ← scalar s b
    return match b with
      | .lit n => andLit a n
      | _ => .band a b
  | .bor a b => return .bor (← scalar s a) (← scalar s b)
  | .bxor a b => return .bxor (← scalar s a) (← scalar s b)
  | .shl a n => return .shl (← scalar s a) n
  | .shr a n => return .shr (← scalar s a) n
  | .pick k r a b y n => return .pick k r (← scalar s a) (← scalar s b) (← scalar s y) (← scalar s n)
  -- The native readers write an immediate added to a register as an
  -- offset. On a word it is the 64-bit sum. On a pointer it is no word:
  -- its base is no scalar, and it is refused below.
  | .plus a i => return .add (← scalar s a) (.lit (i % 2^64).toNat)
  | t => do let .scalar v ← s.get t | none
            return v

-- An address is a cell and a displacement into it. A native address is
-- a whole word: there is no wrap to undo.
private def address (s : Frame) : Term → Option (Cell × Nat)
  | .plus b i => do guard (i ≥ 0); return (← s.get b, i.toNat)
  | a => return (← s.get a, 0)

-- What a load from a slot of the input reads: the node behind a wrapper,
-- the node's tag, a child's wrapper or a word, at the width loaded.
private def readSlot (tag : Nat) (fields : List Bool) (k : Nat) :
    Cell × Nat → Option Cell
  | (.wrapper,0) => do guard (k == wrapperBytes); return .payload
  | (.payload,0) => do guard (k == tagBytes); return .scalar (.lit tag)
  | (.payload,d) => do
    guard (d % 8 == 4)
    let j := d/8
    if ← fields[j]? then
      guard (k == 8)
      return .child
    if k == 1 then return .scalar (.band (.arg j) (.lit 255))
    if k == 2 then return .scalar (.band (.arg j) (.lit 65535))
    if k == 4 then return .scalar (.band (.arg j) (.lit 4294967295))
    guard (k == 8)
    return .scalar (.arg j)
  | _ => none

-- A store into a fresh block: a tag of four bytes at offset 0, a word of
-- eight at 4 + 8j, or an eight-byte pointer, to the node at a wrapper's
-- offset 0 or to a child's wrapper at 4 + 8j. Each slot is written once.
private def put (s : Frame) (a : Term) (k : Nat) (v : Term) : Option Frame := do
  let (.block id size,d) ← address s a | none
  guard (d+k ≤ size && (d == 0 || d%8 == 4) && (s.writes.lookup (id,d)).isNone)
  let c : Cell ← match k with
    | 4 => s.get v
    | 8 => match s.get v with
      | some c@(.block ..) | some c@.result | some c@.held => some c
      | _ => (scalar s v).map Cell.scalar
    | _ => none
  match k,d,c with
  | 4,0,.scalar (.lit _) | 8,0,.block .. => pure ()
  | 8,_,.block .. | 8,_,.result | 8,_,.held | 8,_,.scalar _ => guard (d != 0)
  | _,_,_ => none
  return {s with writes := ((id,d),c) :: s.writes}

private structure Built where
  wrapper : Nat
  payload : Nat
  tag : Nat
  fields : List (Option Term)
  link : Option Cell

private def inspect (layout : Layout) (s : Frame) (v : Cell) : Option Built := do
  let .block p n := v | none
  guard (n == wrapperBytes)
  let .block q size ← s.writes.lookup (p,0) | none
  let .scalar (.lit tag) ← s.writes.lookup (q,0) | none
  let fs ← layout[tag]?
  guard (p != q && tag < 2^32 && size ≥ nodeBytes fs.length && fs.count true ≤ 1)
  let mut values := []
  let mut link := none
  for child in fs, i in [:fs.length] do
    match child, ← s.writes.lookup (q,fieldOffset i) with
    | true, x => link := some x; values := none :: values
    | false, .scalar t => values := some t :: values
    | _,_ => none
  return ⟨p,q,tag,values.reverse,link⟩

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
  self : Int
  copy : Option Int
  roles : Roles
  output : Layout

private def call (c : Code) (s : Frame) (f : Int) (all : List Term) :
    Option (Option Cell × Frame) := do
  if f == c.self && !s.child && s.result.isNone then
    -- The worker on the child, in the same arena: the copier with the
    -- child first, a worker with the arena first and then its words,
    -- each in the order of the call.
    let args := all.take s.args.length
    let a::x::rest := args | none
    let some .arena := s.get (match c.copy with | some _ => a | none => x) | none
    let some .child := s.get (match c.copy with | some _ => x | none => a) | none
    return (some .result,{s with child := true, arguments := ← rest.mapM (scalar s)})
  if let some role := c.roles.lookup f then
    let args := all.take role.arity
    let vs ← args.mapM s.get
    match role,vs with
    | .alloc,[.arena,.scalar (.lit n),.scalar (.lit 16)] =>
      guard (0 < n && n < 2^32)
      return (some (.block s.sites.length n),s)
    | .create,[.arena] =>
      return (some .scratch,{s with scopes := (s.sites.length,false) :: s.scopes})
    | .create,[.scratch] =>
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
      guard (active || (k+1 == s.sites.length && rest.head?.any Prod.snd))
      return (none,{s with scopes := rest})
    | _,_ => none
  let some copier := c.copy | none
  guard (f == copier)
  let args := all.take 2
  let [v,.arena] ← args.mapM s.get | none
  if s.result.isSome then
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
  | _ => false

private def follow (c : Code) (tag : Nat) (fields : List Bool) : Tree → Frame → Plan
  | .ret v,s =>
    if s.live then .reject
    else
      match c.copy,s.get v,s.result with
      | some _,some .copied,some result => result
      | none,some a,none =>
        match finish c.output s a with
        | some (.done t xs) => .done t xs
        | _ => .reject
      | _,_,_ => .reject
  | .step (.call t [a, b] []) rest,s =>
    if t == mulHigh then
      -- The next variable after the node's word, the registers and the
      -- high products named before.
      let words := s.args.countP fun
        | (_, .scalar (.arg _)) => true
        | _ => false
      let i := words + 1 + s.temporaries
      match scalar s a, scalar s b with
      | some x, some y =>
        .mulh i x y (follow c tag fields rest {s with
          temporaries := s.temporaries + 1, sites := s.sites ++ [some (.scalar (.arg i))]})
      | _, _ => .reject
    else
      match step c tag fields s (.call t [a, b] []) with
      | none => .reject
      | some (r,u) => follow c tag fields rest {u with sites := u.sites ++ [r]}
  | .step e rest,s =>
    match step c tag fields s e with
    | none => .reject
    | some (a,u) => follow c tag fields rest {u with sites := u.sites ++ [a]}
  | .branch b y n,s =>
    match test s b with
    | none => .reject
    | some t =>
      if fixed t.a && fixed t.b then
        if t.holds 128 (fun _ => 8) (environment [])
        then follow c tag fields y s else follow c tag fields n s
      else .fork t (follow c tag fields y s) (follow c tag fields n s)
  | _,_ => .reject

/-- One event of the worker on the frame, then `k` on the frame after it:
    the reserved high multiply names its result as the next variable;
    any other event is a step of the frame, as in `follow`. -/
private def onEvent (c : Code) (tag : Nat) (fields : List Bool) (s : Frame) (e : Event)
    (k : Frame → Plan) : Plan :=
  match e with
  | .call t [a, b] [] =>
    if t == mulHigh then
      let words := s.args.countP fun
        | (_, .scalar (.arg _)) => true
        | _ => false
      let i := words + 1 + s.temporaries
      match scalar s a, scalar s b with
      | some x, some y =>
        let u : Frame := {s with temporaries := s.temporaries + 1,
                                 sites := s.sites ++ [some (.scalar (.arg i))]}
        .mulh i x y (k u)
      | _, _ => .reject
    else
      match step c tag fields s e with
      | none => .reject
      | some (r,u) => k {u with sites := u.sites ++ [r]}
  | e =>
    match step c tag fields s e with
    | none => .reject
    | some (r,u) => k {u with sites := u.sites ++ [r]}

private def onEvents (c : Code) (tag : Nat) (fields : List Bool) :
    Frame → List Event → (Frame → Plan) → Plan
  | s, [], k => k s
  | s, e :: es, k => onEvent c tag fields s e fun u => onEvents c tag fields u es k

/-- The plan of the code at `pc`, read and followed together: the shared
    reader's next step at a time, as `explore` takes them, and a test the
    frame decides goes on to its one side only. A stage then reads only
    the paths its control word and its node's tag can take, where reading
    the whole tree first reads every phase's. A finished tree the reader
    returns is followed as in `follow`. -/
private def walk (c : Code) (tag : Nat) (fields : List Bool)
    (next : Nat → List Nat → Nat → HaleTrace.State → Option HaleTrace.Next) :
    Nat → Nat → List Nat → Nat → HaleTrace.State → Frame → Plan
  | 0, _, _, _, _, _ => .reject
  | fuel+1, base, code, pc, st, s =>
    match next base code pc st with
    | none => .reject
    | some (.go pc' st') => walk c tag fields next fuel base code pc' st' s
    | some (.jump base' code' pc' st') => walk c tag fields next fuel base' code' pc' st' s
    | some (.emit e pc' st') =>
      if e.hasMarker then .reject
      else onEvent c tag fields s e fun u => walk c tag fields next fuel base code pc' st' u
    | some (.emit2 e₁ e₂ pc' st') =>
      if e₁.hasMarker || e₂.hasMarker then .reject
      else onEvents c tag fields s [e₁, e₂] fun u => walk c tag fields next fuel base code pc' st' u
    | some (.emits es pc' st') =>
      if es.any Event.hasMarker then .reject
      else onEvents c tag fields s es fun u => walk c tag fields next fuel base code pc' st' u
    | some (.fork t yes no st') =>
      if t.hasMarker then .reject
      else
        match test s t with
        | none => .reject
        | some tt =>
          if fixed tt.a && fixed tt.b then
            if tt.holds 128 (fun _ => 8) (environment [])
            then walk c tag fields next fuel base code yes {st' with facts := (t, true) :: st'.facts} s
            else walk c tag fields next fuel base code no {st' with facts := (t, false) :: st'.facts} s
          else
            .fork tt (walk c tag fields next fuel base code yes {st' with facts := (t, true) :: st'.facts} s)
              (walk c tag fields next fuel base code no {st' with facts := (t, false) :: st'.facts} s)
    | some (.done t) => if t.hasMarker then .reject else follow c tag fields t s

/-- The bytes of a window as one number, the first byte lowest. -/
def image (code : List Nat) : Nat := code.foldr (fun b n => b % 256 + 256 * n) 0

/-- `walk` on ARM64, with the instruction at each step taken from the
    window as a number (`image`) and the shared reader handed that
    instruction alone: a lookup in a long list costs the kernel a step per
    byte before it. A branch inside the window, and a conditional branch
    (`HaleTrace.Arm.condBranch`, the same rule the shared reader follows),
    are taken here; a branch out of the window is a tail call, which the
    shared reader reads from the instruction alone. -/
private def walkArm (c : Code) (tag : Nat) (fields : List Bool) (base size bytes : Nat)
    (quiet : List Int) : Nat → Nat → HaleTrace.State → Frame → Plan
  | 0, _, _, _ => .reject
  | fuel+1, pc, st, s =>
    if size < pc + 4 then .reject else
    let w := (bytes >>> (8 * pc)) % 2^32
    let one := [w % 256, (w >>> 8) % 256, (w >>> 16) % 256, w >>> 24]
    let inside (off : Int) : Option Nat :=
      let t := (pc : Int) + off
      if 0 ≤ t && t < size then some t.toNat else none
    -- The shared reader lists X0 to X6 at a call; a worker's sixth word
    -- is in X7, as it was before the call. The reserved call of a high
    -- product keeps its two operands.
    let x7 : Event → Event := fun
      | .call t args passed =>
        if t == mulHigh then .call t args passed else .call t (args ++ [st.get 7]) passed
      | e => e
    let delegate : Plan :=
      match HaleTrace.Arm.step (base + pc) [] quiet one 0 st with
      | some (.go 4 st') => walkArm c tag fields base size bytes quiet fuel (pc+4) st' s
      | some (.emit e 4 st') =>
        if e.hasMarker then .reject
        else onEvent c tag fields s (x7 e) fun u => walkArm c tag fields base size bytes quiet fuel (pc+4) st' u
      | some (.emit2 e₁ e₂ 4 st') =>
        if e₁.hasMarker || e₂.hasMarker then .reject
        else onEvents c tag fields s [x7 e₁, x7 e₂] fun u => walkArm c tag fields base size bytes quiet fuel (pc+4) st' u
      | some (.emits es 4 st') =>
        if es.any Event.hasMarker then .reject
        else onEvents c tag fields s (es.map x7) fun u => walkArm c tag fields base size bytes quiet fuel (pc+4) st' u
      | some (.done t) =>
        if t.hasMarker then .reject
        else follow c tag fields (match t with | .step e rest => .step (x7 e) rest | t => t) s
      | _ => .reject
    if w >>> 26 == 0x05 then
      match inside (4 * HaleTrace.signed (w % 2^26) 26) with
      | some t => walkArm c tag fields base size bytes quiet fuel t st s
      | none => delegate
    else if w &&& 0xff000010 == 0x54000000 || w &&& 0x7e000000 == 0x34000000 ||
        w &&& 0x7e000000 == 0x36000000 then
      match HaleTrace.Arm.condBranch w st with
      | none => .reject
      | some (t, taken, off) =>
        match inside off with
        | none => .reject
        | some target =>
          let (yes, no) := if taken then (target, pc+4) else (pc+4, target)
          if t.hasMarker then .reject
          else
            match test s t with
            | none => .reject
            | some tt =>
              if fixed tt.a && fixed tt.b then
                if tt.holds 128 (fun _ => 8) (environment [])
                then walkArm c tag fields base size bytes quiet fuel yes {st with facts := (t, true) :: st.facts} s
                else walkArm c tag fields base size bytes quiet fuel no {st with facts := (t, false) :: st.facts} s
              else
                .fork tt (walkArm c tag fields base size bytes quiet fuel yes {st with facts := (t, true) :: st.facts} s)
                  (walkArm c tag fields base size bytes quiet fuel no {st with facts := (t, false) :: st.facts} s)
    else delegate

private def walkArms (s : Frame) (k : Nat → HaleTrace.State → Plan)
    (fallback : Nat) : List (Test × Nat) → HaleTrace.State → Plan
  | [], st' => k fallback st'
  | (t, target) :: rest, st' =>
    if t.hasMarker then .reject
    else
      match test s t with
      | none => .reject
      | some tt =>
        if fixed tt.a && fixed tt.b then
          if tt.holds 128 (fun _ => 8) (environment [])
          then k target {st' with facts := (t, true) :: st'.facts}
          else walkArms s k fallback rest {st' with facts := (t, false) :: st'.facts}
        else
          .fork tt
            (k target {st' with facts := (t, true) :: st'.facts})
            (walkArms s k fallback rest {st' with facts := (t, false) :: st'.facts})

/-- `walk` on System V x86-64, slicing at most 15 instruction bytes out
    of the Nat-encoded window (`image`) per step and resolving stack
    arguments, eight-argument recursive calls and verified `.rodata`
    relative jump tables through `HaleNative.Spine.X86`. -/
private def walkSysV (c : Code) (tag : Nat) (fields : List Bool) (base size bytes : Nat)
    (tables : List (Nat × Nat × Nat)) (quiet : List Int) :
    Nat → Nat → HaleTrace.State → Frame → Plan
  | 0, _, _, _ => .reject
  | fuel+1, pc, st, s =>
    let branch (t : Test) (yes no : Nat) (st' : HaleTrace.State) : Plan :=
      if t.hasMarker then .reject
      else
        match test s t with
        | none => .reject
        | some tt =>
          if fixed tt.a && fixed tt.b then
            if tt.holds 128 (fun _ => 8) (environment [])
            then walkSysV c tag fields base size bytes tables quiet fuel yes
              {st' with facts := (t, true) :: st'.facts} s
            else walkSysV c tag fields base size bytes tables quiet fuel no
              {st' with facts := (t, false) :: st'.facts} s
          else
            .fork tt
              (walkSysV c tag fields base size bytes tables quiet fuel yes
                {st' with facts := (t, true) :: st'.facts} s)
              (walkSysV c tag fields base size bytes tables quiet fuel no
                {st' with facts := (t, false) :: st'.facts} s)
    match X86.stepWindow base size bytes tables quiet pc st with
    | none => .reject
    | some (.go pc' st') => walkSysV c tag fields base size bytes tables quiet fuel pc' st' s
    | some (.events es pc' st') =>
      if es.any Event.hasMarker then .reject
      else onEvents c tag fields s es fun u =>
        walkSysV c tag fields base size bytes tables quiet fuel pc' st' u
    | some (.fork t yes no st') => branch t yes no st'
    | some (.table arms fallback st') =>
      walkArms s (fun pc' st'' => walkSysV c tag fields base size bytes tables quiet fuel pc' st'' s)
        fallback arms st'
    | some (.done t) => if t.hasMarker then .reject else follow c tag fields t s

/-- The registers and caller stack slots that carry the first eight
    arguments: RDI, RSI, RDX, RCX, R8, R9 and `[RSP+8]`, `[RSP+16]` on
    System V x86-64, X0 to X7 on ARM64. -/
def Entry.params (e : Entry) : List Nat :=
  if e.arm then [0,1,2,3,4,5,6,7] else [7,6,2,1,8,9,500,501]

/-- The routines the worker and its copier call: the runtime's, the
    worker itself and the copier. Each takes its arguments in registers
    and leaves the caller's frame as it was, unless an address in the
    frame reaches it, so a word spilled to the frame across a call is
    still there after it. That is the calling convention, taken on trust
    with the rest of this reading. -/
def Entry.quiet (e : Entry) : List Int :=
  e.roles.alloc ++ [e.roles.create, e.roles.set, e.roles.release, e.worker, e.copier]

/-- The shared reader of the entry's target, one step at a time. -/
def Entry.next (e : Entry) : Nat → List Nat → Nat → HaleTrace.State → Option HaleTrace.Next :=
  if e.arm then fun b c => HaleTrace.Arm.step b [] e.quiet c
  else fun b c => HaleTrace.step b [] e.quiet c

/-- The tree of the code at `base` on the entry's target. -/
def Entry.tree (e : Entry) (base : Nat) (code : List Nat) : Tree :=
  if e.arm then followARM base [] e.quiet code else followSysV base [] e.quiet code

/-- The plan of the worker (or of the copier) on an input node with
    `tag`: what it writes for that node, as words of the node's fields. -/
def readPlan (e : Entry) (mode : Mode) (tag : Nat) (extra : List Term := []) : Option Plan := do
  guard (e.worker != e.copier &&
    (e.roles.lookup (e.worker : Int)).isNone && (e.roles.lookup (e.copier : Int)).isNone)
  guard (extra.length + 2 ≤ e.params.length)
  let (base,code,layout,copy,args) := match mode with
    | .worker => (e.worker,e.code,e.input,some (e.copier : Int),
        [Cell.arena,.wrapper] ++ extra.map Cell.scalar)
    | .copy => (e.copier,e.copyCode,e.output,none,[Cell.wrapper,.arena])
  let args := e.params.zip args
  let fields ← layout[tag]?
  guard (fields.count true ≤ 1)
  let c : Code := ⟨base,copy,e.roles,e.output⟩
  if e.arm then
    return walkArm c tag fields base code.length (image code) e.quiet 256 0 {} {args}
  return walkSysV c tag fields base code.length (image code) e.tables e.quiet 256 0 X86.entered {args}

-- The kernel already checks the copier on every constructor. Keep
-- exactly the plans forwarding the same tag and each field in place.
private def slots (fs : List Bool) : List (Option Term) :=
  fs.zipIdx.map fun (child,i) => if child then none else some (.arg i)

def plan (e : Entry) (mode : Mode) (tag : Nat) : Plan :=
  let p := (readPlan e mode tag).getD .reject
  match mode with
  | .worker => p
  | .copy =>
    match e.output[tag]? with
    | none => .reject
    | some fs =>
      match p with
      | .done j ts => if j = tag ∧ ts = slots fs then .done j ts else .reject
      | _ => .reject

def Fits (e : Entry) (m : Mode) (r : Row) : Prop :=
  let layout := match m with | .worker => e.input | .copy => e.output
  layout[r.tag]? = some (r.fields.map Option.isNone)

-- Finite proof trees only, as on Wasm32: both the child and the final
-- copy have to return the exact images used by the parent.
inductive Runs (e : Entry) : Mode → Image → Image → Prop where
  | leaf {m r s v} :
      Fits e m r → (plan e m r.tag).eval r.words = some s →
      r.fields.all Option.isSome → s.fields.all Option.isSome →
      (m = .copy → s.image (.word 0) = v) →
      (m = .worker → Runs e .copy (s.image (.word 0)) v) →
      Runs e m (r.image (.word 0)) v
  | next {m r s x y v} :
      Fits e m r → (plan e m r.tag).eval r.words = some s →
      r.fields.contains none → s.fields.contains none →
      Runs e m x y →
      (m = .copy → s.image y = v) →
      (m = .worker → Runs e .copy (s.image y) v) →
      Runs e m (r.image x) v
  | expand {r rows x y v} :
      Fits e .worker r → expansion r.words (plan e .worker r.tag) = some rows →
      r.fields.contains none → Runs e .worker x y →
      Runs e .copy (prepend rows y) v →
      Runs e .worker (r.image x) v
  | suffix {tag head tail v} :
      Fits e .worker ⟨tag,[]⟩ →
      plan e .worker tag = .suffix head tail →
      Runs e .copy (head.image (tail.image (.word 0))) v →
      Runs e .worker (.node tag []) v

/-! A worker with words, as `HaleWasm.Heap.Spine.Processes` reads one
for Wasm32: at each node it either stops with a row, or goes on with the
child and the words it passes, under a row of its own or none. -/

-- Specialize only a known control word. Every remaining register and
-- input word is arbitrary, including all words carried to the next call.
def stage (e : Entry) (tag : Nat) (phase : W) (arity : Nat) : Plan :=
  let regs := (List.range arity).map fun j => Term.arg (j+1)
  let args := regs.take e.forwarded ++ [.lit phase.toNat] ++ regs.drop e.forwarded
  (readPlan e .worker tag args).getD .reject

inductive Action where
  | stop (r : Row)
  | resume (args : List W) (emit : Option Row)
  deriving DecidableEq, Repr

def act (xs : List W) : Plan → Option Action
  | .fork t y n =>
    if t.holds 128 (fun _ => 8) (environment xs) then act xs y else act xs n
  | .resume args emit =>
    let eval := Term.eval 128 (fun _ => 8) (environment xs)
    some (.resume (args.map eval) (emit.map fun (j,fs) => ⟨j,fs.map (Option.map eval)⟩))
  | .mulh i a b next =>
    if xs.length = i then
      let eval := Term.eval 128 (fun _ => 8) (environment xs)
      act (xs ++ [HaleNative.Arith.smulh (eval a) (eval b)]) next
    else none
  | p => (p.eval xs).map Action.stop

-- With no fixed argument, all forwarded words stay symbolic. The
-- constructor field occupies variable zero even for the terminal tag.
def forwardedStage (e : Entry) (tag : Nat) : Plan :=
  let regs := (List.range e.forwarded).map fun j => Term.arg (j+1)
  (readPlan e .worker tag regs).getD .reject

-- The phase follows the leading forwarded words. Variable zero is the
-- constructor's first word (zero when absent), followed by registers.
def advance (e : Entry) (r : Row) (args : List W) : Option Action := do
  guard (r.fields.isEmpty || (r.fields.length ≤ 2 && r.fields.head?.join.isSome &&
    (r.fields.length == 1 || r.fields[1]? == some none)))
  if args.length == e.forwarded then
    act ((r.words.headD 0)::args) (forwardedStage e r.tag)
  else
    let phase ← args[e.forwarded]?
    let regs := args.take e.forwarded ++ args.drop (e.forwarded+1)
    act ((r.words.headD 0)::regs) (stage e r.tag phase regs.length)

/-- A bit inserted below a left shift, as the native readers leave it: a
    shift, where Wasm32's `joinLow` leaves a product by a power of two. -/
theorem joinLowShl (x y low : W) (n : Nat) (hl : low.toNat < 2^n) :
    (x &&& low) ^^^ (y <<< n) = (x &&& low) ||| (y <<< n) := by
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  by_cases h : n ≤ i
  · have no : low.getLsbD i = false :=
      Nat.testBit_lt_two_pow (Nat.lt_of_lt_of_le hl (Nat.pow_le_pow_right (by decide) h))
    simp [no]
  · simp [BitVec.getLsbD_shiftLeft, Nat.lt_of_not_ge h]

/-- A mask of every bit a left shift keeps, which a bit-field insert
    (ARM64 BFI) writes under the shift, changes nothing. -/
theorem shlMasked (y m : W) (n : Nat) (hm : m = BitVec.allOnes 64 >>> n) :
    (y &&& m) <<< n = y <<< n := by
  subst hm
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  simp only [BitVec.getLsbD_shiftLeft, BitVec.getLsbD_and, BitVec.getLsbD_ushiftRight,
    BitVec.getLsbD_allOnes]
  by_cases h : i < n
  · simp [h]
  · have : n + (i - n) < 64 := by omega
    simp [h, this]

-- A frame equation for every entry at once. Stated for one entry, it
-- holds by `rfl`, but the kernel can then normalize that entry's whole
-- plan to check it: it may unfold `act` beside `advance`. Each side
-- condition here is a closed fact about a row or a list.
theorem advance_stage {e : Entry} {tag : Nat} {fields : List (Option W)}
    {args regs : List W} {w phase : W} {n : Nat} (pre post : List W)
    (hg : (fields.isEmpty || (fields.length ≤ 2 && fields.head?.join.isSome &&
      (fields.length == 1 || fields[1]? == some none))) = true)
    (hw : (Row.words ⟨tag, fields⟩).headD 0 = w)
    (hf : pre.length = e.forwarded)
    (ha : pre ++ phase :: post = args)
    (hr : pre ++ post = regs)
    (hn : regs.length = n) :
    advance e ⟨tag, fields⟩ args = act (w :: regs) (stage e tag phase n) := by
  subst ha hr hn hw
  have hl : ((pre ++ phase :: post).length == e.forwarded) = false := by
    simp only [List.length_append, List.length_cons, beq_eq_false_iff_ne, ne_eq]; omega
  have hp : (pre ++ phase :: post)[e.forwarded]? = some phase := by
    rw [← hf, List.getElem?_append_right (Nat.le_refl _), Nat.sub_self]; rfl
  have ht : (pre ++ phase :: post).take e.forwarded = pre := by
    rw [← hf, List.take_left]
  have hd : (pre ++ phase :: post).drop (e.forwarded + 1) = post := by
    rw [← hf, show pre.length + 1 = (pre ++ [phase]).length by simp,
      show pre ++ phase :: post = (pre ++ [phase]) ++ post by simp, List.drop_left]
  simp only [advance, hg, guard, ite_true, hl, hp, ht, hd]
  rfl

inductive Processes (e : Entry) : List W → Image → Image → Prop where
  | stop {args r s x v} :
    Fits e .worker r → advance e r args = some (.stop s) → s.fields.all Option.isSome →
    Runs e .copy (s.image (.word 0)) v →
    Processes e args (r.image x) v
  | skip {args r more x y v} :
    Fits e .worker r → advance e r args = some (.resume more none) → r.fields.contains none →
    Processes e more x y → Runs e .copy y v →
    Processes e args (r.image x) v
  | emit {args r more s x y v} :
    Fits e .worker r → advance e r args = some (.resume more (some s)) →
    r.fields.contains none → s.fields.contains none →
    Processes e more x y → Runs e .copy (s.image y) v →
    Processes e args (r.image x) v

end HaleNative.Spine
