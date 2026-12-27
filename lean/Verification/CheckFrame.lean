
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
    (pass delivery : Option (Name × Name)) (initialized : Option Name) : MetaM Unit := do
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
    goals := goals ++ [reached, ← inferType (mkApp (mkConst expand) data),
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
    let write ← mkAppM ``frameWrite #[mkConst stream, body, spec, xs[1]!]
    let combined := (goals ++ [← mkEq body spec]).foldr (mkApp2 (mkConst ``And)) write
    unless Kernel.isDefEqGuarded env {} (← getConstInfo root).type (← mkForallFVars xs combined) do
      throwError "wrong frame observation for {root}"
