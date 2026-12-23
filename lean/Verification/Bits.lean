/- Verification of bitwise observations. A wire identifies one bit of
   an input or a Boolean circuit on such bits. The certificate compares
   all 64 outputs. It does not sample input values. -/
namespace HaleIR.Bits

variable {n : Nat}

inductive Wire (n : Nat) where
  | fixed (b : Bool)
  | input (i : Fin n) (k : Nat)
  | andGate (a b : Wire n)
  | orGate (a b : Wire n)
  | xorGate (a b : Wire n)
  deriving DecidableEq

open Wire

def read (ρ : Inputs n) : Wire n → Bool
  | .fixed b => b
  | .input i k => (ρ i).getLsbD k
  | .andGate a b => read ρ a && read ρ b
  | .orGate a b => read ρ a || read ρ b
  | .xorGate a b => read ρ a ^^ read ρ b

def meet : Wire n → Wire n → Wire n
  | .fixed false, _ | _, .fixed false => .fixed false
  | .fixed true, x | x, .fixed true => x
  | a, b => .andGate a b

def join : Wire n → Wire n → Wire n
  | .fixed true, _ | _, .fixed true => .fixed true
  | .fixed false, x | x, .fixed false => x
  | a, b => .orGate a b

def parity (a b : Wire n) : Wire n :=
  if a = b then .fixed false else
  match a, b with
  | .fixed false, x | x, .fixed false => x
  | x, y => .xorGate x y

@[simp] theorem read_meet (ρ : Inputs n) (a b : Wire n) :
    read ρ (meet a b) = (read ρ a && read ρ b) := by
  unfold meet
  split <;> simp [read]

@[simp] theorem read_join (ρ : Inputs n) (a b : Wire n) :
    read ρ (join a b) = (read ρ a || read ρ b) := by
  unfold join
  split <;> simp [read]

@[simp] theorem read_parity (ρ : Inputs n) (a b : Wire n) :
    read ρ (parity a b) = (read ρ a ^^ read ρ b) := by
  unfold parity
  split
  · subst b; simp [read]
  · split <;> simp [read]

def accepts : {t : Ty} → Expr n t → Bool
  | _, .lit _ | _, .arg _ => true
  | _, .band x y | _, .bor x y | _, .bxor x y => accepts x && accepts y
  | _, .shl x _ | _, .shr x _ => accepts x
  | _, _ => false

def route : {t : Ty} → Expr n t → Nat → Wire n
  | _, .lit x, i => .fixed (x.getLsbD i)
  | _, .arg x, i => if i < 64 then .input x i else .fixed false
  | _, .band x y, i => meet (route x i) (route y i)
  | _, .bor x y, i => join (route x i) (route y i)
  | _, .bxor x y, i => parity (route x i) (route y i)
  | _, .shl x k, i => if i < 64 && !(decide (i < k.val)) then route x (i - k.val) else .fixed false
  | _, .shr x k, i => route x (k.val + i)
  | _, _, _ => .fixed false

def bit : {t : Ty} → t.denote → Nat → Bool
  | .word, w, i => (w : BitVec 64).getLsbD i
  | .flag, b, _ => b

theorem read_route (ρ : Inputs n) {t : Ty} (e : Expr n t) (h : accepts e = true) (i : Nat) :
    read ρ (route e i) = bit (t := t) (eval ρ e) i := by
  induction e generalizing i <;> simp [accepts] at h
  case lit => rfl
  case arg x =>
    simp only [route, bit, eval]
    split
    · rfl
    · exact (BitVec.getLsbD_of_ge _ _ (by omega)).symm
  case band x y hx hy => simp [route, bit, eval, hx h.1, hy h.2]
  case bor x y hx hy => simp [route, bit, eval, hx h.1, hy h.2]
  case bxor x y hx hy => simp [route, bit, eval, hx h.1, hy h.2]
  case shl x k hx =>
    simp only [route, bit, eval, BitVec.getLsbD_shiftLeft]
    split <;> simp_all [bit, read] <;> grind
  case shr x k hx =>
    simpa [route, bit, eval, BitVec.getLsbD_ushiftRight] using hx h (k.val + i)

def agrees (x y : Expr n .word) : Bool :=
  accepts x && accepts y && (List.range 64).all fun i => decide (route x i = route y i)

theorem checked {x y : Expr n .word} (h : agrees x y = true) (ρ : Inputs n) :
    eval ρ x = eval ρ y := by
  simp only [agrees, Bool.and_eq_true, List.all_eq_true, List.mem_range, decide_eq_true_eq] at h
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  exact (read_route ρ x h.1.1 i).symm.trans
    ((congrArg (read ρ) (h.2 i hi)).trans (read_route ρ y h.1.2 i))

-- A single inverted output bit proves a guard false on every input.
def separates (x y : Expr n .word) (i : Nat) : Bool :=
  accepts x && accepts y &&
    (decide (route x i = parity (route y i) (.fixed true)) ||
     decide (route y i = parity (route x i) (.fixed true)))

theorem different {x y : Expr n .word} (i : Nat) (h : separates x y i = true)
    (ρ : Inputs n) : eval ρ x ≠ eval ρ y := by
  simp only [separates, Bool.and_eq_true, Bool.or_eq_true, decide_eq_true_eq] at h
  intro eq
  rcases h with ⟨⟨hx, hy⟩, h | h⟩ <;>
    have bad := congrArg (read ρ) h <;>
    rw [read_parity, read_route ρ x hx, read_route ρ y hy, eq] at bad <;>
    simp [read] at bad


-- A masked expression defines a finite range regardless of the size
-- and number of its arguments. The comparison table may cover a strict
-- superset of that range. No unmasked input can occur in its bodies.
def table (x y : Expr 1 .word) (count : Nat) : Bool :=
  (List.range count).all fun i =>
    decide (eval (fun _ => BitVec.ofNat 64 i) x = eval (fun _ => BitVec.ofNat 64 i) y)

theorem masked (source : Expr n .word) (m : BitVec 64) (x y : Expr 1 .word)
    (ok : table x y (m.toNat+1) = true) (ρ : Inputs n) :
    eval ρ (subst (fun _ => Expr.band source (.lit m)) x) =
    eval ρ (subst (fun _ => Expr.band source (.lit m)) y) := by
  rw [eval_subst, eval_subst]
  simp only [table, List.all_eq_true, List.mem_range, decide_eq_true_eq] at ok
  let v := (eval ρ source : BitVec 64) &&& m
  have h : v.toNat < m.toNat + 1 := by
    unfold v
    rw [BitVec.toNat_and]
    exact Nat.lt_succ_of_le Nat.and_le_right
  have claim := ok v.toNat h
  rw [BitVec.ofNat_toNat, BitVec.setWidth_eq] at claim
  exact claim

-- Preserve the branches exactly, including their orientation. Unfolding
-- the whole evaluator here would also simplify arithmetic under guards.
namespace Choice
variable {n : Nat} (ρ : Inputs n) (x y a b : Expr n .word)
theorem if_eq : eval ρ (.choose (.eq x y) a b) =
    (if (eval ρ x : BitVec 64) = eval ρ y then eval ρ a else eval ρ b) := by
  simp [eval]

theorem if_ne : eval ρ (.choose (.negated (.eq x y)) a b) =
    (if (eval ρ x : BitVec 64) ≠ eval ρ y then eval ρ a else eval ρ b) := by
  simp [eval]

theorem if_lt : eval ρ (.choose (.lt x y) a b) =
    (if (eval ρ x : BitVec 64).toInt < (eval ρ y : BitVec 64).toInt then eval ρ a else eval ρ b) := by
  simp [eval]

theorem if_le : eval ρ (.choose (.le x y) a b) =
    (if (eval ρ x : BitVec 64).toInt ≤ (eval ρ y : BitVec 64).toInt then eval ρ a else eval ρ b) := by
  simp [eval]

end Choice

end HaleIR.Bits
