/- A linked entry's decoded expression against the typed model, bit by
   bit. A reader gives what an entry returns as a `HaleWord.Expr`. Where
   that expression is built from inputs, literals, and, or, exclusive
   or and shifts, it is also an expression of the model's own typed
   language, and the model's comparison of two such expressions on
   their 64 output wires decides whether the entry computes a given
   body. The wires are the model's own (`HaleIR.Bits.route`). Its own
   comparison takes two wires for the same only where they are the same
   term, which compiled code is not, so two wires are compared here as
   functions of the input bits they mention. -/
namespace HaleIR.Bits

variable {n : Nat}

/-! Two wires that are the same function of the input bits need not be
the same term: a compiler turns `x ^^^ 1` into `1 ^^^ x` and reorders
what it ors together. `same` compares two wires as functions, on every
assignment of the input bits either mentions. -/

/-- An input bit: the input and the position. -/
abbrev Var (n : Nat) := Fin n × Nat

/-- The input bits a wire mentions, with repeats. -/
def vars : Wire n → List (Var n)
  | .fixed _ => []
  | .input i k => [(i, k)]
  | .andGate a b | .orGate a b | .xorGate a b => vars a ++ vars b

/-- A wire under an assignment of the input bits. -/
def under (σ : Var n → Bool) : Wire n → Bool
  | .fixed b => b
  | .input i k => σ (i, k)
  | .andGate a b => under σ a && under σ b
  | .orGate a b => under σ a || under σ b
  | .xorGate a b => under σ a ^^ under σ b

theorem read_under (ρ : Inputs n) (w : Wire n) :
    read ρ w = under (fun v => (ρ v.1).getLsbD v.2) w := by
  induction w with
  | fixed b => rfl
  | input i k => rfl
  | andGate a b ha hb => simp [read, under, ha, hb]
  | orGate a b ha hb => simp [read, under, ha, hb]
  | xorGate a b ha hb => simp [read, under, ha, hb]

/-- A wire reads alike under two assignments that give its own input
    bits alike. -/
theorem under_congr {σ τ : Var n → Bool} (w : Wire n) (h : ∀ v ∈ vars w, σ v = τ v) :
    under σ w = under τ w := by
  induction w with
  | fixed b => rfl
  | input i k => exact h (i, k) (by simp [vars])
  | andGate a b ha hb =>
    simp only [under]
    rw [ha fun v hv => h v (by simp [vars, hv]), hb fun v hv => h v (by simp [vars, hv])]
  | orGate a b ha hb =>
    simp only [under]
    rw [ha fun v hv => h v (by simp [vars, hv]), hb fun v hv => h v (by simp [vars, hv])]
  | xorGate a b ha hb =>
    simp only [under]
    rw [ha fun v hv => h v (by simp [vars, hv]), hb fun v hv => h v (by simp [vars, hv])]

/-- The assignment numbered `m` of the input bits in `L`: an input bit
    has the bit of `m` at its first place in `L`. -/
def assign (L : List (Var n)) (m : Nat) (v : Var n) : Bool := m.testBit (L.idxOf v)

/-- The number of the assignment that gives the bits of `L` as `σ` does. -/
def number (σ : Var n → Bool) : List (Var n) → Nat
  | [] => 0
  | v :: vs => (if σ v then 1 else 0) + 2 * number σ vs

theorem number_lt (σ : Var n → Bool) (L : List (Var n)) : number σ L < 2 ^ L.length := by
  induction L with
  | nil => simp [number]
  | cons v vs ih =>
    simp only [number, List.length_cons, Nat.pow_succ]
    split <;> omega

theorem testBit_number (σ : Var n → Bool) :
    ∀ (L : List (Var n)) (j : Nat) (h : j < L.length), (number σ L).testBit j = σ L[j] := by
  intro L
  induction L with
  | nil => intro j h; simp at h
  | cons v vs ih =>
    intro j h
    cases j with
    | zero =>
      simp only [number, List.getElem_cons_zero, Nat.testBit_zero]
      split <;> simp_all <;> omega
    | succ j =>
      have lt : j < vs.length := by simpa using h
      simp only [number, List.getElem_cons_succ, Nat.testBit_succ]
      rw [← ih j lt]
      congr 1
      split <;> omega

theorem assign_number (σ : Var n → Bool) (L : List (Var n)) (v : Var n) (h : v ∈ L) :
    assign L (number σ L) v = σ v := by
  unfold assign
  have lt : L.idxOf v < L.length := List.idxOf_lt_length_of_mem h
  rw [testBit_number σ L _ lt, List.getElem_idxOf lt]

/-- Whether the comparison of two wires is carried out: they mention
    at most twelve input bits between them, repeats counted. -/
def decides (a b : Wire n) : Bool := decide ((vars a ++ vars b).length ≤ 12)

/-- Whether two wires read alike under every assignment of the input
    bits they mention. A pair the comparison is not carried out for
    counts as different. -/
def same (a b : Wire n) : Bool :=
  let L := vars a ++ vars b
  decides a b &&
    (List.range (2 ^ L.length)).all fun m => under (assign L m) a == under (assign L m) b

theorem same_sound {a b : Wire n} (h : same a b = true) (σ : Var n → Bool) :
    under σ a = under σ b := by
  simp only [same, decides, Bool.and_eq_true, List.all_eq_true, List.mem_range, beq_iff_eq] at h
  have at_m := h.2 (number σ (vars a ++ vars b)) (number_lt σ _)
  rw [under_congr (τ := assign (vars a ++ vars b) (number σ (vars a ++ vars b))) a
        fun v hv => (assign_number σ _ v (by simp [hv])).symm,
      under_congr (τ := assign (vars a ++ vars b) (number σ (vars a ++ vars b))) b
        fun v hv => (assign_number σ _ v (by simp [hv])).symm]
  exact at_m

/-- Whether two expressions of the bit fragment agree on all 64 output
    wires, each pair compared as functions of the input bits. -/
def alike (x y : Expr n .word) : Bool :=
  accepts x && accepts y && (List.range 64).all fun i => same (route x i) (route y i)

theorem alike_sound {x y : Expr n .word} (h : alike x y = true) (ρ : Inputs n) :
    eval ρ x = eval ρ y := by
  simp only [alike, Bool.and_eq_true, List.all_eq_true, List.mem_range] at h
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  have wires := same_sound (h.2 i hi) (fun v => (ρ v.1).getLsbD v.2)
  rw [← read_under, ← read_under] at wires
  exact (read_route ρ x h.1.1 i).symm.trans (wires.trans (read_route ρ y h.1.2 i))

end HaleIR.Bits

namespace HaleWord
open HaleIR

/-- The decoded expression in the model's typed language: an input
    below `n`, a literal, and, or, exclusive or, and a shift by less
    than 64. Anything else has no translation. -/
def Expr.toIR (n : Nat) : Expr → Option (HaleIR.Expr n .word)
  | .input i => if h : i < n then some (.arg ⟨i, h⟩) else none
  | .lit w => some (.lit w)
  | .band x y => do return .band (← x.toIR n) (← y.toIR n)
  | .bor x y => do return .bor (← x.toIR n) (← y.toIR n)
  | .bxor x y => do return .bxor (← x.toIR n) (← y.toIR n)
  | .shl x k => if h : k < 64 then (x.toIR n).map (.shl · ⟨k, h⟩) else none
  | .shr x k => if h : k < 64 then (x.toIR n).map (.shr · ⟨k, h⟩) else none
  | .mul x (.lit w) =>
    -- A reader writes a left shift as a product with a power of two.
    if h : w.toNat.log2 < 64 ∧ w = BitVec.twoPow 64 w.toNat.log2 then
      (x.toIR n).map (.shl · ⟨w.toNat.log2, h.1⟩)
    else none
  | _ => none

/-- The translation evaluates as the expression it came from, on the
    inputs in order. -/
theorem Expr.eval_toIR {n : Nat} (ρ : Inputs n) :
    ∀ (e : Expr) (ir : HaleIR.Expr n .word), e.toIR n = some ir →
      e.eval (List.ofFn ρ) = some (HaleIR.eval ρ ir) := by
  intro e
  induction e with
  | input i =>
    intro ir h
    simp only [Expr.toIR] at h
    split at h
    · rename_i lt
      cases h
      simp [Expr.eval, HaleIR.eval, List.getD, lt]
    · cases h
  | lit w => intro ir h; cases h; rfl
  | band x y hx hy | bor x y hx hy | bxor x y hx hy =>
    intro ir h
    simp only [Expr.toIR, bind, Option.bind, pure] at h
    cases a : x.toIR n with
    | none => simp [a] at h
    | some p =>
      cases b : y.toIR n with
      | none => simp [a, b] at h
      | some q =>
        simp only [a, b, Option.some.injEq] at h
        subst h
        simp [Expr.eval, HaleIR.eval, hx p a, hy q b]
  | shl x k hx | shr x k hx =>
    intro ir h
    simp only [Expr.toIR] at h
    split at h
    · cases a : x.toIR n with
      | none => simp [a] at h
      | some p =>
        simp only [a, Option.map_some, Option.some.injEq] at h
        subst h
        simp [Expr.eval, HaleIR.eval, hx p a]
    · cases h
  | mul x y hx _ =>
    intro ir h
    cases y with
    | lit w =>
      simp only [Expr.toIR] at h
      split at h
      · rename_i pow
        cases a : x.toIR n with
        | none => simp [a] at h
        | some p =>
          simp only [a, Option.map_some, Option.some.injEq] at h
          subst h
          simp only [Expr.eval, HaleIR.eval, hx p a, bind, Option.bind, pure]
          rw [BitVec.shiftLeft_eq_mul_twoPow, ← pow.2]
      · cases h
    | _ => simp [Expr.toIR] at h
  | clip _ _ | pick _ _ _ _ _ _ _ _ _ | add _ _ _ _ | sub _ _ _ _ | host =>
    intro ir h; cases h

/-- Whether a linked entry's expression and a body of the model agree
    on all 64 output wires. False where the entry was refused or its
    expression is outside the bit fragment. -/
def bitsAgree {n : Nat} (code : Option Expr) (body : HaleIR.Expr n .word) : Bool :=
  match code with
  | some e => match e.toIR n with
    | some ir => Bits.alike ir body
    | none => false
  | none => false

/-- Whether the comparison of wires says nothing of an entry and a
    body: the entry was refused, its expression or the body is outside
    the bit fragment, or some output wire mentions more input bits than
    the comparison is carried out for. Everywhere else the comparison
    decides, and an entry it takes for different is given no other
    proof. -/
def undecided {n : Nat} (code : Option Expr) (body : HaleIR.Expr n .word) : Bool :=
  match code with
  | some e => match e.toIR n with
    | some ir => !(Bits.accepts ir && Bits.accepts body &&
        (List.range 64).all fun i => Bits.decides (Bits.route ir i) (Bits.route body i))
    | none => true
  | none => true

/-- An entry that agrees with a body on every wire computes that body:
    on every input it returns the word the model's evaluator gives. -/
theorem bits_agree {n : Nat} {code : Option Expr} {body : HaleIR.Expr n .word}
    (h : bitsAgree code body = true) (ρ : Inputs n) :
    run code (List.ofFn ρ) = some (HaleIR.eval ρ body) := by
  unfold bitsAgree at h
  split at h
  · rename_i e
    split at h
    · rename_i ir t
      simp only [run, Option.bind]
      rw [Expr.eval_toIR ρ e ir t, Bits.alike_sound h ρ]
    · cases h
  · cases h

end HaleWord
