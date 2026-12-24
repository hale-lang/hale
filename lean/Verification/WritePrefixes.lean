/- A typed store is either a change at a visible boundary or a private
   assignment. The observation can keep the old receiver on rejection.
   Each matching table update must preserve the same reachable states. -/
namespace HaleIR

variable {n : Nat} {S : Type}

def Covers (reachable : S → Prop) (view : Inputs n → S) :
    List (Put n) → Inputs n → List (S → S) → Prop
  | [], _, [] => True
  | w :: ws, t, f :: fs =>
      view (write w t) = f (view t) ∧
      (∀ x, reachable x → reachable (f x)) ∧
      Covers reachable view ws (write w t) fs
  | _, _, _ => False

theorem Covers.prefix {reachable : S → Prop} {view : Inputs n → S}
    {writes : List (Put n)} {t : Inputs n} {steps : List (S → S)}
    (covered : Covers reachable view writes t steps)
    (start : reachable (view t)) (i : Nat) :
    reachable (view (runWrites (writes.take i) t)) := by
  induction writes generalizing t steps i with
  | nil => cases i <;> exact start
  | cons w ws ih =>
    cases steps with
    | nil => contradiction
    | cons f fs =>
      obtain ⟨eq, closed, rest⟩ := covered
      cases i with
      | zero => exact start
      | succ i =>
        have next : reachable (view (write w t)) := eq.symm ▸ closed _ start
        exact ih rest next i

end HaleIR
