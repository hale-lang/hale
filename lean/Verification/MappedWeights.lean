/- Explicit contracts for read-only memory-mapped weights alongside
   arena-owned activations and outputs. Mapped weight ports occupy
   valid byte spans disjoint from mutable output destinations without
   requiring Hale arena allocation handles or loan records. -/
namespace HaleIR.Buffer.Mapped
open HaleCore HaleCore.Ownership LittleEndian

def portSpan (v : View) (p n : Nat) : HaleMemory.Span :=
  ⟨(v.base p).toNat, 8 * n⟩

/-- Partition array parameters into Hale-arena allocations (`!mapped p`)
and externally memory-mapped read-only byte spans (`mapped p`). The
output port must reside in a private Hale arena allocation. -/
structure Placement (s : Shape) (outPort : Nat) (mapped : List Nat)
    (v : View) (P : Prog) (c : Config) (heap : HaleCore.Ownership.Bytes)
    (loans : Loans) (i : Instance) : Prop where
  outUnmapped : outPort ∉ mapped
  outPrivate : Private loans (v.allocation outPort)
  arenaPorts : ∀ p n, p ∉ mapped → s.widths[p]? = some (some n) →
    Permission P c loans i (v.allocation p) ∧
    (∀ j, j < n → WordAt heap (v.addr p j) ⟨v.allocation p, j⟩) ∧
    (p ≠ outPort → v.allocation p ≠ v.allocation outPort)
  mappedDisjoint : ∀ p n, p ∈ mapped → s.widths[p]? = some (some n) →
    ∀ nOut, s.widths[outPort]? = some (some nOut) →
      (portSpan v p n).disjoint (portSpan v outPort nOut)

/-- External or multi-step transitions that confine mutations to arena
allocations distinct from unmapped inputs and outside mapped spans. -/
def ExternalFrame (s : Shape) (outPort : Nat) (mapped : List Nat)
    (v : View) (heap : HaleCore.Ownership.Bytes)
    (before after : HaleMemory.Bytes) : Prop :=
  ∃ allowed,
    Writes (Within heap allowed) (memory before) (memory after) ∧
    (∀ p n, p ≠ outPort → p ∉ mapped → s.widths[p]? = some (some n) →
      ¬ allowed (v.allocation p)) ∧
    (∀ p n, p ∈ mapped → s.widths[p]? = some (some n) →
      ∀ q, (portSpan v p n).contains q → after q = before q)

variable {s : Shape} {outPort : Nat} {mapped : List Nat} {v : View}
  {P : Prog} {c : Config} {heap : HaleCore.Ownership.Bytes}
  {loans : Loans} {i : Instance}

theorem outputLive {nOut : Nat}
    (place : Placement s outPort mapped v P c heap loans i)
    (hout : s.widths[outPort]? = some (some nOut)) :
    Live c (v.allocation outPort).arena ∧ i = (v.allocation outPort).arena.inst := by
  obtain ⟨grant, _, _⟩ := place.arenaPorts outPort nOut place.outUnmapped hout
  exact ⟨arena_lifetime grant.handle, grant.grant.resolve_right (place.outPrivate _)⟩

theorem destinationInside {a : Assignment s} (fits : Fits s v)
    (bounded : a.Bounded) (hport : a.port = outPort) :
    ∀ q : Address, (q - (a.target (view v)).addr).toNat < 8 →
      (portSpan v outPort a.width).contains q.toNat := by
  subst hport
  obtain ⟨decl, _, lt, _⟩ := bounded
  obtain ⟨loc, size⟩ := address fits decl lt
  have htarget : (a.target (view v)).addr = v.addr a.port (Assignment.subscript a.index).toNat := rfl
  intro q hq
  rw [htarget] at hq
  have sum := BitVec.toNat_add_of_lt (x := q - v.addr a.port (Assignment.subscript a.index).toNat)
    (y := v.addr a.port (Assignment.subscript a.index).toNat) (by omega)
  rw [BitVec.sub_add_cancel] at sum
  unfold portSpan HaleMemory.Span.contains HaleMemory.Span.stop
  dsimp only
  omega

theorem assignmentExternalFrame {a : Assignment s} {exp : Expr s.reads.length .word}
    {before after : HaleMemory.Bytes}
    (fits : Fits s v) (ok : a.Safe exp)
    (place : Placement s a.port mapped v P c heap loans i)
    (writes : Writes (fun addr => ∃ k : Address, k < 8 ∧ (a.target (view v)).addr + k = addr)
      (memory before) (memory after)) :
    ExternalFrame s a.port mapped v heap before after := by
  obtain ⟨decl, _, lt, _⟩ := ok.bounds
  obtain ⟨_, words, _⟩ := place.arenaPorts a.port a.width place.outUnmapped decl
  refine ⟨fun alloc => alloc = v.allocation a.port, ?_, ?_, ?_⟩
  · intro addr changed
    obtain ⟨k, hk, rfl⟩ := writes _ changed
    exact ⟨_, _, words _ lt k hk, rfl⟩
  · intro p n hne hunmapped hp heq
    exact (place.arenaPorts p n hunmapped hp).2.2 hne heq
  · intro p n hmem hp q hq
    have disj := place.mappedDisjoint p n hmem hp a.width decl
    apply Classical.byContradiction
    intro hdiff
    have hq_lt : q < 2 ^ 64 := by
      have hfit := fits p n hp
      unfold portSpan HaleMemory.Span.contains HaleMemory.Span.stop at hq
      dsimp only at hq
      omega
    have hmem_diff : memory after (BitVec.ofNat 64 q) ≠ memory before (BitVec.ofNat 64 q) := by
      unfold memory
      simp only [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hq_lt]
      exact hdiff
    obtain ⟨k, hk, heq⟩ := writes _ hmem_diff
    have hk_sub : ((BitVec.ofNat 64 q) - (a.target (view v)).addr).toNat < 8 := by
      rw [← heq]
      bv_omega
    have hin_out := destinationInside fits ok.bounds rfl (BitVec.ofNat 64 q) hk_sub
    simp only [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hq_lt] at hin_out
    unfold portSpan HaleMemory.Span.disjoint HaleMemory.Span.stop at disj
    unfold portSpan HaleMemory.Span.contains HaleMemory.Span.stop at hq hin_out
    dsimp only at disj hq hin_out
    omega

theorem scatterExternalFrame {p : Scatter.Program s} {before after : HaleMemory.Bytes}
    (fits : Fits s v) (ready : ∀ a ∈ p.stores, a.Safe a.value)
    (samePort : ∀ a ∈ p.stores, a.port = p.port)
    (hne : p.stores ≠ [])
    (place : Placement s p.port mapped v P c heap loans i)
    (writes : p.writes (view v) (memory before) (memory after)) :
    ExternalFrame s p.port mapped v heap before after := by
  have ⟨a0, ha0⟩ := List.exists_mem_of_ne_nil p.stores hne
  have hp0 := samePort a0 ha0
  obtain ⟨decl0, _, _, _⟩ := (ready a0 ha0).bounds
  rw [hp0] at decl0
  refine ⟨fun alloc => alloc = v.allocation p.port, ?_, ?_, ?_⟩
  · intro addr changed
    obtain ⟨b, hb, k, hk, rfl⟩ := writes _ changed
    have hpb := samePort b hb
    obtain ⟨declb, _, ltb, _⟩ := (ready b hb).bounds
    have words := (place.arenaPorts b.port b.width (hpb ▸ place.outUnmapped) declb).2.1
    exact ⟨_, _, words _ ltb k hk, hpb ▸ rfl⟩
  · intro q n hne_q hunmapped hq heq
    exact (place.arenaPorts q n hunmapped hq).2.2 hne_q heq
  · intro q n hmem hq byteAddr hbyte
    have disj := place.mappedDisjoint q n hmem hq a0.width decl0
    apply Classical.byContradiction
    intro hdiff
    have hlt64 : byteAddr < 2 ^ 64 := by
      have hfit := fits q n hq
      unfold portSpan HaleMemory.Span.contains HaleMemory.Span.stop at hbyte
      dsimp only at hbyte
      omega
    have hmem_diff : memory after (BitVec.ofNat 64 byteAddr) ≠
        memory before (BitVec.ofNat 64 byteAddr) := by
      unfold memory
      simp only [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hlt64]
      exact hdiff
    obtain ⟨b, hb, k, hk, heq⟩ := writes _ hmem_diff
    have hpb := samePort b hb
    obtain ⟨declb, _, _, _⟩ := (ready b hb).bounds
    rw [hpb] at declb
    have hw_eq : b.width = a0.width := Option.some.inj (Option.some.inj (declb.symm.trans decl0))
    have hk_sub : ((BitVec.ofNat 64 byteAddr) - (b.target (view v)).addr).toNat < 8 := by
      rw [← heq]
      bv_omega
    have hin_out := destinationInside fits (ready b hb).bounds hpb (BitVec.ofNat 64 byteAddr) hk_sub
    simp only [BitVec.toNat_ofNat, Nat.mod_eq_of_lt hlt64, hw_eq] at hin_out
    unfold portSpan HaleMemory.Span.disjoint HaleMemory.Span.stop at disj
    unfold portSpan HaleMemory.Span.contains HaleMemory.Span.stop at hbyte hin_out
    dsimp only at disj hbyte hin_out
    omega

theorem keepsInputs {before after : HaleMemory.Bytes}
    (fits : Fits s v)
    (place : Placement s outPort mapped v P c heap loans i)
    (frame : ExternalFrame s outPort mapped v heap before after) :
    Preserved {s with widths := s.widths.set outPort none} (view v) (memory before) (memory after) := by
  obtain ⟨allowed, writes, excluded, mappedSame⟩ := frame
  intro p n hwidth j hlt k hk
  have hne : p ≠ outPort := by
    intro rfl
    simp [List.getElem?_set] at hwidth
  have hs : s.widths[p]? = some (some n) := by
    simp only [List.getElem?_set] at hwidth
    split at hwidth
    · simp at hwidth
    · exact hwidth
  have haddr : (view v).addr p j = v.addr p j := rfl
  rw [haddr]
  by_cases hm : p ∈ mapped
  · obtain ⟨addrEq, size⟩ := address fits hs hlt
    have hk_nat : k.toNat < 8 := BitVec.lt_def.mp hk
    have hadd : (v.addr p j + k).toNat = (v.addr p j).toNat + k.toNat :=
      BitVec.toNat_add_of_lt (by omega)
    unfold memory
    rw [hadd, addrEq]
    apply mappedSame p n hm hs
    unfold portSpan HaleMemory.Span.contains HaleMemory.Span.stop
    dsimp only
    omega
  · have words := (place.arenaPorts p n hm hs).2.1
    exact writes.protect (words j hlt) (excluded p n hne hm hs) k hk

/-- Single-destination transfer preserving read-only memory-mapped weight spans
as well as Hale-arena input allocations and output ownership. -/
structure WordTransfer (a : Assignment s) (expanded reference : Expr s.reads.length .word)
    (mapped : List Nat) (lo hi : Int) : Prop where
  base : LittleEndian.Transfer a expanded reference lo hi
  outUnmapped : a.port ∉ mapped
  mapped : ∀ v m P c heap loans i, Fits s v →
    Placement s a.port mapped v P c heap loans i →
    let x : W := eval (inputs s (view v) (memory m)) reference
    let y := observed a v m
    Live c (v.allocation a.port).arena ∧ i = (v.allocation a.port).arena.inst ∧
    Preserved a.inputShape (view v) (memory m) (memory (update a v m)) ∧
    lo ≤ x.toInt - y.toInt ∧ x.toInt - y.toInt ≤ hi ∧
    ∀ after, ExternalFrame s a.port mapped v heap m after →
      Preserved a.inputShape (view v) (memory m) (memory after) ∧
      lo ≤ x.toInt - (observed a v after).toInt ∧
      x.toInt - (observed a v after).toInt ≤ hi

theorem wordTransfer {a : Assignment s} {expanded reference : Expr s.reads.length .word}
    {lo hi : Int}
    (t : LittleEndian.Transfer a expanded reference lo hi)
    (hunmapped : a.port ∉ mapped) :
    WordTransfer a expanded reference mapped lo hi := by
  refine ⟨t, hunmapped, ?_⟩
  intro v m P c heap loans i fits place
  have ok := t.source.1
  have out := t.outcome v m fits
  have live := outputLive place ok.bounds.1
  have bytes := t.projection v m fits
  have writes := ok.footprint (view v) (codec v) (memory m)
  rw [bytes.1] at writes
  have eframe := assignmentExternalFrame fits ok place writes
  have kept := keepsInputs fits place eframe
  refine ⟨live.1, live.2, kept, out.2.1, out.2.2.1, ?_⟩
  intro after extFrame
  have keptAfter := keepsInputs fits place extFrame
  have sameInputs : inputs s (view v) (memory after) = inputs s (view v) (memory m) :=
    keptAfter.agree ok.reads
  refine ⟨keptAfter, ?_⟩
  rw [observation t.projection after fits, sameInputs, ← observation t.projection m fits]
  exact ⟨out.2.1, out.2.2.1⟩

/-- Multi-component scatter transfer preserving read-only memory-mapped weights
across single writes, repeated trajectories, and external accelerator recovery. -/
structure ScatterTransfer {p : Scatter.Program s}
    {expanded : Expr s.reads.length .word} {reports : List (Scatter.Comparison p)}
    {complete : Bool}
    (t : Scatter.Transfer p expanded reports complete) (mapped : List Nat) : Prop where
  outUnmapped : p.port ∉ mapped
  preserved : ∀ v m P c heap loans i, Fits s v →
    Placement s p.port mapped v P c heap loans i →
    ∀ a ∈ p.stores,
      Live c (v.allocation p.port).arena ∧ i = (v.allocation p.port).arena.inst ∧
      Preserved a.inputShape (view v) (memory m) (memory (p.update v m))
  repeated : ∀ r ∈ reports, ∀ v m n P c heap loans i, Fits s v →
    Placement s p.port mapped v P c heap loans i →
    let x : W := eval (inputs s (view v) (memory m)) r.reference
    let y := p.observed r.field v (p.iterate v m n)
    Preserved r.field.inputShape (view v) (memory m) (memory (p.iterate v m n)) ∧
    y = p.observed r.field v m ∧ r.lo ≤ x.toInt - y.toInt ∧ x.toInt - y.toInt ≤ r.hi
  recovery : ∀ r ∈ reports, ∀ v m after P c heap loans i, Fits s v →
    Placement s p.port mapped v P c heap loans i →
    ExternalFrame s p.port mapped v heap m after →
    let x : W := eval (inputs s (view v) (memory m)) r.reference
    let y := p.observed r.field v after
    Preserved r.field.inputShape (view v) (memory m) (memory after) ∧
    r.lo ≤ x.toInt - y.toInt ∧ x.toInt - y.toInt ≤ r.hi

theorem scatterTransfer {p : Scatter.Program s}
    {expanded : Expr s.reads.length .word} {reports : List (Scatter.Comparison p)}
    {complete : Bool}
    (t : Scatter.Transfer p expanded reports complete)
    (hunmapped : p.port ∉ mapped) :
    ScatterTransfer t mapped := by
  have singleStep : ∀ v m P c heap loans i, Fits s v →
      Placement s p.port mapped v P c heap loans i →
      ∀ a ∈ p.stores,
        Live c (v.allocation p.port).arena ∧ i = (v.allocation p.port).arena.inst ∧
        Preserved a.inputShape (view v) (memory m) (memory (p.update v m)) ∧
        inputs s (view v) (memory (p.update v m)) = inputs s (view v) (memory m) := by
    intro v m P c heap loans i fits place a ha
    have hne : p.stores ≠ [] := List.ne_nil_of_mem ha
    have hpa := t.source.samePort a ha
    obtain ⟨decla, _, _, _⟩ := (t.source.stores a ha).bounds
    rw [hpa] at decla
    have live := outputLive place decla
    have writes := t.source.footprint (view v) (codec v) (memory m)
    rw [t.projection.after v m fits] at writes
    have eframe := scatterExternalFrame fits t.source.stores t.source.samePort hne place writes
    have kept := keepsInputs fits place eframe
    have keptA : Preserved a.inputShape (view v) (memory m) (memory (p.update v m)) := by
      unfold Assignment.inputShape
      rwa [hpa]
    exact ⟨live.1, live.2, keptA, keptA.agree (t.source.stores a ha).reads⟩
  refine ⟨hunmapped, ?_, ?_, ?_⟩
  · intro v m P c heap loans i fits place a ha
    obtain ⟨l1, l2, kept, _⟩ := singleStep v m P c heap loans i fits place a ha
    exact ⟨l1, l2, kept⟩
  · intro r hr v m n P c heap loans i fits place
    have hit : r.field ∈ p.stores := List.get_mem p.stores r.slot
    have iterKept : Preserved r.field.inputShape (view v) (memory m) (memory (p.iterate v m n)) ∧
        inputs s (view v) (memory (p.iterate v m n)) = inputs s (view v) (memory m) := by
      induction n with
      | zero => exact ⟨fun _ _ _ _ _ _ _ => rfl, rfl⟩
      | succ n ih =>
        obtain ⟨_, _, stepKept, stepEq⟩ :=
          singleStep v (p.iterate v m n) P c heap loans i fits place r.field hit
        exact ⟨fun q l w j lt k hk =>
          (stepKept q l w j lt k hk).trans (ih.1 q l w j lt k hk),
          stepEq.trans ih.2⟩
    have acc := (t.outcome r hr v m fits)
    rw [t.projection.words v (p.iterate v m n) fits r.field hit, iterKept.2,
      ← t.projection.words v m fits r.field hit]
    exact ⟨iterKept.1, rfl, acc.1, acc.2.1⟩
  · intro r hr v m after P c heap loans i fits place extFrame
    have hit : r.field ∈ p.stores := List.get_mem p.stores r.slot
    have hpr := t.source.samePort r.field hit
    have kept := keepsInputs fits place extFrame
    have keptR : Preserved r.field.inputShape (view v) (memory m) (memory after) := by
      unfold Assignment.inputShape
      rwa [hpr]
    have sameIn : inputs s (view v) (memory after) = inputs s (view v) (memory m) :=
      keptR.agree (t.source.stores r.field hit).reads
    have acc := t.outcome r hr v m fits
    rw [t.projection.words v after fits r.field hit, sameIn, ← t.projection.words v m fits r.field hit]
    exact ⟨keptR, acc.1, acc.2.1⟩

end HaleIR.Buffer.Mapped
