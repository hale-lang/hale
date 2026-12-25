/- A linked Wasm32 render whose cells compute in binary64.

   The command is read as `Raster.readCommand` reads an integer one: the
   start, the header lines and the teardown run on numbers, the code
   between cells runs on the locals' words, and one cell is read once
   with its draws and the locals it reads as inputs. Here a local of
   type f64 holds the 64 bits of its number, as Wasm keeps it, so the
   locals at each cell are words and a cell reads an f64 local as the
   binary64 value of its bits. The code between cells may make such a
   local from a word (`f64.convert_i64_s`) or a constant (`f64.const`),
   both exact.

   In a cell the operand stack holds words, comparisons of words,
   binary64 numbers (`HaleRaster.Float.Num`) and comparisons of numbers.
   A block left by a `br_if` on either kind of comparison joins each
   local the rest of the block wrote as the choice between the two. The
   line a cell prints is the conversion of a number to a word guarded by
   the compiler's range test: in range it is the number with its
   fraction dropped, out of range it is the least word, which the
   reading leaves without a line. The number has to be the draws'
   values added along a tree, scaled and offset, as
   `HaleRaster.Float.Execution` takes it. -/
namespace HaleWasm
open HaleWord HaleCommand
namespace RasterFloat

abbrev Num := HaleRaster.Float.Num

/-- A value of a cell: a word, an i32 (kept as a word), a comparison of
    words, a binary64 number, a comparison of two numbers (`left` below
    `right`, or equal to it when `closed`), or the word an in-range
    conversion makes of a number. -/
inductive Slot where
  | word (e : Expr)
  | half (e : Expr)
  | test (c : Cmp) (x y : Expr)
  | num (v : Num)
  | ftest (closed : Bool) (left right : Num)
  | trunc (v : Num)

/-- A local's type: 0x7f, 0x7e or 0x7c. -/
def Slot.kind : Slot → Nat
  | .half _ => 0x7f
  | .num _ => 0x7c
  | _ => 0x7e

/-! ### The entry -/

/-- The locals of a body, and its first instruction and end: the
    arguments' types, then each group's. An f64 local is allowed. -/
def locals (b : Bytes) (body : Span) (args : List Nat) : Option (Nat × List Nat) := do
  let (groups,q) ← read b body.lo
  guard (groups ≤ 64)
  let mut p := q
  let mut kinds := args
  for _ in [0:groups] do
    let (count,r) ← read b p
    let ty := byte b r
    guard (ty == 0x7f || ty == 0x7e || ty == 0x7c)
    guard (kinds.length + count ≤ args.length + 64)
    kinds := kinds ++ List.replicate count ty
    p := r+1
  guard (p < body.hi)
  return (p,kinds)

/-- As `Raster.setup`, for a `main` with f64 locals. -/
def setup (b : Bytes) (names : List (List Nat × Service)) (random : List Nat) :
    Option (Driver × Nat × Nat × List Nat × Nat) := do
  let m ← openModule b
  let i ← findSection b 2 8 64
  let p ← expect b i.lo [2,3,101,110,118,4,112,117,116,115,0]
  let (line,q) ← read b p
  let r ← expect b q [3,101,110,118,6,112,114,105,110,116,102,0]
  let (fmt,last) ← read b r
  guard (m.imported == 2 && last == i.hi && line < m.typeCount && fmt < m.typeCount)
  guard (matchesAt b (← typeAt b m.types line) [96,1,127,1,127])
  guard (matchesAt b (← typeAt b m.types fmt) [96,2,127,127,1,127])
  let (boot,body) ← forwarded m
  let (pc,kinds) ← locals b body [0x7f,0x7f]
  let size ← memorySize b
  let g ← findSection b 6 8 64
  let (_,p0) ← read b g.lo
  let p1 ← expect b p0 [127,1,65]
  let (top,p2) ← nonnegative b p1
  guard (byte b p2 == 11 && top ≤ size && (← baseGlobal b 1) == 0)
  let limit ← staticLimit b
  guard (limit ≤ top)
  let calls ← resolveCalls m true names
  let f ← privateIndex b random
  let rand ← entryBody m f [96,1,126,1,126]
  let (n,c) ← read b rand.lo
  let code ← localsEnd b c n
  guard (code < rand.hi && byte b code != 0 && !calls.any fun x => x.1 == f)
  return (⟨m,top,limit,[],calls,boot.writes⟩,pc,body.hi,kinds,f)

/-- Eight little-endian bytes. -/
def bytes8 (b : Bytes) (p : Nat) : Nat :=
  (List.range 8).foldr (fun i n => byte b (p+i) + 256 * n) 0

/-- The bits of the number a signed word converts to: zero is the
    positive zero. -/
def converted (v : Nat) : Option Nat :=
  let n : Int := if v ≥ 2^63 then (v : Int) - 2^64 else v
  let x := HaleRound.ofInt n
  if x = 0 then some 0 else HaleRound.bitsOf x

/-- As `Raster.control`, with the two exact ways the code between cells
    makes an f64 local's bits: a constant, and a word converted. -/
def control (d : Driver) (p stop : Nat) (s : Frame) (dirty : List Nat)
    (back : Option Bool) : Nat → Option (Nat × Frame × List Nat)
  | 0 => none
  | fuel+1 => do
    guard (p < stop)
    let b := d.module.bytes
    let op := byte b p
    if op == 3 then
      guard (back.isNone && s.stack.isEmpty)
      return (← expect b (p+1) [64],s,dirty)
    if op == 13 then
      let [flag] := s.stack | none
      guard (back == some (flag != 0))
      let (0,q) ← read b (p+1) | none
      return (← expect b q [11],{s with stack := []},dirty)
    if op == 0x86 then
      let k::x::rest := s.stack | none
      guard (k < queue && x < queue)
      let y := (BitVec.ofNat 64 x <<< (k%64)).toNat
      return ← control d (p+1) stop {s with stack := y::rest} dirty back fuel
    if op == 0x44 then
      return ← control d (p+9) stop {s with stack := bytes8 b (p+1) :: s.stack} dirty back fuel
    if op == 0xb9 then
      let x::rest := s.stack | none
      guard (x < queue)
      return ← control d (p+1) stop {s with stack := (← converted x) :: rest} dirty back fuel
    guard ([32,33,34,66,80,81,82,124,125,132].contains op)
    let (v,q) ← decodeArg b op (p+1)
    guard (op != 32 || !dirty.contains v)
    let dirty := if op == 33 || op == 34 then dirty.erase v else dirty
    control d q stop (← nextFrame d s op v) dirty back fuel

/-! ### A cell -/

/-- A word divided by `2^k`, toward zero, as `i64.div_s` divides. -/
def halved (x : Expr) (k : Nat) : Expr :=
  .pick .lt x (.lit 0) (.sub (.lit 0) (.shr (.sub (.lit 0) x) k)) (.shr x k)

/-- A word shifted right by `k`, the sign filled in, as `i64.shr_s`. -/
def signedShift (x : Expr) (k : Nat) : Expr :=
  .pick .lt x (.lit 0) (.bor (.shr x k) (.lit (BitVec.ofNat 64 (2^64 - 2^(64 - k))))) (.shr x k)

structure Fork where
  test : Slot
  saved : List Slot
  changed : List Nat := []

structure Decode where
  pc : Nat
  stop : Nat
  locals : List Slot
  kinds : List Nat
  stack : List Slot := []
  draws : Nat := 0
  reads : List Nat := []
  writes : List Nat := []
  block : Bool := false
  fork : Option Fork := none

/-- Each local the skipped part of a block wrote is the choice the test
    makes between its value where the branch is taken and where it is
    not. Words join on a test of words, numbers on a test of numbers. -/
def join (s : Decode) : Option Decode := do
  guard (s.block && s.stack.isEmpty)
  let mut xs := s.locals
  if let some k := s.fork then
    for i in k.changed.eraseDups do
      let a ← k.saved[i]?
      let z ← xs[i]?
      let v ← match k.test, a, z with
        | .test c x y, .word a, .word z => some (Slot.word (.pick c x y a z))
        | .ftest closed l r, .num a, .num z => some (Slot.num (.pick closed l r a z))
        | _, _, _ => none
      xs := xs.set i v
  return {s with block := false, fork := none, pc := s.pc+1, locals := xs}

/-- The comparison an f64 instruction makes of its two operands. -/
def ftest (op : Nat) (x y : Num) : Option Slot :=
  match op with
  | 0x63 => some (.ftest false x y)
  | 0x64 => some (.ftest false y x)
  | 0x65 => some (.ftest true x y)
  | 0x66 => some (.ftest true y x)
  | _ => none

/-- One instruction that is not a branch, a block or a call. -/
def step (b : Bytes) (s : Decode) : Option Decode := do
  let op := byte b s.pc
  let p := s.pc+1
  if op == 0x20 || op == 0x21 || op == 0x22 then
    let (i,q) ← read b p
    let old ← s.locals[i]?
    let kind ← s.kinds[i]?
    if op == 0x20 then
      let reads := if s.writes.contains i then s.reads else i :: s.reads
      return {s with pc := q, stack := old :: s.stack, reads}
    let v :: rest := s.stack | none
    guard (v.kind == kind)
    -- A conditional first write would need the value from before the
    -- block where the branch is taken.
    guard (s.fork.isNone || s.writes.contains i)
    let fork := s.fork.map fun k => {k with changed := i :: k.changed}
    return {s with pc := q, stack := (if op == 0x21 then rest else s.stack),
                   locals := s.locals.set i v, writes := i :: s.writes, fork}
  if op == 0x01 then return {s with pc := p}
  if op == 0x1a then
    let _ :: rest := s.stack | none
    return {s with pc := p, stack := rest}
  if op == 0x42 then
    let (v,q) ← leb b p 10
    let n := BitVec.ofNat 64 v
    let x := if byte b (q-1) >= 64 then n - BitVec.ofNat 64 (2^(7*(q-p))) else n
    return {s with pc := q, stack := .word (.lit x) :: s.stack}
  if op == 0x44 then
    let v ← HaleRound.ofBits (bytes8 b p)
    return {s with pc := p+8, stack := .num (.lit v) :: s.stack}
  if op == 0x1b then
    match s.stack with
    | .test c x y :: .word no :: .word yes :: rest =>
      return {s with pc := p, stack := .word (.pick c x y yes no) :: rest}
    | .ftest closed l r :: .num no :: .num yes :: rest =>
      return {s with pc := p, stack := .num (.pick closed l r yes no) :: rest}
    | _ => none
  if op == 0xad then
    let .test c x y :: rest := s.stack | none
    return {s with pc := p, stack := .word (.pick c x y (.lit 1) (.lit 0)) :: rest}
  if op == 0xb9 then
    let .word x :: rest := s.stack | none
    return {s with pc := p, stack := .num (.word x) :: rest}
  match s.stack with
  | .num y :: .num x :: rest =>
    if let some t := ftest op x y then return {s with pc := p, stack := t :: rest}
    let v ← match op with
      | 0xa0 => some (HaleRaster.Float.Num.add x y)
      | 0xa1 => some (HaleRaster.Float.Num.sub x y)
      | 0xa2 => some (HaleRaster.Float.Num.mul x y)
      | 0xa3 => some (HaleRaster.Float.Num.div x y)
      | _ => none
    return {s with pc := p, stack := .num v :: rest}
  | .word y :: .word x :: rest =>
    if let some cmp := signedCmp op then
      return {s with pc := p, stack := .test cmp x y :: rest}
    let z ← match op with
      | 0x7c => some (Expr.add x y)
      | 0x7d => some (Expr.sub x y)
      | 0x7e => some (Expr.mul x y)
      | 0x83 => some (Expr.band x y)
      | 0x84 => some (Expr.bor x y)
      | 0x85 => some (Expr.bxor x y)
      | 0x86 | 0x87 | 0x88 => do
        let .lit shift := y | none
        let k := shift.toNat % 64
        pure (if op == 0x86 then Expr.shl x k
          else if op == 0x88 then Expr.shr x k
          else if k == 0 then x else signedShift x k)
      | 0x7f => do
        -- Division by a power of two, toward zero.
        let .lit d := y | none
        let k := d.toNat.log2
        guard (d.toNat == 2^k && 0 < k && k < 63)
        pure (halved x k)
      | _ => none
    return {s with pc := p, stack := .word z :: rest}
  | _ => none

/-- The least word as `i64.const` encodes it: nine bytes of 0x80, then
    0x7f. -/
def leastWord : List Nat := List.replicate 9 0x80 ++ [0x7f]

/-- The bits of 2^63. -/
def wordRange : Nat := 0x43e0000000000000

/-- The compiler's guarded conversion of a number to a word, starting at
    the first of its two blocks: the number is computed and kept in
    local `t`, and local `w` gets its conversion where it is below 2^63 in
    size and the least word elsewhere. -/
def guarded (b : Bytes) (s : Decode) : Nat → Option Decode
  | 0 => none
  | fuel+1 => do
    guard (s.pc < s.stop)
    if byte b s.pc == 0x22 && byte b (s.pc+2) == 0x99 then
      let (t,q) ← read b (s.pc+1)
      let .num y :: rest := s.stack | none
      let q ← expect b q ([0x99,0x44] ++ (List.range 8).map (fun i => (wordRange >>> (8*i)) % 256) ++
        [0x63,0x45,0x0d,0x00,0x20])
      let (t',q) ← read b q
      let q ← expect b q [0xb0,0x21]
      let (w,q) ← read b q
      let q ← expect b q ([0x0c,0x01,0x0b,0x42] ++ leastWord ++ [0x21])
      let (w',q) ← read b q
      let q ← expect b q [0x0b]
      guard (t == t' && w == w' && t != w)
      guard (s.kinds[t]? == some 0x7c && s.kinds[w]? == some 0x7e)
      return {s with pc := q, stack := rest, writes := t :: w :: s.writes,
                     locals := (s.locals.set t (.num y)).set w (.trunc y)}
    guarded b (← step b s) fuel

/-- One instruction of a cell. -/
def instruction (b : Bytes) (random bound count : Nat) (s : Decode) : Option Decode := do
  let op := byte b s.pc
  let p := s.pc+1
  if op == 2 then
    guard (!s.block && s.stack.isEmpty && byte b p == 64)
    if byte b (p+1) == 2 && byte b (p+2) == 64 then
      return ← guarded b {s with pc := p+3} 256
    return {s with block := true, pc := p+1}
  if op == 11 then return ← join s
  if op == 13 then
    guard (s.block && s.fork.isNone)
    let [t] := s.stack | none
    match t with
    | .test .. | .ftest .. => pure ()
    | _ => none
    let (0,q) ← read b p | none
    return {s with fork := some ⟨t,s.locals,[]⟩, pc := q, stack := []}
  if op == 16 then
    let (f,q) ← read b p
    let .word (.lit v) :: rest := s.stack | none
    guard (s.fork.isNone && f == random && v.toNat == bound && s.draws < count)
    return {s with draws := s.draws+1, pc := q, stack := .word (.input s.draws) :: rest}
  step b s

/-- A cell as read: the number whose conversion it prints, the locals it
    reads before it writes them and those it writes, the local that holds
    the address of the print's argument, and where the code between
    cells starts. -/
structure Cell where
  printed : Num
  reads : List Nat
  writes : List Nat
  address : Nat
  next : Nat

def decode (d : Driver) (random bound count : Nat) (s : Decode) : Nat → Option Cell
  | 0 => none
  | fuel+1 => do
    let b := d.module.bytes
    guard (s.pc < s.stop)
    if byte b s.pc != 55 then
      return ← decode d random bound count (← instruction b random bound count s) fuel
    guard (!s.block && s.draws == count)
    let [.trunc y, .half (.input addr)] := s.stack | none
    guard (addr ≥ count)
    let (off,p) ← decodeArg b 55 (s.pc+1)
    let (1,g) ← read b (← expect b p [35]) | none
    let q ← expect b g [65]
    let (fmt,r) ← integer b q 32
    d.literal fmt [37,108,108,100,10,0]
    let u ← expect b r [106,32]
    let (i,v) ← read b u
    guard (i == addr-count && off == 0)
    let (1,w) ← read b (← expect b v [16]) | none
    let next ← expect b w [26]
    let writes := s.writes.eraseDups
    guard (s.reads.all fun j => !writes.contains j)
    return ⟨y,s.reads.eraseDups,writes,i,next⟩

/-- The cell at `pc`: each local an input past the draws, read as the
    number its bits hold where it is an f64. -/
def cell (d : Driver) (pc stop : Nat) (kinds : List Nat) (random bound count : Nat) : Option Cell :=
  let locals := kinds.zipIdx.map fun (k,i) =>
    let e := Expr.input (count+i)
    if k == 0x7f then Slot.half e else if k == 0x7c then Slot.num (.bits e) else Slot.word e
  decode d random bound count {pc, stop, locals, kinds} 1024

/-! ### From the cell's number to the comparison's -/

/-- The draws an expression reads. -/
def Expr.draws (count : Nat) : Expr → List Nat
  | .input i => if i < count then [i] else []
  | .clip x | .shl x _ | .shr x _ => Expr.draws count x
  | .add x y | .sub x y | .mul x y | .band x y | .bor x y | .bxor x y =>
    Expr.draws count x ++ Expr.draws count y
  | .pick _ a b x y => Expr.draws count a ++ Expr.draws count b ++ Expr.draws count x ++
      Expr.draws count y
  | .lit _ | .host => []

def Num.draws (count : Nat) : Num → List Nat
  | .word e | .bits e => Expr.draws count e
  | .add a b | .sub a b | .mul a b | .div a b => Num.draws count a ++ Num.draws count b
  | .pick _ l r h m => Num.draws count l ++ Num.draws count r ++ Num.draws count h ++
      Num.draws count m
  | .lit _ | .input _ => []

/-- An expression over the comparison's words: draw `k`, where it is
    given, is the first, and local `i` the one after. Another draw has
    none. -/
def Expr.rebase (count : Nat) (k : Option Nat) : Expr → Option Expr
  | .input i =>
    if i ≥ count then some (.input (1 + (i - count)))
    else if k == some i then some (.input 0) else none
  | .clip x => (Expr.rebase count k x).map .clip
  | .shl x n => (Expr.rebase count k x).map (.shl · n)
  | .shr x n => (Expr.rebase count k x).map (.shr · n)
  | .add x y => do pure (.add (← Expr.rebase count k x) (← Expr.rebase count k y))
  | .sub x y => do pure (.sub (← Expr.rebase count k x) (← Expr.rebase count k y))
  | .mul x y => do pure (.mul (← Expr.rebase count k x) (← Expr.rebase count k y))
  | .band x y => do pure (.band (← Expr.rebase count k x) (← Expr.rebase count k y))
  | .bor x y => do pure (.bor (← Expr.rebase count k x) (← Expr.rebase count k y))
  | .bxor x y => do pure (.bxor (← Expr.rebase count k x) (← Expr.rebase count k y))
  | .pick c a b x y => do
    pure (.pick c (← Expr.rebase count k a) (← Expr.rebase count k b) (← Expr.rebase count k x)
      (← Expr.rebase count k y))
  | .lit n => some (.lit n)
  | .host => none

def Num.rebase (count : Nat) (k : Option Nat) : Num → Option Num
  | .word e => (Expr.rebase count k e).map .word
  | .bits e => (Expr.rebase count k e).map .bits
  | .add a b => do pure (.add (← Num.rebase count k a) (← Num.rebase count k b))
  | .sub a b => do pure (.sub (← Num.rebase count k a) (← Num.rebase count k b))
  | .mul a b => do pure (.mul (← Num.rebase count k a) (← Num.rebase count k b))
  | .div a b => do pure (.div (← Num.rebase count k a) (← Num.rebase count k b))
  | .pick c l r h m => do
    pure (.pick c (← Num.rebase count k l) (← Num.rebase count k r) (← Num.rebase count k h)
      (← Num.rebase count k m))
  | .lit v => some (.lit v)
  | .input _ => none

/-- The tree in which the cell adds its draws' values, and each draw's
    value over the comparison's words: a part that reads one draw is that
    draw's value. -/
def shape (count : Nat) : Num → Option (HaleRaster.Float.Shape × List (Nat × Num))
  | .add a b =>
    match (Num.draws count (.add a b)).eraseDups with
    | [k] => do pure (.draw k, [(k, ← Num.rebase count (some k) (.add a b))])
    | _ => do
      let (x, l) ← shape count a
      let (y, r) ← shape count b
      pure (.add x y, l ++ r)
  | v =>
    match (Num.draws count v).eraseDups with
    | [k] => do pure (.draw k, [(k, ← Num.rebase count (some k) v)])
    | _ => none

def Cmp.same : Cmp → Cmp → Bool
  | .eq, .eq | .ne, .ne | .lt, .lt | .le, .le | .gt, .gt | .ge, .ge => true
  | _, _ => false

/-- Structural equality of expressions, to share a shade between draws. -/
def Expr.same : Expr → Expr → Bool
  | .input i, .input j => i == j
  | .lit a, .lit b => a == b
  | .clip x, .clip y => Expr.same x y
  | .shl x n, .shl y m | .shr x n, .shr y m => n == m && Expr.same x y
  | .add a b, .add c d | .sub a b, .sub c d | .mul a b, .mul c d | .band a b, .band c d
  | .bor a b, .bor c d | .bxor a b, .bxor c d => Expr.same a c && Expr.same b d
  | .pick o a b x y, .pick o' a' b' x' y' =>
    Cmp.same o o' && Expr.same a a' && Expr.same b b' && Expr.same x x' && Expr.same y y'
  | .host, .host => true
  | _, _ => false

def Num.same : Num → Num → Bool
  | .lit a, .lit b => decide (a = b)
  | .word e, .word f | .bits e, .bits f => Expr.same e f
  | .input i, .input j => i == j
  | .add a b, .add c d | .sub a b, .sub c d | .mul a b, .mul c d | .div a b, .div c d =>
    Num.same a c && Num.same b d
  | .pick o l r h m, .pick o' l' r' h' m' =>
    o == o' && Num.same l l' && Num.same r r' && Num.same h h' && Num.same m m'
  | _, _ => false

/-- The distinct shades and which one each draw has. -/
def share (shades : List Num) : List Num × List Nat :=
  let forms := shades.foldl (fun fs v => if fs.any (Num.same v) then fs else fs ++ [v]) []
  (forms, shades.map fun v => (forms.findIdx? (Num.same v)).getD 0)

/-! ### The command -/

/-- The linked command as `HaleRaster.Float.Execution` takes it. -/
def readCommand (b : Bytes) (names : List (List Nat × Service)) (random : List Nat)
    (header : List String) (axes : List Nat) (bound draws : Nat) :
    Option HaleRaster.Float.Execution := do
  let [height,width] := axes | none
  guard (height > 0 && width > 0 && bound > 0 && bound < 2^63 && draws > 0)
  let (d,pc,stop,kinds,f) ← setup b names random
  let initial : Frame := {world := {}, sp := d.top, locals := List.replicate kinds.length 0}
  let (outer,s) ← Raster.start d pc stop initial header 256
  let (inner,_,_) ← control d outer stop s [] none 64
  let body ← cell d inner stop kinds f bound draws
  let mut frames : List HaleRaster.Float.Frame := []
  let mut state := s
  let mut dirty := []
  let mut tail := 0
  for y in [0:height] do
    let (i,row,unknown) ← control d outer stop state dirty none 64
    guard (i == inner)
    state := row
    dirty := unknown
    for x in [0:width] do
      let xs := state.locals
      guard (body.reads.all fun j => !dirty.contains j && xs.getD j queue < queue)
      let p ← xs[body.address]?
      guard (state.sp ≤ p && p+8 ≤ d.top && p%8 == 0)
      frames := (xs.map (BitVec.ofNat 64), ([] : List (Nat × Rat))) :: frames
      let (q,t,changed) ← control d body.next stop state (body.writes ++ dirty).eraseDups
        (some (x+1 < width)) 64
      tail := q
      state := t
      dirty := changed
    let (q,t,changed) ← control d tail stop state dirty (some (y+1 < height)) 64
    tail := q
    state := t
    dirty := changed
  let world := {state.world with
    phase := Phase.printed
    memory := ⟨state.sp,d.top-state.sp,none⟩ :: state.world.memory}
  let exitCode ← Raster.finish d tail stop {state with world} dirty 256
  -- The printed number: the draws' values added along a tree, scaled
  -- and offset by numbers that read no draw.
  let .add (.mul total scale) offset := body.printed | none
  guard ((Num.draws draws scale).isEmpty && (Num.draws draws offset).isEmpty)
  let (sum, leaves) ← shape draws total
  let shades ← (List.range draws).mapM fun k => leaves.lookup k
  let (forms, shadeOf) := share shades
  return ⟨header, bound, draws, forms, shadeOf, sum, ← Num.rebase draws none scale,
    ← Num.rebase draws none offset, frames.reverse, exitCode⟩

end RasterFloat
end HaleWasm
