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
