/- Wasm32 physical output-buffer entry decoder and `LinkedWriter` bridge.

   Reads a private 5-parameter Hale Wasm32 arena-ABI entry
   `(arena: i32, ..., -> i64)` directly from `artifactBytes`, decoding
   linear-memory effective addresses with exact WebAssembly 1.0 §4.4.7
   semantics (`i32.add` wraps modulo `2^32`, `memarg.offset` adds without
   modulo-`2^32` truncation), 1-byte stores (`i32.store8` and `i64.store8`),
   constructor loads, scalar guards, and direct self-recursion into a
   `HaleTrace.Tree`, then instantiates `HaleTrace.Output.linkedWriterOfTree`
   at `bits = 32, ptrBytes = 4, limit = memorySize b`. -/
namespace HaleWasm.Output
open HaleTrace

private def low32 (t : Term) : Term := .band t (.lit 4294967295)

private def flip64 : Term → Term
  | .lit n => .lit (n ^^^ 9223372036854775808)
  | t => .bxor t (.lit 9223372036854775808)

private def wasmEA (base : Term) (off : Nat) : Term :=
  if off == 0 then low32 base else .add (low32 base) (.lit off)

private inductive Cond where
  | atom (c : Test) (invert : Bool)
  | band (a b : Cond)
  | bor (a b : Cond)

private def Cond.neg : Cond → Cond
  | .atom c inv => .atom c (!inv)
  | .band a b => .bor a.neg b.neg
  | .bor a b => .band a.neg b.neg

private inductive Val where
  | arena (t : Term)
  | i32 (t : Term)
  | i64 (t : Term)
  | cond (c : Cond)

private def Val.ty : Val → Nat
  | .i64 _ => 0x7e
  | _ => 0x7f

private def Val.term : Val → Option Term
  | .arena t | .i32 t | .i64 t => some t
  | .cond _ => none

private def Val.asCond : Val → Option Cond
  | .cond c => some c
  | .i32 t => some (.atom ⟨4, t, .lit 0, .eq⟩ true)
  | _ => none

private structure Sig where
  args : List Nat
  ret : Option Nat

private def fnSig (m : Module) (f : Nat) : Option Sig := do
  let p ← definedType m f
  guard (byte m.bytes p == 0x60)
  let ins ← sized m.bytes (p + 1)
  guard (ins.hi - ins.lo ≤ 32)
  let args := (List.range (ins.hi - ins.lo)).map fun k => byte m.bytes (ins.lo + k)
  guard (args.all fun t => t == 0x7f || t == 0x7e)
  let outs ← sized m.bytes ins.hi
  if outs.hi == outs.lo then return ⟨args, none⟩
  guard (outs.hi == outs.lo + 1)
  let r := byte m.bytes outs.lo
  guard (r == 0x7f || r == 0x7e)
  return ⟨args, some r⟩

private structure State where
  pc : Nat
  createFn : Option Nat
  locals : List Val
  stack : List Val := []
  labels : List Nat := []
  site : Nat := 0

private def initState (b : Bytes) (body : Span) (paramTypes : List Nat)
    (createFn : Option Nat) : Option State := do
  let (groups, q) ← read b body.lo
  guard (groups ≤ 64)
  let mut locals := paramTypes.zipIdx.map fun (ty, i) =>
    if i == 0 then Val.arena (.arg 0)
    else if ty == 0x7e then .i64 (.arg i)
    else .i32 (.arg i)
  let mut pc := q
  for _ in [0:groups] do
    let (cnt, p) ← read b pc
    let ty := byte b p
    guard ((ty == 0x7f || ty == 0x7e) && locals.length + cnt ≤ 128)
    locals := locals ++ List.replicate cnt (if ty == 0x7e then .i64 (.lit 0) else .i32 (.lit 0))
    pc := p + 1
  guard (pc < body.hi)
  return { pc, createFn, locals }

private def jumpTable (b : Bytes) (p : Nat) : Option (List Nat × Nat × Nat) := do
  let (n, q) ← read b p
  guard (n ≤ 64)
  let mut cur := q
  let mut arms := []
  for _ in [0:n] do
    let (d, next) ← read b cur
    arms := d :: arms
    cur := next
  let (last, next) ← read b cur
  return (arms.reverse, last, next)

private def memArg (b : Bytes) (p maxAlign : Nat) : Option (Nat × Nat) := do
  let (align, q) ← read b p
  guard (align ≤ maxAlign)
  let (off, r) ← read b q
  guard (off < 2^32)
  return (off, r)

private def decodeImm (b : Bytes) (op p : Nat) : Option (Nat × Nat) := do
  if op == 0x0e then return (0, (← jumpTable b p).2.2)
  if [0x02, 0x0c, 0x0d, 0x10, 0x20, 0x21, 0x22, 0x23, 0x24].contains op then
    return ← read b p
  if op == 0x41 || op == 0x42 then
    let bits := if op == 0x42 then 64 else 32
    let (v, q) ← leb b p (if bits == 32 then 5 else 10)
    let sign := if byte b (q - 1) < 64 then 0 else (2 ^ (7 * (q - p))) % (2 ^ bits)
    return ((v + 2 ^ bits - sign) % (2 ^ bits), q)
  if [0x2d, 0x31, 0x3a, 0x3c].contains op then return ← memArg b p 0
  if [0x2f, 0x33, 0x3b, 0x3d].contains op then return ← memArg b p 1
  if [0x28, 0x35, 0x36, 0x3e].contains op then return ← memArg b p 2
  if [0x29, 0x37].contains op then return ← memArg b p 3
  guard ([0x00, 0x01, 0x0b, 0x0f, 0x1a, 0x1b,
          0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x4b, 0x4c, 0x4d, 0x4e, 0x4f,
          0x50, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a,
          0x6a, 0x6b, 0x71, 0x72, 0x73, 0x74, 0x76,
          0x7c, 0x7d, 0x7e, 0x83, 0x84, 0x85, 0x86, 0x88,
          0xa7, 0xad].contains op)
  return (0, p)

private def findBlockEnd (b : Bytes) (pc stop depth : Nat) : Nat → Option Nat
  | 0 => none
  | fuel + 1 => do
    guard (pc + 1 < stop)
    let op := byte b pc
    let (a, q) ← decodeImm b op (pc + 1)
    if op == 0x0b && depth == 0 then return q
    if op == 0x02 then guard (a == 0x40)
    let d := if op == 0x02 then depth + 1 else if op == 0x0b then depth - 1 else depth
    findBlockEnd b q stop d fuel

private def jumpTo (s : State) (d : Nat) : Option State := do
  let dst ← s.labels[d]?
  return { s with pc := dst, labels := s.labels.drop (d + 1), stack := [] }

private def cmp64 (op : Nat) (x y : Term) : Option Cond :=
  match op with
  | 0x51 | 0x52 => some (.atom ⟨8, x, y, .eq⟩ (op == 0x52))
  | 0x53 => some (.atom ⟨8, x, y, .lt⟩ false)
  | 0x55 => some (.atom ⟨8, y, x, .lt⟩ false)
  | 0x57 => some (.atom ⟨8, x, y, .le⟩ false)
  | 0x59 => some (.atom ⟨8, y, x, .le⟩ false)
  | 0x54 => some (.atom ⟨8, flip64 x, flip64 y, .lt⟩ false)
  | 0x56 => some (.atom ⟨8, flip64 y, flip64 x, .lt⟩ false)
  | 0x58 => some (.atom ⟨8, flip64 x, flip64 y, .le⟩ false)
  | 0x5a => some (.atom ⟨8, flip64 y, flip64 x, .le⟩ false)
  | _ => none

private def cmp32 (op : Nat) (x y : Term) : Option Cond :=
  match op with
  | 0x46 | 0x47 => some (.atom ⟨4, x, y, .eq⟩ (op == 0x47))
  | 0x49 => some (.atom ⟨8, flip64 (low32 x), flip64 (low32 y), .lt⟩ false)
  | 0x4b => some (.atom ⟨8, flip64 (low32 y), flip64 (low32 x), .lt⟩ false)
  | 0x4d => some (.atom ⟨8, flip64 (low32 x), flip64 (low32 y), .le⟩ false)
  | 0x4f => some (.atom ⟨8, flip64 (low32 y), flip64 (low32 x), .le⟩ false)
  | _ => none

private inductive Step where
  | go (s : State)
  | emit (ev : Event) (s : State)
  | fork (c : Cond) (yes no : State)
  | table (idx : Term) (arms : List State) (fallback : State)
  | ret (v : Term)
  | halt

private def step (m : Module) (stop : Nat) (s : State) : Option Step := do
  let b := m.bytes
  guard (s.pc < stop)
  let op := byte b s.pc
  guard (op != 0x23 && op != 0x24)
  let (a, q) ← decodeImm b op (s.pc + 1)
  let t := { s with pc := q }
  if op == 0x00 then return .halt
  if op == 0x01 then return .go t
  if op == 0x0f then
    let [.i64 v] := s.stack | none
    return .ret v
  if op == 0x0b then
    if s.labels.isEmpty then
      guard (q == stop)
      let [.i64 v] := s.stack | none
      return .ret v
    guard (s.stack.isEmpty && s.labels.head? == some q)
    return .go { t with labels := s.labels.tail }
  if op == 0x02 then
    guard (a == 0x40 && s.stack.isEmpty)
    let dst ← findBlockEnd b q stop 0 (stop - q)
    return .go { t with labels := dst :: s.labels }
  if op == 0x0c then
    guard s.stack.isEmpty
    return .go (← jumpTo s a)
  if op == 0x0d then
    let [v] := s.stack | none
    let c ← v.asCond
    return .fork c (← jumpTo s a) { t with stack := [] }
  if op == 0x0e then
    let [.i32 idx] := s.stack | none
    let (arms, last, _) ← jumpTable b (s.pc + 1)
    return .table idx (← arms.mapM (jumpTo s)) (← jumpTo s last)
  if op == 0x10 then
    let sig ← fnSig m a
    guard (sig.args.length ≤ s.stack.length)
    let args := (s.stack.take sig.args.length).reverse
    guard (args.map Val.ty == sig.args)
    let ts ← args.mapM Val.term
    let rest := s.stack.drop sig.args.length
    let stack := match sig.ret with
      | none => rest
      | some 0x7e => .i64 (.result s.site) :: rest
      | some _ =>
        (if s.createFn == some a then Val.arena (.result s.site) else .i32 (.result s.site)) :: rest
    return .emit (.call (a : Int) ts []) { t with stack, site := s.site + 1 }
  if op == 0x20 then
    return .go { t with stack := (← s.locals[a]?) :: s.stack }
  if op == 0x41 then
    return .go { t with stack := .i32 (.lit a) :: s.stack }
  if op == 0x42 then
    return .go { t with stack := .i64 (.lit a) :: s.stack }
  let y :: ys := s.stack | none
  if op == 0x1a then return .go { t with stack := ys }
  if op == 0x21 || op == 0x22 then
    guard (y.ty == (← s.locals[a]?).ty)
    return .go { t with locals := s.locals.set a y, stack := if op == 0x21 then ys else s.stack }
  if op == 0x45 then
    let c ← y.asCond
    return .go { t with stack := .cond c.neg :: ys }
  if op == 0x50 then
    let .i64 x := y | none
    return .go { t with stack := .cond (.atom ⟨8, x, .lit 0, .eq⟩ false) :: ys }
  if op == 0xa7 then
    let .i64 x := y | none
    return .go { t with stack := .i32 (low32 x) :: ys }
  if op == 0xad then
    match y with
    | .i32 x => return .go { t with stack := .i64 (low32 x) :: ys }
    | .cond c =>
      return .fork c
        { t with stack := .i64 (.lit 1) :: ys }
        { t with stack := .i64 (.lit 0) :: ys }
    | _ => none
  if op == 0x1b then
    let c ← y.asCond
    let vNo :: vYes :: rest := ys | none
    guard (vNo.ty == vYes.ty)
    return .fork c { t with stack := vYes :: rest } { t with stack := vNo :: rest }
  if [0x28, 0x29, 0x2d, 0x2f, 0x31, 0x33, 0x35].contains op then
    let .i32 base := y | none
    let width :=
      if op == 0x2d || op == 0x31 then 1
      else if op == 0x2f || op == 0x33 then 2
      else if op == 0x28 || op == 0x35 then 4
      else 8
    let outVal :=
      if op == 0x28 || op == 0x2d || op == 0x2f then Val.i32 (.read s.site)
      else .i64 (.read s.site)
    return .emit (.load (wasmEA base a) width) { t with site := s.site + 1, stack := outVal :: ys }
  if op == 0x3a then
    let .i32 v := y | none
    let .i32 base :: rest := ys | none
    return .emit (.store (wasmEA base a) 1 v) { t with site := s.site + 1, stack := rest }
  if op == 0x3c then
    let .i64 v := y | none
    let .i32 base :: rest := ys | none
    return .emit (.store (wasmEA base a) 1 v) { t with site := s.site + 1, stack := rest }
  let x :: rest := ys | none
  if op == 0x71 || op == 0x72 then
    match x, y with
    | .cond cx, .cond cy =>
      let comb := if op == 0x71 then Cond.band cx cy else .bor cx cy
      return .go { t with stack := .cond comb :: rest }
    | .i32 tx, .i32 ty =>
      let comb := if op == 0x71 then Term.band tx ty else .bor tx ty
      return .go { t with stack := .i32 (low32 comb) :: rest }
    | _, _ => none
  if [0x46, 0x47, 0x49, 0x4b, 0x4d, 0x4f, 0x6a, 0x6b, 0x73, 0x74, 0x76].contains op then
    let .i32 ty := y | none
    let .i32 tx := x | none
    if let some c := cmp32 op tx ty then
      return .go { t with stack := .cond c :: rest }
    let z ← match op with
      | 0x6a => some (low32 (.add tx ty))
      | 0x6b => some (low32 (.sub tx ty))
      | 0x73 => some (low32 (.bxor tx ty))
      | 0x74 => do
        let .lit k := ty | none
        pure (low32 (.shl tx (k % 32)))
      | 0x76 => do
        let .lit k := ty | none
        pure (.shr (low32 tx) (k % 32))
      | _ => none
    return .go { t with stack := .i32 z :: rest }
  let .i64 ty := y | none
  let .i64 tx := x | none
  if let some c := cmp64 op tx ty then
    return .go { t with stack := .cond c :: rest }
  let z ← match op with
    | 0x7c => some (Term.add tx ty)
    | 0x7d => some (.sub tx ty)
    | 0x7e => some (.mul tx ty)
    | 0x83 => some (.band tx ty)
    | 0x84 => some (.bor tx ty)
    | 0x85 => some (.bxor tx ty)
    | 0x86 => do
      let .lit k := ty | none
      pure (.shl tx (k % 64))
    | 0x88 => do
      let .lit k := ty | none
      pure (.shr tx (k % 64))
    | _ => none
  return .go { t with stack := .i64 z :: rest }

private def branchCond : Cond → Tree → Tree → Tree
  | .atom c inv, yes, no => if inv then .branch c no yes else .branch c yes no
  | .band a b, yes, no => branchCond a (branchCond b yes no) no
  | .bor a b, yes, no => branchCond a yes (branchCond b yes no)

private def follow (m : Module) (stop : Nat) : Nat → State → Tree
  | 0, s => .stuck s.pc
  | fuel + 1, s =>
    match step m stop s with
    | none => .stuck s.pc
    | some (.ret v) => .ret v
    | some .halt => .halt
    | some (.go t) => follow m stop fuel t
    | some (.emit ev t) => .step ev (follow m stop fuel t)
    | some (.fork c yes no) =>
      branchCond c (follow m stop fuel yes) (follow m stop fuel no)
    | some (.table idx arms fallback) =>
      arms.zipIdx.foldr
        (fun (arm, i) other => .branch ⟨4, idx, .lit i, .eq⟩ (follow m stop fuel arm) other)
        (follow m stop fuel fallback)

structure OutputEntry where
  tree : Tree
  bytes : Nat
  selfId : Int
  createId : Int
  setId : Int
  releaseId : Int
  deriving Repr

instance : DecidableEq Trace.Role := fun a b =>
  match a, b with
  | .alloc, .alloc | .create, .create | .release, .release | .set, .set => isTrue rfl
  | .alloc, .create | .alloc, .release | .alloc, .set
  | .create, .alloc | .create, .release | .create, .set
  | .release, .alloc | .release, .create | .release, .set
  | .set, .alloc | .set, .create | .set, .release => isFalse (by intro h; cases h)

private def roleId (roles : List (Int × Trace.Role)) (want : Trace.Role) (fallback : Int) : Int :=
  match roles.find? (fun p => decide (p.2 = want)) with
  | some (id, _) => id
  | none => fallback

/-- Decode a private 5-parameter Wasm32 output-writer routine from module bytes `b`. -/
def readEntry (b : Bytes) (name : List Nat)
    (xsSlot dstSlot offSlot roomSlot : Nat) : Option OutputEntry := do
  guard ([xsSlot, dstSlot, offSlot, roomSlot].Nodup &&
    [xsSlot, dstSlot, offSlot, roomSlot].all (· < 4))
  let m ← openModule b
  let size ← memorySize b
  guard (size ≤ 2^32)
  let f ← privateIndex b name
  let roles ← Trace.roles b
  guard (roles.lookup (f : Int)).isNone
  let paramTypes := (List.range 4).map fun sl =>
    if sl == xsSlot || sl == dstSlot then 0x7f else 0x7e
  let fullParams := 0x7f :: paramTypes
  let body ← entryBody m f ([0x60, 5] ++ fullParams ++ [1, 0x7e])
  let createId := roleId roles .create (-101)
  let setId := roleId roles .set (-102)
  let releaseId := roleId roles .release (-103)
  let createFn := if createId ≥ 0 then some createId.toNat else none
  let st ← initState b body fullParams createFn
  let tree := follow m body.hi (body.hi - body.lo + 1024) st
  return {
    tree := tree
    bytes := size
    selfId := (f : Int)
    createId := createId
    setId := setId
    releaseId := releaseId
  }

def writerCfg (e : OutputEntry) (capacity : Nat)
    (xsSlot dstSlot offSlot roomSlot byteTag tailSlot : Nat) :
    HaleTrace.Output.WriterCfg := {
  bits := 32
  ptrBytes := 4
  capacity := capacity
  selfId := e.selfId
  createId := e.createId
  setId := e.setId
  releaseId := e.releaseId
  sp := 128
  regs := [0, 1, 2, 3, 4]
  xsSlot := xsSlot
  dstSlot := dstSlot
  offSlot := offSlot
  roomSlot := roomSlot
  byteTag := byteTag
  tailSlot := tailSlot
}

mutual
/-- Bridge `HaleWasm.Heap.Image` (emitted for `LinkedMapN_F.Output.image`)
    into target-neutral `HaleTrace.Output.Image` via structural recursion. -/
def toOutputImage : HaleWasm.Heap.Image → HaleTrace.Output.Image
  | .word v => .word v
  | .ref x => .ref (toOutputImage x)
  | .node tag fields => .node tag (toOutputImageList fields)

def toOutputImageList : List HaleWasm.Heap.Image → List HaleTrace.Output.Image
  | [] => []
  | x :: xs => toOutputImage x :: toOutputImageList xs
end

private theorem entry_bytes_le {b : Bytes} {name : List Nat}
    {xsSlot dstSlot offSlot roomSlot : Nat} {entry : OutputEntry}
    (hentry : readEntry b name xsSlot dstSlot offSlot roomSlot = some entry) :
    entry.bytes ≤ 2^32 := by
  have bind_some : ∀ {α β : Type} {oa : Option α} {f : α → Option β} {y : β},
      oa.bind f = some y → ∃ x, oa = some x ∧ f x = some y := by
    intro α β oa f y hb
    cases oa with | none => cases hb | some x => exact ⟨x, rfl, hb⟩
  have guard_true : ∀ {p : Prop} [Decidable p] {u : Unit},
      (@guard Option _ p _ = some u) → p := by
    intro p inst u hg
    by_cases hp : p
    · exact hp
    · simp [guard, hp, failure] at hg
  unfold readEntry at hentry
  simp only [Option.bind_eq_bind, Option.pure_def] at hentry
  obtain ⟨_, _, h1⟩ := bind_some hentry
  obtain ⟨_, _, h2⟩ := bind_some h1
  obtain ⟨sz, _, h3⟩ := bind_some h2
  obtain ⟨_, hsz0, h4⟩ := bind_some h3
  obtain ⟨_, _, h5⟩ := bind_some h4
  obtain ⟨_, _, h6⟩ := bind_some h5
  obtain ⟨_, _, h7⟩ := bind_some h6
  obtain ⟨_, _, h8⟩ := bind_some h7
  obtain ⟨_, _, h9⟩ := bind_some h8
  injection h9 with heq
  rw [← heq]
  exact guard_true hsz0

/-- Construct a verified 32-bit Wasm `LinkedWriter` directly from `artifactBytes`. -/
def wasmLinkedWriter (b : Bytes) (name : List Nat) (capacity : Nat)
    (xsSlot dstSlot offSlot roomSlot byteTag tailSlot : Nat)
    (entry : OutputEntry) (pt pb : HaleTrace.Output.WriterPlan)
    {A : Type} (v : HaleIR.Structural.Output.View A)
    (wasmImg : A → HaleWasm.Heap.Image)
    (hentry : readEntry b name xsSlot dstSlot offSlot roomSlot = some entry)
    (hstream : HaleTrace.Output.StreamImage v (fun x => toOutputImage (wasmImg x)) byteTag tailSlot)
    (hread : HaleTrace.Output.readWriterTree
      (writerCfg entry capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot)
      entry.tree = some (pt, pb))
    (hplans : HaleTrace.Output.ValidPlans capacity pt pb) :
    HaleTrace.Output.LinkedWriter 32 4 capacity v (fun x => toOutputImage (wasmImg x)) :=
  HaleTrace.Output.linkedWriterOfTree
    (writerCfg entry capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot)
    entry.bytes entry.tree pt pb v (fun x => toOutputImage (wasmImg x))
    hstream (entry_bytes_le hentry) hread hplans

theorem wasmLinkedWriter_spec
    {b : Bytes} {name : List Nat} {capacity : Nat}
    {xsSlot dstSlot offSlot roomSlot byteTag tailSlot : Nat}
    {entry : OutputEntry} {pt pb : HaleTrace.Output.WriterPlan}
    {A : Type} {v : HaleIR.Structural.Output.View A}
    {wasmImg : A → HaleWasm.Heap.Image}
    {hentry : readEntry b name xsSlot dstSlot offSlot roomSlot = some entry}
    {hstream : HaleTrace.Output.StreamImage v (fun x => toOutputImage (wasmImg x)) byteTag tailSlot}
    {hread : HaleTrace.Output.readWriterTree
      (writerCfg entry capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot)
      entry.tree = some (pt, pb)}
    {hplans : HaleTrace.Output.ValidPlans capacity pt pb}
    {w : HaleTrace.Output.LinkedWriter 32 4 capacity v (fun x => toOutputImage (wasmImg x))}
    (hw : w = wasmLinkedWriter b name capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot
      entry pt pb v wasmImg hentry hstream hread hplans) :
    readEntry b name xsSlot dstSlot offSlot roomSlot = some entry ∧
    w.Ctx = HaleTrace.Env ∧
    w.limit = entry.bytes ∧
    w.byteTag = byteTag ∧
    w.tailSlot = tailSlot ∧
    HEq w.Ready
      (HaleTrace.Output.WriterReady
        (writerCfg entry capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot)) ∧
    HEq w.Exec
      (fun (ctx : HaleTrace.Env) R Wset m post =>
        HaleTrace.Output.ExecRec R Wset entry.selfId
          (writerCfg entry capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot).quiet
          128 [0, 1, 2, 3, 4] entry.tree entry.tree ctx 0 (fun _ => 8) m post) := by
  subst hw
  exact ⟨hentry, rfl, rfl, rfl, rfl, HEq.rfl, HEq.rfl⟩

/-- Decode a private Wasm32 output writer and extract its terminal/byte `WriterPlan`s in one pass. -/
def readPlans (b : Bytes) (name : List Nat) (capacity : Nat)
    (xsSlot dstSlot offSlot roomSlot byteTag tailSlot : Nat) :
    Option (HaleTrace.Output.WriterPlan × HaleTrace.Output.WriterPlan) := do
  let e ← readEntry b name xsSlot dstSlot offSlot roomSlot
  HaleTrace.Output.readWriterTree
    (writerCfg e capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot)
    e.tree

theorem readEntry_isSome_of_readPlans {b : Bytes} {name : List Nat} {capacity : Nat}
    {xsSlot dstSlot offSlot roomSlot byteTag tailSlot : Nat}
    {plans : HaleTrace.Output.WriterPlan × HaleTrace.Output.WriterPlan}
    (h : readPlans b name capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot = some plans) :
    (readEntry b name xsSlot dstSlot offSlot roomSlot).isSome = true := by
  unfold readPlans at h
  cases hr : readEntry b name xsSlot dstSlot offSlot roomSlot <;>
    simp [hr, Option.bind_eq_bind] at h ⊢

theorem readWriterTree_of_readPlans {b : Bytes} {name : List Nat} {capacity : Nat}
    {xsSlot dstSlot offSlot roomSlot byteTag tailSlot : Nat}
    (his : (readPlans b name capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot).isSome = true) :
    let entry := (readEntry b name xsSlot dstSlot offSlot roomSlot).get
      (readEntry_isSome_of_readPlans (Option.some_get his).symm)
    let pair := (readPlans b name capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot).get his
    HaleTrace.Output.readWriterTree
      (writerCfg entry capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot)
      entry.tree = some (pair.1, pair.2) := by
  intro entry pair
  have h : readPlans b name capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot =
      some (pair.1, pair.2) := (Option.some_get his).symm
  have he : readEntry b name xsSlot dstSlot offSlot roomSlot = some entry :=
    (Option.some_get _).symm
  unfold readPlans at h
  rw [Option.bind_eq_bind, he] at h
  exact h

theorem validPlans_of_readPlans {b : Bytes} {name : List Nat} {capacity : Nat}
    {xsSlot dstSlot offSlot roomSlot byteTag tailSlot : Nat}
    (hplans : ∃ pt pb,
      readPlans b name capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot = some (pt, pb) ∧
      HaleTrace.Output.ValidPlans capacity pt pb)
    (his : (readPlans b name capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot).isSome = true) :
    let pair := (readPlans b name capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot).get his
    HaleTrace.Output.ValidPlans capacity pair.1 pair.2 := by
  intro pair
  obtain ⟨pt, pb, hdec, hval⟩ := hplans
  have hp : (pt, pb) = pair :=
    Option.some.inj (hdec.symm.trans (Option.some_get his).symm)
  have hp1 : pt = pair.1 := congrArg Prod.fst hp
  have hp2 : pb = pair.2 := congrArg Prod.snd hp
  rwa [← hp1, ← hp2]

def wasmLinkedWriterOfPlans (b : Bytes) (name : List Nat) (capacity : Nat)
    (xsSlot dstSlot offSlot roomSlot byteTag tailSlot : Nat)
    {pt pb : HaleTrace.Output.WriterPlan}
    {A : Type} (v : HaleIR.Structural.Output.View A)
    (wasmImg : A → HaleWasm.Heap.Image)
    (hstream : HaleTrace.Output.StreamImage v (fun x => toOutputImage (wasmImg x)) byteTag tailSlot)
    (hdec : readPlans b name capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot = some (pt, pb))
    (hplans : HaleTrace.Output.ValidPlans capacity pt pb) :
    HaleTrace.Output.LinkedWriter 32 4 capacity v (fun x => toOutputImage (wasmImg x)) :=
  let his : (readEntry b name xsSlot dstSlot offSlot roomSlot).isSome = true :=
    readEntry_isSome_of_readPlans hdec
  let entry := (readEntry b name xsSlot dstSlot offSlot roomSlot).get his
  have hentry : readEntry b name xsSlot dstSlot offSlot roomSlot = some entry :=
    (Option.some_get his).symm
  have hread : HaleTrace.Output.readWriterTree
      (writerCfg entry capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot)
      entry.tree = some (pt, pb) := by
    unfold readPlans at hdec
    simpa [Option.bind_eq_bind, hentry] using hdec
  wasmLinkedWriter b name capacity xsSlot dstSlot offSlot roomSlot byteTag tailSlot
    entry pt pb v wasmImg hentry hstream hread hplans

end HaleWasm.Output
