  generalize h : foldEntry _ _ = t
  have formed := h.symm
  clear h
  conv at formed => rhs; cbv
  have tree := congrArg Fold.tree formed
  have idx := congrArg Fold.index formed
  have allowed := congrArg Fold.allowed formed
  clear formed
  intro m x
  induction x <;> intro p repx depth v run
  all_goals as_aux_lemma =>
    cases depth with
    | zero => simp [Fold.exec] at run
    | succ d =>
      rw [Fold.exec] at run
      obtain ⟨e,reg,ds⟩ := run
      change t.path m (t.exec m d) e v 0 (fun _ => 8) t.tree at ds
      simp only [rep] at repx
      rcases repx with ⟨outer,bound,tag,fields⟩
RANGES
      have full (y : W) : y &&& 18446744073709551615#64 = y := mask_eight y
      simp +ground [mask] at fields BOUNDS tag
      simp +ground [tree,mask,Fold.step,Fold.ret,Fold.branch,Fold.reads,idx,allowed,
        Event.did,Event.width,Test.holds,Term.eval,Rel.test,reg,tag,full,BOUNDS_CSV] at ds
      clear tree
      repeat' (obtain ⟨fact,ds⟩ := ds
               try simp +ground [*,mask,Fold.step,Fold.ret,Fold.branch,Fold.reads,
                 Event.did,Event.width,Test.holds,Term.eval,Rel.test] at ds)
      all_goals simp only [SOURCE] <;> grind only
