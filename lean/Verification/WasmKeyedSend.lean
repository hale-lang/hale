  generalize ha : senderEntry = actual
  have formed := ha.symm
  clear ha
  conv at formed => rhs; cbv
  subst actual
  constructor
  · intro e
    simp (config := {maxSteps := 500000}) [Tree.run,Term.eval,
      Event.did,Event.width,mask,observe,specFor,outgoing,publications,sent,spec,Spec.good]
    exact ⟨_,_,⟨rfl,rfl⟩,by simp⟩
  · intro k
    simp (config := {maxSteps := 500000}) [submitEnv,startEnv,proposal,Tree.run,Term.eval,
      Event.did,Event.width,mask,Queue,Copied,outgoing,publications,specFor,spec]
    all_goals grind
