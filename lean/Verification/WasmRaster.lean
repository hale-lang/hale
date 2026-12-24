/- Enter the linked command and execute the control instructions outside
   the cell. The two rectangular loops have empty operand stacks at their
   headers and one checked conditional backedge each. Scratch registers
   and the pixel store are unavailable after every iteration. -/
namespace HaleWasm
open HaleWord HaleCommand
namespace Raster

structure Execution where
  header : List String
  bound : Nat
  draws : Nat
  body : Cell
  frames : List (List W)
  exitCode : Nat

private def setup (b : Bytes) (names : List (List Nat × Service)) (random : List Nat) :
    Option (Driver × Activation × Nat) := do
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
  let a ← activate b body [.zero,.zero]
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
  return (⟨m,top,limit,[],calls,boot.writes⟩,a,f)

private def line (d : Driver) (s : Frame) (f : Nat) (text : String) : Option Unit := do
  guard (s.world.phase == .installed)
  if f == 0 then
    let [p] := s.stack | none
    let bytes := text.toUTF8.data.toList.map UInt8.toNat
    guard (!bytes.contains 0 && !bytes.contains 10)
    d.literal p (bytes ++ [0])
  else
    let [p,fmt] := s.stack | none
    d.literal fmt [37,108,108,100,10,0]
    guard (p%8 == 0 && s.sp ≤ p && p+8 ≤ d.top)
    let v ← HaleCommand.load p 8 s.world.memory
    guard (v < queue && toString (BitVec.ofNat 64 v).toInt == text)

private def serviceStep (d : Driver) (s : Frame) (op v : Nat) : Option Frame := do
  guard (![2,11,12,13].contains op && (op != 16 || v ≥ 2))
  nextFrame d s op v

private def start (d : Driver) (p stop : Nat) (s : Frame) (lines : List String) :
    Nat → Option (Nat × Frame)
  | 0 => none
  | fuel+1 => do
    let b := d.module.bytes
    guard (p < stop)
    let op := byte b p
    if op == 3 then
      guard (lines.isEmpty && s.stack.isEmpty && s.sp < d.top && s.world.phase == .installed)
      return (← expect b (p+1) [64],s)
    let (v,q) ← decodeArg b op (p+1)
    if op == 16 && v < 2 then
      let text::rest := lines | none
      line d s v text
      return ← start d (← expect b q [26]) stop {s with stack := []} rest fuel
    start d q stop (← serviceStep d s op v) lines fuel

private def finish (d : Driver) (p stop : Nat) (s : Frame) (dirty : List Nat) : Nat → Option Nat
  | 0 => none
  | fuel+1 => do
    guard (p < stop)
    let b := d.module.bytes
    let op := byte b p
    if p+1 == stop then
      guard (op == 11 && s.sp == d.top && s.world.phase == .finished)
      let [v] := s.stack | none
      return v
    let (v,q) ← decodeArg b op (p+1)
    guard (op != 32 || !dirty.contains v)
    finish d q stop (← serviceStep d s op v) (if op == 33 || op == 34 then dirty.erase v else dirty) fuel

-- Execute only pure register operations between cells. A scratch read
-- after a cell needs a fresh, unconditional assignment first.
private def control (d : Driver) (p stop : Nat) (s : Frame) (dirty : List Nat)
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
    guard ([32,33,34,66,80,81,82,124,125,132].contains op)
    let (v,q) ← decodeArg b op (p+1)
    guard (op != 32 || !dirty.contains v)
    let dirty := if op == 33 || op == 34 then dirty.erase v else dirty
    control d q stop (← nextFrame d s op v) dirty back fuel

def readCommand (b : Bytes) (names : List (List Nat × Service)) (random : List Nat)
    (header : List String) (axes : List Nat) (bound draws : Nat) : Option Execution := do
  let [height,width] := axes | none
  guard (height > 0 && width > 0 && bound > 0 && bound < 2^63 && draws > 0)
  let (d,a,f) ← setup b names random
  let initial : Frame := {world := {}, sp := d.top, locals := List.replicate a.locals.length 0}
  let (outer,s) ← start d a.pc a.stop initial header 256
  let (inner,_,_) ← control d outer a.stop s [] none 64
  let body ← cell d {a with pc := inner} f bound draws
  let mut frames := []
  let mut state := s
  let mut dirty := []
  let mut tail := 0
  for y in [0:height] do
    let (i,row,unknown) ← control d outer a.stop state dirty none 64
    guard (i == inner)
    state := row
    dirty := unknown
    for x in [0:width] do
      let xs := state.locals
      guard (body.reads.all fun j => !dirty.contains j && xs.getD j queue < queue)
      let p ← xs[body.address]?
      guard (state.sp ≤ p && p+8 ≤ d.top && p%8 == 0)
      frames := xs.map (BitVec.ofNat 64) :: frames
      let (q,t,changed) ← control d body.next a.stop state (body.writes ++ dirty).eraseDups
        (some (x+1 < width)) 64
      tail := q
      state := t
      dirty := changed
    let (q,t,changed) ← control d tail a.stop state dirty (some (y+1 < height)) 64
    tail := q
    state := t
    dirty := changed
  -- Discard all stack data and all registers written by the body.
  -- A teardown must reconstruct every consumed value independently.
  let world := {state.world with
    phase := Phase.printed
    memory := ⟨state.sp,d.top-state.sp,none⟩ :: state.world.memory}
  let exitCode ← finish d tail a.stop {state with world} dirty 256
  return ⟨header,bound,draws,body,frames.reverse,exitCode⟩

end Raster
end HaleWasm
