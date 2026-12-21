/- Follow both successful reservation paths of a validated module.
   Check nesting in the skipped error code, so a byte resembling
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

def arena (b : Bytes) (wrapper internalName providerName : List Nat) : Option (HaleArena.Layout × HaleArena.Gate) := do
  let m ← openModule b
  let f ← privateIndex b wrapper
  let g ← privateIndex b internalName
  let publicCode ← entryBody m f [0x60,3,127,126,126,1,127]
  let core ← entryBody m g [0x60,3,127,127,127,1,127]
  -- A live private arena skips the shared branch. Size and alignment
  -- are passed through i32.wrap_i64, lossless for a valid request.
  let p ← expect b publicCode.lo [0,2,64,2,64,2,64,0x20,0,0x45,0x0d,0,0x20,0,0x28,2,76,0x45,0x0d,0]
  -- The shared-flag branch has no lock on Wasm. Require unshared
  -- memory, the same core call and a return on successful allocation.
  let _ ← memorySize b
  let p ← expect b p [0x20,0,0x20,1,0xa7,0x20,2,0xa7,0x10]
  let (callee,p) ← read b p
  guard (callee == g)
  let p ← expect b p [0x22,0,0x0d,1]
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
  -- A fixed arena branches to the null return. Select the larger of
  -- the default capacity and size + alignment, then check the byte cap.
  let p ← expect b p [0x20,0,0x28,2,32,0x0d,1,0x20,1,0x20,4,0x6a,0x22,3,0x20,0,
    0x28,2,4,0x22,5,0x20,3,0x20,5,0x4b,0x1b,0x21,5,2,64,0x20,0,0x28,2,40,
    0x22,3,0x45,0x0d,0,0x20,0,0x28,2,36,0x20,5,0x6a,0x20,3,0x4d,0x0d,0]
  let p ← skipArenaBlock b p 0 32
  -- The optimizer drops the unused arena argument from the private
  -- Wasm provider. Verify its index and signature.
  let p ← expect b p [2,64,0x20,5,0x10]
  let (provider,p) ← read b p
  guard (provider == (← privateIndex b providerName))
  let _ ← entryBody m provider [96,1,127,1,127]
  let p ← expect b p [0x22,3,0x0d,0]
  let p ← skipArenaBlock b p 0 32
  -- fresh.next, arena.head, byte total, then realign on fresh.data.
  let p ← expect b p [0x20,3,0x20,2,0x36,2,0,0x20,3,0x28,2,8,0x21,2,0x20,0,0x20,3,
    0x36,2,0,0x20,0,0x20,2,0x20,0,0x28,2,36,0x6a,0x36,2,36,0x20,1,0x20,3,
    0x41,20,0x6a,0x22,0,0x6a,0x20,3,0x28,2,4,0x6a,0x41,0x7f,0x6a,0x41,0,0x20,1,
    0x6b,0x71,0x20,0,0x6b,0x22,5,0x20,4,0x6a,0x21,6,0x0b]
  let p ← expect b p [0x20,3,0x20,6,0x36,2,4,0x20,3,0x20,5,0x6a,0x41,20,0x6a,
    0x21,3,0x0b,0x20,3,0x0f]
  guard (p ≤ core.hi)
  return (⟨32,20,4,8⟩,.singleAgent)
end HaleWasm
