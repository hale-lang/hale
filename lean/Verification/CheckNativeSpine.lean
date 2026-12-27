/- The image of a source family in a native recursive binding, recovered
   from the constructor types as `checkImage` does for Wasm32, over
   `HaleNative.Spine.Image`: every constructor is a node of its own tag
   over its fields in order, a word as a word and a child of the same
   family as a reference to that child's image. The entry's layout has to
   be the one these images imply. -/
open Lean Meta

private def nativeImageLayout (image : Name) : MetaM (List (List Bool)) := do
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
          images := mkApp (mkConst `HaleNative.Spine.Image.ref) (mkApp f x) :: images
        else
          unless Kernel.isDefEqGuarded env {} t (mkApp (mkConst `BitVec) (toExpr (64 : Nat))) do
            throwError "unexpected field of {ctor}"
          flags := false :: flags
          images := mkApp (mkConst `HaleNative.Spine.Image.word) x :: images
      let fs ← mkListLit (mkConst `HaleNative.Spine.Image) images.reverse
      let expected := mkApp2 (mkConst `HaleNative.Spine.Image.node) (toExpr tag) fs
      let actual := mkApp f (mkAppN (mkConst ctor) xs)
      unless Kernel.isDefEqGuarded env {} (← mkLambdaFVars xs actual) (← mkLambdaFVars xs expected) do
        throwError "incorrect recursive image for {ctor}"
      return flags.reverse
    layout := fields :: layout
  return layout.reverse

private def checkNativeImage (image entry projection : Name) : MetaM Unit := do
  let layout ← nativeImageLayout image
  let env ← getEnv
  let actual := mkApp (mkConst projection) (mkConst entry)
  unless Kernel.isDefEqGuarded env {} actual (toExpr layout) do
    throwError "incorrect recursive layout for {image}"
