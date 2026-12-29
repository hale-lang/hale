/- Audit a generated scalar refinement against its imported model law.
   The model fixes the complete function group and the reference. Two
   linked entries may reduce to the same code, so compare the constant
   used by each run before any reduction. -/
open Lean Meta

private def referenceLaws : Expr → List Expr
  | .app (.app (.const ``And _) a) b => referenceLaws a ++ referenceLaws b
  | e => if e.isAppOfArity `HaleIR.Refines 5 then [e] else []

private def checkReference (claim : Name) (reference : Nat)
    (members : List (Nat × Name)) : MetaM Unit := do
  let [law] := referenceLaws (← getConstInfo claim).type
    | throwError "expected one scalar refinement in {claim}"
  let args := law.getAppArgs
  let env ← getEnv
  let group := mkApp2 (mkConst `HaleCore.Model.groupFns) args[1]! args[2]!
  unless Kernel.isDefEqGuarded env {} group (toExpr (members.map Prod.fst)) do
    throwError "incomplete or incorrect linked group for {claim}"
  let spec := args[3]!
  unless spec.isAppOfArity `HaleIR.Body.mk 3 &&
      Kernel.isDefEqGuarded env {} spec.appFn!.appArg! (toExpr reference) do
    throwError "wrong reference function for {claim}"
  for (id, root) in members do
    let actual := (← getConstInfo root).type
    let entry := Name.mkSimple s!"linked_{id}"
    let run := mkApp (mkConst `HaleWord.run) (mkConst entry)
    let expected := mkApp3 (mkConst `HaleReference.Computes) args[0]! run spec.appArg!
    unless actual.isAppOfArity `HaleReference.Computes 3 &&
        actual.appFn!.appArg! == run &&
        Kernel.isDefEqGuarded env {} actual expected do
      throwError "linked reference mismatch for {root}, expected {entry} against {claim}"

/- Compare imported caller definitions and theorem statements as
   unreduced kernel expressions before any unfolding: distinct terms
   can evaluate to the same Boolean (`true = true`), and a mismatch
   must never fall back to reducing a machine-code reader in `whnf`. -/
private def stripCallerMData : Expr → Expr
  | .mdata _ e => stripCallerMData e
  | .app f a => .app (stripCallerMData f) (stripCallerMData a)
  | .lam n t b bi => .lam n (stripCallerMData t) (stripCallerMData b) bi
  | .forallE n t b bi => .forallE n (stripCallerMData t) (stripCallerMData b) bi
  | .letE n t v b nd => .letE n (stripCallerMData t) (stripCallerMData v) (stripCallerMData b) nd
  | .proj t i s => .proj t i (stripCallerMData s)
  | e => e

private def sameCallerDefinition (actual expected : Name) (role : String) : MetaM Unit := do
  let .defnInfo a ← getConstInfo actual | throwError "expected a definition for {actual}"
  let .defnInfo b ← getConstInfo expected | throwError "expected a definition for {expected}"
  unless stripCallerMData a.value == stripCallerMData b.value do
    throwError "exact definition mismatch for {actual} ({role})"

private def sameCallerTheorem (actual expected : Name) (role : String) : MetaM Unit := do
  let .thmInfo a ← getConstInfo actual | throwError "expected a theorem for {actual}"
  let .defnInfo b ← getConstInfo expected | throwError "expected a definition for {expected}"
  unless stripCallerMData a.type == stripCallerMData b.value do
    throwError "exact statement mismatch for {actual} ({role})"
