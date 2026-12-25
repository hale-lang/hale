/- Rendering by several workers. Each worker takes its own draws and
   sends one message for each of its jobs: a cell and a share of that
   cell's total. A collector adds every message to its cell and prints
   once it has counted all of them. The generator and the delivery are
   shared, so the order of draws, sends and deliveries across workers is
   not fixed. Everything here holds for every such order. -/
namespace HaleIR.Sampling.Fleet

abbrev W := BitVec 64

/-- One message a worker will send. `value` is the word it carries, as a
    function of the answers to this job's own draws. -/
structure Job where
  cell : Nat
  draws : Nat
  value : List Nat → W

/-- A job and the answers its worker took for it. -/
structure Sent where
  job : Job
  answers : List Nat

def Sent.word (m : Sent) : W := m.job.value m.answers

/-- What a worker has left. `taken` are the answers for the first job. -/
structure Worker where
  taken : List Nat := []
  todo : List Job

/-- `size` cells, and a collector that prints at message `expect`. -/
structure Crew where
  bound : Nat
  size : Nat
  expect : Nat
  workers : List (List Job)

def Crew.jobs (c : Crew) : List Job := c.workers.flatten

/-- The messages in flight are a bag, and `arrived` is in the order in
    which the collector took them. -/
structure State where
  workers : List Worker
  flight : List Sent := []
  arrived : List Sent := []

def Crew.start (c : Crew) : State := {workers := c.workers.map fun js => {todo := js}}

/-- Any worker may move, and any message in flight may be the next one
    the collector takes. The collector takes one at a time. -/
inductive Step (c : Crew) : State → State → Prop where
  | draw {a b f g taken j js r} : r < c.bound → taken.length < j.draws →
      Step c ⟨a ++ ⟨taken,j::js⟩ :: b,f,g⟩ ⟨a ++ ⟨taken ++ [r],j::js⟩ :: b,f,g⟩
  | send {a b f g taken j js} : taken.length = j.draws →
      Step c ⟨a ++ ⟨taken,j::js⟩ :: b,f,g⟩ ⟨a ++ ⟨[],js⟩ :: b,⟨j,taken⟩ :: f,g⟩
  | deliver {ws f₁ f₂ g m} : Step c ⟨ws,f₁ ++ m :: f₂,g⟩ ⟨ws,f₁ ++ f₂,g ++ [m]⟩

inductive Reaches (c : Crew) : State → Prop where
  | start : Reaches c c.start
  | step {s t} : Reaches c s → Step c s t → Reaches c t

/-- The collector: its cells, how many messages it counted, and what it
    printed. Each print is the cells in order. -/
structure Collector where
  cells : Nat → W := fun _ => 0
  seen : Nat := 0
  prints : List (List W) := []

def Collector.take (c : Crew) (s : Collector) (m : Nat × W) : Collector :=
  let cells := fun i => if i = m.1 then s.cells i + m.2 else s.cells i
  {cells, seen := s.seen + 1,
   prints := if s.seen + 1 = c.expect then s.prints ++ [(List.range c.size).map cells] else s.prints}

def Sent.message (m : Sent) : Nat × W := (m.job.cell,m.word)

def Crew.collected (c : Crew) (ms : List Sent) : Collector :=
  (ms.map Sent.message).foldl (Collector.take c) {}

/-- The answers that went into a cell, in the order of arrival. -/
def answers (ms : List Sent) (i : Nat) : List Nat :=
  (ms.filter (·.job.cell == i)).flatMap Sent.answers

def share (ms : List Sent) (i : Nat) : W := ((ms.filter (·.job.cell == i)).map Sent.word).sum

private theorem collected_append (c : Crew) (ms : List Sent) (m : Sent) :
    c.collected (ms ++ [m]) = (c.collected ms).take c m.message := by
  simp [Crew.collected]

private theorem reverse {P : List Sent → Prop} (nil : P [])
    (snoc : ∀ ms m, P ms → P (ms ++ [m])) (ms : List Sent) : P ms := by
  have : ∀ xs : List Sent, P xs.reverse := by
    intro xs
    induction xs with
    | nil => exact nil
    | cons x xs ih => rw [List.reverse_cons]; exact snoc _ _ ih
  simpa using this ms.reverse

theorem collected_cells (c : Crew) (ms : List Sent) :
    (c.collected ms).seen = ms.length ∧ ∀ i, (c.collected ms).cells i = share ms i := by
  induction ms using reverse with
  | nil => exact ⟨rfl,fun _ => rfl⟩
  | snoc ms m ih =>
    rw [collected_append]
    refine ⟨by simp [Collector.take, ih.1],fun i => ?_⟩
    simp only [Collector.take, Sent.message, ih.2, share, List.filter_append, List.map_append,
      List.sum_append]
    by_cases h : i = m.job.cell
    · subst h; simp
    · have : (m.job.cell == i) = false := by simpa using fun e => h e.symm
      simp [h, this]

/-- Nothing is printed before the last expected message, and one image
    is printed then. -/
theorem collected_prints (c : Crew) (ms : List Sent) (positive : 0 < c.expect)
    (most : ms.length ≤ c.expect) :
    (c.collected ms).prints =
      if ms.length = c.expect then [(List.range c.size).map (share ms)] else [] := by
  induction ms using reverse with
  | nil => rw [ite_eq_right (by simpa using Nat.ne_of_lt positive)]; rfl
  | snoc ms m ih =>
    have less : ms.length < c.expect := by simp at most; omega
    have cells := (collected_cells c (ms ++ [m])).2
    rw [collected_append] at cells ⊢
    have none := ih (Nat.le_of_lt less)
    rw [ite_eq_right (Nat.ne_of_lt less)] at none
    simp only [Collector.take] at cells ⊢
    simp only [(collected_cells c ms).1, none, List.length_append, List.length_singleton,
      List.nil_append]
    split
    · congr 1; exact List.map_congr_left fun i _ => cells i
    · rfl

/-- What a state keeps of the crew's jobs. Each is still to do, in flight
    or taken, exactly once, and what was sent has all of its draws. -/
structure Kept (c : Crew) (s : State) : Prop where
  jobs : (s.workers.flatMap Worker.todo ++ (s.flight ++ s.arrived).map Sent.job).Perm c.jobs
  taken : ∀ w ∈ s.workers, ∀ r ∈ w.taken, r < c.bound
  sent : ∀ m ∈ s.flight ++ s.arrived, m.answers.length = m.job.draws ∧ ∀ r ∈ m.answers, r < c.bound

theorem kept {c : Crew} {s : State} (run : Reaches c s) : Kept c s := by
  induction run with
  | start =>
    refine ⟨?_,?_,by simp [Crew.start]⟩
    · have whole : (c.workers.map fun js => ({todo := js} : Worker)).flatMap Worker.todo = c.jobs := by
        rw [List.flatMap_map, Crew.jobs, List.flatMap_def]; simp
      simp [Crew.start, whole]
    · intro w h r hr
      simp only [Crew.start, List.mem_map] at h
      obtain ⟨_,_,rfl⟩ := h
      simp at hr
  | step _ move ih =>
    obtain ⟨jobs,taken,sent⟩ := ih
    cases move with
    | @draw a b f g got j js r low _ =>
      refine ⟨by simpa using jobs,?_,sent⟩
      intro w hw x hx
      simp only [List.mem_append, List.mem_cons] at hw taken
      rcases hw with h | rfl | h
      · exact taken w (.inl h) x hx
      · simp only [List.mem_append, List.mem_singleton] at hx
        rcases hx with h | rfl
        · exact taken _ (.inr (.inl rfl)) x h
        · exact low
      · exact taken w (.inr (.inr h)) x hx
    | @send a b f g got j js all =>
      refine ⟨?_,?_,?_⟩
      · refine List.Perm.trans ?_ jobs
        simp only [List.flatMap_append, List.flatMap_cons, List.cons_append, List.map_cons,
          List.append_assoc]
        refine List.Perm.append_left _ ?_
        have := List.perm_middle (a := j) (l₁ := js ++ b.flatMap Worker.todo)
          (l₂ := (f ++ g).map Sent.job)
        simpa only [List.append_assoc] using this
      · intro w hw x hx
        simp only [List.mem_append, List.mem_cons] at hw taken
        rcases hw with h | rfl | h
        · exact taken w (.inl h) x hx
        · simp at hx
        · exact taken w (.inr (.inr h)) x hx
      · intro m hm
        rcases List.mem_cons.mp hm with rfl | h
        · exact ⟨all,taken ⟨got,j::js⟩ (by simp)⟩
        · exact sent m h
    | @deliver ws f₁ f₂ g m =>
      have move : (f₁ ++ f₂ ++ (g ++ [m])).Perm (f₁ ++ m :: f₂ ++ g) := by
        refine List.Perm.trans ?_ ((List.perm_middle (a := m)).append_right g).symm
        rw [← List.append_assoc]
        exact List.perm_append_singleton m _
      exact ⟨((move.map Sent.job).append_left _).trans jobs,taken,
        fun x hx => sent x (move.mem_iff.mp hx)⟩

/-- An image is printed only when every worker is done and nothing is in
    flight. So the collector does not need to be told that the workers
    have ended. -/
theorem complete {c : Crew} {s : State} (run : Reaches c s)
    (count : c.jobs.length = c.expect) :
    s.arrived.length ≤ c.expect ∧
    (s.arrived.length = c.expect → s.flight = [] ∧ s.workers.flatMap Worker.todo = [] ∧
      (s.arrived.map Sent.job).Perm c.jobs) := by
  have jobs := (kept run).jobs
  have len := jobs.length_eq
  simp only [List.length_append, List.length_map] at len
  refine ⟨by omega,fun all => ?_⟩
  have f : s.flight = [] := List.eq_nil_of_length_eq_zero (by omega)
  have w : s.workers.flatMap Worker.todo = [] := List.eq_nil_of_length_eq_zero (by omega)
  refine ⟨f,w,?_⟩
  simpa [f,w] using jobs

/-- How the jobs share out the cells. For each cell the draws of its jobs
    add up to the draws of the specification. One worker may do a whole
    cell, or several may each do a part of it. -/
structure Crew.Splits (c : Crew) (draws : Nat) (signal : Nat → Nat → W) : Prop where
  positive : 0 < c.expect
  count : c.jobs.length = c.expect
  inside : ∀ j ∈ c.jobs, j.cell < c.size
  share : ∀ i < c.size, ((c.jobs.filter (·.cell == i)).map Job.draws).sum = draws
  value : ∀ j ∈ c.jobs, ∀ xs, xs.length = j.draws → (∀ r ∈ xs, r < c.bound) →
    j.value xs = BitVec.ofInt 64 (amount (signal j.cell) xs)

private theorem job_filter (ms : List Sent) (i : Nat) :
    (ms.filter (·.job.cell == i)).map Sent.job = (ms.map Sent.job).filter (·.cell == i) := by
  rw [List.filter_map]; rfl

private theorem answered (ms : List Sent) (ok : ∀ m ∈ ms, m.answers.length = m.job.draws) :
    (ms.flatMap Sent.answers).length = ((ms.map Sent.job).map Job.draws).sum := by
  induction ms with
  | nil => rfl
  | cons m ms ih =>
    simp only [List.flatMap_cons, List.length_append, List.map_cons, List.sum_cons,
      ok m (by simp), ih fun x h => ok x (by simp [h])]

private theorem summed {i : Nat} {signal : Nat → Nat → W} (ms : List Sent)
    (ok : ∀ m ∈ ms, m.job.cell = i ∧ m.word = BitVec.ofInt 64 (amount (signal m.job.cell) m.answers)) :
    (ms.map Sent.word).sum = BitVec.ofInt 64 (amount (signal i) (ms.flatMap Sent.answers)) := by
  induction ms with
  | nil => rfl
  | cons m ms ih =>
    obtain ⟨cell,word⟩ := ok m (by simp)
    rw [List.map_cons, List.sum_cons, ih fun x h => ok x (by simp [h]), word, cell,
      List.flatMap_cons, amount_append, BitVec.ofInt_add]

/-- Whatever the order was, a printed image is the specified total of
    each cell, over answers that the workers really took for that cell. -/
theorem printed {c : Crew} {s : State} {draws : Nat} {signal : Nat → Nat → W}
    (run : Reaches c s) (split : c.Splits draws signal) :
    (c.collected s.arrived).prints = [] ∨
    ((c.collected s.arrived).prints = [(List.range c.size).map fun i =>
        BitVec.ofInt 64 (amount (signal i) (answers s.arrived i))] ∧
      s.flight = [] ∧ s.workers.flatMap Worker.todo = [] ∧
      ∀ i < c.size, (answers s.arrived i).length = draws ∧ ∀ r ∈ answers s.arrived i, r < c.bound) := by
  obtain ⟨most,ended⟩ := complete run split.count
  rw [collected_prints c s.arrived split.positive most]
  split
  next all =>
    obtain ⟨flight,todo,jobs⟩ := ended all
    have sent := (kept run).sent
    have mine : ∀ m ∈ s.arrived, m.job ∈ c.jobs ∧ m.answers.length = m.job.draws ∧
        ∀ r ∈ m.answers, r < c.bound := fun m h =>
      ⟨jobs.mem_iff.mp (List.mem_map_of_mem h),sent m (by simp [h])⟩
    refine .inr ⟨?_,flight,todo,?_⟩
    · congr 1
      apply List.map_congr_left
      intro i _
      refine summed _ fun m h => ?_
      obtain ⟨mem,at_⟩ := List.mem_filter.mp h
      obtain ⟨job,len,low⟩ := mine m mem
      exact ⟨by simpa using at_,split.value m.job job m.answers len low⟩
    · intro i hi
      constructor
      · rw [answers, answered _ fun m h => (mine m (List.mem_filter.mp h).1).2.1, job_filter]
        rw [← split.share i hi]
        exact ((jobs.filter _).map Job.draws).sum_nat
      · intro r h
        obtain ⟨m,h,hr⟩ := List.mem_flatMap.mp h
        exact (mine m (List.mem_filter.mp h).1).2.2 r hr
  next => exact .inl rfl

/-- Every message in the total was taken once, and every draw a worker
    made is in the tape of the cell it was made for. -/
theorem accounted {c : Crew} {s : State} (run : Reaches c s)
    (count : c.jobs.length = c.expect) (all : s.arrived.length = c.expect) :
    (s.arrived.map Sent.job).Perm c.jobs := ((complete run count).2 all).2.2

end HaleIR.Sampling.Fleet
