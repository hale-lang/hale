import HaleCore

namespace HaleClosure
open HaleCore

-- A selected edge from a root or member must land in the certificate
-- itself. A destination that is only a root would satisfy sliceOk but
-- would not establish closedFrom.
private def included (v : Via) (avoid roots S : List Fn) (e : Edge) :=
  !((roots.contains e.src || S.contains e.src) && v.selects e.kind && !avoid.contains e.dst)
  || S.contains e.dst

private theorem closed (m : Model) (v : Via) (avoid roots S : List Fn)
    (h : m.edges.all (included v avoid roots S) = true) :
    closedFrom m v avoid roots S = true := by
  rw [List.all_eq_true] at h
  have step (a : Fn) (ha : a ∈ roots ∨ a ∈ S) (b : Fn) (hb : b ∈ stepTargets m v avoid a) :
      S.contains b = true := by
    obtain ⟨e, he, hv, rfl, rfl, hav⟩ := mem_stepTargets.mp hb
    have src : (roots.contains e.src || S.contains e.src) = true := by simpa using ha
    simpa only [included, src, hv, show avoid.contains e.dst = false by simpa using hav,
      Bool.not_false, Bool.true_and, Bool.not_true, Bool.false_or] using h e he
  simp only [closedFrom, Bool.and_eq_true, List.all_eq_true]
  exact ⟨fun a ha => step a (.inl ha), fun a ha => step a (.inr ha)⟩

-- Destructure the check while the model is abstract. Unifying a Boolean
-- conjunction against a concrete check would unfold the full closure.
private theorem group (m : Model) (s d : Group) (v : Via) (av : List Fn)
    (during : Option Phase) (S : List Fn)
    (h : closedFrom m v av (m.reachRoots s during av) S = true)
    (dest : (m.groupFns d).all (fun b =>
      !(m.reachRoots s during av).contains b && !S.contains b) = true) :
    check (.forbidReaches s d v av during) m (.closure S) = true :=
  (Bool.and_eq_true _ _).mpr ⟨h, dest⟩

private theorem effects (m : Model) (s : Group) (atoms : List Atom) (v : Via)
    (av : List Fn) (during : Option Phase) (S : List Fn)
    (h : closedFrom m v av (m.reachRoots s during av) S = true)
    (dest : (m.reachRoots s during av ++ S).all (fun b => !m.carriesAny b atoms) = true) :
    check (.forbidReachesEffects s atoms v av during) m (.closure S) = true :=
  (Bool.and_eq_true _ _).mpr ⟨h, dest⟩

end HaleClosure
