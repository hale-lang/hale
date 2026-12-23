/- Run inside the compiled package, once per inventory. A declaration
   cone records names but cannot by itself distinguish an implication
   inside a conjunct from an unconditional application of Ready. -/
import Main
import Lean

open Lean Meta

-- Each conjunct ranges only over the arguments of the reference.
-- Keep the same applications, argument order and unsigned budget.
private def checkRange (root ref source view : Name) (budget : Nat) (requests : List Name) :
    MetaM Unit := do
  let env ← getEnv
  let refType := (← getConstInfo ref).type
  let mut rest := (← getConstInfo root).type
  let mut seen := #[]
  repeat
    let pair := rest.isAppOfArity ``And 2
    let leaf := if pair then rest.appFn!.appArg! else rest
    let some call := leaf.getForallBody.getAppArgs[3]?
      | throwError "missing byte request for {root}"
    let some req := call.getAppFn.constName?
      | throwError "missing byte constructor for {root}"
    unless requests.contains req do throwError "unexpected byte request for {root}"
    let expected ← forallTelescope refType fun xs _ => do
      for x in xs do
        if ← isProof x then throwError "unexpected reference premise for {root}"
      let some n := xs[budget]? | throwError "missing capacity argument for {root}"
      let size ← mkAppM ``BitVec.toNat #[n]
      let ready ← mkAppM ``HaleIR.Structural.Output.Ready #[mkConst source,
        mkAppN (mkConst req) xs, mkConst view, mkAppN (mkConst ref) xs, size]
      mkForallFVars xs ready
    unless Kernel.isDefEqGuarded env {} leaf expected do
      throwError "byte range type mismatch for {root} at {req}"
    seen := seen.push req
    unless pair do break
    rest := rest.appArg!
  unless requests.all (seen.contains ·) do throwError "missing byte observation for {root}"
