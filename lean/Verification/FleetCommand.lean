/- A command that renders with a crew. A task is one worker's `run` as
   the source states it: ranges, the coordinates it sends beside the
   total, and the same block of a sampled command. The collector has an
   index expression over the coordinates it receives. -/
namespace HaleIR.Sampling.Fleet

open Command

variable {k n : Nat}

def Crew.lines (header : List String) (cells : List W) : List String :=
  header ++ cells.map fun x => toString x.toInt

/-- An image a crew may print: the reference's own output for some valid
    tape, whose answers are the ones the workers took, each used once. -/
def Allowed (c : Crew) (d : Sweep k) (spec : Body k) (s : State) (cells : List W) : Prop :=
  ∃ t : Tape, d.valid t ∧ (∀ i < c.size, t (d.rows.getD i []) = answers s.arrived i) ∧
    d.matchesOutput spec t (some (Crew.lines d.prefixLines cells))

/-- In every reachable state there is no image yet, or there is one, it
    is allowed, and no work is left. -/
def Renders (c : Crew) (d : Sweep k) (spec : Body k) : Prop :=
  ∀ s, Reaches c s →
    (c.collected s.arrived).prints = [] ∨
    ∃ cells, (c.collected s.arrived).prints = [cells] ∧ s.flight = [] ∧
      s.workers.flatMap Worker.todo = [] ∧ (s.arrived.map Sent.job).Perm c.jobs ∧
      Allowed c d spec s cells

/-- The cells of the collector are the rows of the sweep, in order. -/
def numbered (d : Sweep k) : Bool :=
  (List.range d.rows.length).all fun i => d.rows.idxOf (d.rows.getD i []) == i

theorem renders {c : Crew} {d : Sweep k} {spec : Body k} (model : Rendered d spec)
    (bound : c.bound = d.domain) (size : c.size = d.rows.length) (order : numbered d = true)
    (split : c.Splits d.draws fun i => d.source spec (d.rows.getD i [])) : Renders c d spec := by
  intro s run
  rcases printed run split with none | ⟨image,flight,todo,took⟩
  · exact .inl none
  have all : s.arrived.length = c.expect := by
    apply Classical.byContradiction
    intro h
    rw [collected_prints c s.arrived split.positive (complete run split.count).1,
      ite_eq_right h] at image
    simp at image
  refine .inr ⟨_,image,flight,todo,accounted run split.count all,?_⟩
  let t : Tape := fun p => answers s.arrived (d.rows.idxOf p)
  have place : ∀ i < c.size, t (d.rows.getD i []) = answers s.arrived i := by
    intro i hi
    have h := List.all_eq_true.mp order i (List.mem_range.mpr (size ▸ hi))
    simp only [beq_iff_eq] at h
    simp only [t, h]
  have valid : d.valid t := by
    intro p hp
    have hi := List.idxOf_lt_length_of_mem hp
    have h := took (d.rows.idxOf p) (size ▸ hi)
    exact ⟨h.1,fun r hr => bound ▸ h.2 r hr⟩
  refine ⟨t,valid,place,?_⟩
  unfold Sweep.matchesOutput MatchesOutput Crew.lines
  congr 2
  apply List.ext_getElem (by simp [size])
  intro i hi hj
  have hi : i < c.size := by simpa using hi
  have hr : i < d.rows.length := size ▸ hi
  simp only [List.getElem_map, List.getElem_range]
  have row : d.rows.getD i [] = d.rows[i] := by simp [List.getD, hr]
  have here := place i hi
  rw [row] at here
  rw [row, here]
  have exact_ := model.pixel d.rows[i] (answers s.arrived i) (took i hi).1
  rw [← exact_, Sweep.pixel, BitVec.ofInt_toInt]

/-- One worker of the source. `coords` give the position of a cell from
    the loop indices, and `step` is the body of the loop that draws, over
    the same indices, the running total and the loop's own counter. -/
structure Task (k n : Nat) where
  dims : List Nat
  coords : Fin n → Expr dims.length .word
  count : Nat
  step : Block k false (dims.length+2)

/-- `index` is the collector's cell for the coordinates of a message. -/
structure Source (k n : Nat) where
  prefixLines : List Literal
  tasks : List (Task k n)
  index : Expr n .word
  size : Nat
  expect : Nat

def Task.sent (w : Task k n) (q : Position) : Inputs n := fun i => eval (indices q) (w.coords i)

def Task.position (w : Task k n) (q : Position) : Position :=
  List.ofFn fun i => (w.sent q i).toNat

/-- The word a job sends is what the source loop leaves in its total. -/
def Task.job (w : Task k n) (index : Expr n .word) (q : Position) : Job where
  cell := (eval (w.sent q) index : W).toNat
  draws := w.count
  value := fun xs => ((iterations w.step q 0 w.count xs 0).map Prod.snd).getD 0

def Source.crew (a : Source k n) (bound : Nat) : Crew where
  bound := bound
  size := a.size
  expect := a.expect
  workers := a.tasks.map fun w => (positions w.dims).map (w.job a.index)

/-- What an argument of the update may use at a cell: the draw, then the
    coordinates that are sent. -/
def seen (m r : Nat) (sent : Inputs n) : Inputs m := fun x =>
  if x.val = 0 then BitVec.ofNat 64 r
  else if h : x.val - 1 < n then sent ⟨x.val-1,h⟩ else 0

/-- The step sees a cell only through the coordinates that are sent. So
    the reduction at a cell is the same whichever worker does it. -/
structure Local (d : Sweep k) (w : Task k n) : Prop where
  bound : w.step.bound = d.domain
  callee : w.step.callee = d.update
  inputs : ∀ (ρ : Inputs w.dims.length) (j r : Nat) (a : W),
    List.ofFn (w.step.arguments (extend (extend ρ a) (BitVec.ofNat 64 j)) r) =
    List.ofFn (put (fun i => eval (seen _ r fun c => eval ρ (w.coords c)) (d.args i)) d.slot a)

theorem Local.arguments {d : Sweep k} {w : Task k n} (pr : Local d w) (q : Position) (j r : Nat)
    (a : W) : w.step.arguments (extend (extend (indices q) a) (BitVec.ofNat 64 j)) r =
      put (d.environment (w.position q) r) d.slot a := by
  have same : (fun i => eval (seen (d.axes.length+1) r (w.sent q)) (d.args i)) =
      d.environment (w.position q) r := by
    funext i
    refine congrArg (fun ρ => eval ρ (d.args i)) ?_
    funext ⟨x,hx⟩
    cases x with
    | zero => simp [seen]
    | succ x =>
      by_cases h : x < n <;> simp [seen, Task.position, List.getD, h]
  funext i
  have eq := congrArg (fun xs => xs[i.val]?) (pr.inputs (indices q) j r a)
  change (List.ofFn _)[i.val]? = (List.ofFn (put (fun i => eval (seen _ r (w.sent q)) (d.args i)) d.slot a))[i.val]? at eq
  rw [same] at eq
  simpa only [List.getElem?_ofFn, dite_eq_left i.isLt, Option.some.injEq] using eq

theorem ran {d : Sweep k} {w : Task k n} (pr : Local d w) (q : Position) (xs : List Nat)
    (safe : ∀ r ∈ xs, r < d.domain) (j : Nat) (a : W) :
    (iterations w.step q j xs.length xs a).map Prod.snd =
      some (run d.update d.slot a (xs.map (d.environment (w.position q)))) := by
  induction xs generalizing j a with
  | nil => rfl
  | cons r xs ih =>
    have rest := ih (fun x hx => safe x (by simp [hx])) (j+1)
      (eval (put (d.environment (w.position q) r) d.slot a) d.update.code)
    simp only [List.length_cons, iterations, pr.bound, safe r (by simp), ite_true, pr.callee,
      pr.arguments, List.map_cons]
    obtain ⟨⟨_,last⟩,here,out⟩ := Option.map_eq_some_iff.mp rest
    simp only at out
    rw [here]
    simpa [run] using out

/-- The numbers of the source: every job is at a row of the sweep, and
    the jobs of a row share its draws. -/
def Source.partitions (a : Source k n) (d : Sweep k) : Bool :=
  let c := a.crew d.domain
  a.prefixLines.map Literal.line == d.prefixLines && a.size == d.rows.length &&
  decide (0 < a.expect) && c.jobs.length == a.expect && numbered d &&
  (a.tasks.all fun w => (positions w.dims).all fun q =>
    decide ((w.job a.index q).cell < a.size) &&
    d.rows.getD (w.job a.index q).cell [] == w.position q) &&
  (List.range a.size).all fun i =>
    ((c.jobs.filter (·.cell == i)).map Job.draws).sum == d.draws

/-- The reduction of a share of a cell's draws, whatever its length. -/
def Reduced (d : Sweep k) (spec : Body k) : Prop :=
  ∀ p xs, run d.update d.slot 0 (xs.map (d.environment p)) =
    BitVec.ofInt 64 (amount (d.source spec p) xs)

theorem reduced {d : Sweep k} {spec : Body k} {m : HaleCore.Model} {g : HaleCore.Group}
    {entries : List (Body k)} (image : Image m g spec entries d.slot)
    (selected : d.update.fn ∈ m.groupFns g)
    (unique : entries.filter (fun row => decide (row.fn = d.update.fn)) = [d.update]) :
    Reduced d spec := by
  obtain ⟨other,mem,id,sums,_⟩ := image.exact d.update.fn selected
  have same : other ∈ entries.filter (fun row => decide (row.fn = d.update.fn)) :=
    List.mem_filter.mpr ⟨mem,decide_eq_true id⟩
  rw [unique, List.mem_singleton] at same
  subst other
  intro p xs
  rw [sums, zero_word, BitVec.toInt_zero, Int.zero_add, Sweep.amount_map]
  rfl

/-- The source command with its workers is one of the crews above, and
    every image it can print is the reference's. -/
theorem source {a : Source k n} {d : Sweep k} {spec : Body k} (model : Rendered d spec)
    (sums : Reduced d spec) (steps : ∀ w ∈ a.tasks, Local d w)
    (numbers : a.partitions d = true) : Renders (a.crew d.domain) d spec := by
  simp only [Source.partitions, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq, List.all_eq_true,
    List.mem_range] at numbers
  obtain ⟨⟨⟨⟨⟨⟨_,size⟩,positive⟩,count⟩,order⟩,placed⟩,share⟩ := numbers
  have member : ∀ j ∈ (a.crew d.domain).jobs, ∃ w ∈ a.tasks, ∃ q ∈ positions w.dims,
      j = w.job a.index q := by
    intro j h
    simp only [Crew.jobs, Source.crew, List.mem_flatten, List.mem_map] at h
    obtain ⟨_,⟨w,hw,rfl⟩,h⟩ := h
    obtain ⟨q,hq,rfl⟩ := List.mem_map.mp h
    exact ⟨w,hw,q,hq,rfl⟩
  refine renders model rfl size order ⟨positive,count,?_,share,?_⟩
  · intro j h
    obtain ⟨w,hw,q,hq,rfl⟩ := member j h
    exact (placed w hw q hq).1
  · intro j h xs len low
    obtain ⟨w,hw,q,hq,rfl⟩ := member j h
    have len : xs.length = w.count := len
    simp only [(placed w hw q hq).2]
    have all := ran (steps w hw) q xs low 0 0
    rw [len] at all
    simp only [Task.job, all, Option.getD_some]
    exact sums _ _

end HaleIR.Sampling.Fleet
