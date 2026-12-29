
-- Recover the actual expansion and reference result from the checked
-- restricted caller. Retain the final worker's entire telescope after
-- fuel, including the acceptance premise on the unconsumed tail.
private def checkFrameReader (base domain worker root : Name) : MetaM Unit := do
  let env ← getEnv
  forallTelescope (← getConstInfo base).type fun xs result => do
    unless xs.size == 3 && result.isAppOfArity `HaleWasm.Heap.Spine.Continuation.Executes 6 do
      throwError "wrong restricted caller for {root}"
    let premise ← inferType xs[2]!
    unless premise.isAppOfArity domain 2 && premise.appFn!.appArg! == premise.appArg! do
      throwError "wrong caller expansion for {root}"
    forallTelescope (← getConstInfo worker).type fun ps outcome => do
      unless ps.size > 1 && outcome.isAppOfArity `HaleWasm.Heap.Spine.ParserResult.Runs 5 do
        throwError "wrong final worker for {root}"
      let second := outcome.getAppArgs[3]!
      unless second.isApp do throwError "missing worker tape for {root}"
      let matched ← mkArrow (← mkEq premise.appArg! second.appArg!) result
      let expected ← mkForallFVars (xs.extract 0 2 ++ ps.extract 1 ps.size) matched
      unless Kernel.isDefEqGuarded env {} (← getConstInfo root).type expected do
        throwError "wrong final reader domain or caller result for {root}"
