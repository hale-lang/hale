/- Composition of external accelerator dispatch (`Scatter.Dispatched`) with
   memory-mapped read-only weight contracts (`HaleIR.Buffer.Mapped`). -/

namespace HaleIR.Buffer.Mapped
open HaleCore HaleCore.Ownership LittleEndian

/-- Proposition that external accelerator dispatch preserves memory-mapped weights
on both device success and local fallback recovery. -/
def DispatchedMapped {s : Shape}
    {l : Lower} {model : Model} {d : Scatter.Dispatch}
    {r : Source.Routine s} {p : Scatter.Program s}
    {expanded : Expr s.reads.length .word} {reports : List (Scatter.Comparison p)}
    {complete : Bool}
    (_disp : Scatter.Dispatched l model d r p expanded reports complete)
    (mapped : List Nat) : Prop :=
  ∀ host v m P c heap loans i, Fits s v →
    Placement s p.port mapped v P c heap loans i →
    d.framed p host v m →
    ∀ status post, d.called host v m status post →
      let after := d.result p v status post
      (∀ a ∈ p.stores,
        Live c (v.allocation p.port).arena ∧ i = (v.allocation p.port).arena.inst ∧
        Preserved a.inputShape (view v) (memory m) (memory after)) ∧
      (status ≠ d.success → ∀ t ∈ reports,
        let x : W := eval (inputs s (view v) (memory m)) t.reference
        let y := BitVec.ofNat 64 (HaleMemory.readLE after (destination t.field v) 8)
        t.lo ≤ x.toInt - y.toInt ∧ x.toInt - y.toInt ≤ t.hi)

/-- External accelerator dispatch preserving memory-mapped weights on
both device success and local fallback recovery, including repeated calls. -/
theorem dispatchedMapped {s : Shape} {mapped : List Nat}
    {l : Lower} {model : Model} {d : Scatter.Dispatch}
    {r : Source.Routine s} {p : Scatter.Program s}
    {expanded : Expr s.reads.length .word} {reports : List (Scatter.Comparison p)}
    {complete : Bool}
    (disp : Scatter.Dispatched l model d r p expanded reports complete)
    (hunmapped : p.port ∉ mapped) :
    DispatchedMapped disp mapped := by
  intro host v m P c heap loans i fits place framed status post call
  have st := scatterTransfer disp.source.transfer hunmapped
  have writes := (disp.frame host v m fits framed status post call).1
  refine ⟨?_, ?_⟩
  · intro a ha
    have hne : p.stores ≠ [] := List.ne_nil_of_mem ha
    have hpa := disp.source.transfer.source.samePort a ha
    obtain ⟨decla, _, _, _⟩ := (disp.source.transfer.source.stores a ha).bounds
    rw [hpa] at decla
    have live := outputLive place decla
    have eframe := scatterExternalFrame fits disp.source.transfer.source.stores
      disp.source.transfer.source.samePort hne place writes
    have kept := keepsInputs fits place eframe
    have keptA : Preserved a.inputShape (view v) (memory m) (memory (d.result p v status post)) := by
      unfold Assignment.inputShape
      rwa [hpa]
    exact ⟨live.1, live.2, keptA⟩
  · intro failed t ht
    have hit : t.field ∈ p.stores := List.get_mem p.stores t.slot
    have hne : p.stores ≠ [] := List.ne_nil_of_mem hit
    have rawWrites := framed status post call
    have eframe := scatterExternalFrame fits disp.source.transfer.source.stores
      disp.source.transfer.source.samePort hne place rawWrites
    have hrec := st.recovery t ht v m post P c heap loans i fits place eframe
    simp only [Scatter.Dispatch.result, ite_eq_right failed]
    exact hrec.2

end HaleIR.Buffer.Mapped
