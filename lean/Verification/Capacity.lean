/- Arithmetic limits for sampled reductions. A proved bound on a member's
contribution transfers to the reference through its exact refinement.
Neither the implementation nor an untrusted estimate selects the bound. -/
namespace HaleIR.Sampling

variable {α : Type} {s : α → BitVec 64} {lo hi : Int} {limit : Nat}

theorem zero_word : (0 : BitVec 64) = 0#64 := rfl

-- Relate Boolean IR guards to the propositional forms of range claims.
theorem negated_true (b : Bool) : ((!b) = true) = (¬ b = true) := by
  cases b <;> decide

theorem implies (a b : Prop) : (a → b) = (¬ a ∨ b) := by
  apply propext
  constructor
  · intro h
    by_cases p : a
    · exact Or.inr (h p)
    · exact Or.inl p
  · rintro (p|q) r
    · exact absurd r p
    · exact q

def Within (f : α → BitVec 64) (a b : Int) : Prop :=
  ∀ x, a ≤ (f x).toInt ∧ (f x).toInt ≤ b

theorem amount_bounds (h : Within s lo hi) (xs : List α) :
    (xs.length : Int) * lo ≤ amount s xs ∧ amount s xs ≤ xs.length * hi := by
  induction xs with
  | nil => simp [amount]
  | cons x xs ih =>
    have step := h x
    rw [amount, List.length_cons, Int.natCast_add, Int.natCast_one, Int.add_mul,
      Int.add_mul, Int.one_mul, Int.one_mul]
    omega

/-- The same checked limit works for any segmentation and order.
It also bounds the length of every prefix within each chunk. -/
structure Capacity (s : α → BitVec 64) (lo hi : Int) (limit : Nat) : Prop where
  range : Within s lo hi
  fits : ∀ xs, xs.length ≤ limit → Fits (amount s xs)
  partition : ∀ split : List α → List (List α),
    (∀ xs, (split xs).flatten.Perm xs) →
    (∀ xs, ∀ ys ∈ split xs, ys.length ≤ limit) → Partition s split

theorem capacity (h : Within s lo hi)
    (small : -2^63 ≤ (limit : Int) * min lo 0 ∧ (limit : Int) * max hi 0 < 2^63) :
    Capacity s lo hi limit := by
  have safe (xs : List α) (bound : xs.length ≤ limit) : Fits (amount s xs) := by
    have n : (xs.length : Int) ≤ limit := by omega
    have nn : 0 ≤ (xs.length : Int) := by omega
    have p := Int.mul_le_mul_of_nonneg_left (Int.min_le_left lo 0) nn
    have q := Int.mul_le_mul_of_nonneg_left (Int.le_max_left hi 0) nn
    have a := Int.mul_le_mul_of_nonpos_right n (Int.min_le_right lo 0)
    have b := Int.mul_le_mul_of_nonneg_right n (Int.le_max_right hi 0)
    have bounds := amount_bounds h xs
    unfold Fits
    omega
  exact ⟨h, safe, fun _ perm size xs => ⟨perm xs, fun ys mem => safe ys (size xs ys mem)⟩⟩

theorem bounded {k : Nat} {m : Model} {g : Group} {spec : Body k} {entries : List (Body k)}
    {i : Fin k} (law : Refines m g spec entries) (e : Body k)
    (selected : e.fn ∈ m.groupFns g)
    (unique : entries.filter (fun row => decide (row.fn = e.fn)) = [e])
    (range : Within (sample e i) lo hi)
    (small : -2^63 ≤ (limit : Int) * min lo 0 ∧ (limit : Int) * max hi 0 < 2^63) :
    Capacity (sample spec i) lo hi limit := by
  obtain ⟨other, mem, id, eq⟩ := law.2 e.fn selected
  have same : other ∈ entries.filter (fun row => decide (row.fn = e.fn)) :=
    List.mem_filter.mpr ⟨mem, decide_eq_true id⟩
  rw [unique, List.mem_singleton] at same
  subst other
  apply capacity _ small
  intro ρ
  rw [sample, ← eq]
  exact range ρ

end HaleIR.Sampling
