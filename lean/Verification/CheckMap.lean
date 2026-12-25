/- Recover all members from the type of the imported law before any
   reduction of functions. Equal bodies need not be the same member. -/
open Lean Meta

private def checkMap (claim reference : Name) (members : List (Nat × Name)) : MetaM Unit := do
  let law := (← getConstInfo claim).type
  unless law.isAppOfArity `HaleIR.ReturnsLike 6 do
    throwError "expected a structural law in {claim}"
  let args := law.getAppArgs
  unless args[4]!.isAppOfArity `HaleIR.Entry.mk 4 && args[4]!.appArg!.isConstOf reference do
    throwError "incorrect reference for {claim}"
  let mut tail := args[5]!
  for _ in members do
    unless tail.isAppOfArity `List.cons 3 do throwError "extra linked member for {claim}"
    let entry := tail.appFn!.appArg!
    unless entry.isAppOfArity `HaleIR.Entry.mk 4 do throwError "unexpected member of {claim}"
    let some (id,_) := members.find? (fun (_,name) => entry.appArg!.isConstOf name)
      | throwError "missing linked member for {claim}"
    unless Kernel.isDefEqGuarded (← getEnv) {} entry.appFn!.appArg! (toExpr id) do
      throwError "incorrect function identity for {claim}"
    tail := tail.appArg!
  unless tail.isAppOfArity `List.nil 1 do throwError "incomplete linked group for {claim}"

