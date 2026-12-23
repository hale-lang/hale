import Lean
open Lean

namespace HaleStructural

private def readName (rendered : String) (parts : Json) : Except String Name := do
  let mut n := Name.anonymous
  for part in ← parts.getArr? do
    match part with
    | .str s => n := .str n s
    | _ => n := .num n (← part.getNat?)
  unless n.toString == rendered do throw s!"inconsistent name components for {rendered}"
  return n

private def named (r : Json) : Except String Name := do
  readName (← r.getObjValAs? String "name") (← r.getObjVal? "components")

private partial def level (params : List Name) (r : Json) : Except String Level := do
  let child := fun k => do level params (← r.getObjVal? k)
  match ← r.getObjValAs? String "op" with
  | "zero" => return .zero
  | "succ" => return .succ (← child "arg")
  | "max" => return .max (← child "lhs") (← child "rhs")
  | "imax" => return .imax (← child "lhs") (← child "rhs")
  | "param" =>
    let n ← named r
    unless params.contains n do throw s!"undeclared universe parameter {n}"
    return .param n
  | op => throw s!"unsupported universe {op}"

private def binder (r : Json) : Except String BinderInfo := do
  match ← r.getObjValAs? String "info" with
  | "default" => return .default
  | "implicit" => return .implicit
  | "strictImplicit" => return .strictImplicit
  | "instImplicit" => return .instImplicit
  | info => throw s!"invalid binder info {info}"

private def node (params : List Name) (size : Nat) (prev : Array Expr) (r : Json) :
    Except String Expr := do
  let child := fun k => do
    let i ← r.getObjValAs? Nat k
    let some e := prev[i]? | throw s!"invalid {k} reference {i} at node {prev.size}"
    pure e
  match ← r.getObjValAs? String "op" with
  | "const" =>
    let us ← r.getObjValAs? (List Json) "levels"
    return .const (← named r) (← us.mapM (level params))
  | "sort" => return .sort (← level params (← r.getObjVal? "level"))
  | "bvar" =>
    let i ← r.getObjValAs? Nat "index"
    unless i < size do throw "out-of-range de Bruijn index"
    return .bvar i
  | "nat" =>
    let s ← r.getObjValAs? String "value"
    let some n := s.toNat? | throw "invalid natural literal"
    unless toString n == s do throw "noncanonical natural literal"
    return .lit (.natVal n)
  | "str" => return .lit (.strVal (← r.getObjValAs? String "value"))
  | "app" => return .app (← child "fn") (← child "arg")
  | "lam" => return .lam (← named r) (← child "type") (← child "body") (← binder r)
  | "forall" => return .forallE (← named r) (← child "type") (← child "body") (← binder r)
  | "let" =>
    let nd ← r.getObjValAs? Bool "nondep"
    return .letE (← named r) (← child "type") (← child "value") (← child "body") nd
  | "proj" => return .proj (← named r) (← r.getObjValAs? Nat "index") (← child "body")
  | op => throw s!"unsupported expression {op}"

/-- Recover the closed type from the postorder syntax DAG, without elaborating text. -/
def decode (r : Json) : Except String (Name × Name × List Name × Expr) := do
  let n ← named r
  let owner ← readName (← r.getObjValAs? String "module") (← r.getObjVal? "module_components")
  if n.isAnonymous || owner.isAnonymous then throw "anonymous declaration or module"
  let names ← r.getObjValAs? (List String) "level_params"
  let parts ← r.getObjValAs? (List Json) "level_components"
  unless names.length == parts.length do throw "inconsistent level parameter count"
  let params ← (names.zip parts).mapM fun (s, cs) => readName s cs
  unless params.eraseDups == params do throw "duplicate level parameter"
  let nodes ← (← r.getObjVal? "nodes").getArr?
  let mut prev := Array.mkEmpty nodes.size
  for r in nodes do
    let e ← node params nodes.size prev r
    prev := prev.push e
  let i ← r.getObjValAs? Nat "type"
  let some ty := prev[i]? | throw "invalid type root"
  if ty.hasLooseBVars || ty.hasFVar || ty.hasMVar then throw "open declaration type"
  return (n, owner, params, ty)

-- Use structural keys: alpha equality would merge distinct binder names and annotations.
private partial def stripAux (e : Expr) : StateM (ExprStructMap Expr) Expr := do
  if let some t := (← get)[ExprStructEq.mk e]? then return t
  let t : Expr ← match e with
    | .mdata _ b => stripAux b
    | .app f a => pure (.app (← stripAux f) (← stripAux a))
    | .lam n a b i => pure (.lam n (← stripAux a) (← stripAux b) i)
    | .forallE n a b i => pure (.forallE n (← stripAux a) (← stripAux b) i)
    | .letE n a v b d => pure (.letE n (← stripAux a) (← stripAux v) (← stripAux b) d)
    | .proj n i b => pure (.proj n i (← stripAux b))
    | _ => pure e
  modify fun cache => cache.insert ⟨e⟩ t
  return t

/-- Erase only the non-kernel metadata omitted by the extractor. -/
def strip (e : Expr) : Expr := ((stripAux e).run {}).1

end HaleStructural

/-! Replay the compiler's constrained proof instructions over the decoded
statement graph. The project supplies the declaration signature and Lean's
conversion environment. No tactic, project proof body or proof dependency
graph is an input. A rejected attempt says nothing about provability. -/
namespace HaleStructural

private def jsonIO (r : Except String α) : IO α :=
  match r with
  | .ok v => pure v
  | .error e => throw (IO.userError e)


private def eqParts (e : Expr) : Except String (Level × Expr × Expr × Expr) := do
  let .app (.app (.app (.const ``Eq [u]) α) a) b := e | throw "expected a homogeneous equality"
  return (u, α, a, b)

private def same (a b : Expr) : Bool := ExprStructEq.mk a == ExprStructEq.mk b

private def under (e : Expr) : Expr := e.liftLooseBVars 0 1

/-- Follow the supplied path of local equalities. Slots count all binders, including
lets, from the outside. The returned proof is open in the full context. -/
def equalityTerm (target : Expr) (ctx : Array (Option Expr)) (path : Array (Nat × Bool))
    (congr : Bool) : Except String Expr := do
  let (v, β, lhs, rhs) ← eqParts target
  let (start, finish, image) ← if congr then do
      let .app f x := lhs | throw "expected a left application"
      let .app g y := rhs | throw "expected a right application"
      unless same f g do throw "congruence function mismatch"
      pure (x, y, mkApp (under f) (mkBVar 0))
    else pure (lhs, rhs, mkBVar 0)
  -- Under z, the motive is lhs = f z (or just lhs = z).
  let body := mkApp3 (mkConst ``Eq [v]) (under β) (under lhs) image
  let mut carrier := if congr then none else some (v, β)
  let mut current := start
  let mut proof := mkApp2 (mkConst ``Eq.refl [v]) β lhs
  for (slot, reverse) in path do
    let some (some domain) := ctx[slot]? | throw s!"invalid equality slot {slot}"
    let depth := ctx.size - slot
    let (u, α, a, b) ← eqParts (domain.liftLooseBVars 0 depth)
    if let some (w, γ) := carrier then
      unless u == w && same α γ do throw "equality carrier mismatch"
    else
      carrier := some (u, α)
    let (x, y) := if reverse then (b, a) else (a, b)
    unless same current x do throw s!"discontinuous equality path at slot {slot}"
    let recursor := mkConst ``Eq.ndrec [.zero, u]
    let h := mkBVar (depth - 1)
    let edge := if reverse then
        -- From h : a = b, transport reflexivity along z ↦ z = a.
        let back := mkApp3 (mkConst ``Eq [u]) (under α) (mkBVar 0) (under a)
        let refl := mkApp2 (mkConst ``Eq.refl [u]) α a
        mkApp6 recursor α a (mkLambda `z .default α back) refl b h
      else h
    proof := mkApp6 recursor α x (mkLambda `z .default α body) proof y edge
    current := y
  unless same current finish do throw "wrong equality path endpoint"
  return proof

private def hypothesis (ctx : Array (Option Expr)) (step : Json) : Except String Expr := do
  let i ← step.getObjValAs? Nat "slot"
  let some (some _) := ctx[i]? | throw "missing hypothesis"
  return .bvar (ctx.size - i - 1)

private def parts (e : Expr) (op : Name) : Except String (Expr × Expr) := do
  let .app (.app (.const n []) a) b := e | throw "expected binary connective"
  unless op == n do throw "wrong connective"
  return (a,b)

-- Interpret only structural instructions. A slot always denotes a bound
-- variable. The instruction language cannot reference a global proof by name.
private partial def emit (target : Expr) (ctx : Array (Option Expr)) (step : Json) : Except String Expr := do
  match ← step.getObjValAs? String "op" with
  | "refl" =>
    let (u,α,lhs,_) ← eqParts target
    return mkApp2 (mkConst ``Eq.refl [u]) α lhs
  | "hyp" => hypothesis ctx step
  | "project" =>
    let right ← step.getObjValAs? Bool "right"
    return .proj ``And (if right then 1 else 0) (← hypothesis ctx step)
  | "absurd" =>
    let motive := mkLambda `h .default (mkConst ``False) (under target)
    return mkApp2 (mkConst ``False.rec [.zero]) motive (← hypothesis ctx step)
  | "truth" => return mkConst ``True.intro
  | "and" =>
    let (a,b) ← parts target ``And
    return mkApp4 (mkConst ``And.intro) a b
      (← emit a ctx (← step.getObjVal? "a")) (← emit b ctx (← step.getObjVal? "b"))
  | "iff" =>
    let (a,b) ← parts target ``Iff
    let fwd ← emit (under b) (ctx.push (some a)) (← step.getObjVal? "a")
    let rev ← emit (under a) (ctx.push (some b)) (← step.getObjVal? "b")
    return mkApp4 (mkConst ``Iff.intro) a b (mkLambda `h .default a fwd) (mkLambda `h .default b rev)
  | "or" =>
    let (a,b) ← parts target ``Or
    let right ← step.getObjValAs? Bool "right"
    let p ← emit (if right then b else a) ctx (← step.getObjVal? "proof")
    return mkApp3 (mkConst (if right then ``Or.inr else ``Or.inl)) a b p
  | "intro" =>
    let .forallE n t b bi := target | throw "expected dependent function"
    return .lam n t (← emit b (ctx.push (some t)) (← step.getObjVal? "proof")) bi
  | "chain" | "congr" =>
    let path ← step.getObjValAs? (Array (Nat × Bool)) "path"
    equalityTerm target ctx path ((← step.getObjValAs? String "op") == "congr")
  | _ => throw "unknown proof instruction"

private def primitive (n : Name) : Bool :=
  [``Eq, ``Eq.refl, ``Eq.ndrec, ``True.intro, ``And.intro, ``Iff.intro,
    ``Or.inl, ``Or.inr, ``False, ``False.rec].contains n

-- A lambda and its corresponding dependent product extend the context
-- by exactly the same de Bruijn slot. Preserve local definitions as lets.
private partial def build (target : Expr) (roles : List String) (step : Json) (ctx : Array (Option Expr) := #[]) :
    Except String Expr := do
  match target, roles with
  | .forallE n t b bi, role :: more =>
    unless role == "hyp" || role == "arg" do throw "missing introduction"
    return .lam n t (← build b more step (ctx.push (if role == "hyp" then some t else none))) bi
  | .letE n t v b nd, "let" :: more =>
    return .letE n t v (← build b more step (ctx.push none)) nd
  | _, [] => emit target ctx step
  | _, _ => throw "unmatched introduction"

private def result (status : String) (proof : Option Json := none)
    (refs : Array String := #[]) : Json :=
  Json.mkObj [("status", toJson status), ("proof", proof.getD Json.null),
    ("statement_theorems_in_term", toJson refs)]

-- Validate the entire instruction list before constructing a term. Keep
-- the expansion bound independent of kernel conversion heartbeats.
private def remaining (step : Json) (depth fuel : Nat) : Except String Nat := do
  let d + 1 := depth | throw "instruction depth"
  let f + 1 := fuel | throw "instruction budget"
  match ← step.getObjValAs? String "op" with
  | "and" | "iff" =>
    let after ← remaining (← step.getObjVal? "a") d f
    remaining (← step.getObjVal? "b") d after
  | "or" | "intro" => remaining (← step.getObjVal? "proof") d f
  | "chain" | "congr" =>
    let n := (← (← step.getObjVal? "path").getArr?).size
    unless 0 < n && n ≤ f do throw "equality path length"
    return f - n
  | "refl" | "hyp" | "absurd" | "project" | "truth" => return f
  | _ => throw "unknown proof instruction"

private def check (env : Environment) (name : Name) (ty : Expr) (levels : List Name)
    (plan : Json) : Except String Json := do
  let roles ← plan.getObjValAs? (List String) "telescope"
  let attempts ← plan.getObjValAs? (Array Json) "attempts"
  if attempts.size > 2 then throw "too many attempts"
  for step in attempts do
    let _ ← remaining step 32 8192
  let exhausted := (plan.getObjValAs? Bool "local_exhausted").toOption.getD false
  let mut status := if exhausted then "exhausted local search" else "no structural rule"
  let mut limited : Option String := none
  for step in attempts do
    let term ← build ty roles step
    if term.hasLooseBVars || term.hasFVar || term.hasMVar || term.hasLevelMVar ||
        (collectLevelParams {} term).params.any (fun u => !levels.contains u) then
      throw "ill-scoped candidate"
    let allowed := ty.getUsedConstants
    let refs := term.getUsedConstants
    if refs.contains name || refs.contains ``sorryAx || env.hasUnsafe term ||
        refs.any (fun n => !primitive n && !allowed.contains n) then
      throw "unpermitted proof dependency"
    let proof : Declaration := .thmDecl {
      name := `HaleStructural.candidate, levelParams := levels, type := ty, value := term }
    -- One independent, bounded kernel judgment with the original type as
    -- the expected type. Discard the extended environment immediately.
    -- Lean 4.36 and 4.37 can charge previous checks on the same thread.
    -- Run each attempt on a fresh thread on those older runtimes.
    let runCheck := fun (_ : Unit) => env.checked.get.addDeclCore 200000 2048 proof none
    let outcome := if Lean.version.major == 4 && Lean.version.minor < 38 then
        (Task.spawn (prio := .dedicated) runCheck).get
      else runCheck ()
    match outcome with
    | .ok _ =>
      let thms := refs.filter fun n => (env.checked.get.find? n).any ConstantInfo.isTheorem
      return result "holds" (some step) ((thms.qsort Name.lt).map Name.toString)
    | .error (.declTypeMismatch ..) => status := "not definitionally equal"
    | .error .deterministicTimeout => limited := some "exhausted heartbeats"
    | .error .deepRecursion => limited := some "exhausted recursion"
    | .error (.appTypeMismatch ..) => status := "ill-typed application"
    | .error (.exprTypeMismatch ..) => status := "ill-typed subterm"
    | .error _ => throw s!"kernel rejected proof request for {name}"
  return result (limited.getD (if exhausted then "exhausted local search" else status))

private def inspect (env : Environment) (r : Json) : IO (Name × Json) := do
  let (name, owner, levels, ty) ← jsonIO (decode r)
  let some info := env.checked.get.find? name | throw (IO.userError s!"unknown theorem {name}")
  let some idx := env.getModuleIdxFor? name | throw (IO.userError "unknown owner")
  let version ← jsonIO (r.getObjValAs? String "lean_version")
  let revision ← jsonIO (r.getObjValAs? String "lean_revision")
  -- Compare the reconstructed expression including binders and parameters.
  -- Erase non-kernel annotations only. The type in the plan is never trusted.
  unless info.isTheorem && !info.isUnsafe && !info.isPartial &&
      env.header.moduleNames[idx.toNat]! == owner && info.levelParams == levels &&
      version == Lean.versionString && revision == Lean.githash &&
      Expr.equal (strip info.type) ty do
    throw (IO.userError s!"statement correspondence failed for {name}")
  let digest ← jsonIO (r.getObjValAs? String "expression_sha256")
  -- The input is data. Only a successful kernel check can issue a
  -- positive verdict. Never promote a user-supplied string to a status.
  let verdict ← match r.getObjVal? "plan", r.getObjVal? "refusal" with
    | .ok plan, .error _ => jsonIO ((check env name ty levels plan).mapError fun e => s!"{name}: {e}")
    | .error _, .ok (.str "annotation") => pure (result "annotation")
    | .error _, .ok (.str "unsafe or partial") => pure (result "unsafe or partial")
    | _, _ => throw (IO.userError s!"invalid plan or refusal for {name}")
  return (name, Json.mkObj [("name", toJson name.toString), ("expression_sha256", toJson digest),
    ("correspondence", toJson true), ("recovery", verdict)])

def run (mod input output : String) : IO Unit := do
  let m := mod.toName
  if m.isAnonymous || m.toString != mod then throw (IO.userError "expected canonical module name")
  initSearchPath (← findSysroot)
  let env ← importModules #[{module := m}] {}
  if env.contains `HaleStructural.candidate then
    throw (IO.userError "reserved proof name already in use")
  let src ← IO.FS.Handle.mk input .read
  let dest ← IO.FS.Handle.mk output .write
  let mut seen : NameSet := {}
  let mut count := 0
  repeat
    let line ← src.getLine
    if line.isEmpty then break
    let (name, answer) ← inspect env (← jsonIO (Json.parse line))
    if seen.contains name then throw (IO.userError s!"duplicate theorem {name}")
    seen := seen.insert name
    dest.putStrLn answer.compress
    count := count + 1
  if count == 0 then throw (IO.userError "empty proof request")
  dest.flush

end HaleStructural

def main (args : List String) : IO Unit := do
  let [mod, input, output] := args
    | throw (IO.userError "usage: StructuralReplay MODULE PLANS RESULTS")
  HaleStructural.run mod input output
