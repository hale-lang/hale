/- Follow the caller up to its first paired parser request. No return
   value is assumed for preparation, expansion or parsing. The trace
   proof holds for all register values and all call replies. -/
namespace HaleWasm.Heap.Spine.ParserCall
open HaleTrace hiding W
open HaleWord (W)

structure Site where
  caller : List Nat
  prepare : List (List Nat × List Nat)
  parser : List Nat

structure Route where
  create : Int
  setArena : Int
  prepare : List (Int × List Nat)
  expand : Int
  parser : Int

def resolve (b : Bytes) (entry : Entry) (s : Site) : Option (Route × Tree) := do
  let m ← openModule b
  let roles ← Trace.roles b
  let create ← roles.findSome? fun (i,r) => match r with
    | .create => some i
    | _ => none
  let setArena ← roles.findSome? fun (i,r) => match r with
    | .set => some i
    | _ => none
  let target := fun (name args : List Nat) => do
    let f ← privateIndex b name
    guard (roles.lookup (f : Int)).isNone
    let _ ← entryBody m f ([96,args.length] ++ args ++ [1,127])
    pure (f : Int)
  let f ← target s.caller [127,127,126]
  let g ← target entry.name [127,127]
  let h ← target s.parser [127,127,127]
  let stages ← s.prepare.mapM fun (name,ws) => do
    guard (ws.length ≤ 30 && ws.all (· < 2^64))
    let k ← target name ([127,127] ++ List.replicate ws.length 126)
    pure (k,ws)
  guard ([f,g,h].append (stages.map Prod.fst)).Nodup
  return (⟨create,setArena,stages,g,h⟩, ← Trace.structuralBody b f.toNat [0] (some create.toNat))

-- The event suffix and the parser's reply are unconstrained. In
-- particular the room register is available to the rest of the caller.
inductive Reached (r : Route) (a : W) : W → List (Int × List Nat) → List Did → Prop where
  | scope {x stages tail} (scratch ignored) :
      Reached r a x stages tail →
      Reached r a x stages (.call r.create [a] [] scratch :: .call r.setArena [a] [] ignored :: tail)
  | prepare {x stages tail} (f ws y) :
      Reached r a y stages tail →
      Reached r a x ((f,ws) :: stages)
        (.call f (a :: x :: ws.map (BitVec.ofNat 64)) [] y :: tail)
  | pair {x} (l h reply tail) :
      Reached r a x []
        (.call r.expand [a,x] [] l :: .call r.expand [a,x] [] h ::
         .call r.parser [a,l,h] [] reply :: tail)

private def eat (t : Tree) (f : Int) (args : List Term) : Option Tree :=
  match t with
  | .step ev rest => if ev = .call f args [] then some rest else none
  | _ => none

private def events (e : Env) (t : Tree) (i : Nat) :=
  (t.run 128 e i (fun _ => 8)).1

private theorem ate {t u f args} (h : eat t f args = some u) (e : Env) (i : Nat) :
    events e t i = .call f (args.map (Term.eval 128 (fun _ => 8) e)) [] (e.oracle i) ::
      events e u (i+1) := by
  cases t <;> simp [eat] at h
  rcases h with ⟨rfl,rfl⟩
  simp [events, Tree.run, Event.did, Event.width]

-- Track the original event numbers, including calls returning no
-- value. Require two distinct result sites even for equal images.
private def check (r : Route) : Nat → Tree → Nat → Term → List (Int × List Nat) → Bool
  | 0, _, _, _, _ => false
  | fuel+1, t, i, x, stages =>
    match eat t r.create [.arg 0] with
    | some u => match eat u r.setArena [.arg 0] with
      | some v => check r fuel v (i+2) x stages
      | none => false
    | none => match stages with
      | (f,ws) :: rest => match eat t f (.arg 0 :: x :: ws.map Term.lit) with
        | some u => check r fuel u (i+1) (.result i) rest
        | none => false
      | [] => match eat t r.expand [.arg 0,x] with
        | none => false
        | some u => match eat u r.expand [.arg 0,x] with
          | none => false
          | some v => (eat v r.parser [.arg 0,.result i,.result (i+1)]).isSome

private theorem sound (r : Route) (e : Env) {fuel t i x stages}
    (h : check r fuel t i x stages = true) :
    Reached r (e.reg 0) (x.eval 128 (fun _ => 8) e) stages (events e t i) := by
  induction fuel generalizing t i x stages with
  | zero => cases h
  | succ n ih =>
    unfold check at h
    split at h
    · rename_i u hu
      split at h
      · rename_i v hv
        rw [ate hu, ate hv]
        exact .scope _ _ (ih h)
      · contradiction
    · split at h
      · rename_i f ws rest
        split at h
        · rename_i u hu
          rw [ate hu]
          simp only [List.map_cons, List.map_map, Function.comp_def, Term.eval]
          exact .prepare f ws _ (ih h)
        · contradiction
      · split at h
        · contradiction
        · rename_i u hu
          split at h
          · contradiction
          · rename_i v hv
            obtain ⟨w, hw⟩ := Option.isSome_iff_exists.mp h
            rw [ate hu, ate hv, ate hw]
            exact .pair _ _ _ _

def checked (b : Bytes) (entry : Entry) (s : Site) : Bool :=
  match resolve b entry s with
  | some (r,t) => check r 512 t 0 (.arg 1) r.prepare
  | none => false

def Reaches (b : Bytes) (entry : Entry) (s : Site) : Prop :=
  ∃ r t, resolve b entry s = some (r,t) ∧
    ∀ e : Env, Reached r (e.reg 0) (e.reg 1) r.prepare (t.run 128 e 0 (fun _ => 8)).1

theorem reaches {b entry s} (h : checked b entry s = true) : Reaches b entry s := by
  unfold checked at h
  split at h
  · exact ⟨_,_,by assumption,fun e => sound _ e h⟩
  · contradiction

end HaleWasm.Heap.Spine.ParserCall
