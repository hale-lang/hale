/- Execute the exported command, its forwarding wrapper and the closed
   application's main. Check the sole print import. Validate direct runtime
   calls by symbol and signature. Read ordinary locals and linear memory
   throughout startup, the optimized user computation and shutdown. -/
namespace HaleWasm
open HaleCommand

private structure Driver where
  module : Module
  top : Nat
  limit : Nat
  layout : HaleCommand.Layout
  calls : List (Nat × Service × Nat)
  writes : List Span

private structure Frame where
  world : World
  sp : Nat
  locals : List Nat
  stack : List Nat := []
  depth : Nat := 0
  skip : Nat := 0
  deriving Repr

private def signature (k : Service) : List Nat × List Nat :=
  match k with
  | .create | .subregion | .quarantine | .putLine | .transform _ => ([127],[127])
  | .destroy | .setQueue | .closeQueue | .setter | .releaseEntry | .release _ => ([127],[])
  | .makeQueue => ([],[127])
  | .env => ([127,127],[])
  | .zero => ([127,127,127],[127])
  | .print | .clone => ([127,127],[127])
  | .test => ([],[126])
  | .quiet | .getenv | .configure => ([],[])

private def resolveCalls (m : Module) (line : Bool) (names : List (List Nat × Service)) :
    Option (List (Nat × Service × Nat)) := do
  let mut result := if line then [(0,Service.putLine,1)] else [(0,Service.print,2)]
  for (name,k) in names do
    if let some f := privateIndex m.bytes name then
      let (xs,ys) := signature k
      let s ← entryBody m f ([96,xs.length] ++ xs ++ [ys.length] ++ ys)
      let (n,p) ← read m.bytes s.lo
      let q ← localsEnd m.bytes p n
      guard (q < s.hi && byte m.bytes q != 0)
      guard (!(result.any fun r => r.1 == f))
      result := (f,k,xs.length) :: result
  return result

private def Driver.literal (d : Driver) (p : Nat) (bytes : List Nat) : Option Unit := do
  guard (p+bytes.length ≤ d.limit)
  guard (d.writes.all fun s => p+bytes.length ≤ s.lo || s.hi ≤ p)
  literalData d.module.bytes p bytes

private def runtimeCall (d : Driver) (s : Frame) (f : Nat) : Option Frame := do
  let some (_,k,n) := d.calls.find? (fun r => r.1 == f) | none
  guard (n ≤ s.stack.length)
  let args := (s.stack.take n).reverse
  let rest := s.stack.drop n
  if k == .print then
    let [fmt,p] := args | none
    d.literal fmt [37,108,108,100,10,0]
    guard (p%8 == 0)
    let x ← HaleCommand.load p 8 s.world.memory
    let w ← s.world.observe 4 x d.layout
    -- The host's value is discarded. Refuse uses of that value.
    return {s with world := w, stack := (queue+10000)::rest}
  if k == .zero then
    let [p,x,len] := args | none
    guard (x == 0 && s.sp ≤ p && p+len ≤ d.top)
    return {s with world := s.world.write p len 0, stack := p::rest}
  let args ← if s.world.firstTextArg k then do
    let [p] := args | none
    let input ← s.world.literal
    d.literal p ((input.map BitVec.toNat) ++ [0])
    pure [HaleText.input]
  else pure args
  let (w,r) ← service s.world 4 k args
  let xs := if k == .putLine then [queue+10000] else r.toList
  return {s with world := w, stack := xs ++ rest}

-- Sign extend the final group, including a padded negative literal.
private def integer (b : Bytes) (p bits : Nat) : Option (Nat × Nat) := do
  let (v,q) ← leb b p (if bits == 32 then 5 else 10)
  let mod := 2^bits
  let sign := if byte b (q-1) < 64 then 0 else (2^(7*(q-p)))%mod
  return ((v+mod-sign)%mod,q)

private def decodeArg (b : Bytes) (op p : Nat) : Option (Nat × Nat) := do
  if op == 0x41 then integer b p 32
  else if op == 0x42 then integer b p 64
  else if [0x28,0x29,0x36,0x37,0x3a,0x3b].contains op then
    let (a,q) ← read b p
    let align := if op ≥ 0x3a then op-0x3a else 2+op%2
    guard (a ≤ align)
    read b q
  else if [2,12,13,16,32,33,34,35,36].contains op then read b p
  else if [11,26,69,80,81,82,106,107,124,125,132].contains op then return (0,p)
  else none

private def nextFrame (d : Driver) (s : Frame) (op a : Nat) : Option Frame := do
  -- The imported print result is opaque. Reject any consumption
  -- other than an immediate drop, including a branch condition.
  if s.stack.head? == some (queue+10000) then guard (op == 26)
  if op == 2 then
    guard (s.stack.isEmpty && a == 64)
    return {s with depth := s.depth+1, skip := if s.skip == 0 then 0 else s.skip+1}
  if op == 11 then
    guard (s.stack.isEmpty && s.depth > 0)
    return {s with depth := s.depth-1, skip := s.skip-1}
  if s.skip > 0 then return s
  if op == 12 || op == 13 then
    guard (a < s.depth && s.stack.length == op-12)
    let taken := op == 12 || s.stack.head? != some 0
    return {s with stack := [], skip := if taken then a+1 else 0}
  if op == 16 then return ← runtimeCall d s a
  if op == 32 then return {s with stack := (← s.locals[a]?) :: s.stack}
  if op == 35 then
    guard (a ≤ 1)
    return {s with stack := (if a == 0 then s.sp else 0) :: s.stack}
  if op == 65 || op == 66 then return {s with stack := a :: s.stack}
  let v::rest := s.stack | none
  if op == 26 then return {s with stack := rest}
  if op == 33 || op == 34 then
    guard (a < s.locals.length)
    return {s with locals := s.locals.set a v, stack := if op == 33 then rest else s.stack}
  if op == 36 then
    guard (a == 0 && d.limit ≤ v && v ≤ d.top)
    if s.sp == d.top then
      guard (v < d.top && v%16 == 0 && s.world.memory.isEmpty)
      -- Only the static guard slots below the allocated frame start
      -- clear. Every stack read needs a preceding write.
      let base := s.world.write d.limit (v-d.limit) 0
      let dirty := d.writes.map fun r => HaleCommand.Cell.mk r.lo (r.hi-r.lo) none
      return {s with sp := v, stack := rest, world := {base with memory := dirty ++ base.memory}}
    guard (v == d.top && s.world.phase == .finished)
    return {s with sp := v, stack := rest}
  if op == 69 || op == 80 then return {s with stack := (if v == 0 then 1 else 0)::rest}
  if op == 40 || op == 41 then
    let n := if op == 40 then 4 else 8
    guard (v+a+n ≤ d.top)
    let val ← HaleCommand.load (v+a) n s.world.memory
    return {s with stack := val::rest}
  let u::tail := rest | none
  if op == 0x3a || op == 0x3b then
    let n := op-0x39
    guard (d.limit ≤ u+a && u+a+n ≤ d.top && v < 2^32)
    return {s with world := s.world.write (u+a) n (v%2^(8*n)), stack := tail}
  if op == 54 || op == 55 then
    let n := if op == 54 then 4 else 8
    guard (d.limit ≤ u+a && u+a+n ≤ d.top && (v < queue || n == 4))
    return {s with world := s.world.write (u+a) n v, stack := tail}
  guard (u < queue && v < queue)
  let z ← match op with
    | 81 => some (if u == v then 1 else 0)
    | 82 => some (if u == v then 0 else 1)
    | 106 => some ((u+v) % 2^32)
    | 107 => some ((u+2^32-v) % 2^32)
    | 124 => some ((u+v) % 2^64)
    | 125 => some ((u+2^64-v) % 2^64)
    | 132 => some (u ||| v)
    | _ => none
  return {s with stack := z::tail}

private def runCommand (d : Driver) (p stop : Nat) (s : Frame) :
    Nat → Option HaleCommand.Result
  | 0 => none
  | fuel+1 => do
    guard (p < stop)
    let b := d.module.bytes
    let op := byte b p
    if p+1 == stop then
      guard (op == 11 && s.depth == 0 && s.skip == 0 && s.sp == d.top)
      let [exitCode] := s.stack | none
      return ← s.world.finish exitCode
    let (a,q) ← decodeArg b op (p+1)
    let t ← nextFrame d s op a
    runCommand d q stop t fuel

-- BSS begins after all active data. The quiescent runtime contract
-- leaves the observed guard slots in BSS zero and the stack available.
private def staticLimit (b : Bytes) : Option Nat := do
  let data ← findSection b 11 8 64
  let (n,p) ← read b data.lo
  let mut cursor := p
  let mut bound := 0
  for _ in [0:n] do
    guard (matchesAt b cursor [0,0x41])
    let (start,q) ← nonnegative b (cursor+2)
    guard (byte b q == 11)
    let s ← sized b (q+1)
    bound := max bound (start+s.hi-s.lo)
    cursor := s.hi
  guard (cursor == data.hi)
  return bound

-- The loader supplies (0,0), but the forwarding proof keeps the
-- parameters distinct. A literal zero cannot stand for either one.
private inductive Forward where
  | argc | argv | zero | result
  deriving BEq

private structure WrapperFrame where
  locals : List Forward
  stack : List Forward := []
  boot : Option InitTrace := none
  command : Option Span := none

-- Both command frames have two i32 parameters. Each group of
-- additional integer locals is initialized to zero on entry.
private def commandLocals (b : Bytes) (body : Span) (wrapper : Bool) :
    Option (Nat × Nat) := do
  let (groups,q) ← read b body.lo
  guard (groups ≤ 64)
  let mut p := q
  let mut n := 0
  for _ in [0:groups] do
    let (count,r) ← read b p
    let ty := byte b r
    guard (ty == 127 || (!wrapper && ty == 126))
    n := n+count
    guard (n ≤ 64)
    p := r+1
  guard (p < body.hi)
  return (n,p)

-- Enter the constructor tree and the command once each. Only moves
-- and drops can intervene, so the wrapper cannot alter memory, perform
-- another service or substitute a different status for the return.
private def forward (m : Module) (size p stop : Nat) (s : WrapperFrame) :
    Nat → Option (InitTrace × Span)
  | 0 => none
  | fuel+1 => do
    guard (p < stop)
    let op := byte m.bytes p
    if op == 0x0b then
      guard (p+1 == stop && s.stack == [.result])
      return (← s.boot, ← s.command)
    if op == 0x01 then return ← forward m size (p+1) stop s fuel
    if op == 0x1a then
      let _ :: xs := s.stack | none
      return ← forward m size (p+1) stop {s with stack := xs} fuel
    let (i,q) ← read m.bytes (p+1)
    if op == 0x10 then
      if s.boot.isNone then
        let init ← initEntry m i
        let boot ← initCode m size init.lo init.hi [] 256
        return ← forward m size q stop {s with boot := some boot} fuel
      guard s.command.isNone
      let .argv :: .argc :: rest := s.stack | none
      let body ← entryBody m i [96,2,127,127,1,127]
      forward m size q stop {s with command := some body, stack := .result :: rest} fuel
    else
      let v ← s.locals[i]?
      if op == 0x20 then
        return ← forward m size q stop {s with stack := v :: s.stack} fuel
      guard (op == 0x21 || op == 0x22)
      let x :: rest := s.stack | none
      let stack := if op == 0x21 then rest else s.stack
      forward m size q stop {s with locals := s.locals.set i x, stack} fuel

private def prepared (b : Bytes) (layout : HaleCommand.Layout) (names : List (List Nat × Service))
    (literal : Option HaleText.Text) :
    Option (Driver × Nat × Nat × Frame) := do
  let m ← openModule b
  let i ← findSection b 2 8 64
  let sig := [96,2,127,127,1,127]
  let (host,hostSig) := if literal.isSome then ([4,112,117,116,115,0],[96,1,127,1,127])
    else ([6,112,114,105,110,116,102,0],sig)
  guard (m.imported == 1 && matchesAt b i.lo ([1,3,101,110,118] ++ host))
  let (ty,ip) ← read b (i.lo+5+host.length)
  guard (ip == i.hi && matchesAt b (← typeAt b m.types ty) hostSig)
  let e ← findSection b 7 8 64
  let (count,start) ← read b e.lo
  -- The host invokes main on a fresh instance. An exported _hale_start
  -- is inert until called, unlike a start section.
  guard (findSection b 8 8 64).isNone
  let entry ← findExport b [109,97,105,110] start count
  let wrapper ← entryBody m entry sig
  let size ← memorySize b
  let (count,p) ← commandLocals b wrapper true
  let args := Forward.argc :: Forward.argv :: List.replicate count Forward.zero
  let (boot,body) ← forward m size p wrapper.hi {locals := args} 256
  let (n,p) ← commandLocals b body false
  let g ← findSection b 6 8 64
  let (_,p0) ← read b g.lo
  let p1 ← expect b p0 [127,1,65]
  let (top,p2) ← nonnegative b p1
  guard (byte b p2 == 11 && top ≤ size && (← baseGlobal b 1) == 0)
  let limit ← staticLimit b
  guard (limit ≤ top)
  let calls ← resolveCalls m literal.isSome names
  let d := Driver.mk m top limit layout calls boot.writes
  let world : World := {literal}
  return (d,p,body.hi,⟨world,top,List.replicate (n+2) 0,[],0,0⟩)

def command (b : Bytes) (layout : HaleCommand.Layout) (names : List (List Nat × Service))
    (literal : Option HaleText.Text) : Option HaleCommand.Result := do
  let (d,p,stop,initial) ← prepared b layout names literal
  runCommand d p stop initial 2048

end HaleWasm
