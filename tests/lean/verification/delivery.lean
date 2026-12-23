import Derivation
open HaleCore HaleCore.Execution

namespace AccountingTest

private def task : Frame := .root 0 none
private def wire := ["meter", "east"]
private def msg : Message := (task, wire)
private def row : TopicRow := ⟨3, 1, false⟩
private def program : Prog := {
  hooks := [(none,0)]
  lower := { subjects := [(1, ⟨wire, false, false⟩)]
             topics := [row], sends := [⟨0, 1, some 3, false⟩] } }

private theorem sends : program.publishes task wire := by
  exact Or.inl ⟨⟨0,1,some 3,false⟩,by decide,rfl,by decide⟩

private def running : Config := {running := [task]}
private def once : Config := {running with queue := [msg]}
private def twice : Config := {running with queue := [msg,msg]}

private def two : Journal program twice :=
  .step (.step (.step .start (.main 0 (by decide)) none)
    (.publish task wire (by decide) sends) none) (.publish task wire (by decide) sends) none

private def oneLeft (r : Option Report) : Journal program once :=
  .step two (.drop task wire (by decide)) r

private def doneBoth : Journal program running :=
  .step (oneLeft (some .failed)) (.drop task wire (by decide)) (some .completed)

example : two.posted msg = 2 ∧ pending msg twice = 2 := by decide +kernel
example : Balanced msg (oneLeft (some .failed)) := by unfold Balanced; decide +kernel
example : doneBoth.reports msg .completed = 1 ∧ doneBoth.reports msg .failed = 1 ∧
    Balanced msg doneBoth := by unfold Balanced; decide +kernel

-- The raw transition is legal. The runtime must explain the removal.
example : Exec program once := (oneLeft none).reachable
example : ¬ Balanced msg (oneLeft none) := by unfold Balanced; decide +kernel
example : ¬ (oneLeft none).honors row msg := by
  intro policy
  have lost : Permits program.lower row msg := policy.2 (by decide) rfl
  simp [Permits,program,row] at lost

example : Permits {program.lower with sends := [⟨0,1,some 3,true⟩]} row msg :=
  Or.inr (Or.inl ⟨_,List.mem_cons_self,rfl,rfl,rfl⟩)
example : Permits {program.lower with
    subjects := [(2, ⟨["meter"], true, true⟩)]
    subs := [⟨1,2,none,true⟩]} row msg :=
  Or.inr (Or.inr ⟨_,List.mem_cons_self,by decide,rfl⟩)
example : Permits program.lower {row with swallow := true} msg := Or.inl rfl
example : uniqueTopics {program.lower with topics := [row, ⟨3,1,true⟩]} = false := by decide

end AccountingTest
