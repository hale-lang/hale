/- The linked routines a command over constructor values calls: the
   functions the compiler emitted for the source, and the copies it
   emitted for their types. Each is read as a tree of events with the
   shared native readers, `HaleTrace.step` and `HaleTrace.Arm.step`,
   one instruction at a time. This file adds the control flow inside a
   window, the instructions those readers leave out, and the execution
   of a tree against the arenas of `HaleCommand.Heap`.

   Execution is call by call and concrete. It says what one closed
   command does. It is no statement about a routine on other inputs. -/
namespace HaleProgram
open HaleTrace

/-- A function's bytes as one little-endian number, and the immutable
    data its jump tables may lie in, as (address, size, bytes). -/
structure Code where
  base : Nat
  size : Nat
  bytes : Nat
  data : List (Nat × Nat × Nat) := []

def Code.slice (c : Code) (pc n : Nat) : List Nat :=
  (List.range (min n (c.size-pc))).map fun i => (c.bytes >>> (8*(pc+i))) % 256

def Code.near (c : Code) (t : Int) : Option Nat :=
  if 0 ≤ t && t < c.size then some t.toNat else none

def Code.datum (c : Code) (p n : Nat) : Option Nat := do
  let (a,_,v) ← c.data.find? fun d => d.1 ≤ p && p+n ≤ d.1+d.2.1
  return (v >>> (8*(p-a))) % 2^(8*n)

inductive Move where
  /-- What a shared reader did, with positions relative to `pc`. -/
  | next (n : Next)
  | goto (pc : Nat) (s : State)
  | fork (c : Test) (yes no : Nat) (s : State)
  | table (rows : List (Test × Nat)) (s : State)
  /-- Several events of one instruction, then `pc`. -/
  | all (events : List Event) (pc : Nat) (s : State)
  | cut (c : Test) (events : List Event) (yes no : Nat) (s : State)

/-- Arithmetic a term has no form for. It is written as a call of a
    negative address, which no linked code has, so its result is named
    by its place on the path as a loaded value is. -/
inductive Op where
  | and | or | xor | shl | shr | sar | mulHigh | umulHigh | div | rem
  -- The low `n` bytes.
  | low (n : Nat)
  deriving DecidableEq

def Op.number : Op → Nat
  | .and => 1 | .or => 2 | .xor => 3 | .shl => 4 | .shr => 5 | .sar => 6
  | .mulHigh => 7 | .umulHigh => 8 | .div => 9 | .rem => 10
  | .low n => 16+n

def Op.decode (n : Nat) : Option Op :=
  if n > 16 && n ≤ 24 then some (.low (n-16))
  else [Op.and,.or,.xor,.shl,.shr,.sar,.mulHigh,.umulHigh,.div,.rem][n-1]?

/-- A shift takes its count modulo 64. A division by zero and the one
    that overflows have no result. -/
def Op.eval (o : Op) (x y : Nat) : Option Nat :=
  let u (d : Int) : Nat := (d % (2^64 : Int)).toNat
  let sx := signed x 64
  let sy := signed y 64
  match o with
  | .and => some (x &&& y)
  | .or => some (x ||| y)
  | .xor => some (x ^^^ y)
  | .shl => some (x <<< (y%64) % 2^64)
  | .shr => some (x >>> (y%64))
  | .sar => some (u (sx / (2^(y%64) : Nat)))
  | .mulHigh => some (u (sx*sy / (2^64 : Nat)))
  | .umulHigh => some (x*y / 2^64)
  | .div => if y == 0 || (sy == -1 && sx == -(2^63)) then none else some (u (sx.tdiv sy))
  | .rem => if y == 0 || (sy == -1 && sx == -(2^63)) then none else some (u (sx.tmod sy))
  | .low n => some (x % 2^(8*n))

/-- Compute, and name the result. A result below 2^32 is known small. -/
def work (s : State) (o : Op) (a b : Term) : Event × Term × State :=
  let n := match o with | .low n => n | _ => 8
  (.call (-(o.number : Int)) [a,b] [],.result s.site,
    {s with site := s.site+1, widths := (s.site,n) :: s.widths})

/-- A register whose low byte is `bit` and whose other bits are not
    known. As a word it has no value. `lowByte` is for the
    instructions that read only that byte. The readers number the
    words they do not know far below 2^40. -/
def onlyByte (bit : Nat) : Term := .fresh (2^40+bit)

def lowByte : Term → Term
  | .fresh n => if n ≥ 2^40 then .lit (n-2^40) else .fresh n
  | .pick n rel a b t f => .pick n rel a b (lowByte t) (lowByte f)
  | t => t

/-- Vector register `v` is a pair of words, kept as registers of its
    own. A call and a loop forget them: a lane nothing has written is
    an argument number no call and no loop gives a value. -/
def lane (v i : Nat) : Nat := 10000+2*v+i

/-- Clear the written lanes of every YMM register from `first` on. A lane
    that was never written stays without a value. -/
def clearLanes (s : State) (first : Nat) : State :=
  {s with regs := s.regs.map fun (r,t) =>
    if r ≥ 10000 && (r-10000)%8 ≥ first then (r,.lit 0) else (r,t)}

/-- A step of the shared readers, unless it names a vector register
    there. They keep those in `State.lanes` and `State.tops` and the rules
    here keep them in `State.regs`, so a program that used both could read a word that
    the other had replaced. -/
def scalar (n : Option Next) : Option Next :=
  let plain (s : State) := s.lanes.isEmpty && s.tops.isEmpty
  match n with
  | some (.go _ s) | some (.jump _ _ _ s) | some (.emit _ _ s) | some (.emit2 _ _ _ s)
  | some (.emits _ _ s) | some (.fork _ _ _ s) => if plain s then n else none
  | n => n

/-- One of the words a wider load or store moves. -/
def lift (n : Option Next) : Option (List Event × State) :=
  match n with
  | some (.go _ s) => some ([],s)
  | some (.emit e _ s) => some ([e],s)
  | _ => none

def Code.load (c : Code) (s : State) (a : Term) (bytes r : Nat) : Option (List Event × State) :=
  match a with
  | .image p => do
    guard (p ≥ 0)
    return ([],s.put r (.lit (← c.datum p.toNat bytes)))
  | a => lift (s.load a bytes r 0)

def Code.loadLanes (c : Code) (a : Term) (n v next : Nat) (s : State) : Option Move := do
  let mut state := s
  let mut events := []
  for i in List.range n do
    let (e,t) ← c.load state (a.offset (8*i)) 8 (lane v i)
    state := t
    events := events ++ e
  return .all events next state

def storeLanes (a : Term) (n v next : Nat) (s : State) : Option Move := do
  let mut state := s
  let mut events := []
  for i in List.range n do
    let (e,t) ← lift (state.store (a.offset (8*i)) 8 (state.get (lane v i)) 0)
    state := t
    events := events ++ e
  return .all events next state

def word (d : Int) : Nat := (d % (2^64 : Int)).toNat

/-- A term whose upper 32 bits are known to be zero. -/
def small (s : State) : Term → Bool
  | .lit n => n < 2^32
  | .read site => (s.widths.lookup site).any (· ≤ 4)
  | .result site => (s.widths.lookup site).any (· ≤ 4)
  | .pick _ _ _ _ a b => small s a && small s b
  -- A mask by a literal below 2^32 clears the upper half whatever it
  -- masks. The other bit operations keep it clear where both sides
  -- have it clear, and a right shift where its operand does.
  | .band a b => (match b with | .lit n => n < 2^32 | _ => false) || (small s a && small s b)
  | .bor a b | .bxor a b => small s a && small s b
  | .shr a _ => small s a
  | _ => false

/-- The sign extension of a term `small` accepts. -/
def extend : Term → Term
  | .lit n => .lit (word (signed n 32))
  | x => .pick 8 .lt x (.lit (2^31)) x (.plus x (-(2^32)))

inductive Order where
  | eq | lt | le | below | most
  -- The sign of the difference, read only against zero.
  | negative
  deriving BEq

/-- The recorded comparison under another relation. Unsigned order is
    signed order after moving both words by 2^63. A 32-bit comparison
    is widened, which needs both operands to be `small`. -/
def compare (s : State) (o : Order) : Option Test := do
  let c ← s.flags
  if o == .eq then return {c with rel := .eq}
  if o == .negative then
    guard (c.b == .lit 0)
    -- The sign of a byte. The record can hold the whole register, since
    -- equality at one byte reads only the low one.
    if c.bytes == 1 then return ⟨8,.lit 127,.band c.a (.lit 255),.lt⟩
  let rel := if o == .lt || o == .below || o == .negative then Rel.lt else Rel.le
  let unsigned := o == .below || o == .most
  if c.bytes == 8 then
    if !unsigned then return ⟨8,c.a,c.b,rel⟩
    return ⟨8,.add c.a (.lit (2^63)),.add c.b (.lit (2^63)),rel⟩
  guard (c.bytes == 4 && small s c.a && small s c.b)
  return if unsigned then ⟨8,c.a,c.b,rel⟩ else ⟨8,extend c.a,extend c.b,rel⟩

/-- Loads of a table indexed by `i`, as the choice among its entries.
    An index past the data is not followed. -/
def Code.lookup (c : Code) (at_ stride : Nat) (sign : Bool) (i : Term) (site : Nat) : Option Term := do
  let first ← c.datum at_ stride
  let entry (v : Nat) := Term.lit (if sign then word (signed v (8*stride)) else v)
  let rows := (List.range 64).filterMap fun k => (c.datum (at_+stride*k) stride).map (k,entry ·)
  guard (first < 2^64)
  return rows.foldr (fun r rest => .pick 8 .eq i (.lit r.1) r.2 rest) (.fresh (64*site+63))

/-- The places a computed jump can go, each with the test that picks it. -/
def places : Term → List (Option Test × Int)
  | .lit n => [(none,signed n 64)]
  | .image a => [(none,a)]
  | .plus b d => (places b).map fun r => (r.1,r.2+d)
  | .pick bytes rel a b (.lit v) rest => (some ⟨bytes,a,b,rel⟩,signed v 64) :: places rest
  | .add a b =>
    match places a, places b with
    | [(none,x)], ys => ys.map fun r => (r.1,x+r.2)
    | xs, [(none,y)] => xs.map fun r => (r.1,r.2+y)
    | xs, ys => (xs.zip ys).filterMap fun (x,y) => if x.1 == y.1 then some (x.1,x.2+y.2) else none
  | _ => []

def Code.jump (c : Code) (t : Term) (s : State) : Option Move := do
  match places t with
  | [(none,a)] => return .goto (← c.near (a - c.base)) s
  | rows =>
    let rows := rows.filterMap fun r => do return (← r.1, ← c.near (r.2 - c.base))
    guard (!rows.isEmpty)
    return .table rows s

/-- A load that also changes the value it leaves in the register. -/
def loadAs (s : State) (a : Term) (bytes r pc : Nat) (f : Term → Term) : Option Move :=
  match a with
  | .frame _ => none
  | a => some (.next (.emit (.load a bytes) pc
      ({s with site := s.site+1, widths := (s.site,bytes) :: s.widths, flags := none}.put r (f (.read s.site)))))

/-- A store of the low bytes of a word, outside the frame. -/
def storeLow (s : State) (a : Term) (bytes : Nat) (v : Term) (next : Nat) : Option Move :=
  match a with
  | .frame _ => none
  | a => if v.hasFrame then none else
    some (.next (.emit (.store a bytes (.band v (.lit (2^(8*bytes)-1)))) next {s with site := s.site+1}))

/-- A register or a slot of the frame, as the value an operand names. -/
def named (s : State) (o : Operand) (bytes : Nat) : Option Term :=
  match o with
  | .reg r => if r == 4 then none else some (s.get r)
  | .mem (.frame a) => do
    let (n,v) ← s.frame.lookup a
    guard (n == bytes)
    return v
  | _ => none

/-- The words of a call that do not fit in registers, in their order.
    A routine finds them above its return address, or at its first stack
    pointer on AArch64, under these names. They are its caller's
    slots, and the readers refuse a store there, so the caller
    finds them unchanged. -/
def onStack (i : Nat) : Term := .arg (500+i)
def stackArguments : Nat := 8

/-- The entry state of a routine: its stack arguments are in place. -/
def entered (first : Int) : State :=
  {frame := (List.range stackArguments).map fun (i : Nat) => (first+8*(i : Int),8,onStack i)}

/-- A call that lists its first `keep` words, `more` and the words at
    the stack pointer. A word that is not known is listed without a
    value, and one that is an address in the frame is not followed. -/
def passing (s : State) (keep : Nat) (more : List Term) (n : Option Next) : Option Next := do
  -- A register that a call preserves and that was pushed as an argument
  -- is among the saved ones.
  let slot (i : Nat) := match s.frame.lookup (s.sp+8*(i : Int)) with
    | some (8,v) => some v
    | _ => s.saved.lookup (s.sp+8*(i : Int))
  -- What lies past the last known word is left out.
  let count := (List.range stackArguments).foldl (fun n i => if (slot i).isSome then i+1 else n) 0
  let words := more ++ (List.range count).map fun i => (slot i).getD (.fresh (64*s.site+40+i))
  match n with
  | some (.emit (.call t args passed) p next) =>
    guard (!words.any Term.hasFrame)
    return .emit (.call t (args.take keep ++ words) passed) p next
  | n => n

/-- The one of the targets that is `t`. A reader asks for no other, and
    the kernel compares naturals faster than integers. -/
def only : List Int → Nat → List Int
  | .ofNat n :: rest, t => match Nat.beq n t with
    | true => [.ofNat n]
    | false => only rest t
  | _, _ => []

def offset (p : Nat) (d : Int) : Nat := ((p : Int)+d).toNat

namespace Sys

/-- The test a condition code names, and whether it has to hold. -/
def holds (s : State) (cc : Nat) : Option (Test × Bool) := do
  let o ← match cc/2 with
    | 1 => some Order.below
    | 2 => some .eq
    | 3 => some .most
    | 4 => some .negative
    | 6 => some .lt
    | 7 => some .le
    | _ => none
  return (← compare s o,cc%2 == 0)

def condition (s : State) (cc yes no : Nat) : Option Move := do
  let (t,h) ← holds s cc
  return if h then .fork t yes no s else .fork t no yes s

def choose (s : State) (cc : Nat) (yes no : Term) : Option Term := do
  let (t,h) ← holds s cc
  return if h then .pick t.bytes t.rel t.a t.b yes no else .pick t.bytes t.rel t.a t.b no yes

/-- The result of a computation, cut to 32 bits by a 32-bit form. -/
def finish (s : State) (wide : Bool) (o : Op) (a b : Term) (r next : Nat) (flags : Bool) : Option Move := do
  guard (r != 4)
  let (e,t,s) := work s o a b
  let (events,t,s) := if wide then ([e],t,s) else
    let (f,t,s) := work s (.low 4) t (.lit 0)
    ([e,f],t,s)
  return .all events next {s.put r t with
    flags := if flags then some ⟨if wide then 8 else 4,t,.lit 0,.eq⟩ else none}

/-- The word a 32-bit operand names: a register whose upper half may
    hold anything is cut first. -/
def half (s : State) (t : Term) : List Event × Term × State :=
  if small s t then ([],t,s) else
    let (e,t,s) := work s (.low 4) t (.lit 0)
    ([e],t,s)

/-- The VEX forms of the moves and shifts below. -/
def vex (c : Code) (code : List Nat) (pc : Nat) (s : State) : Option Move := do
  let b0 ← code[0]?
  let b1 ← code[1]?
  let base := c.base+pc
  if b0 == 0xc5 then
    let b2 ← code[2]?
    if b2 == 0x77 then
      -- VZEROUPPER clears the upper half of each YMM register, and
      -- VZEROALL clears all of it.
      if b1 == 0xf8 then return .next (.go 3 (clearLanes s 2))
      guard (b1 == 0xfc)
      return .next (.go 3 (clearLanes s 0))
    let rex := if b1/128 == 0 then 4 else 0
    let (reg,operand,next) ← modrm base code 3 rex 0 s
    if b2 == 0x57 && b1%4 == 0 then
      -- VXORPS of a register with itself clears all of it.
      let .reg r := operand | none
      guard (r == 15-b1/8%16)
      return .next (.go next ((List.range 4).foldl (fun s i => s.put (lane (4*reg) i) (.lit 0)) s))
    guard (b1/8%16 == 15 && b1%4 == 0)
    let .mem a := operand | none
    let n := if b1/4%2 == 1 then 4 else 2
    if b2 == 0x10 || b2 == 0x28 then
      -- The 128-bit form clears the rest of the register.
      let s := if n == 4 then s else
        (s.put (lane (4*reg) 2) (.lit 0)).put (lane (4*reg) 3) (.lit 0)
      return ← c.loadLanes a n (4*reg) next s
    guard (b2 == 0x11 || b2 == 0x29)
    return ← storeLanes a n (4*reg) next s
  guard (b0 == 0xc4 && b1%32 == 2)
  let op ← code[3]?
  let b2 ← code[2]?
  guard (b2/128 == 1 && b2/4%2 == 0)
  let rex := (if b1/128 == 0 then 4 else 0) + (if b1/64%2 == 0 then 2 else 0) +
    (if b1/32%2 == 0 then 1 else 0)
  let (reg,operand,next) ← modrm base code 4 rex 0 s
  let x ← named s operand 8
  let n := 15 - b2/8%16
  if op == 0xf6 then
    -- MULX: RDX times the operand, the low half in one register and
    -- the high half in the other. The high half stays if they are one.
    guard (b2%4 == 3 && n != 4 && reg != 4)
    let a := s.get 2
    let (e,t,s') := work s .umulHigh a x
    return .all [e] next ((s'.put n (.mul a x)).put reg t)
  guard (op == 0xf7)
  let o ← match b2%4 with | 1 => some Op.shl | 2 => some .sar | 3 => some .shr | _ => none
  guard (n != 4)
  match finish s true o x (lowByte (s.get n)) reg next false with
  | some (.all es p t) => return .all es p {t with flags := s.flags}
  | _ => none

/-- Memory operands with an index register, which `modrm` refuses:
    the register field, base, index, scale, displacement and length. -/
def indexed (code : List Nat) (p rex : Nat) : Option (Nat × Nat × Nat × Nat × Int × Nat) := do
  let m ← code[p]?
  let b ← code[p+1]?
  let index := b/8%8 + 8*(rex/2%2)
  guard (m/64 < 3 && m%8 == 4 && index != 4 && !(m/64 == 0 && b%8 == 5))
  let (d,n) ← match m/64 with
    | 0 => some (0,2)
    | 1 => (code[p+2]?).map fun d => (signed d 8,3)
    | _ => (le32 code (p+2)).map fun d => (signed d 32,6)
  return (m/8%8 + 8*(rex/4%2), b%8 + 8*(rex%2), index, b/64, d, p+n)

/-- Instructions the shared reader has no rule for. -/
def more (c : Code) (code : List Nat) (pc : Nat) (s : State) : Option Move := do
  let base := c.base+pc
  let b0 ← code[0]?
  let rex := if 0x40 ≤ b0 && b0 < 0x50 then b0 else 0
  let p := if rex == 0 then 0 else 1
  let op ← code[p]?
  let wide := rex ≥ 0x48
  let bytes := if wide then 8 else 4
  if op == 0x0f && code[p+1]? == some 0x1f then
    -- A long NOP names an operand and does not read it.
    if let some (_,_,_,_,_,next) := indexed code (p+2) rex then return .next (.go next s)
    let (_,_,next) ← modrm base code (p+2) rex 0 s
    return .next (.go next s)
  if op == 0x24 || op == 0x80 && (code[p+1]?).any (fun m => m/64 == 3 && m/8%8 == 4) then
    -- AND of a register's low byte with a literal keeps its other bits.
    let (r,next) ← if op == 0x24 then some (0,p+1)
      else (code[p+1]?).map fun m => (m%8 + 8*(rex%2),p+2)
    guard (r != 4 && (rex != 0 || r < 4))
    let v ← code[next]?
    return .next (.go (next+1) {s.put r (.band (s.get r) (.lit (2^64-256+v))) with flags := none})
  if op == 0xff && (code[p+1]?).any (fun m => m/8%8 == 6) || op == 0x0f && wide && code[p+1]? == some 0xaf then
    -- PUSH and IMUL of a word of the frame.
    let (reg,operand,next) ← modrm base code (if op == 0xff then p+1 else p+2) rex 0 s
    if let .mem (.frame a) := operand then
      let v ← named s operand 8
      if op == 0xff then
        guard (a ≥ s.sp)
        return .next (.go next {s with sp := s.sp-8, frame := (s.sp-8,8,v) :: s.frame})
      guard (reg != 4)
      return .next (.go next {s.put reg (.mul (s.get reg) v) with flags := none})
  if op == 0x89 && !wide then
    -- MOV of a 32-bit register to memory, not of a literal.
    let (reg,operand,next) ← modrm base code (p+1) rex 0 s
    if let .mem a := operand then
      guard (reg != 4)
      return ← storeLow s a 4 (s.get reg) next
  if op == 0xc0 && (code[p+1]?).any (fun m => m/64 == 3 && m/8%8 == 5) then
    -- SHR of a register's low byte keeps its other bits.
    let r := (← code[p+1]?)%8 + 8*(rex%2)
    let n ← code[p+2]?
    guard (r != 4 && (rex != 0 || r < 4) && 0 < n && n < 8)
    let x := s.get r
    let low := Term.shr (.band x (.lit 255)) n
    return .next (.go (p+3) {s.put r (.bor (.band x (.lit (2^64-256))) low) with flags := none})
  if op == 0xf6 || op == 0x80 || op == 0x84 || op == 0xa8 || op == 0x3c then
    -- TEST and CMP of the low byte of a register.
    let (reg,r,next) ← if op == 0xa8 then some (0,0,p+1) else if op == 0x3c then some (7,0,p+1) else do
      let (reg,operand,next) ← modrm base code (p+1) rex 0 s
      let .reg r := operand | none
      some (reg,r,next)
    guard (r != 4 && (rex != 0 || r < 4))
    let (e,x,s) := work s (.low 1) (lowByte (s.get r)) (.lit 0)
    if op == 0x84 then
      guard (reg == r)
      return .all [e] next {s with flags := some ⟨1,x,.lit 0,.eq⟩}
    let v ← code[next]?
    if op == 0x80 || op == 0x3c then
      guard (reg%8 == 7)
      return .all [e] (next+1) {s with flags := some ⟨1,x,.lit v,.eq⟩}
    guard (reg%8 == 0)
    let (f,t,s) := work s .and x (.lit v)
    return .all [e,f] (next+1) {s with flags := some ⟨1,t,.lit 0,.eq⟩}
  if op == 0x0f then
    let ext ← code[p+1]?
    if (ext == 0x10 || ext == 0x28 || ext == 0x11 || ext == 0x29) && !wide then
      -- MOVUPS and MOVAPS. Lanes are numbered four to a register.
      let (reg,operand,next) ← modrm base code (p+2) rex 0 s
      let .mem a := operand | none
      if ext == 0x10 || ext == 0x28 then return ← c.loadLanes a 2 (4*reg) next s
      return ← storeLanes a 2 (4*reg) next s
    if ext == 0x57 && !wide then
      let (reg,operand,next) ← modrm base code (p+2) rex 0 s
      let .reg r := operand | none
      guard (r == reg)
      return .next (.go next ((s.put (lane (4*reg) 0) (.lit 0)).put (lane (4*reg) 1) (.lit 0)))
    if 0x90 ≤ ext && ext < 0xa0 then
      -- SETcc of a register's low byte.
      let (_,operand,next) ← modrm base code (p+2) rex 0 s
      let .reg r := operand | none
      guard (r != 4 && (rex != 0 || r < 4))
      let set (bit : Nat) := match s.get r with
        | .lit n => .lit (n - n%256 + bit)
        | _ => onlyByte bit
      return .next (.go next (s.put r (← choose s (ext%16) (set 1) (set 0))))
    if 0x40 ≤ ext && ext < 0x50 then
      let (reg,operand,next) ← modrm base code (p+2) rex 0 s
      guard (reg != 4)
      let (events,v,s) ← match operand with
        | .reg r => some ([],s.get r,s)
        | .mem a => do
          let old := s.get reg
          let (e,t) ← c.load s a bytes reg
          some (e,t.get reg,t.put reg old)
      guard (wide || small s v && small s (s.get reg))
      return .all events next (s.put reg (← choose s (ext%16) v (s.get reg)))
    if ext == 0xb6 || ext == 0xb7 then
      let n := if ext == 0xb6 then 1 else 2
      let (reg,operand,next) ← modrm base code (p+2) rex 0 s
      guard (reg != 4)
      match operand with
      | .mem (.frame a) =>
        -- The low bytes of a word this function put in its frame.
        let v ← named s (.mem (.frame a)) 8
        return .next (.go next (s.put reg (.band v (.lit (2^(8*n)-1)))))
      | .mem a => return .next (← s.load a n reg next)
      | .reg r =>
        -- Without REX the byte registers from 4 on are the second bytes
        -- of the first four.
        let second := n == 1 && rex == 0 && r ≥ 4
        guard (second || r != 4)
        let x := if second then .shr (s.get (r-4)) 8 else if n == 1 then lowByte (s.get r) else s.get r
        let (e,t,s) := work s (.low n) x (.lit 0)
        return .all [e] next (s.put reg t)
  if op == 0x99 && wide then
    -- CQO is read with the IDIV it prepares.
    let rex ← code[p+1]?
    let m ← code[p+3]?
    guard (rex/8 == 9 && code[p+2]? == some 0xf7 && m/64 == 3 && m/8%8 == 7)
    let r := m%8+8*(rex%2)
    guard (r != 4 && r != 0 && r != 2)
    let x := s.get 0
    let y := s.get r
    let (e,q,s) := work s .div x y
    let (f,t,s) := work s .rem x y
    return .all [e,f] (p+4) {(s.put 0 q).put 2 t with flags := none}
  if [0x21,0x09,0x31,0x23,0x0b,0x33,0x85].contains op then
    let (reg,operand,next) ← modrm base code (p+1) rex 0 s
    guard (reg != 4)
    let o := if op == 0x85 then Op.and else match op/8 with | 4 => .and | 1 => .or | _ => .xor
    match operand with
    | .reg r =>
      guard (r != 4)
      if op == 0x85 then
        let (e,t,s) := work s .and (s.get r) (s.get reg)
        let (f,t,s) := work s (.low bytes) t (.lit 0)
        return .all [e,f] next {s with flags := some ⟨bytes,t,.lit 0,.eq⟩}
      return ← finish s wide o (s.get r) (s.get reg) (if op%8 == 1 then r else reg) next true
    | .mem a =>
      guard (op%8 == 3)
      let old := s.get reg
      let (es,t) ← c.load s a bytes reg
      match finish t wide o old (t.get reg) reg next true with
      | some (.all fs p s) => return .all (es ++ fs) p s
      | _ => none
  if op == 0x25 || op == 0x0d || op == 0x35 || op == 0xa9 then
    let imm ← le32 code (p+1)
    let v := if wide then word (signed imm 32) else imm
    let o := if op == 0x0d then Op.or else if op == 0x35 then .xor else .and
    if op == 0xa9 then
      match finish s wide o (s.get 0) (.lit v) 0 (p+5) true with
      | some (.all es q t) => return .all es q {t.put 0 (s.get 0) with flags := t.flags}
      | _ => none
    return ← finish s wide o (s.get 0) (.lit v) 0 (p+5) true
  if op == 0x8d && wide then
    let (reg,b,i,scale,d,next) ← indexed code (p+1) rex
    guard (reg != 4 && b != 4)
    return .next (.go next (s.put reg ((Term.add (s.get b) ((s.get i).doubled scale)).offset d)))
  if op == 0x63 && wide then
    -- MOVSXD: a jump table entry, a field or a register.
    if let some (reg,b,i,scale,d,next) := indexed code (p+1) rex then
      let .image a := s.get b | none
      guard (reg != 4 && scale == 2 && a+d ≥ 0)
      return .next (.go next (s.put reg (← c.lookup (a+d).toNat 4 true (s.get i) s.site)))
    let (reg,operand,next) ← modrm base code (p+1) rex 0 s
    guard (reg != 4)
    match operand with
    | .mem a => return ← loadAs s a 4 reg next extend
    | .reg r =>
      guard (small s (s.get r))
      return .next (.go next (s.put reg (extend (s.get r))))
  if 0xb8 ≤ op && op < 0xc0 && wide then
    -- MOVABS.
    let r := op-0xb8 + 8*(rex%2)
    guard (r != 4)
    return .next (.go (p+9) (s.put r (.lit ((← le32 code (p+1)) + 2^32*(← le32 code (p+5))))))
  if op == 0x6a || op == 0x68 then
    -- PUSH of a literal.
    let (d,next) ← if op == 0x6a then (code[p+1]?).map fun v => (signed v 8,p+2)
      else (le32 code (p+1)).map fun v => (signed v 32,p+5)
    let sp := s.sp-8
    return .next (.go next {s with sp, frame := (sp,8,.lit (word d)) :: s.frame})
  if (op == 0x05 || op == 0x2d) && wide then
    let d := signed (← le32 code (p+1)) 32
    return .next (.go (p+5)
      {s.put 0 ((s.get 0).offset (if op == 0x05 then d else -d)) with flags := none})
  if op == 0xff && (code[p+1]?).any (fun m => m/64 == 3 && m/8%8 < 2) then
    -- INC and DEC leave the carry. Their flags are recorded as those of
    -- nine bytes, which only the tests of equality read.
    let (reg,operand,next) ← modrm base code (p+1) rex 0 s
    let .reg r := operand | none
    guard (r != 4)
    let x := (s.get r).offset (if reg%8 == 0 then 1 else -1)
    if wide then return .next (.go next {s.put r x with flags := some ⟨9,x,.lit 0,.eq⟩})
    let (e,t,s) := work s (.low 4) x (.lit 0)
    return .all [e] next {s.put r t with flags := some ⟨9,t,.lit 0,.eq⟩}
  if op == 0xff then
    let (reg,operand,_) ← modrm base code (p+1) rex 0 s
    let .reg r := operand | none
    guard (reg%8 == 4)
    return ← c.jump (s.get r) s
  if op == 0x3d then
    let v := signed (← le32 code (p+1)) 32
    let v := if wide then word v else (v % (2^32 : Int)).toNat
    return .next (.go (p+5) {s with flags := some ⟨bytes,s.get 0,.lit v,.eq⟩})
  if op == 0x81 || op == 0x83 then
    let n := if op == 0x83 then 1 else 4
    let (reg,operand,next) ← modrm base code (p+1) rex n s
    let d ← if n == 1 then (code[next]?).map (signed · 8) else (le32 code next).map (signed · 32)
    let next := next+n
    let v := if wide then word d else (d % (2^32 : Int)).toNat
    match operand, reg%8 with
    | .reg r, 1 => return ← finish s wide .or (s.get r) (.lit v) r next true
    | .reg r, 4 => return ← finish s wide .and (s.get r) (.lit v) r next true
    | .reg r, 6 => return ← finish s wide .xor (s.get r) (.lit v) r next true
    | .reg r, 7 =>
      guard (r != 4)
      return .next (.go next {s with flags := some ⟨bytes,s.get r,.lit v,.eq⟩})
    | .mem (.frame a), 7 =>
      return .next (.go next {s with flags := some ⟨bytes,← named s (.mem (.frame a)) bytes,.lit v,.eq⟩})
    | .mem a, 7 => return .next (← s.probe a bytes v next)
    | .reg 4, 5 =>
      guard (wide && 0 ≤ d && d%8 == 0)
      return .next (.go next {s with sp := s.sp-d, flags := none})
    | .reg 4, 0 =>
      guard (wide && 0 ≤ d && d%8 == 0 && s.sp+d ≤ 0)
      return .next (.go next {s.raise (s.sp+d) with flags := none})
    | .reg r, 0 =>
      guard (wide && r != 4)
      return .next (.go next {s.put r ((s.get r).offset d) with flags := none})
    | .reg r, 5 =>
      guard (wide && r != 4)
      return .next (.go next {s.put r ((s.get r).offset (-d)) with flags := none})
    | _,_ => none
  if op == 0xc7 then
    let (reg,operand,next) ← modrm base code (p+1) rex 4 s
    guard (reg%8 == 0)
    let imm ← le32 code next
    let v := if wide then word (signed imm 32) else imm
    match operand with
    | .mem a => return .next (← s.store a bytes (.lit v) (next+4))
    | .reg r =>
      guard (r != 4)
      return .next (.go (next+4) (s.put r (.lit v)))
  if op == 0x69 || op == 0x6b then
    let n := if op == 0x6b then 1 else 4
    let (reg,operand,next) ← modrm base code (p+1) rex n s
    let .reg r := operand | none
    guard (wide && r != 4 && reg != 4)
    let d ← if n == 1 then (code[next]?).map (signed · 8) else (le32 code next).map (signed · 32)
    return .next (.go (next+n) {s.put reg (.mul (s.get r) (.lit (word d))) with flags := none})
  if op == 0xf7 || op == 0xd1 || op == 0xc1 then
    let (reg,operand,next) ← modrm base code (p+1) rex 0 s
    let .reg r := operand | none
    guard (r != 4)
    let x := s.get r
    if op == 0xf7 then
      match reg%8 with
      | 0 =>
        -- TEST with an immediate.
        let v ← le32 code next
        let v := if wide then word (signed v 32) else v
        let (e,t,s) := work s .and x (.lit v)
        return .all [e] (next+4) {s with flags := some ⟨bytes,t,.lit 0,.eq⟩}
      | 2 =>
        if wide then return .next (.go next (s.put r (.sub (.lit (2^64-1)) x)))
        let (es,x,s) := half s x
        return .all es next (s.put r (.sub (.lit (2^32-1)) x))
      | 3 =>
        guard wide
        return .next (.go next {s.put r (.sub (.lit 0) x) with flags := none})
      | 4 | 5 =>
        -- MUL and IMUL of RAX into RDX:RAX.
        guard wide
        let a := s.get 0
        let (e,t,s) := work s (if reg%8 == 4 then .umulHigh else .mulHigh) a x
        return .all [e] next {(s.put 0 (.mul a x)).put 2 t with flags := none}
      | _ => none
    let o ← match reg%8 with | 4 => some Op.shl | 5 => some .shr | 7 => some .sar | _ => none
    let n ← if op == 0xd1 then some 1 else code[next]?
    let next := if op == 0xd1 then next else next+1
    guard (0 < n && n < 8*bytes)
    if wide then return ← finish s true o x (.lit n) r next false
    guard (o != .sar)
    let (es,x,s) := half s x
    match finish s false o x (.lit n) r next false with
    | some (.all fs p s) => return .all (es ++ fs) p s
    | _ => none
  if op == 0xd3 then
    -- A shift by CL keeps the flags when the count is zero, so none
    -- are known after it.
    let (reg,operand,next) ← modrm base code (p+1) rex 0 s
    let .reg r := operand | none
    guard wide
    let o ← match reg%8 with | 4 => some Op.shl | 5 => some .shr | 7 => some .sar | _ => none
    return ← finish s true o (s.get r) (lowByte (s.get 1)) r next false
  if op == 0x0f && wide && code[p+1]? == some 0xaf then
    let (reg,operand,next) ← modrm base code (p+2) rex 0 s
    let .mem a := operand | none
    guard (reg != 4)
    let x := s.get reg
    return ← loadAs s a 8 reg next (.mul x)
  let (reg,operand,next) ← modrm base code (p+1) rex 0 s
  guard (reg != 4)
  match operand with
  | .mem a =>
    if wide && (op == 0x03 || op == 0x2b) then
      let x := s.get reg
      return ← loadAs s a 8 reg next (if op == 0x03 then .add x else .sub x)
    guard (!wide)
    if op == 0x8b then return .next (← s.load a 4 reg next)
    guard (op == 0x89)
    return .next (← s.store a 4 (s.get reg) next)
  | .reg r =>
    guard (!wide && r != 4)
    if op == 0x39 then return .next (.go next {s with flags := some ⟨4,s.get r,s.get reg,.eq⟩})
    if op == 0x3b then return .next (.go next {s with flags := some ⟨4,s.get reg,s.get r,.eq⟩})
    if op == 0x01 then return ← finish s false (.low 8) (.add (s.get r) (s.get reg)) (.lit 0) r next false
    if op == 0x29 then return ← finish s false (.low 8) (.sub (s.get r) (s.get reg)) (.lit 0) r next false
    -- A 32-bit move clears the upper half.
    let (dst,src) ← if op == 0x8b then some (reg,r) else if op == 0x89 then some (r,reg) else none
    let (es,t,s) := half s (s.get src)
    return .all es next (s.put dst t)

/-- One instruction. Branches are resolved in the whole window and
    everything else is read from the instruction's own bytes. -/
def step (quiet : List Int) (c : Code) (pc : Nat) (s : State) : Option Move := do
  let code := c.slice pc 15
  let b0 ← code[0]?
  if b0 == 0xeb then return .goto (← c.near ((pc+2 : Nat) + signed (← code[1]?) 8)) s
  if b0 == 0xe9 then
    if let some t := c.near ((pc+5 : Nat) + signed (← le32 code 1) 32) then return .goto t s
  if b0/16 == 7 then
    return ← condition s (b0%16) (← c.near ((pc+2 : Nat) + signed (← code[1]?) 8)) (pc+2)
  if b0 == 0x0f && (code[1]?).any (·/16 == 8) then
    return ← condition s ((← code[1]?)%16) (← c.near ((pc+6 : Nat) + signed (← le32 code 2) 32)) (pc+6)
  if b0/8 == 9 && code[1]? == some 0xff && (code[2]?).any (fun m => m/64 == 3 && m/8%8 < 2) then
    -- INC and DEC of a register, whose flags the shared reader drops.
    return ← more c code pc s
  let quiet := if b0 == 0xe8 then only quiet (offset (c.base+pc+5) (signed ((le32 code 1).getD 0) 32)) else []
  if let some n := scalar (HaleTrace.step (c.base+pc) [] quiet code 0 s) then
    -- The shared reader lists six registers and the word at RSP.
    if b0 == 0xe8 then return .next (← passing s 6 [] (some n))
    if b0/8 == 9 && code[1]? == some 0x01 && (code[2]?).any (·/64 == 3) then
      -- ADD of two registers. Its flags answer equality alone.
      if let .go next t := n then
        let r := (← code[2]?)%8 + 8*(b0%2)
        return .next (.go next {t with flags := some ⟨9,t.get r,.lit 0,.eq⟩})
    return .next n
  if b0 == 0xc5 || b0 == 0xc4 then return ← vex c code pc s
  more c code pc s

end Sys

namespace Arm
open HaleTrace.Arm (field)

def holds (s : State) (cc : Nat) : Option (Test × Bool) := do
  let (o,holds) ← match cc with
    | 0 => some (Order.eq,true)
    | 1 => some (.eq,false)
    | 2 => some (.below,false)
    | 3 => some (.below,true)
    | 4 => some (.negative,true)
    | 5 => some (.negative,false)
    | 8 => some (.most,false)
    | 9 => some (.most,true)
    | 10 => some (.lt,false)
    | 11 => some (.lt,true)
    | 12 => some (.le,false)
    | 13 => some (.le,true)
    | _ => none
  -- A compare sets carry when it does not borrow. ANDS clears carry and
  -- is recorded as its result against zero, so no condition that reads
  -- carry is followed after a comparison with zero.
  if o == .below || o == .most then guard ((← s.flags).b != .lit 0)
  return (← compare s o,holds)

def condition (s : State) (cc yes no : Nat) : Option Move := do
  let (t,h) ← holds s cc
  return if h then .fork t yes no s else .fork t no yes s

def compute (s : State) (o : Op) (a b : Term) (rd : Nat) : Option Move := do
  guard (rd != 31)
  let (e,t,s) := work s o a b
  return .all [e] 4 (s.put rd t)

/-- The mask of a logical immediate at 64 bits. A narrower element
    repeats. -/
def mask (w : Nat) : Option Nat := do
  let n := w >>> 22 % 2
  let immr := w >>> 16 % 64
  let imms := w >>> 10 % 64
  let size ← if n == 1 then some 64 else if imms < 32 then some 32 else if imms < 48 then some 16
    else if imms < 56 then some 8 else if imms < 60 then some 4 else if imms < 62 then some 2 else none
  let ones := imms%size+1
  guard (ones < size)
  let r := immr%size
  let x := 2^ones-1
  let x := (x >>> r + x <<< (size-r)) % 2^size
  return (List.range (64/size)).foldl (fun acc i => acc + x <<< (size*i)) 0

/-- Instructions the shared reader has no rule for. -/
def more (c : Code) (w pc : Nat) (s : State) : Option Move := do
  let rd := w%32
  let rn := w >>> 5 % 32
  let rm := w >>> 16 % 32
  let source (r : Nat) := if r == 31 then Term.lit 0 else s.get r
  let go (s : State) : Option Move := some (.next (.go 4 s))
  if w &&& 0xfffffc1f == 0xd61f0000 then return ← c.jump (s.get rn) s
  let address := if rn == 31 then Term.frame s.sp else s.get rn
  if w &&& 0xff800000 == 0x3d800000 then
    -- LDR and STR of a vector register, and the unscaled forms below.
    let a := address.offset (16*(w >>> 10 % 4096))
    return ← if w >>> 22 % 2 == 1 then c.loadLanes a 2 (4*rd) 4 s else storeLanes a 2 (4*rd) 4 s
  if w &&& 0xffa00c00 == 0x3c800000 then
    let a := address.offset (field w 12 9)
    return ← if w >>> 22 % 2 == 1 then c.loadLanes a 2 (4*rd) 4 s else storeLanes a 2 (4*rd) 4 s
  if w &&& 0xffffffe0 == 0x6f00e400 then
    return ← go ((s.put (lane (4*rd) 0) (.lit 0)).put (lane (4*rd) 1) (.lit 0))
  if w &&& 0xffc00000 == 0xf9400000 || w &&& 0xffc00000 == 0xb9400000 then
    -- A load the shared reader refused: a constant of the image.
    let n := if w >>> 30 == 3 then 8 else 4
    guard (rd != 31)
    let (es,s) ← c.load s (address.offset (n*(w >>> 10 % 4096))) n rd
    return .all es 4 s
  if w &&& 0xffc00000 == 0xb9000000 then
    -- STR of a W register whose word is not a literal.
    return ← storeLow s (address.offset (4*(w >>> 10 % 4096))) 4 (source rd) 4
  if w &&& 0x7e000000 == 0x36000000 then
    -- TBZ and TBNZ.
    let bit := w >>> 31 * 32 + w >>> 19 % 32
    let yes ← c.near ((pc : Int) + 4*field w 5 14)
    let (e,t,s) := work s .and (source rd) (.lit (2^bit))
    let test : Test := ⟨8,t,.lit 0,.eq⟩
    return if w >>> 24 % 2 == 0 then .cut test [e] yes (pc+4) s else .cut test [e] (pc+4) yes s
  if w &&& 0x3fe00000 == 0x1a800000 then
    -- CSEL, CSINC, CSINV and CSNEG.
    guard (rd != 31 && w >>> 11 % 2 == 0)
    let wide := w >>> 31 == 1
    let y := source rm
    let y := match w >>> 30 % 2, w >>> 10 % 2 with
      | 0, 0 => y
      | 0, _ => match y with | .lit n => .lit ((n+1)%2^64) | y => y.offset 1
      | _, 0 => .sub (.lit (2^64-1)) y
      | _, _ => .sub (.lit 0) y
    guard (wide || small s (source rn) && small s y)
    let (t,h) ← holds s (w >>> 12 % 16)
    let (a,b) := if h then (source rn,y) else (y,source rn)
    return ← go (s.put rd (.pick t.bytes t.rel t.a t.b a b))
  if w &&& 0x1f200000 == 0x0a000000 && w >>> 22 % 4 == 0 && rn != 31 then
    -- AND, ORR, EOR and ANDS of registers, the second shifted left.
    let wide := w >>> 31 == 1
    let shift := w >>> 10 % 64
    guard (shift ≤ 6 && (wide || shift == 0 && small s (source rn) && small s (source rm)))
    let k := w >>> 29 % 4
    let o := if k == 1 then Op.or else if k == 2 then .xor else .and
    let (e,t,s) := work s o (source rn) ((source rm).doubled shift)
    let s := if wide then s else {s with widths := (s.site-1,4) :: s.widths}
    let s := if k == 3 then {s with flags := some ⟨if wide then 8 else 4,t,.lit 0,.eq⟩} else s
    return .all [e] 4 (if rd == 31 then s else s.put rd t)
  if w &&& 0x1f800000 == 0x12000000 then
    let wide := w >>> 31 == 1
    guard (wide || w >>> 22 % 2 == 0)
    let m ← mask w
    let k := w >>> 29 % 4
    let o := if k == 1 then Op.or else if k == 2 then .xor else .and
    guard (wide || small s (source rn) && rd != 31)
    let (e,t,s) := work s o (source rn) (.lit (if wide then m else m%2^32))
    let s := if wide then s else {s with widths := (s.site-1,4) :: s.widths}
    let s := if k == 3 then {s with flags := some ⟨if wide then 8 else 4,t,.lit 0,.eq⟩} else s
    guard (k == 3 || rd != 31)
    return .all [e] 4 (if rd == 31 then s else s.put rd t)
  if w &&& 0xffe0f000 == 0x9ac02000 then
    let o ← match w >>> 10 % 4 with | 0 => some Op.shl | 1 => some .shr | 2 => some .sar | _ => none
    return ← compute s o (source rn) (source rm) rd
  if w &&& 0xffe0fc00 == 0x9ac00c00 then return ← compute s .div (source rn) (source rm) rd
  if w &&& 0xffe0fc00 == 0x9b407c00 then return ← compute s .mulHigh (source rn) (source rm) rd
  if w &&& 0xffe0fc00 == 0x9bc07c00 then return ← compute s .umulHigh (source rn) (source rm) rd
  if w &&& 0xffc00000 == 0xd3400000 || w &&& 0xffc00000 == 0x93400000 then
    -- UBFM and SBFM: a field moved down, or up when it starts at zero.
    let immr := w >>> 16 % 64
    let imms := w >>> 10 % 64
    let down := if w >>> 29 % 4 == 0 then Op.sar else .shr
    guard (rd != 31)
    if imms ≥ immr then
      let (e,t,s) := work s .shl (source rn) (.lit (63-imms))
      let (f,t,s) := work s down t (.lit (63-imms+immr))
      return .all [e,f] 4 (s.put rd t)
    guard (down == .shr)
    let (e,t,s) := work s .and (source rn) (.lit (2^(imms+1)-1))
    let (f,t,s) := work s .shl t (.lit (64-immr))
    return .all [e,f] 4 (s.put rd t)
  if w &&& 0xffe00000 == 0x53000000 && w >>> 10 % 64 < w >>> 16 % 64 then
    -- UBFM of a W register, a field moved up: LSL and UBFIZ. The
    -- result fits in the lower half.
    let immr := w >>> 16 % 64
    guard (rd != 31 && immr < 32)
    let (e,t,s) := work s .and (source rn) (.lit (2^(w >>> 10 % 64 + 1)-1))
    let (f,t,s) := work s .shl t (.lit (32-immr))
    return .all [e,f] 4 ({s with widths := (s.site-1,4) :: s.widths}.put rd t)
  if w &&& 0xffc00000 == 0xa9400000 && rn == 31 then
    -- LDP of two words of the frame.
    let next := w >>> 10 % 32
    guard (rd != 31 && next != 31 && rd != next)
    let at_ := s.sp + 8*field w 15 7
    let x ← named s (.mem (.frame at_)) 8
    let y ← named s (.mem (.frame (at_+8))) 8
    return ← go ((s.put rd x).put next y)
  if w &&& 0x7fe00410 == 0x7a400000 then
    -- CCMP. Where its condition fails the flags are a literal. What is
    -- recorded answers equality alone: a word that is zero where Z is
    -- set, as nine bytes.
    let y := if w >>> 11 % 2 == 1 then Term.lit rm else source rm
    guard (w >>> 31 == 1 || small s (source rn) && small s y)
    let (t,h) ← holds s (w >>> 12 % 16)
    let met := Term.bxor (source rn) y
    let unmet := Term.lit (if w >>> 2 % 2 == 1 then 0 else 1)
    let (a,b) := if h then (met,unmet) else (unmet,met)
    return ← go {s with flags := some ⟨9,.pick t.bytes t.rel t.a t.b a b,.lit 0,.eq⟩}
  if w &&& 0xffe00c00 == 0xf8000000 || w &&& 0xffe00c00 == 0xf8400000 ||
      w &&& 0xffe00c00 == 0xb8000000 || w &&& 0xffe00c00 == 0xb8400000 then
    -- LDUR and STUR of a word or its low half.
    let bytes := if w >>> 30 == 3 then 8 else 4
    let a := (if rn == 31 then Term.frame s.sp else s.get rn).offset (field w 12 9)
    if w >>> 22 % 2 == 0 then
      if let some n := s.store a bytes (source rd) 4 then return .next n
      return ← storeLow s a bytes (source rd) 4
    guard (rd != 31)
    return .next (← s.load a bytes rd 4)
  if w &&& 0x7fe0fc1f == 0x6b00001f then
    -- CMP of two registers.
    return ← go {s with flags := some ⟨if w >>> 31 == 1 then 8 else 4,source rn,source rm,.eq⟩}
  if w &&& 0xffc0001f == 0xb100001f then
    -- CMN Xn,#imm is a comparison with -imm except at zero.
    let v := w >>> 10 % 4096
    guard (rn != 31 && v != 0)
    return ← go {s with flags := some ⟨8,s.get rn,.lit (2^64-v),.eq⟩}
  if w &&& 0xffc0001f == 0xf140001f then
    -- CMP with a literal shifted left by twelve.
    guard (rn != 31)
    return ← go {s with flags := some ⟨8,s.get rn,.lit (w >>> 10 % 4096 * 4096),.eq⟩}
  if w &&& 0xffe0001f == 0xeb40001f then
    -- CMP with a register shifted right.
    return ← go {s with flags := some ⟨8,source rn,.shr (source rm) (w >>> 10 % 64),.eq⟩}
  if w &&& 0xffe00000 == 0xeb000000 && rd == 31 then
    -- CMP with a register shifted left.
    let shift := w >>> 10 % 64
    guard (shift ≤ 6)
    return ← go {s with flags := some ⟨8,source rn,(source rm).doubled shift,.eq⟩}
  guard (rd != 31)
  if w &&& 0xffc00000 == 0xb1000000 then
    -- ADDS with a literal, whose flags are CMN's.
    let v := w >>> 10 % 4096
    guard (rn != 31 && v != 0)
    return ← go {s.put rd ((s.get rn).offset v) with flags := some ⟨8,s.get rn,.lit (2^64-v),.eq⟩}
  if w &&& 0xffe00000 == 0xab000000 then
    -- ADDS of registers. Its flags answer equality alone.
    let shift := w >>> 10 % 64
    guard (shift ≤ 6)
    let t := Term.add (source rn) ((source rm).doubled shift)
    return ← go {s.put rd t with flags := some ⟨9,t,.lit 0,.eq⟩}
  if w &&& 0xffe00000 == 0x8b200000 || w &&& 0xffe00000 == 0xcb200000 then
    -- ADD and SUB of a register's low part, zero-extended.
    let part := w >>> 13 % 8
    let shift := w >>> 10 % 8
    guard (rn != 31 && part < 3 && shift ≤ 4)
    let y := (Term.band (source rm) (.lit (2^(8*2^part)-1))).doubled shift
    return ← go (s.put rd (if w >>> 30 == 2 then .add (s.get rn) y else .sub (s.get rn) y))
  if w &&& 0xffe00000 == 0x8b400000 || w &&& 0xffe00000 == 0xcb400000 then
    -- ADD and SUB of a register shifted right.
    let y := Term.shr (source rm) (w >>> 10 % 64)
    return ← go (s.put rd (if w >>> 30 == 2 then .add (source rn) y else .sub (source rn) y))
  if w &&& 0xffe0ffe0 == 0x2a2003e0 then
    -- MVN of a W register.
    let (e,t,s) := work s (.low 4) (source rm) (.lit 0)
    return .all [e] 4 (s.put rd (.bxor t (.lit (2^32-1))))
  if w &&& 0xffe0ffe0 == 0xaa2003e0 then
    return ← go (s.put rd (.sub (.lit (2^64-1)) (source rm)))
  if w &&& 0x9f000000 == 0x10000000 then
    let d := signed (w >>> 5 % 524288 * 4 + w >>> 29 % 4) 21
    return ← go (s.put rd (.image ((c.base+pc : Nat)+d)))
  if w &&& 0xffe0fc00 == 0x38606800 || w &&& 0xffe0fc00 == 0x78607800 ||
      w &&& 0xffe0fc00 == 0xb8a07800 then
    -- LDRB, LDRH and LDRSW from a jump table.
    let .image a := s.get rn | none
    guard (a ≥ 0 && rm != 31)
    let stride := if w >>> 30 == 0 then 1 else if w >>> 30 == 1 then 2 else 4
    return ← go (s.put rd (← c.lookup a.toNat stride (stride == 4) (s.get rm) s.site))
  if w &&& 0x7f800000 == 0x52800000 || w &&& 0x7f800000 == 0x12800000 then
    -- MOVZ and MOVN.
    let wide := w >>> 31 == 1
    let shift := 16*(w >>> 21 % 4)
    guard (wide || shift < 32)
    let v := (w >>> 5 % 65536) <<< shift
    let v := if w >>> 29 % 4 == 0 then (if wide then 2^64 else 2^32)-1-v else v
    return ← go (s.put rd (.lit v))
  if w &&& 0xff800000 == 0xf2800000 then
    let .lit x := s.get rd | none
    let shift := 16*(w >>> 21 % 4)
    return ← go (s.put rd (.lit (x - ((x >>> shift % 65536) <<< shift) + (w >>> 5 % 65536) <<< shift)))
  if w &&& 0xffe0ffe0 == 0x2a0003e0 then
    if small s (source rm) then return ← go (s.put rd (source rm))
    let (e,t,s) := work s (.low 4) (source rm) (.lit 0)
    return .all [e] 4 (s.put rd t)
  if w &&& 0xffe0ffe0 == 0xaa0003e0 then return ← go (s.put rd (source rm))
  if w &&& 0xfffffc00 == 0x93407c00 then
    guard (small s (s.get rn))
    return ← go (s.put rd (extend (s.get rn)))
  if w &&& 0xffe00000 == 0x9b000000 then
    -- MADD and MSUB.
    let product := Term.mul (source rn) (source rm)
    let a := source (w >>> 10 % 32)
    return ← go (s.put rd (if w >>> 15 % 2 == 0 then .add a product else .sub a product))
  if w &&& 0xffe00000 == 0x8b000000 || w &&& 0xffe00000 == 0xcb000000 then
    let shift := w >>> 10 % 64
    guard (shift ≤ 6)
    let m := (source rm).doubled shift
    return ← go (s.put rd (if w >>> 30 == 2 then .add (source rn) m else .sub (source rn) m))
  if w &&& 0xffc00000 == 0xd3400000 then
    let shift := 63 - w >>> 10 % 64
    guard (rn != 31 && shift + w >>> 16 % 64 == 64 && shift ≤ 6)
    return ← go (s.put rd ((s.get rn).doubled shift))
  none

/-- A register that still holds the word a call must preserve. -/
def kept (s : State) (r : Nat) : Bool := (30 :: HaleTrace.Arm.preserved).contains r && s.get r == .arg r

def step (quiet : List Int) (c : Code) (pc : Nat) (s : State) : Option Move := do
  let code := c.slice pc 4
  let w ← le32 code 0
  if w >>> 26 == 0x05 then
    if let some t := c.near ((pc : Int) + 4*signed (w%2^26) 26) then return .goto t s
  if w &&& 0xff000010 == 0x54000000 then
    return ← condition s (w%16) (← c.near ((pc : Int) + 4*field w 5 19)) (pc+4)
  if w &&& 0x7e000000 == 0x34000000 then
    guard (w%32 != 31)
    let t := s.compare (if w >>> 31 == 1 then 8 else 4) (s.get (w%32)) 0
    let yes ← c.near ((pc : Int) + 4*field w 5 19)
    return if w >>> 24 % 2 == 0 then .fork t yes (pc+4) s else .fork t (pc+4) yes s
  if w &&& 0xffc003e0 == 0xa90003e0 && !(kept s (w%32) && kept s (w >>> 10 % 32)) then
    -- STP of two words of the frame. The shared reader takes a pair on
    -- the stack for registers this function saves, which a call leaves
    -- alone and only a restore reads.
    let word (r : Nat) := if r == 31 then Term.lit 0 else s.get r
    let at_ := s.sp + 8*field w 15 7
    let some (.go _ s) := s.store (.frame at_) 8 (word (w%32)) 4 | none
    let some (.go _ s) := s.store (.frame (at_+8)) 8 (word (w >>> 10 % 32)) 4 | none
    return .next (.go 4 s)
  -- SMULH and TBZ/TBNZ keep this reader's own rules (`more`): the
  -- operation `mulHigh` and a cut on the tested bit. The shared reader
  -- reads both too, for its own users, as a reserved call and a fork.
  if w &&& 0xffe0fc00 == 0x9b407c00 || w &&& 0x7e000000 == 0x36000000 then
    return ← more c w pc s
  let quiet := if w >>> 26 == 0x25 then only quiet (offset (c.base+pc) (4*signed (w%2^26) 26)) else []
  if let some n := scalar (HaleTrace.Arm.step (c.base+pc) [] quiet code 0 s) then
    -- The shared reader lists X0 to X7. Keep X0 to X6, and X7 with the
    -- words passed on the stack.
    return .next (← if w >>> 26 == 0x25 then passing s 7 [s.get 7] (some n) else some n)
  more c w pc s

end Arm

/-! ### Loops

A jump backwards ends the tree with a call of the place it goes to.
That place has a tree of its own, read with a fresh name for the word
in every register and frame slot, so a path never passes an address
twice and following one terminates. A register the function was given
and still holds, and a saved one, keep the name they had at entry:
that is what the readers test at a return. -/

/-- The word in register `r`, and in the frame slot numbered `i`, on
    arrival at a loop. -/
def atLoop (r : Nat) : Term := .arg (200+r)
def inSlot (i : Nat) : Term := .arg (300+i)

def back (c : Code) (pc : Nat) (s : State) : Tree :=
  -- A register pushed with another word than at entry is a slot of the
  -- frame here. Its word has to be renamed like theirs.
  let (own,other) := s.saved.partition fun e => match e.2 with | .arg r => r < 32 | _ => false
  .step (.call (c.base+pc)
    (.frame s.sp :: .lit own.length :: .lit (if s.exposed then 1 else 0) :: (List.range 32).map s.get)
    ((own ++ other).map (fun e => (e.1,8,e.2)) ++ s.frame)) (.ret (.result s.site))

/-- Follow every path of the window from `pc`. A jump to `pc` or
    before leaves the tree. -/
def follow (c : Code) (step : Nat → State → Option Move) : Nat → Nat → State → Tree
  | 0, pc, _ => .stuck pc
  | fuel+1, pc, s =>
    let go (p : Nat) (s : State) := if p ≤ pc then back c p s else follow c step fuel p s
    match step pc s with
    | none => .stuck pc
    | some (.goto p s) => go p s
    | some (.next (.go p s)) => go (pc+p) s
    | some (.next (.emit e p s)) => .step e (go (pc+p) s)
    | some (.next (.emit2 e f p s)) => .step e (.step f (go (pc+p) s))
    | some (.next (.emits es p s)) => es.foldr .step (go (pc+p) s)
    | some (.next (.jump ..)) => .stuck pc
    | some (.next (.fork ..)) => .stuck pc
    | some (.next (.done t)) => t
    | some (.fork t yes no s) => .branch t (go yes s) (go no s)
    | some (.all es p s) => es.foldr .step (go (pc+p) s)
    | some (.cut t es yes no s) => es.foldr .step (.branch t (go yes s) (go no s))
    | some (.table rows s) => rows.foldr (fun r rest => .branch r.1 (go r.2 s) rest) (.stuck pc)

/-- The state a loop's tree is read in: the frame of the jump that
    reached it, with fresh names in the registers and slots. -/
def resume : List Term → List (Int × Nat × Term) → Option State
  | .frame sp :: .lit n :: exposed :: regs, passed => some
    {sp, saved := (passed.take n).map (fun e => (e.1,e.2.2)), exposed := exposed == .lit 1
     regs := regs.zipIdx.map fun (t,r) => (r,if t == .arg r then t else atLoop r)
     frame := (passed.drop n).zipIdx.map fun (e,i) => (e.1,e.2.1,inSlot i)}
  | _, _ => none

/-- The words a loop's names stand for. What the function was given
    keeps its value. -/
def arrive (value : Term → Option Nat) (args : List Term) (passed : List (Int × Nat × Term)) :
    List (Nat × Option Nat) :=
  let n := match args with | _ :: .lit n :: _ => n | _ => 0
  (args.drop 3).zipIdx.map (fun (t,r) => (200+r,value t)) ++
    (passed.drop n).zipIdx.map fun (e,i) => (300+i,value e.2.2)

structure Routine where
  code : Code
  step : Nat → State → Option Move
  start : State := {}

def Routine.read (r : Routine) (pc : Nat) (s : State) : Tree := follow r.code r.step 4096 pc s

/-- A call of the function itself goes to its first byte. Any other
    target in its window is a jump back. -/
def Routine.inside (r : Routine) (t : Nat) : Bool := r.code.base < t && t < r.code.base+r.code.size

/-- `quiet` lists the targets that leave the caller's frame as it was: a
    routine read here stores nothing at or above its return address, and
    a service takes its arguments in registers. -/
def readSys (quiet : List Int) (c : Code) : Routine := ⟨c,Sys.step quiet c,entered 8⟩
def readArm (quiet : List Int) (c : Code) : Routine := ⟨c,Arm.step quiet c,entered 0⟩

/-! ### Running a tree -/

inductive Role where
  | alloc | create | release | caller | failed | pass

/-- The arena and assertion services, when every call succeeds.
    Subregions close in the reverse of the order they opened in.
    `failed` answers zero because no failure can have been recorded:
    the routine that records one has no role, so a run reaching it is
    refused. -/
def serve (h : HaleCommand.Heap) : Role → List (Option Nat) →
    Option (Option Nat × HaleCommand.Heap)
  | .alloc, some a :: some n :: some k :: _ => do
    let (p,h) ← h.alloc a n k
    return (some p,h)
  | .create, some a :: _ => do
    guard (h.live a)
    let r := HaleCommand.region h.opened
    return (some r,{h with opened := h.opened+1, scopes := r :: h.scopes})
  | .release, some a :: _ => do
    let r :: rest := h.scopes | none
    guard (r == a)
    return (none,{h with scopes := rest})
  | .caller, some a :: _ => do
    guard (h.live a)
    return (none,h)
  | .failed, _ => some (some 0,h)
  | .pass, _ => some (none,{h with passes := h.passes+1})
  | _,_ => none

abbrev Known := List (Nat × Option Nat)

/-- Two words compared. An address is only ever compared with zero,
    which no block or arena is at. -/
def test (bytes : Nat) (rel : Rel) (x y : Nat) : Option Bool := do
  if x < HaleCommand.queue && y < HaleCommand.queue then
    return match rel with
      | .eq => x % 2^(8*bytes) == y % 2^(8*bytes)
      | .lt => HaleCommand.signed x 64 < HaleCommand.signed y 64
      | .le => HaleCommand.signed x 64 ≤ HaleCommand.signed y 64
  guard (rel == .eq && bytes == 8 && x ≥ HaleCommand.region 0 && y == 0)
  return false

/-- The word recorded under `n`. -/
def find : Known → Nat → Option Nat
  | [], _ => none
  | e :: rest, n => match Nat.beq e.1 n with
    | true => e.2
    | false => find rest n

def isWordValue (n : Nat) : Bool := Nat.ble n 18446744073709551615

/-- An operation of two words, which no address is. -/
def words (f : Nat → Nat → Nat) : Option Nat → Option Nat → Option Nat
  | some x, some y => match isWordValue x with
    | true => match isWordValue y with
      | true => some (f x y)
      | false => none
    | false => none
  | _, _ => none

/-- A term's value from the registers at entry and the results so far.
    An address in the frame and a register a call left behind have none. -/
def value (regs : Known) (got : Known) : Term → Option Nat
  | .arg r => find regs r
  | .lit n => match isWordValue n with | true => some n | false => none
  | .image a => if a ≥ 0 then some (HaleCommand.relocated a.toNat) else none
  | .plus b d => match value regs got b with
    | some x => HaleCommand.plus x d
    | none => none
  | .read s => find got s
  | .result s => find got s
  | .add a b => match value regs got a, value regs got b with
    | some x, some y => match isWordValue x with
      | true => HaleCommand.plus y (HaleCommand.signed x 64)
      | false => match isWordValue y with
        | true => HaleCommand.plus x (HaleCommand.signed y 64)
        | false => none
    | _, _ => none
  | .sub a b => words (fun x y => (HaleCommand.queue+x-y) % HaleCommand.queue) (value regs got a) (value regs got b)
  | .mul a b => words (fun x y => x*y % HaleCommand.queue) (value regs got a) (value regs got b)
  | .pick bytes rel a b t f => match value regs got a, value regs got b with
    | some x, some y => match test bytes rel x y with
      | some true => value regs got t
      | some false => value regs got f
      | none => none
    | _, _ => none
  | .band a b => words Nat.land (value regs got a) (value regs got b)
  | .bor a b => words Nat.lor (value regs got a) (value regs got b)
  | .bxor a b => words Nat.xor (value regs got a) (value regs got b)
  | .shl a n => words (fun x n => (x <<< n) % 2^64) (value regs got a) (some n)
  | .shr a n => words Nat.shiftRight (value regs got a) (some n)
  | _ => none

/-- Reduce a word before it is used. -/
def optional {A : Type} (v : Option Nat) (k : Option Nat → A) : A :=
  match v with
  | some x => HaleCommand.settle x fun x => k (some x)
  | none => k none

def settled {A : Type} : Known → (Known → A) → A
  | [], k => k []
  | (r,none) :: xs, k => settled xs fun xs => k ((r,none) :: xs)
  | (r,some x) :: xs, k => HaleCommand.settle x fun x => settled xs fun xs => k ((r,some x) :: xs)

/-- What the result and the heap of a call have to be. -/
abbrev Returns := Option Nat → HaleCommand.Heap → Bool

structure Program where
  -- The registers arguments arrive in, in the order a call lists them.
  order : List Nat
  routines : List (Nat × Routine)
  roles : List (Nat × Role)
  -- A call of a routine, by its address, its arguments and the heap: each
  -- way to take it for a source call, with the words the routine may read
  -- then and what it has to return. The routine runs with no other word,
  -- so it cannot use one that this comparison did not account for.
  call : Nat → List (Option Nat) → HaleCommand.Heap → List (List (Option Nat) × Returns)

abbrev Out := Option (Option Nat × HaleCommand.Heap)
/-- The rest of a run: routine, tree, registers, results, the number of
    the next event and the heap. Each kind of event has a function of its
    own, so the kernel instantiates only the one a step needs. -/
abbrev Go := Routine → Tree → Known → Known → Nat → HaleCommand.Heap → Out

/-- The arguments of a call by register, and as a list. -/
def given (regs got : Known) : List Nat → List Term → (Known → Out) → Out
  | r :: rs, t :: ts, k => optional (value regs got t) fun v => given regs got rs ts fun rest => k ((r,v) :: rest)
  | _, _, k => k []

/-- The same registers with the words a routine may read. -/
def reaching : Known → List (Option Nat) → (Known → Out) → Out
  | (r,_) :: regs, w :: words, k => reaching regs words fun rest => k ((r,w) :: rest)
  | _, _, k => k []

def listed (regs got : Known) : List Term → (List (Option Nat) → Out) → Out
  | t :: ts, k => optional (value regs got t) fun v => listed regs got ts fun rest => k (v :: rest)
  | [], k => k []

def serviced (h : HaleCommand.Heap) (role : Role) (args : List (Option Nat))
    (k : Option Nat → HaleCommand.Heap → Out) : Out :=
  match role with
  | .alloc => match args with
    | some a :: some n :: some b :: _ => h.take a n b fun p h => k (some p) h
    | _ => none
  | role => match serve h role args with
    | some (v,h) => optional v fun v => k v h
    | none => none

def onBranch (go : Go) (f : Routine) (c : Test) (yes no : Tree) (regs got : Known) (site : Nat)
    (h : HaleCommand.Heap) : Out :=
  HaleCommand.known (value regs got c.a) fun x => HaleCommand.known (value regs got c.b) fun y =>
    match test c.bytes c.rel x y with
    | some true => go f yes regs got site h
    | some false => go f no regs got site h
    | none => none

def onLoad (go : Go) (f : Routine) (a : Term) (n : Nat) (rest : Tree) (regs got : Known)
    (site : Nat) (h : HaleCommand.Heap) : Out :=
  HaleCommand.known (value regs got a) fun p => HaleCommand.known (h.load p n) fun v =>
    go f rest regs ((site,some v) :: got) (Nat.succ site) h

def onStore (go : Go) (f : Routine) (a : Term) (n : Nat) (v : Term) (rest : Tree)
    (regs got : Known) (site : Nat) (h : HaleCommand.Heap) : Out :=
  HaleCommand.known (value regs got a) fun a => HaleCommand.known (value regs got v) fun v => h.write a n v fun h =>
    go f rest regs got (Nat.succ site) h

def onWork (go : Go) (f : Routine) (k : Nat) (args : List Term) (rest : Tree) (regs got : Known)
    (site : Nat) (h : HaleCommand.Heap) : Out :=
  match args with
  | [a,b] => HaleCommand.known (value regs got a) fun x => HaleCommand.known (value regs got b) fun y =>
    match isWordValue x, isWordValue y, Op.decode k with
    | true, true, some o => HaleCommand.known (o.eval x y) fun v =>
        go f rest regs ((site,some v) :: got) (Nat.succ site) h
    | _, _, _ => none
  | _ => none

def onJump (go : Go) (f : Routine) (target : Nat) (args : List Term)
    (passed : List (Int × Nat × Term)) (regs got : Known) (h : HaleCommand.Heap) : Out :=
  match resume args passed with
  | some s => settled (arrive (value regs got) args passed) fun words =>
    go f (f.read (target - f.code.base) s) (words ++ regs.filter fun e => Nat.ble e.1 199) [] 0 h
  | none => none

/-- Every word of the first list is a word of the second. -/
def within : List (Option Nat) → List (Option Nat) → Bool
  | [], _ => true
  | none :: xs, ys => within xs ys.tail
  | some x :: xs, some y :: ys => x == y && within xs ys
  | _, _ => false

/-- What the earlier runs say about a way. A run with fewer words gives the
    same result or none. So a way needs no run of its own after one that
    had all its words and gave nothing, or a result that this way does not
    allow. `some none` drops the way, and `none` asks for a run. -/
def ranBefore (words : List (Option Nat)) (returns : Returns) :
    List (List (Option Nat) × Out) → Option Out
  | [] => none
  | (had,out) :: done => match within words had with
    | false => ranBefore words returns done
    | true => match out with
      | none => some none
      | some (v,next) => match returns v next with
        | false => some none
        | true => match within had words with
          | true => some (some (v,next))
          | false => ranBefore words returns done

/-- Run a routine as one of these calls, until it returns what the call has
    to return with only the words of that call. `done` has the runs that
    did not end it. -/
def tried (run : List (Option Nat) → Out) (done : List (List (Option Nat) × Out)) :
    List (List (Option Nat) × Returns) → Out
  | [] => none
  | (words,returns) :: ways => match ranBefore words returns done with
    | some (some r) => some r
    | some none => tried run done ways
    | none => match run words with
      | none => tried run ((words,none) :: done) ways
      | some (v,next) => match returns v next with
        | true => some (v,next)
        | false => tried run ((words,some (v,next)) :: done) ways

def onRoutine (p : Program) (go : Go) (f : Routine) (target : Nat) (args : List Term)
    (rest : Tree) (regs got : Known) (site : Nat) (h : HaleCommand.Heap) : Out :=
  match p.routines.lookup target with
  | some g => given regs got p.order args fun regs' =>
    match tried (fun words => reaching regs' words fun regs' => go g (g.read 0 g.start) regs' [] 0 h)
        [] (p.call target (regs'.map (·.2)) h) with
    | some (v,next) => optional v fun v => go f rest regs ((site,v) :: got) (Nat.succ site) next
    | none => none
  | none => none

def onCall (p : Program) (go : Go) (f : Routine) (target : Nat) (args : List Term)
    (passed : List (Int × Nat × Term)) (rest : Tree) (regs got : Known) (site : Nat)
    (h : HaleCommand.Heap) : Out :=
  match p.roles.lookup target with
  | some role => listed regs got (args.take 3) fun args => serviced h role args fun v h =>
    go f rest regs ((site,v) :: got) (Nat.succ site) h
  | none => match f.inside target with
    | true => onJump go f target args passed regs got h
    | false => onRoutine p go f target args rest regs got site h

def onEvent (p : Program) (go : Go) (f : Routine) (e : Event) (rest : Tree) (regs got : Known)
    (site : Nat) (h : HaleCommand.Heap) : Out :=
  match e with
  | .load a n => onLoad go f a n rest regs got site h
  | .store a n v => onStore go f a n v rest regs got site h
  | .call target args passed => match target with
    | .negSucc k => onWork go f (Nat.succ k) args rest regs got site h
    | .ofNat target => onCall p go f target args passed rest regs got site h

def onTree (p : Program) (go : Go) (f : Routine) (t : Tree) (regs got : Known) (site : Nat)
    (h : HaleCommand.Heap) : Out :=
  match t with
  | .ret v => some (value regs got v,h)
  | .step e rest => onEvent p go f e rest regs got site h
  | .branch c yes no => onBranch go f c yes no regs got site h
  | _ => none

/-- One call of a routine. `site` numbers the events on the path, as
    the readers do. The budget bounds the depth of calls and events
    together, and a run that exhausts it has no result. -/
def Program.run (p : Program) : Nat → Go
  | 0 => fun _ _ _ _ _ _ => none
  | fuel+1 => onTree p (p.run fuel)
/-- A call from main, to a service or to a routine. -/
def Program.enter (p : Program) (target : Nat) (args : List (Option Nat)) (h : HaleCommand.Heap) :
    Out :=
  match p.roles.lookup target with
  | some role => serve h role args
  | none => do
    let g ← p.routines.lookup target
    tried (fun words => p.run 8192 g (g.read 0 g.start) (p.order.zip words) [] 0 h)
      [] (p.call target args h)

/-! ### Constructor values in the arenas

A value is the address of a cell that holds the address of its
constructor: a 32-bit tag, then the fields, eight bytes each. -/

def node (h : HaleCommand.Heap) (p tag : Nat) : Option Nat := do
  let q ← h.load p 8
  guard ((← h.load q 4) == tag)
  return q

/-- Field `i` of a constructor found by `node`. -/
def field (h : HaleCommand.Heap) (q i : Nat) : Option Nat := h.load (q+4+8*i) 8

def isWord (v : Option Nat) (x : BitVec 64) : Bool := v == some x.toNat

/-- The ways to read the words of a call as these arguments in order, with
    `omitted` of the arguments left out. Each way gives the words the
    routine may then read. The Boolean beside an argument says that every
    source call has the same word there. The compiler can build such a word
    into the function. The next argument then takes its place, or its
    register keeps an old word, which the routine may not read. -/
def passed : Nat → List (Bool × (Option Nat → Bool)) → List (Option Nat) → List (List (Option Nat))
  | 0, [], args => [args.map fun _ => none]
  | _+1, [], _ => []
  | omitted, (fixed,is) :: rest, args =>
    (match is args.head?.join, fixed with
      | true, _ => (passed omitted rest args.tail).map (args.head?.join :: ·)
      | false, true => (passed omitted rest args.tail).map (none :: ·)
      | false, false => []) ++
    match fixed, omitted with
      | true, omitted+1 => passed omitted rest args
      | _, _ => []

/-- The ways to take a call for one of the source's. Those that leave out
    fewer arguments come first. -/
def ways (asks : Nat → List (List (Option Nat) × Returns)) :
    Nat → Nat → List (List (Option Nat) × Returns)
  | 0, _ => []
  | n+1, omitted => asks omitted ++ ways asks n (omitted+1)

end HaleProgram
