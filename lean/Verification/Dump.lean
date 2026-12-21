/- Emit the complete declaration cone of one theorem in the Lean
   declaration JSONL format. Run with the project's Lean and compiled modules.
   Importing a module is a trust boundary. This is dependency extraction,
   and makes no claim that a handwritten JSONL file came from Lean. -/
import Lean
open Lean

private def kind : ConstantInfo → String
  | .thmInfo _ => "theorem"
  | .axiomInfo _ => "axiom"
  | .opaqueInfo _ => "opaque"
  | .defnInfo _ => "def"
  | .inductInfo _ => "inductive"
  | .ctorInfo _ => "constructor"
  | .recInfo _ => "recursor"
  | .quotInfo _ => "quotient"

private def refs (e : Expr) := e.getUsedConstants.toList

-- The name is only a convention for generated axioms. An ordinary
-- theorem with that spelling is not evidence of native evaluation.
private def nativeAxiom (c : ConstantInfo) : Bool :=
  match c with
  | .axiomInfo a =>
    let parts := a.name.toString.splitOn "."
    [`Lean.ofReduceBool, `Lean.ofReduceNat, `ofReduceBool, `ofReduceNat].contains a.name ||
      (parts.contains "_native" && (parts.getLast?.getD "").startsWith "ax_")
  | _ => false

def main (args : List String) : IO Unit := do
  let [mod, root, path] := args | throw (IO.userError "usage: Dump.lean Module Theorem out.jsonl")
  let roots ← if root.startsWith "@" then do
      let names ← IO.FS.readFile (root.drop 1).toString
      pure (names.splitOn "\n" |>.filter (· != ""))
    else pure [root]
  if roots.isEmpty then throw (IO.userError "expected at least one root")
  initSearchPath (← findSysroot)
  let env ← importModules #[{ module := mod.toName }] {}
  let mut seen : NameSet := {}
  let mut queue := (roots.map String.toName).toArray
  let mut lines := #[]
  let mut i := 0
  while i < queue.size do
    let name := queue[i]!
    i := i+1
    if seen.contains name then continue
    seen := seen.insert name
    let some c := env.checked.get.find? name
      | throw (IO.userError s!"unresolved dependency {name}")
    let typeRefs := refs c.type
    -- `value?` alone suppresses theorem and opaque proofs.
    let body := c.value? (allowOpaque := true)
    let mut bodyRefs := body.toList.flatMap refs
    -- Inductive declarations and primitive recursors do not expose a
    -- normal value expression. Visit their constructors and rule terms.
    if let .inductInfo v := c then
      bodyRefs := bodyRefs ++ v.ctors ++ v.all.filter (· != name)
    if let .recInfo v := c then
      bodyRefs := bodyRefs ++ v.all ++ v.rules.flatMap (fun rule => rule.ctor :: refs rule.rhs)
    bodyRefs := bodyRefs.eraseDups
    let allRefs := typeRefs ++ bodyRefs
    for r in allRefs do
      if !seen.contains r then queue := queue.push r
    let moduleName := (env.getModuleIdxFor? name).map fun idx => env.header.moduleNames[idx.toNat]!
    let sig := toString c.type
    -- Printing a shared proof DAG as a tree can be exponentially large.
    -- Presence and references come directly from the kernel expression.
    -- Retain the legacy size metric only for shallow single-root bodies.
    let bytes := match body with
      | none => some 0
      | some v => if root.startsWith "@" || v.approxDepth > 12 then none
                  else some (toString v).utf8ByteSize
    let line := Json.mkObj [
      ("name", toJson name.toString), ("module", toJson (moduleName.getD mod.toName).toString),
      ("kind", toJson (kind c)), ("signature", toJson (sig.take 220).toString),
      ("stmt_bytes", toJson sig.utf8ByteSize), ("body_bytes", toJson bytes),
      ("body_present", toJson body.isSome),
      ("sorry", toJson (allRefs.contains `sorryAx)), ("unsafe", toJson c.isUnsafe),
      ("native_decide", toJson (nativeAxiom c)),
      ("type_uses", toJson (typeRefs.map Name.toString)),
      ("proof_uses", toJson (bodyRefs.map Name.toString)),
      ("extraction", toJson "hale-kernel-cone-v1")]
    lines := lines.push line.compress
  IO.FS.writeFile path (String.intercalate "\n" lines.toList ++ "\n")
