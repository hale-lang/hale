  generalize ha : senderEntry = actual
  have formed := ha.symm
  clear ha
  conv at formed => rhs; cbv
  subst actual
  constructor
  · as_aux_lemma =>
      intro e
      simp (config := {maxSteps := 500000}) [Tree.run,Term.eval,submission,
        Event.did,Event.width,mask,observe,specFor,outgoing,publications,spec,Spec.good,BitVec.add_assoc]
      refine ⟨_,_,⟨rfl,rfl⟩,?_⟩
      simp [Packet,sent,spec,Spec.good,initialized,recordAt,readRow,indexAt,Layout.words,BitVec.add_assoc]
      all_goals grind
  · intro k inputs
    simp (config := {maxSteps := 500000}) [submitEnv,arguments,startEnv,proposal,Tree.run,Term.eval,
      Event.did,Event.width,mask,Queue,Copied,outgoing,publications,specFor,spec,recordAt,
      readRow,indexAt,Input.row,Input.atOffset,Layout.words,extraWords,List.range_succ]
    all_goals grind
