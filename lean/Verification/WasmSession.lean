namespace HaleWasm.Trace
open HaleTrace

-- In Wasm, br_if tests a byte for nonzero. A canonical Bool agrees
-- with a comparison to one. Normalize only for the shared check. The
-- execution theorem below is about the original zero test.
private def byteGuard (c : Test) : Bool :=
  c.bytes == 1 && c.rel == .eq && c.b == .lit 0

private def normalize : Tree → Tree
  | .step ev t => .step ev (normalize t)
  | .branch c y n =>
    if byteGuard c then .branch {c with b := .lit 1} (normalize n) (normalize y)
    else .branch c (normalize y) (normalize n)
  | leaf => leaf

-- Constrain only tested bytes on the path taken. Retired words and
-- dispatch results may take arbitrary values.
def Canonical (sp : Nat) (e : Env) : Tree → Nat → (Nat → Nat) → Prop
  | .step ev t, i, w => Canonical sp e t (i+1) (fun s => if s = i then ev.width else w s)
  | .branch c y n, i, w =>
    (byteGuard c → (c.a.eval sp w e &&& mask 1) = 0 ∨ (c.a.eval sp w e &&& mask 1) = 1) ∧
    (if c.holds sp w e then Canonical sp e y i w else Canonical sp e n i w)
  | _, _, _ => True

private theorem invert (c : Test) (sp : Nat) (e : Env) (w : Nat → Nat)
    (h : byteGuard c)
    (ok : (c.a.eval sp w e &&& mask 1) = 0 ∨ (c.a.eval sp w e &&& mask 1) = 1) :
    Test.holds sp w e {c with b := .lit 1} = !(c.holds sp w e) := by
  simp [byteGuard] at h
  rcases h with ⟨⟨width,rel⟩,b⟩
  rcases ok with zero | one <;>
    simp only [Test.holds, Term.eval, Rel.test, *] <;> decide

theorem normalize_runs (sp : Nat) (e : Env) (t : Tree) (i : Nat) (w : Nat → Nat)
    (ok : Canonical sp e t i w) : (normalize t).run sp e i w = t.run sp e i w := by
  induction t generalizing i w with
  | step ev t ih =>
    simp only [Canonical] at ok
    simp only [normalize,Tree.run,ih _ _ ok]
  | branch c y n iy ino =>
    simp only [Canonical] at ok
    rw [normalize]
    split
    next h =>
      simp only [Tree.run,invert c sp e w h (ok.1 h)]
      cases hc : c.holds sp w e <;> simp [hc] at ok ⊢
      · exact ino _ _ ok.2
      · exact iy _ _ ok.2
    next =>
      simp only [Tree.run]
      cases hc : c.holds sp w e <;> simp [hc] at ok ⊢
      · exact ino _ _ ok.2
      · exact iy _ _ ok.2
  | _ => rfl

-- Read all the candidate dispatch subjects directly from the wrapper.
-- The shared monitor checks the argument at every publication.
private def subjects (dispatch : Int) : Tree → Option (List Int)
  | .step (.call f args _) t => do
    let xs ← subjects dispatch t
    if f != dispatch then return xs
    let Term.image p ← args[1]? | none
    return p :: xs
  | .step _ t => subjects dispatch t
  | .branch _ y n => do return (← subjects dispatch y) ++ (← subjects dispatch n)
  | _ => some []

structure Wrapper where
  rt : HaleTrace.Runtime
  tree : Tree

private def readDispatch (fallible : Bool) (b : Bytes) (name subject args : List Nat)
    (extra : List (List Nat × List Nat × Bool)) : Option Wrapper := do
  let m ← openModule b
  -- There are no global imports. Global 0 must be a mutable i32.
  let g ← findSection b 6 8 64
  let (count,p) ← read b g.lo
  guard (count > 0 && byte b p == 127 && byte b (p+1) == 1)
  let f ← privateIndex b name
  let body ← entryBody m f ([96,args.length] ++ args ++ [0])
  let dispatch := symbol (if fallible then "lotus_bus_dispatch_keyed_fallible_flat"
    else "lotus_bus_dispatch_keyed_flat")
  let panic := symbol "lotus_root_panic"
  let pub ← privateIndex b dispatch
  let fail := privateIndex b panic
  guard ((!fallible || fail.isSome) && fail != some pub)
  let targets ← calls m (arenaCalls ++ [
    (dispatch, [127,127,127,126,127,126,126], fallible),
    (panic, [127,126,127], false)] ++ extra)
  let others := (targets.map Prod.fst).filter (fun i => i != pub && some i != fail)
  let initial ← start b body args
  let tree := follow b body.hi targets 512 initial
  let literal := subject ++ [0]
  let addrs := (← subjects pub tree).eraseDups
  let size ← memorySize b
  for p in addrs do
    guard (0 ≤ p && p.toNat + literal.length ≤ size)
    literalData b p.toNat literal
  return ⟨⟨pub,(fail.map Int.ofNat).getD (-1),others.map Int.ofNat,addrs⟩,tree⟩

private def readWrapper := readDispatch true

def session (b : Bytes) (name reclaim subject : List Nat) : Wrapper :=
  (readWrapper b name subject [127,127] [
    (reclaim, [127], false),
    (symbol "lotus_bus_stop_failed_self", [127], true)]).getD ⟨⟨0,0,[],[]⟩,.stuck 0⟩

def Wrapper.handler (s : Wrapper) (retired off key : Nat) :=
  certify s.rt 0 retired off key (normalize s.tree)

theorem Wrapper.runs {s : Wrapper} {retired off key : Nat} {k : HaleSession.Handler}
    (h : s.handler retired off key = some k) (e : Env)
    (ok : Canonical 128 e s.tree 0 (fun _ => 8)) :
    accepts (spec s.rt 0 ⟨(retired : Int), (off : Int), key, key⟩ e)
      (s.tree.run 128 e 0 fun _ => 8).1 (s.tree.run 128 e 0 fun _ => 8).2 {} = true := by
  rw [← normalize_runs _ _ _ _ _ ok]
  exact certify_runs h 128 e

end HaleWasm.Trace
