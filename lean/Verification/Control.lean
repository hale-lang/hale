/- The control projection of an expression. A leaf, unary operation or
   binary operation costs one abstract step after its operands. No claim
   about elapsed time or machine instructions follows from this count. -/
namespace HaleControl

inductive Flow where
  | atom
  | unary (x : Flow)
  | binary (x y : Flow)
  | branch (guard yes no : Flow)
  | range (count body : Flow)
  | wait
  | loop

def steps : Flow → Option Nat
  | .atom => some 1
  | .unary x => do return 1 + (← steps x)
  | .binary x y => do return 1 + (← steps x) + (← steps y)
  | .branch g x y => do return 1 + (← steps g) + max (← steps x) (← steps y)
  -- For value-dependent ranges we need a finite upper bound only.
  -- Source timing claims still require a straight-line projection.
  | .range n x => do return 1 + (← steps n) + 2^63 * (1 + (← steps x))
  | .wait | .loop => none

def mayWait : Flow → Bool
  | .atom | .loop => false
  | .unary x => mayWait x
  | .range x y | .binary x y => mayWait x || mayWait y
  | .branch g x y => mayWait g || mayWait x || mayWait y
  | .wait => true

/-- A tape supplies arbitrary results of branch guards. A proof
    quantifying over two tapes hides even secret-dependent choices. -/
def observe : Flow → (Nat → Bool) → List Nat
  | .atom, _ => [0]
  | .wait, _ => [1]
  | .loop, _ => [2]
  | .range n x, a => observe n a ++ [7, if a 0 then 8 else 9] ++ observe x a
  | .unary x, a => 3 :: observe x a
  | .binary x y, a => 4 :: observe x a ++ observe y a
  | .branch g x y, a =>
    observe g a ++ if a 0 then 5 :: observe x (fun n => a (n+1))
    else 6 :: observe y (fun n => a (n+1))

end HaleControl

namespace HaleControl
abbrev W := BitVec 64
def decrease (guard : W → Prop) (next : W → W) (y x : W) := guard x ∧ y = next x

/-- A signed lower bound sufficient for subtraction without wrap. -/
theorem countdown {guard : W → Prop} {k : W}
    (pos : 0 < k.toInt) (enough : ∀ x, guard x → k.toInt ≤ x.toInt) :
    WellFounded (decrease guard (fun x => x - k)) := by
  apply Subrelation.wf _ (measure (fun x : W => x.toNat)).wf
  intro y x h
  obtain ⟨hx,rfl⟩ := h
  have bound := enough x hx
  change (x - k).toNat < x.toNat
  have ub := x.isLt
  have uk := k.isLt
  rw [BitVec.toInt_eq_toNat_cond] at pos
  rw [BitVec.toInt_eq_toNat_cond, BitVec.toInt_eq_toNat_cond] at bound
  have le : k ≤ x := by rw [BitVec.le_def]; omega
  rw [BitVec.toNat_sub_of_le le]
  omega
end HaleControl

namespace HaleControl

/-- A defined row has only local arithmetic and calls. Unknown and
    blocking operations escape to an undefined row. -/
abbrev Graph := List (List Nat)

inductive Reach (g : Graph) : Nat → Prop where
  | entry : Reach g 0
  | call {x y row} : Reach g x → g[x]? = some row → y ∈ row → Reach g y

def closed (g : Graph) :=
  !g.isEmpty && g.all (fun row => row.all (fun i => i < g.length))

def noWait (g : Graph) := ∀ i, Reach g i → ∃ row, g[i]? = some row

theorem noWait_of_closed {g : Graph} (h : closed g = true) : noWait g := by
  simp [closed] at h
  intro i p
  have lt : i < g.length := by
    cases p with
    | entry => exact List.length_pos_iff.mpr h.1
    | call _ hx hy => exact h.2 _ (List.mem_of_getElem? hx) _ hy
  exact ⟨_,List.getElem?_eq_getElem lt⟩
end HaleControl

namespace HaleControl
/-- A constant increment loop takes a natural number of steps. Its
    accumulator wraps on every step. A nonpositive signed bound gives
    an empty half-open range. -/
def addSteps (x : BitVec 64) : Nat → BitVec 64 → BitVec 64
  | 0, s => s
  | n+1, s => addSteps x n (s+x)

def repeatAdd (count x s : BitVec 64) :=
  addSteps x (if count.toInt > 0 then count.toNat else 0) s

theorem range_bound (n : BitVec 64) : n.toInt.toNat < 2^63 := by
  have h := BitVec.toInt_lt (x:=n)
  omega

theorem addSteps_eq (x : BitVec 64) (n : Nat) (s : BitVec 64) :
    addSteps x n s = s + BitVec.ofNat 64 n * x := by
  induction n generalizing s with
  | zero => simp [addSteps]
  | succ n ih =>
    rw [addSteps, ih, BitVec.ofNat_add]
    simp [BitVec.add_mul] <;> grind

@[grind =] theorem repeatAdd_eq (count x s : BitVec 64) :
    repeatAdd count x s = s + (if count.toInt > 0 then count * x else 0) := by
  unfold repeatAdd
  split <;> simp [addSteps_eq]
end HaleControl
