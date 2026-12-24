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
  | .node here odd even, k => match k with
    | 0 => here
    | j+1 => match Nat.beq (Nat.mod j 2) 0 with
      | true => odd.get (Nat.div j 2)
      | false => even.get (Nat.div j 2)

/-- `k n`, with `n` reduced to a numeral first. A proof by evaluation
    would otherwise carry the expression that computes it along. -/
def settle {A : Type} (n : Nat) (k : Nat → A) : A :=
  match n with
  | 0 => k 0
  | m+1 => k (m+1)

/-- Replace block `i` and continue with the new tree. -/
def Blocks.set {A : Type} (v : Block) : Nat → Blocks → Nat → (Blocks → A) → A
  | 0, t, _, k => k t
  | fuel+1, t, i, k => match t with
    | .leaf => match i with
      | 0 => k (.node (some v) .leaf .leaf)
      | j+1 => match Nat.beq (Nat.mod j 2) 0 with
        | true => Blocks.leaf.set v fuel (Nat.div j 2) fun t => k (.node none t .leaf)
        | false => Blocks.leaf.set v fuel (Nat.div j 2) fun t => k (.node none .leaf t)
    | .node here odd even => match i with
      | 0 => k (.node (some v) odd even)
      | j+1 => match Nat.beq (Nat.mod j 2) 0 with
        | true => odd.set v fuel (Nat.div j 2) fun t => k (.node here t even)
        | false => even.set v fuel (Nat.div j 2) fun t => k (.node here odd t)

/-- Go on with a value that is there, as a numeral. -/
def known {A : Type} (v : Option Nat) (k : Nat → Option A) : Option A :=
  match v with
  | some x => settle x k
  | none => none

def has : List Nat → Nat → Bool
  | [], _ => false
  | a :: rest, n => match Nat.beq a n with
    | true => true
    | false => has rest n

structure Heap where
  next : Nat := 0
  blocks : Blocks := .leaf
  -- The newest blocks by number, before they move to `blocks`. A
  -- constructor is filled right after its block is allocated.
  young : List (Nat × Block) := []
  opened : Nat := 0
  -- Open subregions, newest first. The root arena is not among them.
  scopes : List Nat := []
  passes : Nat := 0

/- The kernel runs what follows for every event of a linked routine. The
   tests are of numerals by `Nat.beq` and `Nat.ble`, which it computes
   directly, and each step continues with reduced values. -/

def Heap.live (h : Heap) (arena : Nat) : Bool :=
  match Nat.beq arena (handle 0) with
  | true => true
  | false => has h.scopes arena

def recent : List (Nat × Block) → Nat → Option Block
  | [], _ => none
  | e :: rest, i => match Nat.beq e.1 i with
    | true => some e.2
    | false => recent rest i

def Heap.find (h : Heap) (i : Nat) : Option Block :=
  match recent h.young i with
  | some b => some b
  | none => h.blocks.get i

/-- Replace block `i` among the newest, if it is one of them. -/
def renew {A : Type} (v : Block) (i : Nat) : List (Nat × Block) → (List (Nat × Block) → A) → A → A
  | [], _, old => old
  | e :: rest, k, old => match Nat.beq e.1 i with
    | true => k ((i,v) :: rest)
    | false => renew v i rest (fun rest => k (e :: rest)) old

/-- Add a block to the newest. The oldest of four moves to the tree. -/
def admit {A : Type} (i : Nat) (v : Block) (blocks : Blocks) : List (Nat × Block) →
    (Blocks → List (Nat × Block) → A) → A
  | [a,b,c,d], k => blocks.set d.2 32 d.1 fun blocks => k blocks [(i,v),a,b,c]
  | list, k => k blocks ((i,v) :: list)

/-- The number, offset and contents of the live block that holds `n`
    bytes at `p`. A freed block and an access past the end of a block
    have none. -/
def Heap.within {A : Type} (h : Heap) (p n : Nat) (k : Nat → Nat → Block → Option A) : Option A :=
  match Nat.ble (block 0) p with
  | false => none
  | true => settle (Nat.div (Nat.sub p (block 0)) 4294967296) fun i =>
    settle (Nat.mod (Nat.sub p (block 0)) 4294967296) fun o => match h.find i with
      | none => none
      | some b => match h.live b.arena, Nat.ble (Nat.add o n) b.size with
        | true, true => k i o b
        | _, _ => none

def Heap.load (h : Heap) (p n : Nat) : Option Nat :=
  h.within p n fun _ o b => HaleCommand.load o n b.cells

def Heap.write {A : Type} (h : Heap) (p n v : Nat) (k : Heap → Option A) : Option A :=
  h.within p n fun i o b => settle v fun v =>
    match Nat.beq n 8 || Nat.blt v (Nat.pow 2 (Nat.mul 8 n)) with
    | true =>
      let new : Block := ⟨b.arena,b.size,⟨o,n,some v⟩ :: b.cells⟩
      renew new i h.young (fun young => k ⟨h.next,h.blocks,young,h.opened,h.scopes,h.passes⟩)
        (h.blocks.set new 32 i fun blocks => k ⟨h.next,blocks,h.young,h.opened,h.scopes,h.passes⟩)
    | false => none

def Heap.store (h : Heap) (p n v : Nat) : Option Heap := h.write p n v some

/-- A successful allocation: a block no live block shares. -/
def Heap.take {A : Type} (h : Heap) (arena size align : Nat) (k : Nat → Heap → Option A) : Option A :=
  settle arena fun arena => settle size fun size => settle align fun align =>
    match h.live arena, Nat.ble 1 size && Nat.blt size 2147483648, has [1,2,4,8,16] align,
        Nat.blt h.next 4294967296 with
    | true, true, true, true => settle (Nat.succ h.next) fun after =>
      admit h.next ⟨arena,size,[]⟩ h.blocks h.young fun blocks young => settle (block h.next) fun p =>
        k p ⟨after,blocks,young,h.opened,h.scopes,h.passes⟩
    | _, _, _, _ => none

def Heap.alloc (h : Heap) (arena size align : Nat) : Option (Nat × Heap) :=
  h.take arena size align fun p h => some (p,h)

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
  -- Registers with no known word and a known low byte. A register with a
  -- word in `regs` does not use its entry here.
  low : List (Nat × Nat) := []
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
  let low := s.low.filter fun (r,_) => keep.contains r && (s.get r).isNone
  let s := {s with regs, low, order := none, vector := none, zeros := []}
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
      let args := (if mac then [0,1,2,3,4,5,6,7] else [7,6,2,1,8,9]).map s.get ++
        (List.range 8).map fun k => s.read im (sp+8*k) 8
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
