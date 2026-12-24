  generalize ht : serviceTree = t
  generalize ha : runtime artifactBytes = targets
  have formed := ht.symm
  have configured := ha.symm
  clear ht ha
  conv at formed => rhs; cbv
  conv at configured => rhs; cbv
  subst t targets
  intro e m n
  simp (config := {maxSteps := 500000}) [Tree.run,Tree.value,Event.did,Event.width,Test.holds,Term.eval,mask_eight]
  repeat' split
  all_goals
    intro live
    have query := live.queries
    simp [truthful] at query
    have inp := live.inputs
    simp [Before,locations,Layout.link,Layout.base] at inp
    try simp only [inp.1,inp.2] at live ⊢
    constructor
    case left =>
      simp [Scalar.Writes,Layout.words,locations,Layout.base,Layout.link] <;> grind
    case right =>
      obtain ⟨fixed,fields⟩ := live.fields
        (by simp [Scalar.Writes,Layout.words,locations,Layout.base,Layout.link] <;> grind)
      clear live
      simp [Flow,Layout.words,locations,Layout.base,Layout.link,mask_eight,BitVec.add_right_inj] at fields
      simp [routed,Option.or,initialized,Layout.words,view,fixed,locations,Layout.base,Layout.link,PROJECTION, *]
      try simp [Layout.base,Layout.link,locations,Rel.test,BitVec.slt,mask_eight] at *
      all_goals grind (splits := 18) [signedZero]
