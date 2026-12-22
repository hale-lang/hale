/- A frame contains the receiver fields, request and fresh locals.
   Each instruction evaluates its right hand side before overwriting
   the destination. The program counter is the order of the list. -/
namespace HaleIR

structure Put (n : Nat) where
  slot : Fin n
  rhs : Expr n .word

variable {n k : Nat}

def write (p : Put n) (s : Inputs n) : Inputs n :=
  fun i => if i.val = p.slot.val then eval s p.rhs else s i

def runWrites : List (Put n) → Inputs n → Inputs n
  | [], s => s
  | p :: ps, s => runWrites ps (write p s)

def bindWrites : List (Put n) → (Fin n → Expr k .word) → (Fin n → Expr k .word)
  | [], σ => σ
  | p :: ps, σ => bindWrites ps (fun i =>
      if i.val = p.slot.val then subst σ p.rhs else σ i)

/-- A saved value is substituted once, at its definition. Later updates
never resubstitute into its right hand side. -/
theorem runWrites_bind (ps : List (Put n)) (σ : Fin n → Expr k .word) (ρ : Inputs k) :
    runWrites ps (fun i => eval ρ (σ i)) = fun i => eval ρ (bindWrites ps σ i) := by
  induction ps generalizing σ with
  | nil => rfl
  | cons p ps ih =>
    rw [runWrites, bindWrites, ← ih]
    congr 1
    funext i
    simp only [write]
    split <;> simp [eval_subst]

theorem runWrites_append (first second : List (Put n)) (s : Inputs n) :
    runWrites (first ++ second) s = runWrites second (runWrites first s) := by
  induction first generalizing s <;> simp_all [runWrites]

end HaleIR
