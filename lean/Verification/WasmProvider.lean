
namespace HaleWasm.Trace
open HaleCore.Retry

-- Infer the state and request from the resolved storage operation.
abbrev Backend {S I R : Type} (T : Type) (_ : S → I → S × R) := Boundary T I S
abbrev Emission {S I R : Type} (E : Type) (_ : S → I → S × R) := S → I → List E

private theorem single {S N E : Type} {run : S → Unit → S → N → List E → Prop}
    {s t : S} {n : N} {es : List E} (path : HaleCore.Retry.History run () s [(n,es)] t) :
    run s () t n es := by
  have short : ∀ {log u}, HaleCore.Retry.History run () s log u →
      (log = [] → u = s) ∧ (log = [(n,es)] → run s () u n es) := by
    intro log u h
    induction h with
    | start => simp
    | @next log t u v out _ call ih =>
      refine ⟨by simp,?_⟩
      intro eq
      have empty : log = [] := by simpa using congrArg List.length eq
      have before := ih.1 empty
      subst log
      simp at eq
      obtain ⟨rfl,rfl⟩ := eq
      subst t
      exact call
  exact (short path).2 rfl

-- Compare a provider attempt with a completed linked invocation from
-- the same projected state. Loss by itself never chooses a branch.
theorem routedAnswer {S I R V E K T : Type} [DecidableEq K]
    {p : Partition.Projection S I R} {encode : R → V} {done stopped : S → I → List E}
    {read : T → K → S} {traffic : Partition.Schedule T K I V E} {inner : Internal T Unit E}
    {a b : T} {k : K} {x : I} {r : R} {notice : Notice V} {es : List E} {s t : S}
    (provider : Partition.Session p encode done stopped read traffic inner)
    (start : read a k = s) (invoke : p.invoke s x = some (t,r))
    (dispatch : traffic a () b ⟨k,x,notice⟩ es) :
    (∀ j, j ≠ k → read b j = read a j) ∧
    ((read b k = t ∧ (notice = .answer (encode r) ∨ notice = .lost) ∧ es = done s x) ∨
     (read b k = s ∧ (notice = .refused ∨ notice = .lost) ∧ es = stopped s x)) := by
  have one : HaleCore.Retry.History (steps traffic inner) () a [(some ⟨k,x,notice⟩,es)] b :=
    HaleCore.Retry.History.next (log := []) HaleCore.Retry.History.start dispatch
  have obs := (provider.observed _ _ _ one).1
  have projected := single (n := Partition.Row.mk k x notice) (es := es) obs
  refine ⟨projected.2,?_⟩
  have choice := projected.1.2
  dsimp only at choice
  rw [start] at choice
  rcases choice with ⟨v,call,note,trace,_⟩ | skip
  · rw [invoke] at call
    obtain ⟨h,rfl⟩ := Prod.mk.inj (Option.some.inj call)
    exact .inl ⟨h.symm,note,trace⟩
  · exact .inr skip

end HaleWasm.Trace
