/- Recover the missing equality when a saved word was read before
   another destination was written. The two ends of the calculation
   are checked against Source.execute and Scatter.Program.run. -/
namespace HaleIR.Buffer.Scatter
open Source

variable {s : Shape} {v : View}

/-- Supply one store count per result slot. A count can only select
    a prefix that includes this word. A short schedule uses the final
    memory for any remaining slots. -/
private def readAt (p : Program s) (counts : List Nat) (codec : Codec v) (m : Memory) : List W :=
  (List.finRange p.stores.length).map fun i =>
    let k := max (i.val + 1) (counts[i.val]?.getD p.stores.length)
    let prior := commit (inputs s v m) codec (p.stores.take k) m
    ((p.stores.get i).target v).word v prior

private theorem readAt_eq (p : Program s) (counts : List Nat) (disjoint : p.stores.Pairwise apart)
    (codec : Codec v) (m : Memory) :
    readAt p counts codec m = p.stores.map (fun a => (a.target v).word v (p.after codec m)) := by
  unfold readAt
  apply List.ext_getElem
  · simp
  intro j hj hk
  simp only [List.getElem_map, List.getElem_finRange, List.get_eq_getElem]
  have h : j < p.stores.length := by simpa using hk
  let k := max (j + 1) (counts[j]?.getD p.stores.length)
  have before : j < k := Nat.lt_of_succ_le (Nat.le_max_left _ _)
  have mem : p.stores[j] ∈ p.stores.take k := by
    have h' : j < (p.stores.take k).length := by simp; omega
    have z := List.getElem_mem h'
    rw [List.getElem_take] at z
    exact z
  exact (written disjoint.take mem).trans (written disjoint (List.mem_of_mem_take mem)).symm

/-- When a result slot has a single observation time, check the
    ordered execution once. No second evaluation of the call tree. -/
theorem atReads (r : Source.Routine s) (p : Program s) (counts : List Nat)
    (disjoint : p.stores.Pairwise apart)
    (source : ∀ v (codec : Codec v) m, r.run v codec m =
      if s.valid && p.valid then
        some (eval (extend (inputs s v m) (readAt p counts codec m)) p.result, p.after codec m)
      else none) :
    Source.Projects r (fun _ codec m => p.run codec m) := by
  intro v codec m _
  rw [source, readAt_eq p counts disjoint]
  rfl

private abbrev Samples := Nat → List (W × W)

/-- Only destinations already written at step k may be sampled. -/
private def samples (p : Program s) (v : View) (heap : Nat → Memory) : Samples :=
  fun k => (p.stores.take k).map fun a =>
    (eval (fun i => Fin.elim0 i) a.index, (a.target v).word v (heap k))

private def during (p : Program s) (codec : Codec v) (m : Memory) : Samples :=
  samples p v fun k => commit (inputs s v m) codec (p.stores.take k) m

private def afterAll (p : Program s) (codec : Codec v) (m : Memory) : Samples :=
  samples p v fun _ => p.after codec m

private theorem stableSamples (p : Program s) (disjoint : p.stores.Pairwise apart)
    (codec : Codec v) (m : Memory) : during p codec m = afterAll p codec m := by
  funext k
  apply List.map_congr_left
  intro a ha
  apply congrArg (Prod.mk _)
  exact (written disjoint.take ha).trans (written disjoint (List.mem_of_mem_take ha)).symm

/-- Only used in the proof. Both endpoint checks still require the
    original execution and the model to return the same word and heap. -/
private def pick {n : Nat} (i : Expr n .word) : List (W × W) → Expr n .word
  | [] => .lit 0
  | (j, x) :: xs => .choose (.eq i (.lit j)) (.lit x) (pick i xs)

/-- A proof context for congruence. Store counts cross call boundaries.
    The source and the model must each reduce to their respective end
    of this context, including the memory and failure behavior. -/
private def fill (xs : Samples) (total : Nat) :
    {n : Nat} → Code n → Nat → Code n × Nat
  | _, .pure b, k => (.pure b, k)
  -- Only path-sensitive sequences have an early exit. A symbolic
  -- scatter program has a single store schedule.
  | _, .branch c yes no, k => (.branch c yes no, k)
  | _, .range lo hi inc next, k =>
    let (r, j) := fill xs total next k
    (.range lo hi inc r, j)
  | _, .iteration next, k =>
    let (r, j) := fill xs total next k
    (.iteration r, j)
  | _, .done next, k =>
    let (r, j) := fill xs total next k
    (.done r, j)
  | _, .save x next, k =>
    let (r, j) := fill xs total next k
    (.save x r, j)
  | _, .store p i x next, k =>
    let (r, j) := fill xs total next (k+1)
    (.store p i x r, j)
  | _, .load p i next, k =>
    let (r, j) := fill xs total next k
    if 0 < k ∧ k < total then (.save (pick i (xs k)) r, j) else (.load p i r, j)
  | _, .call f body args next, k =>
    let (callee, h) := fill xs total body k
    let (r, j) := fill xs total next h
    (.call f callee args r, j)

private def observe (r : Source.Routine s) (p : Program s) (codec : Codec v)
    (m : Memory) (xs : Samples) :=
  let routine : Source.Routine s := ⟨r.params, (fill xs p.stores.length r.body 0).1⟩
  routine.run v codec m

/-- Map the identity to expose success or failure before comparing
    two calls. This keeps the proof term from expanding all their
    shared continuations. The projected observation is unchanged. -/
theorem readbacks (r : Source.Routine s) (p : Program s) (disjoint : p.stores.Pairwise apart)
    (source : ∀ v (codec : Codec v) m,
      (r.run v codec m).map id = observe r p codec m (during p codec m))
    (target : ∀ v (codec : Codec v) m,
      observe r p codec m (afterAll p codec m) = p.run codec m) :
    Source.Projects r (fun _ codec m => p.run codec m) := by
  intro v codec m _
  have h := source v codec m
  rw [Option.map_id] at h
  exact h.trans ((congrArg (observe r p codec m)
    (stableSamples p disjoint codec m)).trans (target v codec m))

end HaleIR.Buffer.Scatter
