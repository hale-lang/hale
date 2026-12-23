/- Finite host populations. Require the product multiset separately at
   each coordinate. Seeds may be shared freely between coordinates. -/
namespace HaleIR.Sampling.Marginal

variable {α β : Type}

def product (p : Population α) : Nat → List (List α)
  | 0 => [[]]
  | n + 1 => p.values.flatMap fun a => (product p n).map (a :: ·)

theorem len_flat (xs : List α) (g : α → List β) (n : Nat)
    (h : ∀ x, (g x).length = n) : (xs.flatMap g).length = xs.length * n := by
  induction xs <;> simp [*, Nat.succ_mul] <;> omega

theorem total_map (xs : List α) (g : α → β) (f : β → Rat) :
    total f (xs.map g) = total (fun x => f (g x)) xs := by
  induction xs <;> simp [total, *]

theorem total_append (xs ys : List α) (f : α → Rat) :
    total f (xs ++ ys) = total f xs + total f ys := by
  induction xs <;> simp [total, *] <;> grind

theorem total_flat (xs : List α) (g : α → List β) (f : β → Rat) :
    total f (xs.flatMap g) = total (fun x => total f (g x)) xs := by
  induction xs <;> simp [total, total_append, *]

theorem total_perm {xs ys : List α} (h : xs.Perm ys) (f : α → Rat) :
    total f xs = total f ys := by
  induction h <;> simp [total, *] <;> grind

theorem enumerated (p : Population α) (n : Nat) (f : List α → Rat) :
    total f (product p n) = (product p n).length * iid p n f := by
  induction n generalizing f with
  | zero => simp [product, total, iid, Rat.add_zero]
  | succ n ih =>
    rw [product, iid, len_flat p.values (fun a => (product p n).map (a :: ·))
      (product p n).length (fun _ => List.length_map _)]
    simp only [total_flat, total_map, ih, total_scale, mean, Rat.natCast_mul]
    have h := Rat.div_mul_cancel (a := total (fun a => iid p n (fun xs => f (a :: xs))) p.values)
      (Rat.ne_of_gt (count_pos p))
    grind

/-- A finite witness can be checked with decidable permutation. The
    multiplicity permits extra seed state and arbitrary ordering. -/
abbrev Histogram (p : Population α) (n : Nat) (seeds : Population β)
    (draw : β → List α) (copies : Nat) : Prop :=
  (seeds.values.map draw).Perm ((List.range copies).flatMap fun _ => product p n)

def Balanced (p : Population α) (n : Nat) (seeds : Population β) (draw : β → List α) : Prop :=
  ∃ copies : Nat, Histogram p n seeds draw copies

variable {p : Population α} {n : Nat} {seeds : Population β} {draw : β → List α}

theorem transfer (h : Balanced p n seeds draw) (f : List α → Rat) :
    mean seeds (fun s => f (draw s)) = iid p n f := by
  obtain ⟨m, perm⟩ := h
  have size := perm.length_eq
  rw [List.length_map, len_flat _ _ (product p n).length (fun _ => rfl)] at size
  have sum : total (fun s => f (draw s)) seeds.values = iid p n f * seeds.values.length := by
    rw [← total_map, total_perm perm, total_flat, total_const, size, Rat.natCast_mul, enumerated]
    grind
  unfold mean
  rw [sum, Rat.mul_div_cancel (Rat.ne_of_gt (count_pos seeds))]

theorem supported {xs : List α} (h : xs ∈ product p n) :
    xs.length = n ∧ ∀ x ∈ xs, x ∈ p.values := by
  induction n generalizing xs with
  | zero =>
    simp [product] at h
    simp [h]
  | succ n ih =>
    obtain ⟨a, ha, ys, hy, eq⟩ := (show ∃ a ∈ p.values, ∃ ys ∈ product p n,
        a :: ys = xs by simpa only [product, List.mem_flatMap, List.mem_map] using h)
    subst xs
    simpa [ha, (ih hy).1] using (ih hy).2

theorem valid (h : Balanced p n seeds draw) {s : β} (hs : s ∈ seeds.values) :
    (draw s).length = n ∧ ∀ x ∈ draw s, x ∈ p.values := by
  obtain ⟨m, perm⟩ := h
  have member := perm.mem_iff.mp (List.mem_map.mpr ⟨s, hs, rfl⟩)
  obtain ⟨_, _, ok⟩ := List.mem_flatMap.mp member
  exact supported ok

theorem present (p : Population α) (n : Nat) : product p n ≠ [] := by
  induction n with
  | zero => simp [product]
  | succ n ih =>
    obtain ⟨a, ha⟩ := List.exists_mem_of_ne_nil _ p.nonempty
    obtain ⟨xs, hx⟩ := List.exists_mem_of_ne_nil _ ih
    exact List.ne_nil_of_mem (show a :: xs ∈ product p (n+1) from
      List.mem_flatMap.mpr ⟨a, ha, List.mem_map.mpr ⟨xs,hx,rfl⟩⟩)

theorem identity (p : Population α) (n : Nat) :
    Balanced p n ⟨product p n, present p n⟩ id := by
  refine ⟨1, ?_⟩
  simp [Histogram, List.range_succ]

theorem mean_mono {s t : β → Rat} (h : ∀ x ∈ seeds.values, s x ≤ t x) :
    mean seeds s ≤ mean seeds t := by
  simp only [mean, Rat.div_def]
  exact Rat.mul_le_mul_of_nonneg_right (total_mono h) (Rat.le_of_lt (Rat.inv_pos.mpr (count_pos seeds)))

theorem mean_total (seeds : Population β) (xs : List α) (cost : β → α → Rat) :
    mean seeds (fun s => total (cost s) xs) = total (fun x => mean seeds (fun s => cost s x)) xs := by
  induction xs <;> simp only [total, mean_const, mean_add, *]

open Visibility Visibility.Orthographic

variable {k : Nat} {d : Sweep k} {spec : Body k} {c : Camera} {cap f : Nat}
variable {gen : β → Tape}

def Law (d : Sweep k) (f : Nat) (seeds : Population β) (gen : β → Tape) : Prop :=
  ∀ p ∈ d.rows, Balanced d.population (f * d.draws) seeds (fun s => gen s p)

theorem supported_tape (h : Law d 1 seeds gen) {s : β} (hs : s ∈ seeds.values) :
    d.valid (gen s) := by
  intro p hp
  obtain ⟨length, mem⟩ := valid (h p hp) hs
  exact ⟨by simpa using length, fun r hr => List.mem_range.mp (mem r hr)⟩

def accepts (actual : Option Rat) (target δ : Rat) : Bool :=
  actual.any fun y => decide ((y - target).abs ≤ δ)

theorem accepted {actual : Option Rat} {target δ : Rat}
    (h : accepts actual target δ = true) :
    ∃ y, actual = some y ∧ (y - target).abs ≤ δ := by
  cases actual with
  | none => simp [accepts] at h
  | some y => exact ⟨y, rfl, of_decide_eq_true h⟩

/-- An external observer may depend on all hidden state of the seed,
    including decisions at other coordinates. Every supported observation
    has to be successful. -/
def Reads (c : Camera) (seeds : Population β) (gen : β → Tape)
    (actual : β → Position → Option Rat) (δ : Rat) : Prop :=
  0 ≤ δ ∧ c.Spatial ∧ ∀ s ∈ seeds.values, ∀ p ∈ positions c.axes,
    accepts (actual s p) (average (c.signal p) (gen s p)) δ = true

/-- No accepted population can omit every reading. In particular each
    seed supplies a value at the coordinate with all indices zero. -/
theorem Reads.atOrigin {actual : β → Position → Option Rat} {δ : Rat}
    (ok : Reads c seeds gen actual δ) {s : β} (hs : s ∈ seeds.values) :
    ∃ y, actual s (List.replicate c.axes.length 0) = some y := by
  obtain ⟨y, present, _⟩ := accepted (ok.2.2 s hs _ (origin_mem ok.2.1.2))
  exact ⟨y, present⟩

def risk (c : Camera) (seeds : Population β) (value : β → Position → Rat)
    (cost : Rat → Rat) : Rat :=
  mean seeds (fun s => total (fun p => cost (value s p - c.target p)) (positions c.axes))

def normalized (d : Sweep k) (f : Nat) (gen : β → Tape) (s : β) (p : Position) :=
  d.normalized p f (gen s p)

theorem exact_risk (layout : Layout c d cap) (law : Law d f seeds gen) (cost : Rat → Rat) :
    risk c seeds (normalized d f gen) cost =
    total (fun p => iid d.population (f * d.draws)
      (fun xs => cost (d.normalized p f xs - c.target p))) (positions c.axes) := by
  unfold risk
  rw [mean_total, layout.1]
  apply total_eq
  intro p hp
  exact transfer (law p hp) (fun xs => cost (d.normalized p f xs - c.target p))

theorem risk_bound {value ideal : β → Position → Rat} {a b : Rat} {cost : Rat → Rat}
    (h : ∀ s ∈ seeds.values, ∀ p ∈ positions c.axes,
      cost (value s p - c.target p) ≤ a * cost (ideal s p - c.target p) + b) :
    risk c seeds value cost ≤ a * risk c seeds ideal cost + b * (positions c.axes).length := by
  have lifted (s) (hs : s ∈ seeds.values) :
      total (fun p => cost (value s p - c.target p)) (positions c.axes) ≤
        a * total (fun p => cost (ideal s p - c.target p)) (positions c.axes) +
          b * (positions c.axes).length := by
    rw [← total_scale, ← total_const, ← total_add]
    exact total_mono (h s hs)
  unfold risk
  rw [← mean_scale, ← mean_const seeds (b * _), ← mean_add]
  exact mean_mono lifted

variable {actual : β → Position → Option Rat} {δ : Rat}

def read (actual : β → Position → Option Rat) (s : β) (p : Position) : Rat :=
  (actual s p).getD 0

theorem normalized_signal (cam : Orthographic.Certified c d spec cap) (model : Rendered d spec)
    (law : Law d f seeds gen) {s : β} (hs : s ∈ seeds.values)
    {p : Position} (hp : p ∈ positions c.axes) :
    normalized d f gen s p = average (c.signal p) (gen s p) := by
  rw [cam.layout.1] at hp
  obtain ⟨length, support⟩ := valid (law p hp) hs
  have point : total (c.signal p) (gen s p) = total (d.target spec p) (gen s p) := by
    apply total_eq
    intro r hr
    unfold Camera.signal
    rw [(cam.intersections p hp r (support r hr)).2.2]
    rfl
  unfold normalized
  rw [model.decode f p _ length]
  unfold average
  rw [point]

theorem measured (cam : Orthographic.Certified c d spec cap) (model : Rendered d spec)
    (law : Law d f seeds gen) (ok : Reads c seeds gen actual δ)
    {s : β} (hs : s ∈ seeds.values) {p : Position} (hp : p ∈ positions c.axes) :
    (read actual s p - normalized d f gen s p).abs ≤ δ := by
  obtain ⟨y, out, err⟩ := accepted (ok.2.2 s hs p hp)
  unfold read
  rw [out, Option.getD_some, normalized_signal cam model law hs hp]
  exact err

theorem squared (cam : Orthographic.Certified c d spec cap) (model : Rendered d spec)
    (law : Law d f seeds gen) (ok : Reads c seeds gen actual δ) :
    risk c seeds (read actual) (fun x => x*x) ≤
      2 * d.squared spec f + 2 * (δ * δ) * (positions c.axes).length := by
  have eq : risk c seeds (normalized d f gen) (fun x => x*x) = d.squared spec f := by
    rw [exact_risk cam.layout law]
    exact cam.error f
  rw [← eq]
  apply risk_bound
  intro s hs p hp
  exact triangle_sq _ _ _ _ (measured cam model law ok hs hp)

theorem absolute (cam : Orthographic.Certified c d spec cap) (model : Rendered d spec)
    (law : Law d f seeds gen) (ok : Reads c seeds gen actual δ) :
    risk c seeds (read actual) Rat.abs ≤ c.absolute d.population (f * d.draws)
      (fun p => d.normalized p f) + δ * (positions c.axes).length := by
  have h := risk_bound (c := c) (seeds := seeds) (ideal := normalized d f gen)
    (value := read actual) (cost := Rat.abs) (a := 1) (b := δ) (by
      intro s hs p hp
      rw [Rat.one_mul, Rat.add_comm]
      exact triangle _ _ _ _ (measured cam model law ok hs hp))
  rw [Rat.one_mul, exact_risk cam.layout law] at h
  exact h

def Consistent (c : Camera) (d : Sweep k) : Prop :=
  ∀ {γ : Type} {population : Nat → Population γ} {request : Nat → γ → Tape}
    {view : Nat → γ → Position → Option Rat} {tol : Nat → Rat},
    (∀ f, 0 < f → Law d f (population f) (request f)) →
    (∀ f, 0 < f → Reads c (population f) (request f) (view f) (tol f)) →
    Vanishes tol →
    Vanishes fun f => risk c (population f) (read (view f)) Rat.abs

theorem consistent (cam : Orthographic.Certified c d spec cap) (model : Rendered d spec) :
    Consistent c d := by
  intro γ population request view tol law ok tight ε pos
  have half : 0 < ε/2 := by grind
  obtain ⟨a, ideal⟩ := cam.converges (ε/2) half
  obtain ⟨b, extra⟩ := aggregate (positions c.axes) tight (ε/2) half
  refine ⟨1 + max a b, ?_⟩
  intro n hn
  have h := absolute cam model (law n (by omega)) (ok n (by omega))
  have exact := ideal n (by omega)
  have more := extra n (by omega)
  dsimp only at more exact ⊢
  rw [total_const] at more
  grind

/-- A concrete witness for the joint law reuses the same product
    tape at every pixel. No independence between pixels is required. -/
def shared (d : Sweep k) (f : Nat) : Population (List Nat) :=
  ⟨product d.population (f * d.draws), present _ _⟩

/-- Substitution at the same successful line-output interface.
    Invalid tapes are outside both command domains. A failing host
    operation would need a separate effect trace. -/
structure Agreement {m : Nat} (a : Sweep k) (b : Sweep m) : Prop where
  lines : a.prefixLines = b.prefixLines
  order : a.rows = b.rows
  requests : a.draws = b.draws
  domain : a.domain = b.domain
  accepted : ∀ t, a.valid t ↔ b.valid t
  output : ∀ t, a.valid t → a.output t = b.output t

theorem compare {m j : Nat} {b : Sweep m} {reference : Body m}
    (left : Orthographic.Certified c d spec cap)
    (right : Orthographic.Certified c b reference j)
    (prefixEq : d.prefixLines = b.prefixLines) (count : d.draws = b.draws) : Agreement d b := by
  have order : d.rows = b.rows := by
    unfold Sweep.rows
    rw [← left.layout.1, right.layout.1]
  have dom := left.layout.2.2.2.1.symm.trans right.layout.2.2.2.1
  have accepted : ∀ t, d.valid t ↔ b.valid t := by
    intro t
    unfold Sweep.valid
    rw [order, count, dom]
  refine ⟨prefixEq, order, count, dom, accepted, ?_⟩
  intro t ok
  have a := left.output t ok
  have h := right.output t ((accepted t).mp ok)
  rw [prefixEq] at a
  exact Option.some.inj (a.2.trans h.2.symm)

structure Transfer (c : Camera) (d : Sweep k) (spec : Body k) : Prop where
  substitute : ∀ {m j : Nat} {b : Sweep m} {reference : Body m},
    Orthographic.Certified c b reference j → d.prefixLines = b.prefixLines →
    d.draws = b.draws → Agreement d b
  witness : ∀ f, Law d f (shared d f) (fun xs _ => xs)
  output : ∀ {γ : Type} {pop : Population γ} {g}, Law d 1 pop g →
    ∀ s ∈ pop.values, c.matches d.prefixLines (g s) (some (d.output (g s)))
  signalAt : ∀ {γ : Type} {pop : Population γ} {g f}, Law d f pop g →
    ∀ {s}, s ∈ pop.values → ∀ {p}, p ∈ positions c.axes →
      normalized d f g s p = average (c.signal p) (g s p)
  unbiased : ∀ {γ : Type} {pop : Population γ} {g f}, Law d f pop g → 0 < f →
    ∀ p ∈ d.rows, mean pop (fun s => normalized d f g s p) = c.target p
  error : ∀ {γ : Type} {pop : Population γ} {g f}, Law d f pop g →
    risk c pop (normalized d f g) (fun x => x*x) = d.squared spec f
  origin : ∀ {γ : Type} {pop : Population γ} {g view δ}, Reads c pop g view δ →
    ∀ s ∈ pop.values, ∃ y, view s (List.replicate c.axes.length 0) = some y
  success : ∀ {γ : Type} {pop : Population γ} {g view δ}, Reads c pop g view δ →
    ∀ s ∈ pop.values, ∀ p ∈ positions c.axes, view s p ≠ none
  numerical : ∀ {γ : Type} {pop : Population γ} {g f view δ},
    Law d f pop g → Reads c pop g view δ →
    risk c pop (read view) (fun x => x*x) ≤
      2 * d.squared spec f + 2 * (δ * δ) * (positions c.axes).length
  converges : Consistent c d

theorem certified (cam : Orthographic.Certified c d spec cap) (model : Rendered d spec) :
    Transfer c d spec := by
  refine ⟨compare cam, fun _ _ _ => identity _ _, ?_, normalized_signal cam model,
    ?_, ?_, ?_, ?_, squared cam model, consistent cam model⟩
  · intro γ pop g law s hs
    exact cam.output _ (supported_tape law hs)
  · intro γ pop g f law pos p hp
    exact (transfer (law p hp) (d.normalized p f)).trans (cam.unbiased p hp f pos)
  · intro γ pop g f law
    rw [exact_risk cam.layout law]
    exact cam.error f
  · intro γ pop g view δ ok s hs
    exact ok.atOrigin hs
  · intro γ pop g view δ ok s hs p hp
    obtain ⟨y, out, _⟩ := accepted (ok.2.2 s hs p hp)
    rw [out]
    simp

end HaleIR.Sampling.Marginal
