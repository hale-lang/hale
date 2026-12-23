/- Compare freshly compiled closed Lean theorem types with their originals.
   Run from a trusted, compiled Lake project. Never import its proofs into
   the candidate environment, or load candidate definitions into the project. -/
import Lean
open Lean

private def candidateModule := `HaleKernelProofs

private def canonical (s : String) : IO Name := do
  let n := s.toName
  if n.isAnonymous || n.toString != s then
    throw (IO.userError s!"expected a canonical Lean name, got '{s}'")
  return n

private def theoremInfo (env : Environment) (n : Name) : IO TheoremVal := do
  let some (.thmInfo t) := env.checked.get.find? n
    | throw (IO.userError s!"missing theorem '{n}'")
  unless t.levelParams.isEmpty do
    throw (IO.userError s!"expected a monomorphic theorem '{n}'")
  return t

private structure Candidate where
  name : Name
  type : Expr
  axioms : Array Name

private def checkCandidate (env : Environment) (idx : ModuleIdx) (i : Nat) : IO Candidate := do
  let name := Name.str candidateModule s!"proof_{i}"
  unless env.getModuleIdxFor? name == some idx do
    throw (IO.userError s!"expected '{name}' in {candidateModule}")
  let thm ← theoremInfo env name
  if env.hasUnsafe thm.type || env.hasUnsafe thm.value then
    throw (IO.userError s!"unsafe reference in '{name}'")
  for n in thm.type.getUsedConstants do
    if env.getModuleIdxFor? n == some idx then
      throw (IO.userError s!"generated constant '{n}' in statement of '{name}'")
  let (axs, _) ← (collectAxioms name : CoreM (Array Name)).toIO
    { fileName := "", fileMap := default, initHeartbeats := ← IO.getNumHeartbeats } { env }
  for ax in axs do
    unless [`propext, `Classical.choice, `Quot.sound].contains ax do
      throw (IO.userError s!"disallowed axiom '{ax}' in '{name}'")
  return { name, type := thm.type, axioms := axs.qsort Name.lt }

-- Pin just this .olean. Neither the Lake paths nor other objects in the
-- candidate directory participate in resolving any transitive imports.
private def candidates (build : System.FilePath) (count : Nat) : IO (Array Candidate) := do
  let saved ← searchPathRef.get
  try
    searchPathRef.set (← getBuiltinSearchPath (← getBuildDir))
    let file := build / "HaleKernelProofs.olean"
    let arts : NameMap ImportArtifacts := ({} : NameMap ImportArtifacts).insert
      candidateModule (.ofArrays #[#[file]])
    let env ← importModules #[{module := candidateModule}] {} (arts := arts) (level := .private)
    let some idx := env.getModuleIdx? candidateModule
      | throw (IO.userError s!"missing module '{candidateModule}'")
    for imp in env.header.moduleData[idx.toNat]!.imports do
      unless [`Init, `Lean].contains imp.module do
        throw (IO.userError s!"unexpected candidate import '{imp.module}'")
    (Array.range count).mapM (checkCandidate env idx)
  finally
    searchPathRef.set saved

private def compareType (env : Environment) (original : Name) (c : Candidate) : IO Json := do
  -- Only the statement is read from the project. First check that the
  -- candidate statement is meaningful there, then compare the two terms.
  let ty := (← theoremInfo env original).type
  let .ok sort := Kernel.check env {} c.type
    | throw (IO.userError s!"candidate statement '{c.name}' does not typecheck in the project")
  unless sort.isProp do
    throw (IO.userError s!"expected a proposition for '{c.name}'")
  let .ok eq := Kernel.isDefEq env {} c.type ty
    | throw (IO.userError s!"kernel comparison failed for '{original}' and '{c.name}'")
  return Json.mkObj [("name", toJson original.toString), ("candidate", toJson c.name.toString),
    ("corresponds", toJson eq), ("axioms", toJson (c.axioms.map Name.toString))]

def main (args : List String) : IO Unit := do
  let build :: out :: mod :: roots := args
    | throw (IO.userError "usage: KernelReplay.lean BUILD_DIR OUT.json MODULE ROOT [ROOT ...]")
  if roots.isEmpty then throw (IO.userError "expected at least one theorem")
  let moduleName ← canonical mod
  let names ← roots.mapM canonical
  initSearchPath (← getBuildDir)
  let cs ← candidates build names.length
  let env ← importModules #[{module := moduleName}] {}
  let rows ← (names.toArray.zip cs).mapM fun (name, c) => compareType env name c
  IO.FS.writeFile out (Json.arr rows).compress
