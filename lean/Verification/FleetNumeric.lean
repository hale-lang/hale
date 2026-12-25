/- Rendering by several workers whose shares are not exact.

   `Fleet` holds a crew to the reference word for word: each message is
   the reference's total of its answers. A worker that shades in floating
   point rounds, so its message is only close to the exact total, and how
   close depends on how many draws it summed. When a cell's draws are
   split between workers, each rounds its own share: the cell's error is
   the sum of its shares' errors, not the error of one sum.

   `Crew.Near` states that of every job: its word, as a signed integer,
   is within its tolerance of the exact contribution of its answers, and
   at most its size. The sizes of a cell's jobs stay below 2^63, so the
   collector's additions do not wrap and are those of the integers. Then
   in every order of draws, sends and deliveries, a printed cell is within
   the sum of its jobs' tolerances of the exact total of the answers the
   workers took for it (`near`, `near_image`).

   `shaded` supplies a job's tolerance from the rounding model: a job
   whose word is `HaleRound.printed` of its answers' machine values, each
   within `η` of its exact value. -/
namespace HaleIR.Sampling.Fleet

/-- How close a crew's words are to exact contributions. `exact i r` is
    what an answer `r` adds to cell `i`, exactly. -/
structure Crew.Near (c : Crew) (draws : Nat) (exact : Nat → Nat → Rat) (tol : Job → Rat)
    (mag : Job → Nat) : Prop where
  positive : 0 < c.expect
  count : c.jobs.length = c.expect
  inside : ∀ j ∈ c.jobs, j.cell < c.size
  share : ∀ i < c.size, ((c.jobs.filter (·.cell == i)).map Job.draws).sum = draws
  close : ∀ j ∈ c.jobs, ∀ xs, xs.length = j.draws → (∀ r ∈ xs, r < c.bound) →
    (((j.value xs).toInt : Rat) - (xs.map (exact j.cell)).sum).abs ≤ tol j
  size : ∀ j ∈ c.jobs, ∀ xs, xs.length = j.draws → (∀ r ∈ xs, r < c.bound) →
    (j.value xs).toInt.natAbs ≤ mag j
  room : ∀ i < c.size, ((c.jobs.filter (·.cell == i)).map mag).sum < 2^63

/-- What a cell may be off by: the tolerances of its jobs. -/
def Crew.budget (c : Crew) (tol : Job → Rat) (i : Nat) : Rat :=
  ((c.jobs.filter (·.cell == i)).map tol).sum

private theorem rabs_add (a b : Rat) : (a + b).abs ≤ a.abs + b.abs := by
  rcases Rat.le_total (a := 0) (b := a) with ha | ha <;>
    rcases Rat.le_total (a := 0) (b := b) with hb | hb <;>
    rcases Rat.le_total (a := 0) (b := a + b) with hc | hc <;>
    simp only [Rat.abs_of_nonneg, Rat.abs_of_nonpos, ha, hb, hc] <;> grind

/-- Words whose sizes add up to less than 2^63 add as integers. -/
theorem sum_toInt (ws : List W) (room : (ws.map fun w => w.toInt.natAbs).sum < 2^63) :
    ws.sum.toInt = (ws.map BitVec.toInt).sum := by
  induction ws with
  | nil => rfl
  | cons w ws ih =>
    simp only [List.map_cons, List.sum_cons] at room ⊢
    have rest : (ws.map fun w => w.toInt.natAbs).sum < 2^63 := by omega
    have small : ((ws.map BitVec.toInt).sum).natAbs ≤ (ws.map fun w => w.toInt.natAbs).sum := by
      clear ih room rest
      induction ws with
      | nil => simp
      | cons v vs ih => simp only [List.map_cons, List.sum_cons]; omega
    rw [BitVec.toInt_add, ih rest]
    exact Int.bmod_eq_of_le (by omega) (by omega)

private theorem nothing : ((0:Rat) - 0).abs ≤ 0 := by
  have h : ((0:Rat) - 0) = 0 := by grind
  rw [h, Rat.abs_of_nonneg (x := 0) (by grind)]
  grind

private theorem perm_rsum {a b : List Rat} (h : a.Perm b) : a.sum = b.sum := by
  induction h with
  | nil => rfl
  | cons _ _ ih => simp only [List.sum_cons, ih]
  | swap x y l => simp only [List.sum_cons]; grind
  | trans _ _ ih₁ ih₂ => exact ih₁.trans ih₂

private theorem crew_answered (ms : List Sent) (ok : ∀ m ∈ ms, m.answers.length = m.job.draws) :
    (ms.flatMap Sent.answers).length = ((ms.map Sent.job).map Job.draws).sum := by
  induction ms with
  | nil => rfl
  | cons m ms ih =>
    simp only [List.flatMap_cons, List.length_append, List.map_cons, List.sum_cons,
      ok m (by simp), ih fun x h => ok x (by simp [h])]

/-- The messages of one cell, each close to its exact share. -/
private theorem shares_close {i : Nat} {exact : Nat → Nat → Rat} {tol : Job → Rat}
    (ms : List Sent)
    (ok : ∀ m ∈ ms, m.job.cell = i ∧
      (((m.word).toInt : Rat) - (m.answers.map (exact i)).sum).abs ≤ tol m.job) :
    ((((ms.map Sent.word).map BitVec.toInt).sum : Int) - ((ms.flatMap Sent.answers).map (exact i)).sum
      : Rat).abs ≤ ((ms.map Sent.job).map tol).sum := by
  induction ms with
  | nil => exact nothing
  | cons m ms ih =>
    have here := (ok m (by simp)).2
    have rest := ih fun x h => ok x (by simp [h])
    simp only [List.map_cons, List.sum_cons, List.flatMap_cons, List.map_append, List.sum_append,
      Rat.intCast_add]
    have tri := rabs_add (((m.word).toInt : Rat) - (m.answers.map (exact i)).sum)
      ((((ms.map Sent.word).map BitVec.toInt).sum : Int) - ((ms.flatMap Sent.answers).map (exact i)).sum)
    have eq : ((m.word).toInt : Rat) + ((((ms.map Sent.word).map BitVec.toInt).sum : Int) : Rat) -
        ((m.answers.map (exact i)).sum + ((ms.flatMap Sent.answers).map (exact i)).sum) =
        ((m.word).toInt : Rat) - (m.answers.map (exact i)).sum +
        (((((ms.map Sent.word).map BitVec.toInt).sum : Int) : Rat) -
          ((ms.flatMap Sent.answers).map (exact i)).sum) := by grind
    rw [eq]
    grind

private theorem sizes {mag : Job → Nat} (ms : List Sent)
    (ok : ∀ m ∈ ms, (m.word).toInt.natAbs ≤ mag m.job) :
    ((ms.map Sent.word).map fun w => w.toInt.natAbs).sum ≤ ((ms.map Sent.job).map mag).sum := by
  induction ms with
  | nil => simp
  | cons m ms ih =>
    simp only [List.map_cons, List.sum_cons]
    have := ok m (by simp)
    have := ih fun x h => ok x (by simp [h])
    omega

/-- Whatever the order was, a printed cell is within the tolerances of
    its jobs of the exact total of the answers the workers took for it. -/
theorem near {c : Crew} {s : State} {draws : Nat} {exact : Nat → Nat → Rat} {tol : Job → Rat}
    {mag : Job → Nat} (run : Reaches c s) (h : c.Near draws exact tol mag) :
    (c.collected s.arrived).prints = [] ∨
    ∃ cells, (c.collected s.arrived).prints = [cells] ∧ s.flight = [] ∧
      s.workers.flatMap Worker.todo = [] ∧ (s.arrived.map Sent.job).Perm c.jobs ∧
      cells.length = c.size ∧
      ∀ i < c.size, (answers s.arrived i).length = draws ∧
        (∀ r ∈ answers s.arrived i, r < c.bound) ∧
        ((((cells.getD i 0).toInt : Int) : Rat) - ((answers s.arrived i).map (exact i)).sum).abs ≤
          c.budget tol i := by
  obtain ⟨most,ended⟩ := complete run h.count
  rw [collected_prints c s.arrived h.positive most]
  split
  next all =>
    obtain ⟨flight,todo,jobs⟩ := ended all
    have sent := (kept run).sent
    have mine : ∀ m ∈ s.arrived, m.job ∈ c.jobs ∧ m.answers.length = m.job.draws ∧
        ∀ r ∈ m.answers, r < c.bound := fun m h =>
      ⟨jobs.mem_iff.mp (List.mem_map_of_mem h),sent m (by simp [h])⟩
    refine .inr ⟨_,rfl,flight,todo,jobs,by simp,fun i hi => ?_⟩
    let here := s.arrived.filter (·.job.cell == i)
    have at_ : ∀ m ∈ here, m.job.cell = i ∧ m.job ∈ c.jobs ∧ m.answers.length = m.job.draws ∧
        ∀ r ∈ m.answers, r < c.bound := by
      intro m hm
      obtain ⟨mem,cell⟩ := List.mem_filter.mp hm
      exact ⟨by simpa using cell,mine m mem⟩
    have same : (here.map Sent.job).Perm (c.jobs.filter (·.cell == i)) := by
      have : here.map Sent.job = (s.arrived.map Sent.job).filter (·.cell == i) := by
        simp only [here]; rw [List.filter_map]; rfl
      rw [this]; exact jobs.filter _
    refine ⟨?_,?_,?_⟩
    · rw [answers, crew_answered _ fun m h => (at_ m h).2.2.1]
      rw [← h.share i hi, (same.map Job.draws).sum_nat]
    · intro r hr
      obtain ⟨m,hm,hr⟩ := List.mem_flatMap.mp hr
      exact (at_ m hm).2.2.2 r hr
    · have cell : (((List.range c.size).map (share s.arrived)).getD i 0) = share s.arrived i := by
        simp [List.getD, hi]
      have fits : ((here.map Sent.word).map fun w => w.toInt.natAbs).sum < 2^63 := by
        have := sizes (mag := mag) here fun m hm =>
          h.size m.job (at_ m hm).2.1 m.answers (at_ m hm).2.2.1 (at_ m hm).2.2.2
        rw [(same.map mag).sum_nat] at this
        have := h.room i hi
        omega
      rw [cell, share, sum_toInt _ fits]
      have := shares_close (i := i) (exact := exact) (tol := tol) here fun m hm =>
        ⟨(at_ m hm).1,(at_ m hm).1 ▸ h.close m.job (at_ m hm).2.1 m.answers (at_ m hm).2.2.1
          (at_ m hm).2.2.2⟩
      rw [perm_rsum (same.map tol)] at this
      exact this
  next => exact .inl rfl

variable {k : Nat}

/-- The same for a sweep: a printed image is, cell by cell, within its
    budget of the exact totals for some valid tape, and that tape gives
    each cell the answers the workers took for it. -/
theorem near_image {c : Crew} {d : Sweep k} {e : Position → Nat → Rat} {tol : Job → Rat}
    {mag : Job → Nat} (bound : c.bound = d.domain) (size : c.size = d.rows.length)
    (order : numbered d = true) (h : c.Near d.draws (fun i => e (d.rows.getD i [])) tol mag) :
    ∀ s, Reaches c s → (c.collected s.arrived).prints = [] ∨
      ∃ cells, (c.collected s.arrived).prints = [cells] ∧ s.flight = [] ∧
        s.workers.flatMap Worker.todo = [] ∧ (s.arrived.map Sent.job).Perm c.jobs ∧
        cells.length = c.size ∧
        ∃ t : Tape, d.valid t ∧ (∀ i < c.size, t (d.rows.getD i []) = answers s.arrived i) ∧
          ∀ i < c.size, ((((cells.getD i 0).toInt : Int) : Rat) -
            ((t (d.rows.getD i [])).map (e (d.rows.getD i []))).sum).abs ≤ c.budget tol i := by
  intro s run
  rcases near run h with none | ⟨cells,image,flight,todo,jobs,len,took⟩
  · exact .inl none
  refine .inr ⟨cells,image,flight,todo,jobs,len,?_⟩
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
    exact ⟨h.1,fun r hr => bound ▸ h.2.1 r hr⟩
  refine ⟨t,valid,place,fun i hi => ?_⟩
  rw [place i hi]
  exact (took i hi).2.2

/-! ### A job's tolerance from the rounding model -/

private theorem rsum_bound (B : Rat) (vs : List Rat) (bound : ∀ v ∈ vs, v.abs ≤ B) :
    vs.sum.abs ≤ (vs.length : Rat) * B := by
  induction vs with
  | nil => simp [Rat.abs_of_nonneg]
  | cons v vs ih =>
    have hv := bound v (by simp)
    have rest := ih (fun w hw => bound w (List.mem_cons_of_mem v hw))
    have tri := rabs_add v vs.sum
    have cast : (((v :: vs).length : Nat) : Rat) = (vs.length : Rat) + 1 := by simp
    rw [List.sum_cons, cast]
    grind

private theorem rabs_mul (a b : Rat) : (a * b).abs = a.abs * b.abs := by
  rcases Rat.le_total (a := 0) (b := a) with ha | ha <;>
    rcases Rat.le_total (a := 0) (b := b) with hb | hb
  · rw [Rat.abs_of_nonneg ha, Rat.abs_of_nonneg hb, Rat.abs_of_nonneg (Rat.mul_nonneg ha hb)]
  · rw [Rat.abs_of_nonneg ha, Rat.abs_of_nonpos hb, Rat.abs_of_nonpos (by
      have := Rat.mul_nonneg ha ((by grind : (0:Rat) ≤ -b)); grind)]; grind
  · rw [Rat.abs_of_nonpos ha, Rat.abs_of_nonneg hb, Rat.abs_of_nonpos (by
      have := Rat.mul_nonneg ((by grind : (0:Rat) ≤ -a)) hb; grind)]; grind
  · rw [Rat.abs_of_nonpos ha, Rat.abs_of_nonpos hb, Rat.abs_of_nonneg (by
      have := Rat.mul_nonneg ((by grind : (0:Rat) ≤ -a)) ((by grind : (0:Rat) ≤ -b)); grind)]; grind

private theorem rabs_nonneg (a : Rat) : 0 ≤ a.abs := by
  rcases Rat.le_total (a := 0) (b := a) with h | h
  · rw [Rat.abs_of_nonneg h]; exact h
  · rw [Rat.abs_of_nonpos h]; grind

private theorem drift_sum (vs es : List Rat) (η : Rat) (pairs : vs.length = es.length)
    (near : ∀ i (h : i < vs.length), (vs[i] - es[i]'(pairs ▸ h)).abs ≤ η) :
    (vs.sum - es.sum).abs ≤ (vs.length : Rat) * η := by
  induction vs generalizing es with
  | nil => cases es with
    | nil =>
      show ((0:Rat) - 0).abs ≤ ((0:Nat) : Rat) * η
      rw [(by grind : ((0:Nat) : Rat) * η = 0)]
      exact nothing
    | cons _ _ => simp at pairs
  | cons v vs ih =>
    cases es with
    | nil => simp at pairs
    | cons e es =>
      simp only [List.length_cons, Nat.add_right_cancel_iff] at pairs
      have first := near 0 (by simp)
      have rest := ih es pairs fun i h => by
        have := near (i+1) (by simp; omega)
        simp only [List.getElem_cons_succ] at this
        exact this
      simp only [List.getElem_cons_zero] at first
      have tri := rabs_add (v - e) (vs.sum - es.sum)
      have cast : (((v :: vs).length : Nat) : Rat) = (vs.length : Rat) + 1 := by simp
      simp only [List.sum_cons, cast]
      have eq : v + vs.sum - (e + es.sum) = v - e + (vs.sum - es.sum) := by grind
      rw [eq]
      grind

private theorem scale_sum (g : Rat) (x : Nat → Rat) (xs : List Nat) :
    (xs.map fun r => g * x r).sum = (xs.map x).sum * g := by
  induction xs with
  | nil => simp
  | cons y ys ih => simp only [List.map_cons, List.sum_cons, ih]; grind

/-- A job that prints, at its scale `g`, the sum of its answers' machine
    values `v`, each at most `B` in size and within `η` of the exact value
    `x`, is within the rounding model's slack and `η` for each draw of
    the exact contribution `g * x`, and its word holds that integer. -/
theorem shaded {g B η : Rat} {v x : Nat → Rat} {bound : Nat} {j : Job}
    (word : ∀ xs, xs.length = j.draws → (∀ r ∈ xs, r < bound) →
      j.value xs = BitVec.ofInt 64 (HaleRound.printed g (xs.map v)))
    (small : ∀ r < bound, (v r).abs ≤ B) (close : ∀ r < bound, (v r - x r).abs ≤ η)
    (mag : Nat)
    (fits : (j.draws : Rat) * B * g.abs + HaleRound.slack B g j.draws ≤ mag)
    (below : mag < 2^63) :
    ∀ xs, xs.length = j.draws → (∀ r ∈ xs, r < bound) →
      (((j.value xs).toInt : Rat) - (xs.map fun r => g * x r).sum).abs ≤
        HaleRound.slack B g j.draws + (j.draws : Rat) * η * g.abs ∧
      (j.value xs).toInt.natAbs ≤ mag := by
  intro xs len low
  have vb : ∀ y ∈ xs.map v, y.abs ≤ B := by
    intro y hy
    obtain ⟨r,hr,rfl⟩ := List.mem_map.mp hy
    exact small r (low r hr)
  have pc := HaleRound.printed_close B g (xs.map v) vb
  simp only [List.length_map, len] at pc
  have sv := rsum_bound B (xs.map v) vb
  simp only [List.length_map, len] at sv
  have g0 := rabs_nonneg g
  -- The printed integer fits in a word.
  obtain ⟨p,hp⟩ : ∃ p, p = HaleRound.printed g (xs.map v) := ⟨_,rfl⟩
  rw [← hp] at pc
  have pq : ((p : Rat)).abs < mag := by
    have tri := rabs_add ((p : Rat) - (xs.map v).sum * g) ((xs.map v).sum * g)
    have eq : (p : Rat) - (xs.map v).sum * g + (xs.map v).sum * g = p := by grind
    rw [eq] at tri
    have m := rabs_mul (xs.map v).sum g
    have : (xs.map v).sum.abs * g.abs ≤ (j.draws : Rat) * B * g.abs :=
      Rat.mul_le_mul_of_nonneg_right sv g0
    grind
  have pint : p.natAbs < mag := by
    have hp : ((p.natAbs : Int) : Rat) = (p : Rat).abs := by
      rcases Int.le_total 0 p with h | h
      · rw [Int.natAbs_of_nonneg h, Rat.abs_of_nonneg (by exact_mod_cast h)]
      · rw [Int.ofNat_natAbs_of_nonpos h, Rat.abs_of_nonpos (by exact_mod_cast h)]; push_cast; rfl
    have : ((p.natAbs : Int) : Rat) < ((mag : Int) : Rat) := by rw [hp]; exact_mod_cast pq
    exact_mod_cast this
  have back : (BitVec.ofInt 64 p).toInt = p := by
    rw [BitVec.toInt_ofInt]
    exact Int.bmod_eq_of_le (by omega) (by omega)
  rw [word xs len low, ← hp, back]
  refine ⟨?_,by omega⟩
  -- Each machine value is within η of the exact one.
  have dv := drift_sum (xs.map v) (xs.map x) η (by simp) fun i h => by
    simp only [List.getElem_map]
    exact close _ (low _ (List.getElem_mem _))
  simp only [List.length_map, len] at dv
  rw [scale_sum]
  have tri := rabs_add ((p : Rat) - (xs.map v).sum * g) (((xs.map v).sum - (xs.map x).sum) * g)
  have eq : (p : Rat) - (xs.map v).sum * g + ((xs.map v).sum - (xs.map x).sum) * g =
      (p : Rat) - (xs.map x).sum * g := by grind
  rw [eq] at tri
  have m := rabs_mul ((xs.map v).sum - (xs.map x).sum) g
  have : ((xs.map v).sum - (xs.map x).sum).abs * g.abs ≤ (j.draws : Rat) * η * g.abs :=
    Rat.mul_le_mul_of_nonneg_right dv g0
  grind

/-! ### With the visibility contract -/

private theorem le_nsum {l : List Nat} {a : Nat} (h : a ∈ l) : a ≤ l.sum := by
  induction l with
  | nil => cases h
  | cons x xs ih =>
    rcases List.mem_cons.mp h with rfl | h
    · simp only [List.sum_cons]; omega
    · have := ih h; simp only [List.sum_cons]; omega

/-- A crew whose workers shade each draw as the visibility contract
    allows, within `η` of the exact scene, and each print at scale `g`
    the rounded sum of their own draws' values. Whatever the order of
    draws, sends and deliveries, a printed cell is within the sum of its
    jobs' rounding slacks and `η` per draw, at scale `g`, of the exact
    total of the reference over the answers the workers took for it. -/
theorem rendered_near {d : Sweep k} {spec : HaleIR.Body k} {read : Visibility.Samples}
    {η B g : Rat} {c : Crew} {mag : Job → Nat}
    (ok : Visibility.Sound d spec) (errors : Visibility.Errors d spec read η)
    (bound : c.bound = d.domain) (size : c.size = d.rows.length) (order : numbered d = true)
    (positive : 0 < c.expect) (count : c.jobs.length = c.expect)
    (inside : ∀ j ∈ c.jobs, j.cell < c.size)
    (share : ∀ i < c.size, ((c.jobs.filter (·.cell == i)).map Job.draws).sum = d.draws)
    (word : ∀ j ∈ c.jobs, ∀ xs, xs.length = j.draws → (∀ r ∈ xs, r < c.bound) →
      j.value xs = BitVec.ofInt 64
        (HaleRound.printed g (xs.map (Visibility.observed d spec read (d.rows.getD j.cell [])))))
    (small : ∀ i < c.size, ∀ r < c.bound,
      (Visibility.observed d spec read (d.rows.getD i []) r).abs ≤ B)
    (fits : ∀ j ∈ c.jobs, (j.draws : Rat) * B * g.abs + HaleRound.slack B g j.draws ≤ mag j)
    (room : ∀ i < c.size, ((c.jobs.filter (·.cell == i)).map mag).sum < 2^63) :
    ∀ s, Reaches c s → (c.collected s.arrived).prints = [] ∨
      ∃ cells, (c.collected s.arrived).prints = [cells] ∧ s.flight = [] ∧
        s.workers.flatMap Worker.todo = [] ∧ (s.arrived.map Sent.job).Perm c.jobs ∧
        cells.length = c.size ∧
        ∃ t : Tape, d.valid t ∧ (∀ i < c.size, t (d.rows.getD i []) = answers s.arrived i) ∧
          ∀ i < c.size, ((((cells.getD i 0).toInt : Int) : Rat) -
            ((t (d.rows.getD i [])).map fun r => g * d.target spec (d.rows.getD i []) r).sum).abs ≤
            c.budget (fun j => HaleRound.slack B g j.draws + (j.draws : Rat) * η * g.abs) i := by
  have accurate := Visibility.accurate ok errors
  -- Each answer's machine value is within `η` of the reference's.
  have close : ∀ i < c.size, ∀ r < c.bound,
      (Visibility.observed d spec read (d.rows.getD i []) r -
        d.target spec (d.rows.getD i []) r).abs ≤ η := by
    intro i hi r hr
    have row : d.rows.getD i [] ∈ d.rows := by
      simp only [List.getD, List.getElem?_eq_getElem (size ▸ hi), Option.getD_some]
      exact List.getElem_mem _
    have value : r ∈ d.population.values := by
      simp only [Sweep.population, List.mem_range]; omega
    obtain ⟨_,y,_,reading,near⟩ := accurate _ row r value
    unfold Visibility.observed
    rw [reading]
    simpa using near
  refine near_image (e := fun p r => g * d.target spec p r) bound size order
    ⟨positive,count,inside,share,?_,?_,room⟩
  · intro j hj xs len low
    have at_ := inside j hj
    exact (shaded (word j hj) (small j.cell at_) (close j.cell at_) (mag j) (fits j hj)
      (by have := room j.cell at_
          have mem : mag j ∈ (c.jobs.filter (·.cell == j.cell)).map mag :=
            List.mem_map_of_mem (List.mem_filter.mpr ⟨hj,by simp⟩)
          have := le_nsum mem
          omega) xs len low).1
  · intro j hj xs len low
    have at_ := inside j hj
    exact (shaded (word j hj) (small j.cell at_) (close j.cell at_) (mag j) (fits j hj)
      (by have := room j.cell at_
          have mem : mag j ∈ (c.jobs.filter (·.cell == j.cell)).map mag :=
            List.mem_map_of_mem (List.mem_filter.mpr ⟨hj,by simp⟩)
          have := le_nsum mem
          omega) xs len low).2

/-! ### A crew of shaded jobs, checked by evaluation -/

/-- The same jobs, each printing at scale `g` the rounded sum of the
    values `v` its cell gives its answers. -/
def Crew.shaded (c : Crew) (g : Rat) (v : Nat → Nat → Rat) : Crew :=
  {c with workers := c.workers.map (·.map fun j =>
    {j with value := fun xs => BitVec.ofInt 64 (HaleRound.printed g (xs.map (v j.cell)))})}

theorem shaded_jobs (c : Crew) (g : Rat) (v : Nat → Nat → Rat) :
    (c.shaded g v).jobs = c.jobs.map fun j =>
      {j with value := fun xs => BitVec.ofInt 64 (HaleRound.printed g (xs.map (v j.cell)))} := by
  simp [Crew.shaded, Crew.jobs, List.map_flatten]

/-- What `rendered_near` asks of a crew beside its words, decided. -/
def nearB (c : Crew) (d : Sweep k) (v : Nat → Nat → Rat) (B g : Rat) (mag : Job → Nat) : Bool :=
  c.bound == d.domain && c.size == d.rows.length && numbered d && decide (0 < c.expect) &&
  c.jobs.length == c.expect && c.jobs.all (·.cell < c.size) &&
  (List.range c.size).all (fun i => ((c.jobs.filter (·.cell == i)).map Job.draws).sum == d.draws) &&
  (List.range c.size).all (fun i => (List.range c.bound).all fun r => decide ((v i r).abs ≤ B)) &&
  c.jobs.all (fun j => decide ((j.draws : Rat) * B * g.abs + HaleRound.slack B g j.draws ≤ mag j)) &&
  (List.range c.size).all (fun i => decide (((c.jobs.filter (·.cell == i)).map mag).sum < 2^63))

/-- A crew whose jobs print the rounded sums of the values the
    visibility contract allows, checked by evaluation: every image it can
    print, in any order, is cell by cell within its budget of the
    reference's exact totals over the answers the workers took. -/
theorem rendered_shaded {d : Sweep k} {spec : HaleIR.Body k} {read : Visibility.Samples}
    {η B g : Rat} {c : Crew} {mag : Job → Nat}
    (ok : Visibility.Sound d spec) (errors : Visibility.Errors d spec read η)
    (h : nearB (c.shaded g fun i => Visibility.observed d spec read (d.rows.getD i []))
      d (fun i => Visibility.observed d spec read (d.rows.getD i [])) B g mag = true) :
    let c' := c.shaded g fun i => Visibility.observed d spec read (d.rows.getD i [])
    ∀ s, Reaches c' s → (c'.collected s.arrived).prints = [] ∨
      ∃ cells, (c'.collected s.arrived).prints = [cells] ∧ s.flight = [] ∧
        s.workers.flatMap Worker.todo = [] ∧ (s.arrived.map Sent.job).Perm c'.jobs ∧
        cells.length = c'.size ∧
        ∃ t : Tape, d.valid t ∧ (∀ i < c'.size, t (d.rows.getD i []) = answers s.arrived i) ∧
          ∀ i < c'.size, ((((cells.getD i 0).toInt : Int) : Rat) -
            ((t (d.rows.getD i [])).map fun r => g * d.target spec (d.rows.getD i []) r).sum).abs ≤
            c'.budget (fun j => HaleRound.slack B g j.draws + (j.draws : Rat) * η * g.abs) i := by
  intro c'
  simp only [nearB, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq, List.all_eq_true,
    List.mem_range] at h
  obtain ⟨⟨⟨⟨⟨⟨⟨⟨⟨bound,size⟩,order⟩,positive⟩,count⟩,inside⟩,share⟩,small⟩,fits⟩,room⟩ := h
  refine rendered_near ok errors bound size order positive count inside share ?_ small fits room
  intro j hj xs _ _
  rw [shaded_jobs] at hj
  obtain ⟨j₀,_,rfl⟩ := List.mem_map.mp hj
  rfl

end HaleIR.Sampling.Fleet
