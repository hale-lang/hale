  generalize hw : workerEntry = actual
  have formed := hw.symm
  clear hw
  conv at formed => rhs; cbv
  subst actual
  refine ⟨?_,by decide +kernel,?_⟩
  · refine ⟨by unfold Worker.separate; decide +kernel, ?_⟩
    intro e x
    dsimp only
    intro active
    obtain ⟨parent,msg,live,valid,loads⟩ := active
    have lt := fits _ _ valid
    have size := live.2.2.2.2.1
    rw [msg] at size
    have loc := fits (e.reg 1) (LAYOUTKEY) (by dsimp at size; omega)
    simp (config := {maxSteps := 500000}) [Tree.run,Test.holds,Rel.test,Term.eval,Event.did,
      Event.width,mask,Reads,Input.agrees,Input.atOffset,parent,msg] at loads
    simp (config := {maxSteps := 500000}) [Tree.run,Test.holds,Rel.test,Term.eval,Event.did,
      Event.width,mask]
    repeat'
      first
      | (split at loads <;> simp [Reads,Input.agrees,Input.atOffset] at loads)
      | (split at loads)
    all_goals
      try solve | grind [BitVec.and_allOnes]
    all_goals
      simp (config := {maxSteps := 500000}) [Ordered,Packet,Published,contents,Input.resolve,Input.atOffset,Placement,indexAt,initialized,
        Worker.important,Input.handle,sent,spec,
        Spec.good,low,mask,and_assoc,BitVec.add_assoc, *]
    all_goals grind [BitVec.and_allOnes]
  · intro s k other
    by_cases hit : k ∈ s.ledger <;>
      simp (config := {maxSteps := 500000}) [hit,handleEnv,startEnv,proposal,Tree.run,Term.eval,
        Event.did,Event.width,Test.holds,Rel.test,mask,Queue,Active,Reads,Input.agrees,Input.atOffset,Answered,low]
    all_goals grind [BitVec.and_allOnes]
