/- Both native ABIs use the same observation relation and runtime contract
   as Wasm. Distinguish machine words, runtime handles, preserved registers,
   stack locations, thread-local data and relocated image addresses. -/
namespace HaleCommand

/-! ### Memory from the arenas

A command over constructor values allocates. An address in a block is
a token: the block's number and an offset. A token has no numeric
value. Code can move it inside its block, store and load it whole and
compare it with zero, and nothing else, so a run cannot depend on
where the runtime put a block. The contents of a fresh block are
unknown until they are written. -/

/-- A subregion, numbered in the order they were opened. -/
def region (i : Nat) := 7*queue + i
def block (i : Nat) := 8*queue + 2^32*i

structure Block where
  arena : Nat
  size : Nat
  cells : Store

/-- Blocks by number: 0 here, odd numbers in `odd`, the rest in `even`. -/
inductive Blocks where
  | leaf
  | node (here : Option Block) (odd even : Blocks)

def Blocks.get : Blocks → Nat → Option Block
  | .leaf, _ => none
  | .node here odd even, k =>
    if k == 0 then here else if k%2 == 1 then odd.get (k/2) else even.get (k/2-1)

/-- `k n`, with `n` reduced to a numeral first. A proof by evaluation
    would otherwise carry the expression that computes it along. -/
def settle {A : Type} (n : Nat) (k : Nat → A) : A :=
  match n with
  | 0 => k 0
  | m+1 => k (m+1)

/-- Replace block `i` and continue with the new tree. -/
def Blocks.set {A : Type} (v : Block) : Nat → Blocks → Nat → (Blocks → A) → A
  | 0, t, _, k => k t
  | fuel+1, .leaf, i, k =>
    if i == 0 then k (.node (some v) .leaf .leaf)
    else if i%2 == 1 then Blocks.leaf.set v fuel (i/2) fun t => k (.node none t .leaf)
    else Blocks.leaf.set v fuel (i/2-1) fun t => k (.node none .leaf t)
  | fuel+1, .node here odd even, i, k =>
    if i == 0 then k (.node (some v) odd even)
    else if i%2 == 1 then odd.set v fuel (i/2) fun t => k (.node here t even)
    else even.set v fuel (i/2-1) fun t => k (.node here odd t)

structure Heap where
  next : Nat := 0
  blocks : Blocks := .leaf
  opened : Nat := 0
  -- Open subregions, newest first. The root arena is not among them.
  scopes : List Nat := []
  passes : Nat := 0

def Heap.live (h : Heap) (arena : Nat) : Bool := arena == handle 0 || h.scopes.contains arena

/-- The live block and offset of `n` bytes at `p`. A freed block and an
    access past the end of a block have none. -/
def Heap.at (h : Heap) (p n : Nat) : Option (Nat × Nat × Block) := do
  guard (p ≥ block 0)
  let i := (p - block 0) / 2^32
  let o := (p - block 0) % 2^32
  let b ← h.blocks.get i
  guard (h.live b.arena && o+n ≤ b.size)
  return (i,o,b)

def Heap.load (h : Heap) (p n : Nat) : Option Nat := do
  let (_,o,b) ← h.at p n
  HaleCommand.load o n b.cells

def Heap.store (h : Heap) (p n v : Nat) : Option Heap := do
  let (i,o,b) ← h.at p n
  guard (v < 2^(8*n) || n == 8)
  settle o fun o => settle v fun v =>
    let ⟨arena,size,cells⟩ := b
    h.blocks.set ⟨arena,size,⟨o,n,some v⟩ :: cells⟩ 32 i fun blocks =>
      let ⟨next,_,opened,scopes,passes⟩ := h
      some ⟨next,blocks,opened,scopes,passes⟩

/-- A successful allocation: a block no live block shares. -/
def Heap.alloc (h : Heap) (arena size align : Nat) : Option (Nat × Heap) := do
  guard (h.live arena && 0 < size && size < 2^31 && [1,2,4,8,16].contains align && h.next < 2^32)
  let ⟨next,blocks,opened,scopes,passes⟩ := h
  settle arena fun arena => settle size fun size => settle (next+1) fun after =>
    blocks.set ⟨arena,size,[]⟩ 32 next fun blocks =>
      some (block next,⟨after,blocks,opened,scopes,passes⟩)

structure Image where
  start : Nat
  size : Nat
  code : Nat
  services : List (Nat × Service)
  guards : List (Nat × Nat)
  globals : List Nat
  formats : List Nat
  headers : List Nat
  waitSlot : Nat
  domainSlot : Nat
  layout : Layout

def Image.fetch (im : Image) (pc n : Nat) : Option Nat := do
  guard (im.start ≤ pc && pc+n ≤ im.start+im.size)
  return (im.code >>> (8*(pc-im.start))) % (2^(8*n))

def saved (r : Nat) := 2*queue + r
def stack := 3*queue
def thread := 4*queue
def relocated (a : Nat) := 5*queue + a
def resolver (a : Nat) := 6*queue + a

def signed (v bits : Nat) : Int :=
  if v < 2^(bits-1) then v else (v:Int) - 2^bits

def offset (p : Nat) (d : Int) : Nat := ((p:Int)+d).toNat

/-- A plain word wraps at 64 bits. A symbolic base names a region:
    reduce the offset to a signed 64-bit displacement, as the machine
    does, and refuse a result outside the region of its base. A large
    unsigned index can then never carry a stack address into another
    region's range. -/
def plus (p : Nat) (d : Int) : Option Nat := do
  if p < queue then return (((p:Int)+d) % (queue:Int)).toNat
  let d := signed (d % (queue:Int)).toNat 64
  guard ((p:Int)+d ≥ 0)
  let r := offset p d
  guard ((stack-65536 ≤ p && p ≤ stack && stack-65536 ≤ r && r ≤ stack) ||
         (thread-2^32 ≤ p && p ≤ thread && thread-2^32 ≤ r && r ≤ thread) ||
         (relocated 0 ≤ p && p < resolver 0 && relocated 0 ≤ r && r < resolver 0) ||
         (block 0 ≤ p && block 0 ≤ r && (p - block 0)/2^32 == (r - block 0)/2^32 &&
           -- Room for the largest displacement an instruction adds.
           (r - block 0)%2^32 < 2^31))
  return r

structure CPU where
  pc : Nat
  world : World := {}
  heap : Heap := {}
  regs : List (Nat × Nat)
  order : Option Ordering := none
  vector : Option (Nat × Nat) := none
  zeros : List (Nat × Nat) := []
  equalityOnly : Bool := false
  -- Loader-populated initial-exec GOT words, indexed by image address.
  tlsOffsets : List (Nat × Nat) := []
  -- Assertions that must have passed when the command prints.
  checks : Nat := 0
  -- Immutable data main may read: address, size and bytes.
  data : List (Nat × Nat × Nat) := []
  -- The linked routines and heap services main may call. A command
  -- over words has none.
  enter : Option (Nat → List (Option Nat) → Heap → Option (Option Nat × Heap)) := none

def CPU.get (s : CPU) (r : Nat) := s.regs.lookup r
def CPU.put (s : CPU) (r v : Nat) : CPU := {s with regs := (r,v) :: s.regs}

def CPU.read (s : CPU) (im : Image) (p n : Nat) : Option Nat := do
  if p ≥ block 0 then
    guard (s.world.phase == .ready)
    return ← s.heap.load p n
  if p ≥ relocated 0 then
    let a := p-relocated 0
    if n == 8 then
      if let some word := s.tlsOffsets.lookup a then return word
    if im.guards.contains (a,n) then return 0
    if n == 8 && a ≥ 2^32 && (a == im.waitSlot || a == im.domainSlot) then return resolver a
  -- Only the ARM TLV resolver assigns the domain to thread-16. ELF
  -- slots are 32-bit displacements. Sys checks the domain on FS loads,
  -- and an ordinary load at -16 may read a stored Linux wait frame.
  if im.domainSlot ≥ 2^32 && p == thread-16 && n == 8 then return 0
  if p ≥ relocated 0 then
    let a := p-relocated 0
    if let some (b,_,v) := s.data.find? fun d => d.1 ≤ a && a+n ≤ d.1+d.2.1 then
      return (v >>> (8*(a-b))) % 2^(8*n)
  load p n s.world.memory

def CPU.store (s : CPU) (im : Image) (sp p n v : Nat) : Option CPU := do
  if p ≥ block 0 then
    guard (s.world.phase == .ready)
    return {s with heap := ← s.heap.store p n v}
  guard ((stack-65536 ≤ sp && sp ≤ p && p+n ≤ stack) ||
    (n == 8 && p == (if im.waitSlot < 2^32 then offset thread (signed im.waitSlot 32) else thread-8) && v == queue-1) ||
    (n == 8 && p ≥ relocated 0 && im.globals.contains (p-relocated 0) &&
      (v == queue || v == handle 0 || sp ≤ v && v < stack)))
  return {s with world := s.world.write p n v}

def CPU.clobber (s : CPU) (keep : List Nat) (value : Option Nat) : CPU :=
  let regs := keep.filterMap fun r => (s.get r).map (r,·)
  let s := {s with regs, order := none, vector := none, zeros := []}
  match value with
  | some v => s.put 0 v
  | none => s

def CPU.call (s : CPU) (im : Image) (addr sp arg : Nat) (mac : Bool)
    (keep : List Nat) : Option CPU := do
  guard (sp % 16 == 0 && stack-65536 ≤ sp && sp ≤ stack)
  -- Arguments are read at or above SP. Nothing below it survives.
  let s := {s with world := s.world.forget (stack-65536) sp}
  -- Between the start of the runtime and the print, a command over
  -- constructor values calls its own routines and uses the arenas.
  if let some enter := s.enter then
    if s.world.phase == .installed || s.world.phase == .ready then
      let args := (if mac then [0,1,2,3,4,5,6] else [7,6,2,1,8,9]).map s.get
      if let some (v,heap) := enter addr args s.heap then
        let world := {s.world with phase := .ready}
        return {s.clobber keep v with world, heap}
  let role ← im.services.lookup addr
  if role == .getenv then
    return s.clobber keep (some (saved 64))
  if role == .configure then
    guard (s.get arg == some (saved 64))
    return s.clobber keep none
  if role == .print then
    guard (s.heap.scopes.isEmpty && s.heap.passes == s.checks)
    let fmt ← s.get arg
    guard (fmt ≥ relocated 0 && im.formats.contains (fmt-relocated 0))
    let value ← if mac then s.read im sp 8 else do
      let al ← s.get 0
      guard (al < queue && al%256 == 0)
      s.get 6
    let w ← s.world.observe 8 value im.layout
    return {s.clobber keep none with world := w}
  let args ← match role with
    | .clone => do pure [← s.get arg,← s.get (if mac then 1 else 6)]
    | .transform _ => do
      let p ← s.get arg
      if s.world.firstTextArg role then
        guard (p ≥ relocated 0 && im.formats.contains (p-relocated 0))
        pure [HaleText.input]
      else pure [p]
    | .quiet | .test | .makeQueue | .env => pure []
    | _ => do pure [← s.get arg]
  let (w,v) ← service s.world 8 role args
  return {s.clobber keep v with world := w}

def CPU.finish (s : CPU) (sp expected : Nat) (kept : List Nat) : Option Result := do
  guard (sp == expected && kept.all fun r => s.get r == some (saved r))
  let v ← s.get 0
  guard (v < queue)
  s.world.finish (v % 2^32)

end HaleCommand
