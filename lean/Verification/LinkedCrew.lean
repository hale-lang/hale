/- What the linked code of a command with several workers is compared
   with. A reader gives, for each thread, the words of its messages and
   the numbers at each of its cells, and for the collector the word a
   message is added to, the word that is added, and the print. From these
   a crew is made, whose jobs are the messages of the code. The theorem is
   about that crew: whatever the order of its draws, sends and
   deliveries, what it prints is allowed. -/
namespace HaleRaster
namespace Crew
open HaleWord HaleRaster.Native HaleIR.Sampling
open HaleIR.Sampling.Fleet hiding W

/-- An expression over words of which some are unknown. -/
def value (xs : List (Option W)) (e : Expr) : Option W :=
  if (uses xs.length e).all (fun i => (xs.getD i none).isSome) && (others xs.length e).isEmpty then
    e.eval (xs.map (·.getD 0))
  else none

/-- One cell: the words of its message over the answers of its draws and
    then the inputs of the cell, and what those inputs are. -/
structure Cell where
  words : List Expr
  inputs : List (Option W)
  -- The floating-point numbers the cell is entered with, by register.
  floats : List (Nat × Rat) := []
  -- The word of the message that is a number with its fraction dropped,
  -- and how the cell computes it. The expression at that word is not used.
  float : Option (Nat × HaleRaster.Float.Execution) := none

/-- A worker as its code has it: its cells, in order. -/
structure Worked where
  bound : Nat
  draws : Nat
  cells : List Cell

/-- The collector as its handler has it. `place` is the byte offset in the
    locus of the word a message is added to, over the message's words, and
    `word` is the word that is added. The cells are `size` words from
    `base`. After `expect` messages the header and the cells are printed,
    in order. -/
structure Handled where
  place : Expr
  word : Nat
  base : Int
  size : Nat
  expect : Nat
  header : List String

/-- The words of a message beside the one that is added, which hold no
    answer of a draw. -/
def Cell.beside (c : Cell) (draws word : Nat) : List (Option W) :=
  (c.words.eraseIdx word).map (value (List.replicate draws none ++ c.inputs))

/-- The words and numbers a cell is entered with, as a cell that computes
    in floating point reads them. -/
def Cell.frame (c : Cell) : HaleRaster.Float.Frame := (c.inputs.map (·.getD 0), c.floats)

/-- The message a worker sends at a cell, as the collector takes it. -/
def Cell.job (c : Cell) (draws : Nat) (h : Handled) : Option Job := do
  let e ← c.words[h.word]?
  let o ← value ((c.beside draws h.word).insertIdx h.word none) h.place
  let d := o.toInt - h.base
  guard (0 ≤ d && d % 8 == 0 && d < 8 * h.size)
  match c.float with
  | none =>
    guard ((others draws e).all fun i => (c.inputs.getD i none).isSome)
    return ⟨(d / 8).toNat,draws,fun xs =>
      (e.eval (xs.map (BitVec.ofNat 64) ++ c.inputs.map (·.getD 0))).getD 0⟩
  | some (i,m) =>
    guard (i == h.word)
    return ⟨(d / 8).toNat,draws,fun xs => BitVec.ofInt 64 ((m.printed c.frame xs).getD 0)⟩

structure Linked where
  workers : List Worked
  collector : Handled

/-- The crew of the code. -/
def Linked.crew (m : Linked) (bound : Nat) : Option Fleet.Crew := do
  guard (m.workers.all (·.bound == bound))
  let jobs ← m.workers.mapM fun w => w.cells.mapM (·.job w.draws m.collector)
  return ⟨bound,m.collector.size,m.collector.expect,jobs⟩

def linked (workers : List (Option Worked)) (collector : Option Handled) : Option Linked := do
  return ⟨← workers.mapM id,← collector⟩

/-! ### Sums of draws -/

theorem eval_same (n : Nat) (a b : List W) (e : Expr)
    (used : ∀ i ∈ uses n e, a.getD i 0 = b.getD i 0)
    (rest : ∀ i ∈ others n e, a.getD (n+i) 0 = b.getD (n+i) 0) : e.eval a = e.eval b := by
  induction e with
  | lit | host => rfl
  | input i =>
    simp only [uses, others] at used rest
    simp only [Expr.eval]
    by_cases h : i < n
    · simp only [h, ite_true, List.mem_singleton, forall_eq] at used
      rw [used]
    · simp only [h, ite_false, List.mem_singleton, forall_eq] at rest
      rw [show n + (i - n) = i by omega] at rest
      rw [rest]
  | clip x ih | shl x _ ih | shr x _ ih => simp only [Expr.eval]; rw [ih used rest]
  | add x y ix iy | sub x y ix iy | mul x y ix iy | band x y ix iy | bor x y ix iy | bxor x y ix iy =>
    simp only [uses, others, List.mem_append] at used rest
    simp only [Expr.eval]
    rw [ix (fun i h => used i (.inl h)) (fun i h => rest i (.inl h)),
      iy (fun i h => used i (.inr h)) (fun i h => rest i (.inr h))]
  | pick _ x y a b ix iy ia ib =>
    simp only [uses, others, List.mem_append] at used rest
    simp only [Expr.eval]
    rw [ix (fun i h => used i (.inl (.inl (.inl h)))) (fun i h => rest i (.inl (.inl (.inl h)))),
      iy (fun i h => used i (.inl (.inl (.inr h)))) (fun i h => rest i (.inl (.inl (.inr h)))),
      ia (fun i h => used i (.inl (.inr h))) (fun i h => rest i (.inl (.inr h))),
      ib (fun i h => used i (.inr h)) (fun i h => rest i (.inr h))]

theorem uses_below (n : Nat) (e : Expr) : ∀ i ∈ uses n e, i < n := by
  induction e with
  | lit | host => simp [uses]
  | input i => intro j; simp only [uses]; split <;> simp <;> omega
  | clip x ih | shl x _ ih | shr x _ ih => exact ih
  | add x y ix iy | sub x y ix iy | mul x y ix iy | band x y ix iy | bor x y ix iy | bxor x y ix iy =>
    intro i h
    simp only [uses, List.mem_append] at h
    rcases h with h | h
    · exact ix i h
    · exact iy i h
  | pick _ x y a b ix iy ia ib =>
    intro i h
    simp only [uses, List.mem_append] at h
    rcases h with ((h | h) | h) | h
    · exact ix i h
    · exact iy i h
    · exact ia i h
    · exact ib i h

/-- A summand that reads one draw has the same value where every draw is
    that one. -/
theorem alone (xs : List Nat) (frame : List W) (e : Expr) (i : Nat)
    (one : (uses xs.length e).eraseDups = [i]) :
    e.eval (xs.map (BitVec.ofNat 64) ++ frame) =
      Term.run ⟨i,e⟩ xs.length frame (xs.getD i 0) := by
  have only : ∀ j ∈ uses xs.length e, j = i := fun j h => by
    have : j ∈ (uses xs.length e).eraseDups := List.mem_eraseDups.mpr h
    simpa [one] using this
  refine eval_same xs.length _ _ e (fun j h => ?_) (fun j _ => ?_)
  · have low := uses_below _ e j h
    have := only j h
    subst this
    simp [List.getD, List.getElem?_append_left, low]
  · simp [List.getD, List.getElem?_append_right]

/-- The total is the sum of its summands. -/
theorem split_eval (xs : List Nat) (frame : List W) (g : Term → W) (e : Expr) (ts : List Term)
    (parts : split xs.length e = some ts)
    (each : ∀ t ∈ ts, t.run xs.length frame (xs.getD t.draw 0) = some (g t)) :
    e.eval (xs.map (BitVec.ofNat 64) ++ frame) = some (ts.map g).sum := by
  have leaf : ∀ (e : Expr) (i : Nat) (ts : List Term), (uses xs.length e).eraseDups = [i] →
      some [(⟨i,e⟩ : Term)] = some ts →
      (∀ t ∈ ts, t.run xs.length frame (xs.getD t.draw 0) = some (g t)) →
      e.eval (xs.map (BitVec.ofNat 64) ++ frame) = some (ts.map g).sum := by
    intro e i ts one eq each
    cases eq
    rw [alone xs frame e i one, each ⟨i,e⟩ (by simp)]
    simp
  induction e generalizing ts with
  | add x y ix iy =>
    simp only [split] at parts
    split at parts
    next i one => exact leaf _ i ts one parts each
    next =>
      simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq,
        Option.pure_def] at parts
      obtain ⟨as,ha,bs,hb,rfl⟩ := parts
      simp only [Expr.eval, ix as ha fun t h => each t (by simp [h]),
        iy bs hb fun t h => each t (by simp [h])]
      simp
  | _ =>
    simp only [split] at parts
    split at parts
    next i one => exact leaf _ i ts one parts each
    next => cases parts

/-! ### The comparison -/

variable {k n : Nat} {d : Sweep k} {spec : HaleIR.Body k}

/-- What a task sends beside its total, at each of its cells. -/
def Task.sends (t : Task k n) : List (List W) :=
  (positions t.dims).map fun q => List.ofFn (t.sent q)

/-- The code of a worker sends, cell by cell, the coordinates the source
    task sends. The total is one summand for each draw, and each summand
    is the reference's on every answer its draw can have. -/
def Cell.exact (x : Cell) (d : Sweep k) (spec : HaleIR.Body k) (word draws : Nat) (c : List W) :
    Bool :=
  match x.words[word]? with
  | none => false
  | some e =>
    match split draws e with
    | none => false
    | some ts =>
      decide ((ts.map Term.draw).Perm (List.range draws)) &&
      x.beside draws word == c.map some &&
      ((others draws e).all fun i => (x.inputs.getD i none).isSome) &&
      (List.range d.domain).all fun r => ts.all fun s =>
        s.run draws (x.inputs.map (·.getD 0)) r == some (d.source spec (c.map (·.toNat)) r)

/-- The words a number reads. -/
def numWords : HaleRaster.Float.Num → List Expr
  | .word e | .bits e => [e]
  | .add a b | .sub a b | .mul a b | .div a b => numWords a ++ numWords b
  | .pick _ l r h m => numWords l ++ numWords r ++ numWords h ++ numWords m
  | _ => []

/-- A cell whose total is a number with its fraction dropped. It sends the
    source task's coordinates, its sum adds each draw once, every word its
    numbers read is known, and the comparison of a cell that computes in
    floating point holds at the coordinates it sends: the print is the
    source's integer total of the draws' contributions on every answer. -/
def Cell.shaded (x : Cell) (d : Sweep k) (spec : HaleIR.Body k) (word draws : Nat) (c : List W)
    (i : Nat) (m : HaleRaster.Float.Execution) : Bool :=
  i == word && decide (word < x.words.length) && x.beside draws word == c.map some &&
  m.draws == draws && m.bound == d.domain &&
  decide (m.sum.leaves.Perm (List.range m.draws)) && m.shadeOf.length == m.draws &&
  m.shadeOf.all (· < m.shades.length) &&
  ((m.scale :: m.offset :: m.shades).all fun n =>
    (numWords n).all fun e => (value (some 0 :: x.inputs) e).isSome) &&
  HaleRaster.Float.cellFit d spec m (c.map (·.toNat)) x.frame

def Cell.matches (x : Cell) (d : Sweep k) (spec : HaleIR.Body k) (word draws : Nat) (c : List W) :
    Bool :=
  match x.float with
  | none => x.exact d spec word draws c
  | some (i,m) => x.shaded d spec word draws c i m

def Worked.matches (w : Worked) (d : Sweep k) (spec : HaleIR.Body k) (word : Nat) (t : Task k n) :
    Bool :=
  w.bound == d.domain && w.draws == t.count && w.cells.length == (Task.sends t).length &&
  (w.cells.zip (Task.sends t)).all fun (x,c) => x.matches d spec word w.draws c

/-- The handler adds the total of each message the source sends to the
    source's cell, and prints what the source prints, when it does. -/
def Handled.matches (h : Handled) (d : Sweep k) (word : Nat) (a : Source k n) : Bool :=
  h.word == word && h.size == a.size && h.expect == a.expect && h.header == d.prefixLines &&
  a.tasks.all fun t => (positions t.dims).all fun q =>
    (value (((List.ofFn (t.sent q)).map some).insertIdx word none) h.place).map (·.toInt) ==
      some (h.base + 8 * ((t.job a.index q).cell : Int))

/-- A thread does one task of the source. The reference is inferred from
    the checked source output. -/
def Works (d : Sweep k) {spec : HaleIR.Body k} (_ : Rendered d spec) (word : Nat) (t : Task k n)
    (w : Option Worked) : Prop := w.any (·.matches d spec word t) = true

/-- Whether a worker computes a cell in binary64. -/
def Worked.binary64 (w : Worked) : Bool := w.cells.any (·.float.isSome)

/-- A worker is read as its task, and computes no cell in binary64: the
    theorem of a worker of a crew whose code is integer arithmetic. -/
def WorksInteger (d : Sweep k) {spec : HaleIR.Body k} (_ : Rendered d spec) (word : Nat)
    (t : Task k n) (w : Option Worked) : Prop :=
  w.any (fun x => x.matches d spec word t && !x.binary64) = true

theorem WorksInteger.works {d : Sweep k} {spec : HaleIR.Body k} {r : Rendered d spec}
    {word : Nat} {t : Task k n} {w : Option Worked} (h : WorksInteger d r word t w) :
    Works d r word t w := by
  cases w with
  | none => simp [WorksInteger] at h
  | some x =>
    simp only [WorksInteger, Option.any_some, Bool.and_eq_true] at h
    simpa [Works] using h.1

/-- Each task of the source has its thread, in the same order. -/
def Staffed (d : Sweep k) (spec : HaleIR.Body k) (word : Nat) : List (Task k n) → List (Option Worked) → Prop
  | [], [] => True
  | t :: ts, w :: ws => w.any (·.matches d spec word t) = true ∧ Staffed d spec word ts ws
  | _, _ => False

/-- The code has a crew, its header is the reference's, and every image
    it can print, in any order of its steps, is allowed. -/
def Preserves (d : Sweep k) (spec : HaleIR.Body k) (machine : Option Linked) : Prop :=
  ∃ m c, machine = some m ∧ m.collector.header = d.prefixLines ∧ m.crew d.domain = some c ∧
    Renders c d spec

def Corresponds (d : Sweep k) {spec : HaleIR.Body k} (_ : Rendered d spec) (machine : Option Linked) :=
  Preserves d spec machine

private def key (j : Job) : Nat × Nat := (j.cell,j.draws)

private def Pays (d : Sweep k) (spec : HaleIR.Body k) (j : Job) : Prop :=
  ∀ xs, xs.length = j.draws → (∀ r ∈ xs, r < d.domain) →
    j.value xs = BitVec.ofInt 64 (amount (d.source spec (d.rows.getD j.cell [])) xs)

private theorem sum_perm {a b : List W} (h : a.Perm b) : a.sum = b.sum := by
  induction h with
  | nil => rfl
  | cons _ _ ih => simp only [List.sum_cons, ih]
  | swap x y l => simp only [List.sum_cons, ← BitVec.add_assoc, BitVec.add_comm x y]
  | trans _ _ h g => exact h.trans g

private theorem sum_source (f : Nat → W) (xs : List Nat) :
    (xs.map f).sum = BitVec.ofInt 64 (amount f xs) := by
  induction xs with
  | nil => rfl
  | cons _ _ ih =>
    simp only [List.map_cons, List.sum_cons, amount, BitVec.ofInt_add, BitVec.ofInt_toInt, ih]

private theorem indices (xs : List Nat) :
    ((List.range xs.length).map fun i => xs.getD i 0) = xs := by
  apply List.ext_getElem (by simp)
  intro i h hi
  simp [List.getD, List.getElem?_eq_getElem hi]

/-- One cell of one worker. -/
private theorem job_pays {x : Cell} {draws : Nat} {h : Handled} {a : Source k n} {t : Task k n}
    {word : Nat} {q : Position} (same : x.matches d spec word draws (List.ofFn (t.sent q)) = true)
    (count : draws = t.count) (added : h.word = word)
    (inside : (t.job a.index q).cell < h.size)
    (row : d.rows.getD (t.job a.index q).cell [] = t.position q)
    (lands : (value (((List.ofFn (t.sent q)).map some).insertIdx word none) h.place).map (·.toInt) =
      some (h.base + 8 * ((t.job a.index q).cell : Int))) :
    ∃ j, x.job draws h = some j ∧ key j = key (t.job a.index q) ∧ Pays d spec j := by
  have pos : (List.ofFn (t.sent q)).map (·.toNat) = t.position q := by
    simp [Task.position, List.map_ofFn, Function.comp_def]
  unfold Cell.matches at same
  cases hf : x.float with
  | some im =>
  obtain ⟨i,m⟩ := im
  simp only [hf] at same
  simp only [Cell.shaded, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq, List.all_eq_true] at same
  obtain ⟨⟨⟨⟨⟨⟨⟨⟨⟨iw,wide⟩,beside⟩,mdraws⟩,mbound⟩,perm⟩,kl⟩,ka⟩,_⟩,fit⟩ := same
  have kinds : ∀ k, k < m.draws → ∃ j, m.shadeOf[k]? = some j ∧ j < m.shades.length := by
    intro k hk
    have lt : k < m.shadeOf.length := kl ▸ hk
    exact ⟨m.shadeOf[k], List.getElem?_eq_getElem lt, ka _ (List.getElem_mem lt)⟩
  obtain ⟨B,η,checked⟩ : ∃ B η, HaleRaster.Float.cellB d spec m B η
      ((List.ofFn (t.sent q)).map (·.toNat)) x.frame = true := by
    simp only [HaleRaster.Float.cellFit] at fit
    split at fit
    next => exact ⟨_,_,fit⟩
    next => contradiction
  rw [pos] at checked
  obtain ⟨o,ho,at_⟩ := Option.map_eq_some_iff.mp lands
  generalize cell_ : (t.job a.index q).cell = cell at *
  have offset : o.toInt - h.base = 8 * (cell : Int) := by omega
  have test : (decide (0 ≤ 8 * (cell : Int)) && 8 * (cell : Int) % 8 == 0 &&
      decide (8 * (cell : Int) < 8 * h.size)) = true := by
    simp only [Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq]
    exact ⟨⟨by omega,by omega⟩,by omega⟩
  obtain ⟨e,he⟩ : ∃ e, x.words[word]? = some e := ⟨_,List.getElem?_eq_getElem wide⟩
  refine ⟨⟨cell,draws,fun xs => BitVec.ofInt 64 ((m.printed x.frame xs).getD 0)⟩,?_,?_,?_⟩
  · simp only [Cell.job, added, he, beside, ho, offset, hf, iw, Option.bind_eq_bind,
      Option.bind_some, test, guard, ite_true, beq_self_eq_true, Option.pure_def]
    congr 2
    omega
  · simp only [key, cell_]; rw [count]; rfl
  · intro xs len low
    simp only [row]
    rw [HaleRaster.Float.cell_printed checked perm kinds xs (mdraws ▸ len)
      (fun r hr => mbound ▸ low r hr)]
    rfl
  | none =>
  simp only [hf] at same
  unfold Cell.exact at same
  split at same
  next => cases same
  next e total =>
  split at same
  next => cases same
  next ts parts =>
  simp only [Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at same
  obtain ⟨⟨⟨perm,beside⟩,known⟩,terms⟩ := same
  have terms : ∀ r < d.domain, ∀ s ∈ ts, s.run draws (x.inputs.map (·.getD 0)) r =
      some (d.source spec ((List.ofFn (t.sent q)).map (·.toNat)) r) := fun r hr s hs => by
    simpa using List.all_eq_true.mp (List.all_eq_true.mp terms r (List.mem_range.mpr hr)) s hs
  obtain ⟨o,ho,at_⟩ := Option.map_eq_some_iff.mp lands
  generalize cell_ : (t.job a.index q).cell = cell at *
  have offset : o.toInt - h.base = 8 * (cell : Int) := by omega
  have test : (decide (0 ≤ 8 * (cell : Int)) && 8 * (cell : Int) % 8 == 0 &&
      decide (8 * (cell : Int) < 8 * h.size)) = true := by
    simp only [Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq]
    exact ⟨⟨by omega,by omega⟩,by omega⟩
  refine ⟨⟨cell,draws,fun xs =>
    (e.eval (xs.map (BitVec.ofNat 64) ++ x.inputs.map (·.getD 0))).getD 0⟩,?_,?_,?_⟩
  · simp only [Cell.job, added, total, beside, ho, offset, hf, Option.bind_eq_bind, Option.bind_some,
      test, known, guard, ite_true, Option.pure_def]
    congr 2
    omega
  · simp only [key, cell_]; rw [count]; rfl
  · intro xs len low
    have len : xs.length = draws := len
    simp only [row]
    rw [pos] at terms
    let g := d.source spec (t.position q)
    have each : ∀ s ∈ ts, s.run xs.length (x.inputs.map (·.getD 0)) (xs.getD s.draw 0) =
        some (g (xs.getD s.draw 0)) := by
      intro s hs
      have lt := List.mem_range.mp (perm.mem_iff.mp (List.mem_map_of_mem (f := Term.draw) hs))
      have mem : xs.getD s.draw 0 ∈ xs := by
        simp only [List.getD, List.getElem?_eq_getElem (len ▸ lt), Option.getD_some]
        exact List.getElem_mem _
      rw [len]
      exact terms _ (low _ mem) s hs
    rw [split_eval xs (x.inputs.map (·.getD 0)) (fun s => g (xs.getD s.draw 0)) e ts (len ▸ parts) each,
      Option.getD_some, ← sum_source]
    have order : (ts.map fun s => g (xs.getD s.draw 0)) =
        (ts.map Term.draw).map fun i => g (xs.getD i 0) := by rw [List.map_map]; rfl
    rw [order, sum_perm (perm.map _), ← len]
    have := congrArg (List.map g) (indices xs)
    rw [List.map_map] at this
    exact congrArg List.sum this

private theorem run_jobs (f : α → Option β) (g : α → γ) (kb : β → δ) (kc : γ → δ) (P : β → Prop)
    (xs : List α) (each : ∀ x ∈ xs, ∃ b, f x = some b ∧ kb b = kc (g x) ∧ P b) :
    ∃ bs, xs.mapM f = some bs ∧ bs.map kb = (xs.map g).map kc ∧ ∀ b ∈ bs, P b := by
  induction xs with
  | nil => exact ⟨[],rfl,rfl,by simp⟩
  | cons x xs ih =>
    obtain ⟨b,hb,kb_,pb⟩ := each x (by simp)
    obtain ⟨bs,hs,ks,ps⟩ := ih fun x h => each x (by simp [h])
    refine ⟨b :: bs,by simp [List.mapM_cons, hb, hs],by simp [kb_, ks],?_⟩
    intro y hy
    rcases List.mem_cons.mp hy with rfl | h
    · exact pb
    · exact ps y h

/-- All cells of one worker. -/
private theorem worker_pays {w : Worked} {h : Handled} {a : Source k n} {t : Task k n} {word : Nat}
    (same : w.matches d spec word t = true) (added : h.word = word)
    (places : ∀ q ∈ positions t.dims,
      (t.job a.index q).cell < h.size ∧ d.rows.getD (t.job a.index q).cell [] = t.position q ∧
      (value (((List.ofFn (t.sent q)).map some).insertIdx word none) h.place).map (·.toInt) =
        some (h.base + 8 * ((t.job a.index q).cell : Int))) :
    w.bound = d.domain ∧ ∃ js, w.cells.mapM (·.job w.draws h) = some js ∧
      js.map key = ((positions t.dims).map (t.job a.index)).map key ∧ ∀ j ∈ js, Pays d spec j := by
  simp only [Worked.matches, Bool.and_eq_true, beq_iff_eq] at same
  obtain ⟨⟨⟨bound,count⟩,len⟩,cells⟩ := same
  simp only [Task.sends, List.length_map] at len
  simp only [Task.sends, List.all_eq_true] at cells
  refine ⟨bound,?_⟩
  have pairs := run_jobs (fun x : Cell × Position => x.1.job w.draws h) (fun x => t.job a.index x.2)
    key key (Pays d spec) (w.cells.zip (positions t.dims)) (by
      rintro ⟨x,q⟩ mem
      have here := cells (x,List.ofFn (t.sent q)) (by
        rw [List.zip_map_right]
        exact List.mem_map.mpr ⟨(x,q),mem,rfl⟩)
      obtain ⟨inside,row,lands⟩ := places q (List.of_mem_zip mem).2
      exact job_pays here count added inside row lands)
  obtain ⟨js,run,keys,pays⟩ := pairs
  have first : (w.cells.zip (positions t.dims)).map Prod.fst = w.cells :=
    List.map_fst_zip (Nat.le_of_eq len)
  have second : (w.cells.zip (positions t.dims)).map Prod.snd = positions t.dims :=
    List.map_snd_zip (Nat.le_of_eq len.symm)
  refine ⟨js,?_,?_,pays⟩
  · rw [← first, List.mapM_map]; exact run
  · rw [keys]
    conv => rhs; rw [← second]
    simp [List.map_map, Function.comp_def]

private theorem crew_pays {h : Handled} {a : Source k n} {word : Nat} (added : h.word = word)
    (ts : List (Task k n)) (ws : List (Option Worked)) (staff : Staffed d spec word ts ws)
    (places : ∀ t ∈ ts, ∀ q ∈ positions t.dims,
      (t.job a.index q).cell < h.size ∧ d.rows.getD (t.job a.index q).cell [] = t.position q ∧
      (value (((List.ofFn (t.sent q)).map some).insertIdx word none) h.place).map (·.toInt) =
        some (h.base + 8 * ((t.job a.index q).cell : Int))) :
    ∃ ms js, ws.mapM id = some ms ∧ ms.all (·.bound == d.domain) = true ∧
      (ms.mapM fun w => w.cells.mapM (·.job w.draws h)) = some js ∧
      js.flatten.map key = (ts.flatMap fun t => (positions t.dims).map (t.job a.index)).map key ∧
      ∀ j ∈ js.flatten, Pays d spec j := by
  induction ts generalizing ws with
  | nil => cases ws with
    | nil => exact ⟨[],[],rfl,rfl,rfl,rfl,by simp⟩
    | cons _ _ => exact staff.elim
  | cons t ts ih => cases ws with
    | nil => exact staff.elim
    | cons w ws =>
      obtain ⟨one,rest⟩ := staff
      cases w with
      | none => cases one
      | some w =>
      obtain ⟨ms,js,hm,bounds,hj,keys,pays⟩ := ih ws rest fun t h => places t (by simp [h])
      obtain ⟨bound,j,run,ks,ps⟩ := worker_pays (h := h) (a := a) one added (places t (by simp))
      refine ⟨w :: ms,j :: js,by simp [List.mapM_cons, hm],by simp [bound, bounds],
        by simp [List.mapM_cons, run, hj],?_,?_⟩
      · simp only [List.flatten_cons, List.flatMap_cons, List.map_append, ks, keys]
      · intro x hx
        rcases List.mem_append.mp (List.flatten_cons ▸ hx) with h | h
        · exact ps x h
        · exact pays x h

theorem certified {a : Source k n} {word : Nat} (model : Rendered d spec)
    (numbers : a.partitions d = true) {ws : List (Option Worked)} {collector : Option Handled}
    (staff : Staffed d spec word a.tasks ws)
    (takes : collector.any (·.matches d word a) = true) : Preserves d spec (linked ws collector) := by
  cases collector with
  | none => cases takes
  | some h =>
  simp only [Option.any_some, Handled.matches, Bool.and_eq_true, beq_iff_eq, List.all_eq_true] at takes
  obtain ⟨⟨⟨⟨added,size⟩,expect⟩,header⟩,lands⟩ := takes
  simp only [Source.partitions, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq, List.all_eq_true,
    List.mem_range] at numbers
  obtain ⟨⟨⟨⟨⟨⟨_,rows⟩,positive⟩,count⟩,order⟩,placed⟩,share⟩ := numbers
  obtain ⟨ms,js,hm,bounds,hj,keys,pays⟩ := crew_pays (h := h) (a := a) added a.tasks ws staff
    fun t ht q hq => ⟨size ▸ (placed t ht q hq).1,(placed t ht q hq).2,lands t ht q hq⟩
  have same : (Crew.jobs ⟨d.domain,h.size,h.expect,js⟩).map key = (a.crew d.domain).jobs.map key := by
    simpa only [Crew.jobs, Source.crew, List.flatMap_def] using keys
  refine ⟨⟨ms,h⟩,⟨d.domain,h.size,h.expect,js⟩,by simp [linked, hm],header,
    by simp [Linked.crew, bounds, hj, guard],?_⟩
  have total (i : Nat) (c : List Job) : (c.filter (·.cell == i)).map Job.draws =
      ((c.map key).filter (·.1 == i)).map Prod.snd := by
    rw [List.filter_map, List.map_map]; rfl
  have cells (j) (hj : j ∈ Crew.jobs ⟨d.domain,h.size,h.expect,js⟩) :
      j.cell < h.size := by
    have : key j ∈ (a.crew d.domain).jobs.map key := same ▸ List.mem_map_of_mem hj
    obtain ⟨s,hs,eq⟩ := List.mem_map.mp this
    simp only [Crew.jobs, Source.crew, List.mem_flatten, List.mem_map] at hs
    obtain ⟨_,⟨t,ht,rfl⟩,hs⟩ := hs
    obtain ⟨q,hq,rfl⟩ := List.mem_map.mp hs
    have low := (placed t ht q hq).1
    have cell : (t.job a.index q).cell = j.cell := congrArg Prod.fst eq
    show j.cell < h.size
    rw [size, ← cell]; exact low
  refine renders model rfl (size.trans rows) order ⟨expect ▸ positive,?_,cells,?_,?_⟩
  · have := congrArg List.length same
    simp only [List.length_map] at this
    rw [this, count]; exact expect.symm
  · intro i hi
    have : i < a.size := size ▸ hi
    rw [total, same, ← total]; exact share i this
  · intro j hj xs len low
    exact pays j hj xs len low

end Crew
end HaleRaster
