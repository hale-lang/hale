/- The caller-arena setter the receiver proofs follow. The TLS
   slot must hold the live caller arena. The platform TLS resolver,
   stack and ABI preservation across the call are premises. Reject
   unsupported frame layouts or calls to any other destination. -/
namespace HaleWord

private def le32 (bytes : List Nat) : Option Nat :=
  match bytes with
  | a::b::c::d::_ => some (a + 256*b + 65536*c + 16777216*d)
  | _ => none

private def displaced (pc offset bits : Nat) (scale : Nat := 1) : Int :=
  (pc : Int) + (scale : Int) *
    (if offset < 2^(bits-1) then (offset : Int) else (offset : Int) - 2^bits)

-- Stop only at the complete, matching restoration sequence. The leaf
-- decoder must reach the synthetic return exactly at this boundary.
private def wordsAt (bs : List Nat) (start count : Nat) : Option (List Nat) :=
  (List.range count).mapM fun i => le32 (bs.drop (4*(start+i)))

-- Decode the page-relative address of the actual TLV descriptor or
-- the diagnostic name. The name is unused on a successful re-entry.
private def literalARM (pc page add : Nat) : Option Int := do
  guard (page &&& 0x9f00001f == 0x90000000 && add &&& 0xffc003ff == 0x91000000)
  let off := ((page >>> 5)%524288)*4 + ((page >>> 29)%4)
  return displaced (pc / 4096 * 4096) off 21 4096 + ((add >>> 10)%4096 : Nat)

/-- The setter and the re-entry lookup resolve the same TLS slot.
    The platform TLV resolver on Apple preserves x8. -/
def setSlotARM (pc tls : Nat) (bs : List Nat) : Option Nat := do
  guard ((← wordsAt bs 0 3) == [0xa9bf7bfd,0x910003fd,0xaa0003e8])
  let [page,add] ← wordsAt bs 3 2 | none
  guard ((← literalARM (pc+12) page add) == (tls : Int))
  guard ((← wordsAt bs 5 5) == [0xf9400009,0xd63f0120,0xf9000008,0xa8c17bfd,0xd65f03c0])
  return tls

def setSlotSysV (tls : Nat) (bs : List Nat) : Option Nat := do
  guard (bs.take 5 == [0x64,0x48,0x89,0x3c,0x25])
  guard ((← le32 (bs.drop 5)) == tls && bs[9]? == some 0xc3)
  return tls

end HaleWord
