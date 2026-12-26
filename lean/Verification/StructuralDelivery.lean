/- The observed prefix is a property of the final result. Compute
   its own count and terminal even when a later check reports failure.
   No intermediate write to the destination is assumed. -/
namespace HaleIR.Structural.Output

theorem publishPrefix {A : Type} (v : View A) {x y : A} {bits n : Nat}
    (kept : List.IsPrefix (v.words y) (v.words x))
    (inner : ∀ m b off, Fits bits b off n →
      ∃ after, publish v x m bits b off n = some (after, v.span x, v.terminal x) ∧
        Written v x m after bits b off n) :
    ∀ m b off, Fits bits b off n →
      ∃ after, publish v y m bits b off n = some (after, v.span y, v.terminal y) ∧
        Written v y m after bits b off n := by
  intro m b off fit
  obtain ⟨_, ok, _⟩ := inner m b off fit
  unfold publish at ok
  split at ok
  · rename_i accepted
    have size := Nat.le_trans kept.length_le accepted.2.1
    have bound : v.span y ≤ n := (v.length y) ▸ size
    have bytes : Exact (v.words y) := fun w hw => accepted.2.2 w (kept.subset hw)
    refine ⟨_, ?_, written bound fit bytes m⟩
    rw [publish, ite_eq_left ⟨fit, size, bytes⟩, v.length]
  · contradiction

end HaleIR.Structural.Output
