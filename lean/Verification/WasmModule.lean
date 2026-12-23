/- Arena-ABI functions are private. The linker's function-name map
   supplies symbol identity, as on native. An ordinary @export entry
   is resolved through the module's export section instead. -/
namespace HaleWasm

private def nthIndex (b : Bytes) (p : Nat) : Nat → Option Nat
  | 0 => do return (← read b p).1
  | i+1 => do nthIndex b (← read b p).2 i

private def typeAt (b : Bytes) (p : Nat) : Nat → Option Nat
  | 0 => some p
  | i+1 => do
    guard (byte b p == 0x60)
    let args ← sized b (p+1)
    let results ← sized b args.hi
    typeAt b results.hi i

private structure Module where
  bytes : Bytes
  imported : Nat
  indexStart : Nat
  types : Nat
  typeCount : Nat
  bodies : List Span

-- Other functions (including main) may use the host. Only function
-- imports advance the function index space in this profile. entryBody
-- rejects imported targets, including those reached by a constructor.
private def functionImports (b : Bytes) (p stop : Nat) : Nat → Option Unit
  | 0 => guard (p == stop)
  | n+1 => do
    let modName ← sized b p
    let name ← sized b modName.hi
    guard (name.hi < stop && byte b name.hi == 0)
    let (_,q) ← read b (name.hi+1)
    guard (q ≤ stop)
    functionImports b q stop n

private def openModule (b : Bytes) : Option Module := do
  guard (b.data >>> (8*b.size) == 1 && matchesAt b 0 [0,97,115,109,1,0,0,0])
  let imports ← match findSection b 2 8 64 with
    | none => some 0
    | some i => do
      let (n,p) ← read b i.lo
      guard (n ≤ 1024)
      functionImports b p i.hi n
      pure n
  let funcs ← findSection b 3 8 64
  let (count,q) ← read b funcs.lo
  let types ← findSection b 1 8 64
  let (nt,r) ← read b types.lo
  let code ← findSection b 10 8 64
  let (k,s) ← read b code.lo
  guard (k == count)
  let bodies ← codeBodies b s code.hi k
  return ⟨b,imports,q,r,nt,bodies⟩

-- Locate one function-name subsection. Reject duplicate maps and
-- ambiguous names instead of silently selecting the first overload.
private def namedSection (b : Bytes) (p stop : Nat) (custom : Bool)
    (found : Option Span) : Nat → Option Span
  | 0 => none
  | fuel+1 => do
    if p == stop then return ← found
    guard (p < stop)
    let s ← sized b (p+1)
    guard (s.hi ≤ stop)
    let target := if custom then byte b p == 0 && s.lo+5 ≤ s.hi &&
      matchesAt b s.lo [4,110,97,109,101] else byte b p == 1
    if target then
      guard found.isNone
      namedSection b s.hi stop custom (some s) fuel
    else namedSection b s.hi stop custom found fuel

private def namedIndex (b : Bytes) (name : List Nat) (p stop : Nat)
    (found : Option Nat) : Nat → Option Nat
  | 0 => do
    guard (p == stop)
    return ← found
  | n+1 => do
    let (i,q) ← read b p
    let s ← sized b q
    guard (s.hi ≤ stop)
    if s.hi == s.lo + name.length && matchesAt b s.lo name then
      guard found.isNone
      namedIndex b name s.hi stop (some i) n
    else namedIndex b name s.hi stop found n

private def definedType (m : Module) (f : Nat) : Option Nat := do
  guard (f >= m.imported)
  let i := f - m.imported
  guard (i < m.bodies.length)
  let n ← nthIndex m.bytes m.indexStart i
  guard (n < m.typeCount)
  typeAt m.bytes m.types n

private def entryBody (m : Module) (f : Nat) (ty : List Nat) : Option Span := do
  let p ← definedType m f
  guard (matchesAt m.bytes p ty)
  m.bodies[f - m.imported]?

private def memorySize (b : Bytes) : Option Nat := do
  let s ← findSection b 5 8 64
  guard (byte b s.lo == 1 && byte b (s.lo+1) <= 1)
  let (pages,_) ← read b (s.lo+2)
  return pages * 65536

private def privateIndex (b : Bytes) (name : List Nat) : Option Nat := do
  let exports ← findSection b 7 8 64
  let (n,p) ← read b exports.lo
  guard (findExport b name p n).isNone
  let names ← namedSection b 8 b.size true none 65
  let table ← namedSection b (names.lo+5) names.hi false none 65
  let (count,q) ← read b table.lo
  guard (count ≤ 1024)
  namedIndex b name q table.hi none count

end HaleWasm
