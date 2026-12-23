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

private def raw (c : ConstantInfo) : Nat × Option Nat × Graph :=
  let (ty, graph) := (intern c.type).run {}
  -- ConstantInfo.value? deliberately excludes theorems and opaques.
  let (value, graph) := (c.value?.mapM intern).run graph
  (ty, value, graph)

private def encode (c : ConstantInfo) (owner : Name) (root : Bool)
    (ty : Nat) (value : Option Nat) (graph : Graph) (extra : List (String × Json) := []) : Json :=
  Json.mkObj (extra ++ [
    ("schema", toJson 1), ("lean_version", toJson Lean.versionString),
    ("lean_revision", toJson Lean.githash), ("root", toJson root),
    ("name", toJson c.name.toString), ("components", components c.name),
    ("module", toJson owner.toString), ("module_components", components owner),
    ("kind", toJson (kind c)), ("unsafe", toJson c.isUnsafe), ("partial", toJson c.isPartial),
    ("level_params", toJson (c.levelParams.map Name.toString)),
    ("level_components", toJson (c.levelParams.map components)),
    ("type", toJson ty), ("value", toJson value), ("nodes", toJson graph.nodes)])

private def row (c : ConstantInfo) (owner : Name) (root : Bool) : Json :=
  let (ty, value, graph) := raw c
  encode c owner root ty value graph

-- A shared open term can have different types in different scopes. Context
-- zero is empty. Context i+1 extends contexts[i].parent with one binder.
private structure Annotations where
  graph : Graph
  contexts : Array Json := #[]
  occurrences : Array Json := #[]
  ids : Std.HashMap (Nat × Nat) Nat := {}

private abbrev AnnotateM := StateRefT Annotations MetaM

private def extendScope (parent binder : Nat) : AnnotateM Nat :=
  modifyGet fun s =>
    let entry := Json.mkObj [("parent", toJson parent), ("binder", toJson binder)]
    (s.contexts.size + 1, { s with contexts := s.contexts.push entry })

-- Inference alone assumes a well-typed application. Also check the argument
-- against its domain and the result against capture-avoiding substitution.
private def occurrenceType (e : Expr) : MetaM Expr := do
  let ty ← Meta.inferType e
  if let .app f a := e then
    let .forallE _ domain body _ ← Meta.whnf (← Meta.inferType f)
      | throwError "expected a function at application"
    let argType ← Meta.inferType a
    unless ← Meta.isDefEq argType domain do
      -- The imported term is closed over the current telescope. Meta's
      -- heuristics can decline equal terms. Require the kernel itself to
      -- establish the very same judgment before accepting the application.
      match Kernel.isDefEq (← getEnv) (← getLCtx) argType domain with
      | .ok true => pure ()
      | .ok false => throwError "argument type mismatch"
      | .error _ => throwError "kernel failed to check argument type"
    unless ← Meta.isDefEq ty (body.instantiate1 a) do
      throwError "dependent result type mismatch"
  return ty

-- Only the original syntax is traversed. Inferred types share its node
-- table but do not themselves spawn an infinite tower of type annotations.
private partial def visit (term : Expr) (ctx : Nat) (xs : Array Expr) : AnnotateM Nat := do
  let e := term.consumeMData
  let some id := (← get).graph.ids[ExprStructEq.mk e]?
    | throwError "missing syntax node"
  if let some i := (← get).ids[(id, ctx)]? then return i
  let mut extra := []
  let children ← match e with
    | .app f a => pure [← visit f ctx xs, ← visit a ctx xs]
    | .forallE n t b bi | .lam n t b bi => do
      let domain := t.instantiateRev xs
      let prop ← Meta.isProp domain
      extra := [("proof_binder", toJson prop)]
      let tId ← visit t ctx xs
      let child ← extendScope ctx id
      let bId ← Meta.withLocalDecl n bi domain fun x => visit b child (xs.push x)
      pure [tId, bId]
    | .letE n t v b nd => do
      let tId ← visit t ctx xs
      let vId ← visit v ctx xs
      let child ← extendScope ctx id
      let bId ← Meta.withLetDecl n (t.instantiateRev xs) (v.instantiateRev xs)
        (fun x => visit b child (xs.push x)) (nondep := nd)
      pure [tId, vId, bId]
    | .proj _ _ b => pure [← visit b ctx xs]
    | .fvar _ | .mvar _ => throwError "unresolved local or metavariable"
    | _ => pure []
  let ty := (← occurrenceType (e.instantiateRev xs)).abstract xs
  if ty.hasMVar || ty.hasFVar || ty.looseBVarRange > xs.size then
    throwError "inferred type escapes the current scope"
  modifyGet fun s =>
    let (typeId, graph) := (intern ty).run s.graph
    let i := s.occurrences.size
    let node := Json.mkObj (extra ++ [("expr", toJson id), ("context", toJson ctx),
      ("type", toJson typeId), ("children", toJson children)])
    (i, { s with graph, occurrences := s.occurrences.push node, ids := s.ids.insert (id, ctx) i })

private def annotate (c : ConstantInfo) (rules : List Expr) (graph : Graph) :
    MetaM ((Nat × Option Nat × List Nat) × Annotations) := Meta.withTransparency .all do
  let walk : AnnotateM (Nat × Option Nat × List Nat) := do
    let ty ← visit c.type 0 #[]
    let value ← c.value?.mapM fun e => visit e 0 #[]
    let uses ← rules.mapM fun rhs => visit rhs 0 #[]
    return (ty, value, uses)
  walk.run { graph }

private def reference (n : Name) : Json :=
  Json.mkObj [("name", toJson n.toString), ("components", components n)]

-- The environment retains original mutual blocks separately from the
-- compiled definitions. Rule references describe recursors without
-- treating them as ordinary executable definition values.
private def related (c : ConstantInfo) : List (String × Json) :=
  ("mutual", toJson (c.all.map reference)) :: match c with
  | .inductInfo v => [("constructors", toJson (v.ctors.map reference))]
  | .ctorInfo v => [("inductive", reference v.induct)]
  | .recInfo v =>
    let rules := v.rules.map fun r =>
      let refs := r.rhs.getUsedConstants.toList.mergeSort Name.lt
      Json.mkObj [("constructor", reference r.ctor), ("fields", toJson r.nfields),
        ("references", toJson (refs.map reference))]
    -- The major premise follows the parameters, motives, minors and indices.
    [("inductives", toJson (v.all.map reference)), ("recursor_rules", toJson rules),
     ("num_params", toJson v.numParams), ("num_indices", toJson v.numIndices),
     ("num_motives", toJson v.numMotives), ("num_minors", toJson v.numMinors),
     ("k", toJson v.k)]
  | _ => []

private def kernelRow (env : Environment) (c : ConstantInfo) (owner : Name) : IO Json := do
  let (ty, value, graph) := raw c
  -- Each reduction RHS is a closed expression in the same declaration DAG.
  -- Keep the kernel's rule order, including when two roots share a node.
  let rules : List Expr := match c with
    | .recInfo v => v.rules.map (·.rhs)
    | _ => []
  let (roots, graph) := (rules.mapM intern).run graph
  let common := ("syntax_nodes", toJson graph.nodes.size) ::
    ("rule_roots", toJson roots) :: related c
  try
    let (((t, v, uses), a), _, _) ← (annotate c rules graph).toIO
      { fileName := "", fileMap := default, initHeartbeats := ← IO.getNumHeartbeats }
      { env }
    return encode c owner true ty value a.graph (common ++ [
      ("contexts", toJson a.contexts), ("occurrences", toJson a.occurrences),
      ("rule_occurrences", toJson uses),
      ("type_occurrence", toJson t), ("value_occurrence", toJson v)])
  catch err =>
    -- An annotation failure cannot leave partial evidence in the row.
    return encode c owner true ty value graph (common ++ [
      ("kernel_error", toJson ((toString err).take 256).toString),
      ("contexts", Json.arr #[]), ("occurrences", Json.arr #[]),
      ("rule_occurrences", Json.arr #[]),
      ("type_occurrence", Json.null), ("value_occurrence", Json.null)])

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
  let kernelMode := args.head? == some "--kernel"
  let args := if kernelMode then args.drop 1 else args
  let mod :: path :: names := args
    | throw (IO.userError "usage: Expressions.lean [--kernel] Module out.jsonl Root [Root ...]")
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
    if kernelMode then
      out.putStrLn (← kernelRow env c owner).compress
      continue
    out.putStrLn (row c owner (selected.contains n)).compress
    let refs := c.type.getUsedConstants.toList ++ c.value?.toList.flatMap (·.getUsedConstants.toList)
    for r in refs.mergeSort Name.lt do
      if seen.contains r then continue
      seen := seen.insert r
      if queue.size >= limit then continue
      let some (.defnInfo d) := env.checked.get.find? r | continue
      if d.safety == .safe && d.levelParams.isEmpty && firstOrder d.type then
        queue := queue.push r
