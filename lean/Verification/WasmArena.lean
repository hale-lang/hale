/- For a validated module, follow structured branches to the fast path.
   Check nesting in the skipped grow/error code, so a byte resembling
   an end inside an immediate cannot change the branch destination. -/
namespace HaleWasm
private def skipArenaBlock (b : Bytes) (p depth : Nat) : Nat → Option Nat
  | 0 => none
  | fuel+1 => do
    match byte b p with
    | 0x0b => if depth == 0 then return p+1 else skipArenaBlock b (p+1) (depth-1) fuel
    | 0x02 =>
      guard (byte b (p+1) == 0x40)
      skipArenaBlock b (p+2) (depth+1) fuel
    | 0x20 | 0x21 | 0x22 | 0x41 | 0x10 | 0x0d =>
      let (_,q) ← read b (p+1)
      skipArenaBlock b q depth fuel
    | 0x28 | 0x36 =>
      let (_,q) ← read b (p+1)
      let (_,r) ← read b q
      skipArenaBlock b r depth fuel
    | 0x00 | 0x0f | 0x1b | 0x45 | 0x4b | 0x4d | 0x6a | 0x6b | 0x71 | 0xa7 =>
      skipArenaBlock b (p+1) depth fuel
    | _ => none

def arena (b : Bytes) (wrapper internalName : List Nat) : Option HaleArena.Layout := do
  let m ← openModule b
  let f ← privateIndex b wrapper
  let g ← privateIndex b internalName
  let publicCode ← entryBody m f [0x60,3,127,126,126,1,127]
  let core ← entryBody m g [0x60,3,127,127,127,1,127]
  -- A live private arena skips the shared branch. Size and alignment
  -- are passed through i32.wrap_i64, lossless for a valid request.
  let p ← expect b publicCode.lo [0,2,64,2,64,2,64,0x20,0,0x45,0x0d,0,0x20,0,0x28,2,76,0x45,0x0d,0]
  let p ← skipArenaBlock b p 0 64
  let p ← expect b p [0x20,0,0x20,1,0xa7,0x20,2,0xa7,0x10]
  let (callee,p) ← read b p
  guard (callee == g)
  let p ← expect b p [0x21,0,0x0b,0x20,0,0x0f]
  guard (p ≤ publicCode.hi)
  -- Non-null arena and chunk. Normalize zero size to 1 and zero alignment to 8.
  let p ← expect b core.lo [1,4,127,0x41,0,0x21,3,2,64,2,64,2,64,0x20,0,0x45,0x0d,0,
    0x20,1,0x41,1,0x20,1,0x41,1,0x4b,0x1b,0x21,4,0x20,2,0x41,8,0x20,2,0x1b,0x21,1,
    2,64,2,64,0x20,0,0x28,2,0,0x22,2,0x45,0x0d,0]
  -- Local 5 holds base and then offset, local 6 holds end offset.
  let p ← expect b p [0x20,1,0x20,2,0x41,20,0x6a,0x22,5,0x6a,0x20,2,0x28,2,4,0x6a,
    0x41,0x7f,0x6a,0x41,0,0x20,1,0x6b,0x71,0x20,5,0x6b,0x22,5,0x20,4,0x6a,0x22,6,
    0x20,2,0x28,2,8,0x4b,0x0d,0,0x20,2,0x21,3,0x0c,1,0x0b]
  let p ← skipArenaBlock b p 0 180
  let p ← expect b p [0x20,3,0x20,6,0x36,2,4,0x20,3,0x20,5,0x6a,0x41,20,0x6a,
    0x21,3,0x0b,0x20,3,0x0f]
  guard (p ≤ core.hi)
  return ⟨32,20,4,8⟩
end HaleWasm
