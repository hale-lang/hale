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

-- Recover the full image from the constructor types, independent of
-- the producer's definitions. Check open field variables, including
-- field order and the recursive edge, even for unobserved outputs.
private def imageLayout (image : Name) (children : List Name) : MetaM (List (List Bool)) := do
  let f := mkConst image
  let some family := (← getConstInfo image).type.bindingDomain!.constName?
    | throwError "expected inductive family for {image}"
  let info ← getConstInfoInduct family
  let env ← getEnv
  let mut layout : List (List Bool) := []
  for ctor in info.ctors, tag in [:info.ctors.length] do
    let fields ← forallTelescope (← getConstInfo ctor).type fun xs _ => do
      let mut flags := []
      let mut images := []
      for x in xs do
        let t ← inferType x
        if t.isConstOf family then
          flags := true :: flags
          images := mkApp (mkConst `HaleWasm.Heap.Image.ref) (mkApp f x) :: images
        else if let some child ← children.findSomeM? fun child => do
            let dom := (← getConstInfo child).type.bindingDomain!
            return if t == dom then some child else none then
          flags := true :: flags
          images := mkApp (mkConst `HaleWasm.Heap.Image.ref) (mkApp (mkConst child) x) :: images
        else
          unless Kernel.isDefEqGuarded env {} t (mkApp (mkConst `BitVec) (toExpr (64 : Nat))) do
            throwError "unexpected field of {ctor}"
          flags := false :: flags
          images := mkApp (mkConst `HaleWasm.Heap.Image.word) x :: images
      let fs ← mkListLit (mkConst `HaleWasm.Heap.Image) images.reverse
      let expected := mkApp2 (mkConst `HaleWasm.Heap.Image.node) (toExpr tag) fs
      let actual := mkApp f (mkAppN (mkConst ctor) xs)
      unless Kernel.isDefEqGuarded env {} (← mkLambdaFVars xs actual) (← mkLambdaFVars xs expected) do
        throwError "incorrect recursive image for {ctor}"
      return flags.reverse
    layout := fields :: layout
  return layout.reverse

-- Terminal arms can carry an unused value of another family. Validate
-- the entire child image on open terms even though the worker ignores it.
private def checkImage (image entry projection : Name) (children : List Name := []) : MetaM Unit := do
  for child in children do
    discard <| imageLayout child []
  let layout ← imageLayout image children
  let env ← getEnv
  let actual := mkApp (mkConst projection) (mkConst entry)
  unless Kernel.isDefEqGuarded env {} actual (toExpr layout) do
    throwError "incorrect recursive layout for {image}"
