/- Audit a generated word transfer in the imported package. Recover
   the input telescope from the reference function, independently of
   the proposed theorem. -/
import Main
import Lean

open Lean Meta HaleIR.Structural

private def printSpecification {Req : Type → Type} (H O : Type)
    (source : Bodies Req) (request : H → Req (BitVec 64))
    (value : H → BitVec 64) : Prop :=
  ∀ {stdout : O → String} {status : O → Option Int}
    {pre : H → Prop} {run : H → O} {word : H → BitVec 64},
    (∀ h, pre h → Runs source (.call (request h)) (word h)) →
    HaleIR.PrintsWord stdout status pre run word →
    HaleIR.PrintsWord stdout status pre run value

private def checkPrint (root source request reference : Name) : MetaM Unit := do
  let actual := (← getConstInfo root).type
  let signature := (← getConstInfo reference).type
  let expected ← forallTelescope signature fun xs _ =>
    withLocalDecl `H .implicit (mkSort Level.one) fun H =>
    withLocalDecl `O .implicit (mkSort Level.one) fun O => do
      let types ← xs.mapM fun x => do
        if ← isProof x then throwError "unexpected reference premise for {root}"
        return (`decode, ← mkArrow H (← inferType x))
      withLocalDeclsDND types fun decoders =>
        withLocalDeclD `h H fun h => do
          let args := decoders.map (mkApp · h)
          let call ← mkLambdaFVars #[h] (mkAppN (mkConst request) args)
          let value ← mkLambdaFVars #[h] (mkAppN (mkConst reference) args)
          let spec ← mkAppM ``printSpecification #[H, O, mkConst source, call, value]
          mkForallFVars (#[H, O] ++ decoders) spec
  unless Kernel.isDefEqGuarded (← getEnv) {} actual expected do
    throwError "structural print type mismatch for {root}"

-- Compare elaborated bodies before reduction. Two different inspectors
-- can produce the very same report on a closed input.
private def checkWasmInspector (actual expected : Name) : MetaM Unit := do
  let .defnInfo a ← getConstInfo actual | throwError "expected a definition for {actual}"
  let .defnInfo e ← getConstInfo expected | throwError "expected a definition for {expected}"
  unless a.value == e.value do
    throwError "Wasm returned-value inspection mismatch for {actual}"
