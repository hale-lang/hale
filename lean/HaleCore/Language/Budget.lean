import HaleCore.Temporal

/-!
# The exact accounting rule for `k_max` (F.16)

One snapshot of a locus's parameters, in common cost units. The blend is
a charge per child. To bound actual expenditure it must cover each child.
Recheck the bound when the parameters change. Connecting machine Float
operations or runtime admission to this arithmetic is a separate obligation.
-/

namespace HaleCore.Budget

structure Params where
  B : Rat
  c : Rat
  sigma : Rat
  phi : Rat

def charge (p : Params) : Rat := (1 - p.phi) * p.c + p.phi * p.sigma

/-- Zero cost at one endpoint is allowed, provided the blend is positive. -/
def Valid (p : Params) : Prop :=
  0 ≤ p.B ∧ 0 ≤ p.c ∧ 0 ≤ p.sigma ∧ 0 ≤ p.phi ∧ p.phi ≤ 1 ∧ 0 < charge p

instance (p : Params) : Decidable (Valid p) := by
  unfold Valid
  infer_instance

/-- There is no finite accounting limit to report for a zero charge.
Check the domain before taking either the quotient or its integer part. -/
def limit? (p : Params) : Option Nat :=
  if Valid p then some (p.B / charge p).floor.toNat else none

theorem limit_iff {p : Params} {k : Nat} (h : limit? p = some k) (n : Nat) :
    n ≤ k ↔ (n : Rat) * charge p ≤ p.B := by
  unfold limit? at h
  split at h
  · rename_i valid
    obtain ⟨hB, _, _, _, _, hd⟩ := valid
    have nn : 0 ≤ (p.B / charge p).floor := by
      rw [Rat.le_floor_iff, Rat.intCast_zero, Rat.div_def]
      exact Rat.mul_nonneg hB (Rat.le_of_lt (Rat.inv_pos.mpr hd))
    have eq : k = (p.B / charge p).floor.toNat := (Option.some.inj h).symm
    rw [eq, show n ≤ (p.B / charge p).floor.toNat ↔ (n : Int) ≤ (p.B / charge p).floor by omega,
        Rat.le_floor_iff, Rat.intCast_natCast, ← Rat.not_lt, Rat.div_lt_iff hd, Rat.not_lt]
  · contradiction

/-- The last whole child fits. One more strictly exceeds the budget. -/
theorem sharp {p : Params} {k : Nat} (h : limit? p = some k) :
    (k : Rat) * charge p ≤ p.B ∧ p.B < ((k + 1 : Nat) : Rat) * charge p :=
  ⟨(limit_iff h k).mp (Nat.le_refl _),
   Rat.not_le.mp (fun hle => Nat.not_succ_le_self k ((limit_iff h _).mpr hle))⟩

theorem costs_le (p : Params) (costs : List Rat) (hc : ∀ x ∈ costs, x ≤ charge p) :
    costs.sum ≤ (costs.length : Rat) * charge p := by
  induction costs with
  | nil => simp
  | cons x xs ih =>
    rw [List.sum_cons, List.length_cons, Rat.natCast_add, Rat.add_mul,
        Rat.natCast_ofNat, Rat.one_mul, Rat.add_comm _ (charge p)]
    exact Rat.le_trans (Rat.add_le_add_right.mpr (hc x (by simp)))
      (Rat.add_le_add_left.mpr (ih (fun y hy => hc y (by simp [hy]))))

/-- The existing temporal claim language can state both that a linear
count is nonnegative and that it is at most the whole-child limit. -/
def withinLimit (count : Lin) (k : Nat) : List Lin :=
  [count, { count.neg with const := count.neg.const + k }]

private theorem eval_offset (a : Lin) (k : Nat) (s : State) :
    ({ a with const := a.const + k } : Lin).eval s = a.eval s + k := by
  unfold Lin.eval
  simp only
  induction a.terms with
  | nil => rfl
  | cons t ts ih => simp only [List.foldr_cons, ih, Int.add_assoc]

/-- Reuse a checked `always` certificate. The application must relate the
linear count to the children charged at each reachable state and justify
the cost bound. In particular, the choice of counters is not inferred here. -/
theorem checked_accounting {p : Params} {k : Nat} (h : limit? p = some k)
    {sys : Sys} {count : Lin} {inv : InvCert} {impl : List FCert}
    (checked : checkAlways sys (withinLimit count k) inv impl = true)
    {s : State} (hs : sys.Reach s) (costs : List Rat)
    (children : (costs.length : Int) ≤ count.eval s)
    (cost : ∀ x ∈ costs, x ≤ charge p) : costs.sum ≤ p.B := by
  have bound := checkAlways_sound _ _ _ _ checked s hs _ (List.mem_cons_of_mem _ (List.mem_cons_self ..))
  unfold Lin.holds at bound
  rw [eval_offset, Lin.eval_neg] at bound
  exact Rat.le_trans (costs_le p costs cost) ((limit_iff h costs.length).mp (by omega))

section Examples

-- F.16 has a fractional quotient. Changing the weight invalidates the old limit.
private def mixed : Params := ⟨100, 10, 1, 1/2⟩
example : limit? mixed = some 18 := by decide +kernel
example : limit? { mixed with phi := 9/10 } = some 52 := by decide +kernel
example : (18 : Rat) * charge { mixed with phi := 0 } > mixed.B := by decide +kernel
example : limit? { mixed with phi := 0 } = some 10 := by decide +kernel
example : limit? { mixed with phi := 1 } = some 100 := by decide +kernel
example : limit? { mixed with phi := 1, c := 0 } = some 100 := by decide +kernel
example : limit? { mixed with B := 0 } = some 0 := by decide +kernel
example : limit? { mixed with phi := 0, c := 0 } = none := by decide +kernel
example : limit? { mixed with phi := 2, sigma := 11 } = none := by decide +kernel
example : limit? { mixed with phi := -1 } = none := by decide +kernel
example : limit? { mixed with B := -1 } = none := by decide +kernel
example : limit? { mixed with c := -1, phi := 1 } = none := by decide +kernel
example : limit? { mixed with sigma := -1 } = none := by decide +kernel

-- A different budget with a fractional cost and a single slot. An increment
-- requires an empty slot. Permitting it at one breaks the certificate.
private def single : Params := ⟨5/2, 1, 2, 1/2⟩
private def used : Lin := { terms := [(0, 1)] }
private def system (guardMax : Int) : Sys :=
  ⟨1, [⟨0, [⟨[(0, -1)], guardMax⟩], [⟨0, 1, some 1⟩], false⟩]⟩
private def inv : InvCert := ⟨withinLimit used 1, [[⟨1, [0, 0, 0]⟩, ⟨1, [0, 0, 1]⟩]]⟩
private def impl : List FCert := [⟨1, [1, 0]⟩, ⟨1, [0, 1]⟩]
example : limit? single = some 1 := by decide +kernel
example : checkAlways (system 0) (withinLimit used 1) inv impl = true := by decide +kernel
example : checkAlways (system 1) (withinLimit used 1) inv impl = false := by decide +kernel

end Examples
end HaleCore.Budget
