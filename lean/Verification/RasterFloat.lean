/- A linked command that shades in floating point, held to the integer
   sweep of its source.

   A reader gives an `Execution`: the header lines, the bound and the
   number of the draws of a cell, the values a draw can contribute as
   the floating-point operations the code performs and which of them
   each draw's is, the tree in which the code adds them, the scale and
   the offset of the print, the words and floating-point numbers at
   each cell, and the exit code. A cell prints its draws' values added
   along the tree, each addition rounded, then scaled and offset with a
   rounding each, and the fraction dropped. That is the shape compiled
   code has for `Int(total * g + h)` over a `Float` total, scalar or in
   the lanes of vector registers.

   The comparison is with the source's integer contribution at each
   cell and each value of the draw. Where each draw's value, scaled,
   is within `η` of it and the error of the whole sum stays below a
   half, a print that adds a half before dropping the fraction prints
   the integer sum exactly. So the lines of the linked command are the
   sweep's lines on every valid tape.

   The arithmetic is binary64's for finite results: each operation's
   exact result rounded to the nearest binary64 value, a tie to the even
   one, subnormal results included (`HaleRound.rndF`). An overflow, and
   a conversion to a word out of its range, have no value, so a cell
   that would make one has no line and fails the check. That the
   processor rounds this way in its default floating-point environment,
   and that the code computes what the reader read, are what this rests
   on. Nothing here samples tapes or assumes a probability law. -/
namespace HaleRaster
namespace Float
open HaleWord HaleIR.Sampling

/-- How the code adds a cell's draws: a tree whose leaves are draws. -/
inductive Shape where
  | draw (k : Nat)
  | add (a b : Shape)
  deriving DecidableEq, Repr

def Shape.leaves : Shape → List Nat
  | .draw k => [k]
  | .add a b => a.leaves ++ b.leaves

/-- The machine's sum: each addition rounded, in finite arithmetic. -/
def Shape.machine (vals : Nat → Rat) : Shape → Option Rat
  | .draw k => some (vals k)
  | .add a b => do HaleRound.addF (← a.machine vals) (← b.machine vals)

/-- The exact sum. -/
def Shape.exact (vals : Nat → Rat) : Shape → Rat
  | .draw k => vals k
  | .add a b => a.exact vals + b.exact vals

/-- How far the machine's sum can be from the exact one, for values of
    size at most `B`: each addition keeps what its operands were off by
    and adds a part in 2^53 of the largest its result can be, and half
    the least subnormal value. -/
def Shape.drift (B : Rat) : Shape → Rat
  | .draw _ => 0
  | .add a b => a.drift B + b.drift B +
      (((a.leaves.length + b.leaves.length : Nat) : Rat) * B + a.drift B + b.drift B) / 2^53 +
      HaleRound.tiny / 2

private theorem half_tiny : 0 ≤ HaleRound.tiny / 2 := by
  rw [Rat.div_def]; exact Rat.mul_nonneg (Rat.le_of_lt HaleRound.tiny_pos) (by decide +kernel)

private theorem leaves_cast (a b : Shape) :
    (((a.leaves.length + b.leaves.length : Nat) : Rat)) =
      (a.leaves.length : Rat) + (b.leaves.length : Rat) := by push_cast; rfl

theorem Shape.drift_nonneg (B : Rat) (B0 : 0 ≤ B) : ∀ s : Shape, 0 ≤ s.drift B := by
  intro s
  induction s with
  | draw k => simp only [Shape.drift]; exact Rat.le_refl
  | add a b iha ihb =>
    simp only [Shape.drift]
    have l : (0 : Rat) ≤ ((a.leaves.length + b.leaves.length : Nat) : Rat) * B :=
      Rat.mul_nonneg (by exact_mod_cast Nat.zero_le _) B0
    have d := HaleRound.div53_nonneg (by grind :
      (0 : Rat) ≤ ((a.leaves.length + b.leaves.length : Nat) : Rat) * B + a.drift B + b.drift B)
    have t := half_tiny
    grind

/-- Where the values are at most `B` in size and the sum stays below
    2^1024, the machine has a sum, within `drift` of the exact one. -/
theorem Shape.close (B : Rat) (vals : Nat → Rat) (B0 : 0 ≤ B) :
    ∀ (s : Shape), (∀ k ∈ s.leaves, (vals k).abs ≤ B) →
      (s.leaves.length : Rat) * B + s.drift B < HaleRound.two 1024 →
      ∃ r, s.machine vals = some r ∧ (r - s.exact vals).abs ≤ s.drift B ∧
        (s.exact vals).abs ≤ (s.leaves.length : Rat) * B := by
  intro s
  induction s with
  | draw k =>
    intro h _
    have hk := h k (by simp [Shape.leaves])
    refine ⟨vals k, rfl, ?_, ?_⟩
    · simp only [Shape.exact, Shape.drift]; rw [Rat.sub_self]; decide +kernel
    · simp only [Shape.exact, Shape.leaves, List.length_singleton]; simpa using hk
  | add a b iha ihb =>
    intro h room
    have da0 := Shape.drift_nonneg B B0 a
    have db0 := Shape.drift_nonneg B B0 b
    have la : (0 : Rat) ≤ (a.leaves.length : Rat) * B := Rat.mul_nonneg (by exact_mod_cast Nat.zero_le _) B0
    have lb : (0 : Rat) ≤ (b.leaves.length : Rat) * B := Rat.mul_nonneg (by exact_mod_cast Nat.zero_le _) B0
    have t := half_tiny
    simp only [Shape.drift, Shape.leaves, List.length_append] at room
    rw [leaves_cast] at room
    have X := HaleRound.div53_nonneg (by grind :
      (0 : Rat) ≤ ((a.leaves.length : Rat) + (b.leaves.length : Rat)) * B + a.drift B + b.drift B)
    have ea : ((a.leaves.length + b.leaves.length : Nat) : Rat) * B =
        (a.leaves.length : Rat) * B + (b.leaves.length : Rat) * B := by rw [leaves_cast]; grind
    obtain ⟨ra, ha, da, sa⟩ := iha (fun k hk => h k (by simp [Shape.leaves, hk])) (by grind)
    obtain ⟨rb, hb, db, sb⟩ := ihb (fun k hk => h k (by simp [Shape.leaves, hk])) (by grind)
    have ma : ra.abs ≤ (a.leaves.length : Rat) * B + a.drift B := by
      have t := HaleRound.abs_add (ra - a.exact vals) (a.exact vals)
      have eq : ra - a.exact vals + a.exact vals = ra := by grind
      rw [eq] at t; grind
    have mb : rb.abs ≤ (b.leaves.length : Rat) * B + b.drift B := by
      have t := HaleRound.abs_add (rb - b.exact vals) (b.exact vals)
      have eq : rb - b.exact vals + b.exact vals = rb := by grind
      rw [eq] at t; grind
    have r := HaleRound.rndF_close (ra + rb)
    have sum := HaleRound.abs_add ra rb
    have part : (ra + rb).abs / 2^53 ≤
        ((a.leaves.length : Rat) * B + (b.leaves.length : Rat) * B + a.drift B + b.drift B) / 2^53 :=
      HaleRound.div53 (by grind)
    have t1 := HaleRound.abs_add (HaleRound.rndF (ra + rb) - (ra + rb)) ((ra - a.exact vals) + (rb - b.exact vals))
    have t2 := HaleRound.abs_add (ra - a.exact vals) (rb - b.exact vals)
    have e : HaleRound.rndF (ra + rb) - (ra + rb) + ((ra - a.exact vals) + (rb - b.exact vals)) =
        HaleRound.rndF (ra + rb) - (a.exact vals + b.exact vals) := by grind
    rw [e] at t1
    have se := HaleRound.abs_add (a.exact vals) (b.exact vals)
    have eqB : ((a.leaves.length : Rat) + (b.leaves.length : Rat)) * B =
        (a.leaves.length : Rat) * B + (b.leaves.length : Rat) * B := by grind
    have close : (HaleRound.rndF (ra + rb) - (a.exact vals + b.exact vals)).abs ≤
        a.drift B + b.drift B +
          (((a.leaves.length : Rat) + (b.leaves.length : Rat)) * B + a.drift B + b.drift B) / 2^53 +
          HaleRound.tiny / 2 := by
      rw [eqB]; grind
    have big : (HaleRound.rndF (ra + rb)).abs < HaleRound.two 1024 := by
      have t3 := HaleRound.abs_add (HaleRound.rndF (ra + rb) - (a.exact vals + b.exact vals))
        (a.exact vals + b.exact vals)
      have eq : HaleRound.rndF (ra + rb) - (a.exact vals + b.exact vals) + (a.exact vals + b.exact vals) =
          HaleRound.rndF (ra + rb) := by grind
      rw [eq] at t3
      grind
    refine ⟨HaleRound.rndF (ra + rb), ?_, ?_, ?_⟩
    · simp only [Shape.machine, ha, hb, Option.bind_eq_bind, Option.bind_some, HaleRound.addF,
        HaleRound.finite_some _ big]
    · simp only [Shape.exact, Shape.drift]; rw [leaves_cast]; exact close
    · simp only [Shape.exact, Shape.leaves, List.length_append]; rw [leaves_cast]; grind

/-- A number a linked cell computes: the operations in the order the
    code performs them. `word` is a signed word converted, `bits` the
    binary64 value whose bits a word holds, `input` a floating-point
    number the cell is entered with. `pick` is `hit` where `left` is
    below `right` (or equal to it when `closed`) and `miss` elsewhere. -/
inductive Num where
  | lit (v : Rat)
  | word (e : Expr)
  | bits (e : Expr)
  | input (i : Nat)
  | add (a b : Num)
  | sub (a b : Num)
  | mul (a b : Num)
  | div (a b : Num)
  | pick (closed : Bool) (left right hit miss : Num)

/-- The number the machine has: each operation's exact result rounded
    to the nearest binary64 value, subnormal ones included. A word that
    is not read, a bit pattern that is not zero or a normal number, a
    division by zero, an overflow and an input the cell has no number
    for have none. -/
def Num.machine (ρ : List W) (φ : List (Nat × Rat)) : Num → Option Rat
  | .lit v => some v
  | .word e => (e.eval ρ).map fun w => HaleRound.ofInt w.toInt
  | .bits e => (e.eval ρ).bind fun w => HaleRound.ofBits w.toNat
  | .input i => φ.lookup i
  | .add a b => do HaleRound.addF (← a.machine ρ φ) (← b.machine ρ φ)
  | .sub a b => do HaleRound.subF (← a.machine ρ φ) (← b.machine ρ φ)
  | .mul a b => do HaleRound.mulF (← a.machine ρ φ) (← b.machine ρ φ)
  | .div a b => do HaleRound.divF (← a.machine ρ φ) (← b.machine ρ φ)
  | .pick closed l r a b => do
    let x ← l.machine ρ φ
    let y ← r.machine ρ φ
    if (if closed then decide (x ≤ y) else decide (x < y)) then a.machine ρ φ else b.machine ρ φ

/-- What a cell holds when it is entered: its words, and the
    floating-point numbers it reads by register. -/
abbrev Frame := List W × List (Nat × Rat)

structure Execution where
  header : List String
  bound : Nat
  draws : Nat
  -- The values a draw can contribute, each over the draw and then the
  -- words, and which of them each draw's is. The draws of a cell may
  -- read different copies of the same numbers, as the lanes of a vector
  -- register do.
  shades : List Num
  shadeOf : List Nat
  -- How the code adds the draws' values.
  sum : Shape
  -- The scale and the offset of the print, over the words, numbered as
  -- for the shade with no draw.
  scale : Num
  offset : Num
  frames : List Frame
  exitCode : Nat

/-- The value of shade `j` at a cell for a draw that answers `r`. -/
def Execution.form (m : Execution) (frame : Frame) (j r : Nat) : Option Rat := do
  (← m.shades[j]?).machine (BitVec.ofNat 64 r :: frame.1) frame.2

/-- The value draw `k` contributes at a cell when it answers `r`. -/
def Execution.value (m : Execution) (frame : Frame) (k r : Nat) : Option Rat := do
  m.form frame (← m.shadeOf[k]?) r

/-- What a cell prints for its draws: their values added as the code
    adds them, each addition rounded, scaled and offset with a rounding
    each, and the fraction dropped. -/
def Execution.printed (m : Execution) (frame : Frame) (xs : List Nat) : Option Int := do
  let vs ← (List.range xs.length).mapM fun k => m.value frame k (xs.getD k 0)
  let g ← m.scale.machine (0 :: frame.1) frame.2
  let h ← m.offset.machine (0 :: frame.1) frame.2
  let t ← m.sum.machine fun k => vs.getD k 0
  let y ← (HaleRound.mulF t g).bind fun p => HaleRound.addF p h
  -- Out of the range of a signed word the machines differ: x86-64 gives
  -- its indefinite word, ARM64 saturates, Wasm traps. There is no line
  -- here then.
  if y.abs < 2^63 then pure (HaleRound.toInt y) else none

/-- How far the print's number before its fraction is dropped can be
    from the exact sum scaled and offset, for values of size at most
    `B`, plus `n * η`. -/
def Execution.error (m : Execution) (B η g h : Rat) : Rat :=
  HaleRound.affineError (m.sum.drift B) ((m.draws : Rat) * B) g h + (m.draws : Rat) * η

def Execution.events (m : Execution) (points : List Position) (t : Tape) : List Host.Event :=
  m.header.map Host.Event.line ++ (points.zip m.frames).flatMap fun (p, frame) =>
    (t p).map (Host.Event.draw m.bound) ++ [.line (toString ((m.printed frame (t p)).getD 0))]

variable {k : Nat} {d : Sweep k} {spec : HaleIR.Body k}

/-- Whether a cell prints the sweep's line on every tape: each value of
    its draw is at most `B` in size and its scaled value is within `η`
    of the source's contribution, which is not negative; the offset is
    a half; and the error of the whole sum is below a half. -/
def cellB (d : Sweep k) (spec : HaleIR.Body k) (m : Execution) (B η : Rat) (p : Position)
    (frame : Frame) : Bool :=
  match m.scale.machine (0 :: frame.1) frame.2, m.offset.machine (0 :: frame.1) frame.2 with
  | some g, some h =>
    decide (h = 1/2) && decide (0 ≤ η) && decide (0 ≤ B) &&
    (List.range m.shades.length).all (fun j => (List.range m.bound).all fun r => match m.form frame j r with
      | some v => decide (v.abs ≤ B) &&
          decide (0 ≤ (d.source spec p r).toInt) &&
          decide ((v * g - (d.source spec p r).toInt).abs ≤ η)
      | none => false) &&
    decide (m.error B η g h < 1/2) &&
    decide ((m.draws : Rat) * (B * g.abs + η) + 1 < 2^63) &&
    -- No sum, and no step of the print, overflows.
    decide ((m.draws : Rat) * B + m.sum.drift B < HaleRound.two 1024) &&
    decide (HaleRound.affineSize (m.sum.drift B) ((m.draws : Rat) * B) g h < HaleRound.two 1024)
  | _, _ => false

/-- A cell's own bounds at scale `g`: the largest size of a draw's
    value, and the largest distance of a value, scaled, from the
    source's contribution. -/
def Execution.fit (d : Sweep k) (spec : HaleIR.Body k) (m : Execution) (p : Position)
    (frame : Frame) (g : Rat) : Rat × Rat :=
  (List.range m.shades.length).foldl (fun acc j =>
    (List.range m.bound).foldl (fun (b, e) r =>
      match m.form frame j r with
      | some v => (max b v.abs, max e (v * g - (d.source spec p r).toInt).abs)
      | none => (b, e)) acc) (0, 0)

/-- `cellB` at the cell's own bounds. -/
def cellFit (d : Sweep k) (spec : HaleIR.Body k) (m : Execution) (p : Position)
    (frame : Frame) : Bool :=
  match m.scale.machine (0 :: frame.1) frame.2 with
  | some g => let f := m.fit d spec p frame g; cellB d spec m f.1 f.2 p frame
  | none => false

def agrees (d : Sweep k) (spec : HaleIR.Body k) (m : Execution) : Bool :=
  m.exitCode == 0 && m.header == d.prefixLines && m.bound == d.domain && m.draws == d.draws &&
    decide (m.sum.leaves.Perm (List.range m.draws)) && m.frames.length == d.rows.length &&
    m.shadeOf.length == m.draws && m.shadeOf.all (· < m.shades.length) &&
    (d.rows.zip m.frames).all fun (p, frame) => cellFit d spec m p frame

private theorem mapM_some {α β : Type} (f : α → Option β) (g : α → β) (xs : List α)
    (h : ∀ x ∈ xs, f x = some (g x)) : xs.mapM f = some (xs.map g) := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    rw [List.mapM_cons, h x (by simp), ih (fun y hy => h y (List.mem_cons_of_mem x hy))]
    rfl

private theorem amount_sum (s : Nat → BitVec 64) (xs : List Nat) :
    (xs.map fun x => ((s x).toInt : Rat)).sum = ((amount s xs : Int) : Rat) := by
  induction xs with
  | nil => simp [amount]
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons, amount, ih]
    push_cast
    rfl

private theorem amount_nonneg (s : Nat → BitVec 64) (xs : List Nat)
    (h : ∀ x ∈ xs, 0 ≤ (s x).toInt) : 0 ≤ amount s xs := by
  induction xs with
  | nil => simp [amount]
  | cons x xs ih =>
    simp only [amount]
    have a := h x (by simp)
    have b := ih (fun y hy => h y (List.mem_cons_of_mem x hy))
    omega

private theorem indices (xs : List Rat) :
    ((List.range xs.length).map fun i => xs.getD i 0) = xs := by
  apply List.ext_getElem (by simp)
  intro i h hi
  simp [List.getD, List.getElem?_eq_getElem hi]

private theorem perm_sum {a b : List Rat} (h : a.Perm b) : a.sum = b.sum := by
  induction h with
  | nil => rfl
  | cons _ _ ih => simp only [List.sum_cons, ih]
  | swap x y l => simp only [List.sum_cons]; grind
  | trans _ _ h g => exact h.trans g

private theorem exact_leaves (vals : Nat → Rat) :
    ∀ (s : Shape), s.exact vals = (s.leaves.map vals).sum := by
  intro s
  induction s with
  | draw k => simp [Shape.exact, Shape.leaves, Rat.add_zero]
  | add a b iha ihb => simp [Shape.exact, Shape.leaves, iha, ihb, List.sum_append]

private theorem indicesNat (xs : List Nat) :
    ((List.range xs.length).map fun i => xs.getD i 0) = xs := by
  apply List.ext_getElem (by simp)
  intro i h hi
  simp [List.getD, List.getElem?_eq_getElem hi]

/-- A cell that passes the check prints the integer sum of the source's
    contributions of its draws. -/
theorem cell_printed {B η : Rat} {m : Execution} {p : Position} {frame : Frame}
    (checked : cellB d spec m B η p frame = true) (perm : m.sum.leaves.Perm (List.range m.draws))
    (kinds : ∀ k, k < m.draws → ∃ j, m.shadeOf[k]? = some j ∧ j < m.shades.length)
    (xs : List Nat) (len : xs.length = m.draws) (bounded : ∀ x ∈ xs, x < m.bound) :
    m.printed frame xs = some (amount (d.source spec p) xs) := by
  unfold cellB at checked
  split at checked
  next g h hg hh =>
    simp only [Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true, List.mem_range] at checked
    obtain ⟨⟨⟨⟨⟨⟨⟨half, eta0⟩, B0⟩, each⟩, small⟩, range⟩, shapeRoom⟩, printRoom⟩ := checked
    let c := fun x => ((d.source spec p x).toInt : Rat)
    let x := fun k => xs.getD k 0
    let val := fun k => (m.value frame k (x k)).getD 0
    have xin : ∀ k, k < xs.length → x k ∈ xs := by
      intro k hk
      simp only [x, List.getD, List.getElem?_eq_getElem hk, Option.getD_some]
      exact List.getElem_mem _
    have vals : ∀ k, k < m.draws → m.value frame k (x k) = some (val k) ∧
        (val k).abs ≤ B ∧ 0 ≤ (d.source spec p (x k)).toInt ∧ (val k * g - c (x k)).abs ≤ η := by
      intro k hk
      obtain ⟨j, hj, jlt⟩ := kinds k hk
      have e := each j jlt (x k) (bounded (x k) (xin k (len ▸ hk)))
      have eqv : m.value frame k (x k) = m.form frame j (x k) := by
        unfold Execution.value
        rw [hj]
        rfl
      split at e
      next v hv =>
        simp only [Bool.and_eq_true, decide_eq_true_eq] at e
        have hv' := eqv.trans hv
        simp only [val, hv', Option.getD_some]
        exact ⟨trivial, e.1.1, e.1.2, e.2⟩
      next => contradiction
    have mapped := mapM_some (fun k => m.value frame k (xs.getD k 0)) val (List.range xs.length)
      (fun k hk => (vals k (len ▸ List.mem_range.mp hk)).1)
    unfold Execution.printed
    rw [mapped, hg, hh]
    simp only [Option.bind_eq_bind, Option.bind_some, Option.pure_def, Option.some.injEq]
    let vs := (List.range xs.length).map val
    let V := fun k => vs.getD k 0
    have vslen : vs.length = m.draws := by simp [vs, len]
    have Vval : ∀ k, k < m.draws → V k = val k := by
      intro k hk
      simp only [V, vs, List.getD, List.getElem?_map, List.getElem?_range (len ▸ hk), Option.map_some,
        Option.getD_some]
    have leaf : ∀ k ∈ m.sum.leaves, k < m.draws :=
      fun k hk => List.mem_range.mp (perm.mem_iff.mp hk)
    have bounds : ∀ k ∈ m.sum.leaves, (V k).abs ≤ B := by
      intro k hk
      rw [Vval k (leaf k hk)]
      exact (vals k (leaf k hk)).2.1
    have leaves_len : (m.sum.leaves.length : Rat) = (m.draws : Rat) := by rw [perm.length_eq]; simp
    obtain ⟨t, ht, close, size⟩ := Shape.close B V B0 m.sum bounds (by rw [leaves_len]; exact shapeRoom)
    have total : m.sum.exact V = vs.sum := by
      rw [exact_leaves, perm_sum (perm.map V), ← vslen]
      simp only [V]
      rw [indices]
    rw [total] at close size
    rw [leaves_len] at size
    obtain ⟨y, hy, aff⟩ := HaleRound.affineF_close t vs.sum g h (m.sum.drift B) ((m.draws : Rat) * B)
      close size printRoom
    -- The draws' contributions, in order, are those of the tape.
    have sums := HaleRound.scaled_near η g val (fun k => c (x k)) (List.range xs.length)
      (fun k hk => (vals k (len ▸ List.mem_range.mp hk)).2.2.2)
    have source : ((List.range xs.length).map fun k => c (x k)).sum = (xs.map c).sum := by
      have e := congrArg (List.map c) (indicesNat xs)
      rw [List.map_map] at e
      simp only [x]
      rw [show (List.range xs.length).map (fun k => c (xs.getD k 0)) = xs.map c from e]
    have totalc := amount_sum (d.source spec p) xs
    have nonneg := amount_nonneg (d.source spec p) xs
      (fun y hy => by
        obtain ⟨k, hk, rfl⟩ : ∃ k, k < xs.length ∧ xs.getD k 0 = y := by
          obtain ⟨k, hk, e⟩ := List.getElem_of_mem hy
          exact ⟨k, hk, by simp [List.getD, List.getElem?_eq_getElem hk, e]⟩
        exact (vals k (len ▸ hk)).2.2.1)
    rw [source, totalc, List.length_range, len] at sums
    rw [half] at aff
    have near : (y - ((amount (d.source spec p) xs : Rat) + 1/2)).abs < 1/2 := by
      have tri := HaleRound.abs_add (y - (vs.sum * g + 1/2)) (vs.sum * g - (amount (d.source spec p) xs : Rat))
      have e : y - (vs.sum * g + 1/2) + (vs.sum * g - (amount (d.source spec p) xs : Rat)) =
          y - ((amount (d.source spec p) xs : Rat) + 1/2) := by grind
      rw [e] at tri
      unfold Execution.error at small
      rw [half] at small
      simp only [vs] at tri aff
      grind
    -- The line is in the range of a signed word.
    have inRange : y.abs < 2^63 := by
      have prod : (vs.sum * g).abs ≤ (m.draws : Rat) * B * g.abs := by
        rw [HaleRound.abs_mul]
        exact Rat.mul_le_mul_of_nonneg_right size (HaleRound.abs_nonneg g)
      have t1 := HaleRound.abs_add (y - ((amount (d.source spec p) xs : Rat) + 1/2))
        ((amount (d.source spec p) xs : Rat) + 1/2)
      have e1 : y - ((amount (d.source spec p) xs : Rat) + 1/2) + ((amount (d.source spec p) xs : Rat) + 1/2) =
          y := by grind
      rw [e1] at t1
      have pos : (0 : Rat) ≤ (amount (d.source spec p) xs : Rat) + 1/2 := by
        have : (0 : Rat) ≤ (amount (d.source spec p) xs : Rat) := by exact_mod_cast nonneg
        grind
      have a2 : ((amount (d.source spec p) xs : Rat) + 1/2).abs =
          (amount (d.source spec p) xs : Rat) + 1/2 := Rat.abs_of_nonneg pos
      have le := (HaleRound.abs_le (vs.sum * g - (amount (d.source spec p) xs : Rat))).2
      have le2 := (HaleRound.abs_le (vs.sum * g)).1
      simp only [vs] at prod le le2 sums
      grind
    rw [show m.sum.machine (fun k => (List.map val (List.range xs.length)).getD k 0) = some t from ht]
    simp only [Option.bind_some]
    rw [hy]
    simp only [Option.bind_some]
    split
    next => exact congrArg some (HaleRound.toInt_near _ _ nonneg near)
    next out => exact absurd inRange out
  next => contradiction

theorem events_eq (model : Rendered d spec) (m : Execution)
    (checked : agrees d spec m = true) (t : Tape) (ok : d.valid t) :
    m.events d.rows t = Host.schedule d t := by
  simp only [agrees, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq, List.all_eq_true] at checked
  obtain ⟨⟨⟨⟨⟨⟨⟨⟨_, header⟩, bound⟩, count⟩, perm⟩, len⟩, kl⟩, ka⟩, cells⟩ := checked
  have kinds : ∀ k, k < m.draws → ∃ j, m.shadeOf[k]? = some j ∧ j < m.shades.length := by
    intro k hk
    have lt : k < m.shadeOf.length := kl ▸ hk
    exact ⟨m.shadeOf[k], List.getElem?_eq_getElem lt, ka _ (List.getElem_mem lt)⟩
  have line (p : Position) (frame : Frame) (mem : (p, frame) ∈ d.rows.zip m.frames) :
      (m.printed frame (t p)).getD 0 = d.pixel p (t p) := by
    obtain ⟨size, valid⟩ := ok p (List.of_mem_zip mem).1
    have fit := cells (p, frame) mem
    obtain ⟨B, η, c⟩ : ∃ B η, cellB d spec m B η p frame = true := by
      simp only [cellFit] at fit
      split at fit
      next => exact ⟨_, _, fit⟩
      next => contradiction
    rw [cell_printed c perm kinds (t p) (count ▸ size) (fun x hx => bound ▸ valid x hx),
        model.pixel p (t p) size]
    rfl
  unfold Execution.events Host.schedule
  rw [header, bound]
  congr 1
  let part := fun p => (t p).map (Host.Event.draw d.domain) ++
    [Host.Event.line (toString (d.pixel p (t p)))]
  have points : (d.rows.zip m.frames).map Prod.fst = d.rows :=
    List.map_fst_zip (Nat.le_of_eq len.symm)
  calc
    _ = (d.rows.zip m.frames).flatMap (fun pair => part pair.1) := by
      rw [List.flatMap_def, List.flatMap_def]
      apply congrArg List.flatten
      apply List.map_congr_left
      intro pair mem
      simp only [part, line _ _ mem]
    _ = d.rows.flatMap part := by
      simpa only [List.flatMap_map, Function.comp_def] using congrArg (List.flatMap part) points

/-- The linked command prints the lines of the sweep, on every valid
    tape, and exits with code zero. -/
def Prints (d : Sweep k) (spec : HaleIR.Body k) (machine : Option Execution) : Prop :=
  ∃ m, machine = some m ∧ m.exitCode = 0 ∧ ∀ t, d.valid t →
    m.events d.rows t = Host.plan d spec t ∧
    d.matchesOutput spec t (some ((m.events d.rows t).filterMap Host.Event.written))

theorem printed (model : Rendered d spec) (trace : Host.Certified d spec)
    (machine : Option Execution) (checked : machine.any (agrees d spec) = true) :
    Prints d spec machine := by
  cases machine with
  | none => contradiction
  | some m =>
    change agrees d spec m = true at checked
    have exit : m.exitCode = 0 := by simp [agrees] at checked; exact checked.1.1.1.1.1.1.1.1
    refine ⟨m, rfl, exit, ?_⟩
    intro t ok
    rw [events_eq model m checked t ok, trace.lines]
    exact ⟨trace.aligned t ok, model.output t ok⟩

/-- As `HaleRaster.Preserves`: the source command's own events are the
    linked command's, which are the sweep's plan and its output. -/
def Preserves (src : Command.Source k) (d : Sweep k) (spec : HaleIR.Body k)
    (machine : Option Execution) : Prop :=
  ∃ m, machine = some m ∧ m.exitCode = 0 ∧ ∀ t, d.valid t →
    Command.events src t = some (m.events d.rows t) ∧
    m.events d.rows t = Host.plan d spec t ∧
    d.matchesOutput spec t (some ((m.events d.rows t).filterMap Host.Event.written))

/-- Infer exactly the reference of the checked source output. -/
def Corresponds (src : Command.Source k) (d : Sweep k) {spec : HaleIR.Body k}
    (_ : Rendered d spec) (machine : Option Execution) := Preserves src d spec machine

theorem certified {src : Command.Source k} (source : Command.Projects src d spec)
    (model : Rendered d spec) (trace : Host.Certified d spec) (machine : Option Execution)
    (checked : machine.any (agrees d spec) = true) : Preserves src d spec machine := by
  obtain ⟨m, eq, exit, lines⟩ := printed model trace machine checked
  refine ⟨m, eq, exit, ?_⟩
  intro t ok
  obtain ⟨plan, output⟩ := lines t ok
  refine ⟨?_, plan, output⟩
  rw [plan, ← trace.aligned t ok]
  exact source.ordered t ok

end Float
end HaleRaster
