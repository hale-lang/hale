/- Iterate the checked source operation. Every call observes the heap
returned by its predecessor. Keep failure in the observation. -/
namespace HaleIR.Buffer.Scatter
open LittleEndian

variable {s : Shape}

def invoke (r : Source.Routine s) (v : View) (m : Memory) : Nat → Option (W × Memory)
  | 0 => r.run (view v) (codec v) m
  | n+1 => do
    let (_, after) ← invoke r v m n
    r.run (view v) (codec v) after

/-- The observation after n prior calls. Every signed comparison
refers to the same incoming heap and the same actual updated heap.
The external substitution and failure contracts stay available even
when only some components have an error proof. -/
structure Trajectory (r : Source.Routine s) (p : Program s)
    (expanded : Expr s.reads.length .word) (reports : List (Comparison p))
    (complete : Bool) : Prop where
  execution : Source.Checked r (fun _ codec m => p.run codec m) expanded p.update
  transfer : Transfer p expanded reports complete
  observe : ∀ v m n, Fits s v →
    let before := p.iterate v m n
    let after := p.iterate v m (n+1)
    invoke r v (memory m) n =
      some (eval (inputs s (view v) (memory before)) expanded, memory after) ∧
    (∀ q, (∀ a ∈ p.stores, ¬ (HaleMemory.Span.mk (destination a v) 8).contains q) →
      after q = m q) ∧
    ∀ t ∈ reports, ∀ P c heap loans i, t.field.Placement (view v) P c heap loans i →
      let x : W := eval (inputs s (view v) (memory m)) t.reference
      let y := BitVec.ofNat 64 (HaleMemory.readLE after (destination t.field v) 8)
      Preserved t.field.inputShape (view v) (memory m) (memory after) ∧
      y = p.observed t.field v m ∧ t.lo ≤ x.toInt - y.toInt ∧ x.toInt - y.toInt ≤ t.hi

theorem trajectory {r : Source.Routine s} {p : Program s}
    {expanded : Expr s.reads.length .word} {reports : List (Comparison p)} {complete : Bool}
    (source : Source.Checked r (fun _ codec m => p.run codec m) expanded p.update)
    (transfer : Transfer p expanded reports complete) :
    Trajectory r p expanded reports complete := by
  refine ⟨source, transfer, ?_⟩
  intro v m n fits
  refine ⟨?_, transfer.projection.repeatFrame v m (n+1), ?_⟩
  · induction n with
    | zero => exact source.bytes v m fits
    | succ n ih =>
      rw [invoke, ih]
      exact source.bytes v (p.iterate v m (n+1)) fits
  intro t ht P c heap loans i place
  exact ⟨(transfer.projection.repeatInputs v m (n+1) fits t.field
      (List.get_mem p.stores t.slot) _ _ _ _ _ place).1,
    transfer.repeated t ht v m n fits _ _ _ _ _ place⟩

end HaleIR.Buffer.Scatter
