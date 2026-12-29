
/- Recover the source operands from the caller claim itself. The
   retained workers live in a different projection. Their transported
   image theorems are checked separately at full argument generality. -/
private def frameWrite {A : Type} (v : HaleIR.Structural.Output.View A) (x ref : A)
    (room : BitVec 64) : Prop :=
  ∀ m b off, HaleIR.Structural.Output.Fits 32 b off room.toNat →
    ∃ after, HaleIR.Structural.Output.publish v x m 32 b off room.toNat =
      some (after, v.span ref, v.terminal ref) ∧
      HaleIR.Structural.Output.Written v ref m after 32 b off room.toNat

private def frameReach {Req : Type → Type} {A B : Type} (source : Bodies Req)
    (caller : Req A) (target : Req B) : Prop :=
  Makes source (.call caller) ⟨B, target⟩

private def checkFrame (root source stream caller outer reference member request : Name)
    (path : List Name) (producer writer consumer expand readStage : Name)
    (pass delivery : Option (Name × Name)) (first : List Name)
    (selection : Option (Name × Name))
    (invocation : Option (Name × List (Name × List Nat))) (initialized : Option Name)
    (continuation : Option (Name × Name × Name × Name × Name × Name))
    (execution : Option (Name × Name × Option Name × List (Name × Name))) : MetaM Unit := do
  let env ← getEnv
  forallTelescope (← getConstInfo caller).type fun xs _ => do
    unless xs.size == 2 do throwError "expected input and room for {root}"
    let mut body ← readerBody caller xs
    for next in path do
      unless body.isAppOf next && (body.find? (·.isConstOf member)).isNone do
        throwError "wrong frame path for {root}"
      body ← readerBody next body.getAppArgs
    let some call := body.find? (·.isAppOf member) | throwError "missing frame reader for {root}"
    let args := call.getAppArgs
    unless args.size ≥ 2 && args[0]!.isAppOfArity producer 1 && args[1]! == xs[1]! do
      throwError "wrong parser or capacity for {root}"
    let data := args[0]!.appArg!
    -- Compare the two operands before specializing to the caller.
    -- In particular a constant caller argument must not hide a substitution.
    forallTelescope (← getConstInfo producer).type fun ys _ => do
      unless ys.size == 1 do throwError "wrong producer arity for {root}"
      let paired ← readerBody producer ys
      let copy := mkApp (mkConst writer) ys[0]!
      unless paired == mkApp2 (mkConst consumer) copy copy do
        throwError "wrong paired arguments for {root}"
    let mut goals := []
    if let some h := initialized then
      goals := [← inferType (mkAppN (mkConst h) xs)]
    let reached ← mkAppM ``frameReach #[mkConst source, mkAppN (mkConst outer) xs,
      mkAppN (mkConst request) args]
    goals := goals ++ [reached]
    if let some (run,steps) := invocation then
      -- Retain the application positions. Definitional equality of the
      -- whole payload would allow a different caller to supply it.
      let mut input := data
      for (f,ws) in steps.reverse do
        unless input.isAppOfArity f (ws.length+1) do throwError "wrong preparation for {root}"
        let operands := input.getAppArgs
        for (w,j) in ws.zipIdx do
          let expected := mkApp2 (mkConst ``BitVec.ofNat) (mkNatLit 64) (mkNatLit w)
          let actual := operands[j+1]!
          unless !actual.hasFVar && Kernel.isDefEqGuarded env {} actual expected do
            throwError "wrong preparation word for {root}"
        input := operands[0]!
      unless input == xs[0]! do throwError "wrong preparation input for {root}"
      goals := goals ++ [(← getConstInfo run).type]
    for run in first do
      goals := goals ++ [← inferType (mkApp (mkConst run) xs[0]!)]
    if let some (worker,run) := selection then
      -- The two operands must name the very same preparation, not
      -- merely produce equal header values after reduction.
      unless data.isAppOfArity worker 1 && body.getAppNumArgs == 2 &&
          data.appArg! == body.getAppArgs[0]! do
        throwError "wrong selector input for {root}"
      goals := goals ++ [← inferType (mkApp (mkConst run) data.appArg!)]
    goals := goals ++ [← inferType (mkApp (mkConst expand) data),
      ← inferType (mkAppN (mkConst readStage) args)]
    let contains := fun (e : Expr) => (e.find? (·.isConstOf member)).isSome
    let last ← match pass with
      | none => pure call
      | some (worker,_) => retainedStep body call member worker root
    unless body.isApp && body.getAppFn.constName?.map Name.getPrefix == some member.getPrefix &&
        (body.getAppArgs.filter contains) == #[last] && !args.any contains do
      throwError "non-unique delivery operand for {root}"
    if let some (_,inspect) := pass then
      goals := goals ++ [← inferType (mkAppN (mkConst inspect) last.getAppArgs)]
    if let some (worker,run) := delivery then
      unless body.isAppOfArity worker 2 && body.appArg! == last do
        throwError "wrong delivery operand for {root}"
      goals := goals ++ [← inferType (mkAppN (mkConst run) body.getAppArgs)]
    let spec := mkAppN (mkConst reference) xs
    if let some (run,site,input,tape,parsed,output) := continuation then
      -- Rebuild the conditional obligation at the actual paired call,
      -- including both arguments and this law's reference result.
      let copy := mkApp (mkConst writer) data
      let join := mkApp2 (mkConst consumer) copy copy
      let expected ← mkAppM `HaleWasm.Heap.Spine.Continuation.Conditional
        #[mkConst `artifactBytes, mkConst site, mkApp (mkConst input) xs[0]!, xs[1]!,
          mkApp (mkConst tape) copy, mkApp (mkConst parsed) join, mkApp (mkConst output) spec]
      unless Kernel.isDefEqGuarded env {} (← getConstInfo run).type (← mkForallFVars xs expected) do
        throwError "wrong parser continuation for {root}"
      if let some (proof,parser,domain,prefixes) := execution then
        let result ← mkAppM `HaleWasm.Heap.Spine.Continuation.Executes
          #[mkConst `artifactBytes, mkConst site, mkConst parser, mkApp (mkConst input) xs[0]!,
            xs[1]!, mkApp (mkConst output) spec]
        let claimed ← match domain with
          | none => pure result
          | some d => mkArrow (mkApp2 (mkConst d) copy copy) result
        unless Kernel.isDefEqGuarded env {} (← getConstInfo proof).type (← mkForallFVars xs claimed) do
          throwError "wrong parser domain or linked frame result for {root}"
        -- The worker was checked on an arbitrary first argument and
        -- an explicit second tape. Preserve all remaining binders and
        -- guards. The caller must supply exactly that second tape.
        for (executed,worker) in prefixes do
          forallTelescope (← getConstInfo worker).type fun params outcome => do
            unless params.size > 1 && outcome.isAppOfArity `HaleWasm.Heap.Spine.ParserResult.Runs 5 do
              throwError "wrong parser prefix worker for {root}"
            let second := outcome.getAppArgs[3]!
            unless second.isApp && Kernel.isDefEqGuarded env {} second.appFn! (mkConst tape) do
              throwError "wrong parser tape for {root}"
            let matched ← mkArrow (← mkEq copy second.appArg!) result
            let expected ← mkForallFVars (xs ++ params.extract 1 params.size) matched
            unless Kernel.isDefEqGuarded env {} (← getConstInfo executed).type expected do
              throwError "wrong guarded caller result for {executed}"
      goals := goals ++ [expected]
    let write ← mkAppM ``frameWrite #[mkConst stream, body, spec, xs[1]!]
    let combined := (goals ++ [← mkEq body spec]).foldr (mkApp2 (mkConst ``And)) write
    unless Kernel.isDefEqGuarded env {} (← getConstInfo root).type (← mkForallFVars xs combined) do
      throwError "wrong frame observation for {root}"
