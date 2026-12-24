namespace HaleWasm.Trace
open HaleTrace hiding W
open HaleWord (W)

def Answers {State : Type} (l : Layout) (view : Env → Mem → State)
    (rt : Runtime) (t : Tree) (step : State → W × Unit → State × Option W) : Prop :=
  ∀ (e : Env) (m n : Mem),
    let ds := (t.run 128 e 0 (fun _ => 8)).1
    Live l rt e m n ds →
    Fits l rt.alloc e m ds ∧
    ∃ p, t.value 128 e 0 (fun _ => 8) = some p ∧ p ∈ allocated rt.alloc ds ∧
      routed rt l e m (some p) {} ds ∧
      step (view e m) (m.word (e.reg 1),()) = (view e n,some (n.word p))


theorem Answers.repeated {State : Type} {l : Layout} {view : Env → Mem → State}
    {rt : Runtime} {t : Tree} {step : State → W × Unit → State × Option W}
    (answer : Answers l view rt t step) (idem : HaleRetry.idempotent step)
    (depends : ∀ a b : Env, a.reg 0 = b.reg 0 → ∀ m, view a m = view b m)
    (a b : Env) (m mid n : Mem) (receiver : b.reg 0 = a.reg 0) (request : mid.word (b.reg 1) = m.word (a.reg 1))
    (first : Live l rt a m mid (t.run 128 a 0 (fun _ => 8)).1)
    (retry : Live l rt b mid n (t.run 128 b 0 (fun _ => 8)).1) :
    view b n = view a mid := by
  obtain ⟨_,_,_,_,_,call⟩ := answer a m mid first
  obtain ⟨_,_,_,_,_,again⟩ := answer b mid n retry
  rw [depends b a receiver mid,request] at again
  have stable := idem (view a m) (m.word (a.reg 1),())
  rw [call] at stable
  exact (congrArg Prod.fst again).symm.trans stable

end HaleWasm.Trace
