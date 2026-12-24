namespace HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)
-- Follow the selected branch of the interpreted method. The caller
-- supplies runtime responses and checks the final value and memory.
abbrev Invoke := Int → List W → Storage → Option (W × Storage)

private def effect (invoke : Invoke) (s : Storage) : Did → Option (W × Storage)
  | .load a k _ => do
    guard (inside s a.toNat k)
    let v ← HaleCommand.load a.toNat k s.world.memory
    return (BitVec.ofNat 64 v,s)
  | .store a k v => do
    guard (inside s a.toNat k)
    return (0,{s with world := s.world.write a.toNat k v.toNat})
  | .call f xs [] _ => invoke f xs s
  | _ => none

-- A load in a live block can precede the constructor test. Bytes of
-- an inactive field have no initialized value in this allocation.
-- Record that site and reject any later dependence on the chosen path.
def ready (holes : List Nat) : Term → Bool
  | .read i | .result i => !(holes.contains i)
  | .arg _ | .lit _ | .frame _ | .image _ | .fresh _ => true
  | .plus a _ | .shl a _ | .shr a _ => ready holes a
  | .add a b | .mul a b | .sub a b | .band a b | .bor a b | .bxor a b =>
    ready holes a && ready holes b
  | .pick _ _ a b y n => ready holes a && ready holes b && ready holes y && ready holes n

theorem agree (holes : List Nat) (e e' : Env) (regs : e.reg = e'.reg)
    (extra : e.fresh = e'.fresh) (same : ∀ i, i ∉ holes → e.oracle i = e'.oracle i)
    (sp : Nat) (w : Nat → Nat) (t : Term) (h : ready holes t) :
    t.eval sp w e = t.eval sp w e' := by
  induction t <;> simp [ready] at h <;> simp only [Term.eval,regs,extra] <;> grind

private def clean (holes : List Nat) : Event → Bool
  | .load a _ => ready holes a
  | .store a _ v => ready holes a && ready holes v
  | .call _ args [] => args.all (ready holes)
  | _ => false

def driveTo {α : Type} (invoke : Invoke)
    (finish : Env → W → Storage → List Nat → Option α) :
    Tree → Env → Nat → (Nat → Nat) → Storage → List Nat → Option α
  | .ret v,e,_,w,s,holes => do
    guard (holes.isEmpty || ready holes v)
    finish e (v.eval 128 w e) s holes
  | .branch c yes no,e,i,w,s,holes => do
    guard (holes.isEmpty || (ready holes c.a && ready holes c.b))
    if c.holds 128 w e then driveTo invoke finish yes e i w s holes else driveTo invoke finish no e i w s holes
  | .step ev t,e,i,w,s,holes => do
    guard (holes.isEmpty || clean holes ev)
    let act := ev.did 128 w e i
    let widths := fun j => if i = j then ev.width else w j
    match effect invoke s act with
    | some (v,s') =>
      let e := {e with oracle := fun j => if i = j then v else e.oracle j}
      driveTo invoke finish t e (i+1) widths s' holes
    | none =>
      let .load addr k _ := act | none
      guard (inside s addr.toNat k)
      driveTo invoke finish t e (i+1) widths s (i::holes)
  | _,_,_,_,_,_ => none

end HaleWasm.Trace
