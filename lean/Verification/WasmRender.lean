/- A cell is a straight-line series of bounded draws with pure word
   computations, empty forward blocks and a single stack-backed printf.
   The draw index belongs to the call, not to the order of additions.
   Locals above the draw inputs stand for the live loop registers. -/
namespace HaleWasm
open HaleWord

namespace Raster

structure Term where
  draw : Nat
  value : Expr

structure Cell where
  terms : List Term
  reads : List Nat
  writes : List Nat
  address : Nat
  next : Nat

-- Factor a wrapping sum into independent summands. Multiple uses of one
-- draw in a summand alias. A mixed non-additive dependency is refused.
private def uses (n : Nat) : Expr → List Nat
  | .lit _ | .host => []
  | .input i => if i < n then [i] else []
  | .clip x | .shl x _ | .shr x _ => uses n x
  | .add x y | .mul x y | .sub x y | .band x y | .bor x y | .bxor x y =>
    uses n x ++ uses n y
  | .pick _ x y a b => uses n x ++ uses n y ++ uses n a ++ uses n b

private def terms (n : Nat) (e : Expr) : Option (List Term) := do
  if let [i] := (uses n e).eraseDups then return [⟨i,e⟩]
  let .add x y := e | none
  return (← terms n x) ++ (← terms n y)

private structure Fork where
  cmp : Cmp
  x : Expr
  y : Expr
  saved : List Slot
  changed : List Nat := []

private structure Decode where
  code : Activation
  draws : Nat := 0
  reads : List Nat := []
  writes : List Nat := []
  block : Bool := false
  fork : Option Fork := none

-- Join only writes in the skipped region. Neither arm may make a call
-- or update memory there. A join may not resurrect an old scratch local.
private def joinBlock (s : Decode) : Option Decode := do
  guard (s.block && s.code.stack.isEmpty)
  let mut xs := s.code.locals
  if let some k := s.fork then
    for i in k.changed.eraseDups do
      let .word a ← k.saved[i]? | none
      let .word z ← xs[i]? | none
      xs := xs.set i (.word (.pick k.cmp k.x k.y a z))
  return {s with block := false, fork := none, code := {s.code with pc := s.code.pc+1, locals := xs}}

private def instruction (b : Bytes) (random bound count : Nat) (s : Decode) :
    Option Decode := do
  let a := s.code
  let op := byte b a.pc
  let p := a.pc+1
  if op == 2 then
    guard (!s.block && a.stack.isEmpty && byte b p == 64)
    return {s with block := true, code := {a with pc := p+1}}
  if op == 11 then return ← joinBlock s
  if op == 13 then
    guard (s.block && s.fork.isNone)
    let [.test c x y] := a.stack | none
    let (0,q) ← read b p | none
    return {s with fork := some ⟨c,x,y,a.locals,[]⟩, code := {a with pc := q, stack := []}}
  if op == 16 then
    let (f,q) ← read b p
    let .word (.lit v) :: rest := a.stack | none
    guard (s.fork.isNone && f == random && v.toNat == bound && s.draws < count)
    return {s with draws := s.draws+1, code := {a with pc := q, stack := .word (.input s.draws) :: rest}}
  if op == 0xad then
    let .test c x y :: rest := a.stack | none
    -- i64.extend_i32_u on a comparison preserves exactly zero or one.
    let value := Expr.pick c x y (.lit 1) (.lit 0)
    return {s with code := {a with pc := p, stack := .word value :: rest}}
  let t ← wordOp b op a
  if op == 32 then
    let (i,_) ← read b p
    if !s.writes.contains i then return {s with code := t, reads := i :: s.reads}
  if op == 33 || op == 34 then
    let (i,_) ← read b p
    -- A conditional first write would require the incoming value on
    -- the taken edge. This profile accepts only initialized joins.
    guard (s.fork.isNone || s.writes.contains i)
    let fork := s.fork.map fun k => {k with changed := i :: k.changed}
    return {s with code := t, writes := i :: s.writes, fork}
  return {s with code := t}

-- A separately emitted member can use the same joins and widened
-- tests as the inlined computation. No draws or other calls are legal
-- here. This supplies a value only, never a fixed instruction trace.
private def result (b : Bytes) (s : Decode) : Nat → Option Expr
  | 0 => none
  | fuel+1 => do
    let a := s.code
    if a.pc+1 == a.stop then
      guard (!s.block && byte b a.pc == 11)
      let [.word e] := a.stack | none
      return e
    guard (a.pc < a.stop)
    result b (← instruction b 0 0 0 s) fuel

def member (b : Bytes) (name : List Nat) (arity : Nat) : Option Expr := do
  let body ← namedBody b name arity true
  let code ← activate b body (.parent :: inputs arity)
  result b {code} 512

private def decode (d : Driver) (random bound count : Nat) (s : Decode) :
    Nat → Option Cell
  | 0 => none
  | fuel+1 => do
    let b := d.module.bytes
    let a := s.code
    guard (a.pc < a.stop)
    if byte b a.pc != 55 then
      return ← decode d random bound count (← instruction b random bound count s) fuel
    guard (!s.block && s.draws == count)
    let [.word e, .bits (.input addr)] := a.stack | none
    guard (addr ≥ count)
    let (off,p) ← decodeArg b 55 (a.pc+1)
    -- Nothing may intervene between the store and consumption of that
    -- exact slot as the signed i64 variadic argument.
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
    return ⟨← terms count e,s.reads.eraseDups,writes,i,next⟩

private def cell (d : Driver) (start : Activation) (random bound count : Nat) : Option Cell :=
  let locals := start.locals.zipIdx.map fun (x,i) =>
    let e := Expr.input (count+i)
    if x.i32 then Slot.bits e else Slot.word e
  decode d random bound count {code := {start with locals}} 1024

end Raster
end HaleWasm
