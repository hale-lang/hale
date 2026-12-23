  generalize ha : senderEntry = actual
  have formed := ha.symm
  clear ha
  conv at formed => rhs; cbv
  subst actual
  refine withSubmission ?_ ?_ ?_
  · as_aux_lemma =>
      intro e
      simp (config := {maxSteps := 500000}) [Tree.run,Term.eval,submission,
        Event.did,Event.width,mask,observe,specFor,outgoing,publications,spec,Spec.good,BitVec.add_assoc]
      refine ⟨_,_,⟨rfl,rfl⟩,?_⟩
      simp [Packet,sent,spec,Spec.good,initialized,recordAt,readRow,indexAt,Layout.words,BitVec.add_assoc]
      all_goals grind
  · as_aux_lemma =>
      intro k inputs
      simp (config := {maxSteps := 500000}) [submitEnv,arguments,startEnv,Tree.run,Term.eval,
        Event.did,Event.width,mask,Queue]
      all_goals grind
  · as_aux_lemma =>
      intro k inputs
      simp [Input.row,Input.atOffset,Layout.words,extraWords,arguments,List.range_succ]
      all_goals grind
