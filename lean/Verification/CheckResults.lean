/- Check scalar result bindings in the imported Artifact module. An
   invocation or a refinement alone supplies no postcondition. -/
import Lean

namespace HaleResultAudit
open Lean Meta

-- Both `run code input = some answer` and the witness equation in
-- `∃ y, run code input = some y ∧ post y` use this observation.
private def result? (t : Expr) : Option (Expr × Expr) := do
  guard (t.isAppOfArity ``Eq 3)
  let run := t.appFn!.appArg!
  guard (run.isAppOfArity `HaleWord.run 2 && t.appArg!.isAppOfArity ``Option.some 2)
  return (run, t.appArg!.appArg!)

private def witness? (t : Expr) : Option Expr := do
  guard (t.isAppOfArity ``Exists 2 && t.appArg!.isLambda)
  let pair := t.appArg!.bindingBody!
  guard (pair.isAppOfArity ``And 2)
  return pair

private def equation (t : Expr) : Expr :=
  match witness? t with
  | some pair => pair.appFn!.appArg!
  | none => t

-- A group proof is a right-associated conjunction. Follow the
-- projection actually used by the proof before checking any types.
-- Comparing two unrelated word expressions can be extremely costly.
private def selects (claim : Name) (i count : Nat) (e : Expr) : Bool := Id.run do
  let mut p := e
  if i + 1 < count then
    unless p.isAppOfArity ``And.left 3 do return false
    p := p.appArg!
  for _ in [:i] do
    unless p.isAppOfArity ``And.right 3 do return false
    p := p.appArg!
  return p.isConstOf claim

-- Eliminate the linked invocation using its own refinement. Recover
-- the original, universally quantified source proposition. Extra
-- variables in a postcondition never become machine arguments.
private def recover (claim root : Name) (f arity count : Nat) : MetaM (Nat × Expr) := do
  let entry := Name.mkSimple s!"linked_{f}"
  let refinement := Name.mkSimple s!"refine_{f}"
  let .thmInfo linked ← getConstInfo root | throwError "expected theorem {root}"
  let uses := linked.value.getUsedConstants
  unless uses.contains claim && uses.contains refinement do
    throwError "missing source or entry proof for {root}"
  let [index] := (List.range count).filter fun i =>
      (linked.value.find? (selects claim i count)).isSome
    | throwError "missing or ambiguous source conjunct for {root}"
  let invocation ← getConstInfo (Name.mkSimple s!"invoke_{f}")
  unless invocation.type.getUsedConstants.contains entry do
    throwError "wrong invocation for {entry}"
  let step := (← getConstInfo refinement).type
  unless step.isAppOfArity ``And 2 do throwError "missing refinement for {entry}"
  forallTelescope linked.type fun xs post => do
    let mut spec := step.appArg!
    if arity > xs.size then throwError "missing arguments for {root}"
    for x in xs[:arity] do
      unless spec.isForall do throwError "unexpected argument for {entry}"
      spec := spec.bindingBody!.instantiate1 x
    let some (call, value) := result? spec | throwError "invalid result for {entry}"
    let some (run, answer) := result? (equation post) | throwError "missing result for {root}"
    -- Do not unfold two different entries that happen to compute the same value.
    unless run.appFn!.appArg!.isConstOf entry && call == run do
      throwError "wrong invocation for {root}, expected {entry}"
    let mut args := run.appArg!
    for x in xs[:arity] do
      unless args.isAppOfArity ``List.cons 3 && args.appFn!.appArg! == x do
        throwError "incorrect arguments for {entry}"
      args := args.appArg!
    unless args.isAppOfArity ``List.nil 1 do throwError "extra arguments for {entry}"
    let body ← match witness? post with
      | some pair => do
        unless answer == mkBVar 0 do throwError "incorrect result witness for {root}"
        pure (pair.appArg!.instantiate1 value)
      | none => mkEq value answer
    return (index, ← mkForallFVars xs body)

-- The model conjoins the members in source order. Binding order in
-- the manifest is immaterial. Split exactly the outer conjunctions,
-- retaining conjunctions inside nullary postconditions.
private def checkGroup (claim : Name) (members : List (Name × Nat × Nat)) : MetaM Unit := do
  let mut goals : Std.HashMap Nat Expr := {}
  for (root, f, arity) in members do
    let suffix := if members.length == 1 then "" else s!"_f{f}"
    unless root == Name.mkSimple s!"{claim}{suffix}_bytes" do
      throwError "wrong linked result member {root} for {claim}"
    let (i, goal) ← recover claim root f arity members.length
    goals := goals.insert i goal
  let env ← getEnv
  let mut rest := (← getConstInfo claim).type
  for i in [:members.length] do
    let mut goal := rest
    if i + 1 < members.length then
      unless rest.isAppOfArity ``And 2 do throwError "too many results for {claim}"
      goal := rest.appFn!.appArg!
      rest := rest.appArg!
    let some actual := goals[i]? | throwError "missing source conjunct {i} for {claim}"
    unless Kernel.isDefEqGuarded env {} goal actual do
      throwError "linked postcondition mismatch for {claim}"

-- Method contracts and quantity arithmetic have their own execution
-- models. Identify them from the imported claim, never from a proposed
-- entry, observation label or proof name.
private def wordClaim (claim : Name) : MetaM Bool := do
  let refs := (← getConstInfo claim).type.getUsedConstants
  return !refs.contains `HaleIR.Quantity.ExactArithmetic &&
    !refs.any (fun name => name.toString.startsWith "Functional.invoke_")

-- Use the declarations that were actually compiled, including ones
-- omitted from the manifest. No binding at all stays model-only.
def check (rows : List (Nat × Bool × List (Option (Name × Nat × Nat)))) : MetaM Unit := do
  let env ← getEnv
  let some idx := env.getModuleIdx? `Artifact | throwError "missing Artifact module"
  let decls := env.header.moduleData[idx.toNat]!.constants.filter fun ci =>
    ci.name.toString.endsWith "_bytes" && (result? (equation ci.type.getForallBody)).isSome
  for (n, required, proposals) in rows do
    let claim := Name.mkSimple s!"c_{n}"
    let results := decls.filter fun ci =>
      ci.name.toString == s!"{claim}_bytes" || ci.name.toString.startsWith s!"{claim}_f"
    if !results.isEmpty || (required && (← wordClaim claim)) then
      let members := proposals.filterMap id
      unless !members.isEmpty && results.size == proposals.length && members.length == proposals.length &&
          members.all (fun (root, _, _) => results.any (·.name == root)) do
        throwError "incorrect linked result group for {claim}"
      checkGroup claim members
end HaleResultAudit
