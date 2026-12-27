/- Run in the imported package. Declaration names do not say which
   parameter limits execution or whether the bound has extra premises. -/
import Main
import Lean

open Lean Meta

-- Rebuild each statement with the chosen binder from the function type.
-- In particular, two word parameters need not have the same value.
private def checkArguments (root fn : Name) (budget : Nat) (leaf : Expr)
    (build : Array Expr → Expr → MetaM Expr) : MetaM Unit := do
  let expected ← forallTelescope (← getConstInfo fn).type fun xs _ => do
    for x in xs do
      if ← isProof x then throwError "unexpected reference premise for {root}"
    let some n := xs[budget]? | throwError "missing capacity argument for {root}"
    let size ← mkAppM ``BitVec.toNat #[n]
    mkForallFVars xs (← build xs size)
  unless Kernel.isDefEqGuarded (← getEnv) {} leaf expected do
    throwError "byte range type mismatch for {root} at argument {budget}"

private def checkConjuncts (root : Name) (names : List Name)
    (check : Expr → MetaM Name) : MetaM Unit := do
  let mut rest := (← getConstInfo root).type
  let mut seen := #[]
  repeat
    let pair := rest.isAppOfArity ``And 2
    let leaf := if pair then rest.appFn!.appArg! else rest
    let name ← check leaf
    unless names.contains name do throwError "unexpected entry for {root}"
    seen := seen.push name
    unless pair do break
    rest := rest.appArg!
  unless names.all (seen.contains ·) do throwError "missing entry for {root}"

private def checkCapacity (root span : Name) (budget : Nat)
    (entries : List (Name × Name)) : MetaM Unit := do
  checkConjuncts root (entries.map Prod.fst) fun leaf => do
    let some lhs := leaf.getForallBody.getAppArgs[2]?
      | throwError "missing capacity comparison for {root}"
    let some call := lhs.getAppArgs[0]? | throwError "missing span for {root}"
    let some entry := call.getAppFn.constName? | throwError "missing entry for {root}"
    let some fn := entries.lookup entry | throwError "unexpected capacity entry for {root}"
    checkArguments root fn budget leaf fun xs size => do
      let mut tuple := xs.back!
      for x in xs.pop.reverse do tuple ← mkAppM ``Prod.mk #[x, tuple]
      mkAppM ``LE.le #[mkApp (mkConst span) (mkApp (mkConst entry) tuple), size]
    return entry

private inductive BytePremise where
  | byte
  | words (read : Name)
  | selected (predicate : Name)

private def checkOutput (kind root ref source view : Name) (budget : Nat)
    (requests : List Name) (premises : List (Nat × BytePremise)) : MetaM Unit := do
  checkConjuncts root requests fun leaf => do
    let some call := leaf.getForallBody.getAppArgs[3]?
      | throwError "missing byte request for {root}"
    let some req := call.getAppFn.constName?
      | throwError "missing byte constructor for {root}"
    unless requests.contains req do throwError "unexpected byte request for {root}"
    checkArguments root ref budget leaf fun xs size => do
      let mut goal ← mkAppM kind #[mkConst source, mkAppN (mkConst req) xs, mkConst view,
        mkAppN (mkConst ref) xs, size]
      -- Rebuild the same implication on every request, preserving order.
      -- No manifest text is elaborated as an arbitrary Lean expression.
      for (slot, premise) in premises.reverse do
        let some arg := xs[slot]? | throwError "missing byte input {slot} for {root}"
        let condition ← match premise with
          | .byte => mkAppM ``LT.lt #[← mkAppM ``BitVec.toNat #[arg], toExpr (256 : Nat)]
          | .words read => mkAppM `HaleIR.Structural.Output.Exact #[← mkAppM read #[arg]]
          | .selected predicate => mkAppM predicate #[arg]
        unless ← isProp condition do throwError "invalid byte predicate for {root}"
        goal ← mkArrow condition goal
      return goal
    return req

-- Check the size interpretation on open constructor fields. This also
-- keeps a discarded payload or an altered recursive count from changing
-- the meaning of a byte or capacity certificate.
private def checkWriterSpan (span : Name) (words : Option Name)
    (singleWord : Bool := true) (payloadView : Bool := false) (wordView : Bool := false) : MetaM Unit := do
  let some family := (← getConstInfo span).type.bindingDomain!.constName?
    | throwError "expected a sequence for {span}"
  let info ← getConstInfoInduct family
  -- The payload slice and a standalone range observation can read
  -- either field order. Only the slice requires an empty terminal.
  if payloadView && (info.ctors.length != 2 || words.isNone) then
    throwError "unexpected payload sequence for {span}"
  let env ← getEnv
  let word := mkApp (mkConst ``BitVec) (toExpr (64 : Nat))
  let mut cells := 0
  for ctor in info.ctors do
    let arity ← forallTelescope (← getConstInfo ctor).type fun xs _ => do
      let value := mkAppN (mkConst ctor) xs
      let check (f : Name) (expected : Expr) := do
        let actual := mkApp (mkConst f) value
        unless Kernel.isDefEqGuarded env {} (← mkLambdaFVars xs actual)
            (← mkLambdaFVars xs expected) do
          throwError "incorrect sequence observation {f} for {ctor}"
      let children ← xs.filterM fun x => do return (← inferType x).isConstOf family
      match children.toList with
      | [] =>
        if payloadView && !xs.isEmpty then throwError "payload terminal has fields"
        check span (toExpr (0 : Nat))
        if let some read := words then check read (← mkListLit word [])
      | [tail] =>
        -- An element count can include records with several fields.
        -- Keep the exact layout check for every word or byte observation.
        check span (mkApp (mkConst ``Nat.succ) (mkApp (mkConst span) tail))
        if singleWord || words.isSome then
          unless xs.size == 2 && (payloadView || wordView || xs[1]! == tail) do
            throwError "unexpected recursive payload of {ctor}"
          let w := if xs[1]! == tail then xs[0]! else xs[1]!
          unless Kernel.isDefEqGuarded env {} (← inferType w) word do
            throwError "unexpected word type for {ctor}"
          if let some read := words then
            check read (← mkAppM ``List.cons #[w, mkApp (mkConst read) tail])
      | _ => throwError "unexpected recursive fields of {ctor}"
      return children.size
    cells := cells + arity
  if (payloadView || wordView) && cells != 1 then throwError "expected one recursive word cell"

-- The tag and field are observations, not names for the checker to
-- trust. A non-payload arm must return none, including every failure.
private def checkPayload (view span : Name) (tag field : Nat) : MetaM Unit := do
  let some result := (← getConstInfo view).type.bindingDomain!.constName?
    | throwError "expected a tagged result for {view}"
  let seq := (← getConstInfo span).type.bindingDomain!
  let info ← getConstInfoInduct result
  let env ← getEnv
  let word := mkApp (mkConst ``BitVec) (toExpr (64 : Nat))
  unless tag < info.ctors.length do throwError "unknown payload tag"
  for ctor in info.ctors, i in [:info.ctors.length] do
    forallTelescope (← getConstInfo ctor).type fun xs _ => do
      if i == tag && field >= xs.size then throwError "unknown payload field"
      for x in xs, j in [:xs.size] do
        let expected := if i == tag && j == field then seq else word
        unless Kernel.isDefEqGuarded env {} (← inferType x) expected do
          throwError "unexpected payload type for {ctor}"
      let actual := mkApp (mkConst view) (mkAppN (mkConst ctor) xs)
      let expected := if i == tag then mkApp2 (mkConst ``Option.some [.zero]) seq xs[field]!
                      else mkApp (mkConst ``Option.none [.zero]) seq
      unless Kernel.isDefEqGuarded env {} (← mkLambdaFVars xs actual)
          (← mkLambdaFVars xs expected) do
        throwError "incorrect payload observation for {ctor}"

-- The bound counts a particular producer's result on one field.
-- Check that open equation and zero on every other input constructor.
private def checkPreparedSpan (view span producer : Name) (tag field : Nat) : MetaM Unit := do
  let .defnInfo v ← getConstInfo view | throwError "expected a definition for {view}"
  let some family := v.type.bindingDomain!.constName?
    | throwError "expected a tagged input for {view}"
  let info ← getConstInfoInduct family
  unless tag < info.ctors.length do throwError "unknown input tag for {view}"
  let env ← getEnv
  -- Abstract the producer so that a constant or discarding function
  -- cannot make two different fields look definitionally equal.
  withLocalDeclD `make (← getConstInfo producer).type fun make => do
    let abstractCall (body : Expr) := body.replace fun e =>
      if e.isConstOf producer then some make else none
    for ctor in info.ctors, i in [:info.ctors.length] do
      forallTelescope (← getConstInfo ctor).type fun xs _ => do
        let expected ← if i == tag then do
            let some x := xs[field]? | throwError "unknown input field for {view}"
            mkAppM span #[← mkAppM producer #[x]]
          else pure (toExpr (0 : Nat))
        let actual := mkApp v.value (mkAppN (mkConst ctor) xs)
        let close (e : Expr) := mkLambdaFVars (#[make] ++ xs) (abstractCall e)
        unless Kernel.isDefEqGuarded env {} (← close actual) (← close expected) do
          throwError "incorrect input observation for {ctor}"
