  generalize ha : senderEntry = actual
  have formed := ha.symm
  clear ha
  conv at formed => rhs; cbv
  subst actual
  intro e
  simp (config := {maxSteps := 500000}) [Tree.run,Term.eval,
    Event.did,Event.width,mask,observe,specFor,outgoing,publications,sent,spec,Spec.good]
  exact ⟨_,_,⟨rfl,rfl⟩,by simp⟩
