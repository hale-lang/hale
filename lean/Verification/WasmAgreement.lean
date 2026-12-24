-- Normalise the typed guard before it becomes a Boolean decision.
-- Its arms may themselves be large tables.
namespace HaleWasm
open HaleIR
variable {n : Nat} (ρ : Inputs n) (a b x y : Expr n .word)
theorem choose_eq :
    eval ρ (.choose (.eq a b) x y) =
      if (eval ρ a : BitVec 64) = eval ρ b then eval ρ x else eval ρ y := by
  simp [eval]
theorem choose_lt :
    eval ρ (.choose (.lt a b) x y) =
      if (eval ρ a : BitVec 64).toInt < (eval ρ b : BitVec 64).toInt then eval ρ x else eval ρ y := by
  simp [eval]
theorem choose_le :
    eval ρ (.choose (.le a b) x y) =
      if (eval ρ a : BitVec 64).toInt ≤ (eval ρ b : BitVec 64).toInt then eval ρ x else eval ρ y := by
  simp [eval]
theorem choose_ne :
    eval ρ (.choose (.negated (.eq a b)) x y) =
      if (eval ρ a : BitVec 64) ≠ eval ρ b then eval ρ x else eval ρ y := by
  simp [eval, ne_eq]
end HaleWasm

namespace HaleWasm
open HaleIR

-- A variable mask may depend on a small field of one argument but
-- select an arbitrary number of bits of another. Compare the operations
-- by congruence and discharge bounded subexpressions with Finite.agree.
-- Once the shared comparison can decide, its result is final.
private def parts {n : Nat} : Nat → Expr n .word → Expr n .word → Bool
  | 0, x, y => Finite.agree x y
  | k+1, x, y =>
    if Finite.settles x y then Finite.agree x y else
    match x,y with
    | .arg i,.arg j => i == j
    | .add a b,.add c d | .band a b,.band c d =>
      (parts k a c && parts k b d) || (parts k a d && parts k b c)
    | .choose p a b,.choose q c d =>
      Finite.agree (.choose p (.lit 1) (.lit 0)) (.choose q (.lit 1) (.lit 0)) &&
      parts k a c && parts k b d
    | _,_ => false

private theorem parts_sound {n : Nat} (ρ : Inputs n) (k : Nat) (x y : Expr n .word)
    (h : parts k x y = true) : eval ρ x = eval ρ y := by
  induction k generalizing x y with
  | zero => exact Finite.agree_sound h ρ
  | succ k ih =>
    simp only [parts] at h
    split at h
    · exact Finite.agree_sound h ρ
    split at h
    · simp only [beq_iff_eq] at h
      rw [h]
    · simp only [Bool.or_eq_true, Bool.and_eq_true] at h
      rcases h with ⟨u,v⟩ | ⟨u,v⟩ <;>
        simp only [eval, ih _ _ u, ih _ _ v, BitVec.add_comm]
    · simp only [Bool.or_eq_true, Bool.and_eq_true] at h
      rcases h with ⟨u,v⟩ | ⟨u,v⟩ <;>
        simp only [eval, ih _ _ u, ih _ _ v, BitVec.and_comm]
    · rename_i p a b q c d _
      simp only [Bool.and_eq_true] at h
      have eq := Finite.agree_sound h.1.1 ρ
      simp only [eval] at eq
      simp only [eval, ih _ _ h.1.2, ih _ _ h.2]
      cases hp : (eval ρ p : Bool) <;> cases hq : (eval ρ q : Bool) <;>
        simp [hp,hq] at eq ⊢
    · contradiction

-- A package can also open HaleCommand and use its agrees on results.
def wordAgrees {n : Nat} (code : Option HaleWord.Expr) (body : Expr n .word) : Bool :=
  match code.bind (HaleWord.Expr.model n) with
  | some e => parts 8 e body
  | none => false

theorem agrees_run {n : Nat} {code : Option HaleWord.Expr} {body : Expr n .word}
    (h : wordAgrees code body = true) (ρ : Inputs n) :
    HaleWord.run code (List.ofFn ρ) = some (eval ρ body) := by
  cases code with
  | none => contradiction
  | some x =>
    cases e : x.model n with
    | none => simp [wordAgrees,e] at h
    | some y =>
      simp only [wordAgrees,Option.bind,e] at h
      show x.eval (List.ofFn ρ) = _
      rw [HaleWord.Expr.eval_model ρ x y e, parts_sound ρ 8 y body h]

end HaleWasm
