/- Read selected declarations from a trusted, compiled Lake project.
   This is a separate format from Dump.lean: theorem *statements* and
   definition values, never proof terms or a dependency-audit verdict. -/
import Lean
open Lean

private def kind : ConstantInfo → String
  | .thmInfo _ => "theorem"
  | .defnInfo _ => "def"
  | .axiomInfo _ => "axiom"
  | .opaqueInfo _ => "opaque"
  | .inductInfo _ => "inductive"
  | .ctorInfo _ => "constructor"
  | .recInfo _ => "recursor"
  | .quotInfo _ => "quotient"

-- Preserve the distinction between a numeric component, its spelling as
-- a string, and a single escaped identifier containing a dot.
private def components (n : Name) : Json :=
  toJson (n.components.map fun
    | .str _ s => toJson s
    | .num _ i => toJson i
    | .anonymous => unreachable!)

private def named (op : String) (n : Name) (fields : List (String × Json) := []) : Json :=
  Json.mkObj ([("op", toJson op), ("name", toJson n.toString), ("components", components n)] ++ fields)

private def levelJson : Level → Json
  | .zero => Json.mkObj [("op", toJson "zero")]
  | .succ u => Json.mkObj [("op", toJson "succ"), ("arg", levelJson u)]
  | .max u v => Json.mkObj [("op", toJson "max"), ("lhs", levelJson u), ("rhs", levelJson v)]
  | .imax u v => Json.mkObj [("op", toJson "imax"), ("lhs", levelJson u), ("rhs", levelJson v)]
  | .param n => named "param" n
  | .mvar i => named "mvar" i.name

private def binderInfo : BinderInfo → String
  | .default => "default"
  | .implicit => "implicit"
  | .strictImplicit => "strictImplicit"
  | .instImplicit => "instImplicit"

private structure Graph where
  -- Expr's default equality would conflate binders with different names.
  ids : ExprStructMap Nat := {}
  nodes : Array Json := #[]

-- Postorder indices are local to a declaration. A shared open subterm
-- retains its de Bruijn indices, so interpret it under each use's binders.
private partial def intern (e : Expr) : StateM Graph Nat := do
  if let some i := (← get).ids[ExprStructEq.mk e]? then return i
  let node ← match e with
    | .const n us => pure (named "const" n [("levels", toJson (us.map levelJson))])
    | .sort u => pure (Json.mkObj [("op", toJson "sort"), ("level", levelJson u)])
    | .bvar i => pure (Json.mkObj [("op", toJson "bvar"), ("index", toJson i)])
    | .fvar i => pure (named "fvar" i.name)
    | .mvar i => pure (named "mvar" i.name)
    | .lit lit =>
      if let .natVal n := lit then
        pure (Json.mkObj [("op", toJson "nat"), ("value", toJson (toString n))])
      else if let .strVal s := lit then
        pure (Json.mkObj [("op", toJson "str"), ("value", toJson s)])
      else
        -- Byte array literals appeared after the pinned toolchain. Retain
        -- the constructor and escaped bytes, never interpret them as words.
        pure (Json.mkObj [("op", toJson "literal"), ("repr", toJson (reprStr lit))])
    | .app f a => pure (Json.mkObj [("op", toJson "app"),
        ("fn", toJson (← intern f)), ("arg", toJson (← intern a))])
    | .forallE n t b bi | .lam n t b bi =>
      pure (named (if e.isLambda then "lam" else "forall") n [
        ("info", toJson (binderInfo bi)), ("type", toJson (← intern t)), ("body", toJson (← intern b))])
    | .letE n t v b nd =>
      pure (named "let" n [("type", toJson (← intern t)), ("value", toJson (← intern v)),
        ("body", toJson (← intern b)), ("nondep", toJson nd)])
    | .proj n i b => pure (named "proj" n [("index", toJson i), ("body", toJson (← intern b))])
    | .mdata _ b => return ← intern b -- erase non-kernel annotations
  let g : Graph ← get
  let i := g.nodes.size
  set ({ ids := g.ids.insert ⟨e⟩ i, nodes := g.nodes.push node } : Graph)
  return i

private def row (c : ConstantInfo) (owner : Name) (root : Bool) : Json := Id.run do
  let (ty, graph) := (intern c.type).run {}
  -- ConstantInfo.value? deliberately excludes theorems and opaques.
  let (value, graph) := (c.value?.mapM intern).run graph
  return Json.mkObj [
    ("schema", toJson 1), ("lean_version", toJson Lean.versionString),
    ("lean_revision", toJson Lean.githash), ("root", toJson root),
    ("name", toJson c.name.toString), ("components", components c.name),
    ("module", toJson owner.toString), ("module_components", components owner),
    ("kind", toJson (kind c)), ("unsafe", toJson c.isUnsafe), ("partial", toJson c.isPartial),
    ("level_params", toJson (c.levelParams.map Name.toString)),
    ("level_components", toJson (c.levelParams.map components)),
    ("type", toJson ty), ("value", toJson value), ("nodes", toJson graph.nodes)]

private def owner? (env : Environment) (n : Name) : Option Name :=
  (env.getModuleIdxFor? n).map fun i => env.header.moduleNames[i.toNat]!

-- The closure filter selects helper definitions only. Every explicit
-- root keeps its complete statement/value, even for unsupported types.
private def scalar (e : Expr) : Bool :=
  [`Int64, `UInt64].any e.isConstOf || e.isAppOfArity `BitVec 1

private def firstOrder : Expr → Bool
  | .forallE _ t b _ => scalar t && firstOrder b
  | e => scalar e

private def canonical (s : String) : IO Name := do
  let n := s.toName
  if n.isAnonymous || n.toString != s then
    throw (IO.userError s!"expected a canonical Lean name, got '{s}'")
  return n

-- Lake prepends workspace libraries to the inherited LEAN_PATH. Put the
-- fresh object first *inside* that environment, then run this same Lean.
private def replay (build file : String) : IO Unit := do
  let paths := System.SearchPath.parse ((← IO.getEnv "LEAN_PATH").getD "")
  let fresh := System.FilePath.mk build
  let path := System.SearchPath.toString (fresh :: paths)
  unless (System.SearchPath.parse path).head? == some fresh do
    throw (IO.userError "cannot put replay directory first on Lean search path")
  let child ← IO.Process.spawn {
    cmd := (← IO.appPath).toString
    args := #["--json", file]
    env := #[("LEAN_PATH", some path)]
  }
  unless (← child.wait) == 0 do IO.Process.exit 1

def main (args : List String) : IO Unit := do
  if let ["--replay", build, file] := args then
    return ← replay build file
  let mod :: path :: names := args
    | throw (IO.userError "usage: Expressions.lean Module out.jsonl Root [Root ...]")
  if names.isEmpty then throw (IO.userError "expected at least one Lean declaration")
  let moduleName ← canonical mod
  let roots ← names.mapM canonical
  initSearchPath (← findSysroot)
  let env ← importModules #[{ module := moduleName }] {}
  let mut selected : NameSet := {}
  for n in roots do
    if selected.contains n then throw (IO.userError s!"duplicate Lean declaration {n}")
    let some _ := owner? env n
      | throw (IO.userError s!"unknown Lean declaration {n} in {moduleName}")
    selected := selected.insert n
  let mut queue := (roots.mergeSort Name.lt).toArray
  let limit := queue.size + 512
  let mut seen := selected
  let out ← IO.FS.Handle.mk path .write
  let mut i := 0
  while i < queue.size do
    let n := queue[i]!
    i := i + 1
    let some c := env.checked.get.find? n
      | throw (IO.userError s!"unknown Lean declaration {n} in {moduleName}")
    let some owner := owner? env n
      | throw (IO.userError s!"missing module for {n}")
    out.putStrLn (row c owner (selected.contains n)).compress
    let refs := c.type.getUsedConstants.toList ++ c.value?.toList.flatMap (·.getUsedConstants.toList)
    for r in refs.mergeSort Name.lt do
      if seen.contains r then continue
      seen := seen.insert r
      if queue.size >= limit then continue
      let some (.defnInfo d) := env.checked.get.find? r | continue
      if d.safety == .safe && d.levelParams.isEmpty && firstOrder d.type then
        queue := queue.push r
