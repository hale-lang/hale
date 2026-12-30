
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

-- The last-block worker supplies the telescope of a single block. For
-- the recursive branch invert only its final-word test and require the
-- remaining derivation on the projected suffix of that same unit.
private def checkBlocks (blocks lastWorker suffix unit : Name) (stops : List (Name × Name)) : MetaM Unit := do
  let env ← getEnv
  let fail := m!"wrong parser block boundary for {blocks}"
  let .inductInfo family ← getConstInfo blocks | throwError fail
  let expected := [`base] ++ stops.map Prod.fst ++ [`last, `step]
  unless family.ctors == expected.map (blocks ++ ·) do throwError fail
  let check (ctor : Name) (ty : Expr) : MetaM Unit := do
    unless Kernel.isDefEqGuarded env {} (← getConstInfo (blocks ++ ctor)).type ty do throwError fail
  for (ctor, worker) in stops do
    forallTelescope (← getConstInfo worker).type fun ps result => do
      unless ps.size > 0 && result.isAppOfArity `HaleWasm.Heap.Spine.ParserResult.Runs 5 do throwError fail
      let image := result.getAppArgs[3]!
      unless image.isApp do throwError fail
      let stop := mkApp (mkConst blocks) image.appArg!
      check ctor (← mkForallFVars (ps.extract 1 ps.size) stop)
  forallTelescope (← getConstInfo lastWorker).type fun ps outcome => do
    unless ps.size > 3 && outcome.isAppOfArity `HaleWasm.Heap.Spine.ParserResult.Runs 5 do throwError fail
    let image := outcome.getAppArgs[3]!
    unless image.isApp do throwError fail
    let tape := image.appArg!
    let claim := mkApp (mkConst blocks) tape
    check `last (← mkForallFVars (ps.extract 1 ps.size) claim)
    let guard ← inferType ps[ps.size - 2]!
    let ok ← inferType ps.back!
    let rest := mkApp (mkConst blocks) (mkApp (mkConst suffix) (mkApp (mkConst unit) tape))
    let step ← mkArrow (mkApp (mkConst ``Not) guard) (← mkArrow ok (← mkArrow rest claim))
    check `step (← mkForallFVars (ps.extract 1 (ps.size - 2)) step)

private def checkBlocksCaller (base domain blocks root : Name) : MetaM Unit := do
  forallTelescope (← getConstInfo base).type fun xs result => do
    unless xs.size == 3 do throwError "wrong caller for {root}"
    let premise ← inferType xs[2]!
    unless premise.isAppOfArity domain 2 && premise.appFn!.appArg! == premise.appArg! do
      throwError "wrong block input for {root}"
    let claim ← mkArrow (mkApp (mkConst blocks) premise.appArg!) result
    let expected ← mkForallFVars (xs.extract 0 2) claim
    unless Kernel.isDefEqGuarded (← getEnv) {} (← getConstInfo root).type expected do
      throwError "wrong block sequence domain or caller result for {root}"

-- Recover the raw input from the source theorem's checked expansion.
-- Instantiate the actual caller type, retaining all the source guards.
private def checkStreamCaller (source caller root : Name) : MetaM Unit := do
  let env ← getEnv
  let fail := m!"wrong packed execution for {root}"
  forallTelescope (← getConstInfo source).type fun ps claim => do
    unless claim.isApp && claim.appArg!.isApp && claim.appArg!.appArg!.isApp do throwError fail
    let first := claim.appArg!.appArg!.appArg!
    let some raw := first.getAppArgs[0]? | throwError fail
    forallTelescope (← getConstInfo caller).type fun xs result => do
      unless xs.size == 3 do throwError fail
      let expected := (← inferType xs[2]!).replaceFVar xs[0]! raw
      unless Kernel.isDefEqGuarded env {} claim expected do throwError fail
      let ty ← mkForallFVars (ps.push xs[1]!) (result.replaceFVar xs[0]! raw)
      unless Kernel.isDefEqGuarded env {} (← getConstInfo root).type ty do throwError fail
