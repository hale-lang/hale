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

/-- That a family of a claim's equations, `ind` (`HaleIR.EquationsN.D{k}`),
    has exactly these constructors, in order: each field a word
    (`BitVec 64`, as `none`) or a value of the claim's family `D{d}` (as
    `some d`). Read from the constructors' declared types, nothing reduced:
    the families a frame row's copiers copy, as the row lists them. -/
private def checkFamilyFields (ind : Name) (fields : List (List (Option Nat))) (role : String) :
    MetaM Unit := do
  let .inductInfo info ← getConstInfo ind | throwError "expected a family for {ind} ({role})"
  unless info.numParams == 0 && info.numIndices == 0 && info.ctors.length == fields.length do
    throwError "family layout mismatch for {ind} ({role})"
  let pre := ind.getPrefix
  for (c, fs) in info.ctors.zip fields do
    let .ctorInfo ci ← getConstInfo c | throwError "family layout mismatch for {ind} ({role})"
    let got ← forallTelescope ci.type fun xs _ => xs.toList.mapM fun x => do
      let t ← inferType x
      if t.isAppOfArity ``BitVec 1 then
        if (← evalNat t.appArg!) == some 64 then return some none
        return none
      let .const n [] := t | return none
      match n with
      | .str p s =>
        if p == pre && s.startsWith "D" then
          return (s.drop 1).toNat?.map some
        return none
      | _ => return none
    unless got == fs.map some do
      throwError "family layout mismatch for {ind} ({role})"
