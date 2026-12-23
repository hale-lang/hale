namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)

-- Replay answers only initialized reads. A store may shadow an old
-- read wholly or miss it. A partial overlap is outside this profile.
abbrev Known := W → Nat → Option W

def Sound (r : Known) (m : Mem) : Prop :=
  ∀ p k v, k ∈ [4,8] → r p k = some v → m.word p &&& mask k = v

def overlay (r : Known) (a v p : W) (n : Nat) : Option W :=
  if n = 8 ∧ p = a then some v
  else if n = 8 ∧ apartW a p then r p n
  else if n = 4 ∧ apartP .four a p then r p n
  else none

variable {r r' : Known} {m n : Mem} {ds : List Did}

theorem Sound.write (sound : Sound r m) (a v : W) : Sound (overlay r a v) (m.write a 8 v) := by
  intro p k w width hit
  unfold overlay at hit
  split at hit
  · rename_i eq
    obtain ⟨rfl,rfl⟩ := eq
    cases hit
    rw [Mem.word_write]; exact BitVec.and_allOnes
  split at hit
  · rename_i eq
    obtain ⟨rfl,apart⟩ := eq
    rw [Mem.word_write_apart _ _ apart]
    exact sound _ _ _ width hit
  split at hit
  · rename_i eq
    obtain ⟨rfl,apart⟩ := eq
    exact (Mem.pointer_write_apart _ .four _ apart).trans (sound _ _ _ width hit)
  contradiction

def play : Known → List Did → Option Known
  | known,[] => some known
  | known,.call .. :: later => play known later
  | known,.load p k v :: later => do
    guard (k ∈ [4,8] ∧ known p k = some v)
    play known later
  | known,.store p k v :: later => do
    guard (k = 8)
    play (overlay known p v) later

theorem played (ok : play r ds = some r') (initial : Sound r m) :
    ∃ n, Replay Eq m ds n ∧ Sound r' n := by
  induction ds generalizing r m with
  | nil => cases ok; exact ⟨m,.done _,initial⟩
  | cons d ds ih =>
    cases d with
    | call => obtain ⟨u,run,last⟩ := ih ok initial; exact ⟨u,.call rfl run,last⟩
    | store p k v =>
      by_cases h : k = 8
      · subst k
        obtain ⟨u,run,last⟩ := ih (by simpa [play,guard] using ok) (initial.write p v)
        exact ⟨u,.store run,last⟩
      · simp [play,guard,h,failure] at ok
    | load p k v =>
      by_cases h : k ∈ [4,8] ∧ r p k = some v
      · obtain ⟨u,run,last⟩ := ih (by rw [play,guard,ite_eq_left h] at ok; exact ok) initial
        exact ⟨u,.load (initial _ _ _ h.1 h.2).symm run,last⟩
      · rw [play,guard,ite_eq_right h] at ok
        cases ok

theorem protectedSteps (run : Replay Eq m ds n)
    {keep : Mem → Mem → Prop} (same : ∀ a, keep a a) (ps : List W) : Steps keep ps m ds n := by
  induction run generalizing ps with
  | done => exact .done _ _
  | load h _ ih => exact .next (.load h (.done _)) (ih _)
  | store _ ih => exact .next (.store (.done _)) (ih _)
  | call eq _ ih =>
    cases eq
    exact .next (.call ⟨same _,fun _ _ => rfl⟩ (.done _)) (ih _)

end HaleWasm.Trace.Dispatch

namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)


def proper : Did → Bool
  | .call _ _ _ r => decide (r.toNat < 2^32)
  | _ => true

def correct (rt : Runtime) (cur : Option W) : List Did → Bool
  | [] => true
  | .call f xs _ r :: ds =>
    if f = rt.query then
      decide (r ≠ 0 ∧ (cur = none ∨ cur = some r)) && correct rt (some r) ds
    else if f = rt.set then correct rt (if xs.head? = some 0 then none else xs.head?) ds
    else if f = rt.create then decide (r ≠ 0) && correct rt cur ds
    else if f = rt.release then correct rt (if xs.head? = cur then none else cur) ds
    else correct rt cur ds
  | _ :: ds => correct rt cur ds

theorem checked {rt : Runtime} {cur : Option W} {ds : List Did} (h : correct rt cur ds) :
    truthful rt cur ds := by
  induction ds generalizing cur with
  | nil => trivial
  | cons d ds ih =>
    cases d with
    | call f xs passed r =>
      simp only [correct,truthful] at *
      split at h <;> simp_all
      split at h <;> simp_all
      split at h <;> simp_all
      split at h <;> simp_all
    | _ => exact ih h

def baseOf (r : Known) (l : Layout) (e : Env) := (r (l.link e) 4).getD 0

def fieldsAt (l : Layout) (base : W) := l.offsets.map fun o => base + BitVec.ofNat 64 o

-- Check the same memory geometry as Live, this time against the
-- receiver, request and allocations produced by this execution.
def geometry (r : Known) (l : Layout) (rt : Runtime) (e : Env) (ds : List Did) : Bool :=
  let base := baseOf r l e
  let pts := fieldsAt l base
  let outs := allocated rt.alloc ds
  decide (correct rt none ds = true ∧
          l.child ≠ 0 ∧
          (e.reg 0 ≠ 0 ∧ (e.reg 0).toNat + l.child + 4 ≤ 2^32) ∧
          (e.reg 1 ≠ 0 ∧ (e.reg 1).toNat + 8 ≤ 2^32) ∧
          (r (e.reg 0) 4).getD 0 ≠ 0 ∧
          (r base 4).getD 0 ≠ 0 ∧
          (base ≠ 0 ∧ (l.offsets.all fun k => decide (base.toNat + k + 8 ≤ 2^32)) = true) ∧
          ds.all proper = true ∧
          (outs.all fun p => decide (p ≠ 0 ∧ p.toNat + 8 ≤ 2^32 ∧ p.toNat % 16 = 0)) = true ∧
          ((pts ++ outs).all fun p => decide (misses p (e.reg 0))) = true ∧
          ((pts ++ outs).all fun p => decide (misses p base)) = true ∧
          ((pts ++ outs).all fun p => decide (apartW p (e.reg 1))) = true ∧
          ((pts ++ outs).all fun p => decide (misses p (l.link e))) = true ∧
          (pts.all fun p => pts.all fun q => decide (p ≠ q → apartW p q)) = true ∧
          (outs.all fun p => pts.all fun q => decide (apartW p q)) = true ∧ outs.Nodup ∧
          (outs.all fun p => outs.all fun q => decide (p ≠ q → apartW p q)) = true)

variable {r : Known} {l : Layout} {rt : Runtime} {e : Env} {ds : List Did} {m n : Mem}

theorem Sound.header (init : Sound r m) {p : W} (h : (r p 4).getD 0 ≠ 0) :
    m.word p &&& mask 4 = (r p 4).getD 0 := by
  cases read : r p 4 with
  | some v => exact init p 4 v (by simp) read
  | none => simp [read] at h

theorem geometry_live (valid : geometry r l rt e ds) (init : Sound r m) (rep : Replay Eq m ds n) :
    l.base e m = baseOf r l e ∧ Live l rt e m n ds := by
  unfold geometry at valid
  dsimp only at valid
  obtain ⟨qs,nonzero,self,req,parent,ch,child,replies,out,header,cf,input,link,sep,fresh,diff,apart⟩ :=
    of_decide_eq_true valid
  have eq : l.base e m = baseOf r l e := by
    unfold Layout.base
    rw [ite_eq_right nonzero]
    exact init.header child.1
  simp only [List.all_eq_true,decide_eq_true_eq] at child out header cf input link sep fresh apart
  rw [← eq] at ch child header cf input link sep fresh
  rw [← init.header parent] at parent
  rw [← init.header ch] at ch
  refine ⟨eq,checked qs,protectedSteps rep (fun _ => ⟨rfl,rfl,rfl,rfl,fun _ _ => rfl⟩) [],
    self,req,parent,ch,child,?_,out,header,cf,input,link,sep,fresh,diff,apart⟩
  intro f xs vs y mem
  exact of_decide_eq_true (List.all_eq_true.mp replies _ mem)

def distant (p : W) : List Did → Bool
  | [] => true
  | .store a k _ :: ds => decide (k = 8 ∧ apartW a p) && distant p ds
  | _ :: ds => distant p ds

theorem distant_away {p : W} (h : distant p ds) : Away p ds := by
  induction ds with
  | nil => trivial
  | cons d ds ih =>
    cases d with
    | store =>
      simp only [distant,Bool.and_eq_true,decide_eq_true_eq] at h
      exact ⟨h.1.1,h.1.2,ih h.2⟩
    | _ => exact ih h

def avoids (p : W) (ds : List Did) : Bool := ds.all fun d => match d with
  | .store a k _ => decide (k = 8 ∧ misses a p)
  | _ => true

theorem avoids_slot {p : W} (h : avoids p ds) :
    ∀ a k v, Did.store a k v ∈ ds → k = 8 ∧ misses a p := by
  intro a k v mem
  exact of_decide_eq_true (List.all_eq_true.mp h _ mem)

end HaleWasm.Trace.Dispatch

namespace HaleWasm.Trace.Dispatch
open HaleTrace hiding W
open HaleWord (W)
open HaleCore.Retry HaleCore.Retry.Lifecycle

-- The observer must assign no events to the listed runtime calls.
-- Method, rejection and receipt observations are unconstrained.
def Quiet {S E : Type} (o : Observer S E) (rt : Runtime) : Prop :=
  ∀ f xs v, f ∈ rt.query :: rt.set :: rt.create :: rt.release :: rt.contains :: rt.alloc →
    o.call f xs v = []

def internalCall (rt : Runtime) : Did → Bool
  | .call f _ _ _ => decide (f ∈ rt.query :: rt.set :: rt.create :: rt.release :: rt.contains :: rt.alloc)
  | _ => true

def cleanGap (rt : Runtime) : Did → Bool
  | .call f [_] [] _ => decide (f = rt.set)
  | .call .. => false
  | _ => true

def bodyCheck (r : Known) (l : Layout) (rt : Runtime) (body : Tree)
    (c : Cursor) (env a : Env) (change : Option Write) (held : List W) (p : W) : Bool :=
  let ds := (body.run 128 a 0 (fun _ => 8)).1
  geometry r l rt a ds && ds.all (internalCall rt) &&
    held.all (fun q => distant q ds) && body.value 128 a 0 (fun _ => 8) == some p &&
    avoids (c.slot env) ds && (!change.isSome || distant (c.field env) ds)

def gapCheck (r : Known) (l : Layout) (rt : Runtime) (c : Cursor) (env a : Env)
    (held : List W) (ds : List Did) : Bool :=
  let base := baseOf r l a
  let mem := memory ds
  base != 0 && l.child != 0 && ds.all (cleanGap rt) &&
    avoids (a.reg 0) mem && avoids (l.link a) mem && avoids base mem &&
    (fieldsAt l base).all (fun q => distant q mem) &&
    held.all (fun q => distant q mem) && avoids (c.slot env) ds && distant (a.reg 1) mem

variable {S E : Type} {o : Observer S E} {r : Known} {l : Layout} {rt : Runtime}
    {env a : Env} {p : W} {held : List W} {c : Cursor} {change : Option Write}
    {ds : List Did} {m n : Mem} {body : Tree}

theorem bodyChecked (quiet : Quiet o rt) (init : Sound r m)
    (check : bodyCheck r l rt body c env a change held p)
    (rep : Replay Eq m (body.run 128 a 0 (fun _ => 8)).1 n)
    (notice : Note) (allowed : notice = .answer (some (n.word p)) ∨ notice = .lost) :
    Returned l rt body o a ⟨m,held⟩ ⟨n,p::held⟩ p notice ∧
    Framed c env change m n (body.run 128 a 0 (fun _ => 8)).1 := by
  simp only [bodyCheck,Bool.and_eq_true,beq_iff_eq,Bool.or_eq_true,Bool.not_eq_true'] at check
  obtain ⟨⟨⟨⟨⟨ok,calls⟩,saved⟩,result⟩,linked⟩,word⟩ := check
  refine ⟨⟨(geometry_live ok init rep).2,protectedSteps rep
      (fun _ => ⟨rfl,rfl,rfl,rfl,fun _ _ => rfl⟩) held,?_,result,rfl,allowed,?_⟩,
    (protectedSteps rep (keep := fun u v => c.subject env v = c.subject env u ∧
      (change.isSome → c.read env v = c.read env u)) (fun _ => ⟨rfl,fun _ => rfl⟩) []).replay,
      avoids_slot linked,?_⟩
  · intro q hq
    exact distant_away (List.all_eq_true.mp saved _ hq)
  · apply List.flatMap_eq_nil_iff.mpr
    intro d mem
    have known := List.all_eq_true.mp calls _ mem
    cases d with
    | call f xs vs v => exact quiet f xs v (of_decide_eq_true known)
    | _ => rfl
  · intro has
    exact distant_away (word.resolve_left (by simp [has]))

theorem gapChecked (quiet : Quiet o rt) (init : Sound r m)
    (check : gapCheck r l rt c env a held ds) (rep : Replay Eq m ds n) :
    Gap l rt a o ⟨m,held⟩ ⟨n,held⟩ ds ∧
    (∀ q k v, Did.store q k v ∈ ds → k = 8 ∧ misses q (c.slot env)) ∧
    Away (a.reg 1) (memory ds) := by
  simp only [gapCheck,Bool.and_eq_true,bne_iff_ne] at check
  obtain ⟨⟨⟨⟨⟨⟨⟨⟨⟨base,child⟩,setup⟩,header⟩,link⟩,head⟩,state⟩,saved⟩,slot⟩,away⟩ := check
  have eq : l.base a m = baseOf r l a := by
    unfold Layout.base
    rw [ite_eq_right child]
    exact init.header base
  rw [← eq] at head state
  refine ⟨⟨rep,?_,rfl,avoids_slot header,avoids_slot link,avoids_slot head,?_,?_⟩,
    avoids_slot slot,distant_away away⟩
  · intro f xs vs v mem
    have call := List.all_eq_true.mp setup _ mem
    rcases xs with _|⟨p,_|⟨q,xs⟩⟩ <;> cases vs <;> simp [cleanGap] at call
    subst f
    exact ⟨rfl,rfl,⟨_,rfl⟩,quiet _ _ _ (by simp)⟩
  · intro q mem; exact distant_away (List.all_eq_true.mp state q mem)
  · intro q mem; exact distant_away (List.all_eq_true.mp saved q mem)

end HaleWasm.Trace.Dispatch
