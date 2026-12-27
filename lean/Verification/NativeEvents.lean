/- Readers for System V x86-64 and AArch64. Each follows the linked
   bytes one instruction at a time from the entry and builds the tree
   of what the code does. Registers hold terms over the entry
   registers, the values loaded and the results of calls. The frame is
   private until its address is passed to a call. An instruction
   outside the set ends the path in a `stuck` leaf, which no check
   accepts. These definitions are the reading of the instructions that
   every proof over a tree trusts: there is no theorem here relating
   them to a processor. -/
namespace HaleTrace

/-- The target of the call a native reader writes for a high multiply:
    ARM64 SMULH, the high word of the signed 128-bit product of its two
    arguments. No routine has a negative address, so no real call is
    taken for it. A reader that does not follow it stops there. -/
def mulHigh : Int := -132

/-- Whether a term mentions a callee-saved preservation marker (`.arg n` with `500000 ≤ n`). -/
def Term.hasMarker : Term → Bool
  | .arg r => decide (500000 ≤ r)
  | .plus b _ => b.hasMarker
  | .add a b => a.hasMarker || b.hasMarker
  | .sub a b => a.hasMarker || b.hasMarker
  | .mul a b => a.hasMarker || b.hasMarker
  | .band a b => a.hasMarker || b.hasMarker
  | .bor a b => a.hasMarker || b.hasMarker
  | .bxor a b => a.hasMarker || b.hasMarker
  | .shl a _ => a.hasMarker
  | .shr a _ => a.hasMarker
  | .pick _ _ a b t f => a.hasMarker || b.hasMarker || t.hasMarker || f.hasMarker
  | _ => false

/-- Whether a term mentions a code or read-only image address (`.image _`). -/
def Term.hasImage : Term → Bool
  | .image _ => true
  | .plus b _ => b.hasImage
  | .add a b => a.hasImage || b.hasImage
  | .sub a b => a.hasImage || b.hasImage
  | .mul a b => a.hasImage || b.hasImage
  | .band a b => a.hasImage || b.hasImage
  | .bor a b => a.hasImage || b.hasImage
  | .bxor a b => a.hasImage || b.hasImage
  | .shl a _ => a.hasImage
  | .shr a _ => a.hasImage
  | .pick _ _ a b t f => a.hasImage || b.hasImage || t.hasImage || f.hasImage
  | _ => false

def Event.hasMarker : Event → Bool
  | .load addr _ => addr.hasMarker
  | .store addr _ val => addr.hasMarker || val.hasMarker
  | .call _ args passed =>
    args.any Term.hasMarker || passed.any (fun (_, _, t) => t.hasMarker)

def Test.hasMarker (c : Test) : Bool :=
  c.a.hasMarker || c.b.hasMarker

def Tree.hasMarker : Tree → Bool
  | .step e rest => e.hasMarker || rest.hasMarker
  | .branch c yes no => c.hasMarker || yes.hasMarker || no.hasMarker
  | .ret v => v.hasMarker
  | .halt | .stuck _ => false

structure CallFrame where
  base : Nat
  code : List Nat
  retPc : Nat
  sp : Int
  saved : List (Int × Term)
  frame : List (Int × Nat × Term)
  exposed : Bool
  tag : Nat
  keptRegs : List (Nat × Term)

structure State where
  regs : List (Nat × Term) := []
  sp : Int := 0
  -- Registers this function pushed, by offset from the entry RSP.
  saved : List (Int × Term) := []
  -- Its other stack words. A call that receives a frame address may
  -- rewrite these, never the pushed registers or the return address.
  frame : List (Int × Nat × Term) := []
  -- Whether an address in the frame has been handed to a call or
  -- stored where a call could find it. From then on no call is
  -- taken to leave the frame alone.
  exposed : Bool := false
  flags : Option Test := none
  -- The comparison in `flags` where it is a subtraction's: its carry
  -- is then the unsigned order of the two operands. A test of a result
  -- against zero has no such carry. An unsigned condition is read only
  -- where this is the record in `flags`, so a rule that writes `flags`
  -- alone makes the two differ and need not clear it. A record that is
  -- not a subtraction's has `.lit 0` as its second operand, and a
  -- subtraction of `.lit 0` is never recorded here.
  carry : Option Test := none
  -- Functions of the same image that a direct call is followed into,
  -- by their addresses. The call then makes no event: reading goes on
  -- in the callee and comes back through its return. Empty unless a
  -- reader is started with some, so a call is an event by default.
  near : List Int := []
  -- Read-only data of the image that the code forms addresses of: the
  -- address, the length in bytes, and the bytes as one little-endian
  -- number. They are part of the code under proof, as the instruction
  -- bytes are, so a load the reader resolves in them makes no event.
  -- Empty unless a reader is started with some.
  tables : List (Int × Nat × Nat) := []
  -- The tests taken on the way here, each with how it came out.
  facts : List (Test × Bool) := []
  -- Whether SETcc is read on a register that holds another word than
  -- zero, as that word with its low byte replaced. A reader that asks
  -- for it looks at the low byte of what it is given. Off unless a
  -- reader is started with it.
  bytewise : Bool := false
  site : Nat := 0
  -- How many bytes each load read, by its event number.
  widths : List (Nat × Nat) := []
  -- The 128-bit registers written since the last call, as their low
  -- and high words. A call keeps none of them, and one that is not here
  -- is not read.
  lanes : List (Nat × Term × Term) := []
  -- The upper halves of the 256-bit registers whose low halves are in
  -- `lanes`, where they are known.
  tops : List (Nat × Term × Term) := []
  -- Verified immutable 64-bit constant words from non-writable image sections.
  rodata : List (Int × Nat) := []
  -- Verified private intra-image helper routines `(base, code)`.
  helpers : List (Int × List Nat) := []
  -- Active intra-image helper call stack (bounded depth).
  callStack : List CallFrame := []
  -- Monotonic helper-invocation counter (distinct from `site`, which counts emitted `Event`s).
  callSeq : Nat := 0

def State.get (s : State) (r : Nat) : Term := (s.regs.lookup r).getD (.arg r)
def State.put (s : State) (r : Nat) (t : Term) : State := {s with regs := (r,t) :: s.regs}

/-- The low half of a word, as a 32-bit instruction leaves it. -/
def Term.low32 : Term → Term
  | .lit n => .lit (n % 2^32)
  | t => .band t (.lit (2^32 - 1))

/-- The low half of a word, sign-extended: bit 31 inverted and its
    weight taken away again. -/
def Term.wide (t : Term) : Term :=
  .plus (.bxor (.band t (.lit (2^32 - 1))) (.lit (2^31))) (-(2^31))

/-- The signed order `rel` of a compare. Of a whole word it is the order
    the test reads. Of a record of one, two or four bytes as ARM64 writes
    it, a 32-bit compare, it is the order of the two operands' low halves
    sign-extended, read as whole words: a 32-bit compare orders exactly
    those, and a zero-extended load of one or two bytes is the same under
    either reading. On x86-64 a record of one or two bytes comes from an
    instruction of that width, whose sign is bit 7 or 15, so its reader
    asks this of four and eight bytes only. A record of any other width,
    as the equality record of a conditional compare, has none. -/
def Test.signedOrder (c : Test) (rel : Rel) : Option Test :=
  if c.bytes == 8 then some {c with rel}
  else if c.bytes == 1 || c.bytes == 2 || c.bytes == 4 then
    let sx : Term → Term := fun
      | .lit n => .lit (if n % 2^32 < 2^31 then n % 2^32 else n % 2^32 + (2^64 - 2^32))
      | t => t.wide
    some ⟨8, sx c.a, sx c.b, rel⟩
  else none

/-- A word with its top bit inverted. The signed order of two such
    words is the unsigned order of the two they came from. -/
def Term.flipped : Term → Term
  | .lit n => .lit (n % 2^64 ^^^ 2^63)
  | t => .bxor t (.lit (2^63))

/-- Arithmetic right shift of a 64-bit word by `k` bits. -/
def Term.ashr (t : Term) (k : Nat) : Term :=
  if k == 0 then t
  else if 64 ≤ k then .pick 8 .lt t (.lit 0) (.lit (2^64 - 1)) (.lit 0)
  else .plus (.shr t.flipped k) (-(2^(63 - k) : Int))

/-- Lane-wise select by the sign bit (bit 63) of `mask` (`BLENDVPD` / `VBLENDVPD`). -/
def Term.blend (mask yes no : Term) : Term :=
  match mask with
  | .pick bytes rel a b (.lit t) (.lit 0) =>
    if 2^63 ≤ t % 2^64 then .pick bytes rel a b yes no
    else .pick 8 .lt mask (.lit 0) yes no
  | .pick bytes rel a b (.lit 0) (.lit f) =>
    if 2^63 ≤ f % 2^64 then .pick bytes rel a b no yes
    else .pick 8 .lt mask (.lit 0) yes no
  | _ => .pick 8 .lt mask (.lit 0) yes no

/-- Bitwise select `(onOne & mask) | (onZero & ~mask)`, collapsing all-ones lane masks. -/
def Term.bitSelect (mask onOne onZero : Term) : Term :=
  match mask with
  | .pick bytes rel a b (.lit t) (.lit 0) =>
    if t % 2^64 == 2^64 - 1 then .pick bytes rel a b onOne onZero
    else .bor (.band onOne mask) (.band onZero (.bxor mask (.lit (2^64 - 1))))
  | .pick bytes rel a b (.lit 0) (.lit f) =>
    if f % 2^64 == 2^64 - 1 then .pick bytes rel a b onZero onOne
    else .bor (.band onOne mask) (.band onZero (.bxor mask (.lit (2^64 - 1))))
  | .lit m =>
    if m % 2^64 == 2^64 - 1 then onOne
    else if m % 2^64 == 0 then onZero
    else .bor (.band onOne mask) (.band onZero (.bxor mask (.lit (2^64 - 1))))
  | _ => .bor (.band onOne mask) (.band onZero (.bxor mask (.lit (2^64 - 1))))

/-- The flags of a subtraction `a - b`, which are a comparison's. -/
def State.subtracted (s : State) (c : Test) : State :=
  {s with flags := some c, carry := if c.b == .lit 0 then none else some c}

/-- The recorded comparison where it is a subtraction's, as a test of
    the unsigned order of its two operands. Halves are compared as the
    words they zero-extend to, and whole words with the top bit of each
    inverted. Either way the relation is the signed one on whole words. -/
def State.unsigned (s : State) (rel : Rel) : Option Test := do
  let c ← s.flags
  guard (s.carry == some c)
  if c.bytes == 4 then return ⟨8, c.a.low32, c.b.low32, rel⟩
  if c.bytes == 8 then return ⟨8, c.a.flipped, c.b.flipped, rel⟩
  none

def signed (n bits : Nat) : Int :=
  if n < 2^(bits-1) then (n : Int) else (n : Int) - (2^bits : Nat)

def le32 (code : List Nat) (p : Nat) : Option Nat := do
  return (← code[p]?) + 256 * (← code[p+1]?) + 65536 * (← code[p+2]?) + 16777216 * (← code[p+3]?)

/-- A branch target has to lie in the function's window. -/
def inside (code : List Nat) (t : Int) : Option Nat :=
  if 0 ≤ t && t < code.length then some t.toNat else none

inductive Operand where
  | reg (r : Nat)
  | mem (address : Term)

/-- ModRM at `p`, with `tail` immediate bytes after the operand. Gives
    the register field, the operand and the position after it. Forms:
    register, [base], [base+disp8], [base+disp32], [RSP+disp],
    [R12+disp], [RIP+disp32] and a base with a scaled index and a
    displacement. A base or an index that points into the frame is
    refused where there is an index, and so is an index with no base. -/
def modrm (base : Nat) (code : List Nat) (p rex tail : Nat) (s : State) :
    Option (Nat × Operand × Nat) := do
  let m ← code[p]?
  let mode := m / 64
  let reg := m / 8 % 8 + 8 * (rex / 4 % 2)
  let rm := m % 8
  if mode == 3 then return (reg, .reg (rm + 8 * (rex % 2)), p+1)
  if rm == 4 && ((← code[p+1]?) / 8 % 8 != 4 || rex / 2 % 2 == 1) then
    let sib ← code[p+1]?
    guard (sib % 8 != 4 && !(mode == 0 && sib % 8 == 5))
    let b := s.get (sib % 8 + 8 * (rex % 2))
    let i := s.get (sib / 8 % 8 + 8 * (rex / 2 % 2))
    guard (!b.hasFrame && !i.hasFrame)
    let a := Term.add b (if sib / 64 == 0 then i else .shl i (sib / 64))
    if mode == 0 then return (reg, .mem a, p+2)
    if mode == 1 then return (reg, .mem (a.offset (signed (← code[p+2]?) 8)), p+3)
    return (reg, .mem (a.offset (signed (← le32 code (p+2)) 32)), p+6)
  if rm == 4 then
    -- A SIB byte with no index names the stack pointer, or R12 with
    -- REX.B.
    guard (code[p+1]? == some 0x24 && rex / 2 % 2 == 0)
    if rex % 2 == 1 then
      let b := s.get 12
      if mode == 0 then return (reg, .mem b, p+2)
      if mode == 1 then return (reg, .mem (b.offset (signed (← code[p+2]?) 8)), p+3)
      return (reg, .mem (b.offset (signed (← le32 code (p+2)) 32)), p+6)
    if mode == 0 then return (reg, .mem (.frame s.sp), p+2)
    if mode == 1 then return (reg, .mem (.frame (s.sp + signed (← code[p+2]?) 8)), p+3)
    return (reg, .mem (.frame (s.sp + signed (← le32 code (p+2)) 32)), p+6)
  if mode == 0 && rm == 5 then
    let d := signed (← le32 code (p+1)) 32
    return (reg, .mem (.image ((base + p + 5 + tail : Nat) + d)), p+5)
  let b := s.get (rm + 8 * (rex % 2))
  if mode == 0 then return (reg, .mem b, p+1)
  if mode == 1 then return (reg, .mem (b.offset (signed (← code[p+1]?) 8)), p+2)
  return (reg, .mem (b.offset (signed (← le32 code (p+1)) 32)), p+5)

inductive Next where
  | go (pc : Nat) (s : State)
  | jump (base : Nat) (code : List Nat) (pc : Nat) (s : State)
  | emit (e : Event) (pc : Nat) (s : State)
  | emit2 (first second : Event) (pc : Nat) (s : State)
  | emits (es : List Event) (pc : Nat) (s : State)
  | fork (c : Test) (equal other : Nat) (s : State)
  | done (t : Tree)

/-- RBX, RBP and R12 to R15 survive a call and must survive this one. -/
def preserved : List Nat := [3,5,12,13,14,15]

/-- The low six bits of a word as a masked word, where the term shows
    the mask: a word masked with a literal, or that with bits above the
    sixth joined to it. -/
def Term.six : Term → Option (Term × Nat)
  | .band a (.lit m) => some (a, m % 64)
  | .bor (.band _ (.lit high)) t => if high % 64 == 0 then t.six else none
  | _ => none

/-- A word shifted by `a` masked with `m`, a mask below 64, so that the
    amount is one of the mask's submasks: the choice among the shifts
    by each of them. The last of the choice is the shift by the whole
    mask, which is the one left when the amount is none of the others. -/
def Term.shiftBy (x a : Term) (m : Nat) (right : Bool) : Term :=
  let shift := fun k : Nat => if k == 0 then x else if right then Term.shr x k else .shl x k
  ((List.range m).filter fun k => k &&& m == k).foldr
    (fun k rest => .pick 8 .eq (.band a (.lit m)) (.lit k) (shift k) rest) (shift m)

/-- The word a term is eight times: the operand of a shift left by
    three bits, or the word doubled three times, which is how an index
    scaled by a word's size is written. -/
def Term.eighth : Term → Option Term
  | .shl i 3 => some i
  | .add (.add (.add i j) k) l =>
    if Term.add (.add (.add i j) k) l == i.doubled 3 then some i else none
  | _ => none

/-- The 8-byte word of the read-only data at an address, where the
    data the reader was given covers it. -/
def State.word (s : State) (a : Int) : Option Nat :=
  s.tables.findSome? fun (base, size, n) =>
    if base ≤ a && a + 8 ≤ base + size then some ((n >>> (8 * (a - base).toNat)) % 2^64) else none

/-- A bound the path gives a word, or the word with a constant added: a
    test taken on the way here that came out as that sum being below a
    literal, or not above one, as unsigned words. It gives the sum, the
    constant and the bound. -/
def State.below (s : State) (c : Term) : Option (Term × Int × Nat) :=
  s.facts.findSome? fun (t, held) =>
    match t.a, t.b with
    | .bxor u (.lit f), .lit b =>
      if held && t.bytes == 8 && f == 2^63 && b ≥ 2^63 then
        let bound := if t.rel == .lt then some (b - 2^63) else
          if t.rel == .le then some (b - 2^63 + 1) else none
        match bound with
        | none => none
        | some m =>
          if u == c then some (u, 0, m)
          else match u with
            | .plus v e => if v == c then some (u, e, m) else none
            | _ => none
      else none
    | _, _ => none

/-- A load of a word from a table in the read-only data, at an index
    the path keeps inside the table: the word at that index, as a
    choice among the table's words. -/
def State.entry (s : State) (a : Term) (bytes : Nat) : Option Term := do
  guard (bytes == 8)
  let (a, d) := match a with
    | .plus a d => (a, d)
    | a => (a, (0 : Int))
  let .add (.image base) scaled := a | none
  let c ← scaled.eighth
  let (i, e, m) ← s.below c
  guard (0 < m && m ≤ 64)
  let first := base + d - 8 * e
  let rows ← (List.range m).mapM fun k : Nat => s.word (first + 8 * (k : Int))
  return ((List.range m).zip rows).foldr
    (fun (k, w) rest => .pick 8 .eq i (.lit k) (.lit w) rest) (.lit 0)

/-- A verified 64-bit word from immutable `rodata` at an image address. -/
def State.rodataWord (s : State) (a : Term) (bytes : Nat) : Option Term := do
  guard (bytes == 8)
  let addr ← match a with
    | .image addr => some addr
    | .plus (.image base) off => some (base + off)
    | _ => none
  return .lit (← s.rodata.lookup addr)

/-- Read `bytes` little-endian bytes (`1 ≤ bytes ≤ 8`) from a single
    non-overlapping frame slot covering `[o, o + bytes)`, zero-extended to
    64 bits. Sub-word reads refuse `.frame` and `.image` pointers. -/
def State.frameSlice (s : State) (o : Int) (bytes : Nat) : Option Term := do
  guard (1 ≤ bytes && bytes ≤ 8)
  let (base, n, v) ← s.frame.find? fun (b, len, _) => b ≤ o && o + bytes ≤ b + len
  let off := (o - base).toNat
  if bytes == n && off == 0 then return v
  guard (!v.hasFrame && !v.hasImage)
  let shifted := if off == 0 then v else .shr v (8 * off)
  if bytes == 4 then return shifted.low32
  if bytes == 8 then return shifted
  return match shifted with
    | .lit k => .lit (k % 2^(8 * bytes))
    | t => .band t (.lit (2^(8 * bytes) - 1))

/-- A load. The frame answers from what this function stored there,
    direct image constants from verified `rodata`, and bounded table
    loads from `tables`. -/
def State.load (s : State) (a : Term) (bytes r : Nat) (pc : Nat) : Option Next :=
  match a with
  | .frame o => do
    let v ← s.frameSlice o bytes
    return .go pc (s.put r v)
  | a =>
    match s.rodataWord a bytes with
    | some v => some (.go pc (s.put r v))
    | none =>
      match s.entry a bytes with
      | some v => some (.go pc (s.put r v))
      | none => some (.emit (.load a bytes) pc
        ({s with site := s.site+1, widths := (s.site,bytes) :: s.widths}.put r (.read s.site)))

/-- An instruction that reads `bytes` bytes of memory and goes on with
    the value, zero-extended. -/
def State.fetch (s : State) (a : Term) (bytes : Nat) (f : State → Term → State) (pc : Nat) :
    Option Next :=
  match a with
  | .frame o => do
    let v ← s.frameSlice o bytes
    return .go pc (f s v)
  | a =>
    match s.rodataWord a bytes with
    | some v => some (.go pc (f s v))
    | none => some (.emit (.load a bytes) pc
        (f {s with site := s.site+1, widths := (s.site,bytes) :: s.widths} (.read s.site)))

/-- A comparison with a literal. A value zero-extended from a load of
    one or two bytes is compared at that load's width, and such a record
    is read for equality alone. A load of four bytes under a whole-word
    comparison keeps the instruction's width: a record of four bytes is
    read as a 32-bit comparison, its signed orders included, and the
    whole-word comparison of a zero-extended half is not one. -/
def State.compare (s : State) (bytes : Nat) (a : Term) (imm : Nat) : Test :=
  match a with
  | .read site =>
    match s.widths.lookup site with
    | some n =>
      if n < bytes && n < 4 && imm < 2^(8*n) then ⟨n, a, .lit imm, .eq⟩
      else ⟨bytes, a, .lit imm, .eq⟩
    | none => ⟨bytes, a, .lit imm, .eq⟩
  | a => ⟨bytes, a, .lit imm, .eq⟩

/-- A compare of memory with an immediate. -/
def State.probe (s : State) (a : Term) (bytes imm : Nat) (pc : Nat) : Option Next :=
  match a with
  | .frame _ => none
  | a => some (.emit (.load a bytes) pc
      {s with site := s.site+1, flags := some ⟨bytes, .read s.site, .lit imm, .eq⟩})

/-- What a store of `bytes` bytes keeps of a value. A literal is
    truncated to those bytes. Any other value narrower than a word is
    not followed, so a later load of it is unknown. -/
def Term.narrow (v : Term) (bytes : Nat) : Option Term :=
  match v with
  | .lit n => some (.lit (n % 2^(8*bytes)))
  | v => if bytes ≥ 8 then some v else none

/-- A store. Memory keeps `bytes` bytes of the value and no more, and
    a load of the same width zero-extends them. -/
def State.store (s : State) (a : Term) (bytes : Nat) (v : Term) (pc : Nat) : Option Next := do
  match a with
  | .frame o =>
    let v := match v with
      | .lit n => if bytes ≥ 8 then .lit n else .lit (n % 2^(8*bytes))
      | v => if bytes ≥ 8 then v else .band v (.lit (2^(8*bytes) - 1))
    guard (1 ≤ bytes && o ≥ s.sp && o + bytes ≤ 0)
    guard (s.saved.all fun e => o + bytes ≤ e.1 || e.1 + 8 ≤ o)
    let nonOverlap := s.frame.filter fun e => o + bytes ≤ e.1 || e.1 + e.2.1 ≤ o
    return .go pc {s with frame := (o,bytes,v) :: nonOverlap}
  | a =>
    let v ← v.narrow bytes
    let seen := s.exposed || v.hasFrame
    return .emit (.store a bytes v) pc {s with site := s.site+1, exposed := seen}

/-- Two words from memory, the first at the lower address, and the state
    that `f` makes with them. -/
def State.fetch2 (s : State) (a : Term) (f : State → Term → Term → State) (pc : Nat) :
    Option Next :=
  match a with
  | .frame o => do
    let (n,x) ← s.frame.lookup o
    let (m,y) ← s.frame.lookup (o+8)
    guard (n == 8 && m == 8)
    return .go pc (f s x y)
  | a =>
    match s.rodataWord a 8, s.rodataWord (a.offset 8) 8 with
    | some x, some y => some (.go pc (f s x y))
    | _, _ => some (.emit2 (.load a 8) (.load (a.offset 8) 8) pc
        (f {s with site := s.site+2, widths := (s.site+1,8) :: (s.site,8) :: s.widths}
          (.read s.site) (.read (s.site+1))))

/-- Two words to memory, the first at the lower address. -/
def State.store2 (s : State) (a : Term) (x y : Term) (pc : Nat) : Option Next := do
  match a with
  | .frame o =>
    let .go _ s ← s.store (.frame o) 8 x pc | none
    s.store (.frame (o+8)) 8 y pc
  | a =>
    let seen := s.exposed || x.hasFrame || y.hasFrame
    return .emit2 (.store a 8 x) (.store (a.offset 8) 8 y) pc
      {s with site := s.site+2, exposed := seen}

def State.lane (s : State) (r : Nat) (x y : Term) : State := {s with lanes := (r,x,y) :: s.lanes}

/-- A compare of a word in memory with a register. `c` makes the test
    from the word. -/
def State.weigh (s : State) (a : Term) (c : Term → Test) (pc : Nat) : Option Next :=
  match a with
  | .frame o => do
    let (n,v) ← s.frame.lookup o
    guard (n == 8)
    return .go pc (s.subtracted (c v))
  | a => some (.emit (.load a 8) pc
      ({s with site := s.site+1, widths := (s.site,8) :: s.widths}.subtracted (c (.read s.site))))

/-- A whole word of memory read, changed and written back by one
    instruction. The stack is not changed this way. -/
def State.modify (s : State) (a : Term) (f : Term → Term) (pc : Nat) : Option Next :=
  match a with
  | .frame _ => none
  | a =>
    let seen := s.exposed || (f (.read s.site)).hasFrame
    some (.emit2 (.load a 8) (.store a 8 (f (.read s.site))) pc
      {s with site := s.site+2, widths := (s.site,8) :: s.widths, flags := none, exposed := seen})

def State.raise (s : State) (sp : Int) : State :=
  {s with
    sp := sp
    frame := s.frame.filter (fun e => e.1 ≥ sp)
    saved := s.saved.filter (fun e => e.1 ≥ sp)}

/-- The SSE2 instructions that move whole words between memory, the
    general registers and the two halves of an XMM register, and the
    operations on each half. `p` is the first byte after the prefix
    `pre`. A form that faults on an address that is not a multiple of
    16 is read in the frame alone, where the entry RSP is 8 past one. -/
def sse (base : Nat) (code : List Nat) (p pre : Nat) (s : State) : Option Next := do
  let b ← code[p]?
  let rex := if 0x40 ≤ b && b < 0x50 then b else 0
  let p := if rex == 0 then p else p+1
  guard (code[p]? == some 0x0f)
  let op ← code[p+1]?
  if op == 0x38 || op == 0x3a then
    guard (pre == 1)
    let op2 ← code[p+2]?
    let tail := if op == 0x3a then 1 else 0
    let (d, operand, next) ← modrm base code (p+3) rex tail s
    let aligned := match operand with
      | .mem (.frame o) => (o - 8) % 16 == 0
      | .mem (.image addr) => addr % 16 == 0
      | .mem _ => false
      | .reg _ => true
    let imm := (code[next]?).getD 0
    let next := next + tail
    if op == 0x3a && op2 == 0x16 then
      -- PEXTRQ r/m64, xmm, imm8.
      guard (rex ≥ 0x48)
      let (x, y) ← s.lanes.lookup d
      let val := if imm % 2 == 1 then y else x
      match operand with
      | .mem a => return ← s.store a 8 val next
      | .reg r =>
        guard (r != 4)
        return .go next (s.put r val)
    if op == 0x3a && op2 == 0x22 then
      -- PINSRQ xmm, r/m64, imm8.
      guard (rex ≥ 0x48)
      let (x, y) ← s.lanes.lookup d
      let put (s : State) (v : Term) : State :=
        s.lane d (if imm % 2 == 1 then x else v) (if imm % 2 == 1 then v else y)
      match operand with
      | .mem a => return ← s.fetch a 8 put next
      | .reg r =>
        guard (r != 4)
        return .go next (put s (s.get r))
    guard (aligned == true)
    let (x, y) ← s.lanes.lookup d
    let with2 (f : State → Term → Term → State) : Option Next :=
      match operand with
      | .mem a => s.fetch2 a f next
      | .reg r => do
        let (u, v) ← s.lanes.lookup r
        return .go next (f s u v)
    let out ← (
      if op == 0x38 then
        match op2 with
        | 0x28 => with2 fun s u v => s.lane d (.mul x.wide u.wide) (.mul y.wide v.wide)
        | 0x29 => with2 fun s u v =>
            s.lane d (.pick 8 .eq x u (.lit (2^64 - 1)) (.lit 0))
              (.pick 8 .eq y v (.lit (2^64 - 1)) (.lit 0))
        | 0x37 => with2 fun s u v =>
            s.lane d (.pick 8 .lt u x (.lit (2^64 - 1)) (.lit 0))
              (.pick 8 .lt v y (.lit (2^64 - 1)) (.lit 0))
        | 0x15 => do
            let (mx, my) ← s.lanes.lookup 0
            with2 fun s u v => s.lane d (Term.blend mx u x) (Term.blend my v y)
        | _ => none
      else if op2 == 0x0d then
        with2 fun s u v =>
          s.lane d (if imm % 2 == 1 then u else x) (if (imm / 2) % 2 == 1 then v else y)
      else none)
    return out
  let tail := if op == 0x70 || op == 0x73 || op == 0xc6 then 1 else 0
  let (d,operand,next) ← modrm base code (p+2) rex tail s
  let aligned := match operand with
    | .mem (.frame o) => (o - 8) % 16 == 0
    | .mem (.image addr) => addr % 16 == 0
    | .mem _ => false
    | .reg _ => true
  let imm := (code[next]?).getD 0
  let next := next + tail
  -- MOVUPS, MOVUPD, MOVDQU, MOVAPS, MOVAPD and MOVDQA.
  let free := (pre ≤ 1 && (op == 0x10 || op == 0x11)) || (pre == 0xf3 && (op == 0x6f || op == 0x7f))
  let held := (pre ≤ 1 && (op == 0x28 || op == 0x29)) || (pre == 1 && (op == 0x6f || op == 0x7f))
  if free || held then
    guard (free || aligned)
    let out := op == 0x11 || op == 0x29 || op == 0x7f
    match operand with
    | .mem a =>
      if out then
        let (x,y) ← s.lanes.lookup d
        return ← s.store2 a x y next
      return ← s.fetch2 a (fun s x y => s.lane d x y) next
    | .reg r =>
      let (x,y) ← s.lanes.lookup (if out then d else r)
      return .go next (s.lane (if out then r else d) x y)
  if pre == 0xf3 && op == 0x7e then
    -- MOVQ to an XMM register clears its high word.
    match operand with
    | .mem a => return ← s.fetch a 8 (fun s x => s.lane d x (.lit 0)) next
    | .reg r =>
      let (x,_) ← s.lanes.lookup r
      return .go next (s.lane d x (.lit 0))
  guard (pre == 1 || (pre == 0 && [0x12,0x13,0x16,0x17,0x54,0x56,0x57].contains op))
  if op == 0xd6 then
    let (x,_) ← s.lanes.lookup d
    match operand with
    | .mem a => return ← s.store a 8 x next
    | .reg r => return .go next (s.lane r x (.lit 0))
  if op == 0x6e then
    -- MOVQ and MOVD from a general register.
    let .reg r := operand | none
    guard (r != 4)
    let x := s.get r
    return .go next (s.lane d (if rex ≥ 0x48 then x else x.low32) (.lit 0))
  if op == 0x7e then
    -- MOVQ and MOVD to a general register.
    let .reg r := operand | none
    guard (r != 4)
    let (x,_) ← s.lanes.lookup d
    return .go next (s.put r (if rex ≥ 0x48 then x else x.low32))
  if [0x12, 0x13, 0x16, 0x17].contains op then
    -- MOVLPS, MOVLPD, MOVHPS and MOVHPD: one half and memory.
    -- MOVHLPS (0x12) and MOVLHPS (0x16) with pre == 0 move a half from a register.
    let (x,y) ← s.lanes.lookup d
    match operand with
    | .mem a =>
      if op == 0x13 then return ← s.store a 8 x next
      if op == 0x17 then return ← s.store a 8 y next
      if op == 0x12 then return ← s.fetch a 8 (fun s v => s.lane d v y) next
      return ← s.fetch a 8 (fun s v => s.lane d x v) next
    | .reg r =>
      guard ((op == 0x12 || op == 0x16) && pre == 0)
      let (u,v) ← s.lanes.lookup r
      return .go next (if op == 0x12 then s.lane d v y else s.lane d x u)
  if op == 0x73 then
    -- PSRLQ /2 and PSLLQ /6 by immediate.
    let .reg r := operand | none
    guard (d == 2 || d == 6)
    let (u, v) ← s.lanes.lookup r
    let sh (t : Term) : Term := if imm ≥ 64 then .lit 0 else if d == 2 then .shr t imm else .shl t imm
    return .go next (s.lane r (sh u) (sh v))
  if (op == 0xef || op == 0x57) && (match operand with | .reg r => r == d | _ => false) then
    return .go next (s.lane d (.lit 0) (.lit 0))
  guard aligned
  let with2 (f : State → Term → Term → State) : Option Next :=
    match operand with
    | .mem a => s.fetch2 a f next
    | .reg r => do
      let (u, v) ← s.lanes.lookup r
      return .go next (f s u v)
  if op == 0x70 then
    -- PSHUFD that moves whole words.
    let pick (u v : Term) : Nat → Option Term := fun
      | 4 => some u
      | 14 => some v
      | _ => none
    match operand with
    | .reg r =>
      let (u, v) ← s.lanes.lookup r
      return .go next (s.lane d (← pick u v (imm % 16)) (← pick u v (imm / 16)))
    | .mem a =>
      guard ((imm % 16 == 4 || imm % 16 == 14) && (imm / 16 == 4 || imm / 16 == 14))
      return ← s.fetch2 a (fun s u v =>
        s.lane d (if imm % 16 == 4 then u else v) (if imm / 16 == 4 then u else v)) next
  let (x,y) ← s.lanes.lookup d
  match op with
  | 0x54 | 0xdb => with2 fun s u v => s.lane d (.band x u) (.band y v)
  | 0x56 | 0xeb => with2 fun s u v => s.lane d (.bor x u) (.bor y v)
  | 0x57 | 0xef => with2 fun s u v => s.lane d (.bxor x u) (.bxor y v)
  | 0xd4 => with2 fun s u v => s.lane d (.add x u) (.add y v)
  | 0xfb => with2 fun s u v => s.lane d (.sub x u) (.sub y v)
  | 0xf4 => with2 fun s u v => s.lane d (.mul x.low32 u.low32) (.mul y.low32 v.low32)
  | 0x6c => with2 fun s u _ => s.lane d x u
  | 0x6d => with2 fun s _ v => s.lane d y v
  | 0xc6 =>
    -- SHUFPD.
    with2 fun s u v => s.lane d (if imm % 2 == 1 then y else x) (if imm / 2 % 2 == 1 then v else u)
  | _ => none

/-- The four words of a 256-bit register, or the two of a 128-bit one
    with zeros above them. -/
abbrev Quad := Term × Term × Term × Term

def State.quad (s : State) (wide : Bool) (r : Nat) : Option Quad := do
  let (x,y) ← s.lanes.lookup r
  if !wide then return (x,y,.lit 0,.lit 0)
  let (u,v) ← s.tops.lookup r
  return (x,y,u,v)

/-- A VEX instruction writes the whole register: one on 128 bits clears
    the upper half. -/
def State.setQuad (s : State) (r : Nat) (q : Quad) : State :=
  {s with lanes := (r,q.1,q.2.1) :: s.lanes, tops := (r,q.2.2.1,q.2.2.2) :: s.tops}

/-- Four words from memory, or two, in the order of their addresses. -/
def State.fetchQuad (s : State) (wide : Bool) (a : Term) (f : State → Quad → State) (pc : Nat) :
    Option Next :=
  if !wide then s.fetch2 a (fun s x y => f s (x,y,.lit 0,.lit 0)) pc else
  match a with
  | .frame o => do
    let word (i : Int) : Option Term := do
      let (n,v) ← s.frame.lookup (o + 8 * i)
      guard (n == 8)
      return v
    return .go pc (f s (← word 0, ← word 1, ← word 2, ← word 3))
  | a =>
    let ro : Option Quad := do
      return (← s.rodataWord a 8, ← s.rodataWord (a.offset 8) 8,
              ← s.rodataWord (a.offset 16) 8, ← s.rodataWord (a.offset 24) 8)
    match ro with
    | some q => some (.go pc (f s q))
    | none =>
      let site := s.site
      some (.emits ((List.range 4).map fun i : Nat => .load (a.offset (8 * i)) 8) pc
        (f {s with site := site+4, widths := (List.range 4).map (fun i => (site+i,8)) ++ s.widths}
          (.read site, .read (site+1), .read (site+2), .read (site+3))))

/-- Four words to memory, or two, in the order of their addresses. -/
def State.storeQuad (s : State) (wide : Bool) (a : Term) (q : Quad) (pc : Nat) : Option Next := do
  let (x,y,u,v) := q
  if !wide then return ← s.store2 a x y pc
  match a with
  | .frame o =>
    let .go _ s ← s.store2 (.frame o) x y pc | none
    s.store2 (.frame (o+16)) u v pc
  | a =>
    let seen := s.exposed || x.hasFrame || y.hasFrame || u.hasFrame || v.hasFrame
    return .emits [.store a 8 x, .store (a.offset 8) 8 y, .store (a.offset 16) 8 u,
      .store (a.offset 24) 8 v] pc {s with site := s.site+4, exposed := seen}

/-- The AVX and AVX2 instructions that move whole words between memory,
    the general registers and the parts of a vector register, and the
    operations on each word. Memory may be misaligned but for the moves
    that say otherwise: those are read in the frame alone and on 128
    bits, since the entry RSP is 8 past a multiple of 16 and nothing is
    known of 32. `pc` is at the prefix. -/
def vex (base : Nat) (code : List Nat) (pc : Nat) (s : State) : Option Next := do
  let b0 ← code[pc]?
  let b1 ← code[pc+1]?
  let short := b0 == 0xc5
  let b2 ← if short then some (b1 % 128) else code[pc+2]?
  let map := if short then 1 else b1 % 32
  let rex := 4 * (1 - b1 / 128) +
    (if short then 0 else 8 * (b2 / 128) + 2 * (1 - b1 / 64 % 2) + (1 - b1 / 32 % 2))
  let w := b2 / 128 == 1
  let l := 15 - b2 / 8 % 16
  let wide := b2 / 4 % 2 == 1
  let pre := b2 % 4
  let p := if short then pc+2 else pc+3
  let op ← code[p]?
  if map == 1 && op == 0x77 then
    -- VZEROUPPER clears the upper half of every register.
    guard (!wide && pre == 0 && l == 0)
    return .go (p+1) {s with tops := (List.range 16).map fun r => (r,.lit 0,.lit 0)}
  let tail := if map == 3 || (map == 1 && (op == 0x70 || op == 0x73 || op == 0xc6)) then 1 else 0
  let (d,operand,next) ← modrm base code (p+1) rex tail s
  let imm := (code[next]?).getD 0
  let next := next + tail
  let bit (n : Nat) : Bool := imm / 2^n % 2 == 1
  -- The operand as four words, or two, wherever it is.
  let with_ (f : State → Quad → State) : Option Next :=
    match operand with
    | .mem a => s.fetchQuad wide a f next
    | .reg r => do return .go next (f s (← s.quad wide r))
  if map == 2 then
    guard (pre == 1)
    if op == 0x59 || (op == 0x19 && wide) then
      -- VPBROADCASTQ and VBROADCASTSD ymm.
      guard (l == 0 && !w)
      let all (s : State) (x : Term) : State :=
        s.setQuad d (if wide then (x,x,x,x) else (x,x,.lit 0,.lit 0))
      match operand with
      | .mem a => return ← s.fetch a 8 all next
      | .reg r =>
        let (x,_) ← s.lanes.lookup r
        return .go next (all s x)
    let (x,y,u,v) ← s.quad wide l
    let each2 (f : Term → Term → Term) : Option Next := with_ fun s (a,b,c,e) =>
      s.setQuad d (if wide then (f x a, f y b, f u c, f v e) else (f x a, f y b, .lit 0, .lit 0))
    if !w && op == 0x28 then
      -- VPMULDQ: signed 32-bit low halves to 64-bit products.
      return ← each2 fun lhs rhs => .mul lhs.wide rhs.wide
    if !w && op == 0x29 then
      -- VPCMPEQQ.
      return ← each2 fun lhs rhs => .pick 8 .eq lhs rhs (.lit (2^64 - 1)) (.lit 0)
    if !w && op == 0x37 then
      -- VPCMPGTQ: all ones where lhs >s rhs (rhs <s lhs).
      return ← each2 fun lhs rhs => .pick 8 .lt rhs lhs (.lit (2^64 - 1)) (.lit 0)
    if w && (op == 0x45 || op == 0x47) then
      -- VPSRLVQ / VPSLLVQ with constant per-lane counts.
      let vshift (val cnt : Term) : Option Term :=
        match cnt with
        | .lit k => some (if k ≥ 64 then .lit 0 else if op == 0x45 then .shr val k else .shl val k)
        | _ => none
      match operand with
      | .reg r =>
        let (a,b,c,e) ← s.quad wide r
        let r0 ← vshift x a
        let r1 ← vshift y b
        if wide then
          return .go next (s.setQuad d (r0, r1, ← vshift u c, ← vshift v e))
        return .go next (s.setQuad d (r0, r1, .lit 0, .lit 0))
      | .mem (.image addr) =>
        let c0 ← s.rodata.lookup addr
        let c1 ← s.rodata.lookup (addr + 8)
        let sh (val : Term) (k : Nat) : Term :=
          if k ≥ 64 then .lit 0 else if op == 0x45 then .shr val k else .shl val k
        if wide then
          let c2 ← s.rodata.lookup (addr + 16)
          let c3 ← s.rodata.lookup (addr + 24)
          return .go next (s.setQuad d (sh x c0, sh y c1, sh u c2, sh v c3))
        return .go next (s.setQuad d (sh x c0, sh y c1, .lit 0, .lit 0))
      | .mem _ => return ← none
    return ← none
  if map == 3 then
    guard (pre == 1)
    if op == 0x16 then
      -- VPEXTRQ r/m64, xmm, imm8.
      guard (!wide && w && l == 0)
      let (x, y) ← s.lanes.lookup d
      let val := if bit 0 then y else x
      match operand with
      | .mem a => return ← s.store a 8 val next
      | .reg r =>
        guard (r != 4)
        return .go next (s.put r val)
    if op == 0x22 then
      -- VPINSRQ xmm1, xmm2, r/m64, imm8.
      guard (!wide && w)
      let (x, y) ← s.lanes.lookup l
      let put (s : State) (v : Term) : State :=
        s.setQuad d (if bit 0 then (x, v, .lit 0, .lit 0) else (v, y, .lit 0, .lit 0))
      match operand with
      | .mem a => return ← s.fetch a 8 put next
      | .reg r =>
        guard (r != 4)
        return .go next (put s (s.get r))
    if op == 0x4b then
      -- VBLENDVPD: select operand where mask sign-bit is 1, else l.
      guard (!w && imm % 16 == 0)
      let (mx, my, mu, mv) ← s.quad wide (imm / 16)
      let (x, y, u, v) ← s.quad wide l
      return ← with_ fun s (a, b, c, e) =>
        s.setQuad d (if wide then
          (Term.blend mx a x, Term.blend my b y, Term.blend mu c u, Term.blend mv e v)
        else (Term.blend mx a x, Term.blend my b y, .lit 0, .lit 0))
    if op == 0x0d then
      -- VBLENDPD.
      guard !w
      let (x, y, u, v) ← s.quad wide l
      return ← with_ fun s (a, b, c, e) =>
        s.setQuad d (if bit 0 then a else x, if bit 1 then b else y,
          if wide then (if bit 2 then c else u) else .lit 0,
          if wide then (if bit 3 then e else v) else .lit 0)
    if op == 0x02 then
      -- VPBLENDD where pairs of 32-bit dwords move whole 64-bit words.
      guard (!w && bit 0 == bit 1 && bit 2 == bit 3 && (!wide || (bit 4 == bit 5 && bit 6 == bit 7)))
      let (x, y, u, v) ← s.quad wide l
      return ← with_ fun s (a, b, c, e) =>
        s.setQuad d (if bit 0 then a else x, if bit 2 then b else y,
          if wide then (if bit 4 then c else u) else .lit 0,
          if wide then (if bit 6 then e else v) else .lit 0)
    guard wide
    if op == 0x00 || op == 0x01 then
      -- VPERMQ and VPERMPD: each word is one of the four.
      guard (w && l == 0)
      return ← with_ fun s (x,y,u,v) =>
        let pick (n : Nat) : Term :=
          if bit (n+1) then (if bit n then v else u) else if bit n then y else x
        s.setQuad d (pick 0, pick 2, pick 4, pick 6)
    guard !w
    if op == 0x19 || op == 0x39 then
      -- VEXTRACTF128 and VEXTRACTI128: one half to memory or a register.
      guard (l == 0)
      let (x,y,u,v) ← s.quad true d
      let (x,y) := if bit 0 then (u,v) else (x,y)
      match operand with
      | .mem a => return ← s.store2 a x y next
      | .reg r => return .go next (s.setQuad r (x,y,.lit 0,.lit 0))
    -- VINSERTF128 and VINSERTI128: one half from memory or a register.
    guard (op == 0x18 || op == 0x38)
    let (x,y,u,v) ← s.quad (!bit 0) l
    let put (s : State) (m n : Term) : State := s.setQuad d (if bit 0 then (x,y,m,n) else (m,n,u,v))
    match operand with
    | .mem a => return ← s.fetch2 a put next
    | .reg r =>
      let (m,n) ← s.lanes.lookup r
      return .go next (put s m n)
  guard (map == 1)
  let free := (pre ≤ 1 && (op == 0x10 || op == 0x11)) || (pre == 2 && (op == 0x6f || op == 0x7f))
  let held := (pre ≤ 1 && (op == 0x28 || op == 0x29)) || (pre == 1 && (op == 0x6f || op == 0x7f))
  if free || held then
    let aligned := match operand with
      | .mem (.frame o) => !wide && (o - 8) % 16 == 0
      | .mem (.image addr) => (!wide && addr % 16 == 0) || (wide && addr % 32 == 0)
      | .mem _ => false
      | .reg _ => true
    guard (l == 0 && (free || aligned))
    if op == 0x11 || op == 0x29 || op == 0x7f then
      let q ← s.quad wide d
      match operand with
      | .mem a => return ← s.storeQuad wide a q next
      | .reg r => return .go next (s.setQuad r q)
    return ← with_ fun s q => s.setQuad d q
  if (pre == 2 && op == 0x7e) || (pre == 1 && [0x6e,0x7e,0xd6].contains op) ||
      (pre ≤ 1 && [0x12,0x13,0x16,0x17].contains op) then
    -- Moves of one word. None has a 256-bit form.
    guard !wide
    let low (s : State) (r : Nat) (x : Term) : State := s.setQuad r (x,.lit 0,.lit 0,.lit 0)
    if op == 0x12 || op == 0x16 then
      -- VMOVLPS and VMOVHPS from memory, VMOVHLPS and VMOVLHPS. The
      -- other word is the second with_s.
      let (x,y) ← s.lanes.lookup l
      let put (s : State) (v : Term) : State :=
        s.setQuad d (if op == 0x12 then (v,y,.lit 0,.lit 0) else (x,v,.lit 0,.lit 0))
      match operand with
      | .mem a => return ← s.fetch a 8 put next
      | .reg r =>
        guard (pre == 0)
        let (u,v) ← s.lanes.lookup r
        return .go next (put s (if op == 0x12 then v else u))
    guard (l == 0)
    if op == 0x6e then
      let .reg r := operand | none
      guard (r != 4)
      return .go next (low s d (if w then s.get r else (s.get r).low32))
    if op == 0x7e && pre == 2 then
      match operand with
      | .mem a => return ← s.fetch a 8 (fun s x => low s d x) next
      | .reg r =>
        let (x,_) ← s.lanes.lookup r
        return .go next (low s d x)
    let (x,y) ← s.lanes.lookup d
    match operand with
    | .mem a =>
      guard (op != 0x7e)
      return ← s.store a 8 (if op == 0x17 then y else x) next
    | .reg r =>
      if op == 0xd6 then return .go next (low s r x)
      guard (op == 0x7e && r != 4)
      return .go next (s.put r (if w then x else x.low32))
  guard (pre == 1 || (pre == 0 && [0x54,0x56,0x57].contains op))
  if op == 0x70 then
    -- VPSHUFD that moves whole words, in each half by itself.
    guard (l == 0 && [0x44,0x4e,0xe4,0xee].contains imm)
    return ← with_ fun s (x,y,u,v) =>
      let first := imm % 16 == 4
      let second := imm / 16 == 4
      s.setQuad d (if first then x else y, if second then x else y,
        if first then u else v, if second then u else v)
  if op == 0x73 then
    -- VPSRLQ /2 and VPSLLQ /6 by immediate (destination is `l`, source is `operand`).
    let .reg r := operand | none
    guard (!w && (d == 2 || d == 6))
    let (a,b,c,e) ← s.quad wide r
    let sh (t : Term) : Term := if imm ≥ 64 then .lit 0 else if d == 2 then .shr t imm else .shl t imm
    return .go next (s.setQuad l (if wide then (sh a, sh b, sh c, sh e) else (sh a, sh b, .lit 0, .lit 0)))
  if (op == 0xef || op == 0x57) && (match operand with | .reg r => r == l | _ => false) then
    return .go next (s.setQuad d (.lit 0,.lit 0,.lit 0,.lit 0))
  let (x,y,u,v) ← s.quad wide l
  let each (f : Term → Term → Term) : Option Next := with_ fun s (a,b,c,e) =>
    s.setQuad d (if wide then (f x a, f y b, f u c, f v e) else (f x a, f y b, .lit 0, .lit 0))
  match op with
  | 0x54 | 0xdb => each .band
  | 0x56 | 0xeb => each .bor
  | 0x57 | 0xef => each .bxor
  | 0xd4 => each .add
  | 0xfb => each .sub
  | 0xf4 => each fun lhs rhs => .mul lhs.low32 rhs.low32
  | 0x6c => with_ fun s (a,_,c,_) => s.setQuad d (x,a,u,c)
  | 0x6d => with_ fun s (_,b,_,e) => s.setQuad d (y,b,v,e)
  | 0xc6 =>
    -- VSHUFPD.
    with_ fun s (a,b,c,e) => s.setQuad d (if bit 0 then y else x, if bit 1 then b else a,
      if bit 2 && wide then v else u, if bit 3 && wide then e else c)
  | _ => none

/-- One of two words, by an x86 condition on the recorded comparison:
    the unsigned orders of a subtraction, equal, not equal and the signed
    orders of a whole-word compare. -/
def State.choice (s : State) (cc : Nat) (yes no : Term) : Option Term := do
  if cc == 2 || cc == 3 || cc == 6 || cc == 7 then
    -- B, AE, BE and A: the unsigned order, which is the carry of a
    -- subtraction. B and BE choose `yes` where it holds.
    let t ← s.unsigned (if cc < 4 then .lt else .le)
    return if cc % 2 == 0 then .pick 8 t.rel t.a t.b yes no else .pick 8 t.rel t.a t.b no yes
  let c ← s.flags
  let rel ← if cc == 4 || cc == 5 then some Rel.eq else
    if c.bytes == 8 && 12 ≤ cc then some (if cc < 14 then Rel.lt else Rel.le) else none
  return if cc % 2 == 0 then .pick c.bytes rel c.a c.b yes no else .pick c.bytes rel c.a c.b no yes

def step (base : Nat) (noreturn quiet : List Int) (code : List Nat) (pc : Nat) (s : State) :
    Option Next := do
  let b0 ← code[pc]?
  if b0 == 0x66 then return ← sse base code (pc+1) 1 s
  if b0 == 0xf3 then return ← sse base code (pc+1) 0xf3 s
  if b0 == 0xc3 then
    -- RET pops the word at RSP and goes there when returning from a `near`
    -- call, or unwinds `callStack` when returning from a separate helper window.
    if let some (8, .image a) := s.frame.lookup s.sp then
      if s.sp < 0 then
        return .go (← inside code (a - (base : Int))) (s.raise (s.sp + 8))
    match s.callStack with
    | [] =>
      return .done (if s.sp == 0 && preserved.all (fun r => s.get r == .arg r) then .ret (s.get 0)
        else .stuck pc)
    | cf :: rest =>
      let retVal := s.get 0
      guard (s.sp == 0 && !retVal.hasMarker &&
        preserved.all (fun r => s.get r == .arg (cf.tag + r)))
      let regs := (0, retVal) ::
        cf.keptRegs ++
        ([1,2,6,7,8,9,10,11].map fun r => (r, Term.fresh (100000 + 64 * s.callSeq + r)))
      return .jump cf.base cf.code cf.retPc
        {s with regs, sp := cf.sp, saved := cf.saved, frame := cf.frame, exposed := cf.exposed,
                flags := none, carry := none, lanes := [], tops := [], callSeq := s.callSeq + 1,
                callStack := rest}
  if b0 == 0x90 then return .go (pc+1) s
  if b0 == 0xe8 then
    let target : Int := ((base + pc + 5 : Nat) : Int) + signed (← le32 code (pc+1)) 32
    if s.near.contains target then
      -- A call that is followed: the address after it is pushed, and
      -- reading goes on in the callee. It makes no event.
      let there ← inside code (target - (base : Int))
      let sp := s.sp - 8
      return .go there
        {s with sp, frame := (sp, 8, .image ((base + pc + 5 : Nat) : Int)) :: s.frame}
    -- RSP is 16-byte aligned at a call. The entry RSP is 8 past that.
    guard ((s.sp - 8) % 16 == 0)
    -- Six arguments in registers and the seventh in the word at RSP.
    let seventh := match s.frame.lookup s.sp with
      | some (8, v) => v
      | _ => Term.fresh (64 * s.site + 40)
    let args := [7,6,2,1,8,9].map s.get ++ [seventh]
    if let some calleeCode := s.helpers.lookup target then
      let copied := [7,6,2,1,8,9,0,10,11]
      let copiedTerms := copied.map s.get
      guard (!s.exposed && !seventh.hasFrame && !seventh.hasMarker &&
        !copiedTerms.any Term.hasFrame && !copiedTerms.any Term.hasMarker &&
        s.callStack.length < 4 && target ≥ 0)
      let sRaised := s.raise s.sp
      let tag := 500000 + s.callSeq * 64
      let cf : CallFrame := {
        base := base, code := code, retPc := pc + 5, sp := sRaised.sp,
        saved := sRaised.saved, frame := sRaised.frame, exposed := sRaised.exposed,
        tag := tag, keptRegs := preserved.map fun r => (r, s.get r)
      }
      let calleeRegs := (copied.map fun r => (r, s.get r)) ++
        (preserved.map fun r => (r, .arg (tag + r)))
      return .jump target.toNat calleeCode 0
        {s with regs := calleeRegs, sp := 0, saved := [], frame := [], flags := none,
                carry := none, lanes := [], tops := [], callSeq := s.callSeq + 1,
                callStack := cf :: s.callStack}
    let escapes := args.any fun | .frame _ => true | _ => false
    let s := s.raise s.sp
    let live := s.frame
    let e := Event.call target args (if escapes then live else [])
    if noreturn.contains target then return .done (.step e .halt)
    let regs := (0, Term.result s.site) ::
      (preserved.map fun r => (r, s.get r)) ++
      ([1,2,6,7,8,9,10,11].map fun r => (r, Term.fresh (64 * s.site + r)))
    -- A routine that takes its arguments in registers, and that no
    -- address in this frame has reached, leaves the frame as it was.
    -- Any other call may have rewritten it, the word at RSP as a
    -- seventh argument among the rest.
    let told := s.exposed || args.any Term.hasFrame
    let kept := if quiet.contains target && !told then s.frame else []
    return .emit e (pc+5)
      {s with regs, frame := kept, flags := none, site := s.site+1, exposed := told, lanes := [], tops := []}
  if b0 == 0xeb then
    return .go (← inside code ((pc + 2 : Nat) + signed (← code[pc+1]?) 8)) s
  if b0 == 0xe9 then
    let target : Int := ((base + pc + 5 : Nat) : Int) + signed (← le32 code (pc+1)) 32
    let near : Int := target - (base : Int)
    if 0 ≤ near && near < code.length then return .go near.toNat s
    -- A jump out of the function is a tail call: the callee returns
    -- to this function's caller, so the frame has to be gone already.
    guard (s.callStack.isEmpty && s.sp == 0 && preserved.all fun r => s.get r == .arg r)
    let args := [7,6,2,1,8,9].map s.get ++ [Term.fresh (64 * s.site + 40)]
    return .done (.step (.call target args [])
      (if noreturn.contains target then .halt else .ret (.result s.site)))
  if b0 == 0x74 || b0 == 0x75 || (0x7c ≤ b0 && b0 ≤ 0x7f) then
    let c ← s.flags
    let target ← inside code ((pc + 2 : Nat) + signed (← code[pc+1]?) 8)
    -- JE and JNE test equality. JL, JGE, JLE and JG test the signed
    -- order of the compare (`Test.signedOrder`), of four or eight bytes:
    -- an x86-64 compare of one or two bytes takes its sign from bit 7
    -- or 15, which that order does not read.
    let c ← if b0 < 0x76 then some {c with rel := .eq} else
      if c.bytes < 4 then none else c.signedOrder (if b0 < 0x7e then .lt else .le)
    return if b0 % 2 == 0 then .fork c target (pc+2) s else .fork c (pc+2) target s
  if b0 == 0x72 || b0 == 0x73 || b0 == 0x76 || b0 == 0x77 then
    -- JB, JAE, JBE and JA test the unsigned order, which is the carry
    -- of a subtraction. JB and JBE are taken where it holds.
    let t ← s.unsigned (if b0 < 0x74 then .lt else .le)
    let target ← inside code ((pc + 2 : Nat) + signed (← code[pc+1]?) 8)
    return if b0 % 2 == 0 then .fork t target (pc+2) s else .fork t (pc+2) target s
  if b0 == 0x0f && (code[pc+1]?).any fun b => 0x80 ≤ b && b < 0x90 then
    -- The same jumps with a 32-bit displacement.
    let cc := (← code[pc+1]?) % 16
    let target ← inside code ((pc + 6 : Nat) + signed (← le32 code (pc+2)) 32)
    if cc == 2 || cc == 3 || cc == 6 || cc == 7 then
      let t ← s.unsigned (if cc < 4 then .lt else .le)
      return if cc % 2 == 0 then .fork t target (pc+6) s else .fork t (pc+6) target s
    let c ← s.flags
    let c ← if cc == 4 || cc == 5 then some {c with rel := .eq} else
      if 12 ≤ cc && 4 ≤ c.bytes then c.signedOrder (if cc < 14 then .lt else .le) else none
    return if cc % 2 == 0 then .fork c target (pc+6) s else .fork c (pc+6) target s
  if b0 == 0xc5 || (b0 == 0xc4 && ((← code[pc+1]?) % 32 != 2 ||
      [0x19, 0x28, 0x29, 0x37, 0x45, 0x47, 0x59].contains ((code[pc+3]?).getD 0))) then
    return ← vex base code pc s
  if b0 == 0xc4 && code[pc+3]? == some 0xf7 then
    -- SHLX r64,r64,r64, the VEX form: the second operand shifted left
    -- by the low six bits of the third, read where the third shows a
    -- mask on those bits. The flags stay as they are.
    let b1 ← code[pc+1]?
    let b2 ← code[pc+2]?
    let m ← code[pc+4]?
    guard (b1 % 32 == 2 && b2 / 128 == 1 && b2 % 8 == 1 && m / 64 == 3)
    let dst := m / 8 % 8 + (if b1 / 128 == 0 then 8 else 0)
    let src := m % 8 + (if b1 / 32 % 2 == 0 then 8 else 0)
    let count := 15 - b2 / 8 % 16
    guard (dst != 4 && src != 4 && count != 4)
    let (a, mask) ← (s.get count).six
    return .go (pc+5) (s.put dst ((s.get src).shiftBy a mask false))
  if b0 == 0xc4 then
    -- ANDN r64,r64,r64, the VEX form: the third operand with the bits
    -- of the second cleared. It is followed where the second is the
    -- sign mask of the third, which makes the result the third with
    -- its negative values cleared.
    let b1 ← code[pc+1]?
    let b2 ← code[pc+2]?
    let m ← code[pc+4]?
    guard (b1 % 32 == 2 && code[pc+3]? == some 0xf2 && b2 / 128 == 1 && b2 % 8 == 0 && m / 64 == 3)
    let dst := m / 8 % 8 + (if b1 / 128 == 0 then 8 else 0)
    let src := m % 8 + (if b1 / 32 % 2 == 0 then 8 else 0)
    let mask := 15 - b2 / 8 % 16
    guard (dst != 4 && src != 4 && mask != 4)
    let x := s.get src
    guard (s.get mask == .pick 8 .lt x (.lit 0) (.lit (2^64-1)) (.lit 0))
    return .go (pc+5) {s.put dst (.pick 8 .lt x (.lit 0) (.lit 0) x) with flags := none}
  let rex := if 0x40 ≤ b0 && b0 < 0x50 then b0 else 0
  let p := if rex == 0 then pc else pc+1
  let op ← code[p]?
  let wide := rex ≥ 0x48
  if op == 0xc1 || op == 0xd1 then
    -- SHL (/4), SHR (/5) and SAR (/7) of a 32-bit or 64-bit register.
    let tail := if op == 0xc1 then 1 else 0
    let (reg, operand, next) ← modrm base code (p+1) rex tail s
    let .reg r := operand | none
    guard (r != 4)
    let rawImm ← if op == 0xc1 then code[next]? else some 1
    guard (0 < rawImm && rawImm < (if wide then 64 else 32))
    let amt := rawImm
    let x := s.get r
    let v ← match reg % 8 with
      | 4 => some (if wide then Term.shl x amt else (Term.shl x amt).low32)
      | 5 => some (Term.shr (if wide then x else x.low32) amt)
      | 7 =>
        if wide then
          some (if amt == 63 then .pick 8 .lt x (.lit 0) (.lit (2^64-1)) (.lit 0) else x.ashr amt)
        else some (x.wide.ashr amt).low32
      | _ => none
    return .go (next + tail) {s.put r v with flags := none}
  if 0x50 ≤ op && op < 0x58 then
    let r := op-0x50 + 8*(rex%2)
    guard (r != 4)
    let sp := s.sp - 8
    -- A pushed register that a call preserves is saved. Any other
    -- push makes a word of the frame, which the function may reuse.
    if preserved.contains r then
      return .go (p+1) {s with sp, saved := (sp,s.get r) :: s.saved}
    return .go (p+1) {s with sp, frame := (sp,8,s.get r) :: s.frame}
  if 0x58 ≤ op && op < 0x60 then
    let r := op-0x58 + 8*(rex%2)
    guard (r != 4)
    let v ← match s.saved.lookup s.sp with
      | some v => some v
      | none => match s.frame.lookup s.sp with
        | some (8, v) => some v
        | _ => none
    return .go (p+1) ((s.put r v).raise (s.sp+8))
  if 0xb8 ≤ op && op < 0xc0 then
    -- MOV r32,imm32 zero-extends and keeps the flags.
    guard (!wide)
    let r := op-0xb8 + 8*(rex%2)
    guard (r != 4)
    return .go (p+5) (s.put r (.lit (← le32 code (p+1))))
  if op == 0x31 then
    -- XOR r32,r32 on one register clears all of it.
    let (reg,operand,next) ← modrm base code (p+1) rex 0 s
    let .reg r := operand | none
    guard (!wide && r == reg && r != 4)
    return .go next {s.put r (.lit 0) with flags := none}
  if op == 0x85 then
    -- TEST x,x compares x with zero.
    let (reg,operand,next) ← modrm base code (p+1) rex 0 s
    let .reg r := operand | none
    guard (r == reg)
    return .go next {s with flags := some ⟨if wide then 8 else 4, s.get r, .lit 0, .eq⟩}
  if op == 0x24 then
    -- AND AL,imm8, the short form of the first of the rules below.
    let v := Term.band (s.get 0) (.lit (2^64 - 256 + (← code[p+1]?)))
    return .go (p+2) {s.put 0 v with flags := some ⟨1, .band v (.lit 255), .lit 0, .eq⟩}
  if (op == 0x80 || op == 0xd0 || op == 0xfe) && (code[p+1]?).any (· / 64 == 3) then
    -- On the low byte of a register, the rest of which stays: AND
    -- with a literal, SHR by one, INC and DEC. Without REX the
    -- registers 4 to 7 name a second byte and are not read. AND
    -- leaves the flags of its byte against zero, and what the others
    -- leave is not recorded.
    let m ← code[p+1]?
    let r := m % 8 + 8 * (rex % 2)
    guard (r != 4 && (rex != 0 || r < 4))
    let x := s.get r
    let rest := Term.band x (.lit (2^64 - 256))
    match op, m / 8 % 8 with
    | 0x80, 4 =>
      let v := Term.band x (.lit (2^64 - 256 + (← code[p+2]?)))
      return .go (p+3) {s.put r v with flags := some ⟨1, .band v (.lit 255), .lit 0, .eq⟩}
    | 0xd0, 5 =>
      return .go (p+2) {s.put r (.bor rest (.shr (.band x (.lit 255)) 1)) with flags := none}
    | 0xfe, 0 =>
      return .go (p+2) {s.put r (.bor rest (.band (x.offset 1) (.lit 255))) with flags := none}
    | 0xfe, 1 =>
      return .go (p+2) {s.put r (.bor rest (.band (x.offset (-1)) (.lit 255))) with flags := none}
    | _, _ => none
  if op == 0x80 || op == 0xc6 then
    let (reg,operand,next) ← modrm base code (p+1) rex 1 s
    let .mem a := operand | none
    let imm ← code[next]?
    if op == 0x80 then
      guard (reg % 8 == 7)
      return ← s.probe a 1 imm (next+1)
    guard (reg % 8 == 0)
    return ← s.store a 1 (.lit imm) (next+1)
  if [0x05, 0x0d, 0x25, 0x2d, 0x35, 0x3d].contains op ||
      (op == 0x81 && (code[p+1]?).any fun m => m / 64 == 3 && [0, 1, 4, 5, 6, 7].contains (m / 8 % 8)) then
    -- ADD, OR, AND, SUB, XOR and CMP of a register with sign-extended imm32.
    let (r, kind, at_) ← if op != 0x81 then
      let k := match op with
        | 0x05 => 0 | 0x0d => 1 | 0x25 => 4 | 0x2d => 5 | 0x35 => 6 | _ => 7
      some (0, k, p+1)
    else (code[p+1]?).map fun m => (m % 8 + 8 * (rex % 2), m / 8 % 8, p+2)
    let imm ← le32 code at_
    guard (r != 4)
    let bytes := if wide then 8 else 4
    let litVal := if wide then (if imm < 2^31 then imm else 2^64 - 2^32 + imm) else imm
    let sImm := signed imm 32
    let x := s.get r
    match kind with
    | 0 =>
      let v := if wide then x.offset sImm else (Term.add x (.lit imm)).low32
      return .go (at_+4) {s.put r v with flags := none}
    | 5 =>
      if wide then
        return .go (at_+4) ((s.put r (x.offset (-sImm))).subtracted ⟨8, x, .lit litVal, .eq⟩)
      return .go (at_+4) {s.put r (Term.sub x (.lit imm)).low32 with flags := none}
    | 7 =>
      return .go (at_+4) (s.subtracted ⟨bytes, x, .lit litVal, .eq⟩)
    | 4 =>
      let v := Term.band x (.lit litVal)
      return .go (at_+4) {s.put r v with flags := some ⟨bytes, v, .lit 0, .eq⟩}
    | _ =>
      let raw := if kind == 1 then Term.bor x (.lit litVal) else .bxor x (.lit litVal)
      let v := if wide then raw else raw.low32
      return .go (at_+4) {s.put r v with flags := some ⟨bytes, v, .lit 0, .eq⟩}
  if op == 0x83 then
    let (reg,operand,next) ← modrm base code (p+1) rex 1 s
    let imm ← code[next]?
    let bytes := if wide then 8 else 4
    match operand, reg % 8 with
    | .mem a, 7 =>
      -- CMP sign-extends imm8. Only a non-negative literal is read.
      guard (imm < 128)
      return ← s.probe a bytes imm (next+1)
    | .reg r, 7 =>
      -- Against a register a negative literal is read on whole words.
      guard (r != 4 && (imm < 128 || wide))
      let imm := if imm < 128 then imm else 2^64 - 256 + imm
      return .go (next+1) (s.subtracted ⟨bytes, s.get r, .lit imm, .eq⟩)
    | .reg r, 6 =>
      -- XOR with imm8, sign-extended.
      guard (r != 4)
      let mask := if imm < 128 then imm else (if wide then 2^64 else 2^32) - 256 + imm
      let v := Term.bxor (s.get r) (.lit mask)
      let v := if wide then v else v.low32
      return .go (next+1) {s.put r v with flags := some ⟨bytes, v, .lit 0, .eq⟩}
    | .reg r, 4 =>
      -- AND with imm8, which is sign-extended to the operand size.
      guard (r != 4)
      let mask := if imm < 128 then imm else (if wide then 2^64 else 2^32) - 256 + imm
      let v := Term.band (s.get r) (.lit mask)
      let v := if wide then v else v.low32
      return .go (next+1) {s.put r v with flags := some ⟨bytes, v, .lit 0, .eq⟩}
    | .reg r, 1 =>
      -- OR with sign-extended imm8.
      guard (r != 4)
      let mask := if imm < 128 then imm else (if wide then 2^64 else 2^32) - 256 + imm
      let v := Term.bor (s.get r) (.lit mask)
      let v := if wide then v else v.low32
      return .go (next+1) {s.put r v with flags := some ⟨bytes, v, .lit 0, .eq⟩}
    | .reg 4, 5 =>
      guard (wide && imm < 128 && imm % 8 == 0)
      return .go (next+1) {s with sp := s.sp - imm, flags := none}
    | .reg 4, 0 =>
      guard (wide && imm < 128 && imm % 8 == 0 && s.sp + imm ≤ 0)
      return .go (next+1) {s.raise (s.sp + imm) with flags := none}
    | .reg r, 0 =>
      -- ADD of sign-extended imm8 to a 64-bit or 32-bit register.
      guard (r != 4)
      let v := if wide then (s.get r).offset (signed imm 8)
        else (Term.add (s.get r) (.lit (if imm < 128 then imm else 2^32 - 256 + imm))).low32
      return .go (next+1) {s.put r v with flags := none}
    | .reg r, 5 =>
      -- SUB leaves the flags of comparing what the register held with the literal.
      if wide then
        let x := s.get r
        let litImm := if imm < 128 then imm else 2^64 - 256 + imm
        return .go (next+1) ((s.put r (x.offset (-signed imm 8))).subtracted ⟨8, x, .lit litImm, .eq⟩)
      let d := if imm < 128 then imm else 2^32 - 256 + imm
      return .go (next+1) {s.put r (Term.sub (s.get r) (.lit d)).low32 with flags := none}
    | .mem a, 0 =>
      guard (wide && imm < 128)
      return ← s.modify a (·.offset imm) (next+1)
    | .mem a, 5 =>
      guard (wide && imm < 128)
      return ← s.modify a (·.offset (-(imm : Int))) (next+1)
    | _, _ => none
  if !wide && [0x89, 0x8b, 0x01, 0x03, 0x09, 0x0b, 0x21, 0x23, 0x29, 0x2b].contains op then
    -- MOV, ADD, OR, AND and SUB r32,r32. The low half of the result
    -- depends on the low halves of the operands alone, and the high
    -- half of the destination is cleared.
    let (reg,operand,next) ← modrm base code (p+1) rex 0 s
    if let .mem a := operand then
      if op == 0x89 then
        let .frame _ := a | none
        guard (reg != 4)
        return ← s.store a 4 (s.get reg) next
      -- The same with the source a doubleword in memory. A store of a
      -- register's low half outside the frame is not followed.
      guard (reg != 4 && op % 4 == 3)
      return ← s.fetch a 4 (fun s y =>
        if op == 0x8b then s.put reg y else
        let x := s.get reg
        let v := (if op < 0x08 then Term.add x y else if op < 0x10 then .bor x y
          else if op < 0x28 then .band x y else .sub x y).low32
        let logical := 0x08 ≤ op && op < 0x28
        {s.put reg v with flags := if logical then some ⟨4, v, .lit 0, .eq⟩ else none}) next
    let .reg r := operand | none
    guard (r != 4 && reg != 4)
    let (dst, src) := if op % 4 < 2 then (r, reg) else (reg, r)
    let x := s.get dst
    let y := s.get src
    if op == 0x89 || op == 0x8b then return .go next (s.put dst y.low32)
    let v := (if op < 0x08 then Term.add x y else if op < 0x10 then .bor x y
      else if op < 0x28 then .band x y else .sub x y).low32
    -- OR and AND leave the flags of their result against zero. What
    -- ADD and SUB leave is not recorded.
    let logical := 0x08 ≤ op && op < 0x28
    return .go next {s.put dst v with
      flags := if logical then some ⟨4, v, .lit 0, .eq⟩ else none}
  if !wide && op == 0x8d then
    -- LEA r32 with an index register: the low half of the sum.
    let m ← code[p+1]?
    let sib ← code[p+2]?
    let index := sib / 8 % 8 + 8 * (rex / 2 % 2)
    guard (m / 64 < 2 && m % 8 == 4 && index != 4)
    let reg := m / 8 % 8 + 8 * (rex / 4 % 2)
    let b := sib % 8 + 8 * (rex % 2)
    guard (reg != 4 && b != 4 && !(m / 64 == 0 && sib % 8 == 5))
    let sum := Term.add (s.get b) ((s.get index).doubled (sib / 64))
    if m / 64 == 0 then return .go (p+3) (s.put reg sum.low32)
    return .go (p+4) (s.put reg (sum.offset (signed (← code[p+3]?) 8)).low32)
  if op == 0x0f && [0x10,0x11,0x12,0x13,0x16,0x17,0x28,0x29,0x54,0x56,0x57].contains ((code[p+1]?).getD 0) then
    return ← sse base code pc 0 s
  if op == 0x0f && (code[p+1]? == some 0xb6 || code[p+1]? == some 0xb7) then
    -- MOVZX r, r/m8 and r/m16 clear everything above the byte or halfword.
    let byteOp := code[p+1]? == some 0xb6
    let (reg,operand,next) ← modrm base code (p+2) rex 0 s
    guard (reg != 4)
    match operand with
    | .mem a => return ← s.load a (if byteOp then 1 else 2) reg next
    | .reg r =>
      if byteOp && rex == 0 && 4 ≤ r && r < 8 then
        -- AH, CH, DH and BH are bits 15..8 of RAX, RCX, RDX and RBX.
        return .go next (s.put reg (.band (.shr (s.get (r - 4)) 8) (.lit 255)))
      guard (r != 4)
      return .go next (s.put reg (.band (s.get r) (.lit (if byteOp then 255 else 65535))))
  if op == 0x0f && (code[p+1]?).any (· / 16 == 9) then
    -- SETcc r8 writes the low byte alone. It is read where the register
    -- holds zero, which makes the register the byte. Without REX the
    -- registers from 4 on are the second bytes of the first four.
    let cc ← code[p+1]?
    let (_,operand,next) ← modrm base code (p+2) rex 0 s
    let .reg r := operand | none
    guard (r != 4 && (rex != 0 || r < 4))
    let flag ← s.choice (cc % 16) (.lit 1) (.lit 0)
    if s.get r == .lit 0 then return .go next (s.put r flag)
    -- On a register that holds another word, the byte alone is the
    -- flag and the rest of the word stays.
    guard s.bytewise
    return .go next (s.put r (.bor (.band (s.get r) (.lit (2^64 - 256))) flag))
  if 0xb0 ≤ op && op < 0xb8 then
    -- MOV r8,imm8 replaces the low byte of a register and keeps the
    -- rest. Without REX the registers from 4 on are second bytes.
    let r := op - 0xb0 + 8 * (rex % 2)
    guard (r != 4 && (rex != 0 || r < 4))
    return .go (p+2) (s.put r (.bor (.band (s.get r) (.lit (2^64 - 256))) (.lit (← code[p+1]?))))
  if op == 0xc7 && !wide then
    -- MOV of a literal to a doubleword in memory.
    let (reg,operand,next) ← modrm base code (p+1) rex 4 s
    let .mem a := operand | none
    guard (reg % 8 == 0)
    return ← s.store a 4 (.lit (← le32 code next)) (next+4)
  if op == 0x0f then
    let cc ← code[p+1]?
    let (reg,operand,next) ← modrm base code (p+2) rex 0 s
    guard (reg != 4)
    let bytes := if wide then 8 else 4
    let wrap := if wide then id else Term.low32
    if cc == 0xaf then
      -- IMUL r,r/m keeps the low word (or low 32 bits, zero-extended) of the product.
      match operand with
      | .reg r =>
        guard (r != 4)
        return .go next {s.put reg (wrap (.mul (wrap (s.get reg)) (wrap (s.get r)))) with flags := none}
      | .mem a =>
        return ← s.fetch a bytes (fun s v =>
          {s.put reg (wrap (.mul (wrap (s.get reg)) v)) with flags := none}) next
    -- CMOVcc r,r/m.
    guard (cc / 16 == 4)
    match operand with
    | .reg r =>
      guard (r != 4)
      let v ← s.choice (cc % 16) (wrap (s.get r)) (wrap (s.get reg))
      return .go next (s.put reg v)
    | .mem a =>
      let _ ← s.choice (cc % 16) (.lit 0) (.lit 0)
      return ← s.fetch a bytes (fun s mval =>
        match s.choice (cc % 16) mval (wrap (s.get reg)) with
        | some v => s.put reg v
        | none => s) next
  -- Everything below has a 64-bit operand size.
  guard wide
  if op == 0xff then
    -- INC and DEC of a whole register or word.
    let (reg,operand,next) ← modrm base code (p+1) rex 0 s
    let d : Int ← match reg % 8 with
      | 0 => some 1
      | 1 => some (-1)
      | _ => none
    match operand with
    | .reg r =>
      guard (r != 4)
      return .go next {s.put r ((s.get r).offset d) with flags := none}
    | .mem a => return ← s.modify a (·.offset d) next
  if op == 0xc7 then
    let (reg,operand,next) ← modrm base code (p+1) rex 4 s
    guard (reg % 8 == 0)
    let imm ← le32 code next
    -- The literal is sign-extended.
    let v := Term.lit (if imm < 2^31 then imm else 2^64 - 2^32 + imm)
    match operand with
    | .mem a => return ← s.store a 8 v (next+4)
    | .reg r =>
      guard (r != 4)
      return .go (next+4) (s.put r v)
  let m ← code[p+1]?
  let sib := (code[p+2]?).getD 0
  let index := sib / 8 % 8 + 8 * (rex / 2 % 2)
  if op == 0x8d && m / 64 < 2 && m % 8 == 4 && index != 4 then
    -- LEA with an index register: base + index * 2^scale, with no
    -- displacement or an 8-bit one. It is arithmetic: nothing is read.
    let reg := m / 8 % 8 + 8 * (rex / 4 % 2)
    let b := sib % 8 + 8 * (rex % 2)
    guard (reg != 4 && b != 4)
    if m / 64 == 0 && sib % 8 == 5 then
      -- Without a displacement, base 5 means a 32-bit one and no base.
      let scaled := (s.get index).doubled (sib / 64)
      return .go (p+7) (s.put reg (scaled.offset (signed (← le32 code (p+3)) 32)))
    let sum := Term.add (s.get b) ((s.get index).doubled (sib / 64))
    if m / 64 == 0 then return .go (p+3) (s.put reg sum)
    return .go (p+4) (s.put reg (sum.offset (signed (← code[p+3]?) 8)))
  let (reg,operand,next) ← modrm base code (p+1) rex 0 s
  match op, operand with
  | 0x89, .reg r =>
    guard (r != 4 && reg != 4)
    return .go next (s.put r (s.get reg))
  | 0x89, .mem a =>
    guard (reg != 4)
    return ← s.store a 8 (s.get reg) next
  | 0x39, .reg r =>
    -- CMP r/m64,r64 compares the first operand with the second.
    guard (r != 4 && reg != 4)
    return .go next (s.subtracted ⟨8, s.get r, s.get reg, .eq⟩)
  | 0x3b, .reg r =>
    guard (r != 4 && reg != 4)
    return .go next (s.subtracted ⟨8, s.get reg, s.get r, .eq⟩)
  | 0x21, .reg r =>
    -- AND and OR of two registers, which leave the flags of their
    -- result against zero.
    guard (r != 4 && reg != 4)
    let v := Term.band (s.get r) (s.get reg)
    return .go next {s.put r v with flags := some ⟨8, v, .lit 0, .eq⟩}
  | 0x23, .reg r =>
    guard (r != 4 && reg != 4)
    let v := Term.band (s.get reg) (s.get r)
    return .go next {s.put reg v with flags := some ⟨8, v, .lit 0, .eq⟩}
  | 0x09, .reg r =>
    guard (r != 4 && reg != 4)
    let v := Term.bor (s.get r) (s.get reg)
    return .go next {s.put r v with flags := some ⟨8, v, .lit 0, .eq⟩}
  | 0x0b, .reg r =>
    guard (r != 4 && reg != 4)
    let v := Term.bor (s.get reg) (s.get r)
    return .go next {s.put reg v with flags := some ⟨8, v, .lit 0, .eq⟩}
  | 0x01, .reg r =>
    -- ADD and SUB of two registers, or of a register to a word.
    guard (r != 4 && reg != 4)
    return .go next {s.put r (.add (s.get r) (s.get reg)) with flags := none}
  | 0x19, .reg r =>
    -- SBB of a register with itself: all ones where the subtraction
    -- before it had a borrow, zero where it had none.
    guard (r == reg && r != 4)
    let t ← s.unsigned .lt
    return .go next {s.put r (.pick 8 t.rel t.a t.b (.lit (2^64-1)) (.lit 0)) with flags := none}
  | 0x29, .reg r =>
    guard (r != 4 && reg != 4)
    return .go next {s.put r (.sub (s.get r) (s.get reg)) with flags := none}
  | 0x03, .reg r =>
    guard (r != 4 && reg != 4)
    return .go next {s.put reg (.add (s.get reg) (s.get r)) with flags := none}
  | 0x2b, .reg r =>
    guard (r != 4 && reg != 4)
    return .go next {s.put reg (.sub (s.get reg) (s.get r)) with flags := none}
  | 0x31, .reg r =>
    guard (r != 4 && reg != 4)
    let v := if r == reg then Term.lit 0 else .bxor (s.get r) (s.get reg)
    return .go next {s.put r v with flags := some ⟨8, v, .lit 0, .eq⟩}
  | 0x33, .reg r =>
    guard (r != 4 && reg != 4)
    let v := if r == reg then Term.lit 0 else .bxor (s.get reg) (s.get r)
    return .go next {s.put reg v with flags := some ⟨8, v, .lit 0, .eq⟩}
  | 0x03, .mem a =>
    guard (reg != 4)
    return ← s.fetch a 8 (fun s v => {s.put reg (.add (s.get reg) v) with flags := none}) next
  | 0x2b, .mem a =>
    guard (reg != 4)
    return ← s.fetch a 8 (fun s v => {s.put reg (.sub (s.get reg) v) with flags := none}) next
  | 0x23, .mem a =>
    guard (reg != 4)
    return ← s.fetch a 8 (fun s y =>
      let v := Term.band (s.get reg) y
      {s.put reg v with flags := some ⟨8, v, .lit 0, .eq⟩}) next
  | 0x0b, .mem a =>
    guard (reg != 4)
    return ← s.fetch a 8 (fun s y =>
      let v := Term.bor (s.get reg) y
      {s.put reg v with flags := some ⟨8, v, .lit 0, .eq⟩}) next
  | 0x39, .mem a =>
    -- CMP of a word in memory with a register, and the reverse.
    guard (reg != 4)
    return ← s.weigh a (fun v => ⟨8, v, s.get reg, .eq⟩) next
  | 0x3b, .mem a =>
    guard (reg != 4)
    return ← s.weigh a (fun v => ⟨8, s.get reg, v, .eq⟩) next
  | 0x01, .mem a =>
    guard (reg != 4)
    return ← s.modify a (.add · (s.get reg)) next
  | 0x29, .mem a =>
    guard (reg != 4)
    return ← s.modify a (.sub · (s.get reg)) next
  | 0x8b, .reg r =>
    guard (r != 4 && reg != 4)
    return .go next (s.put reg (s.get r))
  | 0x8b, .mem a =>
    guard (reg != 4)
    return ← s.load a 8 reg next
  | 0x8d, .mem a =>
    guard (reg != 4)
    return .go next (s.put reg a)
  | _, _ => none

namespace Arm

/-- X19 to X29 survive a call and must survive this one. -/
def preserved : List Nat := [19,20,21,22,23,24,25,26,27,28,29]

def field (w lo bits : Nat) : Int := signed ((w >>> lo) % 2^bits) bits

/-- The immediate of AND, ORR, EOR and ANDS. The three fields choose an
    element of 2, 4, 8, 16, 32 or 64 bits that is `S+1` ones rotated
    right by `R`, and the element is repeated across the word. `none`
    for the fields that encode no immediate. -/
def bitmask (n immr imms : Nat) : Option Nat :=
  let key := n * 64 + (63 - imms % 64)
  let len := Nat.log2 key
  if key == 0 || len == 0 then none else
  let esize := 2 ^ len
  let s := imms % esize
  let r := immr % esize
  if s == esize - 1 then none else
  let ones := 2 ^ (s + 1) - 1
  let elem := ((ones >>> r) ||| (ones <<< (esize - r))) % 2 ^ esize
  some (elem * ((2 ^ 64 - 1) / (2 ^ esize - 1)))

/-- The AdvSIMD instructions that move whole words between memory, the
    general registers and the two halves of a vector register, and the
    operations on each half. V8 to V15 belong to the caller in part, and
    an instruction that writes one is refused. -/
def simd (w pc : Nat) (s : State) : Option Next := do
  let rd := w % 32
  let rn := (w >>> 5) % 32
  let rm := (w >>> 16) % 32
  let pc := pc+4
  let own (r : Nat) : Bool := !(8 ≤ r && r < 16)
  let address := if rn == 31 then Term.frame s.sp else s.get rn
  -- LDR and STR Qt with a scaled offset, LDUR and STUR Qt.
  let near : Option Int :=
    if w &&& 0xff800000 == 0x3d800000 then some (16 * ((w >>> 10) % 4096 : Nat))
    else if w &&& 0xffa00c00 == 0x3c800000 then some (field w 12 9) else none
  if let some d := near then
    let a := address.offset d
    if (w >>> 22) % 2 == 1 then
      guard (own rd)
      return ← s.fetch2 a (fun s x y => s.lane rd x y) pc
    let (x,y) ← s.lanes.lookup rd
    return ← s.store2 a x y pc
  -- The same for Dt. A load clears the high word.
  let near : Option Int :=
    if w &&& 0xff800000 == 0xfd000000 then some (8 * ((w >>> 10) % 4096 : Nat))
    else if w &&& 0xffa00c00 == 0xfc000000 then some (field w 12 9) else none
  if let some d := near then
    let a := address.offset d
    if (w >>> 22) % 2 == 1 then
      guard (own rd)
      return ← s.fetch a 8 (fun s x => s.lane rd x (.lit 0)) pc
    let (x,_) ← s.lanes.lookup rd
    return ← s.store a 8 x pc
  -- LD1R Vt.2D,[Xn].
  if w &&& 0xfffffc00 == 0x4d40cc00 then
    guard (own rd)
    return ← s.fetch address 8 (fun s x => s.lane rd x x) pc
  -- UMOV Xd,Vn.D[i], and FMOV Xd,Dn, which is the first half.
  if [0x4e083c00, 0x4e183c00, 0x9e660000].contains (w &&& 0xfffffc00) then
    guard (rd != 31)
    let (x,y) ← s.lanes.lookup rn
    return .go pc (s.put rd (if w &&& 0xfffffc00 == 0x4e183c00 then y else x))
  guard (own rd)
  -- MOVI Vd.2D,#imm64 (each bit of the 8-bit mask expands to a full 0xff byte).
  if w &&& 0xfff8fc00 == 0x6f00e400 then
    let mask8 := ((w >>> 16) % 8) * 32 + ((w >>> 5) % 32)
    let imm64 := (List.range 8).foldl
      (fun acc i => if (mask8 >>> i) % 2 == 1 then acc + 255 * 256^i else acc) 0
    return .go pc (s.lane rd (.lit imm64) (.lit imm64))
  -- FMOV Dd,Xn, DUP Vd.2D,Xn and INS Vd.D[i],Xn.
  let from_ := if rn == 31 then Term.lit 0 else s.get rn
  match w &&& 0xfffffc00 with
  | 0x9e670000 => return .go pc (s.lane rd from_ (.lit 0))
  | 0x4e080c00 => return .go pc (s.lane rd from_ from_)
  | 0x4e081c00 =>
    let (_,y) ← s.lanes.lookup rd
    return .go pc (s.lane rd from_ y)
  | 0x4e181c00 =>
    let (x,_) ← s.lanes.lookup rd
    return .go pc (s.lane rd x from_)
  | _ => pure ()
  let (x,y) ← s.lanes.lookup rn
  -- DUP Vd.2D,Vn.D[i], ADDP Dd,Vn.2D, INS Vd.D[i],Vn.D[j] and comparisons against #0.
  match w &&& 0xfffffc00 with
  | 0x4e080400 => return .go pc (s.lane rd x x)
  | 0x4e180400 => return .go pc (s.lane rd y y)
  | 0x5ef1b800 => return .go pc (s.lane rd (.add x y) (.lit 0))
  | 0x6e080400 =>
    let (_,v) ← s.lanes.lookup rd
    return .go pc (s.lane rd x v)
  | 0x6e084400 =>
    let (_,v) ← s.lanes.lookup rd
    return .go pc (s.lane rd y v)
  | 0x6e180400 =>
    let (u,_) ← s.lanes.lookup rd
    return .go pc (s.lane rd u x)
  | 0x6e184400 =>
    let (u,_) ← s.lanes.lookup rd
    return .go pc (s.lane rd u y)
  | 0x4ee08800 =>
    return .go pc (s.lane rd (.pick 8 .lt (.lit 0) x (.lit (2^64-1)) (.lit 0))
      (.pick 8 .lt (.lit 0) y (.lit (2^64-1)) (.lit 0)))
  | 0x6ee08800 =>
    return .go pc (s.lane rd (.pick 8 .le (.lit 0) x (.lit (2^64-1)) (.lit 0))
      (.pick 8 .le (.lit 0) y (.lit (2^64-1)) (.lit 0)))
  | 0x4ee09800 =>
    return .go pc (s.lane rd (.pick 8 .eq x (.lit 0) (.lit (2^64-1)) (.lit 0))
      (.pick 8 .eq y (.lit 0) (.lit (2^64-1)) (.lit 0)))
  | 0x6ee09800 =>
    return .go pc (s.lane rd (.pick 8 .le x (.lit 0) (.lit (2^64-1)) (.lit 0))
      (.pick 8 .le y (.lit 0) (.lit (2^64-1)) (.lit 0)))
  | 0x4ee0a800 =>
    return .go pc (s.lane rd (.pick 8 .lt x (.lit 0) (.lit (2^64-1)) (.lit 0))
      (.pick 8 .lt y (.lit 0) (.lit (2^64-1)) (.lit 0)))
  | _ => pure ()
  -- Immediate shifts on Vd.2D: USHR, SSHR, USRA, SSRA and SHL.
  let rsh := 128 - ((w >>> 16) % 128)
  let lsh := ((w >>> 16) % 128) - 64
  match w &&& 0xffc0fc00 with
  | 0x6f400400 =>
    let f (t : Term) : Term := if rsh ≥ 64 then .lit 0 else .shr t rsh
    return .go pc (s.lane rd (f x) (f y))
  | 0x4f400400 =>
    return .go pc (s.lane rd (x.ashr rsh) (y.ashr rsh))
  | 0x6f401400 =>
    let (dx, dy) ← s.lanes.lookup rd
    let f (t : Term) : Term := if rsh ≥ 64 then .lit 0 else .shr t rsh
    return .go pc (s.lane rd (.add dx (f x)) (.add dy (f y)))
  | 0x4f401400 =>
    let (dx, dy) ← s.lanes.lookup rd
    return .go pc (s.lane rd (.add dx (x.ashr rsh)) (.add dy (y.ashr rsh)))
  | 0x4f405400 =>
    return .go pc (s.lane rd (.shl x lsh) (.shl y lsh))
  | _ => pure ()
  let (u,v) ← s.lanes.lookup rm
  match w &&& 0xffe0fc00 with
  -- AND, ORR and EOR on 16 bytes. ORR of a register with itself is MOV.
  | 0x4e201c00 => return .go pc (s.lane rd (.band x u) (.band y v))
  | 0x4ea01c00 =>
    return .go pc (if rn == rm then s.lane rd x y else s.lane rd (.bor x u) (.bor y v))
  | 0x6e201c00 => return .go pc (s.lane rd (.bxor x u) (.bxor y v))
  -- BSL, BIT and BIF on 16 bytes.
  | 0x6e601c00 =>
    let (dx, dy) ← s.lanes.lookup rd
    return .go pc (s.lane rd (Term.bitSelect dx x u) (Term.bitSelect dy y v))
  | 0x6ea01c00 =>
    let (dx, dy) ← s.lanes.lookup rd
    return .go pc (s.lane rd (Term.bitSelect u x dx) (Term.bitSelect v y dy))
  | 0x6ee01c00 =>
    let (dx, dy) ← s.lanes.lookup rd
    return .go pc (s.lane rd (Term.bitSelect u dx x) (Term.bitSelect v dy y))
  -- CMGT, CMGE, CMHI, CMHS and CMEQ on Vd.2D.
  | 0x4ee03400 =>
    return .go pc (s.lane rd (.pick 8 .lt u x (.lit (2^64-1)) (.lit 0))
      (.pick 8 .lt v y (.lit (2^64-1)) (.lit 0)))
  | 0x4ee03c00 =>
    return .go pc (s.lane rd (.pick 8 .le u x (.lit (2^64-1)) (.lit 0))
      (.pick 8 .le v y (.lit (2^64-1)) (.lit 0)))
  | 0x6ee03400 =>
    return .go pc (s.lane rd (.pick 8 .lt u.flipped x.flipped (.lit (2^64-1)) (.lit 0))
      (.pick 8 .lt v.flipped y.flipped (.lit (2^64-1)) (.lit 0)))
  | 0x6ee03c00 =>
    return .go pc (s.lane rd (.pick 8 .le u.flipped x.flipped (.lit (2^64-1)) (.lit 0))
      (.pick 8 .le v.flipped y.flipped (.lit (2^64-1)) (.lit 0)))
  | 0x6ee08c00 =>
    return .go pc (s.lane rd (.pick 8 .eq x u (.lit (2^64-1)) (.lit 0))
      (.pick 8 .eq y v (.lit (2^64-1)) (.lit 0)))
  -- ADD, SUB, ZIP1, ZIP2 on two words, and EXT by eight bytes.
  | 0x4ee08400 => return .go pc (s.lane rd (.add x u) (.add y v))
  | 0x6ee08400 => return .go pc (s.lane rd (.sub x u) (.sub y v))
  | 0x4ec03800 => return .go pc (s.lane rd x u)
  | 0x4ec07800 => return .go pc (s.lane rd y v)
  | 0x6e004000 => return .go pc (s.lane rd y u)
  | _ => none

/-- A conditional branch: B.cond, CBZ and CBNZ, TBZ and TBNZ. The test,
    whether the branch is taken where the test holds, and the offset of
    its target in bytes. B.EQ and B.NE test equality. B.HS, B.LO, B.HI and
    B.LS test the unsigned order, which is the carry of a subtraction, and
    B.LO and B.LS are taken where it holds. B.GE, B.LT, B.GT and B.LE test
    the signed order of the compare (`Test.signedOrder`). CBZ and CBNZ
    compare a register with zero. TBZ and TBNZ test one bit of a
    register, the register under that bit's mask compared with zero, and
    TBZ is taken where the bit is clear. -/
def condBranch (w : Nat) (s : State) : Option (Test × Bool × Int) := do
  if w &&& 0xff000010 == 0x54000000 then
    let c ← s.flags
    let off := 4 * field w 5 19
    let cond := w % 16
    if cond == 0 then return (c, true, off)
    if cond == 1 then return (c, false, off)
    if cond == 2 || cond == 3 || cond == 8 || cond == 9 then
      let t ← s.unsigned (if cond < 4 then .lt else .le)
      return (t, cond == 3 || cond == 9, off)
    match cond with
    | 10 => return (← c.signedOrder .lt, false, off)
    | 11 => return (← c.signedOrder .lt, true, off)
    | 12 => return (← c.signedOrder .le, false, off)
    | 13 => return (← c.signedOrder .le, true, off)
    | _ => none
  if w &&& 0x7e000000 == 0x34000000 then
    guard (w % 32 != 31)
    return (s.compare (if w >>> 31 == 1 then 8 else 4) (s.get (w % 32)) 0,
      (w >>> 24) % 2 == 0, 4 * field w 5 19)
  if w &&& 0x7e000000 == 0x36000000 then
    guard (w % 32 != 31)
    let bit := (w >>> 31) * 32 + (w >>> 19) % 32
    return (⟨8, .band (s.get (w % 32)) (.lit (2^bit)), .lit 0, .eq⟩,
      (w >>> 24) % 2 == 0, 4 * field w 5 14)
  none

/-- Whether a word is an AdvSIMD instruction or a load or store of a
    vector register, but not one of a pair. -/
def vector (w : Nat) : Bool :=
  let k := (w >>> 25) % 16
  k == 7 || k == 15 ||
    ((k == 4 || k == 6 || k == 12 || k == 14) && (w >>> 26) % 2 == 1 && (w >>> 27) % 8 != 5)

/-- One AArch64 instruction at `pc`. Register 31 is the stack pointer
    where the encoding says so and is refused elsewhere. An address
    that is no multiple of four holds no instruction: fetching there
    faults, so nothing is read at it, however the reading got there. -/
def step (base : Nat) (noreturn quiet : List Int) (code : List Nat) (pc : Nat) (s : State) :
    Option Next := do
  guard ((base + pc) % 4 == 0)
  let w ← le32 code pc
  if vector w then return ← simd w pc s
  let rd := w % 32
  let rn := (w >>> 5) % 32
  if w == 0xd65f03c0 then
    -- RET through X30: return within a single window for `near` calls,
    -- or unwind `callStack` for separate helper windows.
    if let .image a := s.get 30 then
      return .go (← inside code (a - (base : Int))) s
    match s.callStack with
    | [] =>
      return .done (if s.sp == 0 && (30 :: preserved).all (fun r => s.get r == .arg r)
        then .ret (s.get 0) else .stuck pc)
    | cf :: rest =>
      let retVal := s.get 0
      guard (s.sp == 0 && !retVal.hasMarker &&
        (30 :: preserved).all (fun r => s.get r == .arg (cf.tag + r)))
      let regs := (0, retVal) ::
        cf.keptRegs ++
        ((List.range 18).map fun i => (i+1, Term.fresh (100000 + 64 * s.callSeq + i + 1))) ++
        [(30, Term.fresh (100000 + 64 * s.callSeq + 30))]
      return .jump cf.base cf.code cf.retPc
        {s with regs, sp := cf.sp, saved := cf.saved, frame := cf.frame, exposed := cf.exposed,
                flags := none, carry := none, lanes := [], tops := [], callSeq := s.callSeq + 1,
                callStack := rest}
  if w == 0xd503201f then return .go (pc+4) s
  if w >>> 26 == 0x25 then
    -- BL. X0 to X7 carry the arguments. SP is 16-byte aligned.
    let target : Int := ((base + pc : Nat) : Int) + 4 * signed (w % 2^26) 26
    if s.near.contains target then
      -- A call that is followed: X30 takes the address after it, and
      -- reading goes on in the callee. It makes no event.
      let there ← inside code (target - (base : Int))
      return .go there (s.put 30 (.image ((base + pc + 4 : Nat) : Int)))
    guard (s.sp % 16 == 0)
    let args := [0,1,2,3,4,5,6,7].map s.get
    if let some calleeCode := s.helpers.lookup target then
      let copied := List.range 19
      let copiedTerms := copied.map s.get
      guard (!s.exposed && !copiedTerms.any Term.hasFrame && !copiedTerms.any Term.hasMarker &&
        s.callStack.length < 4 && target ≥ 0)
      let sRaised := s.raise s.sp
      let tag := 500000 + s.callSeq * 64
      let cf : CallFrame := {
        base := base, code := code, retPc := pc + 4, sp := sRaised.sp,
        saved := sRaised.saved, frame := sRaised.frame, exposed := sRaised.exposed,
        tag := tag, keptRegs := preserved.map fun r => (r, s.get r)
      }
      let calleeRegs := (copied.map fun r => (r, s.get r)) ++
        ((30 :: preserved).map fun r => (r, .arg (tag + r)))
      return .jump target.toNat calleeCode 0
        {s with regs := calleeRegs, sp := 0, saved := [], frame := [], flags := none,
                carry := none, lanes := [], tops := [], callSeq := s.callSeq + 1,
                callStack := cf :: s.callStack}
    let escapes := args.any fun | .frame _ => true | _ => false
    let s := s.raise s.sp
    let e := Event.call target args (if escapes then s.frame else [])
    if noreturn.contains target then return .done (.step e .halt)
    let regs := (0, Term.result s.site) ::
      (preserved.map fun r => (r, s.get r)) ++
      ((List.range 18).map fun i => (i+1, Term.fresh (64 * s.site + i + 1))) ++
      [(30, Term.fresh (64 * s.site + 30))]
    -- As on x86-64: a routine that takes its arguments in registers,
    -- and that no address in this frame has reached, leaves the frame.
    let told := s.exposed || args.any Term.hasFrame
    let kept := if quiet.contains target && !told then s.frame else []
    return .emit e (pc+4)
      {s with regs, frame := kept, flags := none, site := s.site+1, exposed := told, lanes := [], tops := []}
  if w >>> 26 == 0x05 then
    let near : Int := (pc : Int) + 4 * signed (w % 2^26) 26
    if 0 ≤ near && near < code.length then return .go near.toNat s
    -- A branch out of the function is a tail call: the callee returns
    -- to this function's caller, so the frame has to be gone already.
    guard (s.callStack.isEmpty && s.sp == 0 && (30 :: preserved).all fun r => s.get r == .arg r)
    let target : Int := ((base : Nat) : Int) + near
    let args := [0,1,2,3,4,5,6,7].map s.get
    return .done (.step (.call target args [])
      (if noreturn.contains target then .halt else .ret (.result s.site)))
  if w &&& 0xff000010 == 0x54000000 then
    -- B.cond (`condBranch`).
    let (c, taken, off) ← condBranch w s
    let target ← inside code ((pc : Int) + off)
    return if taken then .fork c target (pc+4) s else .fork c (pc+4) target s
  if w &&& 0xff200000 == 0x8b000000 || w &&& 0xff200000 == 0xcb000000 then
    -- Shifted-register ADD and SUB Xd,Xn,Xm,{LSL|LSR|ASR} #amount.
    let rm := (w >>> 16) % 32
    let shift := (w >>> 22) % 4
    let amount := (w >>> 10) % 64
    guard (rd != 31 && rn != 31 && rm != 31 && shift < 3)
    let rx := s.get rm
    let m := if shift == 0 then
        if amount ≤ 3 then rx.doubled amount else .shl rx amount
      else if shift == 1 then .shr rx amount
      else rx.ashr amount
    let v := if w >>> 30 == 2 then Term.add (s.get rn) m else .sub (s.get rn) m
    return .go (pc+4) (s.put rd v)
  if w &&& 0xffe00000 == 0x8b200000 || w &&& 0xffe00000 == 0xcb200000 then
    -- Extended-register ADD and SUB Xd,Xn,Rm,{UXTB..SXTX} {#amount}.
    let rm := (w >>> 16) % 32
    let option := (w >>> 13) % 8
    let amount := (w >>> 10) % 8
    guard (rd != 31 && rn != 31 && amount ≤ 4)
    let raw := if rm == 31 then Term.lit 0 else s.get rm
    let ext := match option with
      | 0 => Term.band raw (.lit 0xff)
      | 1 => Term.band raw (.lit 0xffff)
      | 2 => raw.low32
      | 3 => raw
      | 4 => .plus (.bxor (.band raw (.lit 0xff)) (.lit 0x80)) (-0x80)
      | 5 => .plus (.bxor (.band raw (.lit 0xffff)) (.lit 0x8000)) (-0x8000)
      | 6 => raw.wide
      | _ => raw
    let scaled := if amount == 0 then ext else .shl ext amount
    let v := if w >>> 30 == 2 then Term.add (s.get rn) scaled else .sub (s.get rn) scaled
    return .go (pc+4) (s.put rd v)
  if w &&& 0xffe0fc00 == 0x8aa0fc00 then
    -- BIC Xd,Xn,Xn,ASR #63: Xn where it is not negative, zero where
    -- it is. The shifted operand is all ones exactly for a negative Xn.
    let rm := (w >>> 16) % 32
    guard (rd != 31 && rn != 31 && rm == rn)
    let x := s.get rn
    return .go (pc+4) (s.put rd (.pick 8 .lt x (.lit 0) (.lit 0) x))
  if w &&& 0x1f000000 == 0x0a000000 then
    -- Shifted-register AND, ORR, EOR, ANDS and their inverted-Xm forms BIC, ORN, EON, BICS.
    let rm := (w >>> 16) % 32
    let whole := w >>> 31 == 1
    let opc := (w >>> 29) % 4
    let shift := (w >>> 22) % 4
    let inv := (w >>> 21) % 2 == 1
    let amount := (w >>> 10) % 64
    guard (shift < 3 && (whole || amount < 32))
    let x := if rn == 31 then Term.lit 0 else s.get rn
    let y0 := if rm == 31 then Term.lit 0 else s.get rm
    let y1 := if whole then y0 else y0.low32
    let y2 := if amount == 0 then y1
      else if shift == 0 then (if whole then Term.shl y1 amount else (Term.shl y1 amount).low32)
      else if shift == 1 then Term.shr y1 amount
      else (if whole then y1.ashr amount else (y1.wide.ashr amount).low32)
    let y := if inv then .bxor y2 (.lit (if whole then 2^64 - 1 else 2^32 - 1)) else y2
    let v :=
      if rn == 31 then
        if opc == 1 || opc == 2 then y else .lit 0
      else if opc == 1 then Term.bor x y
      else if opc == 2 then .bxor x y
      else .band x y
    let v := if whole then v else v.low32
    if opc == 3 then
      let c : Test := ⟨if whole then 8 else 4, v, .lit 0, .eq⟩
      return .go (pc+4) (if rd == 31 then {s with flags := some c}
        else {s.put rd v with flags := some c})
    guard (rd != 31)
    return .go (pc+4) (s.put rd v)
  if w &&& 0xffe0fc00 == 0x9b407c00 then
    -- SMULH Xd,Xn,Xm: the high word of the signed product, as the
    -- reserved call `mulHigh`, whose result is named like a load's.
    let rm := (w >>> 16) % 32
    guard (rd != 31 && rn != 31 && rm != 31)
    return .emit (.call mulHigh [s.get rn, s.get rm] []) (pc+4)
      ({s with site := s.site+1}.put rd (.result s.site))
  if [0x9b000000, 0x9b200000, 0x9ba00000].contains (w &&& 0xffe00000) then
    -- MADD/MSUB Xd,Xn,Xm,Xa, and SMADDL/SMSUBL and UMADDL/UMSUBL Xd,Wn,Wm,Xa.
    let rm := (w >>> 16) % 32
    let ra := (w >>> 10) % 32
    let sub := (w >>> 15) % 2 == 1
    guard (rd != 31 && rn != 31 && rm != 31)
    let half := (w >>> 21) % 2 == 1
    let extend := if !half then id else if (w >>> 23) % 2 == 1 then Term.low32 else Term.wide
    let v := Term.mul (extend (s.get rn)) (extend (s.get rm))
    let out := if sub then Term.sub (if ra == 31 then .lit 0 else s.get ra) v
      else if ra == 31 then v else .add (s.get ra) v
    return .go (pc+4) (s.put rd out)
  if w &&& 0xffc0fc00 == 0xd340fc00 then
    -- LSR Xd,Xn,#n, which is UBFM with immr = n and imms = 63.
    guard (rd != 31 && rn != 31)
    return .go (pc+4) (s.put rd (.shr (s.get rn) ((w >>> 16) % 64)))
  if w &&& 0xffc0fc00 == 0x9340fc00 then
    -- ASR Xd,Xn,#n, which is SBFM with immr = n and imms = 63.
    guard (rd != 31 && rn != 31)
    return .go (pc+4) (s.put rd ((s.get rn).ashr ((w >>> 16) % 64)))
  if w &&& 0xffc00000 == 0xd3400000 || w &&& 0xffc00000 == 0x53000000 then
    -- General 64-bit and 32-bit UBFM (LSL, LSR, UBFX and UBFIZ).
    let whole := w >>> 31 == 1
    let size := if whole then 64 else 32
    let immr := (w >>> 16) % 64
    let imms := (w >>> 10) % 64
    guard (rd != 31 && rn != 31 && immr < size && imms < size)
    if whole && imms + 1 == immr && 61 ≤ immr then
      return .go (pc+4) (s.put rd ((s.get rn).doubled (64 - immr)))
    let src := if whole then s.get rn else (s.get rn).low32
    if imms ≥ immr then
      let width := imms - immr + 1
      let shifted := if immr == 0 then src else .shr src immr
      let res := if width == 64 then shifted else .band shifted (.lit (2^width - 1))
      return .go (pc+4) (s.put rd res)
    let masked := Term.band src (.lit (2^(imms + 1) - 1))
    let placed := Term.shl masked (size - immr)
    return .go (pc+4) (s.put rd (if whole then placed else placed.low32))
  if w &&& 0x3fe00800 == 0x1a800000 && w &&& 0xc0000400 != 0 then
    -- CSEL Xd,Xn,Xm: Xn where the recorded comparison holds as the
    -- condition says, Xm elsewhere. Register 31 is the zero register.
    -- CSINC, CSINV and CSNEG have Xm plus one, inverted and negated
    -- there, and are read on halves as well.
    let rm := (w >>> 16) % 32
    guard (rd != 31)
    let c ← s.flags
    let n := if rn == 31 then Term.lit 0 else s.get rn
    let m := if rm == 31 then Term.lit 0 else s.get rm
    let m := match (w >>> 30) % 2, (w >>> 10) % 2, m with
      | 0, 0, m => m
      | 0, _, .lit k => .lit ((k + 1) % 2^64)
      | 0, _, m => m.offset 1
      | _, 0, .lit k => .lit (2^64 - 1 - k % 2^64)
      | _, 0, m => .bxor m (.lit (2^64 - 1))
      | _, _, m => .sub (.lit 0) m
    let whole := w >>> 31 == 1
    let (n, m) := if whole then (n, m) else (n.low32, m.low32)
    let cond := (w >>> 12) % 16
    if cond == 0 then return .go (pc+4) (s.put rd (.pick c.bytes .eq c.a c.b n m))
    if cond == 1 then return .go (pc+4) (s.put rd (.pick c.bytes .eq c.a c.b m n))
    if cond == 2 || cond == 3 || cond == 8 || cond == 9 then
      -- HS, LO, HI and LS: the unsigned order, which is the carry of a
      -- subtraction. LO and LS choose Xn where it holds.
      let t ← s.unsigned (if cond < 4 then .lt else .le)
      return .go (pc+4) (s.put rd (if cond == 3 || cond == 9 then .pick 8 t.rel t.a t.b n m
        else .pick 8 t.rel t.a t.b m n))
    guard (c.bytes == 8)
    match cond with
    | 10 => return .go (pc+4) (s.put rd (.pick 8 .lt c.a c.b m n))
    | 11 => return .go (pc+4) (s.put rd (.pick 8 .lt c.a c.b n m))
    | 12 => return .go (pc+4) (s.put rd (.pick 8 .le c.a c.b m n))
    | 13 => return .go (pc+4) (s.put rd (.pick 8 .le c.a c.b n m))
    | _ => none
  if w &&& 0xffe0fc1f == 0xeb00001f then
    -- CMP Xn,Xm.
    let rm := (w >>> 16) % 32
    guard (rn != 31 && rm != 31)
    return .go (pc+4) (s.subtracted ⟨8, s.get rn, s.get rm, .eq⟩)
  if w >>> 22 == 0x2a6 then
    -- STP Xt1,Xt2,[SP,#imm]!: lower SP, then save the pair there.
    let rt2 := (w >>> 10) % 32
    guard (rn == 31 && rd != 31 && rt2 != 31 && rd != rt2)
    let o := s.sp + 8 * field w 15 7
    guard (o + 16 ≤ s.sp && o ≥ -4096 && o % 16 == 0)
    return .go (pc+4) {s with sp := o, saved := (o, s.get rd) :: (o+8, s.get rt2) :: s.saved}
  if w >>> 22 == 0x2a3 then
    -- LDP Xt1,Xt2,[SP],#imm: restore the pair at SP, then raise SP.
    let rt2 := (w >>> 10) % 32
    guard (rn == 31 && rd != 31 && rt2 != 31 && rd != rt2)
    let a ← s.saved.lookup s.sp
    let b ← s.saved.lookup (s.sp+8)
    let o := s.sp + 8 * field w 15 7
    guard (o ≥ s.sp + 16 && o ≤ 0 && o % 16 == 0)
    return .go (pc+4) (((s.put rd a).put rt2 b).raise o)
  if w &&& 0x7e000000 == 0x34000000 then
    -- CBZ and CBNZ (`condBranch`).
    let (c, taken, off) ← condBranch w s
    let target ← inside code ((pc : Int) + off)
    return if taken then .fork c target (pc+4) s else .fork c (pc+4) target s
  if w &&& 0x7e000000 == 0x36000000 then
    -- TBZ and TBNZ (`condBranch`).
    let (c, taken, off) ← condBranch w s
    let target ← inside code ((pc : Int) + off)
    return if taken then .fork c target (pc+4) s else .fork c (pc+4) target s
  if w &&& 0xbfc00000 == 0x11000000 then
    -- ADD and SUB Wd,Wn,#imm12: the low half of the sum or difference,
    -- with the upper half cleared.
    guard (rd != 31 && rn != 31)
    let imm := Term.lit ((w >>> 10) % 4096)
    let v := if (w >>> 30) % 2 == 1 then Term.sub (s.get rn) imm else .add (s.get rn) imm
    return .go (pc+4) (s.put rd v.low32)
  if w &&& 0xffe0f800 == 0x9ac02000 then
    -- LSLV and LSRV Xd,Xn,Xm: Xn shifted by the low six bits of Xm.
    -- Read where Xm shows a mask on those bits.
    let rm := (w >>> 16) % 32
    guard (rd != 31 && rn != 31 && rm != 31)
    let (a, m) ← (s.get rm).six
    return .go (pc+4) (s.put rd ((s.get rn).shiftBy a m ((w >>> 10) % 2 == 1)))
  if w &&& 0x7fc00000 == 0x71000000 && rd != 31 then
    -- SUBS Rd,Rn,#imm12: the difference, and the flags of comparing
    -- what Rn held with the literal, at the instruction's own width.
    guard (rn != 31)
    let whole := w >>> 31 == 1
    let imm := (w >>> 10) % 4096
    let x := s.get rn
    let c : Test := ⟨if whole then 8 else 4, x, .lit imm, .eq⟩
    let v := if whole then x.offset (-(imm : Int)) else (Term.sub x (.lit imm)).low32
    return .go (pc+4) ((s.put rd v).subtracted c)
  if w &&& 0x7fc0001f == 0x7100001f then
    -- CMP Rn,#imm12.
    guard (rn != 31)
    let c := s.compare (if w >>> 31 == 1 then 8 else 4) (s.get rn) ((w >>> 10) % 4096)
    return .go (pc+4) (s.subtracted c)
  if w &&& 0xffc0001f == 0xb100001f then
    -- CMN Xn,#imm12 leaves the flags of the comparison of Xn with
    -- -imm. With zero the carry is not a subtraction's.
    let imm := (w >>> 10) % 4096
    guard (rn != 31 && imm != 0)
    return .go (pc+4) (s.subtracted ⟨8, s.get rn, .lit (2^64 - imm), .eq⟩)
  if w &&& 0xffa0fc00 == 0xf8207800 then
    -- LDR and STR Xt,[Xn,Xm,LSL #3].
    let b := s.get rn
    let i := s.get ((w >>> 16) % 32)
    guard (rn != 31 && (w >>> 16) % 32 != 31 && !b.hasFrame && !i.hasFrame)
    let a := Term.add b (.shl i 3)
    if (w >>> 22) % 2 == 1 then
      guard (rd != 31)
      return ← s.load a 8 rd (pc+4)
    return ← s.store a 8 (if rd == 31 then .lit 0 else s.get rd) (pc+4)
  if w &&& 0x1f800000 == 0x12000000 then
    -- AND, ORR, EOR and ANDS with a bitmask immediate, on a whole word
    -- or on its low half. ANDS leaves the flags of its result against
    -- zero, and to the zero register it is TST.
    let whole := w >>> 31 == 1
    let n := (w >>> 22) % 2
    guard (whole || n == 0)
    let mask ← bitmask n ((w >>> 16) % 64) ((w >>> 10) % 64)
    let m := Term.lit (if whole then mask else mask % 2^32)
    let x := if rn == 31 then Term.lit 0 else s.get rn
    let opc := (w >>> 29) % 4
    let v := if opc == 1 then Term.bor x m else if opc == 2 then .bxor x m else .band x m
    let v := if whole then v else v.low32
    if opc == 3 then
      let c : Test := ⟨if whole then 8 else 4, v, .lit 0, .eq⟩
      return .go (pc+4) (if rd == 31 then {s with flags := some c}
        else {s.put rd v with flags := some c})
    -- Register 31 as the destination of the other three is SP.
    guard (rd != 31)
    return .go (pc+4) (s.put rd v)
  if w &&& 0xffe00000 == 0x0b000000 || w &&& 0xffe00000 == 0x4b000000 then
    -- ADD and SUB Wd,Wn,Wm, with Wm as it is or shifted left by up to
    -- three bits: the low half of the 64-bit result.
    let rm := (w >>> 16) % 32
    let amount := (w >>> 10) % 64
    guard (rd != 31 && rn != 31 && rm != 31 && amount ≤ 3)
    let m := (s.get rm).doubled amount
    let v := if w >>> 30 == 0 then Term.add (s.get rn) m else .sub (s.get rn) m
    return .go (pc+4) (s.put rd v.low32)
  if w &&& 0xbfc00000 == 0x91000000 then
    -- ADD and SUB Xd|SP,Xn|SP,#imm12.
    let imm : Int := ((w >>> 10) % 4096 : Nat)
    let d := if (w >>> 30) % 2 == 1 then -imm else imm
    let v := (if rn == 31 then Term.frame s.sp else s.get rn).offset d
    if rd == 31 then
      let .frame o := v | none
      guard (o ≤ 0 && o ≥ -4096 && o % 16 == 0)
      return .go (pc+4) (if o ≥ s.sp then s.raise o else {s with sp := o})
    return .go (pc+4) (s.put rd v)
  if w &&& 0xffe0ffe0 == 0xaa0003e0 then
    -- MOV Xd,Xm.
    let rm := (w >>> 16) % 32
    guard (rm != 31 && rd != 31)
    return .go (pc+4) (s.put rd (s.get rm))
  if w &&& 0x7fe00000 == 0x12800000 then
    -- MOVN with no shift: the complement of the literal, in a whole
    -- word to X and in the low half to W.
    guard (rd != 31)
    let top := if w >>> 31 == 1 then 2^64 else 2^32
    return .go (pc+4) (s.put rd (.lit (top - 1 - (w >>> 5) % 65536)))
  if w &&& 0x7f800000 == 0x72800000 then
    -- MOVK: sixteen bits of the register replaced, the others kept. To
    -- W the upper half is cleared as well.
    let whole := w >>> 31 == 1
    let shift := 16 * ((w >>> 21) % 4)
    guard (rd != 31 && (whole || shift < 32))
    let imm := ((w >>> 5) % 65536) <<< shift
    let keep := (if whole then 2^64 else 2^32) - 1 - (65535 <<< shift)
    let v := match s.get rd with
      | .lit n => Term.lit (n % 2^64 &&& keep ||| imm)
      | x => .bor (.band x (.lit keep)) (.lit imm)
    return .go (pc+4) (s.put rd v)
  if w &&& 0x9f200000 == 0x8a000000 && (w >>> 29) % 4 != 3 && (w >>> 22) % 4 < 2 then
    -- AND, ORR and EOR Xd,Xn,Xm with Xm shifted left or right by a
    -- constant. Register 31 is the zero register.
    let rm := (w >>> 16) % 32
    let amount := (w >>> 10) % 64
    guard (rd != 31)
    let x := if rn == 31 then Term.lit 0 else s.get rn
    let y := if rm == 31 then Term.lit 0 else s.get rm
    let y := if amount == 0 then y else if (w >>> 22) % 4 == 1 then .shr y amount else .shl y amount
    let opc := (w >>> 29) % 4
    return .go (pc+4) (s.put rd (if opc == 1 then .bor x y else if opc == 2 then .bxor x y else .band x y))
  if w &&& 0xffc00000 == 0xb3400000 then
    -- BFM: a field of Xn replaces a field of Xd, and the other bits of
    -- Xd stay. BFXIL takes bits of Xn down to bit 0, and BFI takes its
    -- low bits up. Register 31 is the zero register.
    let immr := (w >>> 16) % 64
    let imms := (w >>> 10) % 64
    guard (rd != 31)
    let x := if rn == 31 then Term.lit 0 else s.get rn
    let down := imms ≥ immr
    let ones := 2^(if down then imms-immr+1 else imms+1) - 1
    let to := if down then 0 else 64-immr
    let field := Term.band (if down && immr != 0 then .shr x immr else x) (.lit ones)
    let kept := Term.band (s.get rd) (.lit (2^64-1 - ones <<< to))
    return .go (pc+4) (s.put rd (.bor kept (if to == 0 then field else .shl field to)))
  if w &&& 0x7fe00000 == 0x52800000 then
    -- MOVZ with no shift, to W or X. Either clears the rest.
    guard (rd != 31)
    return .go (pc+4) (s.put rd (.lit ((w >>> 5) % 65536)))
  if w &&& 0x9f000000 == 0x90000000 then
    -- ADRP.
    guard (rd != 31)
    let off := ((w >>> 5) % 524288) * 4 + (w >>> 29) % 4
    let page : Int := (((base + pc) / 4096 * 4096 : Nat) : Int)
    return .go (pc+4) (s.put rd (.image (page + 4096 * signed off 21)))
  if w &&& 0xff800000 == 0xad000000 then
    -- STP and LDP Qt1,Qt2,[Xn|SP,#imm]: four words, the lowest first.
    let rt2 := (w >>> 10) % 32
    let baseAddr := if rn == 31 then Term.frame s.sp else s.get rn
    let a := baseAddr.offset (16 * field w 15 7)
    if (w >>> 22) % 2 == 1 then
      guard (rd != rt2 && [rd,rt2].all fun r => r < 8 || 16 ≤ r)
      return ← s.fetchQuad true a (fun s (x,y,u,v) => (s.lane rd x y).lane rt2 u v) (pc+4)
    let (x,y) ← s.lanes.lookup rd
    let (u,v) ← s.lanes.lookup rt2
    return ← s.storeQuad true a (x,y,u,v) (pc+4)
  if w &&& 0xff800000 == 0xa9000000 && rn != 31 then
    -- STP and LDP Xt1,Xt2,[Xn,#imm]: two words through a register, the
    -- first at the lower address. The stack is not reached this way.
    let rt2 := (w >>> 10) % 32
    guard (rd != 31 && rt2 != 31)
    let pair : Option Next :=
      match (s.get rn).offset (8 * field w 15 7) with
      | .frame _ => none
      | a =>
        if (w >>> 22) % 2 == 1 then
          -- Both addresses come from the base as it was, so a load into
          -- the base register itself is followed: this form has no
          -- writeback. Loading one register twice is not defined.
          if rd != rt2 then
            let s' := {s with site := s.site+2,
                              widths := (s.site+1,8) :: (s.site,8) :: s.widths}
            some (.emit2 (.load a 8) (.load (a.offset 8) 8) (pc+4)
              ((s'.put rd (.read s.site)).put rt2 (.read (s.site+1))))
          else none
        else
          some (.emit2 (.store a 8 (s.get rd)) (.store (a.offset 8) 8 (s.get rt2)) (pc+4)
            {s with site := s.site+2})
    return ← pair
  if w &&& 0xff800000 == 0xa9000000 then
    -- STP and LDP Xt1,Xt2,[SP,#imm]: the registers this function saves,
    -- or a pair of local spill words in the frame.
    let rt2 := (w >>> 10) % 32
    guard (rn == 31)
    let o := s.sp + 8 * field w 15 7
    if (w >>> 22) % 2 == 1 then
      guard (rd != 31 && rt2 != 31 && rd != rt2)
      if let (some a, some b) := (s.saved.lookup o, s.saved.lookup (o+8)) then
        return .go (pc+4) ((s.put rd a).put rt2 b)
      return ← s.fetch2 (.frame o) (fun s a b => (s.put rd a).put rt2 b) (pc+4)
    let entryArg (r : Nat) : Term :=
      match s.callStack with
      | [] => .arg r
      | cf :: _ => .arg (cf.tag + r)
    if rd != 31 && rt2 != 31 && rd != rt2 &&
        (30 :: preserved).contains rd && (30 :: preserved).contains rt2 &&
        s.get rd == entryArg rd && s.get rt2 == entryArg rt2 then
      guard (o ≥ s.sp && o + 16 ≤ 0)
      guard (s.frame.all fun e => o + 16 ≤ e.1 || e.1 + e.2.1 ≤ o)
      let rest := s.saved.filter fun e => e.1 != o && e.1 != o+8
      return .go (pc+4) {s with saved := (o, s.get rd) :: (o+8, s.get rt2) :: rest}
    let v1 := if rd == 31 then .lit 0 else s.get rd
    let v2 := if rt2 == 31 then .lit 0 else s.get rt2
    return ← s.store2 (.frame o) v1 v2 (pc+4)
  if w &&& 0x3f000000 == 0x39000000 then
    -- LDRB, LDR, STRB and STR with an unsigned scaled offset.
    let size := w >>> 30
    let opc := (w >>> 22) % 4
    guard ((size == 0 || size == 2 || size == 3) && opc ≤ 1)
    let bytes := 2^size
    let d : Int := (((w >>> 10) % 4096) * bytes : Nat)
    let a := (if rn == 31 then Term.frame s.sp else s.get rn).offset d
    if opc == 1 then
      guard (rd != 31)
      return ← s.load a bytes rd (pc+4)
    -- Register 31 as the source of a store is the zero register.
    return ← s.store a bytes (if rd == 31 then .lit 0 else s.get rd) (pc+4)
  if w &&& 0x3f200c00 == 0x38000000 then
    -- LDURB, LDUR, STURB and STUR: the same accesses at a signed,
    -- unscaled offset of nine bits, as a field four bytes past a tag is.
    let size := w >>> 30
    let opc := (w >>> 22) % 4
    guard ((size == 0 || size == 2 || size == 3) && opc ≤ 1)
    let bytes := 2^size
    let a := (if rn == 31 then Term.frame s.sp else s.get rn).offset (field w 12 9)
    if opc == 1 then
      guard (rd != 31)
      return ← s.load a bytes rd (pc+4)
    return ← s.store a bytes (if rd == 31 then .lit 0 else s.get rd) (pc+4)
  none

end Arm

def explore (stepFn : Nat → List Nat → Nat → State → Option Next) :
    Nat → List Nat → Nat → Nat → State → Tree
  | _, _, 0, pc, _ => .stuck pc
  | curBase, curCode, fuel+1, pc, s =>
    match stepFn curBase curCode pc s with
    | none => .stuck pc
    | some (.go pc' s') => explore stepFn curBase curCode fuel pc' s'
    | some (.jump base' code' pc' s') => explore stepFn base' code' fuel pc' s'
    | some (.emit e pc' s') =>
      if e.hasMarker then .stuck pc
      else .step e (explore stepFn curBase curCode fuel pc' s')
    | some (.emit2 e1 e2 pc' s') =>
      if e1.hasMarker || e2.hasMarker then .stuck pc
      else .step e1 (.step e2 (explore stepFn curBase curCode fuel pc' s'))
    | some (.emits es pc' s') =>
      if es.any Event.hasMarker then .stuck pc
      else es.foldr .step (explore stepFn curBase curCode fuel pc' s')
    | some (.fork c yes no s') =>
      if c.hasMarker then .stuck pc
      else
        -- Each side goes on knowing how the test came out.
        .branch c (explore stepFn curBase curCode fuel yes {s' with facts := (c, true) :: s'.facts})
          (explore stepFn curBase curCode fuel no {s' with facts := (c, false) :: s'.facts})
    | some (.done t) => if t.hasMarker then .stuck pc else t

/-- The tree of the code at `base` on System V x86-64. A call to one of
    `noreturn` ends its path. -/
def readSysV (base : Nat) (noreturn : List Int) (code : List Nat) : Tree :=
  explore (fun b c => step b noreturn [] c) base code 256 0 {}

/-- The same on AArch64. -/
def readARM (base : Nat) (noreturn : List Int) (code : List Nat) : Tree :=
  explore (fun b c => Arm.step b noreturn [] c) base code 256 0 {}

/-- The tree of the function at `start` within the code at `base` on
    System V x86-64, where a direct call to one of `near`, functions of
    the same code, is followed into the callee and back, and a load
    from one of `tables`, read-only data of the image, at an index the
    path bounds is the word there. Neither makes an event, so the tree
    is of the functions together with the data they read. -/
def readSysVNear (base : Nat) (near : List Int) (tables : List (Int × Nat × Nat))
    (code : List Nat) (start : Nat) : Tree :=
  explore (fun b c => step b [] [] c) base code 512 start {near, tables}

/-- The same on AArch64. -/
def readARMNear (base : Nat) (near : List Int) (tables : List (Int × Nat × Nat))
    (code : List Nat) (start : Nat) : Tree :=
  explore (fun b c => Arm.step b [] [] c) base code 512 start {near, tables}

/-- The tree of the code at `base` on System V x86-64, where the
    routines in `quiet` are known to take their arguments in
    registers. Across a call to one of them the frame keeps what it
    held, unless an address in the frame has been handed to a call or
    stored to memory. That is the calling convention, and it is taken
    on trust with the rest of this reading. -/
def followSysV (base : Nat) (noreturn quiet : List Int) (code : List Nat) : Tree :=
  explore (fun b c => step b noreturn quiet c) base code 256 0 {}

/-- The same on AArch64. -/
def followARM (base : Nat) (noreturn quiet : List Int) (code : List Nat) : Tree :=
  explore (fun b c => Arm.step b noreturn quiet c) base code 256 0 {}

/-- System V x86-64 reader supplied with verified immutable `rodata` words
    and verified intra-image private helper windows. -/
def followSysVExt (base : Nat) (noreturn quiet : List Int)
    (rodata : List (Int × Nat)) (helpers : List (Int × List Nat))
    (code : List Nat) : Tree :=
  explore (fun b c => step b noreturn quiet c) base code 1024 0 {rodata, helpers}

/-- AArch64 reader supplied with verified immutable `rodata` words
    and verified intra-image private helper windows. -/
def followARMExt (base : Nat) (noreturn quiet : List Int)
    (rodata : List (Int × Nat)) (helpers : List (Int × List Nat))
    (code : List Nat) : Tree :=
  explore (fun b c => Arm.step b noreturn quiet c) base code 1024 0 {rodata, helpers}

/-- `followSysV` where SETcc is read on any register, for a function
    that returns a flag in a byte: only the low byte of what it returns
    is the flag, and `Tree.low8` is the tree a reader then looks at. -/
def followSysVBytes (base : Nat) (noreturn quiet : List Int) (code : List Nat) : Tree :=
  explore (fun b c => step b noreturn quiet c) base code 256 0 {bytewise := true}

end HaleTrace
