/- Read-only tables in private word entries. No imported memory or
   imported global or store. The caller supplies the active data bytes
   unchanged at entry, and the named runtime calls preserve them.
   Address arithmetic wraps at i32. The memarg offset and the end
   of the access do not wrap. -/
namespace HaleWasm
open HaleWord

-- A candidate window only limits proof search. Compare the *actual*
-- effective address against the addresses in it. The value in the
-- default arm cannot justify a load: its coverage bit is zero.
private def tableWindow (b : Bytes) (base : Nat) (addr : Expr) (offset : Nat) :
    Option (Expr × Expr) := do
  let size ← memorySize b
  guard (size ≤ 2^32)
  let mut value := Expr.lit 0
  let mut found := Expr.lit 0
  for i in [0:8] do
    let a := base + i*8
    let p := a + offset
    if p+8 ≤ size then
      if let some k := dataPosition b p 8 then
        let w := BitVec.ofNat 64 (b.data >>> (8*k))
        let key := Expr.lit (BitVec.ofNat 64 a)
        value := .pick .eq addr key (.lit w) value
        found := .pick .eq addr key (.lit 1) found
  return (value,found)

-- The implication checked by readTable is a fact about all words,
-- including upper bits that never enter the address calculation.
private def covered (arity : Nat) (reached found : Expr) : Bool :=
  finiteAgree (some (.pick .eq reached (.lit 0) (.lit 1) found))
    (.lit 1 : HaleIR.Expr arity .word)

private theorem covered_on_path {arity : Nat} {reached found : Expr}
    (ok : covered arity reached found = true) (ρ : HaleIR.Inputs arity)
    (go : reached.eval (List.ofFn ρ) = some 1) :
    found.eval (List.ofFn ρ) = some 1 := by
  have h := finite_agree (code := some (.pick .eq reached (.lit 0) (.lit 1) found))
    (body := (.lit 1 : HaleIR.Expr arity .word)) ok ρ
  cases ef : found.eval (List.ofFn ρ) <;>
    simp [run, Expr.eval, go, ef, Cmp.select, HaleIR.eval] at h ⊢
  exact h

private def readTable (b : Bytes) (arity : Nat) (addr : Expr) (offset : Nat)
    (reached : Expr) : Option Expr := do
  let base ← match addr with
    | .lit a | .band (.add (.lit a) _) _ | .band (.add _ (.lit a)) _ => some a.toNat
    | _ => none
  let (value,found) ← tableWindow b base addr offset
  guard (covered arity reached found)
  return value

/-- Private values only. Both successors and any called body are
    interpreted in the current activation. An indexed load must be
    justified for every input that reaches it, using the same finite
    comparison as the returned word. -/
def checkedValue (b : Bytes) (name : List Nat) (arity : Nat) : Option Expr := do
  if let some plain := branchValue b name arity then return plain
  let m ← openModule b
  let body ← namedBody b name arity true
  let s ← activate b body (.parent :: inputs arity)
  branches m {load? := some (readTable b arity)} s [] [] 12 1024

end HaleWasm
