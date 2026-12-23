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

-- Indices count every syntactic forall, including implicit arguments.
-- Work in the preceding telescope: for (P : Prop) (h : P), only h is a
-- proof argument. The index is authoritative even for anonymous binders.
private structure Hypotheses where
  indices : Array Nat := #[]
  rows : Array Json := #[]
  incomplete : Bool := false

private def hypotheses (type : Expr) : MetaM Hypotheses := do
  let mut result : Hypotheses := {}
  let mut locals : LocalContext := {}
  let mut args := #[]
  let mut rest := type
  while let .forallE n d body bi := rest.consumeMData do
    let i := args.size
    let domain := d.instantiateRev args
    -- The environment is already elaborated. Use Lean's proposition
    -- query under the preceding telescope, without rechecking large
    -- implicit terms and all their definitional equalities from scratch.
    let prop? ← try
        some <$> Meta.withLCtx locals #[] (Meta.isProp domain)
      catch _ => pure none
    match prop? with
    | some true =>
      -- Do not turn a large shared type into a tree just for a preview.
      let text := if d.approxDepth > 12 then none else some (toString d)
      let row := Json.mkObj [
        ("index", toJson i), ("name", toJson n.toString),
        ("preview", toJson (text.map fun s => (s.take 160).toString)),
        ("truncated", toJson (text.all (fun s => s.length > 160)))]
      result := { result with indices := result.indices.push i, rows := result.rows.push row }
    | some false => pure ()
    | _ => result := { result with incomplete := true }
    let id : FVarId := ⟨.num .anonymous i⟩
    locals := locals.mkLocalDecl id n domain bi
    args := args.push (mkFVar id)
    rest := body
  return result

-- Use a persistent tree so neither the cone-wide cache nor an individual
-- proof's theorem table relies on a unique hash table reference at insert.
private abbrev Theorems := Std.TreeMap Name Hypotheses Name.quickCmp

private def classify (env : Environment) (v : TheoremVal) (cache : Theorems) :
    IO (Hypotheses × Theorems) := do
  if let some hs := cache[v.name]? then return (hs, cache)
  let (hs, _, _) ← (hypotheses v.type).toIO
    { fileName := "", fileMap := default, initHeartbeats := ← IO.getNumHeartbeats }
    { env }
  return (hs, cache.insert v.name hs)

private def compareBinding (x y : Name × Nat × Name) : Ordering :=
  (Name.cmp x.1 y.1).then ((compare x.2.1 y.2.1).then (Name.cmp x.2.2 y.2.2))

-- A curried application node supplies exactly one argument. Inspect just
-- that slot, including in nested applications. No unfolding, search or
-- association by co-occurrence: both heads must be theorem references
-- already present in this body's own proof_uses. The traversal memoizes
-- subterms and the set collapses repeated uses of the same triple.
private def bindings (body : Expr) (targets : Theorems) : IO (Array Json) := do
  let links ← IO.mkRef ({} : Std.TreeSet (Name × Nat × Name) compareBinding)
  body.forEach fun e => do
    let .app f a := e | return
    let .const provider _ := a.getAppFn' | return
    if !targets.contains provider then return
    let .const consumer _ := f.getAppFn' | return
    let some hs := targets[consumer]? | return
    let i := f.getAppNumArgs'
    if hs.indices.contains i then
      links.modify (·.insert (consumer, i, provider))
  return (← links.get).toArray.map fun (consumer, i, provider) =>
    Json.mkObj [("consumer", toJson consumer.toString), ("index", toJson i),
      ("provider", toJson provider.toString)]

private def evidence (env : Environment) (v : TheoremVal) (bodyRefs : List Name)
    (cache : Theorems) : IO (List (String × Json) × Theorems) := do
  let (own, updated) ← classify env v cache
  let mut known := updated
  let mut targets : Theorems := {}
  let mut hasSlots := false
  for r in bodyRefs do
    let some (.thmInfo thm) := env.checked.get.find? r | continue
    let (hs, next) ← classify env thm known
    known := next
    targets := targets.insert r hs
    hasSlots := hasSlots || !hs.indices.isEmpty
  let mut fields := [("hypotheses", toJson own.rows)]
  if own.incomplete then fields := ("hypotheses_incomplete", toJson true) :: fields
  if hasSlots then
    let links ← bindings v.value targets
    if !links.isEmpty then fields := ("bindings", toJson links) :: fields
  return (fields, known)

-- A shared expression can be small in the environment and exponential
-- as a printed tree. Count occurrences, including repeats, before asking
-- Lean to print it. This budget only affects the optional display text.
private def signature? (e : Expr) : Option String := Id.run do
  if e.approxDepth > 128 then return none
  let mut todo := [e]
  for _ in [:8192] do
    let x :: rest := todo | return some (toString e)
    todo := match x with
      | .app f a | .lam _ f a _ | .forallE _ f a _ => f :: a :: rest
      | .letE _ t v b _ => t :: v :: b :: rest
      | .mdata _ b | .proj _ _ b => b :: rest
      | _ => rest
  return none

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
  let mut queue := #[]
  for n in roots.map String.toName do
    if !seen.contains n then
      seen := seen.insert n
      queue := queue.push n
  let out ← IO.FS.Handle.mk path .write
  let mut cache : Theorems := {}
  let mut i := 0
  while i < queue.size do
    let name := queue[i]!
    i := i+1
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
      if !seen.contains r then
        seen := seen.insert r
        queue := queue.push r
    let moduleName := (env.getModuleIdxFor? name).map fun idx => env.header.moduleNames[idx.toNat]!
    let sig := signature? c.type
    -- Printing a shared proof DAG as a tree can be exponentially large.
    -- Presence and references come directly from the kernel expression.
    -- Retain the legacy size metric only for shallow single-root bodies.
    let bytes := match body with
      | none => some 0
      | some v => if root.startsWith "@" || v.approxDepth > 12 then none
                  else some (toString v).utf8ByteSize
    let mut extra := []
    if let .thmInfo v := c then
      let (fields, updated) ← evidence env v bodyRefs cache
      extra := fields
      cache := updated
    if sig.isNone then extra := ("signature_omitted", toJson true) :: extra
    let line := Json.mkObj (extra ++ [
      ("name", toJson name.toString), ("module", toJson (moduleName.getD mod.toName).toString),
      ("kind", toJson (kind c)), ("signature", toJson ((sig.getD "").take 220).toString),
      ("stmt_bytes", toJson (sig.map String.utf8ByteSize)), ("body_bytes", toJson bytes),
      ("body_present", toJson body.isSome),
      ("sorry", toJson (allRefs.contains `sorryAx)), ("unsafe", toJson c.isUnsafe),
      ("native_decide", toJson (nativeAxiom c)),
      ("type_uses", toJson (typeRefs.map Name.toString)),
      ("proof_uses", toJson (bodyRefs.map Name.toString)),
      ("extraction", toJson "hale-kernel-cone-v1")])
    out.putStrLn line.compress
