/- Linked backend preservation for multi-component quantized scatter transfers,
   including multi-call trajectory stability on the evolving machine heap. -/
namespace HaleTrace.Quantized
open HaleCore HaleCore.Ownership HaleIR HaleIR.Buffer HaleIR.Buffer.Source
open HaleIR.Buffer.LittleEndian HaleTrace HaleTrace.Arrays

theorem iterate_update {s : Shape} (p : Scatter.Program s) (v : View)
    (m : HaleMemory.Bytes) :
    ∀ n, p.iterate v (p.update v m) n = p.iterate v m (n + 1)
  | 0 => rfl
  | n + 1 => by
    simp only [Scatter.Program.iterate]
    rw [iterate_update p v m n]
    rfl

theorem execN_scatter_agree {s : Shape} {p : Scatter.Program s}
    {expanded : Expr s.reads.length .word} {r : Routine s}
    (L : LinkedRun s p.port r)
    (exec : Source.Checked r (fun _ codec m => p.run codec m) expanded p.update)
    (fits : Fits s v) :
    ∀ (ctxs : List L.Ctx) (mModel : HaleMemory.Bytes) (mMach : Heap),
      (∀ c ∈ ctxs, L.Ready c v) →
      Agree (Declared s.widths v) mMach (memory mModel) →
      L.execN v ctxs mMach (fun last =>
        Agree (Declared s.widths v) last (memory (p.iterate v mModel ctxs.length)))
  | [], mModel, mMach, _, hsame => hsame
  | ctx :: rest, mModel, mMach, hready, hsame => by
    obtain ⟨y, after, hrun, hexec⟩ :=
      L.run ctx v (memory mModel) (hready ctx (List.mem_cons_self ..))
    rw [exec.bytes v mModel fits] at hrun
    obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hrun)
    have hshifted := L.congr hsame hexec
    refine L.mono ?_ hshifted
    intro _ next ⟨_, hnext, _, hafter⟩
    have hagree1 : Agree (Declared s.widths v) next (memory (p.update v mModel)) :=
      fun a ha => (hnext a ha).trans (hafter a ha)
    have htail := execN_scatter_agree L exec fits rest (p.update v mModel) next
      (fun c hc => hready c (List.mem_cons_of_mem _ hc)) hagree1
    simpa only [List.length_cons, iterate_update] using htail

/-- Linked preservation of a multi-component quantized scatter transfer across
    single executions and arbitrary multi-call trajectories on the machine heap. -/
structure LinkedScatterTransfer {s : Shape} {p : Scatter.Program s}
    {expanded : Expr s.reads.length .word} {reports : List (Scatter.Comparison p)}
    {complete : Bool} {r : Routine s}
    (L : LinkedRun s p.port r)
    (_exec : Source.Checked r (fun _ codec m => p.run codec m) expanded p.update)
    (_tr : Scatter.Transfer p expanded reports complete) : Prop where
  single : ∀ ctx v m, Fits s v → L.Ready ctx v →
    L.Exec ctx (Declared s.widths v) (Declared (onlyPort s.widths p.port) v) (memory m)
      (fun x last =>
        x = eval (inputs s (view v) (memory m)) expanded ∧
        Agree (Declared s.widths v) last (memory (p.update v m)) ∧
        (∀ rep ∈ reports,
          let refVal : HaleIR.Buffer.W := eval (inputs s (view v) (memory m)) rep.reference
          let outVal : HaleIR.Buffer.W :=
            last.load (v.addr rep.field.port (Assignment.subscript rep.field.index).toNat) 8
          rep.lo ≤ refVal.toInt - outVal.toInt ∧
          refVal.toInt - outVal.toInt ≤ rep.hi) ∧
        (∀ a ∈ p.stores, ∀ P c heap loans i, a.Placement (view v) P c heap loans i →
          Live c (v.allocation p.port).arena ∧ i = (v.allocation p.port).arena.inst ∧
          Preserved a.inputShape (view v) (memory m) last))
  trajectory : ∀ (ctxs : List L.Ctx) v m, ctxs ≠ [] → Fits s v →
    (∀ c ∈ ctxs, L.Ready c v) →
    L.execN v ctxs (memory m) (fun last =>
      Agree (Declared s.widths v) last (memory (p.iterate v m ctxs.length)) ∧
      ∀ rep ∈ reports, ∀ P c heap loans i, rep.field.Placement (view v) P c heap loans i →
        let refVal : HaleIR.Buffer.W := eval (inputs s (view v) (memory m)) rep.reference
        let outVal : HaleIR.Buffer.W :=
          last.load (v.addr rep.field.port (Assignment.subscript rep.field.index).toNat) 8
        Preserved rep.field.inputShape (view v) (memory m) last ∧
        outVal = p.observed rep.field v m ∧
        rep.lo ≤ refVal.toInt - outVal.toInt ∧
        refVal.toInt - outVal.toInt ≤ rep.hi)

theorem linkedScatterTransfer {s : Shape} {p : Scatter.Program s}
    {expanded : Expr s.reads.length .word} {reports : List (Scatter.Comparison p)}
    {complete : Bool} {r : Routine s}
    (L : LinkedRun s p.port r)
    (exec : Source.Checked r (fun _ codec m => p.run codec m) expanded p.update)
    (tr : Scatter.Transfer p expanded reports complete) :
    LinkedScatterTransfer L exec tr := by
  refine ⟨?_, ?_⟩
  · intro ctx v m fits ready
    obtain ⟨y, after, hrun, hexec⟩ := L.run ctx v (memory m) ready
    rw [exec.bytes v m fits] at hrun
    obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hrun)
    refine L.mono ?_ hexec
    intro x last ⟨hx, hsame⟩
    refine ⟨hx, hsame, ?_, ?_⟩
    · intro rep hrep
      have hit : rep.field ∈ p.stores := List.get_mem p.stores rep.slot
      have hload := heap_load_destination fits (tr.source.stores rep.field hit).bounds hsame
      change last.load _ 8 = p.observed rep.field v m at hload
      have hout := tr.outcome rep hrep v m fits
      rw [hload]
      exact ⟨hout.1, hout.2.1⟩
    · intro a ha P c heap loans i place
      obtain ⟨l1, l2, kept, _⟩ := tr.source.preserved (view v) (codec v) (memory m) a ha P c heap loans i place
      rw [tr.projection.after v m fits] at kept
      have hpa := tr.source.samePort a ha
      have hkept' : Preserved {s with widths := s.widths.set a.port none} (view v)
          (memory m) last := preserved_of_agree hsame kept
      exact ⟨l1, l2, hkept'⟩
  · intro ctxs v m hne fits hready
    cases ctxs with
    | nil => contradiction
    | cons ctx rest =>
      have hchain := execN_scatter_agree L exec fits (ctx :: rest) m (memory m)
        hready (fun _ _ => rfl)
      simp only [LinkedRun.execN] at hchain ⊢
      -- `execN` is monotonic in its final postcondition by induction on `rest`.
      suffices ∀ (rs : List L.Ctx) (mStart : Heap) (P Q : Heap → Prop),
          (∀ h, P h → Q h) → L.execN v rs mStart P → L.execN v rs mStart Q by
        refine L.mono (fun _ next hnext => this rest next _ _ ?_ hnext) hchain
        intro last hsame
        refine ⟨hsame, ?_⟩
        intro rep hrep P c heap loans i place
        have hit : rep.field ∈ p.stores := List.get_mem p.stores rep.slot
        have hbounds := (tr.source.stores rep.field hit).bounds
        have hload := heap_load_destination fits hbounds hsame
        simp only [List.length_cons] at hload
        -- Note `p.iterate v m (rest.length + 1) = p.update v (p.iterate v m rest.length)`.
        change last.load _ 8 = p.observed rep.field v (p.iterate v m rest.length) at hload
        have hrepOut := tr.repeated rep hrep v m rest.length fits P c heap loans i place
        have hkeptModel := (tr.projection.repeatInputs v m (rest.length + 1) fits
          rep.field hit P c heap loans i place).1
        have hkeptLast := preserved_of_agree hsame hkeptModel
        rw [hload, hrepOut.1]
        exact ⟨hkeptLast, rfl, (tr.outcome rep hrep v m fits).1, (tr.outcome rep hrep v m fits).2.1⟩
      intro rs
      induction rs with
      | nil => intro mStart P Q imp hp; exact imp _ hp
      | cons c cs ih =>
        intro mStart P Q imp hp
        exact L.mono (fun _ nxt h => ih nxt P Q imp h) hp

end HaleTrace.Quantized
