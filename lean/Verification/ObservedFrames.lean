/- Read the signed totals from the ordered host records. A failed frame,
   missing line or incomplete history never contributes a default value. -/
namespace HaleIR.Sampling.Recording

open Host

private def decimal (s : String) : Int :=
  if s.toList.take 1 = ['-'] then -(Nat.ofDigitChars 10 s.toList.tail 0 : Int)
  else Nat.ofDigitChars 10 s.toList 0

private theorem not_sign (n : Nat) : (Nat.toDigits 10 n).take 1 ≠ ['-'] := by
  intro eq
  have mem : '-' ∈ Nat.toDigits 10 n := List.mem_of_mem_take (i := 1) (by rw [eq]; simp)
  have digit := Nat.isDigit_of_mem_toDigits (by decide) (by decide) mem
  contradiction

private theorem roundtrip (z : Int) : decimal (toString z) = z := by
  rw [decimal, Int.toString_eq_repr, Int.repr_eq_ite]
  split
  · rw [Nat.toList_repr, ite_eq_right (not_sign _), Nat.ofDigitChars_ten_toDigits]
    omega
  · rw [String.toList_append, Nat.toList_repr, show "-".toList = ['-'] from rfl]
    simp only [List.cons_append, List.nil_append, List.take_succ_cons, List.take_zero,
      List.tail_cons, ite_true, Nat.ofDigitChars_ten_toDigits]
    omega

/-- Reject anything other than the canonical signed decimal spelling. -/
def parse (s : String) : Option Int :=
  let n := decimal s
  if toString n = s then some n else none

theorem parse_iff {s : String} {n : Int} : parse s = some n ↔ s = toString n := by
  constructor
  · unfold parse
    dsimp only
    split
    · intro h
      rw [← Option.some.inj h]
      exact Eq.symm ‹toString (decimal s) = s›
    · simp
  · rintro rfl
    simp only [parse, roundtrip, ite_true]

def find (p : Position) : List Position → List String → Option Int
  | a :: ps, line :: tail => if p = a then parse line else find p ps tail
  | _, _ => none

theorem find_map (ps : List Position) (value : Position → Int) (p : Position) (hp : p ∈ ps) :
    find p ps (ps.map fun a => toString (value a)) = some (value p) := by
  induction ps with
  | nil => contradiction
  | cons a ps ih =>
    rw [List.map_cons, find]
    split
    · subst p
      exact parse_iff.mpr rfl
    · exact ih ((List.mem_cons.mp hp).resolve_left ‹p ≠ a›)

variable {k : Nat} {σ ε : Type} {d : Sweep k} {spec : Body k}
variable {h : Driver σ ε} {p : Position} {t : Tape} {f : Nat}

/-- A selected coordinate cannot hide a malformed line elsewhere.
    The header is checked separately and need not be numeric. -/
def canonical (lines : List String) : Bool :=
  lines.all fun line => (parse line).isSome

theorem canonical_map (points : List Position) (read : Position → Int) :
    canonical (points.map (fun p => toString (read p))) = true := by
  apply List.all_eq_true.mpr
  intro line mem
  obtain ⟨p, _, rfl⟩ := List.mem_map.mp mem
  rw [show parse (toString (read p)) = some (read p) from parse_iff.mpr rfl]
  rfl

def value (header : List String) (points : List Position) (p : Position)
    (out : Outcome σ ε) : Option Int :=
  let lines := out.completed.filterMap Event.written
  let data := lines.drop header.length
  if lines.take header.length = header ∧ lines.length = header.length + points.length ∧
      canonical data then
    find p points data
  else none

/-- Every normalized estimate uses unbounded addition and rational division. -/
def summed (header : List String) (points : List Position) (p : Position) :
    List (Outcome σ ε) → Option Int
  | [] => some 0
  | r :: rest => do
    let here ← value header points p r
    let later ← summed header points p rest
    return here + later

theorem malformed {header : List String} {points : List Position}
    {xs : List (Outcome σ ε)} {out line} (mem : out ∈ xs)
    (data : line ∈ (out.completed.filterMap Event.written).drop header.length)
    (bad : parse line = none) : summed header points p xs = none := by
  have reject : value header points p out = none := by
    unfold value
    dsimp only
    split
    · rename_i ok
      have found := List.all_eq_true.mp ok.2.2 line data
      simp [bad] at found
    · rfl
  induction xs with
  | nil => contradiction
  | cons head rest ih =>
    rw [summed]
    rcases List.mem_cons.mp mem with rfl | later
    · rw [reject]
      rfl
    · rw [ih later]
      cases value header points p head <;> rfl

def delivered (history : List (Outcome σ ε)) : Bool :=
  history.all (fun r => r.failure.isNone)

def decode (header : List String) (points : List Position) (draws f : Nat)
    (history : List (Outcome σ ε)) (p : Position) : Option Rat :=
  if delivered history ∧ history.length = f ∧ 0 < f ∧ 0 < draws then
    (summed header points p history).map fun n => (n : Rat) / (↑(f * draws) : Rat)
  else none

def first (d : Sweep k) (t : Tape) : Tape := fun p => (t p).take d.draws
def later (d : Sweep k) (t : Tape) : Tape := fun p => (t p).drop d.draws

/-- Repeated invocations retain the state of the previous frame. The
    first refusal stays in the history and no new frame starts after it. -/
def record (d : Sweep k) (h : Driver σ ε) : σ → Nat → Tape → List (Outcome σ ε)
  | _, 0, _ => []
  | s, n + 1, t =>
    let out := Host.run h s (schedule d (first d t))
    out :: if out.failure.isSome then [] else record d h out.state n (later d t)

def Fits (d : Sweep k) (f : Nat) (t : Tape) : Prop :=
  ∀ p ∈ d.rows, (t p).length = f * d.draws ∧ ∀ x ∈ t p, x < d.domain

theorem split_tape (ok : Fits d (f+1) t) :
    d.valid (first d t) ∧ Fits d f (later d t) := by
  constructor <;> intro p hp <;> obtain ⟨len, bound⟩ := ok p hp <;> rw [Nat.succ_mul] at len
  · exact ⟨by rw [first, List.length_take]; omega,
      fun x hx => bound x (List.mem_of_mem_take hx)⟩
  · exact ⟨by rw [later, List.length_drop]; omega,
      fun x hx => bound x (List.mem_of_mem_drop hx)⟩

theorem frame (certificate : Host.Certified d spec)
    {s : σ} {out : Outcome σ ε} (hp : p ∈ d.rows) (valid : d.valid t)
    (ran : Host.run h s (schedule d t) = out) (ok : out.failure = none) :
    value d.prefixLines d.rows p out = some (d.pixel p (t p)) := by
  have completed : out.completed = plan d spec t := by
    have obs := (certificate.outcomes valid).mp ran
    generalize plan d spec t = actions at obs ⊢
    cases obs with
    | success => rfl
    | stopped => contradiction
  unfold value
  rw [completed, ← certificate.aligned t valid, certificate.lines, Sweep.output, Sweep.lines]
  simp only [List.take_left, List.length_append, List.length_map, and_self,
    ite_true, List.drop_left, canonical_map]
  exact find_map _ _ _ hp

theorem accumulated (certificate : Host.Certified d spec)
    {s : σ} (hp : p ∈ d.rows) (valid : Fits d f t)
    (ok : delivered (record d h s f t)) :
    (record d h s f t).length = f ∧
      summed d.prefixLines d.rows p (record d h s f t) = some (d.frames p f (t p)) := by
  induction f generalizing s t with
  | zero => exact ⟨rfl,rfl⟩
  | succ n ih =>
    simp only [record] at ok ⊢
    generalize ran : Host.run h s (schedule d (first d t)) = out at ok ⊢
    simp only [delivered, List.all_cons, Bool.and_eq_true, Option.isNone_iff_eq_none] at ok
    obtain ⟨good, tail⟩ := ok
    simp only [good, Option.isSome_none, Bool.false_eq_true, ite_false] at tail ⊢
    obtain ⟨len, sum⟩ := ih (split_tape valid).2 tail
    rw [List.length_cons, len, summed, frame certificate hp (split_tape valid).1 ran good, sum]
    exact ⟨rfl,rfl⟩

theorem normalized (model : Rendered d spec) (trace : Host.Certified d spec)
    {s : σ} (hp : p ∈ d.rows) (positive : 0 < f) (valid : Fits d f t)
    (ok : delivered (record d h s f t)) :
    decode d.prefixLines d.rows d.draws f (record d h s f t) p =
      some (d.normalized p f (t p)) := by
  obtain ⟨len, sum⟩ := accumulated trace hp valid ok
  unfold decode
  rw [ite_eq_left (And.intro ok ⟨len, positive, model.positive⟩), sum, Sweep.normalized,
    (valid p hp).1]
  rfl

/-- Substitution preserves the post-state between successive invocations,
    including the prefix of a final frame that stopped on an error. -/
structure Equivalent {m : Nat} (a : Sweep k) (b : Sweep m) : Prop where
  tapes : ∀ n t, Fits a n t ↔ Fits b n t
  observations : ∀ {σ ε} {h : Driver σ ε} {s n t}, Fits a n t →
    record a h s n t = record b h s n t

theorem equivalent {m : Nat} {b : Sweep m} (points : d.rows = b.rows)
    (requests : d.draws = b.draws) (domain : d.domain = b.domain)
    (step : Host.Equivalent d b) : Equivalent d b := by
  constructor
  · intro n t
    unfold Fits
    rw [points, requests, domain]
  intro σ ε h s n t fits
  induction n generalizing s t with
  | zero => rfl
  | succ n ih =>
    obtain ⟨valid, rest⟩ := split_tape fits
    have start : first d t = first b t := by unfold first; rw [requests]
    have tail : later d t = later b t := by unfold later; rw [requests]
    simp only [record, step.effects h s _ valid, ← start, ← tail, ih rest]

structure Certified (d : Sweep k) : Prop where
  substitute : ∀ {m} {b : Sweep m}, d.prefixLines = b.prefixLines →
    d.rows = b.rows → d.draws = b.draws → d.domain = b.domain →
    (∀ t, d.valid t → d.output t = b.output t) → Equivalent d b
  canonical : ∀ {s n}, parse s = some n ↔ s = toString n
  refused : ∀ {σ ε} {xs : List (Outcome σ ε)} {n p}, delivered xs = false →
    decode d.prefixLines d.rows d.draws n xs p = none
  incomplete : ∀ {σ ε} {xs : List (Outcome σ ε)} {n p}, xs.length ≠ n →
    decode d.prefixLines d.rows d.draws n xs p = none
  unreadable : ∀ {σ ε} {xs : List (Outcome σ ε)} {out line n p}, out ∈ xs →
    line ∈ (out.completed.filterMap Event.written).drop d.prefixLines.length →
    parse line = none → decode d.prefixLines d.rows d.draws n xs p = none
  exact : ∀ {σ ε} {h : Driver σ ε} {s t n p}, p ∈ d.rows → 0 < n → Fits d n t →
    delivered (record d h s n t) →
    decode d.prefixLines d.rows d.draws n (record d h s n t) p =
      some (d.normalized p n (t p))

theorem certified (model : Rendered d spec) (trace : Host.Certified d spec) :
    Certified d := by
  refine ⟨?_, parse_iff, ?_, ?_, ?_, normalized model trace⟩
  · intro m b header points requests domain lines
    exact equivalent points requests domain (trace.substitute header points requests domain lines)
  · intro σ ε xs n p bad
    simp [decode, bad]
  · intro σ ε xs n p bad
    simp [decode, bad]
  · intro σ ε xs out line n p mem data bad
    simp [decode, malformed (p := p) (points := d.rows) (header := d.prefixLines) mem data bad]

end HaleIR.Sampling.Recording
