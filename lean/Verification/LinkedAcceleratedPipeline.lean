/- Linked backend preservation for two-stage quantized pipelines whose Stage 1
   dispatches to an optional external accelerator (`Pipeline.AcceleratedComposed`).
   - On accelerator success (`status = d1.success`), linked Stage 2 executes
     on the untrusted post-device machine heap while confining all writes to
     `outPort`, guaranteeing unconditional Stage-2 output saturation (`ranges`)
     and accurate-device error composition.
   - On accelerator failure (`status ≠ d1.success`), linked fallback Stage 1
     followed by linked Stage 2 executes `postMach → last1 → last2`, touching
     no mapped weight span and recovering exact end-to-end quantized error bounds. -/
namespace HaleTrace.Quantized
open HaleCore HaleCore.Ownership HaleIR HaleIR.Buffer HaleIR.Buffer.Source
open HaleIR.Buffer.LittleEndian HaleIR.Buffer.Pipeline HaleTrace HaleTrace.Arrays

/-- Linked Stage-1 external accelerator + Stage-2 preservation. -/
structure LinkedAcceleratedPipeline
    {outerShape s1 s2 : Shape} {outerWidths : List (Option Nat)}
    {l : Lower} {model : Model} {d1 : Scatter.Dispatch} {r1 : Routine s1}
    {p1 : Scatter.Program s1} {exp1 : Expr s1.reads.length .word}
    {rep1 : List (Scatter.Comparison p1)} {comp1 : Bool} {ports1 : List Nat}
    {r2 : Routine s2} {p2 : Scatter.Program s2} {exp2 : Expr s2.reads.length .word} {ports2 : List Nat}
    {midPort outPort : Nat}
    {map1 : List (Fin outerShape.reads.length)}
    {src2 : List (Stage2Source outerShape.reads.length p1.stores.length)}
    {endToEnd : List (EndToEnd outerShape p2)}
    {ranges : List (OutputRange p2)}
    {pipe : Composed outerWidths p1 exp1 ports1 p2 exp2 ports2 midPort outPort map1 src2 endToEnd ranges}
    {disp1 : Scatter.Dispatched l model d1 r1 p1 exp1 rep1 comp1}
    (L1 : LinkedRun s1 p1.port r1)
    (L2 : LinkedRun s2 p2.port r2)
    (_exec2 : Source.Checked r2 (fun _ codec m => p2.run codec m) exp2 p2.update)
    (_ac : AcceleratedComposed pipe disp1) : Prop where
  onDeviceSuccess : ∀ host ctx2 v m0 mapped1 P c heap loans i,
    Fits ⟨outerWidths, [], []⟩ v →
    let v1 := reindex v ports1
    let v2 := reindex v ports2
    Separated outerWidths midPort outPort ports2 v →
    p1.stores ≠ [] →
    p1.port ∉ mapped1 →
    Mapped.Placement s1 p1.port mapped1 v1 P c heap loans i →
    d1.framed p1 host v1 m0 →
    L2.Ready ctx2 v2 →
    ∀ post1 (postMach : Heap),
      d1.called host v1 m0 d1.success post1 →
      Agree (Declared outerWidths v) postMach (memory post1) →
      L2.Exec ctx2 (Declared outerWidths v) (Declared (onlyPort s2.widths p2.port) v2) postMach
        (fun _ last2 =>
          Agree (Declared outerWidths v) last2 (memory (p2.update v2 post1)) ∧
          (∀ g ∈ ranges,
            let outVal : HaleIR.Buffer.W :=
              last2.load (v2.addr g.field.port (Assignment.subscript g.field.index).toNat) 8
            g.lo ≤ outVal.toInt ∧ outVal.toInt ≤ g.hi) ∧
          (∀ (extra2 : EndToEnd outerShape p2 → Int × Int),
            (∀ r ∈ endToEnd,
              let yLocal := p2.observed r.field v2 (p1.update v1 m0)
              let yAccel := BitVec.ofNat 64 (HaleMemory.readLE (p2.update v2 post1)
                (destination r.field v2) 8)
              (extra2 r).1 ≤ yLocal.toInt - yAccel.toInt ∧
              yLocal.toInt - yAccel.toInt ≤ (extra2 r).2) →
            ∀ r ∈ endToEnd,
              let refVal : HaleIR.Buffer.W := eval (inputs outerShape (view v) (memory m0)) r.reference
              let outVal : HaleIR.Buffer.W :=
                last2.load (v2.addr r.field.port (Assignment.subscript r.field.index).toNat) 8
              r.lo + (extra2 r).1 ≤ refVal.toInt - outVal.toInt ∧
              refVal.toInt - outVal.toInt ≤ r.hi + (extra2 r).2))
  onDeviceFailure : ∀ host ctx1 ctx2 v m0 mapped1 P c heap loans i,
    Fits ⟨outerWidths, [], []⟩ v →
    let v1 := reindex v ports1
    let v2 := reindex v ports2
    Separated outerWidths midPort outPort ports2 v →
    p1.stores ≠ [] →
    p1.port ∉ mapped1 →
    Mapped.Placement s1 p1.port mapped1 v1 P c heap loans i →
    d1.framed p1 host v1 m0 →
    L1.Ready ctx1 v1 →
    L2.Ready ctx2 v2 →
    ∀ status post1 (postMach : Heap),
      d1.called host v1 m0 status post1 →
      status ≠ d1.success →
      Agree (Declared outerWidths v) postMach (memory post1) →
      L1.Exec ctx1 (Declared outerWidths v) (Declared (onlyPort s1.widths p1.port) v1) postMach
        (fun _ last1 =>
          L2.Exec ctx2 (Declared outerWidths v) (Declared (onlyPort s2.widths p2.port) v2) last1
            (fun _ last2 =>
              Agree (Declared outerWidths v) last2
                (memory (p2.update v2 (d1.result p1 v1 status post1))) ∧
              (∀ g ∈ ranges,
                let outVal : HaleIR.Buffer.W :=
                  last2.load (v2.addr g.field.port (Assignment.subscript g.field.index).toNat) 8
                g.lo ≤ outVal.toInt ∧ outVal.toInt ≤ g.hi) ∧
              (∀ r ∈ endToEnd,
                let refVal : HaleIR.Buffer.W :=
                  eval (inputs outerShape (view v) (memory m0)) r.reference
                let outVal : HaleIR.Buffer.W :=
                  last2.load (v2.addr r.field.port (Assignment.subscript r.field.index).toNat) 8
                r.lo ≤ refVal.toInt - outVal.toInt ∧
                refVal.toInt - outVal.toInt ≤ r.hi)))

theorem linkedAcceleratedPipeline
    {outerShape s1 s2 : Shape} {outerWidths : List (Option Nat)}
    {l : Lower} {model : Model} {d1 : Scatter.Dispatch} {r1 : Routine s1}
    {p1 : Scatter.Program s1} {exp1 : Expr s1.reads.length .word}
    {rep1 : List (Scatter.Comparison p1)} {comp1 : Bool} {ports1 : List Nat}
    {r2 : Routine s2} {p2 : Scatter.Program s2} {exp2 : Expr s2.reads.length .word} {ports2 : List Nat}
    {midPort outPort : Nat}
    {map1 : List (Fin outerShape.reads.length)}
    {src2 : List (Stage2Source outerShape.reads.length p1.stores.length)}
    {endToEnd : List (EndToEnd outerShape p2)}
    {ranges : List (OutputRange p2)}
    {pipe : Composed outerWidths p1 exp1 ports1 p2 exp2 ports2 midPort outPort map1 src2 endToEnd ranges}
    {disp1 : Scatter.Dispatched l model d1 r1 p1 exp1 rep1 comp1}
    (L1 : LinkedRun s1 p1.port r1)
    (L2 : LinkedRun s2 p2.port r2)
    (exec2 : Source.Checked r2 (fun _ codec m => p2.run codec m) exp2 p2.update)
    (ac : AcceleratedComposed pipe disp1)
    (hp2valid : p2.valid = true) :
    LinkedAcceleratedPipeline L1 L2 exec2 ac := by
  have hmeta : portsValid outerWidths s1.widths ports1 = true ∧
      portsValid outerWidths s2.widths ports2 = true ∧
      p1.valid = true := by
    have hok := pipe.ok
    simp only [handoffOk, Bool.and_eq_true, decide_eq_true_eq] at hok
    exact ⟨hok.1.1.1.1.1.1.1.1.1.1, hok.1.1.1.1.1.1.1.1.1.2, hok.1.1.1.1.1.2⟩
  have hp2Bounds : ∀ st ∈ p2.stores, st.Bounded := by
    intro st hst
    have hpv := hp2valid
    simp only [Scatter.Program.valid, Bool.and_eq_true, List.all_eq_true, decide_eq_true_eq] at hpv
    have hsv := (hpv.2 st hst).2
    simp only [Assignment.valid, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true] at hsv
    exact ⟨hsv.1.1, hsv.1.2.1, hsv.1.2.2, hsv.2⟩
  refine ⟨?_, ?_⟩
  · intro host ctx2 v m0 mapped1 P c heap loans i fitWidths v1 v2 sep hne1 hunmap1 place1
      framed1 ready2 post1 postMach call1 hmach
    have fit2 : Fits s2 v2 := fits_reindex fitWidths hmeta.2.1
    have hac := ac host v m0 mapped1 P c heap loans i fitWidths sep hne1 hunmap1 place1
      framed1 d1.success post1 call1
    have hres : d1.result p1 v1 d1.success post1 = post1 := by
      unfold Scatter.Dispatch.result
      exact ite_eq_left rfl
    have hstage2 := stage_agree_outer L2 exec2 pipe.stage2 hmeta.2.1 hp2valid
      post1 fitWidths ready2
    refine L2.mono ?_ (L2.congr hmach hstage2)
    intro _ last2 ⟨_, hsame2a, _, hsame2b⟩
    have hsame2 : Agree (Declared outerWidths v) last2 (memory (p2.update v2 post1)) :=
      fun b hb => (hsame2a b hb).trans (hsame2b b hb)
    have hsameStage2 : Agree (Declared s2.widths v2) last2 (memory (p2.update v2 post1)) :=
      fun b hb => hsame2 b (declared_reindex hmeta.2.1 hb)
    refine ⟨hsame2, ?_, ?_⟩
    · intro g hg
      have hit2 : g.field ∈ p2.stores := List.get_mem p2.stores g.slot
      have hload := heap_load_destination fit2 (hp2Bounds g.field hit2) hsameStage2
      rw [hload]
      have hrng := hac.2.1 g hg
      dsimp only at hrng
      rwa [hres] at hrng
    · intro extra2 hsens r hr
      have hit2 : r.field ∈ p2.stores := List.get_mem p2.stores r.slot
      have hload := heap_load_destination fit2 (hp2Bounds r.field hit2) hsameStage2
      rw [hload]
      have hsens' : ∀ r' ∈ endToEnd,
          let yLocal := p2.observed r'.field v2 (p1.update v1 m0)
          let yAccel := BitVec.ofNat 64 (HaleMemory.readLE (p2.update v2 (d1.result p1 v1 d1.success post1))
            (destination r'.field v2) 8)
          (extra2 r').1 ≤ yLocal.toInt - yAccel.toInt ∧
          yLocal.toInt - yAccel.toInt ≤ (extra2 r').2 := by
        rw [hres]
        exact hsens
      have hacc := hac.2.2.2 rfl extra2 hsens' r hr
      dsimp only at hacc
      rwa [hres] at hacc
  · intro host ctx1 ctx2 v m0 mapped1 P c heap loans i fitWidths v1 v2 sep hne1 hunmap1 place1
      framed1 ready1 ready2 status post1 postMach call1 failed hmach
    have fit2 : Fits s2 v2 := fits_reindex fitWidths hmeta.2.1
    have hac := ac host v m0 mapped1 P c heap loans i fitWidths sep hne1 hunmap1 place1
      framed1 status post1 call1
    have hres : d1.result p1 v1 status post1 = p1.update v1 post1 := by
      unfold Scatter.Dispatch.result
      exact ite_eq_right failed
    have hstage1 := stage_agree_outer L1 disp1.source.execution pipe.stage1
      hmeta.1 hmeta.2.2 post1 fitWidths ready1
    have hstage2 := stage_agree_outer L2 exec2 pipe.stage2 hmeta.2.1 hp2valid
      (p1.update v1 post1) fitWidths ready2
    refine L1.mono ?_ (L1.congr hmach hstage1)
    intro _ last1 ⟨_, hsame1a, _, hsame1b⟩
    have hsame1 : Agree (Declared outerWidths v) last1 (memory (p1.update v1 post1)) :=
      fun b hb => (hsame1a b hb).trans (hsame1b b hb)
    refine L2.mono ?_ (L2.congr hsame1 hstage2)
    intro _ last2 ⟨_, hsame2a, _, hsame2b⟩
    have hsame2 : Agree (Declared outerWidths v) last2
        (memory (p2.update v2 (d1.result p1 v1 status post1))) := by
      rw [hres]
      exact fun b hb => (hsame2a b hb).trans (hsame2b b hb)
    have hsameStage2 : Agree (Declared s2.widths v2) last2
        (memory (p2.update v2 (d1.result p1 v1 status post1))) :=
      fun b hb => hsame2 b (declared_reindex hmeta.2.1 hb)
    refine ⟨hsame2, ?_, ?_⟩
    · intro g hg
      have hit2 : g.field ∈ p2.stores := List.get_mem p2.stores g.slot
      have hload := heap_load_destination fit2 (hp2Bounds g.field hit2) hsameStage2
      rw [hload]
      exact hac.2.1 g hg
    · intro r hr
      have hit2 : r.field ∈ p2.stores := List.get_mem p2.stores r.slot
      have hload := heap_load_destination fit2 (hp2Bounds r.field hit2) hsameStage2
      rw [hload]
      exact hac.2.2.1 failed r hr

end HaleTrace.Quantized
