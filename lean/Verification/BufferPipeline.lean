/- Composition of sequential buffer stages across intermediate allocations,
   memory-mapped read-only weights, and optional external accelerators.
   Independent Stage-2 safety, frame, mapped-weight preservation, and
   output saturation bounds survive even when Stage 1 runs an external
   accelerator without an accuracy contract. -/
namespace HaleIR.Buffer.Pipeline
open HaleCore HaleCore.Ownership LittleEndian

def reindex (v : View) (ports : List Nat) : View where
  base q := v.base (ports.getD q 0)
  allocation q := v.allocation (ports.getD q 0)
  scalar q := v.scalar (ports.getD q 0)
  decode := v.decode

theorem view_reindex (v : View) (ports : List Nat) :
    view (reindex v ports) = reindex (view v) ports := rfl

/-- Check that a stage's local port widths match the selected outer ports. -/
def portsValid (outer : List (Option Nat)) (stage : List (Option Nat))
    (ports : List Nat) : Bool :=
  decide (ports.length = stage.length) &&
  (List.range stage.length).all fun q =>
    match ports[q]?, stage[q]? with
    | some p, some expected => decide (outer[p]? = some expected)
    | _, _ => false

theorem fits_reindex {outer : List (Option Nat)} {s : Shape} {ports : List Nat}
    {v : View} (houter : Fits ⟨outer, [], []⟩ v)
    (hvalid : portsValid outer s.widths ports = true) :
    Fits s (reindex v ports) := by
  intro q n hq
  simp only [portsValid, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true] at hvalid
  have qlt : q < s.widths.length := (List.getElem?_eq_some_iff.mp hq).1
  have hrow := hvalid.2 q (List.mem_range.mpr qlt)
  have hplen : q < ports.length := by omega
  have hp_some : ports[q]? = some (ports[q]'hplen) := List.getElem?_eq_getElem hplen
  rw [hp_some, hq] at hrow
  have houter_q : outer[ports[q]'hplen]? = some (some n) := of_decide_eq_true hrow
  have hbase : (reindex v ports).base q = v.base (ports[q]'hplen) := by
    unfold reindex
    dsimp only
    rw [List.getD_eq_getElem?_getD, hp_some]
    rfl
  rw [hbase]
  exact houter (ports[q]'hplen) n houter_q

/-- Non-aliasing between Stage 1's intermediate buffer `midPort` and
every other outer array port read or written by Stage 2. Works uniformly
for Hale-arena arrays and memory-mapped read-only weights. -/
def Separated (outer : List (Option Nat)) (midPort outPort : Nat)
    (ports2 : List Nat) (v : View) : Prop :=
  midPort ≠ outPort ∧
  ∀ q, q < ports2.length →
    let p := ports2.getD q 0
    p ≠ midPort →
    ∀ n pWidth, outer[midPort]? = some (some n) → outer[p]? = some (some pWidth) →
      (Mapped.portSpan v p pWidth).disjoint (Mapped.portSpan v midPort n)

/-- Descriptor mapping each Stage-2 read slot either to an outer pre-Stage-1
read slot or to a Stage-1 written destination slot in `midPort`. -/
inductive Stage2Source (outerLen stores1Len : Nat) where
  | outer (slot : Fin outerLen)
  | stage1 (storeSlot : Fin stores1Len)

def mapAccess (ports : List Nat) : Access → Access
  | (q, idx) => (ports.getD q 0, idx)

def lift1Expr {outerShape : Shape} (map1 : List (Fin outerShape.reads.length))
    (n1 : Nat) : Fin n1 → Expr outerShape.reads.length .word :=
  fun i =>
    match map1[i.val]? with
    | some dst => .arg dst
    | none => .lit 0

def stage2Expr {outerShape s1 : Shape} (p1 : Scatter.Program s1)
    (map1 : List (Fin outerShape.reads.length))
    (src2 : List (Stage2Source outerShape.reads.length p1.stores.length))
    (n2 : Nat) : Fin n2 → Expr outerShape.reads.length .word :=
  fun k =>
    match src2[k.val]? with
    | some (.outer dst) => .arg dst
    | some (.stage1 st) => subst (lift1Expr map1 s1.reads.length) (p1.stores.get st).value
    | none => .lit 0

def handoffOk (outerWidths : List (Option Nat)) (outerShape s1 : Shape)
    (p1 : Scatter.Program s1) (ports1 : List Nat)
    (s2 : Shape) (ports2 : List Nat) (midPort outPort : Nat)
    (map1 : List (Fin outerShape.reads.length))
    (src2 : List (Stage2Source outerShape.reads.length p1.stores.length)) : Bool :=
  portsValid outerWidths s1.widths ports1 &&
  portsValid outerWidths s2.widths ports2 &&
  decide (ports1.getD p1.port 0 = midPort) &&
  decide (midPort ≠ outPort) &&
  s1.valid &&
  p1.valid &&
  s2.valid &&
  decide (map1.length = s1.reads.length) &&
  ((List.range s1.reads.length).all fun i =>
    match map1[i]?, s1.reads[i]? with
    | some dst, some acc =>
        decide (acc.1 < ports1.length) &&
        decide (outerShape.reads.get dst = mapAccess ports1 acc)
    | _, _ => false) &&
  decide (src2.length = s2.reads.length) &&
  ((List.range s2.reads.length).all fun k =>
    match src2[k]?, s2.reads[k]? with
    | some (.outer dst), some (q2, none) =>
        decide (q2 < ports2.length) &&
        decide (outerShape.reads.get dst = (ports2.getD q2 0, none))
    | some (.outer dst), some (q2, some j) =>
        decide (q2 < ports2.length) &&
        decide (ports2.getD q2 0 ≠ midPort) &&
        decide (outerShape.reads.get dst = (ports2.getD q2 0, some j))
    | some (.stage1 st), some (q2, some j) =>
        let a1 := p1.stores.get st
        decide (q2 < ports2.length) &&
        decide (ports2.getD q2 0 = midPort) &&
        decide (a1.port = p1.port) &&
        decide (0 ≤ Assignment.subscript a1.index) &&
        decide ((Assignment.subscript a1.index).toNat = j)
    | _, _ => false)

private theorem load_reindex_eq (v : View) (m : Memory) (ports : List Nat)
    (acc : Access) (hq : acc.1 < ports.length) :
    (reindex v ports).load m acc = v.load m (mapAccess ports acc) := by
  rcases acc with ⟨q, _ | j⟩ <;> rfl

theorem lift1_eval {outerShape s1 : Shape} {ports1 : List Nat}
    {map1 : List (Fin outerShape.reads.length)}
    (hlen : map1.length = s1.reads.length)
    (hrows : ∀ i ∈ List.range s1.reads.length,
      match map1[i]?, s1.reads[i]? with
      | some dst, some acc => acc.1 < ports1.length ∧ outerShape.reads.get dst = mapAccess ports1 acc
      | _, _ => False)
    (v : View) (m : HaleMemory.Bytes) :
    inputs s1 (view (reindex v ports1)) (memory m) =
      fun i => eval (inputs outerShape (view v) (memory m)) (lift1Expr map1 s1.reads.length i) := by
  funext i
  have hmem : i.val ∈ List.range s1.reads.length := List.mem_range.mpr i.isLt
  have hrow := hrows i.val hmem
  have hm_lt : i.val < map1.length := by omega
  have hm_some : map1[i.val]? = some (map1[i.val]'hm_lt) := List.getElem?_eq_getElem hm_lt
  have hs_some : s1.reads[i.val]? = some (s1.reads.get i) := List.getElem?_eq_getElem i.isLt
  rw [hm_some, hs_some] at hrow
  unfold inputs lift1Expr
  rw [hm_some, view_reindex, load_reindex_eq (view v) (memory m) ports1 (s1.reads.get i) hrow.1]
  dsimp only [eval]
  rw [hrow.2]

theorem handoff_eval {outerWidths : List (Option Nat)} {outerShape s1 s2 : Shape}
    {p1 : Scatter.Program s1} {ports1 ports2 : List Nat} {midPort outPort : Nat}
    {map1 : List (Fin outerShape.reads.length)}
    {src2 : List (Stage2Source outerShape.reads.length p1.stores.length)}
    {v : View} {m1 m0 : HaleMemory.Bytes}
    (hok : handoffOk outerWidths outerShape s1 p1 ports1 s2 ports2 midPort outPort map1 src2 = true)
    (fitWidths : Fits ⟨outerWidths, [], []⟩ v)
    (sep : Separated outerWidths midPort outPort ports2 v)
    (words1 : ∀ a1 ∈ p1.stores,
      BitVec.ofNat 64 (HaleMemory.readLE m1 (destination a1 (reindex v ports1)) 8) =
        eval (inputs s1 (view (reindex v ports1)) (memory m0)) a1.value)
    (frame1 : ∀ q, q < 2 ^ 64 →
      (∀ a1 ∈ p1.stores,
        ¬ (HaleMemory.Span.mk (destination a1 (reindex v ports1)) 8).contains q) →
      m1 q = m0 q) :
    inputs s2 (view (reindex v ports2)) (memory m1) =
      fun k => eval (inputs outerShape (view v) (memory m0))
        (stage2Expr p1 map1 src2 s2.reads.length k) := by
  simp only [handoffOk, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true] at hok
  rcases hok with ⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨hp1, hp2⟩, hmid1⟩, hmidNe⟩, hs1⟩, hp1v⟩, hs2⟩, hmap1Len⟩, hmap1Rows⟩, hsrc2Len⟩, hsrc2Rows⟩
  have fit1 : Fits s1 (reindex v ports1) := fits_reindex fitWidths hp1
  have fit2 : Fits s2 (reindex v ports2) := fits_reindex fitWidths hp2
  have hlift1 := lift1_eval hmap1Len (fun i hi => by
    have h := hmap1Rows i hi
    cases hm : map1[i]? with
    | none => simp [hm] at h
    | some dst =>
      cases hs : s1.reads[i]? with
      | none => simp [hm, hs] at h
      | some acc =>
        simp only [hm, hs, Bool.and_eq_true, decide_eq_true_eq] at h
        exact h) v m0
  funext k
  have hk_mem : k.val ∈ List.range s2.reads.length := List.mem_range.mpr k.isLt
  have hrow := hsrc2Rows k.val hk_mem
  have hsrc_lt : k.val < src2.length := by omega
  have hsrc_some : src2[k.val]? = some (src2[k.val]'hsrc_lt) := List.getElem?_eq_getElem hsrc_lt
  have hs2_some : s2.reads[k.val]? = some (s2.reads.get k) := List.getElem?_eq_getElem k.isLt
  rw [hsrc_some, hs2_some] at hrow
  unfold stage2Expr
  rw [hsrc_some]
  generalize hacc : s2.reads.get k = acc2 at hrow ⊢
  cases hchoice : src2[k.val]'hsrc_lt with
  | outer dst =>
    rw [hchoice] at hrow
    rcases acc2 with ⟨q2, _ | j⟩
    · simp only [Bool.and_eq_true, decide_eq_true_eq] at hrow
      unfold inputs
      rw [hacc, view_reindex, load_reindex_eq (view v) (memory m1) ports2 (q2, none) hrow.1]
      dsimp only [eval, View.load]
      rw [hrow.2]
      rfl
    · simp only [Bool.and_eq_true, decide_eq_true_eq] at hrow
      rcases hrow with ⟨⟨hq2_lt, hp_ne_mid⟩, hdst_eq⟩
      have hit2 : (q2, some j) ∈ s2.reads := hacc ▸ List.get_mem s2.reads k
      obtain ⟨n2, hwidth2, hj_lt⟩ := inRange hs2 hit2
      have hread_m1 := read m1 fit2 hwidth2 hj_lt
      -- Outer port p := ports2.getD q2 0 has width n2 in outerWidths.
      simp only [portsValid, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true] at hp2
      have hp2_row := hp2.2 q2 (List.mem_range.mpr ((List.getElem?_eq_some_iff.mp hwidth2).1))
      have hq2_some : ports2[q2]? = some (ports2[q2]'hq2_lt) := List.getElem?_eq_getElem hq2_lt
      rw [hq2_some, hwidth2] at hp2_row
      have houter_p : outerWidths[ports2.getD q2 0]? = some (some n2) := by
        rw [List.getD_eq_getElem?_getD, hq2_some]
        exact of_decide_eq_true hp2_row
      -- Stage 1's midPort also has a declared width nMid in outerWidths.
      -- Show every byte in [base(p) + 8*j, base(p) + 8*j + 8) is untouched by p1.stores.
      have hread_eq : HaleMemory.readLE m1 (((reindex v ports2).base q2).toNat + 8 * j) 8 =
          HaleMemory.readLE m0 ((v.base (ports2.getD q2 0)).toNat + 8 * j) 8 := by
        apply agree
        intro byte hb
        have hbase_eq : ((reindex v ports2).base q2) = v.base (ports2.getD q2 0) := rfl
        rw [hbase_eq]
        have hfit_p := fitWidths (ports2.getD q2 0) n2 houter_p
        apply frame1 _ (by omega)
        intro a1 ha1 hcontains
        -- a1 ∈ p1.stores gives a1.port = p1.port and a1.Bounded
        simp only [Scatter.Program.valid, Bool.and_eq_true, List.all_eq_true, decide_eq_true_eq] at hp1v
        have ⟨ha1_port, ha1_valid⟩ := hp1v.2 a1 ha1
        simp only [Assignment.valid, Bool.and_eq_true, decide_eq_true_eq] at ha1_valid
        obtain ⟨⟨hdecl1, hsign1, hlt1⟩, _⟩ := ha1_valid
        rw [ha1_port] at hdecl1
        simp only [portsValid, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true] at hp1
        have hp1_lt : p1.port < s1.widths.length := (List.getElem?_eq_some_iff.mp hdecl1).1
        have hp1_plen : p1.port < ports1.length := by omega
        have hp1_some : ports1[p1.port]? = some (ports1[p1.port]'hp1_plen) := List.getElem?_eq_getElem hp1_plen
        have hp1_row := hp1.2 p1.port (List.mem_range.mpr hp1_lt)
        rw [hp1_some, hdecl1] at hp1_row
        have houter_mid : outerWidths[midPort]? = some (some a1.width) := by
          rw [← hmid1, List.getD_eq_getElem?_getD, hp1_some]
          exact of_decide_eq_true hp1_row
        have hdisj := sep.2 q2 hq2_lt hp_ne_mid a1.width n2 houter_mid houter_p
        have hdest_base : ((reindex v ports1).base a1.port) = v.base midPort := by
          unfold reindex
          rw [ha1_port]
          dsimp only
          rw [hmid1]
        unfold destination at hcontains
        rw [hdest_base] at hcontains
        unfold Mapped.portSpan HaleMemory.Span.disjoint HaleMemory.Span.stop at hdisj
        unfold HaleMemory.Span.contains HaleMemory.Span.stop at hcontains
        dsimp only at hdisj hcontains
        omega
      unfold inputs
      rw [hacc, hread_m1, hread_eq]
      -- On m0, (view v).load (memory m0) (ports2.getD q2 0, some j) equals BitVec.ofNat 64 (readLE m0 ... 8).
      have hread_m0 := read (s := ⟨outerWidths, [], []⟩) m0 fitWidths houter_p hj_lt
      dsimp only [eval]
      rw [hdst_eq]
      exact hread_m0.symm
  | stage1 st =>
    rw [hchoice] at hrow
    rcases acc2 with ⟨q2, _ | j⟩
    · simp at hrow
    · simp only [Bool.and_eq_true, decide_eq_true_eq] at hrow
      rcases hrow with ⟨⟨⟨⟨hq2_lt, hp_eq_mid⟩, ha1_port⟩, _⟩, hsub_eq⟩
      have hit2 : (q2, some j) ∈ s2.reads := hacc ▸ List.get_mem s2.reads k
      obtain ⟨n2, hwidth2, hj_lt⟩ := inRange hs2 hit2
      have hread_m1 := read m1 fit2 hwidth2 hj_lt
      let a1 := p1.stores.get st
      have ha1_mem : a1 ∈ p1.stores := List.get_mem p1.stores st
      have hw1 := words1 a1 ha1_mem
      have hdest_eq : ((reindex v ports2).base q2).toNat + 8 * j =
          destination a1 (reindex v ports1) := by
        unfold destination reindex
        dsimp only
        rw [hp_eq_mid, ha1_port, hmid1, hsub_eq]
      unfold inputs
      rw [hacc, hread_m1, hdest_eq, hw1, eval_subst, hlift1]
      rfl

/-- One end-to-end comparison between a full-precision two-stage reference
(over `outerShape`) and a final Stage-2 stored destination slot. -/
structure EndToEnd {s2 : Shape} (outerShape : Shape) (p2 : Scatter.Program s2) where
  slot : Fin p2.stores.length
  reference : Expr outerShape.reads.length .word
  lo : Int
  hi : Int

def EndToEnd.field {s2 : Shape} {outerShape : Shape} {p2 : Scatter.Program s2}
    (r : EndToEnd outerShape p2) : Assignment s2 :=
  p2.stores.get r.slot

/-- Unconditional Stage-2 output saturation / range invariant (e.g. `[-128, 127]`
or `[0, 255]`) that holds for ANY intermediate contents in `midPort`, including
untrusted external accelerator outputs. -/
structure OutputRange {s2 : Shape} (p2 : Scatter.Program s2) where
  slot : Fin p2.stores.length
  lo : Int
  hi : Int

def OutputRange.field {s2 : Shape} {p2 : Scatter.Program s2}
    (r : OutputRange p2) : Assignment s2 :=
  p2.stores.get r.slot

/-- Complete two-stage pipeline certificate preserving:
1. End-to-end composed error against full-precision two-stage references on local execution,
2. Frame preservation outside written intermediate and output words (including memory-mapped weights),
3. Independent Stage-2 output saturation bounds (`OutputRange`) and Stage-2 frame on ANY intermediate
   heap `anyMidHeap` (including untrusted external accelerator outputs!). -/
structure Composed {outerShape s1 s2 : Shape}
    (outerWidths : List (Option Nat))
    (p1 : Scatter.Program s1) (exp1 : Expr s1.reads.length .word) (ports1 : List Nat)
    (p2 : Scatter.Program s2) (exp2 : Expr s2.reads.length .word) (ports2 : List Nat)
    (midPort outPort : Nat)
    (map1 : List (Fin outerShape.reads.length))
    (src2 : List (Stage2Source outerShape.reads.length p1.stores.length))
    (endToEnd : List (EndToEnd outerShape p2))
    (ranges : List (OutputRange p2)) : Prop where
  ok : handoffOk outerWidths outerShape s1 p1 ports1 s2 ports2 midPort outPort map1 src2 = true
  outPortOk : ports2.getD p2.port 0 = outPort
  stage1 : Scatter.Projected p1 exp1
  stage2 : Scatter.Projected p2 exp2
  substBound : ∀ r ∈ endToEnd, ∀ ρ0,
    r.lo ≤ (eval ρ0 r.reference : W).toInt -
      (eval ρ0 (subst (stage2Expr p1 map1 src2 s2.reads.length) r.field.value) : W).toInt ∧
    (eval ρ0 r.reference : W).toInt -
      (eval ρ0 (subst (stage2Expr p1 map1 src2 s2.reads.length) r.field.value) : W).toInt ≤ r.hi
  endToEndLocal : ∀ v m0,
    Fits ⟨outerWidths, [], []⟩ v →
    Separated outerWidths midPort outPort ports2 v →
    let v1 := reindex v ports1
    let v2 := reindex v ports2
    let m1 := p1.update v1 m0
    let m2 := p2.update v2 m1
    (∀ q,
      (∀ a1 ∈ p1.stores, ¬ (HaleMemory.Span.mk (destination a1 v1) 8).contains q) →
      (∀ a2 ∈ p2.stores, ¬ (HaleMemory.Span.mk (destination a2 v2) 8).contains q) →
      m2 q = m0 q) ∧
    (∀ r ∈ endToEnd,
      let x : W := eval (inputs outerShape (view v) (memory m0)) r.reference
      let y := BitVec.ofNat 64 (HaleMemory.readLE m2 (destination r.field v2) 8)
      r.lo ≤ x.toInt - y.toInt ∧ x.toInt - y.toInt ≤ r.hi) ∧
    (∀ g ∈ ranges,
      let y := BitVec.ofNat 64 (HaleMemory.readLE m2 (destination g.field v2) 8)
      g.lo ≤ y.toInt ∧ y.toInt ≤ g.hi)
  independentStage2 : ∀ v (anyMidHeap : HaleMemory.Bytes),
    Fits ⟨outerWidths, [], []⟩ v →
    let v2 := reindex v ports2
    let m2 := p2.update v2 anyMidHeap
    (∀ q, (∀ a2 ∈ p2.stores, ¬ (HaleMemory.Span.mk (destination a2 v2) 8).contains q) →
      m2 q = anyMidHeap q) ∧
    (∀ g ∈ ranges,
      let y := BitVec.ofNat 64 (HaleMemory.readLE m2 (destination g.field v2) 8)
      g.lo ≤ y.toInt ∧ y.toInt ≤ g.hi)

theorem compose {outerShape s1 s2 : Shape}
    {outerWidths : List (Option Nat)}
    {p1 : Scatter.Program s1} {exp1 : Expr s1.reads.length .word} {ports1 : List Nat}
    {p2 : Scatter.Program s2} {exp2 : Expr s2.reads.length .word} {ports2 : List Nat}
    {midPort outPort : Nat}
    {map1 : List (Fin outerShape.reads.length)}
    {src2 : List (Stage2Source outerShape.reads.length p1.stores.length)}
    {endToEnd : List (EndToEnd outerShape p2)}
    {ranges : List (OutputRange p2)}
    (hok : handoffOk outerWidths outerShape s1 p1 ports1 s2 ports2 midPort outPort map1 src2 = true)
    (hout : ports2.getD p2.port 0 = outPort)
    (proj1 : Scatter.Projected p1 exp1)
    (proj2 : Scatter.Projected p2 exp2)
    (herr : ∀ r ∈ endToEnd, ∀ ρ0,
      r.lo ≤ (eval ρ0 r.reference : W).toInt -
        (eval ρ0 (subst (stage2Expr p1 map1 src2 s2.reads.length) r.field.value) : W).toInt ∧
      (eval ρ0 r.reference : W).toInt -
        (eval ρ0 (subst (stage2Expr p1 map1 src2 s2.reads.length) r.field.value) : W).toInt ≤ r.hi)
    (hrange : ∀ g ∈ ranges, ∀ ρ2,
      g.lo ≤ (eval ρ2 g.field.value : W).toInt ∧ (eval ρ2 g.field.value : W).toInt ≤ g.hi) :
    Composed outerWidths p1 exp1 ports1 p2 exp2 ports2 midPort outPort map1 src2 endToEnd ranges := by
  have hp_pair : portsValid outerWidths s1.widths ports1 = true ∧
      portsValid outerWidths s2.widths ports2 = true := by
    simp only [handoffOk, Bool.and_eq_true] at hok
    exact ⟨hok.1.1.1.1.1.1.1.1.1.1, hok.1.1.1.1.1.1.1.1.1.2⟩
  refine ⟨hok, hout, proj1, proj2, herr, ?_, ?_⟩
  · intro v m0 fitWidths sep
    let v1 := reindex v ports1
    let v2 := reindex v ports2
    have fit1 : Fits s1 v1 := fits_reindex fitWidths hp_pair.1
    have fit2 : Fits s2 v2 := fits_reindex fitWidths hp_pair.2
    let m1 := p1.update v1 m0
    let m2 := p2.update v2 m1
    refine ⟨?_, ?_, ?_⟩
    · intro q out1 out2
      exact (proj2.frame v2 m1 q out2).trans (proj1.frame v1 m0 q out1)
    · intro r hr
      have hit2 : r.field ∈ p2.stores := List.get_mem p2.stores r.slot
      have w2_eq := proj2.words v2 m1 fit2 r.field hit2
      have in2_eq := handoff_eval hok fitWidths sep
        (fun a1 ha1 => proj1.words v1 m0 fit1 a1 ha1)
        (fun q _ out1 => proj1.frame v1 m0 q out1)
      unfold Scatter.Program.observed at w2_eq
      rw [w2_eq, in2_eq, ← eval_subst (stage2Expr p1 map1 src2 s2.reads.length)
        (inputs outerShape (view v) (memory m0)) r.field.value]
      exact herr r hr (inputs outerShape (view v) (memory m0))
    · intro g hg
      have hit2 : g.field ∈ p2.stores := List.get_mem p2.stores g.slot
      have w2_eq := proj2.words v2 m1 fit2 g.field hit2
      unfold Scatter.Program.observed at w2_eq
      rw [w2_eq]
      exact hrange g hg (inputs s2 (view v2) (memory m1))
  · intro v anyMidHeap fitWidths
    let v2 := reindex v ports2
    have fit2 : Fits s2 v2 := fits_reindex fitWidths hp_pair.2
    refine ⟨fun q out2 => proj2.frame v2 anyMidHeap q out2, ?_⟩
    intro g hg
    have hit2 : g.field ∈ p2.stores := List.get_mem p2.stores g.slot
    have w2_eq := proj2.words v2 anyMidHeap fit2 g.field hit2
    unfold Scatter.Program.observed at w2_eq
    rw [w2_eq]
    exact hrange g hg (inputs s2 (view v2) (memory anyMidHeap))

/-- Scalar postcondition over the two-stage pipeline's pre-state inputs and
final Stage-2 decoded little-endian output words under `Fits` and `Separated`. -/
def Ensures {outerShape s1 s2 : Shape}
    (outerWidths : List (Option Nat))
    (p1 : Scatter.Program s1) (exp1 : Expr s1.reads.length .word) (ports1 : List Nat)
    (p2 : Scatter.Program s2) (exp2 : Expr s2.reads.length .word) (ports2 : List Nat)
    (midPort outPort : Nat)
    (map1 : List (Fin outerShape.reads.length))
    (src2 : List (Stage2Source outerShape.reads.length p1.stores.length))
    (result : Expr (outerShape.reads.length + p2.stores.length) .word)
    (expanded : Expr outerShape.reads.length .word)
    (endToEnd : List (EndToEnd outerShape p2))
    (ranges : List (OutputRange p2))
    (post : W → Prop) : Prop :=
  Composed outerWidths p1 exp1 ports1 p2 exp2 ports2 midPort outPort map1 src2 endToEnd ranges ∧
  outerShape.valid = true ∧
  ∀ v m0, Fits ⟨outerWidths, [], []⟩ v →
    Separated outerWidths midPort outPort ports2 v →
    let v1 := reindex v ports1
    let v2 := reindex v ports2
    let m1 := p1.update v1 m0
    let m2 := p2.update v2 m1
    let words2 := p2.stores.map (fun a2 =>
      BitVec.ofNat 64 (HaleMemory.readLE m2 (destination a2 v2) 8))
    let y := eval (Scatter.extend (inputs outerShape (view v) (memory m0)) words2) result
    y = eval (inputs outerShape (view v) (memory m0)) expanded ∧ post y

theorem ensures {outerShape s1 s2 : Shape}
    {outerWidths : List (Option Nat)}
    {p1 : Scatter.Program s1} {exp1 : Expr s1.reads.length .word} {ports1 : List Nat}
    {p2 : Scatter.Program s2} {exp2 : Expr s2.reads.length .word} {ports2 : List Nat}
    {midPort outPort : Nat}
    {map1 : List (Fin outerShape.reads.length)}
    {src2 : List (Stage2Source outerShape.reads.length p1.stores.length)}
    {result : Expr (outerShape.reads.length + p2.stores.length) .word}
    {expanded : Expr outerShape.reads.length .word}
    {endToEnd : List (EndToEnd outerShape p2)}
    {ranges : List (OutputRange p2)}
    {post : W → Prop}
    (pipe : Composed outerWidths p1 exp1 ports1 p2 exp2 ports2 midPort outPort map1 src2 endToEnd ranges)
    (hvalid : outerShape.valid = true)
    (hsubst : ∀ ρ0,
      eval (Scatter.extend ρ0 (p2.stores.map (fun a2 =>
        eval ρ0 (subst (stage2Expr p1 map1 src2 s2.reads.length) a2.value)))) result =
      eval ρ0 expanded)
    (hpost : ∀ ρ0, post (eval ρ0 expanded)) :
    Ensures outerWidths p1 exp1 ports1 p2 exp2 ports2 midPort outPort map1 src2 result expanded endToEnd ranges post := by
  have hp_pair : portsValid outerWidths s1.widths ports1 = true ∧
      portsValid outerWidths s2.widths ports2 = true := by
    have hok := pipe.ok
    simp only [handoffOk, Bool.and_eq_true] at hok
    exact ⟨hok.1.1.1.1.1.1.1.1.1.1, hok.1.1.1.1.1.1.1.1.1.2⟩
  refine ⟨pipe, hvalid, ?_⟩
  intro v m0 fitWidths sep
  let v1 := reindex v ports1
  let v2 := reindex v ports2
  have fit1 : Fits s1 v1 := fits_reindex fitWidths hp_pair.1
  have fit2 : Fits s2 v2 := fits_reindex fitWidths hp_pair.2
  let m1 := p1.update v1 m0
  have in2_eq := handoff_eval pipe.ok fitWidths sep
    (fun a1 ha1 => pipe.stage1.words v1 m0 fit1 a1 ha1)
    (fun q _ out1 => pipe.stage1.frame v1 m0 q out1)
  have hwords : p2.stores.map (fun a2 =>
      BitVec.ofNat 64 (HaleMemory.readLE (p2.update v2 m1) (destination a2 v2) 8)) =
      p2.stores.map (fun a2 =>
        eval (inputs outerShape (view v) (memory m0))
          (subst (stage2Expr p1 map1 src2 s2.reads.length) a2.value)) := by
    apply List.map_congr_left
    intro a2 ha2
    have w2_eq := pipe.stage2.words v2 m1 fit2 a2 ha2
    unfold Scatter.Program.observed at w2_eq
    rw [w2_eq, in2_eq, ← eval_subst (stage2Expr p1 map1 src2 s2.reads.length)
      (inputs outerShape (view v) (memory m0)) a2.value]
  dsimp only
  rw [hwords, hsubst (inputs outerShape (view v) (memory m0))]
  exact ⟨rfl, hpost (inputs outerShape (view v) (memory m0))⟩

end HaleIR.Buffer.Pipeline
