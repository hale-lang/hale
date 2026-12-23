/- Finite priority choices. The scene interpreter uses mathematical
   integers and refuses overflow in every candidate, including hidden
   layers. Approximate scores have to preserve strict and closed ties. -/
namespace HaleIR.Sampling
namespace Visibility

variable {k : Nat}
abbrev Values (k : Nat) := Fin k → Option Int

def narrow (x : Int) : Option Int :=
  if -2^63 ≤ x ∧ x < 2^63 then some x else none

abbrev Value : Ty → Type
  | .word => Int
  | .flag => Bool

/-- Mathematical interpretation of the arithmetic fragment. Both
    branches are checked, so a hidden candidate cannot wrap silently. -/
def math (ρ : Values k) : {t : Ty} → Expr k t → Option (Value t)
  | _, .lit x => some x.toInt
  | _, .arg i => ρ i
  | _, .neg x => do narrow (-(← math ρ x : Int))
  | _, .add x y => do narrow ((← math ρ x : Int) + (← math ρ y))
  | _, .sub x y => do narrow ((← math ρ x : Int) - (← math ρ y))
  | _, .mul x y => do narrow ((← math ρ x : Int) * (← math ρ y))
  | _, .choose p x y => do
    let t ← math ρ x
    let e ← math ρ y
    pure (if (← math ρ p : Bool) then t else e)
  | _, .lt x y => do pure (decide ((← math ρ x : Int) < (← math ρ y)))
  | _, .le x y => do pure (decide ((← math ρ x : Int) ≤ (← math ρ y)))
  | _, _ => none

structure Layer where
  gap : Int
  closed : Bool
  value : Int

structure Choices where
  layers : List Layer
  fallback : Int

def layer (ρ : Values k) (closed : Bool) (x y v : Expr k .word) (rest : Choices) :
    Option Choices := do
  let left ← math ρ x
  let right ← math ρ y
  let hit ← math ρ v
  pure {rest with layers := ⟨(right : Int) - left, closed, hit⟩ :: rest.layers}

/-- Reify a chain of decisions as ordered alternatives. The first
    satisfied guard wins even when other guards also hold. -/
def choices (ρ : Values k) : {t : Ty} → Expr k t → Option Choices
  | _, .choose (.lt x y) hit miss => do layer ρ false x y hit (← choices ρ miss)
  | _, .choose (.le x y) hit miss => do layer ρ true x y hit (← choices ρ miss)
  | _, .choose _ _ _ => none
  | .word, last => do pure ⟨[], ← math ρ last⟩
  | .flag, _ => none

def scene (d : Sweep k) (spec : Body k) (p : Position) (r : Nat) : Option Choices :=
  let atPoint : Values (d.axes.length + 1) :=
    fun i => narrow ((r :: p).getD i.val 0)
  let args : Values k := fun i => if i = d.slot then some 0 else math atPoint (d.args i)
  if (List.ofFn args).all Option.isSome then choices args spec.code else none

def decideHit (closed : Bool) (score : Rat) : Bool :=
  if closed then decide (0 ≤ score) else decide (0 < score)

def winner (score : Nat → Layer → Rat) : List Layer → Nat
  | [] => 0
  | x :: xs => if decideHit x.closed (score 0 x) then 0 else
      winner (fun i => score (i+1)) xs + 1

def Choices.visible (c : Choices) : Nat := winner (fun _ x => x.gap) c.layers

def Choices.result (c : Choices) : Int := (c.layers.map Layer.value).getD c.visible c.fallback

def sound (d : Sweep k) (spec : Body k) (p : Position) (r : Nat) : Bool :=
  match scene d spec p r with
  | none => false
  | some c => !c.layers.isEmpty && decide (c.result = (d.source spec p r).toInt)

def check (d : Sweep k) (spec : Body k) : Bool :=
  d.rows.all (fun p => d.population.values.all (sound d spec p))

def Sound (d : Sweep k) (spec : Body k) : Prop :=
  ∀ p ∈ d.rows, ∀ r ∈ d.population.values, ∃ c, scene d spec p r = some c ∧
    c.layers ≠ [] ∧ c.result = (d.source spec p r).toInt

theorem checked {d : Sweep k} {spec : Body k} (h : check d spec = true) : Sound d spec := by
  intro p hp r hr
  have hit := List.all_eq_true.mp (List.all_eq_true.mp h p hp) r hr
  unfold sound at hit
  cases e : scene d spec p r with
  | none => simp [e] at hit
  | some c =>
    refine ⟨c, rfl, ?_⟩
    simpa [e] using hit

/-- A score is exact or moves strictly less than its distance to the
    decision boundary. A zero gap therefore requires exact agreement. -/
def Margin (exact observed : Rat) : Prop :=
  observed = exact ∨ (observed - exact).abs < exact.abs

theorem stable {a b : Rat} (closed : Bool) (h : Margin a b) :
    decideHit closed b = decideHit closed a := by
  rcases h with eq | near
  · rw [eq]
  have sign : (0 < b ↔ 0 < a) ∧ (0 ≤ b ↔ 0 ≤ a) := by
    rcases Rat.le_total (a := 0) (b := a) with ha | ha <;>
      rcases Rat.le_total (a := 0) (b := b - a) with hb | hb <;>
      simp only [Rat.abs_of_nonneg, Rat.abs_of_nonpos, ha, hb] at near <;> grind
  cases closed <;> simp [decideHit, sign.1, sign.2]

def Protected (score : Nat → Rat) : List Layer → Prop
  | [] => True
  | x :: xs => Margin x.gap (score 0) ∧ Protected (fun i => score (i+1)) xs

theorem priority (xs : List Layer) (m : Nat → Rat) (h : Protected m xs) :
    winner (fun i _ => m i) xs = winner (fun _ x => x.gap) xs := by
  induction xs generalizing m with
  | nil => rfl
  | cons x xs ih =>
    rw [winner, winner, stable x.closed h.1, ih (fun i => m (i+1)) h.2]

structure Counts where
  first : Nat
  later : Nat
  missed : Nat
  overlap : Nat
  boundary : Nat
deriving DecidableEq

def count (c : Choices) (totals : Counts) : Counts :=
  let hits := c.layers.countP fun l => decideHit l.closed l.gap
  ⟨totals.first + (if c.visible = 0 then 1 else 0),
   totals.later + (if 0 < c.visible ∧ c.visible < c.layers.length then 1 else 0),
   totals.missed + (if c.visible = c.layers.length then 1 else 0),
   totals.overlap + (if 1 < hits then 1 else 0),
   totals.boundary + (if c.layers.any (fun l => decide (l.gap = 0)) then 1 else 0)⟩

/-- Count possible inputs before drawing, including repeated entries. -/
def census (d : Sweep k) (spec : Body k) : Counts :=
  d.rows.foldl (fun result p => d.population.values.foldl (fun acc r =>
    match scene d spec p r with
    | some c => count c acc
    | none => acc) result) ⟨0,0,0,0,0⟩

/-- A numerical implementation supplies the signed comparisons and
    its per-alternative radiances, including the background. -/
structure Reading where
  scores : Nat → Rat
  values : Nat → Rat

abbrev Samples := Position → Nat → Option Reading

def Errors (d : Sweep k) (spec : Body k) (read : Samples) (η : Rat) : Prop :=
  0 ≤ η ∧ ∀ p ∈ d.rows, ∀ r ∈ d.population.values, ∀ c, scene d spec p r = some c →
    ∃ y, read p r = some y ∧ Protected y.scores c.layers ∧
      (y.values c.visible - c.result).abs ≤ η

def sampleReading (d : Sweep k) (spec : Body k) (read : Samples)
    (p : Position) (r : Nat) : Option (Nat × Rat) := do
  let c ← scene d spec p r
  let y ← read p r
  let i := winner (fun j _ => y.scores j) c.layers
  pure (i, y.values i)

def observed (d : Sweep k) (spec : Body k) (read : Samples)
    (p : Position) (r : Nat) : Rat :=
  ((sampleReading d spec read p r).map Prod.snd).getD 0

variable {d : Sweep k} {spec : Body k} {η δ : Rat} {read : Samples}

/-- A failed sample cannot become a zero-valued observation. -/
def Accurate (d : Sweep k) (spec : Body k) (read : Samples) (η : Rat) : Prop :=
  ∀ p ∈ d.rows, ∀ r ∈ d.population.values,
    ∃ c y, scene d spec p r = some c ∧ sampleReading d spec read p r = some (c.visible, y) ∧
      (y - d.target spec p r).abs ≤ η

theorem accurate (ok : Sound d spec) (h : Errors d spec read η) :
    Accurate d spec read η := by
  intro p hp r hr
  obtain ⟨c, eq, _, value⟩ := ok p hp r hr
  obtain ⟨y, valid, safe, bound⟩ := h.2 p hp r hr c eq
  refine ⟨c, y.values c.visible, eq, ?_, ?_⟩
  · simp [sampleReading, eq, valid, priority c.layers _ safe, Choices.visible]
  · rw [value] at bound
    exact bound

theorem average_shift {xs : List Nat} {u v : Nat → Rat} (nonempty : xs ≠ [])
    (h : ∀ x ∈ xs, u x ≤ v x + η) : average u xs ≤ average v xs + η := by
  let p : Population Nat := ⟨xs, nonempty⟩
  have add := mean_add p v (fun _ => η)
  rw [mean_const] at add
  change mean p u ≤ mean p v + η
  rw [← add]
  unfold mean
  rw [Rat.div_def, Rat.div_def]
  exact Rat.mul_le_mul_of_nonneg_right (total_mono h)
    (Rat.le_of_lt (Rat.inv_pos.mpr (count_pos p)))

theorem average_close {xs : List Nat} {u v : Nat → Rat} (nonempty : xs ≠ [])
    (h : ∀ x ∈ xs, (u x - v x).abs ≤ η) : (average u xs - average v xs).abs ≤ η := by
  have both (x) (hx : x ∈ xs) : u x ≤ v x + η ∧ v x ≤ u x + η := by
    have bound := h x hx
    rcases Rat.le_total (a := 0) (b := u x - v x) with le | le
    · rw [Rat.abs_of_nonneg le] at bound
      grind
    · rw [Rat.abs_of_nonpos le] at bound
      grind
  have a := average_shift nonempty (fun x hx => (both x hx).1)
  have b := average_shift nonempty (fun x hx => (both x hx).2)
  rcases Rat.le_total (a := 0) (b := average u xs - average v xs) with le | le
  · rw [Rat.abs_of_nonneg le]
    grind
  · rw [Rat.abs_of_nonpos le]
    grind

theorem image {n : Nat} {view : Position → List Nat → Option Rat}
    (h : Accurate d spec read η) (nonneg : 0 ≤ η) (positive : 0 < n)
    (output : WithinImage d.rows d.population
      (fun p => average (observed d spec read p)) view n δ) :
    ImageBound d.rows d.population (d.target spec) view n (δ + η) := by
  apply numerical_bound (implementation := fun p => average (d.target spec p))
    (fun _ _ _ => rfl) _ positive
  have add : 0 ≤ δ + η := by have := output.1; grind
  refine ⟨add, ?_⟩
  intro p hp
  refine ⟨add, ?_⟩
  intro i xs len support
  obtain ⟨y, eq, approx⟩ := (output.2 p hp).2 i xs len support
  refine ⟨y, eq, Rat.le_trans (triangle _ _ _ _ approx) (Rat.add_le_add_left.mpr ?_)⟩
  apply average_close (List.length_pos_iff.mp (by omega))
  intro r hr
  obtain ⟨c, value, _, valid, bound⟩ := h p hp r (support r hr)
  simpa [observed, valid] using bound

abbrev Frames := Nat → Position → List Nat → Option Rat

def Vanishes (δ : Nat → Rat) : Prop :=
  ∀ ε : Rat, 0 < ε → ∃ b : Nat, ∀ n, b ≤ n → δ n < ε

theorem aggregate (ps : List Position) {tolerance : Nat → Rat}
    (h : Vanishes tolerance) : Vanishes fun f => total (fun _ => tolerance f) ps := by
  induction ps with
  | nil => exact fun _ pos => ⟨0, fun _ _ => pos⟩
  | cons p ps ih =>
    intro ε pos
    have half : 0 < ε / 2 := by grind
    obtain ⟨a, first⟩ := h (ε / 2) half
    obtain ⟨b, rest⟩ := ih (ε / 2) half
    refine ⟨max a b, ?_⟩
    intro f hf
    have := first f (by omega)
    have := rest f (by omega)
    change tolerance f + total (fun _ => tolerance f) ps < ε
    grind

/-- Convergence for a sequence of approximate images. The image
    relation is independent of how an implementation establishes it. -/
def Convergence (d : Sweep k) (spec : Body k) : Prop :=
  ∀ {view : Frames} {tolerance : Nat → Rat},
    (∀ f, 0 < f → WithinImage d.rows d.population (fun p => average (d.target spec p))
      (view f) (f * d.draws) (tolerance f)) →
    Vanishes tolerance →
    Vanishes fun f => total (fun p => iid d.population (f * d.draws)
      (fun xs => ((view f p xs).getD 0 - mean d.population (d.target spec p)).abs)) d.rows

theorem convergence (command : Rendered d spec) : Convergence d spec := by
  intro view tolerance within tight ε pos
  have half : 0 < ε / 2 := by grind
  obtain ⟨a, base⟩ := command.converges (ε / 2) half
  obtain ⟨b, extra⟩ := aggregate d.rows tight (ε / 2) half
  refine ⟨max a b, ?_⟩
  intro f hf
  obtain ⟨positive, ideal⟩ := base f (by omega)
  have more := extra f (by omega)
  have bound : total (fun p => iid d.population (f * d.draws)
      (fun xs => ((view f p xs).getD 0 - mean d.population (d.target spec p)).abs)) d.rows ≤
      total (fun p => tolerance f + d.absolute spec f p) d.rows := by
    apply total_mono
    intro p hp
    unfold Sweep.absolute
    rw [← iid_const d.population (f * d.draws) (tolerance f), ← iid_add]
    apply iid_mono
    intro xs len mem
    obtain ⟨y, eq, err⟩ := ((within f positive).2 p hp).2 () xs len mem
    change view f p xs = some y at eq
    rw [eq, Option.getD_some, command.decode f p xs len]
    exact triangle _ _ _ _ err
  rw [total_add] at bound
  grind

structure Certified (d : Sweep k) (spec : Body k) (summary : Counts) : Prop where
  exact : Sound d spec
  inspected : census d spec = summary
  converges : Convergence d spec
  visible : ∀ {read : Samples} {η}, Errors d spec read η → Accurate d spec read η
  numerical : ∀ {read : Samples} {η δ} {view : Position → List Nat → Option Rat} {rounds : Nat},
    Errors d spec read η → 0 < rounds →
    WithinImage d.rows d.population (fun p => average (observed d spec read p)) view
      (rounds * d.draws) δ →
    ImageBound d.rows d.population (d.target spec) view (rounds * d.draws) (δ + η)

theorem certify {summary : Counts} (command : Rendered d spec)
    (ok : check d spec = true) (counts : census d spec = summary) : Certified d spec summary := by
  have exact := checked ok
  refine ⟨exact, counts, convergence command, fun h => accurate exact h, ?_⟩
  intro read η δ view rounds h positive output
  exact image (accurate exact h) h.1 (Nat.mul_pos positive command.positive) output

end Visibility
end HaleIR.Sampling
