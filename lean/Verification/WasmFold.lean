namespace HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)

structure Fold where
  index : Int
  allowed : List Int
  tree : Tree

def foldEntry (b : Bytes) (symbol : List Nat) : Fold :=
  (loadFold b symbol).getD ⟨-1,[],.stuck 0⟩
where
  loadFold (b : Bytes) (name : List Nat) : Option Fold := do
    let m ← openModule b
    let i ← privateIndex b name
    let _ ← entryBody m i [96,2,127,127,1,126]
    let targets ← calls m arenaCalls
    guard (!targets.any fun row => row.1 == i)
    return ⟨i,targets.map (fun p => Int.ofNat p.1),← structuralBody b i⟩

-- The heap contains the read-only input and its transitively reachable
-- wrappers and payloads. Runtime operations keep all these bytes live.
def Fold.reads (f : Fold) (m : Mem) (invoke : W → W → Prop) : List Did → Prop
  | [] => True
  | .load p k v :: ds => v = m.word p &&& mask k ∧ f.reads m invoke ds
  | .call g xs [] r :: ds =>
    (if g = f.index then
      match xs with
      | [_,p] => invoke p r
      | _ => False
    else g ∈ f.allowed) ∧ f.reads m invoke ds
  | _ => False

-- Indices are depth bounds, not a termination assumption.
def Fold.exec (f : Fold) (m : Mem) : Nat → W → W → Prop
  | 0, _, _ => False
  | depth+1,p,v => ∃ e : Env,
    e.reg 1 = p ∧
    f.reads m (f.exec m depth) (f.tree.run 128 e 0 (fun _ => 8)).1 ∧
    f.tree.value 128 e 0 (fun _ => 8) = some v

def Fold.refines {D : Type} (f : Fold) (rep : Mem → D → W → Prop)
    (source : D → W) : Prop :=
  ∀ m x p, rep m x p → ∀ depth v, f.exec m depth p v → v = source x

theorem low (p : W) (n : Nat) (h : p.toNat + n < 2^32) :
    BitVec.slt (p + BitVec.ofNat 64 n) (BitVec.ofNat 64 (2^32)) = true := by
  have bound : n < 2^64 := by omega
  simp only [BitVec.slt,BitVec.toInt,BitVec.toNat_add,BitVec.toNat_ofNat,Nat.mod_eq_of_lt bound,
    Nat.mod_eq_of_lt (show p.toNat + n < 2^64 by omega)]
  simp; omega

end HaleWasm.Trace
namespace HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)
namespace Fold
variable {f : Fold} {m : Mem} {invoke : W → W → Prop} {e : Env} {site : Nat} {w : Nat → Nat} {v : W}
def path (f : Fold) (m : Mem) (invoke : W → W → Prop) (e : Env) (v : W)
    (site : Nat) (w : Nat → Nat) (t : Tree) : Prop :=
  f.reads m invoke (t.run 128 e site w).1 ∧ t.value 128 e site w = some v

theorem cons (a : Did) (ds : List Did) :
    f.reads m invoke (a :: ds) ↔ f.reads m invoke [a] ∧ f.reads m invoke ds := by
  cases a with
  | load | store => simp [reads]
  | call _ _ xs _ => cases xs <;> simp [reads]

theorem step (a : Event) (t : Tree) :
    f.path m invoke e v site w (.step a t) ↔
    f.reads m invoke [a.did 128 w e site] ∧
    f.path m invoke e v (site+1) (fun i => if i = site then a.width else w i) t := by
  simp only [path,Tree.run,Tree.value]
  rw [cons,and_assoc]

theorem branch (c : Test) (y n : Tree) :
    f.path m invoke e v site w (.branch c y n) ↔
    f.path m invoke e v site w (if c.holds 128 w e then y else n) := by
  simp only [path,Tree.run,Tree.value]
  split <;> rfl

theorem ret (a : Term) :
    f.path m invoke e v site w (.ret a) ↔ a.eval 128 w e = v := by
  simp [path, Tree.run, Tree.value, reads]
end Fold
end HaleWasm.Trace

namespace HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)

-- A separate check prevents a malformed function, an unknown call,
-- or a stuck branch from proving partial correctness vacuously.
def Fold.checked (f : Fold) : Tree → Bool
  | .step (.call g xs []) t =>
    (if g == f.index then xs.length == 2 else f.allowed.contains g) && f.checked t
  | .step (.load ..) t => f.checked t
  | .branch _ y n => f.checked y && f.checked n
  | .ret _ => true
  | _ => false

theorem Fold.returns (f : Fold) (t : Tree) (ok : f.checked t) (e : Env) (i : Nat) (w : Nat → Nat) :
    ∃ v, t.value 128 e i w = some v := by
  induction t generalizing i w with
  | ret x => exact ⟨_,rfl⟩
  | step a t ih =>
    rw [Tree.value]
    apply ih
    cases a with
    | call _ _ xs => cases xs <;> simp [checked] at ok <;> exact ok.2
    | load => exact ok
    | store => contradiction
  | branch c y n ihj ihn =>
    simp [checked] at ok
    rw [Tree.value]
    split
    · exact ihj ok.1 _ _
    · exact ihn ok.2 _ _
  | stuck | halt => contradiction

end HaleWasm.Trace
namespace HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)

-- Check call depth independently of a result. Every branch and every
-- recursive edge is considered, with arbitrary results for callees.
-- Only load values contradicting the input snapshot are discarded.
def Fold.callsFit (f : Fold) (m : Mem) (limit : W → Prop) : List Did → Prop
  | [] => True
  | .load p k v :: ds => v = m.word p &&& mask k → f.callsFit m limit ds
  | .call g xs [] _ :: ds =>
    (if g = f.index then
      match xs with
      | [_,p] => limit p
      | _ => False
    else g ∈ f.allowed) ∧ f.callsFit m limit ds
  | _ => False

def Fold.bounded (f : Fold) (m : Mem) : Nat → W → Prop
  | 0,_ => False
  | d+1,p => ∀ e : Env, e.reg 1 = p →
    f.callsFit m (f.bounded m d) (f.tree.run 128 e 0 (fun _ => 8)).1

namespace Fold
def safe (f : Fold) (m : Mem) (limit : W → Prop) (e : Env)
    (site : Nat) (w : Nat → Nat) (t : Tree) : Prop :=
  f.callsFit m limit (t.run 128 e site w).1

variable {f : Fold} {m : Mem} {limit : W → Prop} {e : Env} {site : Nat} {w : Nat → Nat}
theorem inspect (a : Event) (t : Tree) :
    f.safe m limit e site w (.step a t) ↔
    match a.did 128 w e site with
    | .load p k v => v = m.word p &&& mask k →
        f.safe m limit e (site+1) (fun i => if i = site then a.width else w i) t
    | .call g xs [] _ =>
      (if g = f.index then
        match xs with
        | [_,p] => limit p
        | _ => False
      else g ∈ f.allowed) ∧ f.safe m limit e (site+1) (fun i => if i = site then a.width else w i) t
    | _ => False := by
  simp only [safe,Tree.run]
  cases a.did 128 w e site with
  | call _ _ xs _ => cases xs <;> rfl
  | load | store => rfl

theorem choose (c : Test) (y n : Tree) :
    f.safe m limit e site w (.branch c y n) ↔
    f.safe m limit e site w (if c.holds 128 w e then y else n) := by
  simp only [safe,Tree.run]
  split <;> rfl

theorem done (v : Term) : f.safe m limit e site w (.ret v) := by
  simp [safe,Tree.run,Fold.callsFit]
end Fold
end HaleWasm.Trace
