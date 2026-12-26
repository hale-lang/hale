/- A lossless byte representation of a returned constructor image.
The terminal and all its fields stay in the original representation. -/
namespace HaleIR.Structural.Output

theorem imageFromBytes {A I : Type} (v : View A) (x : A) (image : A → I)
    (cons : BitVec 64 → I → I)
    (step : ∀ w y, image (v.cons w y) = cons w (image y))
    (fit : Exact (v.words x)) :
    ((v.words x).map (fun w => BitVec.ofNat 8 w.toNat)).foldr
      (fun b t => cons (BitVec.ofNat 64 b.toNat) t) (image (v.terminal x)) = image x := by
  have keep (xs : List (BitVec 64)) (h : Exact xs) :
      (xs.map (fun w => BitVec.ofNat 8 w.toNat)).foldr
        (fun b t => cons (BitVec.ofNat 64 b.toNat) t) (image (v.terminal x)) =
      image (xs.foldr v.cons (v.terminal x)) := by
    induction xs with
    | nil => rfl
    | cons w rest ih =>
      have low : (BitVec.ofNat 8 w.toNat).toNat = w.toNat := by
        exact Nat.mod_eq_of_lt (headExact h)
      rw [List.map_cons, List.foldr_cons, List.foldr_cons, step, ih (tailExact h)]
      simp only [low]
      congr 1
      exact BitVec.eq_of_toNat_eq (Nat.mod_eq_of_lt w.isLt)
  rw [keep _ fit, v.recover]

end HaleIR.Structural.Output
