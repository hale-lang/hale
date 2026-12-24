  generalize ht : serviceTree = t
  generalize ha : runtime artifactBytes = targets
  have formed := ht.symm
  have alloc := ha.symm
  clear ht ha
  conv at formed => rhs; cbv
  conv at alloc => rhs; cbv
  subst t targets
  intro e m n
  simp (config := {maxSteps := 500000}) [Tree.run,Tree.value,Event.did,Event.width,
    Test.holds,Term.eval,mask_eight]
  repeat' split
  all_goals
    intro live
    have query := live.queries
    simp [truthful] at query
    have parent := live.arena
    simp [Before] at parent
    have inp := live.inputs
    simp [Before,locations,Layout.link,Layout.base] at inp
    simp only [inp.1,inp.2] at live ⊢
    constructor
    case left =>
      simp [Fits,allocated,Layout.words,locations,Layout.base,Layout.link] <;> grind
    case right =>
      have facts := live.observations
        (by simp [Fits,allocated,Layout.words,locations,Layout.base,Layout.link] <;> grind)
        (by simp [allocated] <;> grind)
      clear live
      obtain ⟨fixed,fields,answers,fresh,distinct,input⟩ := facts
      simp [allocated,Layout.words,locations,Layout.base,Layout.link] at fresh distinct input
      simp [Flow,Written,allocated,Layout.words,locations,Layout.base,Layout.link,
        mask_eight,BitVec.add_right_inj] at fields answers
      simp [routed,initialized,Layout.words,Option.or,allocated,view,fixed,locations,Layout.base,Layout.link,PROJECTION,
        *]
      simp [Layout.base,Layout.link,locations,Rel.test,BitVec.slt,mask_eight] at *
      grind (splits := 18) [signedZero]
