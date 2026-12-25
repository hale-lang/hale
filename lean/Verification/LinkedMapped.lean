/- Linked backend preservation for read-only memory-mapped weights
   (`HaleIR.Buffer.Mapped`) across single-word and multi-component
   quantized buffer transfers. Every intermediate store is excluded
   from every `PROT_READ` memory-mapped weight span. -/
namespace HaleTrace.Quantized
open HaleCore HaleCore.Ownership HaleIR HaleIR.Buffer HaleIR.Buffer.Source
open HaleIR.Buffer.LittleEndian HaleTrace HaleTrace.Arrays

theorem onlyPort_disjoint_mapped {s : Shape} {outPort : Nat} {mapped : List Nat} {v : View}
    {P : Prog} {c : Config} {heap : HaleCore.Ownership.Bytes} {loans : Loans} {i : Instance}
    (fits : Fits s v) (place : Mapped.Placement s outPort mapped v P c heap loans i)
    {a : HaleTrace.W} (ha : Declared (onlyPort s.widths outPort) v a)
    {p n : Nat} (hm : p ∈ mapped) (hp : s.widths[p]? = some (some n)) :
    ¬ (Mapped.portSpan v p n).contains a.toNat := by
  obtain ⟨q, nOut, hq, hlt⟩ := ha
  obtain ⟨heq, hout⟩ := (onlyPort_getElem? s.widths outPort q nOut).mp hq
  subst q
  have bound := fits outPort nOut hout
  have hsum := BitVec.toNat_add_of_lt (x := a - v.base outPort) (y := v.base outPort) (by omega)
  rw [BitVec.sub_add_cancel] at hsum
  have hin : (Mapped.portSpan v outPort nOut).contains a.toNat := by
    unfold Mapped.portSpan HaleMemory.Span.contains HaleMemory.Span.stop
    dsimp only
    omega
  have disj := place.mappedDisjoint p n hm hp nOut hout
  intro hbad
  unfold Mapped.portSpan HaleMemory.Span.disjoint HaleMemory.Span.stop at disj
  unfold Mapped.portSpan HaleMemory.Span.contains HaleMemory.Span.stop at hin hbad
  dsimp only at disj hin hbad
  omega

/-- Linked preservation of `Mapped.WordTransfer` with zero intermediate writes
    to any read-only memory-mapped weight span `p ∈ mapped`. -/
structure LinkedMappedWord {s : Shape} {a : Assignment s}
    {expanded reference : Expr s.reads.length .word} {lo hi : Int}
    {r : Routine s} (L : LinkedRun s a.port r)
    (_exec : Source.Checked r (fun _ codec m => a.run codec m) expanded (update a))
    (mapped : List Nat)
    (_mw : Mapped.WordTransfer a expanded reference mapped lo hi) : Prop where
  noMappedWrite : ∀ v P c heap loans i, Fits s v →
    Mapped.Placement s a.port mapped v P c heap loans i →
    ∀ addr, Declared (onlyPort s.widths a.port) v addr →
      ∀ p n, p ∈ mapped → s.widths[p]? = some (some n) →
        ¬ (Mapped.portSpan v p n).contains addr.toNat
  run : ∀ ctx v m P c heap loans i, Fits s v →
    Mapped.Placement s a.port mapped v P c heap loans i →
    L.Ready ctx v →
    L.Exec ctx (Declared s.widths v) (Declared (onlyPort s.widths a.port) v) (memory m)
      (fun x last =>
        let refVal : HaleIR.Buffer.W := eval (inputs s (view v) (memory m)) reference
        let outVal : HaleIR.Buffer.W :=
          last.load (v.addr a.port (Assignment.subscript a.index).toNat) 8
        x = eval (inputs s (view v) (memory m)) expanded ∧
        Live c (v.allocation a.port).arena ∧ i = (v.allocation a.port).arena.inst ∧
        Preserved a.inputShape (view v) (memory m) last ∧
        lo ≤ refVal.toInt - outVal.toInt ∧
        refVal.toInt - outVal.toInt ≤ hi)

theorem linkedMappedWord {s : Shape} {a : Assignment s}
    {expanded reference : Expr s.reads.length .word} {lo hi : Int}
    {r : Routine s} {mapped : List Nat}
    (L : LinkedRun s a.port r)
    (exec : Source.Checked r (fun _ codec m => a.run codec m) expanded (update a))
    (mw : Mapped.WordTransfer a expanded reference mapped lo hi) :
    LinkedMappedWord L exec mapped mw := by
  refine ⟨fun v P c heap loans i fits place addr haddr p n hm hp =>
    onlyPort_disjoint_mapped fits place haddr hm hp, ?_⟩
  intro ctx v m P c heap loans i fits place ready
  have hbase := linkedWordTransfer L exec mw.base ctx v m fits ready
  have hm := mw.mapped v m P c heap loans i fits place
  refine L.mono ?_ hbase
  intro x last ⟨hx, hsame, hlo, hhi, _⟩
  exact ⟨hx, hm.1, hm.2.1, preserved_of_agree hsame hm.2.2.1, hlo, hhi⟩

/-- Linked preservation of `Mapped.ScatterTransfer` across single runs,
    multi-call trajectories, and external-failure fallback recovery. -/
structure LinkedMappedScatter {s : Shape} {p : Scatter.Program s}
    {expanded : Expr s.reads.length .word} {reports : List (Scatter.Comparison p)}
    {complete : Bool} {r : Routine s}
    {tr : Scatter.Transfer p expanded reports complete}
    (L : LinkedRun s p.port r)
    (_exec : Source.Checked r (fun _ codec m => p.run codec m) expanded p.update)
    (mapped : List Nat)
    (_ms : Mapped.ScatterTransfer tr mapped) : Prop where
  noMappedWrite : ∀ v P c heap loans i, Fits s v →
    Mapped.Placement s p.port mapped v P c heap loans i →
    ∀ addr, Declared (onlyPort s.widths p.port) v addr →
      ∀ q n, q ∈ mapped → s.widths[q]? = some (some n) →
        ¬ (Mapped.portSpan v q n).contains addr.toNat
  run : ∀ ctx v m P c heap loans i, Fits s v →
    Mapped.Placement s p.port mapped v P c heap loans i →
    L.Ready ctx v →
    L.Exec ctx (Declared s.widths v) (Declared (onlyPort s.widths p.port) v) (memory m)
      (fun x last =>
        x = eval (inputs s (view v) (memory m)) expanded ∧
        (∀ a ∈ p.stores,
          Live c (v.allocation p.port).arena ∧ i = (v.allocation p.port).arena.inst ∧
          Preserved a.inputShape (view v) (memory m) last) ∧
        (∀ rep ∈ reports,
          let refVal : HaleIR.Buffer.W := eval (inputs s (view v) (memory m)) rep.reference
          let outVal : HaleIR.Buffer.W :=
            last.load (v.addr rep.field.port (Assignment.subscript rep.field.index).toNat) 8
          rep.lo ≤ refVal.toInt - outVal.toInt ∧
          refVal.toInt - outVal.toInt ≤ rep.hi))
  recovery : ∀ ctx v m after (afterMach : Heap) P c heap loans i, Fits s v →
    Mapped.Placement s p.port mapped v P c heap loans i →
    Mapped.ExternalFrame s p.port mapped v heap m after →
    Agree (Declared s.widths v) afterMach (memory after) →
    L.Ready ctx v →
    L.Exec ctx (Declared s.widths v) (Declared (onlyPort s.widths p.port) v) afterMach
      (fun _ last =>
        ∀ rep ∈ reports,
          let refVal : HaleIR.Buffer.W := eval (inputs s (view v) (memory m)) rep.reference
          let outVal : HaleIR.Buffer.W :=
            last.load (v.addr rep.field.port (Assignment.subscript rep.field.index).toNat) 8
          Preserved rep.field.inputShape (view v) (memory m) last ∧
          rep.lo ≤ refVal.toInt - outVal.toInt ∧
          refVal.toInt - outVal.toInt ≤ rep.hi)

theorem linkedMappedScatter {s : Shape} {p : Scatter.Program s}
    {expanded : Expr s.reads.length .word} {reports : List (Scatter.Comparison p)}
    {complete : Bool} {r : Routine s} {mapped : List Nat}
    {tr : Scatter.Transfer p expanded reports complete}
    (L : LinkedRun s p.port r)
    (exec : Source.Checked r (fun _ codec m => p.run codec m) expanded p.update)
    (ms : Mapped.ScatterTransfer tr mapped) :
    LinkedMappedScatter L exec mapped ms := by
  have lst := linkedScatterTransfer L exec tr
  refine ⟨fun v P c heap loans i fits place addr haddr q n hm hq =>
    onlyPort_disjoint_mapped fits place haddr hm hq, ?_, ?_⟩
  · intro ctx v m P c heap loans i fits place ready
    refine L.mono ?_ (lst.single ctx v m fits ready)
    intro x last ⟨hx, hsame, herr, _⟩
    refine ⟨hx, ?_, herr⟩
    intro a ha
    obtain ⟨l1, l2, kept⟩ := ms.preserved v m P c heap loans i fits place a ha
    have hpa := tr.source.samePort a ha
    exact ⟨l1, l2, preserved_of_agree hsame kept⟩
  · intro ctx v m after afterMach P c heap loans i fits place extFrame hmach ready
    have hrun := lst.single ctx v after fits ready
    refine L.mono ?_ (L.congr hmach hrun)
    intro _ last ⟨_, hsame1, _, hsame2, _, _⟩ rep hrep
    have hsame : Agree (Declared s.widths v) last (memory (p.update v after)) :=
      fun b hb => (hsame1 b hb).trans (hsame2 b hb)
    have hit : rep.field ∈ p.stores := List.get_mem p.stores rep.slot
    have hload := heap_load_destination fits (tr.source.stores rep.field hit).bounds hsame
    change last.load _ 8 = p.observed rep.field v after at hload
    have hrec := ms.recovery rep hrep v m after P c heap loans i fits place extFrame
    have hkeptUpdate := (ms.preserved v after P c heap loans i fits place rep.field hit).2.2
    have hkeptAll : Preserved rep.field.inputShape (view v) (memory m) (memory (p.update v after)) :=
      fun q l hw j hlt k hk =>
        (hkeptUpdate q l hw j hlt k hk).trans (hrec.1 q l hw j hlt k hk)
    rw [hload]
    exact ⟨preserved_of_agree hsame hkeptAll, hrec.2.1, hrec.2.2⟩

end HaleTrace.Quantized
