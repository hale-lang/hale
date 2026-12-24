/- AArch64 Darwin. Direct branches use the address of the instruction.
   Only a TLV descriptor may supply an indirect call destination. -/
namespace HaleCommand
namespace Arm

def preserved := [19,20,21,22,23,24,25,26,27,28,29,30]
def across := 31 :: preserved.take 11

def scalar (s : CPU) (r : Nat) := if r == 31 then some 0 else s.get r

def condition (s : CPU) (cc : Nat) : Option Bool := do
  let c ← s.order
  match cc with
  | 0 => return c == .eq
  | 1 => return c != .eq
  | 10 => return c != .lt
  | 11 => return c == .lt
  | 12 => return c == .gt
  | 13 => return c != .gt
  | _ => none

def pair (im : Image) (s : CPU) (w sp rn rd : Nat) : Option CPU := do
  let op := w >>> 22
  let base ← s.get rn
  let rt := w >>> 10 % 32
  let scale := if op == 0xad000000 >>> 22 then 16 else 8
  let d := signed (w >>> 15 % 128) 7 * scale
  let a := offset base d
  if op == 0xad000000 >>> 22 then
    guard (rt == 0 && rd == 0)
    let (lo,hi) ← s.vector
    let s ← s.store im sp a 8 lo
    let s ← s.store im sp (a+8) 8 hi
    let s ← s.store im sp (a+16) 8 lo
    s.store im sp (a+24) 8 hi
  else if op == 0xa9000000 >>> 22 || op == 0xa9800000 >>> 22 then
    let pre := op == 0xa9800000 >>> 22
    guard (!pre || rn == 31)
    let sp := if pre then a else sp
    let low ← scalar s rd
    let high ← scalar s rt
    let s ← (s.put 31 sp).store im sp a 8 low
    s.store im sp (a+8) 8 high
  else
    let post := op == 0xa8c00000 >>> 22
    guard ((post && rn == 31 || op == 0xa9400000 >>> 22) && rd != rt && rt != 31 && rd != 31)
    let p := if post then base else a
    let lo ← s.read im p 8
    let hi ← s.read im (p+8) 8
    return ((s.put rd lo).put rt hi).put 31 (if post then a else sp)

def memory (im : Image) (s : CPU) (w sp rn rd : Nat) : Option CPU := do
  let op := w &&& 0xffc00000
  let base ← s.get rn
  let off := w >>> 10 % 4096
  let unscaled := offset base (signed (w >>> 12 % 512) 9)
  if op == 0xf9000000 then s.store im sp (base+8*off) 8 (← scalar s rd)
  else if w &&& 0xffe00c00 == 0xf8000000 then s.store im sp unscaled 8 (← scalar s rd)
  else if w &&& 0xffe00c00 == 0xb8000000 then
    let v ← scalar s rd
    guard (v < queue)
    s.store im sp unscaled 4 (v%2^32)
  else if op ∈ [0x39000000,0x79000000,0xb9000000] then
    let n := 2^(w >>> 30)
    let v ← scalar s rd
    guard (v < queue)
    s.store im sp (base+n*off) n (v%2^(8*n))
  else if op == 0x3d800000 || w &&& 0xffe00c00 == 0x3c800000 then
    guard (rd == 0)
    let p := if op == 0x3d800000 then base+16*off else unscaled
    let (lo,hi) ← s.vector
    let s ← s.store im sp p 8 lo
    s.store im sp (p+8) 8 hi
  else if op == 0x3dc00000 then
    guard (rd == 0)
    let p := base+16*off
    if p ≥ relocated 0 && im.headers.contains (p-relocated 0) then
      return {s with vector := some (0,2)}
    let lo ← s.read im p 8
    let hi ← s.read im (p+8) 8
    guard (lo < queue && hi < queue)
    return {s with vector := some (lo,hi)}
  else
    guard (rd != 31)
    let v ← if op == 0xf9400000 then s.read im (base+8*off) 8
      else if op == 0xb9400000 then s.read im (base+4*off) 4
      else if w &&& 0xfffffc00 == 0xf8bfc000 then s.read im base 8
      else if w &&& 0xffe00c00 == 0xd9400000 then s.read im unscaled 8
      else if w &&& 0xffe00c00 == 0xf8400000 then s.read im unscaled 8
      else if w &&& 0xffe00c00 == 0xb8400000 then s.read im unscaled 4
      else none
    return s.put rd v

def step (im : Image) (state : CPU) (w : Nat) : Option CPU := do
  let pc := state.pc
  let s := {state with pc := pc+4}
  let sp ← s.get 31
  let rd := w%32
  let rn := w >>> 5 % 32
  let rm := w >>> 16 % 32
  let op := w &&& 0xffc00000
  let near := offset pc (4*signed (w >>> 5 % 524288) 19)
  if w >>> 26 == 37 then
    return ← s.call im (offset pc (4*signed (w%67108864) 26)) sp 0 true across
  if w >>> 26 == 5 then
    return {s with pc := offset pc (4*signed (w%67108864) 26)}
  if w &&& 0xfffffc1f == 0xd63f0000 then
    let p ← s.get 0
    let f ← s.get rn
    guard (p ≥ relocated 0 && f == resolver (p-relocated 0) && sp%16 == 0)
    let addr ← if p == relocated im.waitSlot then some (thread-8)
      else if p == relocated im.domainSlot then some (thread-16) else none
    return {s.clobber across (some addr) with world := s.world.forget (stack-65536) sp}
  if w &&& 0xff000010 == 0x54000000 then
    return if ← condition s (w%16) then {s with pc := near} else s
  if w &&& 0x7e000000 == 0x34000000 then
    let v ← scalar s rd
    guard (v < 2*queue && (w ≥ 2^31 || v < queue))
    let x := if w ≥ 2^31 then v else v%2^32
    return if (x != 0) == (w >>> 24 % 2 == 1) then {s with pc := near} else s
  -- LDAR Xt,[Xn|SP]. Only the quiescent command model can use
  -- the same known word for an acquire load and an ordinary load.
  if w &&& 0xfffffc00 == 0xc8dffc00 then
    guard (rd != 31 && rd != 18 && rn != 18)
    let addr ← s.get rn
    guard (addr % 8 == 0 && (rn != 31 || addr % 16 == 0))
    return s.put rd (← s.read im addr 8)
  if w == 0x6f00e400 then return {s with vector := some (0,0)}
  if w >>> 24 ∈ [0xa8,0xa9,0xad] then return ← pair im s w sp rn rd
  if w >>> 24 ∈ [0x39,0x79,0xf9,0xf8,0xb9,0xb8,0xd9,0x3c,0x3d] then return ← memory im s w sp rn rd
  if op == 0x91000000 || op == 0xd1000000 then
    let d := (w >>> 10 % 4096 : Nat)
    let v ← plus (← s.get rn) (if op == 0x91000000 then (d:Int) else -(d:Int))
    guard (rd != 31 || (stack-65536 ≤ v && v ≤ stack && v%16 == 0))
    return s.put rd v
  if (op == 0xf1000000 || op == 0xb1000000) && rd == 31 then
    let x ← s.get rn
    guard (x < queue)
    let d := (w >>> 10 % 4096 : Nat)
    return {s with order := some (compare (signed x 64) (if op == 0xf1000000 then (d:Int) else -(d:Int)))}
  if w &&& 0xffc0001f == 0x7100001f then
    -- CMP of a W register with a literal: the signed order of the lower
    -- halves.
    let x ← s.get rn
    guard (rn != 31 && x < queue)
    return {s with order := some (compare (signed (x%2^32) 32) (w >>> 10 % 4096 : Nat))}
  if w &&& 0xffe0fc1f == 0xeb00001f then
    -- CMP of two whole registers.
    let x ← scalar s rn
    let y ← scalar s rm
    guard (x < queue && y < queue)
    return {s with order := some (compare (signed x 64) (signed y 64))}
  guard (rd != 31 && rd != 18)
  if w &&& 0x9f000000 == 0x90000000 then
    let i := w >>> 5 % 524288 * 4 + w >>> 29 % 4
    return s.put rd (relocated (offset (pc/4096*4096) (4096*signed i 21)))
  let wide := w &&& 0xff800000
  if wide ∈ [0x52800000,0xd2800000,0x92800000,0xf2800000] then
    let shift := 16*(w >>> 21 % 4)
    let d := (w >>> 5 % 65536) <<< shift
    guard (wide != 0x52800000 || shift < 32)
    if wide == 0xf2800000 then
      let x ← s.get rd
      guard (x < queue)
      return s.put rd (x - ((x >>> shift % 65536) <<< shift) + d)
    return s.put rd (if wide == 0x92800000 then queue-1-d else d)
  if w &&& 0xffe00c00 == 0x9a800400 || w &&& 0xffe00c00 == 0x1a800400 then
    -- CSINC of known words, and with it CSET.
    let y ← scalar s rm
    let x ← scalar s rn
    guard (x < queue && y < queue)
    let v := if ← condition s (w >>> 12 % 16) then x else (y+1) % queue
    return s.put rd (if w ≥ 2^31 then v else v % 2^32)
  if w &&& 0xffe00c00 == 0x9a800000 then
    let r := if ← condition s (w >>> 12 % 16) then rn else rm
    return s.put rd (← scalar s r)
  -- MOV Wd,Wm zero-extends the low word. Opaque addresses and
  -- runtime handles have no known low bits.
  if w &&& 0xffe0ffe0 == 0x2a0003e0 then
    let v ← scalar s rm
    guard (v < queue)
    return s.put rd (v % 2^32)
  if w &&& 0xffe0ffe0 == 0xaa0003e0 then return s.put rd (← scalar s rm)
  let x ← scalar s rn
  guard (x < queue)
  if op == 0xd3400000 then
    let l := 63 - w >>> 10 % 64
    guard (l + w >>> 16 % 64 == 64)
    return s.put rd ((x <<< l) % queue)
  let y ← scalar s rm
  guard (y < queue)
  if w &&& 0xffe00000 == 0x9b000000 then
    -- MADD and MSUB.
    let a ← scalar s (w >>> 10 % 32)
    guard (a < queue)
    return s.put rd (if w >>> 15 % 2 == 0 then (a+x*y)%queue else (a+queue*queue-x*y)%queue)
  let z := y <<< (w >>> 10 % 64) % queue
  match w &&& 0xffe00000 with
  | 0x8b000000 => return s.put rd ((x+z)%queue)
  | 0xcb000000 => return s.put rd ((queue+x-z)%queue)
  | 0xaa000000 => return s.put rd (x ||| z)
  | _ => none

def run (im : Image) : Nat → CPU → Option Result
  | 0,_ => none
  | fuel+1,s => do
    let w ← im.fetch s.pc 4
    if w == 0xd65f03c0 then s.finish (← s.get 31) stack preserved
    else run im fuel (← step im s w)

end Arm

def arm (im : Image) (literal : Option HaleText.Text)
    (enter : Option (Nat → List (Option Nat) → Heap → Option (Option Nat × Heap)) := none)
    (checks : Nat := 0) (fuel : Nat := 1024) (data : List (Nat × Nat × Nat) := []) := Arm.run im fuel
  {pc := im.start, enter, checks, data, world := {literal}, regs := (31,stack) :: Arm.preserved.map (fun r => (r,saved r))}

end HaleCommand
