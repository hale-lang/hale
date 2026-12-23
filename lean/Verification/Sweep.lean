/- Ordered observations of a finite family of sampled reductions.
   The input tape records successive answers to bounded random calls.
   Drawing the tape according to the stated law is a host obligation. -/
namespace HaleIR.Sampling

abbrev Position := List Nat
abbrev Tape := Position → List Nat

/-- Outer ranges vary slowest, matching an ordinary nested for loop. -/
def positions : List Nat → List Position
  | [] => [[]]
  | width :: rest => (List.range width).flatMap fun i => (positions rest).map (i :: ·)

structure Sweep (k : Nat) where
  prefixLines : List String
  axes : List Nat
  draws : Nat
  domain : Nat
  positive : 0 < domain
  slot : Fin k
  update : Body k
  args : Fin k → Expr (axes.length + 1) .word

variable {k : Nat}

/-- A relation on observations. Order and count of the reference
    coordinates are supplied separately from either implementation. -/
def MatchesOutput (header : List String) (points : List Position)
    (signalAt : Position → Nat → BitVec 64) (t : Tape) (out : Option (List String)) : Prop :=
  out = some (header ++ points.map (fun p => toString (amount (signalAt p) (t p))))

/-- Decoded numerical observations must be present at every requested
    coordinate. A tolerance does not excuse a missing output. -/
def WithinImage (points : List Position) (base : Population Nat)
    (ideal : Position → List Nat → Rat) (observed : Position → List Nat → Option Rat)
    (n : Nat) (δ : Rat) : Prop :=
  0 ≤ δ ∧ ∀ p ∈ points,
    Close (fun _ : Unit => base) (ideal p) (fun _ => observed p) n δ

def ImageBound (points : List Position) (base : Population Nat)
    (s : Position → Nat → Rat) (observed : Position → List Nat → Option Rat)
    (n : Nat) (δ : Rat) : Prop :=
  WithinImage points base (fun p => average (s p)) observed n δ ∧
  total (fun p => iid base n (loss base (s p) (fun xs => (observed p xs).getD 0))) points ≤
    2 * (total (fun p => variance base (s p)) points / n) + 2 * (δ * δ) * points.length

theorem numerical_bound {n : Nat} {δ : Rat} {points : List Position} {base : Population Nat}
    {s : Position → Nat → Rat} {observed : Position → List Nat → Option Rat}
    {implementation : Position → List Nat → Rat}
    (decode : ∀ p xs, xs.length = n → implementation p xs = average (s p) xs)
    (ok : WithinImage points base implementation observed n δ) (positive : 0 < n) :
    ImageBound points base s observed n δ := by
  have allowed : WithinImage points base (fun p => average (s p)) observed n δ := by
    refine ⟨ok.1, ?_⟩
    intro p mem
    refine ⟨ok.1, ?_⟩
    intro i xs len support
    obtain ⟨y, out, err⟩ := (ok.2 p mem).2 i xs len support
    rw [decode p xs len] at err
    exact ⟨y, out, err⟩
  refine ⟨allowed, ?_⟩
  have bound : total (fun p => iid base n (loss base (s p) (fun xs => (observed p xs).getD 0))) points ≤
      total (fun p => 2 * (variance base (s p) / n) + 2 * (δ * δ)) points := by
    apply total_mono
    intro p mem
    exact image_error (s := s p) (allowed.2 p mem) positive ()
  rw [total_add, total_const, total_scale] at bound
  have eq : total (fun p => variance base (s p) / n) points =
      total (fun p => variance base (s p)) points / (n : Rat) := by
    simp only [Rat.div_def]
    rw [Rat.mul_comm, ← total_scale]
    simp only [Rat.mul_comm]
  rw [eq] at bound
  exact bound

namespace Sweep

def population (d : Sweep k) : Population Nat :=
  ⟨List.range d.domain, List.length_pos_iff.mp (by rw [List.length_range]; exact d.positive)⟩

def rows (d : Sweep k) := positions d.axes

def valid (d : Sweep k) (t : Tape) : Prop :=
  ∀ p ∈ d.rows, (t p).length = d.draws ∧ ∀ r ∈ t p, r < d.domain

def environment (d : Sweep k) (p : Position) (r : Nat) : Inputs k :=
  fun i => eval (fun j => BitVec.ofNat 64 ((r :: p).getD j.val 0)) (d.args i)

/-- The operational result uses the member called by the loop. -/
def pixel (d : Sweep k) (p : Position) (xs : List Nat) : Int :=
  (run d.update d.slot 0 (xs.map (d.environment p))).toInt

def lines (d : Sweep k) (value : Position → Int) : List String :=
  d.prefixLines ++ d.rows.map (fun p => toString (value p))

def output (d : Sweep k) (t : Tape) : List String :=
  d.lines (fun p => d.pixel p (t p))

/-- The reference defines the signal at every position and draw. -/
def source (d : Sweep k) (spec : Body k) (p : Position) (r : Nat) : BitVec 64 :=
  sample spec d.slot (d.environment p r)

def target (d : Sweep k) (spec : Body k) (p : Position) : Nat → Rat :=
  signal (d.source spec p)

/-- Count only successful observations. The order, multiplicity and
    exact printed totals must agree for the entire output. -/
def matchesOutput (d : Sweep k) (spec : Body k) (t : Tape) (out : Option (List String)) : Prop :=
  MatchesOutput d.prefixLines d.rows (d.source spec) t out

/-- Repeat the same executable reduction on successive groups of
    draws, widening the printed totals before recombining them. -/
def frames (d : Sweep k) (p : Position) : Nat → List Nat → Int
  | 0, _ => 0
  | rounds + 1, xs => d.pixel p (xs.take d.draws) + d.frames p rounds (xs.drop d.draws)

def normalized (d : Sweep k) (p : Position) (rounds : Nat) (xs : List Nat) : Rat :=
  (d.frames p rounds xs : Rat) / xs.length

def squared (d : Sweep k) (spec : Body k) (rounds : Nat) : Rat :=
  total (fun p => iid d.population (rounds * d.draws)
    (loss d.population (d.target spec p) (d.normalized p rounds))) d.rows

def absolute (d : Sweep k) (spec : Body k) (rounds : Nat) (p : Position) : Rat :=
  iid d.population (rounds * d.draws) (fun xs =>
    (d.normalized p rounds xs - mean d.population (d.target spec p)).abs)

end Sweep

/-- Both the deterministic execution and statistical properties of
    all coordinates. Each coordinate has the stated product marginal.
    No independence between coordinates is used. -/
structure Rendered (d : Sweep k) (spec : Body k) : Prop where
  positive : 0 < d.draws
  pixel : ∀ p xs, xs.length = d.draws → d.pixel p xs = amount (d.source spec p) xs
  output : ∀ t, d.valid t → d.matchesOutput spec t (some (d.output t))
  decode : ∀ rounds p xs, xs.length = rounds * d.draws →
    d.normalized p rounds xs = average (d.target spec p) xs
  numerical : ∀ {rounds} {δ : Rat} {observed}, 0 < rounds →
    WithinImage d.rows d.population (fun p => d.normalized p rounds) observed (rounds * d.draws) δ →
    ImageBound d.rows d.population (d.target spec) observed (rounds * d.draws) δ
  unbiased : ∀ rounds, 0 < rounds → ∀ p,
    iid d.population (rounds * d.draws) (d.normalized p rounds) = mean d.population (d.target spec p)
  squared : ∀ rounds, 0 < rounds → d.squared spec rounds =
    total (fun p => variance d.population (d.target spec p)) d.rows / (↑(rounds * d.draws) : Rat)
  converges : ∀ ε : Rat, 0 < ε → ∃ b : Nat, ∀ rounds : Nat, b ≤ rounds → 0 < rounds ∧
    total (d.absolute spec rounds) d.rows < ε

namespace Sweep

variable {d : Sweep k} {spec : Body k}

theorem amount_map (s : Inputs k → BitVec 64) (p : Position) (xs : List Nat) :
    amount s (xs.map (d.environment p)) = amount (fun r => s (d.environment p r)) xs := by
  induction xs <;> simp [amount, *]

theorem decode_frames
    (one : ∀ p xs, xs.length = d.draws → d.pixel p xs = amount (d.source spec p) xs)
    (rounds : Nat) (p : Position) (xs : List Nat) (len : xs.length = rounds * d.draws) :
    d.normalized p rounds xs = average (d.target spec p) xs := by
  have whole : d.frames p rounds xs = amount (d.source spec p) xs := by
    induction rounds generalizing xs with
    | zero =>
      have : xs = [] := List.eq_nil_of_length_eq_zero (by simpa using len)
      rw [this, frames, amount]
    | succ n ih =>
      rw [Nat.succ_mul] at len
      rw [frames, one _ _ (by rw [List.length_take]; omega),
        ih _ (by rw [List.length_drop]; omega), ← amount_append, List.take_append_drop]
  rw [normalized, whole, average]
  have sum : (amount (d.source spec p) xs : Rat) = total (d.target spec p) xs := by
    clear len whole
    induction xs <;> simp [amount, total, target, signal, *]
  rw [sum]

theorem image_limit
    (positive : 0 < d.draws)
    (decode : ∀ rounds p xs, xs.length = rounds * d.draws →
      d.normalized p rounds xs = average (d.target spec p) xs)
    (ps : List Position) (ε : Rat) (pos : 0 < ε) :
    ∃ b : Nat, ∀ rounds : Nat, b ≤ rounds → 0 < rounds ∧ total (d.absolute spec rounds) ps < ε := by
  induction ps generalizing ε with
  | nil => exact ⟨1, fun _ h => ⟨h, pos⟩⟩
  | cons p ps ih =>
    have half : 0 < ε / 2 := by grind
    obtain ⟨a, rest⟩ := ih (ε / 2) half
    obtain ⟨b, here⟩ := converges d.population (d.target spec p) (ε / 2) half
    refine ⟨max a b, ?_⟩
    intro n bound
    obtain ⟨pn, small⟩ := rest n (by omega)
    have nb : n ≤ n * d.draws := by simpa using Nat.mul_le_mul_left n positive
    have h := (here (n * d.draws) (by omega)).2
    have eq : d.absolute spec n p = iid d.population (n * d.draws)
        (fun xs => (average (d.target spec p) xs - mean d.population (d.target spec p)).abs) := by
      apply iid_ext
      intro xs len
      rw [decode n p xs len]
    refine ⟨pn, ?_⟩
    rw [total, eq]
    grind

theorem certified {m : Model} {g : Group} {entries : List (Body k)}
    {lo hi : Int} {limit : Nat}
    (image : Image m g spec entries d.slot)
    (room : Capacity (sample spec d.slot) lo hi limit)
    (selected : d.update.fn ∈ m.groupFns g)
    (unique : entries.filter (fun row => decide (row.fn = d.update.fn)) = [d.update])
    (bound : 0 < d.draws ∧ d.draws ≤ limit) :
    Rendered d spec := by
  obtain ⟨other, mem, id, sums, _⟩ := image.exact d.update.fn selected
  have same : other ∈ entries.filter (fun row => decide (row.fn = d.update.fn)) :=
    List.mem_filter.mpr ⟨mem, decide_eq_true id⟩
  rw [unique, List.mem_singleton] at same
  subst other
  have one (p : Position) (xs : List Nat) (len : xs.length = d.draws) :
      d.pixel p xs = amount (d.source spec p) xs := by
    have fits := room.fits (xs.map (d.environment p)) (by rw [List.length_map, len]; exact bound.2)
    rw [pixel, sums, zero_word, BitVec.toInt_zero, Int.zero_add,
      BitVec.toInt_ofInt_eq_self (by decide) fits.1 fits.2, amount_map]
    rfl
  have decode := decode_frames one
  refine ⟨bound.1, one, ?_, decode, ?_, ?_, ?_, image_limit bound.1 decode d.rows⟩
  · intro t valid
    unfold matchesOutput MatchesOutput output lines
    rw [List.map_congr_left (fun p h => congrArg toString (one p (t p) (valid p h).1))]
  · intro n δ observed pos ok
    exact numerical_bound (decode n) ok (Nat.mul_pos pos bound.1)
  · intro n pos p
    exact (iid_ext _ _ (fun xs len => decode n p xs len)).trans
      (unbiased _ _ (Nat.mul_pos pos bound.1))
  · intro n pos
    have eq (p : Position) :
        iid d.population (n * d.draws)
          (loss d.population (d.target spec p) (d.normalized p n)) =
        variance d.population (d.target spec p) / (↑(n * d.draws) : Rat) := by
      refine Eq.trans ?_ (mse d.population (d.target spec p) (Nat.mul_pos pos bound.1))
      apply iid_ext
      intro xs len
      simp only [loss, decode n p xs len]
    unfold squared
    simp only [eq, Rat.div_def]
    rw [Rat.mul_comm, ← total_scale]
    simp only [Rat.mul_comm]

end Sweep
end HaleIR.Sampling
