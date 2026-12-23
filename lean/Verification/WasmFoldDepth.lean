  generalize h : foldEntry _ _ = t
  have formed := h.symm
  clear h
  conv at formed => rhs; cbv
  have tree := congrArg Fold.tree formed
  have idx := congrArg Fold.index formed
  have allowed := congrArg Fold.allowed formed
  clear formed
  intro m x
  induction x <;> intro p repx depth budget
  all_goals as_aux_lemma =>
    cases depth with
    | zero => omega
    | succ d =>
      rw [Fold.bounded]
      intro e reg
      change t.safe m (t.bounded m d) e 0 (fun _ => 8) t.tree
      simp only [rep] at repx
      rcases repx with ⟨outer,bound,tag,fields⟩
      simp only [cost] at budget
RANGES
      simp +ground [mask] at fields BOUNDS tag
      simp +ground [tree,mask,Fold.inspect,Fold.done,Fold.choose,idx,allowed,
        Event.did,Event.width,Test.holds,Term.eval,Rel.test,reg,tag,BOUNDS_CSV]
      all_goals
        clear tree
        repeat' (intro obs
                 try simp +ground [*,mask,Fold.inspect,Fold.done,Fold.choose,
                   Event.did,Event.width,Test.holds,Term.eval,Rel.test])
        all_goals grind only
