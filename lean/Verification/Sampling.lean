/- Finite, exact probability calculations for repeated observations.
A population is a nonempty list. Repeated entries carry multiplicity.
Each draw independently selects a uniformly random position. -/
namespace HaleIR.Sampling

variable {α : Type}

structure Population (α : Type) where
  values : List α
  nonempty : values ≠ []

def total (s : α → Rat) : List α → Rat
  | [] => 0
  | x :: xs => s x + total s xs

def mean (p : Population α) (s : α → Rat) : Rat :=
  total s p.values / (p.values.length : Rat)

/-- Expectation over the entire product distribution, with replacement. -/
def iid (p : Population α) : Nat → (List α → Rat) → Rat
  | 0, f => f []
  | n + 1, f => mean p (fun a => iid p n (fun xs => f (a :: xs)))

theorem total_const (xs : List α) (c : Rat) :
    total (fun _ => c) xs = c * xs.length := by
  induction xs <;> simp [total] <;> grind

theorem total_add (xs : List α) (s t : α → Rat) :
    total (fun x => s x + t x) xs = total s xs + total t xs := by
  induction xs <;> simp [total] <;> grind

theorem total_scale (xs : List α) (c : Rat) (s : α → Rat) :
    total (fun x => c * s x) xs = c * total s xs := by
  induction xs <;> simp [total] <;> grind

theorem total_mono {xs : List α} {s t : α → Rat}
    (h : ∀ x ∈ xs, s x ≤ t x) : total s xs ≤ total t xs := by
  induction xs with
  | nil => exact Rat.le_refl
  | cons x xs ih =>
    simp only [List.forall_mem_cons, total] at *
    exact Rat.le_trans (Rat.add_le_add_right.mpr h.1) (Rat.add_le_add_left.mpr (ih h.2))

theorem count_pos (p : Population α) : 0 < (p.values.length : Rat) :=
  Rat.natCast_pos.mpr (List.length_pos_iff.mpr p.nonempty)

theorem mean_const (p : Population α) (c : Rat) : mean p (fun _ => c) = c := by
  unfold mean
  rw [total_const, Rat.mul_div_cancel (Rat.ne_of_gt (count_pos p))]

theorem mean_add (p : Population α) (s t : α → Rat) :
    mean p (fun x => s x + t x) = mean p s + mean p t := by
  simp only [mean, total_add, Rat.div_def]
  grind

theorem mean_scale (p : Population α) (c : Rat) (s : α → Rat) :
    mean p (fun x => c * s x) = c * mean p s := by
  simp only [mean, total_scale, Rat.div_def]
  grind

theorem iid_const (p : Population α) (n : Nat) (c : Rat) :
    iid p n (fun _ => c) = c := by
  induction n <;> simp [iid, *, mean_const]

theorem iid_add (p : Population α) (n : Nat) (s t : List α → Rat) :
    iid p n (fun xs => s xs + t xs) = iid p n s + iid p n t := by
  induction n generalizing s t with
  | zero => rfl
  | succ n ih =>
    simp only [iid, ih, mean_add]

theorem iid_scale (p : Population α) (n : Nat) (c : Rat) (s : List α → Rat) :
    iid p n (fun xs => c * s xs) = c * iid p n s := by
  induction n generalizing s with
  | zero => rfl
  | succ n ih =>
    simp only [iid, ih, mean_scale]

theorem iid_mono (p : Population α) (n : Nat) {s t : List α → Rat}
    (h : ∀ xs, xs.length = n → (∀ x ∈ xs, x ∈ p.values) → s xs ≤ t xs) :
    iid p n s ≤ iid p n t := by
  induction n generalizing s t with
  | zero => exact h [] rfl (by simp)
  | succ n ih =>
    simp only [iid, mean, Rat.div_def]
    apply Rat.mul_le_mul_of_nonneg_right _ (Rat.le_of_lt (Rat.inv_pos.mpr (count_pos p)))
    apply total_mono
    intro x hx
    apply ih
    intro xs len mem
    exact h (x :: xs) (by simp [len]) (by simp [hx]; exact mem)

theorem iid_ext (p : Population α) (n : Nat) {s t : List α → Rat}
    (h : ∀ xs, xs.length = n → s xs = t xs) :
    iid p n s = iid p n t :=
  Rat.le_antisymm (iid_mono p n (fun xs len _ => by rw [h xs len]; exact Rat.le_refl))
    (iid_mono p n (fun xs len _ => by rw [h xs len]; exact Rat.le_refl))

theorem first (p : Population α) (s : α → Rat) (n : Nat) :
    iid p n (total s) = n * mean p s := by
  induction n with
  | zero => simp [iid, total]
  | succ n ih =>
    simp only [iid, total, iid_add, iid_const, ih, mean_add, mean_const]
    simp only [Rat.natCast_add, Rat.natCast_ofNat]
    grind

def centered (p : Population α) (s : α → Rat) (x : α) : Rat := s x - mean p s

def variance (p : Population α) (s : α → Rat) : Rat :=
  mean p (fun x => centered p s x * centered p s x)

theorem centered_mean (p : Population α) (s : α → Rat) : mean p (centered p s) = 0 := by
  unfold centered
  simp only [Rat.sub_eq_add_neg, mean_add, mean_const]
  grind

theorem second (p : Population α) (s : α → Rat) (n : Nat) :
    iid p n (fun xs => total (centered p s) xs * total (centered p s) xs) =
      n * variance p s := by
  let z := centered p s
  have hz : mean p z = 0 := centered_mean p s
  change iid p n (fun xs => total z xs * total z xs) = _
  induction n with
  | zero => simp [iid, total]
  | succ n ih =>
    have expand (x : α) : (fun xs => total z (x :: xs) * total z (x :: xs)) =
        fun xs => z x * z x + (2 * z x) * total z xs + total z xs * total z xs := by
      funext xs
      simp only [total]
      grind
    rw [iid]
    simp only [expand, iid_add, iid_scale, iid_const, ih, first, hz, Rat.mul_zero, Rat.add_zero,
      mean_add, mean_const, Rat.natCast_add, Rat.natCast_ofNat]
    change variance p s + _ = _
    grind

/-- A positive-length batch is displayed as its exact arithmetic mean. -/
def average (s : α → Rat) (xs : List α) : Rat :=
  total s xs / (xs.length : Rat)

def loss (p : Population α) (s : α → Rat) (view : List α → Rat) (xs : List α) : Rat :=
  (view xs - mean p s) * (view xs - mean p s)

theorem unbiased (p : Population α) (s : α → Rat) {n : Nat} (hn : 0 < n) :
    iid p n (average s) = mean p s := by
  have h : (n : Rat) ≠ 0 := Rat.ne_of_gt (Rat.natCast_pos.mpr hn)
  calc
    _ = iid p n (fun xs => (n : Rat)⁻¹ * total s xs) := by
      apply iid_ext
      intro xs len
      rw [average, len, Rat.div_def, Rat.mul_comm]
    _ = _ := by
      rw [iid_scale, first, ← Rat.mul_assoc, Rat.mul_comm _ (n : Rat), Rat.mul_inv_cancel _ h,
        Rat.one_mul]

theorem centered_total (p : Population α) (s : α → Rat) (xs : List α) :
    total (centered p s) xs = total s xs - xs.length * mean p s := by
  unfold centered
  simp only [Rat.sub_eq_add_neg, total_add, total_const]
  grind

theorem mse (p : Population α) (s : α → Rat) {n : Nat} (hn : 0 < n) :
    iid p n (loss p s (average s)) = variance p s / (n : Rat) := by
  have h : (n : Rat) ≠ 0 := Rat.ne_of_gt (Rat.natCast_pos.mpr hn)
  let z := centered p s
  have inv := Rat.mul_inv_cancel (n : Rat) h
  calc
    _ = iid p n (fun xs => ((n : Rat)⁻¹ * (n : Rat)⁻¹) * (total z xs * total z xs)) := by
      apply iid_ext
      intro xs len
      simp only [z, loss, average, centered_total, len, Rat.div_def]
      grind
    _ = _ := by
      unfold z
      rw [iid_scale, second, Rat.div_def]
      grind

theorem eventually_small (v ε : Rat) (h : 0 < ε) :
    ∃ k : Nat, ∀ n : Nat, k ≤ n → 0 < n ∧ v / (n : Rat) < ε := by
  refine ⟨(v / ε).floor.toNat + 1, ?_⟩
  intro n hn
  have hn' : 0 < n := by omega
  refine ⟨hn', (Rat.div_lt_iff' (Rat.natCast_pos.mpr hn')).mpr ?_⟩
  apply (Rat.div_lt_iff h).mp
  have step := Rat.lt_floor_add_one (v / ε)
  have bound : ((v / ε).floor + 1 : Int) ≤ (n : Int) := by omega
  have hle := Rat.intCast_le_intCast.mpr bound
  rw [Rat.intCast_natCast] at hle
  grind

theorem square_nonneg (a : Rat) : 0 ≤ a * a := by
  rcases (Rat.le_total (a := 0) (b := a)) with h | h
  · simpa using Rat.mul_le_mul_of_nonneg_left h h
  · have h' : 0 ≤ -a := by grind
    have := Rat.mul_le_mul_of_nonneg_left h' h'
    grind

theorem absolute_bound (x ε : Rat) :
    ε * x.abs ≤ x * x + (ε * ε) / 4 := by
  rcases (Rat.le_total (a := 0) (b := x)) with h | h
  · rw [Rat.abs_of_nonneg h]
    have := square_nonneg (2 * x - ε)
    grind
  · rw [Rat.abs_of_nonpos h]
    have := square_nonneg (2 * x + ε)
    grind

/-- Convergence in expectation of the absolute error, alongside unbiasedness. -/
theorem converges (p : Population α) (s : α → Rat) (ε : Rat) (h : 0 < ε) :
    ∃ k : Nat, ∀ n : Nat, k ≤ n → 0 < n ∧
      iid p n (fun xs => (average s xs - mean p s).abs) < ε := by
  have pos := Rat.mul_pos h h
  obtain ⟨k, bound⟩ := eventually_small (variance p s) (ε * ε / 2) (by grind)
  refine ⟨k, ?_⟩
  intro n hn
  obtain ⟨hp, small⟩ := bound n hn
  refine ⟨hp, (Rat.mul_lt_mul_left h).mp ?_⟩
  rw [← iid_scale]
  have aux : iid p n (fun xs => ε * (average s xs - mean p s).abs) ≤
      iid p n (fun xs => loss p s (average s) xs + ε * ε / 4) :=
    iid_mono p n (fun xs _ _ => absolute_bound (average s xs - mean p s) ε)
  rw [iid_add, iid_const, mse p s hp] at aux
  grind

/-- An image is observed per channel and pixel. A black pixel is a
successful observation. Failure or a missing channel is not. -/
def Close {ι : Type} (scene : ι → Population α) (ideal : List α → Rat)
    (view : ι → List α → Option Rat) (n : Nat) (δ : Rat) : Prop :=
  0 ≤ δ ∧ ∀ i xs, xs.length = n → (∀ x ∈ xs, x ∈ (scene i).values) →
    ∃ y, view i xs = some y ∧ (y - ideal xs).abs ≤ δ

def Allowed {ι : Type} (scene : ι → Population α) (s : α → Rat)
    (view : ι → List α → Option Rat) (n : Nat) (δ : Rat) : Prop :=
  Close scene (average s) view n δ

theorem triangle_sq (a b c δ : Rat) (h : (a - b).abs ≤ δ) :
    (a - c) * (a - c) ≤ 2 * ((b - c) * (b - c)) + 2 * (δ * δ) := by
  have pos := Rat.abs_nonneg (x := a - b)
  have delta : (a - b).abs * (a - b).abs ≤ δ * δ :=
    Rat.le_trans (Rat.mul_le_mul_of_nonneg_left h pos)
      (Rat.mul_le_mul_of_nonneg_right h (Rat.le_trans pos h))
  have aux := square_nonneg (a - b - (b - c))
  rcases (Rat.le_total (a := 0) (b := a - b)) with le | le
  · rw [Rat.abs_of_nonneg le] at delta
    grind
  · rw [Rat.abs_of_nonpos le] at delta
    grind

/-- A backend error allowance need not be random or independent of
the rays. The variance term decays, the numerical term need not. -/
theorem image_error {ι : Type} {scene : ι → Population α} {s : α → Rat}
    {view : ι → List α → Option Rat} {n : Nat} {δ : Rat}
    (ok : Allowed scene s view n δ) (hn : 0 < n) (i : ι) :
    iid (scene i) n (loss (scene i) s (fun xs => (view i xs).getD 0)) ≤
      2 * (variance (scene i) s / (n : Rat)) + 2 * (δ * δ) := by
  let p := scene i
  have h : iid p n (loss p s (fun xs => (view i xs).getD 0)) ≤
      iid p n (fun xs => 2 * loss p s (average s) xs + 2 * (δ * δ)) := by
    apply iid_mono
    intro xs len mem
    obtain ⟨y, eq, h⟩ := ok.2 i xs len mem
    simp only [loss, eq, Option.getD_some]
    exact triangle_sq y _ _ _ h
  rw [iid_add, iid_scale, iid_const, mse p s hn] at h
  exact h

theorem triangle (a b c δ : Rat) (h : (a - b).abs ≤ δ) :
    (a - c).abs ≤ δ + (b - c).abs := by
  have bounds (z : Rat) : z ≤ z.abs ∧ -z ≤ z.abs := by
    rcases (Rat.le_total (a := 0) (b := z)) with le | le
    · rw [Rat.abs_of_nonneg le]
      grind
    · rw [Rat.abs_of_nonpos le]
      grind
  have ab := bounds (a - b)
  have bc := bounds (b - c)
  rcases (Rat.le_total (a := 0) (b := a - c)) with le | le
  · rw [Rat.abs_of_nonneg le]
    grind
  · rw [Rat.abs_of_nonpos le]
    grind

/-- A successful implementation that tightens its absolute error
allowance to zero retains convergence. No assumption of unbiased
rounding or of independence across image coordinates is needed. -/
def Consistent (s : α → Rat) : Prop :=
  ∀ {ι : Type} {scene : ι → Population α} {δ : Nat → Rat}
    {view : Nat → ι → List α → Option Rat},
    (∀ n, 0 < n → Allowed scene s (view n) n (δ n)) →
    (∀ ε : Rat, 0 < ε → ∃ k : Nat, ∀ n, k ≤ n → δ n < ε) →
    ∀ i ε, 0 < ε → ∃ k : Nat, ∀ n, k ≤ n → 0 < n ∧
      iid (scene i) n (fun xs => ((view n i xs).getD 0 - mean (scene i) s).abs) < ε

theorem consistent (s : α → Rat) : Consistent s := by
  intro ι scene δ view ok tight i ε pos
  have half : 0 < ε / 2 := by grind
  obtain ⟨k, bound⟩ := converges (scene i) s (ε / 2) half
  obtain ⟨j, fine⟩ := tight (ε / 2) half
  refine ⟨max j k, ?_⟩
  intro n hn
  obtain ⟨hp, small⟩ := bound n (by omega)
  have precision := fine n (by omega)
  have aux : iid (scene i) n (fun xs => ((view n i xs).getD 0 - mean (scene i) s).abs) ≤
      iid (scene i) n (fun xs => δ n + (average s xs - mean (scene i) s).abs) := by
    apply iid_mono
    intro xs len mem
    obtain ⟨y, eq, err⟩ := (ok n hp).2 i xs len mem
    rw [eq, Option.getD_some]
    exact triangle _ _ _ _ err
  rw [iid_add, iid_const] at aux
  exact ⟨hp, by grind⟩

variable {k : Nat}

/-- Replace just the running total. All other arguments of this call
come from the exposure, including any scene or sensor coordinates. -/
def put (ρ : Inputs k) (i : Fin k) (a : BitVec 64) : Inputs k :=
  fun j => if j = i then a else ρ j

def sample (e : Body k) (i : Fin k) (ρ : Inputs k) : BitVec 64 :=
  eval (put ρ i 0) e.code

def Adds (spec : Body k) (i : Fin k) : Prop :=
  ∀ ρ a, eval (put ρ i a) spec.code = a + sample spec i ρ

def run (e : Body k) (i : Fin k) (a : BitVec 64) (xs : List (Inputs k)) :=
  xs.foldl (fun b ρ => eval (put ρ i b) e.code) a

def amount (s : α → BitVec 64) : List α → Int
  | [] => 0
  | x :: xs => (s x).toInt + amount s xs

def Reduces (e : Body k) (i : Fin k) (s : Inputs k → BitVec 64) : Prop :=
  ∀ xs a, run e i a xs = BitVec.ofInt 64 (a.toInt + amount s xs)

theorem reduce {e spec : Body k} {i : Fin k} (add : Adds spec i)
    (agree : ∀ ρ, eval ρ e.code = eval ρ spec.code) :
    Reduces e i (sample spec i) := by
  intro xs a
  induction xs generalizing a with
  | nil => simp [run, amount]
  | cons ρ xs ih =>
    change run e i (eval (put ρ i a) e.code) xs = _
    rw [ih, agree, add, amount, ← Int.add_assoc, BitVec.ofInt_add, BitVec.ofInt_toInt,
      BitVec.ofInt_add _ (amount _ _), BitVec.ofInt_add, BitVec.ofInt_toInt, BitVec.ofInt_toInt]

theorem amount_append (s : α → BitVec 64) (xs ys : List α) :
    amount s (xs ++ ys) = amount s xs + amount s ys := by
  induction xs <;> simp [amount, *, Int.add_assoc]

theorem amount_perm (s : α → BitVec 64) {xs ys : List α} (h : xs.Perm ys) :
    amount s xs = amount s ys := by
  induction h with
  | nil => rfl
  | cons x _ ih => simp only [amount, ih]
  | swap => simp only [amount]; omega
  | trans _ _ h g => exact h.trans g

def Fits (z : Int) : Prop := -2^63 ≤ z ∧ z < 2^63

/-- Permutation preserves multiplicity. Only each final partial sum must
fit before widening. Intermediate word additions may wrap. -/
def Partition (s : α → BitVec 64) (split : List α → List (List α)) : Prop :=
  ∀ xs, (split xs).flatten.Perm xs ∧ ∀ ys ∈ split xs, Fits (amount s ys)

/-- The chunk assumption has a witness for every sample count. -/
theorem singles (s : α → BitVec 64) : Partition s (fun xs => xs.map (fun x => [x])) := by
  intro xs
  constructor
  · have h : (xs.map (fun x => [x])).flatten = xs := by
      induction xs <;> simp [*]
    rw [h]
  · intro ys h
    obtain ⟨x, _, rfl⟩ := List.mem_map.mp h
    rw [amount, amount, Int.add_zero]
    exact ⟨BitVec.le_toInt _, BitVec.toInt_lt⟩

def combine (e : Body k) (i : Fin k) : List (List (Inputs k)) → Int
  | [] => 0
  | xs :: rest => (run e i (0#64) xs).toInt + combine e i rest

theorem combined {e : Body k} {i : Fin k} {s : Inputs k → BitVec 64}
    (h : Reduces e i s) (chunks : List (List (Inputs k)))
    (fits : ∀ ys ∈ chunks, Fits (amount s ys)) :
    combine e i chunks = amount s chunks.flatten := by
  induction chunks with
  | nil => rfl
  | cons ys rest ih =>
    rw [List.forall_mem_cons] at fits
    rw [combine, h, BitVec.toInt_zero, Int.zero_add, BitVec.toInt_ofInt_eq_self (by decide)
      fits.1.1 fits.1.2, ih fits.2, List.flatten_cons, amount_append]

def signal (s : α → BitVec 64) (x : α) : Rat := (s x).toInt

def estimate (e : Body k) (i : Fin k) (split : List (Inputs k) → List (List (Inputs k)))
    (xs : List (Inputs k)) : Rat :=
  (combine e i (split xs) : Rat) / xs.length

theorem estimates {e : Body k} {i : Fin k} {s : Inputs k → BitVec 64}
    {split : List (Inputs k) → List (List (Inputs k))} (h : Reduces e i s)
    (valid : Partition s split) :
    estimate e i split = average (signal s) := by
  funext xs
  rw [estimate, combined h _ (valid xs).2, amount_perm s (valid xs).1, average]
  have eq : (amount s xs : Rat) = total (signal s) xs := by
    induction xs <;> simp [amount, signal, total, *]
  rw [eq]

structure Statistics (p : Population α) (s : α → Rat) (view : List α → Rat) : Prop where
  unbiased : ∀ n : Nat, 0 < n → iid p n view = mean p s
  error : ∀ n : Nat, 0 < n → iid p n (loss p s view) = variance p s / n
  converges : ∀ ε : Rat, 0 < ε → ∃ k : Nat, ∀ n : Nat, k ≤ n → 0 < n ∧
    iid p n (fun xs => (view xs - mean p s).abs) < ε

/-- The observable is a per-coordinate image over finite exposures.
The reference controls the target signal. Changing the implementation
cannot change the target or excuse a failed observation. -/
structure Image (m : Model) (g : Group) (spec : Body k) (entries : List (Body k))
    (i : Fin k) : Prop where
  additive : Adds spec i
  converges : Consistent (signal (sample spec i))
  exact : ∀ f ∈ m.groupFns g, ∃ e ∈ entries, e.fn = f ∧
    Reduces e i (sample spec i) ∧
    ∀ split, Partition (sample spec i) split →
      (∀ p, Statistics p (signal (sample spec i)) (estimate e i split)) ∧
      ∀ {ι : Type} {scene : ι → Population (Inputs k)}
        {view : ι → List (Inputs k) → Option Rat} {n : Nat} {δ : Rat},
        Close scene (estimate e i split) view n δ →
        Allowed scene (signal (sample spec i)) view n δ
  allowed : ∀ {ι : Type} {scene : ι → Population (Inputs k)}
    {view : ι → List (Inputs k) → Option Rat} {n : Nat} {δ : Rat},
    Allowed scene (signal (sample spec i)) view n δ → 0 < n → ∀ j,
    iid (scene j) n (loss (scene j) (signal (sample spec i)) (fun xs => (view j xs).getD 0)) ≤
      2 * (variance (scene j) (signal (sample spec i)) / (n : Rat)) + 2 * (δ * δ)

theorem checked {m : Model} {g : Group} {spec : Body k} {entries : List (Body k)}
    {i : Fin k} (law : Refines m g spec entries) (add : Adds spec i) :
    Image m g spec entries i := by
  refine ⟨add, consistent _, ?_, fun ok hn j => image_error ok hn j⟩
  intro f member
  obtain ⟨e, he, eq, agree⟩ := law.2 f member
  have h := reduce add agree
  refine ⟨e, he, eq, h, ?_⟩
  intro split valid
  rw [estimates h valid]
  refine ⟨?_, fun close => close⟩
  intro p
  exact ⟨fun _ hn => unbiased _ _ hn, fun _ hn => mse _ _ hn, converges _ _⟩

end HaleIR.Sampling
