/- Execution of the typed expression fragment of the application model.
   Every input is a word, indexed by a position in the signature. Only a
   Boolean expression can guard a branch. The meaning of a recurrence is
   iteration, independent of the compiler's arithmetic normalization. -/
namespace HaleIR
open HaleCore

inductive Ty where
  | word
  | flag

abbrev Ty.denote : Ty → Type
  | .word => BitVec 64
  | .flag => Bool

inductive Expr (n : Nat) : Ty → Type where
  | lit (x : BitVec 64) : Expr n .word
  | arg (i : Fin n) : Expr n .word
  | neg (x : Expr n .word) : Expr n .word
  | add (x y : Expr n .word) : Expr n .word
  | sub (x y : Expr n .word) : Expr n .word
  | mul (x y : Expr n .word) : Expr n .word
  | band (x y : Expr n .word) : Expr n .word
  | bor (x y : Expr n .word) : Expr n .word
  | bxor (x y : Expr n .word) : Expr n .word
  | shl (x : Expr n .word) (amount : Fin 64) : Expr n .word
  | shr (x : Expr n .word) (amount : Fin 64) : Expr n .word
  | choose (p : Expr n .flag) (yes no : Expr n .word) : Expr n .word
  | repeatAdd (count rate initial : Expr n .word) : Expr n .word
  | flag (b : Bool) : Expr n .flag
  | eq (x y : Expr n .word) : Expr n .flag
  | lt (x y : Expr n .word) : Expr n .flag
  | le (x y : Expr n .word) : Expr n .flag
  | negated (p : Expr n .flag) : Expr n .flag
  | both (p q : Expr n .flag) : Expr n .flag
  | either (p q : Expr n .flag) : Expr n .flag

abbrev Inputs (n : Nat) := Fin n → BitVec 64

def eval {n : Nat} (ρ : Inputs n) : {t : Ty} → Expr n t → t.denote
  | _, .lit x => x
  | _, .arg i => ρ i
  | _, .neg x => -(eval ρ x : BitVec 64)
  | _, .add x y => (eval ρ x : BitVec 64) + eval ρ y
  | _, .sub x y => (eval ρ x : BitVec 64) - eval ρ y
  | _, .mul x y => (eval ρ x : BitVec 64) * eval ρ y
  | _, .band x y => (eval ρ x : BitVec 64) &&& eval ρ y
  | _, .bor x y => (eval ρ x : BitVec 64) ||| eval ρ y
  | _, .bxor x y => (eval ρ x : BitVec 64) ^^^ eval ρ y
  | _, .shl x k => (eval ρ x : BitVec 64) <<< k.val
  | _, .shr x k => (eval ρ x : BitVec 64) >>> k.val
  | _, .choose p x y => if (eval ρ p : Bool) then eval ρ x else eval ρ y
  | _, .repeatAdd k x s => HaleControl.repeatAdd (eval ρ k) (eval ρ x) (eval ρ s)
  | _, .flag b => b
  | _, .eq x y => decide ((eval ρ x : BitVec 64) = eval ρ y)
  | _, .lt x y => decide ((eval ρ x : BitVec 64).toInt < (eval ρ y : BitVec 64).toInt)
  | _, .le x y => decide ((eval ρ x : BitVec 64).toInt ≤ (eval ρ y : BitVec 64).toInt)
  | _, .negated p => !(eval ρ p : Bool)
  | _, .both p q => (eval ρ p : Bool) && eval ρ q
  | _, .either p q => (eval ρ p : Bool) || eval ρ q

structure Body (n : Nat) where
  fn : Fn
  code : Expr n .word

/-- The reference defines the allowed result for every input. Membership
is read from the application model, so dropping a member cannot prove the law. -/
def Refines {n : Nat} (m : Model) (g : Group) (spec : Body n) (entries : List (Body n)) : Prop :=
  m.groupFns g ≠ [] ∧ ∀ f ∈ m.groupFns g,
    ∃ e ∈ entries, e.fn = f ∧ ∀ ρ, eval ρ e.code = eval ρ spec.code

/-- Pointwise equality is sufficient here because execution is total and
deterministic. Store and communication observations need separate relations. -/
def Agree {n : Nat} (spec : Body n) : List (Body n) → Prop
  | [] => True
  | e :: es => (∀ ρ, eval ρ e.code = eval ρ spec.code) ∧ Agree spec es

theorem checked {n : Nat} {m : Model} {g : Group} {spec : Body n} {entries : List (Body n)}
    (members : m.groupFns g ≠ [] ∧ entries.map Body.fn = m.groupFns g)
    (ok : Agree spec entries) : Refines m g spec entries := by
  refine ⟨members.1, ?_⟩
  intro f hf
  rw [← members.2] at hf
  obtain ⟨e, he, eq⟩ := List.mem_map.mp hf
  refine ⟨e, he, eq, ?_⟩
  clear members hf
  induction entries with
  | nil => contradiction
  | cons x xs ih =>
    rcases List.mem_cons.mp he with rfl | rest
    · exact ok.1
    · exact ih ok.2 rest

/-- Bind a callee's positional inputs to pure caller expressions. -/
def subst {n k : Nat} (args : Fin n → Expr k .word) : {t : Ty} → Expr n t → Expr k t
  | _, .lit x => .lit x
  | _, .arg i => args i
  | _, .neg x => .neg (subst args x)
  | _, .add x y => .add (subst args x) (subst args y)
  | _, .sub x y => .sub (subst args x) (subst args y)
  | _, .mul x y => .mul (subst args x) (subst args y)
  | _, .band x y => .band (subst args x) (subst args y)
  | _, .bor x y => .bor (subst args x) (subst args y)
  | _, .bxor x y => .bxor (subst args x) (subst args y)
  | _, .shl x k => .shl (subst args x) k
  | _, .shr x k => .shr (subst args x) k
  | _, .choose p x y => .choose (subst args p) (subst args x) (subst args y)
  | _, .repeatAdd c x s => .repeatAdd (subst args c) (subst args x) (subst args s)
  | _, .flag b => .flag b
  | _, .eq x y => .eq (subst args x) (subst args y)
  | _, .lt x y => .lt (subst args x) (subst args y)
  | _, .le x y => .le (subst args x) (subst args y)
  | _, .negated p => .negated (subst args p)
  | _, .both p q => .both (subst args p) (subst args q)
  | _, .either p q => .either (subst args p) (subst args q)

/-- Substitution in the typed model preserves the result of evaluating
the actual arguments first. No statement about effectful calls follows. -/
theorem eval_subst {n k : Nat} {t : Ty} (args : Fin n → Expr k .word)
    (ρ : Inputs k) (body : Expr n t) :
    eval ρ (subst args body) = eval (fun i => eval ρ (args i)) body := by
  induction body <;> simp_all only [subst, eval]

/-- A proved refinement can be used at any pure call site of a member. -/
theorem Refines.at_call {n k : Nat} {m : Model} {g : Group} {spec : Body n}
    {entries : List (Body n)} (h : Refines m g spec entries) {f : Fn}
    (hf : f ∈ m.groupFns g) (args : Fin n → Expr k .word) :
    ∃ e ∈ entries, e.fn = f ∧ ∀ ρ, eval ρ (subst args e.code) = eval ρ (subst args spec.code) := by
  obtain ⟨e, he, eq, agree⟩ := h.2 f hf
  exact ⟨e, he, eq, fun ρ => by rw [eval_subst, eval_subst, agree]⟩

end HaleIR
