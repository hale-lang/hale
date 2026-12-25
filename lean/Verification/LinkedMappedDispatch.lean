/- Linked backend preservation for optional external accelerator dispatch
   with read-only memory-mapped weights (`Mapped.DispatchedMapped`). On
   accelerator failure (`status ≠ d.success`), the linked fallback entry
   executes on the post-failure machine heap without touching any mapped
   weight span and recovers the exact quantized error bounds. -/
namespace HaleTrace.Quantized
open HaleCore HaleCore.Ownership HaleIR HaleIR.Buffer HaleIR.Buffer.Source
open HaleIR.Buffer.LittleEndian HaleTrace HaleTrace.Arrays

/-- Linked fallback preservation for `Mapped.DispatchedMapped`. -/
def LinkedMappedDispatch {s : Shape}
    {l : Lower} {model : Model} {d : Scatter.Dispatch}
    {r : Routine s} {p : Scatter.Program s}
    {expanded : Expr s.reads.length .word} {reports : List (Scatter.Comparison p)}
    {complete : Bool}
    {disp : Scatter.Dispatched l model d r p expanded reports complete}
    (L : LinkedRun s p.port r)
    (mapped : List Nat)
    (_dm : Mapped.DispatchedMapped disp mapped) : Prop :=
  ∀ host ctx v m P c heap loans i, Fits s v →
    Mapped.Placement s p.port mapped v P c heap loans i →
    d.framed p host v m →
    L.Ready ctx v →
    (∀ addr, Declared (onlyPort s.widths p.port) v addr →
      ∀ q n, q ∈ mapped → s.widths[q]? = some (some n) →
        ¬ (Mapped.portSpan v q n).contains addr.toNat) ∧
    ∀ status post (postMach : Heap),
      d.called host v m status post →
      Agree (Declared s.widths v) postMach (memory post) →
      status ≠ d.success →
      L.Exec ctx (Declared s.widths v) (Declared (onlyPort s.widths p.port) v) postMach
        (fun _ last =>
          (∀ a ∈ p.stores,
            Live c (v.allocation p.port).arena ∧ i = (v.allocation p.port).arena.inst ∧
            Preserved a.inputShape (view v) (memory m) last) ∧
          ∀ rep ∈ reports,
            let refVal : HaleIR.Buffer.W := eval (inputs s (view v) (memory m)) rep.reference
            let outVal : HaleIR.Buffer.W :=
              last.load (v.addr rep.field.port (Assignment.subscript rep.field.index).toNat) 8
            rep.lo ≤ refVal.toInt - outVal.toInt ∧
            refVal.toInt - outVal.toInt ≤ rep.hi)

theorem linkedMappedDispatch {s : Shape} {mapped : List Nat}
    {l : Lower} {model : Model} {d : Scatter.Dispatch}
    {r : Routine s} {p : Scatter.Program s}
    {expanded : Expr s.reads.length .word} {reports : List (Scatter.Comparison p)}
    {complete : Bool}
    {disp : Scatter.Dispatched l model d r p expanded reports complete}
    (L : LinkedRun s p.port r)
    (dm : Mapped.DispatchedMapped disp mapped) :
    LinkedMappedDispatch L mapped dm := by
  intro host ctx v m P c heap loans i fits place framed ready
  refine ⟨fun addr haddr q n hm hq => onlyPort_disjoint_mapped fits place haddr hm hq, ?_⟩
  intro status post postMach call hmach failed
  have lst := linkedScatterTransfer L disp.source.execution disp.source.transfer
  have hrun := L.congr hmach (lst.single ctx v post fits ready)
  have hdm := dm host v m P c heap loans i fits place framed status post call
  refine L.mono ?_ hrun
  intro _ last ⟨_, hsame1, _, hsame2, _, _⟩
  have hres : d.result p v status post = p.update v post := by
    unfold Scatter.Dispatch.result
    exact ite_eq_right failed
  have hsame : Agree (Declared s.widths v) last (memory (d.result p v status post)) := by
    rw [hres]
    exact fun b hb => (hsame1 b hb).trans (hsame2 b hb)
  refine ⟨?_, ?_⟩
  · intro a ha
    obtain ⟨l1, l2, kept⟩ := hdm.1 a ha
    exact ⟨l1, l2, preserved_of_agree hsame kept⟩
  · intro rep hrep
    have hit : rep.field ∈ p.stores := List.get_mem p.stores rep.slot
    have hload := heap_load_destination fits
      (disp.source.transfer.source.stores rep.field hit).bounds hsame
    rw [hload]
    exact hdm.2 failed rep hrep

end HaleTrace.Quantized
