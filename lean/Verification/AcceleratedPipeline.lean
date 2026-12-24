/- Composition of Stage-1 external accelerator dispatch (`Scatter.Dispatched`)
   with memory-mapped read-only weight contracts (`HaleIR.Buffer.Mapped`) and
   multi-stage buffer pipelines (`HaleIR.Buffer.Pipeline`). -/

namespace HaleIR.Buffer.Pipeline
open HaleCore HaleCore.Ownership LittleEndian

/-- Proposition composing a Stage-1 external accelerator (`Dispatched`) with Stage 2
and Stage-1 memory-mapped weights (`mapped1`). -/
def AcceleratedComposed
    {outerShape s1 s2 : Shape} {outerWidths : List (Option Nat)}
    {l : Lower} {model : Model} {d1 : Scatter.Dispatch} {r1 : Source.Routine s1}
    {p1 : Scatter.Program s1} {exp1 : Expr s1.reads.length .word}
    {rep1 : List (Scatter.Comparison p1)} {comp1 : Bool} {ports1 : List Nat}
    {p2 : Scatter.Program s2} {exp2 : Expr s2.reads.length .word} {ports2 : List Nat}
    {midPort outPort : Nat}
    {map1 : List (Fin outerShape.reads.length)}
    {src2 : List (Stage2Source outerShape.reads.length p1.stores.length)}
    {endToEnd : List (EndToEnd outerShape p2)}
    {ranges : List (OutputRange p2)}
    (_pipe : Composed outerWidths p1 exp1 ports1 p2 exp2 ports2 midPort outPort map1 src2 endToEnd ranges)
    (_disp1 : Scatter.Dispatched l model d1 r1 p1 exp1 rep1 comp1) : Prop :=
  ∀ host v m0 mapped1 P c heap loans i,
    Fits ⟨outerWidths, [], []⟩ v →
    let v1 := reindex v ports1
    let v2 := reindex v ports2
    Separated outerWidths midPort outPort ports2 v →
    p1.stores ≠ [] →
    p1.port ∉ mapped1 →
    Mapped.Placement s1 p1.port mapped1 v1 P c heap loans i →
    d1.framed p1 host v1 m0 →
    ∀ status post1, d1.called host v1 m0 status post1 →
      let midHeap := d1.result p1 v1 status post1
      let finalHeap := p2.update v2 midHeap
      (∀ q, q < 2 ^ 64 →
        (∀ a1 ∈ p1.stores, ¬ (HaleMemory.Span.mk (destination a1 v1) 8).contains q) →
        (∀ a2 ∈ p2.stores, ¬ (HaleMemory.Span.mk (destination a2 v2) 8).contains q) →
        finalHeap q = m0 q) ∧
      (∀ g ∈ ranges,
        let y := BitVec.ofNat 64 (HaleMemory.readLE finalHeap (destination g.field v2) 8)
        g.lo ≤ y.toInt ∧ y.toInt ≤ g.hi) ∧
      (status ≠ d1.success → ∀ r ∈ endToEnd,
        let x : W := eval (inputs outerShape (view v) (memory m0)) r.reference
        let y := BitVec.ofNat 64 (HaleMemory.readLE finalHeap (destination r.field v2) 8)
        r.lo ≤ x.toInt - y.toInt ∧ x.toInt - y.toInt ≤ r.hi) ∧
      (status = d1.success → ∀ (extra2 : EndToEnd outerShape p2 → Int × Int),
        (∀ r ∈ endToEnd,
          let yLocal := p2.observed r.field v2 (p1.update v1 m0)
          let yAccel := BitVec.ofNat 64 (HaleMemory.readLE finalHeap (destination r.field v2) 8)
          (extra2 r).1 ≤ yLocal.toInt - yAccel.toInt ∧
          yLocal.toInt - yAccel.toInt ≤ (extra2 r).2) →
        ∀ r ∈ endToEnd,
          let x : W := eval (inputs outerShape (view v) (memory m0)) r.reference
          let y := BitVec.ofNat 64 (HaleMemory.readLE finalHeap (destination r.field v2) 8)
          r.lo + (extra2 r).1 ≤ x.toInt - y.toInt ∧
          x.toInt - y.toInt ≤ r.hi + (extra2 r).2)

/-- Compose a Stage-1 external accelerator (`Dispatched`) with Stage 2,
supporting memory-mapped weights (`mapped1`) on Stage 1 as well:
- Under `d1.framed`, Stage 2's unconditional output saturation bounds (`ranges`)
  and frame outside written words hold on BOTH accelerator success and failure!
- On Stage-1 accelerator failure (`status ≠ d1.success`), local fallback recovers
  the exact two-stage end-to-end error bounds (`endToEnd`) against the full-precision
  two-stage reference!
- On Stage-1 accelerator success (`status = d1.success`), if Stage 2's output on `post1`
  is within `[extra2_lo, extra2_hi]` of Stage 2's output on `p1.update v1 m0` (e.g. via
  certified Lipschitz propagation of `d1.accurate`), end-to-end error against the
  full-precision two-stage reference lies in `[r.lo + extra2_lo, r.hi + extra2_hi]`! -/
theorem composeAcceleratedStage1
    {outerShape s1 s2 : Shape} {outerWidths : List (Option Nat)}
    {l : Lower} {model : Model} {d1 : Scatter.Dispatch} {r1 : Source.Routine s1}
    {p1 : Scatter.Program s1} {exp1 : Expr s1.reads.length .word}
    {rep1 : List (Scatter.Comparison p1)} {comp1 : Bool} {ports1 : List Nat}
    {p2 : Scatter.Program s2} {exp2 : Expr s2.reads.length .word} {ports2 : List Nat}
    {midPort outPort : Nat}
    {map1 : List (Fin outerShape.reads.length)}
    {src2 : List (Stage2Source outerShape.reads.length p1.stores.length)}
    {endToEnd : List (EndToEnd outerShape p2)}
    {ranges : List (OutputRange p2)}
    (pipe : Composed outerWidths p1 exp1 ports1 p2 exp2 ports2 midPort outPort map1 src2 endToEnd ranges)
    (disp1 : Scatter.Dispatched l model d1 r1 p1 exp1 rep1 comp1) :
    AcceleratedComposed pipe disp1 := by
  intro host v m0 mapped1 P c heap loans i fitWidths v1 v2 sep hne1 hunmap1 place1 framed1 status post1 call1
  have hp_pair : portsValid outerWidths s1.widths ports1 = true ∧
      portsValid outerWidths s2.widths ports2 = true := by
    have hok := pipe.ok
    simp only [handoffOk, Bool.and_eq_true] at hok
    exact ⟨hok.1.1.1.1.1.1.1.1.1.1, hok.1.1.1.1.1.1.1.1.1.2⟩
  have fit1 : Fits s1 v1 := fits_reindex fitWidths hp_pair.1
  have fit2 : Fits s2 v2 := fits_reindex fitWidths hp_pair.2
  let midHeap := d1.result p1 v1 status post1
  let finalHeap := p2.update v2 midHeap
  have indep := pipe.independentStage2 v midHeap fitWidths
  have midWrites := (disp1.frame host v1 m0 fit1 framed1 status post1 call1).1
  have midByteFrame : ∀ w : HaleMemory.Bytes,
      p1.writes (view v1) (memory m0) (memory w) →
      ∀ q, q < 2 ^ 64 →
      (∀ b1 ∈ p1.stores, ¬ (HaleMemory.Span.mk (destination b1 v1) 8).contains q) →
      w q = m0 q := by
    intro w hw q hq64 out1
    apply Classical.byContradiction
    intro hdiff
    have hmem_diff : memory w (BitVec.ofNat 64 q) ≠ memory m0 (BitVec.ofNat 64 q) := by
      unfold memory
      simp only [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hq64]
      exact hdiff
    obtain ⟨b1, hb1, k, hk, heq⟩ := hw _ hmem_diff
    obtain ⟨declb, _, ltb, _⟩ := (disp1.source.transfer.source.stores b1 hb1).bounds
    obtain ⟨loc, size⟩ := address fit1 declb ltb
    have htarget : (b1.target (view v1)).addr = v1.addr b1.port (Assignment.subscript b1.index).toNat := rfl
    have hdest : (v1.base b1.port).toNat + 8 * (Assignment.subscript b1.index).toNat = destination b1 v1 := rfl
    rw [hdest] at loc
    have hk_lt : k.toNat < 8 := BitVec.lt_def.mp hk
    have hadd : ((b1.target (view v1)).addr + k).toNat = destination b1 v1 + k.toNat := by
      rw [htarget]
      have h := BitVec.toNat_add_of_lt (x := v1.addr b1.port (Assignment.subscript b1.index).toNat) (y := k) (by omega)
      omega
    have hq_eq : q = destination b1 v1 + k.toNat := by
      have hto := congrArg BitVec.toNat heq
      simp only [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hq64] at hto
      omega
    exact out1 b1 hb1 (by
      unfold HaleMemory.Span.contains HaleMemory.Span.stop
      dsimp only
      omega)
  refine ⟨?_, indep.2, ?_, ?_⟩
  · intro q hq64 out1 out2
    exact (indep.1 q out2).trans (midByteFrame midHeap midWrites q hq64 out1)
  · intro failed r hr
    have hit2 : r.field ∈ p2.stores := List.get_mem p2.stores r.slot
    have hmid_eq : midHeap = p1.update v1 post1 := by
      dsimp only [midHeap]
      unfold Scatter.Dispatch.result
      exact ite_eq_right failed
    have rawWrites := framed1 status post1 call1
    have eframe1 := Mapped.scatterExternalFrame fit1 disp1.source.transfer.source.stores
      disp1.source.transfer.source.samePort hne1 place1 rawWrites
    have kept1 := Mapped.keepsInputs fit1 place1 eframe1
    have ⟨a0, ha0⟩ := List.exists_mem_of_ne_nil p1.stores hne1
    have hpa0 := disp1.source.transfer.source.samePort a0 ha0
    have keptA0 : Preserved a0.inputShape (view v1) (memory m0) (memory post1) := by
      unfold Assignment.inputShape
      rwa [hpa0]
    have sameIn1 : inputs s1 (view v1) (memory post1) = inputs s1 (view v1) (memory m0) :=
      keptA0.agree (disp1.source.transfer.source.stores a0 ha0).reads
    have w1_words : ∀ b1 ∈ p1.stores,
        BitVec.ofNat 64 (HaleMemory.readLE midHeap (destination b1 v1) 8) =
          eval (inputs s1 (view v1) (memory m0)) b1.value := by
      intro b1 hb1
      rw [hmid_eq]
      have obs1 := pipe.stage1.words v1 post1 fit1 b1 hb1
      unfold Scatter.Program.observed at obs1
      rw [obs1, sameIn1]
    have in2_eq := handoff_eval pipe.ok fitWidths sep w1_words
      (fun q hq64 out1 => midByteFrame midHeap midWrites q hq64 out1)
    have w2_eq := pipe.stage2.words v2 midHeap fit2 r.field hit2
    unfold Scatter.Program.observed at w2_eq
    rw [w2_eq, in2_eq, ← eval_subst (stage2Expr p1 map1 src2 s2.reads.length)
      (inputs outerShape (view v) (memory m0)) r.field.value]
    exact pipe.substBound r hr (inputs outerShape (view v) (memory m0))
  · intro _ extra2 hsens r hr
    have localBound := (pipe.endToEndLocal v m0 fitWidths sep).2.1 r hr
    have sensBound := hsens r hr
    dsimp only [Scatter.Program.observed, v1, v2, finalHeap, midHeap] at localBound sensBound ⊢
    omega

end HaleIR.Buffer.Pipeline
