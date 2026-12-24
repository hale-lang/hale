/- Recover the missing equality when a saved word was read before
   another destination was written. The two ends of the calculation
   are checked against Source.execute and Scatter.Program.run. -/
namespace HaleIR.Buffer.Scatter
open Source

variable {s : Shape} {v : View}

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
