import Language.Observation
import HaleCore.Check

namespace HaleCore.Execution

/- A call can still be observed after its callee finished. -/
private def sender : Frame := .call (.root 0 none) 1 none
private def prog : Prog := {
  hooks := [(none, 0)]
  lower := { callSites := [⟨0, 1⟩], subjects := [(0, ⟨["q"], false, false⟩)],
             sends := [⟨1, 0, none, false⟩] } }

example : ∃ c, Exec prog c ∧ sender ∉ c.running ∧ Visible c sender ∧
    (⟨.calls, 0, 1⟩ : Hop) ∈ history sender := by
  refine ⟨_, Exec.step (Exec.step (Exec.step (Exec.step .init
    (Trans.main 0 (by decide)))
    (Trans.call (.root 0 none) 1 none (by simp) (by decide) ?_))
    (Trans.publish sender ["q"] (by simp [sender]) ?_))
    (Trans.finish sender (by simp [sender])), ?_, ?_, by decide⟩
  · simp [Prog.onReceiver, prog, Lower.locusOf]
  · exact Or.inl ⟨⟨1, 0, none, false⟩, by decide, rfl, by decide⟩
  · simp [sender]
  · exact Or.inr ⟨["q"], by simp⟩

-- A call-only grant cannot account for a bus hop between the same functions.
private def twoKinds : Model := {
  edges := [⟨.calls, 0, 1, none⟩, ⟨.bus, 0, 1, some 3⟩]
  groups := [⟨0, [0], []⟩, ⟨1, [1], []⟩]
  effects := [⟨1, [9]⟩] }

example : Claim.holds twoKinds (.onlyEdges 0 1 [⟨.calls, none⟩, ⟨.bus, some 3⟩]) :=
  check_sound _ _ .none (by decide +kernel)

example : Claim.holds twoKinds (.causes 0 [9]) :=
  check_sound _ _ (.closure [1]) (by decide +kernel)

example : ¬ Claim.holds twoKinds (.onlyEdges 0 1 [⟨.calls, none⟩]) := by
  intro law
  have bad : (⟨.bus, some 3⟩ : Grant) ∈ [⟨.calls, none⟩] :=
    law ⟨.bus, 0, 1, some 3⟩ (by decide) (by decide) (by decide)
  exact absurd bad (by decide)

example : ¬ Claim.holds twoKinds (.causes 0 []) := by
  intro law
  have bad : 9 ∈ ([] : List Atom) := law 1
    ⟨0, .refl _, ⟨.bus, 0, 1, some 3⟩, by decide, rfl, rfl, rfl⟩ 9 (by decide)
  exact absurd bad (by decide)

example : history (.failure sender 2 none) = [⟨.calls, 0, 1⟩] := rfl

end HaleCore.Execution
