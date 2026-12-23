/- A geometric interpretation of ordered cross sections. A rational
   depth lies inside layer i if its squared distance from the center
   passes that layer's exact score. The slabs must be disjoint. -/
namespace HaleIR.Sampling.Visibility
namespace Depth

abbrev Placement := Nat → Rat

def Occupied (xs : List Layer) (z : Placement) (i : Nat) (t : Rat) : Prop :=
  ∃ a, xs[i]? = some a ∧ 0 ≤ t ∧
    if a.closed then (t - z i) * (t - z i) ≤ (a.gap : Rat)
    else (t - z i) * (t - z i) < (a.gap : Rat)

def Admitted (xs : List Layer) (i : Nat) : Prop :=
  ∃ a, xs[i]? = some a ∧ decideHit a.closed a.gap = true

def Separated (z : Placement) (w : Rat) : Prop :=
  0 ≤ w ∧ (∀ i, w ≤ z i) ∧ ∀ i j : Nat, i < j → z i + w < z j - w

def Front (xs : List Layer) (z : Placement) (i : Nat) : Prop :=
  (i = xs.length ∧ ∀ j t, ¬Occupied xs z j t) ∨
  ((∃ t, Occupied xs z i t) ∧
    ∀ j t u, i ≠ j → Occupied xs z i t → Occupied xs z j u → t < u)

def first (xs : List Layer) := winner (fun _ x => x.gap) xs

theorem selected (xs : List Layer) :
    first xs ≤ xs.length ∧ (first xs < xs.length → Admitted xs (first xs)) ∧
    (∀ j, Admitted xs j → first xs ≤ j) := by
  induction xs with
  | nil => simp [first, winner, Admitted]
  | cons a xs ih =>
    cases h : decideHit a.closed a.gap with
    | true =>
      have eq : first (a :: xs) = 0 := by simp [first, winner, h]
      simp [eq, Admitted, h]
    | false =>
      have eq : first (a :: xs) = first xs + 1 := by simp [first, winner, h]
      rw [eq, List.length_cons]
      refine ⟨Nat.succ_le_succ ih.1, ?_, ?_⟩
      · intro lt
        simpa [Admitted] using ih.2.1 (by omega)
      · intro j hit
        cases j with
        | zero => simp [Admitted, h] at hit
        | succ k =>
          apply Nat.succ_le_succ
          apply ih.2.2 k
          simpa [Admitted] using hit

variable {xs : List Layer} {z : Placement} {w t : Rat} {i : Nat}

theorem exists_depth (order : Separated z w) :
    Admitted xs i ↔ ∃ t, Occupied xs z i t := by
  constructor
  · rintro ⟨a, index, hit⟩
    refine ⟨z i, a, index, Rat.le_trans order.1 (order.2.1 i), ?_⟩
    have zero : z i - z i = 0 := by grind
    cases h : a.closed <;> simp [decideHit, h, zero] at hit ⊢ <;> grind
  · rintro ⟨t, a, index, _, inside⟩
    refine ⟨a, index, ?_⟩
    have := square_nonneg (t - z i)
    cases h : a.closed <;> simp [decideHit, h] at inside ⊢ <;> grind

theorem slab {u : Rat} (pos : 0 ≤ w) (h : (t-u)*(t-u) ≤ w*w) : u-w ≤ t ∧ t ≤ u+w := by
  constructor
  · apply Decidable.byContradiction
    intro bad
    have := Rat.mul_pos (show 0 < u-t-w by grind) (show 0 < u-t+w by grind)
    grind
  · apply Decidable.byContradiction
    intro bad
    have := Rat.mul_pos (show 0 < t-u-w by grind) (show 0 < t-u+w by grind)
    grind

theorem bound (order : Separated z w) (width : ∀ a ∈ xs, (a.gap : Rat) ≤ w*w)
    (hit : Occupied xs z i t) : z i - w ≤ t ∧ t ≤ z i + w := by
  obtain ⟨a, idx, _, inside⟩ := hit
  have cap := width a (List.mem_of_getElem? idx)
  apply slab order.1
  split at inside <;> grind

theorem front (order : Separated z w) (width : ∀ a ∈ xs, (a.gap : Rat) ≤ w*w) :
    Front xs z (first xs) := by
  obtain ⟨le, hit, near⟩ := selected xs
  by_cases miss : first xs = xs.length
  · refine Or.inl ⟨miss, ?_⟩
    intro j t inside
    have atj := (exists_depth order).2 ⟨t, inside⟩
    have beyond := near j atj
    obtain ⟨a, idx, _⟩ := atj
    obtain ⟨lt, _⟩ := List.getElem?_eq_some_iff.mp idx
    omega
  · refine Or.inr ⟨(exists_depth order).1 (hit (by omega)), ?_⟩
    intro j t u diff here there
    have later := near j ((exists_depth order).2 ⟨u, there⟩)
    have left := (bound order width here).2
    have right := (bound order width there).1
    have := order.2.2 (first xs) j (by omega)
    grind

/-- The usual orthographic solid test follows for a projected disk.
    Open and closed surfaces differ along the tangent. -/
def SphereTest : Prop :=
  ∀ {xs : List Layer} {z : Placement} {i : Nat} {a : Layer} {t : Rat},
    xs[i]? = some a → ∀ dx dy radius : Rat,
    (a.gap : Rat) = radius * radius - dx * dx - dy * dy →
    (Occupied xs z i t ↔ 0 ≤ t ∧
    if a.closed then dx * dx + dy * dy + (t - z i) * (t - z i) ≤ radius * radius
    else dx * dx + dy * dy + (t - z i) * (t - z i) < radius * radius)

theorem sphere : SphereTest := by
  intro xs z i a t idx dx dy radius gap
  simp only [Occupied, idx, Option.some.injEq]
  split <;> grind

/-- One concrete placement. The first slab starts at depth one and
    successive slabs have a unit of free space between them. -/
def centers (w : Rat) : Nat → Rat
  | 0 => w + 1
  | i + 1 => centers w i + 2 * w + 1

theorem spacing (pos : 0 ≤ w) : Separated (centers w) w := by
  refine ⟨pos, ?_, ?_⟩
  · intro i
    induction i <;> rw [centers] <;> grind
  · intro i j lt
    induction j with
    | zero => omega
    | succ j ih =>
      rw [centers]
      by_cases last : i = j
      · rw [last]
        grind
      · have := ih (by omega)
        grind

variable {k : Nat} {d : Sweep k} {spec : Body k} {summary : Counts} {cap : Nat}

def checkGap (d : Sweep k) (spec : Body k) (cap : Nat) : Bool :=
  d.rows.all fun p => d.population.values.all fun r =>
    match scene d spec p r with
    | none => false
    | some c => c.layers.all fun a => decide ((a.gap : Rat) ≤ cap)

def RayImage (d : Sweep k) (spec : Body k) (z : Placement) : Prop :=
  ∀ p ∈ d.rows, ∀ r ∈ d.population.values, ∃ c, scene d spec p r = some c ∧
    Front c.layers z c.visible ∧ c.result = (d.source spec p r).toInt

theorem trace (ok : Sound d spec) (bounded : checkGap d spec cap = true)
    (order : Separated z w) (fits : (cap : Rat) ≤ w*w) : RayImage d spec z := by
  intro p hp r hr
  obtain ⟨c, eq, _, result⟩ := ok p hp r hr
  refine ⟨c, eq, front order ?_, result⟩
  have h := List.all_eq_true.mp (List.all_eq_true.mp bounded p hp) r hr
  rw [eq] at h
  intro a ha
  have ha' : (a.gap : Rat) ≤ cap := of_decide_eq_true (List.all_eq_true.mp h a ha)
  exact Rat.le_trans ha' fits

structure Traced (d : Sweep k) (spec : Body k) (cap : Nat) : Prop where
  sphereTest : SphereTest
  separated : ∀ {w z}, Separated z w → (cap : Rat) ≤ w*w → RayImage d spec z
  equalSpacing : ∀ {w : Rat}, 0 ≤ w → (cap : Rat) ≤ w*w → RayImage d spec (centers w)

theorem certified (visible : Certified d spec summary) (bounded : checkGap d spec cap = true) :
    Traced d spec cap :=
  ⟨sphere, trace visible.exact bounded, fun pos => trace visible.exact bounded (spacing pos)⟩
end Depth
end HaleIR.Sampling.Visibility
