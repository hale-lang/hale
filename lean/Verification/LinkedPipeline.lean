/- Linked backend preservation for two-stage quantized buffer pipelines
   (`HaleIR.Buffer.Pipeline.Composed`), chaining actual machine-heap
   executions `memory m0 → last1 → last2` across Stage 1 and Stage 2 while
   excluding every intermediate store from read-only memory-mapped weights. -/
namespace HaleTrace.Quantized
open HaleCore HaleCore.Ownership HaleIR HaleIR.Buffer HaleIR.Buffer.Source
open HaleIR.Buffer.LittleEndian HaleIR.Buffer.Pipeline HaleTrace HaleTrace.Arrays

theorem declared_reindex {outerWidths : List (Option Nat)} {s : Shape}
    {ports : List Nat} {v : View}
    (hvalid : portsValid outerWidths s.widths ports = true)
    {a : HaleTrace.W} (ha : Declared s.widths (reindex v ports) a) :
    Declared outerWidths v a := by
  obtain ⟨q, n, hq, hlt⟩ := ha
  simp only [portsValid, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true] at hvalid
  have qlt : q < s.widths.length := (List.getElem?_eq_some_iff.mp hq).1
  have hplen : q < ports.length := by omega
  have hp_some : ports[q]? = some (ports[q]'hplen) := List.getElem?_eq_getElem hplen
  have hrow := hvalid.2 q (List.mem_range.mpr qlt)
  rw [hp_some, hq] at hrow
  have hbase : (reindex v ports).base q = v.base (ports[q]'hplen) := by
    unfold reindex
    dsimp only
    rw [List.getD_eq_getElem?_getD, hp_some]
    rfl
  rw [hbase] at hlt
  exact ⟨ports[q]'hplen, n, of_decide_eq_true hrow, hlt⟩

theorem onlyPort_reindex {outerWidths : List (Option Nat)} {s : Shape}
    {ports : List Nat} {stagePort outerPort : Nat} {v : View}
    (hvalid : portsValid outerWidths s.widths ports = true)
    (hport : ports.getD stagePort 0 = outerPort)
    {a : HaleTrace.W} (ha : Declared (onlyPort s.widths stagePort) (reindex v ports) a) :
    Declared (onlyPort outerWidths outerPort) v a := by
  obtain ⟨q, n, hq, hlt⟩ := ha
  obtain ⟨heq, hs⟩ := (onlyPort_getElem? s.widths stagePort q n).mp hq
  subst q
  simp only [portsValid, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true] at hvalid
  have qlt : stagePort < s.widths.length := (List.getElem?_eq_some_iff.mp hs).1
  have hplen : stagePort < ports.length := by omega
  have hp_some : ports[stagePort]? = some (ports[stagePort]'hplen) :=
    List.getElem?_eq_getElem hplen
  have hrow := hvalid.2 stagePort (List.mem_range.mpr qlt)
  rw [hp_some, hs] at hrow
  have heq : ports[stagePort]'hplen = outerPort := by
    rw [← hport, List.getD_eq_getElem?_getD, hp_some]
    rfl
  subst heq
  have hbase : (reindex v ports).base stagePort = v.base (ports[stagePort]'hplen) := by
    unfold reindex
    dsimp only
    rw [List.getD_eq_getElem?_getD, hp_some]
    rfl
  rw [hbase] at hlt
  exact ⟨ports[stagePort]'hplen, n,
    (onlyPort_getElem? outerWidths _ _ n).mpr ⟨rfl, of_decide_eq_true hrow⟩, hlt⟩

theorem stage_agree_outer {outerWidths : List (Option Nat)} {s : Shape}
    {p : Scatter.Program s} {exp : Expr s.reads.length .word}
    {ports : List Nat} {r : Routine s}
    (L : LinkedRun s p.port r)
    (exec : Source.Checked r (fun _ codec m => p.run codec m) exp p.update)
    (proj : Scatter.Projected p exp)
    (hvalid : portsValid outerWidths s.widths ports = true)
    (hpvalid : p.valid = true)
    {ctx : L.Ctx} {v : View} (m : HaleMemory.Bytes)
    (fitWidths : Fits ⟨outerWidths, [], []⟩ v)
    (ready : L.Ready ctx (reindex v ports)) :
    let vStage := reindex v ports
    L.Exec ctx (Declared outerWidths v) (Declared (onlyPort s.widths p.port) vStage)
      (memory m)
      (fun x last =>
        x = eval (inputs s (view vStage) (memory m)) exp ∧
        Agree (Declared outerWidths v) last (memory (p.update vStage m))) := by
  intro vStage
  have fitStage : Fits s vStage := fits_reindex fitWidths hvalid
  obtain ⟨y, after, hrun, hexec⟩ := L.run ctx vStage (memory m) ready
  rw [exec.bytes vStage m fitStage] at hrun
  obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hrun)
  have hframed := L.frame (R₂ := Declared outerWidths v) (fun _ h => declared_reindex hvalid h) hexec
  refine L.mono ?_ hframed
  intro x last ⟨⟨hx, hsameStage⟩, houtside⟩
  refine ⟨hx, fun a ha => ?_⟩
  by_cases hw : Declared (onlyPort s.widths p.port) vStage a
  · exact hsameStage a (onlyPort_declared hw)
  · rw [houtside a ha hw]
    unfold memory
    refine (proj.frame vStage m a.toNat ?_).symm
    intro st hst hcontains
    simp only [Scatter.Program.valid, Bool.and_eq_true, List.all_eq_true, decide_eq_true_eq] at hpvalid
    obtain ⟨hst_port, hst_valid⟩ := hpvalid.2 st hst
    simp only [Assignment.valid, Bool.and_eq_true, decide_eq_true_eq] at hst_valid
    obtain ⟨⟨hdecl, _, hlt⟩, _⟩ := hst_valid
    rw [hst_port] at hdecl
    obtain ⟨_, hsize⟩ := address fitStage hdecl hlt
    unfold View.addr at hsize
    have hbase_bound := fitStage p.port st.width hdecl
    unfold destination at hcontains
    rw [hst_port] at hcontains
    unfold HaleMemory.Span.contains HaleMemory.Span.stop at hcontains
    dsimp only at hcontains
    have hsub : (a - vStage.base p.port).toNat < 8 * st.width := by
      have ha_lt := a.isLt
      have hb_le : (vStage.base p.port).toNat ≤ a.toNat := by omega
      rw [BitVec.toNat_sub_of_le (BitVec.le_def.mpr hb_le)]
      omega
    exact hw ⟨p.port, st.width, (onlyPort_getElem? s.widths p.port p.port st.width).mpr ⟨rfl, hdecl⟩, hsub⟩

/-- Linked two-stage pipeline preservation across `memory m0 → last1 → last2`,
    plus Stage-2 unconditional output saturation on arbitrary untrusted
    intermediate machine heaps `anyMidMach : Heap`. -/
structure LinkedPipeline
    {outerShape s1 s2 : Shape} {outerWidths : List (Option Nat)}
    {r1 : Routine s1} {p1 : Scatter.Program s1} {exp1 : Expr s1.reads.length .word} {ports1 : List Nat}
    {r2 : Routine s2} {p2 : Scatter.Program s2} {exp2 : Expr s2.reads.length .word} {ports2 : List Nat}
    {midPort outPort : Nat}
    {map1 : List (Fin outerShape.reads.length)}
    {src2 : List (Stage2Source outerShape.reads.length p1.stores.length)}
    {endToEnd : List (EndToEnd outerShape p2)}
    {ranges : List (OutputRange p2)}
    (L1 : LinkedRun s1 p1.port r1)
    (_exec1 : Source.Checked r1 (fun _ codec m => p1.run codec m) exp1 p1.update)
    (L2 : LinkedRun s2 p2.port r2)
    (_exec2 : Source.Checked r2 (fun _ codec m => p2.run codec m) exp2 p2.update)
    (_pipe : Composed outerWidths p1 exp1 ports1 p2 exp2 ports2 midPort outPort map1 src2 endToEnd ranges) : Prop where
  stage1WriteInMid : ∀ v addr,
    Declared (onlyPort s1.widths p1.port) (reindex v ports1) addr →
    Declared (onlyPort outerWidths midPort) v addr
  stage2WriteInOut : ∀ v addr,
    Declared (onlyPort s2.widths p2.port) (reindex v ports2) addr →
    Declared (onlyPort outerWidths outPort) v addr
  endToEnd : ∀ ctx1 ctx2 v m0,
    Fits ⟨outerWidths, [], []⟩ v →
    Separated outerWidths midPort outPort ports2 v →
    L1.Ready ctx1 (reindex v ports1) →
    L2.Ready ctx2 (reindex v ports2) →
    let v1 := reindex v ports1
    let v2 := reindex v ports2
    L1.Exec ctx1 (Declared outerWidths v) (Declared (onlyPort s1.widths p1.port) v1) (memory m0)
      (fun _ last1 =>
        L2.Exec ctx2 (Declared outerWidths v) (Declared (onlyPort s2.widths p2.port) v2) last1
          (fun _ last2 =>
            Agree (Declared outerWidths v) last2 (memory (p2.update v2 (p1.update v1 m0))) ∧
            (∀ r ∈ endToEnd,
              let refVal : HaleIR.Buffer.W := eval (inputs outerShape (view v) (memory m0)) r.reference
              let outVal : HaleIR.Buffer.W :=
                last2.load (v2.addr r.field.port (Assignment.subscript r.field.index).toNat) 8
              r.lo ≤ refVal.toInt - outVal.toInt ∧
              refVal.toInt - outVal.toInt ≤ r.hi) ∧
            (∀ g ∈ ranges,
              let outVal : HaleIR.Buffer.W :=
                last2.load (v2.addr g.field.port (Assignment.subscript g.field.index).toNat) 8
              g.lo ≤ outVal.toInt ∧ outVal.toInt ≤ g.hi)))
  independentStage2 : ∀ ctx2 v (anyMidBytes : HaleMemory.Bytes) (anyMidMach : Heap),
    Fits ⟨outerWidths, [], []⟩ v →
    Agree (Declared s2.widths (reindex v ports2)) anyMidMach (memory anyMidBytes) →
    L2.Ready ctx2 (reindex v ports2) →
    let v2 := reindex v ports2
    L2.Exec ctx2 (Declared s2.widths v2) (Declared (onlyPort s2.widths p2.port) v2) anyMidMach
      (fun _ last2 =>
        ∀ g ∈ ranges,
          let outVal : HaleIR.Buffer.W :=
            last2.load (v2.addr g.field.port (Assignment.subscript g.field.index).toNat) 8
          g.lo ≤ outVal.toInt ∧ outVal.toInt ≤ g.hi)

theorem linkedPipeline
    {outerShape s1 s2 : Shape} {outerWidths : List (Option Nat)}
    {r1 : Routine s1} {p1 : Scatter.Program s1} {exp1 : Expr s1.reads.length .word} {ports1 : List Nat}
    {r2 : Routine s2} {p2 : Scatter.Program s2} {exp2 : Expr s2.reads.length .word} {ports2 : List Nat}
    {midPort outPort : Nat}
    {map1 : List (Fin outerShape.reads.length)}
    {src2 : List (Stage2Source outerShape.reads.length p1.stores.length)}
    {endToEnd : List (EndToEnd outerShape p2)}
    {ranges : List (OutputRange p2)}
    (L1 : LinkedRun s1 p1.port r1)
    (exec1 : Source.Checked r1 (fun _ codec m => p1.run codec m) exp1 p1.update)
    (L2 : LinkedRun s2 p2.port r2)
    (exec2 : Source.Checked r2 (fun _ codec m => p2.run codec m) exp2 p2.update)
    (pipe : Composed outerWidths p1 exp1 ports1 p2 exp2 ports2 midPort outPort map1 src2 endToEnd ranges)
    (hp2valid : p2.valid = true) :
    LinkedPipeline L1 exec1 L2 exec2 pipe := by
  have hmeta : portsValid outerWidths s1.widths ports1 = true ∧
      portsValid outerWidths s2.widths ports2 = true ∧
      ports1.getD p1.port 0 = midPort ∧
      p1.valid = true := by
    have hok := pipe.ok
    simp only [handoffOk, Bool.and_eq_true, decide_eq_true_eq] at hok
    exact ⟨hok.1.1.1.1.1.1.1.1.1.1, hok.1.1.1.1.1.1.1.1.1.2,
      hok.1.1.1.1.1.1.1.1.2, hok.1.1.1.1.1.2⟩
  refine ⟨fun v addr h => onlyPort_reindex hmeta.1 hmeta.2.2.1 h,
    fun v addr h => onlyPort_reindex hmeta.2.1 pipe.outPortOk h, ?_, ?_⟩
  · intro ctx1 ctx2 v m0 fitWidths sep ready1 ready2
    let v1 := reindex v ports1
    let v2 := reindex v ports2
    have fit2 : Fits s2 v2 := fits_reindex fitWidths hmeta.2.1
    have hstage1 := stage_agree_outer L1 exec1 pipe.stage1 hmeta.1 hmeta.2.2.2 m0 fitWidths ready1
    have hstage2 := stage_agree_outer L2 exec2 pipe.stage2 hmeta.2.1 hp2valid
      (p1.update v1 m0) fitWidths ready2
    have hlocal := pipe.endToEndLocal v m0 fitWidths sep
    have hp2Bounds : ∀ st ∈ p2.stores, st.Bounded := by
      intro st hst
      have hpv := hp2valid
      simp only [Scatter.Program.valid, Bool.and_eq_true, List.all_eq_true, decide_eq_true_eq] at hpv
      have hsv := (hpv.2 st hst).2
      simp only [Assignment.valid, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true] at hsv
      exact ⟨hsv.1.1, hsv.1.2.1, hsv.1.2.2, hsv.2⟩
    refine L1.mono ?_ hstage1
    intro _ last1 ⟨_, hsame1⟩
    refine L2.mono ?_ (L2.congr hsame1 hstage2)
    intro _ last2 ⟨_, hsame2a, _, hsame2b⟩
    have hsame2 : Agree (Declared outerWidths v) last2 (memory (p2.update v2 (p1.update v1 m0))) :=
      fun b hb => (hsame2a b hb).trans (hsame2b b hb)
    have hsameStage2 : Agree (Declared s2.widths v2) last2
        (memory (p2.update v2 (p1.update v1 m0))) :=
      fun b hb => hsame2 b (declared_reindex hmeta.2.1 hb)
    refine ⟨hsame2, ?_, ?_⟩
    · intro r hr
      have hit2 : r.field ∈ p2.stores := List.get_mem p2.stores r.slot
      have hload := heap_load_destination fit2 (hp2Bounds r.field hit2) hsameStage2
      rw [hload]
      exact hlocal.2.1 r hr
    · intro g hg
      have hit2 : g.field ∈ p2.stores := List.get_mem p2.stores g.slot
      have hload := heap_load_destination fit2 (hp2Bounds g.field hit2) hsameStage2
      rw [hload]
      exact hlocal.2.2 g hg
  · intro ctx2 v anyMidBytes anyMidMach fitWidths hsameMid ready2
    let v2 := reindex v ports2
    have fit2 : Fits s2 v2 := fits_reindex fitWidths hmeta.2.1
    obtain ⟨y, after, hrun2, hexec2⟩ := L2.run ctx2 v2 (memory anyMidBytes) ready2
    rw [exec2.bytes v2 anyMidBytes fit2] at hrun2
    obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hrun2)
    have hindep := pipe.independentStage2 v anyMidBytes fitWidths
    have hp2Bounds : ∀ st ∈ p2.stores, st.Bounded := by
      intro st hst
      have hpv := hp2valid
      simp only [Scatter.Program.valid, Bool.and_eq_true, List.all_eq_true, decide_eq_true_eq] at hpv
      have hsv := (hpv.2 st hst).2
      simp only [Assignment.valid, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true] at hsv
      exact ⟨hsv.1.1, hsv.1.2.1, hsv.1.2.2, hsv.2⟩
    refine L2.mono ?_ (L2.congr hsameMid hexec2)
    intro _ last2 ⟨_, hsame2a, _, hsame2b⟩ g hg
    have hsame2 : Agree (Declared s2.widths v2) last2 (memory (p2.update v2 anyMidBytes)) :=
      fun b hb => (hsame2a b hb).trans (hsame2b b hb)
    have hit2 : g.field ∈ p2.stores := List.get_mem p2.stores g.slot
    have hload := heap_load_destination fit2 (hp2Bounds g.field hit2) hsame2
    rw [hload]
    exact hindep.2 g hg

end HaleTrace.Quantized
