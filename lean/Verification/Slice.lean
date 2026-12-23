import HaleCore

/-! Reassemble a large edge-slice check from independent kernel decisions.
    The final theorem checks all three predicates against HaleCore.sliceOk. -/
namespace HaleSlice
open HaleCore

private theorem split {xs : List Edge} {p : Edge → Bool} (n : Nat)
    (head : (xs.take n).all p = true) (tail : (xs.drop n).all p = true) :
    xs.all p = true := by
  have h := List.all_append (xs := xs.take n) (ys := xs.drop n) (f := p)
  rw [List.take_append_drop, head, tail] at h
  exact h

private theorem append {xs ys : List Edge} {p : Edge → Bool}
    (a : xs.all p = true) (b : ys.all p = true) : (xs ++ ys).all p = true := by
  rw [List.all_append, a, b]
  rfl

private def subset (m : Model) (e : Edge) := m.edges.contains e

private def kept (s : Model) (roots S : List Fn) (e : Edge) :=
  !(roots.contains e.src || S.contains e.src) || s.edges.contains e

private def closed (v : Via) (avoid roots S : List Fn) (e : Edge) :=
  !((roots.contains e.src || S.contains e.src) && v.selects e.kind && !avoid.contains e.dst)
  || (roots.contains e.dst || S.contains e.dst)

private theorem checked {s m : Model} {v : Via} {avoid roots S : List Fn}
    (a : s.edges.all (subset m) = true)
    (b : m.edges.all (kept s roots S) = true)
    (c : m.edges.all (closed v avoid roots S) = true) :
    sliceOk s m v avoid roots S = true := by
  simp only [sliceOk, Bool.and_eq_true]
  exact ⟨⟨a, b⟩, c⟩

end HaleSlice
