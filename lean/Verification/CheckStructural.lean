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

/- Recover a strict source call from the original definitions. The
   enclosing caller stays in the model. A separate artifact binding can
   cover the immediate consumer. Check exact operand order before any unfolding of
   the operands themselves. -/
private def readerBody (f : Name) (args : Array Expr) : MetaM Expr := do
  let .defnInfo d ← getConstInfo f | throwError "not a reader caller: {f}"
  return (d.value.beta args).consumeMData

-- Only descend through a unique argument of a strict source application.
-- Look for occurrences in siblings to reject duplicates, never to select
-- a consumer from an arbitrary subterm of a branch or lambda.
private def retainedStep (body call : Expr) (member worker through : Name) : MetaM Expr := do
  let contains := fun (e : Expr) => (e.find? (·.isConstOf member)).isSome
  let mut current := body
  -- Match the projection depth bound in payload_prefix.
  for _ in [:16] do
    let .const f _ := current.getAppFn | throwError "non-call on retained path for {through}"
    unless current.isApp && f.getPrefix == member.getPrefix do
      throwError "non-strict retained path for {through}"
    let args := current.getAppArgs
    if f == worker then
      unless args[0]? == some call && !(args.extract 1 args.size).any contains &&
          !call.getAppArgs.any contains do
        throwError "wrong or repeated reader operand for {through}"
      return current
    let uses := args.filter contains
    unless uses.size == 1 do throwError "non-unique retained path for {through}"
    current := uses[0]!.consumeMData
  throwError "missing retained step for {through}"

private def checkReaderUse (proof publication run source outer request member reference : Name)
    (path : List Name) (prepared : Option (Name × Name × Name × Option (Name × Name)))
    (stage : Option (Name × Name × Name × Name)) : MetaM Unit := do
  let caller :: rest := path | throwError "empty reader path"
  let types := (← getConstInfo caller).type
  let statement := (← getConstInfo proof).type
  forallTelescope types fun xs _ => do
    let mut body ← readerBody caller xs
    for next in rest do
      unless body.isAppOf next do throwError "wrong intermediate call in {proof}"
      -- Preserve uniqueness before substitution, even if the next
      -- function would drop or duplicate one of the actual arguments.
      if stage.isSome && (body.find? (·.isConstOf member)).isSome then
        throwError "reader in intermediate arguments for {proof}"
      body ← readerBody next body.getAppArgs
    let some call := body.find? (·.isAppOf member) | throwError "missing reader in {proof}"
    let args := call.getAppArgs
    let expected := body.replace fun e =>
      if e == call then some (mkAppN (mkConst reference) args) else none
    let original ← inferType (mkAppN (mkConst run) xs)
    let published ← inferType (mkAppN (mkConst publication) args)
    let actual ← instantiateForall statement xs
    unless Kernel.isDefEqGuarded (← getEnv) {} statement (← mkForallFVars xs actual) do
      throwError "reader input type mismatch for {proof}"
    unless actual.isAppOfArity ``And 2 && actual.appArg!.isAppOfArity ``And 2 do
      throwError "invalid reader use {proof}"
    let reached := actual.appFn!.appArg!
    let applied := actual.appArg!.appFn!.appArg!
    let observed := actual.appArg!.appArg!
    let env ← getEnv
    let eq := Kernel.isDefEqGuarded env (← getLCtx)
    unless original.isAppOfArity ``Runs 5 && reached.isAppOfArity ``Makes 5 &&
        original.getAppArgs[1]!.isConstOf source &&
        original.getAppArgs[3]!.isAppOfArity ``Code.call 3 &&
        original.getAppArgs[3]!.appArg! == mkAppN (mkConst outer) xs &&
        original.appArg! == mkAppN (mkConst caller) xs &&
        reached.appArg!.isAppOfArity ``Sigma.mk 4 &&
        reached.getAppArgs[1]! == original.getAppArgs[1]! &&
        reached.getAppArgs[3]! == original.getAppArgs[3]! &&
        reached.appArg!.appArg! == mkAppN (mkConst request) args &&
        eq applied published &&
        eq observed (mkApp original.appFn! expected) do
      throwError "source reader observation mismatch for {proof}"
    if let some (result, producer, supplies, delivery) := prepared then
      -- Drop just the checked premise on the actual producer. The
      -- universal destination quantifiers and Fits condition survive.
      unless args.size > 0 && args[0]!.isAppOf producer && published.isAppOfArity ``And 2 do
        throwError "wrong input producer for {result}"
      let .forallE _ premise rest _ := published.appArg! |
        throwError "missing byte premise for {result}"
      unless !rest.hasLooseBVars && Kernel.isDefEqGuarded env {}
          (← getConstInfo result).type (← mkForallFVars xs rest) do
        throwError "wrong prepared publication for {result}"
      -- Check the parser fact for arbitrary arguments, even where a
      -- caller specializes them to a strict subset of its domain.
      forallTelescope (← getConstInfo producer).type fun ys _ => do
        let output := mkAppN (mkConst producer) ys
        let needed := premise.replace fun e => if e == args[0]! then some output else none
        let expected ← mkForallFVars ys needed
        unless !expected.hasFVar && Kernel.isDefEqGuarded env {}
            (← getConstInfo supplies).type expected do
          throwError "wrong producer guarantee for {result}"
      if let some (finalName, words) := delivery then
        -- The output must be the enclosing call, including its own
        -- terminal and count in every occurrence of the memory contract.
        let raw := mkAppN (mkConst reference) args
        let finalValue := mkAppN (mkConst caller) xs
        let payload := mkConst words
        let relation ← mkAppM ``List.IsPrefix #[mkApp payload finalValue, mkApp payload raw]
        let write := rest.replace fun e => if e == raw then some finalValue else none
        let both := mkApp2 (mkConst ``And) relation write
        unless write != rest && Kernel.isDefEqGuarded env {}
            (← getConstInfo finalName).type (← mkForallFVars xs both) do
          throwError "wrong final observation for {finalName}"
        if let some (through, worker, workerRequest, induction) := stage then
          let step ← retainedStep body call member worker through
          -- Require the exact consumer request in the execution of the
          -- original source, before substituting the reader equation.
          let requestValue := mkAppN (mkConst workerRequest) step.getAppArgs
          let target := mkApp reached.appArg!.appFn! requestValue
          let reaches := mkApp reached.appFn! target
          let operands := step.getAppArgs.set! 0 raw
          let pass ← inferType (mkAppN (mkConst induction) operands)
          let result := mkAppN (mkConst worker) operands
          let context := fun (z : Expr) => body.replace fun e => if e == step then some z else none
          let kept ← withLocalDeclD `z (← inferType result) fun z => do
            let outer := context z
            unless outer.containsFVar z.fvarId! && (outer.find? (·.isConstOf member)).isNone do
              throwError "retained result does not isolate the reader for {through}"
            mkForallFVars #[z] (← mkAppM ``List.IsPrefix #[mkApp payload outer, mkApp payload z])
          let observed ← mkEq finalValue (context result)
          let delivered ← mkAppM ``List.IsPrefix #[mkApp payload finalValue, mkApp payload result]
          let combined := [reaches, published.appFn!.appArg!, pass, kept, observed, delivered].foldr
            (mkApp2 (mkConst ``And)) both
          unless Kernel.isDefEqGuarded env {}
              (← getConstInfo through).type (← mkForallFVars xs combined) do
            throwError "wrong retained observation for {through}"
