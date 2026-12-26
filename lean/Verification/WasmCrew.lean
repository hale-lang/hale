/- The linked Wasm32 code of a command with several workers. Wasm32 has
   no threads here: `main` makes each worker's locus, stores its fields
   and calls the worker's `run`, one worker after another. A send still
   goes through the bus, so which message is delivered when is still open.

   A function is read as code over registers, by the reader a native
   worker is read with. The registers are the result and the arguments of
   a call, the slots of the operand stack, and the locals. A place is
   the position of an instruction, a phase of it, and the height of the
   operand stack there. A call has three phases: its arguments leave the
   stack, it is made, and its result is put on the stack. A block or a
   loop is entered, and left by a branch, only with an empty stack, so a
   branch needs no more than the position it goes to.

   A word of 32 bits is kept with a zero upper half. An address in a
   locus or in the frame is kept as that base and a distance. The base is
   somewhere in the memory, so the distance of a word that is in the
   locus does not wrap. -/
namespace HaleRaster
namespace Crew
namespace Linear
open HaleWord HaleRaster.Native HaleWasm
open HaleTrace (Event Next Test)

def arguments := 12
def slots := 16

def place (p : Nat) (phase : Nat := 0) (height : Nat := 0) : Nat := p*128 + phase*32 + height

/-- A function: its own bytes, where its instructions start, how many
    parameters and other locals it has, where each branch goes, the
    functions it calls with how many arguments and results they take, and
    its constant globals. A position is counted from the start of the
    body: the module is a long number to look a byte up in. -/
structure Code where
  index : Nat
  bytes : Bytes
  start : Nat
  parameters : Nat
  locals : Nat
  jumps : List (Nat × Nat)
  calls : List (Nat × Nat × Bool)
  globals : List (Nat × Nat)

/-- The registers: the result of a call, the locals, the slots of the
    stack, and the arguments of a call. -/
def Code.localAt (_ : Code) (i : Nat) : Nat := 1 + i
def Code.slot (c : Code) (d : Nat) : Nat := 1 + c.parameters + c.locals + d
def Code.argument (c : Code) (i : Nat) : Nat := c.slot (slots + i)

/-- The end of an instruction's operands. Other instructions are refused. -/
def past (b : Bytes) (op p : Nat) : Option Nat :=
  let one := (read b p).map (·.2)
  if op == 0x02 || op == 0x03 then if byte b p == 0x40 then some (p+1) else none
  else if [0x00,0x0b,0x0f,0x1a,0x1b].contains op || 0x45 ≤ op && op ≤ 0xc4 then some p
  else if [0x0c,0x0d,0x10,0x20,0x21,0x22,0x23,0x24,0x41].contains op then one
  else if op == 0x42 then (leb b p 10).map (·.2)
  else if 0x28 ≤ op && op ≤ 0x3e then one.bind fun q => (read b q).map (·.2)
  else none

/-- An open block: where a loop starts, or the branches to the end of a
    block that were met. -/
inductive Open where
  | loop (start : Nat)
  | block (waiting : List Nat)

/-- Where the branches of a function go, and what it calls. -/
def scan (b : Bytes) (stop : Nat) :
    Nat → Nat → List Open → List (Nat × Nat) → List Nat → Option (List (Nat × Nat) × List Nat)
  | 0, _, _, _, _ => none
  | fuel+1, p, opens, jumps, calls =>
    let op := byte b p
    match past b op (p+1) with
    | none => none
    | some q =>
    if q > stop then none else
    if op == 0x02 then scan b stop fuel q (.block [] :: opens) jumps calls
    else if op == 0x03 then scan b stop fuel q (.loop q :: opens) jumps calls
    else if op == 0x0b then
      match opens with
      | [] => if q == stop then some (jumps,calls) else none
      | .loop _ :: rest => scan b stop fuel q rest jumps calls
      | .block from_ :: rest => scan b stop fuel q rest (from_.map (·,q) ++ jumps) calls
    else if op == 0x0c || op == 0x0d then
      match read b (p+1) with
      | none => none
      | some (k,_) => match opens[k]? with
        | none => none
        | some (.loop start) => scan b stop fuel q opens ((p,start) :: jumps) calls
        | some (.block from_) => scan b stop fuel q (opens.set k (.block (p :: from_))) jumps calls
    else if op == 0x10 then
      match read b (p+1) with
      | none => none
      | some (f,_) => scan b stop fuel q opens jumps (if calls.contains f then calls else f :: calls)
    else scan b stop fuel q opens jumps calls

/-- The types of a function's arguments and whether it has a result. -/
def signature (m : Module) (f : Nat) : Option (Nat × Bool) := do
  let p ← if f < m.imported then do
      let i ← findSection m.bytes 2 8 64
      let (_,p) ← read m.bytes i.lo
      let n ← imported m.bytes p f
      guard (n < m.typeCount)
      typeAt m.bytes m.types n
    else definedType m f
  guard (byte m.bytes p == 0x60)
  let args ← sized m.bytes (p+1)
  let results ← sized m.bytes args.hi
  let words := fun s : Span => (List.range (s.hi-s.lo)).all fun i =>
    let t := byte m.bytes (s.lo+i)
    t == 127 || t == 126
  guard (words args && words results && results.hi-results.lo ≤ 1 && args.hi-args.lo ≤ arguments)
  return (args.hi-args.lo,results.hi != results.lo)
where
  imported (b : Bytes) (p : Nat) : Nat → Option Nat
    | 0 => do
      let modName ← sized b p
      let name ← sized b modName.hi
      return (← read b (name.hi+1)).1
    | n+1 => do
      let modName ← sized b p
      let name ← sized b modName.hi
      imported b (← read b (name.hi+1)).2 n

/-- The groups of a function's locals. -/
def grouped (b : Bytes) : Nat → Nat → Nat → Option (Nat × Nat)
  | 0, p, n => some (p,n)
  | k+1, p, n => do
    let (many,q) ← read b p
    guard (byte b q == 127 || byte b q == 126)
    grouped b k (q+1) (n+many)

/-- The code of a body. -/
def compile (m : Module) (f : Nat) (parameters : Nat) (body : Span) : Option Code := do
  let size := body.hi-body.lo
  let b : Bytes := ⟨size,(m.bytes.data >>> (8*body.lo)) % 2^(8*size)⟩
  let (groups,p) ← read b 0
  let (start,locals) ← grouped b groups p 0
  let (jumps,calls) ← scan b size size start [] [] []
  let calls ← calls.mapM fun f => (signature m f).map (f,·)
  -- The bases of the data and of the table of functions.
  let globals := [1,3].filterMap fun i => (baseGlobal m.bytes i).map (i,·)
  guard (parameters+locals ≤ 100)
  return ⟨f,b,start,parameters,locals,jumps,calls,globals⟩

/-- The names of the module's functions, as bytes of their own. -/
def symbols (b : Bytes) : Option Bytes := do
  let names ← namedSection b 8 b.size true none 65
  let table ← namedSection b (names.lo+5) names.hi false none 65
  let size := table.hi-table.lo
  return ⟨size,(b.data >>> (8*table.lo)) % 2^(8*size)⟩

/-- The one function of a name. It may not be exported. -/
def named (b : Bytes) (name : String) : Option Nat := do
  let name := name.toUTF8.data.toList.map UInt8.toNat
  let exports ← findSection b 7 8 64
  let (n,p) ← read b exports.lo
  guard (findExport b name p n).isNone
  let table ← symbols b
  let (count,q) ← read table 0
  guard (count ≤ 1024)
  namedIndex table name q table.size none count

/-- The private function of a name. -/
def compiled (b : Bytes) (name : String) : Option Code := do
  let m ← openModule b
  let f ← named b name
  guard (f ≥ m.imported)
  compile m f (← signature m f).1 (← m.bodies[f-m.imported]?)

/-- The command, which the exported `main` goes on to. -/
def command (b : Bytes) : Option Code := do
  let m ← openModule b
  compile m 0 2 (← forwarded m).2

/-- The function at a place of the module's only table. -/
def entered (b : Bytes) (i : Nat) : Option Nat := do
  let s ← findSection b 9 8 64
  let p ← expect b s.lo [1,0,0x41]
  let (first,p) ← nonnegative b p
  let (n,p) ← read b (← expect b p [0x0b])
  guard (first ≤ i && i < first+n)
  nthIndex b p (i-first)

/-- Whether a 32-bit word is an address with a base. -/
def based : Sym → Bool
  | .frame _ | .image _ => true
  | .arg r => 700 ≤ r && r ≤ self || r == message
  | .plus b _ => based b
  | .add a b => based a || based b
  | _ => false

def bit (rel : HaleTrace.Rel) (a b : Sym) : Sym := .pick 8 rel a b (.lit 1) (.lit 0)

def negated : Sym → Sym
  | .pick n rel a b (.lit 1) (.lit 0) => .pick n rel a b (.lit 0) (.lit 1)
  | .pick n rel a b (.lit 0) (.lit 1) => .pick n rel a b (.lit 1) (.lit 0)
  | t => bit .eq t (.lit 0)

/-- The test that a word is not zero, and whether it is to be turned. -/
def truth : Sym → Test × Bool
  | .pick n rel a b (.lit 1) (.lit 0) => (⟨n,a,b,rel⟩,true)
  | .pick n rel a b (.lit 0) (.lit 1) => (⟨n,a,b,rel⟩,false)
  | t => (⟨8,t,.lit 0,.eq⟩,false)

/-- A sum, with a literal as a distance. -/
def plus (bits : Nat) (a b : Sym) : Sym :=
  match a, b with
  | .lit x, .lit y => .lit ((x+y) % 2^bits)
  | a, .lit n => a.offset (HaleTrace.signed n bits)
  | .lit n, b => b.offset (HaleTrace.signed n bits)
  | a, b => .add a b

/-- Whether an address the code forms is one the machine has: a 32-bit
    word adds and subtracts modulo 2^32, and the reading keeps an address
    as a base and a distance. An address of the image stays below 2^32,
    and a distance from a block or the frame below 2^24, so no sum wraps
    in a memory of at most 2^31 bytes. -/
def bounded (t : Sym) : Bool :=
  match fold t with
  | .image x => 0 ≤ x && x < 2^32
  | .frame o => -(2^24) < o && o < 2^24
  | .plus _ d => -(2^24) < d && d < 2^24
  | _ => true

/-- A binary operation. An address is only added to, or has a literal
    taken from it, and stays one the machine has. -/
def binary (op : Nat) (a b : Sym) : Option Sym :=
  let bases := based a || based b
  let order := fun rel x y => if bases then none else some (bit rel x y)
  let short := fun t : Sym => t.low32
  match op with
  | 0x6a => if based a && based b then none else
      let t := plus 32 a b
      if bases then (if bounded t then some t else none) else some (short t)
  | 0x6b => match based a, based b, b with
    | true, _, .lit n =>
      let t := a.offset (-(HaleTrace.signed n 32))
      if bounded t then some t else none
    | false, false, _ => some (short (.sub a b))
    | _, _, _ => none
  | 0x7c => if bases then none else some (plus 64 a b)
  | 0x7d => if bases then none else match b with
    | .lit n => some (plus 64 a (.lit ((2^64 - n % 2^64) % 2^64)))
    | b => some (.sub a b)
  | 0x6c => if bases then none else some (short (.mul a b))
  | 0x7e => if bases then none else some (.mul a b)
  | 0x71 | 0x83 => if bases then none else some (.band a b)
  | 0x72 | 0x84 => if bases then none else some (.bor a b)
  | 0x73 | 0x85 => if bases then none else some (.bxor a b)
  | 0x74 => match b with | .lit n => if bases then none else some (short (.shl a (n%32))) | _ => none
  | 0x76 => match b with | .lit n => if bases then none else some (.shr a (n%32)) | _ => none
  | 0x86 => match b with | .lit n => if bases then none else some (.shl a (n%64)) | _ => none
  | 0x88 => match b with | .lit n => if bases then none else some (.shr a (n%64)) | _ => none
  -- Words of 32 bits have a zero upper half, so their unsigned order is
  -- the signed one of the whole words.
  | 0x46 | 0x51 => order .eq a b
  | 0x47 | 0x52 => (order .eq a b).map negated
  | 0x49 | 0x53 => order .lt a b
  | 0x4b | 0x55 => order .lt b a
  | 0x4d | 0x57 => order .le a b
  | 0x4f | 0x59 => order .le b a
  | _ => none

/-- The state with the stack at a height. The slots from there on hold
    nothing that is read again, so those at the front of the list go. -/
def Code.lower (c : Code) (d : Nat) (s : State) : State :=
  {s with regs := s.regs.dropWhile fun e => e.1 ≥ c.slot d}

/-- A register with a new word, in its place in the list. -/
def written (r : Nat) (v : Sym) : List (Nat × Sym) → List (Nat × Sym)
  | [] => [(r,v)]
  | e :: es => if e.1 == r then (r,v) :: es else e :: written r v es

/-- The state where the stack is empty. -/
def Code.emptied (c : Code) (s : State) : State :=
  {s with regs := s.regs.filter fun e => e.1 < c.slot 0}

def Code.step (c : Code) (pc : Nat) (s : State) : Option Next :=
  let b := c.bytes
  if pc == 0 then
    -- The arguments are the first locals, and the others are zero.
    some (.go (place c.start) {s with regs := (List.range (c.parameters+c.locals)).map fun i =>
      (c.localAt i,if i < c.parameters then s.get (c.argument i) else .lit 0)})
  else
  let p := pc / 128
  let phase := pc / 32 % 4
  let d := pc % 32
  if p < c.start || p ≥ b.size then none else
  let op := byte b p
  let top := fun i => s.get (c.slot (d-1-i))
  let q := (past b op (p+1)).getD 0
  let next := fun d s => some (Next.go (place q 0 d) s)
  -- Take `n` words off the stack and put one on it.
  let push := fun n v (s : State) =>
    if n ≤ d && d-n < slots then next (d-n+1) ((c.lower (d-n) s).put (c.slot (d-n)) v) else none
  if q == 0 then none
  else if op == 0x20 then do
    let (i,_) ← read b (p+1)
    guard (i < c.parameters+c.locals)
    push 0 (s.get (c.localAt i)) s
  else if op == 0x41 then do push 0 (.lit (← integer b (p+1) 32).1) s
  else if op == 0x42 then do push 0 (.lit (← integer b (p+1) 64).1) s
  else if op == 0x21 || op == 0x22 then do
    let (i,_) ← read b (p+1)
    guard (d ≥ 1 && i < c.parameters+c.locals)
    let left := if op == 0x21 then d-1 else d
    let s' := c.lower left s
    next left {s' with regs := written (c.localAt i) (top 0) s'.regs}
  else if op == 0x23 then do
    let (i,_) ← read b (p+1)
    if i == 0 then push 0 (.frame s.sp) s
    else push 0 (.image (← c.globals.lookup i)) s
  else if op == 0x24 then do
    let (0,_) ← read b (p+1) | none
    let .frame o := top 0 | none
    guard (d ≥ 1 && o ≤ 0)
    next (d-1) {c.lower (d-1) s with sp := o, frame := s.frame.filter (·.1 ≥ o)}
  else if op == 0x10 then do
    let f := (← read b (p+1)).1
    let (count,result) ← c.calls.lookup f
    if phase == 0 then
      guard (count ≤ d)
      let given := (List.range arguments).map fun i =>
        (c.argument i,if i < count then s.get (c.slot (d-count+i)) else .lit 0)
      return .go (place p 1 (d-count)) {s with regs := given ++ s.regs}
    else if phase == 2 then
      if result then push 0 (s.get 0) s else next d s
    else none
  else if 0x28 ≤ op && op ≤ 0x3e then do
    let (_,r) ← read b (p+1)
    let (o,_) ← read b r
    match op with
    | 0x28 | 0x29 | 0x2d =>
      guard (d ≥ 1)
      (c.lower (d-1) s).load (fold ((top 0).offset o))
        (if op == 0x29 then 8 else if op == 0x28 then 4 else 1) (c.slot (d-1)) (place q 0 d)
    | 0x36 | 0x37 =>
      guard (d ≥ 2)
      let bytes : Nat := if op == 0x37 then 8 else 4
      let v := fold (top 0)
      let s' := c.lower (d-2) s
      match fold ((top 1).offset o) with
      | .frame o =>
        -- A word of 32 bits is whole in its slot.
        guard (o ≥ s.sp && o+bytes ≤ 0)
        guard (s.frame.all fun e => e.1 == o && e.2.1 == bytes || o+bytes ≤ e.1 || e.1+e.2.1 ≤ o)
        next (d-2) {s' with frame := (o,bytes,v) :: s.frame.filter fun e => e.1 != o}
      | a => some (.emit (.store a bytes v) (place q 0 (d-2)) {s' with site := s.site+1})
    | _ => none
  else if op == 0x0b || op == 0x0f then
    if op == 0x0f || p+1 == b.size then
      if d == 0 && s.sp == 0 then some (.done (.ret (.lit 0))) else none
    else next d s
  else if op == 0x02 || op == 0x03 then if d == 0 then next 0 (c.emptied s) else none
  else if op == 0x0c then do
    guard (d == 0)
    return .go (place (← c.jumps.lookup p)) (c.emptied s)
  else if op == 0x0d then do
    let to := place (← c.jumps.lookup p)
    let t := top 0
    guard (d == 1 && !based t)
    let (test,straight) := truth t
    let s := c.emptied s
    return if straight then .fork test to (place q) s else .fork test (place q) to s
  else if op == 0x1a then if d ≥ 1 then next (d-1) (c.lower (d-1) s) else none
  else if op == 0x1b then do
    let t := top 0
    guard (d ≥ 3 && !based t)
    let (test,straight) := truth t
    let (x,y) := if straight then (top 2,top 1) else (top 1,top 2)
    push 3 (.pick test.bytes test.rel test.a test.b x y) s
  else if op == 0x45 || op == 0x50 || op == 0xa7 || op == 0xad then do
    let t := top 0
    guard (d ≥ 1 && !based t)
    push 1 (if op == 0xa7 then t.low32 else if op == 0xad then t else negated t) s
  else do
    guard (d ≥ 2)
    push 2 (← binary op (fold (top 1)) (fold (top 0))) s

def Code.call (c : Code) (pc : Nat) : Option (Int × Nat) := do
  guard (pc / 32 % 4 == 1 && byte c.bytes (pc/128) == 0x10)
  let (f,_) ← read c.bytes (pc/128+1)
  return ((f : Int),pc+32)

def Code.arch (c : Code) : Arch where
  registers := c.argument arguments
  keep := (List.range (c.parameters+c.locals+slots)).map (1+·)
  step := c.step
  call := c.call
  first := c.argument 0
  printed s := do
    let .frame o := s.get (c.argument 1) | none
    let (8,v) ← s.frame.lookup o | none
    return v
  ready _ := true

def Code.forms (c : Code) : Forms where
  more _ _ _ pc s := c.step pc s
  returns _ pc := pc != 0 && pc / 32 % 4 == 0 &&
    (byte c.bytes (pc/128) == 0x0f || byte c.bytes (pc/128) == 0x0b && pc/128+1 == c.bytes.size)
  branch _ _ := none
  arguments := (List.range arguments).map c.argument

/-- The module's data: the address, the length and the bytes of each
    segment, as the reader of a crew looks at them. -/
def segments (b : Bytes) : Option (List (Nat × Nat × Nat)) := do
  let d ← findSection b 11 8 64
  let (n,p) ← read b d.lo
  guard (n ≤ 64)
  go d.hi n p
where
  go (stop : Nat) : Nat → Nat → Option (List (Nat × Nat × Nat))
    | 0, p => if p == stop then some [] else none
    | n+1, p => do
      let (start,q) ← nonnegative b (← expect b p [0,0x41])
      let s ← sized b (← expect b q [0x0b])
      let size := s.hi-s.lo
      return (start,size,(b.data >>> (8*s.lo)) % 2^(8*size)) :: (← go stop n s.hi)

/-- The host's `puts` and `printf` are the only imports, in this order. -/
def hosted (b : Bytes) : Option Unit := do
  let i ← findSection b 2 8 64
  let p ← expect b i.lo [2,3,101,110,118,4,112,117,116,115,0]
  let (line,q) ← read b p
  let r ← expect b q [3,101,110,118,6,112,114,105,110,116,102,0]
  let (fmt,last) ← read b r
  let m ← openModule b
  guard (m.imported == 2 && last == i.hi && line < m.typeCount && fmt < m.typeCount)
  guard (matchesAt b (← typeAt b m.types line) [96,1,127,1,127])
  guard (matchesAt b (← typeAt b m.types fmt) [96,2,127,127,1,127])

/-- The code is read from the module, so there is no image. -/
def nowhere : HaleCommand.Image := ⟨0,0,0,[],[],[],[],[],0,0,[]⟩

/-! ### `main` -/

/-- The services `main` calls that its reading has to know. -/
structure Starts where
  -- They give a block of the arena of its own.
  allocate : List Int
  -- It gives the pool of the thread, and `main` runs on none.
  pool : Int
  fill : Int
  copy : Int
  -- It has the bus call a handler for a subject.
  register : Int
  -- The first call of it is the end of the reading.
  drain : Int
  -- Those that write nothing in a locus.
  quiet : List Int
  -- The module's data. Nothing is stored over it.
  data : List (Nat × Nat × Nat)
  -- Where the shadow stack starts: a store to an address of the image
  -- is below it, in static memory under the stack.
  static : Nat := 0

/-- The runtime's functions that `main` calls before the first worker
    starts and that are no step of a crew. -/
def preparing : List String :=
  ["lotus_env_init", "lotus_bus_wire_decoder", "lotus_arena_create_labeled",
   "lotus_bus_queue_create", "lotus_bus_set_queue", "lotus_bus_hold_delivery",
   "lotus_mailbox_get_current", "lotus_bus_declare_subject_payload", "lotus_bus_ready"]

/-- Those that a worker or the handler calls. -/
def working : List String :=
  ["lotus_arena_create_subregion", "lotus_arena_destroy", "lotus_caller_arena_or_global",
   "lotus_set_caller_arena", "lotus_bus_queue_drain"]

def service (b : Bytes) (name : String) : Option Int := (named b name).map Int.ofNat

def Starts.of (b : Bytes) : Option Starts := do
  return {
    allocate := ["lotus_arena_alloc", "lotus_arena_alloc_reusable"].filterMap (service b)
    pool := ← service b "lotus_coop_pool_current"
    fill := ← service b "memset"
    copy := (service b "memcpy").getD (-1)
    register := ← service b "lotus_bus_register_static"
    drain := ← service b "lotus_bus_queue_drain"
    quiet := preparing.filterMap (service b)
    data := ← segments b }

def quiet (b : Bytes) : Quiet := ⟨working.filterMap (service b),[],[]⟩

/-- What `main` stored in the blocks it was given, newest first: the
    block, the distance, how many bytes, and the word. A range of zeros is
    one word of its length. -/
abbrev Heap := List (Nat × Int × Nat × Sym)

/-- The block an address is in. -/
def object (a : Sym) (count : Nat) : Option (Nat × Int) :=
  (List.range count).findSome? fun k => (near (700+k) a).map (k,·)

def Heap.clear (h : Heap) (k : Nat) (o : Int) (n : Nat) : Heap :=
  h.filter fun e => e.1 != k || e.2.1 + e.2.2.1 ≤ o || o + n ≤ e.2.1

def Heap.zero (h : Heap) (k : Nat) (o : Int) : Bool :=
  h.any fun e => e.1 == k && e.2.1 ≤ o && o+8 ≤ e.2.1+e.2.2.1 && e.2.2.2 == .lit 0

/-- The words of a block that are literals, with those that have to be
    zero. -/
def Heap.fields (h : Heap) (k : Nat) (zero : List Int) : Option (List (Int × Nat × Sym)) := do
  guard (zero.all (h.zero k))
  return zero.map (fun o => (o,8,.lit 0)) ++ h.filterMap fun (i,o,n,v) => match v with
    | .lit x => if i == k && n == 8 && !zero.contains o then some (o,8,.lit x) else none
    | _ => none

/-- What `main` did so far. -/
structure Launch where
  blocks : Nat := 0
  -- The size of each block, as its allocation asked for it.
  sizes : List Nat := []
  heap : Heap := []
  -- Each handler: the subject number, the function and the block.
  takes : List (Nat × Nat × Nat) := []
  -- Each worker's `run`, with the words of its locus, newest first.
  runs : List (Int × List (Int × Nat × Sym)) := []
  -- The blocks when the first worker starts.
  before : Option Heap := none

/-- Whether `n` bytes from `o` lie in the function's own frame. -/
def inFrame (s : State) (o : Int) (n : Nat) : Bool := s.sp ≤ o && o + n ≤ 0

/-- Whether `main` may store `n` bytes at `x` of the image: below where
    the shadow stack starts and so below the heap, and clear of the data.
    That the stack does not grow down to it is a premise of the row. -/
def Starts.storable (t : Starts) (x : Int) (n : Nat) : Bool :=
  0 ≤ x && x + n ≤ t.static && t.data.all fun (a,size,_) => x + n ≤ a || (a+size : Nat) ≤ x

/-- Whether `n` bytes from `o` lie in block `k`. -/
def Launch.inside (l : Launch) (k : Nat) (o : Int) (n : Nat) : Bool :=
  0 ≤ o && o + n ≤ (l.sizes.getD k 0 : Nat)

/-- A write to a block, which has to lie inside it. A block with a
    handler is not written to once a worker has started. -/
def Launch.write (l : Launch) (k : Nat) (o : Int) (n : Nat) (v : Option Sym) : Option Launch :=
  if !l.inside k o n || l.before.isSome && l.takes.any (·.2.2 == k) then none else
  let rest := l.heap.clear k o n
  some {l with heap := match v with | some v => (k,o,n,v) :: rest | none => rest}

/-- Follow `main` to the first time it drains the bus. The position is
    that of the call. -/
def launched (c : Code) (b : Bytes) (t : Starts) (runs : List (Int × List Int)) :
    Nat → Nat → State → Launch → Option (Launch × Nat)
  | 0, _, _, _ => none
  | fuel+1, pc, s, l =>
    let a := c.arch
    let go := fun pc s l => launched c b t runs fuel pc (tidy a s) l
    let after := fun v => called a s v
    match a.call pc with
    | some (f,next) =>
      let argument := fun i => fold (s.get (c.argument i))
      if f == t.drain then some (l,pc/128)
      else if t.allocate.contains f then
        -- Its size is a literal below 2^31.
        match argument 1 with
        | .lit n => do
          guard (0 < n && n < 2^31)
          go next (after (some (.arg (700+l.blocks))))
            {l with blocks := l.blocks+1, sizes := l.sizes ++ [n]}
        | _ => none
      else if f == t.pool then go next (after (some (.lit 0))) l
      else if f == t.register then
        match argument 0, object (argument 2) l.blocks, argument 3 with
        | .lit id, some (k,0), .image i => do
          let h ← entered b i.toNat
          guard (i ≥ 0 && l.before.isNone)
          go next (after none) {l with takes := (id,h,k) :: l.takes}
        | _, _, _ => none
      else match runs.lookup f with
      | some zero => match object (argument 0) l.blocks with
        | some (k,0) => do
          let fields ← l.heap.fields k zero
          guard (l.takes.all (·.2.2 != k))
          go next (after none) {l with
            runs := (f,fields) :: l.runs
            before := some (l.before.getD l.heap)
            heap := l.heap.filter (·.1 != k)}
        | _ => none
      | none =>
        if f == t.fill || f == t.copy then
          match argument 2 with
          | .lit n =>
            -- A copy of zeros is a range of zeros. Any other is not known.
            let zeros := if f == t.fill then argument 1 == .lit 0 else
              match object (argument 1) l.blocks with
              | some (k,o) => l.inside k o n && n % 8 == 0 &&
                  (List.range (n/8)).all fun i => l.heap.zero k (o+8*(i:Int))
              | none => false
            -- Both give back where they wrote.
            let given := after (some (argument 0))
            match object (argument 0) l.blocks, argument 0 with
            | some (k,o), _ => (l.write k o n (if zeros then some (.lit 0) else none)).bind (go next given)
            | none, .frame o => do
              -- In the function's own frame, as a store to it has to be.
              guard (inFrame s o n)
              let rest := s.frame.filter fun e => e.1+e.2.1 ≤ o || o+n ≤ e.1
              let words := if zeros then (List.range (n/8)).map fun i : Nat => (o+8*Int.ofNat i,8,.lit 0) else []
              go next {given with frame := words ++ rest} l
            | _, _ => none
          | _ => none
        else if t.quiet.contains f && (List.range arguments).all fun i => !(s.get (c.argument i)).hasFrame then
          go next (after none) l
        else none
    | none =>
      match a.step pc s with
      | some (.go next s') => go next s' l
      | some (.emit (.load x n) next s') =>
        match object x l.blocks, s'.regs with
        | some (k,o), (r,_) :: rest =>
          go next (if n == 8 && l.heap.zero k o then {s' with regs := (r,.lit 0) :: rest} else s') l
        | _, _ => go next s' l
      | some (.emit (.store x n v) next s') =>
        match object x l.blocks, x with
        | some (k,o), _ => (l.write k o n (some v)).bind (go next s')
        | none, .image x =>
          -- Static memory: below the end of the static data, so clear of
          -- the shadow stack, and clear of the data itself.
          if t.storable x n then go next s' l else none
        | _, _ => none
      | some (.fork test yes no s') => (known test).bind fun r => go (if r then yes else no) s' l
      | _ => none

/-- Whether a function calls one of some others from a position on, or
    calls through the table, which may be to any of them. -/
def later (b : Bytes) (fs : List Int) : Nat → Nat → Bool
  | 0, _ => true
  | fuel+1, p =>
    if p ≥ b.size then false else
    match past b (byte b p) (p+1) with
    | none => true
    | some q =>
      byte b p == 0x11 ||
      byte b p == 0x10 && (read b (p+1)).any (fun r => fs.contains (r.1 : Int)) ||
        later b fs fuel q

/-- The global a module exports under a name. -/
def globalExport (b : Bytes) (name : List Nat) (p : Nat) : Nat → Option Nat
  | 0 => none
  | n + 1 => do
    let s ← sized b p
    let (i,q) ← read b (s.hi+1)
    if s.hi == s.lo + name.length && matchesAt b s.lo name then
      guard (byte b s.hi == 3)
      return i
    globalExport b name q n

/-- The initial value of `global 0`, the shadow stack's pointer: a
    mutable 32-bit word that starts at a literal. -/
def stackTop (b : Bytes) : Option Nat := do
  let g ← findSection b 6 8 64
  let (_,p0) ← read b g.lo
  let p1 ← expect b p0 [127,1,65]
  let (top,p2) ← nonnegative b p1
  guard (byte b p2 == 11)
  return top

/-- The workers in the order `main` starts them, each to its end before
    the next, with the words of its locus, up to its first drain. That
    code is no loop's, so it runs once, and the code of `main` after it
    makes no call of a worker's `run`, of the registration, or through
    the table. -/
def started (b : Bytes) (runs : List (String × List Int)) : Option Launch := do
  let t ← Starts.of b
  -- The shadow stack starts at `global 0`'s value, at or above the end of
  -- the module's static data and within a memory of at most 2^31 bytes.
  -- That it does not grow down into the data is a premise of the row.
  let top ← stackTop b
  let size ← memorySize b
  -- The heap, where the arena's blocks are, starts at `__heap_base`, at
  -- or above the stack.
  let exports ← findSection b 7 8 64
  let (n,p) ← read b exports.lo
  let heap ← baseGlobal b (← globalExport b ("__heap_base".toUTF8.data.toList.map UInt8.toNat) p n)
  guard (size ≤ 2^31 && (← staticLimit b) ≤ top && top ≤ heap && heap ≤ size)
  let t := {t with static := top}
  -- What runs before `main` stores nothing over the data either.
  let (boot,_) ← forwarded (← openModule b)
  guard (boot.writes.all fun w => t.data.all fun (a,size,_) => w.hi ≤ a || a+size ≤ w.lo)
  let c ← command b
  let runs ← runs.mapM fun (n,zero) => (named b n).map fun f => ((f : Int),zero)
  let (l,stop) ← launched c b t runs 65536 0 {} {}
  guard !(c.jumps.any fun j => j.2 ≤ j.1 && j.2 ≤ stop && stop < j.1)
  guard !(later c.bytes (t.register :: runs.map (·.1)) 65536 stop)
  return {l with runs := l.runs.reverse}

/-- Where a function calls another, with the place after each call. -/
def callers (b : Bytes) (f : Int) : Nat → Nat → List (Nat × Nat)
  | 0, _ => []
  | fuel+1, p =>
    if p ≥ b.size then [] else
    match past b (byte b p) (p+1) with
    | none => []
    | some q =>
      let rest := callers b f fuel q
      if byte b p == 0x10 && (read b (p+1)).any (fun r => (r.1 : Int) == f) then (p,q) :: rest else rest

/-- Where the reading may take cells to start: for each send, the
    innermost loop around it that starts after the send before, or else
    the place after that send. The reading decides whether they are. -/
def Code.enters (c : Code) (send : Int) : List Nat :=
  let calls := callers c.bytes send c.bytes.size c.start
  let loops := c.jumps.filter fun j => j.2 ≤ j.1
  let around := fun p after => (loops.filter fun j => j.2 ≤ p && p < j.1 && after ≤ j.2).foldl
    (fun n j => max n j.2) after
  let before := c.start :: calls.map (·.2)
  let first := (calls.zip before).map fun (x,after) => around x.1 after
  let last := calls.getLast?.toList.filterMap fun (p,q) =>
    if loops.any fun j => j.2 ≤ p && p < j.1 then none else some q
  (first ++ last).map (place ·)

/-- One worker, read with the words `main` gave it. There are as many
    as the source has, and they send to the number `main` registers the
    handler under. -/
def threaded (b : Bytes) (main : Option Launch) (workers i : Nat) (name topic : String)
    (bound draws : Nat) (order : List Nat) (cells : Nat) : Option Worked := do
  let l ← main
  let (f,fields) ← l.runs[i]?
  let [(subject,_,_)] := l.takes | none
  let code ← compiled b name
  guard (l.runs.length == workers && f == (code.index : Int))
  let draw ← service b "lotus_rand_next_int"
  let send ← service b "lotus_bus_dispatch_static"
  let p : Policy := {calls := (quiet b).calls, guards := [], locals := [], fields}
  let forms := code.forms
  worked (worker p forms (fun _ => code.arch) nowhere) forms nowhere
    {draw, bound, send, subject, topic, draws, enters := code.enters send, data := ← segments b, order}
    (cells+1)

/-- The handler, the only one `main` registers. Its image and its counter
    are zero when the first worker starts. -/
def collected (b : Bytes) (main : Option Launch) (zero : List Int) (counter : Int) (name : String)
    (order : List Nat) (header : List String) : Option Handled := do
  hosted b
  let l ← main
  let code ← compiled b name
  let [(_,f,k)] := l.takes | none
  guard (f == code.index)
  let h ← Crew.collected (fun _ => code.arch) code.forms (quiet b) zero counter nowhere [0] [1]
    (← segments b) order header
  let before ← l.before
  guard ((counter :: zero).all (before.zero k))
  guard ((List.range h.size).all fun i => before.zero k (h.base+8*(i:Int)))
  return h

end Linear
end Crew
end HaleRaster
